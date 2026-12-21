//! Device workspace, automation, application settings and support for the taskbar widget.
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::i18n::{tr, trf};
use crate::util;

mod device_page;
mod dialog;
mod inline_edit;
mod name_tooltip;
mod pane;
mod surface;
mod widget_custom;

const CLASS: PCWSTR = w!("BatteryHub.MainWindow");
const SETTINGS_KEY: &str = crate::install::TASKBAR.settings_key;
/// Posted by the update-check worker with the result text.
const WM_UPDATE_RESULT: u32 = WM_APP + 40;

// Sections (nav).
const SEC_OVERVIEW: i32 = 1;
const SEC_RULES: i32 = 2;
const SEC_SETTINGS: i32 = 3;
const SEC_UPDATE: i32 = 4;
const SEC_HELP: i32 = 5;
const TRANSITION_TIMER: usize = 0x4248;
// Settings sub-tabs.
const STAB_APP: i32 = 10;
const STAB_WIDGET: i32 = 11;
// Overview.
const IDC_BACK: i32 = 107;
const IDC_CHECK_AGAIN: i32 = 108;
const IDC_BACK_HELP: i32 = 109;
const IDC_REFRESH: i32 = 101;
const IDC_CONNECTION: i32 = 102;
const IDC_ORDER: i32 = 103;
const IDC_OPEN_DEVICE: i32 = 104;
const IDC_FRESHNESS: i32 = 105;
// Rules.
const IDC_RULES_ENABLED: i32 = 110;
const IDC_RULES_EDIT: i32 = 111;
const IDC_RULES_PAUSE: i32 = 112;
const IDC_RULES_ACTIVE: i32 = 114;
const TAB_PRESET_RULES: i32 = 172;
const TAB_CHARGE_RULE: i32 = 173;
const IDC_CHARGE_RULE_ENABLED: i32 = 174;
const IDC_CHARGE_RULE_SLEEP: i32 = 176;
const IDC_CHARGE_RULE_HIBERNATE: i32 = 177;
const IDC_CHARGE_RULE_STATUS: i32 = 178;
const IDC_CHARGE_RULE_HIBERNATE_NOTE: i32 = 179;
// Settings - application.
const IDC_THEME: i32 = 120;
const IDC_LANGUAGE: i32 = 121;
const IDC_AUTOSTART: i32 = 122;
const IDC_KEEP_MENU: i32 = 123;
const IDC_INTERVAL: i32 = 124;
const IDC_REFRESH_ON_CHANGE: i32 = 125;
const IDC_EXPERIMENTAL: i32 = 126;
const IDC_EXPORT_SETTINGS: i32 = 127;
const IDC_IMPORT_SETTINGS: i32 = 128;
const IDC_ABOUT: i32 = 129;
// Settings - widget.
const IDC_WIDGET_MODE: i32 = 130;
const IDC_SHOW_EMPTY: i32 = 131;
const IDC_MIRROR: i32 = 132;
const IDC_LOCK_ORDER: i32 = 133;
const IDC_BACKDROP: i32 = 134;
const IDC_STACKED: i32 = 135;
const IDC_RING: i32 = 136;
const IDC_CHARGE_ANIM: i32 = 137;
const IDC_CONN_ICONS: i32 = 138;
const IDC_WIDGET_SIZE: i32 = 139;
const IDC_WIDGET_SPACING: i32 = 151;
// Update.
const IDC_CUR_VERSION: i32 = 140;
const IDC_SOURCE: i32 = 141;
const IDC_CHECK: i32 = 142;
const IDC_AUTO_CHECK: i32 = 143;
const IDC_SILENT: i32 = 144;
const IDC_FROM_FILE: i32 = 145;
const IDC_UPDATE_STATUS: i32 = 146;
const IDC_UPDATE_NOTE: i32 = 147;
const IDC_APPEARANCE: i32 = 150;
// Compact tray: commands moved from the old cascades onto the layout's pages.
const IDC_SEARCH: i32 = 106; // Overview: search devices (distinct from refresh charge)
const IDC_LANG_NEW: i32 = 160;
const IDC_LANG_FOLDER: i32 = 161;
const IDC_VERSIONS: i32 = 162;
const IDC_PLACEMENT: i32 = 163;
const IDC_DSX: i32 = 164;
// Device order dialog.
const IDC_ORD_LIST: i32 = 200;
const IDC_ORD_UP: i32 = 201;
const IDC_ORD_DOWN: i32 = 202;
const IDC_ORD_LOCK: i32 = 203;
const IDC_ORD_CLOSE: i32 = 204;
// Widget placement dialog.
const IDC_PL_POS: i32 = 210;
const IDC_PL_LEFT: i32 = 211;
const IDC_PL_RIGHT: i32 = 212;
const IDC_PL_UP: i32 = 213;
const IDC_PL_DOWN: i32 = 214;
const IDC_PL_MON: i32 = 215;
const IDC_PL_CLOSE: i32 = 216;
// Versions dialog.
const IDC_VER_LIST: i32 = 230;
const IDC_VER_CLOSE: i32 = 232;
const IDC_ADVANCED: i32 = 170;
const IDC_ABOUT_GROUP: i32 = 171;

const INTERVALS: [u32; 5] = [1, 5, 15, 30, 60];

#[derive(Default)]
struct State {
    wnd: HWND,
    dpi: u32,
    section: i32,
    pane_title: Option<String>,
    pane_docked: bool,
    animate: bool,
    transition_start: Option<std::time::Instant>,
    device_page: Option<device_page::DevicePage>,
    stab: i32,
    appearance_open: bool,
    dark: bool,
    devices: Vec<crate::device::DeviceStatus>,
    charge_rule_tab: bool,
    charge_rule_devices: Vec<ChargeRuleDevice>,
    charge_sleep_state: crate::charge_sleep::State,
    text: HashMap<i32, String>,
    checks: HashSet<i32>,
    disabled: HashSet<i32>,
    choices: HashMap<i32, surface::Choice>,
    interaction: surface::Interaction,
    advanced_open: bool,
    about_open: bool,
    widget_custom: Option<widget_custom::Setting>,
}

