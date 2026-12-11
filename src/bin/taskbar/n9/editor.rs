use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::{Path, PathBuf};

use batteryhub::gui::Theme;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, HBRUSH, HDC, HGDIOBJ, InvalidateRect, SetBkColor, SetTextColor};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{Dialogs::*, SetWindowTheme};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, IsWindowEnabled, SetFocus, VK_RETURN, VK_SHIFT, VK_TAB};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use batteryhub::i18n::{tr, trf};

use super::{GameRule, MAX_PRESETS, OutputRef, Preferences, Preset, PresetId, Restore, STATE, Trigger, clean_name, valid_exe};

const CLASS: PCWSTR = w!("BatteryHub.N9Equalizer");
pub const DONE: u32 = WM_APP + 23;
const TAB_PRESETS: i32 = 97;
const TAB_HEADSET: i32 = 99;
const HS_READ: i32 = 150;
const HS_SURROUND: i32 = 151;
const HS_MIC_ON: i32 = 152;
const HS_MIC_VOL: i32 = 153;
const HS_MIC_VAL: i32 = 154;
const HS_MON_ON: i32 = 155;
const HS_MON_VOL: i32 = 156;
const HS_MON_VAL: i32 = 157;
const HS_APPLY: i32 = 158;
const HS_STATUS: i32 = 159;
const READ_HW: i32 = 160;
const IMPORT: i32 = 161;
const SELECT: i32 = 100;
const PROFILE_NAME: i32 = 101;
const NEW: i32 = 102;
const DUPLICATE: i32 = 103;
const REMOVE: i32 = 104;
const BAND_FIRST: i32 = 110;
const DB_FIRST: i32 = 120;
const AUTO: i32 = 130;
const RULE_LIST: i32 = 162;
const RULE_ADD: i32 = 163;
const RULE_REMOVE: i32 = 164;
const RULE_NAME: i32 = 165;
const RULE_EXES: i32 = 166;
const RULE_TRIGGER: i32 = 167;
const RULE_OUTPUT: i32 = 168;
const RULE_PRIORITY: i32 = 169;
const RULE_HEADSET: i32 = 170;
const RULE_MOUSE: i32 = 171;
const RULE_RESTORE: i32 = 172;
const RULE_WARN: i32 = 173;
const RULE_PAUSE: i32 = 174;
const RULE_MOUSE_NOTE: i32 = 175;
const RULE_ACTIVE: i32 = 176;
const RULE_MORE: i32 = 177;
const STATUS: i32 = 134;
const SAVE: i32 = 135;
const APPLY: i32 = 136;
const EXPORT: i32 = 138;
const RESET: i32 = 140;
const FPS_CHOICE: i32 = 141;
const MAIN_CHOICE: i32 = 142;
const CANCEL: i32 = 2;

const CBN_SELCHANGE: usize = 1;
const ES_AUTOHSCROLL: u32 = 0x80;
const EM_LIMITTEXT: u32 = 0xC5;

mod canvas;
mod footer;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Presets,
    Games,
    Headset,
}

impl Page {
    fn max_width(self) -> i32 {
        match self {
            Self::Games => 660,
            Self::Headset => 640,
            Self::Presets => 720,
        }
    }
}

impl Default for Page {
    fn default() -> Self {
        Page::Presets
    }
}

/// Everything the drawn surface shows: gains, headset values, choices, toggles and notes.
#[derive(Default)]
struct Ui {
    page: Page,
    gains: [i8; 10],
    surround: bool,
    mic_on: bool,
    mic_vol: u8,
    mon_on: bool,
    mon_vol: u8,
    auto: bool,
    pause: bool,
    warn: bool,
    choices: std::collections::HashMap<i32, (Vec<String>, usize)>,
    rule_labels: Vec<String>,
    rule_scroll: i32,
    rule_more: bool,
    status: String,
    hs_status: String,
    rule_active: String,
    disabled: std::collections::HashSet<i32>,
    hover: Option<i32>,
    focus: Option<i32>,
    pressed: Option<i32>,
    drag: Option<(i32, batteryhub::gui::BoxRect)>,
    tracking: bool,
}

thread_local! {
    static UI: RefCell<Ui> = RefCell::new(Ui::default());
    static EDIT_FONTS: RefCell<batteryhub::gui::Fonts> = RefCell::new(batteryhub::gui::Fonts::default());
    static EDITS: RefCell<Vec<(i32, HWND, Page)>> = const { RefCell::new(Vec::new()) };
}

fn repaint() {
    let h = WINDOW.get();
    if !h.is_invalid() {
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
    }
}

struct Colors {
    theme: Theme,
    background: HBRUSH,
    field: HBRUSH,
}

impl Drop for Colors {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.background.0));
            let _ = DeleteObject(HGDIOBJ(self.field.0));
        }
    }
}

#[derive(Default)]
struct Draft {
    preferences: Preferences,
    selected: PresetId,
}

