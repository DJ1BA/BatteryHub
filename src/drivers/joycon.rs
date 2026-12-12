//! Nintendo Joy-Con (L `057E:2006`, R `057E:2007`) and Switch Pro Controller (`057E:2009`) over
//! Bluetooth. The ids are the ones the Linux hid-nintendo driver uses; the battery field is
//! documented in dekuNukem/Nintendo_Switch_Reverse_Engineering (bluetooth_hid_notes.md):
//!
//!   standard input report 0x30 (full mode, pushed @60 Hz) / 0x31 (NFC/IR mode), byte 0 = id:
//!   byte 2 high nibble = battery: 8=full, 6=medium, 4=low, 2=critical, 0=empty; the nibble's
//!   LSB (bit 4 of byte 2) = charging. So level = (nibble >> 1) * 25 %, charging = nibble & 1.
//!
//! Nothing is sent: the reports are pushed by the controller, the collection is opened read-only
//! and only the battery nibble is decoded (no button / stick / IMU data is kept). The controller
//! must already be paired in Windows Bluetooth settings. Over USB the Pro Controller uses a
//! different path and is not handled here.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{HidColl, HidDev};
use crate::util::{Deadline, hex4};

const VID: u16 = 0x057E;
/// (pid, name)
const DEVICES: [(u16, &str); 3] = [(0x2006, "Joy-Con (L)"), (0x2007, "Joy-Con (R)"), (0x2009, "Switch Pro Controller")];
/// The controller pushes at 60 Hz; a short listen always catches one.
const LISTEN_MS: u64 = 800;
const MAX_READS: usize = 32;

/// `(percent, charging)` from a standard input report, if it carries the battery field.
pub fn decode(r: &[u8]) -> Option<(i32, bool)> {
    if r.len() < 3 || !matches!(r[0], 0x21 | 0x30 | 0x31) {
        return None;
    }
    let nibble = r[2] >> 4;
    Some((((nibble >> 1) as i32) * 25, nibble & 1 != 0))
}

fn listen(c: &HidColl) -> Option<(i32, bool)> {
    let d = HidDev::open_read_only(c)?;
    let end = Deadline::in_ms(LISTEN_MS);
    for _ in 0..MAX_READS {
        if end.passed() {
            break;
        }
        match d.read(end.left_ms()) {
            Some(r) => {
                if let Some(v) = decode(&r) {
                    return Some(v);
                }
            }
            None => break,
        }
    }
    None
}

pub fn poll(ctx: &mut PollContext) {
    for (pid, name) in DEVICES {
        if ctx.is_claimed(VID, pid) || crate::device::is_ignored(VID, pid) {
            continue;
        }
        // The Bluetooth HID input collection (gamepad); only its input reports are read.
        let colls = ctx.find(VID, pid, |c| c.in_len() >= 13);
        if colls.is_empty() {
            continue;
        }
        let Some((percent, charging)) = colls.iter().find_map(listen) else {
            // Paired but silent (asleep / out of range): do not claim, so a later poll retries.
            continue;
        };
        ctx.add(
            DeviceStatus {
                key: format!("joycon:{}", hex4(pid).to_lowercase()),
                name: name.into(),
                kind: DeviceKind::Gamepad,
                via: "Bluetooth".into(),
                hw: Some((VID, pid)),
                grace_sec: 300,
                percent,
                charging,
                charge_reported: true,
                ..Default::default()
            },
            VID,
            pid,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(id: u8, battery_byte: u8) -> Vec<u8> {
        let mut r = vec![0u8; 13];
        r[0] = id;
        r[2] = battery_byte;
        r
    }

    #[test]
    fn battery_steps_and_charging() {
        // High nibble: 8=full, 6=medium, 4=low, 2=critical, 0=empty; nibble LSB = charging.
        assert_eq!(decode(&report(0x30, 0x80)), Some((100, false)));
        assert_eq!(decode(&report(0x30, 0x60)), Some((75, false)));
        assert_eq!(decode(&report(0x30, 0x40)), Some((50, false)));
        assert_eq!(decode(&report(0x30, 0x20)), Some((25, false)));
        assert_eq!(decode(&report(0x30, 0x00)), Some((0, false)));
        assert_eq!(decode(&report(0x30, 0x90)), Some((100, true))); // full + charging
        assert_eq!(decode(&report(0x30, 0x50)), Some((50, true))); // low + charging
        // The low nibble (connection info) does not affect the level.
        assert_eq!(decode(&report(0x30, 0x81)), Some((100, false)));
        assert_eq!(decode(&report(0x31, 0x60)), Some((75, false)));
        assert_eq!(decode(&report(0x21, 0x40)), Some((50, false)));
    }

    #[test]
    fn other_reports_are_ignored() {
        assert_eq!(decode(&report(0x3F, 0x80)), None); // the simple button report has no battery
        assert_eq!(decode(&report(0x30, 0x80)[..2]), None);
        assert_eq!(decode(&[]), None);
    }
}