struct ChargeRuleDevice {
    key: String,
    title: String,
    checked: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    /// Set by the running widget: re-read the devices now.
    static REFRESH_HOOK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    /// Set by the running widget: open the N9 preset/game editor in process.
    static EDITOR_HOOK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    static DEVICE_ACTION_HOOK: RefCell<Option<Box<dyn Fn(&str, crate::settings::DeviceAction)>>> = const { RefCell::new(None) };
    /// Set by the running widget: apply automation on/off live (one source of truth with the tray).
    static AUTO_HOOK: RefCell<Option<Box<dyn Fn(bool)>>> = const { RefCell::new(None) };
    /// Set by the running widget: apply the manual pause live.
    static PAUSE_HOOK: RefCell<Option<Box<dyn Fn(bool)>>> = const { RefCell::new(None) };
    /// Set by the running widget: (automation on, paused, active rule name) from the live state.
    static RULES_STATE_HOOK: RefCell<Option<Box<dyn Fn() -> (bool, bool, Option<String>)>>> = const { RefCell::new(None) };
    static CHARGE_SLEEP_HOOK: RefCell<Option<Box<dyn Fn(crate::charge_sleep::Rule)>>> = const { RefCell::new(None) };
    /// Set by the running widget: re-read the saved device order / lock and repaint the strip.
    static ORDER_HOOK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    /// The order dialog's working list of device keys.
    static ORDER_KEYS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Set by the running widget: search / re-enumerate devices (distinct from refresh charge).
    static SEARCH_HOOK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    /// Set by the running widget: re-read widget settings and repaint after a placement change.
    static SETTINGS_HOOK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    /// Set by the running widget: the monitor choices (value, label) for the placement dialog.
    static MONITORS_HOOK: RefCell<Option<Box<dyn Fn() -> Vec<(String, String)>>>> = const { RefCell::new(None) };
    static BACKUP_HOOK: RefCell<Option<Box<dyn Fn(HWND, bool)>>> = const { RefCell::new(None) };
}

pub fn set_backup_hook(f: impl Fn(HWND, bool) + 'static) {
    BACKUP_HOOK.with(|hook| *hook.borrow_mut() = Some(Box::new(f)));
}

