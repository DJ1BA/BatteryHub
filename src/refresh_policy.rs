//! When to poll again after sign-in, a resume or a device arrival, while battery levels are often
//! not readable yet. Pure logic so it can be tested without Windows.
//! Ported from upstream krisgfx9 src/refresh_policy.h and tests/refresh_policy_test.cpp (63c16dd).
use std::collections::BTreeSet;

use crate::device::DeviceStatus;

/// Sign-in: a receiver can enumerate before its wireless link is up, and many drivers leave a
/// device that does not answer out of the results, so there is nothing to wait for. Always poll
/// at these times after the previous read.
pub const STARTUP_DELAYS_MS: [u32; 3] = [3000, 7000, 15000];
/// Resume and arrivals: poll again after these delays until the devices waited for report a level.
pub const FOLLOW_UP_DELAYS_MS: [u32; 4] = [3000, 5000, 10000, 15000];
/// Device events end a wait early. After this many in one step the step counts as used anyway.
pub const MAX_EVENT_WAKES_PER_STEP: u32 = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Idle,
    Startup,
    Resume,
    Arrival,
}

/// When full reads overlap, keep a device change ahead of a regular timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Wake {
    Manual,
    Timer,
    DeviceChange,
}

/// Connected and awake, but no level yet (the link or the device's report is not ready).
pub fn pending(s: &DeviceStatus) -> bool {
    s.connected && !s.asleep && !has_current_level(s)
}

pub fn has_current_level(s: &DeviceStatus) -> bool {
    s.connected && !s.asleep && s.percent >= 0 && !s.measurement_held && !s.charge_cached
}

/// After a resume: every device that was awake before is back (with a level, or reported asleep).
pub fn resume_done(results: &[DeviceStatus], awake_before: &BTreeSet<String>) -> bool {
    let mut back = BTreeSet::new();
    for s in results {
        if pending(s) {
            return false;
        }
        if s.connected {
            back.insert(s.key.clone());
        }
    }
    awake_before.iter().all(|key| back.contains(key))
}

/// After an arrival: a device that had no level before has one now.
pub fn arrival_done(results: &[DeviceStatus], ready_before: &BTreeSet<String>) -> bool {
    let mut fresh = false;
    for s in results {
        if pending(s) {
            return false;
        }
        if has_current_level(s) && !ready_before.contains(&s.key) {
            fresh = true;
        }
    }
    fresh
}

#[derive(Default)]
pub struct Monitor {
    mode: Mode,
    step: usize,
    event_wakes: u32,
    keys: BTreeSet<String>,
}

impl Monitor {
    pub fn begin_startup(&mut self) {
        self.begin(Mode::Startup, BTreeSet::new());
    }

    /// `awake_before`: keys of the devices that were connected and awake before the sleep.
    pub fn begin_resume(&mut self, awake_before: BTreeSet<String>) {
        self.begin(Mode::Resume, awake_before);
    }

    /// `ready_before`: keys of the devices that already had a level. A startup or resume check in
    /// progress already polls often enough and is kept.
    pub fn begin_arrival(&mut self, ready_before: BTreeSet<String>) {
        if matches!(self.mode, Mode::Startup | Mode::Resume) {
            return;
        }
        self.begin(Mode::Arrival, ready_before);
    }

    pub fn current(&self) -> Mode {
        self.mode
    }

    /// After each poll: how long to wait before the next one.
    /// A result from a full read started before waking is omitted.
    pub fn delay_after_poll(&mut self, results: Option<&[DeviceStatus]>, poll_interval_ms: u32) -> u32 {
        if self.mode == Mode::Idle {
            return poll_interval_ms;
        }
        let done = results.is_some_and(|results| {
            (self.mode == Mode::Resume && resume_done(results, &self.keys)) || (self.mode == Mode::Arrival && arrival_done(results, &self.keys))
        });
        let startup = self.mode == Mode::Startup;
        let steps = if startup { STARTUP_DELAYS_MS.len() } else { FOLLOW_UP_DELAYS_MS.len() };
        if done || self.step >= steps {
            self.reset();
            return poll_interval_ms;
        }
        let delay = if startup { STARTUP_DELAYS_MS[self.step] } else { FOLLOW_UP_DELAYS_MS[self.step] };
        delay.min(poll_interval_ms)
    }

