//! Off-UI Windows microphone metadata and the privacy settings handoff. Never opens a stream.

use std::fmt;
use std::mem::size_of;

use async_channel::Sender;
use kumochi_protocol::message::MicrophoneId;
use kumochi_shell_core::settings::MicrophoneDevice;
use windows::Security::Authorization::AppCapabilityAccess::{
    AppCapability, AppCapabilityAccessStatus as Access,
};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, STGM_READ,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{BSTR, HSTRING, PWSTR, w};

use crate::platform::shell::{
    NativeEvent,
    voice_settings::{Observation as Report, PrivacyLaunch, Work},
};

/// A local capture endpoint. The ID is opaque and tied to the device installation.
pub(crate) struct Device {
    pub(crate) id: String,
    pub(crate) name: String,
}

impl fmt::Debug for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device").finish_non_exhaustive()
    }
}

/// The result of a read-only microphone observation.
pub(crate) enum Observation {
    Unknown,
    Unavailable,
    Blocked,
    Available {
        devices: Vec<Device>,
        access_unverified: bool,
    },
}

impl fmt::Debug for Observation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("Unknown"),
            Self::Unavailable => f.write_str("Unavailable"),
            Self::Blocked => f.write_str("Blocked"),
            Self::Available { devices, .. } => {
                f.debug_tuple("Available").field(&devices.len()).finish()
            }
        }
    }
}

impl Observation {
    fn from_access(access: Option<Access>, list: impl FnOnce() -> Option<Vec<Device>>) -> Self {
        if denied(access) {
            return Self::Blocked;
        }
        match list() {
            Some(devices) if devices.is_empty() => Self::Unavailable,
            Some(devices) => Self::Available {
                devices,
                access_unverified: access != Some(Access::Allowed),
            },
            None => Self::Unknown,
        }
    }
}

fn access() -> Option<Access> {
    AppCapability::Create(&HSTRING::from("microphone"))
        .and_then(|capability| capability.CheckAccess())
        .ok()
}

fn denied(access: Option<Access>) -> bool {
    matches!(access, Some(Access::DeniedBySystem | Access::DeniedByUser))
}

/// Checks access without prompting. Endpoint metadata is not proof of permission.
pub(crate) fn observe() -> Observation {
    let Ok(_apartment) = Apartment::new() else {
        return Observation::Unknown;
    };
    Observation::from_access(access(), active_devices)
}

/// Hands the fixed URI to Windows after the host has freshly observed `Blocked`.
pub(crate) fn open_privacy() -> bool {
    let Ok(_apartment) = Apartment::new() else {
        return false;
    };
    if !denied(access()) {
        return false;
    }
    let Ok(size) = u32::try_from(size_of::<SHELLEXECUTEINFOW>()) else {
        return false;
    };
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: w!("open"),
        lpFile: w!("ms-settings:privacy-microphone"),
        nShow: SW_SHOWNORMAL.0,
        ..SHELLEXECUTEINFOW::default()
    };
    // SAFETY: the initialized request and its static strings outlive the call.
    unsafe { ShellExecuteExW(&raw mut launch) }.is_ok()
}

pub(super) fn work(natives: &Sender<NativeEvent>, work: Work) {
    let report = natives.clone();
    let started = std::thread::Builder::new()
        .name("microphone-settings".into())
        .spawn(move || {
            let result = match work {
                Work::Observe(ticket) => {
                    let observed = match observe() {
                        Observation::Unknown => Report::Unknown,
                        Observation::Unavailable => Report::Unavailable,
                        Observation::Blocked => Report::Blocked,
                        Observation::Available {
                            devices,
                            access_unverified,
                        } => {
                            let devices: Vec<_> = devices
                                .into_iter()
                                .filter_map(|device| {
                                    Some(MicrophoneDevice {
                                        id: MicrophoneId::new(&device.id).ok()?,
                                        name: device.name,
                                    })
                                })
                                .collect();
                            if devices.is_empty() {
                                Report::Unknown
                            } else {
                                Report::Available {
                                    devices: devices.into(),
                                    access_unverified,
                                }
                            }
                        }
                    };
                    NativeEvent::MicrophoneObserved(ticket, observed)
                }
                Work::Privacy(ticket) => NativeEvent::MicrophonePrivacy(
                    ticket,
                    if open_privacy() {
                        PrivacyLaunch::Opened
                    } else {
                        PrivacyLaunch::Unavailable
                    },
                ),
            };
            let _closed = report.try_send(result);
        });
    if started.is_err() {
        let _closed = natives.try_send(match work {
            Work::Observe(ticket) => NativeEvent::MicrophoneObserved(ticket, Report::Unknown),
            Work::Privacy(ticket) => {
                NativeEvent::MicrophonePrivacy(ticket, PrivacyLaunch::Unavailable)
            }
        });
    }
}

