//! Sony Bluetooth headphones and earbuds: the "MDR" protocol of the Sony Headphones Connect app,
//! used only to read the battery and the protocol's capabilities - nothing is written to the
//! headphones' settings.
//!
//! Frame format and the v1 battery queries are from ferloom 64b34d0 (src/drivers/sony_mdr.rs) and
//! the original C++ BatteryHub (GPL-3.0, src/drivers/sony_headphones.cpp, after Gadgetbridge). The
//! v2 capability table (Table-1 GET_SUPPORT_FUNCTION) and the command/sub-type matching are from
//! krisgfx9 2fab40de (Oleg Lozinski, checked on a WH-1000XM5) and 2e53b979 (Afonso Ribeiro, WF-C510).
//!
//!   frame    3E type seq len(4, big-endian) payload sum 3C     sum of type .. payload;
//!            3C / 3D / 3E inside are sent as 3D (byte & EF)
//!   types    01 acknowledge (seq 1 - the acknowledged one), 0C command / reply
//!   v1       10 00 single, 10 01 earbuds, 10 0A case -> 11 <type> ...
//!   v2       00 00 protocol info (an 8-byte answer means v2), 06 00 Table-1 supported functions
//!            -> 07 00 <n> (<funcType> <priority>) * n; 22 <type> -> 23 <type> ...
//!            single 00/08, earbuds 01/09, case 02/0A (08/09/0A append a threshold byte)
//!
//! A single-battery model (WH-1000XM5) must never be asked for the earbuds' levels: it can answer
//! 22 01 / 22 09 with a bogus single value. So v2 reads the capability table first and only asks the
//! declared types; with no usable table it falls back to a safe single-level read, then to Windows.
use super::bt_link::{Device, Link, Model, Reading, SERVICES, Socket};
use crate::device::{Buds, DeviceKind};
use crate::util::Deadline;

const ACK: u8 = 0x01;
const COMMAND: u8 = 0x0C;

pub(super) const MODEL: Model = Model { matches, read, kind: DeviceKind::Headset, thread: "sony mdr session" };

/// A Sony audio device: a Sony vendor id on a profile node with an audio class, or one of the two
/// known Sony services (the service is Sony's own, so it matches even without the class).
pub(super) fn matches(d: &Device) -> bool {
    (d.sony && d.audio()) || SERVICES.iter().any(|&s| d.has(s))
}

pub(super) fn encode(kind: u8, seq: u8, payload: &[u8]) -> Vec<u8> {
    let mut raw = vec![kind, seq];
    raw.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    raw.extend_from_slice(payload);
    raw.push(raw.iter().fold(0u8, |a, &b| a.wrapping_add(b)));
    let mut out = vec![0x3E];
    for b in raw {
        if (0x3C..=0x3E).contains(&b) {
            out.extend_from_slice(&[0x3D, b & 0xEF]);
        } else {
            out.push(b);
        }
    }
    out.push(0x3C);
    out
}

/// `(type, seq, payload)` of the bytes between a start and an end byte, checking length and checksum.
fn decode(inner: &[u8]) -> Option<(u8, u8, Vec<u8>)> {
    let mut raw = Vec::new();
    let mut bytes = inner.iter();
    while let Some(&b) = bytes.next() {
        raw.push(if b == 0x3D { bytes.next()? | 0x10 } else { b });
    }
    let (&sum, body) = raw.split_last()?;
    let payload = body.get(6..)?;
    if u32::from_be_bytes(body[2..6].try_into().ok()?) as usize != payload.len() || body.iter().fold(0u8, |a, &b| a.wrapping_add(b)) != sum {
        return None;
    }
    Some((body[0], body[1], payload.to_vec()))
}

/// Takes the first complete frame off `buf`, dropping noise and truncated frames before it.
fn take(buf: &mut Vec<u8>) -> Option<(u8, u8, Vec<u8>)> {
    loop {
        let end = buf.iter().position(|&b| b == 0x3C)?;
        let message = buf[..end].iter().rposition(|&b| b == 0x3E).and_then(|start| decode(&buf[start + 1..end]));
        buf.drain(..=end);
        if message.is_some() {
            return message;
        }
    }
}

/// The battery functions a v2 device declares in Table-1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Caps {
    known: bool,
    has_single: bool,
    single_type: u8,
    has_dual: bool,
    dual_type: u8,
    has_case: bool,
    case_type: u8,
}

