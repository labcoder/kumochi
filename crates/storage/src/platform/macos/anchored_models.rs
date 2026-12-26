//! Model operations below the user's Application Support folder, which the brain's macOS facade
//! forwards. A failure to locate the anchor is always `Untrusted::Io`, and a build with test hooks
//! has no anchor until a test sets one apart from the real Application Support.

use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};

use super::models::{self, Seal};
use crate::Untrusted;
use crate::{PartialFile, PublishRefused};

#[cfg(any(test, feature = "test-support"))]
static FIXTURE_ANCHOR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Roots this process's model storage at `anchor`. A build with test hooks never falls back to
/// Application Support for its model anchor: until this runs, finding the anchor refuses `Io`.
///
/// # Panics
/// When `anchor` and the user's Application Support share a folder, or that can't be ruled out,
/// and when this process already anchored model storage somewhere else.
#[cfg(any(test, feature = "test-support"))]
pub fn anchor_models_at(anchor: &Path) {
    assert!(
        apart_from_support(anchor),
        "a model fixture anchor must share no folder with the user's Application Support"
    );
    let held = FIXTURE_ANCHOR.get_or_init(|| anchor.to_path_buf());
    assert_eq!(held, anchor, "one model anchor per process");
}

/// Whether a fixture `root` and the user's real Application Support share no folder. False when
/// Support can't be located or either path can't be resolved, so a test fixture never lands there.
#[cfg(any(debug_assertions, test, feature = "test-support"))]
pub fn apart_from_support(root: &Path) -> bool {
    super::application_support_dir().is_ok_and(|support| apart(root, &support))
}

/// Whether neither path contains the other. Folders compare by device and inode, since an APFS
/// firmlink gives one folder two resolved names. Only names are looked up; nothing is opened.
#[cfg(any(debug_assertions, test, feature = "test-support"))]
fn apart(root: &Path, support: &Path) -> bool {
    match (Located::of(root), Located::of(support)) {
        (Some(root), Some(support)) => !root.within(&support) && !support.within(&root),
        _ => false,
    }
}

/// A path as the identities of its deepest existing folder and that folder's ancestors, nearest
/// first, and the missing plain names below it.
// shortcut: a folder reached through a second mount of its volume has another `st_dev` and
// compares as a different folder; compare volume UUIDs if a fixture parent can sit on such a mount.
#[cfg(any(debug_assertions, test, feature = "test-support"))]
struct Located {
    chain: Vec<(u64, u64)>,
    missing: Vec<OsString>,
}

#[cfg(any(debug_assertions, test, feature = "test-support"))]
impl Located {
    /// `None` when a lookup fails or a missing name isn't a plain one.
    fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt as _;
        let mut missing = Vec::new();
        let mut at = path;
        let real = loop {
            match std::fs::canonicalize(at) {
                Ok(real) => break real,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    missing.push(at.file_name()?.to_owned());
                    at = at.parent()?;
                }
                Err(_) => return None,
            }
        };
        missing.reverse();
        let chain = real
            .ancestors()
            .map(|folder| {
                std::fs::metadata(folder)
                    .ok()
                    .map(|folder| (folder.dev(), folder.ino()))
            })
            .collect::<Option<_>>()?;
        Some(Self { chain, missing })
    }

    /// Whether this is `outer` or below it. A missing `outer` can hold nothing that exists, so
    /// then both must stop at the same folder and this one's missing names continue `outer`'s.
    fn within(&self, outer: &Self) -> bool {
        if outer.missing.is_empty() {
            self.chain.contains(&outer.chain[0])
        } else {
            self.chain[0] == outer.chain[0] && self.missing.starts_with(&outer.missing)
        }
    }
}

fn anchor() -> Result<PathBuf, Untrusted> {
    #[cfg(test)]
    if let Some(anchor) = tests::ANCHOR.with(|anchor| anchor.borrow().clone()) {
        return Ok(anchor);
    }
    default_anchor()
}

/// A build carrying test hooks never falls back to the user's real folder.
#[cfg(any(test, feature = "test-support"))]
fn default_anchor() -> Result<PathBuf, Untrusted> {
    FIXTURE_ANCHOR.get().cloned().ok_or(Untrusted::Io)
}

#[cfg(not(any(test, feature = "test-support")))]
fn default_anchor() -> Result<PathBuf, Untrusted> {
    super::application_support_dir().map_err(|_| Untrusted::Io)
}

/// Checks the path without opening any of its components.
///
/// # Errors
/// Refuses a path that isn't strictly below Application Support through plain names.
pub fn validate_model_path(path: &Path) -> Result<(), Untrusted> {
    models::validate_private_path(&anchor()?, path)
}

/// Holds the chain to a private model folder without creating it.
///
/// # Errors
/// Refuses missing or untrusted folders as in [`crate::hold_private_chain`].
pub fn hold_model_chain(path: &Path) -> Result<Vec<File>, Untrusted> {
    models::hold_private_chain(&anchor()?, path)
}

