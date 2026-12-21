//! Temporary AC sleep timers, driven by fresh device power reports.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::System::Power::*;
use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{GUID, HSTRING};

use crate::{device::DeviceStatus, install, util};

const SETTINGS: &str = install::TASKBAR.settings_key;
const RULE: &str = "ChargeSleepRule";
const LEGACY_ANCHORS: &str = "ChargeSleepAnchors";
const PHYSICAL_SELECTION: &str = "ps:rule:";
const RUNTIME: &str = r"Software\BatteryHub\ChargeSleepRuntime";
const JOURNAL: &str = "OriginalTimers";
const SLEEP_GROUP: GUID = GUID::from_u128(0x238c9fa8_0aad_41ed_83f4_97be242c8f20);
const SLEEP: GUID = GUID::from_u128(0x29f6c1db_86da_48c5_9fdb_f2b67b1f44da);
const HIBERNATE: GUID = GUID::from_u128(0x9d7815a6_7ee4_497e_8888_515a05f02364);
pub const TIMER_MINUTES: [u32; 14] = [1, 2, 3, 5, 10, 15, 20, 25, 30, 45, 60, 90, 120, 180];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub enabled: bool,
    pub devices: BTreeSet<String>,
    pub sleep: u32,
    /// Minutes, zero for "Never", or None to leave the existing Windows timer in place.
    pub hibernate: Option<u32>,
}

impl Default for Rule {
    fn default() -> Self {
        Self { enabled: false, devices: BTreeSet::new(), sleep: 5, hibernate: None }
    }
}

impl Rule {
    pub fn load() -> Self {
        Self::load_settings().0
    }

    fn load_settings() -> (Self, bool) {
        let Some(value) = read_rule_value(RULE) else { return (Self::default(), false) };
        let mut rule = Self::decode(&value);
        let legacy = !value.starts_with("v3|");
        if legacy && !rule.devices.is_empty() {
            let anchors = match read_rule_value(LEGACY_ANCHORS) {
                Some(value) => crate::ps_id::decode(&value).unwrap_or_default(),
                None => crate::ps_id::load(),
            };
            rule.bind_legacy_selections(&anchors);
        }
        (rule, legacy)
    }

    fn decode(value: &str) -> Self {
        let multi = value.strip_prefix("v3|").or_else(|| value.strip_prefix("v2|"));
        let mut fields = multi.unwrap_or(value).splitn(4, '|');
        let enabled = fields.next() == Some("1");
        let sleep = fields.next().and_then(|v| v.parse().ok()).filter(|v| TIMER_MINUTES.contains(v)).unwrap_or(5);
        let hibernate = fields.next().and_then(|v| v.parse().ok()).filter(|v| *v == 0 || TIMER_MINUTES.contains(v));
        let keys = fields.next().unwrap_or_default();
        let devices = if multi.is_some() {
            let Some(devices) = decode_devices(keys) else { return Self::default() };
            devices
        } else {
            (!keys.is_empty()).then(|| keys.to_owned()).into_iter().collect()
        };
        // The master switch is kept independently of the selection: an enabled rule with no devices
        // waits for a choice instead of applying timers, and stays enabled across a restart.
        Self { enabled, devices, sleep, hibernate }
    }

    pub fn save(&self) -> bool {
        util::reg_set_string(SETTINGS, RULE, &self.encode())
    }

    fn encode(&self) -> String {
        let hibernate = self.hibernate.map_or_else(String::new, |v| v.to_string());
        let mut value = format!("v3|{}|{}|{hibernate}|", u8::from(self.enabled), self.sleep);
        for key in &self.devices {
            let _ = write!(value, "{}:{key}", key.len());
        }
        value
    }

    fn bind_legacy_selections(&mut self, anchors: &[(String, String)]) {
        for (key, identity) in anchors {
            if let Some(selection) = physical_selection(identity)
                && self.devices.remove(key)
            {
                self.devices.insert(selection);
            }
        }
    }
}

fn read_rule_value(name: &str) -> Option<String> {
    let (1, data) = install::open(install::HKCU, SETTINGS, false)?.raw_value(name)? else { return None };
    let wide: Vec<_> = data.as_chunks::<2>().0.iter().map(|bytes| u16::from_le_bytes(*bytes)).collect();
    Some(util::from_wide(&wide))
}

fn physical_selection(identity: &str) -> Option<String> {
    crate::ps_id::parse_id(identity)?;
    Some(format!("{PHYSICAL_SELECTION}{identity}"))
}

/// A confirmed controller is selected by its identity, independent of its current row key.
pub(crate) fn selection_key(device: &DeviceStatus) -> String {
    device.verified_id.as_deref().and_then(physical_selection).unwrap_or_else(|| device.key.clone())
}

pub(crate) fn selected_controller_model(key: &str) -> Option<&'static str> {
    let (pid, _) = crate::ps_id::parse_id(key.strip_prefix(PHYSICAL_SELECTION)?)?;
    Some(if pid == 0x0DF2 { "DualSense Edge" } else { "DualSense" })
}

// Device keys may include punctuation and Unicode from Bluetooth names.
fn decode_devices(mut value: &str) -> Option<BTreeSet<String>> {
    let mut keys = BTreeSet::new();
    while !value.is_empty() {
        let (length, rest) = value.split_once(':')?;
        let length = length.parse::<usize>().ok()?;
        let (key, tail) = rest.split_at_checked(length)?;
        if key.is_empty() {
            return None;
        }
        keys.insert(key.to_owned());
        value = tail;
    }
    Some(keys)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charge {
    Unknown,
    Cached,
    OnBattery,
    Charging,
    ChargingWithoutLevel,
    Full,
}

impl Charge {
    pub fn from_reading(reading: &DeviceStatus) -> Self {
        if reading.connected && !reading.asleep {
            if reading.charge_reported && !reading.measurement_held && !reading.charge_cached {
                return if reading.is_full() {
                    Self::Full
                } else if reading.charging && reading.percent < 0 {
                    Self::ChargingWithoutLevel
                } else if reading.charging {
                    Self::Charging
                } else {
                    Self::OnBattery
                };
            }
            if reading.usb_charge_power == Some(true) && reading.percent < 100 {
                return Self::ChargingWithoutLevel;
            }
            if reading.charge_reported && !reading.measurement_held && reading.charge_cached {
                return Self::Cached;
            }
        }
        // A confirmed removal ends the known USB charging session, even with no receiver reply.
        if reading.usb_charge_power == Some(false) { Self::OnBattery } else { Self::Unknown }
    }
}

/// A resume read must have started after the wake event. A quick read does not
/// count as a missed report because it polls just a subset of the device list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poll {
    Quick,
    Full,
    AfterResume,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Waiting,
    Active,
    WaitForNewCharge,
    PowerError,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    scheme: GUID,
    sleep: u32,
    hibernate: Option<u32>,
    device: String,
}

impl Snapshot {
    fn encode(&self) -> String {
        let hibernate = self.hibernate.map_or_else(|| "-".into(), |v| v.to_string());
        format!("1|{:032x}|{}|{hibernate}|{}", self.scheme.to_u128(), self.sleep, self.device)
    }

    fn decode(value: &str) -> Option<Self> {
        let mut fields = value.splitn(5, '|');
        if fields.next()? != "1" {
            return None;
        }
        let scheme = GUID::from_u128(u128::from_str_radix(fields.next()?, 16).ok()?);
        let sleep = fields.next()?.parse().ok()?;
        let hibernate = match fields.next()? {
            "-" => None,
            v => Some(v.parse().ok()?),
        };
        let device = fields.next()?.to_owned();
        (!device.is_empty()).then_some(Self { scheme, sleep, hibernate, device })
    }
}

type Result<T> = std::result::Result<T, String>;

trait Power {
    fn active_scheme(&self) -> Result<GUID>;
    fn hibernate_enabled(&self) -> bool;
    fn read(&self, scheme: GUID, timer: GUID) -> Result<u32>;
    fn write(&mut self, scheme: GUID, timer: GUID, seconds: u32) -> Result<()>;
    fn reload_if_active(&mut self, scheme: GUID) -> Result<bool>;
    fn load_journal(&self) -> Result<Option<Snapshot>>;
    fn journal(&mut self, value: &Snapshot) -> Result<()>;
    fn clear_journal(&mut self) -> Result<()>;
}

#[derive(Default)]
struct Session {
    rule: Rule,
    original: Option<Snapshot>,
    restore_pending: bool,
    journal_unreadable: bool,
    error: bool,
    active: HashMap<String, u8>,
    blocked_devices: HashSet<String>,
}

