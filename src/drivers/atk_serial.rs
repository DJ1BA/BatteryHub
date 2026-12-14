//! ATK N9 Pro (VID 373B: dongle 11CB, cable 11CA) and first-generation N9 Ultra (dongle 1204, cable
//! 1203) headsets. They are not read over HID but over the USB virtual COM port the dongle also
//! exposes (9600 baud, 8N1, no flow control), with 64-byte frames:
//!
//!   request  02 CC SS 00 ...            reply  LL CC SS D0 D1 ...   (data = bytes 3..63)
//!   00 04    link status: D1 == 1 when the headset is connected to the dongle
//!   00 03    battery:     D1 bits 0..6 = level %, bit 7 = charging
//!
//! Facts as documented by myfinder-device-battery (github.com/wushuai0802/myfinder-device-battery,
//! engine/upstream-protocols.md, read off ATK's own configuration software "ATK HUB", model
//! "n9-pro") and as used by the original C++ BatteryHub (GPL-3.0, src/drivers/atk_serial.cpp);
//! implemented here from those facts, no code taken. Battery polling sends only these two reads. The headset also
//! pushes unsolicited frames, which are skipped. For the N9 Ultra receiver, if ATK HUB holds
//! the port, its visible Windows notification icon is an alternate source for the percentage.
use windows::Win32::Devices::Communication::{
    COMMTIMEOUTS, DCB, GetCommState, NOPARITY, ONESTOPBIT, PURGE_RXCLEAR, PURGE_TXCLEAR, PurgeComm, SetCommState, SetCommTimeouts,
};
use windows::Win32::Devices::Properties::DEVPKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE, OPEN_EXISTING, ReadFile, WriteFile};
use windows::core::HSTRING;

use super::sdi::DevSet;
use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::util::{Deadline, hex4};

const VID: u16 = 0x373B;
const FRAME: usize = 64;
pub const N9_ULTRA_RECEIVER: (u16, u16) = (VID, 0x1204);

/// One headset family: its 2.4 GHz receiver and its USB cable are the same physical device, so
/// they are reported as one (under the receiver's key, which keeps the existing history). They
/// are matched by these exact ids, never by name.
struct Family {
    receiver: u16,
    cable: u16,
    name: &'static str,
}

const FAMILIES: [Family; 2] =
    [Family { receiver: 0x11CB, cable: 0x11CA, name: "ATK N9 Pro" }, Family { receiver: 0x1204, cable: 0x1203, name: "ATK N9 Ultra" }];

pub const CMD_BATTERY: (u8, u8) = (0x00, 0x03);
pub const CMD_STATUS: (u8, u8) = (0x00, 0x04);
/// 7.1 surround, effects and microphone monitoring. Category/command numbers and the get-reply
/// layouts are confirmed by ibroxiim/atk-n9-mac (README + tools/diagnose.py, tested on 373B:1204);
/// the effect and mic set payloads follow the same get layout, while the 7.1 SetAll is ATK HUB's
/// four-byte form (on/off flag + three zero bytes) for the first-generation receiver.
pub const CMD_SURROUND_GET: (u8, u8) = (0x05, 0x00);
pub const CMD_SURROUND_SET: (u8, u8) = (0x05, 0x20);
pub const CMD_EFFECT_GET: (u8, u8) = (0x04, 0x00);
pub const CMD_EFFECT_SET: (u8, u8) = (0x04, 0x20);
pub const CMD_EFFECT_RESET: (u8, u8) = (0x04, 0x21);
pub const CMD_MIC_GET: (u8, u8) = (0x02, 0x00);
pub const CMD_MIC_SET: (u8, u8) = (0x02, 0x20);

pub fn request(cmd: (u8, u8)) -> [u8; FRAME] {
    request_data(cmd, &[])
}

fn request_data((cmd, sub): (u8, u8), data: &[u8]) -> [u8; FRAME] {
    let mut r = [0u8; FRAME];
    r[..3].copy_from_slice(&[(data.len() + 2) as u8, cmd, sub]);
    r[3..3 + data.len()].copy_from_slice(data);
    r
}

/// The data bytes of the reply to `cmd` found in `buf` (whole 64-byte frames; others skipped).
pub fn find_reply(buf: &[u8], cmd: (u8, u8)) -> Option<&[u8]> {
    find_frame(buf, cmd).map(|f| &f[3..])
}

fn find_frame(buf: &[u8], (cmd, sub): (u8, u8)) -> Option<&[u8; FRAME]> {
    buf.as_chunks::<FRAME>().0.iter().find(|f| f[1] == cmd && f[2] == sub)
}

/// (level %, charging) from battery data.
pub fn battery(data: &[u8]) -> Option<(i32, bool)> {
    let b = *data.get(1)?;
    let level = (b & 0x7F) as i32;
    (level <= 100).then_some((level, b & 0x80 != 0))
}

/// "USB Serial Device (COM7)" -> "COM7".
pub fn port_from_name(name: &str) -> Option<String> {
    let start = name.rfind("(COM")? + 1;
    let end = start + name[start..].find(')')?;
    let port = &name[start..end];
    port[3..].chars().all(|c| c.is_ascii_digit()).then(|| port.to_string())
}

/// COM ports of the given product, from the USB device nodes' friendly names.
fn ports(pid: u16) -> Vec<String> {
    com_ports(VID, pid)
}

