//! The devices Windows plays to and records from. It keeps two defaults of each kind, one for sound and one for
//! calls, which programs such as Discord and Teams go by. Settings changes them one at a time and far apart, so a
//! headset is often the default for only one of the two.
//!
//! Windows says which devices there are, but offers programs no way to choose one. What is there is an interface
//! Microsoft doesn't document, which the programs that switch devices go through.

use std::io;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
    eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, PCWSTR, PWSTR};

use crate::{applog, sandbox};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Speakers,
    Microphones,
}

/// What a device is the default for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// All but calls. Settings always sets this and `Media` together, and so does the app.
    Sound,
    /// Music and films alone, which another program may have given a device of their own.
    Media,
    Calls,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// What Windows calls it, such as {0.0.0.00000000}.{6f0b…}.
    pub id: String,
    /// What Settings calls it, such as Headphones (USB Audio).
    pub name: String,
    pub for_sound: bool,
    pub for_calls: bool,
}

impl Kind {
    fn flow(self) -> EDataFlow {
        match self {
            Kind::Speakers => eRender,
            Kind::Microphones => eCapture,
        }
    }

    /// What the list of changes and a sandbox file it under.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Speakers => "speakers",
            Kind::Microphones => "microphones",
        }
    }

    pub fn from_name(name: &str) -> Option<Kind> {
        [Kind::Speakers, Kind::Microphones].into_iter().find(|kind| kind.name() == name)
    }
}

impl Use {
    fn roles(self) -> &'static [ERole] {
        match self {
            Use::Sound => &[eConsole, eMultimedia],
            Use::Media => &[eMultimedia],
            Use::Calls => &[eCommunications],
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Use::Sound => "sound",
            Use::Media => "media",
            Use::Calls => "calls",
        }
    }

    pub fn from_name(name: &str) -> Option<Use> {
        [Use::Sound, Use::Media, Use::Calls].into_iter().find(|used| used.name() == name)
    }
}

/// The devices that are plugged in and not turned off, by name. None are found where Windows' sound isn't running.
pub fn devices(kind: Kind) -> Vec<Device> {
    let found = with_com(|| {
        // SAFETY: COM is started on this thread, says `with_com`, for as long as this runs.
        unsafe { find(kind) }
    });
    found.unwrap_or_else(|error| {
        applog::warning("sound", format!("Couldn't list the {}: {error}", kind.name()));
        Vec::new()
    })
}

/// The device that is the default now, None without one.
pub fn default_of(kind: Kind, used: Use) -> Option<String> {
    if let Some(id) = sandbox::pretended(&pretended(kind, used)) {
        return Some(id);
    }
    // SAFETY: COM is started on this thread, says `with_com`, for as long as this runs.
    with_com(|| unsafe { default_id(&enumerator()?, kind, used) }).ok()
}

/// Makes the device the default, as Settings does.
pub fn make_default(kind: Kind, used: Use, id: &str) -> io::Result<()> {
    if sandbox::on() {
        sandbox::pretend(&pretended(kind, used), id);
        if used == Use::Sound {
            sandbox::pretend(&pretended(kind, Use::Media), id);
        }
        return Ok(());
    }
    // No test may change what this PC plays to.
    if cfg!(test) {
        return Err(io::Error::other("not in a test"));
    }
    with_com(|| {
        let id = HSTRING::from(id);
        // SAFETY: COM is started on this thread. The id ends with a zero and outlives the calls.
        unsafe {
            let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
            used.roles().iter().try_for_each(|&role| policy.set_default_endpoint(PCWSTR(id.as_ptr()), role).ok())
        }
    })
    .map_err(io::Error::from)
}

fn pretended(kind: Kind, used: Use) -> String {
    format!("{} for {}", kind.name(), used.name())
}

fn with_com<T>(work: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
    // SAFETY: COM is started on this thread and stopped only if it started here, after `work` has dropped its last
    // interface. An error of its own holds no object of COM's once it is made from its code alone.
    unsafe {
        let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = work().map_err(|error| windows::core::Error::from_hresult(error.code()));
        if started {
            CoUninitialize();
        }
        result
    }
}

