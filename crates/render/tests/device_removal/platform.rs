//! The one Direct3D 12 call the removal tests need beside wgpu.

use windows::{Win32::Graphics::Direct3D12::ID3D12Device5, core::Interface};

pub(crate) fn adapter_id(device: &wgpu::Device) -> (i32, u32) {
    // SAFETY: the adapter identifier is read while wgpu owns the device.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }.expect("a Direct3D 12 device");
    // SAFETY: this only reads the immutable identifier on the borrowed device.
    let luid = unsafe { hal.raw_device().GetAdapterLuid() };
    (luid.HighPart, luid.LowPart)
}

/// Removes `device`'s Direct3D 12 device, as a driver reset would, for this process only.
pub(crate) fn remove(device: &wgpu::Device) {
    // SAFETY: the hal device is only read for its raw device; wgpu keeps owning both.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }.expect("a Direct3D 12 device");
    let raw: ID3D12Device5 = hal
        .raw_device()
        .cast()
        .expect("a device that can be removed");
    drop(hal);
    // SAFETY: takes no arguments and marks only this process's device removed.
    unsafe { raw.RemoveDevice() };
}
