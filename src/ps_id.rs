//! Verified physical identity of Sony DualSense / DualSense Edge controllers for the
//! quick-sleep rule.
//!
//! A controller's row/history key depends on the source: DSX reports `ps:dsx:<mac>` (or
//! `ps:dsx:idx<n>` without a MAC), direct HID reports `ps:<pid>:<hash of the interface path>`.
//! When the reading moves between DSX and HID (USB / Bluetooth, HidHide, a restart), the rule's
//! selection must follow the physical controller, not the row key. The shared fact is the
//! controller's own six-byte address: DSX reports it, and the physical controller confirms it
//! through the read-only pairing-info feature report (drivers::playstation). Names, PIDs, HID
//! paths, DSX indexes and percentages alone never prove identity; without a verified address on
//! both sides the previous key-only behaviour is kept.

use std::sync::Mutex;

use crate::device::DeviceStatus;
use crate::drivers::dsx;
use crate::{install, util};

const SETTINGS: &str = install::TASKBAR.settings_key;
const VALUE: &str = "PsVerifiedIds";
/// Bound the persisted map: one entry per HID interface key ever verified, oldest dropped first.
const MAX_ENTRIES: usize = 64;

/// The verified identity of a DualSense / DualSense Edge: "<pid hex>:<mac hex12>". Other models
/// (DualShock 4 and the rest) keep the existing key-only behaviour.
pub fn id_of(pid: u16, mac: &str) -> Option<String> {
    if !matches!(pid, 0x0CE6 | 0x0DF2) {
        return None;
    }
    dsx::canonical_mac(mac).map(|m| format!("{pid:04x}:{m}"))
}

/// The MAC a saved DSX row key carries (`ps:dsx:<mac>`); None for index keys and other rows.
pub fn key_mac(key: &str) -> Option<String> {
    dsx::canonical_mac(key.strip_prefix("ps:dsx:")?)
}

/// Splits a stored identity into (pid, canonical MAC); None when it is not a valid one.
/// The PID is exactly the four hex digits `id_of` writes, so equal devices compare equal.
pub(crate) fn parse_id(id: &str) -> Option<(u16, &str)> {
    let (pid, mac) = id.split_once(':')?;
    if pid.len() != 4 {
        return None;
    }
    let pid = u16::from_str_radix(pid, 16).ok()?;
    let canonical = dsx::canonical_mac(mac)?;
    (canonical == mac && matches!(pid, 0x0CE6 | 0x0DF2)).then_some((pid, mac))
}

/// What one key (a live row or a saved selection) proves about its physical controller.
pub(crate) enum Claim {
    /// Model and confirmed address.
    Id(String),
    /// A DSX key's address without a model (the key carries no PID).
    Mac(String),
}

pub(crate) fn claim_of(readings: &[DeviceStatus], ids: &[(String, String)], key: &str) -> Option<Claim> {
    if let Some(row) = readings.iter().find(|r| r.key == key) {
        // A live row speaks for itself: an unverified current reading is not backed by an old
        // persisted identity, because the interface may now belong to another controller.
        return row.verified_id.clone().map(Claim::Id);
    }
    if let Some((_, id)) = ids.iter().find(|(k, _)| k == key) {
        return Some(Claim::Id(id.clone()));
    }
    key_mac(key).map(Claim::Mac)
}

/// Whether two keys name the same physical controller by verified identity. Equal keys are
/// trivially the same device; without a proven address on either side nothing is guessed.
/// A model-less DSX claim matches only while no live reading attributes that address to a
/// different model (conflicting data keeps the devices apart).
pub fn same_device(readings: &[DeviceStatus], ids: &[(String, String)], a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (Some(x), Some(y)) = (claim_of(readings, ids, a), claim_of(readings, ids, b)) else { return false };
    claims_match(readings, &x, &y)
}

/// Whether two identity claims name one physical controller. Two confirmed identities match only
/// when equal; a model-less DSX address matches a confirmed identity only while no live reading
/// attributes that address to a different model. Conflicting claims never match.
pub(crate) fn claims_match(readings: &[DeviceStatus], a: &Claim, b: &Claim) -> bool {
    match (a, b) {
        (Claim::Id(x), Claim::Id(y)) => x == y,
        (Claim::Id(id), Claim::Mac(mac)) | (Claim::Mac(mac), Claim::Id(id)) => {
            let Some((pid, m)) = parse_id(id) else { return false };
            m == mac && !readings.iter().any(|r| r.verified_id.as_deref().and_then(parse_id).is_some_and(|(p, m2)| m2 == mac && p != pid))
        }
        (Claim::Mac(x), Claim::Mac(y)) => x == y,
    }
}

