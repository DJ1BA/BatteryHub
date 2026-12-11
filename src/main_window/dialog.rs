//! The main window's dialogs (device order, widget placement, versions) on the same owner-drawn
//! canvas as the sections: one palette, one typography, the same mouse and keyboard behaviour.
use super::surface::select_popup;
use super::*;
use crate::gui::{BoxRect, Painter, Text};
use crate::gui::{Buffer, Fonts};
use windows::Win32::Graphics::Gdi::{BeginPaint, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, EndPaint, HDC, PAINTSTRUCT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_END, VK_HOME, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};

const PAD: i32 = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Order,
    Placement,
    Versions,
}

impl Kind {
    fn size(self) -> (i32, i32) {
        match self {
            Kind::Order => (340, 330),
            Kind::Placement => (360, 344),
            Kind::Versions => (460, 560),
        }
    }

    fn list_id(self) -> i32 {
        match self {
            Kind::Order => IDC_ORD_LIST,
            Kind::Versions => IDC_VER_LIST,
            Kind::Placement => 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Cmd(i32),
    Row(usize),
}

enum DKind {
    Heading,
    Card,
    ListRow(usize),
    Button(bool),
    Toggle,
    Selector(String),
    Stepper(String),
    Notes,
}

struct DRow {
    bounds: BoxRect,
    kind: DKind,
    act: Option<Act>,
    a: Option<(i32, BoxRect)>,
    b: Option<(i32, BoxRect)>,
}

pub(super) struct Dlg {
    kind: Kind,
    wnd: HWND,
    dpi: u32,
    dark: bool,
    list: Vec<String>,
    sel: usize,
    lock: bool,
    pos: usize,
    mon: usize,
    mon_labels: Vec<String>,
    off_x: u32,
    off_y: i32,
    notes: String,
    hover: Option<Act>,
    focus: Option<Act>,
    pressed: Option<Act>,
    scroll: i32,
    tracking: bool,
}

thread_local! {
    static DLGS: RefCell<Vec<Dlg>> = const { RefCell::new(Vec::new()) };
}

fn with<T>(h: HWND, f: impl FnOnce(&mut Dlg) -> T) -> Option<T> {
    DLGS.with(|ds| ds.borrow_mut().iter_mut().find(|d| d.wnd == h).map(f))
}

pub(super) fn create(h: HWND, kind: Kind) {
    let dpi = unsafe { GetDpiForWindow(h) }.max(96);
    let dark = crate::gui::Theme::workspace_current().dark;
    crate::gui::style_frame(h, &crate::gui::Theme::workspace_current());
    let mut dlg = Dlg {
        kind,
        wnd: h,
        dpi,
        dark,
        list: Vec::new(),
        sel: 0,
        lock: dword("LockDeviceOrder").unwrap_or(0) != 0,
        pos: 0,
        mon: 0,
        mon_labels: Vec::new(),
        off_x: 0,
        off_y: 0,
        notes: String::new(),
        hover: None,
        focus: None,
        pressed: None,
        scroll: 0,
        tracking: false,
    };
    match kind {
        Kind::Order => {
            dlg.list = ORDER_KEYS.with(|k| k.borrow().iter().map(|key| order_name(key)).collect());
        }
        Kind::Placement => {
            dlg.pos = match dword("WidgetLeft").unwrap_or(0) {
                1 => 2,
                2 => 1,
                3 => 3,
                _ => 0,
            };
            let choices = monitor_choices();
            let cur = current_monitor_choice();
            dlg.mon = choices.iter().position(|(v, _)| v.eq_ignore_ascii_case(&cur)).unwrap_or(0);
            dlg.mon_labels = choices.into_iter().map(|(_, label)| label).collect();
            dlg.off_x = dword("TaskbarOffset").unwrap_or(0);
            dlg.off_y = dword("TaskbarOffsetY").unwrap_or(0) as i32;
        }
        Kind::Versions => {
            dlg.list = crate::releases::HISTORY
                .iter()
                .map(|r| {
                    let mark = if r.version == crate::install::VERSION { "  ✓" } else { "" };
                    format!("v{}  ({}){}", r.version, r.date, mark)
                })
                .collect();
            dlg.notes = notes_for(0);
        }
    }
    DLGS.with(|ds| ds.borrow_mut().push(dlg));
    repaint(h);
}

fn notes_for(sel: usize) -> String {
    crate::releases::HISTORY.get(sel).map(|r| format!("BatteryHub v{} ({})\n\n{}", r.version, r.date, r.notes)).unwrap_or_default()
}

pub(super) fn theme_changed(h: HWND) {
    let theme = crate::gui::Theme::workspace_current();
    with(h, |d| d.dark = theme.dark);
    crate::gui::style_frame(h, &theme);
    repaint(h);
}

/// Text height of the release notes at the card width, so the card fits its content.
fn notes_height(text: &str, width: i32, dpi: u32) -> i32 {
    crate::gui::TextMeasure::new(dpi).height(text, Text::Small, width)
}

fn build(d: &Dlg, width: i32) -> (Vec<DRow>, i32) {
    let mut rows: Vec<DRow> = Vec::new();
    let (x, w) = (PAD, (width - PAD * 2).max(1));
    let mut y = 12;
    let add = |bounds: BoxRect, kind: DKind, act: Option<Act>, rows: &mut Vec<DRow>| {
        rows.push(DRow { bounds, kind, act, a: None, b: None });
    };
    if unsafe { GetWindowLongPtrW(d.wnd, GWL_STYLE) } & WS_CHILD.0 as isize == 0 {
        add(BoxRect::new(x, y, w, 34), DKind::Heading, None, &mut rows);
        y += 44;
    }
    match d.kind {
        Kind::Order => {
            let start = y;
            add(BoxRect::new(x, start, w, 0), DKind::Card, None, &mut rows);
            let card = rows.len() - 1;
            y += 6;
            let n = d.list.len().max(1);
            for i in 0..n {
                add(BoxRect::new(x + 6, y, w - 12, 32), DKind::ListRow(i), Some(Act::Row(i)), &mut rows);
                y += 32;
            }
            y += 6;
            rows[card].bounds.h = y - start;
            y += 10;
            let bw = (w - 8) / 2;
            add(BoxRect::new(x, y, bw, 34), DKind::Button(false), Some(Act::Cmd(IDC_ORD_UP)), &mut rows);
            add(BoxRect::new(x + bw + 8, y, bw, 34), DKind::Button(false), Some(Act::Cmd(IDC_ORD_DOWN)), &mut rows);
            y += 42;
            add(BoxRect::new(x, y, w, 36), DKind::Toggle, Some(Act::Cmd(IDC_ORD_LOCK)), &mut rows);
            y += 44;
            add(BoxRect::new(x + w - 100, y, 100, 34), DKind::Button(false), Some(Act::Cmd(IDC_ORD_CLOSE)), &mut rows);
            y += 44;
        }
        Kind::Placement => {
            let start = y;
            add(BoxRect::new(x, start, w, 0), DKind::Card, None, &mut rows);
            let card = rows.len() - 1;
            y += 6;
            let pos_labels = [tr("Right edge"), tr("Next to the notification icons"), tr("Left edge"), tr("Before the notification icons")];
            let value = pos_labels.get(d.pos).cloned().unwrap_or_default();
            add(BoxRect::new(x + 10, y, w - 20, 60), DKind::Selector(value), Some(Act::Cmd(IDC_PL_POS)), &mut rows);
            y += 60;
            for (value, minus, plus) in [
                (trf("{n} px", &[("n", &d.off_x.to_string())]), IDC_PL_LEFT, IDC_PL_RIGHT),
                (trf("{n} px", &[("n", &d.off_y.to_string())]), IDC_PL_UP, IDC_PL_DOWN),
            ] {
                let bounds = BoxRect::new(x + 10, y, w - 20, 40);
                let middle = y + 20;
                let a = BoxRect::new(bounds.right() - 164, middle - 15, 56, 30);
                let b = BoxRect::new(bounds.right() - 104, middle - 15, 56, 30);
                rows.push(DRow { bounds, kind: DKind::Stepper(value), act: None, a: Some((minus, a)), b: Some((plus, b)) });
                y += 40;
            }
            let mon = d.mon_labels.get(d.mon).cloned().unwrap_or_default();
            add(BoxRect::new(x + 10, y, w - 20, 60), DKind::Selector(mon), Some(Act::Cmd(IDC_PL_MON)), &mut rows);
            y += 60;
            y += 6;
            rows[card].bounds.h = y - start;
            y += 10;
            add(BoxRect::new(x + w - 100, y, 100, 34), DKind::Button(false), Some(Act::Cmd(IDC_PL_CLOSE)), &mut rows);
            y += 44;
        }
        Kind::Versions => {
            let side_by_side = w >= 490;
            let list_w = if side_by_side { (w * 32 / 100).clamp(170, 260) } else { w };
            let list_h = d.list.len() as i32 * 33 + 12;
            add(BoxRect::new(x, y, list_w, list_h), DKind::Card, None, &mut rows);
            for i in 0..d.list.len() {
                add(BoxRect::new(x + 6, y + 6 + i as i32 * 33, list_w - 12, 33), DKind::ListRow(i), Some(Act::Row(i)), &mut rows);
            }
            let (notes_x, notes_y, notes_w) = if side_by_side { (x + list_w + 12, y, w - list_w - 12) } else { (x, y + list_h + 12, w) };
            let nh = notes_height(&d.notes, notes_w - 28, d.dpi);
            add(BoxRect::new(notes_x, notes_y, notes_w, nh + 28), DKind::Card, None, &mut rows);
            add(BoxRect::new(notes_x + 14, notes_y + 14, notes_w - 28, nh), DKind::Notes, None, &mut rows);
            y = (y + list_h).max(notes_y + nh + 28) + 10;
            add(BoxRect::new(x + w - 112, y, 112, 38), DKind::Button(false), Some(Act::Cmd(IDC_VER_CLOSE)), &mut rows);
            y += 46;
        }
    }
    (rows, y + 4)
}

fn row_title(d: &Dlg, row: &DRow) -> String {
    match &row.kind {
        DKind::Heading => match d.kind {
            Kind::Order => tr("Device order"),
            Kind::Placement => tr("Widget placement"),
            Kind::Versions => tr("BatteryHub versions"),
        },
        DKind::ListRow(i) => d.list.get(*i).cloned().unwrap_or_default(),
        DKind::Button(_) => match row.act {
            Some(Act::Cmd(IDC_ORD_UP)) => tr("Up"),
            Some(Act::Cmd(IDC_ORD_DOWN)) => tr("Down"),
            Some(Act::Cmd(IDC_ORD_LOCK)) => tr("Lock device positions"),
            Some(Act::Cmd(IDC_PL_CLOSE)) | Some(Act::Cmd(IDC_ORD_CLOSE)) | Some(Act::Cmd(IDC_VER_CLOSE)) => tr("Close"),
            _ => String::new(),
        },
        DKind::Toggle => tr("Lock device positions"),
        DKind::Selector(_) => match row.act {
            Some(Act::Cmd(IDC_PL_POS)) => tr("Position on the taskbar"),
            _ => tr("Show widget on"),
        },
        DKind::Stepper(value) => {
            let _ = value;
            match row.a {
                Some((IDC_PL_LEFT, _)) => tr("Horizontal offset"),
                _ => tr("Height offset"),
            }
        }
        DKind::Notes => d.notes.clone(),
        DKind::Card => String::new(),
    }
}

fn paint_row(p: &mut Painter, d: &Dlg, row: &DRow, r: BoxRect) {
    let c = p.color;
    let hover = row.act.is_some() && row.act == d.hover;
    let pressed = hover && row.act == d.pressed;
    let focused = row.act.is_some() && row.act == d.focus && unsafe { GetFocus() } == d.wnd;
    let title = row_title(d, row);
    match &row.kind {
        DKind::Heading => p.one_line(r, &title, Text::Heading, c.text),
        DKind::Card => p.pill(r, 8, c.card, c.stroke),
        DKind::ListRow(i) => p.list_row(r, &title, *i == d.sel, d.hover == Some(Act::Row(*i))),
        DKind::Button(primary) => p.button(r, &title, *primary, hover, pressed, focused, true),
        DKind::Toggle => p.toggle(r, &title, d.lock, hover, focused, true),
        DKind::Selector(value) => p.selector_stacked(r, &title, value, hover, focused),
        DKind::Stepper(value) => {
            p.one_line(BoxRect::new(r.x + 6, r.y, r.w - 176, r.h), &title, Text::Body, c.text);
            if let Some((id, rect)) = row.a {
                let label = if id == IDC_PL_LEFT { "◀ 10" } else { "▲ 10" };
                p.button(
                    rect,
                    label,
                    false,
                    d.hover == Some(Act::Cmd(id)),
                    d.pressed == Some(Act::Cmd(id)),
                    d.focus == Some(Act::Cmd(id)) && unsafe { GetFocus() } == d.wnd,
                    true,
                );
            }
            if let Some((id, rect)) = row.b {
                let label = if id == IDC_PL_RIGHT { "10 ▶" } else { "▼ 10" };
                p.button(
                    rect,
                    label,
                    false,
                    d.hover == Some(Act::Cmd(id)),
                    d.pressed == Some(Act::Cmd(id)),
                    d.focus == Some(Act::Cmd(id)) && unsafe { GetFocus() } == d.wnd,
                    true,
                );
            }
            p.text(BoxRect::new(r.right() - 46, r.y, 46, r.h), value, Text::Strong, c.accent, DT_RIGHT | DT_SINGLELINE | DT_VCENTER);
        }
        DKind::Notes => p.text(r, &title, Text::Small, c.dim, DT_LEFT | DT_WORDBREAK),
    }
}

/// The already-open dialog of this kind, if any (the openers bring it to the front).
pub(super) fn open(kind: Kind) {
    let title = match kind {
        Kind::Order => tr("Device order"),
        Kind::Placement => tr("Widget placement"),
        Kind::Versions => tr("BatteryHub versions"),
    };
    open_responsive_pane(
        title,
        |_, _| 0,
        None,
        |parent| unsafe {
            const CLASS: PCWSTR = w!("BatteryHub.SettingsPane");
            thread_local! { static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
            let instance = GetModuleHandleW(None).unwrap_or_default();
            if !REGISTERED.replace(true) {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(proc_),
                    hInstance: instance.into(),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: CLASS,
                    ..Default::default()
                };
                RegisterClassW(&class);
            }
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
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
            create(h, kind);
            Some(h)
        },
    );
}

unsafe extern "system" fn proc_(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            pane::close();
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            theme_changed(h);
            LRESULT(0)
        }
        WM_MEASUREITEM if crate::ui::measure_menu_item(lp) => LRESULT(1),
        WM_DRAWITEM if crate::ui::draw_menu_item(lp) => LRESULT(1),
        _ => handle(h, msg, wp, lp).unwrap_or_else(|| unsafe { DefWindowProcW(h, msg, wp, lp) }),
    }
}

