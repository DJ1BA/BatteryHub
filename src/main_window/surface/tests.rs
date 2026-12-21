use super::*;
use crate::device::{DeviceKind, DeviceStatus};
use std::path::Path;
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HGDIOBJ, SelectObject,
};

fn sample() -> State {
    let devices = [
        ("ATK N9 Ultra", "2.4 GHz receiver", DeviceKind::Headset, 90, false, ""),
        ("Rapoo VT3 Max Gen2", "2.4 GHz receiver", DeviceKind::Mouse, 76, true, ""),
        ("DualSense", "Bluetooth", DeviceKind::Gamepad, 30, false, "DSX"),
    ]
    .into_iter()
    .map(|(name, via, kind, percent, charging, source)| DeviceStatus {
        name: name.into(),
        key: name.into(),
        via: via.into(),
        kind,
        percent,
        charging,
        source: source.into(),
        ..Default::default()
    })
    .collect();
    State {
        dpi: 96,
        section: SEC_SETTINGS,
        stab: STAB_APP,
        devices,
        checks: HashSet::from([IDC_AUTOSTART, IDC_KEEP_MENU, IDC_REFRESH_ON_CHANGE, IDC_DSX, IDC_SHOW_EMPTY, IDC_MIRROR, IDC_CONN_ICONS, IDC_RULES_ENABLED]),
        disabled: HashSet::from([IDC_AUTO_CHECK, IDC_SILENT]),
        ..Default::default()
    }
}

#[test]
#[ignore = "changes the current UI language; run alone"]
fn workspace_button_labels_fit_every_bundled_language() {
    let saved = crate::i18n::current();
    let languages = ["en", "cs", "de", "es", "fr", "id", "it", "ja", "ko", "nl", "pl", "ro", "ru", "sv", "tr", "zh-CN", "zh-TW"];
    let mut failures = Vec::new();
    for locale in languages {
        crate::i18n::set_language(locale);
        for dpi in [96, 144, 192] {
            let measure = TextMeasure::new(dpi);
            let mut state = sample();
            state.dpi = dpi;
            state.advanced_open = true;
            state.appearance_open = true;
            state.devices[0].hw = Some(crate::drivers::atk_serial::N9_ULTRA_RECEIVER);
            let mut check = |state: &State, view: &str| {
                for width in [620, 740, 1060] {
                    let layout = build_layout(state, width, 460);
                    for row in layout.nav.iter().chain(layout.page.iter()) {
                        if let Kind::Selector(value, value_width) = &row.kind
                            && matches!(row.action, Some(Action::Command(IDC_WIDGET_SIZE | IDC_WIDGET_SPACING)))
                        {
                            let text_width = value_width - 29;
                            if measure.width(value, Text::Body) > text_width {
                                failures.push(format!("{locale}/{dpi}/{width}/{view}: {value:?} in {text_width} px"));
                            }
                        }
                        let role = match row.kind {
                            Kind::Button(_) | Kind::Tab(true) => Text::Strong,
                            Kind::Tab(false) => Text::Body,
                            _ => continue,
                        };
                        let text = row.bounds.inset(8, 3);
                        if row.bounds.right() > width
                            || text.w < measure.longest_word(&row.title, role)
                            || text.h < measure.height(&row.title, role, text.w)
                        {
                            failures.push(format!("{locale}/{dpi}/{width}/{view}: {:?} in {} × {}", row.title, row.bounds.w, row.bounds.h));
                        }
                    }
                }
            };
            for stab in [STAB_APP, STAB_WIDGET] {
                state.stab = stab;
                check(&state, "settings");
            }
            for (id, value) in [(IDC_WIDGET_SIZE, "150%"), (IDC_WIDGET_SPACING, "40 px")] {
                state.choices.insert(id, Choice { labels: vec![trf("Custom ({value})", &[("value", value)])], selected: 0 });
            }
            for setting in [widget_custom::Setting::Size, widget_custom::Setting::Spacing] {
                state.widget_custom = Some(setting);
                check(&state, "custom widget setting");
            }
            state.widget_custom = None;
            for section in [SEC_HELP, SEC_UPDATE, SEC_RULES] {
                state.section = section;
                check(&state, "sidebar");
            }
            state.charge_rule_tab = true;
            check(&state, "charging rule");
            state.section = SEC_OVERVIEW;
            for device in state.devices.clone() {
                for tab in [device_page::Tab::Charge, device_page::Tab::History, device_page::Tab::Sound, device_page::Tab::Diagnostics, device_page::Tab::Parameters] {
                    let mut page = device_page::DevicePage::new(device.clone(), false);
                    page.tab = tab;
                    state.device_page = Some(page);
                    check(&state, "device");
                }
            }
            state.pane_title = Some("Connection report".into());
            check(&state, "embedded pane");
        }
    }
    crate::i18n::set_language(&saved);
    failures.dedup();
    assert!(failures.is_empty(), "Clipped workspace captions:\n{}", failures.join("\n"));
}

