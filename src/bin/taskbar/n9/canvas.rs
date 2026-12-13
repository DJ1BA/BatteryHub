//! The drawn surface of the N9 editor: tabs, preset sliders, rule list and headset controls on
//! the same canvas as every other BatteryHub window. Only the text fields stay native.
use super::*;
use batteryhub::gui::{BoxRect, Buffer, Fonts, Painter, Text, TextMeasure};
use windows::Win32::Graphics::Gdi::{BeginPaint, ClientToScreen, DT_LEFT, DT_TOP, DT_WORDBREAK, EndPaint, PAINTSTRUCT, ScreenToClient};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_SPACE, VK_TAB, VK_UP,
};

const RULE_ROW_HEIGHT: i32 = 24;
const RULE_LIST_INSET: i32 = 6;

enum Kind {
    Card,
    Tab(bool),
    Note,
    Label,
    ScaleMark,
    Value,
    Selector,
    Button(bool),
    Toggle,
    Slider,
    EditCard,
    ListCard,
}

struct Row {
    bounds: BoxRect,
    kind: Kind,
    id: i32,
    text: String,
}

fn slider_value(id: i32) -> (f32, f32, f32) {
    UI.with(|u| {
        let u = u.borrow();
        if (BAND_FIRST..BAND_FIRST + 10).contains(&id) {
            ((u.gains[(id - BAND_FIRST) as usize] as f32 + 12.0) / 24.0, -12.0, 12.0)
        } else if id == HS_MIC_VOL {
            (u.mic_vol as f32 / 100.0, 0.0, 100.0)
        } else {
            (u.mon_vol as f32 / 100.0, 0.0, 100.0)
        }
    })
}

fn rows() -> Vec<Row> {
    let h = WINDOW.get();
    let dpi = unsafe { GetDpiForWindow(h) }.max(96);
    let mut rc = RECT::default();
    let _ = unsafe { GetClientRect(h, &mut rc) };
    build_rows(rc.right * 96 / dpi as i32, dpi)
}

pub(super) fn content_height(width: i32, dpi: u32) -> i32 {
    build_rows(width, dpi).iter().map(|r| r.bounds.bottom()).max().unwrap_or(0) + 12
}

