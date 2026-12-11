# BatteryHub 1.1.7 performance

[Русский](PERFORMANCE.md) · English

Measurements used an optimized Windows build. The editor microbenchmark computes the editor layout and fixed action buttons at a width of 580 logical pixels and 150% display scaling. Each view was warmed up for 50 passes and measured for 400 iterations.

| View | Median | P95 |
| --- | ---: | ---: |
| Equalizer | 0.144 ms | 0.394 ms |
| Headset | 0.093 ms | 0.296 ms |
| Automation with advanced settings expanded | 0.575 ms | 0.898 ms |

The `bench_card` example measures drawing a 525 × 426 pixel hover card over 120 frames per scenario. The current implementation averages 3.090 ms per frame when switching cards and 2.452 ms when showing a card. After warm-up, the benchmark recorded zero heap allocations per frame. The historical implementation retained in the example took 29.536 ms and 17.083 ms respectively.

These measurements cover layout and software rendering. Hardware polling, idle usage, and presentation to the display require separate measurements.

## Run on Windows

```powershell
cargo test --release --locked --bin batteryhub-taskbar measure_editor_layouts -- --ignored --nocapture --test-threads=1
cargo run --release --locked --example bench_card
```

Caption checks use BatteryHub’s GDI fonts and spacing. They verify the longest words, wrapped text height, and button boundaries for 17 built-in languages at 100%, 150%, and 200% Windows scaling.

```powershell
cargo test --locked --bin batteryhub-taskbar editor_button_labels_fit_every_bundled_language -- --ignored --test-threads=1
cargo test --locked --lib workspace_button_labels_fit_every_bundled_language -- --ignored --test-threads=1
```