/// Holds the chain to a model folder, creating missing private folders.
///
/// # Errors
/// Refuses an untrusted chain or a failed creation or flush as in [`crate::create_private_dir`].
pub fn create_model_dir(path: &Path) -> Result<Vec<File>, Untrusted> {
    models::create_private_dir(&anchor()?, path)
}

/// Holds the private folder, not its name: each later step checks again.
///
/// # Errors
/// Refuses a missing or untrusted chain as in [`hold_model_chain`].
pub fn hold_model_creation(path: &Path) -> Result<File, Untrusted> {
    hold_model_chain(path)?.pop().ok_or(Untrusted::Io)
}

/// Opens a sealed final for loading.
///
/// # Errors
/// Refuses a missing or untrusted final as in [`model_final`].
pub fn model_file(path: &Path) -> Result<File, Untrusted> {
    model_final(path)
}

/// Opens a sealed final for the installer to hash.
///
/// # Errors
/// Refuses a missing file, an untrusted path or a file not sealed at 0400.
pub fn model_final(path: &Path) -> Result<File, Untrusted> {
    models::open_sealed(&anchor()?, path, Seal::ReadOnly)
}

/// Checks that the final's name still gives the held file.
///
/// # Errors
/// Refuses a changed name or an untrusted folder as in [`crate::check_named`].
pub fn check_model_final(file: &File, path: &Path) -> Result<(), Untrusted> {
    models::check_named(&anchor()?, file, path)
}

/// Rechecks a valid final's name and seal and flushes its folder and the file.
///
/// # Errors
/// Refuses a failed check or flush as in [`crate::keep_sealed`].
pub fn keep_model_final(file: &File, path: &Path) -> Result<(), Untrusted> {
    models::keep_sealed(&anchor()?, file, path, Seal::ReadOnly)
}

/// Locks an existing partial without unsealing a stopped publish.
///
/// # Errors
/// Refuses a missing, untrusted or locked partial as in [`crate::open_private_write`].
pub fn open_model_write(path: &Path) -> Result<PartialFile, Untrusted> {
    models::open_private_write(&anchor()?, path)
}

/// Makes a partial from [`open_model_write`] writable, unsealing a stopped publish's file.
///
/// # Errors
/// Refuses a failed identity check or reopen as in [`crate::resume_private_write`].
pub fn resume_model_write(file: PartialFile, path: &Path) -> Result<PartialFile, Untrusted> {
    models::resume_private_write(&anchor()?, file, path)
}

/// Creates and locks a new private partial.
///
/// # Errors
/// Refuses an existing entry or failed creation checks as in [`crate::create_private_file`].
pub fn create_model_write(path: &Path) -> Result<PartialFile, Untrusted> {
    models::create_private_file(&anchor()?, path)
}

/// Deletes the named final through its held parent.
///
/// # Errors
/// Refuses a partial name, an identity mismatch or a failed deletion or flush.
pub fn discard_model(file: File, parent: &File, path: &Path) -> Result<(), Untrusted> {
    models::discard_final(&anchor()?, &file, parent, path)?;
    drop(file);
    Ok(())
}

/// Deletes a partial through its held parent while the partial is locked.
///
/// # Errors
/// Refuses a final name, an identity mismatch or a failed deletion or flush as in [`crate::discard_entry`].
pub fn discard_model_partial(
    file: PartialFile,
    parent: &File,
    path: &Path,
) -> Result<(), Untrusted> {
    models::discard_entry(&anchor()?, file, parent, path)
}

/// Seals and publishes `file`, whose name is `target`'s plus `.part`, without replacing a final,
/// and returns a read-only descriptor of the final.
///
/// # Errors
/// Refuses invalid names, changed objects or failed publication as in [`crate::seal_and_publish`],
/// handing back what it left. A flush can fail after the final is visible.
pub fn publish_model(
    file: PartialFile,
    parent: &File,
    target: &Path,
) -> Result<File, PublishRefused> {
    let mut name = match target.file_name() {
        Some(name) => OsString::from(name),
        None => return Err(PublishRefused::partial(Untrusted::Unsafe, file)),
    };
    name.push(".part");
    let support = match anchor() {
        Ok(support) => support,
        Err(why) => return Err(PublishRefused::partial(why, file)),
    };
    models::seal_and_publish(
        &support,
        file,
        parent,
        &target.with_file_name(name),
        target,
        Seal::ReadOnly,
    )
}

/// Checks the whole model folder before deleting it. A missing leaf counts as removed only
/// if the parent chain is admitted and the parent folder flush succeeds.
///
/// # Errors
/// Refuses a non-folder, an untrusted tree or failed removal as in [`crate::remove_private_tree`].
pub fn remove_model_tree(path: &Path) -> Result<(), Untrusted> {
    models::remove_private_tree(&anchor()?, path)
}

/// Deletes one model file, checked as a file in [`remove_model_tree`]'s tree. A missing file
/// counts as removed only if its folder chain is admitted and the folder flush succeeds.
///
/// # Errors
/// Refuses a folder, a link or an untrusted file as in [`crate::remove_private_file`].
pub fn remove_model_file(path: &Path) -> Result<(), Untrusted> {
    models::remove_private_file(&anchor()?, path)
}

#[cfg(test)]
mod tests;