/// COM ports of any USB product (`vid`, `pid`), from the device nodes' friendly names.
pub(crate) fn com_ports(vid: u16, pid: u16) -> Vec<String> {
    let Some(set) = DevSet::present(Some("USB")) else { return Vec::new() };
    let id = format!("VID_{}&PID_{}", hex4(vid), hex4(pid));
    set.nodes()
        .iter()
        .filter(|n| n.instance_id.to_ascii_uppercase().contains(&id))
        .filter_map(|n| n.string(&DEVPKEY_Device_FriendlyName).and_then(|f| port_from_name(&f)))
        .collect()
}

pub(crate) struct Serial(HANDLE);

impl Serial {
    /// Opens `port` exclusively at 9600 8N1, DTR and RTS on, no flow control, input purged.
    pub(crate) fn open(port: &str) -> Option<Self> {
        let path = HSTRING::from(format!("\\\\.\\{port}"));
        // Exclusive open: fails while ATK's app (or anything else) uses the port.
        let h = unsafe { CreateFileW(&path, GENERIC_READ.0 | GENERIC_WRITE.0, FILE_SHARE_MODE(0), None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) }
            .ok()
            .filter(|h| !h.is_invalid())?;
        let s = Serial(h);
        let mut dcb = DCB { DCBlength: size_of::<DCB>() as u32, ..Default::default() };
        unsafe { GetCommState(h, &mut dcb) }.ok()?;
        dcb.BaudRate = 9600;
        dcb.ByteSize = 8;
        dcb.Parity = NOPARITY;
        dcb.StopBits = ONESTOPBIT;
        // fBinary, DTR and RTS on, no flow control or XON/XOFF.
        dcb._bitfield = 0x0001 | (1 << 4) | (1 << 12);
        let to = COMMTIMEOUTS { ReadIntervalTimeout: 50, ReadTotalTimeoutConstant: 300, WriteTotalTimeoutConstant: 300, ..Default::default() };
        unsafe {
            SetCommState(h, &dcb).ok()?;
            SetCommTimeouts(h, &to).ok()?;
            let _ = PurgeComm(h, PURGE_RXCLEAR | PURGE_TXCLEAR);
        }
        Some(s)
    }

    pub(crate) fn write_all(&self, data: &[u8]) -> bool {
        let mut n = 0u32;
        unsafe { WriteFile(self.0, Some(data), Some(&mut n), None) }.is_ok() && n as usize == data.len()
    }

    /// Whatever arrived (waits up to the read timeouts set in `open`).
    pub(crate) fn read_some(&self) -> Option<Vec<u8>> {
        let mut chunk = [0u8; 128];
        let mut got = 0u32;
        unsafe { ReadFile(self.0, Some(&mut chunk), Some(&mut got), None) }.ok()?;
        Some(chunk[..got as usize].to_vec())
    }

    fn exchange(&self, cmd: (u8, u8), data: &[u8]) -> Option<[u8; FRAME]> {
        if !self.write_all(&request_data(cmd, data)) {
            return None;
        }
        let mut buf = Vec::new();
        let end = Deadline::in_ms(800);
        while !end.passed() {
            buf.extend(self.read_some()?);
            if let Some(frame) = find_frame(&buf, cmd) {
                return Some(*frame);
            }
        }
        None
    }

    fn command(&self, cmd: (u8, u8)) -> Option<Vec<u8>> {
        self.exchange(cmd, &[]).map(|frame| frame[3..].to_vec())
    }

    fn eq(&self, sub: u8, data: &[u8]) -> Option<Vec<u8>> {
        let frame = self.exchange((0x03, sub), data)?;
        frame.get(3..1 + usize::from(frame[0])).map(<[u8]>::to_vec)
    }
}

impl Drop for Serial {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// The N9 controller in ATK HUB applies custom curves to slot 5 with EQ SetALL (03 20).
/// The two curves live in BatteryHub and share that one hardware slot, like the vendor app's presets.
const CUSTOM_EQ_SLOT: u8 = 5;

pub type N9Bands = [i8; 10];
pub const N9_FPS_BANDS: N9Bands = [-5, -4, -3, -2, -1, 0, 1, 2, 1, 0];
pub const N9_MAIN_BANDS: N9Bands = [2, 2, 1, 0, -1, 0, 1, 1, 0, 0];

fn custom_payload(bands: N9Bands) -> [u8; 11] {
    let mut payload = [CUSTOM_EQ_SLOT; 11];
    payload[1..].copy_from_slice(&bands.map(|gain| gain as u8));
    payload
}

fn n9_serial() -> Result<Serial, &'static str> {
    let ports = ports(N9_ULTRA_RECEIVER.1);
    let [port] = ports.as_slice() else {
        return Err("Connect one ATK N9 Ultra 2.4 GHz receiver.");
    };
    let serial = (0..4)
        .find_map(|attempt| {
            if attempt != 0 {
                std::thread::sleep(std::time::Duration::from_millis(125));
            }
            Serial::open(port)
        })
        .ok_or("The headset port is busy. Quit ATK HUB from its tray menu, then try again.")?;
    if serial.command(CMD_STATUS).as_deref().and_then(|data| data.get(1)).copied() != Some(1) {
        return Err("Turn on the headset and link it to the receiver first.");
    }
    Ok(serial)
}

fn active_slot(serial: &Serial) -> Result<u8, &'static str> {
    serial.eq(0x01, &[]).and_then(|data| data.first().copied()).filter(|slot| *slot <= CUSTOM_EQ_SLOT).ok_or("The headset did not return an active EQ slot.")
}

