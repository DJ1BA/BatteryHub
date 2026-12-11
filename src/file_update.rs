//! Manual "update from a file": the user picks a ready, verified BatteryHub package (no source
//! build, no network, no new background process). The same trust rules as the online update apply
//! to the local file: its SHA-256 must be listed in a SHA256SUMS.txt next to it and match, and the
//! version is read from the exe's version resource before anything is restarted.
//!
//! Two package kinds:
//!  * a setup (`BatteryHub-Taskbar-Setup-vX.exe`) -> the installed edition reuses the standard
//!    `/update` mode, which updates the app files over the current install and keeps settings;
//!  * a widget exe (`batteryhub-taskbar.exe`) -> the local edition swaps it into
//!    `BatteryHub-Taskbar-local.exe` via the adapted Update-Local mechanism (Update-From-File.ps1),
//!    keeping the previous exe for rollback.
//!
//! Settings, presets, game rules, history and autostart live outside the exe (registry + AppData),
//! so replacing the binary does not touch them.

use std::path::{Path, PathBuf};

use crate::update::{expected_hash, sha256_hex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageKind {
    Setup,
    Widget,
}

/// Classifies a package by file name. Anything that is not a BatteryHub exe is rejected.
pub fn classify(name: &str) -> Option<PackageKind> {
    let n = name.to_ascii_lowercase();
    if !n.ends_with(".exe") {
        return None;
    }
    if n.starts_with("batteryhub-taskbar-setup-") {
        Some(PackageKind::Setup)
    } else if n == "batteryhub-taskbar.exe" || n == "batteryhub-taskbar-local.exe" {
        Some(PackageKind::Widget)
    } else {
        None
    }
}

#[derive(Clone, Debug)]
pub struct PackageInfo {
    pub path: PathBuf,
    pub kind: PackageKind,
    /// Version from the exe's version resource (None if it is not a BatteryHub build).
    pub version: Option<String>,
    pub sha256: String,
    /// A SHA256SUMS.txt was found next to the file.
    pub sums_found: bool,
    /// The file is listed in SHA256SUMS.txt and its hash matches.
    pub checksum_ok: bool,
}

/// Inspects a picked package: reads it, hashes it, reads its version and verifies the checksum
/// against a SHA256SUMS.txt in the same folder. Nothing is installed or started here.
pub fn inspect(path: &Path) -> Result<PackageInfo, String> {
    let name = path.file_name().and_then(|n| n.to_str()).ok_or("у файла нет имени")?;
    let kind = classify(name).ok_or("это не пакет BatteryHub (ожидается установщик или batteryhub-taskbar.exe)")?;
    let data = std::fs::read(path).map_err(|e| format!("не удалось прочитать файл: {e}"))?;
    let sha256 = sha256_hex(&data)?;
    let version = crate::install::file_version(path);
    let sums = path.parent().and_then(|d| std::fs::read_to_string(d.join("SHA256SUMS.txt")).ok());
    let (sums_found, checksum_ok) = match sums {
        Some(s) => (true, expected_hash(&s, name).is_some_and(|h| h.eq_ignore_ascii_case(&sha256))),
        None => (false, false),
    };
    Ok(PackageInfo { path: path.to_path_buf(), kind, version, sha256, sums_found, checksum_ok })
}

/// Whether the running widget is the manually-placed local edition (BatteryHub-Taskbar-local.exe)
/// rather than the installed one under %LOCALAPPDATA%\Programs.
pub fn current_is_local() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
        .is_some_and(|n| n.eq_ignore_ascii_case("BatteryHub-Taskbar-local.exe"))
}