struct Apartment;

impl Apartment {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: the calling worker balances successful initialization on this same thread.
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful RoInitialize after the Windows objects have dropped.
        unsafe { RoUninitialize() };
    }
}

fn active_devices() -> Option<Vec<Device>> {
    // SAFETY: the worker has a live COM apartment and the class implements IMMDeviceEnumerator.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER) }.ok()?;
    // SAFETY: the enumerator is live; these filters select only active capture endpoints.
    let endpoints = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }.ok()?;
    // SAFETY: the collection belongs to this call's live apartment.
    let count = unsafe { endpoints.GetCount() }.ok()?;
    if count > 64 {
        return None;
    }
    (0..count)
        .map(|index| {
            // SAFETY: each index is below the count of this live collection.
            let endpoint = unsafe { endpoints.Item(index) }.ok()?;
            device_metadata(&endpoint)
        })
        .collect()
}

fn device_metadata(endpoint: &IMMDevice) -> Option<Device> {
    // SAFETY: the endpoint is live; GetId returns an owned, NUL-terminated COM string.
    let id = EndpointId(unsafe { endpoint.GetId() }.ok()?).copy()?;
    // SAFETY: the endpoint is live and the property store is read-only.
    let properties = unsafe { endpoint.OpenPropertyStore(STGM_READ) }.ok()?;
    // SAFETY: the property key and read-only store are live for the call.
    let name = unsafe { properties.GetValue(&PKEY_Device_FriendlyName) }.ok()?;
    if name.vt() != VT_LPWSTR {
        return None;
    }
    let name = BSTR::try_from(&name).ok()?;
    let name = String::try_from(&name).ok()?;
    (!name.trim().is_empty()).then_some(Device { id, name })
}

struct EndpointId(PWSTR);

impl EndpointId {
    fn copy(&self) -> Option<String> {
        if self.0.is_null() {
            return None;
        }
        // SAFETY: the non-null string is owned by this guard until after the copy.
        let id = unsafe { self.0.to_string() }.ok()?;
        (!id.is_empty()).then_some(id)
    }
}

impl Drop for EndpointId {
    fn drop(&mut self) {
        // SAFETY: GetId allocated this string with the COM task allocator, which also accepts null.
        unsafe { CoTaskMemFree(Some(self.0.as_ptr().cast())) };
    }
}

#[cfg(test)]
mod tests {
    use super::{Access, Device, Observation};

    #[test]
    fn an_undecided_access_check_can_list_devices_without_claiming_permission() {
        for access in [
            None,
            Some(Access::NotDeclaredByApp),
            Some(Access::UserPromptRequired),
        ] {
            let observation = Observation::from_access(access, || Some(vec![device()]));
            assert!(
                matches!(
                    observation,
                    Observation::Available { devices, access_unverified: true } if devices.len() == 1
                ),
                "an undecided check is not an access refusal"
            );
        }
    }

    #[test]
    fn explicit_denial_is_distinct_from_failed_and_empty_enumeration() {
        for access in [Access::DeniedBySystem, Access::DeniedByUser] {
            let observation =
                Observation::from_access(Some(access), || panic!("must not enumerate"));
            assert!(
                matches!(observation, Observation::Blocked),
                "an explicit denial offers the host a privacy handoff"
            );
        }
        assert!(
            matches!(
                Observation::from_access(Some(Access::Allowed), || None),
                Observation::Unknown
            ),
            "a failed listing is not proof of absence"
        );
        assert!(
            matches!(
                Observation::from_access(Some(Access::Allowed), || Some(Vec::new())),
                Observation::Unavailable
            ),
            "an empty successful listing is known unavailable"
        );
    }

    fn device() -> Device {
        Device {
            id: "sentinel-endpoint".into(),
            name: "sentinel-friendly-name".into(),
        }
    }

    #[test]
    fn device_metadata_does_not_enter_debug_output() {
        let device = device();
        assert_eq!(
            format!("{device:?}"),
            "Device { .. }",
            "the device carries two private fields"
        );
        assert_eq!(
            format!(
                "{:?}",
                Observation::Available {
                    devices: vec![device],
                    access_unverified: false
                }
            ),
            "Available(1)",
            "the observation exposes only a device count"
        );
    }
}
