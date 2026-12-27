use std::ffi::{CStr, c_void};

use super::FRAMES;

pub(super) fn version() -> String {
    let mut bytes = [0_u8; 32];
    let mut size = bytes.len();
    // SAFETY: `size` describes the writable buffer; the two null/zero arguments make this a read.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            bytes.as_mut_ptr().cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result == 0
        && let Ok(version) = CStr::from_bytes_until_nul(&bytes)
        && let Ok(text) = version.to_str()
        && text.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return text.to_owned();
    }
    "unknown".to_owned()
}

pub(super) struct Image(libc::uuid_t);

impl Image {
    pub(super) fn current() -> Self {
        #[expect(
            clippy::as_conversions,
            reason = "the address of code linked into the main image"
        )]
        let address = (Self::current as *const ()).cast_mut().cast();
        Self(images([address], 1)[0].uuid)
    }

    pub(super) fn symbols(&self) -> Option<String> {
        (self.0 != [0; 16]).then(|| format!("{:032X}", u128::from_be_bytes(self.0)))
    }

    pub(super) fn offsets(&self) -> impl Iterator<Item = u32> {
        let mut frames = [std::ptr::null_mut(); FRAMES];
        let size = i32::try_from(frames.len()).unwrap_or_default();
        // SAFETY: the output array holds `size` addresses.
        let count = unsafe { libc::backtrace(frames.as_mut_ptr(), size) };
        images(frames, count)
            .into_iter()
            .take(usize::try_from(count).unwrap_or_default())
            .filter_map(|frame| (self.0 != [0; 16] && frame.uuid == self.0).then_some(frame.offset))
    }
}

fn images<const N: usize>(frames: [*mut c_void; N], count: i32) -> [libc::image_offset; N] {
    let mut result = [libc::image_offset {
        uuid: [0; 16],
        offset: 0,
    }; N];
    let size = count.clamp(0, i32::try_from(N).unwrap_or_default());
    // SAFETY: both arrays have at least `size` entries and stay live for the call.
    unsafe { libc::backtrace_image_offsets(frames.as_ptr(), result.as_mut_ptr(), size) };
    result
}
