//! Sony DualShock 4 / DualSense / DualSense Edge (VID 054C), USB or Bluetooth.
//! The battery is part of the regular input report:
//!   DualShock 4: USB report 01 byte 30, Bluetooth report 11 byte 32: bits 0-3 level, bit 4 cable
//!   DualSense:   USB report 01 byte 53, Bluetooth report 31 byte 54: bits 0-3 level (0-10), bits 4-7 state
//! Over Bluetooth both send a reduced report until a feature report (05, calibration) is read.
//! Layout reference: Linux drivers/hid/hid-playstation.c.
//!
//! Source and transport are confirmed from the PnP parent chain (sdi::ancestry_of_interface), not
//! from the report length alone: DSX's virtual DualSense (Nefarius ViGEm bus) presents a USB HID
//! gamepad whose battery is fixed at "full", while HidHide can hide the physical Bluetooth
//! interface. A confirmed virtual controller never replaces or duplicates a physical reading and
//! never reaches the history; with no physical telemetry the device shows "No fresh data".
//!
//! While a physical controller is hidden (HidHide) or only the virtual one is visible, the
//! read-only DSX status interface (drivers::dsx, loopback UDP GetDSXStatus) is the fallback
//! source: one row per gamepad labelled "Via DSX", the transport DSX confirms, no charging claim.
//! Direct HID readings always win; the fixed virtual "full" is never used as a battery.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::drivers::dsx;
use crate::drivers::sdi::{self, DevSet};
use crate::hid::{HidColl, HidDev};
use crate::ps_id;
use crate::util::{Deadline, clamp100, fnv1a, hex4};

fn is_ds4(pid: u16) -> bool {
    matches!(pid, 0x05C4 | 0x09CC | 0x0BA0)
}
fn is_dualsense(pid: u16) -> bool {
    matches!(pid, 0x0CE6 | 0x0DF2)
}

fn model_name(pid: u16) -> &'static str {
    if is_ds4(pid) {
        "DualShock 4"
    } else if pid == 0x0DF2 {
        "DualSense Edge"
    } else {
        "DualSense"
    }
}

/// What the PnP ancestry proves about one collection.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    /// Physical Bluetooth link (BTHENUM / BTHLEDEVICE ancestor).
    Bluetooth,
    /// Physical USB chain (USB ancestors, no virtual bus).
    Usb,
    /// Software-created device on a root-enumerated virtual bus (DSX / ViGEm and the like).
    Virtual,
    /// PnP metadata unavailable: the transport is guessed from the report length, not confirmed.
    Unknown,
}

fn source_of(c: &HidColl) -> Source {
    match sdi::ancestry_of_interface(&c.path) {
        Some(a) if a.virtual_bus => Source::Virtual,
        Some(a) if a.bluetooth => Source::Bluetooth,
        Some(a) if a.usb => Source::Usb,
        _ => Source::Unknown,
    }
}

/// What to do with one collection. Pure: the scenarios (Bluetooth alone, Bluetooth next to a
/// virtual USB controller, virtual only, two physical controllers) are unit-tested through it.
#[derive(Debug, PartialEq)]
enum Action {
    /// Read the battery; `bt` selects the report format and the confirmed transport.
    Read { bt: bool },
    /// A physical controller of the same model is present: the virtual one stays silent.
    SkipDuplicate,
    /// Only the virtual controller exists: show the device without a level, never a fake 100%.
    NoData,
}

fn plan(src: Source, pid: u16, in_len: u16, physical_pids: &[u16]) -> Action {
    match src {
        Source::Virtual => {
            if physical_pids.contains(&pid) {
                Action::SkipDuplicate
            } else {
                Action::NoData
            }
        }
        Source::Bluetooth => Action::Read { bt: true },
        Source::Usb => Action::Read { bt: false },
        Source::Unknown => Action::Read { bt: in_len > 64 },
    }
}

#[derive(Debug, PartialEq)]
enum Report {
    /// Battery percent, charging, full (state 0x2 / DS4 level 11 on the cable: full, NOT charging).
    Battery(i32, bool, bool),
    /// Battery level was present but the charge state was unknown or a charging error.
    UnverifiedBattery(i32),
    /// The DS4 wireless adapter answered without a controller paired to it.
    NoController,
    /// Not a report that carries the battery (or the reduced Bluetooth report).
    Other,
}

/// Decodes one input report: DS4 USB 01 byte 30 / BT 11 byte 32 (bits 0-3 level, bit 4 cable),
/// DualSense USB 01 byte 53 / BT 31 byte 54 (bits 0-3 level 0-10, bits 4-7 state).
fn decode_report(pid: u16, bt: bool, r: &[u8]) -> Report {
    let (usb_at, bt_id, bt_at) = if is_ds4(pid) { (30, 0x11, 32) } else { (53, 0x31, 54) };
    let at = match r.first() {
        Some(0x01) if !bt => usb_at,
        Some(id) if *id == bt_id => bt_at,
        _ => return Report::Other,
    };
    let Some(&b) = r.get(at) else { return Report::Other };
    let level = (b & 0x0F) as i32;
    if is_ds4(pid) {
        if pid == 0x0BA0 && b == 0 {
            return Report::NoController;
        }
        let cable = b & 0x10 != 0;
        if cable && level >= 11 {
            Report::Battery(100, false, true)
        } else if cable {
            Report::Battery(clamp100(level * 10), true, false)
        } else {
            Report::Battery(clamp100(level * 10 + 5), false, false)
        }
    } else {
        // hid-playstation: capacity from the level bits; state 1 charging, state 2 full.
        let pct = clamp100(level * 10 + 5);
        match b >> 4 {
            0x1 => Report::Battery(pct, true, false),
            0x2 => Report::Battery(pct, false, true),
            0x0 => Report::Battery(pct, false, false),
            _ => Report::UnverifiedBattery(pct),
        }
    }
}

/// The controller's own address from the read-only pairing-info feature report (0x09, 20 bytes;
/// Linux hid-playstation `DS_FEATURE_REPORT_PAIRING_INFO`, `dualsense_get_mac_address`). Bytes
/// 1..7 carry the address in little-endian order (the kernel prints it reversed, `%pMR`); the
/// canonical form is the reversed byte string. On Bluetooth the last four bytes are a CRC32
/// over the first 16 bytes prefixed with seed 0xA3 (`ps_get_report` / `ps_check_crc32`); USB
/// has no CRC. Any mismatch yields None and the battery reading stays usable. The paired host's
/// address and virtual-controller data are never used. Pure: unit-tested.
fn decode_mac_report(bt: bool, r: &[u8]) -> Option<String> {
    if r.len() != 20 || r[0] != 0x09 {
        return None;
    }
    if bt {
        // Linux: crc32_le(0xFFFFFFFF, [0xA3] ++ r[..16]) then inverted = the IEEE CRC-32 of
        // the seed-prefixed payload (install::crc32).
        let mut prefixed = [0u8; 17];
        prefixed[0] = 0xA3;
        prefixed[1..].copy_from_slice(&r[..16]);
        if crate::install::crc32(&prefixed) != u32::from_le_bytes(r[16..20].try_into().ok()?) {
            return None;
        }
    }
    let mac: String = r[1..7].iter().rev().map(|b| format!("{b:02x}")).collect();
    dsx::canonical_mac(&mac)
}

