//! Export / import of the user's settings as one local file: EQ presets, game rules, battery
//! warning levels and widget settings (everything under the edition's settings key).
//!
//! The file is plain text: a magic line, a SHA-256 of the body, then one line per value with the
//! registry type and the raw bytes in hex. Nothing is applied until the whole file has been read
//! and validated (magic, checksum, format, key paths, types); a partial or damaged file changes
//! nothing. Before a valid import the current subtree is snapshotted in memory, and any failure
//! while writing restores it. Import only writes the values the file contains - it never deletes
//! settings, and it never touches the autostart entry or the battery history (they live outside
//! the settings key). Installation metadata (Version, InstallLocation, ...) is never exported or
//! imported, so a backup cannot pose as another build.
use std::path::Path;

use crate::install::{self, HKCU};

pub const MAGIC: &str = "BHBK1";
pub const FORMAT: u32 = 1;

/// Registry types kept in a backup (the only ones the settings use).
const TYPES: [u32; 4] = [1, 2, 3, 4]; // REG_SZ, REG_EXPAND_SZ, REG_BINARY, REG_DWORD

/// Values that describe the installation, not the user's settings: never exported or imported.
const INSTALL_VALUES: [&str; 5] = ["InstallLocation", "Version", "InstalledOn", "UpdatedFrom", "FreeNotice"];

const MAX_FILE: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;
const MAX_VALUE: usize = 1024 * 1024;

/// One registry value: `key` is relative to the settings root ("" = the root itself).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub name: String,
    pub ty: u32,
    pub data: Vec<u8>,
}

fn full_key(root: &str, key: &str) -> String {
    if key.is_empty() { root.to_string() } else { format!("{root}\\{key}") }
}

/// Reads every supported value under `root` (recursively), except installation metadata.
pub fn collect(root: &str) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(key) = stack.pop() {
        let k = install::open(HKCU, &full_key(root, &key), false).ok_or_else(|| format!("cannot open {}", full_key(root, &key)))?;
        for (name, ty, _) in k.values() {
            if name.is_empty() || (key.is_empty() && INSTALL_VALUES.iter().any(|v| v.eq_ignore_ascii_case(&name))) {
                continue;
            }
            if !TYPES.contains(&ty) {
                continue;
            }
            let Some((ty, data)) = k.raw_value(&name) else { continue };
            out.push(Entry { key: key.clone(), name, ty, data });
        }
        for sub in k.subkeys() {
            stack.push(if key.is_empty() { sub } else { format!("{key}\\{sub}") });
        }
    }
    out.sort_by(|a, b| (&a.key, &a.name).cmp(&(&b.key, &b.name)));
    Ok(out)
}

// ---- file format -------------------------------------------------------------------------------

/// Percent-encoding for key paths and value names (everything but ASCII letters, digits, -_.~).
fn penc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn pdec(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let h = b.get(i + 1..i + 3)?;
                let v = u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()?;
                out.push(v);
                i += 3;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// The file text for `entries` (deterministic; `created` is a unix timestamp).
pub fn encode(root: &str, entries: &[Entry], app_version: &str, created: u64) -> String {
    let mut body = format!("format {FORMAT}\napp {}\ncreated {created}\nroot {}\n", penc(app_version), penc(root));
    for e in entries {
        body.push_str(&format!("v {} {} {} {}\n", penc(&e.key), penc(&e.name), e.ty, hex(&e.data)));
    }
    let sum = crate::update::sha256_hex(body.as_bytes()).unwrap_or_default();
    format!("{MAGIC}\nsha256 {sum}\n{body}")
}

/// A relative key path is safe: no drive, no leading / trailing separator, no empty or "." / ".."
/// components, no control characters.
fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.split('\\').all(|c| !c.is_empty() && c != "." && c != ".." && !c.chars().any(char::is_control))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.chars().any(char::is_control)
}

