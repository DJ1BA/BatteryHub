//! Classic-Bluetooth RFCOMM plumbing for the Sony MDR driver, and the poll of the headphones that
//! speak it. Trimmed from ferloom 64b34d0 (src/drivers/bt_link.rs) to what Sony needs; the session
//! rate limit follows krisgfx9 f9848661 (bt_session_gate.h).
//!
//! Connecting takes seconds and fails while a device is busy or out of range, so every session runs
//! on its own thread with one deadline across the connect and the exchange, and a poll only reports
//! the latest answer - it never waits for Sony. A device is asked at most once every five minutes in
//! normal work, and a device that does not answer is left alone for 5, 10, 20, then 30 minutes.
//!
//! A reading is stored under the key the generic Bluetooth fallback uses ("bt:{container}"), so the
//! name, icon, history and settings stay with the device, and a failed RFCOMM session leaves the
//! Windows fallback free to report it. Two devices with the same name have different containers and
//! stay apart.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::Win32::Devices::Bluetooth::{AF_BTH, BTHPROTO_RFCOMM, SOCKADDR_BTH};
use windows::Win32::Devices::Properties::DEVPKEY_Device_FriendlyName;
use windows::Win32::Networking::WinSock::{
    FD_SET, FIONBIO, SEND_RECV_FLAGS, SO_ERROR, SO_RCVTIMEO, SO_SNDTIMEO, SOCK_STREAM, SOCKET, SOL_SOCKET, TIMEVAL, WSADATA, WSAEINPROGRESS,
    WSAEWOULDBLOCK, WSAGetLastError, WSAStartup, closesocket, connect, getsockopt, ioctlsocket, recv, select, send, setsockopt, socket,
};
use windows::core::{GUID, PSTR};

use super::sdi::{CLASS_OF_DEVICE, DevSet, IS_CONNECTED};
use crate::device::{Buds, DeviceKind, DeviceStatus, PollContext};
use crate::util::Deadline;

/// The two RFCOMM services the Sony Headphones Connect app uses (Gadgetbridge).
pub(super) const SERVICES: [u128; 2] = [0x96CC203E_5068_46AD_B32D_E316F5E069BA, 0x956C7B26_D49A_4BA8_B03F_B17D393CB6E2];

/// One session per device at most this often in normal work (krisgfx9 f9848661: a session is real
/// traffic on the audio link, and a headset's level changes slowly).
const SESSION_EVERY: u64 = 300;
/// A reading older than this is held (its original time stays); older than KEEP it is dropped and
/// the Windows fallback takes over again.
const FRESH_SECS: u64 = 120;
const KEEP_SECS: u64 = 660;
/// Whole-session budget across the connect and the exchange.
const SESSION_MS: u64 = 8000;
/// At most this many sessions run at once, so a poll never fans out into many connecting threads.
const MAX_CONCURRENT: usize = 2;
const MAX_SLOTS: usize = 128;
const SLOT_IDLE: u64 = 15 * 60;

// ---- RFCOMM -------------------------------------------------------------------------------------

/// A Winsock Bluetooth serial socket, closed on drop.
pub(super) struct Socket(SOCKET);

impl Drop for Socket {
    fn drop(&mut self) {
        unsafe {
            closesocket(self.0);
        }
    }
}

impl Socket {
    /// An RFCOMM connection to `service` of the device at `addr`, waiting at most `ms`.
    pub(super) fn connect(addr: u64, service: u128, ms: u32) -> Option<Self> {
        if ms == 0 { return None; }
        static STARTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*STARTED.get_or_init(|| unsafe { WSAStartup(0x0202, &mut WSADATA::default()) } == 0) {
            return None;
        }
        let s = Socket(unsafe { socket(AF_BTH as i32, SOCK_STREAM, BTHPROTO_RFCOMM as i32) }.ok()?);
        // Port 0: Windows looks the channel up in the device's service records by this id.
        let to = SOCKADDR_BTH { addressFamily: AF_BTH, btAddr: addr, serviceClassId: GUID::from_u128(service), port: 0 };
        // SO_SNDTIMEO applies to send, not a blocking connect. Use nonblocking connect and
        // wait for its completion within the session's remaining time.
        let mut nonblocking = 1u32;
        if unsafe { ioctlsocket(s.0, FIONBIO, &mut nonblocking) } != 0 { return None; }
        if unsafe { connect(s.0, (&raw const to).cast(), size_of::<SOCKADDR_BTH>() as i32) } != 0 {
            let error = unsafe { WSAGetLastError() };
            if !matches!(error, WSAEWOULDBLOCK | WSAEINPROGRESS) { return None; }
            let mut write = FD_SET { fd_count: 1, ..Default::default() };
            write.fd_array[0] = s.0;
            let mut failed = write;
            let timeout = TIMEVAL { tv_sec: (ms / 1000) as i32, tv_usec: ((ms % 1000) * 1000) as i32 };
            if unsafe { select(0, None, Some(&mut write), Some(&mut failed), Some(&timeout)) } <= 0 { return None; }
            let mut error = 0i32;
            let mut len = size_of::<i32>() as i32;
            if unsafe { getsockopt(s.0, SOL_SOCKET, SO_ERROR, PSTR((&raw mut error).cast()), &mut len) } != 0 || error != 0 { return None; }
        }
        nonblocking = 0;
        if unsafe { ioctlsocket(s.0, FIONBIO, &mut nonblocking) } != 0 { return None; }
        s.timeout(SO_SNDTIMEO, ms.min(1000));
        Some(s)
    }