/// # Safety
///
/// COM is started on this thread.
unsafe fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    // SAFETY: COM is started, says the caller.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// # Safety
///
/// COM is started on this thread.
unsafe fn find(kind: Kind) -> windows::core::Result<Vec<Device>> {
    // SAFETY: COM is started, says the caller.
    unsafe {
        let all = enumerator()?;
        let default = |used| sandbox::pretended(&pretended(kind, used)).or_else(|| default_id(&all, kind, used).ok());
        let (sound, calls) = (default(Use::Sound), default(Use::Calls));
        let active = all.EnumAudioEndpoints(kind.flow(), DEVICE_STATE_ACTIVE)?;
        let mut devices = Vec::new();
        for index in 0..active.GetCount()? {
            // One pulled out just now is left out.
            let Ok(device) = active.Item(index) else { continue };
            let (Ok(id), Ok(name)) = (id_of(&device), name_of(&device)) else { continue };
            let is = |default: &Option<String>| default.as_ref() == Some(&id);
            devices.push(Device { for_sound: is(&sound), for_calls: is(&calls), id, name });
        }
        devices.sort_by_key(|device| device.name.to_lowercase());
        Ok(devices)
    }
}

/// # Safety
///
/// COM is started on this thread.
unsafe fn default_id(all: &IMMDeviceEnumerator, kind: Kind, used: Use) -> windows::core::Result<String> {
    // SAFETY: COM is started, says the caller.
    unsafe { id_of(&all.GetDefaultAudioEndpoint(kind.flow(), used.roles()[0])?) }
}

/// # Safety
///
/// COM is started on this thread.
unsafe fn id_of(device: &IMMDevice) -> windows::core::Result<String> {
    // SAFETY: COM is started, says the caller. The text is Windows' until it is given back, once.
    unsafe {
        let id: PWSTR = device.GetId()?;
        let text = String::from_utf16_lossy(id.as_wide());
        CoTaskMemFree(Some(id.as_ptr().cast_const().cast()));
        Ok(text)
    }
}

/// # Safety
///
/// COM is started on this thread.
unsafe fn name_of(device: &IMMDevice) -> windows::core::Result<String> {
    // SAFETY: COM is started, says the caller. The value frees itself.
    unsafe { Ok(device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string()) }
}

const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Only its last call but one is made here. The others hold its place.
#[windows_core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn get_mix_format(&self, id: PCWSTR, format: *mut *mut u8) -> HRESULT;
    fn get_device_format(&self, id: PCWSTR, of_driver: i32, format: *mut *mut u8) -> HRESULT;
    fn reset_device_format(&self, id: PCWSTR) -> HRESULT;
    fn set_device_format(&self, id: PCWSTR, endpoint: *mut u8, mix: *mut u8) -> HRESULT;
    fn get_processing_period(&self, id: PCWSTR, of_driver: i32, usual: *mut i64, least: *mut i64) -> HRESULT;
    fn set_processing_period(&self, id: PCWSTR, period: *mut i64) -> HRESULT;
    fn get_share_mode(&self, id: PCWSTR, mode: *mut u8) -> HRESULT;
    fn set_share_mode(&self, id: PCWSTR, mode: *mut u8) -> HRESULT;
    fn get_property_value(&self, id: PCWSTR, of_effects: i32, key: *const PROPERTYKEY, value: *mut u8) -> HRESULT;
    fn set_property_value(&self, id: PCWSTR, of_effects: i32, key: *const PROPERTYKEY, value: *mut u8) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
    fn set_endpoint_visibility(&self, id: PCWSTR, visible: i32) -> HRESULT;
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

    use super::*;

    /// Looks at this PC's devices, which changes nothing, and asks the undocumented interface for the name of each
    /// with the calls just before the one that is used, which shows that they are where this app takes them to be:
    /// cargo nextest run --run-ignored only look_at_this_pcs_devices --no-capture
    #[test]
    #[ignore]
    fn look_at_this_pcs_devices() {
        for kind in [Kind::Speakers, Kind::Microphones] {
            let started = std::time::Instant::now();
            let devices = devices(kind);
            println!("{} in {:?}", kind.name(), started.elapsed());
            for device in devices {
                println!("  {} sound={} calls={}", device.name, device.for_sound, device.for_calls);
                let id = HSTRING::from(device.id.as_str());
                let name = with_com(|| {
                    let mut value = PROPVARIANT::default();
                    // SAFETY: COM is started. The id ends with a zero, and the key and the value outlive the call,
                    // which fills in the value.
                    unsafe {
                        let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
                        let value = (&raw mut value).cast();
                        policy.get_property_value(PCWSTR(id.as_ptr()), 0, &PKEY_Device_FriendlyName, value).ok()?;
                    }
                    Ok(value.to_string())
                });
                assert_eq!(name.unwrap(), device.name);
            }
        }
    }
}
