use super::*;
use crate::device::{DeviceKind, DeviceStatus};
use crate::settings::{self, DeviceAction};

const TAB_CHARGE: i32 = 300;
const TAB_PARAMETERS: i32 = 301;
const DASHBOARD: i32 = 302;
const HISTORY: i32 = 303;
const STATISTICS: i32 = 304;
const EQUALIZER: i32 = 305;
const DSX: i32 = 306;
pub(super) const THRESHOLD: i32 = 307;
const WARN5: i32 = 308;
const RED: i32 = 309;
const SHOWN: i32 = 310;
const BATTERY_ONLY: i32 = 311;
const RESET: i32 = 312;
const CONFIRM: i32 = 313;
const CANCEL: i32 = 314;
const CARD: i32 = 315;
const GLOW: i32 = 316;
const RENAME: i32 = 317;
pub(super) const NAME: i32 = 318;
const SAVE_NAME: i32 = 319;
const RESET_NAME: i32 = 320;
pub(super) const POINTER_SPEED: i32 = 321;
pub(super) const PRIMARY_BUTTON: i32 = 322;
const CANCEL_NAME: i32 = 323;
const TAB_HISTORY: i32 = 324;
const TAB_SOUND: i32 = 325;
const TAB_DIAGNOSTICS: i32 = 326;
const REPORT: i32 = 327;
const PARAMETERS_SHORTCUT: i32 = 328;
const COPY_INFO: i32 = 329;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tab {
    Charge,
    History,
    Sound,
    Diagnostics,
    Parameters,
}

#[derive(Clone)]
pub(super) struct DevicePage {
    pub device: DeviceStatus,
    pub tab: Tab,
    pending: Option<i32>,
    renaming: bool,
    /// "Copy device info" result shown on the Diagnostics tab: Some(true) copied, Some(false) failed.
    copied: Option<bool>,
}

pub(super) fn start_rename() {
    command(wnd(), RENAME);
}

pub(super) fn handles(id: i32) -> bool {
    id != NAME && (TAB_CHARGE..=COPY_INFO).contains(&id)
}

impl DevicePage {
    pub(super) fn clear_draft(&mut self) {
        self.pending = None;
        self.renaming = false;
    }

    pub(super) fn new(device: DeviceStatus, parameters: bool) -> Self {
        Self { device, tab: if parameters { Tab::Parameters } else { Tab::Charge }, pending: None, renaming: false, copied: None }
    }
}

pub(super) fn show(device: DeviceStatus, tab: Tab) -> bool {
    if !pane::close() {
        return false;
    }
    let h = wnd();
    clear_inputs();
    let load_parameters = matches!(tab, Tab::Parameters | Tab::History);
    STATE.with(|slot| {
        let mut s = slot.borrow_mut();
        s.section = SEC_OVERVIEW;
        s.device_page = Some(DevicePage { tab, ..DevicePage::new(device, false) });
        s.interaction.reset_page();
    });
    if load_parameters {
        load_options();
    }
    transition(h);
    repaint(h);
    true
}

pub(super) fn same_reading(a: &DeviceStatus, b: &DeviceStatus) -> bool {
    a.key == b.key
        && a.name == b.name
        && a.kind == b.kind
        && a.hw == b.hw
        && a.connected == b.connected
        && a.asleep == b.asleep
        && a.charging == b.charging
        && a.percent == b.percent
        && a.level_text == b.level_text
        && a.via == b.via
        && a.buds == b.buds
        && a.source == b.source
        && a.measured_at == b.measured_at
        && a.measurement_held == b.measurement_held
        && a.is_full() == b.is_full()
}

pub(super) fn has_sound(device: &DeviceStatus) -> bool {
    device.hw == Some(crate::drivers::atk_serial::N9_ULTRA_RECEIVER)
}

pub(super) fn tabs(p: &mut surface::Page<'_>, page: &DevicePage) {
    let mut tabs = vec![(TAB_CHARGE, tr("Charge"), page.tab == Tab::Charge), (TAB_HISTORY, tr("History"), page.tab == Tab::History)];
    if has_sound(&page.device) {
        tabs.push((TAB_SOUND, tr("Sound"), page.tab == Tab::Sound));
    }
    tabs.push((TAB_DIAGNOSTICS, tr("Diagnostics"), page.tab == Tab::Diagnostics));
    tabs.push((TAB_PARAMETERS, tr("Parameters"), page.tab == Tab::Parameters));
    p.tabs(&tabs);
}

