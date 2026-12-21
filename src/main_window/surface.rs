//! One Win32 canvas for the main window. The same layout drives painting, hit testing and focus.
#[cfg(test)]
mod tests;

use super::name_tooltip::{self, NameTip};
use super::*;
use crate::gui::{self, BoxRect, Buffer, Fonts, Painter, Text, TextMeasure};
use std::rc::Rc;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, EndPaint, HDC, PAINTSTRUCT,
    SRCCOPY,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_END, VK_HOME, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};

const DEVICE_RAIL: i32 = 204;
const MIN_RAIL_VIEWPORT: i32 = 584;
const DEVICE_FORM_WIDTH: i32 = 470;
const SETTINGS_FORM_WIDTH: i32 = 540;
const PICK_DEVICE: i32 = 180;
const PAD: i32 = 20;
const CARD_PAD: i32 = 14;
const DIVIDER: i32 = 9;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Command(i32),
    Device(usize),
    ChargeDevice(usize),
    Field(i32),
}

#[derive(Default)]
pub(super) struct Interaction {
    scroll: i32,
    focus: Option<Action>,
    show_focus: bool,
    hover: Option<Action>,
    pressed: Option<Action>,
    scroll_grab: Option<i32>,
    tracking: bool,
}

impl Interaction {
    pub(super) fn reset_device_inputs(&mut self) {
        for action in [&mut self.focus, &mut self.hover, &mut self.pressed] {
            if matches!(action, Some(Action::Device(_) | Action::ChargeDevice(_))) {
                *action = None;
            }
        }
    }

    pub(super) fn reset_scroll(&mut self) {
        self.scroll = 0;
        self.hover = None;
    }

    pub(super) fn reset_page(&mut self) {
        self.reset_scroll();
        self.pressed = None;
    }
}

pub(super) struct Choice {
    pub labels: Vec<String>,
    pub selected: usize,
}

enum Kind {
    Card,
    Heading,
    Section,
    Note,
    Value,
    Status,
    Charge(i32),
    DevicePicker,
    Divider,
    Navigation(char, bool),
    Tab(bool),
    Button(bool),
    Toggle(bool),
    Selector(String, i32),
    Disclosure(bool),
    Device(usize),
    Preview,
    Field,
}

struct Row {
    bounds: BoxRect,
    title: String,
    kind: Kind,
    action: Option<Action>,
    enabled: bool,
}

#[derive(Clone)]
struct Layout {
    nav: Rc<Vec<Row>>,
    nav_width: i32,
    page: Rc<Vec<Row>>,
    rail: bool,
    viewport: BoxRect,
    content_height: i32,
    scroll: i32,
    width: i32,
    height: i32,
    name_tips: Rc<Vec<NameTip>>,
}

impl Layout {
    fn visible(&self, row: &Row, in_page: bool) -> BoxRect {
        let mut r = row.bounds;
        if in_page {
            r.y -= self.scroll;
        }
        r
    }

    fn max_scroll(&self) -> i32 {
        self.content_height.saturating_sub(self.viewport.h).max(0)
    }

    fn scroll_thumb(&self) -> Option<BoxRect> {
        let max = self.max_scroll();
        if max == 0 {
            return None;
        }
        let h = (self.viewport.h * self.viewport.h / self.content_height).max(24).min(self.viewport.h);
        let y = self.viewport.y + (self.viewport.h - h) * self.scroll / max;
        Some(BoxRect::new(self.width - 7, y, 4, h))
    }

    fn controls(&self) -> impl Iterator<Item = (Action, BoxRect, bool)> + '_ {
        self.nav
            .iter()
            .map(|r| (r, false))
            .chain(self.page.iter().map(|r| (r, true)))
            .filter_map(|(r, page)| r.action.filter(|_| r.enabled).map(|a| (a, self.visible(r, page), page)))
    }

    fn hit(&self, point: POINT) -> Option<Action> {
        self.controls().find(|&(_, r, page)| (!page || self.viewport.contains(point)) && r.contains(point)).map(|(a, _, _)| a)
    }
}

pub(super) struct Page<'a> {
    items: Vec<Row>,
    pub(super) state: &'a State,
    x: i32,
    y: i32,
    width: i32,
    measure: TextMeasure,
}