#[test]
fn charge_rule_keeps_both_timers_and_device_selection_in_the_workspace() {
    let mut state = sample();
    state.section = SEC_RULES;
    state.charge_rule_tab = true;
    state.disabled.insert(IDC_CHARGE_RULE_ENABLED);
    state.text.insert(IDC_CHARGE_RULE_HIBERNATE_NOTE, "Hibernation is off or unavailable in Windows. The timer is saved for when it is available.".into());
    let layout = build_layout(&state, 620, 386);
    for id in [TAB_PRESET_RULES, TAB_CHARGE_RULE, IDC_CHARGE_RULE_SLEEP, IDC_CHARGE_RULE_HIBERNATE] {
        assert!(layout.controls().any(|(action, bounds, _)| action == Action::Command(id) && bounds.right() <= 620));
    }
    assert!(!layout.controls().any(|(action, _, _)| action == Action::Command(IDC_CHARGE_RULE_ENABLED)));
    assert!(layout.page.iter().any(|row| row.title.starts_with("Hibernation is off")));
}

#[test]
fn charge_rule_lists_independent_switches_and_keeps_percent_only_devices_selectable() {
    let mut state = sample();
    state.section = SEC_RULES;
    state.charge_rule_tab = true;
    state.devices[0].charge_reported = true;
    state.devices[1].charging = true;
    state.devices[1].percent = -1;
    state.devices[1].usb_charge_power = Some(true);
    let rule = crate::charge_sleep::Rule {
        enabled: true,
        devices: state.devices[..2].iter().map(|d| d.key.clone()).collect(),
        ..Default::default()
    };
    state.charge_rule_devices = charge_device_rows(&state.devices, &rule);
    let layout = build_layout(&state, 620, 386);
    let rows: Vec<_> = layout.page.iter().filter(|row| matches!(row.action, Some(Action::ChargeDevice(_)))).collect();
    assert_eq!(rows.len(), 3);
    assert!(rows[..2].iter().all(|row| row.enabled && matches!(row.kind, Kind::Toggle(true))));
    assert!(rows[1].title.ends_with(&tr("charging")));
    // The percent-only DualSense (DSX) stays selectable; the note explains the wait for a status.
    assert!(rows[2].enabled && matches!(rows[2].kind, Kind::Toggle(false)));
    assert!(rows[2].title.ends_with(&tr("Charging status unavailable")));
    assert!(layout.controls().any(|(action, _, _)| action == Action::ChargeDevice(2)));
    assert!(layout.controls().any(|(action, _, _)| action == Action::Command(IDC_CHARGE_RULE_ENABLED)));
}

#[test]
fn charge_rule_master_switch_stays_available_with_an_empty_selection() {
    let mut state = sample();
    state.section = SEC_RULES;
    state.charge_rule_tab = true;
    // An enabled rule with no selected device: the master switch is still offered, and the status
    // asks for a choice rather than applying timers.
    let rule = crate::charge_sleep::Rule { enabled: true, devices: Default::default(), ..Default::default() };
    state.charge_rule_devices = charge_device_rows(&state.devices, &rule);
    state.text.insert(IDC_CHARGE_RULE_STATUS, tr("Select one or more devices."));
    let layout = build_layout(&state, 620, 386);
    assert!(layout.controls().any(|(action, _, _)| action == Action::Command(IDC_CHARGE_RULE_ENABLED)));
    assert!(layout.page.iter().any(|row| row.title == tr("Select one or more devices.")));
    // Every real device row can still be checked.
    let rows: Vec<_> = layout.page.iter().filter(|row| matches!(row.action, Some(Action::ChargeDevice(_)))).collect();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.enabled));
}

#[test]
fn charge_rule_compact_window_keeps_master_switch_and_rows_reachable() {
    let mut state = sample();
    state.section = SEC_RULES;
    state.charge_rule_tab = true;
    state.devices[2].charge_reported = false; // percent-only DualSense
    let rule = crate::charge_sleep::Rule { enabled: true, devices: Default::default(), ..Default::default() };
    state.charge_rule_devices = charge_device_rows(&state.devices, &rule);
    // A narrow, short workspace: the master switch and the device toggles stay within the width.
    let layout = build_layout(&state, 480, 360);
    for (action, bounds, _) in layout.controls() {
        if matches!(action, Action::Command(IDC_CHARGE_RULE_ENABLED) | Action::ChargeDevice(_)) {
            assert!(bounds.right() <= 480, "charging control clipped at {} px", bounds.right());
        }
    }
    assert!(layout.controls().any(|(action, _, _)| action == Action::Command(IDC_CHARGE_RULE_ENABLED)));
    assert!(layout.controls().any(|(action, _, _)| action == Action::ChargeDevice(2)));
}