/// Lets the order dialog apply a new order / lock to the running widget.
pub fn set_order_hook(f: impl Fn() + 'static) {
    ORDER_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

/// Lets the Overview search devices (re-enumerate), separate from refreshing charge.
pub fn set_search_hook(f: impl Fn() + 'static) {
    SEARCH_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

/// Lets the placement dialog apply a change to the running widget (re-read settings + repaint).
pub fn set_settings_hook(f: impl Fn() + 'static) {
    SETTINGS_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

/// Supplies the monitor choices (value, label) for the placement dialog.
pub fn set_monitors_hook(f: impl Fn() -> Vec<(String, String)> + 'static) {
    MONITORS_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

fn apply_settings() {
    SETTINGS_HOOK.with(|h| {
        if let Some(f) = h.borrow().as_ref() {
            f();
        }
    });
}

/// Lets the Overview "Refresh" button ask the widget to re-read the devices.
pub fn set_refresh_hook(f: impl Fn() + 'static) {
    REFRESH_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

/// Lets the Rules section open the preset/game editor on the widget's UI thread.
pub fn set_editor_hook(f: impl Fn() + 'static) {
    EDITOR_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

pub fn set_device_action_hook(f: impl Fn(&str, crate::settings::DeviceAction) + 'static) {
    DEVICE_ACTION_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

pub fn open_responsive_pane(
    title: String,
    height_for_width: impl Fn(i32, u32) -> i32 + 'static,
    can_leave: Option<fn() -> bool>,
    create: impl FnOnce(HWND) -> Option<HWND>,
) {
    pane::open(title, false, height_for_width, can_leave, create, None);
}

/// Mounts an editor below the current workspace heading, keeping navigation visible.
pub fn open_workspace_pane(
    title: String,
    height_for_width: impl Fn(i32, u32) -> i32 + 'static,
    can_leave: Option<fn() -> bool>,
    create: impl FnOnce(HWND) -> Option<HWND>,
) {
    pane::open(title, true, height_for_width, can_leave, create, None);
}

/// Mounts a workspace editor with a separate footer fixed below its scroll viewport.
pub fn open_workspace_pane_with_footer(
    title: String,
    height_for_width: impl Fn(i32, u32) -> i32 + 'static,
    can_leave: Option<fn() -> bool>,
    create: impl FnOnce(HWND) -> Option<HWND>,
    footer_height: i32,
    create_footer: fn(HWND) -> Option<HWND>,
) {
    pane::open(title, true, height_for_width, can_leave, create, Some((footer_height, create_footer)));
}

pub fn refresh_pane_layout() {
    pane::layout();
}

pub fn reveal_pane_rect(rect: crate::gui::BoxRect) {
    pane::reveal(rect);
}

pub fn pre_translate(msg: &MSG) -> bool {
    if pane::pre_translate(msg) {
        return true;
    }
    inline_edit::pre_translate(msg)
}

pub fn close_pane() -> bool {
    let device_tab = STATE.with(|s| {
        let s = s.borrow();
        s.pane_docked && s.section == SEC_OVERVIEW
    });
    if !pane::close() {
        return false;
    }
    if device_tab {
        STATE.with(|s| {
            if let Some(page) = s.borrow_mut().device_page.as_mut() {
                page.tab = device_page::Tab::Charge;
            }
        });
        repaint(wnd());
    }
    true
}

pub fn show_diagnostics() {
    crate::report_window::show_in_settings();
}

pub fn launch_dsx(owner: HWND) {
    device_page::launch_dsx(owner);
}

pub fn rename_device(device: crate::device::DeviceStatus) {
    if device_page::show(device, device_page::Tab::Parameters) {
        device_page::start_rename();
    }
}

pub fn show_device(device: crate::device::DeviceStatus, parameters: bool) {
    device_page::show(device, if parameters { device_page::Tab::Parameters } else { device_page::Tab::Charge });
}

/// Selects the device and prepares its History area for the embedded dashboard.
pub fn show_device_history(device: crate::device::DeviceStatus) -> bool {
    device_page::show(device, device_page::Tab::History)
}

/// Selects the headset and prepares its Sound area for the embedded editor.
pub fn show_device_sound(device: crate::device::DeviceStatus) -> bool {
    let showing = STATE.with(|slot| {
        let s = slot.borrow();
        s.section == SEC_OVERVIEW && s.pane_docked && s.device_page.as_ref().is_some_and(|p| p.device.key == device.key && p.tab == device_page::Tab::Sound)
    });
    showing || device_page::show(device, device_page::Tab::Sound)
}

/// The history panel explicitly deleted this device and its stored readings.
pub fn forget_selected_device(key: &str) {
    if !close_pane() {
        return;
    }
    STATE.with(|slot| {
        let mut s = slot.borrow_mut();
        if s.device_page.as_ref().is_some_and(|p| p.device.key == key) {
            s.device_page = s.devices.first().cloned().map(|d| device_page::DevicePage::new(d, false));
            s.interaction.reset_page();
        }
    });
    repaint(wnd());
}

/// Lets the Rules section switch the automation live, through the widget's own rule state.
pub fn set_auto_hook(f: impl Fn(bool) + 'static) {
    AUTO_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

/// Lets the Rules section pause/resume the automation live.
pub fn set_pause_hook(f: impl Fn(bool) + 'static) {
    PAUSE_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

/// Lets the Rules section read the live automation state (on, paused, active rule).
pub fn set_rules_state_hook(f: impl Fn() -> (bool, bool, Option<String>) + 'static) {
    RULES_STATE_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

pub fn set_charge_sleep_hook(f: impl Fn(crate::charge_sleep::Rule) + 'static) {
    CHARGE_SLEEP_HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

pub fn set_charge_sleep_state(status: crate::charge_sleep::State) {
    let repaint_rule = STATE.with(|slot| {
        let mut state = slot.borrow_mut();
        let changed = state.charge_sleep_state != status;
        state.charge_sleep_state = status;
        changed && state.section == SEC_RULES && state.charge_rule_tab
    });
    if repaint_rule {
        refresh_charge_rule();
        repaint(wnd());
    }
}

fn wnd() -> HWND {
    STATE.with(|s| s.borrow().wnd)
}
fn send(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendMessageW(h, msg, Some(WPARAM(wp)), Some(LPARAM(lp))).0 }
}
fn set_text(id: i32, text: &str) {
    STATE.with(|state| state.borrow_mut().text.insert(id, text.to_owned()));
}
fn enable(id: i32, on: bool) {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        if on {
            state.disabled.remove(&id);
        } else {
            state.disabled.insert(id);
        }
    });
}
fn scale(v: i32, dpi: u32) -> i32 {
    v * dpi as i32 / 96
}
fn checked(id: i32) -> bool {
    STATE.with(|state| state.borrow().checks.contains(&id))
}
fn set_checked(id: i32, on: bool) {
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        if on {
            state.checks.insert(id);
        } else {
            state.checks.remove(&id);
        }
    });
}
fn repaint(h: HWND) {
    surface::invalidate_layout();
    if !h.is_invalid() {
        if inline_edit::field().is_some() {
            surface::sync_edit(h);
        }
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
    }
}

fn dword(name: &str) -> Option<u32> {
    util::reg_get_dword(SETTINGS_KEY, name)
}
fn set_dword(name: &str, v: u32) {
    util::reg_set_dword(SETTINGS_KEY, name, v);
}

/// A snapshot supplied by the existing widget update, in display order.
pub fn set_devices(devices: Vec<crate::device::DeviceStatus>) {
    let (overview, charge_rule) = STATE.with(|slot| {
        let mut s = slot.borrow_mut();
        let changed = s.devices.len() != devices.len() || s.devices.iter().zip(&devices).any(|(old, new)| !device_page::same_reading(old, new));
        let charge_rule = s.section == SEC_RULES
            && s.charge_rule_tab
            && (changed
                || s.devices.iter().zip(&devices).any(|(old, new)| {
                    old.charge_reported != new.charge_reported
                        || old.usb_charge_power != new.usb_charge_power
                        || old.verified_id != new.verified_id
                        || crate::charge_sleep::Charge::from_reading(old) != crate::charge_sleep::Charge::from_reading(new)
                }));
        if s.devices.len() != devices.len() || s.devices.iter().zip(&devices).any(|(old, new)| old.key != new.key) {
            s.interaction.reset_device_inputs();
        }
        if let Some(page) = s.device_page.as_mut() {
            if let Some(device) = devices.iter().find(|d| d.key == page.device.key) {
                page.device = device.clone();
            } else {
                page.device.connected = false;
            }
        } else if let Some(first) = devices.first() {
            s.device_page = Some(device_page::DevicePage::new(first.clone(), false));
        }
        s.devices = devices;
        (changed && s.section == SEC_OVERVIEW, charge_rule)
    });
    if charge_rule {
        refresh_charge_rule();
    }
    if overview || charge_rule {
        repaint(wnd());
    }
}

/// Clears the manual refresh status once the existing poll returns, even if readings are unchanged.
pub fn device_check_finished() {
    if STATE.with(|slot| slot.borrow_mut().text.remove(&IDC_FRESHNESS).is_some()) {
        repaint(wnd());
    }
}

pub fn is_open() -> bool {
    !wnd().is_invalid()
}

/// Opens the main window at a section (SEC_*), or brings it to the front.
pub fn show(section: i32) {
    show_window(section, true);
}

pub fn show_widget_settings() {
    show_window(SEC_SETTINGS, false);
    let h = wnd();
    if !h.is_invalid() {
        unsafe { SendMessageW(h, WM_COMMAND, Some(WPARAM(STAB_WIDGET as usize)), None) };
    }
}

pub fn ensure_open() {
    show_window(SEC_OVERVIEW, false);
}

const DEFAULT_CLIENT_WIDTH: i32 = 744;
const DEFAULT_CLIENT_HEIGHT: i32 = 620;
const MIN_CLIENT_WIDTH: i32 = 704;
const MIN_CLIENT_HEIGHT: i32 = 396;
const FRAME_STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPEDWINDOW.0 | WS_CLIPCHILDREN.0);

fn frame_for_client(width: i32, height: i32, dpi: u32) -> RECT {
    let mut rect = RECT { left: 0, top: 0, right: scale(width, dpi), bottom: scale(height, dpi) };
    let _ = unsafe { AdjustWindowRectExForDpi(&mut rect, FRAME_STYLE, false, WINDOW_EX_STYLE(0), dpi) };
    rect
}

fn show_window(section: i32, navigate: bool) {
    unsafe {
        let open = wnd();
        if !open.is_invalid() {
            if navigate {
                switch_section(section);
            }
            let _ = ShowWindow(open, if IsIconic(open).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(open);
            return;
        }
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        thread_local!(static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
        if !REGISTERED.with(|r| r.replace(true)) {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: hinst.into(),
                hIcon: LoadIconW(Some(hinst.into()), PCWSTR(std::ptr::without_provenance(1))).unwrap_or_default(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let rc = frame_for_client(DEFAULT_CLIENT_WIDTH, DEFAULT_CLIENT_HEIGHT, dx);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let work = mi.rcWork;
        let w = (rc.right - rc.left).min(work.right - work.left);
        let h = (rc.bottom - rc.top).min(work.bottom - work.top);
        let x = work.left + (work.right - work.left - w) / 2;
        let y = work.top + (work.bottom - work.top - h) / 2;
        STATE.with(|s| s.borrow_mut().section = section);
        if let Ok(h) = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, w!("BatteryHub"), FRAME_STYLE, x, y, w, h, None, None, Some(hinst.into()), None) {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = SetForegroundWindow(h);
        }
    }
}

fn fill_choices() {
    let themes = vec![tr("Like Windows"), tr("Dark"), tr("Light")];
    let theme = match crate::ui::ThemeMode::current() {
        crate::ui::ThemeMode::Windows => 0,
        crate::ui::ThemeMode::Dark => 1,
        crate::ui::ThemeMode::Light => 2,
    };
    let current = util::reg_get_string(SETTINGS_KEY, "Language").unwrap_or_default();
    let languages = crate::i18n::available();
    let language = languages.iter().position(|(code, _)| code.eq_ignore_ascii_case(&current)).map_or(0, |idx| idx + 1);
    let mut language_names = vec![tr("Like Windows")];
    language_names.extend(languages.into_iter().map(|(_, label)| label));
    let intervals = INTERVALS.iter().map(|m| if *m < 60 { trf("{n} min", &[("n", &m.to_string())]) } else { tr("1 hour") }).collect();
    let interval = dword("RefreshMinutes").unwrap_or(1);
    let mode = usize::from(dword("NotificationIcons").unwrap_or(0) != 0);
    STATE.with(|state| {
        state.borrow_mut().choices = HashMap::from([
            (IDC_THEME, surface::Choice { labels: themes, selected: theme }),
            (IDC_LANGUAGE, surface::Choice { labels: language_names, selected: language }),
            (IDC_INTERVAL, surface::Choice { labels: intervals, selected: INTERVALS.iter().position(|&m| m == interval).unwrap_or(0) }),
            (IDC_WIDGET_MODE, surface::Choice { labels: vec![tr("Taskbar widget"), tr("Notification-area icons")], selected: mode }),
        ]);
    });
    widget_custom::fill();
}

fn selected(id: i32) -> usize {
    STATE.with(|state| state.borrow().choices.get(&id).map_or(0, |c| c.selected))
}

fn autostart_name() -> &'static str {
    crate::install::TASKBAR.run_value.unwrap_or("BatteryHub Taskbar")
}

fn load_settings() {
    set_checked(IDC_AUTOSTART, crate::ui::autostart_enabled(autostart_name()));
    set_checked(IDC_KEEP_MENU, dword("KeepMenuOpen").unwrap_or(1) != 0);
    set_checked(IDC_REFRESH_ON_CHANGE, dword("RefreshOnDeviceChange").unwrap_or(1) != 0);
    set_checked(IDC_EXPERIMENTAL, dword("ShowExperimentalEq").unwrap_or(0) != 0);
    set_checked(IDC_DSX, dword("UseDsxStatus").is_none_or(|v| v != 0));
    set_checked(IDC_SHOW_EMPTY, dword("HideWhenEmpty").unwrap_or(0) == 0);
    set_checked(IDC_MIRROR, dword("MirrorWidgets").is_none_or(|v| v != 0));
    set_checked(IDC_LOCK_ORDER, dword("LockDeviceOrder").unwrap_or(0) != 0);
    set_checked(IDC_BACKDROP, dword("WidgetBackground").unwrap_or(0) != 0);
    set_checked(IDC_STACKED, dword("CompactWidget").unwrap_or(0) != 0);
    set_checked(IDC_RING, dword("WidgetStyle").unwrap_or(0) == 1);
    set_checked(IDC_CHARGE_ANIM, dword("ChargingAnimation").unwrap_or(0) != 0);
    set_checked(IDC_CONN_ICONS, dword("ConnectionIcons").unwrap_or(0) != 0);
    let local = crate::update::source_repo().is_none();
    set_checked(IDC_AUTO_CHECK, dword("AutoCheckUpdates").unwrap_or(0) != 0);
    set_checked(IDC_SILENT, dword("SilentUpdates").unwrap_or(0) != 0);
    enable(IDC_AUTO_CHECK, !local);
    enable(IDC_SILENT, !local);
    let note = if local { tr("Automatic check and silent install are unavailable for local packages.") } else { String::new() };
    set_text(IDC_UPDATE_NOTE, &note);
    set_text(IDC_CUR_VERSION, &crate::install::version_label());
    let source = if local { tr("Local file") } else { crate::update::source_repo().unwrap_or("").to_string() };
    set_text(IDC_SOURCE, &source);
    set_text(IDC_ABOUT, &format!("BatteryHub {} · GPL-3.0-or-later · ferloom / krisgfx9", crate::install::VERSION));
    let icons = dword("NotificationIcons").unwrap_or(0) != 0;
    for id in [IDC_MIRROR, IDC_LOCK_ORDER, IDC_BACKDROP, IDC_STACKED, IDC_RING, IDC_CHARGE_ANIM, IDC_CONN_ICONS] {
        enable(id, !icons);
    }
}

fn open_automation() {
    EDITOR_HOOK.with(|h| {
        if let Some(f) = h.borrow().as_ref() {
            f();
        }
    });
}

fn switch_section(section: i32) {
    let changed = STATE.with(|s| s.borrow().section != section);
    if !changed && STATE.with(|s| s.borrow().pane_docked) {
        return;
    }
    if !pane::close() {
        return;
    }
    clear_inputs();
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.section = section;
        if changed {
            state.interaction.reset_page();
        }
        if let Some(page) = &mut state.device_page {
            page.clear_draft();
        }
    });
    if section == SEC_SETTINGS {
        fill_choices();
    }
    if section == SEC_SETTINGS || section == SEC_UPDATE {
        load_settings();
    }
    if section == SEC_RULES {
        refresh_rules();
        if STATE.with(|s| s.borrow().charge_rule_tab) {
            refresh_charge_rule();
        } else {
            open_automation();
        }
    } else if section == SEC_OVERVIEW {
        let selected = STATE.with(|s| s.borrow().device_page.as_ref().map(|p| (p.device.key.clone(), p.tab)));
        if let Some((key, device_page::Tab::History)) = selected {
            if !crate::settings::battery_only(SETTINGS_KEY, &key) {
                device_page::device_action(&key, crate::settings::DeviceAction::Dashboard(1));
            }
        } else if let Some((key, device_page::Tab::Sound)) = selected {
            device_page::device_action(&key, crate::settings::DeviceAction::Equalizer);
        }
    }
    if changed {
        transition(wnd());
    }
    repaint(wnd());
}

fn clear_inputs() {
    widget_custom::clear();
    inline_edit::close();
}

fn transition(h: HWND) {
    if !h.is_invalid()
        && STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.transition_start = s.animate.then(std::time::Instant::now);
            s.transition_start.is_some()
        })
    {
        unsafe { SetTimer(Some(h), TRANSITION_TIMER, 16, None) };
    }
}

/// The Rules section reads the live rule state (not a separate registry value), so the tray, the
/// editor and this window always show and change the same automation.
fn refresh_rules() {
    let state = RULES_STATE_HOOK.with(|h| h.borrow().as_ref().map(|f| f()));
    let (auto, paused, active) = state.unwrap_or((false, dword("N9AutomationPaused").unwrap_or(0) != 0, None));
    set_checked(IDC_RULES_ENABLED, auto);
    set_checked(IDC_RULES_PAUSE, paused);
    let line = match active {
        Some(name) => trf("Active rule: {name}", &[("name", &name)]),
        None => tr("No active rule"),
    };
    set_text(IDC_RULES_ACTIVE, &line);
}

fn switch_automation_tab(charging: bool) {
    if STATE.with(|s| s.borrow().charge_rule_tab == charging) || !pane::close() {
        return;
    }
    STATE.with(|slot| {
        let mut state = slot.borrow_mut();
        state.charge_rule_tab = charging;
        state.interaction.reset_page();
    });
    if charging {
        refresh_charge_rule();
    } else {
        open_automation();
    }
    transition(wnd());
}

fn refresh_charge_rule() {
    use crate::charge_sleep::{Rule, State as RuleState, TIMER_MINUTES};
    let rule = Rule::load();
    let minutes: Vec<String> = TIMER_MINUTES.iter().map(|m| trf("{n} min", &[("n", &m.to_string())])).collect();
    STATE.with(|slot| {
        let mut state = slot.borrow_mut();
        let rows = charge_device_rows(&state.devices, &rule);
        if !state.charge_rule_devices.iter().map(|d| &d.key).eq(rows.iter().map(|d| &d.key)) {
            state.interaction.reset_device_inputs();
        }
        state.charge_rule_devices = rows;
        let status = match state.charge_sleep_state {
            RuleState::PowerError => tr("Could not change the Windows power timers. BatteryHub will retry any pending restoration."),
            RuleState::Active => tr("Active. Timer changes apply the next time charging starts."),
            _ if state.charge_rule_devices.is_empty() => tr("BatteryHub: no devices found"),
            _ if rule.devices.is_empty() => tr("Select one or more devices."),
            _ if !rule.enabled => String::new(),
            RuleState::WaitForNewCharge => tr("Waiting for a new charging session."),
            _ if !selected_charge_confirmed(&state.devices, &rule) => tr("Waiting for charging data."),
            _ => tr("Waiting for charging to begin."),
        };
        state.choices.insert(
            IDC_CHARGE_RULE_SLEEP,
            surface::Choice { labels: minutes.clone(), selected: TIMER_MINUTES.iter().position(|v| *v == rule.sleep).unwrap_or(3) },
        );
        let mut hibernate = vec![tr("Keep Windows timer"), tr("Never")];
        hibernate.extend(minutes);
        state.choices.insert(
            IDC_CHARGE_RULE_HIBERNATE,
            surface::Choice {
                labels: hibernate,
                selected: match rule.hibernate {
                    None => 0,
                    Some(0) => 1,
                    Some(m) => TIMER_MINUTES.iter().position(|v| *v == m).map_or(0, |i| i + 2),
                },
            },
        );
        state.text.insert(IDC_CHARGE_RULE_STATUS, status);
        let hibernate_disabled = rule.hibernate.is_some() && !crate::charge_sleep::hibernation_enabled();
        state.text.insert(
            IDC_CHARGE_RULE_HIBERNATE_NOTE,
            if hibernate_disabled { tr("Hibernation is off or unavailable in Windows. The timer is saved for when it is available.") } else { String::new() },
        );
    });
    set_checked(IDC_CHARGE_RULE_ENABLED, rule.enabled);
    // The master switch is always available, even with an empty selection; it is kept separately
    // from the device list and an enabled rule with no choice simply waits for one.
    enable(IDC_CHARGE_RULE_ENABLED, true);
}

/// Whether any selected device currently gives a trustworthy charge status (not just a percent).
/// Used to tell "waiting for charging data" apart from "waiting for charging to begin".
fn selected_charge_confirmed(live: &[crate::device::DeviceStatus], rule: &crate::charge_sleep::Rule) -> bool {
    use crate::charge_sleep::Charge;
    let merged = crate::settings::merged_targets(SETTINGS_KEY);
    let ids = crate::ps_id::load();
    let anchors = crate::charge_sleep::anchors_load();
    live.iter()
        .filter(|d| rule.devices.iter().any(|s| crate::charge_sleep::matches_device(&merged, live, &ids, &anchors, &d.key, s)))
        .any(|d| matches!(Charge::from_reading(d), Charge::OnBattery | Charge::Charging | Charge::Full | Charge::ChargingWithoutLevel))
}

fn charge_device_rows(live: &[crate::device::DeviceStatus], rule: &crate::charge_sleep::Rule) -> Vec<ChargeRuleDevice> {
    let merged = crate::settings::merged_targets(SETTINGS_KEY);
    let ids = crate::ps_id::load();
    let anchors = crate::charge_sleep::anchors_load();
    let selected_here = |key: &str| rule.devices.iter().any(|s| crate::charge_sleep::matches_device(&merged, live, &ids, &anchors, key, s));
    let mut rows: Vec<_> = live
        .iter()
        .filter(|d| !d.key.starts_with("demo:"))
        .map(|d| {
            let available = d.charge_reported || d.usb_charge_power == Some(true);
            let reason = if !d.connected {
                Some(tr("disconnected"))
            } else if d.asleep {
                Some(tr("asleep"))
            } else if !available {
                Some(tr("Charging status unavailable"))
            } else if d.usb_charge_power == Some(true) && crate::charge_sleep::Charge::from_reading(d) == crate::charge_sleep::Charge::ChargingWithoutLevel {
                Some(tr("charging"))
            } else {
                None
            };
            let title = reason.map_or_else(|| d.name.clone(), |reason| format!("{} · {reason}", d.name));
            ChargeRuleDevice { key: d.key.clone(), title, checked: selected_here(&d.key) }
        })
        .collect();
    // A saved key whose controller is live under another source key is already marked there:
    // no second, stale offline row for the same physical device.
    let offline: Vec<_> =
        rule.devices.iter().filter(|key| !rows.iter().any(|row| crate::charge_sleep::matches_device(&merged, live, &ids, &anchors, &row.key, key))).collect();
    if !offline.is_empty() {
        let known: HashMap<_, _> = crate::settings::known(SETTINGS_KEY).into_iter().collect();
        rows.extend(offline.into_iter().map(|key| {
            let title = known
                .get(key)
                .and_then(|line| crate::dashboard::decode_status(line))
                .map_or_else(|| tr("Selected device is offline"), |(d, _)| format!("{} · {}", d.name, tr("disconnected")));
            ChargeRuleDevice { key: key.clone(), title, checked: true }
        }));
    }
    rows
}

/// The saved keys that name one device: its own key and every equivalent one (the same
/// controller under another source). Pure: unit-tested through the widget's row mechanism.
fn charge_selection_of(
    live: &[crate::device::DeviceStatus],
    merged: &HashMap<String, String>,
    ids: &[(String, String)],
    anchors: &[(String, String)],
    devices: &BTreeSet<String>,
    key: &str,
) -> Vec<String> {
    devices.iter().filter(|s| crate::charge_sleep::matches_device(merged, live, ids, anchors, key, s)).cloned().collect()
}

fn toggle_charge_device(index: usize) {
    let Some((key, checked)) = STATE.with(|s| s.borrow().charge_rule_devices.get(index).map(|d| (d.key.clone(), d.checked))) else { return };
    let mut rule = crate::charge_sleep::Rule::load();
    // Any real device can be selected, even one that only reports a percent: selection and applying
    // timers are independent. Removing the last device keeps the rule enabled (it waits for a new
    // choice) and the session restores the original timers right away. Unchecking removes this
    // device's whole selection, including the equivalent keys of its other sources.
    if checked {
        let live = STATE.with(|s| s.borrow().devices.clone());
        let merged = crate::settings::merged_targets(SETTINGS_KEY);
        let ids = crate::ps_id::load();
        let anchors = crate::charge_sleep::anchors_load();
        let remove = charge_selection_of(&live, &merged, &ids, &anchors, &rule.devices, &key);
        rule.devices.retain(|s| !remove.contains(s));
        crate::charge_sleep::anchors_forget(&remove);
    } else {
        // Bind the choice to the controller confirmed right now; polling never rewrites this anchor.
        // An unverified choice stores nothing and keeps the original key-only semantics.
        let verified = STATE.with(|s| s.borrow().devices.iter().find(|d| d.key == key).and_then(|d| d.verified_id.clone()));
        if let Some(id) = verified {
            crate::charge_sleep::anchor_remember(&key, &id);
        }
        rule.devices.insert(key);
    }
    store_charge_rule(rule);
    repaint(wnd());
}

fn save_charge_rule(id: i32) {
    use crate::charge_sleep::{Rule, TIMER_MINUTES};
    let mut rule = Rule::load();
    match id {
        IDC_CHARGE_RULE_ENABLED => rule.enabled = checked(id),
        IDC_CHARGE_RULE_SLEEP => {
            if let Some(minutes) = TIMER_MINUTES.get(selected(id)) {
                rule.sleep = *minutes;
            }
        }
        IDC_CHARGE_RULE_HIBERNATE => {
            rule.hibernate = match selected(id) {
                0 => None,
                1 => Some(0),
                i => TIMER_MINUTES.get(i - 2).copied(),
            }
        }
        _ => return,
    }
    store_charge_rule(rule);
}

fn store_charge_rule(rule: crate::charge_sleep::Rule) {
    if rule.save() {
        CHARGE_SLEEP_HOOK.with(|h| {
            if let Some(f) = h.borrow().as_ref() {
                f(rule);
            }
        });
        refresh_charge_rule();
    } else {
        refresh_charge_rule();
        set_text(IDC_CHARGE_RULE_STATUS, &tr("Could not save the charging rule."));
    }
}

fn apply_theme(h: HWND) {
    let theme = crate::gui::Theme::workspace_current();
    let mut enabled = windows::core::BOOL(0);
    let animate = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&mut enabled as *mut windows::core::BOOL).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
            .is_ok()
    } && enabled.as_bool();
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.dark = theme.dark;
        state.animate = animate;
        if !animate {
            state.transition_start = None;
        }
    });
    if !animate {
        let _ = unsafe { KillTimer(Some(h), TRANSITION_TIMER) };
    }
    crate::gui::style_frame(h, &theme);
    crate::ui::set_menu_theme(h, theme.dark);
    pane::theme_changed();
    repaint(h);
}