/// Reads and validates the whole file. Nothing is written here. `root` is the settings key the
/// backup must belong to (a file made for another key is refused).
pub fn decode(text: &str, root: &str) -> Result<Vec<Entry>, String> {
    if text.len() > MAX_FILE {
        return Err("the file is too large".into());
    }
    let mut lines = text.lines();
    if lines.next() != Some(MAGIC) {
        return Err("not a BatteryHub settings backup".into());
    }
    let sum_line = lines.next().ok_or("the checksum line is missing")?;
    let sum = sum_line.strip_prefix("sha256 ").ok_or("the checksum line is damaged")?;
    // The body is everything after the checksum line, byte for byte.
    let body_start = text.find('\n').map(|i| i + 1).and_then(|i| text[i..].find('\n').map(|j| i + j + 1)).ok_or("the file is incomplete")?;
    let body = &text[body_start..];
    let got = crate::update::sha256_hex(body.as_bytes()).map_err(|e| format!("checksum: {e}"))?;
    if !got.eq_ignore_ascii_case(sum.trim()) {
        return Err("the checksum does not match - the file is damaged".into());
    }
    let mut format_ok = false;
    let mut root_ok = false;
    let mut entries: Vec<Entry> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in body.lines() {
        let mut parts = line.splitn(5, ' ');
        let tag = parts.next().unwrap_or("");
        match tag {
            "format" => {
                if parts.next().and_then(|v| v.parse::<u32>().ok()) != Some(FORMAT) {
                    return Err("unsupported backup format".into());
                }
                format_ok = true;
            }
            "app" | "created" => {
                if parts.next().is_none_or(|v| v.is_empty()) {
                    return Err("the header is damaged".into());
                }
            }
            "root" => {
                let r = parts.next().and_then(pdec).ok_or("the root key is damaged")?;
                if r != root {
                    return Err("the backup was made for different settings".into());
                }
                root_ok = true;
            }
            "v" => {
                let key = parts.next().and_then(pdec).ok_or("a key path is damaged")?;
                let name = parts.next().and_then(pdec).ok_or("a value name is damaged")?;
                let ty: u32 = parts.next().and_then(|v| v.parse().ok()).ok_or("a value type is damaged")?;
                let data = parts.next().and_then(unhex).ok_or("value data is damaged")?;
                if !key.is_empty() && !valid_key(&key) {
                    return Err("a key path is not allowed".into());
                }
                if !valid_name(&name) {
                    return Err("a value name is not allowed".into());
                }
                if key.is_empty() && INSTALL_VALUES.iter().any(|v| v.eq_ignore_ascii_case(&name)) {
                    return Err("installation data cannot be imported".into());
                }
                if !TYPES.contains(&ty) {
                    return Err("an unsupported value type".into());
                }
                if ty == 4 && data.len() != 4 {
                    return Err("a DWORD value must be 4 bytes".into());
                }
                if (ty == 1 || ty == 2) && data.len() % 2 != 0 {
                    return Err("a text value must be whole UTF-16 units".into());
                }
                if data.len() > MAX_VALUE {
                    return Err("a value is too large".into());
                }
                if !seen.insert((key.clone(), name.to_lowercase())) {
                    return Err("a value appears twice".into());
                }
                entries.push(Entry { key, name, ty, data });
                if entries.len() > MAX_ENTRIES {
                    return Err("too many values".into());
                }
            }
            _ => return Err("an unknown line in the file".into()),
        }
    }
    if !format_ok || !root_ok {
        return Err("the header is incomplete".into());
    }
    Ok(entries)
}

// ---- apply -------------------------------------------------------------------------------------

/// Writes one entry; the real writer opens (or creates) the key and sets the raw value.
fn write_entry(root: &str, e: &Entry) -> bool {
    let path = full_key(root, &e.key);
    let k = match install::open(HKCU, &path, true) {
        Some(k) => k,
        None => match install::create(HKCU, &path) {
            Some(k) => k,
            None => return false,
        },
    };
    k.set_raw(&e.name, e.ty, &e.data)
}

/// Applies validated entries over the current settings. On any failure the snapshot taken first
/// is written back, and values the failed import added are removed again. Nothing is deleted on
/// success: settings the file does not contain stay as they are.
pub fn apply(root: &str, entries: &[Entry]) -> Result<(), String> {
    apply_with(root, entries, write_entry)
}

fn apply_with(root: &str, entries: &[Entry], mut write: impl FnMut(&str, &Entry) -> bool) -> Result<(), String> {
    let snapshot = collect(root).unwrap_or_default();
    let before: std::collections::HashSet<(String, String)> = snapshot.iter().map(|e| (e.key.clone(), e.name.to_lowercase())).collect();
    let mut written: Vec<Entry> = Vec::new();
    let mut failed = None;
    for e in entries {
        if write(root, e) {
            written.push(e.clone());
        } else {
            failed = Some(e);
            break;
        }
    }
    let Some(f) = failed else { return Ok(()) };
    // Restore: every snapshotted value back, then remove what the failed import added.
    for e in &snapshot {
        let _ = write(root, e);
    }
    for e in &written {
        if !before.contains(&(e.key.clone(), e.name.to_lowercase()))
            && let Some(k) = install::open(HKCU, &full_key(root, &e.key), true)
        {
            let _ = k.delete_value(&e.name);
        }
    }
    Err(format!("could not write \"{}\"; the original settings were restored", f.name))
}