impl Page<'_> {
    fn add(&mut self, bounds: BoxRect, kind: Kind, title: String, action: Option<Action>) {
        let enabled = !matches!(action, Some(Action::Command(id)) if self.state.disabled.contains(&id));
        self.items.push(Row { bounds, title, kind, action, enabled });
    }

    pub(super) fn heading(&mut self, title: &str) {
        self.add(BoxRect::new(self.x, self.y, self.width, 40), Kind::Heading, title.into(), None);
        self.y += 46;
    }

    pub(super) fn card(&mut self, title: Option<String>, build: impl FnOnce(&mut Self)) {
        let start = self.y;
        let index = self.items.len();
        let bounds = BoxRect::new(self.x, start, self.width, 0);
        self.add(bounds, Kind::Card, String::new(), None);
        self.x += CARD_PAD;
        self.width -= CARD_PAD * 2;
        self.y += 6;
        if let Some(title) = title {
            let h = (self.measure.height(&title, Text::Strong, self.width) + 8).max(29);
            self.line(h, Kind::Section, title, None);
        }
        build(self);
        self.x -= CARD_PAD;
        self.width += CARD_PAD * 2;
        self.y += 7;
        self.items[index].bounds.h = self.y - start;
        self.y += DIVIDER;
    }

    fn line(&mut self, h: i32, kind: Kind, title: String, action: Option<Action>) {
        self.add(BoxRect::new(self.x, self.y, self.width, h), kind, title, action);
        self.y += h;
    }

    pub(super) fn toggle(&mut self, id: i32, title: String) {
        let h = (self.measure.height(&title, Text::Body, self.width - 59) + 10).max(36);
        self.line(h, Kind::Toggle(self.state.checks.contains(&id)), title, Some(Action::Command(id)));
    }

    fn charge_devices(&mut self) {
        for (index, device) in self.state.charge_rule_devices.iter().enumerate() {
            let height = (self.measure.height(&device.title, Text::Body, self.width - 59) + 10).max(36);
            self.items.push(Row {
                bounds: BoxRect::new(self.x, self.y, self.width, height),
                title: device.title.clone(),
                kind: Kind::Toggle(device.checked),
                action: Some(Action::ChargeDevice(index)),
                // Any real device can be toggled, including one that only reports a percent; the
                // "Charging status unavailable" note in the title explains the wait.
                enabled: true,
            });
            self.y += height;
        }
    }

    pub(super) fn selector(&mut self, id: i32, title: String) {
        let label = |id| self.state.choices.get(&id).and_then(|c| c.labels.get(c.selected)).map_or("", String::as_str);
        let standard = gui::selector_value_width(self.width);
        let value_width = if matches!(id, IDC_WIDGET_SIZE | IDC_WIDGET_SPACING) {
            let preferred = [IDC_WIDGET_SIZE, IDC_WIDGET_SPACING].into_iter()
                .map(|other| self.measure.width(label(other), Text::Body) + 32).max().unwrap_or(standard);
            standard.max(preferred.min(self.width - 110))
        } else {
            standard
        };
        let h = (self.measure.height(&title, Text::Body, self.width - value_width - 18) + 14).max(42);
        self.line(h, Kind::Selector(label(id).to_owned(), value_width), title, Some(Action::Command(id)));
    }

    fn action_width(&self, label: &str) -> i32 {
        (self.measure.width(label, Text::Strong) + 32).max(72).min(self.width)
    }

    pub(super) fn actions(&mut self, buttons: &[(i32, String, bool)]) {
        const GAP: i32 = 8;
        let mut pending = buttons;
        while !pending.is_empty() {
            let mut used = 0;
            let row = pending
                .iter()
                .map(|(_, label, _)| self.action_width(label))
                .take_while(|&width| {
                    let next = if used == 0 { width } else { used + GAP + width };
                    if next > self.width {
                        return false;
                    }
                    used = next;
                    true
                })
                .collect::<Vec<_>>();
            let (line, remaining) = pending.split_at(row.len());
            let height =
                line.iter().zip(&row).map(|((_, label, _), &width)| self.measure.height(label, Text::Strong, width - 16) + 12).max().unwrap_or(0).max(38);
            let mut x = self.x;
            for ((id, label, primary), width) in line.iter().zip(row) {
                self.add(BoxRect::new(x, self.y + 3, width, height), Kind::Button(*primary), label.clone(), Some(Action::Command(*id)));
                x += width + GAP;
            }
            self.y += height + 6;
            pending = remaining;
        }
    }

    pub(super) fn action_row(&mut self, id: i32, label: String, action: String) {
        let width = self.action_width(&action);
        let label_width = self.width - width - 12;
        if label_width < 112 {
            self.note(label);
            self.actions(&[(id, action, false)]);
            return;
        }
        let height = (self.measure.height(&label, Text::Strong, label_width) + 8).max(38);
        self.add(BoxRect::new(self.x, self.y, label_width, height), Kind::Section, label, None);
        self.add(BoxRect::new(self.x + label_width + 12, self.y, width, height), Kind::Button(false), action, Some(Action::Command(id)));
        self.y += height;
    }

    pub(super) fn back_button(&mut self, label: &str) {
        self.back_button_to(IDC_BACK, label);
    }

    fn back_button_to(&mut self, id: i32, label: &str) {
        self.add(BoxRect::new(self.x, self.y, 130, 34), Kind::Button(false), format!("‹  {label}"), Some(Action::Command(id)));
        self.y += 39;
    }

    pub(super) fn tabs(&mut self, tabs: &[(i32, String, bool)]) {
        const GAP: i32 = 6;
        let preferred: Vec<_> = tabs.iter().map(|(_, title, _)| (self.measure.width(title, Text::Strong) + 28).max(72)).collect();
        let gap_width = GAP * tabs.len().saturating_sub(1) as i32;
        let compact = preferred.iter().sum::<i32>() + gap_width > self.width;
        let mut x = self.x;
        let mut row_height = 36;
        for ((id, label, active), preferred) in tabs.iter().zip(preferred) {
            let width = if compact { (self.measure.width(label, Text::Strong) + 18).max(54) } else { preferred }.min(self.width);
            let height = (self.measure.height(label, Text::Strong, width - 16) + 12).max(36);
            if x > self.x && x + width > self.x + self.width {
                self.y += row_height + GAP;
                x = self.x;
                row_height = 36;
            }
            self.add(BoxRect::new(x, self.y, width, height), Kind::Tab(*active), label.clone(), Some(Action::Command(*id)));
            x += width + GAP;
            row_height = row_height.max(height);
        }
        self.y += row_height + 8;
    }

    pub(super) fn status(&mut self, text: String) {
        let height = (self.measure.height(&text, Text::Strong, self.width) + 10).max(28);
        self.line(height, Kind::Status, text, None);
    }

    pub(super) fn charge(&mut self, percent: i32, text: String) {
        self.line(62, Kind::Charge(percent), text, None);
    }

    pub(super) fn input_field(&mut self, id: i32, width: Option<i32>) {
        let w = width.unwrap_or(self.width).min(self.width);
        self.add(BoxRect::new(self.x, self.y, w, 36), Kind::Field, String::new(), Some(Action::Field(id)));
        self.y += 36;
    }

    pub(super) fn text(&self, id: i32) -> String {
        self.state.text.get(&id).cloned().unwrap_or_default()
    }

    pub(super) fn note(&mut self, text: String) {
        if !text.is_empty() {
            let h = (self.measure.height(&text, Text::Small, self.width) + 10).max(25);
            self.line(h, Kind::Note, text, None);
        }
    }

    pub(super) fn value(&mut self, label: String, value: String) {
        let h = (self.measure.height(&label, Text::Small, self.width) + 12).max(25);
        self.line(h, Kind::Note, label, None);
        self.line(32, Kind::Value, value, None);
    }

    fn disclosure(&mut self, id: i32, title: String, open: bool) {
        self.line(44, Kind::Disclosure(open), title, Some(Action::Command(id)));
    }
}

