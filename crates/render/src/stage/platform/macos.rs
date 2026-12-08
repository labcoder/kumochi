//! The Mac's side of the stage's system: so far Core Text's shaping for the owner side's measure,
//! the label raster, and the alpha mode and configure step a surface will use once render opens a
//! device here.

mod raster;
mod text;

pub(crate) use self::raster::Raster;
pub(crate) use self::text::Shaper;

/// Metal advertises only `Opaque` and `PostMultiplied`, and its `PostMultiplied` only makes the
/// layer non-opaque: Core Animation still composites the premultiplied colour render writes.
pub(crate) const ALPHA: wgpu::CompositeAlphaMode = wgpu::CompositeAlphaMode::PostMultiplied;

/// Runs `configure`, wgpu's configure of `surface`.
pub(crate) fn configure(_: &wgpu::Surface<'_>, configure: impl FnOnce()) {
    configure();
}
