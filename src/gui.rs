//! Small drawing toolkit for BatteryHub's own windows (dashboard, rename dialog, setup): a Windows
//! 11 colour palette, a back buffer with anti-aliased shapes and GDI text, a font cache, hit
//! areas and easing. Windows paint from a back buffer only when something changed, and animate
//! with a timer only while an animation runs.
use std::ffi::c_void;
use std::time::Instant;

use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::core::HSTRING;

use crate::ui::{rgb, split};

// ---- colours -----------------------------------------------------------------------------------

/// BatteryHub colours (dark or light, following the apps setting): one navy palette for every
/// window (dashboard, main window, dialogs, tray card), in the shape language of Windows 11.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    /// Window background (Mica-like solid).
    pub bg: COLORREF,
    /// Sidebar / header surface, a step between `bg` and `card`.
    pub nav: COLORREF,
    /// Card background and its 1 px stroke.
    pub card: COLORREF,
    pub card_hover: COLORREF,
    pub stroke: COLORREF,
    /// Tinted surface of the active navigation item / selected row.
    pub selected: COLORREF,
    pub text: COLORREF,
    pub dim: COLORREF,
    pub faint: COLORREF,
    pub accent: COLORREF,
    /// Text on an accent-coloured button.
    pub on_accent: COLORREF,
    pub green: COLORREF,
    pub red: COLORREF,
    pub orange: COLORREF,
    pub blue: COLORREF,
    pub track: COLORREF,
    pub button: COLORREF,
    pub button_hover: COLORREF,
}

impl Theme {
    pub fn current() -> Self {
        if crate::ui::ThemeMode::current().is_light(crate::ui::apps_are_light()) { Self::light() } else { Self::dark() }
    }

    /// Workspace colours for settings, editors and connection tools.
    pub fn workspace_current() -> Self {
        Self::workspace(Self::current().dark)
    }

    pub fn workspace(dark: bool) -> Self {
        let mut t = if dark { Self::dark() } else { Self::light() };
        if dark {
            t.bg = rgb(17, 24, 37);
            t.nav = rgb(22, 32, 49);
            t.card = rgb(27, 39, 59);
            t.card_hover = rgb(35, 51, 74);
            t.stroke = rgb(53, 71, 96);
            t.selected = rgb(35, 62, 94);
            t.text = rgb(237, 245, 255);
            t.dim = rgb(177, 197, 221);
            t.faint = rgb(137, 159, 189);
            t.accent = rgb(146, 205, 255);
            t.on_accent = rgb(17, 41, 66);
            t.button = rgb(37, 54, 80);
            t.button_hover = rgb(48, 69, 100);
        } else {
            t.bg = rgb(246, 249, 253);
            t.nav = rgb(236, 242, 250);
            t.card = rgb(255, 255, 255);
            t.card_hover = rgb(237, 245, 255);
            t.stroke = rgb(202, 216, 234);
            t.selected = rgb(219, 234, 252);
            t.text = rgb(24, 42, 67);
            t.dim = rgb(65, 87, 116);
            t.faint = rgb(88, 110, 139);
            t.accent = rgb(13, 87, 167);
            t.button = rgb(228, 238, 252);
            t.button_hover = rgb(212, 229, 250);
        }
        t.track = t.stroke;
        t
    }

    pub fn rail(self) -> COLORREF {
        mix(self.bg, self.nav, 0.55)
    }

    pub fn dark() -> Self {
        Theme {
            dark: true,
            bg: rgb(16, 22, 33),
            nav: rgb(20, 27, 40),
            card: rgb(27, 36, 52),
            card_hover: rgb(36, 49, 69),
            stroke: rgb(47, 61, 81),
            selected: rgb(35, 57, 83),
            text: rgb(236, 244, 255),
            dim: rgb(167, 187, 211),
            faint: rgb(124, 144, 169),
            accent: rgb(141, 205, 255),
            on_accent: rgb(15, 34, 55),
            green: rgb(108, 203, 95),
            red: rgb(255, 99, 99),
            orange: rgb(252, 185, 0),
            blue: rgb(96, 205, 255),
            track: rgb(47, 61, 81),
            button: rgb(36, 49, 69),
            button_hover: rgb(46, 65, 92),
        }
    }

    pub fn light() -> Self {
        Theme {
            dark: false,
            bg: rgb(240, 246, 253),
            nav: rgb(247, 250, 254),
            card: rgb(255, 255, 255),
            card_hover: rgb(238, 245, 253),
            stroke: rgb(205, 218, 234),
            selected: rgb(219, 236, 251),
            text: rgb(23, 42, 67),
            dim: rgb(68, 91, 120),
            faint: rgb(87, 108, 136),
            accent: rgb(21, 86, 145),
            on_accent: rgb(255, 255, 255),
            green: rgb(15, 123, 15),
            red: rgb(196, 43, 28),
            orange: rgb(157, 93, 0),
            blue: rgb(0, 95, 184),
            track: rgb(205, 218, 234),
            button: rgb(238, 245, 253),
            button_hover: rgb(222, 237, 253),
        }
    }
}

/// `a` mixed towards `b` by `t` (0..1).
pub fn mix(a: COLORREF, b: COLORREF, t: f32) -> COLORREF {
    let (ar, ag, ab) = split(a);
    let (br, bg, bb) = split(b);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0.0, 1.0)).round() as u8;
    rgb(m(ar, br), m(ag, bg), m(ab, bb))
}

// ---- easing ------------------------------------------------------------------------------------

pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}

/// A value moving from `from` to `to` over `ms` milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    pub from: f32,
    pub to: f32,
    pub start: Instant,
    pub ms: f32,
}