    fn timeout(&self, which: i32, ms: u32) {
        unsafe {
            setsockopt(self.0, SOL_SOCKET, which, Some(&ms.to_le_bytes()));
        }
    }

    pub(super) fn send(&self, data: &[u8]) -> bool {
        unsafe { send(self.0, data, SEND_RECV_FLAGS(0)) == data.len() as i32 }
    }

    /// The next bytes, waiting at most `ms`; None when the time is up or the link closed.
    pub(super) fn recv(&self, ms: u32) -> Option<Vec<u8>> {
        self.timeout(SO_RCVTIMEO, ms.max(1)); // 0 would wait for ever
        let mut chunk = [0u8; 512];
        let n = unsafe { recv(self.0, &mut chunk, SEND_RECV_FLAGS(0)) };
        (n > 0).then(|| chunk[..n as usize].to_vec())
    }
}

/// The transport a session runs over: the real RFCOMM socket, or a scripted link in tests.
pub(super) trait Link {
    fn send(&self, data: &[u8]) -> bool;
    fn recv(&self, ms: u32) -> Option<Vec<u8>>;
}

impl Link for Socket {
    fn send(&self, data: &[u8]) -> bool {
        Socket::send(self, data)
    }
    fn recv(&self, ms: u32) -> Option<Vec<u8>> {
        Socket::recv(self, ms)
    }
}

/// Accumulates input bytes (within the session deadline) until `find` accepts a whole frame. Split
/// and coalesced RFCOMM reads are handled by re-scanning the growing buffer; an unrelated or partial
/// frame is skipped, never parsed as a battery. The buffer is bounded so a chatty link cannot grow it
/// without limit.
pub(super) fn read_until<T>(socket: &impl Link, end: &Deadline, find: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        if let Some(v) = find(&buf) {
            return Some(v);
        }
        if end.left_ms() == 0 || buf.len() > 8192 {
            return None;
        }
        let more = socket.recv(end.left_ms())?;
        buf.extend(more);
    }
}

/// One RFCOMM battery protocol. The first model that matches a device reads it, so a container never
/// opens two protocols at once; the specific matchers come before any broad one.
pub(super) struct Model {
    pub matches: fn(&Device) -> bool,
    pub read: fn(&Device, &Deadline) -> Option<Reading>,
    pub kind: DeviceKind,
    pub thread: &'static str,
}

/// The first match reads the device. The Sony / Melody / FreeBuds matchers restrict by service and
/// model name, so a container opens at most one protocol and a random device is never paged.
const MODELS: &[Model] = &[super::sony_mdr::MODEL, super::oppo_melody::MODEL, super::huawei_freebuds::MODEL];

// ---- connected Sony headphones ------------------------------------------------------------------

/// A classic Bluetooth device Windows reports as connected, with the services it exposes.
#[derive(Clone, Debug, Default)]
pub(super) struct Device {
    pub addr: u64,
    pub name: String,
    pub container: String,
    /// Class of Device (major class in bits 8..13), 0 when unknown.
    pub class: u32,
    pub services: Vec<u128>,
    /// One of the profile nodes carries Sony's vendor id.
    pub sony: bool,
}

