//! Bloody Wireless M-Esport mice (R72 / R73 / R76 / R77 series, VID 1956, E-Signal platform).
//!
//! Ported from krisgfx9 5a01e367 and b86690dc (Dmitriy, GPL-3.0-or-later). The protocol and the
//! 28-model table come from the Bloody Wireless M-Esport Editor (ESAPI.dll and VendorConfig.ini:
//! GetFirmwareVersion, setUiReadyForNotify, m_onVendorRecv) and were verified live on a Bloody R72
//! Ultra over its 2.4 GHz shared receiver (1956:3031). Wired USB cable PIDs and the charging/dock
//! flags come from the same editor and are covered by simulated tests here, not on hardware.
//!
//! Transport (only these two read-only-by-meaning commands are ever sent; no DPI, RGB, pairing,
//! settings or firmware writes):
//!  * Command collection FF02:0001 (9-byte feature report, 65-byte input reports, report ID 0x00):
//!    - 0x80 GetFirmwareVersion feature [00 80 00 00 00 00 00 00 7F] (byte sum mod 256 = 0xFF);
//!      the input reply, after the leading 0x00 report ID is stripped, is
//!      [80, fw_hi, fw_lo, 00, model_id, rf_connected, ...].
//!    - 0x80 0xFF setUiReadyForNotify feature [00 80 FF 00 00 00 00 00 80] triggers a burst of
//!      numbered 8-byte input reports (report ID 0x06) on the notification collection.
//!  * Notification collection FF01:0001 (8-byte input reports, report ID 0x06):
//!    - [06, 56, percent, charging, ...]  percent 0..100, 0xFF = unknown/asleep; charging != 0
//!    - [06, 58, dock_active, ...]        dock_active != 0 when charging on the dock
//!    - [06, 55, BB, ...]                 end-of-burst sentinel, only AFTER a 0x56 battery report
//!
//! A leading 0x55 0xBB keepalive (observed live on 1956:3031) arrives before the battery report and
//! must not end the read early (b86690dc). Successfully sending the notify-ready feature is not a
//! valid battery: the 0x56 report must arrive. Older R36 Pro/Ultra devices (3001..3004, a different
//! ESAPI.dll) are deliberately not matched by brand or VID.
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{HidColl, HidDev};
use crate::util::{Deadline, hex4};

const VID: u16 = 0x1956;
const CMD_PAGE: u16 = 0xFF02;
const CMD_USAGE: u16 = 0x0001;
const CMD_FEAT_LEN: u16 = 9;
const CMD_IN_LEN: u16 = 65;
const NOTIFY_PAGE: u16 = 0xFF01;
const NOTIFY_USAGE: u16 = 0x0001;
const NOTIFY_IN_LEN: u16 = 8;
const NOTIFY_REPORT_ID: u8 = 0x06;
/// The whole per-product exchange (firmware + notify burst) is bounded by this.
const DEADLINE_MS: u64 = 600;
/// The firmware reply is waited for only briefly inside the overall deadline.
const FIRMWARE_MS: u64 = 250;

/// The shared 2.4 GHz receiver PIDs (R72 / R73 / R76 / R77 families).
const RECEIVER_PIDS: [u16; 4] = [0x3031, 0x3064, 0x3088, 0x2088];

struct Model {
    id: u8,
    wired_pid: u16,
    name: &'static str,
}

