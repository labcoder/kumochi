use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::System::Diagnostics::Debug::{
    IMAGE_DATA_DIRECTORY, IMAGE_DEBUG_DIRECTORY, IMAGE_DEBUG_TYPE_CODEVIEW,
    IMAGE_DIRECTORY_ENTRY_DEBUG, IMAGE_NT_HEADERS64, ReadProcessMemory, RtlCaptureStackBackTrace,
};
use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
use windows_sys::Win32::System::ProcessStatus::{K32GetModuleInformation, MODULEINFO};
use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows_sys::Win32::System::SystemServices::{IMAGE_DOS_HEADER, IMAGE_NT_SIGNATURE};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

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

    /// Read the loaded PE32+ image's `CodeView` signature at startup, not a file found by path.
    pub(super) fn symbols(&self) -> Option<String> {
        use std::mem::offset_of;

        if self.base == 0 {
            return None;
        }
        // SAFETY: this pseudo-handle names only the current process and needs no cleanup.
        let process = unsafe { GetCurrentProcess() };
        let mut module = MODULEINFO::default();
        let len = u32::try_from(size_of::<MODULEINFO>()).ok()?;
        let handle = std::ptr::without_provenance_mut(self.base);
        // SAFETY: the executable stays loaded, and module is writable for len bytes.
        if unsafe { K32GetModuleInformation(process, handle, &raw mut module, len) } == 0 {
            return None;
        }
        let limit = usize::try_from(module.SizeOfImage).ok()?;
        let read = |rva: usize, bytes: &mut [u8]| {
            if rva.checked_add(bytes.len())? > limit {
                return None;
            }
            let address = std::ptr::without_provenance(self.base.checked_add(rva)?);
            let mut count = 0;
            // SAFETY: Windows checks the source range. The slice and count are separate live outputs.
            let ok = unsafe {
                ReadProcessMemory(
                    process,
                    address,
                    bytes.as_mut_ptr().cast(),
                    bytes.len(),
                    &raw mut count,
                )
            };
            (ok != 0 && count == bytes.len()).then_some(())
        };
        let word = |rva| {
            let mut bytes = [0; 4];
            read(rva, &mut bytes)?;
            usize::try_from(u32::from_le_bytes(bytes)).ok()
        };
        let pe = word(offset_of!(IMAGE_DOS_HEADER, e_lfanew))?;
        if word(pe)? != usize::try_from(IMAGE_NT_SIGNATURE).ok()? {
            return None;
        }
        let debug = pe.checked_add(
            offset_of!(IMAGE_NT_HEADERS64, OptionalHeader.DataDirectory)
                + usize::from(IMAGE_DIRECTORY_ENTRY_DEBUG) * size_of::<IMAGE_DATA_DIRECTORY>(),
        )?;
        let start = word(debug)?;
        let size = word(debug + offset_of!(IMAGE_DATA_DIRECTORY, Size))?;
        let width = size_of::<IMAGE_DEBUG_DIRECTORY>();
        if start == 0 || start.checked_add(size)? > limit {
            return None;
        }
        for i in 0..size / width {
            let entry = start.checked_add(i * width)?;
            if word(entry + offset_of!(IMAGE_DEBUG_DIRECTORY, Type))?
                != usize::try_from(IMAGE_DEBUG_TYPE_CODEVIEW).ok()?
            {
                continue;
            }
            let rva = word(entry + offset_of!(IMAGE_DEBUG_DIRECTORY, AddressOfRawData))?;
            let mut cv = [0; 24];
            if word(entry + offset_of!(IMAGE_DEBUG_DIRECTORY, SizeOfData))? < cv.len() {
                return None;
            }
            read(rva, &mut cv)?;
            return codeview(&cv);
        }
        None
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

fn codeview(cv: &[u8; 24]) -> Option<String> {
    if &cv[..4] != b"RSDS" {
        return None;
    }
    let mut guid: [u8; 16] = cv[4..20].try_into().ok()?;
    guid[..4].reverse();
    guid[4..6].reverse();
    guid[6..8].reverse();
    let age = u32::from_le_bytes(cv[20..].try_into().ok()?);
    (guid != [0; 16] && age != 0).then(|| format!("{:032X}-{age}", u128::from_be_bytes(guid)))
}

#[test]
fn codeview_uses_guid_field_order_and_decimal_age_like_the_pdb_index() {
    let mut cv = *b"RSDSabcdefghijklmnop\x0b\0\0\0";
    assert_eq!(
        codeview(&cv).as_deref(),
        Some("6463626166656867696A6B6C6D6E6F70-11")
    );
    cv[..4].copy_from_slice(b"NB10");
    assert!(codeview(&cv).is_none());
}