fn custom_bands(serial: &Serial) -> Result<N9Bands, &'static str> {
    let saved = serial.eq(0x02, &[CUSTOM_EQ_SLOT]).ok_or("Could not read the existing EQ curve.")?;
    let bytes: [u8; 10] = saved.get(..10).and_then(|data| data.try_into().ok()).ok_or("Invalid EQ curve.")?;
    let bands = bytes.map(|gain| gain as i8);
    bands.iter().all(|gain| (-12..=12).contains(gain)).then_some(bands).ok_or("Invalid EQ curve.")
}

/// Read the actual hardware curve. A built-in preset is represented by None.
pub fn read_n9_eq() -> Result<Option<N9Bands>, &'static str> {
    let serial = n9_serial()?;
    if active_slot(&serial)? == CUSTOM_EQ_SLOT {
        return custom_bands(&serial).map(Some);
    }
    Ok(None)
}

/// The active EQ slot and, only for the custom slot, its curve. A built-in preset reports its
/// slot number with `bands = None` (the headset does not expose those curves), so the UI can show
/// "built-in preset, slot N" instead of inventing gains.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct N9EqState {
    pub slot: u8,
    pub bands: Option<N9Bands>,
}

pub fn read_n9_eq_state() -> Result<N9EqState, &'static str> {
    let serial = n9_serial()?;
    let slot = active_slot(&serial)?;
    let bands = if slot == CUSTOM_EQ_SLOT { Some(custom_bands(&serial)?) } else { None };
    Ok(N9EqState { slot, bands })
}

/// Apply to one confirmed N9 Ultra receiver and verify the active slot and gains.
pub fn apply_n9_eq(bands: N9Bands) -> Result<(), &'static str> {
    if !bands.iter().all(|gain| (-12..=12).contains(gain)) {
        return Err("EQ gains must be between -12 and +12 dB.");
    }
    let serial = n9_serial()?;
    let previous_slot = active_slot(&serial)?;
    let saved = custom_bands(&serial)?;
    if previous_slot == CUSTOM_EQ_SLOT && saved == bands {
        return Ok(());
    }
    let payload = custom_payload(bands);
    if serial.eq(0x20, &payload).is_some()
        && serial.eq(0x01, &[]).is_some_and(|data| data.first() == Some(&CUSTOM_EQ_SLOT))
        && serial.eq(0x02, &[CUSTOM_EQ_SLOT]).is_some_and(|data| data.get(..10) == Some(&payload[1..]))
    {
        return Ok(());
    }

    let _ = serial.eq(0x20, &custom_payload(saved));
    if previous_slot != CUSTOM_EQ_SLOT {
        let _ = serial.eq(0x21, &[previous_slot]);
    }
    Err("Could not verify the new EQ. Check the active preset before continuing.")
}

// ---- headset profile: 7.1, effect, microphone monitoring ---------------------------------------

/// The readable part of the headset profile (everything the confirmed get commands return).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct N9Profile {
    pub surround: bool,
    pub effect_enabled: bool,
    pub effect_id: u8,
    pub mic_mute: bool,
    pub mic_volume: u8,
    pub monitor_on: bool,
    pub monitor_volume: u8,
}

/// Effect ids as named by atk-n9-mac's EFFECTS table.
pub fn effect_name(id: u8) -> &'static str {
    match id {
        0 => "FPS",
        1 => "Racing",
        2 => "Music rhythm",
        3 => "Action-adventure",
        4 => "Default",
        _ => "Unknown",
    }
}

/// 7.1 get reply: payload[0] == 1 means on.
pub fn parse_surround(payload: &[u8]) -> Option<bool> {
    payload.first().map(|&b| b == 1)
}

/// Effect get reply: payload[0] enabled, payload[1] id.
pub fn parse_effect(payload: &[u8]) -> Option<(bool, u8)> {
    (payload.len() >= 2).then(|| (payload[0] == 1, payload[1]))
}

/// Microphone get-all reply: mute, volume, monitor on, monitor volume.
pub fn parse_mic(payload: &[u8]) -> Option<(bool, u8, bool, u8)> {
    (payload.len() >= 4).then(|| (payload[0] != 0, payload[1], payload[2] != 0, payload[3]))
}

/// The microphone get-all request as diagnose.py sends it: data [1], header length 4.
fn mic_get_request() -> [u8; FRAME] {
    let mut r = request_data(CMD_MIC_GET, &[1]);
    r[0] = 4;
    r
}

/// Reads the whole profile over one confirmed receiver. Read-only: only get commands are sent.
pub fn read_n9_profile() -> Result<N9Profile, &'static str> {
    let serial = n9_serial()?;
    let surround = serial.exchange(CMD_SURROUND_GET, &[]).and_then(|f| parse_surround(&f[3..])).ok_or("The headset did not return its 7.1 state.")?;
    let (effect_enabled, effect_id) =
        serial.exchange(CMD_EFFECT_GET, &[]).and_then(|f| parse_effect(&f[3..])).ok_or("The headset did not return its effect state.")?;
    let frame = {
        if !serial.write_all(&mic_get_request()) {
            return Err("Could not ask the headset for its microphone state.");
        }
        let mut buf = Vec::new();
        let end = Deadline::in_ms(800);
        let mut found = None;
        while !end.passed() {
            match serial.read_some() {
                Some(b) => buf.extend(b),
                None => break,
            }
            if let Some(f) = find_frame(&buf, CMD_MIC_GET) {
                found = Some(*f);
                break;
            }
        }
        found.ok_or("The headset did not return its microphone state.")?
    };
    let (mic_mute, mic_volume, monitor_on, monitor_volume) = parse_mic(&frame[3..]).ok_or("Invalid microphone state.")?;
    Ok(N9Profile { surround, effect_enabled, effect_id, mic_mute, mic_volume, monitor_on, monitor_volume })
}