/// A package may be applied only when it is a real BatteryHub build (version resource present),
/// its checksum is verified and it is not the version already running. This is the gate before
/// any restart; an already-installed version is never offered again.
pub fn may_apply(info: &PackageInfo) -> Result<(), String> {
    if info.version.is_none() {
        return Err("в файле нет версии BatteryHub — это не проверяемая сборка".into());
    }
    if !info.sums_found {
        return Err("рядом нет SHA256SUMS.txt — контрольная сумма не проверена, обновление не запущено".into());
    }
    if !info.checksum_ok {
        return Err("контрольная сумма не совпадает с SHA256SUMS.txt — файл повреждён или подменён, обновление не запущено".into());
    }
    if info.version.as_deref() == Some(crate::install::VERSION) {
        return Err(format!("версия {} уже установлена — повторное обновление не предлагается", crate::install::VERSION));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification() {
        assert_eq!(classify("BatteryHub-Taskbar-Setup-v0.3.2.exe"), Some(PackageKind::Setup));
        assert_eq!(classify("batteryhub-taskbar.exe"), Some(PackageKind::Widget));
        assert_eq!(classify("BatteryHub-Taskbar-local.exe"), Some(PackageKind::Widget));
        assert_eq!(classify("notes.txt"), None);
        assert_eq!(classify("some-other-app.exe"), None);
        assert_eq!(classify("batteryhub-taskbar-setup-.txt"), None);
    }

    fn write_pkg(dir: &Path, name: &str, data: &[u8], sums: Option<&str>) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, data).unwrap();
        if let Some(s) = sums {
            std::fs::write(dir.join("SHA256SUMS.txt"), s).unwrap();
        }
        p
    }

    #[test]
    fn checksum_verification_and_wrong_sum() {
        let dir = std::env::temp_dir().join(format!("bh-fu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data = b"a pretend widget binary";
        let hash = sha256_hex(data).unwrap();
        // Correct sums: verified (version is None for a fake binary, checked separately).
        let good = write_pkg(&dir, "batteryhub-taskbar.exe", data, Some(&format!("{hash}  batteryhub-taskbar.exe\n")));
        let info = inspect(&good).unwrap();
        assert!(info.sums_found && info.checksum_ok);
        assert_eq!(info.kind, PackageKind::Widget);
        // Wrong sum: detected.
        let bad = write_pkg(&dir, "batteryhub-taskbar.exe", data, Some(&format!("{}  batteryhub-taskbar.exe\n", "0".repeat(64))));
        let info = inspect(&bad).unwrap();
        assert!(info.sums_found && !info.checksum_ok);
        assert!(may_apply(&info).is_err());
        // No sums: not verified.
        let nosums = dir.join("nosums");
        let p = write_pkg(&nosums, "batteryhub-taskbar.exe", data, None);
        let info = inspect(&p).unwrap();
        assert!(!info.sums_found && !info.checksum_ok);
        assert!(may_apply(&info).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn may_apply_requires_version_and_checksum() {
        let base = PackageInfo {
            path: PathBuf::from("x.exe"),
            kind: PackageKind::Widget,
            version: Some("0.3.2".into()),
            sha256: "a".repeat(64),
            sums_found: true,
            checksum_ok: true,
        };
        assert!(may_apply(&base).is_ok());
        assert!(may_apply(&PackageInfo { version: None, ..base.clone() }).is_err());
        assert!(may_apply(&PackageInfo { sums_found: false, ..base.clone() }).is_err());
        assert!(may_apply(&PackageInfo { checksum_ok: false, ..base }).is_err());
    }

    #[test]
    fn already_installed_version_is_not_offered_again() {
        let base = PackageInfo {
            path: PathBuf::from("x.exe"),
            kind: PackageKind::Widget,
            version: Some(crate::install::VERSION.into()),
            sha256: "a".repeat(64),
            sums_found: true,
            checksum_ok: true,
        };
        let err = may_apply(&base).unwrap_err();
        assert!(err.contains("уже установлена"), "{err}");
        // A different version passes the same gate.
        assert!(may_apply(&PackageInfo { version: Some("0.0.1".into()), ..base }).is_ok());
    }
}
