// Added for Kumochi: Media Foundation loaded by name (docs/development/shell-nsh.md).
//! The functions of `mfplat.dll` videos need, loaded by name for the first one. Windows N
//! editions ship without that library, and a program that imports it doesn't start there; loaded
//! by name, only videos fail. The rest of Media Foundation is COM, which imports nothing.

use std::{ffi::c_void, sync::OnceLock};

use windows::{
    Win32::{
        Foundation::ERROR_PROC_NOT_FOUND,
        Media::MediaFoundation::{
            IMFAttributes, IMFByteStream, IMFDXGIDeviceManager, IMFSourceResolver, MF_VERSION,
            MFSTARTUP_FULL,
        },
        System::{
            Com::IStream,
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        },
    },
    core::{Error, HRESULT, Interface, PCSTR, PCWSTR, Result, Type, s, w},
};

type Function = unsafe extern "system" fn() -> isize;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT;
type CreateDeviceManager = unsafe extern "system" fn(*mut u32, *mut *mut c_void) -> HRESULT;
type CreateByteStream = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
type CreateSourceResolver = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;

/// Media Foundation, started. It is never shut down: the process may play videos until it exits.
#[derive(Clone, Copy)]
pub(super) struct Mf {
    create_attributes: CreateAttributes,
    create_device_manager: CreateDeviceManager,
    create_byte_stream: CreateByteStream,
    create_source_resolver: CreateSourceResolver,
}

/// Media Foundation, loaded and started by the first call; the error of that call afterwards.
pub(super) fn get() -> Result<Mf> {
    static MF: OnceLock<std::result::Result<Mf, HRESULT>> = OnceLock::new();
    MF.get_or_init(|| start(w!("mfplat.dll")).map_err(|error| error.code()))
        .map_err(Error::from_hresult)
}

fn start(library: PCWSTR) -> Result<Mf> {
    // SAFETY: a terminated name, looked for in System32 only; the library is never freed.
    let library = unsafe { LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }?;
    let function = |name: PCSTR| {
        // SAFETY: the library just loaded and a terminated name.
        unsafe { GetProcAddress(library, name) }
            .ok_or_else(|| Error::from_hresult(ERROR_PROC_NOT_FOUND.to_hresult()))
    };
    let startup = function(s!("MFStartup"))?;
    // SAFETY: the signature the Windows SDK's headers give `MFStartup`.
    let startup = unsafe { std::mem::transmute::<Function, Startup>(startup) };
    let attributes = function(s!("MFCreateAttributes"))?;
    let device_manager = function(s!("MFCreateDXGIDeviceManager"))?;
    let byte_stream = function(s!("MFCreateMFByteStreamOnStream"))?;
    let source_resolver = function(s!("MFCreateSourceResolver"))?;
    let mf = Mf {
        // SAFETY: the headers' signature for `MFCreateAttributes`.
        create_attributes: unsafe { std::mem::transmute::<Function, CreateAttributes>(attributes) },
        // SAFETY: the headers' signature for `MFCreateDXGIDeviceManager`.
        create_device_manager: unsafe {
            std::mem::transmute::<Function, CreateDeviceManager>(device_manager)
        },
        // SAFETY: the headers' signature for `MFCreateMFByteStreamOnStream`.
        create_byte_stream: unsafe {
            std::mem::transmute::<Function, CreateByteStream>(byte_stream)
        },
        // SAFETY: the headers' signature for `MFCreateSourceResolver`.
        create_source_resolver: unsafe {
            std::mem::transmute::<Function, CreateSourceResolver>(source_resolver)
        },
    };
    // SAFETY: `MFStartup`, with the version these signatures are of.
    unsafe { startup(MF_VERSION, MFSTARTUP_FULL) }.ok()?;
    Ok(mf)
}

impl Mf {
    /// An empty store with room for `count` attributes.
    pub(super) fn attributes(self, count: u32) -> Result<IMFAttributes> {
        let mut made = std::ptr::null_mut();
        // SAFETY: Media Foundation is started, and `made` is a local to write to.
        unsafe { (self.create_attributes)(&mut made, count) }.ok()?;
        // SAFETY: on success `made` is an interface of this type, owned here.
        unsafe { IMFAttributes::from_abi(made) }
    }

    /// A Direct3D device manager and its reset token.
    pub(super) fn device_manager(self) -> Result<(IMFDXGIDeviceManager, u32)> {
        let (mut token, mut made) = (0, std::ptr::null_mut());
        // SAFETY: Media Foundation is started, and both are locals to write to.
        unsafe { (self.create_device_manager)(&mut token, &mut made) }.ok()?;
        // SAFETY: on success `made` is an interface of this type, owned here.
        Ok((unsafe { IMFDXGIDeviceManager::from_abi(made) }?, token))
    }

    /// `stream` as Media Foundation reads one.
    pub(super) fn byte_stream(self, stream: &IStream) -> Result<IMFByteStream> {
        let mut made = std::ptr::null_mut();
        // SAFETY: Media Foundation is started, `stream` is live and the byte stream takes a
        // reference of its own; `made` is a local to write to.
        unsafe { (self.create_byte_stream)(stream.as_raw(), &mut made) }.ok()?;
        // SAFETY: on success `made` is an interface of this type, owned here.
        unsafe { IMFByteStream::from_abi(made) }
    }

    /// What finds the reader for a stream.
    pub(super) fn source_resolver(self) -> Result<IMFSourceResolver> {
        let mut made = std::ptr::null_mut();
        // SAFETY: Media Foundation is started, and `made` is a local to write to.
        unsafe { (self.create_source_resolver)(&mut made) }.ok()?;
        // SAFETY: on success `made` is an interface of this type, owned here.
        unsafe { IMFSourceResolver::from_abi(made) }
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
