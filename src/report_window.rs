//! The "Request support for a device" window (see report.rs for what goes into the request).
//!
//! Runs on the UI thread of the program; the device scan runs on a worker thread. *Send* copies the
//! request and opens the device-requests forum on Discord, where the user posts it.
use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateSolidBrush, DT_LEFT, DT_TOP, DT_WORDBREAK, DeleteObject, EndPaint, HBRUSH, HDC, HFONT, HGDIOBJ, InvalidateRect,
    PAINTSTRUCT, SetBkColor, SetTextColor,
};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::Controls::SetWindowTheme;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::gui::{BoxRect, Buffer, Fonts, Painter, Text, TextMeasure};
use crate::i18n::tr;
use crate::report::{self, Candidate, Request, TYPES};

const CLASS: PCWSTR = w!("BatteryHubRequest");
const WM_CANDIDATES: u32 = WM_APP + 20;
const WM_DISC_DONE: u32 = WM_APP + 21;

const IDC_DEVICE: i32 = 101;
const IDC_MODEL: i32 = 102;
const IDC_TYPE: i32 = 103;
const IDC_NOTES: i32 = 104;
const IDC_PREVIEW: i32 = 105;
const IDC_COPY: i32 = 106;
const IDC_SEND: i32 = 107;
const IDC_STATUS: i32 = 108;
const IDC_NAME: i32 = 109;
const IDC_DIAG: i32 = 110;
const IDC_EQOUT: i32 = 111;
const IDC_EQOUT_CHOOSE: i32 = 112;
const IDC_BT_SETTINGS: i32 = 113;
const IDC_RECHECK: i32 = 114;
const IDC_COPY_MODEL: i32 = 115;
const IDC_DISC_LISTEN: i32 = 116;
const IDC_DISC_LEVEL: i32 = 117;
const IDC_DISC_CONFIRM: i32 = 118;
const IDC_DISC_FIND: i32 = 119;
const IDC_DISC_EXPORT: i32 = 120;
const IDC_EQ_IMPORT: i32 = 121;
const IDC_EQ_APPLY: i32 = 122;
const IDC_EQ_DISABLE: i32 = 123;
const IDC_EQ_RESTORE: i32 = 124;
const IDC_EQ_SHOW: i32 = 125;
const IDC_EQ_EXPORT: i32 = 127;
const IDC_TOOL_RESULT: i32 = 128;
const IDC_CLOSE: i32 = 2;
const TAB_DIAGNOSTICS: i32 = 131;
const TAB_SUPPORT: i32 = 132;
const TAB_TOOLS: i32 = 133;

/// Registry value (under the edition settings key): show the experimental software EQ panel.
/// Off by default; the panel stays hidden and no sound processing runs for it until enabled.
const EQ_SHOW_VALUE: &str = "ShowExperimentalEq";

// Control styles and messages (plain numbers: the windows crate types them inconsistently).
const ES_MULTILINE: u32 = 0x4;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_AUTOHSCROLL: u32 = 0x80;
const ES_READONLY: u32 = 0x800;
const ES_WANTRETURN: u32 = 0x1000;
const BN_CLICKED: u32 = 0;
const EM_LIMITTEXT: u32 = 0xC5;
const CBN_SELCHANGE: u32 = 1;
const EN_CHANGE: u32 = 0x300;
const CF_UNICODETEXT: u32 = 13;

const MODEL_MAX: usize = 80;
const NOTES_MAX: usize = 500;
const NAME_MAX: usize = 40;

