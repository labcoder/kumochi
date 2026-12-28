//! Model storage uses ordinary physical local paths only. Every adapter must reject network
//! locations, redirected ancestors, reparse/symbolic links and multiply named writable files without
//! following them or changing existing data. On Windows, checked parents stay bound against renaming;
//! checked files stay bound against mutation and replacement while constructors consume paths.
//! Read-only hard-linked finals are allowed only under those same held-file guarantees.
//! Writable opens never truncate before checking ownership, aliases and exclusive access.
//! Publication renames the checked partial handle into a held parent without replacing a new
//! arrival. Callers preflight every final and partial before deleting, truncating or writing.
//! Installation denies write sharing on its owned model root and part directory until every
//! needed partial handle is acquired, so an empty directory cannot redirect creation. As with the
//! shared primitive, medium-integrity code running as this user can already change the brain,
//! so it isn't defended against here.
//!
//! macOS can't deny sharing: a descriptor holds an object, not its name. Its adapter narrows the
//! contract instead. Every model path is below the admitted
//! Application Support anchor, every folder below it is this user's at 0700 with no ACL on the
//! anchor's volume, each entry is looked at before it's opened, and one cooperating writer performs
//! every install. An entry that already exists is admitted on its present metadata, not proven to
//! have been made that way. Partials are created exclusively at 0600 and `flock`ed. Finals are sealed 0400 with
//! one link before they're renamed into place, so a hard-linked final refuses there. Each step
//! that relies on a name re-checks it against the held descriptor, and a valid final is kept
//! only once its name still gives it.
//!
//! shortcut: on macOS this user can rename or swap a checked name between two calls, and a swap to
//! another valid sealed final isn't detected; upgrade if a non-cooperating same-user writer enters
//! the threat model, or if storage made before first use must be proven private.

use std::fs::File;
use std::path::Path;

use kumochi_protocol::voice::ModelFile;

use super::library::{PinError, check_pin};
use super::{Untrusted, hold_model_chain, model_file, validate_model_path};

/// Why [`ModelFiles::pinned`] refused. It names a kind only, never a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unpinned {
    /// The folder or a file was refused before anything was read.
    Path(Untrusted),
    /// A file's size or SHA-256 differs from its pin, or its name has none.
    Changed,
    /// A file couldn't be read.
    Io,
}

/// Files in a part folder, each held against writers, deleters and renames, after the folder's
/// path is checked and every folder on it from the root is held open. On Windows a folder with an
/// open handle below it can't be renamed or replaced, so the path stays put while this lives.
pub(crate) struct ModelFiles {
    pub(crate) files: Vec<File>,
    _parents: Vec<File>,
}

impl ModelFiles {
    #[cfg(target_os = "macos")]
    pub(super) fn from_opened(
        files: impl Iterator<Item = Result<File, Untrusted>>,
    ) -> Result<Self, Untrusted> {
        Ok(Self {
            files: files.collect::<Result<_, _>>()?,
            _parents: Vec::new(),
        })
    }

    pub(crate) fn open(dir: &Path, names: &[&str]) -> Result<Self, Untrusted> {
        validate_model_path(dir)?;
        let parents = hold_model_chain(dir)?;
        Ok(Self {
            _parents: parents,
            ..Self::open_inside(dir, names)?
        })
    }

    /// Opens `names` in `dir` and checks each against its pin through the handle that's then held
    /// until the engine made from it drops. On Windows that handle keeps the file from being
    /// changed; on the Mac it can't (see the module's shortcut). A name without a pin is refused,
    /// and a refused file is left as it is.
    pub(crate) fn pinned(
        dir: &Path,
        names: &[&str],
        pins: &[&ModelFile],
    ) -> Result<Self, Unpinned> {
        let mut held = Self::open(dir, names).map_err(Unpinned::Path)?;
        for (name, file) in names.iter().zip(&mut held.files) {
            let pin = pins.iter().find(|pin| pin.name == *name);
            let pin = pin.ok_or(Unpinned::Changed)?;
            check_pin(file, pin.bytes, pin.sha256, None).map_err(|error| match error {
                PinError::Mismatch => Unpinned::Changed,
                PinError::Io => Unpinned::Io,
            })?;
        }
        Ok(held)
    }

    /// The files alone, for the GPU voice's worker: it can't open the folders above its part from
    /// its container, so the brain checks and holds them with [`ModelFiles::open`] for the Load.
    pub(crate) fn open_inside(dir: &Path, names: &[&str]) -> Result<Self, Untrusted> {
        let files = names
            .iter()
            .map(|name| model_file(&dir.join(name)))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            files,
            _parents: Vec::new(),
        })
    }
}
