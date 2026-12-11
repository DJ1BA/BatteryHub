use super::*;
use windows::Win32::UI::Controls::SetScrollInfo;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_F6};

const CLASS: PCWSTR = w!("BatteryHub.Pane");

#[derive(Clone, Copy)]
struct Footer {
    hwnd: HWND,
    height: i32,
}

struct Pane {
    viewport: HWND,
    content: HWND,
    footer: Option<Footer>,
    height_for_width: Box<dyn Fn(i32, u32) -> i32>,
    can_leave: Option<fn() -> bool>,
}

thread_local! {
    static CURRENT: RefCell<Option<Pane>> = const { RefCell::new(None) };
    static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn open(
    title: String,
    docked: bool,
    height_for_width: impl Fn(i32, u32) -> i32 + 'static,
    can_leave: Option<fn() -> bool>,
    create: impl FnOnce(HWND) -> Option<HWND>,
    footer: Option<(i32, fn(HWND) -> Option<HWND>)>,
) {
    if !close() {
        return;
    }
    let owner = wnd();
    if owner.is_invalid() {
        return;
    }
    unsafe {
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
        let Ok(viewport) = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            CLASS,
            w!(""),
            WS_CHILD | WS_CLIPCHILDREN | WS_VSCROLL,
            0,
            0,
            0,
            0,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        ) else {
            return;
        };
        let Some(content) = create(viewport) else {
            let _ = DestroyWindow(viewport);
            return;
        };
        let footer = if let Some((height, create_footer)) = footer {
            let Some(hwnd) = create_footer(owner) else {
                let _ = DestroyWindow(viewport);
                return;
            };
            Some(Footer { hwnd, height })
        } else {
            None
        };
        CURRENT.with(|p| *p.borrow_mut() = Some(Pane { viewport, content, footer, height_for_width: Box::new(height_for_width), can_leave }));
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.pane_title = Some(title);
            s.pane_docked = docked;
            s.interaction = surface::Interaction::default();
        });
        theme_changed();
        layout();
        let _ = ShowWindow(viewport, SW_SHOWNA);
        if let Some(footer) = footer {
            let _ = ShowWindow(footer.hwnd, SW_SHOWNA);
        }
        let _ = SetFocus(Some(content));
        repaint(owner);
    }
}

pub(super) fn close() -> bool {
    let guard = CURRENT.with(|p| p.borrow().as_ref().and_then(|p| p.can_leave));
    if guard.is_some_and(|guard| !guard()) {
        return false;
    }
    let Some(pane) = CURRENT.with(|p| p.borrow_mut().take()) else { return true };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.pane_title = None;
        s.pane_docked = false;
        s.interaction = surface::Interaction::default();
    });
    unsafe {
        if let Some(footer) = pane.footer {
            let _ = DestroyWindow(footer.hwnd);
        }
        let _ = DestroyWindow(pane.viewport);
        let _ = SetFocus(Some(wnd()));
    }
    if STATE.with(|s| s.borrow().section == SEC_RULES) {
        refresh_rules();
    }
    repaint(wnd());
    true
}

pub(super) fn reveal(rect: crate::gui::BoxRect) {
    let viewport = CURRENT.with(|p| p.borrow().as_ref().map(|p| p.viewport));
    let Some(viewport) = viewport else { return };
    unsafe {
        let dpi = GetDpiForWindow(viewport).max(96);
        let mut scroll = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_ALL, ..Default::default() };
        let _ = GetScrollInfo(viewport, SB_VERT, &mut scroll);
        let top = scale(rect.y, dpi);
        let bottom = scale(rect.bottom(), dpi);
        let new_position = top.min(scroll.nPos.max(bottom - scroll.nPage as i32));
        if new_position != scroll.nPos {
            scroll.fMask = SIF_POS;
            scroll.nPos = new_position;
            scroll_to(viewport, &scroll);
        }
    }
}

pub(super) fn theme_changed() {
    let handles = CURRENT.with(|p| p.borrow().as_ref().map(|p| (p.viewport, p.content, p.footer)));
    if let Some((viewport, content, footer)) = handles {
        let theme = crate::gui::Theme::workspace_current();
        let _ = unsafe {
            windows::Win32::UI::Controls::SetWindowTheme(viewport, if theme.dark { w!("DarkMode_Explorer") } else { w!("Explorer") }, PCWSTR::null())
        };
        send(content, WM_SETTINGCHANGE, 0, 0);
        if let Some(footer) = footer {
            send(footer.hwnd, WM_SETTINGCHANGE, 0, 0);
        }
    }
}