#[derive(Default)]
struct State {
    wnd: HWND,
    font: HFONT,
    dpi: u32,
    cands: Vec<Candidate>,
    scanned: bool,
    scan_result: Option<Arc<Mutex<Option<Vec<Candidate>>>>>,
    /// Devices BatteryHub reads right now (empty in the standalone --report window).
    live: Vec<report::Live>,
    /// Active render outputs, for the explicit future-EQ output choice (read-only detection).
    eq_outs: Vec<crate::audio_out::Output>,
    /// Set by the running widget: returns its current read list, so "Re-check" can refresh the
    /// battery states without restarting the window. None in the standalone --report window.
    refresh: Option<Box<dyn Fn() -> Vec<report::Live>>>,
    /// Device label to select again after a re-check scan (keeps the user's choice).
    preserve: Option<String>,
    preferred: Option<(String, Option<(u16, u16)>)>,
    /// Passive battery discovery for the selected device (shared with the listen worker).
    disc: Option<std::sync::Arc<std::sync::Mutex<crate::discover::Session>>>,
    /// Software EQ prototype: the imported curve, the simulation backend and the previous curve.
    eq_curve: Option<crate::eq_param::ParametricCurve>,
    eq_sim: crate::eq_param::SimBackend,
    eq_previous: Option<crate::eq_param::ParametricCurve>,
    /// Follows the Windows app theme (Settings > Personalisation > Colours).
    dark: bool,
    bg: HBRUSH,
    ctl: HBRUSH,
    /// The native text fields (the only native controls left); everything else is drawn.
    edits: Vec<(i32, HWND)>,
    device_labels: Vec<String>,
    device_sel: usize,
    type_sel: usize,
    eqout_labels: Vec<String>,
    eqout_sel: usize,
    show_eq: bool,
    status: [String; 3],
    tool_result: bool,
    tab: ReportTab,
    disabled: std::collections::HashSet<i32>,
    hover: Option<i32>,
    focus: Option<i32>,
    pressed: Option<i32>,
    tracking: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn wnd() -> HWND {
    STATE.with(|s| s.borrow().wnd)
}

/// The devices BatteryHub reads right now, so the diagnostics can recognise them. Call before show().
pub fn set_live_devices(live: Vec<report::Live>) {
    STATE.with(|s| s.borrow_mut().live = live);
}

/// Lets "Re-check" ask the running widget for its current read list (the widget updates it on
/// every poll). Call before show(); without it, a re-check only refreshes what Windows sees.
pub fn set_refresh_hook(f: impl Fn() -> Vec<report::Live> + 'static) {
    STATE.with(|s| s.borrow_mut().refresh = Some(Box::new(f)));
}

unsafe fn register() -> windows::Win32::Foundation::HMODULE {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        thread_local!(static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
        if !REGISTERED.with(|r| r.replace(true)) {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: hinst.into(),
                hIcon: LoadIconW(Some(hinst.into()), PCWSTR(std::ptr::without_provenance(1)) /* MAKEINTRESOURCE(1) */).unwrap_or_default(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
        hinst
    }
}

pub(crate) fn show_in_settings() {
    show_report(None);
}

pub(crate) fn show_for_device(device: &crate::device::DeviceStatus) {
    show_report(Some((device.name.clone(), device.hw)));
}

fn show_report(preferred: Option<(String, Option<(u16, u16)>)>) {
    crate::main_window::open_responsive_pane(
        tr("Connection and diagnostics"),
        |width, dpi| rows_for(width, dpi).1,
        None,
        |parent| unsafe {
            let instance = register();
            let result = CreateWindowExW(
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
            ).ok()?;
            STATE.with(|slot| slot.borrow_mut().preferred = preferred);
            Some(result)
        },
    );
}

/// Runs diagnostics in the same shell when invoked with --report.
pub fn run_standalone() {
    crate::main_window::ensure_open();
    show_in_settings();
    unsafe {
        let mut msg = MSG::default();
        while !wnd().is_invalid() && GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if pre_translate(&msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

pub fn pre_translate(msg: &MSG) -> bool {
    let h = wnd();
    if h.is_invalid() || msg.message != WM_KEYDOWN {
        return false;
    }
    unsafe {
        if msg.hwnd != h && !IsChild(h, msg.hwnd).as_bool() {
            return false;
        }
        let key = msg.wParam.0 as u16;
        if key == VK_TAB.0 {
            move_focus(GetKeyState(VK_SHIFT.0.into()) < 0);
        } else if key == windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0 {
            send(h, WM_CLOSE, 0, 0);
        } else {
            return false;
        }
    }
    true
}

fn scale(v: i32, dpi: u32) -> i32 {
    v * dpi as i32 / 96
}

fn item(id: i32) -> HWND {
    STATE.with(|s| s.borrow().edits.iter().find(|(i, _)| *i == id).map(|(_, h)| *h).unwrap_or_default())
}

fn send(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe { SendMessageW(h, msg, Some(WPARAM(wp)), Some(LPARAM(lp))).0 }
}

fn set_text(id: i32, text: &str) {
    if id == IDC_STATUS {
        let tab = STATE.with(|s| s.borrow().tab);
        set_status(tab, text);
        return;
    }
    unsafe {
        let _ = SetWindowTextW(item(id), &HSTRING::from(text));
    }
}

fn set_status(tab: ReportTab, text: &str) {
    STATE.with(|s| s.borrow_mut().status[tab as usize] = text.to_owned());
    relayout();
}

fn show_tool_result(text: &str) {
    STATE.with(|s| s.borrow_mut().tool_result = true);
    set_text(IDC_TOOL_RESULT, text);
    relayout();
    if let Some(result) = rows().iter().find(|r| r.id == IDC_TOOL_RESULT) {
        crate::main_window::reveal_pane_rect(result.bounds);
    }
}

fn text(id: i32) -> String {
    unsafe {
        let h = item(id);
        let n = GetWindowTextLengthW(h).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(h, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got]).trim().to_string()
    }
}

fn enabled(id: i32) -> bool {
    STATE.with(|s| !s.borrow().disabled.contains(&id))
}

fn enable(id: i32, on: bool) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if on {
            s.disabled.remove(&id);
        } else {
            s.disabled.insert(id);
        }
    });
    repaint();
}

fn repaint() {
    let h = wnd();
    if !h.is_invalid() {
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
    }
}

fn make_font(dpi: u32) -> HFONT {
    unsafe {
        windows::Win32::Graphics::Gdi::CreateFontW(
            -scale(14, dpi),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            windows::Win32::Graphics::Gdi::DEFAULT_CHARSET,
            windows::Win32::Graphics::Gdi::OUT_DEFAULT_PRECIS,
            windows::Win32::Graphics::Gdi::CLIP_DEFAULT_PRECIS,
            windows::Win32::Graphics::Gdi::CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

fn change_dpi(dpi: u32) {
    let dpi = dpi.max(96);
    let next = make_font(dpi);
    let (previous, edits) = STATE.with(|slot| {
        let mut s = slot.borrow_mut();
        s.dpi = dpi;
        (std::mem::replace(&mut s.font, next), s.edits.clone())
    });
    for (_, edit) in edits {
        send(edit, WM_SETFONT, next.0 as usize, 1);
    }
    unsafe {
        let _ = DeleteObject(HGDIOBJ(previous.0));
    }
}

/// The text fields stay native (real caret, selection, IME and scroll bars); they are borderless
/// and sit inside drawn input cards, so the whole window keeps one palette and typography.
fn create_controls() {
    let tab = WS_TABSTOP.0;
    let edit = |id: i32, style: u32, limit: usize| {
        let font = STATE.with(|s| s.borrow().font);
        let c = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                WS_CHILD | WINDOW_STYLE(style),
                0,
                0,
                0,
                0,
                Some(wnd()),
                Some(HMENU(id as isize as *mut c_void)),
                GetModuleHandleW(None).ok().map(|m| m.into()),
                None,
            )
            .unwrap_or_default()
        };
        send(c, WM_SETFONT, font.0 as usize, 1);
        if style & ES_MULTILINE != 0 {
            let _ = unsafe { SetWindowSubclass(c, Some(scroll_edit), 1, 0) };
        }
        if limit > 0 {
            send(c, EM_LIMITTEXT, limit, 0);
        }
        STATE.with(|s| s.borrow_mut().edits.push((id, c)));
    };
    edit(IDC_MODEL, ES_AUTOHSCROLL | tab, MODEL_MAX);
    edit(IDC_NAME, ES_AUTOHSCROLL | tab, NAME_MAX);
    edit(IDC_NOTES, ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | tab, NOTES_MAX);
    edit(IDC_DIAG, ES_MULTILINE | ES_READONLY | tab, 0);
    edit(IDC_PREVIEW, ES_MULTILINE | ES_READONLY | tab, 0);
    edit(IDC_TOOL_RESULT, ES_MULTILINE | ES_READONLY | tab, 0);
    edit(IDC_DISC_LEVEL, ES_AUTOHSCROLL | tab, 3);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.device_labels = vec![tr("Scanning devices...")];
        s.type_sel = TYPES.len() - 1;
        s.status[ReportTab::Diagnostics as usize] = tr("Scanning devices...");
    });
    enable(IDC_DEVICE, false);
    enable(IDC_EQOUT, false);
    enable(IDC_EQOUT_CHOOSE, false);
    enable(IDC_SEND, false);
    enable(IDC_BT_SETTINGS, false);
    enable(IDC_COPY_MODEL, false);
    enable(IDC_RECHECK, false);
    enable(IDC_DISC_LISTEN, false);
    enable(IDC_DISC_CONFIRM, false);
    enable(IDC_DISC_FIND, false);
    enable(IDC_DISC_EXPORT, false);
    enable(IDC_EQ_APPLY, false);
    enable(IDC_EQ_DISABLE, false);
    enable(IDC_EQ_RESTORE, false);
    enable(IDC_EQ_EXPORT, false);
    // The experimental EQ panel is opt-in: reflect the saved choice and hide the panel when off.
    let show_eq = crate::util::reg_get_dword(crate::install::TASKBAR.settings_key, EQ_SHOW_VALUE).is_some_and(|v| v != 0);
    STATE.with(|s| s.borrow_mut().show_eq = show_eq);
}

unsafe extern "system" fn scroll_edit(h: HWND, message: u32, wp: WPARAM, lp: LPARAM, id: usize, _: usize) -> LRESULT {
    unsafe {
        if message == WM_MOUSEWHEEL {
            const EM_GETFIRSTVISIBLELINE: u32 = 0xce;
            const EM_LINESCROLL: u32 = 0xb6;
            let before = send(h, EM_GETFIRSTVISIBLELINE, 0, 0);
            let lines = -((wp.0 >> 16) as i16 as isize) / 40;
            if lines != 0 {
                send(h, EM_LINESCROLL, 0, lines);
                if send(h, EM_GETFIRSTVISIBLELINE, 0, 0) != before {
                    return LRESULT(0);
                }
            }
            if let Ok(viewport) = GetParent(wnd()) {
                return SendMessageW(viewport, message, Some(wp), Some(lp));
            }
        }
        if message == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(h, Some(scroll_edit), id);
        }
        DefSubclassProc(h, message, wp, lp)
    }
}

/// Shows/hides the experimental EQ panel. When hidden, nothing runs for it: no audio processing,
/// no extra background work or output polling is started by this window for the EQ.
fn set_eq_visible(on: bool) {
    STATE.with(|s| s.borrow_mut().show_eq = on);
    relayout();
}

// ---- owner-drawn form ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum ReportTab {
    #[default]
    Diagnostics,
    Support,
    Tools,
}

#[derive(Clone, Copy)]
enum RKind {
    Card,
    Tab(bool),
    Note,
    Label,
    Selector,
    Button(bool),
    Toggle,
    EditCard,
}

struct RRow {
    bounds: BoxRect,
    kind: RKind,
    id: i32,
    text: String,
}

struct Form {
    rows: Vec<RRow>,
    measure: TextMeasure,
    x: i32,
    y: i32,
    width: i32,
}

impl Form {
    fn add(&mut self, bounds: BoxRect, kind: RKind, id: i32, text: String) {
        self.rows.push(RRow { bounds, kind, id, text });
    }

    fn line(&mut self, height: i32, kind: RKind, id: i32, text: String) {
        self.add(BoxRect::new(self.x, self.y, self.width, height), kind, id, text);
        self.y += height + 8;
    }

    fn card(&mut self, build: impl FnOnce(&mut Self)) {
        let index = self.rows.len();
        let top = self.y;
        self.add(BoxRect::new(self.x, top, self.width, 0), RKind::Card, 0, String::new());
        self.y += 14;
        self.x += 16;
        self.width -= 32;
        build(self);
        self.x -= 16;
        self.width += 32;
        self.y += 6;
        self.rows[index].bounds.h = self.y - top;
        self.y += 12;
    }

