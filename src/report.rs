//! "Request support for a device": the device list and the text of the request.
//!
//! The window (report_window.rs) lets the user pick a device that is not shown, and *Send* copies
//! what is shown in the window and opens the device-requests forum on Discord. Nothing is sent
//! from the app itself: the user pastes the request there and sends it.
//!
//! Privacy: the request holds the device name, its type, the user's own notes and a short technical
//! summary (vendor / product id, HID usage pages and report sizes, USB interface classes, the Windows
//! build). No serial numbers, device paths or Bluetooth addresses.
use std::collections::{BTreeMap, HashMap, HashSet};

use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_Class, DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_FriendlyName, DEVPKEY_Device_Service,
};

use crate::device::DeviceStatus;
use crate::drivers::sdi::{CLASS_OF_DEVICE, DevNode, DevSet};
use crate::hid::{self, HidColl};
use crate::i18n::{tr, trf};

pub const REPO: &str = crate::update::UPSTREAM_REPO;

/// Types the user can choose (sent in English).
pub const TYPES: [&str; 5] = ["mouse", "keyboard", "headset", "controller", "other"];

/// One physical device the user can pick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidate {
    pub vid: u16,
    pub pid: u16,
    pub name: String,
    /// "if2 FFFF:0001 65/65/65" per HID collection (input / output / feature report length).
    pub hid: Vec<String>,
    /// "HIDClass (HidUsb)", "MEDIA (usbaudio)" ... -> count.
    pub usb: BTreeMap<String, u32>,
    /// Bluetooth device without vendor / product id (e.g. headphones with no HID interface).
    pub bluetooth: bool,
    pub vendor: bool,
    pub mouse: bool,
    pub keyboard: bool,
    pub gamepad: bool,
    pub audio: bool,
}

impl Candidate {
    /// Best guess of the type, as an index into TYPES.
    pub fn type_index(&self) -> usize {
        if self.gamepad {
            3
        } else if self.audio {
            2
        } else if self.mouse {
            0
        } else if self.keyboard {
            1
        } else {
            4
        }
    }

    pub fn ids(&self) -> String {
        format!("{:04X}:{:04X}", self.vid, self.pid)
    }

    /// The line shown in the device list.
    pub fn label(&self) -> String {
        if self.bluetooth { format!("{}  (Bluetooth)", self.name) } else { format!("{}  ({})", self.name, self.ids()) }
    }

    fn add_hid(&mut self, c: &HidColl) {
        self.hid.push(format!("if{} {:04X}:{:04X} {}/{}/{}", c.iface, c.page(), c.usage(), c.in_len(), c.out_len(), c.feat_len()));
        self.vendor |= c.page() >= 0xFF00;
        if c.page() == 0x01 {
            self.mouse |= c.usage() == 0x02;
            self.keyboard |= c.usage() == 0x06;
            self.gamepad |= c.usage() == 0x04 || c.usage() == 0x05;
        }
        self.audio |= c.page() == 0x0B; // telephony page: headset buttons
    }
}

/// Vendor / product id from a USB instance id or HID path ("VID_046D&PID_C547") or a Bluetooth HID
/// path ("_VID&0002046D_PID&B023", where the first four digits name the id's source).
pub fn parse_ids(id: &str) -> Option<(u16, u16)> {
    let u = id.to_ascii_uppercase();
    let hex = |s: &str, at: usize| u16::from_str_radix(s.get(at..at + 4)?, 16).ok();
    if let (Some(v), Some(p)) = (u.find("VID_"), u.find("PID_")) {
        return Some((hex(&u, v + 4)?, hex(&u, p + 4)?)).filter(|(v, _)| *v != 0);
    }
    if let (Some(v), Some(p)) = (u.find("VID&"), u.find("PID&")) {
        return Some((hex(&u, v + 8)?, hex(&u, p + 4)?)).filter(|(v, _)| *v != 0);
    }
    None
}

fn interface_of(path: &str) -> i32 {
    let u = path.to_ascii_uppercase();
    u.find("&MI_").and_then(|i| i32::from_str_radix(u.get(i + 4..i + 6)?, 16).ok()).unwrap_or(-1)
}

fn node_name(n: &DevNode) -> String {
    // What the device itself reports (e.g. "Pulsar 8K Dongle"), else what Windows calls it.
    n.string(&DEVPKEY_Device_BusReportedDeviceDesc)
        .or_else(|| n.string(&DEVPKEY_Device_FriendlyName))
        .or_else(|| n.string(&DEVPKEY_Device_DeviceDesc))
        .unwrap_or_default()
}

