//! Lenovo Legion Go detachable controllers (VID 17EF, PID 61EB-61EE).
//!
//! Ported from ferloom c17bdb86 (José Castillo, pull request #1274, GPL-3.0-or-later). Over USB
//! (its own cable, the charging grip, or docked to the tablet) each controller pushes a status
//! report on its vendor collection: usage page FFA0, usage 0003, interface 2, input report 04 with
//! byte 2 = 74 at about 40 Hz. Nothing is ever sent - the driver only listens.
//!
//!   04 3C 74 MM 00 LL LS RL RS MO ?? ?? A1 A2 ...
//!   04     report ID
//!   3C     status frame marker (19 on older firmware, not checked)
//!   74     status sub-type
//!   LL LS  left level (0..100) and state
//!   RL RS  right level and state
//!   MO     input mode (0 XInput, 1 DInput, 2 FPS)
//!   A1 A2  attachment: 02 attached, 03 detached
//!
//! States: 01 on battery, 03 charging, 04 docked/charging, 00 with 0 % asleep. The same interface
//! pushes other 04 reports (byte 2 = 10, 03 or 0F) whose battery bytes read zero; a plugin that did
//! not filter them showed a wrong level one time in five to ten reads, so they are rejected here.
//!
//! `04` (docked) is not proven to mean *active* charging, and the driver has not been run on a
//! physical Legion Go here, so `charge_reported` stays false: the level and link are shown, but the
//! charging rule is never driven from this driver until a confirmed charge state is available.
//!
//! Two physical sets (and several HID collections of one controller) are kept apart by the PnP
//! container id, so the side key is stable per physical controller, not per PID. The generic
//! battery driver is blocked for these PIDs by the claim, so it cannot add a second copy.
//!
//! Protocol from HHD (GPL-3.0, github.com/hhd-dev/hhd), InputPlumber (GPL-3.0,
//! github.com/ShadowBlip/InputPlumber, src/drivers/lego/hid_report.rs), and the layout confirmed on
//! hardware by Controller Battery for Decky (github.com/tobipjuk/decky-controller-battery).
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::drivers::sdi;
use crate::hid::{HidColl, HidDev};
use crate::util::{Deadline, fnv1a, hex4};

const VID: u16 = 0x17EF;
/// The controller's USB modes: gen 1 with 2025 firmware, and the Legion Go 2.
const PIDS: [u16; 4] = [0x61EB, 0x61EC, 0x61ED, 0x61EE];
/// The status input report and its sub-type byte.
const REPORT: u8 = 0x04;
const STATUS_SUB: u8 = 0x74;
/// The controllers push a frame at about 40 Hz; a few hundred milliseconds is plenty.
const LISTEN_MS: u64 = 400;
const ON_BATTERY: u8 = 0x01;
const CHARGING: u8 = 0x03;
const DOCKED: u8 = 0x04;

/// One side's reading: level in percent, and the state byte.
pub type Side = Option<(i32, u8)>;

/// Decodes one input report (report ID included): (left, right), each level and state. A side that
/// is asleep (state 00 with 0 %) or reports an impossible level / unknown state comes back as
/// `None`, so only the sides actually present are reported. Pure: unit-tested.
pub fn decode(r: &[u8]) -> Option<(Side, Side)> {
    // Other 04 reports share the interface and carry zeroed battery bytes.
    if r.len() < 9 || r[0] != REPORT || r[2] != STATUS_SUB {
        return None;
    }
    let side = |level: u8, state: u8| -> Side {
        if level > 100 || !matches!(state, ON_BATTERY | CHARGING | DOCKED) { None } else { Some((level as i32, state)) }
    };
    let left = side(r[5], r[6]);
    let right = side(r[7], r[8]);
    if left.is_none() && right.is_none() { None } else { Some((left, right)) }
}

