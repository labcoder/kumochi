//! Loading a pinned native library by full path with `dlopen`.

use std::ffi::{CStr, CString, c_void};
use std::io;
use std::marker::PhantomData;
use std::mem;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::ptr::NonNull;

/// An export's address as the loader returns it; the caller casts it to the declared signature.
pub(crate) type RawExport = unsafe extern "C" fn() -> isize;

/// A loaded library, closed on drop. Neither `Send` nor `Sync`: it stays on the thread that
/// loaded it.
pub(crate) struct Library {
    handle: NonNull<c_void>,
    _not_send: PhantomData<*const ()>,
}

impl Library {
    /// Loads the library at the absolute `path`, binding every symbol now and keeping them out of
    /// the global namespace. A relative path is refused, since `dlopen` would search for it.
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let name =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: `name` is NUL-terminated and outlives the call.
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        let Some(handle) = NonNull::new(handle) else {
            // dlerror's text names the path, so only whether the file is there is kept.
            return Err(match std::fs::symlink_metadata(path) {
                Err(error) => error,
                Ok(_) => io::Error::other("dlopen refused the library"),
            });
        };
        Ok(Self {
            handle,
            _not_send: PhantomData,
        })
    }

    /// The named export's address, valid while `self` lives.
    pub(crate) fn export(&self, name: &CStr) -> Option<RawExport> {
        // SAFETY: `handle` stays open while `self` lives and `name` is NUL-terminated.
        let address = unsafe { libc::dlsym(self.handle.as_ptr(), name.as_ptr()) };
        let address = NonNull::new(address)?;
        // SAFETY: a non-null code address dlsym returned; callers cast it to the export's declared
        // signature before any call.
        Some(unsafe { mem::transmute::<*mut c_void, RawExport>(address.as_ptr()) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: `handle` came from dlopen and is closed exactly once, here.
        if unsafe { libc::dlclose(self.handle.as_ptr()) } != 0 {
            tracing::warn!("couldn't close a native library");
        }
    }
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Library").finish_non_exhaustive()
    }
}