thread_local! {
    static DRAFT: RefCell<Draft> = RefCell::new(Draft::default());
    static WINDOW: Cell<HWND> = Cell::new(HWND::default());
    static OWNER: Cell<HWND> = Cell::new(HWND::default());
    static GENERATION: Cell<u32> = const { Cell::new(0) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
    static COLORS: RefCell<Option<Colors>> = const { RefCell::new(None) };
    /// A headset read/apply is in flight (serial access is serialised; buttons disabled meanwhile).
    static AUTOMATION_EDITOR: Cell<bool> = const { Cell::new(false) };
    static HS_BUSY: Cell<bool> = const { Cell::new(false) };
    /// The rule selected in the Games tab list (index into the draft's rules).
    static RULE_SEL: Cell<usize> = const { Cell::new(0) };
    /// Audio-output choices behind the rule's output combo: None = any output, then the current
    /// Windows render outputs, then the rule's stored output when it is not present right now.
    static OUTPUT_CHOICES: RefCell<Vec<Option<OutputRef>>> = const { RefCell::new(Vec::new()) };
}

const LBN_SELCHANGE: u32 = 1;

pub fn show(owner: HWND, games: bool) {
    if !WINDOW.get().is_invalid() {
        let _ = unsafe { SetFocus(Some(WINDOW.get())) };
        return;
    }
    let title = if games { tr("Automation") } else { tr("N9 Ultra equalizer") };
    batteryhub::main_window::open_workspace_pane_with_footer(
        title,
        canvas::content_height,
        Some(can_leave),
        |parent| create(parent, owner, games),
        footer::HEIGHT,
        footer::create,
    );
}

fn create(parent: HWND, owner: HWND, games: bool) -> Option<HWND> {
    unsafe {
        OWNER.set(owner);
        AUTOMATION_EDITOR.set(games);
        let instance = GetModuleHandleW(None).unwrap_or_default();
        if !REGISTERED.replace(true) {
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassW(&class);
        }
        let hwnd = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            CLASS,
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_TABSTOP,
            0,
            0,
            0,
            0,
            Some(parent),
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;
        show_page(if games { Page::Games } else { Page::Presets });
        Some(hwnd)
    }
}

pub fn pre_translate(msg: &MSG) -> bool {
    let hwnd = WINDOW.get();
    if hwnd.is_invalid() {
        return false;
    }
    let in_footer = !msg.hwnd.is_invalid() && footer::commands().iter().any(|&id| msg.hwnd == footer::button(id));
    unsafe {
        if !in_footer && msg.hwnd != hwnd && !IsChild(hwnd, msg.hwnd).as_bool() {
            return false;
        }
        if msg.message == WM_KEYDOWN && msg.wParam.0 as u16 == VK_TAB.0 {
            canvas::move_focus_pub(GetKeyState(VK_SHIFT.0.into()) < 0);
            return true;
        }
        if in_footer && msg.message == WM_KEYDOWN && msg.wParam.0 as u16 == VK_RETURN.0 {
            if IsWindowEnabled(msg.hwnd).as_bool() {
                send(msg.hwnd, BM_CLICK, 0);
            }
            return true;
        }
        !in_footer && IsDialogMessageW(hwnd, msg).as_bool()
    }
}

fn scale(value: i32, dpi: u32) -> i32 {
    (value * dpi as i32 + 48) / 96
}

fn item(id: i32) -> HWND {
    EDITS.with(|e| e.borrow().iter().find(|(i, _, _)| *i == id).map(|(_, h, _)| *h).unwrap_or_default())
}

fn send(hwnd: HWND, msg: u32, value: usize) -> isize {
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(value)), Some(LPARAM(0))).0 }
}

fn set_text(id: i32, text: &str) {
    if matches!(id, STATUS | HS_STATUS | RULE_ACTIVE) {
        let changed = UI.with(|u| {
            let mut u = u.borrow_mut();
            let note = match id {
                STATUS => &mut u.status,
                HS_STATUS => &mut u.hs_status,
                _ => &mut u.rule_active,
            };
            if note == text {
                return false;
            }
            note.clear();
            note.push_str(text);
            true
        });
        if changed {
            if id == STATUS || id == HS_STATUS {
                footer::repaint();
                return;
            }
            if !WINDOW.get().is_invalid() {
                batteryhub::main_window::refresh_pane_layout();
            }
            repaint();
        }
        return;
    }
    if id == HS_MIC_VAL || id == HS_MON_VAL || (DB_FIRST..DB_FIRST + 10).contains(&id) {
        repaint();
        return;
    }
    unsafe {
        let _ = SetWindowTextW(item(id), &HSTRING::from(text));
    }
}

fn text(id: i32) -> String {
    unsafe {
        let hwnd = item(id);
        let mut data = vec![0u16; GetWindowTextLengthW(hwnd).max(0) as usize + 1];
        let size = GetWindowTextW(hwnd, &mut data).max(0) as usize;
        String::from_utf16_lossy(&data[..size])
    }
}

pub fn refresh_status() {
    if !WINDOW.get().is_invalid() {
        set_text(STATUS, &super::status_text());
        UI.with(|u| u.borrow_mut().pause = super::paused());
        update_rule_active();
        repaint();
    }
}