/// One physical DualSense under its two real source keys (DSX by MAC, HID by path hash).
fn dualsense_pair() -> (DeviceStatus, DeviceStatus) {
    let id = crate::ps_id::id_of(0x0CE6, "58:10:31:BF:FC:ED").unwrap();
    let dsx = DeviceStatus {
        key: "ps:dsx:581031bffced".into(),
        name: "DualSense".into(),
        kind: DeviceKind::Gamepad,
        via: "Bluetooth".into(),
        source: "DSX".into(),
        percent: 30,
        connected: true,
        verified_id: Some(id.clone()),
        ..Default::default()
    };
    let hid = DeviceStatus {
        key: format!("ps:0ce6:{}", crate::util::fnv1a(r"\\?\hid#vid_054c&pid_0ce6&mi_03#aaa#{guid}")),
        name: "DualSense".into(),
        kind: DeviceKind::Gamepad,
        via: "USB cable".into(),
        percent: 30,
        charging: true,
        charge_reported: true,
        connected: true,
        verified_id: Some(id),
        ..Default::default()
    };
    (dsx, hid)
}

#[test]
fn charge_rule_marks_the_same_controller_across_sources_without_a_stale_row() {
    let (dsx, hid) = dualsense_pair();
    // Saved on the DSX key while only the HID row is live: the HID row is checked and no
    // second offline row appears for the same controller.
    let rule = crate::charge_sleep::Rule { enabled: true, devices: [dsx.key.clone()].into(), ..Default::default() };
    let rows = charge_device_rows(&[hid.clone()], &rule);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, hid.key);
    assert!(rows[0].checked);
    // Both equivalent keys saved: still one checked row, no offline duplicate.
    let rule = crate::charge_sleep::Rule { enabled: true, devices: [dsx.key.clone(), hid.key.clone()].into(), ..Default::default() };
    let rows = charge_device_rows(&[hid.clone()], &rule);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].checked);
    // The other direction needs the persisted identity of the HID key (cold start, DSX only).
    let ids = vec![(hid.key.clone(), hid.verified_id.clone().unwrap())];
    let rule = crate::charge_sleep::Rule { enabled: true, devices: [hid.key.clone()].into(), ..Default::default() };
    let merged = HashMap::new();
    let checked = rule.devices.iter().any(|s| crate::charge_sleep::matches_device(&merged, &[dsx.clone()], &ids, &dsx.key, s));
    assert!(checked);
    let offline: Vec<_> = rule.devices.iter().filter(|key| !crate::charge_sleep::matches_device(&merged, &[dsx.clone()], &ids, &dsx.key, key)).collect();
    assert!(offline.is_empty());
    // Without proof the old HID key stays a separate offline row; the DSX row is not checked.
    let rows = charge_device_rows(&[dsx.clone()], &rule);
    assert_eq!(rows.len(), 2);
    assert!(!rows[0].checked);
    assert_eq!(rows[1].key, hid.key);
    assert!(rows[1].checked);
}

#[test]
fn unchecking_a_dualsense_row_removes_every_equivalent_saved_key() {
    let (dsx, hid) = dualsense_pair();
    let merged = HashMap::new();
    let devices: std::collections::BTreeSet<String> = [dsx.key.clone(), hid.key.clone(), "rapoo:1417".into()].into();
    // Unchecking the live HID row removes both of its keys, keeps the unrelated device.
    let remove = charge_selection_of(&[hid.clone()], &merged, &[], &devices, &hid.key);
    assert_eq!(remove.len(), 2);
    assert!(remove.contains(&dsx.key) && remove.contains(&hid.key));
    // Unchecking the DSX row does the same.
    let remove = charge_selection_of(&[hid.clone()], &merged, &[], &devices, &dsx.key);
    assert_eq!(remove.len(), 2);
    // Offline equivalence through the persisted identity (no live row at all).
    let ids = vec![(hid.key.clone(), hid.verified_id.clone().unwrap())];
    let remove = charge_selection_of(&[], &merged, &ids, &devices, &dsx.key);
    assert_eq!(remove.len(), 2);
    // An old HID key with no proven link removes only itself.
    let old: std::collections::BTreeSet<String> = ["ps:0ce6:999".into(), dsx.key.clone()].into();
    let remove = charge_selection_of(&[], &merged, &[], &old, "ps:0ce6:999");
    assert_eq!(remove, vec!["ps:0ce6:999".to_string()]);
}

