//! OPPO / OnePlus / realme "Melody" earbuds: one read-only battery request on their classic serial
//! service `0000079A-D102-11E1-9B23-00025B00A5A5` (Windows names that node "enco link").
//!
//! Ported from ferloom a74262bf (Zhaoyi, pull request #1280, GPL-3.0-or-later). Protocol from
//! Zhaoyi-ya's OppoPodsManager (Control/Brands/Oppo, reversed from the HeyMelody app); checked there
//! on an OPPO Enco Free4. Only this battery read is sent - no audio or ANC control.
//!
//!   frame  AA len 00 00 cmd-lo cmd-hi F0 plen-lo plen-hi payload   (len = 7 + plen, total len + 2)
//!   query  cmd 0106, no payload
//!   reply  cmd 8106, or the battery event (0204 push: [01 ..], 8202: [00 01 ..]): an optional 00
//!          status byte, then a count N, then N pairs (01 left / 02 right / 03 case, percent in
//!          bits 0..6 and bit 7 charging). Some models send four pairs with no component byte:
//!          L, L charging, R, R charging, case, case charging.
//!
//! 0 % means that part is not in place (a bud in the case, an empty case), not a real level, so it is
//! left out rather than shown as empty; an absent case is never shown.
//!
//! The matcher requires the Melody service AND an audio class AND a brand/model name, so a random
//! Bluetooth device is never paged by name alone.
use super::bt_link::{self, Device, Link, Model, Reading, Socket};
use crate::device::{Buds, DeviceKind};
use crate::util::Deadline;

pub(super) const SERVICE: u128 = 0x0000079A_D102_11E1_9B23_00025B00A5A5;

pub(super) const MODEL: Model = Model { matches, read, kind: DeviceKind::Earbuds, thread: "melody session" };

fn matches(d: &Device) -> bool {
    let n = d.name.to_lowercase();
    d.has(SERVICE) && d.audio() && ["oppo", "oneplus", "enco", "realme"].iter().any(|s| n.contains(s))
}

fn frame(cmd: u16, payload: &[u8]) -> Vec<u8> {
    let len = 7 + payload.len();
    let mut f = Vec::with_capacity(len + 2);
    f.extend_from_slice(&[0xAA, len as u8, 0, 0]);
    f.extend_from_slice(&cmd.to_le_bytes());
    f.push(0xF0);
    f.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    f.extend_from_slice(payload);
    f
}

/// One part's level into `buds`; 0 and above 100 are not a level.
fn put(buds: &mut Buds, component: u8, percent: u8, charging: bool) {
    if percent == 0 || percent > 100 {
        return;
    }
    let p = i32::from(percent);
    match component {
        1 => {
            buds.left = p;
            buds.left_charging = charging;
        }
        2 => {
            buds.right = p;
            buds.right_charging = charging;
        }
        3 => buds.case = Some((p, charging)),
        _ => {}
    }
}

/// The three levels of one battery payload. Pure: unit-tested.
pub(super) fn parse(p: &[u8]) -> Option<Buds> {
    let d = if p.len() >= 2 && p[0] == 0 { &p[1..] } else { p };
    let count = usize::from(*d.first()?);
    let mut buds = Buds { left: -1, right: -1, ..Default::default() };
    let pairs = (1..=3).contains(&count) && d.len() == 1 + count * 2 && (0..count).all(|i| (1..=3).contains(&d[1 + i * 2]));
    if pairs {
        let mut seen = [false; 3];
        for i in 0..count {
            let component = d[1 + i * 2];
            if std::mem::replace(&mut seen[(component - 1) as usize], true) {
                return None;
            }
            let raw = d[2 + i * 2];
            put(&mut buds, component, raw & 0x7F, raw & 0x80 != 0);
        }
    } else if count == 4 && d.len() >= 7 && [2, 4, 6].into_iter().all(|i| d[i] <= 1) {
        put(&mut buds, 1, d[1], d[2] != 0);
        put(&mut buds, 2, d[3], d[4] != 0);
        put(&mut buds, 3, d[5], d[6] != 0);
    } else {
        return None;
    }
    (buds.left >= 0 || buds.right >= 0 || buds.case.is_some()).then_some(buds)
}