fn build_rows(width: i32, dpi: u32) -> Vec<Row> {
    let (page, rule_active, choices, gains, mic_vol, mon_vol, rule_more, rule_count) = UI.with(|u| {
        let u = u.borrow();
        (u.page, u.rule_active.clone(), u.choices.clone(), u.gains, u.mic_vol, u.mon_vol, u.rule_more, u.rule_labels.len())
    });
    let text = |id| choices.get(&id).and_then(|(labels, sel)| labels.get(*sel)).cloned().unwrap_or_default();
    let body = width.clamp(440, page.max_width());
    let offset = (width - body).max(0) / 2;
    let extra = body - 548;
    let measure = TextMeasure::new(dpi);
    let mut out = Vec::new();
    let mut add = |x, y, w, h, kind, id, text| out.push(Row { bounds: BoxRect::new(x + offset, y, w, h), kind, id, text });
    if page != Page::Games {
        let min_width = 128 + extra / 4;
        let mut x = 16;
        for (tab, id, label) in [(Page::Presets, TAB_PRESETS, tr("Equalizer")), (Page::Headset, TAB_HEADSET, tr("Headset"))] {
            let width = (measure.width(&label, Text::Strong) + 22).max(min_width);
            add(x, 8, width, 34, Kind::Tab(page == tab), id, label);
            x += width + 6;
        }
    }

    match page {
        Page::Presets => {
            let preset = tr("Preset");
            let name = tr("Name");
            let field_x = (measure.width(&preset, Text::Body).max(measure.width(&name, Text::Body)) + 36).clamp(96, 128);
            let commands = [(NEW, tr("New")), (DUPLICATE, tr("Duplicate")), (REMOVE, tr("Delete"))];
            let widths = commands.each_ref().map(|(_, label)| (measure.width(label, Text::Strong) + 24).max(64));
            let right = body - 36;
            let controls_width = widths.iter().sum::<i32>() + 12;
            let separate_row = right - controls_width - 8 - field_x < 96;
            let shift = if separate_row { 41 } else { 0 };
            add(16, 49, body - 32, 320 + shift, Kind::Card, 0, String::new());
            add(28, 54, field_x - 32, 34, Kind::Label, 0, preset);
            let select_right = if separate_row { right } else { right - controls_width - 8 };
            add(field_x, 55, select_right - field_x, 32, Kind::Selector, SELECT, text(SELECT));
            let mut x = if separate_row { (right - controls_width).max(28) } else { right - controls_width };
            for ((id, label), width) in commands.into_iter().zip(widths) {
                add(x, 54 + shift, width, 34, Kind::Button(false), id, label);
                x += width + 6;
            }
            add(28, 91 + shift, field_x - 32, 28, Kind::Label, 0, name);
            add(field_x, 91 + shift, 321 + extra - field_x, 28, Kind::EditCard, PROFILE_NAME, String::new());
            let slider_x = 94;
            let value_x = body - 82;
            let slider_width = value_x - slider_x - 4;
            for (i, label) in ["−12".into(), "−6".into(), "0".into(), "+6".into(), tr("+12 dB")].into_iter().enumerate() {
                let x = slider_x + 7 + (slider_width - 14) * i as i32 / 4;
                add(x - 28, 120 + shift, 56, 18, Kind::ScaleMark, 0, label);
            }
            for (band, freq) in
                [tr("32 Hz"), tr("64 Hz"), tr("125 Hz"), tr("250 Hz"), tr("500 Hz"), tr("1 kHz"), tr("2 kHz"), tr("4 kHz"), tr("8 kHz"), tr("16 kHz")]
                    .into_iter()
                    .enumerate()
            {
                let y = 138 + shift + band as i32 * 23;
                add(28, y + 1, 62, 21, Kind::Label, 0, freq);
                add(slider_x, y, slider_width, 23, Kind::Slider, BAND_FIRST + band as i32, String::new());
                add(value_x, y + 1, 48, 21, Kind::Value, DB_FIRST + band as i32, trf("{gain} dB", &[("gain", &format!("{:+}", gains[band]))]));
            }
            let actions = [(READ_HW, tr("Read from headset")), (IMPORT, tr("Import .eq")), (EXPORT, tr("Export .eq")), (RESET, tr("Reset"))];
            let minimums = actions.each_ref().map(|(_, label)| (measure.longest_word(label, Text::Strong) + 18).max(86));
            let per_row = if minimums.iter().sum::<i32>() + 24 <= body - 32 { 4 } else { 2 };
            let mut y = 379 + shift;
            for (labels, minimums) in actions.chunks(per_row).zip(minimums.chunks(per_row)) {
                let available = body - 32 - 8 * (labels.len() as i32 - 1);
                let extra_width = (available - minimums.iter().sum::<i32>()) / labels.len() as i32;
                let widths: Vec<_> = minimums.iter().map(|&minimum| minimum + extra_width).collect();
                let height =
                    labels.iter().zip(&widths).map(|((_, label), &width)| measure.height(label, Text::Strong, width - 16) + 10).max().unwrap_or(0).max(38);
                let mut x = 16;
                for ((id, label), width) in labels.iter().zip(widths) {
                    add(x, y, width, height, Kind::Button(false), *id, label.clone());
                    x += width + 8;
                }
                y += height + 8;
            }
        }
        Page::Games => {
            let switch = tr("Switch automatically when games start and exit");
            let pause = tr("Pause automation");
            let half = (body - 64) / 2;
            let switch_height =
                [switch.as_str(), pause.as_str()].into_iter().map(|label| measure.height(label, Text::Body, half - 59) + 10).max().unwrap_or(0).max(36);
            let mut y = 12 + switch_height + 5;
            let roles = [(FPS_CHOICE, tr("FPS Games role (hotkey)")), (MAIN_CHOICE, tr("Main role (no games)"))];
            let role_width = roles.iter().map(|(_, label)| measure.width(label, Text::Body)).max().unwrap_or(0).clamp(120, 173);
            let role_rows = roles.map(|(id, label)| {
                let height = (measure.height(&label, Text::Body, role_width) + 8).max(32);
                let top = y;
                y += height + 4;
                (top, height, id, label)
            });
            add(16, 6, body - 32, y, Kind::Card, 0, String::new());
            add(27, 12, half, switch_height, Kind::Toggle, AUTO, switch);
            add(39 + half, 12, half, switch_height, Kind::Toggle, RULE_PAUSE, pause);
            for (top, height, id, label) in role_rows {
                add(28, top, role_width, height, Kind::Label, 0, label);
                add(38 + role_width, top, (body - 66 - role_width).min(280), height, Kind::Selector, id, text(id));
            }

            let area_top = y + 16;
            let side = (body * 30 / 100).clamp(144, 182);
            let list_height = RULE_LIST_INSET * 2 + RULE_ROW_HEIGHT * rule_count.clamp(3, 5) as i32;
            let list_actions = area_top + list_height + 7;
            let add_rule = tr("Add rule");
            let remove_rule = tr("Delete");
            let add_min = measure.longest_word(&add_rule, Text::Strong) + 18;
            let remove_min = measure.longest_word(&remove_rule, Text::Strong) + 18;
            let stacked = add_min + remove_min + 8 > side;
            let add_width = if stacked { side } else { (side - 8 - remove_min).min((side - 8).max(0) / 2).max(add_min) };
            let remove_width = if stacked { side } else { side - add_width - 8 };
            let add_height = (measure.height(&add_rule, Text::Strong, add_width - 16) + 8).max(36);
            let remove_height = (measure.height(&remove_rule, Text::Strong, remove_width - 16) + 8).max(36);
            let shared_height = add_height.max(remove_height);
            let list_status = list_actions + if stacked { add_height + 7 + remove_height } else { shared_height } + 7;
            add(16, area_top, side, list_height, Kind::ListCard, RULE_LIST, String::new());
            add(16, list_actions, add_width, if stacked { add_height } else { shared_height }, Kind::Button(false), RULE_ADD, add_rule);
            add(
                if stacked { 16 } else { 24 + add_width },
                if stacked { list_actions + add_height + 7 } else { list_actions },
                remove_width,
                if stacked { remove_height } else { shared_height },
                Kind::Button(false),
                RULE_REMOVE,
                remove_rule,
            );
            let active_height = measure.height(&rule_active, Text::Small, side);
            add(16, list_status, side, active_height, Kind::Note, RULE_ACTIVE, rule_active);
            let fields_x = 28 + side;
            let editor_width = body - fields_x - 16;
            if rule_count == 0 {
                let label = tr("Add a rule to assign a headset preset to an app.");
                let height = measure.height(&label, Text::Small, editor_width - 24);
                add(fields_x + 12, area_top + 12, editor_width - 24, height, Kind::Note, 0, label);
            } else {
                let basic = [
                    (RULE_NAME, tr("Name"), Kind::EditCard),
                    (RULE_EXES, tr("Apps (.exe)"), Kind::EditCard),
                    (RULE_TRIGGER, tr("When"), Kind::Selector),
                    (RULE_HEADSET, tr("Headset"), Kind::Selector),
                ];
                let advanced = if rule_more {
                    vec![
                        (RULE_OUTPUT, tr("Audio output"), Kind::Selector),
                        (RULE_PRIORITY, tr("Priority"), Kind::EditCard),
                        (RULE_RESTORE, tr("On exit"), Kind::Selector),
                        (RULE_MOUSE, tr("Mouse"), Kind::EditCard),
                    ]
                } else {
                    Vec::new()
                };
                let label_width = basic.iter().chain(&advanced).map(|(_, label, _)| measure.width(label, Text::Body)).max().unwrap_or(0).clamp(76, 110);
                let mut top = area_top + 35;
                let place_fields = |fields: Vec<(i32, String, Kind)>, top: &mut i32| {
                    fields
                        .into_iter()
                        .map(|(id, label, kind)| {
                            let height = (measure.height(&label, Text::Body, label_width) + 6).max(31);
                            let y = *top;
                            *top += height + 4;
                            (y, height, id, label, kind)
                        })
                        .collect::<Vec<_>>()
                };
                let basic_fields = place_fields(Vec::from(basic), &mut top);
                let more_top = top + 2;
                top = more_top + 39;
                let advanced_fields = place_fields(advanced, &mut top);
                let warning_top = top;
                let warning = tr("Warn about low battery");
                let warning_height = (measure.height(&warning, Text::Body, editor_width - 83) + 8).max(34);
                let notice = tr(
                    "The mouse profile is stored with the rule. Writing it to the Rapoo VT3 Max Gen2 is not confirmed, so the program does not apply it to the mouse.",
                );
                let note_height = measure.height(&notice, Text::Small, editor_width - 24);
                let editor_bottom = if rule_more { warning_top + warning_height + 4 + note_height + 10 } else { top + 5 };
                add(fields_x, area_top, editor_width, editor_bottom - area_top, Kind::Card, 0, String::new());
                add(fields_x + 12, area_top + 6, editor_width - 24, 24, Kind::Value, 0, tr("Rule details"));
                for (y, height, id, label, kind) in basic_fields.into_iter().chain(advanced_fields) {
                    add(fields_x + 12, y, label_width, height, Kind::Label, 0, label);
                    add(fields_x + 20 + label_width, y, (editor_width - label_width - 32).min(280), height, kind, id, text(id));
                }
                let more_title = format!("{}  {}", tr("Advanced"), if rule_more { "▾" } else { "›" });
                let width = (measure.width(&more_title, Text::Strong) + 32).min(editor_width - 24);
                add(fields_x + 12, more_top, width, 34, Kind::Button(false), RULE_MORE, more_title);
                if rule_more {
                    add(fields_x + 12, warning_top, editor_width - 24, warning_height, Kind::Toggle, RULE_WARN, warning);
                    add(fields_x + 12, warning_top + warning_height + 4, editor_width - 24, note_height, Kind::Note, RULE_MOUSE_NOTE, notice);
                }
            }
        }
        Page::Headset => {
            add(16, 54, body - 32, 269, Kind::Card, 0, String::new());
            let read = tr("Read from headset");
            let read_width = (measure.width(&read, Text::Strong) + 24).clamp(200, body - 56);
            add(28, 66, read_width, 42, Kind::Button(false), HS_READ, read);
            add(28, 118, body - 56, 38, Kind::Toggle, HS_SURROUND, tr("7.1 surround (unchecked means stereo)"));
            add(28, 162, body - 56, 38, Kind::Toggle, HS_MIC_ON, tr("Microphone on"));
            add(28, 201, 140, 32, Kind::Label, 0, tr("Microphone level"));
            add(175, 201, body - 246, 32, Kind::Slider, HS_MIC_VOL, String::new());
            add(body - 60, 201, 32, 32, Kind::Value, HS_MIC_VAL, format!("{mic_vol}"));
            add(28, 238, body - 56, 38, Kind::Toggle, HS_MON_ON, tr("Own-voice monitoring"));
            add(28, 277, 140, 32, Kind::Label, 0, tr("Monitoring level"));
            add(175, 277, body - 246, 32, Kind::Slider, HS_MON_VOL, String::new());
            add(body - 60, 277, 32, 32, Kind::Value, HS_MON_VAL, format!("{mon_vol}"));
            let n = tr("The microphone level here is the N9 Ultra hardware level; Windows input volume is not changed.");
            let w = body - 32;
            let h = measure.height(&n, Text::Small, w);
            add(16, 335, w, h, Kind::Note, 0, n);
        }
    }
    out
}

