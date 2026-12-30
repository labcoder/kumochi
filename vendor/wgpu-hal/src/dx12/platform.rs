// Modified for Kumochi: opt-in worker-local FXC bytecode.
use alloc::{boxed::Box, vec::Vec};
use core::{cell::RefCell, ffi::CStr};
use windows::Win32::Graphics::Direct3D::ID3DBlob;

pub struct Request<'a> {
    pub compiler: usize,
    pub source: &'a str,
    pub name: Option<&'a CStr>,
    pub entry: &'a str,
    pub profile: &'a str,
    pub flags: u32,
}

/// # Safety
/// Only return the unmodified output of this exact FXC call, with no macros or includes.
pub unsafe trait Cache {
    fn lookup(&mut self, call: Request<'_>) -> Option<Vec<u8>>;
    fn compiled(&mut self, bytes: &[u8]);
    fn retry(&mut self) -> bool;
    fn publish(self: Box<Self>);
}

thread_local! {
    static JOB: RefCell<Option<Box<dyn Cache>>> = const { RefCell::new(None) };
}

pub fn exchange(job: Option<Box<dyn Cache>>) -> Option<Box<dyn Cache>> {
    JOB.replace(job)
}

pub(super) fn active() -> bool {
    JOB.with_borrow(Option::is_some)
}

pub(super) fn lookup(call: Request<'_>) -> Option<Vec<u8>> {
    JOB.with_borrow_mut(|job| job.as_mut()?.lookup(call))
}

pub(super) fn compiled(blob: &ID3DBlob) {
    JOB.with_borrow_mut(|job| {
        if let Some(job) = job {
            // SAFETY: successful FXC output, held until this synchronous copy finishes.
            let data = unsafe { blob.GetBufferPointer() };
            // SAFETY: the same live blob supplies its byte count.
            let size = unsafe { blob.GetBufferSize() };
            // SAFETY: the immutable output is initialized for this length and borrowed only here.
            job.compiled(unsafe { core::slice::from_raw_parts(data.cast(), size) });
        }
    });
}