    fn label(&mut self, text: String) {
        let h = self.measure.height(&text, Text::Strong, self.width).max(18);
        self.line(h, RKind::Label, 0, text);
    }

    fn note(&mut self, text: String) {
        if !text.is_empty() {
            let h = self.measure.height(&text, Text::Body, self.width).max(18);
            self.line(h + 2, RKind::Note, 0, text);
        }
    }

    fn actions(&mut self, buttons: &[(i32, RKind, String)]) {
        let widest = buttons
            .iter()
            .map(|(_, kind, text)| {
                let role = if matches!(kind, RKind::Button(true) | RKind::Tab(true)) { Text::Strong } else { Text::Body };
                self.measure.longest_word(text, role) + 20
            })
            .max()
            .unwrap_or(0);
        let columns = if (self.width - 16) / 3 >= widest && (self.width >= 460 || buttons.iter().all(|(_, kind, _)| matches!(kind, RKind::Tab(_)))) {
            3
        } else if (self.width - 8) / 2 >= widest {
            2
        } else {
            1
        };
        for group in buttons.chunks(columns) {
            let width = ((self.width - 8 * (group.len() as i32 - 1)) / group.len() as i32).max(1);
            let height = group
                .iter()
                .map(|(_, kind, text)| {
                    let role = if matches!(kind, RKind::Button(true) | RKind::Tab(true)) { Text::Strong } else { Text::Body };
                    self.measure.height(text, role, width - 16) + 10
                })
                .max()
                .unwrap_or(0)
                .max(38);
            for (i, (id, kind, label)) in group.iter().enumerate() {
                self.add(BoxRect::new(self.x + i as i32 * (width + 8), self.y, width, height), *kind, *id, label.clone());
            }
            self.y += height + 9;
        }
    }

    fn buttons(&mut self, buttons: &[(i32, bool, String)]) {
        self.actions(&buttons.iter().map(|(id, primary, label)| (*id, RKind::Button(*primary), label.clone())).collect::<Vec<_>>());
    }

    fn edit(&mut self, label: String, id: i32, height: i32) {
        self.label(label);
        self.line(height, RKind::EditCard, id, String::new());
    }

    fn selector(&mut self, label: String, id: i32, value: String) {
        self.label(label);
        let h = (self.measure.height(&value, Text::Body, self.width - 32) + 12).clamp(38, 64);
        self.line(h, RKind::Selector, id, value);
    }
}

fn types() -> [String; 5] {
    [tr("Mouse"), tr("Keyboard"), tr("Headset"), tr("Controller"), tr("Device")]
}

fn rows_for(width: i32, dpi: u32) -> (Vec<RRow>, i32) {
    STATE.with(|slot| {
        let s = slot.borrow();
        build_form(width, dpi, &s)
    })
}

fn build_form(width: i32, dpi: u32, s: &State) -> (Vec<RRow>, i32) {
    let body = (width - 32).clamp(100, 860);
    let mut f = Form { rows: Vec::new(), measure: TextMeasure::new(dpi), x: ((width - body) / 2).max(0), y: 8, width: body };
    f.actions(&[
        (TAB_DIAGNOSTICS, RKind::Tab(s.tab == ReportTab::Diagnostics), tr("Diagnostics")),
        (TAB_SUPPORT, RKind::Tab(s.tab == ReportTab::Support), tr("Device support")),
        (TAB_TOOLS, RKind::Tab(s.tab == ReportTab::Tools), tr("Advanced")),
    ]);
    f.y += 5;
    f.card(|f| f.selector(tr("Device"), IDC_DEVICE, s.device_labels.get(s.device_sel).cloned().unwrap_or_default()));

    match s.tab {
        ReportTab::Diagnostics => {
            f.card(|f| {
                f.edit(tr("Connection status"), IDC_DIAG, 144);
                f.buttons(&[(IDC_RECHECK, true, tr("Re-check")), (IDC_BT_SETTINGS, false, tr("Bluetooth settings..."))]);
                f.note(s.status[s.tab as usize].clone());
            });
        }
        ReportTab::Support => {
            f.card(|f| {
                f.edit(tr("Device model"), IDC_MODEL, 36);
                f.selector(tr("Device type"), IDC_TYPE, types().get(s.type_sel).cloned().unwrap_or_default());
                f.edit(tr("Your name (optional)"), IDC_NAME, 36);
                f.edit(tr("Notes (optional)"), IDC_NOTES, 76);
            });
            f.card(|f| {
                f.edit(tr("Discord preview"), IDC_PREVIEW, 124);
                f.note(tr("Open Discord copies the request. Paste it into a new post in the device-requests forum."));
                f.buttons(&[
                    (IDC_SEND, true, tr("Open Discord")),
                    (IDC_COPY_MODEL, false, tr("Copy device report")),
                    (IDC_COPY, false, tr("Copy full report")),
                ]);
                f.note(s.status[s.tab as usize].clone());
            });
        }
        ReportTab::Tools => {
            f.card(|f| {
                f.label(tr("Passive discovery"));
                f.note(tr("Listen for battery reports, confirm two different levels, then find and export the profile."));
                f.buttons(&[
                    (IDC_DISC_LISTEN, true, tr("Listen for 60 s")),
                    (IDC_DISC_FIND, false, tr("Find profile")),
                    (IDC_DISC_EXPORT, false, tr("Export profile")),
                ]);
                f.edit(tr("Charge"), IDC_DISC_LEVEL, 36);
                f.buttons(&[(IDC_DISC_CONFIRM, false, tr("Confirm level"))]);
                f.note(s.status[s.tab as usize].clone());
            });
            f.card(|f| {
                f.selector(tr("Audio output"), IDC_EQOUT, s.eqout_labels.get(s.eqout_sel).cloned().unwrap_or_default());
                f.note(tr("This choice is used by the EQ simulation."));
                f.buttons(&[(IDC_EQOUT_CHOOSE, false, tr("Save audio output"))]);
                let label = tr("Show experimental software EQ");
                let h = (f.measure.height(&label, Text::Body, f.width - 59) + 10).max(40);
                f.line(h, RKind::Toggle, IDC_EQ_SHOW, label);
                if s.show_eq {
                    f.buttons(&[(IDC_EQ_IMPORT, false, tr("Import AutoEq...")), (IDC_EQ_EXPORT, false, tr("Export ParametricEQ.txt"))]);
                    f.buttons(&[
                        (IDC_EQ_APPLY, true, tr("Simulate EQ")),
                        (IDC_EQ_DISABLE, false, tr("Disable simulation")),
                        (IDC_EQ_RESTORE, false, tr("Restore EQ")),
                    ]);
                }
            });
            if s.tool_result {
                f.card(|f| f.edit(tr("Tool results"), IDC_TOOL_RESULT, 148));
            }
        }
    }
    (f.rows, f.y + 4)
}

fn rows() -> Vec<RRow> {
    let h = wnd();
    let dpi = STATE.with(|s| s.borrow().dpi).max(96);
    let mut rc = RECT::default();
    let _ = unsafe { GetClientRect(h, &mut rc) };
    rows_for(rc.right * 96 / dpi as i32, dpi).0
}

fn relayout() {
    if !wnd().is_invalid() {
        crate::main_window::refresh_pane_layout();
        layout_edits();
        repaint();
    }
}

fn paint(h: HWND, dc: HDC) {
    STATE.with(|slot| {
        let s = slot.borrow();
        let mut rc = RECT::default();
        let _ = unsafe { GetClientRect(h, &mut rc) };
        let (width, height) = ((rc.right * 96 + s.dpi as i32 - 1) / s.dpi as i32, (rc.bottom * 96 + s.dpi as i32 - 1) / s.dpi as i32);
        if width <= 0 || height <= 0 {
            return;
        }
        let mut fonts = Fonts::default();
        let Some(mut buf) = Buffer::new(scale(width + 1, s.dpi), scale(height + 1, s.dpi)) else { return };
        let mut p = Painter::new(&mut buf, &mut fonts, s.dpi, s.dark);
        let focus = unsafe { GetFocus() };
        paint_form(&mut p, &s, rc.right * 96 / s.dpi as i32, height, focus);
        buf.blit(dc);
    });
}