impl Tween {
    pub fn new(v: f32) -> Self {
        Tween { from: v, to: v, start: Instant::now(), ms: 1.0 }
    }
    /// Starts moving from where it is now.
    pub fn go(&mut self, to: f32, ms: f32) {
        if (to - self.to).abs() < f32::EPSILON {
            return;
        }
        self.from = self.value();
        self.to = to;
        self.start = Instant::now();
        self.ms = ms.max(1.0);
    }
    pub fn progress(&self) -> f32 {
        (self.start.elapsed().as_secs_f32() * 1000.0 / self.ms).min(1.0)
    }
    pub fn value(&self) -> f32 {
        self.from + (self.to - self.from) * ease_out(self.progress())
    }
    pub fn running(&self) -> bool {
        self.progress() < 1.0
    }
}

// ---- fonts -------------------------------------------------------------------------------------

/// The body font face (Segoe UI Variable on Windows 11, else Segoe UI).
pub fn text_face(display: bool) -> &'static str {
    static HAS_VARIABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let has = *HAS_VARIABLE.get_or_init(|| face_exists("Segoe UI Variable Text"));
    match (has, display) {
        (true, true) => "Segoe UI Variable Display",
        (true, false) => "Segoe UI Variable Text",
        _ => "Segoe UI",
    }
}

fn face_exists(face: &str) -> bool {
    unsafe {
        let f = crate::ui::font(12, 400, face);
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, HGDIOBJ(f.0));
        let mut got = [0u16; 64];
        GetTextFaceW(dc, Some(&mut got));
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(HGDIOBJ(f.0));
        crate::util::from_wide(&got).eq_ignore_ascii_case(face)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Face {
    Text,
    Display,
    Workspace,
    Icons,
}

/// Fonts by (size in px, weight, face), created once per window and DPI.
#[derive(Default)]
pub struct Fonts {
    list: Vec<((i32, i32, Face), HFONT)>,
}

impl Fonts {
    pub fn get(&mut self, px: i32, weight: i32, face: Face) -> HFONT {
        if let Some((_, f)) = self.list.iter().find(|(k, _)| *k == (px, weight, face)) {
            return *f;
        }
        let name = match face {
            Face::Text => text_face(false),
            Face::Display => text_face(true),
            Face::Workspace => "Segoe UI",
            Face::Icons => crate::ui::icon_font_face(),
        };
        let f = unsafe {
            CreateFontW(
                -px,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                if face == Face::Icons { ANTIALIASED_QUALITY } else { CLEARTYPE_QUALITY },
                0,
                &HSTRING::from(name),
            )
        };
        self.list.push(((px, weight, face), f));
        f
    }

    /// Frees every font (after a DPI change, or on close).
    pub fn clear(&mut self) {
        for (_, f) in self.list.drain(..) {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(f.0));
            }
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        self.clear();
    }
}

// ---- back buffer -------------------------------------------------------------------------------

/// A 32-bit bitmap selected into a memory DC: shapes are written straight into its pixels, text
/// is drawn with GDI. Opaque (the window shows it with BitBlt).
pub struct Buffer {
    pub dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub w: i32,
    pub h: i32,
}