impl Device {
    pub(super) fn has(&self, service: u128) -> bool {
        self.services.contains(&service)
    }
    /// Audio class, or no class to go by.
    pub(super) fn audio(&self) -> bool {
        self.class == 0 || (self.class >> 8) & 0x1F == 0x04
    }
}

/// `(address, service, Sony's)` of a profile node:
/// "BTHENUM\{uuid}_VID&0002054C_PID&0D58\8&..&0&AABBCCDDEEFF_C00000000". Sony's vendor id appears
/// with source 2 (USB) on most models and source 1 (Bluetooth SIG) on others such as the WF-C510
/// (krisgfx9 2e53b979); both are accepted.
fn service_node(id: &str) -> Option<(u64, u128, bool)> {
    let id = id.to_ascii_uppercase();
    let uuid = id.strip_prefix("BTHENUM\\{")?.get(..36)?.replace('-', "");
    let end = id.rfind("_C00000000")?;
    let addr = u64::from_str_radix(id.get(end.checked_sub(12)?..end)?, 16).ok()?;
    let sony = id.contains("_VID&0002054C_") || id.contains("_VID&0001054C_");
    Some((addr, u128::from_str_radix(&uuid, 16).ok()?, sony))
}

/// Connected classic devices that look like Sony audio: a Sony vendor id on a profile node, or one
/// of the two known services, and an audio class (a name or vendor id alone is not enough - Sony's
/// id is also on its game pads).
fn connected() -> Vec<Device> {
    let Some(set) = DevSet::present(Some("BTHENUM")) else { return Vec::new() };
    let mut devices: BTreeMap<u64, Device> = BTreeMap::new();
    let mut services = Vec::new();
    for n in set.nodes() {
        if let Some(s) = service_node(&n.instance_id) {
            services.push(s);
            continue;
        }
        let Some(hex) = n.instance_id.strip_prefix("BTHENUM\\DEV_").and_then(|r| r.get(..12)) else { continue };
        let Ok(addr) = u64::from_str_radix(hex, 16) else { continue };
        if !n.boolean(&IS_CONNECTED).unwrap_or(false) {
            continue; // never page a device that is not connected
        }
        let name = n.string(&DEVPKEY_Device_FriendlyName).unwrap_or_default();
        let container = n.container().unwrap_or_else(|| n.instance_id.clone());
        let class = n.u32(&CLASS_OF_DEVICE).unwrap_or(0);
        devices.insert(addr, Device { addr, name, container, class, ..Default::default() });
    }
    for (addr, service, sony) in services {
        if let Some(d) = devices.get_mut(&addr) {
            d.services.push(service);
            d.sony |= sony;
        }
    }
    devices.into_values().filter(|d| MODELS.iter().any(|m| (m.matches)(d))).collect()
}

// ---- readings -----------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub(super) struct Reading {
    pub percent: i32,
    pub charging: bool,
    pub charge_reported: bool,
    pub buds: Option<Buds>,
    /// Unix time of the actual report behind this reading.
    pub measured_at: u64,
}

impl Reading {
    pub(super) fn level(percent: i32, charging: bool) -> Self {
        Self { percent, charging, charge_reported: true, buds: None, measured_at: 0 }
    }
    /// Earbuds show their weaker bud; None when neither bud reports.
    pub(super) fn earbuds(buds: Buds) -> Option<Self> {
        let (percent, charging) = buds.weaker().or(buds.case)?;
        Some(Self { percent, charging, charge_reported: true, buds: Some(buds), measured_at: 0 })
    }
}

#[derive(Default)]
struct Slot {
    /// Unix time when the next session may open.
    next: u64,
    failures: u32,
    running: bool,
    last: Option<Reading>,
    accessed: u64,
    /// The session generation this slot last started. A worker only writes back while its captured
    /// generation still matches, so a stale result from a previous connection can never overwrite a
    /// newer device's slot.
    generation: u64,
    /// The link disappeared or the machine resumed while its worker was running.
    invalidated: bool,
}

static SLOTS: Mutex<Option<BTreeMap<String, Slot>>> = Mutex::new(None);
/// Full reads so far, so a device that missed one (it was away) is asked again at once.
static READS: AtomicU32 = AtomicU32::new(0);
/// Monotonic session counter: each started session gets a unique, increasing generation.
static GEN: AtomicU64 = AtomicU64::new(0);

fn with_slots<R>(f: impl FnOnce(&mut BTreeMap<String, Slot>) -> R) -> R {
    let mut g = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Default::default))
}