fn build_layout(state: &State, width: i32, height: i32) -> Layout {
    let nav_labels = [
        (SEC_OVERVIEW, tr("Devices"), crate::ui::glyph::DASHBOARD_MDL2),
        (SEC_RULES, tr("Automation"), crate::ui::glyph::HISTORY),
        (SEC_SETTINGS, tr("Settings"), crate::ui::glyph::SETTINGS),
        (SEC_HELP, tr("Help"), crate::ui::glyph::INFO),
    ];
    let measure = TextMeasure::new(state.dpi);
    let nav_width = (nav_labels.iter().map(|(_, label, _)| measure.width(label, Text::Strong)).max().unwrap_or(0) + 58).clamp(128, 178);
    let mut nav: Vec<_> = nav_labels
        .iter()
        .enumerate()
        .map(|(i, (id, title, icon))| Row {
            bounds: BoxRect::new(9, 18 + i as i32 * 41, nav_width - 18, 37),
            title: title.clone(),
            kind: Kind::Navigation(*icon, state.section == *id || (*id == SEC_HELP && state.section == SEC_UPDATE)),
            action: Some(Action::Command(*id)),
            enabled: true,
        })
        .collect();
    let rail =
        state.section == SEC_OVERVIEW && width >= nav_width + DEVICE_RAIL + MIN_RAIL_VIEWPORT && state.pane_title.as_ref().is_none_or(|_| state.pane_docked);
    let left = if rail { nav_width + DEVICE_RAIL } else { nav_width };
    let mut viewport = BoxRect::new(left, 0, (width - left).max(0), height);
    let limit = if state.pane_title.is_some() && !state.pane_docked {
        960
    } else if state.section == SEC_OVERVIEW {
        DEVICE_FORM_WIDTH
    } else {
        SETTINGS_FORM_WIDTH
    };
    let page_width = (viewport.w - PAD * 2).clamp(1, limit);
    let mut page = Page { items: Vec::new(), state, x: left + PAD, y: 15, width: page_width, measure };
    if let Some(title) = state.pane_title.as_ref().filter(|_| !state.pane_docked) {
        page.back_button(&tr("Back"));
        page.add(BoxRect::new(page.x + 146, 12, (page.width - 146).max(1), 38), Kind::Heading, title.clone(), None);
        nav.append(&mut page.items);
        return Layout {
            nav: nav.into(),
            nav_width,
            page: Rc::default(),
            rail,
            viewport,
            content_height: 0,
            scroll: 0,
            width,
            height,
            name_tips: Rc::default(),
        };
    }
    match state.section {
        SEC_SETTINGS => {
            settings_heading(&mut page);
            nav.append(&mut page.items);
            viewport.h = (height - page.y).max(0);
            viewport.y = page.y;
            page.y += 8;
            settings(&mut page);
        }
        SEC_RULES => {
            page.heading(&tr("Automation"));
            page.tabs(&[(TAB_PRESET_RULES, tr("Headset presets"), !state.charge_rule_tab), (TAB_CHARGE_RULE, tr("Charging rules"), state.charge_rule_tab)]);
            if !state.charge_rule_tab {
                page.note(tr("Apply headset presets manually or add rules to switch them for specific apps."));
            }
            viewport.y = page.y + 8;
            viewport.h = (height - viewport.y).max(0);
            nav.append(&mut page.items);
            page.y += 8;
            if state.pane_docked {
                return Layout {
                    nav: nav.into(),
                    nav_width,
                    page: Rc::default(),
                    rail,
                    viewport,
                    content_height: 0,
                    scroll: 0,
                    width,
                    height,
                    name_tips: Rc::default(),
                };
            }
            if state.charge_rule_tab {
                page.card(Some(tr("Quick sleep while charging")), |p| {
                    p.note(tr("Applies to AC power while any selected device is charging."));
                    p.toggle(IDC_CHARGE_RULE_ENABLED, tr("Enable rule"));
                    p.note(p.text(IDC_CHARGE_RULE_STATUS));
                });
                if !state.charge_rule_devices.is_empty() {
                    page.card(Some(tr("Devices")), |p| p.charge_devices());
                }
                page.card(None, |p| {
                    p.selector(IDC_CHARGE_RULE_SLEEP, tr("Sleep after"));
                    p.selector(IDC_CHARGE_RULE_HIBERNATE, tr("Hibernate after"));
                    p.note(p.text(IDC_CHARGE_RULE_HIBERNATE_NOTE));
                });
            } else {
                page.card(None, |p| {
                    p.toggle(IDC_RULES_ENABLED, tr("Automatic switching"));
                    p.toggle(IDC_RULES_PAUSE, tr("Pause automation"));
                    p.line(37, Kind::Value, p.text(IDC_RULES_ACTIVE), None);
                });
                page.card(None, |p| {
                    p.note(tr("Rules switch the headset preset while a game runs. Multiple apps, focus and priority are edited in the preset editor."));
                    p.actions(&[(IDC_RULES_EDIT, tr("Edit presets and games..."), true)]);
                });
            }
        }
        SEC_HELP => {
            page.heading(&tr("Help"));
            page.card(Some(tr("Devices")), |p| {
                p.note(tr("If a device is missing, search again or open the connection report."));
                p.actions(&[
                    (IDC_SEARCH, tr("Search devices"), true),
                    (IDC_CONNECTION, tr("Connection report"), false),
                    (IDC_ORDER, tr("Device order"), false),
                ]);
                p.note(p.text(IDC_FRESHNESS));
            });
            page.card(Some(tr("Updates")), |p| {
                p.actions(&[(SEC_UPDATE, tr("Update"), false), (IDC_VERSIONS, tr("Version history"), false)]);
            });
        }
        SEC_UPDATE => {
            page.back_button_to(IDC_BACK_HELP, &tr("Help"));
            page.heading(&tr("Update"));
            page.card(None, |p| {
                p.value(tr("Current version"), p.text(IDC_CUR_VERSION));
                p.value(tr("Update source"), p.text(IDC_SOURCE));
                p.actions(&[(IDC_FROM_FILE, tr("Update from a file..."), true), (IDC_CHECK, tr("Check for updates"), false)]);
                p.note(p.text(IDC_UPDATE_STATUS));
            });
            page.card(None, |p| {
                p.toggle(IDC_AUTO_CHECK, tr("Check automatically"));
                p.toggle(IDC_SILENT, tr("Install updates without asking"));
                p.note(p.text(IDC_UPDATE_NOTE));
            });
        }
        _ => {
            let selected = state.device_page.as_ref();
            let show_picker = !rail && !state.devices.is_empty();
            if rail {
                device_rail(&mut nav, state, nav_width, height, &page.measure);
            } else if show_picker {
                let name = selected.map(|p| p.device.name.as_str()).unwrap_or_default();
                page.line(36, Kind::DevicePicker, trf("Device: {name}", &[("name", name)]), Some(Action::Command(PICK_DEVICE)));
                page.y += 8;
            }
            if let Some(selected) = selected {
                if !show_picker {
                    page.heading(&selected.device.name);
                }
                super::device_page::tabs(&mut page, selected);
                nav.append(&mut page.items);
                viewport.y = page.y;
                viewport.h = (height - viewport.y).max(0);
                if !state.pane_docked {
                    page.y += 8;
                    super::device_page::build(&mut page, selected);
                }
            } else {
                page.heading(&tr("Devices"));
                page.card(None, |p| {
                    p.note(tr("BatteryHub: no devices found"));
                    p.actions(&[(IDC_SEARCH, tr("Search devices"), true), (IDC_CONNECTION, tr("Connection report"), false)]);
                    p.note(p.text(IDC_FRESHNESS));
                });
            }
        }
    }
    let content_height = page.y - viewport.y + PAD - DIVIDER;
    let scroll = state.interaction.scroll.clamp(0, (content_height - viewport.h).max(0));
    let selected_name = state.device_page.as_ref().map(|page| page.device.name.as_str());
    let name_tips = clipped_names(&nav, rail, selected_name, &page.measure);
    Layout { nav: nav.into(), nav_width, page: page.items.into(), rail, viewport, content_height, scroll, width, height, name_tips: name_tips.into() }
}