fn toggle_on(id: i32) -> bool {
    UI.with(|u| {
        let u = u.borrow();
        match id {
            AUTO => u.auto,
            RULE_PAUSE => u.pause,
            RULE_WARN => u.warn,
            HS_SURROUND => u.surround,
            HS_MIC_ON => u.mic_on,
            _ => u.mon_on,
        }
    })
}

thread_local! {
    static CANVAS: RefCell<Option<Buffer>> = const { RefCell::new(None) };
    static FONTS: RefCell<Fonts> = RefCell::new(Fonts::default());
}

pub(super) fn clear_resources() {
    CANVAS.with(|canvas| canvas.borrow_mut().take());
    FONTS.with(|fonts| fonts.borrow_mut().clear());
}

pub(super) fn paint(h: HWND, dc: HDC) {
    let dpi = unsafe { GetDpiForWindow(h) }.max(96);
    let mut rc = RECT::default();
    let _ = unsafe { GetClientRect(h, &mut rc) };
    let (width, height) = ((rc.right * 96 + dpi as i32 - 1) / dpi as i32, (rc.bottom * 96 + dpi as i32 - 1) / dpi as i32);
    if width <= 0 || height <= 0 {
        return;
    }
    let dark = COLORS.with(|c| c.borrow().as_ref().map(|c| c.theme.dark).unwrap_or(true));
    let (hover, focus, pressed, disabled, rule_sel, rule_scroll, rule_labels) = UI.with(|u| {
        let u = u.borrow();
        (u.hover, u.focus, u.pressed, u.disabled.clone(), RULE_SEL.get(), u.rule_scroll, u.rule_labels.clone())
    });
    CANVAS.with(|canvas| {
        FONTS.with(|fonts| {
            let mut canvas = canvas.borrow_mut();
            let mut fonts = fonts.borrow_mut();
            let size = (scale(width + 1, dpi), scale(height + 1, dpi));
            if !canvas.as_ref().is_some_and(|buf| (buf.w, buf.h) == size) {
                *canvas = Buffer::new(size.0, size.1);
            }
            let Some(buf) = canvas.as_mut() else { return };
            let mut p = Painter::new(buf, &mut fonts, dpi, dark);
            let c = p.color;
            p.fill(BoxRect::new(0, 0, width, height), c.bg);
            let focused_wnd = unsafe { GetFocus() } == h;
            let focus_hwnd = unsafe { GetFocus() };
            let mut list_buf: Option<(Buffer, BoxRect)> = None;
            for row in rows() {
                let r = row.bounds;
                let en = !disabled.contains(&row.id);
                let hov = row.id != 0 && hover == Some(row.id) && en;
                let prs = hov && pressed == Some(row.id);
                let foc = row.id != 0 && focus == Some(row.id) && focused_wnd;
                match row.kind {
                    Kind::Card => p.pill(r, 10, c.card, c.stroke),
                    Kind::Tab(active) => p.tab(r, &row.text, active, hov, foc),
                    Kind::Note => p.text(r, &row.text, Text::Small, c.dim, DT_LEFT | DT_WORDBREAK | DT_TOP),
                    Kind::Label => p.text(r, &row.text, Text::Body, c.text, DT_WORDBREAK | windows::Win32::Graphics::Gdi::DT_VCENTER),
                    Kind::ScaleMark => p.text(
                        r,
                        &row.text,
                        Text::Small,
                        c.dim,
                        windows::Win32::Graphics::Gdi::DT_CENTER | windows::Win32::Graphics::Gdi::DT_VCENTER | windows::Win32::Graphics::Gdi::DT_SINGLELINE,
                    ),
                    Kind::Value => p.one_line(r, &row.text, Text::Strong, c.accent),
                    Kind::Selector => p.field(r, &row.text, hov, foc, en),
                    Kind::Button(primary) => p.button(r, &row.text, primary, hov, prs, foc, en),
                    Kind::Toggle => p.toggle(r, &row.text, toggle_on(row.id), hov, foc, en),
                    Kind::Slider => p.slider(r, slider_value(row.id).0, hov, foc),
                    Kind::EditCard => {
                        let edit_focused = EDITS.with(|e| e.borrow().iter().any(|(i, eh, _)| *i == row.id && *eh == focus_hwnd));
                        p.pill(r, 4, c.card, if edit_focused { c.accent } else { c.stroke });
                    }
                    Kind::ListCard => {
                        p.pill(r, 8, c.card, c.stroke);
                        let inner = r.inset(RULE_LIST_INSET, RULE_LIST_INSET);
                        if let Some(mut list) = Buffer::new(scale(inner.w, dpi), scale(inner.h, dpi)) {
                            list.clear(c.card);
                            let mut list_fonts = Fonts::default();
                            let mut lp = Painter::new(&mut list, &mut list_fonts, dpi, dark);
                            for (i, label) in rule_labels.iter().enumerate() {
                                let y = i as i32 * RULE_ROW_HEIGHT - rule_scroll;
                                if y + RULE_ROW_HEIGHT <= 0 || y >= inner.h {
                                    continue;
                                }
                                let rr = BoxRect::new(0, y, inner.w, RULE_ROW_HEIGHT);
                                lp.list_row(rr, label, i == rule_sel, false);
                            }
                            drop(lp);
                            list_buf = Some((list, inner));
                        }
                    }
                }
            }
            drop(p);
            if let Some((list, inner)) = list_buf {
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::BitBlt(
                        buf.dc,
                        scale(inner.x, dpi),
                        scale(inner.y, dpi),
                        list.w,
                        list.h,
                        Some(list.dc),
                        0,
                        0,
                        windows::Win32::Graphics::Gdi::SRCCOPY,
                    );
                }
            }
            buf.blit(dc);
        })
    });
}