/// The model table from VendorConfig.ini: model id (firmware reply byte 4) -> wired USB PID + name.
const MODELS: &[Model] = &[
    Model { id: 0x01, wired_pid: 0x3065, name: "Bloody R72 Ultra" },
    Model { id: 0x02, wired_pid: 0x3066, name: "Bloody R72 Pro" },
    Model { id: 0x03, wired_pid: 0x3067, name: "Bloody R73 Ultra" },
    Model { id: 0x04, wired_pid: 0x3068, name: "Bloody R73 Pro" },
    Model { id: 0x0B, wired_pid: 0x3046, name: "Bloody R72 Ultra Duo" },
    Model { id: 0x0C, wired_pid: 0x3047, name: "Bloody R72 Pro Duo" },
    Model { id: 0x0F, wired_pid: 0x3050, name: "Bloody R73 Ultra Duo" },
    Model { id: 0x10, wired_pid: 0x3051, name: "Bloody R73 Pro Duo" },
    Model { id: 0x15, wired_pid: 0x3078, name: "Bloody R72 Ultra Duo3" },
    Model { id: 0x16, wired_pid: 0x3079, name: "Bloody R72 Pro Duo3" },
    Model { id: 0x17, wired_pid: 0x3080, name: "Bloody R73 Ultra Duo3" },
    Model { id: 0x18, wired_pid: 0x3081, name: "Bloody R73 Pro Duo3" },
    Model { id: 0x19, wired_pid: 0x3117, name: "Bloody R76 Ultra Duo3" },
    Model { id: 0x1A, wired_pid: 0x3118, name: "Bloody R76 Pro Duo3" },
    Model { id: 0x1C, wired_pid: 0x3154, name: "Bloody R72A2 Ultra" },
    Model { id: 0x32, wired_pid: 0x3082, name: "Bloody R72 Ultra3" },
    Model { id: 0x33, wired_pid: 0x3083, name: "Bloody R72 Pro3" },
    Model { id: 0x34, wired_pid: 0x3084, name: "Bloody R73 Ultra3" },
    Model { id: 0x35, wired_pid: 0x3085, name: "Bloody R73 Pro3" },
    Model { id: 0x36, wired_pid: 0x3115, name: "Bloody R76 Ultra3" },
    Model { id: 0x37, wired_pid: 0x3116, name: "Bloody R76 Pro3" },
    Model { id: 0x38, wired_pid: 0x3139, name: "Bloody R77 Ultra3" },
    Model { id: 0x40, wired_pid: 0x2149, name: "Bloody R73-61F Ultra" },
    Model { id: 0x41, wired_pid: 0x2150, name: "Bloody R73-61F Pro" },
    Model { id: 0x42, wired_pid: 0x1149, name: "Bloody R72 Ultra+60E" },
    Model { id: 0x43, wired_pid: 0x1150, name: "Bloody R72 Pro+60E" },
    Model { id: 0x44, wired_pid: 0x3165, name: "Bloody R72 Ultra3" },
    Model { id: 0x45, wired_pid: 0x3172, name: "Bloody R72 Ultra Duo" },
];

fn is_receiver_pid(pid: u16) -> bool {
    RECEIVER_PIDS.contains(&pid)
}
fn model_by_id(id: u8) -> Option<&'static Model> {
    if id == 0 { None } else { MODELS.iter().find(|m| m.id == id) }
}
fn model_by_wired_pid(pid: u16) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.wired_pid == pid)
}
fn is_wired_pid(pid: u16) -> bool {
    model_by_wired_pid(pid).is_some()
}

