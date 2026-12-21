//! HUAWEI FreeBuds 6 only: a read-only Bluetooth Classic RFCOMM (SPP) battery query.
//!
//! Ported from krisgfx9 5b97b2fe (qonty27, GPL-3.0-or-later). Protocol reference:
//! https://mmk.pw/en/posts/freebuds-4i-proto/ ; the battery query and response format were verified
//! there on HUAWEI FreeBuds 6. Only this battery read is sent - no audio or ANC control.
//!
//!   frame  5A len-hi len-lo 00 01 command TLV... crc-hi crc-lo   (total = len + 5)
//!   query  5A 00 09 00 01 08 01 00 02 00 03 00 00 + CRC16
//!   reply  command 08 (or 27): TLV type 2 len 3 = left/right/case levels (1..100, else absent),
//!          TLV type 3 len 3 = left/right/case charging (== 1). CRC16 (CCITT, poly 1021, init 0).
//!
//! The matcher is the exact model name ("HUAWEI FreeBuds 6" / "FreeBuds 6") AND the SPP service, so
//! FreeBuds 6i / 6 SE / Pro 6 / 5 and other Huawei or SPP devices are never paged. A level of 0 or
//! above 100 is absent, not 0 %; an absent case is never shown.
use super::bt_link::{self, Device, Link, Model, Reading, Socket};
use crate::device::{Buds, DeviceKind};
use crate::util::Deadline;

pub(super) const SERVICE: u128 = 0x00001101_0000_1000_8000_00805F9B34FB;

pub(super) const MODEL: Model = Model { matches, read, kind: DeviceKind::Earbuds, thread: "freebuds session" };

fn matches(d: &Device) -> bool {
    let n = d.name.to_lowercase();
    d.has(SERVICE) && (n == "huawei freebuds 6" || n == "freebuds 6")
}

