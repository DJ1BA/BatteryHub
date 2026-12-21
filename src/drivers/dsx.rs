//! DSX (Paliverse DualSenseX) local status interface - read-only.
//!
//! DSX v3.1 beta 1.37+ exposes a legacy UDP mod-system interface on loopback. The official
//! example (Paliverse/DSX, "Mod System (DSX v3.1+)/DSX_UDP_Example") sends
//! `{"instructions":[{"type":"GetDSXStatus","parameters":[]}]}` to 127.0.0.1:<port> and receives
//! a JSON ServerResponse with one Device per controller: Index, MacAddress, DeviceType,
//! ConnectionType, BatteryLevel. GetDSXStatus changes nothing in DSX (instruction 0).
//!
//! BatteryHub only reads the status. It never enables the interface, edits DSX configuration,
//! restarts DSX or touches its profiles / emulation. The port comes from DSX's own
//! `%LocalAppData%\DSX\DSX_UDP_PortNumber.txt` (default 6969); there is no port scanning.
//! Queries reuse the existing poll cycle: at most one per MIN_QUERY_INTERVAL, a short receive
//! timeout, no retry storm. The last confirmed answer is kept so a closed DSX or a timeout can
//! show the last trustworthy measurement with its original time.

use std::io::ErrorKind;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::util;

const SETTINGS_KEY: &str = crate::install::TASKBAR.settings_key;
/// The default legacy UDP port of the official example, used when DSX's port file is absent.
const DEFAULT_PORT: u16 = 6969;
/// At most one UDP query per this interval, shared by full reads, quick reads and manual refresh.
const MIN_QUERY_INTERVAL: Duration = Duration::from_secs(10);
/// A missing answer must not hold the poll thread.
const RECV_TIMEOUT: Duration = Duration::from_millis(400);
/// How long the last confirmed DSX measurement is kept (with its original time) when DSX stops
/// answering. After that the device shows "No fresh data" while its controller is still present.
pub const HOLD_MAX_SEC: u64 = 30 * 60;

/// The status request exactly as the official example builds it (InstructionType.GetDSXStatus).
pub const REQUEST: &str = r#"{"instructions":[{"type":"GetDSXStatus","parameters":[]}]}"#;

/// DSX ConnectionType (official Resources.cs): USB = 0, BLUETOOTH = 1, DONGLE = 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Usb,
    Bluetooth,
    Dongle,
}

/// One Sony controller as DSX reports it. `pid` is the HID product the playstation driver knows
/// for the DeviceType; device types outside that driver (PS VR2, Access, Razer, Xbox) are dropped
/// at parse time and never become rows.
#[derive(Clone, Debug, PartialEq)]
pub struct DsxDevice {
    pub index: i32,
    /// Stable identity across reconnects ("58:10:31:BF:FC:ED"); may be empty.
    pub mac: String,
    pub pid: u16,
    /// None when DSX did not confirm the transport.
    pub link: Option<Link>,
    /// Some only for a valid 0..=100 level; unknown / invalid values never become a percent.
    pub battery: Option<i32>,
}

/// The Sony HID product for a DSX DeviceType (official enum: OTHER = -1, DUALSENSE = 0,
/// DUALSENSE_EDGE = 1, DUALSHOCK_V1 = 2, DUALSHOCK_V2 = 3, DUALSHOCK_DONGLE = 4, ...).
fn pid_of_device_type(v: i64) -> Option<u16> {
    match v {
        0 => Some(0x0CE6),
        1 => Some(0x0DF2),
        2 => Some(0x05C4),
        3 => Some(0x09CC),
        4 => Some(0x0BA0),
        _ => None,
    }
}

/// DeviceType names (the named-pipe transport sends names; newer builds may too).
fn pid_of_device_name(v: &str) -> Option<u16> {
    match v.to_ascii_uppercase().as_str() {
        "DUALSENSE" => Some(0x0CE6),
        "DUALSENSE_EDGE" => Some(0x0DF2),
        "DUALSHOCK_V1" => Some(0x05C4),
        "DUALSHOCK_V2" => Some(0x09CC),
        "DUALSHOCK_DONGLE" => Some(0x0BA0),
        _ => None,
    }
}

fn link_of(v: i64) -> Option<Link> {
    match v {
        0 => Some(Link::Usb),
        1 => Some(Link::Bluetooth),
        2 => Some(Link::Dongle),
        _ => None,
    }
}

fn link_of_name(v: &str) -> Option<Link> {
    match v.to_ascii_uppercase().as_str() {
        "USB" => Some(Link::Usb),
        "BLUETOOTH" => Some(Link::Bluetooth),
        "DONGLE" => Some(Link::Dongle),
        _ => None,
    }
}

// ---- minimal JSON scanning (the project's convention: no JSON library) -------------------------

