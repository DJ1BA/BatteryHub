//! Rapoo mice that push their battery level without being asked (VID 24AE):
//!
//! * VT9 PRO on its older 1K 2.4 GHz receiver (PID 185A). Nothing is sent: the receiver pushes
//!   input report `BB B0 42 40 06 01 15` by itself about every 3 seconds on the vendor collection
//!   FF00:0002 (7-byte input / 7-byte output). The last byte is the battery level in percent: in
//!   issue #374 the receiver reported `15` (21) while Rapoo's software showed 21 %, and at 37 %
//!   the same receiver sent `25`, with every other byte unchanged. None of the other bytes are
//!   interpreted (no charging state is documented there).
//! * VT3 Max Gen2 on its 2.4 GHz receiver (PID 1417, issue #424). The same collection is 19 bytes
//!   and pushes report `07` every 6-10 s while idle, faster while active:
//!   `07 20 00 20 03 20 03 00 4C 00 03 01 01 17 46 00 00 01 B8` was captured at 76 %. Byte 8 is
//!   the percent, bytes 13..14 the mouse's USB pid (4617) in little endian; byte 7 can be 0 or 1
//!   on battery (both were captured at 76 %), or 2 while charging. The
//!   layout is from pedro3z0/rapoo-software-linux (docs/PROTOCOL.md, "Live status report"); the
//!   reply and the charging meaning were confirmed by the owner on Windows and in a local build.
//! * The 1214 receiver (upstream 0585d08, untested there): the same report 07 in a 13-byte
//!   collection (FF00:000E / FF00:0002), state and percent at bytes 7/8, no mouse PID inside.
//!   The model is not reported, so the entry is named "Rapoo mouse" under the receiver's PID.
//!
//! Both collections are only read, for a few seconds per poll: a mouse that is switched off sends
//! nothing, so the last level stays shown (dimmed after the grace time) instead of a made-up value.
//! A poll that hears nothing does not claim the device, so no flicker is introduced while Rapoo A
//! HUB is open.
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{HidColl, HidDev};
use crate::util::{Deadline, hex4, sleep_ms};

const VID: u16 = 0x24AE;
const VT9: u16 = 0x185A;
const VT3: u16 = 0x1417;
/// The 1214 receiver pushes the same report 07 in a 13-byte collection, without the mouse PID
/// inside (upstream 0585d08; ferloom rapoo.rs NORDIC). The model is not reported.
const R1214: u16 = 0x1214;
/// MT760 on its 2.4 GHz receiver (ferloom c98e6b0, Randsome-Arisa, #1196; checked on hardware
/// there). The same 7-byte `BB B0 ..` frame as the VT9 PRO, but byte 5 bit 0x02 is the charging
/// flag and the receiver only sends while the mouse is moved - nothing while it rests on the desk.
const MT760: u16 = 0x1870;

const HEADER: [u8; 2] = [0xBB, 0xB0];
const REPORT_LEN: usize = 7;
/// The heartbeat comes every ~3 s; wait a little longer so one is always caught.
const LISTEN_MS: u64 = 3500;

const STATUS_ID: u8 = 0x07;
const STATUS_LEN: usize = 19;
const STATUS_SHORT_LEN: usize = 13;
/// The VT3's report comes every ~6-10 s when idle, so a full read waits longer; the quick read
/// must stay short (it runs every 10 s) and only notices a mouse that just woke up.
const STATUS_LISTEN_MS: u64 = 11_000;
const STATUS_QUICK_MS: u64 = 1_500;
const VT3_MOUSE_PID: u16 = 0x4617;
/// VT3S Max on its 2.4 GHz receiver (ferloom 64b34d0, capture #1288): the same 19-byte report 07,
/// state 0 on battery, the mouse pid 4621 in bytes 13..14. Only this receiver is added; the separate
/// USB cable 4621 is not a confirmed connection here.
const VT3S_MAX: u16 = 0x1421;
const VT3S_MAX_MOUSE_PID: u16 = 0x4621;