// ---- persisted verified identities (HID row key -> identity) -----------------------------------
//
// A direct-HID row key is a hash of the interface path and carries no address, so a cold start
// that sees only DSX needs the map written while the controller was readable over HID. DSX keys
// carry their MAC themselves and need no entry.

static IDS: Mutex<Option<Vec<(String, String)>>> = Mutex::new(None);

/// The persisted verified identities, loaded once per process.
pub fn load() -> Vec<(String, String)> {
    if let Ok(cache) = IDS.lock()
        && let Some(ids) = cache.as_ref()
    {
        return ids.clone();
    }
    let ids = read_registry();
    if let Ok(mut cache) = IDS.lock() {
        *cache = Some(ids.clone());
    }
    ids
}

fn read_registry() -> Vec<(String, String)> {
    let Some((1, data)) = install::open(install::HKCU, SETTINGS, false).and_then(|k| k.raw_value(VALUE)) else { return Vec::new() };
    let wide: Vec<_> = data.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    decode(&util::from_wide(&wide)).unwrap_or_default()
}

/// Records a freshly verified identity for a row key and persists the map (best effort: a failed
/// write leaves the previous map in place and is retried on the next verification).
pub fn remember(key: &str, id: &str) {
    if parse_id(id).is_none() {
        return;
    }
    let mut ids = load();
    if ids.iter().any(|(k, v)| k == key && v == id) {
        return;
    }
    ids.retain(|(k, _)| k != key);
    ids.push((key.to_owned(), id.to_owned()));
    if ids.len() > MAX_ENTRIES {
        ids.drain(..ids.len() - MAX_ENTRIES);
    }
    let saved = install::create(install::HKCU, SETTINGS).is_some_and(|k| k.set_string(VALUE, &encode(&ids)) && k.flush());
    if saved && let Ok(mut cache) = IDS.lock() {
        *cache = Some(ids);
    }
}

pub(crate) fn encode(ids: &[(String, String)]) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for (k, v) in ids {
        let _ = write!(out, "{}:{k}{}:{v}", k.len(), v.len());
    }
    out
}