/// Index just past a JSON string that starts at `b[i] == '"'` (escapes skipped).
fn skip_string(b: &[u8], mut i: usize) -> usize {
    i += 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    i
}

/// Index just past one JSON value starting at `j` (string, object, array or scalar).
fn value_end(b: &[u8], j: usize) -> usize {
    match b.get(j) {
        Some(b'"') => skip_string(b, j),
        Some(b'{') | Some(b'[') => {
            let (open, close) = if b[j] == b'{' { (b'{', b'}') } else { (b'[', b']') };
            let mut depth = 0usize;
            let mut i = j;
            while i < b.len() {
                match b[i] {
                    b'"' => i = skip_string(b, i),
                    c if c == open => {
                        depth += 1;
                        i += 1;
                    }
                    c if c == close => {
                        depth -= 1;
                        i += 1;
                        if depth == 0 {
                            return i;
                        }
                    }
                    _ => i += 1,
                }
            }
            i
        }
        _ => {
            let mut i = j;
            while i < b.len() && !matches!(b[i], b',' | b'}' | b']') {
                i += 1;
            }
            i
        }
    }
}

/// The raw value text of `"key"` (case-insensitive) in a JSON object, trimmed. None when absent.
fn value_of<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let b = obj.as_bytes();
    let lower = obj.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let pat = format!("\"{key}\"").to_ascii_lowercase();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'"' {
            i += 1;
            continue;
        }
        let end = skip_string(b, i).min(b.len());
        if end - i == pat.len() && lb[i..end] == pat.as_bytes()[..] {
            let mut j = end;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if b.get(j) == Some(&b':') {
                j += 1;
                while j < b.len() && b[j].is_ascii_whitespace() {
                    j += 1;
                }
                return Some(obj[j..value_end(b, j)].trim());
            }
        }
        i = end.max(i + 1);
    }
    None
}

/// A JSON string value unescaped (\" and \\; the fields read here carry no other escapes).
fn json_str(v: &str) -> Option<String> {
    let v = v.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(n @ ('"' | '\\')) => out.push(n),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => break,
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

fn json_int(v: &str) -> Option<i64> {
    v.trim().parse().ok()
}

/// The top-level objects of a JSON array (`[{...}, {...}]`), as text (strings skipped).
fn split_objects(arr: &str) -> Vec<&str> {
    let b = arr.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'{' {
            i += 1;
            continue;
        }
        let start = i;
        let mut depth = 0usize;
        while i < b.len() {
            match b[i] {
                b'"' => i = skip_string(b, i),
                b'{' => {
                    depth += 1;
                    i += 1;
                }
                b'}' => {
                    depth -= 1;
                    i += 1;
                    if depth == 0 {
                        out.push(&arr[start..i]);
                        break;
                    }
                }
                _ => i += 1,
            }
        }
    }
    out
}

/// Parses a GetDSXStatus ServerResponse into the Sony controllers it lists. Unknown device types,
/// missing fields and invalid battery values never produce a percent; malformed input yields an
/// empty list, never a panic. Pure: unit-tested with the live answer captured on the owner's PC.
pub fn parse_status(resp: &str) -> Vec<DsxDevice> {
    let Some(arr) = value_of(resp, "devices").filter(|v| v.starts_with('[') && v.ends_with(']')) else {
        return Vec::new();
    };
    let arr = &arr[1..arr.len() - 1];
    split_objects(arr)
        .into_iter()
        .filter_map(|obj| {
            let dt = value_of(obj, "devicetype")?;
            let pid = if dt.starts_with('"') { pid_of_device_name(&json_str(dt)?)? } else { pid_of_device_type(json_int(dt)?)? };
            let index = value_of(obj, "index").and_then(json_int).unwrap_or(0) as i32;
            let mac = value_of(obj, "macaddress").and_then(json_str).unwrap_or_default();
            let link = value_of(obj, "connectiontype").and_then(|v| {
                if v.starts_with('"') { link_of_name(&json_str(v)?) } else { link_of(json_int(v)?) }
            });
            let battery = value_of(obj, "batterylevel").and_then(json_int).filter(|b| (0..=100).contains(b)).map(|b| b as i32);
            Some(DsxDevice { index, mac, pid, link, battery })
        })
        .collect()
}

// ---- settings, port, process -------------------------------------------------------------------

/// "Read DualSense charge via DSX (UDP)" in Settings -> Application. Default on: the query is a
/// read-only loopback datagram and only happens while a physical controller is hidden or only the
/// virtual one is visible.
pub fn enabled() -> bool {
    util::reg_get_dword(SETTINGS_KEY, "UseDsxStatus").is_none_or(|v| v != 0)
}

/// DSX's own compatibility port file for the legacy UDP transport.
pub fn port_file() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("DSX").join("DSX_UDP_PortNumber.txt")
}