/// One blocking read of the MT760 listener. A report arrives every ~3 s while the mouse is used.
const MT760_READ_MS: u32 = 2000;
/// Consecutive quick read failures (the handle errored, not a quiet timeout) before the listener
/// gives up and closes its handle. A normal silent timeout does not count.
const MT760_MAX_FAILS: u32 = 10;
/// If no poll has seen the receiver for this long, the listener stops on its own (e.g. the app was
/// suspended and the resume read has not run yet).
const MT760_STALE: Duration = Duration::from_secs(900);
/// A report younger than this is a current reading; an older one is held (its original time stays).
const MT760_FRESH: Duration = Duration::from_secs(15);

/// Battery level from one legacy input report, if it is the receiver's status report.
pub fn decode(r: &[u8]) -> Option<i32> {
    (r.len() == REPORT_LEN && r[..2] == HEADER && (1..=100).contains(&r[6])).then(|| r[6] as i32)
}

/// `(percent, charging)` from a VT3 Max Gen2 status report.
pub fn decode_status(r: &[u8]) -> Option<(i32, bool)> {
    decode_status_pid(r, VT3_MOUSE_PID)
}

/// As `decode_status`, for the mouse pid carried in bytes 13..14 of the 19-byte report 07. The
/// receiver id alone is shared by other Rapoo firmware, so the pid in the frame names the mouse.
fn decode_status_pid(r: &[u8], mouse_pid: u16) -> Option<(i32, bool)> {
    if r.len() != STATUS_LEN || r[0] != STATUS_ID || !matches!(r[7], 0..=2) || r[8] > 100 {
        return None;
    }
    (u16::from_le_bytes([r[13], r[14]]) == mouse_pid).then_some((r[8] as i32, r[7] == 2))
}

/// `(percent, charging)` from the 1214 receiver's 13-byte report 07: the same state/percent bytes
/// 7/8, no mouse PID inside, so the receiver's PID stays the identity (upstream 0585d08).
pub fn decode_status_short(r: &[u8]) -> Option<(i32, bool)> {
    if r.len() < 9 || r[0] != STATUS_ID || r[1] & 0x0F > 2 || r[7] > 2 || r[8] == 0 || r[8] > 100 {
        return None;
    }
    Some((r[8] as i32, r[7] == 2))
}

/// `(percent, charging)` from the MT760's 7-byte `BB B0 ..` push: the level in byte 6 (1..=100),
/// the charging flag in bit 0x02 of byte 5 (ferloom c98e6b0, captured live at 85 % on battery).
pub fn decode_mt760(r: &[u8]) -> Option<(i32, bool)> {
    (r.len() == REPORT_LEN && r[..2] == HEADER && (1..=100).contains(&r[6])).then(|| (r[6] as i32, r[5] & 0x02 != 0))
}

fn listen<T>(c: &HidColl, ms: u64, parse: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    let d = HidDev::open_read_only(c)?;
    let end = Deadline::in_ms(ms);
    while !end.passed() {
        match d.read(end.left_ms()) {
            Some(r) => {
                if let Some(value) = parse(&r) {
                    return Some(value);
                }
            }
            None => sleep_ms(20), // timeout or read error: do not spin
        }
    }
    None
}