/// The first whole frame in `buf` that carries a battery payload. Split / coalesced reads are handled
/// by the caller re-scanning the growing buffer; a false 0xAA header or a truncated frame is skipped.
fn find(buf: &[u8]) -> Option<Buds> {
    let mut at = 0;
    while at + 9 <= buf.len() {
        if buf[at] != 0xAA {
            at += 1;
            continue;
        }
        let len = usize::from(buf[at + 1]) + 2;
        if len < 9 || at + len > buf.len() {
            at += 1;
            continue;
        }
        let cmd = u16::from_le_bytes([buf[at + 4], buf[at + 5]]);
        let plen = usize::from(u16::from_le_bytes([buf[at + 7], buf[at + 8]]));
        if buf[at + 2..at + 4] != [0, 0] || buf[at + 6] != 0xF0 || plen + 9 != len {
            at += 1;
            continue;
        }
        let payload = &buf[at + 9..at + len];
        let battery = match (cmd, payload) {
            (0x8106, _) => Some(payload),
            (0x0204, [0x01, rest @ ..]) => Some(rest),
            (0x8202, [0x00, 0x01, rest @ ..]) => Some(rest),
            _ => None,
        };
        if let Some(b) = battery.and_then(parse) {
            return Some(b);
        }
        at += len;
    }
    None
}

fn session<L: Link>(socket: &L, end: &Deadline) -> Option<Reading> {
    if !socket.send(&frame(0x0106, &[])) {
        return None;
    }
    bt_link::read_until(socket, end, find).and_then(Reading::earbuds)
}

