//! Finding sound devices, and telling the virtual cable from real ones.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
    eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{HSTRING, PWSTR, Result};

#[derive(Clone, Copy)]
pub enum Flow {
    Input,
    Output,
}

impl Flow {
    fn raw(self) -> EDataFlow {
        match self {
            Flow::Input => eCapture,
            Flow::Output => eRender,
        }
    }
}

/// (id, name). The id stays the same when a device is unplugged and comes back.
pub type Device = (String, String);

/// Part of the name of everything the cable driver adds, also when it is renamed.
const DRIVER: &str = "VB-Audio Virtual Cable";

pub fn is_cable(name: &str) -> bool {
    name.contains(DRIVER) || name.starts_with("CABLE ")
}

/// The end of the cable called `name`. Newer drivers have a second one with 16 channels.
pub fn cable(devices: &[Device], name: &str) -> Option<String> {
    let mut ends = devices.iter().filter(|d| is_cable(&d.1));
    let exact = ends.clone().find(|d| d.1.contains(name));
    exact.or_else(|| ends.next()).map(|d| d.0.clone())
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: COM is ready on every thread, see `os::init`.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// Takes over a string that Windows allocated for us.
fn owned(text: PWSTR) -> Result<String> {
    // SAFETY: the callers pass fresh, terminated strings, which nobody else frees.
    unsafe {
        let copy = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        Ok(copy?)
    }
}

pub fn open(id: &str) -> Result<IMMDevice> {
    // SAFETY: the string lives through the call.
    unsafe { enumerator()?.GetDevice(&HSTRING::from(id)) }
}

/// Every device that is plugged in and switched on.
pub fn all(flow: Flow) -> Vec<Device> {
    let read = || -> Result<Vec<Device>> {
        // SAFETY: plain COM calls on interfaces that live until the end of this block.
        unsafe {
            let list = enumerator()?.EnumAudioEndpoints(flow.raw(), DEVICE_STATE_ACTIVE)?;
            let count = list.GetCount()?;
            let describe = |i| -> Result<Device> {
                let device = list.Item(i)?;
                let name = device
                    .OpenPropertyStore(STGM_READ)?
                    .GetValue(&PKEY_Device_FriendlyName)?;
                let name = owned(PropVariantToStringAlloc(&name)?)?;
                Ok((owned(device.GetId()?)?, name))
            };
            // One that vanishes while we look must not hide the others.
            Ok((0..count).filter_map(|i| describe(i).ok()).collect())
        }
    };
    read().unwrap_or_default()
}

pub fn default(flow: Flow) -> Option<String> {
    // SAFETY: plain COM calls on interfaces that live until the end of this block.
    unsafe {
        let device = enumerator()
            .ok()?
            .GetDefaultAudioEndpoint(flow.raw(), eConsole)
            .ok()?;
        owned(device.GetId().ok()?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cable_is_told_from_real_devices() {
        let d = |id: &str, name: &str| (id.to_owned(), name.to_owned());
        let list = [
            d("a", "Speakers (Realtek(R) Audio)"),
            d("b", "CABLE In 16 Ch (VB-Audio Virtual Cable)"),
            d("c", "CABLE Input (VB-Audio Virtual Cable)"),
        ];
        assert_eq!(cable(&list, "CABLE Input").as_deref(), Some("c"));
        assert_eq!(cable(&list[..1], "CABLE Input"), None);
        let renamed = [d("x", "Stream mic (VB-Audio Virtual Cable)")];
        assert_eq!(cable(&renamed, "CABLE Input").as_deref(), Some("x"));
        assert!(!is_cable("Microphone (USB CABLE mic)"));
    }
}
