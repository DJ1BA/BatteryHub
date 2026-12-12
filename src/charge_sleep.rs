//! Temporary AC sleep timers, driven by fresh device power reports.
use std::collections::HashSet;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::System::Power::*;
use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{GUID, HSTRING};

use crate::{device::DeviceStatus, install, util};

const SETTINGS: &str = install::TASKBAR.settings_key;
const RULE: &str = "ChargeSleepRule";
const RUNTIME: &str = r"Software\BatteryHub\ChargeSleepRuntime";
const JOURNAL: &str = "OriginalTimers";
const SLEEP_GROUP: GUID = GUID::from_u128(0x238c9fa8_0aad_41ed_83f4_97be242c8f20);
const SLEEP: GUID = GUID::from_u128(0x29f6c1db_86da_48c5_9fdb_f2b67b1f44da);
const HIBERNATE: GUID = GUID::from_u128(0x9d7815a6_7ee4_497e_8888_515a05f02364);
pub const TIMER_MINUTES: [u32; 14] = [1, 2, 3, 5, 10, 15, 20, 25, 30, 45, 60, 90, 120, 180];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub enabled: bool,
    pub device: String,
    pub sleep: u32,
    /// Minutes, zero for "Never", or None to leave the existing Windows timer in place.
    pub hibernate: Option<u32>,
}

impl Default for Rule {
    fn default() -> Self {
        Self { enabled: false, device: String::new(), sleep: 5, hibernate: None }
    }
}

impl Rule {
    pub fn load() -> Self {
        let Some(value) = util::reg_get_string(SETTINGS, RULE) else { return Self::default() };
        Self::decode(&value)
    }

    fn decode(value: &str) -> Self {
        let mut fields = value.splitn(4, '|');
        let enabled = fields.next() == Some("1");
        let sleep = fields.next().and_then(|v| v.parse().ok()).filter(|v| TIMER_MINUTES.contains(v)).unwrap_or(5);
        let hibernate = fields.next().and_then(|v| v.parse().ok()).filter(|v| *v == 0 || TIMER_MINUTES.contains(v));
        Self { enabled, device: fields.next().unwrap_or_default().into(), sleep, hibernate }
    }

    pub fn save(&self) -> bool {
        util::reg_set_string(SETTINGS, RULE, &self.encode())
    }