pub(crate) fn decode(mut value: &str) -> Option<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    while !value.is_empty() {
        let (len, rest) = value.split_once(':')?;
        let len = len.parse::<usize>().ok()?;
        let (key, rest) = rest.split_at_checked(len)?;
        let (len, rest) = rest.split_once(':')?;
        let len = len.parse::<usize>().ok()?;
        let (id, tail) = rest.split_at_checked(len)?;
        if key.is_empty() || parse_id(id).is_none() {
            return None;
        }
        match out.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = id.to_owned(),
            None => out.push((key.to_owned(), id.to_owned())),
        }
        value = tail;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: &str = "581031bffced";
    const OTHER: &str = "581031bffcee";

    fn row(key: &str, id: Option<&str>) -> DeviceStatus {
        DeviceStatus { key: key.into(), verified_id: id.map(str::to_owned), ..Default::default() }
    }

    fn dsx_row(mac: &str) -> DeviceStatus {
        let d = dsx::DsxDevice { index: 0, mac: mac.into(), pid: 0x0CE6, link: None, battery: Some(40) };
        row(&dsx::row_key(&d), id_of(d.pid, &d.mac).as_deref())
    }

    fn hid_row(path: &str, id: Option<&str>) -> DeviceStatus {
        row(&format!("ps:0ce6:{}", util::fnv1a(path)), id)
    }

    #[test]
    fn identity_is_only_for_dualsense_models_with_a_valid_address() {
        assert_eq!(id_of(0x0CE6, "58:10:31:BF:FC:ED").as_deref(), Some("0ce6:581031bffced"));
        assert_eq!(id_of(0x0DF2, MAC).as_deref(), Some("0df2:581031bffced"));
        for pid in [0x05C4, 0x09CC, 0x0BA0, 0x0000] {
            assert_eq!(id_of(pid, MAC), None);
        }
        for bad in ["", "000000000000", "ffffffffffff", "XX", "581031bffce"] {
            assert_eq!(id_of(0x0CE6, bad), None);
        }
    }

    #[test]
    fn only_dsx_mac_keys_carry_an_address() {
        assert_eq!(key_mac("ps:dsx:581031bffced").as_deref(), Some(MAC));
        assert_eq!(key_mac("ps:dsx:idx0"), None);
        assert_eq!(key_mac("ps:dsx:XX"), None);
        assert_eq!(key_mac("ps:0ce6:12345"), None);
        assert_eq!(key_mac("rapoo:1417"), None);
    }

    #[test]
    fn the_same_controller_matches_across_sources_and_models_stay_apart() {
        let id = id_of(0x0CE6, MAC).unwrap();
        let dsx = dsx_row("58:10:31:BF:FC:ED");
        let usb = hid_row(r"\\?\hid#usb#aaa", Some(&id));
        let bt = hid_row(r"\\?\hid#bt#bbb", Some(&id));
        let readings = vec![dsx.clone(), usb.clone(), bt.clone()];
        // DSX row <-> either HID row of the same controller, and USB <-> Bluetooth.
        assert!(same_device(&readings, &[], &dsx.key, &usb.key));
        assert!(same_device(&readings, &[], &usb.key, &dsx.key));
        assert!(same_device(&readings, &[], &usb.key, &bt.key));
        // A saved DSX key (MAC only, no model) matches the live HID row of that address.
        assert!(same_device(&readings, &[], "ps:dsx:581031bffced", &usb.key));
        // A different controller never matches, whatever the source.
        let other = hid_row(r"\\?\hid#usb#ccc", Some(&id_of(0x0CE6, OTHER).unwrap()));
        assert!(!same_device(&[usb.clone(), other.clone()], &[], &usb.key, &other.key));
        assert!(!same_device(&[dsx.clone(), other.clone()], &[], "ps:dsx:581031bffced", &other.key));
        // The same address claimed by two models is ambiguous: no transfer.
        let edge = hid_row(r"\\?\hid#usb#ddd", Some(&id_of(0x0DF2, MAC).unwrap()));
        assert!(!same_device(&[usb.clone(), edge.clone()], &[], "ps:dsx:581031bffced", &usb.key));
        assert!(!same_device(&[usb.clone(), edge], &[], &usb.key, "ps:dsx:581031bffced"));
        // Without a verified address nothing is guessed.
        let plain = hid_row(r"\\?\hid#usb#eee", None);
        assert!(!same_device(&[plain.clone(), dsx.clone()], &[], &plain.key, &dsx.key));
        assert!(!same_device(&[plain.clone()], &[], &plain.key, "ps:dsx:581031bffced"));
        // Equal keys are the same device even without any identity.
        assert!(same_device(&[plain.clone()], &[], &plain.key, &plain.key));
    }

    #[test]
    fn a_persisted_hid_identity_matches_dsx_on_a_cold_start_and_offline_keys() {
        let id = id_of(0x0CE6, MAC).unwrap();
        let usb = hid_row(r"\\?\hid#usb#aaa", Some(&id));
        let ids = vec![(usb.key.clone(), id.clone())];
        // Only DSX is visible after a restart: the saved HID key still names this controller.
        let dsx = dsx_row("58:10:31:BF:FC:ED");
        assert!(same_device(&[dsx.clone()], &ids, &usb.key, &dsx.key));
        assert!(same_device(&[dsx.clone()], &ids, &dsx.key, &usb.key));
        // Two offline saved keys (DSX MAC key + persisted HID key) name one device.
        assert!(same_device(&[], &ids, "ps:dsx:581031bffced", &usb.key));
        // A persisted identity of another controller does not match.
        let other_ids = vec![(usb.key.clone(), id_of(0x0CE6, OTHER).unwrap())];
        assert!(!same_device(&[dsx.clone()], &other_ids, &usb.key, &dsx.key));
        // An old HID key with no persisted identity keeps the key-only behaviour.
        assert!(!same_device(&[dsx], &[], "ps:0ce6:999", "ps:dsx:581031bffced"));
    }

    #[test]
    fn persisted_identities_round_trip_and_malformed_data_is_rejected() {
        let ids = vec![("ps:0ce6:123".to_string(), "0ce6:581031bffced".to_string()), ("ps:0df2:456".to_string(), "0df2:581031bffcee".to_string())];
        assert_eq!(decode(&encode(&ids)), Some(ids.clone()));
        assert_eq!(decode(""), Some(Vec::new()));
        for bad in ["x", "3:abc", "11:ps:0ce6:123", "11:ps:0ce6:1234:bad", "11:ps:0ce6:12317:0ce6:581031bffcex"] {
            assert_eq!(decode(bad), None, "{bad}");
        }
        // A repeated key keeps the last identity.
        let dup = "11:ps:0ce6:12317:0ce6:581031bffced11:ps:0ce6:12317:0ce6:581031bffcee";
        assert_eq!(decode(dup), Some(vec![("ps:0ce6:123".to_string(), "0ce6:581031bffcee".to_string())]));
        // Only valid identities are accepted.
        assert!(parse_id("0ce6:581031bffced").is_some());
        assert!(parse_id("0df2:581031bffced").is_some());
        for bad in ["05c4:581031bffced", "0ce6:000000000000", "0ce6:ffffffffffff", "0ce6:581031bffc", "ce6:581031bffced", "581031bffced"] {
            assert!(parse_id(bad).is_none(), "{bad}");
        }
    }
}