#[test]
fn reused_dualsense_row_keeps_both_choices_and_allows_removing_the_offline_one() {
    let (_, a) = dualsense_pair();
    let mut b = a.clone();
    b.verified_id = crate::ps_id::id_of(0x0CE6, "02:11:22:33:44:56");
    let a_selection = crate::charge_sleep::selection_key(&a);
    let b_selection = crate::charge_sleep::selection_key(&b);
    let mut rule = crate::charge_sleep::Rule { enabled: true, devices: [a_selection.clone()].into(), ..Default::default() };
    let live = [b];
    let rows = charge_device_rows(&live, &rule);
    assert_eq!(rows.len(), 2);
    assert!(!rows[0].checked && !rows[0].offline);
    assert!(rows[1].checked && rows[1].offline);

    let merged = HashMap::new();
    toggle_charge_selection(&rows[0], &live, &merged, &[], &mut rule);
    assert_eq!(rule.devices, [a_selection, b_selection.clone()].into());

    let rows = charge_device_rows(&live, &rule);
    assert!(rows[0].checked && !rows[0].offline);
    toggle_charge_selection(&rows[1], &live, &merged, &[], &mut rule);
    assert_eq!(rule.devices, [b_selection].into());
    assert!(rule.enabled);
}

#[test]
fn clipping_keeps_hidden_page_controls_out_of_hit_testing() {
    let mut state = sample();
    let layout = build_layout(&state, 600, 386);
    let (_, advanced, _) = layout.controls().find(|&(action, _, _)| action == Action::Command(IDC_ADVANCED)).unwrap();
    let point = POINT { x: advanced.x + 10, y: advanced.y + 10 };
    assert!(!layout.viewport.contains(point));
    assert!(layout.hit(point).is_none());
    state.interaction.scroll = layout.max_scroll();
    let scrolled = build_layout(&state, 600, 386);
    let (_, advanced, _) = scrolled.controls().find(|&(action, _, _)| action == Action::Command(IDC_ADVANCED)).unwrap();
    assert!(scrolled.hit(POINT { x: advanced.x + 10, y: advanced.y + 10 }) == Some(Action::Command(IDC_ADVANCED)));
}

#[test]
fn taskbar_only_appearance_is_restored_after_switching_from_notification_icons() {
    let mut state = sample();
    state.stab = STAB_WIDGET;
    state.appearance_open = true;
    state.choices.insert(IDC_WIDGET_MODE, Choice { selected: 1, labels: vec!["Widget".into(), "Icons".into()] });
    let shows = |state: &State, action| build_layout(state, 840, 620).controls().any(|(id, _, _)| id == Action::Command(action));
    assert!(!shows(&state, IDC_RING));
    state.choices.get_mut(&IDC_WIDGET_MODE).unwrap().selected = 0;
    assert!(shows(&state, IDC_RING));
    assert!(shows(&state, IDC_PLACEMENT));
}

#[test]
fn widget_layout_settings_are_visible_without_expanding_appearance() {
    let mut state = sample();
    state.stab = STAB_WIDGET;
    for (id, label) in [(IDC_WIDGET_SIZE, "Normal (100%)"), (IDC_WIDGET_SPACING, "Normal spacing")] {
        state.choices.insert(id, Choice { selected: 0, labels: vec![label.into()] });
    }
    state.choices.insert(IDC_WIDGET_MODE, Choice { selected: 0, labels: vec!["Widget".into(), "Icons".into()] });
    let show = |state: &State, action| build_layout(state, 704, 396).controls().any(|(id, _, _)| id == Action::Command(action));
    assert!(show(&state, IDC_WIDGET_SIZE) && show(&state, IDC_WIDGET_SPACING));
    state.choices.get_mut(&IDC_WIDGET_MODE).unwrap().selected = 1;
    assert!(!show(&state, IDC_WIDGET_SIZE) && !show(&state, IDC_WIDGET_SPACING));
}

#[test]
fn custom_widget_value_is_inline_and_reachable_in_the_compact_window() {
    let mut state = sample();
    state.stab = STAB_WIDGET;
    for setting in [widget_custom::Setting::Size, widget_custom::Setting::Spacing] {
        state.widget_custom = Some(setting);
        let layout = build_layout(&state, 620, 386);
        assert_eq!(layout.controls().filter(|(action, _, _)| matches!(action, Action::Field(_))).count(), 1);
        let (field, rect, _) = layout.controls().find(|(action, _, _)| matches!(action, Action::Field(_))).unwrap();
        assert!(rect.right() < layout.width);
        let mut interaction = Interaction::default();
        reveal_control(&mut interaction, &layout, rect);
        state.interaction.scroll = interaction.scroll;
        let revealed = build_layout(&state, 620, 386);
        let input = revealed.controls().find(|(action, _, _)| *action == field).unwrap().1;
        assert!(input.y >= revealed.viewport.y && input.bottom() <= revealed.viewport.bottom());
        for id in [widget_custom::SAVE, widget_custom::CANCEL] {
            assert!(revealed.controls().any(|(action, _, _)| action == Action::Command(id)));
        }
    }
    state.choices.insert(IDC_WIDGET_MODE, Choice { labels: vec!["Widget".into(), "Icons".into()], selected: 1 });
    assert!(!build_layout(&state, 620, 386).controls().any(|(action, _, _)| matches!(action, Action::Field(_))));
}

