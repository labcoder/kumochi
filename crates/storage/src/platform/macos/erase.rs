//! Filesystem operations for erase, scoped to an admitted lock's held product directory.

use std::ffi::{CString, OsString};
use std::fs::File;
use std::os::unix::ffi::OsStringExt as _;
use std::path::Path;

use super::files::{
    existing, full_sync, marker_at, present, remove_tree_at, take_or_create, unmark,
};
use super::models::{open_sealed_at, remove_checked_at, rename};
use super::private::{LIMITS, Limits, list, look, private_folder};
use super::settings::{SettingsWriteError, replace_held_settings};
use super::shell_files::AdmittedLock;
use crate::Untrusted;
use crate::platform::unix::{
    AcquisitionError, FILE_FLAGS, basename, components, named, same_object,
};

impl AdmittedLock {
    /// Whether both names address the same entry on this product volume.
    /// # Errors
    /// A changed chain, invalid basename or failed inspection.
    pub fn erase_alias(
        &self,
        relative: &Path,
        listed: &str,
        canonical: &str,
    ) -> Result<bool, AcquisitionError> {
        let listed = basename(listed)?;
        let canonical = basename(canonical)?;
        self.in_product(|root, user| {
            let names = relative_names(relative)?;
            let dir = descend(root, &names, user)?;
            let Some(target) = present(look(&dir, &canonical))? else {
                return Ok(false);
            };
            let entry = look(&dir, &listed)?;
            let same = same_object(&entry, &target);
            if same && entry.st_mode & libc::S_IFMT != libc::S_IFDIR && entry.st_nlink != 1 {
                return Err(Untrusted::Unsafe);
            }
            Ok(same)
        })
    }

    /// Lists names below the held product; an empty path lists the product itself.
    /// # Errors
    /// An unsafe path or object, a failed listing, or a changed custody chain.
    pub fn erase_entries(&self, relative: &Path) -> Result<Vec<OsString>, AcquisitionError> {
        self.in_product(|root, user| {
            let names = relative_names(relative)?;
            let dir = descend(root, &names, user)?;
            let limits = Limits {
                entries: usize::MAX,
                ..LIMITS
            };
            Ok(list(&dir, limits, &mut 0)?
                .into_iter()
                .map(|name| OsString::from_vec(name.into_bytes()))
                .collect())
        })
    }

    /// Looks for an entry below the held product without opening it or following links.
    /// # Errors
    /// An unsafe path or object, a failed inspection, or a changed custody chain.
    pub fn erase_exists(&self, relative: &Path) -> Result<bool, AcquisitionError> {
        self.in_product(|root, user| {
            present(leaf(root, relative, user).and_then(|(parent, name)| look(&parent, &name)))
                .map(|entry| entry.is_some())
        })
    }

    /// Opens a checked plain file below the held product, or returns `None` if it is absent.
    /// Closing the file would drop any POSIX record lock held on it by this process.
    /// # Errors
    /// An unsafe path or object, a failed open, or a changed custody chain.
    pub fn erase_plain(&self, relative: &Path) -> Result<Option<File>, AcquisitionError> {
        self.in_product(|root, user| {
            let (parent, name) = leaf(root, relative, user)?;
            present(existing(&parent, &name, FILE_FLAGS, user))
                .map(|held| held.map(|(file, _)| file))
        })
    }

    /// Opens or makes a plain lock file below the held product, without taking the lock.
    /// # Errors
    /// An unsafe path or object, a failed open, or a changed custody chain.
    pub fn erase_plain_lock(&self, relative: &Path) -> Result<File, AcquisitionError> {
        self.in_product(|root, user| {
            let (parent, name) = leaf(root, relative, user)?;
            take_or_create(&parent, &name, FILE_FLAGS, user)
        })
    }