fn clipped_names(nav: &[Row], rail: bool, selected_name: Option<&str>, measure: &TextMeasure) -> Vec<NameTip> {
    nav.iter()
        .filter_map(|row| {
            let (bounds, role, name) = match row.kind {
                Kind::Device(_) => (device_name_bounds(row.bounds), Text::Strong, row.title.as_str()),
                Kind::DevicePicker if !rail => (gui::field_text_bounds(row.bounds), Text::Body, selected_name?),
                _ => return None,
            };
            (measure.width(&row.title, role) > bounds.w).then(|| NameTip { bounds, text: name.to_owned() })
        })
        .collect()
}

pub(super) fn pane_origin(state: &State, width: i32, height: i32) -> (i32, i32) {
    let layout = build_layout(state, width, height);
    if !state.pane_docked { (layout.nav_width + 8, 63) } else { (layout.viewport.x + 8, layout.viewport.y) }
}

fn device_rail(nav: &mut Vec<Row>, state: &State, nav_width: i32, height: i32, measure: &TextMeasure) {
    let x = nav_width + 10;
    let w = DEVICE_RAIL - 20;
    let selected = state.device_page.as_ref().and_then(|p| state.devices.iter().position(|d| d.key == p.device.key));
    let mut push = |y, h, kind, title, action| nav.push(Row { bounds: BoxRect::new(x, y, w, h), title, kind, action, enabled: true });
    push(18, 30, Kind::Section, tr("Devices"), None);
    let capacity = ((height - 137) / 51).max(1) as usize;
    let start = selected.unwrap_or(0).saturating_sub(capacity / 2).min(state.devices.len().saturating_sub(capacity));
    let mut y = 51;
    for (i, device) in state.devices.iter().enumerate().skip(start).take(capacity) {
        push(y, 46, Kind::Device(i), device.name.clone(), Some(Action::Device(i)));
        y += 51;
    }
    if state.devices.len() > capacity {
        push(y, 36, Kind::DevicePicker, tr("All devices"), Some(Action::Command(PICK_DEVICE)));
        y += 42;
    }
    if !state.devices.is_empty() {
        let title = tr("Device order");
        let width = (measure.width(&title, Text::Strong) + 32).min(w);
        let height = (measure.height(&title, Text::Strong, width - 16) + 12).max(38);
        nav.push(Row { bounds: BoxRect::new(x, y, width, height), title, kind: Kind::Button(false), action: Some(Action::Command(IDC_ORDER)), enabled: true });
    }
}

fn settings_heading(p: &mut Page<'_>) {
    p.heading(&tr("Settings"));
    let app = p.state.stab != STAB_WIDGET;
    p.tabs(&[(STAB_APP, tr("Application"), app), (STAB_WIDGET, tr("Widget"), !app)]);
    p.line(1, Kind::Divider, String::new(), None);
}

fn settings(p: &mut Page<'_>) {
    let app = p.state.stab != STAB_WIDGET;
    if app {
        p.card(Some(tr("Interface")), |p| {
            p.selector(IDC_THEME, tr("Theme"));
            p.selector(IDC_LANGUAGE, tr("Language"));
        });
        p.card(Some(tr("Behavior")), |p| {
            p.toggle(IDC_AUTOSTART, tr("Start with Windows"));
            p.toggle(IDC_KEEP_MENU, tr("Keep the menu open after a change"));
        });
        p.card(Some(tr("Charge")), |p| {
            p.selector(IDC_INTERVAL, tr("Refresh charge every"));
            p.toggle(IDC_REFRESH_ON_CHANGE, tr("Refresh when a device connects or disconnects"));
            p.toggle(IDC_DSX, tr("Read DualSense charge via DSX (UDP)"));
            p.toggle(IDC_QUIET, tr("Prevent battery checks from delaying sleep"));
            p.note(tr("While the PC is idle, pauses only battery checks known to count as user input."));
        });
        p.card(None, |p| {
            p.disclosure(IDC_ADVANCED, tr("Advanced"), p.state.advanced_open);
            if p.state.advanced_open {
                p.toggle(IDC_EXPERIMENTAL, tr("Show experimental software EQ"));
                p.actions(&[(IDC_EXPORT_SETTINGS, tr("Export settings..."), false), (IDC_IMPORT_SETTINGS, tr("Import settings..."), false)]);
                p.actions(&[(IDC_LANG_NEW, tr("Create your own language..."), false), (IDC_LANG_FOLDER, tr("Open the languages folder"), false)]);
            }
        });
        p.card(None, |p| {
            p.disclosure(IDC_ABOUT_GROUP, tr("About"), p.state.about_open);
            if p.state.about_open {
                p.note(p.text(IDC_ABOUT));
                p.actions(&[(IDC_VERSIONS, tr("Versions..."), false)]);
            }
        });
    } else {
        let system_icons = p.state.choices.get(&IDC_WIDGET_MODE).is_some_and(|c| c.selected == 1);
        p.card(Some(tr("Mode")), |p| {
            p.selector(IDC_WIDGET_MODE, tr("Display"));
            if !system_icons {
                p.selector(IDC_WIDGET_SIZE, tr("Icon size"));
                widget_custom::draw(p, widget_custom::Setting::Size);
                p.selector(IDC_WIDGET_SPACING, tr("Device spacing"));
                widget_custom::draw(p, widget_custom::Setting::Spacing);
                if p.state.widget_custom.is_none() {
                    p.note(p.text(widget_custom::STATUS));
                }
            }
            p.toggle(IDC_SHOW_EMPTY, tr("Show an icon when no device is connected"));
        });
        if system_icons {
            p.note(tr("Windows controls the size and placement of notification-area icons."));
            // The placement dialog is still available for settings that apply in either mode.
            p.actions(&[(IDC_PLACEMENT, tr("Placement..."), false)]);
            return;
        }
        p.card(Some(tr("Placement")), |p| {
            p.toggle(IDC_MIRROR, tr("Mirror widgets on other monitors"));
            p.toggle(IDC_LOCK_ORDER, tr("Lock device positions"));
            p.actions(&[(IDC_PLACEMENT, tr("Placement..."), false)]);
        });
        p.card(None, |p| {
            let expanded = p.state.appearance_open;
            p.disclosure(IDC_APPEARANCE, tr("Appearance"), expanded);
            if expanded {
                p.toggle(IDC_BACKDROP, tr("Text backdrop on a transparent taskbar"));
                p.toggle(IDC_STACKED, tr("Icons above percentages"));
                p.toggle(IDC_RING, tr("Charge ring around the icon"));
                p.toggle(IDC_CHARGE_ANIM, tr("Charging animation"));
                p.toggle(IDC_CONN_ICONS, tr("Connection-type icons"));
                p.line(70, Kind::Preview, String::new(), None);
            }
        });
    }
}

