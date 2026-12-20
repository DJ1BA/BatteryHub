# BatteryHub changelog

[Русский](CHANGELOG.md) · English

BatteryHub’s version history starts at 1.0.0. Earlier local builds are documented below. Each public release offers its matching installer and source archive.

## v1.2.1 · December 20, 2026

- Reliability: a repeated BLE read no longer subtracts from the clock directly (safe right after Windows boots); a short HID reply from the Razer BlackShark V2 Pro (PS) is skipped without ending the search for the right answer; after an Explorer restart BatteryHub releases its own notification-area icons and restores them through the existing paths.
- New devices: WLmouse Beast X 4K (receiver 36A7:A887 and cable 36A7:A888 share the existing A887 key; level and charging flag checked by the fix's author upstream) and Thunderobot ML903 NearLink (369B:0024, level only; no charging flag is claimed, so Quick sleep is never started). The ML903 support is ported from upstream's Rust driver without hardware verification.
- After a missed Thunderobot reply, the widget keeps the last level and measurement time while the receiver is plugged in, up to 30 minutes. WLmouse tries the legacy HID feature report if the new battery channel does not answer.
- Time left: newer discharge sessions weigh more (half as much a week after they ended); an early estimate now needs a 2-percentage-point change over half an hour. The history format and charts are unchanged.

## v1.2.0 · December 18, 2026

- Logitech devices over Bluetooth no longer appear twice when a HID++ read misses an answer: Windows' level is shown under the device's existing key, keeping history and rules. Two physical devices with the same name stay separate (by their Windows container id).
- The Logitech C534 receiver gets one extra wake ping per receiver per poll, only after a timed-out wait; explicit receiver errors are never retried.
- New devices: Rapoo on the 24AE:1214 receiver (13-byte status report), Logitech G325 LIGHTSPEED (046D:0B21) and GameSir G7 Pro 8K on the 3537:10B8 receiver. The 1214 and 10B8 support is ported from upstream without hardware verification.
- After sign-in, resume and device arrivals BatteryHub re-polls on a bounded schedule (3/7/15 s after sign-in; 3/5/10/15 s after resume and arrivals) until the expected devices report a level. The retries never postpone the Quick sleep rule's Windows timer restore: after wake it continues only on a confirmed fresh charge below 100%.
- The **Diagnostics** tab can copy a known hardware model, connection and reading availability. For devices with an unverified model it shows the device type.
- GameSir 3537:10B8 can fall back to a valid Windows capacity reading or show a connected controller with unavailable battery data when the vendor query times out.

## v1.1.14 · December 14, 2026

- **Quick sleep while charging** can use a detected ATK N9 Ultra or N9 Pro USB power connection when the headset cannot return a battery percentage. A confirmed unplug restores the original Windows timers if no other selected device is charging. A wake check still requires a fresh battery report to keep the rule active.

## v1.1.13 · December 14, 2026

- Changing the sleep or hibernation timer during an active charging rule updates Windows immediately. The rule still restores the original values when the charging session ends.
- Headset rules now react when a running app takes focus after a manual preset change. **To the previous profile** restores the headset preset that was active before the rule, and the low-battery warning follows the rule's switch.

## v1.1.12 · December 13, 2026

- Fresh installs start with game automation disabled and an empty rule list. **Main** is a flat EQ preset, and **FPS Games** is available for manual use on a compatible headset.
- Existing saved rules and presets carry over on update. The Automation page explains how to add rules for specific apps.

## v1.1.11 · December 13, 2026

- Select several devices for **Quick sleep while charging** with switches in **Automation → Charging rules**. One switch enables the rule for the entire selection. Overlapping charging sessions share the original Windows timers, which are restored when the last charging session ends.
- BatteryHub carries over the device selected in older versions.

## v1.1.10 · December 13, 2026

- **Settings → Widget** now accepts custom values for icon size and device spacing. Set a size from 60% to 150% and a gap from 0 to 40 px at 100% Windows scaling. Taskbar dimensions can limit the displayed icon size.

## v1.1.9 · December 13, 2026

- Added the optional **Quick sleep while charging** rule under **Automation → Charging rules**. Choose a device that reports its charging state and set separate AC sleep and hibernation timers. The sleep timer defaults to five minutes.
- BatteryHub restores the original timers when the rule ends or on startup after a crash. After Windows wakes, the shorter timers stay in effect only when a fresh reading confirms the device is still charging below 100%.

## v1.1.8 · December 12, 2026

- The first-time setup offers a choice of BatteryHub languages and saves the selection before launch. Updates keep the existing choice.
- Removed the message that appeared after a first install.
- The taskbar widget has separate settings for icon size and spacing between devices. The notification and tray menu lead to these settings when the widget runs out of space.

## v1.1.7 · December 11, 2026

- Equalizer, headset, and automation buttons adapt to translated captions and move to another row when needed.
- Device and equalizer tab captions stay visible in narrow windows.
- Added caption checks for 17 languages across window widths and display scaling, plus repeatable layout benchmarks.

## v1.1.6 · December 11, 2026

- Kept Apply visible in the headset tab and adjusted equalizer spacing.
- ATK N9 devices remain listed over USB when a battery percentage is unavailable on that connection.

## v1.1.5 · December 11, 2026

- Fixed Save and Apply preset below the scrolling equalizer.

## v1.1.4 · December 11, 2026

- Kept Save and the status line visible in Automation with advanced options expanded.

## v1.1.3 · December 11, 2026

- Narrowed the default window. The device heading becomes a selector in the compact layout.
- Fit the equalizer and basic automation options in the default window. Advanced options remain scrollable.

## v1.1.2 · December 11, 2026

- Hover over a shortened device name to see the full name.
- Navigation width adapts to the display language. Forms are more compact, and button width follows caption length.

## v1.1.1 · December 11, 2026

- Removed outlines from buttons, tabs, navigation, and switches. Keyboard focus is indicated by an inset marker.

## v1.1.0 · December 11, 2026

- Kept the selected device across battery, history, sound, diagnostics, and preferences.
- Diagnostics shows the latest reading and suggests a next step. Compatible controllers have a DSX launch action.
- Moved headset rules to Automation and added matching light and dark blue themes.
- Transitions respect the Windows animation setting, reuse layout and drawing buffers, and stop their timer at rest.

## v1.0.1 · December 11, 2026

- Separated diagnostics, support, and advanced tools into tabs.
- Forms resize with the window and long action captions wrap.
- Report fields retain native editing, keyboard focus, and wheel scrolling.

## v1.0.0 · December 7, 2026

- Moved device details, history, diagnostics, and the ATK N9 Ultra equalizer into the BatteryHub window.
- Fixed a crash when using the mouse in the equalizer. Presets, game rules, and headset settings share an editor.
- Added quick actions and a device management submenu, DSX for controllers, and pointer speed and primary button settings for mice.
- Removed repeated branding below the title bar and aligned button captions.