fn paint_form(p: &mut Painter<'_>, s: &State, width: i32, height: i32, focus: HWND) {
    let c = p.color;
    p.fill(BoxRect::new(0, 0, width + 1, height + 1), c.bg);
    for row in build_form(width, s.dpi, s).0 {
        let r = row.bounds;
        let en = !s.disabled.contains(&row.id);
        let hover = row.id != 0 && s.hover == Some(row.id) && en;
        let pressed = hover && s.pressed == Some(row.id);
        let focused = row.id != 0 && s.focus == Some(row.id) && focus == s.wnd;
        match row.kind {
            RKind::Card => p.pill(r, 10, c.card, c.stroke),
            RKind::Tab(active) => p.tab(r, &row.text, active, hover, focused),
            RKind::Note => p.text(r, &row.text, Text::Body, c.dim, DT_LEFT | DT_WORDBREAK | DT_TOP),
            RKind::Label => p.text(r, &row.text, Text::Strong, c.text, DT_LEFT | DT_WORDBREAK | DT_TOP),
            RKind::Selector => p.field(r, &row.text, hover, focused, en),
            RKind::Button(primary) => p.button(r, &row.text, primary, hover, pressed, focused, en),
            RKind::Toggle => p.toggle(r, &row.text, s.show_eq, hover, focused, true),
            RKind::EditCard => {
                let edit_focused = s.edits.iter().any(|(i, eh)| *i == row.id && *eh == focus);
                p.pill(r, 6, c.bg, if edit_focused { c.accent } else { c.stroke });
            }
        }
    }
}

fn position(lp: LPARAM, dpi: u32) -> POINT {
    let convert = |n: i16| i32::from(n) * 96 / dpi.max(1) as i32;
    POINT { x: convert(lp.0 as i16), y: convert((lp.0 >> 16) as i16) }
}

fn hit(point: POINT) -> Option<i32> {
    controls().into_iter().find(|(id, bounds)| item(*id).is_invalid() && bounds.contains(point)).map(|(id, _)| id)
}

fn controls() -> Vec<(i32, BoxRect)> {
    rows().into_iter().filter(|r| r.id != 0 && enabled(r.id)).map(|r| (r.id, r.bounds)).collect()
}

fn move_focus(backward: bool) {
    let list = controls();
    if list.is_empty() {
        return;
    }
    let focused = unsafe { GetFocus() };
    let current = STATE.with(|s| {
        let s = s.borrow();
        s.edits.iter().find(|(_, edit)| *edit == focused).map(|(id, _)| *id).or(s.focus)
    });
    let idx = match (list.iter().position(|(id, _)| Some(*id) == current), backward) {
        (Some(i), false) => (i + 1) % list.len(),
        (Some(i), true) => (i + list.len() - 1) % list.len(),
        (None, false) => 0,
        (None, true) => list.len() - 1,
    };
    let (id, rect) = list[idx];
    STATE.with(|s| s.borrow_mut().focus = Some(id));
    crate::main_window::reveal_pane_rect(rect);
    let edit = item(id);
    unsafe {
        let _ = SetFocus(Some(if edit.is_invalid() { wnd() } else { edit }));
    }
    repaint();
}

/// Mouse and keyboard of the drawn part; the native edits keep their own focus and Tab chain.
fn input(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    unsafe {
        match msg {
            WM_MOUSEMOVE => {
                let next = hit(position(lp, GetDpiForWindow(h).max(96)));
                let changed = STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    if !s.tracking {
                        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                        s.tracking = TrackMouseEvent(&mut t).is_ok();
                    }
                    let old = std::mem::replace(&mut s.hover, next);
                    old != next
                });
                if changed {
                    repaint();
                }
            }
            0x02A3 => {
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.tracking = false;
                    s.hover = None;
                });
                repaint();
            }
            WM_LBUTTONDOWN => {
                let hit = hit(position(lp, GetDpiForWindow(h).max(96)));
                let capture = STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.focus = hit;
                    s.pressed = hit;
                    hit.is_some()
                });
                let _ = SetFocus(Some(h));
                if capture {
                    SetCapture(h);
                }
                repaint();
            }
            WM_LBUTTONUP => {
                let hit = hit(position(lp, GetDpiForWindow(h).max(96)));
                let action = STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.pressed.take().filter(|a| Some(*a) == hit)
                });
                let _ = ReleaseCapture();
                repaint();
                if let Some(id) = action {
                    dispatch(h, id);
                }
            }
            WM_CAPTURECHANGED => {
                STATE.with(|s| s.borrow_mut().pressed = None);
                repaint();
            }
            WM_KEYDOWN => match wp.0 as u16 {
                key if key == VK_TAB.0 => move_focus(GetKeyState(VK_SHIFT.0.into()) < 0),
                key if key == VK_RETURN.0 || key == VK_SPACE.0 => {
                    let id = STATE.with(|s| s.borrow().focus);
                    if let Some(id) = id {
                        dispatch(h, id);
                    } else {
                        move_focus(false);
                    }
                }
                _ => return None,
            },
            WM_CHAR if matches!(wp.0, 9 | 13 | 32) => {}
            WM_DPICHANGED => {
                let dpi = (wp.0 & 0xFFFF) as u32;
                change_dpi(dpi);
                let rect = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(h, None, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOZORDER | SWP_NOACTIVATE);
                layout_edits();
                repaint();
            }
            WM_SIZE => {
                if !wnd().is_invalid() {
                    layout_edits();
                    repaint();
                }
            }
            WM_SETFOCUS | WM_KILLFOCUS => repaint(),
            _ => return None,
        }
    }
    Some(LRESULT(0))
}

/// Places the native edits inside their drawn cards (also after a DPI change).
fn layout_edits() {
    let (edits, dpi) = STATE.with(|s| {
        let s = s.borrow();
        (s.edits.clone(), s.dpi)
    });
    let rows = rows();
    for (id, hwnd) in edits {
        unsafe {
            if let Some(row) = rows.iter().find(|r| r.id == id) {
                let mut r = row.bounds.inset(10, 8);
                if matches!(id, IDC_MODEL | IDC_NAME | IDC_DISC_LEVEL) {
                    r.y += (r.h - 18).max(0) / 2;
                    r.h = 18;
                }
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    scale(r.x, dpi),
                    scale(r.y, dpi),
                    scale(r.w, dpi),
                    scale(r.h, dpi),
                    SWP_SHOWWINDOW | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            } else {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

/// Routes a drawn control to the same WM_COMMAND handlers the native controls used.
fn dispatch(h: HWND, id: i32) {
    if !enabled(id) {
        return;
    }
    let code = match id {
        TAB_DIAGNOSTICS | TAB_SUPPORT | TAB_TOOLS => {
            STATE.with(|slot| {
                let mut s = slot.borrow_mut();
                let next = match id {
                    TAB_DIAGNOSTICS => ReportTab::Diagnostics,
                    TAB_SUPPORT => ReportTab::Support,
                    _ => ReportTab::Tools,
                };
                if s.tab != next {
                    s.tab = next;
                    s.hover = None;
                }
            });
            if id == TAB_TOOLS {
                fill_eq_outputs();
            } else {
                relayout();
            }
            crate::main_window::reveal_pane_rect(BoxRect::new(0, 0, 1, 1));
            return;
        }
        IDC_DEVICE | IDC_TYPE | IDC_EQOUT => {
            let (labels, sel) = STATE.with(|s| {
                let s = s.borrow();
                let (labels, sel) = match id {
                    IDC_DEVICE => (s.device_labels.clone(), s.device_sel),
                    IDC_TYPE => (types().to_vec(), s.type_sel),
                    _ => (s.eqout_labels.clone(), s.eqout_sel),
                };
                (labels, sel)
            });
            let Some(rect) = rows().into_iter().find(|r| r.id == id).map(|r| r.bounds) else { return };
            let dpi = STATE.with(|s| s.borrow().dpi);
            let mut at = POINT { x: scale(rect.x, dpi), y: scale(rect.bottom(), dpi) };
            let _ = unsafe { ClientToScreen(h, &mut at) };
            let dark = STATE.with(|s| s.borrow().dark);
            let Some(next) = crate::ui::popup_choice(h, &labels, sel, at, dark) else { return };
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                match id {
                    IDC_DEVICE => s.device_sel = next,
                    IDC_TYPE => s.type_sel = next,
                    _ => s.eqout_sel = next,
                }
            });
            CBN_SELCHANGE
        }
        IDC_EQ_SHOW => {
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.show_eq = !s.show_eq;
            });
            BN_CLICKED
        }
        _ => BN_CLICKED,
    };
    send(h, WM_COMMAND, id as usize | ((code as usize) << 16), 0);
}