impl Buffer {
    pub fn new(w: i32, h: i32) -> Option<Self> {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            match CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bmp) if !bits.is_null() => {
                    let old = SelectObject(dc, HGDIOBJ(bmp.0));
                    SetBkMode(dc, TRANSPARENT);
                    Some(Buffer { dc, bmp, old, bits: bits.cast(), w, h })
                }
                _ => {
                    let _ = DeleteDC(dc);
                    None
                }
            }
        }
    }

    pub fn px(&mut self) -> &mut [u32] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize)
        }
    }

    /// Draws a user-chosen icon: premultiplied ARGB pixels (`custom_icon::Sprite`), source-over,
    /// with an optional extra fade. The dashboard uses it for the device bar and the header.
    pub fn rgba(&mut self, px: &[u32], w: i32, x: i32, y: i32, alpha: f32) {
        if w <= 0 || alpha <= 0.0 {
            return;
        }
        let (bw, bh) = (self.w, self.h);
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
        if a == 0 {
            return;
        }
        let h = (px.len() / w as usize) as i32;
        let dst = self.px();
        for yy in 0..h {
            for xx in 0..w {
                let (dx, dy) = (x + xx, y + yy);
                if dx < 0 || dy < 0 || dx >= bw || dy >= bh {
                    continue;
                }
                let s = px[(yy * w + xx) as usize];
                let sa = ((s >> 24) & 0xFF) * a / 255;
                if sa == 0 {
                    continue;
                }
                let d = &mut dst[(dy * bw + dx) as usize];
                let inv = 255 - sa;
                let ch = |shift: u32| (((s >> shift) & 0xFF) * a / 255 + ((*d >> shift) & 0xFF) * inv / 255).min(255);
                let na = (sa + ((*d >> 24) & 0xFF) * inv / 255).min(255);
                *d = na << 24 | ch(16) << 16 | ch(8) << 8 | ch(0);
            }
        }
    }

    /// Copies all pixels of `other` (same size) into this buffer.
    pub fn copy_from(&mut self, other: &mut Buffer) {
        if other.w == self.w && other.h == self.h {
            let src = other.px().to_vec();
            self.px().copy_from_slice(&src);
        }
    }

    /// Shows the buffer in `hdc` at (0, 0).
    pub fn blit(&self, hdc: HDC) {
        unsafe {
            let _ = BitBlt(hdc, 0, 0, self.w, self.h, Some(self.dc), 0, 0, SRCCOPY);
        }
    }

    // -- shapes (coordinates in px) --

    fn put(&mut self, x: i32, y: i32, c: u32, a: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a <= 0.0 {
            return;
        }
        let i = (y * self.w + x) as usize;
        let d = unsafe { &mut *self.bits.add(i) };
        if a >= 1.0 {
            *d = c;
            return;
        }
        let ai = (a * 256.0) as u32;
        let ch = |sh: u32| ((((c >> sh) & 0xFF) * ai + ((*d >> sh) & 0xFF) * (256 - ai)) >> 8) & 0xFF;
        *d = 0xFF00_0000 | ch(16) << 16 | ch(8) << 8 | ch(0);
    }

    pub fn clear(&mut self, c: COLORREF) {
        let v = pixel(c);
        self.px().fill(v);
    }

    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: COLORREF) {
        let v = pixel(c);
        let (x0, x1) = (x.max(0), (x + w).min(self.w));
        let (y0, y1) = (y.max(0), (y + h).min(self.h));
        if x0 >= x1 {
            return;
        }
        let stride = self.w as usize;
        let px = self.px();
        for yy in y0..y1 {
            px[yy as usize * stride + x0 as usize..yy as usize * stride + x1 as usize].fill(v);
        }
    }

    /// Filled rounded rectangle with anti-aliased corners, at opacity `alpha` (0..1).
    #[allow(clippy::too_many_arguments)]
    pub fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: COLORREF, alpha: f32) {
        let v = pixel(c);
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        let _ = self.px();
        let (x0, x1) = (x.floor() as i32, (x + w).ceil() as i32);
        let (y0, y1) = (y.floor() as i32, (y + h).ceil() as i32);
        for yy in y0.max(0)..y1.min(self.h) {
            let cy = yy as f32 + 0.5;
            for xx in x0.max(0)..x1.min(self.w) {
                let cx = xx as f32 + 0.5;
                // Distance outside the shape (negative inside), rounded box SDF.
                let qx = (cx - (x + w / 2.0)).abs() - (w / 2.0 - r);
                let qy = (cy - (y + h / 2.0)).abs() - (h / 2.0 - r);
                let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
                let cov = (0.5 - outside).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.put(xx, yy, v, cov * alpha);
                }
            }
        }
    }

    /// Card: 1 px stroke and fill, like Windows 11 cards.
    #[allow(clippy::too_many_arguments)]
    pub fn card(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, fill: COLORREF, stroke: COLORREF) {
        self.rrect(x, y, w, h, r, stroke, 1.0);
        self.rrect(x + 1.0, y + 1.0, w - 2.0, h - 2.0, (r - 1.0).max(0.0), fill, 1.0);
    }

    /// Anti-aliased ring of thickness `t` around (cx, cy): the arc runs clockwise from the top over
    /// `frac` (0..1) of the circle, with round ends; `frac` >= 1 draws the whole ring.
    #[allow(clippy::too_many_arguments)]
    pub fn arc(&mut self, cx: f32, cy: f32, r: f32, t: f32, frac: f32, c: COLORREF, alpha: f32) {
        if frac <= 0.0 {
            return;
        }
        let v = pixel(c);
        let _ = self.px();
        let tau = std::f32::consts::TAU;
        let sweep = frac.min(1.0) * tau;
        // The two ends, for the round caps.
        let end = |a: f32| (cx + r * a.sin(), cy - r * a.cos());
        let (s0, s1) = (end(0.0), end(sweep));
        let reach = r + t;
        for yy in (cy - reach).floor() as i32..=(cy + reach).ceil() as i32 {
            for xx in (cx - reach).floor() as i32..=(cx + reach).ceil() as i32 {
                let (x, y) = (xx as f32 + 0.5, yy as f32 + 0.5);
                let (dx, dy) = (x - cx, y - cy);
                // Angle clockwise from the top, 0..TAU.
                let mut a = dx.atan2(-dy);
                if a < 0.0 {
                    a += tau;
                }
                let sd = if frac >= 1.0 || a <= sweep {
                    (dx.hypot(dy) - r).abs() - t / 2.0
                } else {
                    (x - s0.0).hypot(y - s0.1).min((x - s1.0).hypot(y - s1.1)) - t / 2.0
                };
                let cov = (0.5 - sd).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.put(xx, yy, v, cov * alpha);
                }
            }
        }
    }

    /// Draws a size x size coverage mask (0-255) at (x, y) in colour `c`.
    pub fn mask(&mut self, x: i32, y: i32, size: i32, a: &[u8], c: COLORREF) {
        let v = pixel(c);
        let _ = self.px();
        for yy in 0..size {
            for xx in 0..size {
                let cov = a[(yy * size + xx) as usize];
                if cov > 0 {
                    self.put(x + xx, y + yy, v, cov as f32 / 255.0);
                }
            }
        }
    }

    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, c: COLORREF, alpha: f32) {
        self.rrect(cx - r, cy - r, 2.0 * r, 2.0 * r, r, c, alpha);
    }

    /// Anti-aliased line of width `t`.
    #[allow(clippy::too_many_arguments)]
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, t: f32, c: COLORREF, alpha: f32) {
        let v = pixel(c);
        let _ = self.px();
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let half = t / 2.0;
        let (bx0, bx1) = ((x0.min(x1) - half - 1.0).floor() as i32, (x0.max(x1) + half + 1.0).ceil() as i32);
        let (by0, by1) = ((y0.min(y1) - half - 1.0).floor() as i32, (y0.max(y1) + half + 1.0).ceil() as i32);
        for yy in by0.max(0)..by1.min(self.h) {
            for xx in bx0.max(0)..bx1.min(self.w) {
                let (px, py) = (xx as f32 + 0.5, yy as f32 + 0.5);
                let u = (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0);
                let (ex, ey) = (x0 + u * dx - px, y0 + u * dy - py);
                let d = (ex * ex + ey * ey).sqrt();
                let cov = (half + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.put(xx, yy, v, cov * alpha);
                }
            }
        }
    }

    /// Vertical gradient fill from the line down to `bottom` (the area under a chart line):
    /// column `x` gets `top_alpha` at `y` fading to 0 at `bottom`.
    pub fn column_fade(&mut self, x: i32, y: f32, bottom: f32, c: COLORREF, top_alpha: f32) {
        let v = pixel(c);
        let _ = self.px();
        let (y0, y1) = (y.ceil() as i32, bottom as i32);
        let span = (bottom - y).max(1.0);
        for yy in y0.max(0)..y1.min(self.h) {
            let a = top_alpha * (1.0 - (yy as f32 - y) / span);
            self.put(x, yy, v, a);
        }
    }

    // -- text --

    /// Draws `text` into `rc` (px) with GDI's DrawTextW and the given flags.
    pub fn text(&mut self, text: &str, font: HFONT, c: COLORREF, rc: RECT, flags: DRAW_TEXT_FORMAT) {
        let mut w: Vec<u16> = text.encode_utf16().collect();
        let mut rc = rc;
        unsafe {
            let old = SelectObject(self.dc, HGDIOBJ(font.0));
            SetTextColor(self.dc, c);
            DrawTextW(self.dc, &mut w, &mut rc, flags | DT_NOPREFIX);
            SelectObject(self.dc, old);
        }
    }

    /// Single line at (x, y) top-left; returns its width.
    pub fn text_at(&mut self, text: &str, font: HFONT, c: COLORREF, x: i32, y: i32) -> i32 {
        let sz = self.measure(text, font);
        self.text(text, font, c, RECT { left: x, top: y, right: x + sz.cx + 2, bottom: y + sz.cy }, DT_LEFT | DT_SINGLELINE);
        sz.cx
    }

    pub fn measure(&mut self, text: &str, font: HFONT) -> SIZE {
        let w: Vec<u16> = text.encode_utf16().collect();
        let mut sz = SIZE::default();
        unsafe {
            let old = SelectObject(self.dc, HGDIOBJ(font.0));
            let _ = GetTextExtentPoint32W(self.dc, &w, &mut sz);
            SelectObject(self.dc, old);
        }
        sz
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

/// COLORREF (0x00BBGGRR) as an opaque DIB pixel (0xFFRRGGBB).
pub fn pixel(c: COLORREF) -> u32 {
    let (r, g, b) = split(c);
    0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32
}

pub fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

// ---- hit areas ---------------------------------------------------------------------------------

/// Clickable areas registered while painting.
#[derive(Default)]
pub struct Hits {
    list: Vec<(RECT, u32)>,
}

impl Hits {
    pub fn clear(&mut self) {
        self.list.clear();
    }
    pub fn add(&mut self, r: RECT, id: u32) {
        self.list.push((r, id));
    }
    pub fn at(&self, x: i32, y: i32) -> Option<u32> {
        self.list.iter().rev().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|(_, id)| *id)
    }
    pub fn rect_of(&self, id: u32) -> Option<RECT> {
        self.list.iter().find(|(_, i)| *i == id).map(|(r, _)| *r)
    }
}