pub fn refresh_theme() {
    let hwnd = WINDOW.get();
    if hwnd.is_invalid() {
        return;
    }
    let theme = Theme::workspace_current();
    if COLORS.with(|colors| colors.borrow().as_ref().is_some_and(|colors| colors.theme.dark == theme.dark)) {
        return;
    }
    batteryhub::ui::set_menu_theme(hwnd, theme.dark);
    unsafe {
        COLORS.with(|colors| *colors.borrow_mut() = Some(Colors { theme, background: CreateSolidBrush(theme.bg), field: CreateSolidBrush(theme.card) }));
        let edits = EDITS.with(|e| e.borrow().clone());
        for (_, control, _) in edits {
            let _ = SetWindowTheme(control, if theme.dark { w!("DarkMode_CFD") } else { w!("Explorer") }, PCWSTR::null());
            let _ = InvalidateRect(Some(control), None, true);
        }
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
}

fn paint_control(wp: WPARAM, field: bool) -> Option<LRESULT> {
    COLORS.with(|colors| {
        let colors = colors.borrow();
        let colors = colors.as_ref()?;
        let dc = HDC(wp.0 as *mut c_void);
        let background = if field { colors.theme.card } else { colors.theme.bg };
        let brush = if field { colors.field } else { colors.background };
        unsafe {
            SetTextColor(dc, colors.theme.text);
            SetBkColor(dc, background);
        }
        Some(LRESULT(brush.0 as isize))
    })
}

fn show_page(page: Page) {
    UI.with(|u| {
        let mut u = u.borrow_mut();
        if u.page != page {
            u.page = page;
            u.focus = None;
            u.hover = None;
        }
    });
    canvas::layout_edits();
    footer::refresh_layout();
    batteryhub::main_window::refresh_pane_layout();
    batteryhub::main_window::reveal_pane_rect(batteryhub::gui::BoxRect::new(0, 0, 1, 1));
    repaint();
}

/// A borderless native text field inside a drawn input card (the only native control kind left).
fn set_edit_font(hwnd: HWND, dpi: u32) {
    let font = EDIT_FONTS.with(|fonts| fonts.borrow_mut().get(scale(14, dpi), 400, batteryhub::gui::Face::Workspace));
    send(hwnd, WM_SETFONT, font.0 as usize);
}

fn edit(id: i32, style: u32, limit: usize, page: Page) {
    let parent = WINDOW.get();
    let dpi = unsafe { GetDpiForWindow(parent) }.max(96);
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_TABSTOP | WINDOW_STYLE(style),
            0,
            0,
            0,
            0,
            Some(parent),
            Some(HMENU(id as usize as *mut _)),
            None,
            None,
        )
        .unwrap_or_default()
    };
    set_edit_font(hwnd, dpi);
    send(hwnd, EM_LIMITTEXT, limit);
    EDITS.with(|e| e.borrow_mut().push((id, hwnd, page)));
}

fn set_choice(id: i32, index: usize) {
    UI.with(|u| {
        if let Some((_, sel)) = u.borrow_mut().choices.get_mut(&id) {
            *sel = index;
        }
    });
    repaint();
}

fn choice(id: i32) -> Option<usize> {
    UI.with(|u| u.borrow().choices.get(&id).map(|(_, sel)| *sel))
}

fn set_choices(id: i32, labels: Vec<String>, selected: usize) {
    UI.with(|u| u.borrow_mut().choices.insert(id, (labels, selected)));
    repaint();
}

fn fill_choices(profiles: &[Preset], id: i32, selected: PresetId) {
    let labels: Vec<String> = profiles.iter().map(|p| p.name.clone()).collect();
    let index = profiles.iter().position(|p| p.id == selected).unwrap_or(0);
    set_choices(id, labels, index);
}

fn gain(band: usize) -> i8 {
    UI.with(|u| u.borrow().gains[band])
}

fn set_gain(band: usize, gain: i8) {
    if UI.with(|u| std::mem::replace(&mut u.borrow_mut().gains[band], gain)) != gain {
        repaint();
    }
}

fn load_selected() {
    let selected = DRAFT.with(|draft| {
        let draft = draft.borrow();
        draft.preferences.profile(draft.selected).cloned()
    });
    if let Some(preset) = selected {
        set_text(PROFILE_NAME, &preset.name);
        for (band, value) in preset.bands.into_iter().enumerate() {
            set_gain(band, value);
        }
    }
}

fn refill_selectors() {
    let (preferences, selected) = DRAFT.with(|draft| {
        let draft = draft.borrow();
        (draft.preferences.clone(), draft.selected)
    });
    fill_choices(&preferences.profiles, SELECT, selected);
    fill_choices(&preferences.profiles, FPS_CHOICE, preferences.fps);
    fill_choices(&preferences.profiles, MAIN_CHOICE, preferences.main);
}

fn create_controls() {
    let games = AUTOMATION_EDITOR.get();
    if games {
        edit(RULE_NAME, ES_AUTOHSCROLL, 40, Page::Games);
        edit(RULE_EXES, ES_AUTOHSCROLL, 8192, Page::Games);
        edit(RULE_PRIORITY, ES_AUTOHSCROLL, 2, Page::Games);
        edit(RULE_MOUSE, ES_AUTOHSCROLL, 40, Page::Games);
    } else {
        edit(PROFILE_NAME, ES_AUTOHSCROLL, 40, Page::Presets);
    }

    let (preferences, active) = STATE.with(|s| (s.borrow().preferences.clone(), s.borrow().active_profile()));
    let selected = active.unwrap_or(preferences.main);
    UI.with(|u| {
        let mut u = u.borrow_mut();
        u.auto = preferences.auto;
        u.pause = super::paused();
        u.hs_status = tr("Read the headset state, change what you need and press Apply.");
    });
    DRAFT.with(|draft| *draft.borrow_mut() = Draft { preferences, selected });
    RULE_SEL.set(0);
    refill_selectors();
    if games {
        fill_rule_list();
        load_rule_fields();
    } else {
        load_selected();
    }
    refresh_status();
}

fn warn(msg: &str) {
    unsafe {
        MessageBoxW(Some(WINDOW.get()), &HSTRING::from(msg), &HSTRING::from(tr("N9 Ultra equalizer")), MB_OK | MB_ICONWARNING);
    }
}

// ---- headset settings tab (7.1 / microphone / monitoring), applied manually on demand ----------

use batteryhub::drivers::atk_serial::{self as n9drv, N9Profile};

/// The headset control values as shown in the UI. `mic_mute` is the inverse of "Microphone on".
/// Shared with the device page, which builds it from its own controls.
pub struct HsUi {
    pub surround: bool,
    pub mic_mute: bool,
    pub mic_vol: u8,
    pub mon_on: bool,
    pub mon_vol: u8,
}

