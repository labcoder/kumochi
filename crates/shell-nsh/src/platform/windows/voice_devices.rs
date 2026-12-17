//! Off-UI Windows microphone metadata and the privacy settings handoff. Never opens a stream.

use std::mem::size_of;

use async_channel::Sender;
use windows::Security::Authorization::AppCapabilityAccess::{
    AppCapability, AppCapabilityAccessStatus,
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

use crate::platform::microphones::{self, Access, Device};
use crate::platform::shell::{NativeEvent, voice_settings::Observation, voice_settings::Work};
use kumochi_shell_core::settings::MicrophoneAccess;

fn access() -> Access {
    access_of(
        AppCapability::Create(&HSTRING::from("microphone"))
            .and_then(|capability| capability.CheckAccess())
            .ok(),
    )
}

/// Only an explicit denial is a refusal: an undeclared or unasked capability, or a failed check,
/// is undecided.
fn access_of(status: Option<AppCapabilityAccessStatus>) -> Access {
    match status {
        Some(AppCapabilityAccessStatus::Allowed) => Access::Listed(MicrophoneAccess::Allowed),
        Some(
            AppCapabilityAccessStatus::DeniedBySystem | AppCapabilityAccessStatus::DeniedByUser,
        ) => Access::Denied,
        _ => Access::Listed(MicrophoneAccess::Unverified),
    }
}

/// Checks access without prompting. Endpoint metadata is not proof of permission.
fn observe() -> Observation {
    let Ok(_apartment) = Apartment::new() else {
        return Observation::Unknown;
    };
    microphones::observation(access(), active_devices)
}

/// Hands the fixed URI to Windows after the host has freshly observed `Blocked`.
fn open_privacy() -> bool {
    let Ok(_apartment) = Apartment::new() else {
        return false;
    };
    if access() != Access::Denied {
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
    microphones::run(natives, work, observe, open_privacy);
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
    use super::{Access, AppCapabilityAccessStatus as Status, MicrophoneAccess, access_of};

    /// The shared tests cover the row; this is Windows' own read. Mutation: count an undecided
    /// check as a refusal, or a denial as undecided.
    #[test]
    fn only_the_two_denials_refuse_and_only_allowed_verifies() {
        assert_eq!(
            [
                None,
                Some(Status::NotDeclaredByApp),
                Some(Status::UserPromptRequired),
                Some(Status::Allowed),
                Some(Status::DeniedBySystem),
                Some(Status::DeniedByUser),
            ]
            .map(access_of),
            [
                Access::Listed(MicrophoneAccess::Unverified),
                Access::Listed(MicrophoneAccess::Unverified),
                Access::Listed(MicrophoneAccess::Unverified),
                Access::Listed(MicrophoneAccess::Allowed),
                Access::Denied,
                Access::Denied,
            ]
        );
    }
}