unsafe extern "system" fn proc_(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                let dpi = GetDpiForWindow(h);
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.wnd = h;
                    s.dpi = dpi;
                    s.stab = STAB_APP;
                    s.appearance_open = false;
                    s.advanced_open = false;
                    s.about_open = false;
                    s.interaction = surface::Interaction::default();
                });
                apply_theme(h);
                fill_choices();
                load_settings();
                let section = STATE.with(|s| s.borrow().section);
                switch_section(if section == 0 { SEC_OVERVIEW } else { section });
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wp.0 & 0xFFFF) as i32;
                let code = ((wp.0 >> 16) & 0xFFFF) as u32;
                match id {
                    SEC_OVERVIEW | SEC_RULES | SEC_SETTINGS | SEC_UPDATE | SEC_HELP => switch_section(id),
                    TAB_PRESET_RULES | TAB_CHARGE_RULE => switch_automation_tab(id == TAB_CHARGE_RULE),
                    IDC_CHARGE_RULE_ENABLED => save_charge_rule(id),
                    IDC_CHARGE_RULE_SLEEP | IDC_CHARGE_RULE_HIBERNATE if code == CBN_SELCHANGE => save_charge_rule(id),
                    STAB_APP | STAB_WIDGET => {
                        STATE.with(|s| {
                            let mut s = s.borrow_mut();
                            if s.stab != id {
                                s.stab = id;
                                s.interaction.reset_scroll();
                            }
                        });
                        switch_section(SEC_SETTINGS);
                    }
                    IDC_REFRESH | IDC_CHECK_AGAIN => {
                        REFRESH_HOOK.with(|h| {
                            if let Some(f) = h.borrow().as_ref() {
                                f();
                            }
                        });
                        set_text(IDC_FRESHNESS, &tr("Refresh requested; the widget re-reads the devices."));
                    }
                    IDC_BACK => {
                        if STATE.with(|s| s.borrow().pane_title.is_some()) {
                            close_pane();
                        } else {
                            switch_section(SEC_OVERVIEW);
                        }
                    }
                    IDC_BACK_HELP => switch_section(SEC_HELP),
                    IDC_CONNECTION => crate::report_window::show_in_settings(),
                    id if device_page::handles(id) => device_page::command(h, id),
                    IDC_OPEN_DEVICE => {
                        let first = STATE.with(|state| state.borrow().devices.first().map(|device| device.key.clone()));
                        if let Some(key) = first {
                            open_device(&key);
                        }
                    }
                    IDC_ORDER => open_order_dialog(),
                    IDC_SEARCH => {
                        SEARCH_HOOK.with(|hook| {
                            if let Some(f) = hook.borrow().as_ref() {
                                f();
                            }
                        });
                        set_text(IDC_FRESHNESS, &tr("Search requested; the widget re-enumerates devices."));
                    }
                    IDC_LANG_NEW => match crate::i18n::create_template() {
                        Ok(path) => {
                            let _ = std::process::Command::new("notepad.exe").arg(&path).spawn();
                            MessageBoxW(
                                Some(h),
                                &HSTRING::from(trf(
                                    "A new language file was created:\n{path}\n\nWrite the translation after the equals sign on each line, set @code and @name at the top, save it, then pick it in the Language list.",
                                    &[("path", &path.display().to_string())],
                                )),
                                w!("BatteryHub"),
                                MB_OK | MB_ICONINFORMATION,
                            );
                        }
                        Err(e) => {
                            MessageBoxW(
                                Some(h),
                                &HSTRING::from(trf("Could not create the language file:\n{error}", &[("error", &e.to_string())])),
                                w!("BatteryHub"),
                                MB_OK | MB_ICONWARNING,
                            );
                        }
                    },
                    IDC_LANG_FOLDER => {
                        let dir = crate::i18n::user_dir();
                        let _ = std::fs::create_dir_all(&dir);
                        let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
                    }
                    IDC_VERSIONS => open_versions_dialog(),
                    IDC_PLACEMENT => open_placement_dialog(),
                    IDC_RULES_ENABLED => {
                        let on = checked(IDC_RULES_ENABLED);
                        AUTO_HOOK.with(|h| {
                            if let Some(f) = h.borrow().as_ref() {
                                f(on);
                            }
                        });
                        refresh_rules();
                    }
                    IDC_RULES_PAUSE => {
                        let on = checked(IDC_RULES_PAUSE);
                        PAUSE_HOOK.with(|h| {
                            if let Some(f) = h.borrow().as_ref() {
                                f(on);
                            }
                        });
                        refresh_rules();
                    }
                    IDC_RULES_EDIT => open_automation(),
                    IDC_KEEP_MENU => set_dword("KeepMenuOpen", u32::from(checked(IDC_KEEP_MENU))),
                    IDC_REFRESH_ON_CHANGE => set_dword("RefreshOnDeviceChange", u32::from(checked(IDC_REFRESH_ON_CHANGE))),
                    IDC_EXPERIMENTAL => set_dword("ShowExperimentalEq", u32::from(checked(IDC_EXPERIMENTAL))),
                    IDC_DSX => set_dword("UseDsxStatus", u32::from(checked(IDC_DSX))),
                    IDC_SHOW_EMPTY => set_dword("HideWhenEmpty", u32::from(!checked(IDC_SHOW_EMPTY))),
                    IDC_MIRROR => set_dword("MirrorWidgets", u32::from(checked(IDC_MIRROR))),
                    IDC_LOCK_ORDER => set_dword("LockDeviceOrder", u32::from(checked(IDC_LOCK_ORDER))),
                    IDC_AUTOSTART => {
                        crate::ui::set_autostart(autostart_name(), checked(IDC_AUTOSTART));
                    }
                    IDC_THEME if code == CBN_SELCHANGE => {
                        let sel = selected(IDC_THEME);
                        let mode = match sel {
                            1 => crate::ui::ThemeMode::Dark,
                            2 => crate::ui::ThemeMode::Light,
                            _ => crate::ui::ThemeMode::Windows,
                        };
                        mode.save();
                        apply_theme(h);
                    }
                    IDC_LANGUAGE if code == CBN_SELCHANGE => {
                        let sel = selected(IDC_LANGUAGE);
                        let code = sel.checked_sub(1).and_then(|index| crate::i18n::available().get(index).map(|row| row.0.clone())).unwrap_or_default();
                        util::reg_set_string(SETTINGS_KEY, "Language", &code);
                        crate::i18n::set_language(&code);
                        fill_choices();
                        load_settings();
                        STATE.with(|state| state.borrow_mut().text.remove(&IDC_FRESHNESS));
                    }
                    IDC_INTERVAL if code == CBN_SELCHANGE => {
                        let sel = selected(IDC_INTERVAL);
                        if let Some(m) = INTERVALS.get(sel) {
                            set_dword("RefreshMinutes", *m);
                        }
                    }
                    IDC_WIDGET_MODE if code == CBN_SELCHANGE => {
                        widget_custom::clear();
                        let sel = selected(IDC_WIDGET_MODE);
                        set_dword("NotificationIcons", u32::from(sel == 1));
                        load_settings();
                    }
                    IDC_WIDGET_SIZE if code == CBN_SELCHANGE => {
                        widget_custom::choose(h, widget_custom::Setting::Size);
                    }
                    IDC_WIDGET_SPACING if code == CBN_SELCHANGE => {
                        widget_custom::choose(h, widget_custom::Setting::Spacing);
                    }
                    widget_custom::SAVE | widget_custom::CANCEL => widget_custom::finish(h, id == widget_custom::SAVE),
                    IDC_APPEARANCE => {
                        STATE.with(|s| {
                            let mut s = s.borrow_mut();
                            s.appearance_open = !s.appearance_open;
                        });
                        switch_section(SEC_SETTINGS);
                    }
                    IDC_BACKDROP | IDC_STACKED | IDC_RING | IDC_CHARGE_ANIM | IDC_CONN_ICONS => {
                        set_dword(
                            match id {
                                IDC_BACKDROP => "WidgetBackground",
                                IDC_STACKED => "CompactWidget",
                                IDC_RING => "WidgetStyle",
                                IDC_CHARGE_ANIM => "ChargingAnimation",
                                _ => "ConnectionIcons",
                            },
                            u32::from(checked(id)),
                        );
                    }
                    IDC_CHECK => check_update(h),
                    IDC_FROM_FILE => update_from_file(h),
                    IDC_AUTO_CHECK => set_dword("AutoCheckUpdates", u32::from(checked(IDC_AUTO_CHECK))),
                    IDC_SILENT => set_dword("SilentUpdates", u32::from(checked(IDC_SILENT))),
                    IDC_ADVANCED | IDC_ABOUT_GROUP => STATE.with(|state| {
                        let mut state = state.borrow_mut();
                        let expanded = if id == IDC_ADVANCED { &mut state.advanced_open } else { &mut state.about_open };
                        *expanded = !*expanded;
                    }),
                    IDC_EXPORT_SETTINGS | IDC_IMPORT_SETTINGS => {
                        BACKUP_HOOK.with(|hook| {
                            if let Some(hook) = hook.borrow().as_ref() {
                                hook(h, id == IDC_EXPORT_SETTINGS);
                            }
                        });
                        fill_choices();
                        load_settings();
                    }
                    _ => {}
                }
                if matches!(
                    id,
                    IDC_THEME
                        | IDC_LANGUAGE
                        | IDC_INTERVAL
                        | IDC_REFRESH_ON_CHANGE
                        | IDC_WIDGET_MODE
                        | IDC_SHOW_EMPTY
                        | IDC_MIRROR
                        | IDC_LOCK_ORDER
                        | IDC_BACKDROP
                        | IDC_STACKED
                        | IDC_RING
                        | IDC_CHARGE_ANIM
                        | IDC_CONN_ICONS
                ) {
                    apply_settings();
                }
                repaint(h);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TRANSITION_TIMER => {
                let active = STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    if s.transition_start.is_some_and(|start| start.elapsed().as_millis() < 130) {
                        true
                    } else {
                        s.transition_start = None;
                        false
                    }
                });
                if !active {
                    let _ = KillTimer(Some(h), TRANSITION_TIMER);
                }
                surface::paint_transition(h);
                LRESULT(0)
            }
            WM_UPDATE_RESULT => {
                if lp.0 != 0 {
                    let text = *Box::from_raw(lp.0 as *mut String);
                    set_text(IDC_UPDATE_STATUS, &text);
                    repaint(h);
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => inline_edit::color(wp, lp).unwrap_or_else(|| DefWindowProcW(h, msg, wp, lp)),
            WM_MEASUREITEM if crate::ui::measure_menu_item(lp) => LRESULT(1),
            WM_DRAWITEM if crate::ui::draw_menu_item(lp) => LRESULT(1),
            WM_SETTINGCHANGE => {
                device_page::load_options();
                apply_theme(h);
                LRESULT(0)
            }
            WM_CLOSE => {
                if pane::close() {
                    let _ = DestroyWindow(h);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = KillTimer(Some(h), TRANSITION_TIMER);
                clear_inputs();
                name_tooltip::close();
                surface::clear_resources();
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.wnd = HWND::default();
                    s.transition_start = None;
                    if let Some(page) = &mut s.device_page {
                        page.clear_draft();
                    }
                    s.interaction = surface::Interaction::default();
                });
                LRESULT(0)
            }
            _ => surface::handle(h, msg, wp, lp).unwrap_or_else(|| DefWindowProcW(h, msg, wp, lp)),
        }
    }
}