/// The vendor collection that carries the status report: FFA0:0003 on interface 2.
fn is_status_collection(c: &HidColl) -> bool {
    c.iface == 2 && c.page() == 0xFFA0 && c.usage() == 0x0003 && c.in_len() >= 9
}

/// The name for one side of the controller.
pub fn side_name(side: &str) -> &'static str {
    match side {
        "left" => "Legion Go controller (left)",
        _ => "Legion Go controller (right)",
    }
}

/// The stable per-physical-controller key part: the PnP container id when Windows gives one (it
/// survives replugs and distinguishes two sets that share a PID), else the interface path.
fn container_key(c: &HidColl) -> u32 {
    fnv1a(&sdi::container_of_interface(&c.path).unwrap_or_else(|| c.path.clone()))
}

fn status(pid: u16, ck: u32, side: &str, level: i32, state: u8) -> DeviceStatus {
    let charging = matches!(state, CHARGING | DOCKED);
    DeviceStatus {
        key: format!("legion-go:{}:{ck:08x}:{side}", hex4(pid)),
        name: side_name(side).to_string(),
        kind: DeviceKind::Gamepad,
        percent: level,
        charging,
        // Not proven active charging (especially docked 04), and not hardware-verified here: the
        // charging rule must not fire from this driver. See the module note.
        charge_reported: false,
        via: if charging { "USB cable, charging" } else { "USB cable" }.to_string(),
        hw: Some((VID, pid)),
        // The controller keeps being enumerated when it sleeps, so do not leave a stale entry behind.
        grace_sec: 300,
        ..Default::default()
    }
}