/// Every device the user could mean: HID devices (also the ones another program holds), every USB
/// device (also audio-only or WinUSB dongles without a HID interface) and the Bluetooth devices
/// Windows knows. Devices with a vendor-defined interface or audio come first: that is where battery
/// protocols live.
pub fn scan() -> Vec<Candidate> {
    let mut by_id: HashMap<(u16, u16), Candidate> = HashMap::new();
    let colls = hid::enum_hid();
    for c in colls.iter().filter(|c| c.vid != 0) {
        let d = by_id.entry((c.vid, c.pid)).or_insert_with(|| Candidate { vid: c.vid, pid: c.pid, ..Default::default() });
        if d.name.is_empty() {
            d.name = clean_name(&hid::product_string(c));
        }
        d.add_hid(c);
    }
    // HID interfaces that could not be opened (held exclusively by another program).
    let opened: HashSet<String> = colls.iter().map(|c| c.path.to_ascii_uppercase()).collect();
    for path in hid::interface_paths() {
        if opened.contains(&path.to_ascii_uppercase()) {
            continue;
        }
        if let Some((vid, pid)) = parse_ids(&path) {
            let d = by_id.entry((vid, pid)).or_insert_with(|| Candidate { vid, pid, ..Default::default() });
            d.hid.push(format!("if{} (could not open)", interface_of(&path)));
        }
    }
    // USB devices and their interfaces.
    let mut hubs = HashSet::new();
    if let Some(set) = DevSet::present(Some("USB")) {
        for n in set.nodes() {
            let Some((vid, pid)) = parse_ids(&n.instance_id) else { continue };
            let class = n.string(&DEVPKEY_Device_Class).unwrap_or_default();
            let service = n.string(&DEVPKEY_Device_Service).unwrap_or_default();
            let label =
                format!("{}{}", if class.is_empty() { "unknown" } else { &class }, if service.is_empty() { String::new() } else { format!(" ({service})") });
            let d = by_id.entry((vid, pid)).or_insert_with(|| Candidate { vid, pid, ..Default::default() });
            let is_interface = n.instance_id.to_ascii_uppercase().contains("&MI_");
            if !is_interface {
                if d.name.is_empty() {
                    d.name = clean_name(&node_name(&n));
                }
                if service.to_ascii_uppercase().contains("HUB") {
                    hubs.insert((vid, pid));
                }
                if class.eq_ignore_ascii_case("USB") {
                    continue; // composite parent: its interfaces follow
                }
            }
            d.audio |= class.eq_ignore_ascii_case("MEDIA");
            *d.usb.entry(label).or_default() += 1;
        }
    }
    let mut out: Vec<Candidate> = by_id.into_values().filter(|d| !hubs.contains(&(d.vid, d.pid))).collect();
    // Bluetooth devices Windows knows (paired), by name: headphones often have no HID interface.
    let known: HashSet<String> = out.iter().map(|d| d.name.to_ascii_lowercase()).collect();
    for e in ["BTHENUM", "BTHLE"] {
        let Some(set) = DevSet::present(Some(e)) else { continue };
        for n in set.nodes() {
            if !n.instance_id.to_ascii_uppercase().starts_with(&format!("{e}\\DEV_")) {
                continue;
            }
            let name = clean_name(&node_name(&n));
            if name.is_empty() || known.contains(&name.to_ascii_lowercase()) || out.iter().any(|d| d.bluetooth && d.name == name) {
                continue;
            }
            let mut d = Candidate { name, bluetooth: true, ..Default::default() };
            if let Some(cod) = n.u32(&CLASS_OF_DEVICE) {
                apply_class_of_device(&mut d, cod);
            } else {
                apply_kind(&mut d);
            }
            out.push(d);
        }
    }
    for d in &mut out {
        if d.name.is_empty() {
            d.name = "Unknown device".into();
        }
    }
    sort(&mut out);
    out
}

/// A device name without control characters; empty when nothing readable is left (some devices
/// return garbage as their HID product string, then the USB name is used).
pub fn clean_name(s: &str) -> String {
    let t: String = s.chars().filter(|c| !c.is_control()).collect();
    let t = t.trim();
    if t.chars().any(|c| c.is_alphanumeric()) { t.to_string() } else { String::new() }
}

fn apply_kind(d: &mut Candidate) {
    use crate::device::DeviceKind;
    match crate::util::guess_kind(&d.name) {
        DeviceKind::Mouse => d.mouse = true,
        DeviceKind::Keyboard => d.keyboard = true,
        DeviceKind::Headset | DeviceKind::Earbuds => d.audio = true,
        DeviceKind::Gamepad => d.gamepad = true,
        _ => {}
    }
}

/// Bluetooth class of device: major class audio (4) or peripheral (5, with keyboard / pointing /
/// gamepad in the minor class).
pub fn apply_class_of_device(d: &mut Candidate, cod: u32) {
    let major = (cod >> 8) & 0x1F;
    let minor = (cod >> 2) & 0x3F;
    match major {
        4 => d.audio = true,
        5 => {
            d.keyboard |= minor & 0x10 != 0;
            d.mouse |= minor & 0x20 != 0;
            d.gamepad |= matches!(minor & 0x0F, 1 | 2);
        }
        _ => apply_kind(d),
    }
}