fn poll_all(ctx: &mut PollContext, quick: bool) {
    if !ctx.is_claimed(VID, VT9) {
        let colls = ctx.find(VID, VT9, |c| c.page() == 0xFF00 && c.usage() == 0x0002 && c.in_len() as usize == REPORT_LEN);
        if let Some(level) = colls.iter().find_map(|c| listen(c, LISTEN_MS, decode)) {
            ctx.add(
                DeviceStatus {
                    key: format!("rapoo:{}", hex4(VT9).to_lowercase()),
                    name: "Rapoo VT9 PRO".into(),
                    hardware_model: Some("Rapoo VT9 PRO"),
                    kind: DeviceKind::Mouse,
                    via: "2.4 GHz receiver".into(),
                    hw: Some((VID, VT9)),
                    grace_sec: 1800,
                    percent: level,
                    ..Default::default()
                },
                VID,
                VT9,
            );
        }
    }
    let window = if quick { STATUS_QUICK_MS } else { STATUS_LISTEN_MS };
    if !ctx.is_claimed(VID, VT3) {
        let colls = ctx.find(VID, VT3, |c| c.page() == 0xFF00 && c.usage() == 0x0002 && c.in_len() as usize == STATUS_LEN);
        if let Some((level, charging)) = colls.iter().find_map(|c| listen(c, window, decode_status)) {
            ctx.add(
                DeviceStatus {
                    key: format!("rapoo:{}", hex4(VT3).to_lowercase()),
                    name: "Rapoo VT3 Max Gen2".into(),
                    hardware_model: Some("Rapoo VT3 Max Gen2"),
                    kind: DeviceKind::Mouse,
                    via: "2.4 GHz receiver".into(),
                    hw: Some((VID, VT3)),
                    grace_sec: 1800,
                    percent: level,
                    charging,
                    charge_reported: true,
                    ..Default::default()
                },
                VID,
                VT3,
            );
        }
    }
    if !ctx.is_claimed(VID, VT3S_MAX) {
        let colls = ctx.find(VID, VT3S_MAX, |c| c.page() == 0xFF00 && c.usage() == 0x0002 && c.in_len() as usize == STATUS_LEN);
        if let Some((level, charging)) = colls.iter().find_map(|c| listen(c, window, |r| decode_status_pid(r, VT3S_MAX_MOUSE_PID))) {
            ctx.add(
                DeviceStatus {
                    key: format!("rapoo:{}", hex4(VT3S_MAX).to_lowercase()),
                    name: "Rapoo VT3S Max".into(),
                    hardware_model: Some("Rapoo VT3S Max"),
                    kind: DeviceKind::Mouse,
                    via: "2.4 GHz receiver".into(),
                    hw: Some((VID, VT3S_MAX)),
                    grace_sec: 1800,
                    percent: level,
                    charging,
                    charge_reported: true,
                    ..Default::default()
                },
                VID,
                VT3S_MAX,
            );
        }
    }
    if !ctx.is_claimed(VID, R1214) {
        let colls = ctx.find(VID, R1214, |c| c.page() == 0xFF00 && matches!(c.usage(), 0x000E | 0x0002) && c.in_len() as usize == STATUS_SHORT_LEN);
        if let Some((level, charging)) = colls.iter().find_map(|c| listen(c, window, decode_status_short)) {
            ctx.add(
                DeviceStatus {
                    key: format!("rapoo:{}", hex4(R1214).to_lowercase()),
                    name: "Rapoo mouse".into(),
                    kind: DeviceKind::Mouse,
                    via: "2.4 GHz receiver".into(),
                    hw: Some((VID, R1214)),
                    grace_sec: 1800,
                    percent: level,
                    charging,
                    charge_reported: true,
                    ..Default::default()
                },
                VID,
                R1214,
            );
        }
    }
}

// ---- MT760 background listener ------------------------------------------------------------------
//
// The receiver only pushes while the mouse moves, so a short poll would miss every report. One
// read-only handle stays open in a background thread while the receiver is present (ferloom
// c98e6b0). The listener is managed: a repeated poll reuses the running thread, unplugging /
// ignoring the receiver stops it, and a frame is only written after the blocking read returns and
// the current interface generation is re-checked, so a late answer from an old listener can never
// overwrite or bring back a device that was already removed.

/// Whether (vid, pid) is read by the managed MT760 listener (the taskbar keeps its newest reading).
pub fn is_live_listener(vid: u16, pid: u16) -> bool {
    (vid, pid) == (VID, MT760)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Mt760Reading {
    percent: i32,
    charging: bool,
    measured_at: u64,
}

struct Mt760Slot {
    generation: u64,
    path: Option<String>,
    running: bool,
    reading: Option<Mt760Reading>,
    last_report: Option<Instant>,
    seen: Option<Instant>,
}

static MT760_SLOT: Mutex<Mt760Slot> = Mutex::new(Mt760Slot {
    generation: 0,
    path: None,
    running: false,
    reading: None,
    last_report: None,
    seen: None,
});
static MT760_PUSH: Mutex<Option<Box<dyn Fn() + Send + Sync>>> = Mutex::new(None);

/// Registers a wakeup called whenever the listener stores a new report (the taskbar posts it to
/// the UI thread). Replaces any previous callback.
pub fn on_push(f: impl Fn() + Send + Sync + 'static) {
    *MT760_PUSH.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(f));
}