fn open_device(key: &str) {
    let device = STATE.with(|s| {
        let s = s.borrow();
        if s.pane_title.as_ref().is_none_or(|_| s.pane_docked) && s.device_page.as_ref().is_some_and(|p| p.device.key == key) {
            return None;
        }
        s.devices.iter().find(|d| d.key == key).cloned()
    });
    if let Some(device) = device {
        show_device(device, false);
    }
}

// ---- device order dialog: the Overview's "Device order" manages the same saved order ----------

fn order_name(key: &str) -> String {
    STATE.with(|s| s.borrow().devices.iter().find(|d| d.key == key).map(|d| d.name.clone())).unwrap_or_else(|| key.to_string())
}

fn open_order_dialog() {
    let mut keys: Vec<String> = STATE.with(|s| s.borrow().devices.iter().map(|d| d.key.clone()).collect());
    crate::settings::apply_order(&mut keys, &crate::settings::order(SETTINGS_KEY));
    ORDER_KEYS.with(|k| *k.borrow_mut() = keys);
    dialog::open(dialog::Kind::Order);
}

/// The monitor choices offered by the widget: ("all", ..), ("main", ..), then one per other monitor.
fn monitor_choices() -> Vec<(String, String)> {
    MONITORS_HOOK
        .with(|h| h.borrow().as_ref().map(|f| f()))
        .unwrap_or_else(|| vec![("all".into(), tr("All monitors")), ("main".into(), tr("Main monitor only"))])
}