/// The configured port: DSX's port file, or the example's default. No scanning.
pub fn port() -> u16 {
    std::fs::read_to_string(port_file()).ok().and_then(|s| s.trim().parse::<u16>().ok()).filter(|p| *p > 0).unwrap_or(DEFAULT_PORT)
}

/// Whether the DSX app is running (any DSX.exe process). Diagnostics only: distinguishes "DSX is
/// closed" from "the UDP interface is off in DSX". Read-only; never starts or stops anything.
pub fn dsx_running() -> bool {
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        let mut found = false;
        while more {
            if util::from_wide(&e.szExeFile).eq_ignore_ascii_case("DSX.exe") {
                found = true;
                break;
            }
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = windows::Win32::Foundation::CloseHandle(snap);
        found
    }
}

// ---- probe with rate limit and last-good cache --------------------------------------------------

/// The outcome of one status query.
#[derive(Clone, Debug, PartialEq)]
pub enum Probe {
    /// A fresh answer: the controllers DSX sees right now (may be empty).
    Ok(Vec<DsxDevice>),
    /// Nothing listens on the configured loopback port: the UDP interface is off in DSX, or DSX
    /// is closed (Windows reports ConnectionReset for an unreachable UDP port).
    NotListening,
    /// No answer within RECV_TIMEOUT.
    Timeout,
    /// Turned off in BatteryHub's settings.
    Disabled,
}

struct Cache {
    last_query: Option<(Instant, Probe)>,
    /// Per-device last valid measurement (device with a valid battery, unix time). A fresh answer
    /// with an invalid level keeps the previous entry, so the last trustworthy value survives.
    last_valid: Vec<(DsxDevice, u64)>,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache { last_query: None, last_valid: Vec::new() });

/// One status query, rate-limited: within MIN_QUERY_INTERVAL of the previous query the previous
/// result is returned without touching the network. Called from the existing poll cycle.
pub fn probe() -> Probe {
    if !enabled() {
        return Probe::Disabled;
    }
    let now = Instant::now();
    if let Ok(c) = CACHE.lock()
        && let Some((at, p)) = &c.last_query
        && now.duration_since(*at) < MIN_QUERY_INTERVAL
    {
        return p.clone();
    }
    let p = query(port());
    if let Ok(mut c) = CACHE.lock() {
        c.last_query = Some((now, p.clone()));
        if let Probe::Ok(devs) = &p {
            c.last_valid = merge_valid(std::mem::take(&mut c.last_valid), devs, crate::history::now_secs());
        }
    }
    p
}

/// Updates the per-device last-valid store with a fresh answer: a valid level replaces the entry
/// (with the new time); an invalid level keeps the previous entry and its original time; a
/// controller DSX no longer reports is dropped. Pure: unit-tested.
fn merge_valid(old: Vec<(DsxDevice, u64)>, devs: &[DsxDevice], at: u64) -> Vec<(DsxDevice, u64)> {
    let mut out = old;
    for d in devs {
        if d.battery.is_some() {
            let key = row_key(d);
            match out.iter_mut().find(|(old, _)| row_key(old) == key) {
                Some(entry) => *entry = (d.clone(), at),
                None => out.push((d.clone(), at)),
            }
        }
    }
    let keys: Vec<String> = devs.iter().map(row_key).collect();
    out.retain(|(d, _)| keys.contains(&row_key(d)));
    out
}

/// The per-device last valid measurements (device, unix time), kept across polls for holding.
pub fn last_valid() -> Vec<(DsxDevice, u64)> {
    CACHE.lock().map(|c| c.last_valid.clone()).unwrap_or_default()
}

fn query(port: u16) -> Probe {
    let Ok(sock) = UdpSocket::bind("127.0.0.1:0") else { return Probe::Timeout };
    let _ = sock.set_read_timeout(Some(RECV_TIMEOUT));
    if let Err(e) = sock.send_to(REQUEST.as_bytes(), ("127.0.0.1", port)) {
        return if e.kind() == ErrorKind::ConnectionReset { Probe::NotListening } else { Probe::Timeout };
    }
    let mut buf = [0u8; 65536];
    match sock.recv_from(&mut buf) {
        Ok((n, _)) => Probe::Ok(parse_status(&String::from_utf8_lossy(&buf[..n]))),
        Err(e) if e.kind() == ErrorKind::ConnectionReset => Probe::NotListening,
        Err(_) => Probe::Timeout,
    }
}

// ---- pure decisions (unit-tested) ---------------------------------------------------------------