fn notify_push() {
    if let Some(f) = MT760_PUSH.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        f();
    }
}

fn mt760_status(r: Option<Mt760Reading>, held: bool) -> DeviceStatus {
    DeviceStatus {
        key: format!("rapoo:{}", hex4(MT760).to_lowercase()),
        name: "Rapoo MT760".into(),
        hardware_model: Some("Rapoo MT760"),
        kind: DeviceKind::Mouse,
        via: "2.4 GHz receiver".into(),
        hw: Some((VID, MT760)),
        grace_sec: 1800,
        percent: r.map(|x| x.percent).unwrap_or(-1),
        measured_at: r.map(|x| x.measured_at),
        charging: r.map(|x| x.charging).unwrap_or(false),
        charge_reported: r.is_some(),
        charge_cached: r.is_some() && held,
        measurement_held: r.is_some() && held,
        ..Default::default()
    }
}

/// The newest live reading, if the receiver is still being listened to. None once it is stopped,
/// so a stale wakeup cannot bring the device back.
pub fn cached_mt760() -> Option<DeviceStatus> {
    let g = MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    (g.path.is_some() && g.reading.is_some()).then(|| mt760_status(g.reading, false))
}

/// Stops the listener (the thread exits within one read). `forget` also drops the last reading,
/// used when the receiver is gone for good.
pub fn stop_mt760(forget: bool) {
    let mut g = MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    g.path = None;
    if forget {
        g.reading = None;
        g.last_report = None;
    }
}

fn wanted_mt760(generation: u64) -> bool {
    let g = MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    g.generation == generation && g.path.is_some() && g.seen.is_some_and(|t| t.elapsed() < MT760_STALE)
}

/// Decides whether a new listener thread is needed for `path`. Reuses the running one for the same
/// interface (no second thread or handle); a changed interface bumps the generation so the old
/// listener's late frames are rejected. Returns the generation to listen under, or None to reuse.
fn reserve_mt760(g: &mut Mt760Slot, path: &str) -> Option<u64> {
    g.seen = Some(Instant::now());
    if g.running && g.path.as_deref() == Some(path) {
        return None;
    }
    g.generation = g.generation.wrapping_add(1);
    g.path = Some(path.to_string());
    g.running = true;
    Some(g.generation)
}

enum Accept {
    /// The interface was replaced or stopped while the read blocked: drop the frame and exit.
    Stale,
    /// A live frame that is not the battery report.
    Ignored,
    /// A new battery reading was stored (its real measurement time, even at an unchanged percent).
    Stored,
}

/// Stores a frame only after re-checking the current generation: a reconnect may have replaced this
/// interface while the blocking read waited, so a late answer from the old listener is dropped.
fn accept_mt760(generation: u64, r: &[u8]) -> Accept {
    let mut g = MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    if g.generation != generation || g.path.is_none() {
        return Accept::Stale;
    }
    let Some((percent, charging)) = decode_mt760(r) else { return Accept::Ignored };
    g.reading = Some(Mt760Reading { percent, charging, measured_at: crate::history::now_secs() });
    g.last_report = Some(Instant::now());
    Accept::Stored
}