fn client(h: HWND, dpi: u32) -> (i32, i32) {
    let mut r = RECT::default();
    let _ = unsafe { GetClientRect(h, &mut r) };
    ((r.right * 96 + dpi as i32 - 1) / dpi as i32, (r.bottom * 96 + dpi as i32 - 1) / dpi as i32)
}

fn paint(h: HWND, dc: HDC) {
    DLGS.with(|ds| {
        let d = ds.borrow();
        let Some(d) = d.iter().find(|d| d.wnd == h) else { return };
        let (width, height) = client(h, d.dpi);
        if width <= 0 || height <= 0 {
            return;
        }
        let (rows, content) = build(d, width);
        let max_scroll = (content - height).max(0);
        let scroll = d.scroll.clamp(0, max_scroll);
        let mut fonts = Fonts::default();
        let Some(mut buf) = Buffer::new(scale(width + 1, d.dpi), scale(height + 1, d.dpi)) else { return };
        let c = if d.dark { crate::gui::Theme::dark() } else { crate::gui::Theme::light() };
        let mut p = Painter::new(&mut buf, &mut fonts, d.dpi, d.dark);
        p.fill(BoxRect::new(0, 0, width, height), c.bg);
        for row in &rows {
            let mut r = row.bounds;
            r.y -= scroll;
            if r.bottom() > 0 && r.y < height {
                paint_row(&mut p, d, row, r);
            }
        }
        if max_scroll > 0 {
            let vh = height;
            let th = (vh * vh / content).max(24).min(vh);
            let ty = (vh - th) * scroll / max_scroll;
            p.pill(BoxRect::new(width - 7, ty, 4, th), 2, c.faint, c.faint);
        }
        buf.blit(dc);
    });
}