/// Which DSX devices become BatteryHub rows: the ones not already covered by a direct physical
/// HID read of the same model. A DSX entry whose address was verified on a directly read
/// controller of that model (`direct_ids`, (pid, canonical MAC)) is excluded by that proven
/// match, so the second controller stays visible whatever the enumeration order. For
/// DualSense / Edge that proven match is the ONLY exclusion: an entry with a valid address that
/// is not proven to be the direct device is kept (the system cannot establish it is the same
/// controller), deduplicated by address so several records of one controller stay one row; a
/// direct read whose own address is unverified never hides such a row. Only address-less entries
/// (and other models) fall back to the count / link / Index heuristic (`direct_count`), which
/// serves the percent display only — never a confirmed identity or charging. Two identical
/// physical controllers stay two rows (different MACs). Pure.
pub fn fallback_rows(dsx: &[DsxDevice], direct_count: impl Fn(u16) -> usize, hidden: &[(u16, bool)], direct_ids: &[(u16, String)]) -> Vec<DsxDevice> {
    let mut pids: Vec<u16> = dsx.iter().map(|d| d.pid).collect();
    pids.sort_unstable();
    pids.dedup();
    let mut out = Vec::new();
    for pid in pids {
        let devs: Vec<&DsxDevice> = dsx.iter().filter(|d| d.pid == pid).collect();
        let known: Vec<&str> = direct_ids.iter().filter(|(p, _)| *p == pid).map(|(_, m)| m.as_str()).collect();
        let rest: Vec<&DsxDevice> = devs.into_iter().filter(|d| !canonical_mac(&d.mac).is_some_and(|m| known.contains(&m.as_str()))).collect();
        let want_bt = hidden.iter().find(|(p, _)| *p == pid).map(|(_, bt)| *bt);
        let link_order = |d: &&DsxDevice| {
            let link_match = matches!((want_bt, d.link), (Some(bt), Some(l)) if (l == Link::Bluetooth) == bt);
            (!link_match, d.index)
        };
        if matches!(pid, 0x0CE6 | 0x0DF2) {
            // A valid address identifies a distinct controller: keep every unproven entry that
            // carries one, in a deterministic order, one row per address.
            let mut identified: Vec<&DsxDevice> = rest.iter().copied().filter(|d| canonical_mac(&d.mac).is_some()).collect();
            identified.sort_by_key(|d| canonical_mac(&d.mac));
            let mut seen: Vec<String> = Vec::new();
            for d in identified {
                let m = canonical_mac(&d.mac).unwrap();
                if !seen.contains(&m) {
                    seen.push(m);
                    out.push(d.clone());
                }
            }
            // Address-less surplus: the old count heuristic (percent display only).
            let mut anonymous: Vec<&DsxDevice> = rest.iter().copied().filter(|d| canonical_mac(&d.mac).is_none()).collect();
            let need = anonymous.len().saturating_sub(direct_count(pid).saturating_sub(known.len()));
            anonymous.sort_by_key(link_order);
            out.extend(anonymous.into_iter().take(need).cloned());
        } else {
            let need = rest.len().saturating_sub(direct_count(pid).saturating_sub(known.len()));
            let mut rest = rest;
            rest.sort_by_key(link_order);
            out.extend(rest.into_iter().take(need).cloned());
        }
    }
    out
}

/// The last confirmed measurement of one DSX device (by MAC, or Index when the MAC is empty),
/// when it is recent enough to hold. Returns (percent, link, original unix time). Pure.
pub fn held(last: &[(DsxDevice, u64)], now: u64, mac: &str, index: i32) -> Option<(i32, Option<Link>, u64)> {
    let (d, at) = last.iter().find(|(d, _)| if mac.is_empty() { d.index == index } else { d.mac.eq_ignore_ascii_case(mac) })?;
    if now.saturating_sub(*at) > HOLD_MAX_SEC {
        return None;
    }
    Some((d.battery?, d.link, *at))
}

/// The stable row key of a DSX device: by MAC (survives reconnects and source changes), by Index
/// only when DSX gave no MAC.
pub fn row_key(d: &DsxDevice) -> String {
    if d.mac.is_empty() { format!("ps:dsx:idx{}", d.index) } else { format!("ps:dsx:{}", d.mac.to_ascii_lowercase().replace([':', '-'], "")) }
}