/// One read-only GET_FEATURE 0x09 (pairing info). HidD_GetFeature requires a buffer of
/// HIDP_CAPS.FeatureReportByteLength — the collection's largest feature report, which on a
/// DualSense is longer than the 20-byte pairing report — so the request is sized by the
/// collection, not by the report. Only the first 20 bytes are the frame; the tail is Windows
/// padding and takes no part in the id / length / address / CRC checks. `get` is the API call.
/// Pure apart from `get`: unit-tested through the collection's feature length.
fn pairing_info(feat_len: usize, bt: bool, get: impl FnOnce(&mut [u8]) -> bool) -> Option<String> {
    if feat_len == 0 {
        return None;
    }
    let mut buf = vec![0u8; feat_len];
    buf[0] = 0x09;
    if !get(&mut buf) {
        return None;
    }
    decode_mac_report(bt, buf.get(..20)?)
}

/// Verified addresses per HID interface path. A successful read is reused while the interface is
/// present; a failed one is retried at most once per MAC_RETRY. Entries are dropped on a full
/// read when the interface disappeared, so a replugged (possibly different) controller is
/// re-read. The request itself runs on the poll worker thread, never on the UI thread.
struct MacEntry {
    mac: Option<String>,
    tried: Instant,
}

static MAC_CACHE: Mutex<Option<HashMap<String, MacEntry>>> = Mutex::new(None);
const MAC_RETRY: Duration = Duration::from_secs(60);

/// Some(Some(mac)) = a verified cache hit; Some(None) = a recent failure, do not retry yet;
/// None = no recent attempt, a read is due. Pure: unit-tested.
fn mac_cached(cache: &HashMap<String, MacEntry>, path: &str, now: Instant) -> Option<Option<String>> {
    let e = cache.get(path)?;
    if e.mac.is_some() || now.duration_since(e.tried) < MAC_RETRY { Some(e.mac.clone()) } else { None }
}

/// The verified canonical MAC of one physically confirmed DualSense / Edge collection, from the
/// cache or one read-only GET_FEATURE 0x09. A successful verification is also persisted for the
/// rule's cold start; a failure keeps the battery poll working and is retried later.
fn controller_mac(d: &HidDev, c: &HidColl, bt: bool) -> Option<String> {
    let now = Instant::now();
    if let Ok(cache) = MAC_CACHE.lock()
        && let Some(map) = cache.as_ref()
    {
        match mac_cached(map, &c.path, now) {
            Some(mac) => return mac,
            None => {}
        }
    }
    let feature = pairing_info(c.feat_len() as usize, bt, |buf| d.get_feature_raw(buf));
    // Bluetooth's remote device address is also present in the physical PnP parent chain.
    // It is independent of the HID collection and available even if feature 0x09 is blocked.
    let pnp = bt.then(|| sdi::ancestry_of_interface(&c.path)).flatten()
        .and_then(|a| a.bluetooth_address).and_then(|m| dsx::canonical_mac(&m));
    let mac = match (feature, pnp) {
        (Some(feature), Some(pnp)) if feature != pnp => None,
        (feature, pnp) => feature.or(pnp),
    };
    if let Ok(mut cache) = MAC_CACHE.lock() {
        cache.get_or_insert_with(HashMap::new).insert(c.path.clone(), MacEntry { mac: mac.clone(), tried: now });
    }
    if let Some(m) = &mac
        && let Some(id) = ps_id::id_of(c.pid, m)
    {
        ps_id::remember(&format!("ps:{}:{}", hex4(c.pid), fnv1a(&c.path)), &id);
    }
    mac
}

/// A physical Sony controller Windows shows (its PnP devnode is present) but whose HID interface
/// this process cannot enumerate — typically hidden by a filter driver such as HidHide.
#[derive(Clone, Debug, PartialEq)]
pub struct HiddenPhysical {
    pub pid: u16,
    /// Confirmed Bluetooth link (BTHENUM ancestor); otherwise a physical USB chain.
    pub bt: bool,
    /// The HID devnode instance id: a stable key for the "no fresh data" row when DSX never
    /// answered (no MAC identity is known then).
    pub instance: String,
    /// Physical container and remote Bluetooth address, when Windows can prove them.
    pub container: Option<String>,
    pub mac: Option<String>,
}

/// The HID device-interface path prefix a HID devnode instance maps to. The interface path is
/// `\\?\hid#<instance, lowercased, '\'→'#'>#{class guid}`; a devnode is enumerable by this process
/// exactly when some present interface path starts with this prefix. Pure: unit-tested.
fn hid_path_prefix(instance_id: &str) -> String {
    let lower = instance_id.to_ascii_lowercase().replace('\\', "#");
    format!("\\\\?\\{lower}")
}

/// Decides whether a Sony HID devnode is a physical controller this process cannot read. Returns
/// the link (true = Bluetooth) when present-but-unreadable, None when virtual, not physical, or
/// successfully opened. `opened` are the interface paths of the collections the process actually
/// enumerated (opened). A filter such as HidHide may leave the path enumerable but block opening,
/// so "not opened" - not "not enumerable" - is the signal. Pure: unit-tested.
fn hidden_decision(instance_id: &str, a: &sdi::Ancestry, opened: &[String]) -> Option<bool> {
    if a.virtual_bus || (!a.bluetooth && !a.usb) {
        return None;
    }
    let prefix = hid_path_prefix(instance_id);
    if opened.iter().any(|p| p.starts_with(&prefix)) {
        return None; // opened successfully: a readable physical controller, handled normally
    }
    Some(a.bluetooth)
}

/// Cached per HID rescan (cleared by `forget_hidden`): physical Sony controllers present in PnP
/// that this process could not open. Reuses the existing enumeration once per rescan; no separate
/// poll is added. `opened` are the paths of the collections the current poll enumerated.
static HIDDEN: std::sync::Mutex<Option<Vec<HiddenPhysical>>> = std::sync::Mutex::new(None);

pub fn forget_hidden() {
    if let Ok(mut h) = HIDDEN.lock() {
        *h = None;
    }
}

pub fn hidden_physical(opened: &[String]) -> Vec<HiddenPhysical> {
    if let Ok(h) = HIDDEN.lock()
        && let Some(hit) = h.as_ref()
    {
        return hit.clone();
    }
    let found = lookup_hidden(opened);
    if let Ok(mut h) = HIDDEN.lock() {
        *h = Some(found.clone());
    }
    found
}

fn lookup_hidden(opened: &[String]) -> Vec<HiddenPhysical> {
    let accessible: Vec<_> = opened.iter().filter(|p| crate::report::parse_ids(p).is_some_and(|(v, pid)| v == 0x054C && (is_ds4(pid) || is_dualsense(pid))))
        .filter_map(|path| {
            let a = sdi::ancestry_of_interface(path)?;
            (!a.virtual_bus && (a.bluetooth || a.usb)).then(|| (sdi::container_of_interface(path), a.bluetooth_address))
        }).collect();
    let opened: Vec<String> = opened.iter().map(|p| p.to_ascii_lowercase()).collect();
    let mut out: Vec<HiddenPhysical> = Vec::new();
    let Some(set) = DevSet::present(Some("HID")) else { return out };
    for n in set.nodes() {
        let inst = &n.instance_id;
        if !inst.to_ascii_uppercase().starts_with("HID\\") {
            continue;
        }
        let Some((vid, pid)) = crate::report::parse_ids(inst) else { continue };
        if vid != 0x054C || !(is_ds4(pid) || is_dualsense(pid)) {
            continue;
        }
        let Some(a) = sdi::ancestry_of_devnode(inst) else { continue };
        let Some(bt) = hidden_decision(inst, &a, &opened) else { continue };
        let container = n.container();
        let mac = a.bluetooth_address.and_then(|m| dsx::canonical_mac(&m));
        // A composite controller can have additional non-openable HID collections. One
        // readable collection of this physical container/address is sufficient.
        if accessible.iter().any(|(c, m)| same_physical_container(container.as_deref(), mac.as_deref(), c.as_deref(), m.as_deref())) {
            continue;
        }
        if !out.iter().any(|h| h.pid == pid && h.bt == bt && same_physical_container(container.as_deref(), mac.as_deref(), h.container.as_deref(), h.mac.as_deref())) {
            out.push(HiddenPhysical { pid, bt, instance: inst.clone(), container, mac });
        }
    }
    out
}