/// CRC-16/CCITT-FALSE style as the protocol uses it: init 0, poly 0x1021, no reflection. Pure.
fn crc(p: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in p {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

/// The 14-byte read-only battery query with its trailing CRC.
fn query() -> [u8; 14] {
    let mut q = [0x5a, 0, 9, 0, 1, 8, 1, 0, 2, 0, 3, 0, 0, 0];
    let c = crc(&q[..12]);
    q[12] = (c >> 8) as u8;
    q[13] = c as u8;
    q
}

/// Parses one whole frame (header, length, CRC and TLV bounds all checked). Pure: unit-tested.
fn parse_frame(p: &[u8]) -> Option<(Buds, bool)> {
    let n = p.len();
    if n < 8 || p[0] != 0x5a || p[3] != 0 || p[4] != 1 || (p[5] != 8 && p[5] != 0x27) {
        return None;
    }
    if ((usize::from(p[1]) << 8) | usize::from(p[2])) + 5 != n {
        return None;
    }
    if crc(&p[..n - 2]) != (u16::from(p[n - 2]) << 8) | u16::from(p[n - 1]) {
        return None;
    }
    let mut level = [-1i32; 3];
    let mut charging = [false; 3];
    let mut split = false;
    let mut charge_reported = false;
    let mut i = 6;
    while i < n - 2 {
        if n - 2 - i < 2 {
            return None;
        }
        let (ty, len) = (usize::from(p[i]), usize::from(p[i + 1]));
        i += 2;
        if len > n - 2 - i {
            return None;
        }
        if ty == 2 && len == 3 {
            if split { return None; }
            split = true;
            for j in 0..3 {
                level[j] = if (1..=100).contains(&p[i + j]) { i32::from(p[i + j]) } else { -1 };
            }
        }
        if ty == 3 && len == 3 {
            if charge_reported || p[i..i + 3].iter().any(|&v| v > 1) { return None; }
            charge_reported = true;
            for j in 0..3 {
                charging[j] = p[i + j] == 1;
            }
        }
        i += len;
    }
    if !split || (level[0] < 0 && level[1] < 0 && level[2] < 0) {
        return None;
    }
    Some((Buds {
        left: level[0],
        right: level[1],
        left_charging: charging[0],
        right_charging: charging[1],
        case: (level[2] >= 0).then_some((level[2], charging[2])),
    }, charge_reported))
}

/// The first whole battery frame in `buf`; a false 0x5a header or a partial frame is skipped.
fn find_battery(buf: &[u8]) -> Option<(Buds, bool)> {
    let n = buf.len();
    for i in 0..n.saturating_sub(7) {
        if buf[i] != 0x5a {
            continue;
        }
        let size = ((usize::from(buf[i + 1]) << 8) | usize::from(buf[i + 2])) + 5;
        if size < 8 || size > 4096 || size > n - i {
            continue;
        }
        if let Some(b) = parse_frame(&buf[i..i + size]) {
            return Some(b);
        }
    }
    None
}

fn session<L: Link>(socket: &L, end: &Deadline) -> Option<Reading> {
    if !socket.send(&query()) {
        return None;
    }
    let (buds, charge_reported) = bt_link::read_until(socket, end, find_battery)?;
    let mut reading = Reading::earbuds(buds)?;
    reading.charge_reported = charge_reported;
    Some(reading)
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

    /// A battery frame: command, left/right/case levels, then a charging TLV (right + case charging).
    fn frame(command: u8, left: u8, right: u8, box_: u8) -> Vec<u8> {
        let mut p = vec![0x5a, 0, 13, 0, 1, command, 2, 3, left, right, box_, 3, 3, 0, 1, 1, 0, 0];
        let c = crc(&p[..p.len() - 2]);
        let n = p.len();
        p[n - 2] = (c >> 8) as u8;
        p[n - 1] = c as u8;
        p
    }

    #[test]
    fn crc_and_query_match_the_reference() {
        assert_eq!(crc(b"123456789"), 0x31c3);
        let q = query();
        assert_eq!(q.len(), 14);
        assert_eq!(q[2], 9);
        assert_eq!(q[5], 8);
        assert_eq!(crc(&q[..12]), (u16::from(q[12]) << 8) | u16::from(q[13]));
    }

    #[test]
    fn matches_only_the_exact_model() {
        let mut d = Device { name: "HUAWEI FreeBuds 6".into(), ..Default::default() };
        assert!(!matches(&d)); // no SPP service yet
        d.services.push(SERVICE);
        assert!(matches(&d));
        assert!(matches(&Device { name: "FreeBuds 6".into(), services: vec![SERVICE], ..Default::default() }));
        for bad in ["HUAWEI FreeBuds 6i", "FreeBuds Pro 6", "HUAWEI FreeBuds 6 SE", "FreeBuds 6 - Work", "My FreeBuds 6", "HUAWEI FreeBuds 5"] {
            assert!(!matches(&Device { name: bad.into(), services: vec![SERVICE], ..Default::default() }), "{bad}");
        }
        // The right name without the SPP service is not paged.
        assert!(!matches(&Device { name: "HUAWEI FreeBuds 6".into(), ..Default::default() }));
    }

    #[test]
    fn reads_levels_and_charging_per_component() {
        let (b, confirmed) = find_battery(&frame(8, 90, 80, 65)).unwrap();
        assert!(confirmed);
        assert_eq!((b.left, b.right, b.case), (90, 80, Some((65, true))));
        assert!(!b.left_charging && b.right_charging);
        // Command 0x27 is also a battery reply; 0 and 255 are absent, 100 is valid.
        let (b, _) = find_battery(&frame(0x27, 0, 255, 100)).unwrap();
        assert_eq!((b.left, b.right, b.case), (-1, -1, Some((100, true))));
        // An absent case is not shown.
        let (b, _) = find_battery(&frame(8, 90, 80, 0)).unwrap();
        assert_eq!(b.case, None);
        assert_eq!(b.left, 90);
        // All absent: no reading.
        assert!(find_battery(&frame(8, 0, 0, 0)).is_none());
        // Out-of-range case level is absent, the rest stays.
        let (b, _) = find_battery(&frame(8, 90, 80, 101)).unwrap();
        assert_eq!(b.case, None);
        assert_eq!(b.left, 90);
    }

    #[test]
    fn rejects_bad_crc_length_command_and_tlv() {
        let mut f = frame(8, 90, 80, 65);
        // Truncated frame.
        assert!(find_battery(&f[..f.len() - 1]).is_none());
        // Corrupt CRC.
        let n = f.len();
        f[n - 1] ^= 1;
        assert!(find_battery(&f).is_none());
        f[n - 1] ^= 1;
        // Wrong command (9).
        assert!(find_battery(&frame(9, 90, 80, 65)).is_none());
        // Malformed TLV length with a recomputed (valid) CRC.
        let mut bad = frame(8, 90, 80, 65);
        bad[7] = 4;
        let c = crc(&bad[..bad.len() - 2]);
        let n = bad.len();
        bad[n - 2] = (c >> 8) as u8;
        bad[n - 1] = c as u8;
        assert!(find_battery(&bad).is_none());
        assert!(find_battery(&[]).is_none());
        assert!(find_battery(&[0x5a, 0, 13]).is_none());
    }

    #[test]
    fn split_coalesced_and_noise_prefix_reassemble() {
        let f = frame(0x27, 0, 255, 100);
        // A false 0x5a header and noise before the real frame, coalesced in one read.
        let mut stream = vec![0x99, 0x5a, 0xff, 0xff];
        stream.extend_from_slice(&f);
        let (b, _) = find_battery(&stream).unwrap();
        assert_eq!(b.case, Some((100, true)));
        // The frame split across two reads is reassembled by read_until.
        struct Mock {
            replies: RefCell<VecDeque<Vec<u8>>>,
        }
        impl Link for Mock {
            fn send(&self, _: &[u8]) -> bool {
                true
            }
            fn recv(&self, _: u32) -> Option<Vec<u8>> {
                self.replies.borrow_mut().pop_front()
            }
        }
        let g = frame(8, 90, 80, 65);
        let mock = Mock { replies: RefCell::new(vec![g[..6].to_vec(), g[6..].to_vec()].into_iter().collect()) };
        let r = session(&mock, &Deadline::in_ms(60_000)).unwrap();
        assert_eq!(r.buds.unwrap().left, 90);
    }

    #[test]
    fn a_level_without_a_charge_tlv_is_not_a_confirmed_removal() {
        let mut f = frame(8, 90, 80, 65);
        f.drain(11..16);
        f[2] -= 5;
        let n = f.len();
        let c = crc(&f[..n - 2]);
        f[n - 2..].copy_from_slice(&c.to_be_bytes());
        let (buds, confirmed) = find_battery(&f).unwrap();
        assert_eq!(buds.left, 90);
        assert!(!confirmed);
    }
}