/// Strictly normalizes a six-byte controller address to 12 lowercase hex digits. Accepts exactly
/// six two-character hex octets with one uniform separator (`:` or `-`), or 12 bare hex digits,
/// in any case; rejects empty, wrong-length, over-separated (`02:11:22:33:44::5`), mixed-separator,
/// non-hex, all-zero and all-FF values. A name, PID, HID path or Index is never an address.
pub fn canonical_mac(mac: &str) -> Option<String> {
    let hex = match mac.len() {
        12 => mac.to_ascii_lowercase(),
        17 => {
            let sep = mac.as_bytes()[2];
            if sep != b':' && sep != b'-' {
                return None;
            }
            // Exactly six two-character octets: splitting on the one separator must yield six
            // 2-digit groups and nothing else, so a doubled or misplaced separator is rejected.
            let mut octets = mac.split(sep as char);
            let mut out = String::with_capacity(12);
            for _ in 0..6 {
                let octet = octets.next()?;
                if octet.len() != 2 || !octet.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                out.push_str(&octet.to_ascii_lowercase());
            }
            if octets.next().is_some() {
                return None;
            }
            out
        }
        _ => return None,
    };
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) || hex == "000000000000" || hex == "ffffffffffff" {
        return None;
    }
    Some(hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The live GetDSXStatus answer captured on the owner's PC (DSX 3.2.0.13, DualSense over
    /// Bluetooth, 40%): DeviceType and ConnectionType are numeric enums.
    const LIVE: &str = r#"{"Status":"DSX Received UDP Instructions","TimeReceived":"2026-12-07T12:55:44.5304894\u002B03:00","isControllerConnected":true,"BatteryLevel":40,"Devices":[{"Index":0,"MacAddress":"58:10:31:BF:FC:ED","DeviceType":0,"ConnectionType":1,"BatteryLevel":40,"IsSupportAT":true,"IsSupportLightBar":true,"IsSupportPlayerLED":true,"IsSupportLegacyPlayerLED":true,"IsSupportMicLED":true,"IsSupportRumble":true,"IsSupportHaptics":true,"IsSupportSpeaker":true}]}"#;

    #[test]
    fn live_answer_parses_to_one_bluetooth_dualsense_at_40() {
        let devs = parse_status(LIVE);
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0], DsxDevice { index: 0, mac: "58:10:31:BF:FC:ED".into(), pid: 0x0CE6, link: Some(Link::Bluetooth), battery: Some(40) });
        assert_eq!(row_key(&devs[0]), "ps:dsx:581031bffced");
    }

    #[test]
    fn device_type_and_connection_enums_follow_the_official_definitions() {
        assert_eq!(pid_of_device_type(0), Some(0x0CE6)); // DUALSENSE
        assert_eq!(pid_of_device_type(1), Some(0x0DF2)); // DUALSENSE_EDGE
        assert_eq!(pid_of_device_type(2), Some(0x05C4)); // DUALSHOCK_V1
        assert_eq!(pid_of_device_type(3), Some(0x09CC)); // DUALSHOCK_V2
        assert_eq!(pid_of_device_type(4), Some(0x0BA0)); // DUALSHOCK_DONGLE
        assert_eq!(pid_of_device_type(-1), None); // OTHER
        assert_eq!(pid_of_device_type(5), None); // PS VR2 and the rest are not playstation rows
        assert_eq!(pid_of_device_type(13), None);
        assert_eq!(link_of(0), Some(Link::Usb));
        assert_eq!(link_of(1), Some(Link::Bluetooth));
        assert_eq!(link_of(2), Some(Link::Dongle));
        assert_eq!(link_of(3), None);
        // The named-pipe transport sends names; accept them too.
        let named = r#"{"Devices":[{"Index":1,"MacAddress":"AA:BB:CC:DD:EE:FF","DeviceType":"DUALSENSE_EDGE","ConnectionType":"USB","BatteryLevel":77}]}"#;
        let devs = parse_status(named);
        assert_eq!(devs[0].pid, 0x0DF2);
        assert_eq!(devs[0].link, Some(Link::Usb));
        assert_eq!(devs[0].battery, Some(77));
    }

    #[test]
    fn invalid_battery_never_becomes_a_percent() {
        for bad in ["-1", "101", "255", "\"40\"", "null"] {
            let resp = format!(r#"{{"Devices":[{{"Index":0,"MacAddress":"AA","DeviceType":0,"ConnectionType":1,"BatteryLevel":{bad}}}]}}"#);
            let devs = parse_status(&resp);
            assert_eq!(devs.len(), 1, "{bad}");
            assert_eq!(devs[0].battery, None, "{bad}");
        }
        // The boundaries are valid.
        for ok in [0, 100] {
            let resp = format!(r#"{{"Devices":[{{"Index":0,"DeviceType":0,"BatteryLevel":{ok}}}]}}"#);
            assert_eq!(parse_status(&resp)[0].battery, Some(ok));
        }
    }

    #[test]
    fn two_controllers_stay_distinct_and_unknown_types_are_dropped() {
        let resp = r#"{"Devices":[
            {"Index":0,"MacAddress":"58:10:31:BF:FC:ED","DeviceType":0,"ConnectionType":1,"BatteryLevel":40},
            {"Index":1,"MacAddress":"58:10:31:BF:FC:EE","DeviceType":0,"ConnectionType":0,"BatteryLevel":80},
            {"Index":2,"MacAddress":"XX","DeviceType":13,"ConnectionType":0,"BatteryLevel":90}]}"#;
        let devs = parse_status(resp);
        assert_eq!(devs.len(), 2);
        assert_ne!(row_key(&devs[0]), row_key(&devs[1]));
        assert_eq!(devs[1].link, Some(Link::Usb));
        // No MAC: the Index keeps the rows distinct.
        let no_mac = r#"{"Devices":[{"Index":0,"DeviceType":0,"BatteryLevel":40},{"Index":1,"DeviceType":0,"BatteryLevel":50}]}"#;
        let devs = parse_status(no_mac);
        assert_eq!(row_key(&devs[0]), "ps:dsx:idx0");
        assert_eq!(row_key(&devs[1]), "ps:dsx:idx1");
    }

    #[test]
    fn malformed_answers_yield_no_rows_and_no_panic() {
        for bad in ["", "not json", "{}", r#"{"Devices":null}"#, r#"{"Devices":[}"#] {
            assert!(parse_status(bad).is_empty(), "{bad}");
        }
        // A device without a DeviceType is dropped; a known type without a level is kept with
        // battery None (DSX sees the controller, the level is unknown - never a fake percent).
        let partial = r#"{"Devices":[{"Index":0,"DeviceType":0,"BatteryLevel":40},{"Index":1,"BatteryLevel":50}]}"#;
        let devs = parse_status(partial);
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].link, None);
        let no_level = parse_status(r#"{"Devices":[{"DeviceType":0}]}"#);
        assert_eq!(no_level.len(), 1);
        assert_eq!(no_level[0].battery, None);
        // Keys are matched case-insensitively (JsonConvert is case-insensitive on the DSX side).
        let lower = r#"{"devices":[{"index":0,"devicetype":0,"connectiontype":1,"batterylevel":40}]}"#;
        assert_eq!(parse_status(lower).len(), 1);
    }

    #[test]
    fn request_matches_the_official_example() {
        assert_eq!(REQUEST, r#"{"instructions":[{"type":"GetDSXStatus","parameters":[]}]}"#);
    }

    #[test]
    fn port_file_parsing_falls_back_to_the_default() {
        // The file reader itself: a valid number, garbage and an out-of-range value.
        let parse = |s: &str| s.trim().parse::<u16>().ok().filter(|p| *p > 0).unwrap_or(DEFAULT_PORT);
        assert_eq!(parse("6969"), 6969);
        assert_eq!(parse(" 7000 \r\n"), 7000);
        assert_eq!(parse("abc"), DEFAULT_PORT);
        assert_eq!(parse("70000"), DEFAULT_PORT);
        assert_eq!(parse("0"), DEFAULT_PORT);
    }

    fn dev(index: i32, mac: &str, pid: u16, link: Option<Link>, battery: Option<i32>) -> DsxDevice {
        DsxDevice { index, mac: mac.into(), pid, link, battery }
    }

    #[test]
    fn direct_reads_win_and_the_surplus_prefers_the_hidden_link() {
        let dsx = vec![dev(0, "AA", 0x0CE6, Some(Link::Usb), Some(80)), dev(1, "BB", 0x0CE6, Some(Link::Bluetooth), Some(40))];
        // Both controllers readable directly: no DSX rows at all.
        assert!(fallback_rows(&dsx, |_| 2, &[], &[]).is_empty());
        // One readable directly, the hidden one is Bluetooth: the BT entry fills the gap.
        let rows = fallback_rows(&dsx, |_| 1, &[(0x0CE6, true)], &[]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].mac, "BB");
        // Nothing readable directly, one hidden BT controller: both DSX devices become rows.
        assert_eq!(fallback_rows(&dsx, |_| 0, &[(0x0CE6, true)], &[]).len(), 2);
        // A different model's direct read does not silence this one.
        assert_eq!(fallback_rows(&dsx, |pid| usize::from(pid == 0x0DF2), &[], &[]).len(), 2);
        // No hidden link known: deterministic by Index.
        let rows = fallback_rows(&dsx, |_| 1, &[], &[]);
        assert_eq!(rows[0].mac, "AA");
    }

    #[test]
    fn canonical_mac_accepts_the_expected_forms_and_rejects_everything_else() {
        for ok in ["58:10:31:BF:FC:ED", "58-10-31-bf-fc-ed", "581031BFFCED", "581031bffced"] {
            assert_eq!(canonical_mac(ok).as_deref(), Some("581031bffced"), "{ok}");
        }
        for bad in [
            "",
            "58:10:31:BF:FC",
            "58:10:31:BF:FC:ED:00",
            "581031bffce",
            "581031bffced0",
            "58:10:31:BF:FC:EG",
            "581031bffcez",
            "00:00:00:00:00:00",
            "000000000000",
            "FF:FF:FF:FF:FF:FF",
            "ffffffffffff",
            "58:10-31:BF:FC:ED",
            "02:11:22:33:44::5",
            "58::10:31:BF:FC:ED",
            "58.10.31.BF.FC.ED",
            "581031bffcéd",
            "idx0",
            "DualSense",
        ] {
            assert_eq!(canonical_mac(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_proven_direct_match_excludes_that_dsx_entry_and_keeps_the_other_controller() {
        let mac_a = canonical_mac("58:10:31:BF:FC:ED").unwrap();
        let mac_b = canonical_mac("58:10:31:BF:FC:EE").unwrap();
        let a = dev(0, "58:10:31:BF:FC:ED", 0x0CE6, Some(Link::Usb), Some(80));
        let b = dev(1, "58:10:31:BF:FC:EE", 0x0CE6, Some(Link::Bluetooth), Some(40));
        // A is read directly with a verified address: its DSX entry never becomes a second row,
        // B stays visible — in both enumeration orders, whatever the link heuristic would pick.
        for dsx in [vec![a.clone(), b.clone()], vec![b.clone(), a.clone()]] {
            let rows = fallback_rows(&dsx, |_| 1, &[], &[(0x0CE6, mac_a.clone())]);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].mac, b.mac);
        }
        // Without a proven match neither valid-address entry is dropped: the direct read's own
        // address is unverified, so the system cannot establish that either DSX row is it. Both
        // stay visible (the old count-only heuristic could hide the second controller).
        let rows = fallback_rows(&[a.clone(), b.clone()], |_| 1, &[(0x0CE6, false)], &[]);
        assert_eq!(rows.len(), 2);
        // Both verified: nothing left for DSX.
        assert!(fallback_rows(&[a.clone(), b.clone()], |_| 2, &[], &[(0x0CE6, mac_a.clone()), (0x0CE6, mac_b.clone())]).is_empty());
        // A verified address of another model does not exclude this model's entries.
        assert_eq!(fallback_rows(&[a.clone(), b.clone()], |_| 1, &[], &[(0x0DF2, mac_a.clone())]).len(), 2);
        // An invalid DSX MAC is never a proven match; the count heuristic still applies to it.
        let bad = dev(2, "XX", 0x0CE6, Some(Link::Usb), Some(60));
        let rows = fallback_rows(&[a.clone(), bad.clone()], |_| 1, &[], &[(0x0CE6, mac_a.clone())]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].mac, "XX");
        // No verified address anywhere: both valid-address rows are kept, in either input order.
        for dsx in [vec![a.clone(), b.clone()], vec![b.clone(), a.clone()]] {
            assert_eq!(fallback_rows(&dsx, |_| 1, &[], &[]).len(), 2);
        }
    }

    #[test]
    fn several_direct_interfaces_and_dsx_records_of_one_controller_do_not_double_count() {
        let mac_a = canonical_mac("58:10:31:BF:FC:ED").unwrap();
        let mac_b = canonical_mac("58:10:31:BF:FC:EE").unwrap();
        let a = dev(0, "58:10:31:BF:FC:ED", 0x0CE6, Some(Link::Usb), Some(80));
        let b = dev(1, "58:10:31:BF:FC:EE", 0x0CE6, Some(Link::Bluetooth), Some(40));
        // A is read over USB and Bluetooth at once (two direct interfaces, one verified address):
        // its DSX record is excluded once, B stays — whatever order DSX lists them in.
        let ids = [(0x0CE6, mac_a.clone()), (0x0CE6, mac_a.clone())];
        for dsx in [vec![a.clone(), b.clone()], vec![b.clone(), a.clone()]] {
            let rows = fallback_rows(&dsx, |_| 2, &[], &ids);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].mac, b.mac);
        }
        // DSX repeats one controller several times (different Index / link): still one row per
        // address, and the other controller is not lost, in any input order.
        let a2 = dev(2, "58-10-31-BF-FC-ED", 0x0CE6, Some(Link::Bluetooth), Some(80));
        let b2 = dev(3, "581031bffcee", 0x0CE6, Some(Link::Usb), Some(40));
        for dsx in [vec![a.clone(), a2.clone(), b.clone(), b2.clone()], vec![b2.clone(), a2.clone(), b.clone(), a.clone()]] {
            let rows = fallback_rows(&dsx, |_| 0, &[], &[]);
            assert_eq!(rows.len(), 2);
            let macs: Vec<String> = rows.iter().map(|d| canonical_mac(&d.mac).unwrap()).collect();
            assert!(macs.contains(&mac_a) && macs.contains(&mac_b));
        }
    }

    // Independent-review regressions (reference/selection.rs), reproduced on the base first.

    #[test]
    fn an_unidentified_direct_controller_does_not_hide_unmatched_dsx_controller() {
        // A is read directly but its GET_FEATURE failed (no verified MAC); the hidden physical
        // B is reported by DSX alone. B must stay visible: the system cannot prove it is A.
        let hidden_dsx = DsxDevice { index: 0, mac: "02:11:22:33:44:56".into(), pid: 0x0CE6, link: Some(Link::Bluetooth), battery: Some(40) };
        let rows = fallback_rows(&[hidden_dsx], |_| 1, &[(0x0CE6, true)], &[]);
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn malformed_overseparated_address_cannot_be_a_verified_identity() {
        assert!(crate::ps_id::id_of(0x0CE6, "02:11:22:33:44::5").is_none());
    }

    #[test]
    fn held_measurement_keeps_its_original_time_and_expires() {
        let last = vec![(dev(0, "AA", 0x0CE6, Some(Link::Bluetooth), Some(40)), 1000u64)];
        // Within the hold window: the value and its original time.
        assert_eq!(held(&last, 1000 + 60, "AA", 0), Some((40, Some(Link::Bluetooth), 1000)));
        assert_eq!(held(&last, 1000 + HOLD_MAX_SEC, "AA", 0), Some((40, Some(Link::Bluetooth), 1000)));
        // After it: nothing (the caller shows "No fresh data").
        assert_eq!(held(&last, 1000 + HOLD_MAX_SEC + 1, "AA", 0), None);
        // Unknown MAC / index, an invalid cached level, or no cache: nothing.
        assert_eq!(held(&last, 1060, "ZZ", 9), None);
        let bad = vec![(dev(0, "AA", 0x0CE6, None, None), 1000u64)];
        assert_eq!(held(&bad, 1060, "AA", 0), None);
        assert_eq!(held(&[], 1060, "AA", 0), None);
        // Empty MAC matches by Index.
        let no_mac = vec![(dev(3, "", 0x0CE6, None, Some(55)), 1000u64)];
        assert_eq!(held(&no_mac, 1060, "", 3), Some((55, None, 1000)));
        // Per-device times: an old entry expires while a fresh one holds.
        let mixed = vec![(dev(0, "AA", 0x0CE6, None, Some(40)), 1000u64), (dev(1, "BB", 0x0CE6, None, Some(60)), 5000u64)];
        assert_eq!(held(&mixed, 5060, "AA", 0), None);
        assert_eq!(held(&mixed, 5060, "BB", 1), Some((60, None, 5000)));
    }

    #[test]
    fn an_invalid_fresh_level_keeps_the_previous_measurement_and_time() {
        let old = vec![(dev(0, "AA", 0x0CE6, Some(Link::Bluetooth), Some(40)), 1000u64)];
        // A fresh answer with an invalid level: the old value and its original time survive.
        let bad = vec![dev(0, "AA", 0x0CE6, Some(Link::Bluetooth), None)];
        let merged = merge_valid(old.clone(), &bad, 2000);
        assert_eq!(merged, old);
        assert_eq!(held(&merged, 2060, "AA", 0), Some((40, Some(Link::Bluetooth), 1000)));
        // A fresh valid level replaces the entry with the new time.
        let good = vec![dev(0, "AA", 0x0CE6, Some(Link::Bluetooth), Some(35))];
        let merged = merge_valid(old.clone(), &good, 2000);
        assert_eq!(held(&merged, 2060, "AA", 0), Some((35, Some(Link::Bluetooth), 2000)));
        // A controller DSX no longer reports is dropped (it is gone, not stale).
        assert!(merge_valid(old.clone(), &[], 2000).is_empty());
        // A second controller keeps its own entry and time.
        let two = vec![dev(0, "AA", 0x0CE6, None, Some(40)), dev(1, "BB", 0x0CE6, None, Some(60))];
        let merged = merge_valid(old, &two, 2000);
        assert_eq!(merged.len(), 2);
        assert_eq!(held(&merged, 2060, "BB", 1), Some((60, None, 2000)));
    }

    #[test]
    fn udp_query_against_a_local_responder() {
        // A loopback responder that answers with the live-shaped status: the query parses it.
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut buf = [0u8; 2048];
            let (n, from) = server.recv_from(&mut buf).unwrap();
            assert_eq!(std::str::from_utf8(&buf[..n]).unwrap(), REQUEST);
            server.send_to(LIVE.as_bytes(), from).unwrap();
        });
        assert_eq!(query(port), Probe::Ok(parse_status(LIVE)));
        handle.join().unwrap();
    }

    #[test]
    fn udp_query_without_a_listener_is_not_ok() {
        // Bind and drop: nothing listens on that port any more. Windows reports ConnectionReset
        // (ICMP port unreachable); a dropped ICMP would be a timeout - both mean "no answer".
        let port = {
            let s = UdpSocket::bind("127.0.0.1:0").unwrap();
            s.local_addr().unwrap().port()
        };
        assert!(matches!(query(port), Probe::NotListening | Probe::Timeout));
        // A listener that never answers: the receive timeout bounds the wait.
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        let at = Instant::now();
        assert_eq!(query(port), Probe::Timeout);
        assert!(at.elapsed() < Duration::from_secs(2));
        drop(silent);
    }
}