fn same_physical_container(container: Option<&str>, mac: Option<&str>, other_container: Option<&str>, other_mac: Option<&str>) -> bool {
    if let (Some(a), Some(b)) = (mac, other_mac) {
        return a == b;
    }
    container.is_some() && container == other_container
}

/// Whether the HidHide filter driver is installed (its service key exists). Used only to name the
/// likely cause in diagnostics; BatteryHub never changes HidHide, DSX or drivers.
pub fn hidhide_installed() -> bool {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_ANY, RegGetValueW};
    use windows::core::w;
    // ImagePath is REG_EXPAND_SZ (RRF_RT_ANY accepts it); the buffer must hold the whole value or
    // RegGetValueW returns ERROR_MORE_DATA, which is not success.
    let mut buf = [0u16; 256];
    let mut size = (buf.len() * 2) as u32;
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SYSTEM\\CurrentControlSet\\Services\\HidHide"),
            w!("ImagePath"),
            RRF_RT_ANY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .is_ok()
}

/// The device entry for a confirmed virtual controller with no physical telemetry available.
/// percent -1 never reaches the history (History::record keeps 0..=100 only). When a physical
/// controller of the same model is present but hidden, the text names that cause instead of a
/// generic "no data", so the widget points at the real reason.
fn no_data(c: &HidColl, hidden: Option<&HiddenPhysical>) -> DeviceStatus {
    let level_text = match hidden {
        Some(_) if hidhide_installed() => crate::i18n::tr("Hidden by HidHide"),
        Some(_) => crate::i18n::tr("Physical controller hidden"),
        None => crate::i18n::tr("No fresh data"),
    };
    DeviceStatus {
        key: format!("ps:{}:{}", hex4(c.pid), fnv1a(&c.path)),
        name: model_name(c.pid).into(),
        hardware_model: Some(model_name(c.pid)),
        kind: DeviceKind::Gamepad,
        via: "Virtual controller".into(),
        percent: -1,
        level_text,
        connected: true,
        vid: 0x054C,
        hw: Some((c.vid, c.pid)),
        ..Default::default()
    }
}

/// One row backed by the DSX status: the confirmed transport (DSX's own ConnectionType), the
/// source label "DSX" (shown as "Via DSX"), and the measurement time. DSX reports no charging
/// state, so charging / full are never claimed from it. `hw` is None: the row lives while DSX
/// reports the controller (or the hold keeps it), not while a HID interface is present.
fn dsx_status(d: &dsx::DsxDevice, percent: i32, at: u64) -> DeviceStatus {
    let via = match d.link {
        Some(dsx::Link::Bluetooth) => "Bluetooth",
        Some(dsx::Link::Usb) => "USB cable",
        Some(dsx::Link::Dongle) => "Wireless adapter",
        // DSX did not confirm the transport: never guess one.
        None => "USB / Bluetooth",
    };
    DeviceStatus {
        key: dsx::row_key(d),
        name: model_name(d.pid).into(),
        hardware_model: Some(model_name(d.pid)),
        kind: DeviceKind::Gamepad,
        via: via.into(),
        source: "DSX".into(),
        percent,
        connected: true,
        measured_at: Some(at),
        vid: 0x054C,
        verified_id: ps_id::id_of(d.pid, &d.mac),
        ..Default::default()
    }
}

/// The DSX fallback for this poll, plus the models it covers (their virtual no-data rows are
/// suppressed: one gamepad keeps exactly one row). Fresh readings when DSX answers; the last
/// confirmed measurement with its original time when DSX closed / timed out / gave no valid
/// level; "No fresh data" after the hold expires while the controller is still present. Empty
/// when every physical controller is readable directly or the setting is off. The query itself
/// is rate-limited inside dsx::probe and reuses this poll cycle.
fn dsx_fallback(
    direct: &std::collections::BTreeMap<u16, usize>,
    hidden: &[HiddenPhysical],
    virtuals: &[&HidColl],
    direct_ids: &[(u16, String)],
) -> (Vec<DeviceStatus>, Vec<u16>) {
    let mut out: Vec<DeviceStatus> = Vec::new();
    let mut covered: Vec<u16> = Vec::new();
    if (hidden.is_empty() && virtuals.is_empty()) || !dsx::enabled() {
        return (out, covered);
    }
    let now = crate::history::now_secs();
    let probe = dsx::probe();
    let last = dsx::last_valid();
    let hidden_pairs: Vec<(u16, bool)> = hidden.iter().map(|h| (h.pid, h.bt)).collect();
    let count = |pid: u16| direct.get(&pid).copied().unwrap_or(0);
    match &probe {
        dsx::Probe::Ok(devs) => {
            for d in dsx::fallback_rows(devs, count, &hidden_pairs, direct_ids) {
                match d.battery {
                    Some(p) => out.push(dsx_status(&d, p, now)),
                    None => {
                        // DSX sees the controller but gives no valid level: hold the last
                        // confirmed measurement, else "no data" - never a fake percent.
                        if let Some((p, link, at)) = dsx::held(&last, now, &d.mac, d.index) {
                            let mut d = d.clone();
                            d.link = link.or(d.link);
                            out.push(DeviceStatus { measurement_held: true, ..dsx_status(&d, p, at) });
                        } else {
                            let mut s = dsx_status(&d, -1, now);
                            s.measured_at = None;
                            s.level_text = crate::i18n::tr("No fresh data");
                            out.push(s);
                        }
                    }
                }
                covered.push(d.pid);
            }
        }
        dsx::Probe::NotListening | dsx::Probe::Timeout => {
            // DSX closed or silent: keep the last confirmed measurement with its original time
            // while it is recent enough and the controller is still present.
            let devs: Vec<dsx::DsxDevice> = last.iter().map(|(d, _)| d.clone()).collect();
            for d in dsx::fallback_rows(&devs, count, &hidden_pairs, direct_ids) {
                if let Some((p, link, at)) = dsx::held(&last, now, &d.mac, d.index) {
                    let mut d = d.clone();
                    d.link = link.or(d.link);
                    out.push(DeviceStatus { measurement_held: true, ..dsx_status(&d, p, at) });
                    covered.push(d.pid);
                }
            }
        }
        dsx::Probe::Disabled => {}
    }
    append_hidden_rows(&mut out, &mut covered, hidden, virtuals, direct, direct_ids);
    (out, covered)
}