    /// A full read has actually started. A timer that fires during another read is only queued.
    pub fn on_poll_started(&mut self, wake: Wake) {
        if self.mode == Mode::Idle {
            return;
        }
        match wake {
            Wake::Timer => {
                self.step += 1;
                self.event_wakes = 0;
            }
            Wake::DeviceChange => {
                self.event_wakes += 1;
                if self.event_wakes >= MAX_EVENT_WAKES_PER_STEP {
                    self.step += 1;
                    self.event_wakes = 0;
                }
            }
            Wake::Manual => {}
        }
    }

    pub fn reset(&mut self) {
        self.begin(Mode::Idle, BTreeSet::new());
    }

    fn begin(&mut self, mode: Mode, keys: BTreeSet<String>) {
        self.mode = mode;
        self.step = 0;
        self.event_wakes = 0;
        self.keys = keys;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(key: &str, percent: i32, connected: bool, asleep: bool) -> DeviceStatus {
        DeviceStatus { key: key.into(), name: key.into(), percent, connected, asleep, ..Default::default() }
    }

    const POLL: u32 = 60_000;

    // Startup keeps the whole schedule even when the first poll looks complete: a device whose
    // link is not up yet is often missing from the results.
    #[test]
    fn startup_keeps_the_whole_schedule() {
        let mut m = Monitor::default();
        m.begin_startup();
        let ok = [dev("mouse:1", 82, true, false)];
        for d in STARTUP_DELAYS_MS {
            assert_eq!(m.delay_after_poll(Some(&ok), POLL), d);
            m.on_poll_started(Wake::Timer);
        }
        assert_eq!(m.delay_after_poll(Some(&ok), POLL), POLL);
        assert_eq!(m.current(), Mode::Idle);
        assert_eq!(m.delay_after_poll(Some(&ok), POLL), POLL);
    }

    // Device events during startup refresh at once without using up the schedule, but stay bounded.
    #[test]
    fn startup_event_wakes_are_bounded() {
        let mut m = Monitor::default();
        m.begin_startup();
        let none: [DeviceStatus; 0] = [];
        assert_eq!(m.delay_after_poll(Some(&none), POLL), STARTUP_DELAYS_MS[0]);
        m.on_poll_started(Wake::DeviceChange);
        assert_eq!(m.delay_after_poll(Some(&none), POLL), STARTUP_DELAYS_MS[0]);
        m.on_poll_started(Wake::Timer);
        assert_eq!(m.delay_after_poll(Some(&none), POLL), STARTUP_DELAYS_MS[1]);
        for _ in 0..MAX_EVENT_WAKES_PER_STEP {
            m.on_poll_started(Wake::DeviceChange);
        }
        assert_eq!(m.delay_after_poll(Some(&none), POLL), STARTUP_DELAYS_MS[2]);
        for _ in 0..MAX_EVENT_WAKES_PER_STEP {
            m.on_poll_started(Wake::DeviceChange);
        }
        assert_eq!(m.delay_after_poll(Some(&none), POLL), POLL);
        assert_eq!(m.current(), Mode::Idle);
    }

    // An arrival does not cut a startup check short.
    #[test]
    fn arrival_does_not_replace_startup() {
        let mut m = Monitor::default();
        m.begin_startup();
        m.begin_arrival(BTreeSet::new());
        assert_eq!(m.current(), Mode::Startup);
    }

    // Resume: wait until every device that was awake before is back, then stop.
    #[test]
    fn resume_waits_for_every_awake_device() {
        let mut m = Monitor::default();
        m.begin_resume(["mouse:1".into(), "bt:headset".into()].into());
        let mut partial = vec![dev("mouse:1", 90, true, false)];
        assert_eq!(m.delay_after_poll(Some(&partial), POLL), FOLLOW_UP_DELAYS_MS[0]);
        m.on_poll_started(Wake::Timer);
        partial.push(dev("bt:headset", 55, true, false));
        assert_eq!(m.delay_after_poll(Some(&partial), POLL), POLL);
        assert_eq!(m.current(), Mode::Idle);
    }

    #[test]
    fn resume_retries_a_missing_report_and_ignores_pre_wake_and_held_levels() {
        let mut m = Monitor::default();
        let key = "rapoo:1417";
        m.begin_resume([key.into()].into());
        assert_eq!(m.delay_after_poll(None, POLL), FOLLOW_UP_DELAYS_MS[0]);
        assert_eq!(m.delay_after_poll(Some(&[]), POLL), FOLLOW_UP_DELAYS_MS[0]);
        m.on_poll_started(Wake::Timer);

        let fresh = dev(key, 76, true, false);
        let held = DeviceStatus { measurement_held: true, ..fresh.clone() };
        assert_eq!(m.delay_after_poll(Some(&[held]), POLL), FOLLOW_UP_DELAYS_MS[1]);
        let cached = DeviceStatus { charge_cached: true, ..fresh.clone() };
        assert_eq!(m.delay_after_poll(Some(&[cached]), POLL), FOLLOW_UP_DELAYS_MS[1]);
        assert_eq!(m.delay_after_poll(Some(&[fresh]), POLL), POLL);
    }

    // Resume: a device reported asleep is back; one that is connected but has no level yet is not.
    #[test]
    fn resume_accepts_asleep_but_not_pending() {
        let mut m = Monitor::default();
        m.begin_resume(["mouse:1".into()].into());
        let pending = [dev("mouse:1", -1, true, false)];
        assert_eq!(m.delay_after_poll(Some(&pending), POLL), FOLLOW_UP_DELAYS_MS[0]);
        m.on_poll_started(Wake::Timer);
        let asleep = [dev("mouse:1", -1, true, true)];
        assert_eq!(m.delay_after_poll(Some(&asleep), POLL), POLL);
        assert_eq!(m.current(), Mode::Idle);
    }

    // Resume with nothing awake before and nothing pending now: one poll is enough.
    #[test]
    fn resume_with_nothing_awake_needs_one_poll() {
        let mut m = Monitor::default();
        m.begin_resume(BTreeSet::new());
        let offline = [dev("dongle:1", -1, false, false)];
        assert_eq!(m.delay_after_poll(Some(&offline), POLL), POLL);
        assert_eq!(m.current(), Mode::Idle);
    }

    // Resume gives up once the schedule is used, e.g. a device was switched off during the sleep.
    #[test]
    fn resume_gives_up_after_the_schedule() {
        let mut m = Monitor::default();
        m.begin_resume(["mouse:1".into()].into());
        let none: [DeviceStatus; 0] = [];
        for d in FOLLOW_UP_DELAYS_MS {
            assert_eq!(m.delay_after_poll(Some(&none), POLL), d);
            m.on_poll_started(Wake::Timer);
        }
        assert_eq!(m.delay_after_poll(Some(&none), POLL), POLL);
        assert_eq!(m.current(), Mode::Idle);
    }

    // Arrival: keep polling until a device that had no level before reports one.
    #[test]
    fn arrival_waits_for_a_new_level() {
        let mut m = Monitor::default();
        m.begin_arrival(["mouse:1".into()].into());
        let before = [dev("mouse:1", 70, true, false)];
        assert_eq!(m.delay_after_poll(Some(&before), POLL), FOLLOW_UP_DELAYS_MS[0]);
        m.on_poll_started(Wake::Timer);
        let mut linking = vec![dev("mouse:1", 70, true, false), dev("bt:headset", -1, true, false)];
        assert_eq!(m.delay_after_poll(Some(&linking), POLL), FOLLOW_UP_DELAYS_MS[1]);
        m.on_poll_started(Wake::Timer);
        linking[1].percent = 45;
        assert_eq!(m.delay_after_poll(Some(&linking), POLL), POLL);
        assert_eq!(m.current(), Mode::Idle);
    }

    // A new arrival restarts the arrival schedule with the devices ready at that point.
    #[test]
    fn new_arrival_restarts_the_schedule() {
        let mut m = Monitor::default();
        m.begin_arrival(BTreeSet::new());
        let none: [DeviceStatus; 0] = [];
        assert_eq!(m.delay_after_poll(Some(&none), POLL), FOLLOW_UP_DELAYS_MS[0]);
        m.on_poll_started(Wake::Timer);
        assert_eq!(m.delay_after_poll(Some(&none), POLL), FOLLOW_UP_DELAYS_MS[1]);
        m.begin_arrival(["mouse:1".into()].into());
        let same = [dev("mouse:1", 70, true, false)];
        assert_eq!(m.delay_after_poll(Some(&same), POLL), FOLLOW_UP_DELAYS_MS[0]);
    }

    // A resume replaces an arrival check.
    #[test]
    fn resume_replaces_arrival() {
        let mut m = Monitor::default();
        m.begin_arrival(BTreeSet::new());
        m.begin_resume(["mouse:1".into()].into());
        assert_eq!(m.current(), Mode::Resume);
    }

    // Never wait longer than the normal poll interval.
    #[test]
    fn never_waits_longer_than_the_interval() {
        let mut m = Monitor::default();
        m.begin_startup();
        let none: [DeviceStatus; 0] = [];
        assert_eq!(m.delay_after_poll(Some(&none), 2000), 2000);
    }
}