fn render(buf: &mut Buffer, fonts: &mut Fonts, layout: &Layout, state: &State, damage: BoxRect) {
    let c = gui::Theme::workspace(state.dark);
    let mut p = Painter::new(buf, fonts, state.dpi, state.dark);
    p.fill(damage, c.bg);
    p.fill(overlap(damage, BoxRect::new(0, 0, layout.nav_width, layout.height)), c.nav);
    p.fill(overlap(damage, BoxRect::new(layout.nav_width - 1, 0, 1, layout.height)), c.stroke);
    if layout.rail {
        p.fill(overlap(damage, BoxRect::new(layout.nav_width, 0, DEVICE_RAIL, layout.height)), c.rail());
        p.fill(overlap(damage, BoxRect::new(layout.nav_width + DEVICE_RAIL - 1, 0, 1, layout.height)), c.stroke);
    }
    for row in layout.nav.iter().filter(|row| intersects(row.bounds, damage)) {
        paint_row(&mut p, row, row.bounds, state);
    }
    drop(p);
    // The page lives in its own buffer so scrolled rows clip at the viewport edge.
    let vp = layout.viewport;
    if !layout.page.is_empty() && intersects(vp, damage) {
        PAGE_BUFFER.with(|cache| {
            let mut cache = cache.borrow_mut();
            let Some(page) = back_buffer(&mut cache, scale(vp.w, state.dpi), scale(vp.h, state.dpi)) else { return };

            page.clear(c.bg);
            let mut pp = Painter::new(page, fonts, state.dpi, state.dark);
            for row in layout.page.iter() {
                let mut r = layout.visible(row, true);
                if r.bottom() > vp.y && r.y < vp.bottom() {
                    r.x -= vp.x;
                    r.y -= vp.y;
                    paint_row(&mut pp, row, r, state);
                }
            }
            drop(pp);
            unsafe {
                let _ = BitBlt(buf.dc, scale(vp.x, state.dpi), scale(vp.y, state.dpi), page.w, page.h, Some(page.dc), 0, 0, SRCCOPY);
            }
        });
    }
    if let Some(thumb) = layout.scroll_thumb().filter(|thumb| intersects(*thumb, damage)) {
        let mut p = Painter::new(buf, fonts, state.dpi, state.dark);
        p.pill(thumb, 3, c.faint, c.faint);
    }
}

fn overlap(a: BoxRect, b: BoxRect) -> BoxRect {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    BoxRect::new(x, y, (a.right().min(b.right()) - x).max(0), (a.bottom().min(b.bottom()) - y).max(0))
}

fn intersects(a: BoxRect, b: BoxRect) -> bool {
    let area = overlap(a, b);
    area.w > 0 && area.h > 0
}

fn paint_row(p: &mut Painter, row: &Row, r: BoxRect, state: &State) {
    let c = p.color;
    let hover = row.action.is_some() && row.action == state.interaction.hover && row.enabled;
    let pressed = hover && row.action == state.interaction.pressed;
    let focused = row.action.is_some() && row.action == state.interaction.focus && state.interaction.show_focus && unsafe { GetFocus() } == state.wnd;
    let ink = if row.enabled { c.text } else { c.faint };
    let middle = r.y + r.h / 2;
    let press = |fill| gui::mix(fill, c.bg, 0.2);
    match &row.kind {
        Kind::Card => p.pill(r, 8, c.card, c.stroke),
        Kind::Field => p.pill(r, 6, c.card, c.stroke),
        Kind::Heading => p.one_line(r, &row.title, Text::Heading, c.text),
        Kind::Section => p.text(r, &row.title, Text::Strong, c.text, DT_WORDBREAK | DT_VCENTER),
        Kind::Note => p.text(r.inset(0, 5), &row.title, Text::Small, c.dim, DT_LEFT | DT_WORDBREAK),
        Kind::Value => p.one_line(r, &row.title, Text::Strong, c.accent),
        Kind::Status => p.text(r, &row.title, Text::Strong, c.accent, DT_LEFT | DT_WORDBREAK | DT_VCENTER),
        Kind::Divider => p.fill(r, c.stroke),
        Kind::Navigation(icon, active) => {
            let fill = if pressed {
                press(c.selected)
            } else if *active {
                c.selected
            } else if hover {
                c.card_hover
            } else {
                c.nav
            };
            p.pill(r, 8, fill, fill);
            if focused {
                p.focus_mark(r, c.accent);
            }
            if *active {
                let height = 8 + (12.0 * transition_progress(state)).round() as i32;
                p.pill(BoxRect::new(r.x, middle - height / 2, 3, height), 1, c.accent, c.accent);
            }
            p.one_line(BoxRect::new(r.x + 10, r.y, 18, r.h), &icon.to_string(), Text::Icon, if *active { c.accent } else { c.dim });
            p.text(
                BoxRect::new(r.x + 31, r.y, r.w - 40, r.h),
                &row.title,
                if *active { Text::Strong } else { Text::Body },
                if *active { c.accent } else { ink },
                DT_WORDBREAK | DT_VCENTER,
            );
        }
        Kind::Tab(active) => {
            p.tab(r, &row.title, *active, hover, focused);
            if *active {
                let width = (r.w.min(44) as f32 * (0.45 + 0.55 * transition_progress(state))) as i32;
                p.pill(BoxRect::new(r.x + (r.w - width) / 2, r.bottom() - 5, width, 2), 1, c.accent, c.accent);
            }
        }
        Kind::DevicePicker => p.field(r, &row.title, hover, focused, row.enabled),
        Kind::Charge(level) => {
            let ring = BoxRect::new(r.x + 2, r.y + 8, 46, 46);
            p.charge_ring(ring, *level);
            p.one_line(BoxRect::new(r.x + 60, r.y, r.w - 64, r.h), &row.title, Text::Heading, c.text);
        }
        Kind::Button(primary) => p.button(r, &row.title, *primary, hover, pressed, focused, row.enabled),
        Kind::Toggle(on) => p.toggle(r, &row.title, *on, hover, focused, row.enabled),
        Kind::Selector(value, width) => p.selector_sized(r, *width, &row.title, value, hover, focused, row.enabled),
        Kind::Disclosure(open) => {
            if hover || focused {
                p.pill(r, 4, c.card_hover, c.card_hover);
            }
            if focused {
                p.focus_mark(r, c.accent);
            }
            p.one_line(BoxRect::new(r.x + 6, r.y, r.w - 38, r.h), &row.title, Text::Strong, ink);
            p.chevron(r.right() - 14, middle, *open, c.dim);
        }
        Kind::Device(index) => {
            let device = &state.devices[*index];
            let selected = state.device_page.as_ref().is_some_and(|page| page.device.key == device.key);
            paint_device(p, r, device, selected, hover, focused);
        }
        Kind::Preview => paint_preview(p, r, state),
    }
}