fn read_headset_ui() -> HsUi {
    UI.with(|u| {
        let u = u.borrow();
        HsUi { surround: u.surround, mic_mute: !u.mic_on, mic_vol: u.mic_vol, mon_on: u.mon_on, mon_vol: u.mon_vol }
    })
}

fn set_slider(id: i32, v: i32) {
    let next = v.clamp(0, 100) as u8;
    let changed = UI.with(|u| {
        let mut u = u.borrow_mut();
        let value = match id {
            HS_MIC_VOL => &mut u.mic_vol,
            HS_MON_VOL => &mut u.mon_vol,
            _ => return false,
        };
        std::mem::replace(value, next) != next
    });
    if changed {
        repaint();
    }
}

fn fill_headset(p: &N9Profile) {
    UI.with(|u| {
        let mut u = u.borrow_mut();
        u.surround = p.surround;
        u.mic_on = !p.mic_mute;
        u.mic_vol = p.mic_volume;
        u.mon_on = p.monitor_on;
        u.mon_vol = p.monitor_volume;
    });
    repaint();
}

fn enable_headset_buttons(on: bool) {
    UI.with(|u| {
        let mut u = u.borrow_mut();
        for id in [HS_READ, HS_APPLY, READ_HW] {
            if on {
                u.disabled.remove(&id);
            } else {
                u.disabled.insert(id);
            }
        }
    });
    footer::sync_headset_apply();
    repaint();
}

pub fn headset_error(e: &str) -> String {
    match e {
        "The headset port is busy. Quit ATK HUB from its tray menu, then try again." => {
            tr("The port is busy with ATK HUB. Quit ATK HUB from its tray menu and repeat the action (it is never closed by force).")
        }
        "Turn on the headset and link it to the receiver first." => tr("Turn on the headset and link it to the receiver."),
        "Connect one ATK N9 Ultra 2.4 GHz receiver." => tr("Connect one ATK N9 Ultra 2.4 GHz receiver."),
        "The headset did not confirm the 7.1 state." => tr("The headset did not confirm the 7.1 state. Repeat after the port frees up."),
        _ => trf("Error: {error}", &[("error", e)]),
    }
}

