//! Thunderobot ML903 NearLink mouse on its NearLink receiver (369B:0024).
//!
//! Protocol from the original BatteryHub (GPL-3.0, src/drivers/ml903_nearlink.cpp): a read-only
//! 64-byte query on FFA0:0002, `A0 02` and zeros, answered by `A1 02 ...` with the marker
//! `02 25` at bytes 20-21 and the level at byte 22. Hardware-tested there on a real ML903
//! (krisgfx9 f12bb47, Axthyr); the key and the English name are kept by krisgfx9 d3bf472 so
//! saved settings stay with the device. Rust port: ferloom d5e2867. Not tried on hardware here.
//!
//! Only the percentage is confirmed upstream; no charging flag is claimed, so a reading never
//! starts the quick-sleep rule (Charge::from_reading stays Unknown without charge_reported).
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::HidDev;

const VID: u16 = 0x369B;
const PID: u16 = 0x0024;
const LEN: usize = 64;
const REPLY_MS: u64 = 1000;

/// The level from a reply (report id included).
pub fn parse(r: &[u8]) -> Option<i32> {
    (r.len() == LEN && r[..2] == [0xA1, 0x02] && r[20..22] == [0x02, 0x25] && r[22] <= 100).then(|| i32::from(r[22]))
}

/// Keep the key used by the original driver so settings and history stay with the device.
fn status(percent: i32) -> DeviceStatus {
    DeviceStatus {
        key: "thunderobot:ml903:nearlink".into(),
        name: "Thunderobot ML903".into(),
        kind: DeviceKind::Mouse,
        via: "NearLink receiver".into(),
        percent,
        hw: Some((VID, PID)),
        grace_sec: 1800,
        ..Default::default()
    }
}

pub fn poll(ctx: &mut PollContext) {
    if ctx.is_claimed(VID, PID) {
        return;
    }
    let colls = ctx.find(VID, PID, |c| c.page() == 0xFFA0 && c.usage() == 0x0002 && c.in_len() as usize == LEN && c.out_len() as usize == LEN);
    if colls.is_empty() {
        return;
    }
    // Keep generic drivers away even when the mouse is silent. An absent report lets the widget
    // retain the last reading while the receiver is present. An explicit "off" would drop it.
    ctx.claim(VID, PID);
    if let Some(percent) = colls.iter().find_map(|c| HidDev::open(c)?.ask(&[0xA0, 0x02], REPLY_MS, parse)) {
        ctx.add(status(percent), VID, PID);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(level: u8) -> Vec<u8> {
        let mut r = vec![0u8; LEN];
        r[..2].copy_from_slice(&[0xA1, 0x02]);
        r[20..22].copy_from_slice(&[0x02, 0x25]);
        r[22] = level;
        r
    }

    #[test]
    fn replies() {
        assert_eq!(parse(&reply(73)), Some(73));
        assert_eq!(parse(&reply(0)), Some(0));
        assert_eq!(parse(&reply(100)), Some(100));
        assert_eq!(parse(&reply(101)), None);
        let mut echo = reply(73);
        echo[0] = 0xA0; // the request read back
        assert_eq!(parse(&echo), None);
        let mut no_marker = reply(73);
        no_marker[21] = 0;
        assert_eq!(parse(&no_marker), None);
    }

    #[test]
    fn short_and_wrong_replies_are_not_readings() {
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&[0xA1]), None);
        assert_eq!(parse(&reply(73)[..2]), None);
        assert_eq!(parse(&reply(73)[..63]), None);
        let mut wrong_header = reply(73);
        wrong_header[1] = 0x03;
        assert_eq!(parse(&wrong_header), None);
        let mut wrong_marker = reply(73);
        wrong_marker[20] = 0x03;
        assert_eq!(parse(&wrong_marker), None);
    }

    #[test]
    fn silent_receiver_is_claimed_without_an_off_status() {
        let mut ctx = PollContext::default();
        // A matching collection with no real device behind it: the query cannot open it.
        ctx.colls.push(crate::hid::HidColl { vid: VID, pid: PID, usage_page: 0xFFA0, usage_id: 0x0002, input_len: 64, output_len: 64, ..Default::default() });
        poll(&mut ctx);
        assert!(ctx.is_claimed(VID, PID));
        assert!(ctx.out.is_empty());
    }

    #[test]
    fn a_level_without_a_charge_flag_never_starts_quick_sleep() {
        let reading = status(73);
        assert!(!reading.charge_reported);
        assert_eq!(crate::charge_sleep::Charge::from_reading(&reading), crate::charge_sleep::Charge::Unknown);
    }
}
