//! The editor footer is a sibling of the scrolling viewport.
use super::*;
use batteryhub::gui::{BoxRect, Buffer, Fonts, Painter, Text, TextMeasure};
use windows::Win32::Graphics::Gdi::{BeginPaint, BitBlt, DT_LEFT, DT_VCENTER, DT_WORDBREAK, EndPaint, PAINTSTRUCT, SRCCOPY};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_HOTLIGHT, ODS_SELECTED};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled};

const CLASS: PCWSTR = w!("BatteryHub.N9EditorFooter");
pub(super) const HEIGHT: i32 = 54;

thread_local! {
    static FOOTER: Cell<HWND> = Cell::new(HWND::default());
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
    static FONTS: RefCell<Fonts> = RefCell::new(Fonts::default());
}

pub(super) fn create(owner: HWND) -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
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
        let hwnd =
            CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, w!(""), WS_CHILD | WS_CLIPCHILDREN, 0, 0, 0, 0, Some(owner), None, Some(instance.into()), None).ok()?;
        let actions: &[i32] = if AUTOMATION_EDITOR.get() { &[SAVE] } else { &[SAVE, APPLY, HS_APPLY, CANCEL] };
        for &id in actions {
            if CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                &HSTRING::from(label(id)),
                WS_CHILD | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                0,
                0,
                0,
                0,
                Some(hwnd),
                Some(HMENU(id as usize as *mut _)),
                Some(instance.into()),
                None,
            )
            .is_err()
            {
                let _ = DestroyWindow(hwnd);
                return None;
            }
        }
        FOOTER.set(hwnd);
        Some(hwnd)
    }
}

pub(super) fn commands() -> &'static [i32] {
    UI.with(|ui| -> &'static [i32] {
        match ui.borrow().page {
            Page::Games => &[SAVE],
            Page::Presets => &[SAVE, APPLY, CANCEL],
            Page::Headset => &[HS_APPLY, CANCEL],
        }
    })
}

pub(super) fn button(id: i32) -> HWND {
    let h = FOOTER.get();
    if h.is_invalid() { HWND::default() } else { unsafe { GetDlgItem(Some(h), id).unwrap_or_default() } }
}

pub(super) fn label(id: i32) -> String {
    match id {
        SAVE => tr("Save"),
        APPLY => tr("Apply preset"),
        HS_APPLY => tr("Apply"),
        _ => tr("Close"),
    }
}

fn primary(id: i32) -> bool {
    matches!(id, APPLY | HS_APPLY) || (id == SAVE && UI.with(|u| u.borrow().page == Page::Games))
}

pub(super) fn repaint() {
    let h = FOOTER.get();
    if !h.is_invalid() {
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
    }
}

pub(super) fn sync_headset_apply() {
    let apply = button(HS_APPLY);
    if !apply.is_invalid() {
        let enabled = UI.with(|ui| !ui.borrow().disabled.contains(&HS_APPLY));
        if unsafe { IsWindowEnabled(apply).as_bool() } != enabled {
            let _ = unsafe { EnableWindow(apply, enabled) };
        }
    }
}

fn theme() -> Theme {
    COLORS.with(|slot| slot.borrow().as_ref().map(|colors| colors.theme)).unwrap_or_else(Theme::workspace_current)
}

pub(super) fn button_rects(width: i32, height: i32, dpi: u32) -> Vec<(i32, BoxRect)> {
    const GAP: i32 = 8;
    let page = UI.with(|u| u.borrow().page);
    let body = width.min(page.max_width());
    let right_inset = if page == Page::Games { 16 } else { 24 };
    let measure = TextMeasure::new(dpi);
    let mut buttons: Vec<_> = commands().iter().map(|&id| (id, (measure.width(&label(id), Text::Strong) + 32).clamp(90, 240))).collect();
    let available = (body - 16 - right_inset - GAP * (buttons.len() as i32 - 1)).max(1);
    let requested: i32 = buttons.iter().map(|&(_, w)| w).sum();
    if requested > available {
        for (_, w) in &mut buttons {
            *w = (*w * available / requested).max(1);
        }
    }
    let h = height.min(38);
    let mut right = (width + body) / 2 - right_inset;
    buttons
        .into_iter()
        .rev()
        .map(|(id, w)| {
            let bounds = BoxRect::new(right - w, (height - h) / 2, w, h);
            right = bounds.x - GAP;
            (id, bounds)
        })
        .collect()
}

