use super::*;
use crate::i18n::n_;
use crate::settings::{WidgetSize, WidgetSpacing};
use std::ops::RangeInclusive;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;

const FIELD: i32 = 184;
pub(super) const SAVE: i32 = 185;
pub(super) const CANCEL: i32 = 186;
pub(super) const STATUS: i32 = 187;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Setting {
    Size,
    Spacing,
}

impl Setting {
    fn selector(self) -> i32 {
        match self {
            Self::Size => IDC_WIDGET_SIZE,
            Self::Spacing => IDC_WIDGET_SPACING,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Size => WidgetSize::KEY,
            Self::Spacing => WidgetSpacing::KEY,
        }
    }

    fn range(self) -> RangeInclusive<u32> {
        match self {
            Self::Size => WidgetSize::CUSTOM_RANGE,
            Self::Spacing => WidgetSpacing::CUSTOM_RANGE,
        }
    }

    fn current(self) -> u32 {
        match self {
            Self::Size => WidgetSize::from_setting(dword(self.key())).percent(),
            Self::Spacing => WidgetSpacing::from_setting(dword(self.key())).dip(),
        }
    }

    fn preset(self, index: usize) -> Option<u32> {
        match self {
            Self::Size => WidgetSize::ALL.get(index).map(|p| p.to_setting()),
            Self::Spacing => WidgetSpacing::ALL.get(index).map(|p| p.to_setting()),
        }
    }

    fn parse(self, input: &str) -> Option<u32> {
        let value = input.trim().parse().ok().filter(|v| self.range().contains(v))?;
        Some(match self {
            Self::Size => WidgetSize::Custom(value).to_setting(),
            Self::Spacing => WidgetSpacing::Custom(value).to_setting(),
        })
    }
}

fn with_custom(mut labels: Vec<String>, preset: Option<usize>, value: String) -> surface::Choice {
    let selected = preset.unwrap_or(labels.len());
    labels.push(if preset.is_some() { tr("Custom...") } else { trf("Custom ({value})", &[("value", &value)]) });
    surface::Choice { labels, selected }
}

pub(super) fn fill() {
    let size = WidgetSize::from_setting(dword(WidgetSize::KEY));
    let spacing = WidgetSpacing::from_setting(dword(WidgetSpacing::KEY));
    STATE.with(|slot| {
        let mut state = slot.borrow_mut();
        state.choices.insert(
            IDC_WIDGET_SIZE,
            with_custom(
                vec![tr("Small (80%)"), tr("Normal (100%)"), tr("Large (115%)")],
                WidgetSize::ALL.iter().position(|&item| item == size),
                format!("{}%", size.percent()),
            ),
        );
        state.choices.insert(
            IDC_WIDGET_SPACING,
            with_custom(
                vec![tr("Narrow"), tr("Normal spacing"), tr("Wide")],
                WidgetSpacing::ALL.iter().position(|&item| item == spacing),
                trf("{n} px", &[("n", &spacing.dip().to_string())]),
            ),
        );
    });
}

pub(super) fn clear() {
    let editing = STATE.with(|slot| {
        let mut state = slot.borrow_mut();
        state.text.remove(&STATUS);
        state.widget_custom.take()
    });
    if editing.is_some() {
        inline_edit::close();
    }
}

pub(super) fn choose(h: HWND, setting: Setting) {
    let index = selected(setting.selector());
    clear();
    if let Some(value) = setting.preset(index) {
        store(setting, value);
    } else {
        let commands = inline_edit::Commands { field: FIELD, save: SAVE, cancel: CANCEL };
        if inline_edit::open(h, commands, &setting.current().to_string(), 3, WINDOW_STYLE(ES_NUMBER as u32)) {
            STATE.with(|slot| slot.borrow_mut().widget_custom = Some(setting));
            fill();
            repaint(h);
            surface::focus_edit(h, FIELD);
            return;
        }
        set_text(STATUS, &tr("Could not edit this widget setting."));
    }
    fill();
}

fn store(setting: Setting, value: u32) -> bool {
    if util::reg_set_dword(SETTINGS_KEY, setting.key(), value) {
        apply_settings();
        true
    } else {
        set_text(STATUS, &tr("Could not save this widget setting."));
        false
    }
}

pub(super) fn finish(h: HWND, save: bool) {
    let Some(setting) = STATE.with(|s| s.borrow().widget_custom) else { return };
    if save {
        let Some(value) = inline_edit::text().and_then(|input| setting.parse(&input)) else {
            set_text(STATUS, &tr("Enter a whole number in the range shown."));
            repaint(h);
            surface::focus_edit(h, FIELD);
            return;
        };
        if !store(setting, value) {
            return;
        }
    }
    clear();
    fill();
    surface::focus_command(setting.selector());
    let _ = unsafe { SetFocus(Some(h)) };
}

pub(super) fn draw(page: &mut surface::Page<'_>, setting: Setting) {
    if page.state.widget_custom != Some(setting) {
        return;
    }
    let range = setting.range();
    let label = match setting {
        Setting::Size => n_("Enter {min}–{max}%. The taskbar can limit the actual icon size."),
        Setting::Spacing => n_("Enter {min}–{max} px at 100% Windows scaling."),
    };
    page.note(trf(label, &[("min", &range.start().to_string()), ("max", &range.end().to_string())]));
    let status = page.text(STATUS);
    if !status.is_empty() {
        page.status(status);
    }
    page.input_field(FIELD, Some(112));
    page.actions(&[(SAVE, tr("Apply"), true), (CANCEL, tr("Cancel"), false)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_validate_each_range_and_preserve_custom_mode_at_preset_values() {
        for value in [60, 80, 100, 115, 150] {
            let setting = Setting::Size.parse(&value.to_string());
            assert_eq!(WidgetSize::from_setting(setting), WidgetSize::Custom(value));
        }
        for value in [0, 6, 14, 24, 40] {
            let setting = Setting::Spacing.parse(&value.to_string());
            assert_eq!(WidgetSpacing::from_setting(setting), WidgetSpacing::Custom(value));
        }
        for value in ["", "-1", "70.5", "70%", "1000"] {
            assert_eq!(Setting::Size.parse(value), None);
            assert_eq!(Setting::Spacing.parse(value), None);
        }
        assert_eq!(Setting::Size.parse("59"), None);
        assert_eq!(Setting::Size.parse("151"), None);
        assert_eq!(Setting::Spacing.parse("41"), None);
    }
}