pub fn sort(list: &mut [Candidate]) {
    list.sort_by(|a, b| {
        let ia = a.vendor || a.audio;
        let ib = b.vendor || b.audio;
        ib.cmp(&ia).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// Windows build with update revision, e.g. "26300.9974".
pub fn windows_build() -> String {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;
    let key = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let mut build = [0u16; 32];
    let mut size = (build.len() * 2) as u32;
    let mut ubr = 0u32;
    let mut ubr_size = 4u32;
    unsafe {
        let _ = RegGetValueW(HKEY_LOCAL_MACHINE, key, w!("CurrentBuild"), RRF_RT_REG_SZ, None, Some(build.as_mut_ptr().cast()), Some(&mut size));
        let _ = RegGetValueW(HKEY_LOCAL_MACHINE, key, w!("UBR"), RRF_RT_REG_DWORD, None, Some((&mut ubr as *mut u32).cast()), Some(&mut ubr_size));
    }
    format!("{}.{}", crate::util::from_wide(&build), ubr)
}

/// What the user filled in.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub model: String,
    /// Optional; shown in the (public) issue.
    pub name: String,
    pub kind: String,
    pub notes: String,
}

/// Short technical summary of the picked device (or of none).
pub fn tech_summary(c: Option<&Candidate>) -> Vec<String> {
    let Some(c) = c else { return vec!["Device not in the app's list.".into()] };
    let mut out = Vec::new();
    if c.bluetooth {
        out.push("Bluetooth device, no vendor / product id from Windows.".into());
        return out;
    }
    out.push(format!("IDs: `{}`", c.ids()));
    if c.hid.is_empty() {
        out.push("HID: none".into());
    } else {
        let shown: Vec<String> = c.hid.iter().take(16).map(|h| format!("`{h}`")).collect();
        let more = if c.hid.len() > 16 { format!(" (+{} more)", c.hid.len() - 16) } else { String::new() };
        out.push(format!("HID (if page:usage in/out/feature): {}{more}", shown.join(", ")));
    }
    if !c.usb.is_empty() {
        let parts: Vec<String> = c.usb.iter().map(|(l, n)| if *n > 1 { format!("{l} x{n}") } else { l.clone() }).collect();
        out.push(format!("USB: {}", parts.join(", ")));
    }
    out
}

pub fn issue_title(r: &Request, c: Option<&Candidate>) -> String {
    match c.filter(|c| !c.bluetooth) {
        Some(c) => format!("Device request: {} ({})", r.model, c.ids()),
        None => format!("Device request: {}", r.model),
    }
}

/// Body of the GitHub issue (Markdown, \n line ends).
pub fn issue_body(r: &Request, c: Option<&Candidate>, windows_build: &str, app_version: &str) -> String {
    let mut s = format!("### Device\n{}\n\n### Type\n{}\n\n", r.model, r.kind);
    if !r.name.trim().is_empty() {
        s += &format!("### Requested by\n{}\n\n", r.name.trim());
    }
    if !r.notes.trim().is_empty() {
        s += &format!("### Notes\n{}\n\n", r.notes.trim());
    }
    s += "### Technical summary\n";
    for line in tech_summary(c) {
        s += &format!("- {line}\n");
    }
    s += &format!("- Windows build {windows_build}, BatteryHub {app_version}\n\n");
    s += "_Sent from the BatteryHub app (Request support for a device)._\n";
    s
}

/// Percent-encodes everything except the unreserved URL characters.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

/// Where device requests are posted: the Discord invite to the device-requests forum (it joins the
/// server if needed). The app copies the request; the user makes a post for the device and pastes it.
pub const REQUESTS_CHANNEL: &str = "https://discord.gg/ST5YWwcCxb";

/// The request as one Discord message: the title in bold, then the body. Discord takes at most
/// 2000 characters, so a longer one is cut at a line end (the HID list is the long part).
pub fn discord_message(title: &str, body: &str) -> String {
    const MAX: usize = 1990;
    let mut s = format!("**{title}**\n{body}");
    if s.chars().count() > MAX {
        let cut: String = s.chars().take(MAX - 2).collect();
        let end = cut.rfind('\n').unwrap_or(cut.len());
        s = format!("{}\n…", &cut[..end]);
    }
    s
}

/// Link to GitHub's "new issue" form, filled in.
pub fn issue_url(title: &str, body: &str) -> String {
    format!("https://github.com/{REPO}/issues/new?title={}&body={}", url_encode(title), url_encode(body))
}

/// Everything the scan found, for "Copy full report".
pub fn full_report(list: &[Candidate], picked: Option<&Candidate>, title: &str, body: &str) -> String {
    let mut s = format!("{title}\n\n{body}\n---\nAll devices BatteryHub sees:\n");
    for c in list {
        let mark = if picked == Some(c) { "> " } else { "  " };
        s += &format!("{mark}{}\n", c.label());
        for line in tech_summary(Some(c)).iter().skip(1) {
            s += &format!("      {}\n", line.replace('`', ""));
        }
    }
    s
}

/// A device BatteryHub is reading right now (from the live poll), so diagnostics can state the
/// actual connection channel and level instead of guessing.
#[derive(Clone, Debug, Default)]
pub struct Live {
    pub vid: u16,
    pub pid: u16,
    /// Device-reported name (for matching Bluetooth devices that have no VID/PID).
    pub name: String,
    pub percent: i32,
    /// The driver's channel, e.g. "2.4 GHz receiver", "Bluetooth", "USB cable".
    pub via: String,
    pub charging: bool,
    pub asleep: bool,
}

/// Short device info for the clipboard (Diagnostics -> "Copy device info"): the model, how it is
/// connected and whether its battery is readable. The model comes only from a driver table.
/// A custom display name or a Bluetooth advertisement can identify a person or a unit.
pub fn device_info(device: &DeviceStatus) -> String {
    let model = device.hardware_model.map_or_else(|| device.kind.label(), str::to_owned);
    let mut out = format!("BatteryHub {}\n", crate::install::version_label());
    out += &trf("Model: {model}", &[("model", &model)]);
    out.push('\n');
    let mut connection = match device.via.as_str() {
        channel @ ("2.4 GHz receiver" | "2.4 GHz dongle" | "Bluetooth" | "HID" | "Logitech receiver" | "Corsair receiver" | "Razer receiver"
        | "Jabra Link 390" | "USB / Bluetooth" | "USB base station" | "UWB base station" | "USB cable" | "Virtual controller" | "Wireless adapter"
        | "Xbox Wireless" | "Xbox Wireless / Bluetooth" | "DSX (UDP)") => tr(channel),
        _ => "?".into(),
    };
    if let Some((vid, pid)) = device.hw {
        connection += &format!(" ({vid:04X}:{pid:04X})");
    }
    out += &trf("Connection: {connection}", &[("connection", &connection)]);
    out.push('\n');
    let battery = if !device.connected {
        tr("disconnected")
    } else if device.asleep {
        tr("asleep")
    } else if !device.measurement_held && (0..=100).contains(&device.percent) {
        format!("{}%", device.percent)
    } else if device.charging && (device.charge_reported || device.usb_charge_power == Some(true)) {
        tr("charging")
    } else {
        tr("No fresh data")
    };
    out += &trf("Battery: {state}", &[("state", &battery)]);
    out.push('\n');
    out
}

/// The one hardware EQ BatteryHub implements (ATK N9 Ultra receiver). N9 Pro battery is supported
/// but its EQ is not implemented, so it is not reported as EQ-available.
fn eq_available(c: &Candidate) -> bool {
    (c.vid, c.pid) == crate::drivers::atk_serial::N9_ULTRA_RECEIVER
}

/// The live reading of a candidate, matched by VID/PID or (for Bluetooth) by name.
fn live_hit<'a>(c: &Candidate, live: &'a [Live]) -> Option<&'a Live> {
    live.iter().find(|l| if c.vid != 0 { l.vid == c.vid && l.pid == c.pid } else { c.bluetooth && !l.name.is_empty() && l.name.eq_ignore_ascii_case(&c.name) })
}