fn current_monitor_choice() -> String {
    if let Some(v) = util::reg_get_string(SETTINGS_KEY, "WidgetMonitor").filter(|v| !v.is_empty()) {
        return v;
    }
    match dword("WidgetMonitors") {
        Some(n) if n >= 2 => "all".into(),
        _ => "main".into(),
    }
}

fn open_placement_dialog() {
    dialog::open(dialog::Kind::Placement);
}

fn open_versions_dialog() {
    dialog::open(dialog::Kind::Versions);
}

fn check_update(h: HWND) {
    set_text(IDC_UPDATE_STATUS, &tr("Checking..."));
    let hv = h.0 as usize;
    std::thread::spawn(move || {
        let result = crate::update::check();
        let text = match result {
            crate::update::Check::UpToDate { latest } => trf("Up to date (latest {v}).", &[("v", &latest)]),
            crate::update::Check::Available(r) => trf("Update available: {v}.", &[("v", &r.version)]),
            crate::update::Check::NoSource => tr("No publication repository is configured; use Update from a file."),
            crate::update::Check::Failed(e) => e,
        };
        unsafe {
            let _ = PostMessageW(Some(HWND(hv as *mut c_void)), WM_UPDATE_RESULT, WPARAM(0), LPARAM(Box::into_raw(Box::new(text)) as isize));
        }
    });
}

