//! A single native field embedded in the settings canvas.
use super::*;
use windows::Win32::Graphics::Gdi::{DC_BRUSH, GetStockObject, HDC, SetBkColor, SetDCBrushColor, SetTextColor};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB};

#[derive(Clone, Copy)]
pub(super) struct Commands {
    pub field: i32,
    pub save: i32,
    pub cancel: i32,
}

thread_local! {
    static EDIT: std::cell::Cell<Option<(HWND, Commands)>> = const { std::cell::Cell::new(None) };
    static FONT: RefCell<crate::gui::Fonts> = RefCell::new(crate::gui::Fonts::default());
}

pub(super) fn open(parent: HWND, commands: Commands, value: &str, limit: usize, style: WINDOW_STYLE) -> bool {
    close();
    unsafe {
        let Ok(edit) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            &HSTRING::from(value),
            WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32) | style,
            0,
            0,
            0,
            0,
            Some(parent),
            Some(HMENU(commands.field as usize as *mut _)),
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        ) else {
            return false;
        };
        EDIT.set(Some((edit, commands)));
        update_font(GetDpiForWindow(parent));
        send(edit, 0xc5, limit, 0); // EM_LIMITTEXT
        send(edit, 0xb1, 0, -1); // EM_SETSEL
        true
    }
}

pub(super) fn field() -> Option<i32> {
    EDIT.get().map(|(_, commands)| commands.field)
}

pub(super) fn text() -> Option<String> {
    let (edit, _) = EDIT.get()?;
    let mut buffer = vec![0; unsafe { GetWindowTextLengthW(edit) }.max(0) as usize + 1];
    let length = unsafe { GetWindowTextW(edit, &mut buffer) }.max(0) as usize;
    Some(String::from_utf16_lossy(&buffer[..length]))
}

pub(super) fn focus() {
    if let Some((edit, _)) = EDIT.get() {
        let _ = unsafe { SetFocus(Some(edit)) };
    }
}

pub(super) fn update_font(dpi: u32) {
    if let Some((edit, _)) = EDIT.get() {
        let font = FONT.with(|fonts| fonts.borrow_mut().get(scale(14, dpi.max(96)), 400, crate::gui::Face::Workspace));
        send(edit, WM_SETFONT, font.0 as usize, 1);
    }
}

pub(super) fn close() {
    if let Some((edit, _)) = EDIT.take() {
        let _ = unsafe { DestroyWindow(edit) };
        FONT.with(|fonts| fonts.borrow_mut().clear());
    }
}

pub(super) fn position(bounds: Option<(crate::gui::BoxRect, u32)>) {
    let Some((edit, _)) = EDIT.get() else { return };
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

pub(super) fn color(wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let (edit, _) = EDIT.get()?;
    if lp.0 != edit.0 as isize {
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

pub(super) fn pre_translate(msg: &MSG) -> bool {
    let Some((edit, commands)) = EDIT.get() else { return false };
    if msg.message != WM_KEYDOWN || msg.hwnd != edit {
        return false;
    }
    let h = wnd();
    match msg.wParam.0 as u16 {
        key if key == VK_RETURN.0 => {
            send(h, WM_COMMAND, commands.save as usize, 0);
        }
        key if key == VK_ESCAPE.0 => {
            send(h, WM_COMMAND, commands.cancel as usize, 0);
        }
        key if key == VK_TAB.0 => unsafe {
            let _ = SetFocus(Some(h));
            surface::focus_from_edit(h, commands.field, GetKeyState(VK_SHIFT.0.into()) < 0);
        },
        _ => return false,
    }
    true
}