fn position(lp: LPARAM, dpi: u32) -> POINT {
    let convert = |n: i16| i32::from(n) * 96 / dpi.max(1) as i32;
    POINT { x: convert(lp.0 as i16), y: convert((lp.0 >> 16) as i16) }
}

fn hit(rows: &[DRow], scroll: i32, point: POINT) -> Option<Act> {
    for row in rows.iter().rev() {
        let mut r = row.bounds;
        r.y -= scroll;
        if let Some((id, rect)) = row.a {
            let mut rect = rect;
            rect.y -= scroll;
            if rect.contains(point) {
                return Some(Act::Cmd(id));
            }
        }
        if let Some((id, rect)) = row.b {
            let mut rect = rect;
            rect.y -= scroll;
            if rect.contains(point) {
                return Some(Act::Cmd(id));
            }
        }
        if r.contains(point) {
            if let Some(act) = row.act {
                return Some(act);
            }
        }
    }
    None
}

fn controls(d: &Dlg, rows: &[DRow]) -> Vec<(Act, BoxRect)> {
    let mut out = Vec::new();
    for row in rows {
        match &row.kind {
            DKind::ListRow(_) => {
                if !out.iter().any(|(a, _)| *a == Act::Cmd(d.kind.list_id())) {
                    out.push((Act::Cmd(d.kind.list_id()), row.bounds));
                }
            }
            DKind::Stepper(_) => {
                if let Some((id, rect)) = row.a {
                    out.push((Act::Cmd(id), rect));
                }
                if let Some((id, rect)) = row.b {
                    out.push((Act::Cmd(id), rect));
                }
            }
            _ => {
                if let Some(act) = row.act {
                    out.push((act, row.bounds));
                }
            }
        }
    }
    out
}