    fn encode(&self) -> String {
        let hibernate = self.hibernate.map_or_else(String::new, |v| v.to_string());
        format!("{}|{}|{hibernate}|{}", u8::from(self.enabled), self.sleep, self.device)
    }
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
        if !reading.charge_reported || !reading.connected || reading.asleep || reading.measurement_held {
            return Self::Unknown;
        }
        if reading.charge_cached {
            return Self::Cached;
        }
        if reading.is_full() {
            Self::Full
        } else if reading.charging && reading.percent < 0 {
            Self::ChargingWithoutLevel
        } else if reading.charging {
            Self::Charging
        } else {
            Self::OnBattery
        }
    }

    fn charging(self) -> bool {
        matches!(self, Self::Charging | Self::ChargingWithoutLevel)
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
    missed: u8,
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
            self.blocked_devices.insert(original.device.clone());
            self.original = Some(original);
            self.restore(power);
        }
    }

    fn configure(&mut self, power: &mut impl Power, rule: Rule) {
        if self.rule.device != rule.device || !rule.enabled {
            if let Some(original) = &self.original {
                self.blocked_devices.insert(original.device.clone());
            }
            self.missed = 0;
            self.restore(power);
        }
        self.rule = rule;
    }

    fn state(&self) -> State {
        if self.error || self.restore_pending {
            State::PowerError
        } else if self.original.is_some() {
            State::Active
        } else if self.blocked_devices.contains(&self.rule.device) {
            State::WaitForNewCharge
        } else {
            State::Waiting
        }
    }

    fn observe(&mut self, power: &mut impl Power, charge: Charge, poll: Poll) {
        if self.journal_unreadable || (self.restore_pending && (poll == Poll::Quick || !self.restore(power))) {
            return;
        }
        if self.rule.device.is_empty() {
            return;
        }
        let selected = self.rule.device.as_str();
        if charge == Charge::OnBattery {
            self.blocked_devices.remove(selected);
        }
        if let Some(original) = &self.original {
            let scheme_changed = power.active_scheme().is_ok_and(|scheme| scheme != original.scheme);
            let resume_cannot_confirm = poll == Poll::AfterResume && charge != Charge::Charging;
            if !matches!(charge, Charge::Unknown | Charge::Cached) {
                self.missed = 0;
            } else if charge == Charge::Unknown && poll == Poll::Full {
                self.missed = self.missed.saturating_add(1);
            }
            if scheme_changed || resume_cannot_confirm || charge == Charge::OnBattery || self.missed >= 2 {
                if charge != Charge::OnBattery {
                    self.blocked_devices.insert(original.device.clone());
                }
                self.restore(power);
            }
        } else if charge == Charge::Full {
            self.blocked_devices.insert(selected.into());
        } else if self.rule.enabled && charge.charging() && !self.blocked_devices.contains(selected) {
            self.apply(power);
        }
    }

    fn apply(&mut self, power: &mut impl Power) {
        let result: Result<()> = (|| {
            let scheme = power.active_scheme()?;
            let sleep = power.read(scheme, SLEEP)?;
            let hibernate = if power.hibernate_enabled() { self.rule.hibernate.map(|_| power.read(scheme, HIBERNATE)).transpose()? } else { None };
            let snapshot = Snapshot { scheme, sleep, hibernate, device: self.rule.device.clone() };
            power.journal(&snapshot)?;
            self.original = Some(snapshot);
            power.write(scheme, SLEEP, self.rule.sleep * 60)?;
            if let Some(minutes) = self.rule.hibernate.filter(|_| hibernate.is_some() && power.hibernate_enabled()) {
                power.write(scheme, HIBERNATE, minutes * 60)?;
            }
            if power.reload_if_active(scheme)? { Ok(()) } else { Err("The active power plan changed while applying the charging rule".into()) }
        })();
        match result {
            Ok(()) => self.error = false,
            Err(error) => {
                self.blocked_devices.insert(self.rule.device.clone());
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
                self.missed = 0;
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
            self.session.initialize(&mut WindowsPower, Rule::load());
        }
    }

    pub fn configure(&mut self, rule: Rule) {
        if self.available {
            self.session.configure(&mut WindowsPower, rule);
        }
    }

    pub fn observe(&mut self, readings: &[DeviceStatus], poll: Poll, matches_device: impl Fn(&str, &str) -> bool) {
        if !self.available || (!self.session.rule.enabled && self.session.original.is_none() && self.session.blocked_devices.is_empty()) {
            return;
        }
        let charge = readings.iter().filter(|r| matches_device(&r.key, &self.session.rule.device)).map(Charge::from_reading).max_by_key(|c| match c {
            Charge::Unknown => 0,
            Charge::Cached => 1,
            Charge::OnBattery => 2,
            Charge::ChargingWithoutLevel => 3,
            Charge::Charging => 4,
            Charge::Full => 5,
        });
        self.session.observe(&mut WindowsPower, charge.unwrap_or(Charge::Unknown), poll);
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
        Rule { device: "device|id".into(), enabled: true, hibernate: Some(20), ..Rule::default() }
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
        session.observe(&mut power, Charge::Charging, Poll::Full);
        assert_eq!(power.saves, 0);
    }

    #[test]
    fn returns_the_exact_values_and_ignores_one_missed_report() {
        for (sleep, hibernate) in [(2700, 0), (1800, 63), (0, 2700)] {
            let mut power = TestPower::new(sleep, hibernate);
            let mut session = Session { rule: rule(), ..Session::default() };
            session.observe(&mut power, Charge::Charging, Poll::Full);
            assert_eq!(power.first_plan(), (300, 1200));
            session.observe(&mut power, Charge::Unknown, Poll::Full);
            session.observe(&mut power, Charge::Unknown, Poll::Quick);
            assert_eq!(power.first_plan(), (300, 1200));
            session.observe(&mut power, Charge::Charging, Poll::Full);
            session.observe(&mut power, Charge::OnBattery, Poll::Quick);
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
        session.observe(&mut power, Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (300, 900));
        assert_eq!(power.original.as_ref().unwrap().hibernate, None);
        session.observe(&mut power, Charge::OnBattery, Poll::Full);
        power.hibernate_enabled = true;
        session.observe(&mut power, Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (300, 0));
        assert!(session.restore(&mut power));
        assert_eq!(power.first_plan(), (2700, 900));
    }

    #[test]
    fn resume_restores_full_or_unverified_and_does_not_rearm_until_new_charge() {
        for reading in [Charge::Full, Charge::Unknown, Charge::ChargingWithoutLevel] {
            let mut power = TestPower::new(2700, 0);
            let mut session = Session { rule: rule(), ..Session::default() };
            session.observe(&mut power, Charge::Charging, Poll::Full);
            session.observe(&mut power, Charge::Full, Poll::Full);
            assert_eq!(power.first_plan(), (300, 1200));
            session.observe(&mut power, reading, Poll::AfterResume);
            assert_eq!(power.first_plan(), (2700, 0));
            session.observe(&mut power, Charge::Full, Poll::Full);
            session.observe(&mut power, Charge::Charging, Poll::Full);
            assert_eq!(power.saves, 1);
            session.observe(&mut power, Charge::OnBattery, Poll::Quick);
            session.observe(&mut power, Charge::Charging, Poll::Full);
            assert_eq!(power.saves, 2);
        }
    }

    #[test]
    fn resume_with_active_charge_keeps_the_snapshot_and_two_full_misses_restore_it() {
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: rule(), ..Session::default() };
        session.observe(&mut power, Charge::Charging, Poll::Full);
        session.observe(&mut power, Charge::Charging, Poll::AfterResume);
        assert_eq!(session.state(), State::Active);
        session.observe(&mut power, Charge::Unknown, Poll::Full);
        assert_eq!(session.state(), State::Active);
        session.observe(&mut power, Charge::Unknown, Poll::Full);
        assert_eq!(power.first_plan(), (2700, 0));
        assert_eq!(power.saves, 1);
    }

    #[test]
    fn disable_change_device_exit_and_crash_restore_the_saved_plan() {
        let mut power = TestPower::new(2700, 0);
        let mut session = Session { rule: rule(), ..Session::default() };
        session.observe(&mut power, Charge::Charging, Poll::Full);
        session.configure(&mut power, Rule { enabled: false, ..rule() });
        assert_eq!(power.first_plan(), (2700, 0));
        session.configure(&mut power, rule());
        session.observe(&mut power, Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (2700, 0));
        session.observe(&mut power, Charge::OnBattery, Poll::Full);
        session.observe(&mut power, Charge::Charging, Poll::Full);
        session.configure(&mut power, Rule { device: "other".into(), ..rule() });
        assert_eq!(power.first_plan(), (2700, 0));
        session.observe(&mut power, Charge::Charging, Poll::Full);
        assert!(session.restore(&mut power));
        assert_eq!(power.first_plan(), (2700, 0));
        session.observe(&mut power, Charge::Charging, Poll::Full);
        drop(session);
        power.active = SECOND;
        let mut restarted = Session::default();
        restarted.initialize(&mut power, Rule { device: "other".into(), ..rule() });
        assert_eq!(power.first_plan(), (2700, 0));
        assert_eq!(power.read(SECOND, SLEEP).unwrap(), 3600);
        assert_eq!(power.active, SECOND);
        assert_eq!(power.reloads, 7);
        restarted.observe(&mut power, Charge::Charging, Poll::Full);
        assert_eq!(power.read(SECOND, SLEEP).unwrap(), 3600);
    }

    #[test]
    fn failed_write_rolls_back_and_failed_restore_is_retried() {
        let mut power = TestPower::new(0, 2700);
        let mut session = Session { rule: rule(), ..Session::default() };
        power.fail_journal = true;
        session.observe(&mut power, Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (0, 2700));
        power.fail_journal = false;
        power.fail_write = Some((HIBERNATE, 1200));
        session.observe(&mut power, Charge::OnBattery, Poll::Full);
        session.observe(&mut power, Charge::Charging, Poll::Full);
        assert_eq!(power.first_plan(), (0, 2700));
        assert!(power.original.is_none());
        power.fail_write = None;
        session.observe(&mut power, Charge::OnBattery, Poll::Full);
        session.observe(&mut power, Charge::Charging, Poll::Full);
        power.fail_write = Some((SLEEP, 0));
        session.observe(&mut power, Charge::OnBattery, Poll::Full);
        assert_eq!(power.first_plan(), (300, 2700));
        assert_eq!(session.state(), State::PowerError);
        assert!(power.original.is_some());
        power.fail_write = None;
        session.observe(&mut power, Charge::Unknown, Poll::Full);
        assert_eq!(power.first_plan(), (0, 2700));
        assert!(power.original.is_none());
    }
}