fn position(lp: LPARAM, dpi: u32) -> POINT {
    let convert = |n: i16| i32::from(n) * 96 / dpi.max(1) as i32;
    POINT { x: convert(lp.0 as i16), y: convert((lp.0 >> 16) as i16) }
}

fn list_row_at(point: POINT) -> Option<usize> {
    let card = rows().into_iter().find(|r| r.id == RULE_LIST)?;
    let inner = card.bounds.inset(RULE_LIST_INSET, RULE_LIST_INSET);
    if !inner.contains(point) {
        return None;
    }
    let scroll = UI.with(|u| u.borrow().rule_scroll);
    let i = (point.y - inner.y + scroll) / RULE_ROW_HEIGHT;
    let n = UI.with(|u| u.borrow().rule_labels.len());
    (i >= 0 && (i as usize) < n).then_some(i as usize)
}

fn rule_scroll_limit(list: BoxRect, count: usize) -> i32 {
    (count as i32 * RULE_ROW_HEIGHT - (list.h - RULE_LIST_INSET * 2)).max(0)
}

pub(super) fn reveal_selected_rule() {
    let Some(list) = rows().into_iter().find(|row| row.id == RULE_LIST).map(|row| row.bounds) else { return };
    let top = RULE_SEL.get() as i32 * RULE_ROW_HEIGHT;
    let visible_height = list.h - RULE_LIST_INSET * 2;
    UI.with(|slot| {
        let mut u = slot.borrow_mut();
        let scroll = u.rule_scroll.max(top + RULE_ROW_HEIGHT - visible_height).min(top);
        u.rule_scroll = scroll.clamp(0, rule_scroll_limit(list, u.rule_labels.len()));
    });
}

fn hit(point: POINT) -> Option<i32> {
    if let Some(i) = list_row_at(point) {
        let _ = i;
        return Some(RULE_LIST);
    }
    rows()
        .into_iter()
        .rev()
        .find(|r| {
            r.id != 0
                && !UI.with(|u| u.borrow().disabled.contains(&r.id))
                && !matches!(r.kind, Kind::EditCard | Kind::Note | Kind::ListCard | Kind::Value)
                && r.bounds.contains(point)
        })
        .map(|r| r.id)
}

fn controls() -> Vec<(i32, BoxRect)> {
    rows()
        .into_iter()
        .filter(|r| r.id != 0 && !UI.with(|u| u.borrow().disabled.contains(&r.id)) && !matches!(r.kind, Kind::Note | Kind::Value))
        .map(|r| (r.id, r.bounds))
        .collect()
}

fn set_slider_from(id: i32, r: BoxRect, point: POINT) {
    let frac = ((point.x - r.x - 7) as f32 / (r.w - 14) as f32).clamp(0.0, 1.0);
    let (_, min, max) = slider_value(id);
    let value = (min + frac * (max - min)).round() as i32;
    if (BAND_FIRST..BAND_FIRST + 10).contains(&id) {
        set_gain((id - BAND_FIRST) as usize, value as i8);
    } else {
        set_slider(id, value);
    }
}

pub(super) fn move_focus_pub(backward: bool) {
    move_focus(backward);
}

fn move_focus(backward: bool) {
    let mut list: Vec<_> = controls().into_iter().map(|(id, rect)| (id, Some(rect))).collect();
    list.extend(
        footer::commands()
            .iter()
            .copied()
            .filter(|&id| {
                let button = footer::button(id);
                !button.is_invalid() && unsafe { IsWindowEnabled(button).as_bool() }
            })
            .map(|id| (id, None)),
    );
    if list.is_empty() {
        return;
    }
    let focused = unsafe { GetFocus() };
    let current = list
        .iter()
        .find(|(id, rect)| rect.is_none() && focused == footer::button(*id))
        .map(|(id, _)| *id)
        .or_else(|| EDITS.with(|edits| edits.borrow().iter().find(|(_, edit, _)| *edit == focused).map(|(id, _, _)| *id)))
        .or_else(|| UI.with(|u| u.borrow().focus));
    let idx = match (list.iter().position(|(id, _)| Some(*id) == current), backward) {
        (Some(i), false) => (i + 1) % list.len(),
        (Some(i), true) => (i + list.len() - 1) % list.len(),
        (None, false) => 0,
        (None, true) => list.len() - 1,
    };
    let (id, rect) = list[idx];
    UI.with(|u| u.borrow_mut().focus = Some(id));
    if let Some(rect) = rect {
        batteryhub::main_window::reveal_pane_rect(rect);
    }
    let edit = if rect.is_none() { footer::button(id) } else { item(id) };
    unsafe {
        let _ = SetFocus(Some(if edit.is_invalid() { WINDOW.get() } else { edit }));
    }
    repaint();
}

fn nudge_slider(id: i32, delta: i32) {
    if (BAND_FIRST..BAND_FIRST + 10).contains(&id) {
        let band = (id - BAND_FIRST) as usize;
        set_gain(band, (gain(band) as i32 + delta).clamp(-12, 12) as i8);
    } else {
        let v = UI.with(|u| if id == HS_MIC_VOL { u.borrow().mic_vol as i32 } else { u.borrow().mon_vol as i32 });
        set_slider(id, (v + delta).clamp(0, 100));
    }
}

fn dispatch(h: HWND, id: i32) {
    let event = match id {
        SELECT | FPS_CHOICE | MAIN_CHOICE | RULE_TRIGGER | RULE_OUTPUT | RULE_HEADSET | RULE_RESTORE => {
            let (labels, sel, rect) = UI.with(|u| {
                let u = u.borrow();
                let (labels, sel) = u.choices.get(&id).cloned().unwrap_or_default();
                let rect = rows().into_iter().find(|r| r.id == id).map(|r| r.bounds);
                (labels, sel, rect)
            });
            let Some(rect) = rect else { return };
            let dpi = unsafe { GetDpiForWindow(h) }.max(96);
            let mut at = POINT { x: scale(rect.x, dpi), y: scale(rect.bottom(), dpi) };
            let _ = unsafe { ClientToScreen(h, &mut at) };
            let dark = COLORS.with(|c| c.borrow().as_ref().map(|c| c.theme.dark).unwrap_or(true));
            let Some(next) = batteryhub::ui::popup_choice(h, &labels, sel, at, dark) else { return };
            set_choice(id, next);
            CBN_SELCHANGE
        }
        AUTO | RULE_PAUSE | RULE_WARN | HS_SURROUND | HS_MIC_ON | HS_MON_ON => {
            UI.with(|u| {
                let mut u = u.borrow_mut();
                let slot = match id {
                    AUTO => &mut u.auto,
                    RULE_PAUSE => &mut u.pause,
                    RULE_WARN => &mut u.warn,
                    HS_SURROUND => &mut u.surround,
                    HS_MIC_ON => &mut u.mic_on,
                    _ => &mut u.mon_on,
                };
                *slot = !*slot;
            });
            0
        }
        _ => 0,
    };
    send(h, WM_COMMAND, id as usize | (event << 16));
}