pub(super) fn load_options() {
    use windows::Win32::UI::WindowsAndMessaging::*;
    STATE.with(|slot| {
        let mut s = slot.borrow_mut();
        let Some(page) = s.device_page.as_ref() else { return };
        let key = page.device.key.clone();
        if page.device.kind == DeviceKind::Mouse {
            let mut speed: u32 = 10;
            unsafe {
                let _ = SystemParametersInfoW(SPI_GETMOUSESPEED, 0, Some((&mut speed as *mut u32).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
            }
            s.choices.insert(POINTER_SPEED, surface::Choice { labels: (1..=20).map(|v| v.to_string()).collect(), selected: speed.clamp(1, 20) as usize - 1 });
            s.choices.insert(
                PRIMARY_BUTTON,
                surface::Choice { labels: vec![tr("Left"), tr("Right")], selected: usize::from(unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0) },
            );
        }
        let threshold = settings::threshold(SETTINGS_KEY, &key);
        s.choices.insert(
            THRESHOLD,
            surface::Choice {
                labels: settings::THRESHOLDS.iter().map(|n| format!("{n}%")).collect(),
                selected: settings::THRESHOLDS.iter().position(|t| *t == threshold).unwrap_or_default(),
            },
        );
        for (id, on) in [
            (WARN5, settings::warn_critical(SETTINGS_KEY, &key)),
            (RED, settings::red_icon(SETTINGS_KEY, &key)),
            (SHOWN, !settings::hidden(SETTINGS_KEY).contains(&key)),
            (CARD, settings::card_on_click(SETTINGS_KEY, &key)),
            (GLOW, settings::glow(SETTINGS_KEY, &key)),
            (BATTERY_ONLY, settings::battery_only(SETTINGS_KEY, &key)),
        ] {
            if on {
                s.checks.insert(id);
            } else {
                s.checks.remove(&id);
            }
        }
        let battery_only = s.checks.contains(&BATTERY_ONLY);
        for id in [HISTORY, STATISTICS] {
            if battery_only {
                s.disabled.insert(id);
            } else {
                s.disabled.remove(&id);
            }
        }
    });
}

pub(super) fn device_action(key: &str, action: DeviceAction) {
    DEVICE_ACTION_HOOK.with(|hook| {
        if let Some(handler) = hook.borrow().as_ref() {
            handler(key, action);
        }
    });
}

pub(super) fn launch_dsx(owner: HWND) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    unsafe {
        let result = ShellExecuteW(Some(owner), w!("open"), w!("steam://rungameid/1812620"), None, None, SW_SHOWNORMAL);
        if result.0 as isize <= 32 {
            MessageBoxW(Some(owner), &HSTRING::from(tr("Could not start DSX through Steam.")), w!("DSX"), MB_OK | MB_ICONWARNING);
        }
    }
}

pub(super) fn command(h: HWND, id: i32) {
    let Some((device, pending)) = STATE.with(|s| s.borrow().device_page.as_ref().map(|p| (p.device.clone(), p.pending))) else { return };
    let key = &device.key;
    match id {
        TAB_CHARGE | TAB_PARAMETERS | PARAMETERS_SHORTCUT | TAB_DIAGNOSTICS => {
            let tab = match id {
                TAB_PARAMETERS | PARAMETERS_SHORTCUT => Tab::Parameters,
                TAB_DIAGNOSTICS => Tab::Diagnostics,
                _ => Tab::Charge,
            };
            let already_visible = STATE.with(|s| {
                let s = s.borrow();
                s.pane_title.is_none() && s.device_page.as_ref().is_some_and(|p| p.tab == tab)
            });
            if !already_visible {
                show(device, tab);
            }
            return;
        }
        DASHBOARD | HISTORY | STATISTICS | TAB_HISTORY => {
            let tab = if id == TAB_HISTORY { 1 } else { (id - DASHBOARD) as u8 };
            if !settings::battery_only(SETTINGS_KEY, key) || id == DASHBOARD {
                device_action(key, DeviceAction::Dashboard(tab));
            } else {
                show(device, Tab::History);
            }
            return;
        }
        EQUALIZER | TAB_SOUND => {
            device_action(key, DeviceAction::Equalizer);
            return;
        }
        REPORT => {
            crate::report_window::show_for_device(&device);
            return;
        }
        COPY_INFO => {
            let ok = crate::report_window::copy_to_clipboard(h, &crate::report::device_info(&device));
            STATE.with(|s| s.borrow_mut().device_page.as_mut().unwrap().copied = Some(ok));
            repaint(h);
            return;
        }
        DSX => launch_dsx(h),
        THRESHOLD => {
            if let Some(t) = settings::THRESHOLDS.get(selected(THRESHOLD)) {
                device_action(key, DeviceAction::Threshold(*t));
            }
        }
        POINTER_SPEED | PRIMARY_BUTTON if device.kind == DeviceKind::Mouse => unsafe {
            let choice = selected(id);
            let flags = SPIF_UPDATEINIFILE | SPIF_SENDCHANGE;
            let result = if id == POINTER_SPEED {
                SystemParametersInfoW(SPI_SETMOUSESPEED, 0, Some(std::ptr::without_provenance_mut(choice + 1)), flags)
            } else {
                SystemParametersInfoW(SPI_SETMOUSEBUTTONSWAP, choice as u32, None, flags)
            };
            if result.is_err() {
                MessageBoxW(
                    Some(h),
                    &HSTRING::from(tr("Could not save Windows mouse settings.")),
                    &HSTRING::from(tr("Mouse settings")),
                    MB_OK | MB_ICONWARNING,
                );
            }
        },
        WARN5 => device_action(key, DeviceAction::ToggleWarn5),
        RED => device_action(key, DeviceAction::ToggleRedIcon),
        SHOWN => device_action(key, DeviceAction::ToggleShown),
        CARD => device_action(key, DeviceAction::ToggleCardOnClick),
        GLOW => device_action(key, DeviceAction::ToggleGlow),
        BATTERY_ONLY if settings::battery_only(SETTINGS_KEY, key) => device_action(key, DeviceAction::SetBatteryOnly(false)),
        BATTERY_ONLY | RESET | CANCEL | CONFIRM => {
            if id == CONFIRM {
                match pending {
                    Some(BATTERY_ONLY) => device_action(key, DeviceAction::SetBatteryOnly(true)),
                    Some(RESET) => device_action(key, DeviceAction::ResetMeasurements),
                    _ => {}
                }
            }
            STATE.with(|s| {
                if let Some(page) = &mut s.borrow_mut().device_page {
                    page.pending = (id == RESET || id == BATTERY_ONLY).then_some(id);
                }
            });
        }
        RENAME => {
            let commands = inline_edit::Commands { field: NAME, save: SAVE_NAME, cancel: CANCEL_NAME };
            if inline_edit::open(h, commands, &device.name, 120, WINDOW_STYLE(0)) {
                STATE.with(|s| s.borrow_mut().device_page.as_mut().unwrap().renaming = true);
                repaint(h);
                surface::focus_edit(h, NAME);
            }
        }
        SAVE_NAME | RESET_NAME | CANCEL_NAME => {
            if id != CANCEL_NAME {
                let name = (id == SAVE_NAME).then(inline_edit::text).flatten();
                settings::set_name(SETTINGS_KEY, key, name.as_deref());
                device_action(key, DeviceAction::RefreshName);
            }
            inline_edit::close();
            let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(h)) };
            STATE.with(|s| s.borrow_mut().device_page.as_mut().unwrap().renaming = false);
        }
        _ => {}
    }
    load_options();
}