impl Session {
    fn initialize(&mut self, power: &mut impl Power, rule: Rule) {
        self.rule = rule;
        let original = match power.load_journal() {
            Ok(original) => original,
            Err(error) => {
                self.journal_unreadable = true;
                self.note_error(&error);
                return;
            }
        };
        if let Some(original) = original {
            // After a crash, restore the plan before trusting a fresh charge. The journal
            // identifies the first device; additional selected devices may have joined it.
            self.blocked_devices.extend(self.rule.devices.iter().cloned());
            self.blocked_devices.insert(original.device.clone());
            self.original = Some(original);
            self.restore(power);
        }
    }

    fn configure(&mut self, power: &mut impl Power, rule: Rule) -> bool {
        let refresh = rule.enabled && (!self.rule.enabled || !rule.devices.is_subset(&self.rule.devices));
        let timers_changed = self.rule.sleep != rule.sleep || self.rule.hibernate != rule.hibernate;
        self.active.retain(|key, _| {
            if rule.enabled && rule.devices.contains(key) {
                true
            } else {
                self.blocked_devices.insert(key.clone());
                false
            }
        });
        self.rule = rule;
        if self.active.is_empty() {
            self.restore(power);
        } else if timers_changed
            && !self.restore_pending
            && let Some(original) = &self.original
        {
            self.apply(power, original.device.clone());
        }
        refresh
    }

    fn state(&self) -> State {
        if self.error || self.restore_pending {
            State::PowerError
        } else if self.original.is_some() {
            State::Active
        } else if !self.rule.devices.is_empty() && self.rule.devices.iter().all(|key| self.blocked_devices.contains(key)) {
            State::WaitForNewCharge
        } else {
            State::Waiting
        }
    }

