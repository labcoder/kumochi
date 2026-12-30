// Modified for Kumochi: keep file work on the existing pipeline worker.
use super::{OnceLock, Shader};
use wgpu::hal::dx12::platform::exchange;
pub use wgpu::hal::dx12::platform::{Cache, Request};

type Open = fn(&str) -> Option<Box<dyn Cache>>;
static OPEN: OnceLock<Open> = OnceLock::new();

/// Register the application's cache opener before starting the renderer.
pub fn install(open: Open) {
    OPEN.get_or_init(|| open);
}

pub(super) fn begin(shader: &Shader) {
    drop(exchange(OPEN.get().and_then(|open| open(shader.wgsl()))));
}

pub(super) fn end(linked: bool) -> Option<Box<dyn Cache>> {
    exchange(None).filter(|_| linked)
}

pub(super) fn link(
    device: &wgpu::Device,
    descriptor: &wgpu::RenderPipelineDescriptor<'_>,
) -> Option<wgpu::RenderPipeline> {
    let Some(job) = exchange(None) else {
        return Some(device.create_render_pipeline(descriptor));
    };
    drop(exchange(Some(job)));
    let attempt = || {
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipeline = device.create_render_pipeline(descriptor);
        let invalid = pollster::block_on(validation.pop());
        let failed = pollster::block_on(internal.pop());
        (invalid.is_none() && failed.is_none()).then_some(pipeline)
    };
    link_cached(attempt, || {
        let raw = crate::shader_surfaces::raw_device(device)?;
        // SAFETY: the queried device is alive and owned by this worker for the call.
        unsafe { raw.GetDeviceRemovedReason() }.ok()
    })
}

fn link_cached<T>(
    mut attempt: impl FnMut() -> Option<T>,
    healthy: impl FnOnce() -> Option<()>,
) -> Option<T> {
    attempt().or_else(|| {
        let mut job = exchange(None)?;
        if !job.retry() {
            return None;
        }
        healthy()?;
        drop(exchange(Some(job)));
        attempt()
    })
}

/// Exercise the worker's retry with a deterministic link result and no GPU.
#[cfg(feature = "test-support")]
pub fn link_for_test(
    job: Box<dyn Cache>,
    healthy: bool,
    mut create: impl FnMut(&mut dyn Cache) -> bool,
) -> bool {
    assert!(exchange(Some(job)).is_none());
    let result = link_cached(
        || {
            let mut job = exchange(None).expect("active job");
            let linked = create(job.as_mut());
            drop(exchange(Some(job)));
            linked.then_some(())
        },
        || healthy.then_some(()),
    );
    drop(exchange(None));
    result.is_some()
}