pub(super) fn build(p: &mut surface::Page<'_>, page: &DevicePage) {
    let device = &page.device;
    if page.tab == Tab::Diagnostics {
        diagnostics(p, device);
        return;
    }
    if page.tab == Tab::History {
        p.card(Some(tr("Battery history")), |p| {
            if p.state.checks.contains(&BATTERY_ONLY) {
                p.note(tr("Turn off Battery only in Parameters to record battery history."));
                p.actions(&[(PARAMETERS_SHORTCUT, tr("Parameters"), true)]);
            } else {
                p.actions(&[(HISTORY, tr("Battery history"), true), (STATISTICS, tr("Statistics"), false)]);
            }
        });
        return;
    }
    if page.tab == Tab::Sound {
        p.card(Some(tr("Sound")), |p| p.actions(&[(EQUALIZER, tr("Equalizer"), true)]));
        return;
    }
    if page.tab == Tab::Parameters {
        if device.kind == DeviceKind::Mouse {
            p.card(Some(tr("Windows mouse settings")), |p| {
                p.selector(POINTER_SPEED, tr("Pointer speed"));
                p.selector(PRIMARY_BUTTON, tr("Primary button"));
                p.note(tr("These settings apply to all mice in Windows."));
            });
        }
        p.card(Some(tr("Charge")), |p| {
            p.selector(THRESHOLD, tr("Warning threshold"));
            p.toggle(WARN5, tr("Notify at 5%"));
            p.toggle(RED, tr("Red icon at threshold"));
        });
        p.card(Some(tr("Taskbar widget")), |p| {
            p.toggle(SHOWN, tr("Show on the taskbar"));
            p.toggle(CARD, tr("Card on click"));
            p.toggle(GLOW, tr("Glowing icon"));
        });
        p.card(page.renaming.then(|| tr("Name")), |p| {
            if page.renaming {
                p.input_field(NAME, None);
                p.actions(&[(SAVE_NAME, tr("Save"), true), (RESET_NAME, tr("Use the device's own name"), false), (CANCEL_NAME, tr("Cancel"), false)]);
            } else {
                p.action_row(RENAME, tr("Name"), tr("Rename device..."));
            }
        });
        p.card(Some(tr("Battery history")), |p| {
            p.toggle(BATTERY_ONLY, tr("Battery only (no history, statistics or forecast)"));
            p.actions(&[(RESET, tr("Reset measurements..."), false)]);
            if let Some(pending) = page.pending {
                p.note(if pending == BATTERY_ONLY {
                    tr("Turn on Battery only and delete the saved measurements?")
                } else {
                    tr("Reset this device's measurement history?")
                });
                p.actions(&[(CONFIRM, tr("Confirm"), false), (CANCEL, tr("Cancel"), false)]);
            }
        });
        return;
    }
    let step = next_step(device);
    p.card(Some(tr("Charge")), |p| {
        let last_level = if (!device.connected || device.measurement_held) && device.percent >= 0 {
            let level = trf("{level} · last known", &[("level", &device.level())]);
            if device.charging { connection_line(&level, &tr("charging")) } else { level }
        } else {
            device.charge_text()
        };
        p.charge(device.percent, last_level);
        let measured = measurement(device);
        p.note(if step == NextStep::Check { connection_line(&measured, &connection_line(&tr("Connected"), &transport(device))) } else { measured });
        let mut actions = vec![(IDC_REFRESH, tr("Refresh charge"), true), (DASHBOARD, tr("Charge dashboard"), false)];
        if step == NextStep::Check && device.kind == DeviceKind::Gamepad {
            actions.push((DSX, "DSX".into(), false));
        }
        p.actions(&actions);
        p.note(p.text(IDC_FRESHNESS));
    });
    if step != NextStep::Check {
        diagnostics(p, device);
    }
}