/// 7.1 SetAll as ATK HUB sends it to the first-generation receiver: four data bytes, the on/off
/// flag followed by three zero bytes (a single flag byte is not the vendor's SetAll payload).
fn surround_set_request(on: bool) -> [u8; FRAME] {
    request_data(CMD_SURROUND_SET, &[u8::from(on), 0, 0, 0])
}

/// 7.1 on/off. Sends ATK HUB's four-byte SetAll, then reads the state back over the same port:
/// success only when the headset confirms the requested state.
pub fn set_n9_surround(on: bool) -> Result<(), &'static str> {
    let serial = n9_serial()?;
    if !serial.write_all(&surround_set_request(on)) {
        return Err("Could not set 7.1 surround.");
    }
    // Read back the actual state, the same write/read loop as read_n9_profile's mic block.
    if !serial.write_all(&request(CMD_SURROUND_GET)) {
        return Err("The headset did not confirm the 7.1 state.");
    }
    let mut buf = Vec::new();
    let end = Deadline::in_ms(800);
    let mut found = None;
    while !end.passed() {
        match serial.read_some() {
            Some(b) => buf.extend(b),
            None => break,
        }
        if let Some(f) = find_frame(&buf, CMD_SURROUND_GET) {
            found = Some(*f);
            break;
        }
    }
    let frame = found.ok_or("The headset did not confirm the 7.1 state.")?;
    if parse_surround(&frame[3..]) != Some(on) {
        return Err("The headset did not confirm the 7.1 state.");
    }
    Ok(())
}

/// Effect on/off + id (0..=4). Reset is a separate confirmed command.
pub fn set_n9_effect(enabled: bool, id: u8) -> Result<(), &'static str> {
    if id > 4 {
        return Err("Unknown effect id.");
    }
    let serial = n9_serial()?;
    serial.exchange(CMD_EFFECT_SET, &[u8::from(enabled), id]).map(|_| ()).ok_or("Could not set the effect.")
}

pub fn reset_n9_effect() -> Result<(), &'static str> {
    let serial = n9_serial()?;
    serial.exchange(CMD_EFFECT_RESET, &[]).map(|_| ()).ok_or("Could not reset the effect.")
}

/// Microphone set-all in the confirmed get-all field order: mute, volume, monitor on, monitor
/// volume. Volumes are 0..=100.
pub fn set_n9_mic(mute: bool, volume: u8, monitor_on: bool, monitor_volume: u8) -> Result<(), &'static str> {
    if volume > 100 || monitor_volume > 100 {
        return Err("Microphone volumes must be between 0 and 100.");
    }
    let serial = n9_serial()?;
    let payload = [u8::from(mute), volume, u8::from(monitor_on), monitor_volume];
    serial.exchange(CMD_MIC_SET, &payload).map(|_| ()).ok_or("Could not set the microphone state.")
}

/// Mute/unmute, keeping the current volume and monitoring (reads the profile first).
pub fn set_n9_mic_mute(mute: bool) -> Result<(), &'static str> {
    let current = read_n9_profile()?;
    set_n9_mic(mute, current.mic_volume, current.monitor_on, current.monitor_volume)
}

/// Microphone volume (0..=100), keeping the current mute and monitoring (reads the profile first).
pub fn set_n9_mic_volume(volume: u8) -> Result<(), &'static str> {
    if volume > 100 {
        return Err("Microphone volumes must be between 0 and 100.");
    }
    let current = read_n9_profile()?;
    set_n9_mic(current.mic_mute, volume, current.monitor_on, current.monitor_volume)
}

/// Microphone monitoring (sidetone) on/off + volume, keeping the current mute/volume.
pub fn set_n9_monitor(on: bool, volume: u8) -> Result<(), &'static str> {
    let current = read_n9_profile()?;
    set_n9_mic(current.mic_mute, current.mic_volume, on, volume)
}

/// ATK HUB publishes one tooltip line per device. The middle field is a localized status.
fn tooltip_percent(tooltip: &str, model: &str) -> Option<i32> {
    let mut lines = tooltip.lines();
    if lines.next()?.trim() != "ATK HUB" {
        return None;
    }
    lines.find_map(|line| {
        let mut fields = line.split('·').map(str::trim);
        if !fields.next()?.eq_ignore_ascii_case(model) {
            return None;
        }
        let percent = fields.last()?.strip_suffix('%')?.trim().parse().ok()?;
        (0..=100).contains(&percent).then_some(percent)
    })
}

// ---- one headset, two interfaces ---------------------------------------------------------------
//
// The cable can claim 100 % as soon as it is plugged in, while the real level is lower (observed
// on the owner's N9 Ultra; the open protocol sources do not document the cable's battery
// semantics, so this is handled by behaviour, not by a protocol claim). The rules are the ones
// already confirmed for the AJAZZ AJ139 in this codebase:
//  * the receiver is authoritative whenever it reports a level; the cable only adds charging;
//  * a silent receiver with the cable in keeps the last real receiver level (with its time), or
//    shows charging without a percent when there was no measurement yet - never the cable's 100 %;
//  * with only the cable, keep the last reading (or show charging without a percentage) if it
//    does not answer. Hold implausible jumps so plugging in does not invent a full battery.
// ATK HUB's own UI rounds levels above 89 to 100 (documented vendor policy, myfinder-device-
// battery), so a 100 read from its tray tooltip is approximate and goes through the same rule.