/// Seconds until the next session after `failures` failed ones (5, 10, 20, then 30 min).
fn backoff(failures: u32) -> u64 {
    (SESSION_EVERY << (failures.saturating_sub(1)).min(3)).min(1800)
}

/// Writes a session result back only while `gen` still owns the slot. A stale generation (the device
/// reconnected and a newer session started, or the slot was dropped) is ignored, so an old result can
/// never overwrite a newer device's state. Returns whether it was applied. Pure: unit-tested.
fn complete_session(slots: &mut BTreeMap<String, Slot>, id: &str, sess_gen: u64, got: Option<Reading>, done: u64) -> bool {
    let Some(slot) = slots.get_mut(id) else { return false };
    if slot.generation != sess_gen {
        return false;
    }
    slot.running = false;
    if std::mem::take(&mut slot.invalidated) {
        return false;
    }
    match got {
        Some(mut r) => {
            r.measured_at = done;
            slot.failures = 0;
            slot.next = done + SESSION_EVERY;
            slot.last = Some(r);
        }
        None => {
            slot.failures += 1;
            slot.next = done + backoff(slot.failures);
        }
    }
    true
}

fn invalidate_sessions(slots: &mut BTreeMap<String, Slot>, present: &BTreeSet<&str>, resume: bool) {
    slots.retain(|id, slot| {
        if resume || !present.contains(id.as_str()) {
            slot.last = None;
            slot.next = 0;
            slot.failures = 0;
            slot.invalidated = slot.running;
        }
        slot.running || present.contains(id.as_str())
    });
}

fn reserve_slot(slots: &mut BTreeMap<String, Slot>, id: &str, now: u64) -> bool {
    slots.retain(|key, slot| key == id || slot.running || now.saturating_sub(slot.accessed) < SLOT_IDLE);
    if slots.len() >= MAX_SLOTS && !slots.contains_key(id) {
        let oldest = slots.iter().filter(|(_, slot)| !slot.running).min_by_key(|(_, slot)| slot.accessed).map(|(key, _)| key.clone());
        let Some(oldest) = oldest else { return false };
        slots.remove(&oldest);
    }
    slots.entry(id.to_string()).or_default().accessed = now;
    true
}

/// The row of the device with the container `container`. A held reading keeps its original time and
/// is marked held, so it adds no history point and drives no charging rule.
fn status(container: &str, name: String, kind: DeviceKind, r: Reading, held: bool) -> DeviceStatus {
    let detail = r.buds.map_or_else(String::new, |b| {
        let case = b.case.map(|(p, c)| format!("case {p}%{}", if c { " ⚡" } else { "" })).unwrap_or_default();
        format!("{}  {case}", b.text())
    });
    DeviceStatus {
        key: format!("bt:{container}"),
        bt_container: container.to_string(),
        name,
        kind: if r.buds.is_some() { DeviceKind::Earbuds } else { kind },
        via: "Bluetooth".into(),
        percent: r.percent,
        measured_at: Some(r.measured_at),
        charging: r.charging,
        charge_reported: r.charge_reported && !held,
        charge_cached: held,
        measurement_held: held,
        buds: r.buds,
        detail,
        grace_sec: 300,
        ..Default::default()
    }
}