fn selected() -> Option<Candidate> {
    STATE.with(|s| {
        let s = s.borrow();
        s.scanned.then(|| s.cands.get(s.device_sel).cloned()).flatten()
    })
}

fn device_chosen() -> bool {
    STATE.with(|s| s.borrow().scanned)
}

fn current() -> (Request, Option<Candidate>) {
    let t = STATE.with(|s| s.borrow().type_sel);
    let kind = TYPES.get(t).copied().unwrap_or("other");
    let r = Request {
        model: text(IDC_MODEL).chars().take(MODEL_MAX).collect(),
        name: text(IDC_NAME).chars().take(NAME_MAX).collect(),
        kind: kind.into(),
        notes: text(IDC_NOTES).replace("\r\n", "\n").chars().take(NOTES_MAX).collect(),
    };
    (r, selected())
}

fn issue() -> (String, String) {
    let (r, c) = current();
    let title = report::issue_title(&r, c.as_ref());
    let body = report::issue_body(&r, c.as_ref(), &report::windows_build(), &crate::install::version_label());
    (title, body)
}

// ---- passive battery discovery -----------------------------------------------------------------

/// Starts a read-only listen on the first vendor service collection of the selected device.
/// No output or feature report is ever sent; keyboard/mouse/voice collections are never opened.
fn start_discovery(h: HWND) {
    let Some(c) = selected() else { return };
    if c.vid == 0 {
        return;
    }
    let Some(coll) =
        crate::hid::enum_hid().into_iter().find(|k| k.vid == c.vid && k.pid == c.pid && crate::discover::is_service_collection(k.page()) && k.in_len() > 0)
    else {
        set_text(IDC_STATUS, "No vendor service collection with input reports found for this device - nothing to listen to.");
        return;
    };
    let session = std::sync::Arc::new(std::sync::Mutex::new(crate::discover::Session {
        vid: c.vid,
        pid: c.pid,
        page: coll.page(),
        usage: coll.usage(),
        path: coll.path.clone(),
        listening: true,
        ..Default::default()
    }));
    STATE.with(|s| s.borrow_mut().disc = Some(session.clone()));
    enable(IDC_DISC_LISTEN, false);
    enable(IDC_DISC_CONFIRM, false);
    enable(IDC_DISC_FIND, false);
    enable(IDC_DISC_EXPORT, false);
    set_text(
        IDC_STATUS,
        &format!(
            "Listening passively for {} s on {:04X}:{:04X} (page {:04X}). Nothing is sent to the device.",
            crate::discover::LISTEN_SECS,
            c.vid,
            c.pid,
            coll.page()
        ),
    );
    let hv = h.0 as usize;
    std::thread::spawn(move || {
        if let Some(dev) = crate::hid::HidDev::open_read_only(&coll) {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(crate::discover::LISTEN_SECS);
            while std::time::Instant::now() < end {
                if let Some(data) = dev.read(500) {
                    let o = crate::discover::Observation { at: crate::history::now_secs(), path: coll.path.clone(), data };
                    session.lock().unwrap_or_else(|e| e.into_inner()).push(o);
                }
            }
        }
        let _ = unsafe { PostMessageW(Some(HWND(hv as *mut c_void)), WM_DISC_DONE, WPARAM(0), LPARAM(0)) };
    });
}

fn confirm_discovery() {
    let level: i32 = match text(IDC_DISC_LEVEL).trim().parse() {
        Ok(v) if (0..=100).contains(&v) => v,
        _ => {
            set_text(IDC_STATUS, "Enter the level the device shows right now (0-100), then click Confirm %.");
            return;
        }
    };
    let n = STATE.with(|s| {
        s.borrow().disc.as_ref().map(|d| {
            let mut d = d.lock().unwrap_or_else(|e| e.into_inner());
            d.confirm(level, crate::history::now_secs());
            d.confirmations.len()
        })
    });
    let Some(n) = n else { return };
    set_text(
        IDC_STATUS,
        &format!(
            "Level {level}% confirmed ({n} confirmation(s)). To verify, the device must show a DIFFERENT level later: change it (charge/discharge), then confirm again and click Find."
        ),
    );
}

fn find_discovery() {
    let result = STATE.with(|s| {
        s.borrow().disc.as_ref().map(|d| {
            let mut d = d.lock().unwrap_or_else(|e| e.into_inner());
            d.analyze();
            (d.candidates.clone(), d.confirmations.iter().map(|c| c.level).collect::<Vec<_>>())
        })
    });
    let Some((candidates, levels)) = result else { return };
    if candidates.is_empty() {
        enable(IDC_DISC_EXPORT, false);
        set_text(
            IDC_STATUS,
            "No candidate field found. Listen again while the device reports, and confirm two different known levels (at least a few reports at each).",
        );
        return;
    }
    let mut diag = format!("Passive discovery: {} candidate field(s) - verify on the device before use:\n", candidates.len());
    for f in &candidates {
        diag += &format!("  report 0x{:02X}, byte {} (matched {} and {} times at levels {:?})\n", f.report_id, f.offset, f.matches1, f.matches2, levels);
    }
    if candidates.len() > 1 {
        diag += "Several fields match (conflict): all are kept as candidates; none is chosen automatically.\n";
    }
    show_tool_result(&diag.replace('\n', "\r\n"));
    enable(IDC_DISC_EXPORT, true);
    set_text(IDC_STATUS, "Candidates found (shown under Tool results). Export a minimal profile - it contains no serial, address or raw reports.");
}

fn save_profile_dialog(owner: HWND) -> Option<std::path::PathBuf> {
    use windows::Win32::UI::Controls::Dialogs::{GetSaveFileNameW, OFN_EXPLORER, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW};
    let mut file = [0u16; 1024];
    let default = HSTRING::from("BatteryHub-profile.json");
    let n = default.len().min(file.len() - 1);
    unsafe { std::ptr::copy_nonoverlapping(default.as_ptr(), file.as_mut_ptr(), n) };
    let filter: Vec<u16> = "JSON profile (*.json)\0*.json\0All files (*.*)\0*.*\0\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrDefExt: w!("json"),
        Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT,
        ..Default::default()
    };
    if !unsafe { GetSaveFileNameW(&mut ofn) }.as_bool() {
        return None;
    }
    let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    Some(std::path::PathBuf::from(String::from_utf16_lossy(&file[..end])))
}

fn export_discovery(h: HWND) {
    let data = STATE.with(|s| {
        s.borrow().disc.as_ref().map(|d| {
            let d = d.lock().unwrap_or_else(|e| e.into_inner());
            let levels: Vec<i32> = d.confirmations.iter().map(|c| c.level).collect();
            let profiles: Vec<String> =
                d.candidates.iter().map(|f| crate::discover::export_profile(d.vid, d.pid, d.page, d.usage, f, &levels).trim().to_string()).collect();
            (profiles, d.vid, d.pid)
        })
    });
    let Some((profiles, vid, pid)) = data else { return };
    if profiles.is_empty() {
        return;
    }
    let Some(path) = save_profile_dialog(h) else { return };
    let text = if profiles.len() == 1 { format!("{}\n", profiles[0]) } else { format!("[{}]\n", profiles.join(",")) };
    match std::fs::write(&path, text) {
        Ok(()) => {
            set_text(IDC_STATUS, &format!("Candidate profile for {vid:04X}:{pid:04X} saved to {} - no serial, address or raw reports inside.", path.display()))
        }
        Err(e) => set_text(IDC_STATUS, &format!("Could not save the profile: {e}")),
    }
}

// ---- software EQ prototype (simulation) ----------------------------------------------------------

fn open_autoeq_dialog(owner: HWND) -> Option<std::path::PathBuf> {
    use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW};
    let mut file = [0u16; 1024];
    let filter: Vec<u16> = "AutoEq parametric (*.txt)\0*.txt\0All files (*.*)\0*.*\0\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return None;
    }
    let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    Some(std::path::PathBuf::from(String::from_utf16_lossy(&file[..end])))
}

