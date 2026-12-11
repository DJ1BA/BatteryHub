use std::cell::RefCell;
use std::mem::size_of;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx, TOOLTIPS_CLASSW, TTF_SUBCLASS, TTM_ADDTOOLW, TTM_DELTOOLW, TTM_POP, TTM_SETMAXTIPWIDTH,
    TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_STYLE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP};
use windows::core::{HSTRING, PWSTR};

use super::{scale, send};
use crate::gui::BoxRect;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct NameTip {
    pub bounds: BoxRect,
    pub text: String,
}

#[derive(Default)]
struct Tips {
    hwnd: HWND,
    areas: Rc<Vec<NameTip>>,
    labels: Vec<HSTRING>,
    dpi: u32,
    dark: bool,
}

thread_local! {
    static TIPS: RefCell<Tips> = RefCell::new(Tips::default());
}

pub(super) fn sync(owner: HWND, areas: Rc<Vec<NameTip>>, dpi: u32, dark: bool) {
    TIPS.with(|slot| {
        let mut tips = slot.borrow_mut();
        if tips.hwnd.is_invalid() {
            if areas.is_empty() {
                return;
            }
            tips.hwnd = create(owner);
            if tips.hwnd.is_invalid() {
                return;
            }
        }
        let h = tips.hwnd;
        if tips.dpi == 0 || tips.dark != dark {
            crate::ui::set_tooltip_theme(h, dark);
            tips.dark = dark;
        }
        if tips.dpi == dpi && (Rc::ptr_eq(&tips.areas, &areas) || tips.areas == areas) {
            return;
        }

        send(h, TTM_POP, 0, 0);
        for id in 1..=tips.areas.len() {
            let tool = tool_info(owner, id);
            send(h, TTM_DELTOOLW, 0, &tool as *const _ as isize);
        }
        send(h, TTM_SETMAXTIPWIDTH, 0, scale(440, dpi) as isize);
        tips.labels = areas.iter().map(|area| HSTRING::from(&area.text)).collect();
        for (i, (area, text)) in areas.iter().zip(&tips.labels).enumerate() {
            let mut tool = tool_info(owner, i + 1);
            let r = area.bounds;
            tool.rect = RECT { left: scale(r.x, dpi), top: scale(r.y, dpi), right: scale(r.right(), dpi), bottom: scale(r.bottom(), dpi) };
            tool.lpszText = PWSTR(text.as_ptr().cast_mut());
            send(h, TTM_ADDTOOLW, 0, &tool as *const _ as isize);
        }
        // Keep the text buffers alive for as long as the native tools are registered.
        tips.areas = areas;
        tips.dpi = dpi;
    });
}

fn tool_info(owner: HWND, id: usize) -> TTTOOLINFOW {
    TTTOOLINFOW {
        // The layout through lParam is accepted by both versions of Common Controls.
        cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32,
        uFlags: TTF_SUBCLASS,
        hwnd: owner,
        uId: id,
        ..Default::default()
    }
}

fn create(owner: HWND) -> HWND {
    unsafe {
        let controls = INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_WIN95_CLASSES };
        let _ = InitCommonControlsEx(&controls);
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            None,
            WS_POPUP | WINDOW_STYLE(TTS_NOPREFIX),
            0,
            0,
            0,
            0,
            Some(owner),
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        )
        .unwrap_or_default()
    }
}

pub(super) fn close() {
    let tips = TIPS.with(|slot| std::mem::take(&mut *slot.borrow_mut()));
    if !tips.hwnd.is_invalid() {
        let _ = unsafe { DestroyWindow(tips.hwnd) };
    }
}

#[cfg(test)]
pub(super) fn tool_count() -> usize {
    use windows::Win32::UI::Controls::TTM_GETTOOLCOUNT;
    TIPS.with(|slot| {
        let h = slot.borrow().hwnd;
        if h.is_invalid() { 0 } else { send(h, TTM_GETTOOLCOUNT, 0, 0) as usize }
    })
}

#[cfg(test)]
pub(super) fn registered_text(owner: HWND, id: usize) -> String {
    use windows::Win32::UI::Controls::TTM_GETTEXTW;
    TIPS.with(|slot| {
        let h = slot.borrow().hwnd;
        let mut text = [0u16; 512];
        let mut tool = tool_info(owner, id);
        tool.lpszText = PWSTR(text.as_mut_ptr());
        send(h, TTM_GETTEXTW, text.len(), &tool as *const _ as isize);
        let len = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        String::from_utf16_lossy(&text[..len])
    })
}
