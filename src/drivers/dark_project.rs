//! Dark Project HS5 V2 headset on its 2.4 GHz USB receiver (10D6:B011, product string "DP-HS-1015").
//!
//! Ported from krisgfx9 fa42f079 (dnstkrv, GPL-3.0-or-later), tested there on hardware. The receiver
//! answers the same read-only `55 65 01` battery query the ATK N9 V2 / MCHOSE dongles use, on the
//! FF90:0001 collection (64/64), but its reply echoes the request index and carries the level in the
//! fourth byte: `55 65 01 LL` (e.g. `55 65 01 1C` at 28 %). No charging flag was observed.
//!
//!   request  55 65 01 00 ...
//!   reply    55 65 01 LL ...   LL = level 1..100; byte 2 echoes the request index 01
//!            55 0A ...         headset off
//!
//! Only this read is sent. The receiver stays enumerated when the headset is off and stops answering
//! the query; the row then shows disconnected (the app's history keeps the last known level). The
//! product string is required: 10D6:B011 also ships as the Havit H2039BG, and other Actions 10D6
//! dongles (4801/4802) accept `55 65` but never reply, so they are never matched here.
//!
//! The upstream patch also adds a "show last battery offline" tray feature; that broader UI change is
//! not ported - BatteryHub already keeps the last known level of an offline device in its history.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{HidDev, product_string};

const VID: u16 = 0x10D6;
const PID: u16 = 0xB011;
const PRODUCT: &str = "DP-HS-1015";
const REQUEST: [u8; 3] = [0x55, 0x65, 0x01];
const REPLY_MS: u64 = 1000;

/// The level in a reply (report id included): the index byte must echo 01 and the level be 1..100.
/// The full 64-byte collection report is required; a short or different frame is not a battery.
pub fn parse(r: &[u8]) -> Option<i32> {
    (r.len() == 64 && r[..3] == REQUEST && (1..=100).contains(&r[3])).then(|| r[3] as i32)
}

pub fn poll(ctx: &mut PollContext) {
    if ctx.is_claimed(VID, PID) {
        return;
    }
    let colls = ctx.find(VID, PID, |c| c.page() == 0xFF90 && c.usage() == 0x0001 && c.in_len() == 64 && c.out_len() == 64);
    // Only the DP-HS-1015 receiver speaks this reply; a Havit dongle on the same PID is left alone.
    let Some(c) = colls.iter().find(|c| product_string(c) == PRODUCT) else { return };
    let base = DeviceStatus {
        key: "darkproject:hs5v2".into(),
        name: PRODUCT.into(),
        kind: DeviceKind::Headset,
        via: "2.4 GHz receiver".into(),
        hw: Some((VID, PID)),
        grace_sec: 600,
        ..Default::default()
    };
    let s = match HidDev::open(c).and_then(|d| d.ask(&REQUEST, REPLY_MS, parse)) {
        Some(percent) => DeviceStatus { percent, ..base },
        None => DeviceStatus { connected: false, ..base },
    };
    ctx.add(s, VID, PID);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(level: u8) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[..4].copy_from_slice(&[0x55, 0x65, 0x01, level]);
        r
    }

    #[test]
    fn reads_the_level_after_the_echoed_index() {
        assert_eq!(parse(&reply(0x1C)), Some(28));
        assert_eq!(parse(&reply(1)), Some(1));
        assert_eq!(parse(&reply(100)), Some(100));
    }

    #[test]
    fn rejects_off_invalid_and_foreign_frames() {
        // Headset off (55 0A) is not a battery.
        let mut off = vec![0u8; 64];
        off[..2].copy_from_slice(&[0x55, 0x0A]);
        assert_eq!(parse(&off), None);
        // Level 0 and >100 are not valid; the request echo itself is not a reading.
        assert_eq!(parse(&reply(0)), None);
        assert_eq!(parse(&reply(101)), None);
        assert_eq!(parse(&reply(0xFF)), None);
        // A different index byte (the MCHOSE-style 55 65 LL 02) is not this reply.
        let mut mchose = vec![0u8; 64];
        mchose[..4].copy_from_slice(&[0x55, 0x65, 76, 0x02]);
        assert_eq!(parse(&mchose), None);
        // Wrong command, short frame, empty.
        let mut wrong = reply(28);
        wrong[1] = 0x66;
        assert_eq!(parse(&wrong), None);
        assert_eq!(parse(&[0x55, 0x65, 0x01, 28]), None);
        assert_eq!(parse(&[]), None);
    }
}