//! The Mac's side of the stage's system: Metal as the back end, the alpha mode and configure step
//! a surface will use, the device's marker watch and the stage thread's one wake, Core Text's
//! shaping for the owner side's measure, the label raster, and the registry that owns host panels
//! on main. No Mac build opens a host window yet.

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "D5b's host window posts its ops here; until then only quit's sweep is reached"
    )
)]
mod hosts;
mod panel;
mod raster;
mod text;
mod wake;
mod watch;

pub use self::hosts::retire_all;
pub(crate) use self::raster::Raster;
pub(crate) use self::text::Shaper;
pub(crate) use self::wake::{Signal, Timer, wait};
pub(crate) use self::watch::Watch;

/// Metal, the one backend render opens a device on here.
pub(crate) const BACKEND: wgpu::Backends = wgpu::Backends::METAL;

/// Metal advertises only `Opaque` and `PostMultiplied`, and its `PostMultiplied` only makes the
/// layer non-opaque: Core Animation still composites the premultiplied colour render writes.
pub(crate) const ALPHA: wgpu::CompositeAlphaMode = wgpu::CompositeAlphaMode::PostMultiplied;

/// Runs `configure` once, on this thread, so the caller's error scope sees its errors.
pub(crate) fn configure(_: &wgpu::Surface<'_>, configure: impl FnOnce()) {
    configure();
}

/// Whether `device` isn't Metal's, so a caller that can't tell fails closed. Metal reports no
/// removal on the device itself: a removal shows as a marker completed with an error, which the
/// watch reads as gone, or as wgpu's loss callback.
pub(crate) fn removed(device: &wgpu::Device) -> bool {
    // SAFETY: the hal device is only checked for, never used; wgpu keeps owning it.
    unsafe { device.as_hal::<wgpu::hal::api::Metal>() }.is_none()
}