    /// Opens a file with the model store's final seal below the held product.
    /// # Errors
    /// An unsafe path or seal, a failed open, or a changed custody chain.
    pub fn erase_model(&self, relative: &Path) -> Result<File, AcquisitionError> {
        self.in_product(|root, user| {
            let (parent, name) = leaf(root, relative, user)?;
            open_sealed_at(&parent, &name, FILE_FLAGS, 0o400, user)
        })
    }

    /// Removes an entry below the held product with the no-follow tree delete.
    /// # Errors
    /// An unsafe path or object, a failed removal or flush, or a changed custody chain.
    pub fn erase_remove(&self, relative: &Path) -> Result<(), AcquisitionError> {
        self.erase_under(relative, |parent, name, _| remove_tree_at(parent, &name))
    }

    /// Removes a model or log below the held product with the model store's checked delete.
    /// # Errors
    /// An unsafe path or object, a failed removal or flush, or a changed custody chain.
    pub fn erase_remove_private(&self, relative: &Path) -> Result<(), AcquisitionError> {
        self.erase_under(relative, |parent, name, user| {
            remove_checked_at(parent, name, user, None, || self.check().map_err(admission))
        })
    }

    fn erase_under(
        &self,
        relative: &Path,
        remove: impl FnOnce(&File, CString, libc::uid_t) -> Result<(), Untrusted>,
    ) -> Result<(), AcquisitionError> {
        self.in_product(|root, user| {
            let Some((parent, name)) = present(leaf(root, relative, user))? else {
                return Ok(());
            };
            remove(&parent, name, user)
        })
    }

    /// Removes and flushes a marker in the held product; also flushes if already absent.
    /// # Errors
    /// An unsafe marker, a failed unlink or flush, or a changed custody chain.
    pub fn erase_unmark(&self, name: &str) -> Result<(), AcquisitionError> {
        let name = basename(name)?;
        self.in_product(|root, user| {
            if let Some(marker) = marker_at(duplicate(root)?, name, user)? {
                unmark(marker)?;
            }
            Ok(())
        })
    }

    /// Renames a checked marker within the held product without replacing a destination.
    /// # Errors
    /// An unsafe marker, a failed rename or flush, or a changed custody chain.
    pub fn erase_rename_marker(&self, from: &str, to: &str) -> Result<(), AcquisitionError> {
        let from = basename(from)?;
        let to = basename(to)?;
        self.in_product(|root, user| {
            let (_file, seen) = existing(root, &from, FILE_FLAGS, user)?;
            named(root, &from, &seen)?;
            rename(root, &from, &to)?;
            full_sync(root)
        })
    }

    /// Replaces the held product's settings with the kept model listing.
    /// # Errors
    /// A changed custody chain, or the normal settings replacement refusal.
    pub fn replace_settings(&self, text: &[u8]) -> Result<(), SettingsWriteError> {
        replace_held_settings(&self.product_directories()?, text)
    }
}

fn relative_names(path: &Path) -> Result<Vec<CString>, Untrusted> {
    if path.is_absolute() {
        return Err(Untrusted::Unsafe);
    }
    if path.as_os_str().is_empty() {
        return Ok(Vec::new());
    }
    components(path)
}

fn leaf(root: &File, path: &Path, user: libc::uid_t) -> Result<(File, CString), Untrusted> {
    let mut names = relative_names(path)?;
    let name = names.pop().ok_or(Untrusted::Unsafe)?;
    Ok((descend(root, &names, user)?, name))
}

fn descend(root: &File, names: &[CString], user: libc::uid_t) -> Result<File, Untrusted> {
    names.iter().try_fold(duplicate(root)?, |parent, name| {
        private_folder(&parent, name, user).map(|(folder, _)| folder)
    })
}

fn duplicate(file: &File) -> Result<File, Untrusted> {
    file.try_clone().map_err(|_| Untrusted::Io)
}

fn admission(error: AcquisitionError) -> Untrusted {
    match error {
        AcquisitionError::Admission(error) => error,
        AcquisitionError::Open(_) => Untrusted::Io,
    }
}