#[test]
fn settings_pane_is_a_child_and_back_restores_the_parent_page() {
    let owner = preview_window();
    send(owner, WM_COMMAND, SEC_SETTINGS as usize, 0);
    let mut child = HWND::default();
    open_responsive_pane(
        "Panel".into(),
        |_, _| 900,
        None,
        |viewport| {
            child = unsafe {
                CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WS_CHILD | WS_VISIBLE, 0, 0, 0, 0, Some(viewport), None, None, None).unwrap()
            };
            Some(child)
        },
    );
    unsafe {
        assert!(IsChild(owner, child).as_bool());
        let viewport = GetParent(child).unwrap();
        send(viewport, WM_VSCROLL, SB_BOTTOM.0 as usize, 0);
        assert!(GetScrollPos(viewport, SB_VERT) > 0);
        assert_eq!(GetAncestor(child, GA_ROOT), owner);
        send(owner, WM_COMMAND, IDC_BACK as usize, 0);
        assert!(!IsWindow(Some(child)).as_bool());
        assert!(IsWindow(Some(owner)).as_bool());
        assert_eq!(STATE.with(|s| s.borrow().section), SEC_SETTINGS);
        DestroyWindow(owner).unwrap();
    }
}

#[test]
fn device_workspace_keeps_selection_across_navigation_and_reordering() {
    let owner = preview_window();
    let mut devices = sample().devices;
    set_devices(devices.clone());
    open_device(&devices[1].key);
    let selected = devices[1].key.clone();
    let current = || {
        STATE.with(|slot| {
            let s = slot.borrow();
            let device = &s.device_page.as_ref().unwrap().device;
            (device.key.clone(), device.connected)
        })
    };
    send(owner, WM_COMMAND, SEC_SETTINGS as usize, 0);
    devices.swap(0, 1);
    devices[0].connected = true;
    set_devices(devices.clone());
    send(owner, WM_COMMAND, SEC_OVERVIEW as usize, 0);
    assert_eq!(current(), (selected.clone(), true));
    set_devices(devices.into_iter().skip(1).collect());
    assert_eq!(current(), (selected, false));
    unsafe { DestroyWindow(owner).unwrap() };
}

#[test]
fn compact_layout_offers_device_picker_and_wide_layout_has_a_rail() {
    let mut state = sample();
    state.section = SEC_OVERVIEW;
    state.device_page = Some(device_page::DevicePage::new(state.devices[1].clone(), false));
    let compact = build_layout(&state, 775, 400);
    let wide = build_layout(&state, 1120, 660);
    assert!(!compact.rail && wide.rail);
    assert!(compact.controls().any(|(a, r, _)| a == Action::Command(PICK_DEVICE) && r.bottom() < compact.viewport.y));
    assert!(wide.controls().any(|(a, r, _)| a == Action::Device(1) && r.right() < wide.viewport.x));
    assert!(wide.viewport.w > 550 && compact.viewport.w > 550);
}

#[test]
fn docked_editors_can_keep_their_draft_and_scroll_without_remeasuring() {
    use std::cell::Cell;
    thread_local! { static ALLOW_LEAVE: Cell<bool> = const { Cell::new(false) }; }
    let h = preview_window();
    let devices = sample().devices;
    set_devices(devices.clone());
    assert!(show_device_sound(devices[0].clone()));
    let measurements = Rc::new(Cell::new(0));
    let count = Rc::clone(&measurements);
    let mut child = HWND::default();
    open_workspace_pane(
        "Editor".into(),
        move |_, _| {
            count.set(count.get() + 1);
            1000
        },
        Some(|| ALLOW_LEAVE.get()),
        |viewport| {
            child = unsafe {
                CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WS_CHILD | WS_VISIBLE, 0, 0, 0, 0, Some(viewport), None, None, None).unwrap()
            };
            Some(child)
        },
    );
    let measured = measurements.get();
    unsafe {
        let viewport = GetParent(child).unwrap();
        send(viewport, WM_VSCROLL, SB_BOTTOM.0 as usize, 0);
        assert!(GetScrollPos(viewport, SB_VERT) > 0);
    }
    assert!(measured > 0);
    assert_eq!(measurements.get(), measured);
    send(h, WM_COMMAND, SEC_RULES as usize, 0);
    assert!(unsafe { IsWindow(Some(child)).as_bool() });
    assert_eq!(STATE.with(|s| s.borrow().section), SEC_OVERVIEW);
    ALLOW_LEAVE.set(true);
    send(h, WM_COMMAND, SEC_RULES as usize, 0);
    assert!(!unsafe { IsWindow(Some(child)).as_bool() });
    assert_eq!(STATE.with(|s| s.borrow().section), SEC_RULES);
    unsafe { DestroyWindow(h).unwrap() };
}