    fn observe(&mut self, power: &mut impl Power, reading: impl Fn(&str) -> Charge, poll: Poll) {
        if self.journal_unreadable || (self.restore_pending && (poll == Poll::Quick || !self.restore(power))) {
            return;
        }
        self.blocked_devices.retain(|key| reading(key) != Charge::OnBattery);
        if !self.rule.enabled {
            return;
        }
        // An enabled rule with no selected device applies no timers and restores any active session.
        if self.rule.devices.is_empty() {
            self.active.clear();
            if self.original.is_some() {
                self.restore(power);
            }
            return;
        }
        // Account for every device in this reading before deciding whether to restore.
        // Another device can start charging in the same poll that one is unplugged.
        for key in &self.rule.devices {
            if self.blocked_devices.contains(key) {
                continue;
            }
            match reading(key) {
                Charge::OnBattery => {
                    self.active.remove(key);
                }
                charge if charge == Charge::Charging || (charge == Charge::ChargingWithoutLevel && poll != Poll::AfterResume) => {
                    if let Some(missed) = self.active.get_mut(key) {
                        *missed = 0;
                    } else {
                        self.active.insert(key.clone(), 0);
                    }
                }
                Charge::Full => {
                    if poll != Poll::AfterResume
                        && let Some(missed) = self.active.get_mut(key)
                    {
                        *missed = 0;
                    } else {
                        self.active.remove(key);
                        self.blocked_devices.insert(key.clone());
                    }
                }
                _ if poll == Poll::AfterResume => {
                    if self.active.remove(key).is_some() {
                        self.blocked_devices.insert(key.clone());
                    }
                }
                Charge::Unknown if poll == Poll::Full => {
                    if let Some(missed) = self.active.get_mut(key) {
                        *missed += 1;
                        if *missed >= 2 {
                            self.active.remove(key);
                            self.blocked_devices.insert(key.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(original) = &self.original {
            if power.active_scheme().is_ok_and(|scheme| scheme != original.scheme) {
                self.block_active();
            }
            if self.active.is_empty() {
                self.restore(power);
            }
        } else if let Some(device) = self.rule.devices.iter().find(|key| self.active.contains_key(*key)).cloned() {
            self.apply(power, device);
        }
    }

    fn block_active(&mut self) {
        self.blocked_devices.extend(self.active.drain().map(|(key, _)| key));
    }

    fn apply(&mut self, power: &mut impl Power, device: String) {
        let result: Result<()> = (|| {
            let scheme = power.active_scheme()?;
            let mut snapshot = match &self.original {
                Some(original) if original.scheme == scheme => original.clone(),
                Some(_) => return Err("The active power plan changed while applying the charging rule".into()),
                None => Snapshot { scheme, sleep: power.read(scheme, SLEEP)?, hibernate: None, device },
            };
            let hibernate_override = self.rule.hibernate.filter(|_| power.hibernate_enabled()).map(|minutes| minutes * 60);
            if hibernate_override.is_some() && snapshot.hibernate.is_none() {
                snapshot.hibernate = Some(power.read(scheme, HIBERNATE)?);
            }
            let hibernate = if self.rule.hibernate.is_none() { snapshot.hibernate } else { hibernate_override };
            if self.original.as_ref() != Some(&snapshot) {
                power.journal(&snapshot)?;
                self.original = Some(snapshot);
            }
            power.write(scheme, SLEEP, self.rule.sleep * 60)?;
            if let Some(seconds) = hibernate {
                power.write(scheme, HIBERNATE, seconds)?;
            }
            if power.reload_if_active(scheme)? { Ok(()) } else { Err("The active power plan changed while applying the charging rule".into()) }
        })();
        match result {
            Ok(()) => self.error = false,
            Err(error) => {
                self.block_active();
                self.restore(power);
                self.note_error(&error);
            }
        }
    }

    fn restore(&mut self, power: &mut impl Power) -> bool {
        let Some(original) = self.original.as_ref() else { return !self.journal_unreadable };
        self.restore_pending = true;
        // Even if one write fails, try the other and reload any timer already restored.
        let sleep = power.write(original.scheme, SLEEP, original.sleep);
        let hibernate = original.hibernate.map_or(Ok(()), |v| power.write(original.scheme, HIBERNATE, v));
        let reload = power.reload_if_active(original.scheme);
        let result = sleep.and(hibernate).and(reload).and_then(|_| power.clear_journal());
        match result {
            Ok(()) => {
                self.original = None;
                self.restore_pending = false;
                self.error = false;
                self.active.clear();
                true
            }
            Err(error) => {
                self.note_error(&error);
                false
            }
        }
    }

    fn note_error(&mut self, error: &str) {
        self.error = true;
        util::debug_log(|| format!("Charge sleep: {error}"));
    }
}

/// Whether one reading row belongs to the selected device. One mechanism for the taskbar's charge
/// readings and the rule widget (check mark, deselection, offline rows): the selection's confirmed
/// identity (its anchor, saved when chosen) decides first, then the manual join / exact row key,
/// then the verified physical identity across DSX and direct HID, USB / Bluetooth and restarts.
/// `ids` stores evidence for legacy keys. A confirmed selection
/// never accepts an unverified or different controller, even on the same row key or through a
/// formal manual alias; two confirmed identities that conflict never match. A selection with no
/// proven address keeps the original key-only semantics in its own source.
pub fn matches_device(merged: &HashMap<String, String>, readings: &[DeviceStatus], ids: &[(String, String)], key: &str, selected: &str) -> bool {
    use crate::ps_id::{Claim, claim_of, claims_match, key_mac, same_device};
    if let Some(identity) = selected.strip_prefix(PHYSICAL_SELECTION) {
        return readings.iter().any(|reading| reading.key == key && reading.verified_id.as_deref() == Some(identity));
    }
    let ck = crate::settings::resolve_merged(merged, key);
    let cs = crate::settings::resolve_merged(merged, selected);
    if let Some(mac) = key_mac(selected).or_else(|| key_mac(&cs)) {
        // A confirmed selection accepts only a reading verified as the same controller; an
        // unverified or different reading never takes the check mark or starts the timers.
        return claim_of(readings, ids, key).is_some_and(|b| claims_match(readings, &Claim::Mac(mac), &b));
    }
    // No proven address: the original key / manual-alias semantics in its own source, plus the
    // verified cross-source identity (which itself never matches conflicting controllers).
    ck == cs || same_device(readings, ids, key, selected)
}

/// The strongest charge state among the readings that belong to the selected device.
pub fn selected_charge(readings: &[DeviceStatus], selected: &str, matches: impl Fn(&str, &str) -> bool) -> Charge {
    let identity = selected.strip_prefix(PHYSICAL_SELECTION);
    readings
        .iter()
        .filter(|r| match identity {
            Some(id) => r.verified_id.as_deref() == Some(id),
            None => matches(&r.key, selected),
        })
        .map(Charge::from_reading)
        .max_by_key(|c| match c {
            Charge::Unknown => 0,
            Charge::Cached => 1,
            Charge::OnBattery => 2,
            Charge::ChargingWithoutLevel => 3,
            Charge::Charging => 4,
            Charge::Full => 5,
        })
        .unwrap_or(Charge::Unknown)
}

/// Runtime owner used by the taskbar. Secondary and diagnostic instances have no power access.
#[derive(Default)]
pub struct Controller {
    session: Session,
    available: bool,
}

impl Controller {
    pub fn initialize(&mut self, available: bool) {
        self.available = available;
        if available {
            let (rule, legacy) = Rule::load_settings();
            if legacy {
                rule.save();
            }
            self.session.initialize(&mut WindowsPower, rule);
        }
    }

    pub fn configure(&mut self, rule: Rule) -> bool {
        self.available && self.session.configure(&mut WindowsPower, rule)
    }

    pub fn observe(&mut self, readings: &[DeviceStatus], poll: Poll, matches_device: impl Fn(&str, &str) -> bool) {
        if !self.available || (!self.session.rule.enabled && self.session.original.is_none() && self.session.blocked_devices.is_empty()) {
            return;
        }
        let reading = |selected: &str| selected_charge(readings, selected, &matches_device);
        self.session.observe(&mut WindowsPower, reading, poll);
    }

    pub fn needs_resume_read(&self) -> bool {
        self.session.original.is_some() && !self.session.restore_pending
    }

    pub fn state(&self) -> State {
        self.session.state()
    }

    pub fn shutdown(&mut self) {
        if self.available {
            self.session.restore(&mut WindowsPower);
            self.available = false;
        }
    }
}

pub fn hibernation_enabled() -> bool {
    WindowsPower.hibernate_enabled()
}

struct WindowsPower;

fn checked(code: WIN32_ERROR, operation: &str) -> Result<()> {
    if code == ERROR_SUCCESS { Ok(()) } else { Err(format!("{operation} returned {}", code.0)) }
}

impl Power for WindowsPower {
    fn active_scheme(&self) -> Result<GUID> {
        let mut scheme = std::ptr::null_mut();
        unsafe {
            checked(PowerGetActiveScheme(None, &mut scheme), "PowerGetActiveScheme")?;
            let value = scheme.as_ref().copied().ok_or("Windows returned no active power plan")?;
            let _ = LocalFree(Some(HLOCAL(scheme.cast())));
            Ok(value)
        }
    }

    fn hibernate_enabled(&self) -> bool {
        let mut caps = SYSTEM_POWER_CAPABILITIES::default();
        const FULL_HIBERNATION_FILE: u8 = 2;
        (unsafe { GetPwrCapabilities(&mut caps) }) && caps.SystemS4 && caps.HiberFilePresent && caps.HiberFileType == FULL_HIBERNATION_FILE
    }

    fn read(&self, scheme: GUID, timer: GUID) -> Result<u32> {
        let mut seconds = 0;
        checked(unsafe { PowerReadACValueIndex(None, Some(&scheme), Some(&SLEEP_GROUP), Some(&timer), &mut seconds) }, "PowerReadACValueIndex")?;
        Ok(seconds)
    }

    fn write(&mut self, scheme: GUID, timer: GUID, seconds: u32) -> Result<()> {
        checked(unsafe { PowerWriteACValueIndex(None, &scheme, Some(&SLEEP_GROUP), Some(&timer), seconds) }, "PowerWriteACValueIndex")
    }

    fn reload_if_active(&mut self, scheme: GUID) -> Result<bool> {
        if self.active_scheme()? != scheme {
            return Ok(false);
        }
        checked(unsafe { PowerSetActiveScheme(None, Some(&scheme)) }, "PowerSetActiveScheme")?;
        Ok(true)
    }

    fn load_journal(&self) -> Result<Option<Snapshot>> {
        let mut buffer = [0u16; 1024];
        let mut size = size_of_val(&buffer) as u32;
        let status = unsafe {
            RegGetValueW(
                install::HKCU,
                &HSTRING::from(RUNTIME),
                &HSTRING::from(JOURNAL),
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Ok(None);
        }
        checked(status, "Read power recovery record")?;
        let value = util::from_wide(&buffer);
        if value.is_empty() {
            return Ok(None);
        }
        Snapshot::decode(&value).map(Some).ok_or_else(|| "The power recovery record is unreadable".into())
    }

    fn journal(&mut self, value: &Snapshot) -> Result<()> {
        let saved = install::create(install::HKCU, RUNTIME).is_some_and(|key| key.set_string(JOURNAL, &value.encode()) && key.flush());
        if saved { Ok(()) } else { Err("Could not save the original AC power timers".into()) }
    }

    fn clear_journal(&mut self) -> Result<()> {
        let cleared = install::create(install::HKCU, RUNTIME).is_some_and(|key| key.set_string(JOURNAL, "") && key.flush());
        if cleared { Ok(()) } else { Err("Could not clear the AC power recovery record".into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const FIRST: GUID = GUID::from_u128(1);
    const SECOND: GUID = GUID::from_u128(2);

    struct TestPower {
        active: GUID,
        hibernate_enabled: bool,
        values: BTreeMap<(u128, u128), u32>,
        original: Option<Snapshot>,
        saves: u32,
        reloads: u32,
        fail_journal: bool,
        fail_write: Option<(GUID, u32)>,
    }

    impl TestPower {
        fn new(sleep: u32, hibernate: u32) -> Self {
            Self {
                active: FIRST,
                hibernate_enabled: true,
                values: BTreeMap::from([
                    ((FIRST.to_u128(), SLEEP.to_u128()), sleep),
                    ((FIRST.to_u128(), HIBERNATE.to_u128()), hibernate),
                    ((SECOND.to_u128(), SLEEP.to_u128()), 3600),
                    ((SECOND.to_u128(), HIBERNATE.to_u128()), 5400),
                ]),
                original: None,
                saves: 0,
                reloads: 0,
                fail_journal: false,
                fail_write: None,
            }
        }

        fn first_plan(&self) -> (u32, u32) {
            (self.read(FIRST, SLEEP).unwrap(), self.read(FIRST, HIBERNATE).unwrap())
        }
    }

    impl Power for TestPower {
        fn active_scheme(&self) -> Result<GUID> {
            Ok(self.active)
        }
        fn hibernate_enabled(&self) -> bool {
            self.hibernate_enabled
        }
        fn read(&self, scheme: GUID, timer: GUID) -> Result<u32> {
            self.values.get(&(scheme.to_u128(), timer.to_u128())).copied().ok_or_else(|| "timer missing".into())
        }
        fn write(&mut self, scheme: GUID, timer: GUID, seconds: u32) -> Result<()> {
            assert!(self.original.is_some(), "a durable snapshot must precede every write");
            if self.fail_write == Some((timer, seconds)) {
                return Err("denied".into());
            }
            self.values.insert((scheme.to_u128(), timer.to_u128()), seconds);
            Ok(())
        }
        fn reload_if_active(&mut self, scheme: GUID) -> Result<bool> {
            self.reloads += u32::from(self.active == scheme);
            Ok(self.active == scheme)
        }
        fn load_journal(&self) -> Result<Option<Snapshot>> {
            Ok(self.original.clone())
        }
        fn journal(&mut self, original: &Snapshot) -> Result<()> {
            if self.fail_journal {
                return Err("disk fault".into());
            }
            self.original = Snapshot::decode(&original.encode());
            assert_eq!(self.original.as_ref(), Some(original));
            self.saves += 1;
            Ok(())
        }
        fn clear_journal(&mut self) -> Result<()> {
            self.original = None;
            Ok(())
        }
    }

    fn rule() -> Rule {
        Rule { devices: ["device|id".into()].into(), enabled: true, hibernate: Some(20), ..Rule::default() }
    }

    fn two_devices() -> Rule {
        Rule { devices: ["mouse".into(), "headset".into()].into(), ..rule() }
    }

    #[test]
    fn existing_selection_migrates_and_multiple_unicode_keys_round_trip() {
        assert_eq!(Rule::decode("1|5|20|device|id"), rule());
        let configured = Rule { devices: ["usb:mouse".into(), "ble:Клавиатура|лапки::".into()].into(), ..rule() };
        assert_eq!(Rule::decode(&configured.encode()), configured);
        assert_eq!(Rule::decode("v2|1|5|20|1:я"), Rule::default());
        // The master switch is kept even with an empty selection (it waits for a choice); a malformed
        // device list still falls back to the disabled default above.
        let empty = Rule::decode("1|5||");
        assert!(empty.enabled && empty.devices.is_empty());
    }

    #[test]
    fn two_of_three_devices_share_one_snapshot_until_the_last_one_unplugs() {
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: two_devices(), ..Session::default() };
        let mut observe = |mouse, headset| {
            session.observe(
                &mut power,
                |key| match key {
                    "mouse" => mouse,
                    "headset" => headset,
                    _ => Charge::Charging,
                },
                Poll::Full,
            );
            (power.first_plan(), power.saves)
        };
        assert_eq!(observe(Charge::OnBattery, Charge::OnBattery), ((2700, 0), 0));
        assert_eq!(observe(Charge::Charging, Charge::OnBattery), ((300, 1200), 1));
        assert_eq!(observe(Charge::Charging, Charge::Charging), ((300, 1200), 1));
        assert_eq!(observe(Charge::OnBattery, Charge::Charging), ((300, 1200), 1));
        assert_eq!(observe(Charge::OnBattery, Charge::OnBattery), ((2700, 0), 1));
    }

    #[test]
    fn deselection_and_same_poll_handoff_do_not_restore_another_devices_timers() {
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: two_devices(), ..Session::default() };
        session.observe(&mut power, |key| if key == "mouse" { Charge::Charging } else { Charge::OnBattery }, Poll::Full);
        session.observe(&mut power, |key| if key == "headset" { Charge::Charging } else { Charge::OnBattery }, Poll::Full);
        session.configure(&mut power, Rule { devices: ["headset".into()].into(), ..two_devices() });
        assert_eq!(power.first_plan(), (300, 1200));
        assert_eq!(power.saves, 1);
        session.configure(&mut power, Rule { devices: BTreeSet::new(), enabled: false, ..two_devices() });
        assert_eq!(power.first_plan(), (2700, 0));
    }

    #[test]
    fn resume_keeps_the_plan_for_a_freshly_charging_device_and_blocks_the_full_one() {
        let mut power = TestPower::new(0, 1800);
        let mut session = Session { rule: two_devices(), ..Session::default() };
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        session.observe(&mut power, |key| if key == "mouse" { Charge::Full } else { Charge::Charging }, Poll::AfterResume);
        assert_eq!(power.first_plan(), (300, 1200));
        session.observe(&mut power, |key| if key == "mouse" { Charge::Charging } else { Charge::Unknown }, Poll::AfterResume);
        assert_eq!(power.first_plan(), (0, 1800));
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.saves, 1);
    }

    #[test]
    fn restart_recovers_the_shared_plan_before_accepting_new_charging_sessions() {
        let mut power = TestPower::new(2700, 0);
        let mut old = Session { rule: two_devices(), ..Session::default() };
        old.observe(&mut power, |key| if key == "mouse" { Charge::Charging } else { Charge::Unknown }, Poll::Full);
        old.observe(&mut power, |_| Charge::Charging, Poll::Full);
        drop(old);
        let mut restarted = Session::default();
        restarted.initialize(&mut power, two_devices());
        assert_eq!(power.first_plan(), (2700, 0));
        restarted.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.saves, 1);
        restarted.observe(&mut power, |key| if key == "headset" { Charge::OnBattery } else { Charge::Charging }, Poll::Quick);
        restarted.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.saves, 2);
    }

    #[test]
    fn disabled_by_default_and_only_real_status_can_trigger() {
        assert_eq!(Rule::decode(""), Rule::default());
        assert!(!Rule::default().enabled);
        assert_eq!(Rule::default().sleep, 5);
        let level = DeviceStatus { percent: 73, ..DeviceStatus::default() };
        assert_eq!(Charge::from_reading(&level), Charge::Unknown);
        assert_eq!(Charge::from_reading(&DeviceStatus { charging: true, ..level.clone() }), Charge::Unknown);
        assert_eq!(Charge::from_reading(&DeviceStatus { charge_reported: true, measurement_held: true, charging: true, ..level.clone() }), Charge::Unknown);
        assert_eq!(Charge::from_reading(&DeviceStatus { charge_reported: true, charging: true, percent: 100, ..level.clone() }), Charge::Full);
        assert_eq!(Charge::from_reading(&DeviceStatus { charge_reported: true, ..level }), Charge::OnBattery);
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: Rule { enabled: false, ..rule() }, ..Session::default() };
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.saves, 0);
    }

    #[test]
    fn a_held_mt760_or_sony_cache_never_starts_or_holds_quick_sleep() {
        // The flags the MT760 listener and the Sony RFCOMM session put on a held reading (idle, or
        // cached from before a wake): the level stays shown, but the power flag is not fresh.
        let mt760_held = DeviceStatus { key: "rapoo:1870".into(), percent: 80, charging: true, charge_reported: true, measurement_held: true, charge_cached: true, ..Default::default() };
        let sony_held = DeviceStatus { key: "bt:{C}".into(), percent: 70, charging: true, charge_reported: false, measurement_held: true, charge_cached: true, ..Default::default() };
        assert_eq!(Charge::from_reading(&mt760_held), Charge::Unknown);
        assert_eq!(Charge::from_reading(&sony_held), Charge::Unknown);

        // A held cache does not start the rule.
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: rule(), ..Session::default() };
        session.observe(&mut power, |_| Charge::from_reading(&mt760_held), Poll::Full);
        session.observe(&mut power, |_| Charge::from_reading(&sony_held), Poll::Full);
        assert_eq!(power.saves, 0);
        assert_eq!(power.first_plan(), (2700, 0));

        // A fresh charge starts it; after wake the held cache must not keep the short timers.
        let fresh = DeviceStatus { percent: 80, charging: true, charge_reported: true, ..Default::default() };
        session.observe(&mut power, |_| Charge::from_reading(&fresh), Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        session.observe(&mut power, |_| Charge::from_reading(&mt760_held), Poll::AfterResume);
        assert_eq!(power.first_plan(), (2700, 0)); // the original Windows timers are restored
        session.observe(&mut power, |_| Charge::from_reading(&sony_held), Poll::AfterResume);
        assert_eq!(power.first_plan(), (2700, 0));
    }

    #[test]
    fn an_enabled_rule_with_an_empty_selection_round_trips_and_applies_no_timers() {
        let rule = Rule { enabled: true, devices: Default::default(), sleep: 5, hibernate: Some(20) };
        // The master switch survives a restart independently of the (empty) selection.
        assert_eq!(Rule::decode(&rule.encode()), rule);
        assert!(!Rule::default().enabled); // first install: disabled
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule, ..Session::default() };
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.saves, 0);
        assert_eq!(power.first_plan(), (2700, 0));
    }

    /// The real row keys of one physical DualSense (MAC 58:10:31:BF:FC:ED): DSX by MAC, direct
    /// HID by the interface path hash. The verified identity is what the drivers attach.
    fn dualsense_rows() -> (DeviceStatus, DeviceStatus, DeviceStatus) {
        let id = crate::ps_id::id_of(0x0CE6, "58:10:31:BF:FC:ED").unwrap();
        let dsx = DeviceStatus {
            key: "ps:dsx:581031bffced".into(),
            percent: 30,
            connected: true,
            source: "DSX".into(),
            verified_id: Some(id.clone()),
            ..Default::default()
        };
        let usb_path = r"\\?\hid#vid_054c&pid_0ce6&mi_03#4&21d53377&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let bt_path = r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002054c_pid&0ce6#8&196f9ab8&3&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let hid = |path: &str| DeviceStatus {
            key: format!("ps:0ce6:{}", crate::util::fnv1a(path)),
            percent: 30,
            charging: true,
            charge_reported: true,
            connected: true,
            verified_id: Some(id.clone()),
            ..Default::default()
        };
        (dsx, hid(usb_path), hid(bt_path))
    }