fn scroll_by(h: HWND, amount: i32) {
    with(h, |d| {
        let (width, height) = client(h, d.dpi);
        let (_, content) = build(d, width);
        d.scroll = (d.scroll + amount).clamp(0, (content - height).max(0));
        d.hover = None;
    });
    repaint(h);
}

fn move_focus(h: HWND, backward: bool) {
    with(h, |d| {
        let (width, height) = client(h, d.dpi);
        let (rows, content) = build(d, width);
        let list = controls(d, &rows);
        if list.is_empty() {
            return;
        }
        let current = list.iter().position(|(a, _)| Some(*a) == d.focus);
        let idx = match (current, backward) {
            (Some(i), false) => (i + 1) % list.len(),
            (Some(i), true) => (i + list.len() - 1) % list.len(),
            (None, false) => 0,
            (None, true) => list.len() - 1,
        };
        let (act, rect) = list[idx];
        d.focus = Some(act);
        let max_scroll = (content - height).max(0);
        let next = (rect.y - 8).min(d.scroll.max(rect.bottom() - height + 8));
        d.scroll = next.clamp(0, max_scroll);
    });
    repaint(h);
}

fn list_move(h: HWND, delta: i32) {
    with(h, |d| {
        if d.list.is_empty() {
            return;
        }
        let next = (d.sel as i32 + delta).clamp(0, d.list.len() as i32 - 1) as usize;
        if next != d.sel {
            d.sel = next;
            if d.kind == Kind::Versions {
                d.notes = notes_for(next);
            }
        }
    });
    repaint(h);
}

