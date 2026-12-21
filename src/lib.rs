//! BatteryHub (Rust): a recode of github.com/krisgfx9/Wireless-Device-Battery-Monitor (C++, GPL-3.0), rewritten in Rust.
//! Shared core used by both editions: device model, Win32 HID layer and the drivers.
#![cfg(windows)]

pub mod audio;
pub mod audio_out;
pub mod backup;
pub mod ble;
pub mod cardfx;
pub mod charge_sleep;
pub mod custom_icon;
pub mod dashboard;
pub mod device;
pub mod discover;
pub mod drivers;
pub mod eq_file;
pub mod eq_param;
pub mod file_update;
pub mod gui;
pub mod hid;
pub mod history;
pub mod i18n;
pub mod install;
pub mod listen;
pub mod main_window;
pub mod ps_id;
pub mod quiet;
pub mod refresh_policy;
pub mod releases;
pub mod rename;
pub mod report;
pub mod report_window;
pub mod settings;
pub mod stats;
pub mod status;
pub mod tray_probe;
pub mod ui;
pub mod update;
pub mod util;

pub use device::{DeviceKind, DeviceStatus, poll_all_devices};
