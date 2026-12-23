//! `DirectComposition`'s visual, the surface wgpu makes on it, the removal check a surface's
//! release makes, the watch on a device in `watch`, the stage thread's host in `host`, the heaps'
//! give-back in `heap`, and for tests the Direct3D reads and the removal wgpu doesn't wrap.

mod heap;
mod host;
mod raster;
#[expect(
    clippy::inline_always,
    clippy::ref_as_ptr,
    reason = "what windows-rs's `#[implement]` expands to"
)]
mod source;
mod text;
mod watch;

use std::fmt;

use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::DirectComposition::{
            DCompositionCreateDevice2, IDCompositionDesktopDevice, IDCompositionTarget,
            IDCompositionVisual, IDCompositionVisual2,
        },
        System::{
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            SystemInformation::GetSystemDirectoryW,
        },
    },
    core::{IUnknown, Interface, PCWSTR, s},
};

pub(crate) use self::heap::give_back;
#[cfg(test)]
pub(crate) use self::host::probe;
pub(crate) use self::host::{Signal, Timer, Window, dispatch, refresh, wait};
pub(crate) use self::raster::Raster;
#[cfg(test)]
pub(crate) use self::raster::{join, leave};
#[cfg(test)]
pub(crate) use self::source::read_source;
pub(crate) use self::text::Shaper;
#[cfg(test)]
pub(crate) use self::watch::Gate;
pub(crate) use self::watch::Watch;

/// A live compositor visual of this thread, with the compositor device that made it and, once
/// bound, the window target whose tree it can be put in.
pub(crate) struct Visual {
    device: IDCompositionDesktopDevice,
    raw: IDCompositionVisual,
    target: Option<IDCompositionTarget>,
}

impl Visual {
    /// A new visual on a compositor device of its own, or none when the compositor refuses.
    pub(crate) fn new() -> Option<Self> {
        // SAFETY: no rendering device is passed, so the compositor device depends on nothing else.
        let device: IDCompositionDesktopDevice =
            unsafe { DCompositionCreateDevice2(None::<&IUnknown>) }.ok()?;
        // SAFETY: `device` is a live compositor device that this function owns.
        let visual: IDCompositionVisual2 = unsafe { device.CreateVisual() }.ok()?;
        Some(Self {
            raw: visual.cast().ok()?,
            device,
            target: None,
        })
    }
}

impl Visual {
    /// Makes the visual's device the topmost compositor target of `hwnd`, a window of this
    /// thread; false when the compositor refuses, as it does a second target for one window, and
    /// then any earlier target stays.
    pub(crate) fn bind(&mut self, hwnd: HWND) -> bool {
        // SAFETY: the caller passes a live window of this thread, the thread that owns the device.
        // The signature can't enforce that, but a wrong handle only makes the compositor refuse.
        let made = unsafe { self.device.CreateTargetForHwnd(hwnd, true) };
        let Ok(target) = made else {
            return false;
        };
        self.target = Some(target);
        true
    }

    /// Puts the visual in its target's tree and commits; false with no target or a refusal.
    pub(crate) fn attach(&self) -> bool {
        let Some(target) = &self.target else {
            return false;
        };
        // SAFETY: the visual was made by the device the target belongs to.
        unsafe { target.SetRoot(&self.raw) }.is_ok() && self.commit()
    }

    /// Takes the visual out of its target's tree and commits; false with no target or a refusal.
    pub(crate) fn blank(&self) -> bool {
        let Some(target) = &self.target else {
            return false;
        };
        // SAFETY: an empty root is always a valid tree for the target.
        unsafe { target.SetRoot(None::<&IDCompositionVisual>) }.is_ok() && self.commit()
    }

    fn commit(&self) -> bool {
        // SAFETY: a live device, committing this thread's changes to its tree.
        unsafe { self.device.Commit() }.is_ok()
    }
}

/// Nothing about the visual is the drawing's.
impl fmt::Debug for Visual {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Visual(..)")
    }
}

/// Direct3D 12, the one backend render opens a device on here.
pub(crate) const BACKEND: wgpu::Backends = wgpu::Backends::DX12;

/// Premultiplied, as render's pipeline writes its colour.
pub(crate) const ALPHA: wgpu::CompositeAlphaMode = wgpu::CompositeAlphaMode::PreMultiplied;