/// Parses `07 00 <n> (<funcType> <priority>) * n`, checking the declared length. Battery functions:
/// 20/28 single (00/08), 21/29 earbuds (01/09), 22/2A case (02/0A).
fn parse_caps(p: &[u8]) -> Option<Caps> {
    if p.len() < 3 || p[0] != 0x07 || p[1] != 0x00 {
        return None;
    }
    let n = p[2] as usize;
    if p.len() < 3 + 2 * n {
        return None;
    }
    let mut c = Caps::default();
    for i in 0..n {
        match p[3 + 2 * i] {
            0x20 => (c.has_single, c.single_type) = (true, 0x00),
            0x28 => (c.has_single, c.single_type) = (true, 0x08),
            0x21 => (c.has_dual, c.dual_type) = (true, 0x01),
            0x29 => (c.has_dual, c.dual_type) = (true, 0x09),
            0x22 => (c.has_case, c.case_type) = (true, 0x02),
            0x2A => (c.has_case, c.case_type) = (true, 0x0A),
            _ => {}
        }
    }
    c.known = c.has_single || c.has_dual;
    Some(c)
}

/// A single-battery reply (`11|23 <type> level charging [threshold]`), matching the asked sub-type.
fn single(p: &[u8], sub: u8) -> Option<Reading> {
    if p.len() < 4 || !matches!(p[0], 0x11 | 0x23) || p[1] != sub || p[2] > 100 {
        return None;
    }
    Some(Reading::level(i32::from(p[2]), p[3] == 1))
}

/// An earbuds reply (`11|23 <type> left left_chg right right_chg [thresholds]`); level 0 = that bud
/// is not connected, shown as missing.
fn dual(p: &[u8], sub: u8) -> Option<Buds> {
    if p.len() < 6 || !matches!(p[0], 0x11 | 0x23) || p[1] != sub {
        return None;
    }
    let bud = |b: u8| if (1..=100).contains(&b) { i32::from(b) } else { -1 };
    Some(Buds { left: bud(p[2]), right: bud(p[4]), left_charging: p[3] == 1, right_charging: p[5] == 1, case: None })
}

/// A case reply (`11|23 <type> level charging [threshold]`).
fn case(p: &[u8], sub: u8) -> Option<(i32, bool)> {
    if p.len() < 4 || !matches!(p[0], 0x11 | 0x23) || p[1] != sub || p[2] == 0 || p[2] > 100 {
        return None;
    }
    Some((i32::from(p[2]), p[3] == 1))
}

/// The transport a session runs over: the real RFCOMM socket, or a scripted link in tests.
/// (`Link` lives in bt_link so every RFCOMM protocol shares it.)
struct Session<'a, L: Link> {
    socket: &'a L,
    end: &'a Deadline,
    seq: u8,
    buf: Vec<u8>,
}

impl<L: Link> Session<'_, L> {
    /// Sends `request` and waits up to `ms` (within the session deadline) for the reply starting
    /// with `want` (command id and sub-type). Acknowledgements advance the sequence number.
    fn ask(&mut self, request: &[u8], want: &[u8], ms: u64) -> Option<Vec<u8>> {
        if !self.socket.send(&encode(COMMAND, self.seq, request)) {
            return None;
        }
        let until = Deadline::in_ms(ms.min(u64::from(self.end.left_ms())));
        loop {
            while let Some((kind, seq, payload)) = take(&mut self.buf) {
                if kind == ACK {
                    self.seq = seq; // the headphones expect this one next
                } else if kind == COMMAND {
                    self.socket.send(&encode(ACK, 1u8.wrapping_sub(seq), &[]));
                    if payload.starts_with(want) {
                        return Some(payload);
                    }
                }
            }
            if until.passed() || self.buf.len() > 8192 {
                return None;
            }
            let more = self.socket.recv(until.left_ms())?;
            self.buf.extend(more);
        }
    }
}

fn ask_single<L: Link>(s: &mut Session<L>, req: u8, rep: u8, sub: u8) -> Option<Reading> {
    s.ask(&[req, sub], &[rep, sub], 1200).and_then(|p| single(&p, sub))
}

