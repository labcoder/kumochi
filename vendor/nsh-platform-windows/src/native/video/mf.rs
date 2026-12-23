// Added for Kumochi: Media Foundation loaded by name (docs/development/shell-nsh.md).
//! The functions of `mfplat.dll` videos need, loaded by name for the first one. Windows N
//! editions ship without that library, and a program that imports it doesn't start there; loaded
//! by name, only videos fail. The rest of Media Foundation is COM, which imports nothing.

use std::{ffi::c_void, sync::OnceLock};

use windows::{
    Win32::{
        Foundation::{ERROR_PROC_NOT_FOUND, HMODULE},
        Media::MediaFoundation::{
            IMFAttributes, IMFByteStream, IMFDXGIDeviceManager, MF_VERSION, MFSTARTUP_FULL,
        },
        System::{
            Com::IStream,
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        },
    },
    core::{Error, HRESULT, Interface, PCSTR, PCWSTR, Result, Type, s, w},
};

type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT;
type CreateDeviceManager = unsafe extern "system" fn(*mut u32, *mut *mut c_void) -> HRESULT;
type CreateByteStream = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;

/// Media Foundation, started. It is never shut down: the process may play videos until it exits.
#[derive(Clone, Copy)]
pub(super) struct Mf {
    create_attributes: CreateAttributes,
    create_device_manager: CreateDeviceManager,
    create_byte_stream: CreateByteStream,
}

/// Media Foundation, loaded and started by the first call; the error of that call afterwards.
pub(super) fn get() -> Result<Mf> {
    static MF: OnceLock<std::result::Result<Mf, HRESULT>> = OnceLock::new();
    MF.get_or_init(|| start(w!("mfplat.dll")).map_err(|error| error.code()))
        .map_err(Error::from_hresult)
}

fn start(library: PCWSTR) -> Result<Mf> {
    // SAFETY: a system library, from System32 only, never freed; each function has the signature
    // the Windows SDK's headers give it.
    unsafe {
        let library = LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        let startup: Startup = std::mem::transmute(function(library, s!("MFStartup"))?);
        let mf = Mf {
            create_attributes: std::mem::transmute::<_, CreateAttributes>(function(
                library,
                s!("MFCreateAttributes"),
            )?),
            create_device_manager: std::mem::transmute::<_, CreateDeviceManager>(function(
                library,
                s!("MFCreateDXGIDeviceManager"),
            )?),
            create_byte_stream: std::mem::transmute::<_, CreateByteStream>(function(
                library,
                s!("MFCreateMFByteStreamOnStream"),
            )?),
        };
        startup(MF_VERSION, MFSTARTUP_FULL).ok()?;
        Ok(mf)
    }
}

/// # Safety
///
/// `library` must be loaded.
unsafe fn function(library: HMODULE, name: PCSTR) -> Result<unsafe extern "system" fn() -> isize> {
    // SAFETY: the caller's guarantee, and a terminated name.
    unsafe { GetProcAddress(library, name) }
        .ok_or_else(|| Error::from_hresult(ERROR_PROC_NOT_FOUND.to_hresult()))
}

impl Mf {
    /// An empty store with room for `count` attributes.
    pub(super) fn attributes(self, count: u32) -> Result<IMFAttributes> {
        let mut made = std::ptr::null_mut();
        // SAFETY: Media Foundation is started; on success `made` is an owned interface.
        unsafe {
            (self.create_attributes)(&mut made, count).ok()?;
            IMFAttributes::from_abi(made)
        }
    }

    /// A Direct3D device manager and its reset token.
    pub(super) fn device_manager(self) -> Result<(IMFDXGIDeviceManager, u32)> {
        let (mut token, mut made) = (0, std::ptr::null_mut());
        // SAFETY: as above.
        unsafe {
            (self.create_device_manager)(&mut token, &mut made).ok()?;
            Ok((IMFDXGIDeviceManager::from_abi(made)?, token))
        }
    }

    /// `stream` as Media Foundation reads one.
    pub(super) fn byte_stream(self, stream: &IStream) -> Result<IMFByteStream> {
        let mut made = std::ptr::null_mut();
        // SAFETY: as above; `stream` is live, and the byte stream takes a reference of its own.
        unsafe {
            (self.create_byte_stream)(stream.as_raw(), &mut made).ok()?;
            IMFByteStream::from_abi(made)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::ERROR_MOD_NOT_FOUND;

    #[test]
    fn a_missing_library_is_an_error_and_not_a_crash() {
        let error = start(w!("nsh-no-such-library.dll")).err();
        assert_eq!(
            error.map(|error| error.code()),
            Some(ERROR_MOD_NOT_FOUND.to_hresult())
        );
    }

    #[test]
    fn a_library_without_the_functions_is_an_error() {
        let error = start(w!("kernel32.dll")).err();
        assert_eq!(
            error.map(|error| error.code()),
            Some(ERROR_PROC_NOT_FOUND.to_hresult())
        );
    }
}