pub(super) fn layout_edits() {
    let h = WINDOW.get();
    if h.is_invalid() {
        return;
    }
    let dpi = unsafe { GetDpiForWindow(h) }.max(96);
    let edits = EDITS.with(|e| e.borrow().clone());
    let rows = rows();
    for (id, hwnd, _) in edits {
        let Some(row) = rows.iter().find(|r| r.id == id) else {
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            continue;
        };
        let r = row.bounds.inset(8, 4);
        let y = r.y + (r.h - 20).max(0) / 2;
        let _ = unsafe { MoveWindow(hwnd, scale(r.x, dpi), scale(y, dpi), scale(r.w, dpi), scale(20, dpi), true) };
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNA) };
    }
}

pub(super) fn handle(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let dpi = unsafe { GetDpiForWindow(h) }.max(96);
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                paint(h, dc);
                let _ = EndPaint(h, &ps);
            }
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_MOUSEMOVE => {
                let point = position(lp, dpi);
                let dragging = UI.with(|u| u.borrow().drag);
                if let Some((id, bounds)) = dragging {
                    set_slider_from(id, bounds, point);
                    return Some(LRESULT(0));
                }
                let next = hit(point);
                let changed = UI.with(|u| {
                    let mut u = u.borrow_mut();
                    if !u.tracking {
                        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                        u.tracking = TrackMouseEvent(&mut t).is_ok();
                    }
                    let old = std::mem::replace(&mut u.hover, next);
                    old != next
                });
                if changed {
                    repaint();
                }
            }
            0x02A3 => {
                UI.with(|u| {
                    let mut u = u.borrow_mut();
                    u.tracking = false;
                    u.hover = None;
                });
                repaint();
            }
            WM_LBUTTONDOWN => {
                let point = position(lp, dpi);
                let hit = hit(point);
                let drag = hit.and_then(|id| rows().into_iter().find(|r| r.id == id && matches!(r.kind, Kind::Slider)).map(|r| (id, r.bounds)));
                UI.with(|u| {
                    let mut u = u.borrow_mut();
                    u.focus = hit;
                    u.pressed = hit;
                    u.drag = drag;
                });
                if let Some((id, bounds)) = drag {
                    set_slider_from(id, bounds, point);
                }
                let _ = SetFocus(Some(h));
                if hit.is_some() {
                    SetCapture(h);
                }
                repaint();
            }
            WM_LBUTTONUP => {
                let point = position(lp, dpi);
                let hit = hit(point);
                let action = UI.with(|u| {
                    let mut u = u.borrow_mut();
                    let drag = u.drag.take();
                    u.pressed.take().filter(|a| Some(*a) == hit && drag.is_none())
                });
                let _ = ReleaseCapture();
                repaint();
                if let Some(id) = action {
                    if id == RULE_LIST {
                        if let Some(i) = list_row_at(point) {
                            switch_rule(i);
                        }
                    } else {
                        dispatch(h, id);
                    }
                }
            }
            WM_CAPTURECHANGED => {
                UI.with(|u| {
                    let mut u = u.borrow_mut();
                    u.pressed = None;
                    u.drag = None;
                });
                repaint();
            }
            WM_MOUSEWHEEL => {
                let mut cursor = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
                let _ = ScreenToClient(h, &mut cursor);
                let point = POINT { x: cursor.x * 96 / dpi as i32, y: cursor.y * 96 / dpi as i32 };
                let Some(list) = rows().into_iter().find(|r| r.id == RULE_LIST && r.bounds.contains(point)) else {
                    return None; // DefWindowProc forwards the wheel to the pane viewport.
                };
                let delta = -(wp.0 as i32 >> 16) * RULE_ROW_HEIGHT / 120;
                let changed = UI.with(|slot| {
                    let mut u = slot.borrow_mut();
                    let next = (u.rule_scroll + delta).clamp(0, rule_scroll_limit(list.bounds, u.rule_labels.len()));
                    std::mem::replace(&mut u.rule_scroll, next) != next
                });
                if !changed {
                    return None;
                }
                repaint();
            }
            WM_KEYDOWN => match wp.0 as u16 {
                key if key == VK_TAB.0 => move_focus(GetKeyState(VK_SHIFT.0.into()) < 0),
                key if key == VK_LEFT.0 || key == VK_RIGHT.0 => {
                    let id = UI.with(|u| u.borrow().focus);
                    if let Some(id) = id.filter(|id| matches!(rows().into_iter().find(|r| r.id == *id).map(|r| r.kind), Some(Kind::Slider))) {
                        nudge_slider(id, if key == VK_LEFT.0 { -1 } else { 1 });
                    }
                }
                key if key == VK_DOWN.0 || key == VK_UP.0 => {
                    let id = UI.with(|u| u.borrow().focus);
                    let down = key == VK_DOWN.0;
                    match id {
                        Some(RULE_LIST) => {
                            let n = UI.with(|u| u.borrow().rule_labels.len());
                            if n > 0 {
                                let next = (RULE_SEL.get() as i32 + if down { 1 } else { -1 }).clamp(0, n as i32 - 1) as usize;
                                switch_rule(next);
                            }
                        }
                        Some(id) if matches!(rows().into_iter().find(|r| r.id == id).map(|r| r.kind), Some(Kind::Slider)) => {
                            nudge_slider(id, if down { -1 } else { 1 });
                        }
                        _ => move_focus(!down),
                    }
                }
                key if key == VK_RETURN.0 || key == VK_SPACE.0 => {
                    let id = UI.with(|u| u.borrow().focus);
                    if let Some(id) = id {
                        if id == RULE_LIST {
                            // Enter on the list keeps the selection; nothing to activate.
                        } else {
                            dispatch(h, id);
                        }
                    } else {
                        move_focus(false);
                    }
                }
                _ => return None,
            },
            WM_CHAR if matches!(wp.0, 9 | 13 | 32) => {}
            WM_DPICHANGED => {
                let rect = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(h, None, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOZORDER | SWP_NOACTIVATE);
                layout_edits();
                repaint();
            }
            WM_DPICHANGED_AFTERPARENT => {
                EDITS.with(|edits| {
                    for &(_, edit, _) in edits.borrow().iter() {
                        set_edit_font(edit, dpi);
                    }
                });
                layout_edits();
                repaint();
            }
            WM_SIZE => {
                layout_edits();
                repaint();
            }
            WM_SETFOCUS | WM_KILLFOCUS => repaint(),
            _ => return None,
        }
    }
    Some(LRESULT(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HGDIOBJ,
        SelectObject, SetViewportOrgEx,
    };

    unsafe extern "system" fn default_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(h, m, w, l) }
    }

    fn window_rect(hwnd: HWND) -> RECT {
        let mut r = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut r).unwrap() };
        r
    }

    fn add_rule_fixture() {
        let rule = DRAFT.with(|slot| {
            let mut draft = slot.borrow_mut();
            assert!(draft.preferences.rules.is_empty());
            let rule = GameRule::new("EditorTest.exe", draft.preferences.fps);
            draft.preferences.rules.push(rule.clone());
            rule
        });
        STATE.with(|slot| slot.borrow_mut().preferences.rules.push(rule));
        fill_rule_list();
        load_rule_fields();
        layout_rule_editor();
    }

    fn viewport_shows(h: HWND, id: i32) -> bool {
        let bounds = rows().into_iter().find(|row| row.id == id).unwrap().bounds;
        let dpi = unsafe { GetDpiForWindow(h) }.max(96);
        let mut origin = POINT::default();
        let mut viewport_origin = POINT::default();
        let mut view = RECT::default();
        unsafe {
            let viewport = GetParent(h).unwrap();
            let _ = ClientToScreen(h, &mut origin);
            let _ = ClientToScreen(viewport, &mut viewport_origin);
            GetClientRect(viewport, &mut view).unwrap();
        }
        origin.x + scale(bounds.x, dpi) >= viewport_origin.x
            && origin.x + scale(bounds.right(), dpi) <= viewport_origin.x + view.right
            && origin.y + scale(bounds.y, dpi) >= viewport_origin.y
            && origin.y + scale(bounds.bottom(), dpi) <= viewport_origin.y + view.bottom
    }

    #[test]
    #[ignore = "changes the current UI language; run alone"]
    fn editor_button_labels_fit_every_bundled_language() {
        let saved = batteryhub::i18n::current();
        let languages = ["en", "cs", "de", "es", "fr", "id", "it", "ja", "ko", "nl", "pl", "ro", "ru", "sv", "tr", "zh-CN", "zh-TW"];
        let mut failures = Vec::new();
        for locale in languages {
            batteryhub::i18n::set_language(locale);
            for dpi in [96, 144, 192] {
                let measure = TextMeasure::new(dpi);
                for width in [440, 497, 596, 720] {
                    let mut check = |label: &str, r: BoxRect, role: Text| {
                        let text = r.inset(8, 3);
                        if r.x < 0
                            || r.right() > width
                            || text.w < measure.longest_word(label, role)
                            || text.h < measure.height(label, role, text.w)
                        {
                            failures.push(format!("{locale}/{dpi}/{width}: {label:?} in {} × {}", r.w, r.h));
                        }
                    };
                    for (page, expanded) in [(Page::Presets, false), (Page::Headset, false), (Page::Games, false), (Page::Games, true)] {
                        UI.with(|ui| {
                            let mut ui = ui.borrow_mut();
                            ui.page = page;
                            ui.rule_more = expanded;
                            ui.rule_labels = vec!["Game".into()];
                        });
                        for row in build_rows(width, dpi) {
                            match row.kind {
                                Kind::Button(_) | Kind::Tab(true) => check(&row.text, row.bounds, Text::Strong),
                                Kind::Tab(false) => check(&row.text, row.bounds, Text::Body),
                                _ => {}
                            }
                        }
                        for (id, rect) in footer::button_rects(width, footer::HEIGHT, dpi) {
                            check(&footer::label(id), rect, Text::Strong);
                        }
                    }
                }
            }
        }
        batteryhub::i18n::set_language(&saved);
        assert!(failures.is_empty(), "Clipped button captions:\n{}", failures.join("\n"));
    }

    #[test]
    #[ignore = "manual timing on Windows; run with --release and --nocapture"]
    fn measure_editor_layouts() {
        use std::{hint::black_box, time::Instant};

        for (page, expanded, name) in [(Page::Presets, false, "equalizer"), (Page::Headset, false, "headset"), (Page::Games, true, "automation-expanded")] {
            UI.with(|ui| {
                let mut ui = ui.borrow_mut();
                ui.page = page;
                ui.rule_more = expanded;
                ui.rule_labels = vec!["Game".into()];
            });
            for _ in 0..50 {
                black_box(build_rows(580, 144));
                black_box(footer::button_rects(580, footer::HEIGHT, 144));
            }
            let mut us = Vec::with_capacity(400);
            for _ in 0..400 {
                let start = Instant::now();
                black_box(build_rows(580, 144));
                black_box(footer::button_rects(580, footer::HEIGHT, 144));
                us.push(start.elapsed().as_nanos() / 1000);
            }
            us.sort_unstable();
            eprintln!("{name}: n={} p50={} us p95={} us", us.len(), us[us.len() / 2], us[us.len() * 95 / 100]);
        }
    }

    #[test]
    fn editor_controls_stay_within_the_narrow_viewport_at_both_scales() {
        for dpi in [96, 144] {
            for width in [497, 540, 596] {
                for (page, advanced, required) in [
                    (Page::Presets, false, &[RESET, BAND_FIRST + 9][..]),
                    (Page::Games, false, &[RULE_LIST, RULE_MORE][..]),
                    (Page::Games, true, &[RULE_OUTPUT, RULE_MOUSE][..]),
                    (Page::Headset, false, &[HS_READ, HS_MON_VOL][..]),
                ] {
                    UI.with(|slot| {
                        let mut u = slot.borrow_mut();
                        u.page = page;
                        u.rule_more = advanced;
                        u.status = trf("Active rule: {name}", &[("name", "Rainbow Six Siege")]);
                        u.rule_labels = (1..=12).map(|n| format!("Rule {n}")).collect();
                    });
                    let rows = build_rows(width, dpi);
                    assert!(rows.iter().all(|row| row.bounds.x >= 0 && row.bounds.right() <= width));
                    for id in required {
                        assert!(rows.iter().any(|row| row.id == *id && row.bounds.w > 0));
                    }
                    assert!(!rows.iter().any(|row| matches!(row.id, SAVE | APPLY | HS_APPLY | CANCEL)));
                    if page == Page::Games {
                        let list = rows.iter().find(|row| row.id == RULE_LIST).unwrap().bounds;
                        assert_eq!(rule_scroll_limit(list, 12), 7 * RULE_ROW_HEIGHT);
                    }
                }
            }
        }
    }

    #[test]
    fn automation_save_stays_fixed_and_uses_the_editors_save_command() {
        use windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
        use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};

        thread_local! { static SAVE_COMMANDS: Cell<u32> = const { Cell::new(0) }; }
        unsafe extern "system" fn observe_save(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
            if msg == WM_COMMAND && wp.0 == SAVE as usize {
                SAVE_COMMANDS.with(|count| count.set(count.get() + 1));
                return LRESULT(0);
            }
            unsafe { DefSubclassProc(h, msg, wp, lp) }
        }
        batteryhub::main_window::set_editor_hook(|| super::super::show(HWND::default(), true));
        batteryhub::main_window::show(2);
        let automation = WINDOW.get();
        let owner = unsafe { GetAncestor(automation, GA_ROOT) };
        let viewport = unsafe { GetParent(automation).unwrap() };
        let save = footer::button(SAVE);
        let fixed_footer = unsafe { GetParent(save).unwrap() };
        assert_eq!(unsafe { GetParent(fixed_footer).unwrap() }, owner);
        assert!(unsafe { IsWindowVisible(save).as_bool() });
        let initial_save = window_rect(save);
        assert!(initial_save.bottom <= window_rect(owner).bottom);
        assert!(window_rect(viewport).bottom <= window_rect(fixed_footer).top);

        add_rule_fixture();
        send(automation, WM_COMMAND, RULE_MORE as usize);
        assert!(rows().iter().any(|r| r.id == RULE_MOUSE));
        let initial_content = window_rect(automation);
        send(viewport, WM_VSCROLL, SB_BOTTOM.0 as usize);
        assert!(window_rect(automation).top < initial_content.top);
        assert_eq!(window_rect(save), initial_save);
        assert!(viewport_shows(automation, RULE_MORE) || viewport_shows(automation, RULE_MOUSE));
        send(viewport, WM_VSCROLL, SB_TOP.0 as usize);
        assert_eq!(window_rect(save), initial_save);

        unsafe {
            assert!(SetWindowSubclass(automation, Some(observe_save), 1, 0).as_bool());
            let _ = SetFocus(Some(save));
        }
        let key = MSG { hwnd: save, message: WM_KEYDOWN, wParam: WPARAM(VK_RETURN.0 as usize), ..Default::default() };
        assert!(pre_translate(&key));
        assert_eq!(SAVE_COMMANDS.with(Cell::get), 1);
        move_focus(false);
        assert_ne!(unsafe { GetFocus() }, save);
        move_focus(true);
        assert_eq!(unsafe { GetFocus() }, save);
        unsafe {
            let _ = RemoveWindowSubclass(automation, Some(observe_save), 1);
        }
        assert!(batteryhub::main_window::close_pane());
        assert!(footer::button(SAVE).is_invalid());
        unsafe { DestroyWindow(owner).unwrap() };
    }

    #[test]
    fn embedded_equalizer_handles_a_mouse_drag_and_has_separate_automation() {
        let headset = batteryhub::device::DeviceStatus {
            key: "test-headset".into(),
            name: "ATK N9 Ultra".into(),
            connected: true,
            hw: Some(batteryhub::drivers::atk_serial::N9_ULTRA_RECEIVER),
            ..Default::default()
        };
        batteryhub::main_window::set_devices(vec![headset.clone()]);
        batteryhub::main_window::ensure_open();
        assert!(batteryhub::main_window::show_device_sound(headset));
        super::super::show(HWND::default(), false);
        let editor = WINDOW.get();
        let owner = unsafe { GetAncestor(editor, GA_ROOT) };
        assert!(!editor.is_invalid() && owner != editor && !owner.is_invalid());
        assert!(unsafe { IsWindowVisible(footer::button(SAVE)).as_bool() });
        assert!(unsafe { IsWindowVisible(footer::button(APPLY)).as_bool() });
        let original = gain(0);
        let slider = rows().into_iter().find(|row| row.id == BAND_FIRST).unwrap().bounds;
        let dpi = unsafe { GetDpiForWindow(editor) }.max(96);
        let position = |x: i32| (scale(x, dpi) | (scale(slider.y + slider.h / 2, dpi) << 16)) as isize;
        unsafe {
            let _ = SendMessageW(editor, WM_MOUSEMOVE, None, Some(LPARAM(position(slider.x + 12))));
            assert_eq!(UI.with(|u| u.borrow().hover), Some(BAND_FIRST));
            let _ = SendMessageW(editor, WM_LBUTTONDOWN, None, Some(LPARAM(position(slider.x + 12))));
            let _ = SendMessageW(editor, WM_MOUSEMOVE, None, Some(LPARAM(position(slider.right() - 2))));
            let _ = SendMessageW(editor, WM_LBUTTONUP, None, Some(LPARAM(position(slider.right() - 2))));
        }
        assert_eq!(gain(0), 12);
        assert!(UI.with(|u| u.borrow().drag.is_none()));
        set_gain(0, original);
        batteryhub::main_window::set_editor_hook(|| super::super::show(HWND::default(), true));
        batteryhub::main_window::show(2);
        let automation = WINDOW.get();
        assert!(unsafe { IsChild(owner, automation).as_bool() });
        assert!(UI.with(|u| u.borrow().page == Page::Games));
        assert!(item(PROFILE_NAME).is_invalid());
        assert!(!item(RULE_NAME).is_invalid());
        assert!(!footer::button(SAVE).is_invalid());
        assert!(!rows().iter().any(|r| r.id == RULE_MOUSE));
        add_rule_fixture();
        send(automation, WM_COMMAND, RULE_MORE as usize);
        assert!(rows().iter().any(|r| r.id == RULE_MOUSE));
        let viewport = unsafe { GetParent(automation).unwrap() };
        send(viewport, WM_VSCROLL, SB_BOTTOM.0 as usize);
        assert!(!footer::button(SAVE).is_invalid());
        send(automation, WM_COMMAND, RULE_MORE as usize);
        assert!(!rows().iter().any(|r| r.id == RULE_MOUSE));
        assert!(batteryhub::main_window::close_pane());
        unsafe { DestroyWindow(owner).unwrap() };
        assert!(WINDOW.get().is_invalid());
    }

    #[test]
    fn equalizer_preset_actions_stay_visible_after_window_resize_and_scroll() {
        use windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
        use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};

        thread_local! { static ACTIONS: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) }; }
        unsafe extern "system" fn observe_actions(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
            if msg == WM_COMMAND && matches!(wp.0 as i32, SAVE | APPLY | HS_APPLY) {
                ACTIONS.with(|actions| actions.borrow_mut().push(wp.0 as i32));
                return LRESULT(0);
            }
            unsafe { DefSubclassProc(h, msg, wp, lp) }
        }

        let headset = batteryhub::device::DeviceStatus {
            key: "test-headset".into(),
            name: "ATK N9 Ultra".into(),
            connected: true,
            hw: Some(batteryhub::drivers::atk_serial::N9_ULTRA_RECEIVER),
            ..Default::default()
        };
        batteryhub::main_window::set_devices(vec![headset.clone()]);
        batteryhub::main_window::ensure_open();
        assert!(batteryhub::main_window::show_device_sound(headset));
        super::super::show(HWND::default(), false);

        let editor = WINDOW.get();
        let owner = unsafe { GetAncestor(editor, GA_ROOT) };
        let viewport = unsafe { GetParent(editor).unwrap() };
        let save = footer::button(SAVE);
        let apply = footer::button(APPLY);
        let fixed_footer = unsafe { GetParent(save).unwrap() };
        assert_eq!(unsafe { GetParent(apply).unwrap() }, fixed_footer);
        assert_eq!(unsafe { GetParent(fixed_footer).unwrap() }, owner);

        let whole = window_rect(owner);
        let mut client = RECT::default();
        let dpi = unsafe { GetDpiForWindow(owner) }.max(96);
        unsafe {
            GetClientRect(owner, &mut client).unwrap();
            SetWindowPos(
                owner,
                None,
                0,
                0,
                whole.right - whole.left - client.right + scale(704, dpi),
                whole.bottom - whole.top - client.bottom + scale(400, dpi),
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .unwrap();
        }
        let positions = [window_rect(save), window_rect(apply)];
        assert!(positions.iter().all(|rect| rect.top >= window_rect(viewport).bottom && rect.bottom <= window_rect(owner).bottom));
        assert!(positions[0].right < positions[1].left);
        assert!(unsafe { IsWindowVisible(save).as_bool() && IsWindowVisible(apply).as_bool() });
        let content_top = window_rect(editor).top;
        assert!(!viewport_shows(editor, BAND_FIRST + 9));
        send(viewport, WM_VSCROLL, SB_BOTTOM.0 as usize);
        assert!(window_rect(editor).top < content_top);
        assert!(viewport_shows(editor, RESET));
        assert_eq!([window_rect(save), window_rect(apply)], positions);

        unsafe {
            assert!(SetWindowSubclass(editor, Some(observe_actions), 1, 0).as_bool());
            let _ = SetFocus(Some(save));
        }
        assert!(pre_translate(&MSG { hwnd: save, message: WM_KEYDOWN, wParam: WPARAM(VK_RETURN.0 as usize), ..Default::default() }));
        move_focus(false);
        assert_eq!(unsafe { GetFocus() }, apply);
        assert!(pre_translate(&MSG { hwnd: apply, message: WM_KEYDOWN, wParam: WPARAM(VK_RETURN.0 as usize), ..Default::default() }));
        assert_eq!(ACTIONS.with(|actions| actions.borrow().clone()), [SAVE, APPLY]);

        send(editor, WM_COMMAND, TAB_HEADSET as usize);
        assert!(!unsafe { IsWindowVisible(save).as_bool() || IsWindowVisible(apply).as_bool() });
        let headset_apply = footer::button(HS_APPLY);
        assert!(unsafe { IsWindowVisible(headset_apply).as_bool() });
        let headset_position = window_rect(headset_apply);
        assert!(headset_position.top >= window_rect(viewport).bottom);
        let headset_top = window_rect(editor).top;
        send(viewport, WM_VSCROLL, SB_BOTTOM.0 as usize);
        assert!(window_rect(editor).top < headset_top);
        assert!(viewport_shows(editor, HS_MON_VOL));
        assert_eq!(window_rect(headset_apply), headset_position);

        enable_headset_buttons(false);
        assert!(!unsafe { IsWindowEnabled(headset_apply).as_bool() });
        send(headset_apply, BM_CLICK, 0);
        assert_eq!(ACTIONS.with(|actions| actions.borrow().clone()), [SAVE, APPLY]);
        enable_headset_buttons(true);
        assert!(unsafe { IsWindowEnabled(headset_apply).as_bool() });
        let _ = unsafe { SetFocus(Some(headset_apply)) };
        assert!(pre_translate(&MSG { hwnd: headset_apply, message: WM_KEYDOWN, wParam: WPARAM(VK_RETURN.0 as usize), ..Default::default() }));
        assert_eq!(ACTIONS.with(|actions| actions.borrow().clone()), [SAVE, APPLY, HS_APPLY]);
        unsafe {
            let _ = RemoveWindowSubclass(editor, Some(observe_actions), 1);
        }

        send(editor, WM_COMMAND, TAB_PRESETS as usize);
        assert!(unsafe { IsWindowVisible(save).as_bool() && IsWindowVisible(apply).as_bool() });
        assert!(!unsafe { IsWindowVisible(headset_apply).as_bool() });
        assert!(batteryhub::main_window::close_pane());
        unsafe { DestroyWindow(owner).unwrap() };
    }

    // Manually run with `cargo test --release --bins capture_editor -- --ignored`.
    #[test]
    #[ignore = "writes editor QA frames to target/main-window-preview"]
    fn capture_editor() {
        let output = std::path::Path::new("target/main-window-preview");
        std::fs::create_dir_all(output).unwrap();
        let instance = unsafe { GetModuleHandleW(None) }.unwrap();
        let class = w!("BatteryHub.EditorTest");
        let wc = WNDCLASSW { hInstance: instance.into(), lpszClassName: class, lpfnWndProc: Some(default_proc), ..Default::default() };
        unsafe {
            let _ = RegisterClassW(&wc);
        }
        for dark in [true, false] {
            for (page, name, scroll_to_bottom) in [
                (Page::Presets, "presets", false),
                (Page::Presets, "presets-compact", true),
                (Page::Games, "games", false),
                (Page::Games, "games-expanded", true),
                (Page::Headset, "headset", false),
                (Page::Headset, "headset-compact", true),
            ] {
                let w = 580;
                let mut h = 620;
                let window =
                    unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), class, w!(""), WS_POPUP, 0, 0, w, h, None, None, Some(instance.into()), None).unwrap() };
                WINDOW.set(window);
                let theme = Theme::workspace(dark);
                COLORS.with(|c| {
                    *c.borrow_mut() = Some(Colors { theme, background: unsafe { CreateSolidBrush(theme.bg) }, field: unsafe { CreateSolidBrush(theme.card) } })
                });
                UI.with(|u| {
                    let mut u = u.borrow_mut();
                    *u = Ui::default();
                    u.page = page;
                    u.rule_more = page == Page::Games && scroll_to_bottom;
                    u.gains = [3, 2, 1, 0, -1, -2, -3, -2, -1, 0];
                    u.mic_vol = 80;
                    u.mon_vol = 40;
                    u.mic_on = true;
                    u.surround = true;
                    u.rule_labels = vec!["Rainbow Six Siege  ·  RainbowSix.exe".into(), "CS2  ·  cs2.exe".into()];
                    u.auto = true;
                    u.choices.insert(SELECT, (vec!["FPS Games".into(), "Main".into()], 0));
                    u.choices.insert(FPS_CHOICE, (vec!["FPS Games".into(), "Main".into()], 0));
                    u.choices.insert(MAIN_CHOICE, (vec!["FPS Games".into(), "Main".into()], 1));
                    u.choices.insert(RULE_TRIGGER, (vec![tr("Running"), tr("Window in focus")], 0));
                    u.choices.insert(RULE_OUTPUT, (vec![tr("Any output")], 0));
                    u.choices.insert(RULE_HEADSET, (vec![tr("No change"), "FPS Games".into()], 1));
                    u.choices.insert(RULE_RESTORE, (vec![tr("To the Main profile"), tr("To the previous profile")], 0));
                    u.status = "Saved. N9 Ultra: 90%.".into();
                    u.hs_status = tr("Read the headset state, change what you need and press Apply.");
                    u.rule_active = trf("Active rule: {name}", &[("name", "Rainbow Six Siege")]);
                });
                let body_height = content_height(w, 96);
                let view_height = match (page, scroll_to_bottom) {
                    (Page::Presets | Page::Headset, true) => 245,
                    (Page::Games, _) => 470,
                    _ => body_height,
                };
                let scroll = if scroll_to_bottom { (body_height - view_height).max(0) } else { 0 };
                h = view_height + footer::HEIGHT;
                unsafe {
                    SetWindowPos(window, None, 0, 0, w, body_height.max(view_height), SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE).unwrap();
                }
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
                    let _ = SetViewportOrgEx(dc, 0, -scroll, None);
                    paint(window, dc);
                    let _ = SetViewportOrgEx(dc, 0, view_height, None);
                    footer::paint_preview(dc, w, 96);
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
                    std::fs::write(output.join(format!("editor-{name}-{}.bmp", if dark { "dark" } else { "light" })), file).unwrap();
                    let _ = DestroyWindow(window);
                }
                WINDOW.set(HWND::default());
                COLORS.with(|c| *c.borrow_mut() = None);
            }
        }
        unsafe {
            let _ = UnregisterClassW(class, Some(instance.into()));
        }
    }
}