fn ask_dual<L: Link>(s: &mut Session<L>, req: u8, rep: u8, sub: u8, case_sub: Option<u8>) -> Option<Reading> {
    let mut b = s.ask(&[req, sub], &[rep, sub], 1200).and_then(|p| dual(&p, sub))?;
    if let Some(cs) = case_sub {
        b.case = s.ask(&[req, cs], &[rep, cs], 800).and_then(|p| case(&p, cs));
    }
    Reading::earbuds(b)
}

fn session<L: Link>(socket: &L, end: &Deadline) -> Option<Reading> {
    let mut s = Session { socket, end, seq: 0, buf: Vec::new() };
    // Protocol info: some headphones answer nothing until asked this; an 8-byte answer means v2.
    let info = s.ask(&[0x00, 0x00], &[0x01], 1200);
    let v2 = info.as_ref().is_some_and(|p| p.len() >= 8);
    let (req, rep) = if v2 { (0x22, 0x23) } else { (0x10, 0x11) };
    if v2 {
        let caps = s.ask(&[0x06, 0x00], &[0x07, 0x00], 1200).and_then(|p| parse_caps(&p)).unwrap_or_default();
        if caps.known {
            if caps.has_dual {
                return ask_dual(&mut s, req, rep, caps.dual_type, caps.has_case.then_some(caps.case_type));
            }
            if caps.has_single {
                return ask_single(&mut s, req, rep, caps.single_type)
                    .or_else(|| (caps.single_type != 0x00).then(|| ask_single(&mut s, req, rep, 0x00)).flatten());
            }
        }
        // No usable table: a safe single-level read, else the Windows fallback (never probe the
        // earbuds' levels blindly - a single-battery model can answer them with a bogus value).
        return ask_single(&mut s, req, rep, 0x00).or_else(|| ask_single(&mut s, req, rep, 0x08));
    }
    // v1: the single level first, then the earbuds and their case.
    ask_single(&mut s, req, rep, 0x00).or_else(|| ask_dual(&mut s, req, rep, 0x01, Some(0x0A)))
}