fn listen_mt760(generation: u64, c: HidColl) {
    if let Some(d) = HidDev::open_read_only(&c) {
        let mut fails = 0u32;
        while wanted_mt760(generation) {
            let started = Instant::now();
            match d.read(MT760_READ_MS) {
                Some(r) => match accept_mt760(generation, &r) {
                    Accept::Stale => break,
                    Accept::Stored => {
                        fails = 0;
                        notify_push();
                    }
                    Accept::Ignored => fails = 0,
                },
                None if started.elapsed() < Duration::from_millis(u64::from(MT760_READ_MS) / 2) => {
                    // The read errored quickly (handle gone): bounded retries with a pause.
                    fails += 1;
                    if fails >= MT760_MAX_FAILS {
                        break;
                    }
                    sleep_ms(500);
                }
                None => fails = 0, // a quiet timeout: the mouse is idle, keep the last reading
            }
        }
    }
    let mut g = MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    if g.generation == generation {
        g.running = false;
        g.path = None;
    }
}

fn ensure_mt760_listener(c: &HidColl) {
    let generation = {
        let mut g = MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner());
        reserve_mt760(&mut g, &c.path)
    };
    let Some(generation) = generation else { return };
    let c = c.clone();
    let started = std::thread::Builder::new()
        .name("rapoo mt760 listener".into())
        .stack_size(64 * 1024)
        .spawn(move || listen_mt760(generation, c))
        .is_ok();
    if !started {
        let mut g = MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner());
        if g.generation == generation {
            g.running = false;
            g.path = None;
        }
    }
}

fn poll_mt760(ctx: &mut PollContext, quick: bool) {
    if ctx.is_claimed(VID, MT760) || crate::device::is_ignored(VID, MT760) {
        stop_mt760(false);
        return;
    }
    let Some(c) = ctx.find(VID, MT760, |c| c.page() == 0xFF00 && c.usage() == 0x0002 && c.in_len() as usize == REPORT_LEN).into_iter().next() else {
        if !quick {
            stop_mt760(true); // a full read no longer sees the receiver: it is gone
        }
        return;
    };
    ensure_mt760_listener(&c);
    let g = MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    let fresh = g.last_report.is_some_and(|t| t.elapsed() < MT760_FRESH);
    ctx.add(mt760_status(g.reading, !fresh), VID, MT760);
}

/// Full poll: wait long enough for the VT3's idle heartbeat.
pub fn poll(ctx: &mut PollContext) {
    poll_all(ctx, false);
    poll_mt760(ctx, false);
}