pub(super) fn layout() {
    let handles = CURRENT.with(|p| p.borrow().as_ref().map(|p| (p.viewport, p.content, p.footer)));
    let Some((viewport, content, footer)) = handles else { return };
    unsafe {
        let owner = wnd();
        let dpi = GetDpiForWindow(owner).max(96);
        let mut rc = RECT::default();
        let _ = GetClientRect(owner, &mut rc);
        let logical = |px: i32| px.max(0) * 96 / dpi as i32;
        let (x, top) = STATE.with(|slot| surface::pane_origin(&slot.borrow(), logical(rc.right), logical(rc.bottom)));
        let x = scale(x, dpi);
        let top = scale(top, dpi);
        let width = (rc.right - x).max(0);
        let available_height = (rc.bottom - top).max(0);
        let footer_height = footer.map_or(0, |footer| scale(footer.height, dpi).min(available_height));
        let height = available_height - footer_height;
        use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
        let gutter = GetSystemMetricsForDpi(SM_CXVSCROLL, dpi);
        let min_height = CURRENT.with(|slot| {
            let pane = slot.borrow();
            let measure = &pane.as_ref().unwrap().height_for_width;
            let full = measure(logical(width), dpi);
            if scale(full, dpi) > height { measure(logical(width - gutter), dpi) } else { full }
        });
        let total = height.max(scale(min_height, dpi));
        let position = GetScrollPos(viewport, SB_VERT);
        let scroll = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: total.saturating_sub(1),
            nPage: height as u32,
            nPos: position,
            ..Default::default()
        };
        SetScrollInfo(viewport, SB_VERT, &scroll, true);
        let _ = MoveWindow(viewport, x, top, width, height, true);
        if let Some(footer) = footer {
            let _ = MoveWindow(footer.hwnd, x, top + height, width, footer_height, true);
        }
        let _ = GetClientRect(viewport, &mut rc);
        let _ = MoveWindow(content, 0, -GetScrollPos(viewport, SB_VERT), rc.right, total, true);
    }
}

pub(super) fn pre_translate(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN {
        return false;
    }
    let h = wnd();
    if h.is_invalid() {
        return false;
    }
    let Some((content, footer)) = CURRENT.with(|p| p.borrow().as_ref().map(|p| (p.content, p.footer))) else { return false };
    let in_window = |parent| msg.hwnd == parent || unsafe { IsChild(parent, msg.hwnd).as_bool() };
    let in_pane = in_window(content) || footer.is_some_and(|footer| in_window(footer.hwnd));
    if msg.wParam.0 == VK_F6.0 as usize && (msg.hwnd == h || in_pane) {
        let _ = unsafe { SetFocus(Some(if in_pane { h } else { content })) };
        return true;
    }
    if msg.wParam.0 == VK_ESCAPE.0 as usize && (msg.hwnd == h || in_pane) {
        close_pane();
        return true;
    }
    false
}

fn scroll_to(viewport: HWND, scroll: &SCROLLINFO) {
    let Some(content) = CURRENT.with(|p| p.borrow().as_ref().map(|pane| pane.content)) else { return };
    unsafe {
        let old = GetScrollPos(viewport, SB_VERT);
        let next = SetScrollInfo(viewport, SB_VERT, scroll, true);
        if next != old {
            let _ = SetWindowPos(content, None, 0, -next, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

unsafe extern "system" fn proc_(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_VSCROLL | WM_MOUSEWHEEL => {
                let mut scroll = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_ALL, ..Default::default() };
                let _ = GetScrollInfo(h, SB_VERT, &mut scroll);
                let high = (wp.0 >> 16) as i16 as i32;
                let step = scale(48, GetDpiForWindow(h).max(96));
                let position = if msg == WM_MOUSEWHEEL {
                    scroll.nPos - high * step / 120
                } else {
                    match SCROLLBAR_COMMAND(wp.0 as u16 as i32) {
                        SB_LINEUP => scroll.nPos - step,
                        SB_LINEDOWN => scroll.nPos + step,
                        SB_PAGEUP => scroll.nPos - scroll.nPage as i32,
                        SB_PAGEDOWN => scroll.nPos + scroll.nPage as i32,
                        SB_THUMBTRACK | SB_THUMBPOSITION => scroll.nTrackPos,
                        SB_TOP => 0,
                        SB_BOTTOM => scroll.nMax,
                        _ => return LRESULT(0),
                    }
                };
                scroll.fMask = SIF_POS;
                scroll.nPos = position;
                scroll_to(h, &scroll);
                LRESULT(0)
            }
            WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => {
                close_pane();
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}