pub(super) fn read(d: &Device, end: &Deadline) -> Option<Reading> {
    // Prefer the services the device actually exposes; try both when none was parsed.
    let mut order: Vec<u128> = SERVICES.iter().copied().filter(|&s| d.has(s)).collect();
    if order.is_empty() {
        order = SERVICES.to_vec();
    }
    for service in order {
        if end.left_ms() == 0 {
            break;
        }
        let Some(socket) = Socket::connect(d.addr, service, end.left_ms()) else { continue };
        if let Some(r) = session(&socket, end) {
            return Some(r);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    #[test]
    fn frames_are_escaped_and_checked() {
        assert_eq!(encode(COMMAND, 0, &[0x10, 0x00]), [0x3E, 0x0C, 0, 0, 0, 0, 2, 0x10, 0, 0x1E, 0x3C]);
        // A level of 62 % is the start byte, so it is escaped.
        let f = encode(COMMAND, 1, &[0x11, 0x00, 0x3E, 0x00]);
        assert!(f.windows(2).any(|w| w == [0x3D, 0x2E]));
        let mut buf = [&[0x55, 0x3C, 0x3E, 0x01][..], &f, &encode(ACK, 1, &[]), &f[..4]].concat();
        let (kind, seq, payload) = take(&mut buf).unwrap();
        assert_eq!((kind, seq), (COMMAND, 1));
        assert_eq!(single(&payload, 0x00).map(|r| (r.percent, r.charging)), Some((62, false)));
        assert_eq!(take(&mut buf), Some((ACK, 1, vec![])));
        assert_eq!(take(&mut buf), None);
        assert_eq!(buf.len(), 4); // the unfinished frame waits
        let mut bad = f.clone();
        bad[7] ^= 1; // corrupt the checksum
        assert_eq!(take(&mut bad), None);
    }

    #[test]
    fn battery_replies_match_the_sub_type_and_range() {
        // v1 single / earbuds / case.
        assert_eq!(single(&[0x11, 0x00, 70, 1], 0x00).map(|r| (r.percent, r.charging)), Some((70, true)));
        let b = dual(&[0x11, 0x01, 80, 0, 0, 0], 0x01).unwrap();
        assert_eq!((b.left, b.right), (80, -1)); // a missing bud stays missing
        assert_eq!(case(&[0x11, 0x0A, 55, 1], 0x0A), Some((55, true)));
        // v2 single (plain and with threshold), earbuds and case.
        assert_eq!(single(&[0x23, 0x08, 91, 0, 20], 0x08).map(|r| r.percent), Some(91));
        let b = dual(&[0x23, 0x09, 95, 0, 88, 1, 20, 20], 0x09).unwrap();
        assert_eq!((b.left, b.right, b.right_charging), (95, 88, true));
        assert_eq!(case(&[0x23, 0x02, 65, 0], 0x02), Some((65, false)));
        assert_eq!(case(&[0x23, 0x0A, 30, 1, 0x14], 0x0A), Some((30, true)));
        // Wrong sub-type, out of range, short.
        assert!(single(&[0x23, 0x00, 70, 0], 0x08).is_none());
        assert!(single(&[0x11, 0x00, 101, 0], 0x00).is_none());
        assert!(single(&[0x11, 0x00, 70], 0x00).is_none());
        assert!(dual(&[0x23, 0x01, 70, 0, 65, 0], 0x09).is_none());
        assert!(dual(&[0x23, 0x09, 70, 0, 65], 0x09).is_none());
        assert!(case(&[0x23, 0x0A, 0, 0], 0x0A).is_none());
        // A WH-1000XM5 reply captured in ferloom PR #868: 15 %.
        let mut captured = vec![0x3E, 0x0C, 0x01, 0, 0, 0, 4, 0x23, 0, 0x0F, 0, 0x43, 0x3C];
        let (_, _, payload) = take(&mut captured).unwrap();
        assert_eq!(single(&payload, 0x00).map(|r| r.percent), Some(15));
    }

    #[test]
    fn capability_table_is_length_checked() {
        // WH-1000XM5: single with threshold (0x28 -> 08), no earbuds.
        let wh = parse_caps(&[0x07, 0x00, 3, 0x12, 1, 0x28, 2, 0x61, 3]).unwrap();
        assert!(wh.known && wh.has_single && !wh.has_dual);
        assert_eq!(wh.single_type, 0x08);
        // WF-1000XM5: earbuds with threshold (0x29 -> 09) and case (0x2A -> 0A).
        let wf = parse_caps(&[0x07, 0x00, 2, 0x29, 1, 0x2A, 2]).unwrap();
        assert!(wf.known && wf.has_dual && wf.has_case);
        assert_eq!((wf.dual_type, wf.case_type), (0x09, 0x0A));
        // Plain types.
        let plain = parse_caps(&[0x07, 0x00, 3, 0x20, 1, 0x21, 2, 0x22, 3]).unwrap();
        assert_eq!((plain.single_type, plain.dual_type, plain.case_type), (0x00, 0x01, 0x02));
        // A truncated table (declares 5 pairs, carries 1) is rejected.
        assert!(parse_caps(&[0x07, 0x00, 5, 0x20, 1]).is_none());
        assert!(parse_caps(&[0x07, 0x00]).is_none());
        assert!(parse_caps(&[0x07, 0x01, 0]).is_none()); // wrong sub-type
        // A table with no battery function is not usable.
        let none = parse_caps(&[0x07, 0x00, 1, 0x12, 1]).unwrap();
        assert!(!none.known);
    }

    /// A scripted link: replies are queued framed bytes (None = a query that times out unanswered);
    /// every sent command payload is recorded.
    struct Mock {
        replies: RefCell<VecDeque<Option<Vec<u8>>>>,
        sent: RefCell<Vec<Vec<u8>>>,
    }

    impl Mock {
        fn new(replies: &[Option<Vec<u8>>]) -> Self {
            Self { replies: RefCell::new(replies.iter().cloned().collect()), sent: RefCell::new(Vec::new()) }
        }
        fn commands(&self) -> Vec<Vec<u8>> {
            self.sent
                .borrow()
                .iter()
                .filter_map(|frame| {
                    let mut buf = frame.clone();
                    take(&mut buf).filter(|(kind, _, _)| *kind == COMMAND).map(|(_, _, payload)| payload)
                })
                .collect()
        }
    }

    impl Link for Mock {
        fn send(&self, data: &[u8]) -> bool {
            self.sent.borrow_mut().push(data.to_vec());
            true
        }
        fn recv(&self, _ms: u32) -> Option<Vec<u8>> {
            self.replies.borrow_mut().pop_front().flatten()
        }
    }

    fn reply(payload: &[u8]) -> Option<Vec<u8>> {
        Some(encode(COMMAND, 0, payload))
    }

    fn run(mock: &Mock) -> Option<Reading> {
        session(mock, &Deadline::in_ms(60_000))
    }

    #[test]
    fn wh1000xm5_single_never_asks_the_earbuds() {
        // Protocol info (8 bytes = v2), Table-1 single 0x28, then 23 08. No 22 01 / 22 09 ever sent.
        let mock = Mock::new(&[
            reply(&[0x01, 0, 0, 0, 0, 0, 0, 0, 0]),
            reply(&[0x07, 0x00, 3, 0x12, 1, 0x28, 2, 0x61, 3]),
            reply(&[0x23, 0x08, 91, 0, 20]),
        ]);
        let r = run(&mock).unwrap();
        assert_eq!((r.percent, r.charging, r.buds.is_some()), (91, false, false));
        let cmds = mock.commands();
        assert!(cmds.contains(&vec![0x06, 0x00])); // the capability table was asked first
        assert!(cmds.contains(&vec![0x22, 0x08]));
        assert!(!cmds.iter().any(|c| c == &[0x22, 0x01] || c == &[0x22, 0x09]));
    }

    #[test]
    fn tws_reads_the_declared_earbuds_and_case() {
        let mock = Mock::new(&[
            reply(&[0x01, 0, 0, 0, 0, 0, 0, 0, 0]),
            reply(&[0x07, 0x00, 2, 0x29, 1, 0x2A, 2]),
            reply(&[0x23, 0x09, 70, 0, 65, 1, 20, 20]),
            reply(&[0x23, 0x0A, 30, 1, 0x14]),
        ]);
        let r = run(&mock).unwrap();
        let b = r.buds.unwrap();
        assert_eq!((b.left, b.right, b.case), (70, 65, Some((30, true))));
        assert_eq!(r.percent, 65); // the weaker bud
        let cmds = mock.commands();
        assert!(cmds.contains(&vec![0x22, 0x09]) && cmds.contains(&vec![0x22, 0x0A]));
        assert!(!cmds.iter().any(|c| c == &[0x22, 0x00])); // no single query for a TWS model
    }

    #[test]
    fn tws_without_a_case_reports_missing() {
        let mock = Mock::new(&[
            reply(&[0x01, 0, 0, 0, 0, 0, 0, 0, 0]),
            reply(&[0x07, 0x00, 1, 0x29, 1]), // earbuds only, no case function
            reply(&[0x23, 0x09, 70, 0, 0, 0]), // right bud not connected
        ]);
        let r = run(&mock).unwrap();
        let b = r.buds.unwrap();
        assert_eq!((b.left, b.right, b.case), (70, -1, None));
        assert!(!mock.commands().iter().any(|c| c[0] == 0x22 && (c[1] == 0x02 || c[1] == 0x0A)));
    }

    #[test]
    fn no_table_falls_back_to_a_safe_single_read() {
        // v2, but the capability query times out unanswered: a single 22 00 is tried, never the earbuds.
        let mock = Mock::new(&[
            reply(&[0x01, 0, 0, 0, 0, 0, 0, 0, 0]),
            None, // the 06 00 table query is not answered
            reply(&[0x23, 0x00, 40, 0]),
        ]);
        let r = run(&mock).unwrap();
        assert_eq!(r.percent, 40);
        let cmds = mock.commands();
        assert!(cmds.contains(&vec![0x06, 0x00]) && cmds.contains(&vec![0x22, 0x00]));
        assert!(!cmds.iter().any(|c| c == &[0x22, 0x01] || c == &[0x22, 0x09]));
    }

    #[test]
    fn v1_single_then_earbuds() {
        // A 4-byte protocol info answer means v1 (10 / 11).
        let mock = Mock::new(&[reply(&[0x01, 0, 0, 0]), reply(&[0x11, 0x00, 55, 1])]);
        let r = run(&mock).unwrap();
        assert_eq!((r.percent, r.charging), (55, true));
        assert!(mock.commands().contains(&vec![0x10, 0x00]));
        // A v1 model that only answers the earbuds query (the single query times out).
        let mock = Mock::new(&[
            reply(&[0x01, 0, 0, 0]),
            None, // 10 00 unanswered
            reply(&[0x11, 0x01, 80, 0, 75, 0]),
            reply(&[0x11, 0x0A, 50, 0]),
        ]);
        let r = run(&mock).unwrap();
        assert_eq!(r.buds.unwrap().case, Some((50, false)));
        assert_eq!(r.percent, 75);
    }
}