/// Polls every known PID, listens briefly on each physical controller's vendor collection and
/// reports each side that sent a reading. One collection per container is read (several HID
/// collections of one controller share a container and must not double the row).
pub fn poll(ctx: &mut PollContext) {
    for pid in PIDS {
        if ctx.is_claimed(VID, pid) {
            continue;
        }
        let colls = ctx.find(VID, pid, is_status_collection);
        let mut seen: Vec<u32> = Vec::new();
        for coll in colls {
            let ck = container_key(&coll);
            if seen.contains(&ck) {
                continue; // another collection of the same physical controller
            }
            seen.push(ck);
            let Some(dev) = HidDev::open_read_only(&coll) else { continue };
            let end = Deadline::in_ms(LISTEN_MS);
            let mut reading = None;
            while !end.passed() {
                if let Some(found) = dev.read(end.left_ms()).and_then(|r| decode(&r)) {
                    // The last decodable frame wins: within the window the level does not change.
                    reading = Some(found);
                }
            }
            let Some((left, right)) = reading else { continue };
            if let Some((level, state)) = left {
                ctx.add(status(pid, ck, "left", level, state), VID, pid);
            }
            if let Some((level, state)) = right {
                ctx.add(status(pid, ck, "right", level, state), VID, pid);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_frame_with_both_sides_charging() {
        // Frame captured by InputPlumber with both controllers docked and charging.
        let frame = [0x04, 0x3C, 0x74, 0x01, 0x00, 0x64, 0x04, 0x63, 0x04, 0x01, 0x01, 0x01, 0x02, 0x02];
        assert_eq!(decode(&frame), Some((Some((100, 0x04)), Some((99, 0x04)))));
    }

    #[test]
    fn decodes_a_frame_on_battery() {
        let frame = [0x04, 0x3C, 0x74, 0x01, 0x00, 0x50, 0x01, 0x4B, 0x01, 1, 1, 1, 2, 2];
        assert_eq!(decode(&frame), Some((Some((80, 0x01)), Some((75, 0x01)))));
    }

    #[test]
    fn rejects_the_other_04_reports() {
        // Byte 2 = 0x10 / 0x03 / 0x0F carry zeroed battery bytes and must not be read as "0 %".
        assert_eq!(decode(&[0x04, 0x3C, 0x10, 0x01, 0x00, 0, 0, 0, 0, 1, 0, 1, 2, 2]), None);
        assert_eq!(decode(&[0x04, 0x3C, 0x03, 0x01, 0x00, 0, 0, 0, 0, 1, 0, 1, 2, 2]), None);
        assert_eq!(decode(&[0x04, 0x3C, 0x0F, 0x01, 0x00, 0, 0, 0, 0, 1, 0, 1, 2, 2]), None);
        // A different report id is not the status frame.
        assert_eq!(decode(&[0x05, 0x3C, 0x74, 0x01, 0x00, 0x64, 0x04, 0x63, 0x04, 1, 1, 1, 2, 2]), None);
    }

    #[test]
    fn treats_a_sleeping_side_as_absent() {
        // State 00 with 0 %: the side is asleep, there is no reading.
        let frame = [0x04, 0x3C, 0x74, 0x01, 0x00, 0x00, 0x00, 0x4B, 0x01, 1, 1, 1, 2, 2];
        assert_eq!(decode(&frame), Some((None, Some((75, 0x01)))));
        // Both asleep: nothing to report.
        let both = [0x04, 0x3C, 0x74, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 1, 1, 1, 2, 2];
        assert_eq!(decode(&both), None);
    }

    #[test]
    fn rejects_a_truncated_report() {
        assert_eq!(decode(&[0x04, 0x3C, 0x74, 0x01, 0x00, 0x64]), None);
        assert_eq!(decode(&[]), None);
    }

    #[test]
    fn rejects_an_impossible_level_or_unknown_state() {
        let frame = [0x04, 0x3C, 0x74, 0x01, 0x00, 0xFF, 0x01, 0x4B, 0x01, 1, 1, 1, 2, 2];
        assert_eq!(decode(&frame), Some((None, Some((75, 0x01)))));
        // An unknown state byte is not a confirmed reading.
        let odd = [0x04, 0x3C, 0x74, 0x01, 0x00, 0x50, 0x07, 0x4B, 0x01, 1, 1, 1, 2, 2];
        assert_eq!(decode(&odd), Some((None, Some((75, 0x01)))));
    }

    #[test]
    fn sides_keep_distinct_stable_keys_and_never_drive_the_rule() {
        use crate::charge_sleep::Charge;
        // Two physical sets share a PID but differ by container: their side keys must differ.
        let a_left = status(0x61EB, 0x1111_1111, "left", 80, ON_BATTERY);
        let b_left = status(0x61EB, 0x2222_2222, "left", 80, ON_BATTERY);
        assert_ne!(a_left.key, b_left.key);
        // Left and right of one set are distinct; the key is stable for the same container.
        let a_right = status(0x61EB, 0x1111_1111, "right", 75, CHARGING);
        assert_ne!(a_left.key, a_right.key);
        assert_eq!(a_left.key, status(0x61EB, 0x1111_1111, "left", 80, ON_BATTERY).key);
        // Docked / charging shows the link and a charging hint, but charge_reported stays false, so
        // the quick-sleep rule never fires from this unverified driver.
        assert!(a_right.charging);
        assert!(!a_right.charge_reported);
        assert_eq!(Charge::from_reading(&a_right), Charge::Unknown);
        assert_eq!(Charge::from_reading(&a_left), Charge::Unknown);
        assert_eq!(a_left.via, "USB cable");
        assert_eq!(a_right.via, "USB cable, charging");
    }

    #[test]
    fn only_the_documented_vendor_collection_is_read() {
        let mut c = HidColl { vid: VID, pid: 0x61EB, iface: 2, input_len: 64, ..Default::default() };
        c.usage_page = 0xFFA0;
        c.usage_id = 0x0003;
        assert!(is_status_collection(&c));
        // A standard gamepad collection or another vendor page is not the status collection.
        c.usage_page = 0x0001;
        c.usage_id = 0x0005;
        assert!(!is_status_collection(&c));
        c.usage_page = 0xFFA0;
        c.usage_id = 0x0003;
        c.iface = 0;
        assert!(!is_status_collection(&c));
    }
}