// ---- window frame ------------------------------------------------------------------------------

/// Dark or light title bar in the window's own background colour, rounded corners (Windows 11).
pub fn style_frame(hwnd: HWND, t: &Theme) {
    unsafe {
        let dark: i32 = t.dark as i32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), &dark as *const i32 as *const c_void, 4);
        let caption = t.bg.0;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(35), &caption as *const u32 as *const c_void, 4);
        let round: i32 = 2; // DWMWCP_ROUND
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &round as *const i32 as *const c_void, 4);
    }
}

/// Drawn button: rounded, accent (primary) or neutral, with a hover tint.
#[allow(clippy::too_many_arguments)]
pub fn button(b: &mut Buffer, fonts: &mut Fonts, t: &Theme, s: f32, r: RECT, label: &str, primary: bool, hover: f32, enabled: bool) {
    let (x, y, w, h) = (r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32);
    let (fill, fg) = if primary {
        (if t.dark { mix(t.accent, rgb(255, 255, 255), 0.12 * hover) } else { mix(t.accent, rgb(0, 0, 0), 0.12 * hover) }, t.on_accent)
    } else {
        (mix(t.button, t.button_hover, hover), t.text)
    };
    let (fill, fg) = if enabled { (fill, fg) } else { (mix(t.button, t.bg, 0.5), t.faint) };
    if primary && enabled {
        b.rrect(x, y, w, h, 4.0 * s, fill, 1.0);
    } else {
        b.card(x, y, w, h, 4.0 * s, fill, t.stroke);
    }
    let f = fonts.get((14.0 * s).round() as i32, 400, Face::Text);
    b.text(label, f, fg, r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

// ---- the earbuds icon ----------------------------------------------------------------------------

/// Top and bottom of the earbuds' outline, as parts of the icon's size (for lining it up with glyphs).
pub const EARBUDS_INK: (f32, f32) = (0.13, 0.955);

/// Opacity of a bud that is not reporting (asleep or in the closed case).
const BUD_OFF: u32 = 110;

/// Coverage (0-255, size x size) of the earbuds icon in the outline style of the Fluent glyphs: two
/// buds with stems, the ear tips facing each other. A side that is off is drawn faint.
pub fn earbuds_icon(size: i32, left_on: bool, right_on: bool) -> Vec<u8> {
    let n = size.max(8);
    let s = n as f32;
    // Signed distances in units of the icon size (the right bud; the left one is its mirror).
    fn ellipse(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
        (((x - cx) / rx).hypot((y - cy) / ry) - 1.0) * rx.min(ry)
    }
    fn capsule(x: f32, y: f32, (ax, ay): (f32, f32), (bx, by): (f32, f32), r: f32) -> f32 {
        let (px, py, dx, dy) = (x - ax, y - ay, bx - ax, by - ay);
        let h = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (px - dx * h).hypot(py - dy * h) - r
    }
    fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
        let h = (k - (a - b).abs()).max(0.0) / k;
        a.min(b) - h * h * k / 4.0
    }
    let body = |x: f32, y: f32| {
        let head = ellipse(x, y, 0.80, 0.31, 0.15, 0.145);
        smooth_min(head, capsule(x, y, (0.845, 0.38), (0.89, 0.86), 0.06), 0.06)
    };
    let tip = |x: f32, y: f32| ellipse(x, y, 0.635, 0.37, 0.05, 0.06);
    let stroke = (s / 14.0).max(1.0) / s;
    let ss = 4;
    let mut out = vec![0u8; (n * n) as usize];
    for py in 0..n {
        for px in 0..n {
            let left = px * 2 < n;
            let mut hits = 0;
            for sy in 0..ss {
                for sx in 0..ss {
                    let x = (px as f32 + (sx as f32 + 0.5) / ss as f32) / s;
                    let y = (py as f32 + (sy as f32 + 0.5) / ss as f32) / s;
                    let x = if left { 1.0 - x } else { x };
                    if body(x, y).abs() <= stroke / 2.0 || tip(x, y) <= stroke * 0.2 {
                        hits += 1;
                    }
                }
            }
            let cover = hits * 255 / (ss * ss) as u32;
            let on = if left { left_on } else { right_on };
            out[(py * n + px) as usize] = if on { cover } else { cover * BUD_OFF / 255 } as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tween_reaches_target() {
        let mut t = Tween::new(0.0);
        assert_eq!(t.value(), 0.0);
        t.go(10.0, 1.0);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(!t.running());
        assert!((t.value() - 10.0).abs() < 1e-4);
    }

    #[test]
    fn buffer_shapes() {
        let mut b = Buffer::new(40, 20).unwrap();
        b.clear(rgb(0, 0, 0));
        b.rrect(0.0, 0.0, 40.0, 20.0, 6.0, rgb(255, 255, 255), 1.0);
        let px = b.px();
        assert_eq!(px[10 * 40 + 20] & 0xFFFFFF, 0xFFFFFF); // centre filled
        assert_eq!(px[0] & 0xFFFFFF, 0); // rounded corner left out
        assert!(px[2] & 0xFF > 0 && px[2] & 0xFF < 255 || px[40 + 1] & 0xFF > 0); // anti-aliased edge
        let mut hits = Hits::default();
        hits.add(rect(0, 0, 10, 10), 1);
        hits.add(rect(5, 5, 10, 10), 2);
        assert_eq!(hits.at(6, 6), Some(2));
        assert_eq!(hits.at(1, 1), Some(1));
        assert_eq!(hits.at(30, 30), None);
    }

    #[test]
    fn colours_mix() {
        assert_eq!(mix(rgb(0, 0, 0), rgb(200, 100, 50), 0.5), rgb(100, 50, 25));
        assert_eq!(pixel(rgb(1, 2, 3)), 0xFF01_0203);
    }
}

// ---- shared form painter ------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BoxRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl BoxRect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn inset(self, x: i32, y: i32) -> Self {
        Self::new(self.x + x, self.y + y, self.w - x * 2, self.h - y * 2)
    }

    pub fn right(self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub fn contains(self, point: POINT) -> bool {
        point.x >= self.x && point.x < self.right() && point.y >= self.y && point.y < self.bottom()
    }
}

#[derive(Clone, Copy)]
pub enum Text {
    Body,
    Strong,
    Level,
    Heading,
    Small,
    Icon,
}

impl Text {
    fn spec(self) -> (f32, i32, Face) {
        match self {
            Text::Body => (14.0, 400, Face::Workspace),
            Text::Strong => (14.0, 600, Face::Workspace),
            Text::Level => (16.0, 600, Face::Workspace),
            Text::Heading => (29.0, 600, Face::Workspace),
            Text::Small => (12.0, 400, Face::Workspace),
            Text::Icon => (16.0, 400, Face::Icons),
        }
    }
}

/// Prefer spaces as wrap points when the words fit. For scripts without spaces
/// or an individual token wider than the line, keep GDI's native line breaking.
fn wrap_at_spaces(text: &str, width: i32, mut measure: impl FnMut(&str) -> i32) -> Option<String> {
    if !text.contains(' ') {
        return None;
    }
    let mut wrapped = String::with_capacity(text.len());
    let mut line = String::new();
    for (i, paragraph) in text.split('\n').enumerate() {
        if i > 0 {
            wrapped.push('\n');
        }
        let paragraph = paragraph.trim_end_matches('\r');
        let mut words = paragraph.split(' ');
        line.clear();
        line.push_str(words.next().unwrap_or_default());
        if measure(&line) > width {
            return None;
        }
        for word in words {
            let previous = line.len();
            line.push(' ');
            line.push_str(word);
            if measure(&line) > width {
                if measure(word) > width {
                    return None;
                }
                line.truncate(previous);
                wrapped.push_str(line.trim_end_matches(' '));
                wrapped.push('\n');
                line.clear();
                line.push_str(word);
            }
        }
        wrapped.push_str(line.trim_end_matches(' '));
    }
    Some(wrapped)
}

fn wrapped_gdi_text(dc: HDC, text: &str, width: i32) -> Option<String> {
    wrap_at_spaces(text, width, |line| {
        let chars: Vec<u16> = line.encode_utf16().collect();
        let mut size = SIZE::default();
        unsafe { let _ = GetTextExtentPoint32W(dc, &chars, &mut size); }
        size.cx
    })
}

/// Measures wrapped GDI text using the same font and DPI as the canvas.
pub struct TextMeasure {
    dc: HDC,
    dpi: u32,
}

thread_local! {
    static MEASURE_FONTS: std::cell::RefCell<Fonts> = std::cell::RefCell::new(Fonts::default());
}

impl TextMeasure {
    pub fn new(dpi: u32) -> Self {
        Self { dc: unsafe { CreateCompatibleDC(None) }, dpi: dpi.max(1) }
    }

    pub fn width(&self, label: &str, role: Text) -> i32 {
        let (size, weight, face) = role.spec();
        let dpi = self.dpi as i32;
        let width = MEASURE_FONTS.with(|fonts| unsafe {
            let font = fonts.borrow_mut().get((size * self.dpi as f32 / 96.0).round() as i32, weight, face);
            let previous = SelectObject(self.dc, HGDIOBJ(font.0));
            let text: Vec<u16> = label.encode_utf16().collect();
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(self.dc, &text, &mut size);
            SelectObject(self.dc, previous);
            size.cx
        });
        (width * 96 + dpi - 1) / dpi
    }

    pub fn longest_word(&self, label: &str, role: Text) -> i32 {
        let (size, weight, face) = role.spec();
        let dpi = self.dpi as i32;
        let width = MEASURE_FONTS.with(|fonts| unsafe {
            let font = fonts.borrow_mut().get((size * self.dpi as f32 / 96.0).round() as i32, weight, face);
            let previous = SelectObject(self.dc, HGDIOBJ(font.0));
            let width = label.split_whitespace().map(|word| {
                let text: Vec<u16> = word.encode_utf16().collect();
                let mut size = SIZE::default();
                let _ = GetTextExtentPoint32W(self.dc, &text, &mut size);
                size.cx
            }).max().unwrap_or(0);
            SelectObject(self.dc, previous);
            width
        });
        (width * 96 + dpi - 1) / dpi
    }

    pub fn height(&self, label: &str, role: Text, width: i32) -> i32 {
        if label.is_empty() || width <= 0 { return 0; }
        let (size, weight, face) = role.spec();
        let dpi = self.dpi as i32;
        let mut rect = rect(0, 0, (width * dpi + 48) / 96, 0);
        let height = MEASURE_FONTS.with(|fonts| unsafe {
            let font = fonts.borrow_mut().get((size * self.dpi as f32 / 96.0).round() as i32, weight, face);
            let previous = SelectObject(self.dc, HGDIOBJ(font.0));
            let wrapped = wrapped_gdi_text(self.dc, label, rect.right);
            let mut chars: Vec<u16> = wrapped.as_deref().unwrap_or(label).encode_utf16().collect();
            let wrap = if wrapped.is_some() { DRAW_TEXT_FORMAT(0) } else { DT_WORDBREAK };
            let height = DrawTextW(self.dc, &mut chars, &mut rect, wrap | DT_CALCRECT | DT_NOPREFIX);
            SelectObject(self.dc, previous);
            height
        });
        (height * 96 + dpi - 1) / dpi
    }
}

impl Drop for TextMeasure {
    fn drop(&mut self) {
        unsafe { let _ = DeleteDC(self.dc); }
    }
}

pub fn selector_value_width(row_width: i32) -> i32 {
    (row_width * 38 / 100).clamp(82, 190)
}

pub fn field_text_bounds(row: BoxRect) -> BoxRect {
    BoxRect::new(row.x + 9, row.y + 3, row.w - 29, row.h - 6)
}

/// Draws the layout on the shared anti-aliased back buffer.
pub struct Painter<'a> {
    buf: &'a mut Buffer,
    fonts: &'a mut Fonts,
    s: f32,
    pub color: Theme,
}

impl<'a> Painter<'a> {
    pub fn new(buf: &'a mut Buffer, fonts: &'a mut Fonts, dpi: u32, dark: bool) -> Self {
        Self { buf, fonts, s: dpi as f32 / 96.0, color: Theme::workspace(dark) }
    }

    fn px(&self, v: i32) -> f32 {
        v as f32 * self.s
    }

    fn xywh(&self, b: BoxRect) -> (f32, f32, f32, f32) {
        (self.px(b.x), self.px(b.y), self.px(b.w), self.px(b.h))
    }

    fn prect(&self, b: BoxRect) -> RECT {
        RECT {
            left: self.px(b.x).round() as i32,
            top: self.px(b.y).round() as i32,
            right: self.px(b.right()).round() as i32,
            bottom: self.px(b.bottom()).round() as i32,
        }
    }

    pub fn fill(&mut self, b: BoxRect, color: COLORREF) {
        let (x, y, w, h) = self.xywh(b);
        self.buf.fill(x.round() as i32, y.round() as i32, w.round() as i32, h.round() as i32, color);
    }

    pub fn pill(&mut self, b: BoxRect, radius: i32, fill: COLORREF, edge: COLORREF) {
        let (x, y, w, h) = self.xywh(b);
        if fill == edge {
            self.buf.rrect(x, y, w, h, self.px(radius), fill, 1.0);
        } else {
            self.buf.card(x, y, w, h, self.px(radius), fill, edge);
        }
    }

    /// A small inset mark identifies keyboard focus without tracing the control edge.
    pub fn focus_mark(&mut self, b: BoxRect, ink: COLORREF) {
        self.pill(BoxRect::new(b.right() - 6, b.y + (b.h - 10) / 2, 2, 10), 1, ink, ink);
    }

    fn dot(&mut self, b: BoxRect, color: COLORREF) {
        let (x, y, w, h) = self.xywh(b);
        self.buf.circle(x + w / 2.0, y + h / 2.0, w.min(h) / 2.0, color, 1.0);
    }

    fn segment(&mut self, a: (i32, i32), b: (i32, i32), color: COLORREF) {
        self.buf.line(self.px(a.0), self.px(a.1), self.px(b.0), self.px(b.1), (1.4 * self.s).max(1.0), color, 1.0);
    }

    fn font(&mut self, role: Text) -> HFONT {
        let (px, weight, face) = role.spec();
        self.fonts.get((px * self.s).round() as i32, weight, face)
    }

    pub fn text(&mut self, b: BoxRect, title: &str, role: Text, color: COLORREF, flags: DRAW_TEXT_FORMAT) {
        if title.is_empty() || b.w <= 0 {
            return;
        }
        let font = self.font(role);
        let mut rect = self.prect(b);
        if !flags.contains(DT_WORDBREAK) {
            self.buf.text(title, font, color, rect, flags);
            return;
        }
        let wrapped = unsafe {
            let previous = SelectObject(self.buf.dc, HGDIOBJ(font.0));
            let wrapped = wrapped_gdi_text(self.buf.dc, title, rect.right - rect.left);
            SelectObject(self.buf.dc, previous);
            wrapped
        };
        let draw_text = wrapped.as_deref().unwrap_or(title);
        let mut draw_flags = DRAW_TEXT_FORMAT(flags.0 & !DT_VCENTER.0);
        if wrapped.is_some() {
            draw_flags.0 &= !DT_WORDBREAK.0;
        }
        if flags.contains(DT_VCENTER) {
            let mut text: Vec<u16> = draw_text.encode_utf16().collect();
            let mut measured = rect;
            let height = unsafe {
                let previous = SelectObject(self.buf.dc, HGDIOBJ(font.0));
                let height = DrawTextW(self.buf.dc, &mut text, &mut measured, draw_flags | DT_CALCRECT | DT_NOPREFIX);
                SelectObject(self.buf.dc, previous);
                height
            };
            let available = rect.bottom - rect.top;
            if height > available {
                let align = DRAW_TEXT_FORMAT(flags.0 & (DT_CENTER.0 | DT_RIGHT.0));
                self.buf.text(title, font, color, rect, align | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
                return;
            }
            rect.top += (available - height + 1) / 2;
        }
        self.buf.text(draw_text, font, color, rect, draw_flags);
    }

    pub fn one_line(&mut self, b: BoxRect, title: &str, role: Text, color: COLORREF) {
        self.text(b, title, role, color, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
    }

    pub fn chevron(&mut self, x: i32, y: i32, vertical: bool, color: COLORREF) {
        if vertical {
            self.segment((x - 4, y - 2), (x, y + 2), color);
            self.segment((x, y + 2), (x + 4, y - 2), color);
        } else {
            self.segment((x - 2, y - 4), (x + 2, y), color);
            self.segment((x + 2, y), (x - 2, y + 4), color);
        }
    }

    pub fn charge_ring(&mut self, b: BoxRect, level: i32) {
        let (x, y, w, h) = self.xywh(b);
        let t = (2.0 * self.s).max(1.0);
        let r = w.min(h) / 2.0 - t / 2.0;
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        self.buf.arc(cx, cy, r, t, 1.0, self.color.stroke, 1.0);
        if level > 0 {
            self.buf.arc(cx, cy, r, t, (level as f32 / 100.0).min(1.0), self.color.accent, 1.0);
        }
    }

    /// Accent (primary) or neutral button, the same shape language as the device page.
    pub fn button(&mut self, r: BoxRect, label: &str, primary: bool, hover: bool, pressed: bool, focused: bool, enabled: bool) {
        let c = self.color;
        let base = if primary { c.accent } else { c.button };
        let fill = if !enabled {
            mix(c.button, c.bg, 0.5)
        } else if pressed {
            mix(base, c.bg, 0.2)
        } else if hover {
            if primary { mix(base, if c.dark { crate::ui::rgb(255, 255, 255) } else { crate::ui::rgb(0, 0, 0) }, 0.12) } else { c.button_hover }
        } else {
            base
        };
        let ink = if !enabled {
            c.faint
        } else if primary {
            c.on_accent
        } else {
            c.text
        };
        self.pill(r, 8, fill, fill);
        if focused && enabled {
            self.focus_mark(r, if primary { c.on_accent } else { c.accent });
        }
        self.text(r.inset(8, 3), label, Text::Strong, ink, DT_CENTER | DT_WORDBREAK | DT_VCENTER);
    }

    pub fn tab(&mut self, r: BoxRect, label: &str, active: bool, hover: bool, focused: bool) {
        let c = self.color;
        let fill = if active { c.selected } else if hover { c.button_hover } else { c.bg };
        self.pill(r, 7, fill, fill);
        if focused {
            self.focus_mark(r, c.accent);
        }
        let role = if active { Text::Strong } else { Text::Body };
        self.text(r.inset(8, 3), label, role, if active { c.accent } else { c.text }, DT_CENTER | DT_WORDBREAK | DT_VCENTER);
    }

    pub fn toggle(&mut self, r: BoxRect, label: &str, on: bool, hover: bool, focused: bool, enabled: bool) {
        let c = self.color;
        let ink = if enabled { c.text } else { c.faint };
        if hover && enabled {
            self.pill(r, 4, c.card_hover, c.card_hover);
        }
        if focused && enabled {
            self.focus_mark(r, c.accent);
        }
        let on = on && enabled;
        let middle = r.y + r.h / 2;
        let track = BoxRect::new(r.right() - 48, middle - 10, 40, 20);
        let fill = if on { c.accent } else if enabled { c.track } else { mix(c.track, c.card, 0.45) };
        self.pill(track, 10, fill, fill);
        let x = if on { track.right() - 17 } else { track.x + 3 };
        self.dot(BoxRect::new(x, middle - 7, 14, 14), if on { c.on_accent } else if enabled { c.dim } else { c.faint });
        let role = if r.h <= 30 { Text::Small } else { Text::Body };
        self.text(BoxRect::new(r.x + 6, r.y + 4, r.w - 59, r.h - 8), label, role, ink, DT_LEFT | DT_WORDBREAK | DT_VCENTER);
    }

    pub fn selector(&mut self, r: BoxRect, label: &str, value: &str, hover: bool, focused: bool, enabled: bool) {
        self.selector_sized(r, selector_value_width(r.w), label, value, hover, focused, enabled);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn selector_sized(&mut self, r: BoxRect, w: i32, label: &str, value: &str, hover: bool, focused: bool, enabled: bool) {
        let c = self.color;
        let ink = if enabled { c.text } else { c.faint };
        let middle = r.y + r.h / 2;
        let control = BoxRect::new(r.right() - w - 3, middle - 17, w, 34);
        self.choice_fill(control, hover && enabled, focused && enabled);
        self.one_line(BoxRect::new(control.x + 9, control.y, w - 29, control.h), value, Text::Body, ink);
        self.chevron(control.right() - 14, middle, true, c.dim);
        self.text(BoxRect::new(r.x + 6, r.y + 6, r.w - w - 18, r.h - 12), label, Text::Body, ink, DT_LEFT | DT_WORDBREAK | DT_VCENTER);
    }

    /// A full-width choice field without its own label (the label is a separate form row).
    pub fn field(&mut self, r: BoxRect, value: &str, hover: bool, focused: bool, enabled: bool) {
        let c = self.color;
        let ink = if enabled { c.text } else { c.faint };
        self.choice_fill(r, hover && enabled, focused && enabled);
        self.one_line(field_text_bounds(r), value, Text::Body, ink);
        self.chevron(r.right() - 14, r.y + r.h / 2, true, c.dim);
    }

    /// Form-style selector for dialogs: label above a full-width field, so long values fit.
    pub fn selector_stacked(&mut self, r: BoxRect, label: &str, value: &str, hover: bool, focused: bool) {
        let c = self.color;
        self.one_line(BoxRect::new(r.x + 2, r.y, r.w - 4, 20), label, Text::Body, c.dim);
        let control = BoxRect::new(r.x, r.y + 24, r.w, 32);
        self.choice_fill(control, hover, focused);
        self.one_line(BoxRect::new(control.x + 9, control.y, control.w - 29, control.h), value, Text::Body, c.text);
        self.chevron(control.right() - 14, control.y + control.h / 2, true, c.dim);
    }

    fn choice_fill(&mut self, control: BoxRect, hover: bool, focused: bool) {
        let c = self.color;
        let fill = if hover { c.button_hover } else { c.button };
        self.pill(control, 6, fill, fill);
        if focused {
            self.focus_mark(control, c.accent);
        }
    }

    /// Horizontal slider: rounded track, accent fill up to `frac` (0..1), round thumb.
    pub fn slider(&mut self, r: BoxRect, frac: f32, hover: bool, focused: bool) {
        let c = self.color;
        let frac = frac.clamp(0.0, 1.0);
        let track = BoxRect::new(r.x + 7, r.y + r.h / 2 - 2, r.w - 14, 4);
        self.pill(track, 2, c.track, c.track);
        let fill_w = ((track.w as f32) * frac).round() as i32;
        if fill_w > 0 {
            self.pill(BoxRect::new(track.x, track.y, fill_w, track.h), 2, c.accent, c.accent);
        }
        let cx = track.x as f32 + (track.w as f32) * frac;
        let cy = (r.y + r.h / 2) as f32;
        self.buf.circle(cx, cy, 7.0, if focused { c.accent } else { c.text }, 1.0);
        if hover || focused {
            self.buf.circle(cx, cy, 9.0, c.accent, 0.25);
        }
    }

    /// One row of an owner-drawn list (device order, versions): selected row gets the accent bar.
    pub fn list_row(&mut self, r: BoxRect, label: &str, selected: bool, hover: bool) {
        let c = self.color;
        if selected {
            self.pill(r, 4, c.selected, c.selected);
            self.pill(BoxRect::new(r.x, r.y + r.h / 2 - 9, 3, 18), 1, c.accent, c.accent);
        } else if hover {
            self.pill(r, 4, c.card_hover, c.card_hover);
        }
        self.one_line(
            BoxRect::new(r.x + 12, r.y, r.w - 20, r.h),
            label,
            if selected { Text::Strong } else { Text::Body },
            if selected { c.accent } else { c.text },
        );
    }
}

#[cfg(test)]
mod wrapping_tests {
    use super::wrap_at_spaces;

    #[test]
    fn keeps_cyrillic_words_intact_when_wrapping() {
        let measure = |line: &str| line.chars().count() as i32;
        assert_eq!(wrap_at_spaces("Запустить симуляцию EQ", 18, measure).as_deref(), Some("Запустить\nсимуляцию EQ"));
        assert_eq!(wrap_at_spaces("Один два\nтри", 8, measure).as_deref(), Some("Один два\nтри"));
        assert!(wrap_at_spaces("Длинноеслово EQ", 5, measure).is_none());
        assert!(wrap_at_spaces("日本語の文章", 4, measure).is_none());
    }
}