#[test]
fn cached_layout_survives_input_and_transition_stops_after_the_last_frame() {
    let h = preview_window();
    let before = STATE.with(|s| layout_for(h, &s.borrow()));
    send(h, WM_KEYDOWN, VK_TAB.0.into(), 0);
    let after = STATE.with(|s| layout_for(h, &s.borrow()));
    assert!(Rc::ptr_eq(&before.nav, &after.nav));
    assert!(Rc::ptr_eq(&before.page, &after.page));
    STATE.with(|s| s.borrow_mut().transition_start = Some(std::time::Instant::now() - std::time::Duration::from_secs(1)));
    send(h, WM_TIMER, TRANSITION_TIMER, 0);
    assert!(STATE.with(|s| s.borrow().transition_start.is_none()));
    unsafe { DestroyWindow(h).unwrap() };
}

#[test]
fn focused_controls_have_an_inset_mark_and_a_borderless_edge() {
    let h = preview_window();
    unsafe {
        let _ = SetFocus(Some(h));
    }
    assert_eq!(unsafe { GetFocus() }, h);
    let bounds = BoxRect::new(4, 4, 156, 36);
    let action = Some(Action::Command(SEC_OVERVIEW));
    for dark in [true, false] {
        let c = gui::Theme::workspace(dark);
        let mut state = State { wnd: h, dpi: 96, dark, ..Default::default() };
        state.interaction.focus = action;
        state.interaction.show_focus = true;
        let mut buffer = Buffer::new(170, 45).unwrap();
        let mut fonts = Fonts::default();
        for (kind, fill, mark) in [
            (Kind::Navigation(crate::ui::glyph::DASHBOARD_MDL2, true), c.selected, c.accent),
            (Kind::Tab(true), c.selected, c.accent),
            (Kind::Button(false), c.button, c.accent),
            (Kind::Button(true), c.accent, c.on_accent),
        ] {
            let row = Row { bounds, title: String::new(), kind, action, enabled: true };
            buffer.clear(c.bg);
            paint_row(&mut Painter::new(&mut buffer, &mut fonts, 96, dark), &row, bounds, &state);
            let pixels = buffer.px();
            let at = |x, y| pixels[(y * 170 + x) as usize] & 0x00ff_ffff;
            let rgb = |color: windows::Win32::Foundation::COLORREF| color.0.swap_bytes() >> 8;
            assert_eq!(at(bounds.x + bounds.w / 2, bounds.y), rgb(fill));
            assert_eq!(at(bounds.right() - 5, bounds.y + bounds.h / 2), rgb(mark));
        }
    }
    send(h, WM_KEYDOWN, VK_TAB.0.into(), 0);
    assert!(STATE.with(|s| s.borrow().interaction.show_focus));
    send(h, WM_LBUTTONDOWN, 0, 0);
    assert!(!STATE.with(|s| s.borrow().interaction.show_focus));
    unsafe { DestroyWindow(h).unwrap() };
}

#[test]
fn clipped_device_names_are_the_only_native_hover_targets() {
    let owner = preview_window();
    let mut state = sample();
    state.section = SEC_OVERVIEW;
    state.devices[1].name = "Rapoo VT3 Max Gen2 — профиль для работы и игр на этом компьютере".repeat(2);
    state.device_page = Some(device_page::DevicePage::new(state.devices[1].clone(), false));
    let wide = build_layout(&state, 1060, 620);
    assert!(wide.rail);
    assert_eq!(wide.name_tips.len(), 1);
    let nameline = wide.nav.iter().find(|row| matches!(row.kind, Kind::Device(1))).unwrap();
    assert!(wide.name_tips[0].bounds == device_name_bounds(nameline.bounds));
    assert_eq!(wide.name_tips[0].text, state.devices[1].name);
    name_tooltip::sync(owner, wide.name_tips, state.dpi, state.dark);
    assert_eq!(name_tooltip::tool_count(), 1);
    assert_eq!(name_tooltip::registered_text(owner, 1), state.devices[1].name);

    state.dpi = 144;
    let narrow = build_layout(&state, 800, 620);
    assert!(!narrow.rail);
    assert_eq!(narrow.name_tips.len(), 1);
    assert_eq!(narrow.name_tips[0].text, state.devices[1].name);
    name_tooltip::sync(owner, narrow.name_tips, state.dpi, state.dark);
    assert_eq!(name_tooltip::tool_count(), 1);

    state.section = SEC_SETTINGS;
    let other = build_layout(&state, 800, 620);
    assert_eq!(other.nav_width, narrow.nav_width);
    name_tooltip::sync(owner, other.name_tips, state.dpi, state.dark);
    assert_eq!(name_tooltip::tool_count(), 0);
    unsafe { DestroyWindow(owner).unwrap() };
}