/// Explicit connection states for the connection wizard, kept separate: the receiver (or the
/// Bluetooth pairing), the device itself (awake / asleep / not reporting), and the check result.
/// Only states that are actually established are stated - nothing is guessed.
pub fn connection_states(c: &Candidate, live: &[Live]) -> Vec<String> {
    let hit = live_hit(c, live);
    let mut out = Vec::new();
    if c.bluetooth {
        out.push(format!("Bluetooth: {}.", if hit.is_some() { "connected" } else { "paired in Windows, not connected" }));
    } else {
        out.push("Receiver: connected - Windows sees it.".into());
        let device = match hit {
            Some(l) if l.asleep => "asleep (last known value)",
            Some(l) if l.percent >= 0 => "awake, reporting",
            Some(_) => "on, level unknown",
            None => "not reporting (off, asleep or out of range)",
        };
        out.push(format!("Device: {device}."));
    }
    let check = match hit {
        Some(l) if l.percent >= 0 => format!("battery read ({}%{})", l.percent, if l.charging { ", charging" } else { "" }),
        Some(_) => "battery not read yet".into(),
        None => "battery not read".into(),
    };
    out.push(format!("Check result: {check}."));
    out
}

/// The owner's steps to let BatteryHub see a physical controller HidHide hides. Pure: the exact
/// program path is the one to allow on HidHide's Applications tab. BatteryHub never changes HidHide.
pub fn hidhide_owner_steps(exe: &str) -> String {
    format!(
        "HidHide is installed and is the likely cause. To read the real battery (owner action - BatteryHub does not change HidHide, DSX or drivers): \
         1) open HidHide Configuration Client, Applications tab; 2) add this exact program path to the allowed list: {exe}; \
         3) reconnect the controller (or toggle it off/on); 4) re-read. Alternatively turn off the DSX virtual emulation so the physical interface is the only one. \
         Until then the last confirmed physical measurement is kept with its time; no fake percent is shown.\n"
    )
}