enum DeviceResult {
    Headset(Result<N9Profile, &'static str>),
    Curve(Result<n9drv::N9EqState, &'static str>),
}

fn run_device_work(work: impl FnOnce() -> DeviceResult + Send + 'static) {
    let owner = OWNER.get().0 as usize;
    let generation = GENERATION.get();
    std::thread::spawn(move || {
        let ptr = Box::into_raw(Box::new(work()));
        unsafe {
            if PostMessageW(Some(HWND(owner as *mut c_void)), DONE, WPARAM(generation as usize), LPARAM(ptr as isize)).is_err() {
                drop(Box::from_raw(ptr));
            }
        }
    });
}

pub fn finish_device_work(wp: WPARAM, lp: LPARAM) {
    if lp.0 == 0 {
        return;
    }
    let result = unsafe { *Box::from_raw(lp.0 as *mut DeviceResult) };
    HS_BUSY.set(false);
    if WINDOW.get().is_invalid() {
        return;
    }
    enable_headset_buttons(true);
    if wp.0 != GENERATION.get() as usize {
        return;
    }
    match result {
        DeviceResult::Headset(Ok(p)) => {
            fill_headset(&p);
            set_text(HS_STATUS, &tr("Read from the headset. Values confirmed by the device."));
        }
        DeviceResult::Headset(Err(e)) => set_text(HS_STATUS, &headset_error(e)),
        DeviceResult::Curve(Ok(state)) => match state.bands {
            Some(bands) => match adopt_curve_as_preset(&tr("From the headset"), bands) {
                Ok(name) => {
                    set_text(STATUS, &trf("The headset curve was read into preset \"{name}\". \"Apply preset\" applies it to the headset.", &[("name", &name)]))
                }
                Err(e) => warn(&e),
            },
            None => set_text(STATUS, &trf("Built-in headset preset (slot {slot}): the curve cannot be read.", &[("slot", &state.slot.to_string())])),
        },
        DeviceResult::Curve(Err(e)) => warn(&headset_error(e)),
    }
}

/// Reads the headset state on demand (never on a timer) and fills the controls with confirmed values.
fn headset_read() {
    if HS_BUSY.replace(true) {
        return;
    }
    enable_headset_buttons(false);
    set_text(HS_STATUS, &tr("Reading the headset..."));
    run_device_work(|| DeviceResult::Headset(n9drv::read_n9_profile()));
}

/// Applies only the changed groups, preserving the other fields read from the device, then reads
/// the state back so the UI shows what the headset actually confirmed.
pub fn apply_headset(ui: &HsUi) -> Result<N9Profile, &'static str> {
    let cur = n9drv::read_n9_profile()?;
    if ui.surround != cur.surround {
        n9drv::set_n9_surround(ui.surround)?;
    }
    if ui.mic_mute != cur.mic_mute || ui.mic_vol != cur.mic_volume {
        n9drv::set_n9_mic(ui.mic_mute, ui.mic_vol, cur.monitor_on, cur.monitor_volume)?;
    }
    if ui.mon_on != cur.monitor_on || ui.mon_vol != cur.monitor_volume {
        n9drv::set_n9_monitor(ui.mon_on, ui.mon_vol)?;
    }
    n9drv::read_n9_profile()
}

fn headset_apply() {
    if HS_BUSY.replace(true) {
        return;
    }
    let ui = read_headset_ui();
    enable_headset_buttons(false);
    set_text(HS_STATUS, &tr("Applying..."));
    run_device_work(move || DeviceResult::Headset(apply_headset(&ui)));
}

// ---- individual preset transfer: read hardware curve / import .eq / export .eq -----------------

/// Adds a curve as a NEW separate preset (unique name), persists it and selects it. Existing
/// presets and game rules are untouched. Returns the name actually used.
fn adopt_curve_as_preset(base: &str, bands: batteryhub::drivers::atk_serial::N9Bands) -> Result<String, String> {
    let (prefs, name) = DRAFT.with(|d| -> Result<(Preferences, String), String> {
        let mut d = d.borrow_mut();
        if d.preferences.profiles.len() >= MAX_PRESETS {
            return Err(tr("The limit of 32 presets is reached."));
        }
        let existing: Vec<String> = d.preferences.profiles.iter().map(|p| p.name.clone()).collect();
        let name = batteryhub::eq_file::unique_name(base, &existing);
        let id = d.preferences.profiles.iter().map(|p| p.id).max().unwrap_or(0).checked_add(1).ok_or_else(|| tr("Could not create the preset."))?;
        d.preferences.profiles.push(Preset { id, name: name.clone(), bands });
        d.selected = id;
        Ok((d.preferences.clone(), name))
    })?;
    if !super::save(OWNER.get(), prefs) {
        return Err(tr("Could not save the preset."));
    }
    refill_selectors();
    load_selected();
    Ok(name)
}

/// Reads the headset's actual curve on demand and offers it as a separate preset. A built-in
/// preset (slot only) is reported as such, never turned into invented gains.
fn read_hardware_curve() {
    if HS_BUSY.replace(true) {
        return;
    }
    enable_headset_buttons(false);
    set_text(STATUS, &tr("Reading the curve from the headset..."));
    run_device_work(|| DeviceResult::Curve(n9drv::read_n9_eq_state()));
}

/// Imports a `.eq` file (BatteryHub / ATK HUB shape) as a new separate preset after validating it.
/// The curve is NOT applied to the headset here - only the explicit "Включить пресет" does that.
fn import_eq() {
    let filter: Vec<u16> = format!("{}\0*.eq\0{}\0*.*\0\0", tr("EQ preset (*.eq)"), tr("All files (*.*)")).encode_utf16().collect();
    let mut file = vec![0u16; 32768];
    let mut picker = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: WINDOW.get(),
        lpstrFilter: PCWSTR::from_raw(filter.as_ptr()),
        lpstrFile: PWSTR::from_raw(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrDefExt: w!("eq"),
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut picker) }.as_bool() {
        return;
    }
    let size = file.iter().position(|&n| n == 0).unwrap_or(file.len());
    let path = PathBuf::from(String::from_utf16_lossy(&file[..size]));
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            warn(&trf("Could not read the file: {error}", &[("error", &e.to_string())]));
            return;
        }
    };
    match batteryhub::eq_file::parse_eq(&text) {
        Ok(f) => match adopt_curve_as_preset(&f.name, f.bands) {
            Ok(name) => set_text(STATUS, &trf("Preset \"{name}\" imported. \"Apply preset\" applies it to the headset.", &[("name", &name)])),
            Err(e) => warn(&e),
        },
        Err(e) => warn(&trf("The .eq file was rejected: {error}", &[("error", &e)])),
    }
}

fn read_selected(draft: &Draft) -> Result<Preset, String> {
    let name = text(PROFILE_NAME);
    let name = clean_name(&name).ok_or_else(|| tr("Enter a preset name."))?;
    if draft.preferences.profiles.iter().any(|p| p.id != draft.selected && p.name.eq_ignore_ascii_case(name)) {
        return Err(tr("A preset with this name already exists."));
    }
    Ok(Preset { id: draft.selected, name: name.into(), bands: std::array::from_fn(gain) })
}

fn remember_controls(draft: &mut Draft) -> Result<(), String> {
    let preset = read_selected(draft)?;
    if let Some(current) = draft.preferences.profiles.iter_mut().find(|p| p.id == preset.id) {
        *current = preset;
    }
    Ok(())
}

fn remember_automation(draft: &mut Draft) {
    if let Some(p) = choice(FPS_CHOICE).and_then(|index| draft.preferences.profiles.get(index)) {
        draft.preferences.fps = p.id;
    }
    if let Some(p) = choice(MAIN_CHOICE).and_then(|index| draft.preferences.profiles.get(index)) {
        draft.preferences.main = p.id;
    }
    draft.preferences.auto = UI.with(|u| u.borrow().auto);
}

fn collect() -> Result<(Preferences, PresetId), (Page, String)> {
    DRAFT.with(|draft| {
        let mut draft = draft.borrow_mut();
        if AUTOMATION_EDITOR.get() {
            remember_automation(&mut draft);
            remember_rule(&mut draft).map_err(|error| (Page::Games, error))?;
        } else {
            remember_controls(&mut draft).map_err(|error| (Page::Presets, error))?;
        }
        Ok((draft.preferences.clone(), draft.selected))
    })
}

// ---- the Games tab: a structured editor over the full rule model ------------------------------

/// The active rule, shown under the list (also refreshed on every automation tick).
fn update_rule_active() {
    let line = match super::active_rule_name() {
        Some(name) => trf("Active rule: {name}", &[("name", &name)]),
        None => tr("No active rule"),
    };
    set_text(RULE_ACTIVE, &line);
}