fn eq_import(h: HWND) {
    let Some(path) = open_autoeq_dialog(h) else { return };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            set_text(IDC_STATUS, &format!("Could not read the file: {e}"));
            return;
        }
    };
    match crate::eq_param::parse_autoeq(&text) {
        Ok(c) => {
            show_tool_result(&crate::eq_param::preview(&c).replace('\n', "\r\n"));
            STATE.with(|s| s.borrow_mut().eq_curve = Some(c));
            enable(IDC_EQ_APPLY, true);
            enable(IDC_EQ_EXPORT, true);
            set_text(
                IDC_STATUS,
                "AutoEq curve imported (preview under Tool results). Apply runs a simulation on the chosen output only - no real sound is changed.",
            );
        }
        Err(e) => set_text(IDC_STATUS, &format!("Not a valid AutoEq parametric file: {e}. Nothing was applied.")),
    }
}

/// Exports the imported parametric curve back to AutoEq's ParametricEQ.txt text (round-trip).
fn eq_export(h: HWND) {
    let Some(curve) = STATE.with(|s| s.borrow().eq_curve.clone()) else {
        set_text(IDC_STATUS, "Import an AutoEq curve first, then export it.");
        return;
    };
    use windows::Win32::UI::Controls::Dialogs::{GetSaveFileNameW, OFN_EXPLORER, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW};
    let mut file = [0u16; 1024];
    let default = HSTRING::from("ParametricEQ.txt");
    let n = default.len().min(file.len() - 1);
    unsafe { std::ptr::copy_nonoverlapping(default.as_ptr(), file.as_mut_ptr(), n) };
    let filter: Vec<u16> = "AutoEq parametric (*.txt)\0*.txt\0All files (*.*)\0*.*\0\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: h,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrDefExt: w!("txt"),
        Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT,
        ..Default::default()
    };
    if !unsafe { GetSaveFileNameW(&mut ofn) }.as_bool() {
        return;
    }
    let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    let path = std::path::PathBuf::from(String::from_utf16_lossy(&file[..end]));
    match std::fs::write(&path, crate::eq_param::to_text(&curve)) {
        Ok(()) => set_text(IDC_STATUS, &format!("Parametric curve exported to {} (AutoEq text).", path.display())),
        Err(e) => set_text(IDC_STATUS, &format!("Could not export the curve: {e}")),
    }
}

fn eq_apply() {
    let Some(curve) = STATE.with(|s| s.borrow().eq_curve.clone()) else { return };
    let chosen = crate::audio_out::chosen_id();
    let result = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.eq_sim.present = crate::audio_out::render_outputs();
        crate::eq_param::apply_to_selected(&mut s.eq_sim, chosen.as_deref(), &curve).map(|prev| s.eq_previous = prev)
    });
    match result {
        Ok(()) => {
            enable(IDC_EQ_DISABLE, true);
            enable(IDC_EQ_RESTORE, true);
            set_text(IDC_STATUS, "Applied in the simulation to the chosen output. No APO is installed and no real audio setting was changed.");
        }
        Err(e) => set_text(IDC_STATUS, &e),
    }
}

fn eq_disable() {
    let chosen = crate::audio_out::chosen_id();
    let result = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.eq_sim.present = crate::audio_out::render_outputs();
        crate::eq_param::disable_selected(&mut s.eq_sim, chosen.as_deref())
    });
    set_text(
        IDC_STATUS,
        &match result {
            Ok(()) => "EQ disabled in the simulation on the chosen output.".to_string(),
            Err(e) => e,
        },
    );
}

fn eq_restore() {
    let result = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.eq_sim.present = crate::audio_out::render_outputs();
        let Some(out) = crate::audio_out::selected(&s.eq_sim.present, crate::audio_out::chosen_id().as_deref()).map(|o| o.id.clone()) else {
            return Err("the chosen output is not present".to_string());
        };
        let previous = s.eq_previous.clone();
        crate::eq_param::restore(&mut s.eq_sim, &out, previous.as_ref())
    });
    set_text(
        IDC_STATUS,
        &match result {
            Ok(()) => "Previous EQ state restored in the simulation.".to_string(),
            Err(e) => e,
        },
    );
}

fn update_preview() {
    let (r, c) = current();
    let (title, body) = issue();
    let shown = if r.model.is_empty() { "(type the device name)".to_string() } else { title };
    set_text(IDC_PREVIEW, &format!("Title: {shown}\n\n{body}").replace('\n', "\r\n"));
    enable(IDC_SEND, device_chosen() && r.model.chars().count() >= 2);
    // Bluetooth pairing help only for a Bluetooth device; the per-model report only when the
    // charge of the picked device is not being read.
    enable(IDC_BT_SETTINGS, c.as_ref().is_some_and(|c| c.bluetooth));
    let live = STATE.with(|s| s.borrow().live.clone());
    let read = c.as_ref().is_some_and(|c| {
        live.iter().any(|l| {
            let matches = if c.vid != 0 { l.vid == c.vid && l.pid == c.pid } else { c.bluetooth && !l.name.is_empty() && l.name.eq_ignore_ascii_case(&c.name) };
            matches && l.percent >= 0
        })
    });
    enable(IDC_COPY_MODEL, device_chosen() && r.model.chars().count() >= 2 && !read);
    // Passive discovery works on HID devices with a vendor service collection (not Bluetooth).
    enable(IDC_DISC_LISTEN, c.as_ref().is_some_and(|c| c.vid != 0));
}

fn update_diag() {
    let c = selected();
    let live = STATE.with(|s| s.borrow().live.clone());
    set_text(IDC_DIAG, &report::diagnosis(c.as_ref(), &live).replace('\n', "\r\n"));
}

/// Lists active render outputs (read-only) and preselects the saved explicit choice, if present.
fn fill_eq_outputs() {
    let outs = crate::audio_out::render_outputs();
    let labels: Vec<String> = outs.iter().map(|o| if o.default { format!("{}  (default)", o.name) } else { o.name.clone() }).collect();
    let saved = crate::audio_out::chosen_id();
    let idx = crate::audio_out::selected(&outs, saved.as_deref()).and_then(|o| outs.iter().position(|x| x.id == o.id)).unwrap_or(0);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.eq_outs = outs;
        s.eqout_labels = labels;
        s.eqout_sel = idx;
    });
    let present = STATE.with(|slot| !slot.borrow().eq_outs.is_empty());
    enable(IDC_EQOUT, present);
    enable(IDC_EQOUT_CHOOSE, present);
    relayout();
}

fn on_device_changed() {
    let c = selected();
    set_text(IDC_MODEL, c.as_ref().map(|c| c.name.as_str()).unwrap_or(""));
    let t = c.as_ref().map(|c| c.type_index()).unwrap_or(TYPES.len() - 1);
    STATE.with(|s| s.borrow_mut().type_sel = t);
    update_diag();
    update_preview();
    relayout();
}

fn fill_devices(list: Vec<Candidate>) {
    let mut labels: Vec<String> = list.iter().map(|c| c.label()).collect();
    labels.push(tr("My device is not in this list"));
    let (changed, fallback_name) = STATE.with(|slot| {
        let mut s = slot.borrow_mut();
        let was_scanned = s.scanned;
        let preserve = s.preserve.take();
        let preferred = s.preferred.take();
        s.cands = list;
        s.scanned = true;
        s.device_labels = labels;
        if was_scanned {
            s.device_sel = preserve.as_ref().and_then(|label| s.cands.iter().position(|c| c.label() == *label)).unwrap_or(s.cands.len());
        }
        let fallback_name = preferred.and_then(|(name, ids)| {
            let exact = unique_candidate(&s.cands, |c| c.name.eq_ignore_ascii_case(&name) && ids.is_none_or(|id| id == (c.vid, c.pid)));
            let by_hardware = || ids.and_then(|id| unique_candidate(&s.cands, |c| id == (c.vid, c.pid)));
            s.device_sel = exact.or_else(by_hardware).unwrap_or(s.cands.len());
            (s.device_sel == s.cands.len()).then_some(name)
        });
        (!was_scanned || (preserve.is_some() && s.device_sel == s.cands.len()), fallback_name)
    });
    enable(IDC_DEVICE, true);
    enable(IDC_RECHECK, true);
    set_status(ReportTab::Diagnostics, "");
    if changed {
        on_device_changed();
    } else {
        update_diag();
        update_preview();
    }
    if let Some(name) = fallback_name {
        set_text(IDC_MODEL, &name);
    }
    update_preview();
}

