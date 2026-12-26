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

/// A loaded library. Only speech handles stay resident until exit. Neither `Send` nor `Sync`.
pub(crate) struct Library {
    handle: NonNull<c_void>,
    #[cfg(speech_leaf_fixture)]
    origin: Option<CString>,
    _not_send: PhantomData<*const ()>,
}

impl Library {
    /// Loads the library at the absolute `path`, binding every symbol now and keeping them out of
    /// the global namespace. A relative path is refused, since `dlopen` would search for it.
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        Self::open(path, 0)
    }

    #[cfg(speech_leaf_fixture)]
    pub(in crate::platform) fn speech(path: &Path) -> io::Result<Self> {
        Self::open(path, libc::RTLD_FIRST)
    }

    fn open(path: &Path, extra: libc::c_int) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let name =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: `name` is NUL-terminated and outlives the call.
        let handle =
            unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL | extra) };
        let Some(handle) = NonNull::new(handle) else {
            // dlerror's text names the path, so only whether the file is there is kept.
            return Err(match std::fs::symlink_metadata(path) {
                Err(error) => error,
                Ok(_) => io::Error::other("dlopen refused the library"),
            });
        };
        Ok(Self {
            handle,
            #[cfg(speech_leaf_fixture)]
            origin: (extra == libc::RTLD_FIRST).then_some(name),
            _not_send: PhantomData,
        })
    }

    #[cfg(speech_leaf_fixture)]
    pub(in crate::platform) fn preloaded(path: &Path) -> io::Result<bool> {
        if !path.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let leaf = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let id = Path::new("@rpath").join(leaf);
        for candidate in [path, &id] {
            let name = CString::new(candidate.as_os_str().as_bytes())
                .map_err(|_| io::ErrorKind::InvalidInput)?;
            let flags = libc::RTLD_NOLOAD | libc::RTLD_LOCAL | libc::RTLD_NOW;
            // SAFETY: NOLOAD only queries this name. A hit ends this worker with the reference held.
            if !unsafe { libc::dlopen(name.as_ptr(), flags) }.is_null() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The named export's address, valid while `self` lives.
    pub(crate) fn export(&self, name: &CStr) -> Option<RawExport> {
        // SAFETY: `handle` stays open while `self` lives and `name` is NUL-terminated.
        let address = unsafe { libc::dlsym(self.handle.as_ptr(), name.as_ptr()) };
        let address = NonNull::new(address)?;
        #[cfg(speech_leaf_fixture)]
        if let Some(origin) = &self.origin {
            let mut info = mem::MaybeUninit::uninit();
            // SAFETY: the live handle owns the export and info can hold one Dl_info.
            if unsafe { libc::dladdr(address.as_ptr(), info.as_mut_ptr()) } == 0 {
                return None;
            }
            // SAFETY: successful dladdr initialized info.
            let image = unsafe { info.assume_init() }.dli_fname;
            // SAFETY: the non-null name is NUL-terminated and the image stays loaded.
            if image.is_null() || unsafe { CStr::from_ptr(image) } != origin.as_c_str() {
                return None;
            }
        }
        // SAFETY: a non-null code address dlsym returned; callers cast it to the export's declared
        // signature before any call.
        Some(unsafe { mem::transmute::<*mut c_void, RawExport>(address.as_ptr()) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        #[cfg(speech_leaf_fixture)]
        if self.origin.is_some() {
            return;
        }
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

#[cfg(test)]
#[cfg(speech_leaf_fixture)]
pub(in crate::platform) mod tests {
    use std::time::{Duration, Instant};

    use super::super::mac_group::Group;
    use super::*;

    #[test]
    fn the_load_check_refuses_an_already_loaded_image_without_loading_a_missing_one() {
        let system = crate::platform::library::tests::system_library();
        let missing = crate::scratch::dir("speech-missing").join("absent.dylib");
        assert!(Library::preloaded(&system).unwrap());
        assert!(!Library::preloaded(&missing).unwrap());
        assert!(Library::preloaded(Path::new("relative.dylib")).is_err());
    }

    pub(in crate::platform) fn cold_image(scratch: &Path, name: &str) -> std::path::PathBuf {
        let path = scratch.join(format!("{name}.dylib"));
        let mut cc = std::process::Command::new("/usr/bin/cc");
        cc.args(["-dynamiclib", "-x", "c", "/dev/null", "-install_name"])
            .arg(format!("@rpath/{name}.dylib"))
            .arg("-o")
            .arg(&path);
        let spawning = crate::platform::spawn_lock();
        let (mut group, _, _) = Group::spawn(&mut cc).expect("start the linker");
        drop(spawning);
        group
            .finish(Instant::now() + Duration::from_secs(10), || Ok(()))
            .expect("link an empty, unloadable image");
        assert!(
            !Library::preloaded(&path).unwrap(),
            "a probe must not load the image"
        );
        path
    }

    #[test]
    fn only_a_speech_open_keeps_a_cold_image_loaded() {
        let scratch = crate::scratch::dir("speech-resident");
        let path = cold_image(&scratch, "resident");
        drop(Library::load(&path).unwrap());
        assert!(
            !Library::preloaded(&path).unwrap(),
            "ordinary handles unload"
        );
        drop(Library::speech(&path).unwrap());
        assert!(
            Library::preloaded(&path).unwrap(),
            "speech handles stay loaded"
        );
        assert!(
            Library::preloaded(&scratch.join("elsewhere/resident.dylib")).unwrap(),
            "conflict by install name"
        );
    }

    #[test]
    fn speech_exports_must_come_from_the_named_image() {
        let kernel = Path::new("/usr/lib/system/libsystem_kernel.dylib");
        let library = Library::speech(kernel).unwrap();
        assert!(library.export(c"getpid").is_some());
        assert!(library.export(c"OrtGetApiBase").is_none());
        let system = crate::platform::library::tests::system_library();
        let umbrella = Library::speech(&system).unwrap();
        assert!(Library::load(&system).unwrap().export(c"getpid").is_some());
        assert!(umbrella.export(c"getpid").is_none());
    }
}