pub fn poll(ctx: &mut PollContext) {
    READS.fetch_add(1, Ordering::Relaxed);
    let devices = connected();
    let now = crate::history::now_secs();
    // Forget devices that disconnected (krisgfx9 f9848661 Keep): a reconnect is asked again at once,
    // and a gone device's cached reading no longer suppresses the Windows fallback.
    let present: BTreeSet<&str> = devices.iter().map(|d| d.container.as_str()).collect();
    with_slots(|slots| invalidate_sessions(slots, &present, ctx.fresh_power));
    if devices.is_empty() {
        return;
    }
    for d in devices {
        // Already read by its own driver over HID on the same link: leave it alone.
        if ctx.out.iter().any(|o| o.bt_container == d.container && o.connected) {
            continue;
        }
        // One protocol per container: the first matching model reads it, never two at once.
        let Some(model) = MODELS.iter().find(|m| (m.matches)(&d)) else { continue };
        let id = d.container.clone();
        let start = with_slots(|slots| {
            if !reserve_slot(slots, &id, now) {
                return None;
            }
            let running = slots.values().filter(|s| s.running).count();
            let slot = slots.get_mut(&id).unwrap();
            if slot.running || now < slot.next || running >= MAX_CONCURRENT {
                return None;
            }
            let sess_gen = GEN.fetch_add(1, Ordering::Relaxed) + 1;
            slot.running = true;
            slot.generation = sess_gen;
            slot.invalidated = false;
            slot.next = now + SESSION_EVERY; // provisional; the session fixes it on completion
            Some(sess_gen)
        });
        if let Some(sess_gen) = start {
            let device = d.clone();
            let id2 = id.clone();
            let read = model.read;
            let spawned = std::thread::Builder::new()
                .name(model.thread.into())
                .stack_size(64 * 1024)
                .spawn(move || {
                    let end = Deadline::in_ms(SESSION_MS);
                    let got = read(&device, &end);
                    let done = crate::history::now_secs();
                    with_slots(|slots| {
                        complete_session(slots, &id2, sess_gen, got, done);
                    });
                });
            if spawned.is_err() {
                // The thread never started: free the running slot so the device is not stuck forever.
                with_slots(|slots| {
                    if let Some(slot) = slots.get_mut(&id)
                        && slot.generation == sess_gen
                    {
                        slot.running = false;
                    }
                });
            }
        }
        // Report the latest answer without waiting: a fresh one enriches the entry, an older one is
        // held, and none leaves the Windows fallback free to report the device.
        let last = with_slots(|slots| slots.get(&id).and_then(|s| s.last));
        if let Some(r) = last {
            let age = now.saturating_sub(r.measured_at);
            if age < KEEP_SECS {
                ctx.out.push(status(&d.container, d.name.clone(), model.kind, r, ctx.fresh_power || age >= FRESH_SECS));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_nodes_accept_both_sony_vendor_sources() {
        let id = r"BTHENUM\{96cc203e-5068-46ad-b32d-e316f5e069ba}_VID&0002054c_PID&0d58\8&2f3a&0&AC800A123456_C00000000";
        assert_eq!(service_node(id), Some((0xAC800A123456, SERVICES[0], true)));
        // WF-C510: vendor id with source 1 (Bluetooth SIG), the second service (krisgfx9 2e53b979).
        let c510 = r"BTHENUM\{956c7b26-d49a-4ba8-b03f-b17d393cb6e2}_VID&0001054c_PID&0d58\8&1&0&001122334455_C00000000";
        assert_eq!(service_node(c510), Some((0x001122334455, SERVICES[1], true)));
        let local = r"BTHENUM\{00001101-0000-1000-8000-00805F9B34FB}_LOCALMFG&0000\8&1&0&001122334455_C00000000";
        assert_eq!(service_node(local), Some((0x001122334455, 0x00001101_0000_1000_8000_00805F9B34FB, false)));
        assert_eq!(service_node(r"BTHENUM\DEV_AC800A123456\8&1&0&BLUETOOTHDEVICE_AC800A123456"), None);
        assert_eq!(service_node(r"BTHENUM\{short"), None);
    }

    #[test]
    fn only_audio_sony_devices_match() {
        let mut pad = Device { class: 0x002508, sony: true, ..Default::default() }; // gamepad major class 5
        assert!(!pad.audio());
        pad.services.push(SERVICES[0]);
        // A known service still matches even without the audio class (the service is Sony's own).
        assert!(SERVICES.iter().any(|&s| pad.has(s)));
        let headset = Device { class: 0x00240414, sony: true, ..Default::default() };
        assert!(headset.audio() && headset.sony);
        // Sony vendor id on a non-audio device without a known service is not enough.
        let other = Device { class: 0x002508, sony: true, ..Default::default() };
        assert!(!(other.sony && other.audio()) && !SERVICES.iter().any(|&s| other.has(s)));
    }

    #[test]
    fn backoff_grows_then_caps() {
        assert_eq!((backoff(1), backoff(2), backoff(3), backoff(4), backoff(9)), (300, 600, 1200, 1800, 1800));
    }

    #[test]
    fn slots_evict_idle_and_preserve_running() {
        let now = 100_000;
        let mut slots = BTreeMap::from([
            ("running".to_string(), Slot { running: true, accessed: now - SLOT_IDLE - 1, ..Default::default() }),
            ("stale".to_string(), Slot { accessed: now - SLOT_IDLE - 1, ..Default::default() }),
        ]);
        assert!(reserve_slot(&mut slots, "fresh", now));
        assert!(!slots.contains_key("stale"));
        assert!(slots.contains_key("running"));
        for index in 0..MAX_SLOTS {
            assert!(reserve_slot(&mut slots, &index.to_string(), now));
        }
        assert_eq!(slots.len(), MAX_SLOTS);
        assert!(slots.contains_key("running"));
    }

    #[test]
    fn a_held_reading_keeps_its_time_and_drives_no_rule() {
        let r = Reading { percent: 70, charging: true, charge_reported: true, buds: None, measured_at: 1000 };
        let held = status("{C}", "WH-1000XM5".into(), DeviceKind::Headset, r, true);
        assert_eq!((held.percent, held.measured_at, held.measurement_held, held.charge_cached), (70, Some(1000), true, true));
        assert_eq!(crate::charge_sleep::Charge::from_reading(&held), crate::charge_sleep::Charge::Unknown);
        let fresh = status("{C}", "WH-1000XM5".into(), DeviceKind::Headset, r, false);
        assert!(!fresh.measurement_held && fresh.charge_reported);
        assert_eq!(crate::charge_sleep::Charge::from_reading(&fresh), crate::charge_sleep::Charge::Charging);
        // The key is the container, so two same-named devices stay apart.
        assert_eq!(held.key, "bt:{C}");
        assert_eq!(fresh.bt_container, "{C}");
    }

    #[test]
    fn case_only_battery_is_visible_and_a_level_without_charge_is_unknown() {
        let buds = Buds { left: -1, right: -1, case: Some((61, false)), ..Default::default() };
        let mut r = Reading::earbuds(buds).unwrap();
        assert_eq!(r.percent, 61);
        r.charge_reported = false;
        let row = status("{C}", "FreeBuds 6".into(), DeviceKind::Earbuds, r, false);
        assert_eq!(row.buds.unwrap().case, Some((61, false)));
        assert_eq!(crate::charge_sleep::Charge::from_reading(&row), crate::charge_sleep::Charge::Unknown);
    }

    #[test]
    fn a_stale_session_cannot_overwrite_a_newer_generation() {
        let mut slots = BTreeMap::new();
        slots.insert("{C}".to_string(), Slot { running: true, generation: 1, ..Default::default() });
        // The current generation's result is applied and frees the slot.
        assert!(complete_session(&mut slots, "{C}", 1, Some(Reading::level(70, false)), 1000));
        assert_eq!(slots["{C}"].last.unwrap().percent, 70);
        assert!(!slots["{C}"].running);
        // A reconnect starts generation 2 with its own fresh reading and a running session.
        let s = slots.get_mut("{C}").unwrap();
        s.generation = 2;
        s.running = true;
        s.last = Some(Reading::level(40, false));
        // The old generation-1 worker completes late: it must NOT overwrite generation 2's state.
        assert!(!complete_session(&mut slots, "{C}", 1, Some(Reading::level(99, true)), 2000));
        assert_eq!(slots["{C}"].last.unwrap().percent, 40);
        assert!(slots["{C}"].running);
        assert_eq!(slots["{C}"].generation, 2);
        // The current generation completes normally.
        assert!(complete_session(&mut slots, "{C}", 2, Some(Reading::level(45, false)), 2100));
        assert_eq!(slots["{C}"].last.unwrap().percent, 45);
        assert!(!slots["{C}"].running);
        // A failure backs off; a dropped slot (device gone) ignores any completion.
        assert!(complete_session(&mut slots, "{C}", 2, None, 2200));
        assert_eq!(slots["{C}"].failures, 1);
        assert!(!complete_session(&mut slots, "{gone}", 5, Some(Reading::level(10, false)), 3000));
    }

    #[test]
    fn disconnected_or_pre_resume_worker_cannot_restore_an_old_reading() {
        for resume in [false, true] {
            let mut slots = BTreeMap::from([("{C}".into(), Slot { running: true, generation: 1, last: Some(Reading::level(70, true)), next: 9999, ..Default::default() })]);
            let present = if resume { BTreeSet::from(["{C}"]) } else { BTreeSet::new() };
            invalidate_sessions(&mut slots, &present, resume);
            assert!(slots["{C}"].running); // still occupies one of two worker slots
            assert!(slots["{C}"].last.is_none());
            assert!(!complete_session(&mut slots, "{C}", 1, Some(Reading::level(99, true)), 2000));
            assert!(!slots["{C}"].running);
            assert!(slots["{C}"].last.is_none());
            assert_eq!(slots["{C}"].next, 0);
        }
    }
}
