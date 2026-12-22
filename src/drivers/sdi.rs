//! SetupAPI helpers for device-node properties (used by the Bluetooth fallback and AirPods).
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA, SP_DEVINFO_DATA, SetupDiCreateDeviceInfoList, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceInterfaceDetailW, SetupDiGetDevicePropertyW,
    SetupDiOpenDeviceInterfaceW,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_ContainerId, DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST, DEVPROP_TYPE_UINT32,
    DEVPROPTYPE,
};
use windows::Win32::Foundation::DEVPROPKEY;
use windows::Win32::System::Com::StringFromGUID2;
use windows::core::{GUID, HSTRING, PCWSTR};

use crate::util::from_wide;

pub const fn key(d1: u32, d2: u16, d3: u16, d4: [u8; 8], pid: u32) -> DEVPROPKEY {
    DEVPROPKEY { fmtid: GUID { data1: d1, data2: d2, data3: d3, data4: d4 }, pid }
}

/// Bluetooth battery level Windows reads over HFP / GATT Battery Service.
pub const BT_BATTERY: DEVPROPKEY = key(0x104EA319, 0x6EE2, 0x4701, [0xBD, 0x47, 0x8D, 0xDB, 0xF4, 0x25, 0xBB, 0xE5], 2);
pub const IS_CONNECTED: DEVPROPKEY = key(0x83DA6326, 0x97A6, 0x4088, [0x94, 0x53, 0xA1, 0x92, 0x3F, 0x57, 0x3B, 0x29], 15);
pub const CLASS_OF_DEVICE: DEVPROPKEY = key(0x2BD67D8B, 0x8BEB, 0x48D5, [0x87, 0xE0, 0x6C, 0xDA, 0x34, 0x28, 0x04, 0x0A], 10);

pub fn guid_string(g: &GUID) -> String {
    let mut buf = [0u16; 64];
    unsafe { StringFromGUID2(g, &mut buf) };
    from_wide(&buf)
}

pub struct DevSet(HDEVINFO);

pub struct DevNode<'a> {
    set: &'a DevSet,
    pub data: SP_DEVINFO_DATA,
    pub instance_id: String,
}

impl DevSet {
    /// All present device nodes, optionally limited to one enumerator ("BTHENUM").
    pub fn present(enumerator: Option<&str>) -> Option<Self> {
        let e = enumerator.map(HSTRING::from);
        let p = e.as_ref().map(|h| PCWSTR(h.as_ptr())).unwrap_or(PCWSTR::null());
        unsafe { SetupDiGetClassDevsW(None, p, None, DIGCF_ALLCLASSES | DIGCF_PRESENT).ok().map(DevSet) }
    }

    pub fn nodes(&self) -> Vec<DevNode<'_>> {
        self.nodes_with_status().0
    }

    /// Partial nodes are still useful for display. Cache eviction requires a complete snapshot.
    pub(crate) fn nodes_with_status(&self) -> (Vec<DevNode<'_>>, bool) {
        let mut complete = true;
        let mut out = Vec::new();
        let mut i = 0;
        loop {
            let mut dd = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
            if let Err(err) = unsafe { SetupDiEnumDeviceInfo(self.0, i, &mut dd) } {
                complete &= err.code() == windows::Win32::Foundation::ERROR_NO_MORE_ITEMS.to_hresult();
                break;
            }
            i += 1;
            let mut inst = [0u16; 512];
            if unsafe { SetupDiGetDeviceInstanceIdW(self.0, &dd, Some(&mut inst), None) }.is_err() {
                complete = false;
                continue;
            }
            out.push(DevNode { set: self, data: dd, instance_id: from_wide(&inst) });
        }
        (out, complete)
    }
}