/// A PnP-only placeholder must not recreate a DSX row already superseded by direct HID.
/// Identity is derived only from the actual hidden controller, never a remembered DSX row of
/// the same model: another controller may have been connected since then.
fn append_hidden_rows(out: &mut Vec<DeviceStatus>, covered: &mut Vec<u16>, hidden: &[HiddenPhysical], virtuals: &[&HidColl], direct: &std::collections::BTreeMap<u16, usize>, direct_ids: &[(u16, String)]) {
    for h in hidden {
        let identity = h.mac.as_deref().and_then(|mac| ps_id::id_of(h.pid, mac));
        if let Some(mac) = h.mac.as_deref().filter(|_| identity.is_some()) {
            if direct_ids.iter().any(|(pid, id)| *pid == h.pid && id == mac)
                || out.iter().any(|row| row.verified_id.as_ref() == identity.as_ref() && identity.is_some()) {
                continue;
            }
        } else if covered.contains(&h.pid) || virtuals.iter().any(|c| c.pid == h.pid) || direct.contains_key(&h.pid) {
            // An anonymous leftover collection is not evidence of another gamepad. A real second
            // controller with a different address still has its own DSX row above.
            continue;
        }
        let key = if identity.is_some() {
            format!("ps:dsx:{}", h.mac.as_deref().unwrap())
        } else {
            format!("ps:hidden:{}", fnv1a(h.container.as_deref().unwrap_or(&h.instance)))
        };
        out.push(DeviceStatus {
            key,
            name: model_name(h.pid).into(),
            hardware_model: Some(model_name(h.pid)),
            kind: DeviceKind::Gamepad,
            via: if h.bt { "Bluetooth" } else { "USB cable" }.into(),
            percent: -1,
            level_text: crate::i18n::tr("No fresh data"),
            connected: true,
            vid: 0x054C,
            verified_id: identity,
            ..Default::default()
        });
        covered.push(h.pid);
    }
}

fn deduplicate_verified_rows(readings: &mut Vec<DeviceStatus>) {
    if readings.iter().filter(|row| row.verified_id.is_some()).take(2).count() < 2 {
        return;
    }
    let rank = |s: &DeviceStatus| (s.percent >= 0, !s.measurement_held, s.charge_reported, s.source != "DSX", s.charging);
    let mut unique: Vec<DeviceStatus> = Vec::with_capacity(readings.len());
    for row in std::mem::take(readings) {
        if let Some(identity) = row.verified_id.as_deref()
            && let Some(previous) = unique.iter_mut().find(|r| r.verified_id.as_deref() == Some(identity))
        {
            if rank(&row) > rank(previous) {
                *previous = row;
            }
        } else {
            unique.push(row);
        }
    }
    *readings = unique;
}

