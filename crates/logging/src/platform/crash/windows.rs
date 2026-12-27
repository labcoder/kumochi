use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;

use super::FRAMES;

pub(super) fn version() -> String {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: u32::try_from(size_of::<OSVERSIONINFOW>()).unwrap_or_default(),
        ..OSVERSIONINFOW::default()
    };
    // SAFETY: `info` is writable and carries its size.
    if unsafe { RtlGetVersion(&raw mut info) } < 0 {
        return "unknown".to_owned();
    }
    format!(
        "{}.{}.{}",
        info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
    )
}

pub(super) struct Image {
    base: usize,
    code: std::ops::Range<usize>,
}

impl Image {
    pub(super) fn current() -> Self {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        #[expect(
            clippy::as_conversions,
            reason = "query the executable region containing this function"
        )]
        let address = Self::current as *const ();
        // SAFETY: the code address belongs to this image and `info` holds the entire result.
        let size = unsafe {
            VirtualQuery(
                address.cast(),
                &raw mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        let start = info.BaseAddress.addr();
        Self {
            base: info.AllocationBase.addr(),
            code: if size == 0 {
                0..0
            } else {
                start..start.saturating_add(info.RegionSize)
            },
        }
    }

    pub(super) fn offsets(&self) -> impl Iterator<Item = u32> {
        let mut frames = [std::ptr::null_mut(); FRAMES];
        let size = u32::try_from(frames.len()).unwrap_or_default();
        // SAFETY: the output array holds `size` addresses and the optional hash is null.
        let count =
            unsafe { RtlCaptureStackBackTrace(0, size, frames.as_mut_ptr(), std::ptr::null_mut()) };
        frames
            .into_iter()
            .take(usize::from(count))
            .filter_map(|frame| {
                let pc = frame.addr();
                if !self.code.contains(&pc) {
                    return None;
                }
                u32::try_from(pc.checked_sub(self.base)?).ok()
            })
    }
}