/// Fills the rule list, keeping the selection in range.
fn fill_rule_list() {
    let rules = DRAFT.with(|d| d.borrow().preferences.rules.clone());
    let sel = RULE_SEL.get().min(rules.len().saturating_sub(1));
    RULE_SEL.set(sel);
    let labels: Vec<String> = rules.iter().map(|rule| format!("{}  ·  {}", rule.name, rule.exes.join(";"))).collect();
    UI.with(|u| {
        let mut u = u.borrow_mut();
        u.rule_labels = labels;
        u.rule_scroll = 0;
    });
    canvas::reveal_selected_rule();
    update_rule_active();
    repaint();
}

/// Loads the selected rule into the field controls. The output combo offers the current Windows
/// render outputs; a stored output that is not present right now is kept as its own entry.
fn load_rule_fields() {
    let (rule, presets) = DRAFT.with(|d| {
        let d = d.borrow();
        (d.preferences.rules.get(RULE_SEL.get()).cloned(), d.preferences.profiles.clone())
    });
    let Some(rule) = rule else {
        for id in [RULE_NAME, RULE_EXES, RULE_PRIORITY, RULE_MOUSE] {
            set_text(id, "");
        }
        for id in [RULE_TRIGGER, RULE_OUTPUT, RULE_HEADSET, RULE_RESTORE] {
            set_choices(id, Vec::new(), 0);
        }
        UI.with(|u| u.borrow_mut().warn = false);
        return;
    };
    set_text(RULE_NAME, &rule.name);
    set_text(RULE_EXES, &rule.exes.join(";"));
    set_choices(RULE_TRIGGER, vec![tr("Running"), tr("Window in focus")], rule.trigger as usize);

    let mut choices: Vec<Option<OutputRef>> = vec![None];
    choices.extend(batteryhub::audio_out::render_outputs().into_iter().map(|o| Some(OutputRef { id: o.id, name: o.name })));
    if let Some(o) = &rule.output
        && !choices.iter().any(|c| c.as_ref().is_some_and(|c| c.id == o.id))
    {
        choices.push(Some(o.clone()));
    }
    let selected = choices
        .iter()
        .position(|c| match (c, &rule.output) {
            (None, None) => true,
            (Some(a), Some(b)) => a.id == b.id,
            _ => false,
        })
        .unwrap_or(0);
    let output_labels: Vec<String> = choices.iter().map(|c| c.as_ref().map(|o| o.name.clone()).unwrap_or_else(|| tr("Any output"))).collect();
    OUTPUT_CHOICES.with(|c| *c.borrow_mut() = choices);
    set_choices(RULE_OUTPUT, output_labels, selected);

    set_text(RULE_PRIORITY, &rule.priority.to_string());
    let mut headset_labels = vec![tr("No change")];
    headset_labels.extend(presets.iter().map(|p| p.name.clone()));
    let headset = if rule.no_headset { 0 } else { presets.iter().position(|p| p.id == rule.preset).map_or(0, |i| i + 1) };
    set_choices(RULE_HEADSET, headset_labels, headset);
    set_text(RULE_MOUSE, rule.mouse.as_deref().unwrap_or(""));
    set_choices(RULE_RESTORE, vec![tr("To the Main profile"), tr("To the previous profile")], rule.restore as usize);
    UI.with(|u| u.borrow_mut().warn = rule.warn);
}

/// Reads the field controls back into the selected draft rule (on selection change and on save).
fn remember_rule(draft: &mut Draft) -> Result<(), String> {
    let Some(rule) = draft.preferences.rules.get_mut(RULE_SEL.get()) else { return Ok(()) };
    let name = text(RULE_NAME);
    let name = clean_name(&name).ok_or_else(|| tr("Enter a rule name."))?;
    rule.name = name.into();
    let exes: Vec<String> = text(RULE_EXES).split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
    if exes.is_empty() || !exes.iter().all(|e| valid_exe(e)) {
        return Err(tr("Enter .exe file names without paths, separated by ';'."));
    }
    if exes.len() > 40 {
        return Err(tr("Up to 40 applications per rule."));
    }
    rule.exe = exes[0].clone();
    rule.exes = exes;
    rule.trigger = if choice(RULE_TRIGGER) == Some(1) { Trigger::Focus } else { Trigger::Running };
    rule.output = choice(RULE_OUTPUT).and_then(|i| OUTPUT_CHOICES.with(|c| c.borrow().get(i).cloned())).flatten();
    let priority: u32 = text(RULE_PRIORITY).trim().parse().map_err(|_| tr("Priority is a number from 0 to 99."))?;
    if priority > 99 {
        return Err(tr("Priority is a number from 0 to 99."));
    }
    rule.priority = priority;
    match choice(RULE_HEADSET) {
        Some(0) | None => rule.no_headset = true,
        Some(i) => {
            let preset = draft.preferences.profiles.get(i - 1).ok_or_else(|| tr("Choose a headset preset."))?;
            rule.preset = preset.id;
            rule.no_headset = false;
        }
    }
    let mouse = text(RULE_MOUSE);
    let mouse = mouse.trim();
    rule.mouse = (!mouse.is_empty() && mouse != "-").then(|| mouse.to_string());
    rule.restore = if choice(RULE_RESTORE) == Some(1) { Restore::Previous } else { Restore::Fallback };
    rule.warn = UI.with(|u| u.borrow().warn);
    Ok(())
}

/// Another rule was picked in the list: keep the current edits first, then load the new one.
fn switch_rule(requested: usize) {
    let result = DRAFT.with(|d| -> Result<(), String> {
        let mut d = d.borrow_mut();
        if requested == RULE_SEL.get() || requested >= d.preferences.rules.len() {
            return Ok(());
        }
        remember_rule(&mut d)?;
        RULE_SEL.set(requested);
        Ok(())
    });
    match result {
        Ok(()) => {
            load_rule_fields();
            canvas::reveal_selected_rule();
        }
        Err(error) => warn(&error),
    }
    repaint();
}