/// Runs `configure` once, on this thread, so the caller's error scope sees its errors; Windows
/// needs nothing around it.
pub(crate) fn configure(_: &wgpu::Surface<'_>, configure: impl FnOnce()) {
    configure();
}

/// A wgpu surface on `visual`, not yet configured. wgpu keeps its own reference to the visual.
pub(crate) fn surface(
    instance: &wgpu::Instance,
    visual: &Visual,
) -> Option<wgpu::Surface<'static>> {
    let target = wgpu::SurfaceTargetUnsafe::CompositionVisual(visual.raw.as_raw());
    // SAFETY: the pointer is a live IDCompositionVisual, and wgpu adds its own reference to it.
    unsafe { instance.create_surface_unsafe(target) }.ok()
}

/// Points `options` at wgpu's independent-device factory on the system's own runtime; false,
/// leaving them as they are, when the system has no such runtime.
pub(crate) fn independent(options: &mut wgpu::BackendOptions) -> bool {
    let Some((sdk_path, sdk_version)) = system_runtime() else {
        return false;
    };
    options.dx12.agility_sdk = Some(wgpu::wgt::Dx12AgilitySDK {
        sdk_version,
        sdk_path,
        on_load_failure: wgpu::wgt::Dx12AgilitySDKLoadFailure::Error,
    });
    true
}

/// The folder of the system's own `D3D12Core.dll` and the SDK version it exports: what wgpu's
/// independent-device factory loads, so no runtime ships with the app. None when the system has
/// no such runtime. Read once: the probe keeps the runtime loaded for the process.
fn system_runtime() -> Option<(String, u32)> {
    static RUNTIME: std::sync::OnceLock<Option<(String, u32)>> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(probe_runtime).clone()
}

fn probe_runtime() -> Option<(String, u32)> {
    let mut folder = [0u16; 260];
    // SAFETY: the buffer is writable and its length is passed with it.
    let len = unsafe { GetSystemDirectoryW(Some(&mut folder)) };
    let len = usize::try_from(len).ok()?;
    let folder = String::from_utf16(folder.get(..len).filter(|name| !name.is_empty())?).ok()?;
    let file: Vec<u16> = format!("{folder}\\D3D12Core.dll")
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: a null-terminated path; the runtime stays loaded, as the factory loads it anyway.
    let module = unsafe { LoadLibraryW(PCWSTR(file.as_ptr())) }.ok()?;
    // SAFETY: a loaded module and a null-terminated name.
    let symbol = unsafe { GetProcAddress(module, s!("D3D12SDKVersion")) }?;
    #[expect(
        clippy::as_conversions,
        reason = "an exported value comes back as a function pointer, which only a cast reads"
    )]
    let version = symbol as *const u32;
    // SAFETY: the runtime exports `D3D12SDKVersion` as a 32-bit unsigned value, loaded for good.
    Some((folder, unsafe { version.read() }))
}

/// Whether Direct3D reports `device` removed. A device that isn't Direct3D 12's counts as
/// removed, so a caller that can't tell fails closed.
pub(crate) fn removed(device: &wgpu::Device) -> bool {
    // SAFETY: the hal device is only read for its raw device; wgpu keeps owning both.
    let Some(hal) = (unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }) else {
        return true;
    };
    // SAFETY: takes no arguments and only reads the device's removal state.
    unsafe { hal.raw_device().GetDeviceRemovedReason() }.is_err()
}

/// The swap chain's count of presents and its number of buffers, read through wgpu's Direct3D
/// layer.
#[cfg(test)]
pub(crate) fn swap_chain(surface: &wgpu::Surface<'_>) -> [u32; 2] {
    // SAFETY: the hal surface is only read for its swap chain; wgpu keeps owning both.
    let hal = unsafe { surface.as_hal::<wgpu::hal::api::Dx12>() }.expect("a Direct3D 12 surface");
    let chain = hal.swap_chain().expect("a configured swap chain");
    drop(hal);
    // SAFETY: takes no arguments and reads a count the swap chain keeps.
    let presents = unsafe { chain.GetLastPresentCount() }.expect("a present count");
    // SAFETY: takes no arguments and reads the swap chain's own description.
    let description = unsafe { chain.GetDesc1() }.expect("a description");
    [presents, description.BufferCount]
}

/// Removes `device`'s Direct3D 12 device, as a driver reset would, for this process only.
#[cfg(test)]
pub(crate) fn remove(device: &wgpu::Device) {
    use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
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
