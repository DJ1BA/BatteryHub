# BatteryHub changelog

[Русский](CHANGELOG.md) · English

BatteryHub’s version history starts at 1.0.0. Earlier local builds are documented below. Each public release offers its matching installer and source archive.

## v1.2.3 · December 21, 2026

- Direct USB DualSense testing with DSX running confirmed a physical 100% / full report after allowing only BatteryHub in HidHide. The Diagnostics check now re-enumerates hardware, so a newly accessible interface can be found immediately. Active charging below 100% still needs a hardware check.
- Review fixes: intentional idle skips preserve the last reading, pre-reconnect and pre-wake Bluetooth responses are discarded, and malformed or incomplete battery payloads cannot claim a charging state.
- Fixed a second, empty DualSense row after switching from DSX to direct Bluetooth readings. Physical identity and PnP containers prevent extra HID collections from recreating the old row; distinct controllers remain separate.
- **Update survives a GitHub API rate limit.** On HTTP 403/429 from `releases/latest`, the latest release is read from `releases/latest/download/SHA256SUMS.txt`: only the first redirect to a specific tag of the same configured repository is trusted, and the setup, checksum and signature URLs are built for that exact tag. Exactly one suitable Windows x64 setup whose name agrees with the tag, and exactly one valid SHA-256 line, are required; duplicates, conflicting lines, foreign repositories/hosts, a changed path, unsuitable platforms and a damaged manifest all give a safe refusal. The URL, SHA-256, optional signature and safe-installer checks, NoSource mode and the upstream ban are kept; release history and old-version selection are untouched. Ported from ferloom c85429f (#1181).
- **DualSense via DSX: an honest charging status.** Verified against the installed DSX 3.2.0.14 and the official Paliverse/DSX Mod System documentation: `GetDSXStatus` is the only read-only instruction and reports the level and transport but no charging flag. So for a DSX-sourced DualSense the **Diagnostics** tab now explains the cause and the exact step: allow BatteryHub in HidHide's application list so it can read the physical controller directly (your DSX settings stay unchanged). Charging is never invented, the level stays, and the device stays selectable in the rule. A direct physical HID read still gives confirmed charging and drives the rule. Regressions go through raw HID report → decoder → model → rule.
- **New setting "Prevent battery checks from delaying sleep"** (Settings → Application → Charge, after DSX; off by default). While the PC is idle it pauses only the battery checks Windows counts as user input (the confirmed list: MOONDROP GM01 Pro); every other device keeps its normal cadence. A skip is not a disconnect, a zero or a new measurement: the previous value and time are kept and no false history point is written. Real input, a wake, a menu or a manual refresh bring the reads back; a stale result is never treated as fresh. The 1.2.2 Quick sleep guarantees are kept: an intentional skip is not a confirmed removal and does not reset the wait timer, at wake without a reliable status the timers are restored rather than taken from cache, and two real missed full answers still drop the device. Own answers are told apart with `GetLastInputInfo`/monotonic time including tick-count overflow; no new permanent thread or timer, and Windows' own sleep mechanism is never touched. Ported from ferloom aaafc2d9 (#1244) and krisgfx9 e0cece9.
- **New devices (ported from upstream; not hardware-checked in this branch unless noted):**
  - **IO Graphite 2 Pro Wireless** (`4C4A:4155`): the FF22 feature mailbox gated on firmware 0309 / USB revision 0012 (ferloom 1908c81, Srenko, #1266; checked on hardware upstream).
  - **Lenovo Legion Go controllers** (`17EF:61EB–61EE`): the passive `04 74` report, separate left/right levels, a side key stable per physical container (two sets stay distinct); only explicit charging and on-battery states drive automation; docked status remains unconfirmed (ferloom c17bdb8, José Castillo, #1274).
  - **Bloody Wireless M-Esport R72/R73/R76/R77 mice** (`1956`): exact receiver and wired PID tables, only the `0x80` firmware/link and `0x80 0xFF` status-notify reads; a leading `55 BB` keepalive does not end the read before the battery; the older R36 `3001..3004` are not matched (krisgfx9 5a01e36 + b86690d, Dmitriy; R72 Ultra checked on hardware upstream).
  - **AULA F75** (`3554:FA08`): the exact VID/PID pair added to the BY protocol; FA08 under other VIDs is unaffected (krisgfx9 fb2c3663).
  - **Dark Project HS5 V2** (`10D6:B011`, product string `DP-HS-1015`): the `55 65 01` read whose reply echoes the index and carries the level in byte 3; the product string is required so a Havit dongle on the same PID is left alone (krisgfx9 fa42f07, dnstkrv; checked on hardware upstream).
  - **VGN V98Pro V4** (`391D:200B/200C/2A03/2A04`): the ByKeyboard family, output report 9 `87 00 00 01` with an additive checksum, level at byte 6 and charging in the high nibble of byte 7; the real hardware capture is reproduced (krisgfx9 a89e079, mux1qaq-hub).
  - **OPPO/OnePlus/realme (Melody)** and **Huawei FreeBuds 6** earbuds over Bluetooth RFCOMM: a shared transport with Sony MDR divides the concurrency limit (2), the 8 s deadline, the 5-minute cadence and the 5/10/20/30-minute backoff. Melody uses service `079A` plus a model name, with left/right/case levels and each part's charging; FreeBuds 6 uses the exact name plus SPP `1101`, with CRC16/TLV and bounds checks. An absent part is never shown as 0 %. Fixed the session-completion race: a monotonic generation stops a stale result from overwriting a newer connection, and a failed thread spawn frees the slot (ferloom a74262b, Zhaoyi, #1280; krisgfx9 5b97b2f, qonty27).
  - **MOONDROP GM01 Pro** (`35D8:0133`): `80` reads on the consumer-control collection, level and link state; the cable is charging with no level (ferloom moondrop.rs; checked on hardware upstream).
- 1.2.2 behaviour is preserved: the compact blue design, navigation, dashboard, taskbar, rules and performance; Sony MDR, DualSense DSX↔HID, two-controller selection, settings migration and timer restoration are unchanged.

## v1.2.2 · December 20, 2026

- New device: **Rapoo MT760** on its 2.4 GHz receiver `24AE:1870`. The receiver only sends its level and charging state while the mouse moves, so one managed read-only listener stays open while it is present and updates the widget right away. Silence keeps the last level with its real measurement time; a held value adds no history point and never starts Quick sleep. A reconnect cannot let an old listener's late report overwrite or restore the device. Ported from ferloom c98e6b0 (Randsome-Arisa, #1196), checked on hardware upstream; ported here without a hardware check.
- **Sony Headphones Connect (MDR)** headphones and earbuds over Bluetooth RFCOMM: battery and protocol capabilities are read, nothing is written to the headphones' settings. Protocol v1 is kept; v2 reads its capability table before the battery, so a single-battery WH-1000XM5 is never asked for the left/right levels. Confirmed left, right and case levels use the existing earbuds card; a missing side stays missing. The reading shares the `bt:{container}` entry with the Windows Bluetooth fallback, keeping name, history and settings; a failed session leaves the fallback in place. Sessions run in the background, at most one per device every five minutes with a pause after errors, and never make the interface, other devices or Quick sleep wait. Ported from ferloom 64b34d0 and krisgfx9 2fab40de (Oleg Lozinski), 2e53b979 (Afonso Ribeiro) and f9848661; checked on a WH-1000XM5 and WF-C510 upstream, without a hardware check here. Sony PULSE 3D, INZONE, DualSense and DSX are unchanged.
- New device: **Rapoo VT3S Max** on its 2.4 GHz receiver `24AE:1421` (ferloom 64b34d0, capture #1288). Only this receiver is added; the separate USB cable `4621` is not a confirmed connection.
- A monitor's lasting id is taken from the attached monitor of an output, not a closed laptop panel listed before the active external screen (ferloom fd317e5, #1168). The display-selection settings are unchanged.
- **Quick sleep while charging**: the **Enable rule** switch is always available, even with no device selected, and its state is kept separately from the selection across a restart. An enabled rule with an empty selection asks you to select one or more devices and applies no timers; removing the last device restores the original Windows timers right away while the rule stays enabled. Any real device can be selected, including a controller that only reports a percentage (DualSense over DSX): "Charging status unavailable" explains the wait, and the row switch stays usable. Selection and applying timers are independent — the short timers apply only on a trustworthy fresh charging report from at least one selected device (the physical DualSense's HID flag), never on a percentage, 100 %, USB attachment or cached data alone. With two selected devices the short mode continues while one still charges; one missed answer is not an unplug. Restoration on disable, last-device removal, exit and wake is unchanged, and hibernation still applies only when Windows has it enabled.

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