pub fn poll(ctx: &mut PollContext) {
    let colls: Vec<_> =
        ctx.colls.iter().filter(|c| c.vid == 0x054C && (is_ds4(c.pid) || is_dualsense(c.pid)) && c.page() == 0x01 && c.usage() == 0x05).cloned().collect();
    let sources: Vec<Source> = colls.iter().map(source_of).collect();
    let physical_pids: Vec<u16> = colls.iter().zip(&sources).filter(|(_, s)| **s != Source::Virtual).map(|(c, _)| c.pid).collect();
    let opened: Vec<String> = ctx.colls.iter().map(|c| c.path.clone()).collect();
    let hidden = hidden_physical(&opened);
    // A gone interface invalidates its cached address (a replug may be a different controller).
    // Quick reads see only a subset of the collections, so they never prune.
    if !ctx.quick
        && let Ok(mut cache) = MAC_CACHE.lock()
    {
        cache.get_or_insert_with(HashMap::new).retain(|path, _| ctx.colls.iter().any(|c| &c.path == path));
    }
    // Direct physical reads first; the virtual no-data rows wait until the DSX fallback is
    // decided, so one gamepad keeps exactly one row.
    let mut direct: std::collections::BTreeMap<u16, usize> = std::collections::BTreeMap::new();
    let mut direct_ids: Vec<(u16, String)> = Vec::new();
    let mut virtuals: Vec<&HidColl> = Vec::new();
    for (c, src) in colls.iter().zip(&sources) {
        let bt = match plan(*src, c.pid, c.in_len(), &physical_pids) {
            Action::SkipDuplicate => continue,
            Action::NoData => {
                virtuals.push(c);
                continue;
            }
            Action::Read { bt } => bt,
        };
        // The battery lives in the input reports; read-only access is enough and avoids failing
        // when another program (e.g. DSX) holds the device for write. get_feature works with it too.
        let Some(d) = HidDev::open_read_only(c).or_else(|| HidDev::open(c)) else { continue };
        if bt {
            let _ = d.get_feature(0x05); // switches the controller to full reports
        }
        let (mut pct, mut charging, mut full, mut charge_reported) = (-1, false, false, false);
        let end = Deadline::in_ms(500);
        while !charge_reported && !end.passed() {
            let Some(r) = d.read(100).filter(|r| r.len() >= 10) else { continue };
            match decode_report(c.pid, bt, &r) {
                Report::Battery(p, ch, fu) => {
                    (pct, charging, full, charge_reported) = (p, ch, fu, true);
                }
                Report::UnverifiedBattery(p) => {
                    pct = p;
                    break;
                }
                Report::NoController => break, // wireless adapter without a controller
                Report::Other => {}
            }
        }
        if pct < 0 {
            continue; // silent device: the widget keeps the last known value / marks it asleep
        }
        // The controller's own address, requested only for a physically confirmed DualSense /
        // Edge (never a virtual or unconfirmed one) and only once per interface while it stays
        // present. A failed read leaves the battery reading and the rule's key matching intact.
        let mut verified = None;
        if is_dualsense(c.pid)
            && matches!(src, Source::Usb | Source::Bluetooth)
            && let Some(m) = controller_mac(&d, c, bt)
        {
            direct_ids.push((c.pid, m.clone()));
            verified = ps_id::id_of(c.pid, &m);
        }
        let via = if bt {
            "Bluetooth"
        } else if c.pid == 0x0BA0 {
            "Wireless adapter"
        } else {
            "USB cable"
        };
        let s = DeviceStatus {
            key: format!("ps:{}:{}", hex4(c.pid), fnv1a(&c.path)),
            name: model_name(c.pid).into(),
            hardware_model: Some(model_name(c.pid)),
            kind: DeviceKind::Gamepad,
            via: via.into(),
            percent: pct,
            charging,
            charge_reported,
            full,
            vid: 0x054C,
            hw: Some((c.vid, c.pid)),
            verified_id: verified,
            ..Default::default()
        };
        ctx.out.push(s);
        ctx.claim(c.vid, c.pid);
        *direct.entry(c.pid).or_insert(0) += 1;
    }
    // The read-only DSX status fallback (loopback UDP), only while a physical controller is
    // hidden or only the virtual one is visible. It never enables or reconfigures DSX. A quick
    // read sees only selected receivers, so the fallback (which needs the full direct-read
    // picture to keep one row per gamepad) runs on full reads only.
    let (rows, covered) = if ctx.quick { (Vec::new(), Vec::new()) } else { dsx_fallback(&direct, &hidden, &virtuals, &direct_ids) };
    for pid in &covered {
        ctx.claim(0x054C, *pid);
    }
    for s in rows {
        ctx.out.push(s);
    }
    for c in virtuals {
        if covered.contains(&c.pid) {
            continue; // the DSX row already represents this gamepad
        }
        let h = hidden.iter().find(|h| h.pid == c.pid);
        ctx.out.push(no_data(c, h));
        ctx.claim(c.vid, c.pid);
    }
    deduplicate_verified_rows(&mut ctx.out);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(id: u8, len: usize, at: usize, b: u8) -> Vec<u8> {
        let mut r = vec![0u8; len];
        r[0] = id;
        r[at] = b;
        r
    }

    fn coll(pid: u16, path: &str, in_len: u16) -> HidColl {
        HidColl { path: path.into(), vid: 0x054C, pid, input_len: in_len, ..Default::default() }
    }

    // Real-world PnP chains (instance ids shortened; the enumerators are what matters).

    const USB_PHYSICAL: [&str; 6] = [
        r"HID\VID_054C&PID_0CE6&MI_03\4&21d53377&0&0000",
        r"USB\VID_054C&PID_0CE6&MI_03\3&17f53eea&0&0003",
        r"USB\VID_054C&PID_0CE6\2&1fe41840&0&1",
        r"USB\ROOT_HUB30\4&11464b9&0&0",
        r"PCI\VEN_8086&DEV_7AE0&SUBSYS_7AE01849&REV_11\3&11583659&0&A0",
        r"ACPI\PNP0A08\0",
    ];

    const USB_VIRTUAL_DSX: [&str; 5] = [
        r"HID\VID_054C&PID_0CE6&MI_03\4&21d53377&0&0000",
        r"USB\VID_054C&PID_0CE6&MI_03\3&17f53eea&0&0003",
        r"USB\VID_054C&PID_0CE6\2&1fe41840&0&1",
        r"USB\ROOT_HUB30\1&2b53a856&3&0",
        r"ROOT\USB\0000",
    ];

    const BT_PHYSICAL: [&str; 7] = [
        r"HID\{00001124-0000-1000-8000-00805f9b34fb}_VID&0002054c_PID&0ce6\8&196f9ab8&3&0000",
        r"BTHENUM\{00001124-0000-1000-8000-00805f9b34fb}_VID&0002054c_PID&0ce6\7&4816060&1&000000000000_C00000000",
        r"BTH\MS_BTHBRB\6&189ae1dc&0&1",
        r"USB\VID_0BDA&PID_8771\00e04c0000000000",
        r"USB\ROOT_HUB30\4&11464b9&0&0",
        r"PCI\VEN_8086&DEV_7AE0&SUBSYS_7AE01849&REV_11\3&11583659&0&A0",
        r"ACPI\PNP0A08\0",
    ];

    #[test]
    fn ancestry_separates_physical_usb_virtual_bus_and_bluetooth() {
        let usb = sdi::classify_chain(USB_PHYSICAL);
        assert_eq!((usb.virtual_bus, usb.bluetooth, usb.usb), (false, false, true));
        // The DSX / ViGEm chain: a fake root hub under a root-enumerated virtual bus.
        let virt = sdi::classify_chain(USB_VIRTUAL_DSX);
        assert!(virt.virtual_bus);
        // The physical Bluetooth controller: its radio is USB, but the link is Bluetooth.
        let bt = sdi::classify_chain(BT_PHYSICAL);
        assert_eq!((bt.virtual_bus, bt.bluetooth, bt.usb), (false, true, false));
        assert_eq!(sdi::classify_chain([]), sdi::Ancestry::default());
    }

    #[test]
    fn the_normal_acpi_hal_root_is_not_a_virtual_bus() {
        // Real physical chains terminate at ROOT\ACPI_HAL\0000 (the whole PnP tree root). That must
        // NOT be mistaken for a virtual bus, or every physical controller would look virtual.
        let mut usb = USB_PHYSICAL.to_vec();
        usb.push(r"ACPI_HAL\PNP0C08\0");
        usb.push(r"ROOT\ACPI_HAL\0000");
        let a = sdi::classify_chain(usb);
        assert_eq!((a.virtual_bus, a.usb), (false, true));
        let mut bt = BT_PHYSICAL.to_vec();
        bt.push(r"ACPI_HAL\PNP0C08\0");
        bt.push(r"ROOT\ACPI_HAL\0000");
        let b = sdi::classify_chain(bt);
        assert_eq!((b.virtual_bus, b.bluetooth), (false, true));
        // A root-enumerated USB bus (ViGEm) IS virtual, even alongside the ACPI_HAL root.
        let mut virt = USB_VIRTUAL_DSX.to_vec();
        virt.push(r"ROOT\ACPI_HAL\0000");
        assert!(sdi::classify_chain(virt).virtual_bus);
    }

    #[test]
    fn hid_path_prefix_maps_devnode_instance_to_interface_path() {
        // USB HID devnode -> the interface path prefix (class guid suffix is ignored by starts_with).
        let inst = r"HID\VID_054C&PID_0CE6&MI_03\4&21D53377&0&0000";
        let prefix = hid_path_prefix(inst);
        assert_eq!(prefix, r"\\?\hid#vid_054c&pid_0ce6&mi_03#4&21d53377&0&0000");
        let path = r"\\?\hid#vid_054c&pid_0ce6&mi_03#4&21d53377&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}".to_ascii_lowercase();
        assert!(path.starts_with(&prefix));
        // Bluetooth HID devnode (GUID form).
        let bt_inst = r"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002054C_PID&0CE6\8&196F9AB8&3&0000";
        let bt_prefix = hid_path_prefix(bt_inst);
        assert!(bt_prefix.starts_with(r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002054c_pid&0ce6#"));
    }

    #[test]
    fn hidden_decision_separates_unreadable_physical_from_virtual_and_opened() {
        let bt_inst = r"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002054C_PID&0CE6\8&196F9AB8&3&0000";
        let bt = sdi::classify_chain(BT_PHYSICAL);
        // Physical BT devnode present, but the process opened no matching interface (HidHide blocks
        // the open even though the path is enumerable) -> hidden (Bluetooth).
        assert_eq!(hidden_decision(bt_inst, &bt, &[]), Some(true));
        // Same devnode, interface opened successfully -> not hidden.
        let opened = vec![hid_path_prefix(bt_inst) + "#{4d1e55b2-f16f-11cf-88cb-001111000030}"];
        assert_eq!(hidden_decision(bt_inst, &bt, &opened), None);
        // A virtual controller is never reported as a hidden physical one.
        let virt = sdi::classify_chain(USB_VIRTUAL_DSX);
        let usb_inst = r"HID\VID_054C&PID_0CE6&MI_03\4&21D53377&0&0000";
        assert_eq!(hidden_decision(usb_inst, &virt, &[]), None);
        // Physical USB devnode present but not opened -> hidden (USB, bt=false).
        let usb = sdi::classify_chain(USB_PHYSICAL);
        assert_eq!(hidden_decision(usb_inst, &usb, &[]), Some(false));
        // Unknown ancestry (no proof) is not claimed as hidden.
        assert_eq!(hidden_decision(usb_inst, &sdi::Ancestry::default(), &[]), None);
    }

    #[test]
    fn a_remote_bluetooth_address_can_identify_the_physical_parent_only() {
        let service = r"BTHENUM\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002054C_PID&0CE6\7&4816060&1&021122334455_C00000000";
        let dev = r"BTHENUM\DEV_021122334455\7&4816060&1";
        let a = sdi::classify_chain([service, dev, r"ROOT\ACPI_HAL\0000"]);
        assert_eq!(a.bluetooth_address.as_deref(), Some("021122334455"));
        let virtual_device = sdi::classify_chain([service, r"ROOT\USB\0000"]);
        assert!(virtual_device.bluetooth_address.is_none());
        let conflicting = sdi::classify_chain([service, r"BTHENUM\DEV_021122334456\7&4816060&1"]);
        assert!(conflicting.bluetooth_address.is_none());
    }

    #[test]
    fn a_hidden_extra_collection_cannot_recreate_the_direct_dualsense_row() {
        let a = "021122334455".to_string();
        let b = "021122334456".to_string();
        let hidden = |mac: Option<String>| HiddenPhysical { pid: 0x0CE6, bt: true, instance: "collection".into(), container: None, mac };
        let mut rows = vec![DeviceStatus { key: "ps:0ce6:1001".into(), percent: 85, verified_id: ps_id::id_of(0x0CE6, &a), charge_reported: true, ..Default::default() }];
        let mut covered = Vec::new();
        let direct = std::collections::BTreeMap::from([(0x0CE6, 1)]);
        let ids = [(0x0CE6, a.clone())];
        append_hidden_rows(&mut rows, &mut covered, &[hidden(Some(a.clone())), hidden(None)], &[], &direct, &ids);
        assert_eq!(rows.len(), 1);
        // A physically different controller, even with no fresh level, must remain visible.
        append_hidden_rows(&mut rows, &mut covered, &[hidden(Some(b.clone()))], &[], &direct, &ids);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].key, format!("ps:dsx:{b}"));
        assert_eq!(rows[1].percent, -1);
        let duplicate = DeviceStatus { key: format!("ps:dsx:{a}"), percent: -1, verified_id: ps_id::id_of(0x0CE6, &a), ..Default::default() };
        rows.insert(0, duplicate);
        deduplicate_verified_rows(&mut rows);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].key.as_str(), rows[0].percent), ("ps:0ce6:1001", 85));
        assert!(same_physical_container(Some("container-a"), None, Some("container-a"), None));
        assert!(!same_physical_container(Some("container-a"), Some(&a), Some("container-a"), Some(&b)));
        assert!(!same_physical_container(None, None, None, None));
    }

    #[test]
    fn bluetooth_alone_is_read_over_bluetooth() {
        assert_eq!(plan(Source::Bluetooth, 0x0CE6, 78, &[0x0CE6]), Action::Read { bt: true });
        // A long report does not make a USB device Bluetooth: the ancestry decides.
        assert_eq!(plan(Source::Usb, 0x0CE6, 78, &[0x0CE6]), Action::Read { bt: false });
        // Metadata unavailable: the legacy report-length heuristic, transport unconfirmed.
        assert_eq!(plan(Source::Unknown, 0x0CE6, 78, &[]), Action::Read { bt: true });
        assert_eq!(plan(Source::Unknown, 0x0CE6, 64, &[]), Action::Read { bt: false });
    }

    #[test]
    fn virtual_controller_never_replaces_or_duplicates_a_physical_one() {
        // Bluetooth physical + virtual USB of the same model: the virtual one stays silent.
        assert_eq!(plan(Source::Virtual, 0x0CE6, 64, &[0x0CE6]), Action::SkipDuplicate);
        // Physical USB + virtual USB: same.
        assert_eq!(plan(Source::Virtual, 0x0CE6, 64, &[0x0CE6]), Action::SkipDuplicate);
        // A different model's physical controller does not silence this virtual one.
        assert_eq!(plan(Source::Virtual, 0x0DF2, 64, &[0x0CE6]), Action::NoData);
        // HidHide hides the physical interface: only the virtual node is enumerated.
        assert_eq!(plan(Source::Virtual, 0x0CE6, 64, &[]), Action::NoData);
    }

    #[test]
    fn virtual_only_entry_has_no_level_and_never_reaches_history() {
        let c = coll(0x0CE6, r"\\?\hid#vid_054c&pid_0ce6&mi_03#4&21d53377&0&0000#{guid}", 64);
        let s = no_data(&c, None);
        assert_eq!(s.percent, -1);
        assert!(!s.level_text.is_empty());
        assert_eq!(s.via, "Virtual controller");
        assert!(!s.charging && !s.full);
        assert!(s.connected);
        // The history keeps 0..=100 only: a no-data entry writes nothing, ever.
        let mut h = crate::history::History::default();
        assert!(!h.record(&s.key, 1000, s.percent, s.charging, s.full, 600));
        assert!(!h.record(&s.key, 1060, s.percent, s.charging, s.full, 600));
        // A genuine full reading still stores normally.
        let mut h2 = crate::history::History::default();
        assert!(h2.record("ps:0CE6:real", 1000, 100, false, true, 600));
    }

    #[test]
    fn two_physical_controllers_of_one_model_stay_distinct() {
        let a = coll(0x0CE6, r"\\?\hid#vid_054c&pid_0ce6&mi_03#aaa#{guid}", 64);
        let b = coll(0x0CE6, r"\\?\hid#vid_054c&pid_0ce6&mi_03#bbb#{guid}", 64);
        assert_eq!(plan(Source::Usb, a.pid, a.in_len(), &[0x0CE6]), Action::Read { bt: false });
        assert_eq!(plan(Source::Bluetooth, b.pid, b.in_len(), &[0x0CE6]), Action::Read { bt: true });
        let ka = format!("ps:{}:{}", hex4(a.pid), fnv1a(&a.path));
        let kb = format!("ps:{}:{}", hex4(b.pid), fnv1a(&b.path));
        assert_ne!(ka, kb);
        // Reconnection of the same interface keeps the key; a new instance gets a new one.
        assert_eq!(ka, format!("ps:{}:{}", hex4(a.pid), fnv1a(&a.path)));
    }

    #[test]
    fn dualsense_usb_and_bluetooth() {
        // USB report 01, byte 53: level 6, discharging -> 65%.
        assert_eq!(decode_report(0x0CE6, false, &report(0x01, 64, 53, 0x06)), Report::Battery(65, false, false));
        assert_eq!(decode_report(0x0CE6, false, &report(0x01, 64, 53, 0xA6)), Report::UnverifiedBattery(65));
        // Bluetooth report 31, byte 54: level 3, charging (state 1).
        assert_eq!(decode_report(0x0CE6, true, &report(0x31, 78, 54, 0x13)), Report::Battery(35, true, false));
        // State 2: fully charged - full, NOT charging (Linux hid-playstation semantics).
        assert_eq!(decode_report(0x0CE6, false, &report(0x01, 64, 53, 0x2A)), Report::Battery(100, false, true));
        assert_eq!(decode_report(0x0CE6, true, &report(0x31, 78, 54, 0x2A)), Report::Battery(100, false, true));
        // The reduced Bluetooth report 01 carries no battery.
        assert_eq!(decode_report(0x0CE6, true, &report(0x01, 10, 5, 0x06)), Report::Other);
        // An incomplete report (battery byte missing) is not decoded.
        assert_eq!(decode_report(0x0CE6, false, &report(0x01, 40, 30, 0x06)), Report::Other);
        assert_eq!(decode_report(0x0CE6, true, &report(0x31, 40, 30, 0x06)), Report::Other);
        // DualSense Edge uses the same layout.
        assert_eq!(decode_report(0x0DF2, false, &report(0x01, 64, 53, 0x14)), Report::Battery(45, true, false));
        assert_eq!(decode_report(0x0DF2, false, &report(0x01, 64, 53, 0x2A)), Report::Battery(100, false, true));
    }

    #[test]
    fn dualshock4_cable_and_adapter() {
        // Cable plugged (bit 4), level 7 -> 70%, charging.
        assert_eq!(decode_report(0x09CC, false, &report(0x01, 64, 30, 0x17)), Report::Battery(70, true, false));
        // Level 11 on the cable = full, not charging.
        assert_eq!(decode_report(0x09CC, false, &report(0x01, 64, 30, 0x1B)), Report::Battery(100, false, true));
        // On battery: level 7 -> 75%, no cable.
        assert_eq!(decode_report(0x09CC, true, &report(0x11, 78, 32, 0x07)), Report::Battery(75, false, false));
        // Wireless adapter without a controller.
        assert_eq!(decode_report(0x0BA0, false, &report(0x01, 64, 30, 0x00)), Report::NoController);
    }

    #[test]
    fn mac_report_yields_the_reversed_controller_address_only_when_the_frame_is_valid() {
        // Captured layout: report 0x09, 20 bytes, the address little-endian at bytes 1..7
        // (58:10:31:BF:FC:ED on the wire as ED FC BF 31 10 58), CRC32 seed 0xA3 on Bluetooth.
        let usb: Vec<u8> = [0x09, 0xED, 0xFC, 0xBF, 0x31, 0x10, 0x58, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0].into();
        assert_eq!(decode_mac_report(false, &usb).as_deref(), Some("581031bffced"));
        // USB does not check the trailing bytes (Linux ps_get_report: CRC only on Bluetooth).
        let bt: Vec<u8> = [0x09, 0xED, 0xFC, 0xBF, 0x31, 0x10, 0x58, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x3A, 0x32, 0xA5, 0x6B].into();
        assert_eq!(decode_mac_report(true, &bt).as_deref(), Some("581031bffced"));
        // A corrupted Bluetooth CRC is not a verified address.
        let mut bad_crc = bt.clone();
        bad_crc[19] ^= 0xFF;
        assert_eq!(decode_mac_report(true, &bad_crc), None);
        // The same frame without a CRC would be valid on USB; on Bluetooth it is not.
        let mut no_crc = bt.clone();
        no_crc[16..20].fill(0);
        assert_eq!(decode_mac_report(false, &no_crc).as_deref(), Some("581031bffced"));
        assert_eq!(decode_mac_report(true, &no_crc), None);
        // Wrong report id, short or long frames are never decoded.
        assert_eq!(decode_mac_report(false, &usb[..19]), None);
        assert_eq!(decode_mac_report(false, &[usb.clone(), vec![0]].concat()), None);
        let mut wrong_id = usb.clone();
        wrong_id[0] = 0x05;
        assert_eq!(decode_mac_report(false, &wrong_id), None);
        assert_eq!(decode_mac_report(false, &[]), None);
        // All-zero and all-FF addresses are rejected (both transports).
        for fill in [0x00u8, 0xFF] {
            let mut r = usb.clone();
            r[1..7].fill(fill);
            assert_eq!(decode_mac_report(false, &r), None);
        }
        // The Edge uses the same report; the model is decided by the caller's PID.
        assert_eq!(decode_mac_report(false, &usb).as_deref(), Some("581031bffced"));
    }

    #[test]
    fn pairing_request_is_sized_by_the_collection_and_keeps_the_battery_on_error() {
        // A DualSense collection publishes 64-byte feature reports (e.g. firmware info 0x20); the
        // pairing report 0x09 is only 20 bytes. HidD_GetFeature must receive the full collection
        // buffer (HIDP_CAPS.FeatureReportByteLength), not the 20-byte payload.
        let mut c = coll(0x0CE6, r"\\?\hid#vid_054c&pid_0ce6&mi_03#aaa#{guid}", 64);
        c.feature_len = 64;
        let (feat_len, pid) = (c.feat_len() as usize, c.pid);
        let usb: [u8; 20] = [0x09, 0xED, 0xFC, 0xBF, 0x31, 0x10, 0x58, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let bt: [u8; 20] = [0x09, 0xED, 0xFC, 0xBF, 0x31, 0x10, 0x58, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x3A, 0x32, 0xA5, 0x6B];
        // The API writes the frame into the first 20 bytes and leaves non-zero padding behind: the
        // request must be the collection's size, and the padding must not join the frame checks.
        let api = |frame: [u8; 20]| {
            move |buf: &mut [u8]| {
                assert_eq!(buf.len(), feat_len);
                assert_eq!(buf[0], 0x09);
                buf.fill(0xFF);
                buf[..20].copy_from_slice(&frame);
                true
            }
        };
        assert_eq!(pairing_info(feat_len, false, api(usb)).as_deref(), Some("581031bffced"));
        assert_eq!(pairing_info(feat_len, true, api(bt)).as_deref(), Some("581031bffced"));
        // A corrupted Bluetooth CRC is not a verified address.
        let mut bad_crc = bt;
        bad_crc[19] ^= 0xFF;
        assert_eq!(pairing_info(feat_len, true, api(bad_crc)), None);
        // A collection whose feature buffer is shorter than the frame cannot carry it.
        assert_eq!(pairing_info(16, false, |buf| { buf.fill(0xFF); buf[..16].copy_from_slice(&usb[..16]); true }), None);
        // A failed API call invents no address; a zero feature length asks nothing.
        assert_eq!(pairing_info(feat_len, false, |_| false), None);
        assert_eq!(pairing_info(0, false, |_| true), None);
        // The battery is decoded before identification and survives its failure: the row keeps
        // its percent / charging and simply has no verified identity (poll attaches one only on
        // a successful read).
        let battery = decode_report(pid, false, &report(0x01, 64, 53, 0x16));
        assert_eq!(battery, Report::Battery(65, true, false));
        let verified = pairing_info(feat_len, false, |_| false).and_then(|m| ps_id::id_of(pid, &m));
        assert_eq!(verified, None);
        assert_eq!(battery, Report::Battery(65, true, false));
    }

    #[test]
    fn mac_cache_reuses_a_verified_address_and_limits_retries() {
        let t0 = Instant::now();
        let mut cache = HashMap::new();
        let path = r"\\?\hid#vid_054c&pid_0ce6&mi_03#aaa#{guid}";
        // Never attempted: a read is due.
        assert_eq!(mac_cached(&cache, path, t0), None);
        // A verified address is reused without another request, however much time passes.
        cache.insert(path.into(), MacEntry { mac: Some("581031bffced".into()), tried: t0 });
        assert_eq!(mac_cached(&cache, path, t0 + MAC_RETRY * 10), Some(Some("581031bffced".to_string())));
        // A failure is not retried within the interval, then a read is due again.
        cache.insert(path.into(), MacEntry { mac: None, tried: t0 });
        assert_eq!(mac_cached(&cache, path, t0 + MAC_RETRY - Duration::from_secs(1)), Some(None));
        assert_eq!(mac_cached(&cache, path, t0 + MAC_RETRY), None);
        // Another interface is independent.
        assert_eq!(mac_cached(&cache, "other", t0), None);
    }

    #[test]
    fn dsx_row_is_labelled_confirmed_and_never_claims_charging() {
        let d = dsx::DsxDevice { index: 0, mac: "58:10:31:BF:FC:ED".into(), pid: 0x0CE6, link: Some(dsx::Link::Bluetooth), battery: Some(40) };
        let s = dsx_status(&d, 40, 1000);
        assert_eq!(s.key, "ps:dsx:581031bffced");
        assert_eq!(s.verified_id.as_deref(), Some("0ce6:581031bffced"));
        // No valid address or another model: no verified identity, the row stays selectable.
        assert_eq!(dsx_status(&dsx::DsxDevice { mac: String::new(), ..d.clone() }, 40, 1000).verified_id, None);
        assert_eq!(dsx_status(&dsx::DsxDevice { mac: "XX".into(), ..d.clone() }, 40, 1000).verified_id, None);
        assert_eq!(dsx_status(&dsx::DsxDevice { pid: 0x09CC, ..d.clone() }, 40, 1000).verified_id, None);
        assert_eq!(dsx_status(&dsx::DsxDevice { pid: 0x0DF2, ..d.clone() }, 40, 1000).verified_id.as_deref(), Some("0df2:581031bffced"));
        assert_eq!(s.name, "DualSense");
        assert_eq!(s.via, "Bluetooth"); // the transport DSX itself confirms
        assert_eq!(s.source, "DSX");
        assert_eq!(s.source_text().as_deref(), Some("Via DSX"));
        assert_eq!(s.percent, 40);
        assert_eq!(s.measured_at, Some(1000));
        // DSX reports no charging state: never claim charging or full from it, even at 100%.
        assert!(!s.charging && !s.full);
        let full = dsx_status(&d, 100, 1000);
        assert!(!full.charging && !full.full);
        assert!(!full.is_full());
        // No HID hardware behind the row: it lives while DSX reports the controller.
        assert_eq!(s.hw, None);
        // A real level reaches the history; the held row keeps its original measurement time.
        let mut h = crate::history::History::default();
        assert!(h.record(&s.key, 1000, s.percent, s.charging, s.full, 600));
        // Unconfirmed transport: never guess one.
        let unknown = dsx::DsxDevice { link: None, ..d.clone() };
        assert_eq!(dsx_status(&unknown, 40, 1000).via, "USB / Bluetooth");
        // The other confirmed transports.
        let usb = dsx::DsxDevice { link: Some(dsx::Link::Usb), ..d.clone() };
        assert_eq!(dsx_status(&usb, 40, 1000).via, "USB cable");
        let dongle = dsx::DsxDevice { link: Some(dsx::Link::Dongle), ..d.clone() };
        assert_eq!(dsx_status(&dongle, 40, 1000).via, "Wireless adapter");
    }

    #[test]
    fn dsx_no_data_row_never_reaches_history_and_never_says_on_battery() {
        let d = dsx::DsxDevice { index: 0, mac: "AA".into(), pid: 0x0CE6, link: Some(dsx::Link::Bluetooth), battery: None };
        let mut s = dsx_status(&d, -1, 1000);
        s.measured_at = None;
        s.level_text = crate::i18n::tr("No fresh data");
        assert_eq!(s.percent, -1);
        assert_eq!(s.charge_text(), "No fresh data");
        let mut h = crate::history::History::default();
        assert!(!h.record(&s.key, 1000, s.percent, s.charging, s.full, 600));
    }

    // ---- priority defect (section 0): the DSX <-> physical HID charging boundary --------------
    // These go through the raw input report -> decode_report -> DeviceStatus -> Charge::from_reading,
    // never a hand-set flag in the final model.

    /// A direct physical HID row built exactly as poll builds it from one decoded input report.
    fn direct_row(pid: u16, bt: bool, b: u8) -> DeviceStatus {
        let (id, len, at) = if is_ds4(pid) {
            if bt { (0x11, 78, 32) } else { (0x01, 64, 30) }
        } else if bt { (0x31, 78, 54) } else { (0x01, 64, 53) };
        let (percent, charging, full, charge_reported) = match decode_report(pid, bt, &report(id, len, at, b)) {
            Report::Battery(p, ch, fu) => (p, ch, fu, true),
            Report::UnverifiedBattery(p) => (p, false, false, false),
            _ => (-1, false, false, false),
        };
        DeviceStatus {
            key: format!("ps:{}:{}", hex4(pid), fnv1a(if bt { "bt-iface" } else { "usb-iface" })),
            name: model_name(pid).into(),
            kind: DeviceKind::Gamepad,
            via: if bt { "Bluetooth" } else { "USB cable" }.into(),
            percent,
            charging,
            full,
            charge_reported,
            connected: true,
            vid: 0x054C,
            hw: Some((0x054C, pid)),
            ..Default::default()
        }
    }

    #[test]
    fn confirmed_physical_charging_drives_the_rule_and_dsx_alone_never_does() {
        use crate::charge_sleep::Charge;
        let mac = "58:10:31:BF:FC:ED";
        // (1) A physical DualSense over USB, charging (raw state 1): a confirmed charging row that
        // the rule sees as Charging. DSX reports the same controller at 90% USB; the proven direct
        // match keeps exactly one row (no DSX duplicate of the readable controller).
        let phys = direct_row(0x0CE6, false, 0x19);
        assert!(phys.charge_reported && phys.charging);
        assert_eq!(Charge::from_reading(&phys), Charge::Charging);
        let dsx_dev = dsx::DsxDevice { index: 0, mac: mac.into(), pid: 0x0CE6, link: Some(dsx::Link::Usb), battery: Some(90) };
        let rows = dsx::fallback_rows(&[dsx_dev.clone()], |_| 1, &[], &[(0x0CE6, dsx::canonical_mac(mac).unwrap())]);
        assert!(rows.is_empty());
        // (2) The same controller on battery (raw state 0): confirmed, not charging, no trigger.
        let on_batt = direct_row(0x0CE6, false, 0x09);
        assert!(on_batt.charge_reported && !on_batt.charging);
        assert_eq!(Charge::from_reading(&on_batt), Charge::OnBattery);
        // (3) DSX alone (the hidden-controller case from the user's screenshot): a level but no
        // charging flag -> Unknown; the rule never fires from it, even at 100% or over USB.
        let dsx_row = dsx_status(&dsx_dev, 90, 1000);
        assert!(!dsx_row.charge_reported && !dsx_row.charging && !dsx_row.full);
        assert_eq!(Charge::from_reading(&dsx_row), Charge::Unknown);
        assert_eq!(Charge::from_reading(&dsx_status(&dsx_dev, 100, 1000)), Charge::Unknown);
        // A virtual controller never claims charging; a held DSX measurement is not fresh charging.
        let c = coll(0x0CE6, r"\\?\hid#vid_054c&pid_0ce6&mi_03#virt#{guid}", 64);
        let virt = no_data(&c, None);
        assert!(!virt.charge_reported && !virt.charging);
        assert_eq!(Charge::from_reading(&virt), Charge::Unknown);
        let held = DeviceStatus { measurement_held: true, ..dsx_row };
        assert_eq!(Charge::from_reading(&held), Charge::Unknown);
    }

    #[test]
    fn cable_full_and_unknown_transitions_follow_the_raw_state() {
        use crate::charge_sleep::Charge;
        // Unplugged (state 0) -> on battery; plugged charging (state 1) -> charging; full (state 2
        // at level 10) -> Full, not charging; an unknown state (0xA) keeps the level, confirms nothing.
        assert_eq!(Charge::from_reading(&direct_row(0x0CE6, false, 0x09)), Charge::OnBattery);
        assert_eq!(Charge::from_reading(&direct_row(0x0CE6, false, 0x19)), Charge::Charging);
        let full = direct_row(0x0CE6, false, 0x2A);
        assert!(full.full && !full.charging);
        assert_eq!(Charge::from_reading(&full), Charge::Full);
        let unverified = direct_row(0x0CE6, false, 0xA9);
        assert!(!unverified.charge_reported && unverified.percent >= 0);
        assert_eq!(Charge::from_reading(&unverified), Charge::Unknown);
        // Bluetooth charging and full use the same state bits.
        assert_eq!(Charge::from_reading(&direct_row(0x0CE6, true, 0x13)), Charge::Charging);
        assert_eq!(Charge::from_reading(&direct_row(0x0CE6, true, 0x2A)), Charge::Full);
        // Two identical controllers (USB + BT interfaces) keep distinct keys and independent states.
        let usb = direct_row(0x0CE6, false, 0x19);
        let bt = direct_row(0x0CE6, true, 0x03);
        assert_ne!(usb.key, bt.key);
        assert_eq!(Charge::from_reading(&usb), Charge::Charging);
        assert_eq!(Charge::from_reading(&bt), Charge::OnBattery);
    }
}