pub(super) fn refresh_layout() {
    let h = FOOTER.get();
    if h.is_invalid() {
        return;
    }
    unsafe {
        let dpi = GetDpiForWindow(h).max(96);
        let mut rc = RECT::default();
        let _ = GetClientRect(h, &mut rc);
        let layouts = button_rects(rc.right * 96 / dpi as i32, rc.bottom * 96 / dpi as i32, dpi);
        sync_headset_apply();
        for id in [SAVE, APPLY, HS_APPLY, CANCEL] {
            let item = button(id);
            if item.is_invalid() {
                continue;
            }
            if let Some((_, r)) = layouts.iter().find(|(command, _)| *command == id) {
                let _ = SetWindowPos(
                    item,
                    None,
                    scale(r.x, dpi),
                    scale(r.y, dpi),
                    scale(r.w, dpi),
                    scale(r.h, dpi),
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            } else {
                let _ = ShowWindow(item, SW_HIDE);
            }
        }
        repaint();
    }
}

fn paint_bar(dc: HDC, width: i32, height: i32, dpi: u32) {
    let Some(mut buf) = Buffer::new(width, height) else { return };
    let theme = theme();
    buf.clear(theme.bg);
    let width = width * 96 / dpi as i32;
    let height = height * 96 / dpi as i32;
    let body = width.min(UI.with(|u| u.borrow().page.max_width()));
    let x = (width - body) / 2 + 16;
    let actions_x = button_rects(width, height, dpi).last().map_or(width, |(_, button)| button.x);
    FONTS.with(|fonts| {
        let mut fonts = fonts.borrow_mut();
        let mut p = Painter::new(&mut buf, &mut fonts, dpi, theme.dark);
        p.fill(BoxRect::new(0, 0, width + 1, 1), theme.stroke);
        UI.with(|ui| {
            let ui = ui.borrow();
            let status = if ui.page == Page::Headset { &ui.hs_status } else { &ui.status };
            p.text(BoxRect::new(x, 2, actions_x - x - 12, height - 4), status, Text::Small, theme.dim, DT_LEFT | DT_VCENTER | DT_WORDBREAK);
        });
    });
    buf.blit(dc);
}

fn paint_button(id: i32, item: &DRAWITEMSTRUCT, dpi: u32) {
    let r = item.rcItem;
    let (width, height) = (r.right - r.left, r.bottom - r.top);
    let Some(mut buf) = Buffer::new(width, height) else { return };
    let theme = theme();
    buf.clear(theme.bg);
    FONTS.with(|fonts| {
        let mut fonts = fonts.borrow_mut();
        let mut p = Painter::new(&mut buf, &mut fonts, dpi, theme.dark);
        let bounds = BoxRect::new(0, 0, (width * 96 + dpi as i32 / 2) / dpi as i32, (height * 96 + dpi as i32 / 2) / dpi as i32);
        p.button(
            bounds,
            &label(id),
            primary(id),
            item.itemState.0 & ODS_HOTLIGHT.0 != 0,
            item.itemState.0 & ODS_SELECTED.0 != 0,
            item.itemState.0 & ODS_FOCUS.0 != 0,
            item.itemState.0 & ODS_DISABLED.0 == 0,
        );
    });
    let _ = unsafe { BitBlt(item.hDC, r.left, r.top, width, height, Some(buf.dc), 0, 0, SRCCOPY) };
}

extern "system" fn proc_(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_SIZE | WM_DPICHANGED_AFTERPARENT => refresh_layout(),
            WM_SETTINGCHANGE => {
                let _ = InvalidateRect(Some(h), None, false);
                for &id in commands() {
                    let item = button(id);
                    if !item.is_invalid() {
                        let _ = InvalidateRect(Some(item), None, false);
                    }
                }
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                paint_bar(dc, rc.right, rc.bottom, GetDpiForWindow(h).max(96));
                let _ = EndPaint(h, &ps);
            }
            WM_DRAWITEM if commands().contains(&(wp.0 as i32)) && lp.0 != 0 => {
                paint_button(wp.0 as i32, &*(lp.0 as *const DRAWITEMSTRUCT), GetDpiForWindow(h).max(96));
                return LRESULT(1);
            }
            WM_COMMAND if (wp.0 >> 16) == BN_CLICKED as usize => {
                let id = (wp.0 & 0xFFFF) as i32;
                let item = button(id);
                if commands().contains(&id) && lp.0 == item.0 as isize && IsWindowEnabled(item).as_bool() {
                    send(WINDOW.get(), WM_COMMAND, id as usize);
                }
            }
            WM_MOUSEWHEEL => {
                if let Ok(viewport) = GetParent(WINDOW.get()) {
                    return SendMessageW(viewport, msg, Some(wp), Some(lp));
                }
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_DESTROY => {
                FOOTER.set(HWND::default());
                FONTS.with(|fonts| fonts.borrow_mut().clear());
            }
            _ => return DefWindowProcW(h, msg, wp, lp),
        }
    }
    LRESULT(0)
}

#[cfg(test)]
pub(super) fn paint_preview(bar_dc: HDC, width: i32, dpi: u32) {
    let height = scale(HEIGHT, dpi);
    paint_bar(bar_dc, width, height, dpi);
    for (id, r) in button_rects(width * 96 / dpi as i32, HEIGHT, dpi) {
        paint_button(
            id,
            &DRAWITEMSTRUCT {
                hDC: bar_dc,
                rcItem: RECT { left: scale(r.x, dpi), top: scale(r.y, dpi), right: scale(r.right(), dpi), bottom: scale(r.bottom(), dpi) },
                ..Default::default()
            },
            dpi,
        );
    }
}
