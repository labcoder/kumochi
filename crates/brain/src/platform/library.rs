//! Loading a pinned native library, on every target: the OS loader behind [`Library`]
//! (`LoadLibraryExW` on Windows, `dlopen` on unix) and the size and SHA-256 check a pin's bytes
//! pass, through a held handle, before anything loads them. Where a pin may load from and what
//! else may already be loaded stay each platform's load policy (see `sherpa/staging.rs`).

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Read as _};

use sha2::{Digest as _, Sha256};

#[cfg(unix)]
pub(super) use super::unix::library::{Library, RawExport};
#[cfg(windows)]
pub(super) use super::windows::{Library, RawExport};

/// Why a file failed its pin. It names a kind only, never a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinError {
    /// The size or SHA-256 differs.
    Mismatch,
    /// Reading the file, or writing its copy, failed.
    Io,
}

/// Reads `file` to its end, also into `copy` when given, and refuses it unless it has `bytes`
/// bytes whose SHA-256 is the lower-case hex `sha256`.
pub(crate) fn check_pin(
    file: &mut File,
    bytes: u64,
    sha256: &str,
    mut copy: Option<&mut dyn io::Write>,
) -> Result<(), PinError> {
    if file.metadata().map_err(|_| PinError::Io)?.len() != bytes {
        return Err(PinError::Mismatch);
    }
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let count = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(PinError::Io),
        };
        hash.update(&buffer[..count]);
        if let Some(copy) = copy.as_deref_mut() {
            copy.write_all(&buffer[..count]).map_err(|_| PinError::Io)?;
        }
    }
    if hex(&hash.finalize()) != sha256 {
        return Err(PinError::Mismatch);
    }
    Ok(())
}

pub(super) fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        write!(text, "{byte:02x}").expect("writing to a String can't fail");
    }
    text
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs::{self, File};
    use std::io::{Read as _, Seek as _};

    use super::{Library, PinError, check_pin};

    /// The SHA-256 of `abc`, from FIPS 180-2's appendix B.1.
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    /// A library every supported system has at a fixed path, exporting none of the natives' API.
    #[cfg(windows)]
    pub(crate) fn system_library() -> std::path::PathBuf {
        super::super::windows::system_dir()
            .expect("system folder")
            .join("version.dll")
    }

    /// A library every supported system has at a fixed path, exporting none of the natives' API.
    #[cfg(target_os = "macos")]
    pub(crate) fn system_library() -> std::path::PathBuf {
        std::path::PathBuf::from("/usr/lib/libSystem.B.dylib")
    }

    #[test]
    fn a_pin_passes_only_at_its_exact_size_and_hash() {
        let dir = crate::scratch::dir("pin-check");
        let path = dir.join("pin.bin");
        fs::write(&path, b"abc").expect("pin written");
        let check = |bytes, sha256: &str| {
            let mut file = File::open(&path).expect("pin opens");
            check_pin(&mut file, bytes, sha256, None)
        };
        let mut flipped = ABC.to_owned();
        flipped.replace_range(63.., "e");
        assert_eq!(check(3, ABC), Ok(()));
        assert_eq!(check(2, ABC), Err(PinError::Mismatch));
        assert_eq!(check(4, ABC), Err(PinError::Mismatch));
        assert_eq!(check(3, &flipped), Err(PinError::Mismatch));
        assert_eq!(check(3, &ABC.to_uppercase()), Err(PinError::Mismatch));
        assert_eq!(check(3, ""), Err(PinError::Mismatch));
    }

    #[test]
    fn a_checked_copy_holds_exactly_the_bytes_hashed() {
        let dir = crate::scratch::dir("pin-check");
        let (source, target) = (dir.join("source"), dir.join("target"));
        fs::write(&source, b"abc").expect("source written");
        let mut from = File::open(&source).expect("source opens");
        let mut to = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&target)
            .expect("target opens");
        assert_eq!(check_pin(&mut from, 3, ABC, Some(&mut to)), Ok(()));
        to.rewind().expect("target rewinds");
        let mut copied = Vec::new();
        to.read_to_end(&mut copied).expect("target reads");
        assert_eq!(copied, b"abc");
    }

    #[test]
    fn a_missing_library_is_refused() {
        let dir = crate::scratch::dir("pin-check");
        let error = Library::load(&dir.join("absent"))
            .map(drop)
            .expect_err("nothing is there to load");
        // Windows reports a missing file as a missing module, which is why staging checks a name
        // is staged before it loads.
        #[cfg(windows)]
        assert!(super::super::windows::missing_dependency(&error));
        #[cfg(unix)]
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn a_relative_library_path_is_refused_before_dlopen_searches() {
        let error = Library::load(std::path::Path::new("libSystem.B.dylib"))
            .map(drop)
            .expect_err("a relative path never loads");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn only_a_present_export_resolves() {
        let library = Library::load(&system_library()).expect("the system library loads");
        assert!(library.export(c"KumochiNoSuchExport").is_none());
        #[cfg(windows)]
        let present = c"GetFileVersionInfoSizeW";
        #[cfg(target_os = "macos")]
        let present = c"getpid";
        assert!(library.export(present).is_some());
    }
}