/// A level that changes by more than this within one poll is a source switch or a conditional
/// value, not a battery that filled up in a minute.
const MAX_JUMP: i32 = 12;
/// A big change is accepted once it has held this long (a real charge over a longer gap).
const JUMP_SETTLE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Receiver,
    Cable,
    /// ATK HUB's notification-icon tooltip, read while ATK HUB holds the port.
    Tray,
}

impl Source {
    fn via(self) -> &'static str {
        match self {
            Self::Receiver | Self::Tray => "2.4 GHz receiver",
            Self::Cable => "USB cable",
        }
    }
}

#[derive(Clone, Copy)]
struct Stable {
    level: i32,
    charging: bool,
    source: Source,
    /// Time of the real measurement: a held value keeps it, so the shown age stays honest.
    at: std::time::Instant,
}

#[derive(Clone, Copy)]
struct LastReading {
    level: Option<Stable>,
    usb_connected: bool,
}

impl LastReading {
    fn observe_usb(&mut self, wired: Option<bool>) -> Option<bool> {
        let connected = wired?;
        let was_connected = std::mem::replace(&mut self.usb_connected, connected);
        (connected || was_connected).then_some(connected)
    }
}

static LAST: std::sync::Mutex<[LastReading; 2]> = std::sync::Mutex::new([LastReading { level: None, usb_connected: false }; 2]);

fn charging_without_level(last: Option<Stable>, source: Source, now: std::time::Instant) -> Stable {
    last.filter(|prev| prev.level >= 0).map_or(Stable { level: -1, charging: true, source, at: now }, |prev| Stable { charging: true, ..prev })
}

/// Receiver / cable choice (pure; the AJ139 rules above).
fn choose_reading(
    receiver_present: bool,
    cable_present: bool,
    receiver: Option<(i32, bool)>,
    cable: Option<(i32, bool)>,
    last: Option<Stable>,
) -> Option<Stable> {
    let now = std::time::Instant::now();
    if receiver_present {
        if let Some((level, power)) = receiver.filter(|(level, _)| *level > 0) {
            return Some(Stable { level, charging: power || cable_present, source: Source::Receiver, at: now });
        }
        if cable_present {
            return Some(charging_without_level(last.filter(|s| s.source == Source::Receiver), Source::Receiver, now));
        }
        return None;
    }
    let Some((level, power)) = cable else {
        return cable_present.then(|| charging_without_level(last, Source::Cable, now));
    };
    let charging = power || cable_present;
    if let Some(prev) = last
        && (level - prev.level).abs() > MAX_JUMP
        && now.duration_since(prev.at) < JUMP_SETTLE
    {
        return Some(Stable { charging: prev.charging || charging, at: prev.at, ..prev });
    }
    Some(Stable { level, charging, source: Source::Cable, at: now })
}

/// A percent from ATK HUB's tray tooltip. Below 100 it is a real reading; 100 is approximate
/// (the vendor UI rounds everything above 89 to 100), so it is held against the last reliable
/// measurement like a cable jump, and with no measurement yet it shows charging without a percent.
fn tray_choice(percent: i32, last: Option<Stable>) -> Stable {
    let now = std::time::Instant::now();
    if percent < 100 {
        return Stable { level: percent, charging: false, source: Source::Tray, at: now };
    }
    if let Some(prev) = last {
        if (100 - prev.level).abs() > MAX_JUMP && now.duration_since(prev.at) < JUMP_SETTLE {
            return Stable { charging: true, at: prev.at, ..prev };
        }
        return Stable { level: 100, charging: true, source: Source::Tray, at: now };
    }
    Stable { level: -1, charging: true, source: Source::Tray, at: now }
}

/// What one interface's serial port answered.
enum PortRead {
    /// No COM port of this product is present.
    NoPort,
    /// The port exists but cannot be opened (ATK HUB holds it).
    Busy,
    /// Opened, but no valid answer.
    NoAnswer,
    /// Link status 0: the headset is off or not linked to the receiver.
    Off,
    Level(i32, bool),
}

fn read_port(ports: &[String]) -> PortRead {
    if ports.is_empty() {
        return PortRead::NoPort;
    }
    let mut busy = false;
    for port in ports {
        let Some(s) = Serial::open(port) else {
            busy = true;
            continue;
        };
        let Some(status) = s.command(CMD_STATUS) else { continue };
        if status.get(1) != Some(&1) {
            return PortRead::Off;
        }
        return match s.command(CMD_BATTERY).as_deref().and_then(battery) {
            Some((level, charging)) => PortRead::Level(level, charging),
            None => PortRead::NoAnswer,
        };
    }
    if busy { PortRead::Busy } else { PortRead::NoAnswer }
}

pub(crate) fn supports_hardware(id: (u16, u16)) -> bool {
    id.0 == VID && FAMILIES.iter().any(|f| f.receiver == id.1 || f.cable == id.1)
}

fn serial_products() -> (std::collections::BTreeMap<u16, Vec<String>>, bool) {
    let mut products = std::collections::BTreeMap::<u16, Vec<String>>::new();
    let Some(set) = DevSet::present(Some("USB")) else { return (products, false) };
    let (nodes, complete) = set.nodes_with_status();
    for node in nodes {
        if let Some(id) = crate::report::parse_ids(&node.instance_id).filter(|&id| supports_hardware(id)) {
            let ports = products.entry(id.1).or_default();
            if let Some(port) = node.string(&DEVPKEY_Device_FriendlyName).and_then(|name| port_from_name(&name)) {
                if !ports.contains(&port) {
                    ports.push(port);
                }
            }
        }
    }
    (products, complete)
}