fn unique_candidate(list: &[Candidate], matches: impl Fn(&Candidate) -> bool) -> Option<usize> {
    let mut candidates = list.iter().enumerate().filter(|(_, c)| matches(c));
    let (index, _) = candidates.next()?;
    candidates.next().is_none().then_some(index)
}

fn copy_to_clipboard(hwnd: HWND, text: &str) -> bool {
    let wide: Vec<u16> = text.replace('\n', "\r\n").encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let mut ok = false;
        if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let p = GlobalLock(mem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(mem);
                ok = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))).is_ok();
            }
            if !ok {
                let _ = GlobalFree(Some(mem));
            }
        }
        let _ = CloseClipboard();
        ok
    }
}

/// Light or dark, following the Windows app theme: title bar, background, text, edit boxes, lists,
/// buttons and scroll bars. Called at start and whenever the theme changes.
fn apply_theme(h: HWND) {
    let theme = crate::gui::Theme::workspace_current();
    let dark = theme.dark;
    unsafe {
        crate::gui::style_frame(h, &theme);
        crate::ui::set_menu_theme(h, dark);
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.dark = dark;
            for b in [s.bg, s.ctl] {
                if !b.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(b.0));
                }
            }
            s.bg = CreateSolidBrush(theme.bg);
            s.ctl = CreateSolidBrush(theme.bg);
        });
        // The native edits: dark or normal scroll bars / caret, colours come from WM_CTLCOLOREDIT.
        let edits = STATE.with(|s| s.borrow().edits.clone());
        for (_, c) in edits {
            let _ = SetWindowTheme(c, if dark { w!("DarkMode_CFD") } else { w!("Explorer") }, PCWSTR::null());
            let _ = InvalidateRect(Some(c), None, true);
        }
        let _ = InvalidateRect(Some(h), None, true);
    }
}

/// Text and background of the native edits (WM_CTLCOLOR*): the card colour of the app palette.
fn control_colors(wp: WPARAM) -> LRESULT {
    STATE.with(|s| {
        let s = s.borrow();
        let dc = HDC(wp.0 as *mut c_void);
        unsafe {
            let theme = crate::gui::Theme::workspace(s.dark);
            SetTextColor(dc, theme.text);
            SetBkColor(dc, theme.bg);
            LRESULT(s.ctl.0 as isize)
        }
    })
}

fn scan_in_background(hwnd: HWND) {
    let result = Arc::new(Mutex::new(None));
    STATE.with(|slot| slot.borrow_mut().scan_result = Some(Arc::clone(&result)));
    let hwnd = hwnd.0 as usize;
    std::thread::spawn(move || {
        let list = report::scan();
        *result.lock().unwrap_or_else(|e| e.into_inner()) = Some(list);
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), WM_CANDIDATES, WPARAM(0), LPARAM(0));
        }
    });
}