fn dispatch(h: HWND, act: Act) {
    let cmd = match act {
        Act::Row(i) => {
            with(h, |d| {
                d.sel = i;
                d.focus = Some(Act::Cmd(d.kind.list_id()));
                if d.kind == Kind::Versions {
                    d.notes = notes_for(i);
                }
            });
            repaint(h);
            return;
        }
        Act::Cmd(id) => id,
    };
    let kind = with(h, |d| d.kind).unwrap_or(Kind::Order);
    match kind {
        Kind::Order => match cmd {
            IDC_ORD_UP | IDC_ORD_DOWN => {
                let up = cmd == IDC_ORD_UP;
                let moved = ORDER_KEYS.with(|k| {
                    let mut keys = k.borrow_mut();
                    let sel = with(h, |d| d.sel).unwrap_or(0);
                    let target = if up { sel.checked_sub(1) } else { (sel + 1 < keys.len()).then_some(sel + 1) };
                    let Some(target) = target else { return None };
                    keys.swap(sel, target);
                    crate::settings::set_order(SETTINGS_KEY, &keys);
                    Some(target)
                });
                if let Some(target) = moved {
                    ORDER_HOOK.with(|hook| {
                        if let Some(f) = hook.borrow().as_ref() {
                            f();
                        }
                    });
                    with(h, |d| {
                        d.list = ORDER_KEYS.with(|k| k.borrow().iter().map(|key| order_name(key)).collect());
                        d.sel = target;
                    });
                }
            }
            IDC_ORD_LOCK => {
                let on = with(h, |d| {
                    d.lock = !d.lock;
                    d.lock
                })
                .unwrap_or(false);
                set_dword("LockDeviceOrder", u32::from(on));
                ORDER_HOOK.with(|hook| {
                    if let Some(f) = hook.borrow().as_ref() {
                        f();
                    }
                });
            }
            IDC_ORD_CLOSE => {
                send(h, WM_CLOSE, 0, 0);
            }
            _ => {}
        },
        Kind::Placement => match cmd {
            IDC_PL_POS | IDC_PL_MON => {
                let popup = with(h, |d| {
                    let (width, _) = client(h, d.dpi);
                    let (rows, _) = build(d, width);
                    let scroll = d.scroll;
                    let row = rows.iter().find(|r| r.act == Some(act))?;
                    let mut r = row.bounds;
                    r.y -= scroll;
                    let (labels, selected) = if cmd == IDC_PL_POS {
                        (vec![tr("Right edge"), tr("Next to the notification icons"), tr("Left edge"), tr("Before the notification icons")], d.pos)
                    } else {
                        (d.mon_labels.clone(), d.mon)
                    };
                    Some((labels, selected, r, d.dpi, d.dark))
                })
                .flatten();
                let Some((labels, selected, r, dpi, dark)) = popup else { return };
                let Some(next) = select_popup(h, &labels, selected, r, dpi, dark) else { return };
                if cmd == IDC_PL_POS {
                    let side = match next {
                        1 => 2u32,
                        2 => 1,
                        3 => 3,
                        _ => 0,
                    };
                    set_dword("WidgetLeft", side);
                    with(h, |d| d.pos = next);
                } else {
                    let value = monitor_choices().get(next).map(|(v, _)| v.clone()).unwrap_or_default();
                    util::reg_set_string(SETTINGS_KEY, "WidgetMonitor", &value);
                    with(h, |d| d.mon = next);
                }
                apply_settings();
            }
            IDC_PL_LEFT | IDC_PL_RIGHT | IDC_PL_UP | IDC_PL_DOWN => {
                with(h, |d| {
                    match cmd {
                        IDC_PL_LEFT => d.off_x = d.off_x.saturating_sub(10),
                        IDC_PL_RIGHT => d.off_x = (d.off_x + 10).min(1000),
                        IDC_PL_UP => d.off_y = (d.off_y + 10).min(1000),
                        _ => d.off_y = (d.off_y - 10).max(-1000),
                    }
                    set_dword("TaskbarOffset", d.off_x);
                    set_dword("TaskbarOffsetY", d.off_y as u32);
                });
                apply_settings();
            }
            IDC_PL_CLOSE => {
                send(h, WM_CLOSE, 0, 0);
            }
            _ => {}
        },
        Kind::Versions => {
            if cmd == IDC_VER_CLOSE {
                send(h, WM_CLOSE, 0, 0);
            }
        }
    }
    repaint(h);
}