impl Drop for DevSet {
    fn drop(&mut self) {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

impl DevNode<'_> {
    fn raw(&self, key: &DEVPROPKEY, buf: &mut [u8]) -> Option<DEVPROPTYPE> {
        let mut t = DEVPROPTYPE::default();
        unsafe { SetupDiGetDevicePropertyW(self.set.0, &self.data, key, &mut t, Some(buf), None, 0) }.ok().map(|_| t)
    }

    pub fn string(&self, key: &DEVPROPKEY) -> Option<String> {
        let mut buf = [0u8; 512];
        let t = self.raw(key, &mut buf[..510])?;
        if t != DEVPROP_TYPE_STRING && t != DEVPROP_TYPE_STRING_LIST {
            return None;
        }
        let w: Vec<u16> = buf.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        Some(from_wide(&w)).filter(|s| !s.is_empty())
    }

    pub fn guid(&self, key: &DEVPROPKEY) -> Option<GUID> {
        let mut buf = [0u8; 16];
        // GUID is #[repr(C)] and 16 bytes: read it straight from the property buffer.
        (self.raw(key, &mut buf)? == DEVPROP_TYPE_GUID).then(|| unsafe { std::ptr::read_unaligned(buf.as_ptr() as *const GUID) })
    }

    pub fn container(&self) -> Option<String> {
        self.guid(&DEVPKEY_Device_ContainerId).map(|g| guid_string(&g))
    }

    pub fn boolean(&self, key: &DEVPROPKEY) -> Option<bool> {
        let mut buf = [0u8; 1];
        (self.raw(key, &mut buf)? == DEVPROP_TYPE_BOOLEAN).then_some(buf[0] != 0)
    }

    pub fn byte(&self, key: &DEVPROPKEY) -> Option<u8> {
        let mut buf = [0u8; 1];
        (self.raw(key, &mut buf)? == DEVPROP_TYPE_BYTE).then_some(buf[0])
    }

    pub fn u32(&self, key: &DEVPROPKEY) -> Option<u32> {
        let mut buf = [0u8; 4];
        (self.raw(key, &mut buf)? == DEVPROP_TYPE_UINT32).then_some(u32::from_le_bytes(buf))
    }
}

/// Container ids by interface path. A path names one device instance, and its container never
/// changes, so the SetupAPI lookup is done once per path (cleared on every HID rescan).
static CONTAINERS: std::sync::Mutex<Option<std::collections::HashMap<String, Option<String>>>> = std::sync::Mutex::new(None);

pub fn forget_containers() {
    if let Ok(mut c) = CONTAINERS.lock() {
        *c = None;
    }
}

/// Container id of the physical device a device interface (e.g. a HID path) belongs to (cached).
pub fn container_of_interface(path: &str) -> Option<String> {
    if let Ok(c) = CONTAINERS.lock()
        && let Some(hit) = c.as_ref().and_then(|m| m.get(path))
    {
        return hit.clone();
    }
    let found = lookup_container(path);
    if let Ok(mut c) = CONTAINERS.lock() {
        c.get_or_insert_with(Default::default).insert(path.to_string(), found.clone());
    }
    found
}

fn lookup_container(path: &str) -> Option<String> {
    unsafe {
        let di = SetupDiCreateDeviceInfoList(None, None).ok()?;
        let set = DevSet(di);
        let mut ifd = SP_DEVICE_INTERFACE_DATA { cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
        SetupDiOpenDeviceInterfaceW(set.0, &HSTRING::from(path), 0, Some(&mut ifd)).ok()?;
        let mut dd = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        let _ = SetupDiGetDeviceInterfaceDetailW(set.0, &ifd, None, 0, None, Some(&mut dd));
        if dd.DevInst == 0 {
            return None;
        }
        let node = DevNode { set: &set, data: dd, instance_id: String::new() };
        node.container()
    }
}

/// What the PnP parent chain of a device interface proves about its source and transport.
/// Instance ids are kept in memory only; diagnostics and exports never show them (they carry
/// serial numbers and Bluetooth addresses).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ancestry {
    /// A root-enumerated ancestor (`ROOT\...`, e.g. a virtual gamepad bus): the device is created
    /// by software, not attached to a physical host controller.
    pub virtual_bus: bool,
    /// A Bluetooth HID ancestor (`BTHENUM\...` / `BTHLEDEVICE\...`): the link is Bluetooth.
    pub bluetooth: bool,
    /// The physical classic Bluetooth device address, if the full parent chain contains it.
    pub bluetooth_address: Option<String>,
    /// A USB ancestor without a virtual bus: the link is a physical USB chain.
    pub usb: bool,
}

/// Classifies a chain of instance ids (interface devnode first, root last). Pure: unit-tested with
/// real-world chains, including a virtual bus that presents a fake USB root hub.
pub fn classify_chain<'a>(chain: impl IntoIterator<Item = &'a str>) -> Ancestry {
    let mut a = Ancestry::default();
    let mut conflicting_address = false;
    for id in chain {
        let u = id.to_ascii_uppercase();
        // Every physical chain ends at the normal tree root ROOT\ACPI_HAL\0000; that is NOT a
        // virtual bus. A root-enumerated device under any other enumerator (ROOT\USB\0000 for
        // ViGEm, ROOT\SYSTEM\..., etc.) is a software-created bus.
        if u.starts_with("ROOT\\") && !u.starts_with("ROOT\\ACPI_HAL\\") {
            a.virtual_bus = true;
        } else if u.starts_with("BTHENUM\\") || u.starts_with("BTHLEDEVICE\\") || u.starts_with("BTHLE\\") {
            a.bluetooth = true;
            let address = u.strip_prefix("BTHENUM\\DEV_").and_then(|id| id.split_once('\\').map(|(addr, _)| addr))
                .or_else(|| u.strip_prefix("BTHENUM\\{").and_then(|id| id.strip_suffix("_C00000000"))
                    .and_then(|id| id.rsplit_once('&').map(|(_, addr)| addr)));
            if let Some(address) = address
                && address.len() == 12 && address.bytes().all(|b| b.is_ascii_hexdigit()) && address != "000000000000" && address != "FFFFFFFFFFFF"
            {
                let address = address.to_ascii_lowercase();
                conflicting_address |= a.bluetooth_address.as_ref().is_some_and(|known| known != &address);
                a.bluetooth_address = Some(address);
            }
        } else if u.starts_with("USB\\") {
            a.usb = true;
        }
    }
    // A Bluetooth controller's radio is itself USB: the BT ancestor is what names the transport.
    if a.bluetooth {
        a.usb = false;
    }
    if a.virtual_bus || conflicting_address {
        a.bluetooth_address = None;
    }
    a
}