#[test]
fn short_actions_and_forms_do_not_stretch_when_the_window_grows() {
    let mut state = sample();
    state.section = SEC_OVERVIEW;
    let device = state.devices[0].clone();
    state.device_page = Some(device_page::DevicePage::new(device, false));
    let small = build_layout(&state, 960, 620);
    let large = build_layout(&state, 1600, 840);
    let button = |layout: &Layout| layout.controls().find(|&(id, _, _)| id == Action::Command(IDC_REFRESH)).unwrap().1;
    let panel_width = |layout: &Layout| layout.page.iter().find(|row| matches!(row.kind, Kind::Card)).unwrap().bounds.w;
    assert!(button(&small).w < 205);
    assert_eq!(button(&small).w, button(&large).w);
    assert_eq!(panel_width(&small), panel_width(&large));
    assert_eq!(small.nav_width, large.nav_width);

    state.section = SEC_SETTINGS;
    let settings = build_layout(&state, 1600, 840);
    assert_eq!(large.nav_width, settings.nav_width);
    assert!(panel_width(&settings) <= SETTINGS_FORM_WIDTH);
}

// Manually run with `cargo test --release --lib capture_visual_matrix -- --ignored`.
// Uses the production GDI renderer without reading or changing the owner's settings.
#[test]
#[ignore = "writes visual QA frames to target/main-window-preview"]
fn capture_visual_matrix() {
    let output = Path::new("target/main-window-preview");
    std::fs::create_dir_all(output).unwrap();
    let window = preview_window();
    for (lang, dpi) in [("ru", 96), ("en", 96), ("de", 144), ("ja", 144)] {
        crate::i18n::set_language(lang);
        for dark in [true, false] {
            let mut state = sample();
            state.wnd = window;
            state.dark = dark;
            state.dpi = dpi;
            state.text.insert(IDC_RULES_ACTIVE, trf("Active rule: {name}", &[("name", "Rainbow Six Siege")]));
            state.text.insert(IDC_CUR_VERSION, crate::install::version_label());
            state.text.insert(IDC_SOURCE, tr("Local file"));
            state.text.insert(IDC_UPDATE_NOTE, tr("Automatic check and silent install are unavailable for local packages."));
            state.text.insert(IDC_ABOUT, format!("BatteryHub {} · GPL-3.0-or-later · ferloom / krisgfx9", crate::install::VERSION));
            for (id, value) in [
                (IDC_THEME, tr(if dark { "Dark" } else { "Light" })),
                (IDC_LANGUAGE, native_name(lang)),
                (IDC_INTERVAL, trf("{n} min", &[("n", "5")])),
                (IDC_WIDGET_MODE, tr("Taskbar widget")),
            ] {
                state.choices.insert(id, Choice { selected: 0, labels: vec![value] });
            }
            for (name, section, tab, expanded, scroll) in [
                ("overview", SEC_OVERVIEW, STAB_APP, false, 0),
                ("rules", SEC_RULES, STAB_APP, false, 0),
                ("application", SEC_SETTINGS, STAB_APP, false, 0),
                ("application-more", SEC_SETTINGS, STAB_APP, true, 490),
                ("widget", SEC_SETTINGS, STAB_WIDGET, false, 0),
                ("widget-appearance", SEC_SETTINGS, STAB_WIDGET, true, 385),
                ("help", SEC_HELP, STAB_APP, false, 0),
                ("update", SEC_UPDATE, STAB_APP, false, 0),
            ] {
                state.section = section;
                state.device_page = (section == SEC_OVERVIEW).then(|| {
                    let mut headset = state.devices[0].clone();
                    headset.connected = true;
                    headset.hw = Some(crate::drivers::atk_serial::N9_ULTRA_RECEIVER);
                    device_page::DevicePage::new(headset, false)
                });
                state.stab = tab;
                state.appearance_open = expanded;
                state.advanced_open = expanded;
                state.about_open = expanded;
                state.interaction.scroll = scroll;
                let file = output.join(format!("{lang}-{dpi}-{}-{name}.bmp", if dark { "dark" } else { "light" }));
                capture(&state, &file);
            }
        }
    }
    let mut state = sample();
    state.section = SEC_OVERVIEW;
    state.wnd = window;
    crate::i18n::set_language("ru");
    for dark in [true, false] {
        state.dark = dark;
        for (index, parameters, name) in [(0, false, "headset"), (1, true, "mouse"), (2, false, "controller")] {
            let mut device = state.devices[index].clone();
            device.connected = true;
            device.measured_at = Some(crate::history::now_secs().saturating_sub(30));
            if index == 0 {
                device.hw = Some(crate::drivers::atk_serial::N9_ULTRA_RECEIVER);
            }
            if index == 2 {
                device.percent = 12;
                device.measurement_held = true;
                device.measured_at = Some(crate::history::now_secs().saturating_sub(300));
            }
            state.devices[index] = device.clone();
            state.device_page = Some(device_page::DevicePage::new(device, parameters));
            state.choices.insert(device_page::THRESHOLD, Choice { labels: vec!["15%".into()], selected: 0 });
            state.choices.insert(device_page::POINTER_SPEED, Choice { labels: vec!["10".into()], selected: 0 });
            state.choices.insert(device_page::PRIMARY_BUTTON, Choice { labels: vec!["Левая".into()], selected: 0 });
            let theme = if dark { "dark" } else { "light" };
            capture(&state, &output.join(format!("device-{name}-{theme}.bmp")));
            if index != 1 {
                state.device_page.as_mut().unwrap().tab = device_page::Tab::Diagnostics;
                capture(&state, &output.join(format!("device-{name}-diagnostics-{theme}.bmp")));
            }
            if index == 2 {
                capture(&state, &output.join(format!("device-controller-compact-{theme}.bmp")));
            }
        }
    }
    let _ = unsafe { DestroyWindow(window) };
}