/// The owner's steps to enable DSX's local UDP status interface in DSX's own UI. Pure: BatteryHub
/// never edits DSX configuration, restarts DSX or touches its profiles / emulation.
pub fn dsx_udp_owner_steps(port: u16) -> String {
    format!(
        "DSX is running but its local UDP status interface is not listening. To read the charge via DSX (owner action - BatteryHub does not change DSX settings, profiles or emulation): \
         1) open DSX -> Settings -> Networking; 2) turn on Incoming UDP (the legacy Mod system UDP interface, DSX v3.1 beta 1.37 or newer); \
         3) keep port {port} (DSX writes it to %LocalAppData%\\DSX\\DSX_UDP_PortNumber.txt); 4) re-read in BatteryHub. \
         BatteryHub only sends the read-only GetDSXStatus query to 127.0.0.1:{port}; there is no port scanning and no write instruction.\n"
    )
}

/// The state of the read-only DSX status fallback and the owner's next step. Shown only while a
/// physical controller is hidden or only the virtual one is visible (never for a direct read).
fn dsx_status_note() -> String {
    use crate::drivers::dsx;
    if !dsx::enabled() {
        return "Reading charge via DSX is turned off in BatteryHub (Settings -> Application -> \"Read DualSense charge via DSX (UDP)\").\n".into();
    }
    match dsx::probe() {
        dsx::Probe::Ok(_) => "DSX status (read-only GetDSXStatus over loopback UDP) is reachable: while the physical HID interface is hidden, the charge is read via DSX and labelled \"Via DSX\".\n".into(),
        dsx::Probe::NotListening if dsx::dsx_running() => dsx_udp_owner_steps(dsx::port()),
        dsx::Probe::NotListening => "DSX is not running. Start DSX and enable its Incoming UDP interface, or let BatteryHub read the physical controller directly (the HidHide step above).\n".into(),
        dsx::Probe::Timeout => "DSX did not answer the status query within the timeout; the last confirmed measurement is kept with its time.\n".into(),
        dsx::Probe::Disabled => String::new(),
    }
}

