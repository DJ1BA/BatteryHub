//! Safe, read-only detection of Windows audio render outputs, as groundwork for a future
//! per-output equalizer. Nothing here changes volume, mute, effects, the default device or any
//! sound: it only enumerates active render endpoints and remembers an explicit user choice.
//! Applying any EQ later is a separate, opt-in step (see docs/EQ-EXPANSION.md).

use windows::Win32::Media::Audio::{DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED, STGM_READ};

/// One active render output, as Windows reports it (read-only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    /// Endpoint id (stable while the device is installed).
    pub id: String,
    pub name: String,
    /// Whether Windows currently uses it as the default multimedia render device.
    pub default: bool,
}

/// Enumerates active render outputs. Read-only; returns empty if WASAPI is unavailable.
pub fn render_outputs() -> Vec<Output> {
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let out = enumerate();
        if com {
            CoUninitialize();
        }
        out
    }
}

unsafe fn enumerate() -> Vec<Output> {
    use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
    use windows::Win32::System::Variant::VT_LPWSTR;
    unsafe {
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return Vec::new() };
        let default_id = en
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .ok()
            .and_then(|d| d.GetId().ok())
            .map(|pw| {
                let s = pw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(pw.0 as *const core::ffi::c_void));
                s
            })
            .unwrap_or_default();
        let Ok(coll) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return Vec::new() };
        let Ok(n) = coll.GetCount() else { return Vec::new() };
        let mut out = Vec::new();
        for i in 0..n {
            let Ok(dev) = coll.Item(i) else { continue };
            let Ok(pw) = dev.GetId() else { continue };
            let id = pw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pw.0 as *const core::ffi::c_void));
            let name = if let Ok(store) = dev.OpenPropertyStore(STGM_READ)
                && let Ok(mut pv) = store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME)
            {
                let s = if pv.Anonymous.Anonymous.vt == VT_LPWSTR {
                    windows::core::PCWSTR::from_raw(pv.Anonymous.Anonymous.Anonymous.pwszVal.0).to_string().unwrap_or_default()
                } else {
                    String::new()
                };
                let _ = PropVariantClear(&mut pv);
                s
            } else {
                String::new()
            };
            out.push(Output { default: id == default_id, id, name });
        }
        out
    }
}

/// PKEY_Device_FriendlyName (a45c254e-df1c-4efd-8020-67d146a850e0, pid 14).
const PKEY_DEVICE_FRIENDLY_NAME: windows::Win32::Foundation::PROPERTYKEY =
    windows::Win32::Foundation::PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };

// ---- explicit user choice (persisted; applies nothing) ----------------------------------------

const VALUE_ID: &str = "EqOutputId";
const VALUE_NAME: &str = "EqOutputName";

fn key() -> &'static str {
    crate::install::TASKBAR.settings_key
}

/// The endpoint id the user explicitly chose for a future EQ, if any.
pub fn chosen_id() -> Option<String> {
    crate::util::reg_get_string(key(), VALUE_ID).filter(|s| !s.is_empty())
}

/// The chosen endpoint's display name (for showing the choice without re-enumerating).
pub fn chosen_name() -> Option<String> {
    crate::util::reg_get_string(key(), VALUE_NAME).filter(|s| !s.is_empty())
}

/// Remember an explicit choice. Stores only the id/name; changes no audio setting.
pub fn choose(id: &str, name: &str) -> bool {
    crate::util::reg_set_string(key(), VALUE_ID, id) && crate::util::reg_set_string(key(), VALUE_NAME, name)
}

/// Forget the choice.
pub fn clear_choice() {
    crate::util::reg_delete_value(key(), VALUE_ID);
    crate::util::reg_delete_value(key(), VALUE_NAME);
}

/// The saved choice, but only if that endpoint is still present among `outputs` (pure).
pub fn selected<'a>(outputs: &'a [Output], saved: Option<&str>) -> Option<&'a Output> {
    saved.and_then(|id| outputs.iter().find(|o| o.id == id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outs() -> Vec<Output> {
        vec![
            Output { id: "{0}.a".into(), name: "Speakers (Realtek)".into(), default: true },
            Output { id: "{0}.b".into(), name: "N9 Ultra".into(), default: false },
        ]
    }

    #[test]
    fn selected_only_when_still_present() {
        let o = outs();
        assert_eq!(selected(&o, Some("{0}.b")).map(|x| x.name.as_str()), Some("N9 Ultra"));
        assert!(selected(&o, Some("{0}.gone")).is_none());
        assert!(selected(&o, None).is_none());
    }

    #[test]
    fn choice_round_trip_and_clear() {
        let before_id = chosen_id();
        let before_name = chosen_name();
        assert!(choose("{0}.test", "Test Output"));
        assert_eq!(chosen_id().as_deref(), Some("{0}.test"));
        assert_eq!(chosen_name().as_deref(), Some("Test Output"));
        clear_choice();
        assert!(chosen_id().is_none() && chosen_name().is_none());
        // Restore whatever the user had.
        if let (Some(i), Some(n)) = (before_id, before_name) {
            choose(&i, &n);
        }
    }
}