/// Why a DSX-backed gamepad shows a level but no charging state, and the practical way to get it.
/// DSX's read-only GetDSXStatus reports the battery level and transport but no charging flag (it is
/// the only read-only instruction; verified against the installed DSX 3.2 and the official Mod
/// System documentation). The charging state comes from a direct physical HID read, which HidHide
/// can hide from BatteryHub. Naming the cause and the exact user step keeps the rule honest: the
/// percent stays, no charging is invented, and the device stays selectable.
fn dsx_charge_limitation(device: &DeviceStatus) -> Option<String> {
    if device.kind != DeviceKind::Gamepad || device.source != "DSX" || device.percent < 0 || device.charge_reported {
        return None;
    }
    Some(if crate::drivers::playstation::hidhide_installed() {
        tr("DSX reports the level but not charging. HidHide hides the physical controller from BatteryHub. To show charging status, allow BatteryHub in HidHide's application list so it can read the controller directly (your DSX settings stay unchanged), then check again.")
    } else {
        tr("DSX reports the level but not charging. Connect the controller so BatteryHub can read it directly to show charging status.")
    })
}

fn measurement(device: &DeviceStatus) -> String {
    if let Some(at) = device.measured_at {
        let elapsed = crate::dashboard::fmt_ago(at, crate::history::now_secs());
        trf("Last measurement: {time}", &[("time", &elapsed)])
    } else if device.percent >= 0 {
        tr("Last known value")
    } else {
        tr("No battery reading yet")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NextStep {
    Check,
    Wake,
    Find,
    DSX,
    NoReading,
}

fn next_step(device: &DeviceStatus) -> NextStep {
    let dsx = device.source == "DSX" || device.key.starts_with("ps:dsx:") || device.key.starts_with("ps:hidden:");
    if dsx && (!device.connected || device.asleep || device.measurement_held || device.percent < 0) {
        NextStep::DSX
    } else if !device.connected {
        NextStep::Find
    } else if device.asleep {
        NextStep::Wake
    } else if device.percent < 0 && (device.level_text.is_empty() || device.kind == DeviceKind::Gamepad) {
        NextStep::NoReading
    } else {
        NextStep::Check
    }
}

fn transport(device: &DeviceStatus) -> String {
    if device.source == "DSX" && !device.via.contains("DSX") { connection_line(&tr(&device.via), "DSX") } else { tr(&device.via) }
}

fn connection_line(status: &str, via: &str) -> String {
    match (status.is_empty(), via.is_empty()) {
        (true, _) => via.to_owned(),
        (_, true) => status.to_owned(),
        _ => format!("{status} · {via}"),
    }
}

fn diagnostics(p: &mut surface::Page<'_>, device: &DeviceStatus) {
    let step = next_step(device);
    let (status, hint) = match step {
        NextStep::Check => (tr("Connected"), String::new()),
        NextStep::Wake => (tr("Device asleep"), tr("Wake the device and check again to get a new reading.")),
        NextStep::Find => (tr("Device disconnected"), tr("Reconnect the device or its receiver, then search again.")),
        NextStep::DSX => (tr("No recent readings from DSX"), tr("Open DSX, confirm the controller is visible there, then check again.")),
        NextStep::NoReading => {
            (tr("No battery reading yet"), tr("Check the connection and try again. Open the connection report if the reading is still missing."))
        }
    };
    let detail = p.state.device_page.as_ref().is_some_and(|page| page.tab == Tab::Diagnostics);
    p.card((!detail).then(|| tr("Connection")), |p| {
        let via = if step == NextStep::DSX { tr(&device.via) } else { transport(device) };
        p.status(connection_line(&status, &via));
        if detail {
            p.note(measurement(device));
        }
        p.note(hint);
        if let Some(limitation) = dsx_charge_limitation(device) {
            p.note(limitation);
        }
        let mut actions = Vec::new();
        if device.kind == DeviceKind::Gamepad {
            actions.push((DSX, "DSX".into(), step == NextStep::DSX));
        }
        if step == NextStep::Find {
            actions.push((IDC_SEARCH, tr("Search devices"), true));
        } else if detail {
            actions.push((IDC_CHECK_AGAIN, tr("Check again"), step != NextStep::DSX));
        }
        if detail {
            actions.push((REPORT, tr("Connection report"), false));
            actions.push((COPY_INFO, tr("Copy device info"), false));
        }
        p.actions(&actions);
        if detail {
            p.note(p.text(IDC_FRESHNESS));
            if let Some(ok) = p.state.device_page.as_ref().and_then(|page| page.copied) {
                p.note(if ok { tr("Device info copied to the clipboard.") } else { tr("Couldn't copy to the clipboard. Please try again.") });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_follows_freshness_and_transport() {
        let mut d = DeviceStatus { kind: DeviceKind::Gamepad, percent: 12, connected: true, source: "DSX".into(), ..Default::default() };
        assert_eq!(next_step(&d), NextStep::Check);
        d.measurement_held = true;
        assert_eq!(next_step(&d), NextStep::DSX);
        d.measurement_held = false;
        d.percent = -1;
        d.level_text = "No fresh data".into();
        assert_eq!(next_step(&d), NextStep::DSX);
        d.source.clear();
        assert_eq!(next_step(&d), NextStep::NoReading);
        d.asleep = true;
        assert_eq!(next_step(&d), NextStep::Wake);
        d.connected = false;
        assert_eq!(next_step(&d), NextStep::Find);
    }

    #[test]
    fn dsx_charging_limitation_names_the_cause_only_when_relevant() {
        // The user's scenario: a DSX-backed DualSense with a level but no confirmed charging state.
        let dsx = DeviceStatus { kind: DeviceKind::Gamepad, percent: 90, connected: true, source: "DSX".into(), ..Default::default() };
        assert!(dsx_charge_limitation(&dsx).is_some());
        // A confirmed charging state needs no explanation.
        assert!(dsx_charge_limitation(&DeviceStatus { charge_reported: true, ..dsx.clone() }).is_none());
        // No level: the existing "no data" hint covers it, not this note.
        assert!(dsx_charge_limitation(&DeviceStatus { percent: -1, ..dsx.clone() }).is_none());
        // Not a DSX row, or not a gamepad: irrelevant.
        assert!(dsx_charge_limitation(&DeviceStatus { source: String::new(), ..dsx.clone() }).is_none());
        assert!(dsx_charge_limitation(&DeviceStatus { kind: DeviceKind::Mouse, ..dsx }).is_none());
    }
}
