# BatteryHub 1.1.7 performance

[Русский](PERFORMANCE.md) · English

Measurements used an optimized Windows build. The editor microbenchmark computes the editor layout and fixed action buttons at a width of 580 logical pixels and 150% display scaling. Each view was warmed up for 50 passes and measured for 400 iterations.

| View | Median | P95 |
| --- | ---: | ---: |
| Equalizer | 0.061 ms | 0.066 ms |
| Headset | 0.038 ms | 0.051 ms |
| Automation with advanced settings expanded | 0.215 ms | 0.267 ms |

The `bench_card` example measures drawing a 525 × 426 pixel hover card over 120 frames per scenario. The reference run averaged 1.312 ms per frame when switching cards and 1.065 ms when opening a card. After warm-up, it recorded zero heap allocations per frame. An earlier run of the same version recorded a layout P95 as high as 0.898 ms and a mean switching frame time of 3.090 ms. The limits allow for this variation.

These measurements cover layout and software rendering. They exclude hardware read latency and presentation to the display.

## 1.1.7 background reference

Windows 11 x64 build 26300, Intel Core i5-12600KF. The run used the published executable built with the Windows GNU toolchain. It recorded 124 samples over 125.48 seconds after a 15-second warm-up. The widget reported one device. The settings window was closed, headset automation was paused, and the refresh interval was one minute.

| Metric | 1.1.7 reference | Release limit |
| --- | ---: | ---: |
| Mean CPU, share of one logical core | 0.3736% | ≤ 0.75% |
| Private bytes, mean / sampled peak | 4.54 / 4.74 MiB | ≤ 6.5 / 8 MiB |
| Working set, mean / sampled peak | 0.44 / 6.81 MiB | ≤ 1.5 / 16 MiB |
| Handles, peak / growth over the sample | 287 / 0 | ≤ 350 / +10 |
| Threads, peak | 12 | ≤ 16 |

## Required build checks

Before publishing a candidate or stable build, repeat the UI and background widget measurements for the optimized executable. Use the reference PC or a dedicated Windows machine with matching devices and conditions. Record the version, Windows build, toolchain, devices and connections, results, and hash of the tested executable. Keep the report with the release candidate’s artifacts.

| Metric | Release limit |
| --- | ---: |
| Equalizer layout P95 | ≤ 1.0 ms |
| Headset layout P95 | ≤ 0.75 ms |
| Expanded Automation layout P95 | ≤ 2.0 ms |
| Mean hover-card rendering on entry and switching | ≤ 6.0 ms per frame in each scenario |
| Heap allocations after hover-card warm-up | 0 in each scenario |

During the background run, keep settings and hover cards closed. The script starts a separate instance with a temporary registry root and data directory, pauses hardware automation in that profile, and sets a one-minute refresh interval. It discards 15 seconds of warm-up and samples for 125 seconds. BatteryHub can retain the previous status file when a poll yields identical readings. CPU time is normalized to one logical core. Private bytes measure committed private memory. The working set includes resident shared pages.

If a result exceeds the limit, repeat the check on the same machine with the same settings and background load. Repeated failure blocks the release until the regression is fixed or the limit is explicitly updated using fresh measurements. Use comparisons across different PCs for diagnosis and comparable runs to make release decisions.

## Run on Windows

```powershell
cargo test --release --locked --bin batteryhub-taskbar measure_editor_layouts -- --ignored --nocapture --test-threads=1
cargo run --release --locked --example bench_card
cargo build --release --locked --bin batteryhub-taskbar
.\bench\measure-runtime.ps1 -Exe .\target\release\batteryhub-taskbar.exe -Output .\target\batteryhub-runtime.json
```

Caption checks use BatteryHub’s GDI fonts and spacing. They verify the longest words, wrapped text height, and button boundaries for 17 built-in languages at 100%, 150%, and 200% Windows scaling.

```powershell
cargo test --locked --bin batteryhub-taskbar editor_button_labels_fit_every_bundled_language -- --ignored --test-threads=1
cargo test --locked --lib workspace_button_labels_fit_every_bundled_language -- --ignored --test-threads=1
```