fn preview_window() -> HWND {
    let instance = unsafe { GetModuleHandleW(None) }.unwrap();
    let class = w!("BatteryHub.VisualTest");
    let wc = WNDCLASSW { hInstance: instance.into(), lpszClassName: class, lpfnWndProc: Some(proc_), ..Default::default() };
    unsafe {
        RegisterClassW(&wc);
        CreateWindowExW(WINDOW_EX_STYLE(0), class, w!(""), WS_POPUP, 0, 0, 840, 660, None, None, Some(instance.into()), None).unwrap()
    }
}

fn native_name(locale: &str) -> String {
    crate::i18n::available().into_iter().find(|(code, _)| code == locale).unwrap().1
}

fn capture(state: &State, path: &Path) {
    let (width, height) =
        if path.to_string_lossy().contains("overview-wide") { (960, DEFAULT_CLIENT_HEIGHT) } else { (DEFAULT_CLIENT_WIDTH, DEFAULT_CLIENT_HEIGHT) };
    let (px, py) = (scale(width, state.dpi), scale(height, state.dpi));
    let header =
        BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: px, biHeight: -py, biPlanes: 1, biBitCount: 32, ..Default::default() };
    let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
    unsafe {
        let dc = CreateCompatibleDC(None);
        let mut pixels = std::ptr::null_mut();
        let bitmap: HBITMAP = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0).unwrap();
        let previous = SelectObject(dc, HGDIOBJ(bitmap.0));
        let window = state.wnd;
        // The real window procedure receives paint and input messages even before activation.
        SetWindowPos(window, None, 0, 0, px, py, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE).unwrap();
        let layout = build_layout(state, width, height);
        STATE.with(|slot| {
            let mut s = slot.borrow_mut();
            s.dpi = state.dpi;
            s.dark = state.dark;
            s.section = state.section;
            s.stab = state.stab;
            s.appearance_open = state.appearance_open;
            s.advanced_open = state.advanced_open;
            s.about_open = state.about_open;
            s.devices.clone_from(&state.devices);
            s.device_page = state.device_page.clone();
            s.text.clone_from(&state.text);
            s.checks.clone_from(&state.checks);
            s.disabled.clone_from(&state.disabled);
            s.choices = state.choices.iter().map(|(id, choice)| (*id, Choice { labels: choice.labels.clone(), selected: choice.selected })).collect();
            s.interaction.scroll = state.interaction.scroll;
            s.interaction.focus = None;
        });
        invalidate_layout();
        // Unlike Tab, Down always advances, even if Shift is held on the desktop.
        send(window, WM_KEYDOWN, VK_DOWN.0.into(), 0);
        let focus = layout.controls().next().unwrap().0;
        assert!(STATE.with(|s| s.borrow().interaction.focus == Some(focus)));
        send(window, WM_PRINTCLIENT, dc.0 as usize, 0);
        let nav = crate::gui::Theme::workspace(state.dark).nav;
        assert_eq!(*(pixels as *const u32) & 0x00ff_ffff, nav.0.swap_bytes() >> 8, "client background painted before activation");
        let byte_count = (px * py * 4) as usize;
        let mut bmp = Vec::with_capacity(54 + byte_count);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&((54 + byte_count) as u32).to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(std::slice::from_raw_parts((&header as *const BITMAPINFOHEADER).cast::<u8>(), 40));
        bmp.extend_from_slice(std::slice::from_raw_parts(pixels.cast(), byte_count));
        SelectObject(dc, previous);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(dc);
        std::fs::write(path, bmp).unwrap();
    }
}