extern "system" fn proc_(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                let dpi = GetDpiForWindow(h);
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.wnd = h;
                    s.dpi = if dpi == 0 { 96 } else { dpi };
                    s.font = make_font(s.dpi);
                });
                create_controls();
                apply_theme(h);
                let fresh = STATE.with(|state| state.borrow().refresh.as_ref().map(|refresh| refresh()));
                if let Some(live) = fresh {
                    set_live_devices(live);
                }
                scan_in_background(h);
                LRESULT(0)
            }
            WM_CANDIDATES => {
                let list = STATE.with(|slot| {
                    let state = slot.borrow();
                    state.scan_result.as_ref()?.lock().unwrap_or_else(|e| e.into_inner()).take()
                });
                if let Some(list) = list {
                    fill_devices(list);
                }
                LRESULT(0)
            }
            WM_DISC_DONE => {
                let n = STATE.with(|s| s.borrow().disc.as_ref().map(|d| d.lock().unwrap_or_else(|e| e.into_inner()).observations.len()).unwrap_or(0));
                STATE.with(|s| {
                    if let Some(d) = &s.borrow().disc {
                        d.lock().unwrap_or_else(|e| e.into_inner()).listening = false
                    }
                });
                enable(IDC_DISC_LISTEN, true);
                enable(IDC_DISC_CONFIRM, n > 0);
                enable(IDC_DISC_FIND, n > 0);
                set_status(ReportTab::Tools, &format!("Listening finished: {n} reports. Confirm two different levels, then choose Find profile."));
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                let area = if lp.0 != 0 { PCWSTR(lp.0 as *const u16).to_string().unwrap_or_default() } else { String::new() };
                if lp.0 == 0 || area == "ImmersiveColorSet" {
                    apply_theme(h);
                }
                DefWindowProcW(h, msg, wp, lp)
            }
            WM_COMMAND => {
                let id = (wp.0 & 0xFFFF) as i32;
                let code = ((wp.0 >> 16) & 0xFFFF) as u32;
                match id {
                    IDC_CLOSE => {
                        let _ = SendMessageW(h, WM_CLOSE, None, None);
                    }
                    IDC_DEVICE if code == CBN_SELCHANGE => on_device_changed(),
                    IDC_TYPE if code == CBN_SELCHANGE => update_preview(),
                    IDC_MODEL | IDC_NAME | IDC_NOTES if code == EN_CHANGE => update_preview(),
                    IDC_SEND | 1 /* IDOK: Enter */ => {
                        if enabled(IDC_SEND) {
                            // Requests go to the device-requests forum on Discord: the request is
                            // copied, the forum opened, and the user makes a post for the device.
                            let (title, body) = issue();
                            let copied = copy_to_clipboard(h, &report::discord_message(&title, &body));
                            let r = ShellExecuteW(None, w!("open"), &HSTRING::from(report::REQUESTS_CHANNEL), None, None, SW_SHOWNORMAL);
                            let opened = r.0 as isize > 32;
                            set_text(
                                IDC_STATUS,
                                match (copied, opened) {
                                    (true, true) => {
                                        "Copied! Discord opens the device-requests forum: click New Post, use the device's \
                                         name as the title, paste the request (Ctrl+V) and post it. Thank you!"
                                    }
                                    (true, false) => {
                                        "Copied! Open discord.gg/ST5YWwcCxb (the device-requests forum), click New Post, use the \
                                         device's name as the title and paste the request (Ctrl+V). Thank you!"
                                    }
                                    _ => "Couldn't copy the request. Please try again.",
                                },
                            );
                        }
                    }
                    IDC_EQOUT_CHOOSE => {
                        // Explicit, opt-in choice of an output for a future EQ. Stores only the
                        // id/name; it changes no volume, effect, default device or sound.
                        let i = STATE.with(|s| s.borrow().eqout_sel);
                        let o = STATE.with(|s| s.borrow().eq_outs.get(i).cloned());
                        if let Some(o) = o {
                            crate::audio_out::choose(&o.id, &o.name);
                            set_text(IDC_STATUS, &format!("Saved \"{}\" as the output for a future EQ. Nothing is applied to sound now.", o.name));
                        }
                    }
                    IDC_BT_SETTINGS => {
                        // Opens Windows' own Bluetooth page; nothing is paired or changed here.
                        let r = ShellExecuteW(None, w!("open"), w!("ms-settings:bluetooth"), None, None, SW_SHOWNORMAL);
                        set_text(
                            IDC_STATUS,
                            if r.0 as isize > 32 {
                                "Windows Bluetooth settings opened. Connect the device there, then click Re-check to see its state here."
                            } else {
                                "Could not open Windows settings. Open Settings > Bluetooth & devices manually, connect the device, then click Re-check."
                            },
                        );
                    }
                    IDC_RECHECK => {
                        // Fresh battery states from the running widget (if any), then a new scan
                        // of what Windows sees. The picked device stays selected.
                        let fresh = STATE.with(|s| s.borrow().refresh.as_ref().map(|f| f()));
                        if let Some(live) = fresh {
                            STATE.with(|s| s.borrow_mut().live = live);
                        }
                        let label = selected().map(|c| c.label());
                        STATE.with(|s| s.borrow_mut().preserve = label);
                        set_status(ReportTab::Diagnostics, &tr("Scanning devices..."));
                        update_diag();
                        scan_in_background(h);
                    }
                    IDC_COPY_MODEL => {
                        // The report for the selected model only; the preview shows exactly what
                        // is copied before the user pastes it anywhere.
                        let (title, body) = issue();
                        set_text(IDC_PREVIEW, &format!("Title: {title}\n\n{body}").replace('\n', "\r\n"));
                        let done = copy_to_clipboard(h, &report::discord_message(&title, &body));
                        set_text(
                            IDC_STATUS,
                            if done {
                                "The report for this model is copied - it is shown above, exactly as copied. Paste it into your device request."
                            } else {
                                "Couldn't copy the report. Please try again."
                            },
                        );
                    }
                    IDC_DISC_LISTEN => start_discovery(h),
                    IDC_DISC_CONFIRM => confirm_discovery(),
                    IDC_DISC_FIND => find_discovery(),
                    IDC_DISC_EXPORT => export_discovery(h),
                    IDC_EQ_SHOW if code == BN_CLICKED => {
                        let on = STATE.with(|s| s.borrow().show_eq);
                        crate::util::reg_set_dword(crate::install::TASKBAR.settings_key, EQ_SHOW_VALUE, u32::from(on));
                        set_eq_visible(on);
                        set_text(IDC_STATUS, if on {
                            "Experimental EQ shown. This is a simulation on the chosen output - no APO is installed and no real sound is changed."
                        } else {
                            "Experimental EQ hidden. Hardware N9 presets and game rules are unaffected."
                        });
                    }
                    IDC_EQ_IMPORT => eq_import(h),
                    IDC_EQ_EXPORT => eq_export(h),
                    IDC_EQ_APPLY => eq_apply(),
                    IDC_EQ_DISABLE => eq_disable(),
                    IDC_EQ_RESTORE => eq_restore(),
                    IDC_COPY => {
                        let (title, body) = issue();
                        let sel = selected();
                        let all = STATE.with(|s| report::full_report(&s.borrow().cands, sel.as_ref(), &title, &body));
                        let done = copy_to_clipboard(h, &all);
                        set_text(
                            IDC_STATUS,
                            if done {
                                "The full report (with every device BatteryHub sees) is copied. Paste it on Discord if \
                                 we ask for more details."
                            } else {
                                "Couldn't copy to the clipboard. Please try again."
                            },
                        );
                    }
                    _ => return DefWindowProcW(h, msg, wp, lp),
                }
                LRESULT(0)
            }
            WM_PRINTCLIENT => {
                paint(h, HDC(wp.0 as *mut c_void));
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                paint(h, dc);
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => control_colors(wp),
            WM_ERASEBKGND => LRESULT(1),
            WM_CLOSE => {
                if GetWindowLongPtrW(h, GWL_STYLE) & WS_CHILD.0 as isize != 0 {
                    crate::main_window::close_pane();
                } else {
                    let _ = DestroyWindow(h);
                }
                LRESULT(0)
            }
            WM_MEASUREITEM if crate::ui::measure_menu_item(lp) => LRESULT(1),
            WM_DRAWITEM if crate::ui::draw_menu_item(lp) => LRESULT(1),
            WM_DPICHANGED_AFTERPARENT => {
                change_dpi(GetDpiForWindow(h));
                layout_edits();
                repaint();
                LRESULT(0)
            }
            WM_DESTROY => {
                let old = STATE.with(|slot| {
                    let mut state = slot.borrow_mut();
                    let mut old = std::mem::take(&mut *state);
                    state.live = std::mem::take(&mut old.live);
                    state.refresh = old.refresh.take();
                    old
                });
                for o in [HGDIOBJ(old.font.0), HGDIOBJ(old.bg.0), HGDIOBJ(old.ctl.0)] {
                    if !o.is_invalid() {
                        let _ = DeleteObject(o);
                    }
                }
                LRESULT(0)
            }
            _ => input(h, msg, wp, lp).unwrap_or_else(|| DefWindowProcW(h, msg, wp, lp)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> State {
        State {
            device_labels: vec!["ATK N9 Ultra dongle (373B:1204)".into()],
            eqout_labels: vec!["Динамики гарнитуры ATK N9 Ultra — Realtek Digital Audio".into()],
            type_sel: 2,
            show_eq: true,
            tool_result: true,
            ..State::default()
        }
    }

    #[test]
    fn report_controls_fit_without_overlapping_in_compact_and_wide_panes() {
        for tab in [ReportTab::Diagnostics, ReportTab::Support, ReportTab::Tools] {
            for (width, dpi) in [(400, 96), (553, 144), (780, 192)] {
                let state = State { tab, ..sample() };
                let (rows, height) = build_form(width, dpi, &state);
                let controls: Vec<_> = rows.iter().filter(|r| r.id != 0).collect();
                for (i, row) in controls.iter().enumerate() {
                    let r = row.bounds;
                    assert!(r.x >= 0 && r.right() <= width && r.bottom() <= height, "control {} outside its pane", row.id);
                    for next in &controls[i + 1..] {
                        let n = next.bounds;
                        assert!(r.right() <= n.x || n.right() <= r.x || r.bottom() <= n.y || n.bottom() <= r.y, "overlap {} and {}", row.id, next.id);
                    }
                }
                let ids: Vec<_> = controls.iter().map(|r| r.id).collect();
                assert_eq!(ids.contains(&IDC_DIAG), tab == ReportTab::Diagnostics);
                assert_eq!(ids.contains(&IDC_PREVIEW), tab == ReportTab::Support);
                assert_eq!(ids.contains(&IDC_EQOUT_CHOOSE), tab == ReportTab::Tools);
                assert_eq!(ids.contains(&IDC_TOOL_RESULT), tab == ReportTab::Tools);
            }
        }
    }

    #[test]
    #[ignore = "writes diagnostics QA frames to target/main-window-preview"]
    fn capture_diagnostics() {
        crate::i18n::set_language("ru");
        let target = std::path::Path::new("target/main-window-preview");
        std::fs::create_dir_all(target).unwrap();
        for (tab, name) in [(ReportTab::Diagnostics, "diagnostics"), (ReportTab::Support, "support"), (ReportTab::Tools, "tools")] {
            for dark in [true, false] {
                let (width, dpi) = (600, 96);
                let state = State { tab, dark, dpi, ..sample() };
                let (rows, height) = build_form(width, dpi, &state);
                let mut buf = Buffer::new(width, height).unwrap();
                let mut fonts = Fonts::default();
                let mut painter = Painter::new(&mut buf, &mut fonts, dpi, dark);
                paint_form(&mut painter, &state, width, height, HWND::default());
                let ink = painter.color.text;
                for row in rows.iter().filter(|r| matches!(r.kind, RKind::EditCard)) {
                    let demo = match row.id {
                        IDC_DIAG => "Подключение: приёмник 2,4 ГГц.\nBatteryHub получает заряд: 60%.\nАппаратный эквалайзер доступен (ATK N9 Ultra).",
                        IDC_TOOL_RESULT => "Профиль найден. Проверьте два измерения заряда перед экспортом.",
                        IDC_PREVIEW => "Title: ATK N9 Ultra\n\n### Device\nATK N9 Ultra",
                        IDC_MODEL => "ATK N9 Ultra",
                        _ => "",
                    };
                    painter.text(row.bounds.inset(10, 9), demo, Text::Body, ink, DT_LEFT | DT_WORDBREAK);
                }
                let mut bmp = Vec::new();
                let bytes = (width * height * 4) as u32;
                bmp.extend_from_slice(b"BM");
                for part in [54 + bytes, 0, 54, 40, width as u32, (-height) as u32] {
                    bmp.extend_from_slice(&part.to_le_bytes());
                }
                bmp.extend_from_slice(&1u16.to_le_bytes());
                bmp.extend_from_slice(&32u16.to_le_bytes());
                bmp.extend_from_slice(&[0; 24]);
                for pixel in buf.px() {
                    bmp.extend_from_slice(&pixel.to_le_bytes());
                }
                let theme = if dark { "dark" } else { "light" };
                std::fs::write(target.join(format!("report-{name}-{theme}.bmp")), bmp).unwrap();
            }
        }
    }
}
