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
}

thread_local! {
    static NAME_EDIT: std::cell::Cell<HWND> = const { std::cell::Cell::new(HWND(std::ptr::null_mut())) };
    static NAME_FONT: RefCell<crate::gui::Fonts> = RefCell::new(crate::gui::Fonts::default());
}

pub(super) fn start_rename() {
    command(wnd(), RENAME);
}

pub(super) fn handles(id: i32) -> bool {
    id != NAME && (TAB_CHARGE..=PARAMETERS_SHORTCUT).contains(&id)
}

impl DevicePage {
    pub(super) fn clear_draft(&mut self) {
        self.pending = None;
        self.renaming = false;
    }

    pub(super) fn new(device: DeviceStatus, parameters: bool) -> Self {
        Self { device, tab: if parameters { Tab::Parameters } else { Tab::Charge }, pending: None, renaming: false }
    }
}

pub(super) fn show(device: DeviceStatus, tab: Tab) -> bool {
    if !pane::close() {
        return false;
    }
    let h = wnd();
    clear_edit();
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
            STATE.with(|s| s.borrow_mut().device_page.as_mut().unwrap().renaming = true);
            create_edit(h, &device.name);
            surface::sync_device_edit(h);
            let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(NAME_EDIT.get())) };
        }
        SAVE_NAME | RESET_NAME | CANCEL_NAME => {
            if id != CANCEL_NAME {
                let name = if id == SAVE_NAME {
                    let mut buf = [0; 128];
                    let len = unsafe { GetWindowTextW(NAME_EDIT.get(), &mut buf) }.max(0) as usize;
                    Some(String::from_utf16_lossy(&buf[..len]))
                } else {
                    None
                };
                settings::set_name(SETTINGS_KEY, key, name.as_deref());
                device_action(key, DeviceAction::RefreshName);
            }
            clear_edit();
            let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(h)) };
            STATE.with(|s| s.borrow_mut().device_page.as_mut().unwrap().renaming = false);
        }
        _ => {}
    }
    load_options();
}

pub(super) fn pre_translate(msg: &MSG) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB};
    if msg.message != WM_KEYDOWN || msg.hwnd.is_invalid() || msg.hwnd != NAME_EDIT.get() {
        return false;
    }
    let h = wnd();
    match msg.wParam.0 as u16 {
        key if key == VK_RETURN.0 => {
            command(h, SAVE_NAME);
            repaint(h);
        }
        key if key == VK_ESCAPE.0 => {
            command(h, CANCEL_NAME);
            repaint(h);
        }
        key if key == VK_TAB.0 => unsafe {
            let _ = SetFocus(Some(h));
            surface::focus_from_name(h, GetKeyState(VK_SHIFT.0.into()) < 0);
        },
        _ => return false,
    }
    true
}

fn create_edit(parent: HWND, name: &str) {
    unsafe {
        let Ok(edit) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            &HSTRING::from(name),
            WS_CHILD | WS_TABSTOP | WINDOW_STYLE(0x80),
            0,
            0,
            0,
            0,
            Some(parent),
            Some(HMENU(NAME as usize as *mut _)),
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        ) else {
            return;
        };
        NAME_EDIT.set(edit);
        update_edit_font(GetDpiForWindow(parent));
        send(edit, 0xc5, 120, 0); // EM_LIMITTEXT
        send(edit, 0xb1, 0, -1); // EM_SETSEL
    }
}

pub(super) fn update_edit_font(dpi: u32) {
    if has_edit() {
        let font = NAME_FONT.with(|fonts| fonts.borrow_mut().get(scale(14, dpi.max(96)), 400, crate::gui::Face::Workspace));
        send(NAME_EDIT.get(), WM_SETFONT, font.0 as usize, 1);
    }
}

pub(super) fn has_edit() -> bool {
    !NAME_EDIT.get().is_invalid()
}

pub(super) fn clear_edit() {
    let edit = NAME_EDIT.replace(HWND::default());
    if !edit.is_invalid() {
        let _ = unsafe { DestroyWindow(edit) };
        NAME_FONT.with(|fonts| fonts.borrow_mut().clear());
    }
}

pub(super) fn position_edit(bounds: Option<(crate::gui::BoxRect, u32)>) {
    let edit = NAME_EDIT.get();
    if edit.is_invalid() {
        return;
    }
    unsafe {
        if let Some((bounds, dpi)) = bounds {
            let r = bounds.inset(9, 8);
            let _ =
                SetWindowPos(edit, None, scale(r.x, dpi), scale(r.y, dpi), scale(r.w, dpi), scale(r.h, dpi), SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        } else {
            let _ = ShowWindow(edit, SW_HIDE);
        }
    }
}

pub(super) fn color_edit(wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    use windows::Win32::Graphics::Gdi::{DC_BRUSH, GetStockObject, HDC, SetBkColor, SetDCBrushColor, SetTextColor};
    if lp.0 != NAME_EDIT.get().0 as isize || lp.0 == 0 {
        return None;
    }
    let c = crate::gui::Theme::workspace_current();
    unsafe {
        let dc = HDC(wp.0 as *mut _);
        SetTextColor(dc, c.text);
        SetBkColor(dc, c.card);
        SetDCBrushColor(dc, c.card);
        Some(LRESULT(GetStockObject(DC_BRUSH).0 as isize))
    }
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
                p.name_field(NAME);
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
        }
        p.actions(&actions);
        if detail {
            p.note(p.text(IDC_FRESHNESS));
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
}
