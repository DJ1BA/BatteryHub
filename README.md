# BatteryHub for Windows

English · [Русский](README.ru.md)

BatteryHub shows battery levels for wireless devices on the Windows taskbar. Supported devices can report battery levels over Bluetooth, a 2.4 GHz USB receiver, or a cable. Available features depend on the model and connection.

This source tree is the **1.2.3** local candidate build. Its installer (`BatteryHub-Taskbar-Setup-v1.2.3.exe`), standalone EXE and source archive (`BatteryHub-Source-v1.2.3.zip`) are produced locally by `build-candidate.ps1`; the public GitHub releases carry the published versions.

**[Download for Windows](https://github.com/DJ1BA/BatteryHub/releases/latest)** · [Website](https://dj1ba.github.io/BatteryHub/) · [Device compatibility](docs/COMPATIBILITY.md#english)

## Install

1. Download **BatteryHub-Taskbar-Setup** from **Assets** in the [latest release](https://github.com/DJ1BA/BatteryHub/releases/latest). The 1.2.3 local build also produces **BatteryHub-Source-v1.2.3.zip**, the exact source archive for that build.
2. To verify the installer, run `Get-FileHash .\BatteryHub-Taskbar-Setup-v1.2.3.exe -Algorithm SHA256` in PowerShell and compare the result with **SHA256SUMS.txt** from the release.
3. Run the installer. On a first install, choose **Application language** or keep **Like Windows**. BatteryHub installs for the current Windows user. An update keeps the existing language.
4. Connect your device and open BatteryHub from the taskbar. Use **Help → Search devices** to scan manually. To uninstall, use **Windows Settings → Apps → Installed apps**.

The build is for Windows 10 and 11 on x64. Install updates manually from **Releases**. The 1.2.3 installer is unsigned. See [what a Microsoft Defender SmartScreen warning means](docs/DOWNLOAD-AND-SIGNING.md#english).

## Where to find things

| Task | Where to go |
| --- | --- |
| Battery level, history, and preferences | **Devices → Select a device** |
| A device is missing or its battery level is unavailable | **Devices → Diagnostics** or **Help → Connection report** |
| ATK N9 Ultra equalizer and headset controls | **Devices → ATK N9 Ultra → Sound** with a compatible receiver |
| Switch presets for games | **Automation → Headset presets** |
| Use a shorter Windows sleep timer while a device charges | **Automation → Charging rules** |
| Open DSX for DualSense | Use **DSX** in the controller menu. Install DSX separately from Steam |
| Widget positioning, theme, language, and startup | **Settings** |

If the widget runs out of space, click the warning or right-click a BatteryHub icon in the notification area and choose **Widget layout**. In **Settings → Widget**, try **Device spacing → Narrow**, then **Icon size → Small (80%)**. Use **Placement** to try another position. If the strip still does not fit, the notification area keeps the readings available.

Choose **Custom** in either selector to enter an exact value. Icon size accepts 60–150%. Device spacing accepts 0–40 px at 100% Windows scaling. Taskbar dimensions can limit the displayed icon size.

**Quick sleep while charging** is off by default. Select one or more devices that report their charging state, set the sleep timer (five minutes by default), and enable the rule with the main switch. The optional hibernation timer applies if hibernation is already available in Windows. BatteryHub uses the Windows idle timers on AC power and restores the original values when the last selected charging session or the rule ends.

A fresh install has no game rules and starts with automation off. For a compatible headset, **Main** is a flat EQ preset and **FPS Games** can be applied manually. To switch presets for specific apps, open **Automation → Headset presets** and add a rule.

To keep a copy of your preferences, use **Settings → Application → Advanced → Export settings**. After a reinstall, use **Import settings** on the same page and restart BatteryHub. The backup includes saved presets, rules, and widget settings.

For an unsupported device, collect the exact model, how it connects, and a redacted connection report. See the [device support guide, including an AI prompt](docs/DEVICE-SUPPORT.en.md), [changelog since 1.0.0](CHANGELOG.en.md), and [performance measurements](docs/PERFORMANCE.en.md).

<details>
<summary>Preview the ATK N9 Ultra equalizer</summary>

<img src="site/equalizer.png" alt="The ten-band ATK N9 Ultra equalizer in BatteryHub" width="520">

</details>

## Build from source

Install Rust 1.99 or later with the `x86_64-pc-windows-msvc` target, plus Visual Studio Build Tools with the C++ components and Windows SDK. Run these commands in PowerShell from the repository root.

```powershell
$env:BH_LOCAL_BUILD = '1'
cargo test --locked --lib --bins
cargo build --release --locked --bin batteryhub-taskbar
$env:BH_PAYLOAD_DIR = (Resolve-Path .\target\release).Path
cargo build --release --locked --manifest-path installer/Cargo.toml --bin BatteryHub-Taskbar-Setup
```

Find the application in `target/release` and the installer in `installer/target/release`. Run the tests from a regular Windows user session. Some tests use local UDP and temporary Windows Registry keys.

## Credits and license

BatteryHub builds on [ferloom’s Rust rewrite of Wireless Device Battery Monitor](https://github.com/ferloom/Wireless-Device-Battery-Monitor), which is based on [krisgfx9’s original C++ project](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor). This edition inherits much of its device support and protocol code from those projects and has its own interface, equalizer, and automation features.

The source is available under [GPL-3.0-or-later](LICENSE). The source for each downloadable build is available under its release tag.

## Русский

BatteryHub показывает заряд беспроводных устройств на панели задач Windows. Доступны история заряда, диагностика подключения и автоматизация пресетов ATK N9 Ultra.

### Установка

[Установка и сборка на русском](README.ru.md#установка) · [Сайт на русском](https://dj1ba.github.io/BatteryHub/ru/)