/// Practical diagnostics: explicit connection channel and the three separate states
/// "Windows sees it", "BatteryHub reads its battery", "hardware EQ available", then one clear,
/// device-agnostic next step. `live` is the current read list (empty for the standalone --report).
pub fn diagnosis(c: Option<&Candidate>, live: &[Live]) -> String {
    let Some(c) = c else {
        return tr("Choose a device to check its connection, battery and equalizer.");
    };
    let hit = live_hit(c, live);
    // Connection channel: the driver's actual channel when read, otherwise only what Windows shows.
    let channel = if let Some(l) = hit {
        l.via.clone()
    } else if c.bluetooth {
        "Bluetooth".into()
    } else if c.vendor {
        "USB / HID (vendor interface)".into()
    } else if c.audio {
        "USB audio".into()
    } else if !c.hid.is_empty() {
        "USB / HID".into()
    } else {
        "USB (no HID interface)".into()
    };
    let mut out = format!("{}\n", trf("Connection: {channel}. Windows sees this device: yes.", &[("channel", &tr(&channel))]));
    for line in connection_states(c, live) {
        out += &format!("{line}\n");
    }
    match hit {
        Some(l) => {
            let level = if l.percent >= 0 { format!("{}%", l.percent) } else { tr("No battery data yet") };
            let charge = if l.charging { format!(", {}", tr("charging")) } else { String::new() };
            let sleep = if l.asleep { format!(" ({})", tr("asleep")) } else { String::new() };
            let level = format!("{level}{charge}{sleep}");
            out += &trf("Battery read by BatteryHub: yes - {level}.", &[("level", &level)]);
            out.push('\n');
        }
        None => {
            out += &tr("Battery read by BatteryHub: no.");
            out.push('\n');
        }
    }
    if eq_available(c) {
        out += &tr("Hardware EQ: available (ATK N9 Ultra, 10 bands).");
        out.push('\n');
    } else {
        out += &tr("Hardware EQ: not available for this device.");
        out.push('\n');
    }
    if c.hid.iter().any(|h| h.contains("could not open")) {
        out +=
            "Note: some HID interfaces could not be opened - another program holds them exclusively (\"could not open\", distinct from a hidden interface).\n";
    }
    // A confirmed virtual controller (DSX / ViGEm): its fixed battery is never shown as the
    // physical level. When a physical controller of the same model is present in PnP but its HID
    // interface is not enumerable by this process, name the confirmed cause and the owner's steps.
    if hit.is_some_and(|l| l.via == "Virtual controller") || (c.vid == 0x054C && (c.pid == 0x0CE6 || c.pid == 0x0DF2 || c.pid == 0x05C4 || c.pid == 0x09CC)) {
        let opened: Vec<String> = hid::enum_hid().into_iter().map(|c| c.path).collect();
        let hidden = crate::drivers::playstation::hidden_physical(&opened);
        let hid_here = hidden.iter().find(|h| h.pid == c.pid);
        out += "Note: a software-created virtual controller (e.g. DSX on a Nefarius ViGEm bus) is present; its fixed battery is never shown as the physical level and never reaches the history.\n";
        if let Some(h) = hid_here {
            let link = if h.bt { "Bluetooth" } else { "USB" };
            out += &format!(
                "Confirmed: a physical {link} controller is present in Windows (its PnP node exists), but its HID interface is hidden from BatteryHub - the process cannot enumerate it. \
                 This is separate from \"could not open\" (interface visible but held) and from \"no report\" (interface read but silent).\n"
            );
            if crate::drivers::playstation::hidhide_installed() {
                let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "BatteryHub-Taskbar.exe".into());
                out += &hidhide_owner_steps(&exe);
            } else {
                out += "A filter driver is hiding the physical interface. Make the physical controller visible to BatteryHub (check any device-hiding filter such as HidHide) or turn off the virtual emulation, then reconnect and re-read.\n";
            }
        }
        if hid_here.is_some() || hit.is_none_or(|l| l.via == "Virtual controller") {
            out += &dsx_status_note();
        }
    }
    // One clear next step, generic (no guess about this device's protocol).
    if hit.is_none() {
        out += "Next step: wake the device and check its power / charge; plug the receiver directly into the PC (avoid hubs); \
                close the vendor's own software (it can hold the receiver or port); on Bluetooth, connect it in Windows settings. \
                If it is still not read, capture what it sends with --listen VID:PID and use Send to request support - commands are not guessed.";
    } else if eq_available(c) {
        out += &tr("Next step: none for battery; open the N9 EQ editor from the device menu to adjust sound.");
    } else {
        out += &tr("Next step: none - the battery is being read.");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeviceKind;

    fn roccat() -> Candidate {
        let mut c = Candidate { vid: 0x1E7D, pid: 0x3A3F, name: "ROCCAT Syn Max Air".into(), ..Default::default() };
        c.hid = vec!["if3 FF00:0001 64/64/0".into(), "if4 000C:0001 3/0/0".into()];
        c.usb.insert("HIDClass (HidUsb)".into(), 2);
        c.usb.insert("MEDIA (usbaudio)".into(), 1);
        c.vendor = true;
        c.audio = true;
        c
    }

    #[test]
    fn ids_from_paths() {
        assert_eq!(parse_ids(r"USB\VID_046D&PID_C547&MI_02\7&1"), Some((0x046D, 0xC547)));
        assert_eq!(parse_ids(r"\\?\hid#{00001124-0000}_vid&0002046d_pid&b023#9"), Some((0x046D, 0xB023)));
        assert_eq!(parse_ids(r"USB\ROOT_HUB30\4&1"), None);
        assert_eq!(interface_of(r"\\?\hid#vid_1e7d&pid_3a3f&mi_03#8"), 3);
    }

    #[test]
    fn device_info_is_short_and_carries_no_unit_identifiers() {
        let d = DeviceStatus {
            key: "logi:unit:DEADBEEF".into(),
            name: "Nikita's keyboard 01:23:45:67:89:AB".into(),
            hardware_model: Some("Logitech MX Keys S"),
            via: "Bluetooth".into(),
            kind: DeviceKind::Keyboard,
            percent: 76,
            charging: true,
            charge_reported: true,
            hw: Some((0x046D, 0xB378)),
            bt_container: "{12345678-1234-5678-90AB-CDEF12345678}".into(),
            ..Default::default()
        };
        let text = device_info(&d);
        assert!(text.contains("Logitech MX Keys S"), "{text}");
        assert!(text.contains("Bluetooth"), "{text}");
        assert!(text.contains("046D:B378"), "{text}"); // the model revision, not the unit
        assert!(text.contains("76%"), "{text}");
        // Nothing that identifies this PC or this unit: no key serial, container id or address.
        assert!(!text.contains("DEADBEEF"), "{text}");
        assert!(!text.contains("12345678"), "{text}");
        assert!(!text.contains("logi:"), "{text}");
        assert!(!text.contains("Nikita"), "{text}");
        assert!(!text.contains("01:23"), "{text}");
        // No reading yet and disconnected states stay explicit, never a made-up percent.
        let mut unknown = DeviceStatus { name: "Rapoo mouse".into(), via: "2.4 GHz receiver".into(), ..Default::default() };
        assert!(device_info(&unknown).contains(&tr("No fresh data")));
        unknown.connected = false;
        assert!(device_info(&unknown).contains(&tr("disconnected")));
    }

    #[test]
    fn device_info_does_not_copy_an_advertised_bluetooth_name() {
        let device = DeviceStatus {
            name: "Alice's buds AA:BB:CC:DD:EE:FF".into(),
            via: "Bluetooth".into(),
            kind: DeviceKind::Earbuds,
            level_text: "untrusted description".into(),
            ..Default::default()
        };
        let text = device_info(&device);
        assert!(text.contains(&DeviceKind::Earbuds.label()));
        assert!(!text.contains("Alice"));
        assert!(!text.contains("AA:BB"));
        assert!(!text.contains("untrusted"));
    }

    #[test]
    fn types() {
        assert_eq!(TYPES[roccat().type_index()], "headset");
        let mut d = Candidate::default();
        apply_class_of_device(&mut d, 0x002580); // peripheral, pointing device
        assert_eq!(TYPES[d.type_index()], "mouse");
        let mut d = Candidate::default();
        apply_class_of_device(&mut d, 0x240404); // audio, headset
        assert_eq!(TYPES[d.type_index()], "headset");
    }

    #[test]
    fn issue_text() {
        let c = roccat();
        let r = Request { model: "ROCCAT Syn Max Air".into(), kind: "headset".into(), name: String::new(), notes: "  works with Swarm ".into() };
        assert_eq!(issue_title(&r, Some(&c)), "Device request: ROCCAT Syn Max Air (1E7D:3A3F)");
        let body = issue_body(&r, Some(&c), "26300.9974", "v1.2");
        assert!(body.starts_with("### Device\nROCCAT Syn Max Air\n\n### Type\nheadset\n\n### Notes\nworks with Swarm\n\n"));
        assert!(body.contains("- IDs: `1E7D:3A3F`\n"));
        assert!(body.contains("`if3 FF00:0001 64/64/0`, `if4 000C:0001 3/0/0`"));
        assert!(body.contains("- USB: HIDClass (HidUsb) x2, MEDIA (usbaudio)\n"));
        assert!(body.contains("- Windows build 26300.9974, BatteryHub v1.2\n"));
        let none = issue_body(&Request { model: "X".into(), kind: "other".into(), name: "Kris".into(), notes: String::new() }, None, "1.0", "v1.2");
        assert!(!none.contains("### Notes"));
        assert!(none.contains("### Requested by\nKris\n\n"));
        assert!(none.contains("- Device not in the app's list.\n"));
    }

    #[test]
    fn url() {
        assert_eq!(url_encode("a b&c=ü/#"), "a%20b%26c%3D%C3%BC%2F%23");
        assert_eq!(issue_url("T 1", "x\ny"), "https://github.com/ferloom/Wireless-Device-Battery-Monitor/issues/new?title=T%201&body=x%0Ay");
    }

    #[test]
    fn names() {
        assert_eq!(clean_name("\u{2}"), "");
        assert_eq!(clean_name(" LCS USB Audio\0 "), "LCS USB Audio");
    }

    #[test]
    fn diagnosis_states_connection_battery_and_eq_separately() {
        assert_eq!(diagnosis(None, &[]), tr("Choose a device to check its connection, battery and equalizer."));
        // N9 Ultra: seen + read (60%) + EQ available.
        let n9 = Candidate { vid: 0x373B, pid: 0x1204, name: "ATK N9 Ultra dongle".into(), vendor: true, ..Default::default() };
        let live_n9 = Live { vid: 0x373B, pid: 0x1204, name: "ATK N9 Ultra".into(), percent: 60, via: "2.4 GHz receiver".into(), ..Default::default() };
        let d = diagnosis(Some(&n9), &[live_n9.clone()]);
        assert!(d.contains("Connection: 2.4 GHz receiver"), "{d}");
        assert!(d.contains("Windows sees this device: yes"), "{d}");
        assert!(d.contains("Battery read by BatteryHub: yes - 60%"), "{d}");
        assert!(d.contains("Hardware EQ: available (ATK N9 Ultra"), "{d}");
        assert!(d.contains("Next step: none for battery"), "{d}");
        // Rapoo: seen + read (69%), no EQ.
        let rapoo = Candidate { vid: 0x24AE, pid: 0x1417, name: "Rapoo Gaming Device".into(), vendor: true, ..Default::default() };
        let live_r = Live { vid: 0x24AE, pid: 0x1417, percent: 69, via: "2.4 GHz receiver".into(), ..Default::default() };
        let d = diagnosis(Some(&rapoo), &[live_n9.clone(), live_r]);
        assert!(d.contains("Battery read by BatteryHub: yes - 69%"), "{d}");
        assert!(d.contains("Hardware EQ: not available"), "{d}");
        // Wave 75 Pro: Windows sees the receiver but battery is NOT read -> generic next step.
        let wave = Candidate { vid: 0x36B0, pid: 0x3002, name: "Wireless 2.4G Dongle".into(), vendor: true, ..Default::default() };
        let d = diagnosis(Some(&wave), &[live_n9]);
        assert!(d.contains("Windows sees this device: yes"), "{d}");
        assert!(d.contains("Battery read by BatteryHub: no"), "{d}");
        assert!(d.contains("Hardware EQ: not available"), "{d}");
        assert!(d.contains("Next step: wake the device"), "{d}");
        assert!(d.contains("--listen"), "{d}");
        // N9 Pro: battery may be read but EQ is NOT implemented -> not EQ-available.
        let pro = Candidate { vid: 0x373B, pid: 0x11CB, name: "ATK N9 Pro".into(), vendor: true, ..Default::default() };
        let d = diagnosis(Some(&pro), &[]);
        assert!(d.contains("Hardware EQ: not available"), "{d}");
        // Bluetooth matched by name when no VID/PID.
        let bt = Candidate { name: "Headphones".into(), bluetooth: true, ..Default::default() };
        let live_bt = Live { name: "Headphones".into(), percent: 80, via: "Bluetooth".into(), ..Default::default() };
        let d = diagnosis(Some(&bt), &[live_bt]);
        assert!(d.contains("Connection: Bluetooth"), "{d}");
        assert!(d.contains("Battery read by BatteryHub: yes - 80%"), "{d}");
        // Exclusive hold note.
        let held = Candidate { name: "Mouse".into(), hid: vec!["if2 (could not open)".into()], ..Default::default() };
        assert!(diagnosis(Some(&held), &[]).contains("exclusively"));
    }

    #[test]
    fn connection_states_separate_receiver_device_and_check() {
        let dongle = Candidate { vid: 0x373B, pid: 0x1204, name: "ATK N9 Ultra dongle".into(), vendor: true, ..Default::default() };
        // Awake and reporting.
        let live = Live { vid: 0x373B, pid: 0x1204, percent: 60, charging: true, via: "2.4 GHz receiver".into(), ..Default::default() };
        let s = connection_states(&dongle, &[live.clone()]).join("\n");
        assert!(s.contains("Receiver: connected"), "{s}");
        assert!(s.contains("Device: awake, reporting"), "{s}");
        assert!(s.contains("Check result: battery read (60%, charging)"), "{s}");
        // Asleep: the last known value, not a fresh reading.
        let asleep = Live { asleep: true, ..live.clone() };
        let s = connection_states(&dongle, &[asleep]).join("\n");
        assert!(s.contains("Device: asleep (last known value)"), "{s}");
        // Receiver present, device silent: not reporting, battery not read.
        let s = connection_states(&dongle, &[]).join("\n");
        assert!(s.contains("Device: not reporting"), "{s}");
        assert!(s.contains("Check result: battery not read"), "{s}");
        // Bluetooth: paired vs connected.
        let bt = Candidate { name: "Headphones".into(), bluetooth: true, ..Default::default() };
        let s = connection_states(&bt, &[]).join("\n");
        assert!(s.contains("Bluetooth: paired in Windows, not connected"), "{s}");
        let bt_live = Live { name: "Headphones".into(), percent: 80, via: "Bluetooth".into(), ..Default::default() };
        let s = connection_states(&bt, &[bt_live]).join("\n");
        assert!(s.contains("Bluetooth: connected"), "{s}");
        assert!(s.contains("Check result: battery read (80%)"), "{s}");
    }

    #[test]
    fn virtual_controller_diagnosis_explains_the_source_without_a_fake_level() {
        let ds = Candidate { vid: 0x054C, pid: 0x0CE6, name: "DualSense".into(), gamepad: true, ..Default::default() };
        let live = Live { vid: 0x054C, pid: 0x0CE6, name: "DualSense".into(), percent: -1, via: "Virtual controller".into(), ..Default::default() };
        let d = diagnosis(Some(&ds), &[live]);
        // Stable parts (the HidHide specifics depend on the machine's real PnP state).
        assert!(d.contains("Connection: Virtual controller"), "{d}");
        assert!(d.contains("software-created virtual controller"), "{d}");
        assert!(d.contains("never reaches the history"), "{d}");
        assert!(!d.contains("100%"), "{d}");
    }

    #[test]
    fn hidhide_steps_name_the_exact_exe_path_and_owner_actions() {
        let s = hidhide_owner_steps(r"C:\Apps\BatteryHub\batteryhub-taskbar.exe");
        assert!(s.contains(r"C:\Apps\BatteryHub\batteryhub-taskbar.exe"), "{s}");
        assert!(s.contains("Applications tab"), "{s}");
        assert!(s.contains("reconnect the controller"), "{s}");
        assert!(s.contains("does not change HidHide, DSX or drivers"), "{s}");
        assert!(s.contains("last confirmed physical measurement is kept with its time"), "{s}");
    }

    #[test]
    fn dsx_udp_steps_name_the_exact_menu_path_port_and_read_only_query() {
        let s = dsx_udp_owner_steps(6969);
        assert!(s.contains("Settings -> Networking"), "{s}");
        assert!(s.contains("Incoming UDP"), "{s}");
        assert!(s.contains("6969"), "{s}");
        assert!(s.contains("DSX_UDP_PortNumber.txt"), "{s}");
        assert!(s.contains("does not change DSX settings, profiles or emulation"), "{s}");
        assert!(s.contains("GetDSXStatus"), "{s}");
        assert!(s.contains("127.0.0.1:6969"), "{s}");
        assert!(s.contains("no port scanning"), "{s}");
    }

    #[test]
    fn vendor_first() {
        let mut l = vec![
            Candidate { name: "b keyboard".into(), ..Default::default() },
            Candidate { name: "Z dongle".into(), vendor: true, ..Default::default() },
            Candidate { name: "a mouse".into(), ..Default::default() },
        ];
        sort(&mut l);
        let names: Vec<&str> = l.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Z dongle", "a mouse", "b keyboard"]);
    }
}