pub fn poll(ctx: &mut PollContext) {
    poll_families(ctx, None);
}

pub(crate) fn poll_quick(ctx: &mut PollContext, ids: &[(u16, u16)]) {
    if ids.iter().copied().any(supports_hardware) {
        poll_families(ctx, Some(ids));
    }
}

fn poll_families(ctx: &mut PollContext, only: Option<&[(u16, u16)]>) {
    let hid = ctx.products(VID);
    // Charging can leave only the USB serial interface visible. Enumerate once and reuse the
    // COM names for both transports instead of requiring a matching HID collection first.
    let (usb, complete) = serial_products();
    for (fi, f) in FAMILIES.iter().enumerate() {
        if only.is_some_and(|ids| !ids.contains(&(VID, f.receiver)) && !ids.contains(&(VID, f.cable))) {
            continue;
        }
        let visible_usb = |pid| usb.contains_key(&pid) && !crate::device::is_ignored(VID, pid);
        let present = |pid| !ctx.is_claimed(VID, pid) && (hid.contains(&(VID, pid)) || visible_usb(pid));
        let receiver_present = present(f.receiver);
        // The live USB device tree still identifies the headset when its COM port is silent.
        // Use that enumeration, not the cached HID list, for a confirmed cable removal.
        let wired = if !ctx.is_claimed(VID, f.cable) && visible_usb(f.cable) { Some(true) } else { complete.then_some(false) };
        let cable_present = wired.unwrap_or_else(|| present(f.cable));
        if receiver_present || cable_present {
            ctx.claim(VID, f.receiver);
            ctx.claim(VID, f.cable);
        }
        let recv = if receiver_present { read_port(usb.get(&f.receiver).map(Vec::as_slice).unwrap_or_default()) } else { PortRead::NoPort };
        let cab = if cable_present { read_port(usb.get(&f.cable).map(Vec::as_slice).unwrap_or_default()) } else { PortRead::NoPort };
        let receiver = match recv {
            PortRead::Level(l, c) => Some((l, c)),
            _ => None,
        };
        let cable = match cab {
            PortRead::Level(l, c) => Some((l, c)),
            _ => None,
        };
        let mut cached = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let last = cached[fi].level;
        let usb_charge_power = cached[fi].observe_usb(wired);
        if !receiver_present && !cable_present && usb_charge_power.is_none() {
            continue;
        }
        let mut picked = choose_reading(receiver_present, cable_present, receiver, cable, last);
        // While ATK HUB holds the Ultra receiver's port, its visible tray icon is an alternate
        // source for the percentage (nothing is sent to ATK HUB, its port is not forced open).
        if picked.is_none()
            && receiver_present
            && f.receiver == N9_ULTRA_RECEIVER.1
            && matches!(recv, PortRead::Busy)
            && let Some(tooltip) = crate::tray_probe::notification_tooltip("ATK HUB")
            && let Some(percent) = tooltip_percent(&tooltip, f.name)
        {
            picked = Some(tray_choice(percent, last));
        }
        if receiver_present || cable_present {
            cached[fi].level = picked;
        }
        drop(cached);
        let base = DeviceStatus {
            key: format!("atk-serial:{}", hex4(f.receiver)),
            name: f.name.into(),
            kind: DeviceKind::Headset,
            // ATK HUB can hold the port while the user changes settings or leaves it in the tray.
            // Keep the last real N9 Ultra reading dimmed during that gap.
            grace_sec: if f.receiver == 0x1204 { 1800 } else { 60 },
            ..Default::default()
        };
        if let Some(st) = picked {
            let hw = if receiver_present { (VID, f.receiver) } else { (VID, f.cable) };
            let held = st.level >= 0 && last.is_some_and(|prev| prev.at == st.at);
            ctx.add(
                DeviceStatus {
                    via: if receiver_present { st.source.via() } else { Source::Cable.via() }.into(),
                    source: if st.source == Source::Tray { "ATK HUB".into() } else { String::new() },
                    hw: Some(hw),
                    percent: st.level,
                    charging: st.charging,
                    usb_charge_power,
                    charge_reported: match st.source {
                        Source::Receiver => receiver.is_some(),
                        Source::Cable => cable.is_some(),
                        Source::Tray => false,
                    } && !held,
                    level_text: if st.level < 0 && st.charging { crate::i18n::tr("charging") } else { String::new() },
                    measured_at: (st.level >= 0).then(|| crate::history::now_secs().saturating_sub(st.at.elapsed().as_secs())),
                    measurement_held: held,
                    ..base
                },
                VID,
                f.receiver,
            );
        } else if usb_charge_power == Some(false) || receiver_present && matches!(recv, PortRead::Off) && !cable_present {
            // Report the confirmed unplug even if the receiver is asleep or absent.
            ctx.add(DeviceStatus { connected: false, usb_charge_power, hw: receiver_present.then_some((VID, f.receiver)), ..base }, VID, f.receiver);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(cmd: u8, sub: u8, d1: u8) -> Vec<u8> {
        let mut f = vec![0u8; FRAME];
        f[..5].copy_from_slice(&[0x03, cmd, sub, 0x00, d1]);
        f
    }

    #[test]
    fn request_frames() {
        let r = request(CMD_BATTERY);
        assert_eq!(&r[..3], &[0x02, 0x00, 0x03]);
        assert!(r[3..].iter().all(|&b| b == 0));
        assert_eq!(&request(CMD_STATUS)[..3], &[0x02, 0x00, 0x04]);
    }

    #[test]
    fn replies() {
        let mut buf = frame(0x01, 0x07, 0x55); // an unsolicited frame first
        buf.extend(frame(0x00, 0x03, 0x80 | 64));
        let d = find_reply(&buf, CMD_BATTERY).unwrap();
        assert_eq!(battery(d), Some((64, true)));
        assert_eq!(battery(find_reply(&frame(0x00, 0x03, 90), CMD_BATTERY).unwrap()), Some((90, false)));
        assert_eq!(find_reply(&frame(0x00, 0x04, 1), CMD_BATTERY), None);
        assert_eq!(find_reply(&frame(0x00, 0x03, 50)[..40], CMD_BATTERY), None); // incomplete frame
        assert_eq!(battery(&[0x00, 0x7F]), None); // 127 %
    }

    #[test]
    fn n9_eq_presets_use_signed_gains_and_only_the_custom_slot() {
        let siege = request_data((0x03, 0x20), &custom_payload(N9_FPS_BANDS));
        assert_eq!(&siege[..14], &[13, 3, 32, 5, 251, 252, 253, 254, 255, 0, 1, 2, 1, 0]);
        assert!(siege[14..].iter().all(|byte| *byte == 0));
        assert_eq!(custom_payload(N9_MAIN_BANDS), [5, 2, 2, 1, 0, 255, 0, 1, 1, 0, 0]);
    }

    #[test]
    fn headset_tooltip_reads_only_the_matching_model() {
        let model = "ATK N9 Ultra";
        assert_eq!(tooltip_percent(" ATK HUB\nATK N9 Ultra · 在线 · 60%", model), Some(60));
        assert_eq!(tooltip_percent("ATK HUB\nATK N9 Pro · Online · 90%\nATK N9 Ultra · Online · 100%", model), Some(100));
        assert_eq!(tooltip_percent("ATK HUB\nATK N9 Ultra · Offline", model), None);
        assert_eq!(tooltip_percent("ATK HUB\nATK N9 Ultra · Online · 101%", model), None);
        assert_eq!(tooltip_percent("ATK HUB\nATK N9 Ultra V2 · Online · 60%", model), None);
        assert_eq!(tooltip_percent("Other app\nATK N9 Ultra · Online · 60%", model), None);
    }

    fn snapshot(s: Option<Stable>) -> Option<(i32, bool, Source)> {
        s.map(|s| (s.level, s.charging, s.source))
    }

    fn stable(level: i32, charging: bool, source: Source) -> Stable {
        Stable { level, charging, source, at: std::time::Instant::now() }
    }

    #[test]
    fn usb_charging_keeps_the_headset_when_the_cable_does_not_report_battery() {
        assert!(supports_hardware((VID, 0x1203)));
        assert!(!supports_hardware((VID, 0x1205)));
        let previous = stable(59, false, Source::Receiver);
        let held = choose_reading(false, true, None, None, Some(previous)).unwrap();
        assert_eq!((held.level, held.charging), (59, true));
        assert_eq!(held.at, previous.at);
        assert_eq!(snapshot(choose_reading(false, true, None, None, None)), Some((-1, true, Source::Cable)));
        assert!(choose_reading(false, false, None, None, Some(previous)).is_none());
    }

    #[test]
    fn usb_power_uses_the_device_tree_even_when_the_battery_port_is_silent() {
        let mut last = LastReading { level: None, usb_connected: false };
        assert_eq!(last.observe_usb(Some(false)), None);
        assert_eq!(last.observe_usb(Some(true)), Some(true));
        assert_eq!(last.observe_usb(None), None);
        assert_eq!(last.observe_usb(Some(false)), Some(false));
        assert_eq!(last.observe_usb(Some(false)), None);
        assert_eq!(last.observe_usb(Some(true)), Some(true));
    }

    #[test]
    fn plugging_the_cable_does_not_invent_100_percent() {
        // Receiver still reports the real 60 % while the cable claims 100 %: receiver wins,
        // charging is added, the measurement time is now (a fresh real reading).
        let got = choose_reading(true, true, Some((60, false)), Some((100, true)), Some(stable(60, false, Source::Receiver))).unwrap();
        assert_eq!((got.level, got.charging, got.source), (60, true, Source::Receiver));
        // Receiver silent, cable in: keep the last real receiver level and its time.
        let prev = stable(60, false, Source::Receiver);
        let got = choose_reading(true, true, None, Some((100, true)), Some(prev)).unwrap();
        assert_eq!((got.level, got.charging), (60, true));
        assert_eq!(got.at, prev.at, "a held value keeps the time of the real measurement");
        // No measurement ever: charging without a percent, not 100 %.
        assert_eq!(snapshot(choose_reading(true, true, None, Some((100, true)), None)), Some((-1, true, Source::Receiver)));
    }

    #[test]
    fn cable_only_holds_an_implausible_jump_but_accepts_a_real_charge() {
        let prev = stable(60, false, Source::Receiver);
        // Just plugged in: 60 -> 100 is held (with the old measurement time).
        let got = choose_reading(false, true, None, Some((100, true)), Some(prev)).unwrap();
        assert_eq!((got.level, got.charging), (60, true));
        assert_eq!(got.at, prev.at);
        // The same 100 % held for longer than the settle time is a real charge: accepted.
        let old = Stable { at: std::time::Instant::now() - JUMP_SETTLE - std::time::Duration::from_secs(1), ..prev };
        assert_eq!(snapshot(choose_reading(false, true, None, Some((100, true)), Some(old))), Some((100, true, Source::Cable)));
        // A small step (95 -> 100) is a real charge and goes through at once: real 100 % is not suppressed.
        let prev95 = stable(95, true, Source::Cable);
        assert_eq!(snapshot(choose_reading(false, true, None, Some((100, true)), Some(prev95))), Some((100, true, Source::Cable)));
        // The receiver's own 100 % is always accepted.
        assert_eq!(snapshot(choose_reading(true, false, Some((100, true)), None, None)), Some((100, true, Source::Receiver)));
    }

    #[test]
    fn unplugging_the_cable_returns_to_the_receivers_fresh_reading() {
        let prev = stable(60, true, Source::Cable);
        assert_eq!(snapshot(choose_reading(true, false, Some((55, false)), None, Some(prev))), Some((55, false, Source::Receiver)));
        // Receiver off, no cable: nothing is shown (the receiver is remembered for quick reads).
        assert_eq!(snapshot(choose_reading(true, false, None, None, Some(prev))), None);
    }

    #[test]
    fn tray_100_is_approximate_and_held_against_the_last_measurement() {
        // Below 100 the tray value is real.
        let t = tray_choice(60, None);
        assert_eq!((t.level, t.source), (60, Source::Tray));
        // 100 right after a real 60 %: held, charging, old measurement time.
        let prev = stable(60, false, Source::Receiver);
        let t = tray_choice(100, Some(prev));
        assert_eq!((t.level, t.charging), (60, true));
        assert_eq!(t.at, prev.at);
        // 100 after a real 95 %: plausible, accepted (a real full charge is not suppressed).
        assert_eq!(tray_choice(100, Some(stable(95, true, Source::Receiver))).level, 100);
        // No measurement yet: charging without a percent.
        let t = tray_choice(100, None);
        assert_eq!((t.level, t.charging), (-1, true));
    }

    #[test]
    fn profile_replies_parse_as_diagnose_py() {
        // 7.1: payload[0] == 1 on.
        assert_eq!(parse_surround(&[1]), Some(true));
        assert_eq!(parse_surround(&[0]), Some(false));
        assert_eq!(parse_surround(&[]), None);
        // Effect: enabled + id (0=FPS .. 4=Default).
        assert_eq!(parse_effect(&[1, 0]), Some((true, 0)));
        assert_eq!(parse_effect(&[0, 4]), Some((false, 4)));
        assert_eq!(parse_effect(&[1]), None);
        assert_eq!(effect_name(0), "FPS");
        assert_eq!(effect_name(4), "Default");
        assert_eq!(effect_name(9), "Unknown");
        // Microphone get-all: mute, volume, monitor on, monitor volume.
        assert_eq!(parse_mic(&[0, 100, 1, 80]), Some((false, 100, true, 80)));
        assert_eq!(parse_mic(&[1, 50, 0, 0]), Some((true, 50, false, 0)));
        assert_eq!(parse_mic(&[0, 100, 1]), None);
    }

    #[test]
    fn profile_request_frames() {
        // Mic get-all as diagnose.py: 04 02 00 01, zero padded.
        let r = mic_get_request();
        assert_eq!(&r[..4], &[0x04, 0x02, 0x00, 0x01]);
        assert!(r[4..].iter().all(|&b| b == 0));
        // Surround SetAll as ATK HUB sends it: 06 05 20 01 00 00 00 (four data bytes).
        let s = request_data(CMD_SURROUND_SET, &[1, 0, 0, 0]);
        assert_eq!(&s[..7], &[0x06, 0x05, 0x20, 0x01, 0x00, 0x00, 0x00]);
        assert!(s[7..].iter().all(|&b| b == 0));
        assert_eq!(&surround_set_request(true)[..7], &[0x06, 0x05, 0x20, 0x01, 0x00, 0x00, 0x00]);
        assert_eq!(&surround_set_request(false)[..7], &[0x06, 0x05, 0x20, 0x00, 0x00, 0x00, 0x00]);
        // Effect set: 04 04 20 01 02 (enabled, id).
        let e = request_data(CMD_EFFECT_SET, &[1, 2]);
        assert_eq!(&e[..5], &[0x04, 0x04, 0x20, 0x01, 0x02]);
        // Mic set-all keeps the four-field order.
        let m = request_data(CMD_MIC_SET, &[0, 100, 1, 80]);
        assert_eq!(&m[..7], &[0x06, 0x02, 0x20, 0x00, 0x64, 0x01, 0x50]);
    }

    #[test]
    fn mic_volume_validation_needs_no_hardware() {
        // Out-of-range volumes are refused before the port is opened (0..=100 only).
        assert!(set_n9_mic(false, 101, false, 0).is_err());
        assert!(set_n9_mic(false, 0, false, 101).is_err());
        assert!(set_n9_mic_volume(101).is_err());
    }

    #[test]
    fn port_names() {
        assert_eq!(port_from_name("USB Serial Device (COM7)").as_deref(), Some("COM7"));
        assert_eq!(port_from_name("Silicon Labs CP210x (COM12)").as_deref(), Some("COM12"));
        assert_eq!(port_from_name("USB Serial Device"), None);
        assert_eq!(port_from_name("Thing (COMX)"), None);
    }
}