pub(super) fn handle(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                paint(h, dc);
                let _ = EndPaint(h, &ps);
            }
            WM_PRINTCLIENT => paint(h, HDC(wp.0 as *mut c_void)),
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_MOUSEMOVE => {
                let changed = with(h, |d| {
                    if !d.tracking {
                        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                        d.tracking = TrackMouseEvent(&mut t).is_ok();
                    }
                    let (width, _) = client(h, d.dpi);
                    let (rows, _) = build(d, width);
                    let next = hit(&rows, d.scroll, position(lp, d.dpi));
                    let old = std::mem::replace(&mut d.hover, next);
                    old != next
                })
                .unwrap_or(false);
                if changed {
                    repaint(h);
                }
            }
            0x02A3 => {
                with(h, |d| {
                    d.tracking = false;
                    d.hover = None;
                });
                repaint(h);
            }
            WM_LBUTTONDOWN => {
                let capture = with(h, |d| {
                    let (width, _) = client(h, d.dpi);
                    let (rows, _) = build(d, width);
                    let hit = hit(&rows, d.scroll, position(lp, d.dpi));
                    d.focus = hit;
                    d.pressed = hit;
                    hit.is_some()
                })
                .unwrap_or(false);
                let _ = SetFocus(Some(h));
                if capture {
                    SetCapture(h);
                }
                repaint(h);
            }
            WM_LBUTTONUP => {
                let action = with(h, |d| {
                    let (width, _) = client(h, d.dpi);
                    let (rows, _) = build(d, width);
                    let hit = hit(&rows, d.scroll, position(lp, d.dpi));
                    d.pressed.take().filter(|a| Some(*a) == hit)
                })
                .flatten();
                let _ = ReleaseCapture();
                repaint(h);
                if let Some(action) = action {
                    dispatch(h, action);
                }
            }
            WM_CAPTURECHANGED => {
                with(h, |d| d.pressed = None);
                repaint(h);
            }
            WM_MOUSEWHEEL => scroll_by(h, -(wp.0 as i32 >> 16) * 54 / 120),
            WM_KEYDOWN => match wp.0 as u16 {
                key if key == VK_TAB.0 => move_focus(h, GetKeyState(VK_SHIFT.0.into()) < 0),
                key if key == VK_DOWN.0 || key == VK_UP.0 => {
                    let down = key == VK_DOWN.0;
                    let on_list = with(h, |d| d.focus == Some(Act::Cmd(d.kind.list_id()))).unwrap_or(false);
                    if on_list {
                        list_move(h, if down { 1 } else { -1 });
                    } else {
                        move_focus(h, !down);
                    }
                }
                key if key == VK_RETURN.0 || key == VK_SPACE.0 => {
                    let action = with(h, |d| d.focus).flatten();
                    if let Some(action) = action {
                        dispatch(h, action);
                    } else {
                        move_focus(h, false);
                    }
                }
                key if key == VK_PRIOR.0 || key == VK_NEXT.0 => {
                    let height = with(h, |d| client(h, d.dpi).1).unwrap_or(0);
                    scroll_by(h, if key == VK_PRIOR.0 { -height } else { height });
                }
                key if key == VK_HOME.0 => scroll_by(h, -100_000),
                key if key == VK_END.0 => scroll_by(h, 100_000),
                _ => return None,
            },
            WM_CHAR if matches!(wp.0, 9 | 13 | 32) => {}
            WM_GETMINMAXINFO => {
                let dpi = GetDpiForWindow(h).max(96);
                let kind = with(h, |d| d.kind).unwrap_or(Kind::Order);
                let (w, hh) = kind.size();
                let info = &mut *(lp.0 as *mut MINMAXINFO);
                info.ptMinTrackSize = POINT { x: scale(w, dpi), y: scale(hh, dpi) };
                info.ptMaxTrackSize = POINT { x: scale(w, dpi), y: scale(hh, dpi) };
            }
            WM_DPICHANGED => {
                let dpi = (wp.0 & 0xFFFF) as u32;
                with(h, |d| d.dpi = dpi.max(1));
                let rect = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(h, None, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOZORDER | SWP_NOACTIVATE);
                repaint(h);
            }
            WM_DPICHANGED_AFTERPARENT => {
                let dpi = GetDpiForWindow(h).max(96);
                with(h, |d| d.dpi = dpi);
                repaint(h);
            }
            WM_SETFOCUS | WM_KILLFOCUS | WM_SIZE => repaint(h),
            WM_DESTROY => {
                DLGS.with(|ds| ds.borrow_mut().retain(|d| d.wnd != h));
            }
            _ => return None,
        }
    }
    Some(LRESULT(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP};
    use windows::Win32::Graphics::Gdi::{HGDIOBJ, SelectObject};

    // Manually run with `cargo test --release --lib capture_dialogs -- --ignored`.
    #[test]
    #[ignore = "writes dialog QA frames to target/main-window-preview"]
    fn capture_dialogs() {
        let output = std::path::Path::new("target/main-window-preview");
        std::fs::create_dir_all(output).unwrap();
        super::STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.devices = ["ATK N9 Ultra", "Rapoo VT3 Max Gen2", "DualSense"]
                .into_iter()
                .map(|name| crate::device::DeviceStatus { name: name.into(), key: name.into(), ..Default::default() })
                .collect();
        });
        ORDER_KEYS.with(|k| *k.borrow_mut() = vec!["ATK N9 Ultra".into(), "Rapoo VT3 Max Gen2".into(), "DualSense".into()]);
        for (kind, name) in [(Kind::Order, "order"), (Kind::Placement, "placement"), (Kind::Versions, "versions")] {
            let class_name = HSTRING::from(format!("BatteryHub.DialogTest.{name}"));
            let class = PCWSTR(class_name.as_ptr());
            let instance = unsafe { GetModuleHandleW(None) }.unwrap();
            let wc = WNDCLASSW { hInstance: instance.into(), lpszClassName: class, lpfnWndProc: Some(super::proc_), ..Default::default() };
            unsafe {
                assert_ne!(RegisterClassW(&wc), 0);
            }
            for dark in [true, false] {
                let (w, h) = kind.size();
                let window =
                    unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), class, w!(""), WS_POPUP, 0, 0, w, h, None, None, Some(instance.into()), None).unwrap() };
                create(window, kind);
                with(window, |d| d.dark = dark);
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w,
                        biHeight: -h,
                        biPlanes: 1,
                        biBitCount: 32,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                unsafe {
                    let dc = CreateCompatibleDC(None);
                    let mut pixels = std::ptr::null_mut();
                    let bmp: HBITMAP = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut pixels, None, 0).unwrap();
                    let prev = SelectObject(dc, HGDIOBJ(bmp.0));
                    send(window, WM_PRINTCLIENT, dc.0 as usize, 0);
                    let bytes = (w * h * 4) as usize;
                    let mut file = Vec::with_capacity(54 + bytes);
                    file.extend_from_slice(b"BM");
                    file.extend_from_slice(&((54 + bytes) as u32).to_le_bytes());
                    file.extend_from_slice(&0u32.to_le_bytes());
                    file.extend_from_slice(&54u32.to_le_bytes());
                    file.extend_from_slice(std::slice::from_raw_parts((&bmi.bmiHeader as *const BITMAPINFOHEADER).cast::<u8>(), 40));
                    file.extend_from_slice(std::slice::from_raw_parts(pixels.cast(), bytes));
                    SelectObject(dc, prev);
                    let _ = DeleteObject(HGDIOBJ(bmp.0));
                    let _ = DeleteDC(dc);
                    std::fs::write(output.join(format!("dlg-{name}-{}.bmp", if dark { "dark" } else { "light" })), file).unwrap();
                    let _ = DestroyWindow(window);
                }
            }
            unsafe {
                let _ = UnregisterClassW(class, Some(instance.into()));
            }
        }
    }
}