fn device_name_bounds(row: BoxRect) -> BoxRect {
    BoxRect::new(row.x + 42, row.y + 2, row.w - 50, 22)
}

fn paint_device(p: &mut Painter, r: BoxRect, device: &crate::device::DeviceStatus, selected: bool, hover: bool, focused: bool) {
    let c = p.color;
    let fill = if selected {
        c.selected
    } else if hover {
        c.card_hover
    } else {
        c.rail()
    };
    p.pill(r, 8, fill, fill);
    if focused {
        p.focus_mark(r, c.accent);
    }
    let mark = BoxRect::new(r.x + 7, r.y + 8, 29, 29);
    p.pill(mark, 8, c.card, c.card);
    p.text(mark, &device.kind.glyph().to_string(), Text::Icon, c.accent, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
    let level = if device.percent >= 0 { format!("{}%", device.percent) } else { device.level_text.clone() };
    p.one_line(device_name_bounds(r), &device.name, Text::Strong, c.text);
    let status = if !device.connected {
        tr("disconnected")
    } else if device.asleep {
        tr("asleep")
    } else if device.is_full() {
        tr("Full")
    } else if device.charging {
        tr("charging")
    } else {
        tr(&device.via)
    };
    p.one_line(BoxRect::new(r.x + 42, r.y + 23, r.w - 91, 18), &status, Text::Small, c.dim);
    p.text(
        BoxRect::new(r.right() - 53, r.y + 20, 43, 23),
        &level,
        Text::Strong,
        if device.asleep || !device.connected { c.dim } else { c.accent },
        DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
    );
}

fn transition_progress(state: &State) -> f32 {
    state.transition_start.map_or(1.0, |start| gui::ease_out((start.elapsed().as_secs_f32() / 0.13).min(1.0)))
}

fn paint_preview(p: &mut Painter, bounds: BoxRect, state: &State) {
    let c = p.color;
    let bounds = bounds.inset(4, 6);
    p.pill(bounds, 8, c.bg, c.stroke);
    let stacked = state.checks.contains(&IDC_STACKED);
    let backdrop = state.checks.contains(&IDC_BACKDROP);
    let ring = state.checks.contains(&IDC_RING);
    let conn = state.checks.contains(&IDC_CONN_ICONS);
    let items = [(crate::device::DeviceKind::Headset, 90), (crate::device::DeviceKind::Mouse, 76)];
    for (i, (kind, level)) in items.into_iter().enumerate() {
        let chip_width = if stacked { 56 } else { 99 };
        let chip = BoxRect::new(bounds.right() - 12 - (2 - i as i32) * (chip_width + 5), bounds.y + 7, chip_width, bounds.h - 14);
        if backdrop {
            p.pill(chip, 6, c.button, c.button);
        }
        let icon = if stacked { BoxRect::new(chip.x + 17, chip.y + 1, 23, 23) } else { BoxRect::new(chip.x + 5, chip.y + 10, 23, 23) };
        if ring {
            p.charge_ring(icon, level);
        }
        p.text(icon, &kind.glyph().to_string(), Text::Icon, c.accent, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
        let label = if stacked { BoxRect::new(chip.x, chip.y + 23, chip.w, 18) } else { BoxRect::new(chip.x + 29, chip.y, chip.w - 46, chip.h) };
        p.text(label, &format!("{level}%"), Text::Small, c.text, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
        if conn {
            let x = chip.right() - 11;
            let y = if stacked { chip.y + 12 } else { chip.y + chip.h / 2 };
            p.text(BoxRect::new(x - 7, y - 7, 14, 14), "\u{E701}", Text::Icon, c.dim, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
        }
    }
}

thread_local! {
    static LAYOUT: RefCell<Option<(u32, Layout)>> = const { RefCell::new(None) };
    static MAIN_BUFFER: RefCell<Option<Buffer>> = const { RefCell::new(None) };
    static PAGE_BUFFER: RefCell<Option<Buffer>> = const { RefCell::new(None) };
    static FONTS: RefCell<Fonts> = RefCell::new(Fonts::default());
}

pub(super) fn invalidate_layout() {
    LAYOUT.with(|cache| cache.borrow_mut().take());
}

pub(super) fn clear_resources() {
    invalidate_layout();
    MAIN_BUFFER.with(|cache| cache.borrow_mut().take());
    PAGE_BUFFER.with(|cache| cache.borrow_mut().take());
    FONTS.with(|fonts| fonts.borrow_mut().clear());
}

fn back_buffer(cache: &mut Option<Buffer>, width: i32, height: i32) -> Option<&mut Buffer> {
    if !cache.as_ref().is_some_and(|buf| buf.w == width && buf.h == height) {
        *cache = Buffer::new(width, height);
    }
    cache.as_mut()
}

fn layout_for(h: HWND, state: &State) -> Layout {
    let mut r = RECT::default();
    let _ = unsafe { GetClientRect(h, &mut r) };
    let dpi = state.dpi.max(1) as i32;
    let (width, height) = ((r.right * 96 + dpi - 1) / dpi, (r.bottom * 96 + dpi - 1) / dpi);
    LAYOUT.with(|cache| {
        let mut cache = cache.borrow_mut();
        if !cache.as_ref().is_some_and(|(dpi, layout)| *dpi == state.dpi && layout.width == width && layout.height == height) {
            *cache = Some((state.dpi, build_layout(state, width, height)));
        }
        let mut layout = cache.as_ref().unwrap().1.clone();
        layout.scroll = state.interaction.scroll.clamp(0, layout.max_scroll());
        layout
    })
}

pub(super) fn paint_transition(h: HWND) {
    // Animate the indicators only; the rows and child window positions remain fixed.
    STATE.with(|slot| {
        let state = slot.borrow();
        let layout = layout_for(h, &state);
        for row in layout.nav.iter().filter(|row| matches!(row.kind, Kind::Navigation(_, true) | Kind::Tab(true))) {
            let r = row.bounds;
            let rect = RECT {
                left: scale(r.x, state.dpi),
                top: scale(r.y, state.dpi),
                right: scale(r.right() + 1, state.dpi),
                bottom: scale(r.bottom() + 1, state.dpi),
            };
            let _ = unsafe { InvalidateRect(Some(h), Some(&rect), false) };
        }
    });
}

pub(super) fn sync_edit(h: HWND) {
    let Some(id) = inline_edit::field() else { return };
    let bounds = STATE.with(|slot| {
        let s = slot.borrow();
        let layout = layout_for(h, &s);
        let row = layout.page.iter().find(|r| r.action == Some(Action::Field(id)))?;
        let r = layout.visible(row, true);
        (r.y >= layout.viewport.y && r.bottom() <= layout.viewport.bottom()).then_some((r, s.dpi))
    });
    inline_edit::position(bounds);
}

fn paint(h: HWND, dc: HDC, area: Option<RECT>) -> Option<(Rc<Vec<NameTip>>, u32, bool)> {
    STATE.with(|slot| {
        let state = slot.borrow();
        let layout = layout_for(h, &state);
        if layout.width == 0 || layout.height == 0 {
            return None;
        }
        let width = scale(layout.width + 1, state.dpi);
        let height = scale(layout.height + 1, state.dpi);
        let damage = area.map_or(BoxRect::new(0, 0, layout.width, layout.height), |r| {
            let dpi = state.dpi.max(1) as i32;
            let x = r.left * 96 / dpi;
            let y = r.top * 96 / dpi;
            let right = (r.right * 96 + dpi - 1) / dpi;
            let bottom = (r.bottom * 96 + dpi - 1) / dpi;
            BoxRect::new(x, y, right - x, bottom - y)
        });
        MAIN_BUFFER.with(|cache| {
            FONTS.with(|fonts| {
                let mut cache = cache.borrow_mut();
                if let Some(buffer) = back_buffer(&mut cache, width, height) {
                    render(buffer, &mut fonts.borrow_mut(), &layout, &state, damage);
                    buffer.blit(dc);
                }
            })
        });
        Some((layout.name_tips, state.dpi, state.dark))
    })
}

fn position(lp: LPARAM, dpi: u32) -> POINT {
    let convert = |n: i16| i32::from(n) * 96 / dpi.max(1) as i32;
    POINT { x: convert(lp.0 as i16), y: convert((lp.0 >> 16) as i16) }
}

fn dispatch(h: HWND, action: Action) {
    match action {
        Action::Field(id) => focus_edit(h, id),
        Action::ChargeDevice(index) => toggle_charge_device(index),
        Action::Device(index) => {
            let key = STATE.with(|s| s.borrow().devices.get(index).map(|d| d.key.clone()));
            if let Some(key) = key {
                open_device(&key);
            }
        }
        Action::Command(PICK_DEVICE) => {
            let data = STATE.with(|slot| {
                let s = slot.borrow();
                let layout = layout_for(h, &s);
                let (_, bounds, _) = layout.controls().find(|&(id, _, _)| id == action)?;
                let selected = s.device_page.as_ref().and_then(|p| s.devices.iter().position(|d| d.key == p.device.key)).unwrap_or(usize::MAX);
                let (labels, keys): (Vec<_>, Vec<_>) = s.devices.iter().map(|d| (format!("{} · {}", d.name, tr(&d.via)), d.key.clone())).unzip();
                Some((bounds, selected, labels, keys, s.dpi, s.dark))
            });
            if let Some((r, selected, labels, keys, dpi, dark)) = data {
                if let Some(index) = select_popup(h, &labels, selected, r, dpi, dark) {
                    if let Some(key) = keys.get(index) {
                        open_device(key);
                    }
                }
            }
        }
        Action::Command(id) => {
            let (choice, check) = STATE.with(|s| {
                let s = s.borrow();
                let layout = layout_for(h, &s);
                let row = layout.page.iter().find(|r| r.action == Some(action));
                let choice = s.choices.get(&id).zip(row).and_then(|(choice, row)| {
                    if let Kind::Selector(_, width) = row.kind {
                        Some((choice.labels.clone(), choice.selected, layout.visible(row, true), width, s.dpi, s.dark))
                    } else {
                        None
                    }
                });
                (choice, row.is_some_and(|r| matches!(r.kind, Kind::Toggle(_))))
            });
            let code = if let Some((labels, selected, r, width, dpi, dark)) = choice {
                let Some(next) = select_popup_sized(h, &labels, selected, r, width, dpi, dark) else { return };
                STATE.with(|s| {
                    if let Some(choice) = s.borrow_mut().choices.get_mut(&id) {
                        choice.selected = next;
                    }
                });
                CBN_SELCHANGE
            } else {
                if check {
                    set_checked(id, !checked(id));
                }
                BN_CLICKED
            };
            send(h, WM_COMMAND, id as usize | ((code as usize) << 16), 0);
        }
    }
}

pub(super) fn select_popup(h: HWND, labels: &[String], selected: usize, r: BoxRect, dpi: u32, dark: bool) -> Option<usize> {
    select_popup_sized(h, labels, selected, r, gui::selector_value_width(r.w), dpi, dark)
}

fn select_popup_sized(h: HWND, labels: &[String], selected: usize, r: BoxRect, width: i32, dpi: u32, dark: bool) -> Option<usize> {
    let mut point = POINT { x: scale(r.right() - width - 3, dpi), y: scale(r.y + r.h / 2 + 17, dpi) };
    let _ = unsafe { ClientToScreen(h, &mut point) };
    crate::ui::popup_choice(h, labels, selected, point, dark)
}

fn repaint_interaction(h: HWND) {
    sync_edit(h);
    let _ = unsafe { InvalidateRect(Some(h), None, false) };
}

fn scroll(h: HWND, amount: i32) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let layout = layout_for(h, &s);
        s.interaction.scroll = (layout.scroll + amount).clamp(0, layout.max_scroll());
        s.interaction.hover = None;
    });
    repaint_interaction(h);
}

fn move_focus(h: HWND, backward: bool) {
    let action = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let layout = layout_for(h, &s);
        let controls = layout.controls().collect::<Vec<_>>();
        let current = controls.iter().position(|(id, _, _)| Some(*id) == s.interaction.focus);
        let idx = match (current, backward) {
            (Some(i), false) => (i + 1) % controls.len(),
            (Some(i), true) => (i + controls.len() - 1) % controls.len(),
            (None, false) => 0,
            (None, true) => controls.len().saturating_sub(1),
        };
        let &(id, rect, in_page) = controls.get(idx)?;
        s.interaction.focus = Some(id);
        s.interaction.show_focus = true;
        if in_page {
            reveal_control(&mut s.interaction, &layout, rect);
        }
        Some(id)
    });
    repaint_interaction(h);
    if matches!(action, Some(Action::Field(_))) {
        inline_edit::focus();
    }
}