fn read(d: &Device, end: &Deadline) -> Option<Reading> {
    let socket = Socket::connect(d.addr, SERVICE, end.left_ms())?;
    session(&socket, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    #[test]
    fn the_query_is_a_whole_frame() {
        assert_eq!(frame(0x0106, &[]), [0xAA, 0x07, 0x00, 0x00, 0x06, 0x01, 0xF0, 0x00, 0x00]);
    }

    #[test]
    fn pairs_with_the_charging_bit() {
        let b = parse(&[0x00, 0x03, 0x01, 0xD0, 0x02, 0x4B, 0x03, 0x28]).unwrap();
        assert_eq!((b.left, b.left_charging), (80, true));
        assert_eq!((b.right, b.right_charging), (75, false));
        assert_eq!(b.case, Some((40, false)));
    }

    #[test]
    fn a_part_out_of_place_is_not_zero_percent() {
        let b = parse(&[0x00, 0x02, 0x01, 0x00, 0x02, 0x55]).unwrap();
        assert_eq!(b.left, -1);
        assert_eq!(b.right, 85);
        assert_eq!(b.case, None);
    }

    #[test]
    fn four_fixed_pairs() {
        let b = parse(&[0x00, 0x04, 0x50, 0x01, 0x4B, 0x00, 0x28, 0x00]).unwrap();
        assert_eq!((b.left, b.left_charging), (80, true));
        assert_eq!((b.right, b.right_charging), (75, false));
        assert_eq!(b.case, Some((40, false)));
    }

    #[test]
    fn the_query_reply_is_read_from_its_frame() {
        let mut f = frame(0x8106, &[0x00, 0x02, 0x01, 0x50, 0x02, 0x4B]);
        f.extend_from_slice(&[0x99, 0x99]);
        let b = find(&f).unwrap();
        assert_eq!((b.left, b.right), (80, 75));
    }

    #[test]
    fn the_push_event_carries_the_battery_at_once() {
        let f = frame(0x0204, &[0x01, 0x00, 0x02, 0x01, 0x50, 0x02, 0x4B]);
        assert_eq!(find(&f).unwrap().right, 75);
        let g = frame(0x8202, &[0x00, 0x01, 0x00, 0x02, 0x01, 0x50, 0x02, 0x4B]);
        assert_eq!(find(&g).unwrap().right, 75);
    }

    #[test]
    fn the_enco_free4_frame() {
        // An OPPO Enco Free4's reply as read over its "enco link" node: two parts, no case.
        let f: [u8; 15] = [0xAA, 0x0D, 0x00, 0x00, 0x06, 0x81, 0xF0, 0x06, 0x00, 0x00, 0x02, 0x01, 0x64, 0x02, 0x64];
        let b = find(&f).unwrap();
        assert_eq!((b.left, b.right), (100, 100));
        assert_eq!((b.left_charging, b.right_charging), (false, false));
        assert_eq!(b.case, None);
    }

    #[test]
    fn false_headers_truncated_and_out_of_bounds_frames_are_skipped() {
        // A stray 0xAA with a bad length, then a good frame coalesced after it.
        let good = frame(0x8106, &[0x00, 0x02, 0x01, 0x50, 0x02, 0x4B]);
        let mut stream = vec![0xAA, 0xFF, 0x00, 0x00];
        stream.extend_from_slice(&good);
        assert_eq!(find(&stream).unwrap().left, 80);
        // A truncated frame (declared length beyond the buffer) is not parsed.
        assert!(find(&good[..good.len() - 1]).is_none());
        assert!(find(&[]).is_none());
        assert!(find(&[0xAA, 0x07]).is_none());
        // A malformed count or component cannot be reinterpreted as a level or charge flag.
        assert!(parse(&[0x00, 0x01, 0x07, 0x50]).is_none());
        assert!(parse(&[0x00, 0x01, 0x01, 0x7F]).is_none()); // 127 > 100
        assert!(parse(&[0x00, 0x08, 0x01, 0x50]).is_none());
        assert!(parse(&[0x00, 0x02, 0x01, 0x50, 0x01, 0xD0]).is_none());
        let mut bad = good.clone();
        bad[7] += 1;
        assert!(find(&bad).is_none());
        let mut bad = good.clone();
        bad[6] = 0;
        assert!(find(&bad).is_none());
        assert!(parse(&[0x00]).is_none());
    }

    struct Mock {
        replies: RefCell<VecDeque<Vec<u8>>>,
        sent: RefCell<Vec<Vec<u8>>>,
    }
    impl Link for Mock {
        fn send(&self, data: &[u8]) -> bool {
            self.sent.borrow_mut().push(data.to_vec());
            true
        }
        fn recv(&self, _ms: u32) -> Option<Vec<u8>> {
            self.replies.borrow_mut().pop_front()
        }
    }

    #[test]
    fn split_and_coalesced_rfcomm_reads_reassemble() {
        let f = frame(0x8106, &[0x00, 0x02, 0x01, 0x50, 0x02, 0x4B]);
        // The frame arrives in three chunks, with a noise byte before it.
        let mock = Mock {
            replies: RefCell::new(vec![vec![0x99], f[..5].to_vec(), f[5..].to_vec()].into_iter().collect()),
            sent: RefCell::new(Vec::new()),
        };
        let r = session(&mock, &Deadline::in_ms(60_000)).unwrap();
        assert_eq!(r.buds.unwrap().left, 80);
        assert_eq!(mock.sent.borrow()[0], frame(0x0106, &[]));
        // Two frames coalesced in one read: the first battery frame wins.
        let mut two = f.clone();
        two.extend_from_slice(&frame(0x8106, &[0x00, 0x01, 0x02, 0x32]));
        let mock = Mock { replies: RefCell::new(vec![two].into_iter().collect()), sent: RefCell::new(Vec::new()) };
        assert_eq!(session(&mock, &Deadline::in_ms(60_000)).unwrap().buds.unwrap().left, 80);
    }

    #[test]
    fn matcher_requires_the_service_and_a_model_name() {
        let mut d = Device { name: "OPPO Enco Free4".into(), class: 0x00240414, ..Default::default() };
        assert!(!matches(&d)); // no Melody service yet
        d.services.push(SERVICE);
        assert!(matches(&d));
        // A name alone (no service) never matches; a non-audio class is rejected.
        let by_name = Device { name: "OnePlus Buds".into(), class: 0x00240414, ..Default::default() };
        assert!(!matches(&by_name));
        let pad = Device { name: "OPPO Enco".into(), class: 0x002508, services: vec![SERVICE], ..Default::default() };
        assert!(!matches(&pad));
        // An unrelated audio device with the service but no brand name is not paged.
        let other = Device { name: "Some Speaker".into(), class: 0x00240414, services: vec![SERVICE], ..Default::default() };
        assert!(!matches(&other));
    }
}
