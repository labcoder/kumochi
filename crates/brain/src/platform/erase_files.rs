//! File operations shared by the erase policy. A custody loan never falls back to its pathname.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::Path;

use super::{self as platform, ModelFiles, SessionLock, Untrusted};

pub(crate) struct EraseFiles<'a>(pub(crate) &'a SessionLock);

#[derive(Clone, Copy)]
pub(crate) enum Removal {
    Tree,
    ModelOrLog,
}

pub(crate) type Names = Box<dyn Iterator<Item = Result<OsString, Untrusted>>>;

#[cfg_attr(
    not(target_os = "macos"),
    expect(
        clippy::unused_self,
        reason = "shared erase operations use the session to resolve paths under Mac custody"
    )
)]
impl EraseFiles<'_> {
    pub(crate) fn local(&self) -> &Path {
        self.0.data_dir()
    }

    #[cfg(target_os = "macos")]
    fn held(&self) -> Option<&kumochi_storage::AdmittedLock> {
        self.0.custody().map(super::InstanceLock::erase_storage)
    }

    #[cfg(target_os = "macos")]
    fn relative<'p>(&self, path: &'p Path) -> Result<&'p Path, Untrusted> {
        path.strip_prefix(self.local())
            .map_err(|_| Untrusted::Unsafe)
    }

    pub(crate) fn names(&self, path: &Path) -> Result<Names, Untrusted> {
        #[cfg(target_os = "macos")]
        if let Some(held) = self.held() {
            let names = held
                .erase_entries(self.relative(path)?)
                .map_err(admission)?;
            return Ok(Box::new(names.into_iter().map(Ok)));
        }
        let entries = fs::read_dir(path).map_err(|error| io_failure(error.kind()))?;
        Ok(Box::new(entries.map(|entry| {
            entry
                .map(|entry| entry.file_name())
                .map_err(|error| io_failure(error.kind()))
        })))
    }

    pub(crate) fn absent(&self, path: &Path) -> bool {
        #[cfg(target_os = "macos")]
        if let Some(held) = self.held() {
            return self
                .relative(path)
                .is_ok_and(|relative| matches!(held.erase_exists(relative), Ok(false)));
        }
        matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
    }

    pub(crate) fn check(&self) -> Result<(), Untrusted> {
        if let Some(lock) = self.0.custody()
            && !lock.intact()
        {
            return Err(Untrusted::Unsafe);
        }
        Ok(())
    }

    pub(crate) fn hold_folder(&self, path: &Path) -> Result<Vec<File>, Untrusted> {
        if self.0.custody().is_some() {
            self.check()?;
            return Ok(Vec::new());
        }
        platform::hold_chain(path)
    }

    pub(crate) fn hold_model_folder(&self, path: &Path) -> Result<Vec<File>, Untrusted> {
        if self.0.custody().is_some() {
            self.check()?;
            return Ok(Vec::new());
        }
        platform::hold_model_chain(path)
    }

    pub(crate) fn plain(&self, path: &Path) -> Result<Option<File>, Untrusted> {
        #[cfg(target_os = "macos")]
        if let Some(held) = self.held() {
            return held.erase_plain(self.relative(path)?).map_err(admission);
        }
        platform::hold_plain(path)
    }

    pub(crate) fn plain_lock(&self, path: &Path) -> Result<File, Untrusted> {
        #[cfg(target_os = "macos")]
        if let Some(held) = self.held() {
            return held
                .erase_plain_lock(self.relative(path)?)
                .map_err(admission);
        }
        platform::hold_or_create_plain(path)
    }

    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            clippy::unnecessary_wraps,
            reason = "held Mac custody can refuse the session lock"
        )
    )]
    pub(crate) fn check_session_lock(&self, name: &str) -> Result<(), Untrusted> {
        #[cfg(target_os = "macos")]
        if let Some(held) = self.held() {
            return held.check_empty_lock(name).map_err(admission);
        }
        let _ = name;
        Ok(())
    }

    pub(crate) fn named_entry(
        &self,
        parent: &Path,
        listed: &OsStr,
        canonical: &str,
    ) -> Result<bool, Untrusted> {
        if listed == canonical {
            return Ok(true);
        }
        if listed.is_ascii() && !listed.eq_ignore_ascii_case(OsStr::new(canonical)) {
            return Ok(false);
        }
        #[cfg(target_os = "macos")]
        if let Some(held) = self.held() {
            return held
                .erase_alias(
                    self.relative(parent)?,
                    listed.to_str().ok_or(Untrusted::Unsafe)?,
                    canonical,
                )
                .map_err(admission);
        }
        same_entry(&parent.join(listed), &parent.join(canonical))
    }

    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            clippy::unnecessary_wraps,
            reason = "Mac custody refuses an unverifiable held shell lock"
        )
    )]
    pub(crate) fn held_shell_lock(&self, path: &Path) -> Result<bool, Untrusted> {
        #[cfg(target_os = "macos")]
        if self.held().is_some() {
            let Some(file) = self.plain(path)? else {
                return Ok(false);
            };
            return match file.try_lock() {
                Ok(()) => Ok(false),
                Err(TryLockError::WouldBlock) if file.metadata().is_ok_and(|m| m.len() == 0) => {
                    Ok(true)
                }
                Err(_) => Err(Untrusted::Unsafe),
            };
        }
        Ok(fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.file_type().is_file() && metadata.len() == 0)
            && File::open(path)
                .is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock))))
    }

    pub(crate) fn replace_settings(&self, path: &Path, text: &[u8]) -> Result<(), Untrusted> {
        self.0.write_settings(path, text).map_err(|_| Untrusted::Io)
    }

    pub(crate) fn model_files(&self, dir: &Path, names: &[&str]) -> Result<ModelFiles, Untrusted> {
        #[cfg(target_os = "macos")]
        if let Some(held) = self.held() {
            return ModelFiles::from_opened(names.iter().map(|&name| {
                held.erase_model(self.relative(&dir.join(name))?)
                    .map_err(admission)
            }));
        }
        ModelFiles::open(dir, names)
    }

    pub(crate) fn remove_shader_cache(&self) -> bool {
        if !cfg!(windows) {
            return true;
        }
        let path = self.local().join(kumochi_storage::SHADER_CACHE_DIR);
        self.absent(&path) || (self.remove(&path, Removal::Tree).is_ok() && self.absent(&path))
    }

    pub(crate) fn remove(&self, path: &Path, mode: Removal) -> Result<(), Untrusted> {
        #[cfg(target_os = "macos")]
        if let Some(held) = self.held() {
            let path = self.relative(path)?;
            return match mode {
                Removal::Tree => held.erase_remove(path),
                Removal::ModelOrLog => held.erase_remove_private(path),
            }
            .map_err(admission);
        }
        match mode {
            Removal::Tree => platform::remove_tree(path),
            Removal::ModelOrLog => platform::remove_model_entry(path),
        }
    }

    pub(crate) fn mark_len(&self, name: &str, len: u64) -> Result<(), Untrusted> {
        if let Some(lock) = self.0.custody() {
            return lock.mark_len(name, len);
        }
        let _held = platform::hold_chain(self.local())?;
        platform::mark_len(&self.local().join(name), len)
    }

    pub(crate) fn marker_len(&self, name: &str) -> Result<Option<u64>, Untrusted> {
        if let Some(lock) = self.0.custody() {
            return lock.marker_len(name);
        }
        platform::marker(&self.local().join(name))?
            .map(|marker| marker.len())
            .transpose()
            .map_err(|_| Untrusted::Io)
    }

    pub(crate) fn unmark(&self, name: &str) -> Result<(), Untrusted> {
        self.0.check_pictures()?;
        #[cfg(target_os = "macos")]
        if let Some(held) = self.held() {
            return held.erase_unmark(name).map_err(admission);
        }
        match platform::marker(&self.local().join(name))? {
            Some(marker) => platform::unmark(marker),
            None => Ok(()),
        }
    }

    pub(crate) fn rename_marker(&self, from: &str, to: &str) -> Result<(), Untrusted> {
        #[cfg(target_os = "macos")]
        if let Some(held) = self.held() {
            return held.erase_rename_marker(from, to).map_err(admission);
        }
        fs::rename(self.local().join(from), self.local().join(to)).map_err(|_| Untrusted::Io)
    }
}