fn reveal_control(interaction: &mut Interaction, layout: &Layout, rect: BoxRect) {
    let change = if rect.y < layout.viewport.y + 8 { rect.y - layout.viewport.y - 8 } else { (rect.bottom() - layout.viewport.bottom() + 8).max(0) };
    interaction.scroll = (layout.scroll + change).clamp(0, layout.max_scroll());
}

pub(super) fn focus_edit(h: HWND, id: i32) {
    STATE.with(|slot| {
        let mut s = slot.borrow_mut();
        let layout = layout_for(h, &s);
        if let Some((action, rect, _)) = layout.controls().find(|(action, _, _)| *action == Action::Field(id)) {
            s.interaction.focus = Some(action);
            reveal_control(&mut s.interaction, &layout, rect);
        }
    });
    repaint_interaction(h);
    inline_edit::focus();
}

pub(super) fn focus_from_edit(h: HWND, id: i32, backward: bool) {
    STATE.with(|s| s.borrow_mut().interaction.focus = Some(Action::Field(id)));
    move_focus(h, backward);
}

pub(super) fn focus_command(id: i32) {
    STATE.with(|s| s.borrow_mut().interaction.focus = Some(Action::Command(id)));
}

pub(super) fn handle(h: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    unsafe {
        match message {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let tips = paint(h, dc, Some(ps.rcPaint));
                let _ = EndPaint(h, &ps);
                if let Some((areas, dpi, dark)) = tips {
                    name_tooltip::sync(h, areas, dpi, dark);
                }
            }
            WM_PRINTCLIENT => {
                let _ = paint(h, HDC(wp.0 as *mut c_void), None);
            }
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_MOUSEMOVE => {
                let changed = STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    if !s.interaction.tracking {
                        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                        s.interaction.tracking = TrackMouseEvent(&mut t).is_ok();
                    }
                    let layout = layout_for(h, &s);
                    let point = position(lp, s.dpi);
                    if let Some((grab, thumb)) = s.interaction.scroll_grab.zip(layout.scroll_thumb()) {
                        let travel = (layout.viewport.h - thumb.h).max(1);
                        let y = (point.y - layout.viewport.y - grab).clamp(0, travel);
                        let next = y * layout.max_scroll() / travel;
                        let old = std::mem::replace(&mut s.interaction.scroll, next);
                        return old != next;
                    }
                    let next = layout.hit(point);
                    let old = std::mem::replace(&mut s.interaction.hover, next);
                    old != next
                });
                if changed {
                    repaint_interaction(h);
                }
            }
            0x02A3 => {
                // WM_MOUSELEAVE
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.interaction.tracking = false;
                    s.interaction.hover = None;
                });
                repaint_interaction(h);
            }
            WM_LBUTTONDOWN => {
                let capture = STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    let layout = layout_for(h, &s);
                    let point = position(lp, s.dpi);
                    s.interaction.show_focus = false;
                    if point.x >= layout.width - 15 && point.y >= layout.viewport.y {
                        if let Some(thumb) = layout.scroll_thumb() {
                            if point.y >= thumb.y && point.y < thumb.bottom() {
                                s.interaction.scroll_grab = Some(point.y - thumb.y);
                                return true;
                            }
                            let delta = if point.y < thumb.y {
                                -layout.viewport.h
                            } else if point.y >= thumb.bottom() {
                                layout.viewport.h
                            } else {
                                0
                            };
                            s.interaction.scroll = (layout.scroll + delta).clamp(0, layout.max_scroll());
                            return false;
                        }
                    }
                    let hit = layout.hit(point);
                    s.interaction.focus = hit;
                    s.interaction.pressed = hit;
                    hit.is_some()
                });
                let _ = SetFocus(Some(h));
                if capture {
                    SetCapture(h);
                }
                repaint_interaction(h);
            }
            WM_LBUTTONUP => {
                let action = STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.interaction.scroll_grab = None;
                    let hit = layout_for(h, &s).hit(position(lp, s.dpi));
                    s.interaction.pressed.take().filter(|a| Some(*a) == hit)
                });
                let _ = ReleaseCapture();
                repaint_interaction(h);
                if let Some(action) = action {
                    dispatch(h, action);
                }
            }
            WM_CAPTURECHANGED => {
                STATE.with(|s| {
                    let mut state = s.borrow_mut();
                    state.interaction.pressed = None;
                    state.interaction.scroll_grab = None;
                });
                repaint_interaction(h);
            }
            WM_MOUSEWHEEL => scroll(h, -(wp.0 as i32 >> 16) * 54 / 120),
            WM_KEYDOWN => match wp.0 as u16 {
                key if key == VK_TAB.0 => move_focus(h, GetKeyState(VK_SHIFT.0.into()) < 0),
                key if key == VK_DOWN.0 => move_focus(h, false),
                key if key == VK_UP.0 => move_focus(h, true),
                key if key == VK_RETURN.0 || key == VK_SPACE.0 => {
                    let action = STATE.with(|s| {
                        let mut s = s.borrow_mut();
                        s.interaction.show_focus = true;
                        let action = s.interaction.focus?;
                        layout_for(h, &s).controls().any(|(id, _, _)| id == action).then_some(action)
                    });
                    if let Some(action) = action {
                        dispatch(h, action);
                    } else {
                        move_focus(h, false);
                    }
                }
                key if key == VK_PRIOR.0 || key == VK_NEXT.0 => {
                    let height = STATE.with(|s| layout_for(h, &s.borrow()).viewport.h);
                    scroll(h, if key == VK_PRIOR.0 { -height } else { height });
                }
                key if key == VK_HOME.0 => scroll(h, -100_000),
                key if key == VK_END.0 => scroll(h, 100_000),
                _ => return None,
            },
            WM_CHAR if matches!(wp.0, 9 | 13 | 32) => {}
            WM_GETMINMAXINFO => {
                let dpi = GetDpiForWindow(h).max(96);
                let info = &mut *(lp.0 as *mut MINMAXINFO);
                let min = frame_for_client(MIN_CLIENT_WIDTH, MIN_CLIENT_HEIGHT, dpi);
                info.ptMinTrackSize = POINT { x: min.right - min.left, y: min.bottom - min.top };
            }
            WM_DPICHANGED => {
                let dpi = (wp.0 & 0xFFFF) as u32;
                STATE.with(|s| s.borrow_mut().dpi = dpi.max(1));
                clear_resources();
                inline_edit::update_font(dpi);
                let rect = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(h, None, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOZORDER | SWP_NOACTIVATE);
                repaint_interaction(h);
            }
            WM_SIZE => {
                if wp.0 != SIZE_MINIMIZED as usize {
                    super::pane::layout();
                    repaint_interaction(h);
                }
            }
            WM_SETFOCUS | WM_KILLFOCUS => repaint_interaction(h),
            _ => return None,
        }
    }
    Some(LRESULT(0))
}