// ---- files -------------------------------------------------------------------------------------

pub fn export_to_file(root: &str, path: &Path) -> Result<(), String> {
    let entries = collect(root)?;
    let text = encode(root, &entries, crate::install::VERSION, crate::history::now_secs());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Reads, validates and applies a backup. A damaged or partial file never changes the settings.
pub fn import_from_file(root: &str, path: &Path) -> Result<usize, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let entries = decode(&text, root)?;
    apply(root, &entries)?;
    Ok(entries.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root(tag: &str) -> String {
        format!(r"Software\BatteryHub\BackupTest-{}-{}", tag, std::process::id())
    }

    fn cleanup(root: &str) {
        let _ = install::delete_tree(HKCU, root);
    }

    fn sz(data: &str) -> Vec<u8> {
        let w: Vec<u16> = data.encode_utf16().chain(std::iter::once(0)).collect();
        w.iter().flat_map(|c| c.to_le_bytes()).collect()
    }

    fn seed(root: &str) {
        let k = install::create(HKCU, root).unwrap();
        k.set_string("N9EqualizerV2", "2|FPS Games=2,2,1,0,-1,0,1,1,0,0|Main=-5,-4,-3,-2,-1,0,1,2,1,0|games=RainbowSix.exe,R6.exe|");
        k.set_raw("WidgetLeft", 4, &2u32.to_le_bytes());
        k.set_raw("SomeBinary", 3, &[0, 1, 2, 255]);
        k.set_string("Version", "9.9.9"); // installation metadata: must stay out of the backup
        drop(k);
        let t = install::create(HKCU, &format!(r"{root}\Thresholds")).unwrap();
        t.set_raw("mouse-key", 4, &20u32.to_le_bytes());
        drop(t);
        let n = install::create(HKCU, &format!(r"{root}\Names")).unwrap();
        n.set_string("dev", "Мышь \"Pro\" \\ 2");
    }

    #[test]
    fn round_trip_preserves_presets_games_thresholds_and_widget_settings() {
        let src = test_root("src");
        let dst = test_root("dst");
        cleanup(&src);
        cleanup(&dst);
        seed(&src);
        let entries = collect(&src).unwrap();
        // Installation metadata is not collected; the N9 presets, game rule and thresholds are.
        assert!(!entries.iter().any(|e| e.name == "Version"));
        assert!(entries.iter().any(|e| e.name == "N9EqualizerV2" && e.data == sz("2|FPS Games=2,2,1,0,-1,0,1,1,0,0|Main=-5,-4,-3,-2,-1,0,1,2,1,0|games=RainbowSix.exe,R6.exe|")));
        assert!(entries.iter().any(|e| e.key == "Thresholds" && e.name == "mouse-key"));
        let text = encode(&src, &entries, "0.1.0", 1_795_000_000);
        let back = decode(&text, &src).unwrap();
        assert_eq!(back, entries);
        // Apply into a fresh key: everything arrives, byte for byte.
        apply(&dst, &back).unwrap();
        assert_eq!(collect(&dst).unwrap(), entries);
        cleanup(&src);
        cleanup(&dst);
    }

    #[test]
    fn damaged_or_partial_files_change_nothing() {
        let root = test_root("damaged");
        cleanup(&root);
        seed(&root);
        let before = collect(&root).unwrap();
        let entries = collect(&root).unwrap();
        let good = encode(&root, &entries, "0.1.0", 1);
        let dir = std::env::temp_dir().join(format!("bh-backup-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let mut cases: Vec<String> = vec![
            good.replace("BHBK1", "BHBK2"),                          // wrong magic
            good[..good.len() / 2].to_string(),                      // truncated
            good.replace("sha256 ", "sha256 0"),                     // wrong checksum
            good.replacen("\nv ", "\nx ", 1),                        // unknown line
        ];
        // A valid checksum over a body with a forbidden path / type / duplicate.
        for bad_body in [
            format!("format 1\napp 0.1.0\ncreated 1\nroot {}\nv {}%5C..%5Cevil Name 4 00000000\n", penc(&root), ""),
            format!("format 1\napp 0.1.0\ncreated 1\nroot {}\nv  Name 99 00\n", penc(&root)),
            format!("format 1\napp 0.1.0\ncreated 1\nroot {}\nv  A 4 00000000\nv  A 4 01000000\n", penc(&root)),
            format!("format 1\napp 0.1.0\ncreated 1\nroot {}\nv  Version 1 0000\n", penc(&root)),
            format!("format 1\napp 0.1.0\ncreated 1\nroot {}\nv  A 4 0000\n", penc(&root)), // DWORD not 4 bytes
        ] {
            let sum = crate::update::sha256_hex(bad_body.as_bytes()).unwrap();
            cases.push(format!("{MAGIC}\nsha256 {sum}\n{bad_body}"));
        }
        for (i, text) in cases.iter().enumerate() {
            let p = dir.join(format!("bad-{i}.bhbackup"));
            std::fs::write(&p, text).unwrap();
            assert!(import_from_file(&root, &p).is_err(), "case {i} must be refused");
            assert_eq!(collect(&root).unwrap(), before, "case {i} changed the settings");
        }
        // A backup made for another settings key is refused too.
        let other = encode(&test_root("other"), &entries, "0.1.0", 1);
        let p = dir.join("other-root.bhbackup");
        std::fs::write(&p, other).unwrap();
        assert!(import_from_file(&root, &p).is_err());
        assert_eq!(collect(&root).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
        cleanup(&root);
    }

    #[test]
    fn a_failed_write_restores_the_original_settings() {
        let root = test_root("rollback");
        cleanup(&root);
        seed(&root);
        let before = collect(&root).unwrap();
        let mut entries = before.clone();
        // Change an existing value and add a new one; the writer fails on the new value.
        for e in &mut entries {
            if e.name == "WidgetLeft" {
                e.data = 3u32.to_le_bytes().to_vec();
            }
        }
        entries.push(Entry { key: String::new(), name: "BrandNew".into(), ty: 4, data: 1u32.to_le_bytes().to_vec() });
        let mut n = 0;
        let r = apply_with(&root, &entries, |root, e| {
            n += 1;
            if e.name == "BrandNew" { false } else { write_entry(root, e) }
        });
        assert!(r.is_err());
        assert_eq!(collect(&root).unwrap(), before, "the snapshot must be back, the added value gone");
        cleanup(&root);
    }

    #[test]
    fn import_keeps_settings_the_file_does_not_contain_and_never_touches_other_keys() {
        let root = test_root("merge");
        let outside = test_root("outside");
        cleanup(&root);
        cleanup(&outside);
        seed(&root);
        let entries = collect(&root).unwrap();
        // A setting added after the backup was made stays after the import.
        install::create(HKCU, &root).unwrap().set_raw("AddedLater", 4, &7u32.to_le_bytes());
        // A value outside the settings key (like the autostart entry) is never touched.
        install::create(HKCU, &outside).unwrap().set_string("Run", "keep me");
        apply(&root, &entries).unwrap();
        let now = collect(&root).unwrap();
        assert!(now.iter().any(|e| e.name == "AddedLater"));
        assert!(now.iter().any(|e| e.name == "N9EqualizerV2"));
        assert_eq!(install::open(HKCU, &outside, false).unwrap().get("Run").as_deref(), Some("keep me"));
        cleanup(&root);
        cleanup(&outside);
    }

    #[test]
    fn encoding_helpers() {
        assert_eq!(pdec(&penc("a b\\c%д")).as_deref(), Some("a b\\c%д"));
        assert_eq!(pdec("%ZZ"), None);
        assert_eq!(pdec("%4"), None);
        assert_eq!(unhex("0aFf").unwrap(), vec![0x0a, 0xff]);
        assert!(unhex("0").is_none() && unhex("zz").is_none());
        assert!(valid_key("Thresholds") && valid_key("A\\B"));
        assert!(!valid_key("") && !valid_key("\\A") && !valid_key("A\\") && !valid_key("A\\\\B") && !valid_key("..\\x") && !valid_key("A\\.."));
        assert!(valid_name("N9EqualizerV2") && !valid_name("") && !valid_name("a\nb"));
    }
}