/// Adds a rule (optionally named after a picked .exe) and selects it for editing.
fn layout_rule_editor() {
    canvas::layout_edits();
    batteryhub::main_window::refresh_pane_layout();
    repaint();
}

fn add_rule() {
    let picked = pick_file(false, "").and_then(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string));
    let result = DRAFT.with(|d| -> Result<(), String> {
        let mut d = d.borrow_mut();
        remember_rule(&mut d)?;
        if d.preferences.rules.len() >= 40 {
            return Err(tr("Up to 40 rules."));
        }
        let exe = picked.filter(|e| valid_exe(e)).unwrap_or_else(|| "Game.exe".into());
        let base = tr("New rule");
        let name = (1..)
            .map(|i| if i == 1 { base.clone() } else { format!("{base} {i}") })
            .find(|name| !d.preferences.rules.iter().any(|r| r.name.eq_ignore_ascii_case(name)))
            .unwrap();
        let fps = d.preferences.fps;
        let mut rule = GameRule::new(&exe, fps);
        rule.name = name;
        d.preferences.rules.push(rule);
        RULE_SEL.set(d.preferences.rules.len() - 1);
        Ok(())
    });
    match result {
        Ok(()) => {
            fill_rule_list();
            load_rule_fields();
            layout_rule_editor();
            unsafe {
                let _ = SetFocus(Some(item(RULE_NAME)));
            }
        }
        Err(error) => warn(&error),
    }
}

fn remove_rule() {
    let result = DRAFT.with(|d| -> Result<(), String> {
        let mut d = d.borrow_mut();
        remember_rule(&mut d)?;
        if d.preferences.rules.is_empty() {
            return Ok(());
        }
        let sel = RULE_SEL.get();
        d.preferences.rules.remove(sel);
        RULE_SEL.set(sel.min(d.preferences.rules.len().saturating_sub(1)));
        Ok(())
    });
    match result {
        Ok(()) => {
            fill_rule_list();
            load_rule_fields();
            layout_rule_editor();
        }
        Err(error) => warn(&error),
    }
}

fn switch_selection() {
    let result = DRAFT.with(|draft| {
        let mut draft = draft.borrow_mut();
        let requested = choice(SELECT).and_then(|index| draft.preferences.profiles.get(index)).map(|p| p.id);
        let Some(requested) = requested else { return Ok(()) };
        if let Err(error) = remember_controls(&mut draft) {
            if let Some(index) = draft.preferences.profiles.iter().position(|p| p.id == draft.selected) {
                set_choice(SELECT, index);
            }
            return Err(error);
        }
        draft.selected = requested;
        Ok(())
    });
    if let Err(error) = result {
        warn(&error);
    } else {
        refill_selectors();
        load_selected();
    }
}

fn create_preset(copy: bool) -> Result<(), String> {
    DRAFT.with(|draft| {
        let mut draft = draft.borrow_mut();
        remember_controls(&mut draft)?;
        if draft.preferences.profiles.len() >= MAX_PRESETS {
            return Err(tr("The limit of 32 presets is reached."));
        }
        let id = draft.preferences.profiles.iter().map(|p| p.id).max().unwrap_or(0).checked_add(1).ok_or_else(|| tr("Could not create the preset."))?;
        let base = tr("Preset");
        let name = (1..).map(|i| format!("{base} {i}")).find(|name| !draft.preferences.profiles.iter().any(|p| p.name.eq_ignore_ascii_case(name))).unwrap();
        let bands = if copy { draft.preferences.profile(draft.selected).unwrap().bands } else { [0; 10] };
        draft.preferences.profiles.push(Preset { id, name, bands });
        draft.selected = id;
        Ok(())
    })
}

fn remove_preset() -> Result<(), String> {
    DRAFT.with(|draft| {
        let mut draft = draft.borrow_mut();
        remember_controls(&mut draft)?;
        let id = draft.selected;
        if id == draft.preferences.fps || id == draft.preferences.main {
            return Err(tr("Assign another preset in the automatic switching settings first."));
        }
        draft.preferences.profiles.retain(|p| p.id != id);
        draft.selected = draft.preferences.main;
        Ok(())
    })
}

fn pick_file(save: bool, default: &str) -> Option<PathBuf> {
    let filter: Vec<u16> =
        if save { format!("{}\0*.eq\0\0", tr("ATK HUB EQ (*.eq)")) } else { format!("{}\0*.exe\0\0", tr("Games (*.exe)")) }.encode_utf16().collect();
    let mut file = vec![0u16; 32768];
    for (i, unit) in default.encode_utf16().enumerate() {
        file[i] = unit;
    }
    let mut picker = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: WINDOW.get(),
        lpstrFilter: PCWSTR::from_raw(filter.as_ptr()),
        lpstrFile: PWSTR::from_raw(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrDefExt: if save { w!("eq") } else { w!("exe") },
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | if save { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST },
        ..Default::default()
    };
    let ok = unsafe { if save { GetSaveFileNameW(&mut picker) } else { GetOpenFileNameW(&mut picker) } };
    let size = file.iter().position(|&n| n == 0).unwrap_or(file.len());
    ok.as_bool().then(|| PathBuf::from(String::from_utf16_lossy(&file[..size])))
}

fn export(preset: &Preset, file: &Path) -> std::io::Result<()> {
    std::fs::write(file, batteryhub::eq_file::to_eq(&preset.name, &preset.bands))
}