/// The GetFirmwareVersion feature request (report ID 0x00 + 8 payload bytes, sum mod 256 = 0xFF).
const FIRMWARE_FEATURE: [u8; 9] = [0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7F];
/// The setUiReadyForNotify feature request that triggers the status burst.
const NOTIFY_READY_FEATURE: [u8; 9] = [0x00, 0x80, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct FirmwareInfo {
    model_id: u8,
    rf_connected: bool,
}

/// Parses the firmware input reply (leading 0x00 report ID already stripped). Pure.
fn parse_firmware_reply(r: &[u8]) -> Option<FirmwareInfo> {
    if r.len() < 6 || r[0] != 0x80 {
        return None;
    }
    Some(FirmwareInfo { model_id: r[4], rf_connected: r[5] != 0 })
}

#[derive(Clone, Debug, Default, PartialEq)]
struct NotifyState {
    percent: i32,
    saw_battery: bool,
    charging: bool,
    dock_charging: bool,
    done: bool,
}

impl NotifyState {
    fn new() -> Self {
        Self { percent: -1, ..Default::default() }
    }

    /// Applies one numbered 0x06 notification report. The end-of-burst sentinel only counts after
    /// a battery report, so a leading keepalive does not abort the read. Pure.
    fn apply(&mut self, r: &[u8]) {
        if r.len() < 3 || r[0] != NOTIFY_REPORT_ID {
            return;
        }
        if r[1] == 0x56 && r.len() >= 4 {
            self.saw_battery = true;
            if r[2] <= 100 {
                self.percent = r[2] as i32;
                self.charging = r[3] != 0;
            }
        } else if r[1] == 0x58 {
            self.dock_charging = r[2] != 0;
        } else if r[1] == 0x55 && r[2] == 0xBB && self.saw_battery {
            self.done = true;
        }
    }
}

/// Reads notification reports until the trailing sentinel or the reader is exhausted. The reader
/// bounds each wait by the shared deadline; a leading keepalive is ignored until a battery arrives.
fn collect_notify(mut read: impl FnMut() -> Option<Vec<u8>>) -> NotifyState {
    let mut state = NotifyState::new();
    while !state.done {
        let Some(r) = read() else { break };
        state.apply(&r);
    }
    state
}

/// Reads input reports until a valid firmware reply or the reader is exhausted.
fn query_firmware(mut read: impl FnMut() -> Option<Vec<u8>>) -> Option<FirmwareInfo> {
    while let Some(r) = read() {
        if let Some(fw) = parse_firmware_reply(&r) {
            return Some(fw);
        }
    }
    None
}

fn is_cmd_coll(c: &HidColl) -> bool {
    // Windows HIDP_CAPS counts a leading 0x00 report ID byte (65); Linux hidraw omits it (64).
    c.page() == CMD_PAGE && c.usage() == CMD_USAGE && c.feat_len() == CMD_FEAT_LEN && (c.in_len() == CMD_IN_LEN || c.in_len() == CMD_IN_LEN - 1)
}
fn is_notify_coll(c: &HidColl) -> bool {
    c.page() == NOTIFY_PAGE && c.usage() == NOTIFY_USAGE && c.in_len() == NOTIFY_IN_LEN
}

fn status(pid: u16, model: Option<&Model>, receiver: bool, state: &NotifyState) -> DeviceStatus {
    DeviceStatus {
        key: format!("bloody:{}", hex4(model.map_or(pid, |m| m.wired_pid))),
        name: model.map_or("Bloody Wireless Mouse", |m| m.name).to_string(),
        kind: DeviceKind::Mouse,
        via: if receiver { "2.4 GHz receiver" } else { "USB cable" }.into(),
        percent: state.percent,
        charging: state.charging || state.dock_charging,
        // A valid 0x56 carries the cable flag. A negative result is conclusive only once
        // the notification burst ended (the separate dock flag may arrive afterwards).
        charge_reported: state.percent >= 0 && (state.charging || state.dock_charging || state.done),
        hw: Some((VID, pid)),
        grace_sec: 1800,
        ..Default::default()
    }
}

/// Polls one product (a wired PID or a receiver PID). Wired mice are polled first by the caller so
/// cable charging wins over a simultaneously connected dongle. Returns the row to add (if any) and
/// whether the PID should be claimed even without a row (receiver alive but mouse asleep/off).
fn poll_product(ctx: &PollContext, pid: u16, receiver: bool) -> (Option<DeviceStatus>, bool) {
    let cmd_colls = ctx.find(VID, pid, is_cmd_coll);
    let notify_colls = ctx.find(VID, pid, is_notify_coll);
    let (Some(cmd_coll), Some(notify_coll)) = (cmd_colls.first(), notify_colls.first()) else {
        return (None, false);
    };
    let Some(cmd) = HidDev::open(cmd_coll) else { return (None, false) };
    let Some(notify) = HidDev::open_read_only(notify_coll).or_else(|| HidDev::open(notify_coll)) else { return (None, false) };
    let deadline = Deadline::in_ms(DEADLINE_MS);

    let mut fw = FirmwareInfo::default();
    if receiver {
        cmd.flush();
        if !cmd.set_feature(&FIRMWARE_FEATURE) {
            return (None, false);
        }
        let fw_end = Deadline::in_ms(FIRMWARE_MS.min(deadline.left_ms() as u64));
        let got = query_firmware(|| (!fw_end.passed()).then(|| cmd.read(fw_end.left_ms())).flatten());
        let Some(info) = got else { return (None, false) }; // silent / not our protocol
        fw = info;
        if !fw.rf_connected {
            return (None, true); // receiver alive, mouse asleep or turned off
        }
    }

    let model = if receiver { model_by_id(fw.model_id) } else { model_by_wired_pid(pid) };
    let key = format!("bloody:{}", hex4(model.map_or(pid, |m| m.wired_pid)));
    let existing = ctx.out.iter().any(|o| o.key == key);
    if existing && receiver {
        return (None, true); // USB cable already reported this mouse
    }

    notify.flush();
    if !cmd.set_feature(&NOTIFY_READY_FEATURE) {
        return (None, receiver);
    }
    let state = collect_notify(|| (!deadline.passed()).then(|| notify.read(deadline.left_ms())).flatten());
    if state.percent < 0 {
        return (None, receiver); // no valid battery: silent / asleep / unplug keeps old semantics
    }
    let s = status(pid, model, receiver, &state);
    if existing {
        // A wired read refreshes the row the receiver already added; never a second copy.
        (Some(s), true)
    } else {
        (Some(s), false)
    }
}

pub fn poll(ctx: &mut PollContext) {
    let mut wired = Vec::new();
    let mut receivers = Vec::new();
    for (vid, pid) in ctx.products(VID) {
        if vid != VID {
            continue;
        }
        if is_wired_pid(pid) {
            wired.push(pid);
        } else if is_receiver_pid(pid) {
            receivers.push(pid);
        }
    }
    // Wired USB mice first so cable charging state wins over a simultaneously connected dongle.
    for pid in wired {
        let (row, claim) = poll_product(ctx, pid, false);
        apply_row(ctx, pid, row, claim);
    }
    for pid in receivers {
        let (row, claim) = poll_product(ctx, pid, true);
        apply_row(ctx, pid, row, claim);
    }
}

/// Adds or refreshes the row and claims the PID. A wired refresh replaces the receiver's row for
/// the same mouse (one row, cable charging wins); the receiver path never duplicates a wired row.
fn apply_row(ctx: &mut PollContext, pid: u16, row: Option<DeviceStatus>, claim: bool) {
    if let Some(s) = row {
        if let Some(existing) = ctx.out.iter_mut().find(|o| o.key == s.key) {
            *existing = s;
            ctx.claim(VID, pid);
        } else {
            ctx.add(s, VID, pid);
        }
    } else if claim {
        ctx.claim(VID, pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fw_reply(model_id: u8, rf: u8) -> Vec<u8> {
        vec![0x80, 0x01, 0x00, 0x00, model_id, rf, 0, 0]
    }
    fn notify(sub: u8, a: u8, b: u8) -> Vec<u8> {
        vec![NOTIFY_REPORT_ID, sub, a, b, 0, 0, 0, 0]
    }
    fn end_burst() -> Vec<u8> {
        notify(0x55, 0xBB, 0)
    }

    #[test]
    fn feature_requests_have_the_documented_checksum() {
        for f in [FIRMWARE_FEATURE, NOTIFY_READY_FEATURE] {
            assert_eq!(f[0], 0x00);
            assert_eq!(f[1], 0x80);
            assert_eq!(f.iter().map(|&b| b as u32).sum::<u32>() % 256, 0xFF);
        }
        assert_eq!(FIRMWARE_FEATURE[2], 0x00);
        assert_eq!(NOTIFY_READY_FEATURE[2], 0xFF);
    }

    #[test]
    fn firmware_reply_parses_model_and_link() {
        assert_eq!(parse_firmware_reply(&fw_reply(0x01, 1)), Some(FirmwareInfo { model_id: 0x01, rf_connected: true }));
        assert_eq!(parse_firmware_reply(&fw_reply(0x01, 0)), Some(FirmwareInfo { model_id: 0x01, rf_connected: false }));
        // Wrong command byte, short frame: not a firmware reply.
        assert_eq!(parse_firmware_reply(&[0x81, 0, 0, 0, 0x01, 1]), None);
        assert_eq!(parse_firmware_reply(&[0x80, 0, 0, 0, 0x01]), None);
        assert_eq!(parse_firmware_reply(&[]), None);
    }

    #[test]
    fn battery_charging_dock_and_unknown() {
        let mut s = NotifyState::new();
        s.apply(&notify(0x56, 60, 0));
        assert_eq!(s.percent, 60);
        assert!(!s.charging && s.saw_battery);
        s.apply(&notify(0x56, 42, 1));
        assert_eq!(s.percent, 42);
        assert!(s.charging);
        s.apply(&notify(0x58, 1, 0));
        assert!(s.dock_charging);
        // 0xFF (unknown/asleep) and >100 never become a percent.
        let mut u = NotifyState::new();
        u.apply(&notify(0x56, 0xFF, 0));
        assert_eq!(u.percent, -1);
        u.apply(&notify(0x56, 101, 0));
        assert_eq!(u.percent, -1);
        // The boundaries are valid.
        let mut b = NotifyState::new();
        b.apply(&notify(0x56, 0, 0));
        assert_eq!(b.percent, 0);
        b.apply(&notify(0x56, 100, 0));
        assert_eq!(b.percent, 100);
    }

    #[test]
    fn leading_keepalive_does_not_end_the_burst() {
        // Observed live on 1956:3031: a 0x55 0xBB keepalive arrives BEFORE the battery report.
        let mut s = NotifyState::new();
        s.apply(&end_burst());
        assert!(!s.done && s.percent == -1);
        s.apply(&notify(0x56, 60, 0));
        assert_eq!(s.percent, 60);
        assert!(!s.done);
        s.apply(&end_burst());
        assert!(s.done);
        // collect_notify keeps reading past the leading keepalive.
        let burst = vec![end_burst(), notify(0x56, 60, 0), notify(0x58, 0, 0), end_burst()];
        let mut it = burst.into_iter();
        let state = collect_notify(|| it.next());
        assert_eq!(state.percent, 60);
        assert!(!state.charging && state.done);
    }

    #[test]
    fn sentinel_without_battery_never_completes() {
        let mut it = vec![end_burst(), end_burst()].into_iter();
        let state = collect_notify(|| it.next());
        assert!(!state.done && state.percent == -1);
    }

    #[test]
    fn charging_rule_waits_for_the_dock_flag_or_end_of_a_burst() {
        use crate::charge_sleep::Charge;
        let mut state = NotifyState::new();
        state.apply(&notify(0x56, 70, 0));
        assert_eq!(Charge::from_reading(&status(0x3031, None, true, &state)), Charge::Unknown);
        state.apply(&notify(0x58, 1, 0));
        assert_eq!(Charge::from_reading(&status(0x3031, None, true, &state)), Charge::Charging);
        state.apply(&notify(0x58, 0, 0));
        state.apply(&end_burst());
        assert_eq!(Charge::from_reading(&status(0x3031, None, true, &state)), Charge::OnBattery);
    }

    #[test]
    fn exact_pids_and_the_r36_exclusion() {
        assert!(is_receiver_pid(0x3031) && is_receiver_pid(0x3064) && is_receiver_pid(0x3088) && is_receiver_pid(0x2088));
        assert!(is_wired_pid(0x3065) && is_wired_pid(0x3139));
        // The older R36 Pro/Ultra (3001..3004, different ESAPI.dll) are not matched.
        for pid in [0x3001u16, 0x3002, 0x3003, 0x3004] {
            assert!(!is_receiver_pid(pid) && !is_wired_pid(pid), "{pid:04x}");
        }
        // A random VID-1956 PID is neither a receiver nor a wired model.
        assert!(!is_receiver_pid(0x9999) && !is_wired_pid(0x9999));
        assert_eq!(model_by_id(0x01).unwrap().name, "Bloody R72 Ultra");
        assert_eq!(model_by_id(0x38).unwrap().wired_pid, 0x3139);
        assert!(model_by_id(0).is_none());
        assert_eq!(model_by_wired_pid(0x3065).unwrap().id, 0x01);
    }

    #[test]
    fn status_key_uses_the_model_wired_pid_and_never_fakes_a_level() {
        let mut s = NotifyState::new();
        s.apply(&notify(0x56, 60, 1));
        let row = status(0x3031, model_by_id(0x01), true, &s);
        assert_eq!(row.key, "bloody:3065"); // the model's wired PID, stable across receiver/cable
        assert_eq!(row.name, "Bloody R72 Ultra");
        assert_eq!(row.via, "2.4 GHz receiver");
        assert!(row.charging);
        let wired = status(0x3065, model_by_wired_pid(0x3065), false, &s);
        assert_eq!(wired.key, row.key); // one row for receiver and cable of the same mouse
        assert_eq!(wired.via, "USB cable");
        // No valid battery: no row is built by the caller (percent stays -1).
        let empty = NotifyState::new();
        assert_eq!(empty.percent, -1);
    }

    #[test]
    fn collections_match_the_documented_lengths() {
        let mut cmd = HidColl { vid: VID, pid: 0x3031, usage_page: CMD_PAGE, usage_id: CMD_USAGE, feature_len: CMD_FEAT_LEN, input_len: CMD_IN_LEN, ..Default::default() };
        assert!(is_cmd_coll(&cmd));
        cmd.input_len = CMD_IN_LEN - 1; // Linux-style length without the report ID byte
        assert!(is_cmd_coll(&cmd));
        cmd.feature_len = 8;
        assert!(!is_cmd_coll(&cmd));
        let notify = HidColl { vid: VID, pid: 0x3031, usage_page: NOTIFY_PAGE, usage_id: NOTIFY_USAGE, input_len: NOTIFY_IN_LEN, ..Default::default() };
        assert!(is_notify_coll(&notify));
        assert!(!is_cmd_coll(&notify));
    }
}
