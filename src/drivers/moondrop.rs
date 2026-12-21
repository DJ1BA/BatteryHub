//! MOONDROP GM01 Pro headset (35D8:0133, WalkPlay). As the original C++ BatteryHub reads it
//! (GPL-3.0, src/drivers/moondrop.cpp, checked there on hardware; framing from devicePEQ), ported
//! from ferloom's moondrop.rs. On the dongle's consumer-control collection, report 4B, only reads
//! (80) are sent:
//!
//!   4B 80 31 00  ->  4B 80 31 01 LK          LK = 0: no headset linked
//!   4B 80 27 00  ->  4B 80 27 06 .. .. .. .. [8] linked [9] level %
//!
//! On its cable the headset shows one consumer-control collection without a control channel: it is
//! charging, with no level. Not confirmed on hardware here.
//!
//! Answers on its consumer-control collection, which Windows counts as input: see `crate::quiet`
//! and `device::answers_as_input` (ferloom aaafc2d9, #1244). While the opt-in quiet setting is on
//! and the PC is unattended, this device is left alone so its answers do not keep the PC awake.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{HidColl, HidDev};

pub const VID: u16 = 0x35D8;
pub const PID: u16 = 0x0133;
const REPORT: u8 = 0x4B;
const BATTERY: u8 = 0x27;
const LINK: u8 = 0x31;
const REPLY_MS: u64 = 400;

/// The payload of the reply to read `cmd` with at least `len` bytes (report id included). Pure.
pub fn payload(r: &[u8], cmd: u8, len: usize) -> Option<&[u8]> {
    if r.len() < 4 + len || r[..3] != [REPORT, 0x80, cmd] || (r[3] as usize) < len || r.len() < 4 + r[3] as usize {
        return None;
    }
    Some(&r[4..4 + r[3] as usize])
}

enum Reading {
    Level(i32),
    Unlinked,
}

fn read(c: &HidColl) -> Option<Reading> {
    let d = HidDev::open(c)?;
    let ask = |cmd: u8, len: usize| d.ask(&[REPORT, 0x80, cmd, 0x00], REPLY_MS, |r| payload(r, cmd, len).map(<[u8]>::to_vec));
    if ask(LINK, 1).is_some_and(|p| p[0] == 0) {
        return Some(Reading::Unlinked);
    }
    let p = ask(BATTERY, 6)?;
    (p[4] != 0 && p[5] <= 100).then(|| Reading::Level(i32::from(p[5])))
}

pub fn poll(ctx: &mut PollContext) {
    if ctx.is_claimed(VID, PID) {
        return;
    }
    let colls = ctx.find(VID, PID, |c| c.page() == 0x000C && c.usage() == 0x0001);
    if colls.is_empty() {
        return;
    }
    let (control, plain): (Vec<_>, Vec<_>) = colls.iter().partition(|c| c.out_len() >= 4 && c.in_len() >= 10);
    let found = control.iter().find_map(|c| read(c));
    let cable = plain.iter().any(|c| c.iface == 3 && !c.path.to_lowercase().contains("&col"));
    let base = DeviceStatus {
        key: "moondrop:0133".into(),
        name: "MOONDROP GM01 Pro".into(),
        kind: DeviceKind::Headset,
        via: "2.4 GHz receiver".into(),
        hw: Some((VID, PID)),
        grace_sec: 1800,
        ..Default::default()
    };
    let s = match found {
        Some(Reading::Level(percent)) => DeviceStatus { percent, ..base },
        _ if cable => DeviceStatus { via: "USB cable".into(), charging: true, ..base },
        Some(Reading::Unlinked) => DeviceStatus { connected: false, ..base },
        None => {
            ctx.claim(VID, PID); // silent: the app keeps the last level
            return;
        }
    };
    ctx.add(s, VID, PID);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies() {
        let r = [0x4B, 0x80, 0x27, 0x06, 0, 0, 0, 0, 1, 50, 0];
        assert_eq!(payload(&r, BATTERY, 6).map(|p| (p[4], p[5])), Some((1, 50)));
        assert_eq!(payload(&r, LINK, 1), None);
        assert_eq!(payload(&[0x4B, 0x80, 0x27, 0x00], BATTERY, 6), None); // the request
        // A short reply, a wrong command and an out-of-range level are not a battery.
        assert_eq!(payload(&[0x4B, 0x80, 0x27, 0x06, 0, 0], BATTERY, 6), None);
        assert_eq!(payload(&[0x4B, 0x80, 0x31, 0x01, 0], BATTERY, 6), None);
        assert_eq!(payload(&[], BATTERY, 6), None);
    }

    #[test]
    fn the_level_reply_is_range_checked() {
        // linked = 1, level 100 is valid; level 101 is not; linked = 0 is no reading.
        let ok = [0x4B, 0x80, 0x27, 0x06, 0, 0, 0, 0, 1, 100, 0];
        assert_eq!(payload(&ok, BATTERY, 6).map(|p| (p[4], p[5])), Some((1, 100)));
        let hi = [0x4B, 0x80, 0x27, 0x06, 0, 0, 0, 0, 1, 101, 0];
        let p = payload(&hi, BATTERY, 6).unwrap();
        assert!(!(p[4] != 0 && p[5] <= 100));
        let unlinked = [0x4B, 0x80, 0x27, 0x06, 0, 0, 0, 0, 0, 50, 0];
        let p = payload(&unlinked, BATTERY, 6).unwrap();
        assert!(!(p[4] != 0 && p[5] <= 100));
    }
}