/// Quick poll (offline / asleep devices): only a short listen, so the 10 s timer is not blocked.
pub fn poll_quick(ctx: &mut PollContext) {
    poll_all(ctx, true);
    poll_mt760(ctx, true);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(level: u8) -> [u8; REPORT_LEN] {
        [0xBB, 0xB0, 0x42, 0x40, 0x06, 0x01, level]
    }

    fn status(level: u8, charge: u8) -> [u8; STATUS_LEN] {
        let mut r = [0u8; STATUS_LEN];
        r.copy_from_slice(&[0x07, 0x20, 0x00, 0x20, 0x03, 0x20, 0x03, charge, level, 0x00, 0x03, 0x01, 0x01, 0x17, 0x46, 0x00, 0x00, 0x01, 0xB8]);
        r
    }

    #[test]
    fn captured_levels() {
        // Issue #374: Rapoo's software showed 21 % for this frame, and later 37 % for `.. 25`.
        assert_eq!(decode(&frame(21)), Some(21));
        assert_eq!(decode(&frame(0x25)), Some(37));
    }

    #[test]
    fn rejects_other_reports() {
        assert_eq!(decode(&[0xB0, 0x42]), None); // the shorter collection
        assert_eq!(decode(&[0xBB, 0xB0, 0x42, 0x40, 0x06, 0x01]), None); // truncated
        assert_eq!(decode(&frame(0)), None);
        assert_eq!(decode(&frame(101)), None);
        let mut r = frame(50);
        r[0] = 0xBA;
        assert_eq!(decode(&r), None);
        r = frame(50);
        r[1] = 0xB1;
        assert_eq!(decode(&r), None);
    }

    #[test]
    fn vt3_captured_frame() {
        // Issue #424: the owner's frame, captured at 76 % on a VT3 Max Gen2 / 2.4 GHz receiver.
        let captured = [0x07u8, 0x20, 0x00, 0x20, 0x03, 0x20, 0x03, 0x00, 0x4C, 0x00, 0x03, 0x01, 0x01, 0x17, 0x46, 0x00, 0x00, 0x01, 0xB8];
        assert_eq!(decode_status(&captured), Some((76, false)));
        assert_eq!(decode_status(&status(100, 2)), Some((100, true)));
    }

    #[test]
    fn vt3_charging_keeps_the_real_percent() {
        // The owner's screenshot: 76 % with the charging mark. Charging (byte 7 = 2) never
        // replaces the reported level with 100 % - the percent byte stays authoritative.
        assert_eq!(decode_status(&status(76, 2)), Some((76, true)));
        assert_eq!(decode_status(&status(37, 2)), Some((37, true)));
        assert_eq!(decode_status(&status(100, 2)), Some((100, true))); // a real full charge stays
    }

    #[test]
    fn vt3_captured_frame_discharging() {
        // Same 1417 receiver and 4617 mouse, with the battery-state byte set to 1.
        let captured = [0x07, 0x20, 0x01, 0x80, 0x0C, 0x80, 0x0C, 0x01, 0x4C, 0x00, 0x06, 0x81, 0x01, 0x17, 0x46, 0x10, 0x00, 0x03, 0xAF];
        assert_eq!(decode_status(&captured), Some((76, false)));
    }

    #[test]
    fn vt3_rejects_other_frames() {
        assert_eq!(decode_status(&frame(50)), None); // the VT9's 7-byte report
        let mut r = status(50, 0);
        r[0] = 0x06; // command report, not the status push
        assert_eq!(decode_status(&r), None);
        r = status(50, 0);
        r[7] = 0x03; // unknown battery state
        assert_eq!(decode_status(&r), None);
        r = status(50, 0);
        r[8] = 101;
        assert_eq!(decode_status(&r), None);
        r = status(50, 0);
        r[14] = 0x00; // not the mouse we know
        assert_eq!(decode_status(&r), None);
        assert_eq!(decode_status(&status(50, 0)[..18]), None); // short read
    }

    #[test]
    fn vt3s_max_captured_frame() {
        // ferloom 64b34d0 (#1288): a VT3S Max on 24AE:1421, captured live at 35 %, state 0 on battery.
        let captured = [0x07u8, 0x20, 0x05, 0xA0, 0x0F, 0xA0, 0x0F, 0x00, 0x23, 0x00, 0x03, 0x01, 0x02, 0x21, 0x46, 0x10, 0x02, 0x02, 0xB9];
        assert_eq!(u16::from_le_bytes([captured[13], captured[14]]), 0x4621);
        assert_eq!(decode_status_pid(&captured, VT3S_MAX_MOUSE_PID), Some((35, false)));
        // State 0 is on battery; state 2 is charging, and the percent byte stays authoritative.
        let mut charging = captured;
        charging[7] = 2;
        assert_eq!(decode_status_pid(&charging, VT3S_MAX_MOUSE_PID), Some((35, true)));
        // The VT3 Max Gen2's pid (4617) is a different mouse: it does not decode as the VT3S Max.
        assert_eq!(decode_status_pid(&captured, VT3_MOUSE_PID), None);
        assert_eq!(decode_status(&captured), None);
        // Out of range and short frames are rejected.
        let mut bad = captured;
        bad[8] = 101;
        assert_eq!(decode_status_pid(&bad, VT3S_MAX_MOUSE_PID), None);
        assert_eq!(decode_status_pid(&captured[..18], VT3S_MAX_MOUSE_PID), None);
    }

    fn short_status(level: u8, charge: u8) -> [u8; STATUS_SHORT_LEN] {
        let mut r = [0u8; STATUS_SHORT_LEN];
        r[..9].copy_from_slice(&[0x07, 0x20, 0x00, 0x20, 0x03, 0x20, 0x03, charge, level]);
        r
    }

    #[test]
    fn r1214_thirteen_byte_status() {
        // Upstream 0585d08: the 1214 receiver's report 07 keeps bytes 7/8, no mouse PID inside.
        assert_eq!(decode_status_short(&short_status(76, 0)), Some((76, false)));
        assert_eq!(decode_status_short(&short_status(76, 1)), Some((76, false)));
        assert_eq!(decode_status_short(&short_status(76, 2)), Some((76, true)));
        assert_eq!(decode_status_short(&short_status(100, 2)), Some((100, true)));
        // The trailing bytes carry no identity: the receiver's PID is the key, not a frame PID.
        let mut other = short_status(76, 0);
        other[9..].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(decode_status_short(&other), Some((76, false)));
    }

    #[test]
    fn r1214_rejects_other_frames() {
        assert_eq!(decode_status_short(&short_status(0, 0)), None); // 0 is not a reading
        assert_eq!(decode_status_short(&short_status(101, 0)), None);
        let mut r = short_status(50, 0);
        r[7] = 3; // unknown battery state
        assert_eq!(decode_status_short(&r), None);
        r = short_status(50, 0);
        r[1] = 0x23; // low nibble above 2
        assert_eq!(decode_status_short(&r), None);
        r = short_status(50, 0);
        r[0] = 0x06;
        assert_eq!(decode_status_short(&r), None);
        assert_eq!(decode_status_short(&short_status(50, 0)[..8]), None); // short read
        // The 19-byte VT3 frame goes to decode_status via its own 19-byte collection filter.
    }

    fn mt760(level: u8, charge: u8) -> [u8; REPORT_LEN] {
        [0xBB, 0xB0, 0x01, 0x40, 0x06, charge, level]
    }

    #[test]
    fn mt760_captured_frame() {
        // ferloom c98e6b0 (#1196): captured live on an MT760 at 85 % on battery.
        assert_eq!(decode_mt760(&[0xBB, 0xB0, 0x01, 0x40, 0x06, 0x01, 0x55]), Some((85, false)));
        assert_eq!(decode_mt760(&mt760(85, 0x01)), Some((85, false)));
        assert_eq!(decode_mt760(&mt760(86, 0x03)), Some((86, true))); // bit 0x02 set = charging
        assert_eq!(decode_mt760(&mt760(100, 0x02)), Some((100, true)));
        assert_eq!(decode_mt760(&mt760(1, 0x00)), Some((1, false)));
    }

    #[test]
    fn mt760_rejects_short_and_foreign_frames() {
        assert_eq!(decode_mt760(&mt760(0, 0x01)), None); // 0 is not a reading
        assert_eq!(decode_mt760(&mt760(101, 0x01)), None);
        assert_eq!(decode_mt760(&mt760(85, 0x01)[..6]), None); // truncated
        let mut wrong = mt760(85, 0x01);
        wrong[0] = 0xBA;
        assert_eq!(decode_mt760(&wrong), None);
        wrong = mt760(85, 0x01);
        wrong[1] = 0xB1;
        assert_eq!(decode_mt760(&wrong), None);
        assert_eq!(decode_mt760(&[0x07, 0x20, 0, 0, 0, 0, 0]), None); // a VT3 status push
        // Only bit 0x02 of byte 5 is the charging flag; other bits do not set it.
        assert_eq!(decode_mt760(&mt760(85, 0x01)), Some((85, false)));
        assert_eq!(decode_mt760(&mt760(85, 0x04)), Some((85, false)));
        assert_eq!(decode_mt760(&mt760(85, 0xFD)), Some((85, false)));
    }

    #[test]
    fn mt760_is_the_only_live_listener() {
        assert!(is_live_listener(0x24AE, 0x1870));
        assert!(!is_live_listener(0x24AE, 0x185A)); // VT9 PRO keeps the short poll
        assert!(!is_live_listener(0x24AE, 0x1417));
        assert!(!is_live_listener(0x24AE, 0x1214));
    }

    #[test]
    fn mt760_reading_keeps_the_real_measurement_time() {
        // A new report refreshes measured_at even when the percent and charging flag are unchanged.
        let first = Mt760Reading { percent: 85, charging: false, measured_at: 100 };
        let again = Mt760Reading { percent: 85, charging: false, measured_at: 130 };
        assert_ne!(first.measured_at, again.measured_at);
        let fresh = mt760_status(Some(again), false);
        assert_eq!((fresh.percent, fresh.measured_at, fresh.measurement_held, fresh.charge_cached), (85, Some(130), false, false));
        assert!(fresh.charge_reported);
        // A held reading keeps its original time and is marked held: no fresh power flag.
        let held = mt760_status(Some(again), true);
        assert_eq!((held.percent, held.measured_at, held.measurement_held, held.charge_cached), (85, Some(130), true, true));
        assert_eq!(crate::charge_sleep::Charge::from_reading(&held), crate::charge_sleep::Charge::Unknown);
        assert_eq!(crate::charge_sleep::Charge::from_reading(&fresh), crate::charge_sleep::Charge::OnBattery);
        // No reading yet: an unknown level, no power flag.
        let none = mt760_status(None, false);
        assert_eq!(none.percent, -1);
        assert!(!none.charge_reported);
    }

    #[test]
    fn mt760_silent_receiver_is_claimed_and_stopped_when_gone() {
        let mut ctx = PollContext::default();
        ctx.colls.push(HidColl { vid: VID, pid: MT760, usage_page: 0xFF00, usage_id: 0x0002, input_len: REPORT_LEN as u16, ..Default::default() });
        // The collection cannot be opened (no real device): the listener thread exits at once, but
        // the receiver is claimed so the generic fallbacks do not report it, and an entry is kept.
        poll_mt760(&mut ctx, false);
        assert!(ctx.is_claimed(VID, MT760));
        assert_eq!(ctx.out.len(), 1);
        assert_eq!(ctx.out[0].key, "rapoo:1870");
        // A full read that no longer sees the receiver forgets the reading and stops the listener.
        stop_mt760(true);
        assert!(cached_mt760().is_none());
        let mut empty = PollContext::default();
        poll_mt760(&mut empty, false);
        assert!(empty.out.is_empty());
        assert!(cached_mt760().is_none());
    }

    #[test]
    fn mt760_reconnect_rejects_a_late_frame_and_reuses_one_listener() {
        {
            let mut g = MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner());
            *g = Mt760Slot { generation: 0, path: None, running: false, reading: None, last_report: None, seen: None };
            // The first interface reserves a listener (generation 1).
            assert_eq!(reserve_mt760(&mut g, "ifaceA"), Some(1));
            // Re-reserving the same running interface reuses it: no second thread, same generation.
            assert_eq!(reserve_mt760(&mut g, "ifaceA"), None);
            assert_eq!(g.generation, 1);
        }
        // A frame on the current generation is stored.
        assert!(matches!(accept_mt760(1, &mt760(80, 0x01)), Accept::Stored));
        // Reconnect: a different interface bumps the generation.
        let gen2 = {
            let mut g = MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner());
            reserve_mt760(&mut g, "ifaceB").unwrap()
        };
        assert_eq!(gen2, 2);
        // A late frame from the old listener is rejected; the new generation's frame is stored.
        assert!(matches!(accept_mt760(1, &mt760(10, 0x02)), Accept::Stale));
        assert!(matches!(accept_mt760(gen2, &mt760(82, 0x01)), Accept::Stored));
        assert_eq!(MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner()).reading.unwrap().percent, 82);
        // Once stopped (receiver removed), even the current generation's frame is rejected, so a
        // stale wakeup cannot bring the device back.
        stop_mt760(true);
        assert!(matches!(accept_mt760(gen2, &mt760(83, 0x01)), Accept::Stale));
        assert!(cached_mt760().is_none());
        // Leave the shared slot clean for the other tests.
        let mut g = MT760_SLOT.lock().unwrap_or_else(|e| e.into_inner());
        *g = Mt760Slot { generation: 0, path: None, running: false, reading: None, last_report: None, seen: None };
    }
}