fn io_failure(kind: io::ErrorKind) -> Untrusted {
    if kind == io::ErrorKind::NotFound {
        Untrusted::Missing
    } else {
        Untrusted::Io
    }
}

#[cfg(unix)]
fn same_entry(listed: &Path, canonical: &Path) -> Result<bool, Untrusted> {
    use std::os::unix::fs::MetadataExt as _;

    let read = |path: &Path| fs::symlink_metadata(path).map_err(|error| io_failure(error.kind()));
    let canonical = match read(canonical) {
        Ok(entry) => entry,
        Err(Untrusted::Missing) => return Ok(false),
        Err(error) => return Err(error),
    };
    let listed = read(listed)?;
    let same = (listed.dev(), listed.ino()) == (canonical.dev(), canonical.ino());
    if same && !listed.is_dir() && listed.nlink() != 1 {
        return Err(Untrusted::Unsafe);
    }
    Ok(same)
}

#[cfg(windows)]
use kumochi_storage::checked::same_entry;

#[cfg(target_os = "macos")]
fn admission(error: kumochi_storage::AcquisitionError) -> Untrusted {
    match error {
        kumochi_storage::AcquisitionError::Admission(error) => error,
        kumochi_storage::AcquisitionError::Open(kind) => io_failure(kind),
    }
}