    /// One observe step through the production matching and aggregation (what the taskbar does),
    /// with no manual join and no selection anchor (the polling cache `ids` is identity evidence).
    fn observe_readings(session: &mut Session, power: &mut TestPower, readings: &[DeviceStatus], ids: &[(String, String)], poll: Poll) {
        let merged = HashMap::new();
        observe_merged(session, power, readings, &merged, ids, &[], poll);
    }

    /// As `observe_readings`, with a manual join and the choice-time selection anchors in effect.
    fn observe_merged(session: &mut Session, power: &mut TestPower, readings: &[DeviceStatus], merged: &HashMap<String, String>, ids: &[(String, String)], anchors: &[(String, String)], poll: Poll) {
        session.rule.bind_legacy_selections(anchors);
        session.observe(power, |sel| selected_charge(readings, sel, |k, s| matches_device(merged, readings, ids, k, s)), poll);
    }

    /// As `observe_readings`, with the choice-time selection anchors (no manual join).
    fn observe_anchored(session: &mut Session, power: &mut TestPower, readings: &[DeviceStatus], anchors: &[(String, String)], poll: Poll) {
        let merged = HashMap::new();
        observe_merged(session, power, readings, &merged, &[], anchors, poll);
    }

    #[test]
    fn a_percent_only_dualsense_waits_but_a_fresh_hid_charge_applies() {
        let (dsx, hid, _) = dualsense_rows();
        assert_ne!(dsx.key, hid.key);
        let mut power = TestPower::new(2700, 0);
        let rule = Rule { devices: [dsx.key.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let mut session = Session { rule, ..Session::default() };
        // DSX gives a percent and a connection type, no charging flag: selected, but no timers.
        assert_eq!(Charge::from_reading(&dsx), Charge::Unknown);
        observe_readings(&mut session, &mut power, &[dsx.clone()], &[], Poll::Full);
        assert_eq!(power.saves, 0);
        assert_eq!(power.first_plan(), (2700, 0));
        // The physical DualSense over HID reports a trustworthy charging flag: the selection
        // follows the verified identity, not the row key.
        assert_eq!(Charge::from_reading(&hid), Charge::Charging);
        observe_readings(&mut session, &mut power, &[hid], &[], Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
    }

    #[test]
    fn dualsense_selection_survives_the_dsx_hid_source_switch() {
        // Real row keys: DSX identifies the controller by its MAC, direct HID by the interface
        // path hash. One physical DualSense keeps its selection when the reading moves between
        // the two sources (the old same-key test masked this).
        let (dsx, hid, _) = dualsense_rows();
        let mut power = TestPower::new(2700, 0);
        let rule = Rule { devices: [dsx.key.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let mut session = Session { rule, ..Session::default() };
        // DSX only: selected, percent-only, no timers.
        observe_readings(&mut session, &mut power, &[dsx.clone()], &[], Poll::Full);
        assert_eq!(power.saves, 0);
        assert_eq!(power.first_plan(), (2700, 0));
        // The physical controller becomes readable over HID: the fresh charging flag of the
        // same controller must apply the short timers under the existing selection.
        observe_readings(&mut session, &mut power, &[hid.clone()], &[], Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        assert_eq!(power.saves, 1);
        // Back to DSX: the same selection is still there, the session is not restarted and the
        // saved original timers are not rewritten.
        observe_readings(&mut session, &mut power, &[dsx.clone()], &[], Poll::Full);
        assert_eq!(power.saves, 1);
        assert_eq!(power.first_plan(), (300, 1200));
        // The other direction: a selection saved on the HID key survives a DSX-only poll and
        // applies again when the HID reading returns. The persisted identity of the HID key
        // (written while it was readable) is what names the controller on the DSX row.
        let ids = vec![(hid.key.clone(), hid.verified_id.clone().unwrap())];
        let mut power = TestPower::new(2700, 0);
        let rule = Rule { devices: [hid.key.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let mut session = Session { rule, ..Session::default() };
        observe_readings(&mut session, &mut power, &[hid.clone()], &ids, Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        let merged = HashMap::new();
        assert!(matches_device(&merged, &[dsx.clone()], &ids, &dsx.key, &hid.key));
        observe_readings(&mut session, &mut power, &[dsx.clone()], &ids, Poll::Full);
        assert_eq!(power.saves, 1); // Unknown (percent only) is one missed report, not an unplug
        observe_readings(&mut session, &mut power, &[hid.clone()], &ids, Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        assert_eq!(power.saves, 1);
        // Unplugged: the journal is restored exactly once.
        let off = DeviceStatus { charging: false, ..hid.clone() };
        observe_readings(&mut session, &mut power, &[off], &ids, Poll::Full);
        assert_eq!(power.first_plan(), (2700, 0));
        assert_eq!(power.saves, 1);
        assert!(power.original.is_none());
    }

    #[test]
    fn usb_bluetooth_switch_keeps_the_session_and_the_journal() {
        let (_, usb, bt) = dualsense_rows();
        assert_ne!(usb.key, bt.key);
        // The verified identities of both interface keys, as ps_id::remember persists them
        // while each link is read: a poll that sees only the other link still names the device.
        let id = usb.verified_id.clone().unwrap();
        let ids = vec![(usb.key.clone(), id.clone()), (bt.key.clone(), id)];
        let mut power = TestPower::new(2700, 0);
        let rule = Rule { devices: [usb.key.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let mut session = Session { rule, ..Session::default() };
        observe_readings(&mut session, &mut power, &[usb.clone()], &ids, Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        // The cable is replaced by the Bluetooth link of the same controller: the active
        // session continues, no second journal entry, no rewritten original timers.
        observe_readings(&mut session, &mut power, &[bt.clone()], &ids, Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        assert_eq!(power.saves, 1);
        observe_readings(&mut session, &mut power, &[usb.clone()], &ids, Poll::Full);
        assert_eq!(power.saves, 1);
        // Both links visible at once: still one session.
        observe_readings(&mut session, &mut power, &[usb.clone(), bt.clone()], &ids, Poll::Full);
        assert_eq!(power.saves, 1);
        let off = DeviceStatus { charging: false, ..bt };
        observe_readings(&mut session, &mut power, &[off], &ids, Poll::Full);
        assert_eq!(power.first_plan(), (2700, 0));
        assert_eq!(power.saves, 1);
    }

    #[test]
    fn cold_start_matches_a_saved_dsx_key_to_hid_and_a_saved_hid_key_to_dsx() {
        let (dsx, hid, _) = dualsense_rows();
        // Saved on the DSX key; after a restart only the physical HID is visible on the first
        // poll: the selection applies as soon as the fresh charging flag arrives.
        let saved = Rule { devices: [dsx.key.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let saved = Rule::decode(&saved.encode());
        let mut power = TestPower::new(2700, 0);
        let mut session = Session::default();
        session.initialize(&mut power, saved);
        observe_readings(&mut session, &mut power, &[hid.clone()], &[], Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        assert_eq!(power.saves, 1);
        // Saved on the HID key; after a restart only DSX is visible. The persisted verified
        // identity (written while HID was readable) keeps the selection on this controller;
        // percent-only DSX waits, and the returning HID charge applies without a new journal.
        let ids = vec![(hid.key.clone(), hid.verified_id.clone().unwrap())];
        let saved = Rule { devices: [hid.key.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let saved = Rule::decode(&saved.encode());
        let mut power = TestPower::new(2700, 0);
        let mut session = Session::default();
        session.initialize(&mut power, saved.clone());
        let merged = HashMap::new();
        assert!(matches_device(&merged, &[dsx.clone()], &ids, &dsx.key, &hid.key));
        observe_readings(&mut session, &mut power, &[dsx.clone()], &ids, Poll::Full);
        assert_eq!(power.saves, 0);
        assert_eq!(power.first_plan(), (2700, 0));
        observe_readings(&mut session, &mut power, &[hid.clone()], &ids, Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        assert_eq!(power.saves, 1);
        // Without the persisted identity an old HID key is not guessed onto the DSX row.
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: saved, ..Session::default() };
        observe_readings(&mut session, &mut power, &[dsx], &[], Poll::Full);
        assert!(!matches_device(&merged, &[], &[], "ps:dsx:581031bffced", &hid.key));
        assert_eq!(power.saves, 0);
    }

    #[test]
    fn two_identical_dualsenses_do_not_share_the_selection_or_the_charge() {
        let (dsx_a, hid_a, _) = dualsense_rows();
        let id_b = crate::ps_id::id_of(0x0CE6, "58:10:31:BF:FC:EE").unwrap();
        let hid_b = DeviceStatus {
            key: format!("ps:0ce6:{}", crate::util::fnv1a(r"\\?\hid#vid_054c&pid_0ce6&mi_03#bbb#{guid}")),
            percent: 60,
            charging: true,
            charge_reported: true,
            connected: true,
            verified_id: Some(id_b.clone()),
            ..Default::default()
        };
        let dsx_b = DeviceStatus {
            key: "ps:dsx:581031bffcee".into(),
            percent: 60,
            connected: true,
            source: "DSX".into(),
            verified_id: Some(id_b),
            ..Default::default()
        };
        assert_ne!(hid_a.key, hid_b.key);
        // Only A is selected; B reports charging in every source combination and enumeration
        // order: the timers never fire.
        for selected in [&hid_a.key, &dsx_a.key] {
            for readings in [vec![hid_b.clone()], vec![dsx_b.clone(), hid_b.clone()], vec![hid_b.clone(), dsx_b.clone()]] {
                let mut power = TestPower::new(2700, 0);
                let rule = Rule { devices: [selected.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
                let mut session = Session { rule, ..Session::default() };
                observe_readings(&mut session, &mut power, &readings, &[], Poll::Full);
                assert_eq!(power.saves, 0, "B's charge fired under A's selection ({} rows)", readings.len());
                assert_eq!(power.first_plan(), (2700, 0));
            }
        }
        // A charging applies; B charging alone afterwards does not keep it.
        let mut power = TestPower::new(2700, 0);
        let rule = Rule { devices: [hid_a.key.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let mut session = Session { rule, ..Session::default() };
        observe_readings(&mut session, &mut power, &[hid_a.clone(), hid_b.clone()], &[], Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        let a_off = DeviceStatus { charging: false, ..hid_a.clone() };
        observe_readings(&mut session, &mut power, &[a_off, hid_b], &[], Poll::Full);
        assert_eq!(power.first_plan(), (2700, 0));
        assert_eq!(power.saves, 1);
    }

    #[test]
    fn unverified_or_conflicting_addresses_never_transfer_the_selection() {
        let (dsx, hid, _) = dualsense_rows();
        let mut power = TestPower::new(2700, 0);
        let rule = Rule { devices: [dsx.key.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        // An index-only DSX selection, an empty / invalid / broadcast address, or a corrupted
        // report leaves no verified identity: a charging HID row of some other key never fires.
        for selected in ["ps:dsx:idx0", "ps:dsx:", "ps:dsx:XX", "ps:dsx:000000000000", "ps:dsx:ffffffffffff"] {
            let rule = Rule { devices: [selected.into()].into(), ..rule.clone() };
            let mut session = Session { rule, ..Session::default() };
            observe_readings(&mut session, &mut power, &[hid.clone()], &[], Poll::Full);
            assert_eq!(power.saves, 0, "{selected}");
        }
        // A HID row without a verified address (failed GET_FEATURE) does not inherit the DSX
        // selection; the percent display stays available.
        let unverified = DeviceStatus { verified_id: None, ..hid.clone() };
        let mut session = Session { rule: rule.clone(), ..Session::default() };
        observe_readings(&mut session, &mut power, &[unverified], &[], Poll::Full);
        assert_eq!(power.saves, 0);
        // Conflicting models claiming one address: no transfer in either direction.
        let edge = DeviceStatus {
            key: format!("ps:0df2:{}", crate::util::fnv1a(r"\\?\hid#vid_054c&pid_0df2&mi_03#ccc#{guid}")),
            verified_id: crate::ps_id::id_of(0x0DF2, "58:10:31:BF:FC:ED"),
            charging: true,
            charge_reported: true,
            connected: true,
            percent: 30,
            ..Default::default()
        };
        let mut session = Session { rule, ..Session::default() };
        observe_readings(&mut session, &mut power, &[hid, edge], &[], Poll::Full);
        assert_eq!(power.saves, 0);
        assert_eq!(power.first_plan(), (2700, 0));
    }

    #[test]
    fn deselecting_equivalent_keys_restores_the_journal_once_and_keeps_the_switch() {
        let (dsx, hid, _) = dualsense_rows();
        let mut power = TestPower::new(2700, 0);
        // Both equivalent keys are selected (saved at different times from different sources).
        let rule = Rule { devices: [dsx.key.clone(), hid.key.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let mut session = Session { rule: rule.clone(), ..Session::default() };
        observe_readings(&mut session, &mut power, &[hid.clone()], &[], Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        assert_eq!(power.saves, 1);
        // The widget removes every equivalent key of this controller; the rule stays enabled.
        let merged = HashMap::new();
        let mut deselected = rule.clone();
        deselected.devices.retain(|s| !matches_device(&merged, &[hid.clone()], &[], &hid.key, s));
        assert!(deselected.devices.is_empty());
        assert!(deselected.enabled);
        session.configure(&mut power, deselected);
        assert_eq!(power.first_plan(), (2700, 0));
        assert_eq!(power.saves, 1); // the journal is restored exactly once
        assert!(power.original.is_none());
        assert_eq!(session.state(), State::Waiting);
    }

    // Independent-review regressions (reference/selection.rs), reproduced on the base first.

    /// A charging HID row of `key` whose verified identity is the controller at `mac`.
    fn charging_row(key: &str, mac: &str) -> DeviceStatus {
        DeviceStatus {
            key: key.into(),
            verified_id: crate::ps_id::id_of(0x0CE6, mac),
            connected: true,
            charge_reported: true,
            charging: true,
            percent: 40,
            ..DeviceStatus::default()
        }
    }

    #[test]
    fn conflicting_verified_identity_on_reused_row_key_does_not_transfer_charge() {
        // The selection was bound to A on this HID key; a different controller B now answers on
        // the same key. The exact-key match must not hand A's selection (and timers) to B.
        let selection = selection_key(&charging_row("ps:0ce6:1001", "02:11:22:33:44:55"));
        let readings = [charging_row("ps:0ce6:1001", "02:11:22:33:44:56")];
        let merged = HashMap::new();
        let actual = selected_charge(&readings, &selection, |key, selected| matches_device(&merged, &readings, &[], key, selected));
        assert_eq!(actual, Charge::Unknown);
        let off = DeviceStatus { charging: false, ..charging_row("ps:0ce6:1001", "02:11:22:33:44:55") };
        let readings = [off, readings[0].clone()];
        let actual = selected_charge(&readings, &selection, |key, selected| matches_device(&merged, &readings, &[], key, selected));
        assert_eq!(actual, Charge::OnBattery);
    }

    #[test]
    fn manual_join_does_not_turn_off_cross_transport_matching() {
        // The selected legacy HID key became a manual alias of the DSX key; the same controller
        // A is now live on another HID path. The verified identity must still match.
        let selection = selection_key(&charging_row("ps:0ce6:1001", "02:11:22:33:44:55"));
        let joined = HashMap::from([("ps:0ce6:1001".to_owned(), "ps:dsx:021122334455".to_owned())]);
        let readings = [charging_row("ps:0ce6:1002", "02:11:22:33:44:55")];
        let actual = selected_charge(&readings, &selection, |key, selected| matches_device(&joined, &readings, &[], key, selected));
        assert_eq!(actual, Charge::Charging);
    }

    #[test]
    fn a_substituted_hid_key_does_not_inherit_the_selection_and_a_returns_via_another_source() {
        let (dsx_a, usb_a, bt_a) = dualsense_rows();
        let id_a = usb_a.verified_id.clone().unwrap();
        // A is chosen on its USB HID key: the anchor binds the selection to A's confirmed identity.
        let anchors = vec![(usb_a.key.clone(), id_a.clone())];
        let rule = Rule { devices: [usb_a.key.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        // B takes over the very same HID interface path (the same row key), verified as B.
        let id_b = crate::ps_id::id_of(0x0CE6, "58:10:31:BF:FC:EE").unwrap();
        let b_on_a_key = DeviceStatus { verified_id: Some(id_b), ..usb_a.clone() };
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: rule.clone(), ..Session::default() };
        observe_anchored(&mut session, &mut power, &[b_on_a_key.clone()], &anchors, Poll::Full);
        assert_eq!(power.saves, 0); // B's charge never fires under A's selection
        assert_eq!(power.first_plan(), (2700, 0));
        // An unverified reading on the same key does not take the selection either.
        let unverified = DeviceStatus { verified_id: None, ..usb_a.clone() };
        observe_anchored(&mut session, &mut power, &[unverified], &anchors, Poll::Full);
        assert_eq!(power.saves, 0);
        // After a restart the anchor persists: B on the reused key still does not inherit it.
        let mut power = TestPower::new(2700, 0);
        let mut restarted = Session::default();
        restarted.initialize(&mut power, Rule::decode(&rule.encode()));
        observe_anchored(&mut restarted, &mut power, &[b_on_a_key], &anchors, Poll::Full);
        assert_eq!(power.saves, 0);
        assert_eq!(power.first_plan(), (2700, 0));
        // A returns over Bluetooth (another transport, another key): the selection follows A.
        observe_anchored(&mut restarted, &mut power, &[bt_a], &anchors, Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        assert_eq!(power.saves, 1);
        // And over DSX: still the same selected controller, no second journal entry.
        observe_anchored(&mut restarted, &mut power, &[dsx_a], &anchors, Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        assert_eq!(power.saves, 1);
    }

    #[test]
    fn a_manual_join_changed_after_selection_keeps_one_controller_and_apart_from_a_conflicting_one() {
        let (dsx_a, usb_a, bt_a) = dualsense_rows();
        let id_a = usb_a.verified_id.clone().unwrap();
        let anchors = vec![(usb_a.key.clone(), id_a.clone())];
        // After selecting A on its HID key, the user joins that key into the DSX key.
        let merged = HashMap::from([(usb_a.key.clone(), dsx_a.key.clone())]);
        let rule = Rule { devices: [usb_a.key.clone()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        // A reported over USB and Bluetooth at once, in either order, through the alias: one session.
        for readings in [vec![usb_a.clone(), bt_a.clone()], vec![bt_a.clone(), usb_a.clone()]] {
            let mut power = TestPower::new(2700, 0);
            let mut session = Session { rule: rule.clone(), ..Session::default() };
            observe_merged(&mut session, &mut power, &readings, &merged, &[], &anchors, Poll::Full);
            assert_eq!(power.first_plan(), (300, 1200));
            assert_eq!(power.saves, 1);
        }
        // A live on the DSX (canonical) key alone still matches the aliased selection.
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: rule.clone(), ..Session::default() };
        observe_merged(&mut session, &mut power, &[dsx_a.clone()], &merged, &[], &anchors, Poll::Full);
        assert_eq!(power.saves, 0); // percent-only DSX waits
        observe_merged(&mut session, &mut power, &[usb_a.clone()], &merged, &[], &anchors, Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        // A conflicting confirmed identity on the aliased key, or beside A, never counts: the
        // formal alias / string match does not hand the timers to another controller.
        let id_b = crate::ps_id::id_of(0x0CE6, "58:10:31:BF:FC:EE").unwrap();
        let b_on_alias = DeviceStatus { verified_id: Some(id_b.clone()), ..usb_a.clone() };
        let usb_b = DeviceStatus {
            key: format!("ps:0ce6:{}", crate::util::fnv1a(r"\\?\hid#vid_054c&pid_0ce6&mi_03#bbb#{guid}")),
            verified_id: Some(id_b),
            charging: true,
            charge_reported: true,
            connected: true,
            percent: 60,
            ..Default::default()
        };
        for readings in [vec![b_on_alias.clone()], vec![usb_b.clone()], vec![usb_a.clone(), usb_b.clone()], vec![usb_b.clone(), usb_a.clone()]] {
            let mut power = TestPower::new(2700, 0);
            let mut session = Session { rule: rule.clone(), ..Session::default() };
            observe_merged(&mut session, &mut power, &readings, &merged, &[], &anchors, Poll::Full);
            // Only A's own charge may fire; B alone never does.
            let a_present = readings.iter().any(|r| r.key == usb_a.key && r.verified_id.as_deref() == Some(&id_a));
            assert_eq!(power.saves, u32::from(a_present), "B fired under A's selection ({} rows)", readings.len());
        }
    }

    #[test]
    fn deselecting_the_last_charging_device_restores_timers_and_keeps_the_rule_enabled() {
        let mut power = TestPower::new(2700, 0);
        let rule = Rule { devices: ["mouse".into()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let mut session = Session { rule: rule.clone(), ..Session::default() };
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        // Remove the last device: the rule stays enabled, the timers are restored at once.
        let empty = Rule { devices: Default::default(), ..rule };
        session.configure(&mut power, empty.clone());
        assert_eq!(power.first_plan(), (2700, 0));
        assert!(empty.enabled);
        assert_eq!(session.state(), State::Waiting);
    }

    #[test]
    fn two_selected_devices_keep_short_mode_while_one_still_charges() {
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: two_devices(), ..Session::default() };
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        // One stops, the other still confirmedly charges: the short mode continues.
        session.observe(&mut power, |key| if key == "mouse" { Charge::OnBattery } else { Charge::Charging }, Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        assert!(session.original.is_some());
        // Both stop: restore.
        session.observe(&mut power, |_| Charge::OnBattery, Poll::Full);
        assert_eq!(power.first_plan(), (2700, 0));
    }

    #[test]
    fn wake_with_a_stale_dualsense_report_restores_timers() {
        let mut power = TestPower::new(2700, 0);
        let rule = Rule { devices: ["dualsense".into()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let mut session = Session { rule, ..Session::default() };
        let fresh = DeviceStatus { key: "dualsense".into(), percent: 30, charging: true, charge_reported: true, connected: true, ..Default::default() };
        session.observe(&mut power, |_| Charge::from_reading(&fresh), Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        // After wake, a held pre-wake report is not a fresh charge: the short timers do not stay.
        let held = DeviceStatus { measurement_held: true, charge_cached: true, ..fresh };
        assert_eq!(Charge::from_reading(&held), Charge::Unknown);
        session.observe(&mut power, |_| Charge::from_reading(&held), Poll::AfterResume);
        assert_eq!(power.first_plan(), (2700, 0));
    }

    #[test]
    fn a_quiet_skip_keeps_the_last_charge_but_a_real_miss_still_counts() {
        let mut power = TestPower::new(2700, 0);
        let rule = Rule { devices: ["headset".into()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let mut session = Session { rule, ..Session::default() };
        let fresh = DeviceStatus { key: "headset".into(), percent: 60, charging: true, charge_reported: true, connected: true, ..Default::default() };
        session.observe(&mut power, |_| Charge::from_reading(&fresh), Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        // A quiet skip supplements the last confirmed state as cached: not a fresh answer, not a miss.
        let skipped = DeviceStatus { charge_cached: true, measurement_held: false, ..fresh.clone() };
        assert_eq!(Charge::from_reading(&skipped), Charge::Cached);
        // Two full polls of quiet skips do NOT block the session (unlike two real misses).
        session.observe(&mut power, |_| Charge::from_reading(&skipped), Poll::Full);
        session.observe(&mut power, |_| Charge::from_reading(&skipped), Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        assert!(session.original.is_some());
        // A real miss (Unknown) twice still blocks, preserving the 1.2.2 policy.
        session.observe(&mut power, |_| Charge::Unknown, Poll::Full);
        session.observe(&mut power, |_| Charge::Unknown, Poll::Full);
        assert_eq!(power.first_plan(), (2700, 0));
    }

    #[test]
    fn a_quiet_skip_at_resume_restores_timers_not_from_cache() {
        let mut power = TestPower::new(2700, 0);
        let rule = Rule { devices: ["headset".into()].into(), enabled: true, hibernate: Some(20), ..Default::default() };
        let mut session = Session { rule, ..Session::default() };
        let fresh = DeviceStatus { key: "headset".into(), percent: 60, charging: true, charge_reported: true, connected: true, ..Default::default() };
        session.observe(&mut power, |_| Charge::from_reading(&fresh), Poll::Full);
        assert_eq!(power.first_plan(), (300, 1200));
        // At wake, if the only source is still cached (no reliable fresh status), restore the timers
        // rather than depend on the cache.
        let skipped = DeviceStatus { charge_cached: true, measurement_held: false, ..fresh };
        assert_eq!(Charge::from_reading(&skipped), Charge::Cached);
        session.observe(&mut power, |_| Charge::from_reading(&skipped), Poll::AfterResume);
        assert_eq!(power.first_plan(), (2700, 0));
    }

    #[test]
    fn usb_power_without_a_battery_reply_can_start_and_end_a_charging_session() {
        let mut power = TestPower::new(25 * 60, 25 * 60);
        let configured = Rule { sleep: 1, hibernate: None, ..rule() };
        let mut session = Session { rule: configured, ..Session::default() };
        let charging = DeviceStatus { charging: true, usb_charge_power: Some(true), ..DeviceStatus::default() };
        let unplugged = DeviceStatus { connected: false, usb_charge_power: Some(false), ..DeviceStatus::default() };
        let tray = DeviceStatus { usb_charge_power: None, ..charging.clone() };
        let held = DeviceStatus { percent: 59, measurement_held: true, ..charging.clone() };
        assert_eq!(Charge::from_reading(&tray), Charge::Unknown);
        assert_eq!(Charge::from_reading(&held), Charge::ChargingWithoutLevel);

        session.observe(&mut power, |_| Charge::from_reading(&charging), Poll::Full);
        assert_eq!(power.first_plan(), (60, 25 * 60));
        session.observe(&mut power, |_| Charge::from_reading(&unplugged), Poll::Quick);
        assert_eq!(power.first_plan(), (25 * 60, 25 * 60));
        session.observe(&mut power, |_| Charge::from_reading(&charging), Poll::Full);
        assert_eq!(power.first_plan(), (60, 25 * 60));

        session.observe(&mut power, |_| Charge::from_reading(&charging), Poll::AfterResume);
        assert_eq!(power.first_plan(), (25 * 60, 25 * 60));
        session.observe(&mut power, |_| Charge::from_reading(&charging), Poll::Full);
        assert_eq!(power.saves, 2);
        session.observe(&mut power, |_| Charge::from_reading(&unplugged), Poll::Full);
        let full = DeviceStatus { charge_reported: true, percent: 100, ..charging };
        session.observe(&mut power, |_| Charge::from_reading(&full), Poll::Full);
        assert_eq!(power.saves, 2);
    }

    #[test]
    fn returns_the_exact_values_and_ignores_one_missed_report() {
        for (sleep, hibernate) in [(2700, 0), (1800, 63), (0, 2700)] {
            let mut power = TestPower::new(sleep, hibernate);
            let mut session = Session { rule: rule(), ..Session::default() };
            session.observe(&mut power, |_| Charge::Charging, Poll::Full);
            assert_eq!(power.first_plan(), (300, 1200));
            session.observe(&mut power, |_| Charge::Unknown, Poll::Full);
            session.observe(&mut power, |_| Charge::Unknown, Poll::Quick);
            assert_eq!(power.first_plan(), (300, 1200));
            session.observe(&mut power, |_| Charge::Charging, Poll::Full);
            session.observe(&mut power, |_| Charge::OnBattery, Poll::Quick);
            assert_eq!(power.first_plan(), (sleep, hibernate));
            assert_eq!(power.saves, 1);
            assert!(power.original.is_none());
        }
    }

    #[test]
    fn hibernate_can_be_saved_when_windows_has_disabled_it() {
        let rule = Rule { hibernate: Some(0), ..rule() };
        assert_eq!(Rule::decode(&rule.encode()), rule);
        let mut power = TestPower::new(2700, 900);
        power.hibernate_enabled = false;
        let mut session = Session { rule, ..Session::default() };
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (300, 900));
        assert_eq!(power.original.as_ref().unwrap().hibernate, None);
        session.observe(&mut power, |_| Charge::OnBattery, Poll::Full);
        power.hibernate_enabled = true;
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (300, 0));
        assert!(session.restore(&mut power));
        assert_eq!(power.first_plan(), (2700, 900));
    }

    #[test]
    fn editing_active_timers_keeps_the_original_windows_values() {
        let mut power = TestPower::new(2700, 0);
        let mut rule = two_devices();
        let mut session = Session { rule: rule.clone(), ..Session::default() };
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        rule.sleep = 10;
        rule.hibernate = Some(30);
        session.configure(&mut power, rule.clone());
        assert_eq!(power.first_plan(), (600, 1800));
        assert_eq!(power.saves, 1);

        rule.hibernate = None;
        session.configure(&mut power, rule);
        assert_eq!(power.first_plan(), (600, 0));
        session.observe(&mut power, |key| if key == "mouse" { Charge::Charging } else { Charge::OnBattery }, Poll::Full);
        assert_eq!(power.first_plan(), (600, 0));
        session.observe(&mut power, |_| Charge::OnBattery, Poll::Quick);
        assert_eq!(power.first_plan(), (2700, 0));
        assert_eq!(power.saves, 1);
    }

    #[test]
    fn adding_hibernation_to_an_active_rule_updates_crash_recovery_before_writing() {
        let mut power = TestPower::new(1800, 2700);
        let mut rule = Rule { hibernate: None, ..rule() };
        let mut session = Session { rule: rule.clone(), ..Session::default() };
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        rule.hibernate = Some(0);
        power.hibernate_enabled = false;
        session.configure(&mut power, rule.clone());
        assert_eq!(power.first_plan(), (300, 2700));
        assert_eq!(power.saves, 1);

        rule.hibernate = Some(15);
        power.hibernate_enabled = true;
        session.configure(&mut power, rule.clone());
        assert_eq!(power.first_plan(), (300, 900));
        assert_eq!(power.original.as_ref().map(|original| (original.sleep, original.hibernate)), Some((1800, Some(2700))));
        assert_eq!(power.saves, 2);

        let mut restarted = Session::default();
        restarted.initialize(&mut power, rule);
        assert_eq!(power.first_plan(), (1800, 2700));
    }

    #[test]
    fn resume_restores_full_or_unverified_and_does_not_rearm_until_new_charge() {
        // After wake only a confirmed fresh charge below 100% keeps the quick sleep: full,
        // unknown, cached or level-less charging all restore the Windows timers.
        for reading in [Charge::Full, Charge::Unknown, Charge::Cached, Charge::ChargingWithoutLevel] {
            let mut power = TestPower::new(2700, 0);
            let mut session = Session { rule: rule(), ..Session::default() };
            session.observe(&mut power, |_| Charge::Charging, Poll::Full);
            session.observe(&mut power, |_| Charge::Full, Poll::Full);
            assert_eq!(power.first_plan(), (300, 1200));
            session.observe(&mut power, |_| reading, Poll::AfterResume);
            assert_eq!(power.first_plan(), (2700, 0));
            session.observe(&mut power, |_| Charge::Full, Poll::Full);
            session.observe(&mut power, |_| Charge::Charging, Poll::Full);
            assert_eq!(power.saves, 1);
            session.observe(&mut power, |_| Charge::OnBattery, Poll::Quick);
            session.observe(&mut power, |_| Charge::Charging, Poll::Full);
            assert_eq!(power.saves, 2);
        }
    }

    #[test]
    fn resume_with_active_charge_keeps_the_snapshot_and_two_full_misses_restore_it() {
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: rule(), ..Session::default() };
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        session.observe(&mut power, |_| Charge::Charging, Poll::AfterResume);
        assert_eq!(session.state(), State::Active);
        session.observe(&mut power, |_| Charge::Unknown, Poll::Full);
        assert_eq!(session.state(), State::Active);
        session.observe(&mut power, |_| Charge::Unknown, Poll::Full);
        assert_eq!(power.first_plan(), (2700, 0));
        assert_eq!(power.saves, 1);
    }

    #[test]
    fn disable_change_device_exit_and_crash_restore_the_saved_plan() {
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: rule(), ..Session::default() };
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        session.configure(&mut power, Rule { enabled: false, ..rule() });
        assert_eq!(power.first_plan(), (2700, 0));
        session.configure(&mut power, rule());
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (2700, 0));
        session.observe(&mut power, |_| Charge::OnBattery, Poll::Full);
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        session.configure(&mut power, Rule { devices: ["other".into()].into(), ..rule() });
        assert_eq!(power.first_plan(), (2700, 0));
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert!(session.restore(&mut power));
        assert_eq!(power.first_plan(), (2700, 0));
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        drop(session);
        power.active = SECOND;
        let mut restarted = Session::default();
        restarted.initialize(&mut power, Rule { devices: ["other".into()].into(), ..rule() });
        assert_eq!(power.first_plan(), (2700, 0));
        assert_eq!(power.read(SECOND, SLEEP).unwrap(), 3600);
        assert_eq!(power.active, SECOND);
        assert_eq!(power.reloads, 7);
        restarted.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.read(SECOND, SLEEP).unwrap(), 3600);
    }

    #[test]
    fn failed_write_rolls_back_and_failed_restore_is_retried() {
        let mut power = TestPower::new(0, 2700);
        let mut session = Session { rule: rule(), ..Session::default() };
        power.fail_journal = true;
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (0, 2700));
        power.fail_journal = false;
        power.fail_write = Some((HIBERNATE, 1200));
        session.observe(&mut power, |_| Charge::OnBattery, Poll::Full);
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (0, 2700));
        assert!(power.original.is_none());
        power.fail_write = None;
        session.observe(&mut power, |_| Charge::OnBattery, Poll::Full);
        session.observe(&mut power, |_| Charge::Charging, Poll::Full);
        power.fail_write = Some((SLEEP, 0));
        session.observe(&mut power, |_| Charge::OnBattery, Poll::Full);
        assert_eq!(power.first_plan(), (300, 2700));
        assert_eq!(session.state(), State::PowerError);
        assert!(power.original.is_some());
        power.fail_write = None;
        session.observe(&mut power, |_| Charge::Unknown, Poll::Full);
        assert_eq!(power.first_plan(), (0, 2700));
        assert!(power.original.is_none());
    }

    #[test]
    #[ignore = "creates a temporary Windows power plan without activating it"]
    fn windows_power_changes_only_ac_timers_in_an_inactive_plan() {
        struct TemporaryPlan(GUID);
        impl Drop for TemporaryPlan {
            fn drop(&mut self) {
                let _ = unsafe { PowerDeleteScheme(None, &self.0) };
            }
        }

        let mut power = WindowsPower;
        let active = power.active_scheme().unwrap();
        let mut duplicate = std::ptr::null_mut();
        checked(unsafe { PowerDuplicateScheme(None, &active, &mut duplicate) }, "PowerDuplicateScheme").unwrap();
        let plan = unsafe {
            let plan = TemporaryPlan(*duplicate.as_ref().unwrap());
            let _ = LocalFree(Some(HLOCAL(duplicate.cast())));
            plan
        };
        let read_dc = |timer: GUID| {
            let mut seconds = 0;
            let result = unsafe { PowerReadDCValueIndex(None, Some(&plan.0), Some(&SLEEP_GROUP), Some(&timer), &mut seconds) };
            checked(WIN32_ERROR(result), "PowerReadDCValueIndex").unwrap();
            seconds
        };
        let active_before = (power.read(active, SLEEP).unwrap(), power.read(active, HIBERNATE).unwrap());
        let original = (power.read(plan.0, SLEEP).unwrap(), power.read(plan.0, HIBERNATE).unwrap());
        let dc = (read_dc(SLEEP), read_dc(HIBERNATE));

        power.write(plan.0, SLEEP, original.0.saturating_add(60)).unwrap();
        power.write(plan.0, HIBERNATE, original.1.saturating_add(120)).unwrap();
        assert_eq!(power.read(plan.0, SLEEP).unwrap(), original.0.saturating_add(60));
        assert_eq!(power.read(plan.0, HIBERNATE).unwrap(), original.1.saturating_add(120));
        assert!(!power.reload_if_active(plan.0).unwrap());
        power.write(plan.0, SLEEP, original.0).unwrap();
        power.write(plan.0, HIBERNATE, original.1).unwrap();

        assert_eq!((power.read(plan.0, SLEEP).unwrap(), power.read(plan.0, HIBERNATE).unwrap()), original);
        assert_eq!((read_dc(SLEEP), read_dc(HIBERNATE)), dc);
        assert_eq!(power.active_scheme().unwrap(), active);
        assert_eq!((power.read(active, SLEEP).unwrap(), power.read(active, HIBERNATE).unwrap()), active_before);
    }
}