fn update_from_file(h: HWND) {
    use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW};
    let mut file = [0u16; 1024];
    let filter: Vec<u16> = "BatteryHub package (*.exe)\0*.exe\0\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: h,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return;
    }
    let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    let path = std::path::PathBuf::from(String::from_utf16_lossy(&file[..end]));
    let info = match crate::file_update::inspect(&path) {
        Ok(i) => i,
        Err(e) => {
            set_text(IDC_UPDATE_STATUS, &e);
            return;
        }
    };
    if let Err(e) = crate::file_update::may_apply(&info) {
        set_text(IDC_UPDATE_STATUS, &e);
        return;
    }
    let preview = trf("Package {v} verified (SHA-256 matches). Apply it?", &[("v", info.version.as_deref().unwrap_or("?"))]);
    if unsafe { MessageBoxW(Some(h), &HSTRING::from(preview), w!("BatteryHub"), MB_YESNO | MB_ICONQUESTION) } != IDYES {
        return;
    }
    match info.kind {
        crate::file_update::PackageKind::Setup => match crate::update::lock_local(&path, &info.sha256) {
            Ok(v) => {
                let _ = v.start(&["/update"], false);
            }
            Err(e) => set_text(IDC_UPDATE_STATUS, &e),
        },
        crate::file_update::PackageKind::Widget => {
            if let Some(script) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("Update-From-File.ps1")))
                && script.exists()
            {
                use std::os::windows::process::CommandExt;
                let mut cmd = std::process::Command::new("powershell");
                cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", &script.display().to_string(), "-Exe", &path.display().to_string()]);
                cmd.creation_flags(0x0800_0000);
                let _ = cmd.spawn();
            } else {
                set_text(IDC_UPDATE_STATUS, &tr("Update-From-File.ps1 was not found next to the program."));
            }
        }
    }
}