/// Ancestry by interface path, cached like the container id (cleared on every HID rescan).
static ANCESTRY: std::sync::Mutex<Option<std::collections::HashMap<String, Option<Ancestry>>>> = std::sync::Mutex::new(None);

pub fn forget_ancestry() {
    if let Ok(mut c) = ANCESTRY.lock() {
        *c = None;
    }
}

pub fn ancestry_of_interface(path: &str) -> Option<Ancestry> {
    if let Ok(c) = ANCESTRY.lock()
        && let Some(hit) = c.as_ref().and_then(|m| m.get(path))
    {
        return hit.clone();
    }
    let found = lookup_ancestry(path);
    if let Ok(mut c) = ANCESTRY.lock() {
        c.get_or_insert_with(Default::default).insert(path.to_string(), found.clone());
    }
    found
}

fn devinst_of_interface(path: &str) -> Option<u32> {
    unsafe {
        let di = SetupDiCreateDeviceInfoList(None, None).ok()?;
        let set = DevSet(di);
        let mut ifd = SP_DEVICE_INTERFACE_DATA { cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
        SetupDiOpenDeviceInterfaceW(set.0, &HSTRING::from(path), 0, Some(&mut ifd)).ok()?;
        let mut dd = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        let _ = SetupDiGetDeviceInterfaceDetailW(set.0, &ifd, None, 0, None, Some(&mut dd));
        (dd.DevInst != 0).then_some(dd.DevInst)
    }
}

/// Walks the PnP parent chain from a devnode, collecting instance ids up to (not including) the
/// HTREE root. Returns None unless the walk actually reaches the root: a truncated walk proves
/// nothing about the source.
fn chain_from(start: u32) -> Option<Vec<String>> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{CM_Get_Device_IDW, CM_Get_Parent, CR_SUCCESS};
    let mut inst = start;
    let mut chain: Vec<String> = Vec::new();
    // HID -> interface -> device -> hub -> bus -> host controller -> ACPI -> HTREE: well under 24.
    for _ in 0..24 {
        let mut buf = [0u16; 512];
        if unsafe { CM_Get_Device_IDW(inst, &mut buf, 0) } != CR_SUCCESS {
            break;
        }
        let id = from_wide(&buf);
        if id.is_empty() || id.to_ascii_uppercase().starts_with("HTREE\\") {
            break;
        }
        chain.push(id);
        let mut parent = 0u32;
        if unsafe { CM_Get_Parent(&mut parent, inst, 0) } != CR_SUCCESS || parent == 0 || parent == inst {
            break;
        }
        inst = parent;
    }
    if chain.is_empty() {
        return None;
    }
    let mut root_buf = [0u16; 512];
    let reached_root = unsafe { CM_Get_Device_IDW(inst, &mut root_buf, 0) } == CR_SUCCESS && from_wide(&root_buf).to_ascii_uppercase().starts_with("HTREE\\");
    reached_root.then_some(chain)
}

fn lookup_ancestry(path: &str) -> Option<Ancestry> {
    let inst = devinst_of_interface(path)?;
    chain_from(inst).map(|c| classify_chain(c.iter().map(String::as_str)))
}

/// Locates a devnode by instance id and returns its raw parent chain (interface devnode first,
/// root last). Diagnostics use this to show why a device is classified as it is.
pub fn devnode_chain(instance_id: &str) -> Option<Vec<String>> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{CM_Locate_DevNodeW, CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS};
    let wide: Vec<u16> = instance_id.encode_utf16().chain(std::iter::once(0)).collect();
    let mut inst = 0u32;
    if unsafe { CM_Locate_DevNodeW(&mut inst, PCWSTR(wide.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) } != CR_SUCCESS {
        return None;
    }
    chain_from(inst)
}

/// Ancestry of a device node named by its instance id (not an interface path). Used to classify a
/// physical controller whose HID interface a filter driver hides from this process: the devnode is
/// still present in PnP even when its interface is not enumerable.
pub fn ancestry_of_devnode(instance_id: &str) -> Option<Ancestry> {
    devnode_chain(instance_id).map(|c| classify_chain(c.iter().map(String::as_str)))
}