fn can_leave() -> bool {
    let dirty = collect().map_or(true, |(preferences, _)| STATE.with(|state| state.borrow().preferences != preferences));
    !dirty
        || unsafe {
            MessageBoxW(
                Some(GetAncestor(WINDOW.get(), GA_ROOT)),
                &HSTRING::from(tr("Close the editor and discard unsaved changes?")),
                &HSTRING::from(tr("N9 Ultra equalizer")),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
            ) == IDYES
        }
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            WINDOW.set(hwnd);
            GENERATION.set(GENERATION.get().wrapping_add(1));
            UI.with(|u| *u.borrow_mut() = Ui::default());
            create_controls();
            enable_headset_buttons(!HS_BUSY.get());
            refresh_theme();
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            paint_control(wp, true).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
        }
        WM_SETTINGCHANGE => {
            refresh_theme();
            LRESULT(0)
        }
        WM_MEASUREITEM if batteryhub::ui::measure_menu_item(lp) => LRESULT(1),
        WM_DRAWITEM if batteryhub::ui::draw_menu_item(lp) => LRESULT(1),
        WM_COMMAND => {
            let id = (wp.0 & 0xffff) as i32;
            let event = wp.0 >> 16;
            if id == SELECT && event == CBN_SELCHANGE {
                switch_selection();
                return LRESULT(0);
            }
            if id == RULE_LIST && event == LBN_SELCHANGE as usize {
                switch_rule(lp.0 as usize);
                return LRESULT(0);
            }
            if event != 0 {
                return LRESULT(0);
            }
            let main = OWNER.get();
            match id {
                TAB_PRESETS => show_page(Page::Presets),
                TAB_HEADSET => show_page(Page::Headset),
                HS_READ => headset_read(),
                HS_APPLY => headset_apply(),
                READ_HW => read_hardware_curve(),
                IMPORT => import_eq(),
                NEW | DUPLICATE | REMOVE => {
                    let result = if id == REMOVE { remove_preset() } else { create_preset(id == DUPLICATE) };
                    match result {
                        Ok(()) => {
                            refill_selectors();
                            load_selected();
                            if id != REMOVE {
                                unsafe {
                                    let _ = SetFocus(Some(item(PROFILE_NAME)));
                                }
                            }
                        }
                        Err(error) => warn(&error),
                    }
                }
                RULE_ADD => add_rule(),
                RULE_REMOVE => remove_rule(),
                RULE_MORE => {
                    UI.with(|u| {
                        let mut u = u.borrow_mut();
                        u.rule_more = !u.rule_more;
                    });
                    layout_rule_editor();
                }
                RULE_PAUSE => super::set_paused(main, UI.with(|u| u.borrow().pause)),
                SAVE | APPLY => match collect() {
                    Ok((preferences, selected)) => {
                        if !super::save(main, preferences) {
                            warn(&tr("Could not save the BatteryHub settings."));
                            return LRESULT(0);
                        }
                        refill_selectors();
                        if AUTOMATION_EDITOR.get() {
                            fill_rule_list();
                            load_rule_fields();
                        }
                        if id == APPLY {
                            super::select(main, selected);
                        } else {
                            super::tick(main, super::super::has_n9(), true);
                            if !STATE.with(|s| s.borrow().busy) {
                                set_text(STATUS, &format!("{} {}", tr("Saved."), super::status_text()));
                            }
                        }
                    }
                    Err((page, error)) => {
                        show_page(page);
                        warn(&error);
                    }
                },
                EXPORT => {
                    let preset = DRAFT.with(|draft| read_selected(&draft.borrow()));
                    match preset {
                        Ok(preset) => {
                            let file_name: String = preset.name.chars().map(|c| if "\\\\/:*?\\\"<>|".contains(c) { '_' } else { c }).collect();
                            if let Some(file) = pick_file(true, &format!("{file_name}.eq")) {
                                match export(&preset, &file) {
                                    Ok(()) => set_text(STATUS, &tr("File saved. Import it in the ATK HUB equalizer.")),
                                    Err(_) => warn(&tr("Could not write the .eq file.")),
                                }
                            }
                        }
                        Err(error) => warn(&error),
                    }
                }
                RESET => {
                    let id = DRAFT.with(|draft| draft.borrow().selected);
                    let defaults = Preferences::default();
                    let bands = defaults.profile(id).map_or([0; 10], |preset| preset.bands);
                    for (index, value) in bands.into_iter().enumerate() {
                        set_gain(index, value);
                    }
                }
                CANCEL => {
                    batteryhub::main_window::close_pane();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            batteryhub::main_window::close_pane();
            LRESULT(0)
        }
        WM_DESTROY => {
            WINDOW.set(HWND::default());
            EDITS.with(|edits| edits.borrow_mut().clear());
            canvas::clear_resources();
            EDIT_FONTS.with(|fonts| fonts.borrow_mut().clear());
            COLORS.with(|colors| *colors.borrow_mut() = None);
            LRESULT(0)
        }
        _ => canvas::handle(hwnd, msg, wp, lp).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_com_maps_to_a_retry_message_without_force_closing_atk_hub() {
        // tr() falls back to English in tests (no language loaded).
        let busy = headset_error("The headset port is busy. Quit ATK HUB from its tray menu, then try again.");
        assert!(busy.contains("ATK HUB") && busy.contains("repeat"), "{busy}");
        assert!(busy.contains("never closed by force"), "must not force-close ATK HUB");
        assert!(headset_error("The headset did not confirm the 7.1 state.").contains("7.1"));
        assert!(headset_error("something else").contains("Error"));
    }
}
