//! The brain's protected operations, one set on every target: kumochi-storage's on Windows; on
//! macOS its chain checks, plus its model operations in the brain's tests until part B removes
//! that test gate after the native check (OSC-1509), with the rest unsupported; unsupported
//! elsewhere.

#[cfg(target_os = "macos")]
pub(crate) use kumochi_storage::{Left, PartialFile};
#[cfg(windows)]
pub(crate) use kumochi_storage::{
    Left, PartialFile, Untrusted, check_model_final, create_model_dir, create_model_write,
    discard_model, discard_model_partial, hold_chain, hold_chain as hold_model_chain,
    hold_model_creation, hold_or_create_plain, hold_plain, keep_model_final, mark, mark_len,
    marker, model_file, model_final, open_model_write, owner_only_dir, private_dir, publish_model,
    remove_model_file, remove_model_tree, remove_tree, resume_model_write, unmark,
    validate_model_path,
};

/// Why a path can't be trusted. It carries no path.
#[cfg(not(windows))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(
    not(target_os = "macos"),
    expect(
        dead_code,
        reason = "only a native adapter can classify a checked path"
    )
)]
pub(crate) enum Untrusted {
    #[error("a path component doesn't exist")]
    Missing,
    #[error("a path component is a reparse point or resolves elsewhere")]
    Reparse,
    #[error("someone other than this user or the system can change a path component")]
    Unsafe,
    #[error("a path component can't be opened or read")]
    Io,
    #[error("protected paths are unsupported on this platform")]
    Unsupported,
}

/// Whether `error` says this platform has no protected paths at all.
#[cfg(windows)]
pub(crate) fn is_unsupported(_: Untrusted) -> bool {
    false
}

/// Whether `error` says this platform has no protected paths at all.
#[cfg(not(windows))]
pub(crate) fn is_unsupported(error: Untrusted) -> bool {
    error == Untrusted::Unsupported
}

#[cfg(target_os = "macos")]
impl From<kumochi_storage::Untrusted> for Untrusted {
    fn from(error: kumochi_storage::Untrusted) -> Self {
        match error {
            kumochi_storage::Untrusted::Missing => Self::Missing,
            kumochi_storage::Untrusted::Reparse => Self::Reparse,
            kumochi_storage::Untrusted::Unsafe => Self::Unsafe,
            kumochi_storage::Untrusted::Io => Self::Io,
        }
    }
}

/// A refused publish and what it left, as storage reports one, with the brain's error.
#[cfg(not(windows))]
pub(crate) struct PublishRefused {
    pub(crate) why: Untrusted,
    pub(crate) left: Left,
}

/// The held private root: kumochi-storage's macOS folder checks, with the brain's error.
#[cfg(target_os = "macos")]
mod held {
    use std::fs::File;
    use std::path::Path;

    use super::Untrusted;

    pub(crate) fn hold_chain(path: &Path) -> Result<Vec<File>, Untrusted> {
        kumochi_storage::hold_chain(path).map_err(Untrusted::from)
    }

    pub(crate) fn owner_only_dir(path: &Path) -> Result<File, Untrusted> {
        kumochi_storage::owner_only_dir(path).map_err(Untrusted::from)
    }

    /// `owner_only_dir` already admits only mode 0700 with no ACL, which nothing inherits from.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "keeps the fallible signature the Windows arm needs"
    )]
    pub(crate) fn private_dir(_: &File) -> Result<(), Untrusted> {
        Ok(())
    }
}

#[cfg(target_os = "macos")]
pub(crate) use held::{hold_chain, owner_only_dir, private_dir};

/// kumochi-storage's macOS model operations, anchored below Application Support, with the
/// brain's error. Only the brain's tests build them, and storage's test hooks hold them to a
/// fixture anchor, until the native check (OSC-1509 part B) removes this module's test gate.
#[cfg(all(target_os = "macos", test))]
mod models {
    use std::fs::File;
    use std::path::Path;

    use kumochi_storage as storage;

    use super::{PartialFile, PublishRefused, Untrusted};

    pub(crate) fn validate_model_path(path: &Path) -> Result<(), Untrusted> {
        storage::validate_model_path(path).map_err(Untrusted::from)
    }

    pub(crate) fn hold_model_chain(path: &Path) -> Result<Vec<File>, Untrusted> {
        storage::hold_model_chain(path).map_err(Untrusted::from)
    }

    pub(crate) fn create_model_dir(path: &Path) -> Result<Vec<File>, Untrusted> {
        storage::create_model_dir(path).map_err(Untrusted::from)
    }

    pub(crate) fn hold_model_creation(path: &Path) -> Result<File, Untrusted> {
        storage::hold_model_creation(path).map_err(Untrusted::from)
    }

    pub(crate) fn model_file(path: &Path) -> Result<File, Untrusted> {
        storage::model_file(path).map_err(Untrusted::from)
    }

    pub(crate) fn model_final(path: &Path) -> Result<File, Untrusted> {
        storage::model_final(path).map_err(Untrusted::from)
    }

    pub(crate) fn check_model_final(file: &File, path: &Path) -> Result<(), Untrusted> {
        storage::check_model_final(file, path).map_err(Untrusted::from)
    }

    pub(crate) fn keep_model_final(file: &File, path: &Path) -> Result<(), Untrusted> {
        storage::keep_model_final(file, path).map_err(Untrusted::from)
    }

    pub(crate) fn open_model_write(path: &Path) -> Result<PartialFile, Untrusted> {
        storage::open_model_write(path).map_err(Untrusted::from)
    }

    pub(crate) fn resume_model_write(
        file: PartialFile,
        path: &Path,
    ) -> Result<PartialFile, Untrusted> {
        storage::resume_model_write(file, path).map_err(Untrusted::from)
    }

    pub(crate) fn create_model_write(path: &Path) -> Result<PartialFile, Untrusted> {
        storage::create_model_write(path).map_err(Untrusted::from)
    }

    pub(crate) fn discard_model(file: File, parent: &File, path: &Path) -> Result<(), Untrusted> {
        storage::discard_model(file, parent, path).map_err(Untrusted::from)
    }

    pub(crate) fn discard_model_partial(
        file: PartialFile,
        parent: &File,
        path: &Path,
    ) -> Result<(), Untrusted> {
        storage::discard_model_partial(file, parent, path).map_err(Untrusted::from)
    }

    pub(crate) fn publish_model(
        file: PartialFile,
        parent: &File,
        target: &Path,
    ) -> Result<File, PublishRefused> {
        storage::publish_model(file, parent, target).map_err(|refused| PublishRefused {
            why: refused.why.into(),
            left: refused.left,
        })
    }

    pub(crate) fn remove_model_tree(path: &Path) -> Result<(), Untrusted> {
        storage::remove_model_tree(path).map_err(Untrusted::from)
    }

    pub(crate) fn remove_model_file(path: &Path) -> Result<(), Untrusted> {
        storage::remove_model_file(path).map_err(Untrusted::from)
    }

    #[cfg(test)]
    mod tests {
        use std::path::Path;

        use super::*;
        use crate::platform::ModelFiles;

        #[test]
        fn model_operations_refuse_outside_the_fixture_anchor_before_opening_anything() {
            let root = crate::platform::trusted_fixture_root();
            let outside = Path::new("/kumochi-never-exists/models/part");

            assert_eq!(validate_model_path(&root.join("models/part")), Ok(()));
            assert_eq!(validate_model_path(outside), Err(Untrusted::Unsafe));
            assert_eq!(
                ModelFiles::open(outside, &[]).err(),
                Some(Untrusted::Unsafe)
            );
            assert_eq!(create_model_dir(outside).err(), Some(Untrusted::Unsafe));
            assert_eq!(
                create_model_write(&outside.join("model.onnx.part")).err(),
                Some(Untrusted::Unsafe)
            );
            assert_eq!(remove_model_tree(outside), Err(Untrusted::Unsafe));
            assert_eq!(
                remove_model_file(&outside.join("model.onnx")),
                Err(Untrusted::Unsafe)
            );
            assert!(!Path::new("/kumochi-never-exists").exists());
        }
    }
}

#[cfg(all(target_os = "macos", test))]
pub(crate) use models::{
    check_model_final, create_model_dir, create_model_write, discard_model, discard_model_partial,
    hold_model_chain, hold_model_creation, keep_model_final, model_file, model_final,
    open_model_write, publish_model, remove_model_file, remove_model_tree, resume_model_write,
    validate_model_path,
};

/// Model storage where nothing may hold it yet: off Windows, and in the Mac's shipped builds until
/// part B (OSC-1509). Model holds there use the generic chain; the rest answer `Unsupported`.
#[cfg(not(any(windows, all(target_os = "macos", test))))]
mod no_models {
    use std::fs::File;
    use std::path::Path;

    use super::{Left, PartialFile, PublishRefused, Untrusted};

    pub(crate) fn validate_model_path(_: &Path) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    /// Today's generic chain, until the native check re-exports the anchored Mac forward.
    pub(crate) fn hold_model_chain(path: &Path) -> Result<Vec<File>, Untrusted> {
        super::hold_chain(path)
    }

    pub(crate) fn keep_model_final(_: &File, _: &Path) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn resume_model_write(_: PartialFile, _: &Path) -> Result<PartialFile, Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn remove_model_tree(_: &Path) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn remove_model_file(_: &Path) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn create_model_dir(_: &Path) -> Result<Vec<File>, Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn model_file(_: &Path) -> Result<File, Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn hold_model_creation(_: &Path) -> Result<File, Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn open_model_write(_: &Path) -> Result<PartialFile, Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn model_final(_: &Path) -> Result<File, Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn check_model_final(_: &File, _: &Path) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn create_model_write(_: &Path) -> Result<PartialFile, Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn discard_model(_: File, _: &File, _: &Path) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn discard_model_partial(
        _: PartialFile,
        _: &File,
        _: &Path,
    ) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn publish_model(
        file: PartialFile,
        _: &File,
        _: &Path,
    ) -> Result<File, PublishRefused> {
        Err(PublishRefused {
            why: Untrusted::Unsupported,
            left: Left::Partial(file),
        })
    }

    #[cfg(test)]
    mod tests {
        use std::fs::File;

        use super::*;
        use crate::platform::ModelFiles;

        #[test]
        fn model_paths_refuse_without_creating_or_mutating_entries() {
            let root = crate::scratch::dir("unsupported-models");
            let kept = root.join("keep");
            let absent = root.join("absent");
            std::fs::write(&kept, b"fixture").unwrap();
            let file = || File::open(&kept).unwrap();
            let parent = File::open(root.path()).unwrap();

            let model = ModelFiles::open(root.path(), &["keep"]);
            assert_eq!(model.err(), Some(Untrusted::Unsupported));
            assert_eq!(open_model_write(&kept).err(), Some(Untrusted::Unsupported));
            assert_eq!(
                create_model_write(&absent).err(),
                Some(Untrusted::Unsupported)
            );
            assert_eq!(
                create_model_dir(&absent).err(),
                Some(Untrusted::Unsupported)
            );
            for result in [
                check_model_final(&file(), &kept),
                discard_model(file(), &parent, &kept),
                keep_model_final(&file(), &kept),
                remove_model_tree(root.path()),
                remove_model_file(&kept),
            ] {
                assert_eq!(result, Err(Untrusted::Unsupported));
            }

            assert_eq!(std::fs::read(&kept).unwrap(), b"fixture");
            assert_eq!(root.read_dir().unwrap().count(), 1);
        }
    }
}

#[cfg(not(any(windows, all(target_os = "macos", test))))]
pub(crate) use no_models::{
    check_model_final, create_model_dir, create_model_write, discard_model, discard_model_partial,
    hold_model_chain, hold_model_creation, keep_model_final, model_file, model_final,
    open_model_write, publish_model, remove_model_file, remove_model_tree, resume_model_write,
    validate_model_path,
};

#[cfg(not(windows))]
mod unsupported {
    use std::fs::File;
    use std::path::Path;

    #[cfg(target_os = "macos")]
    use kumochi_storage::Marker;

    use super::Untrusted;

    /// No partial is ever made where nothing can create one.
    #[cfg(not(target_os = "macos"))]
    #[derive(Debug)]
    pub(crate) enum PartialFile {}

    #[cfg(not(target_os = "macos"))]
    impl PartialFile {
        pub(crate) fn len(&self) -> std::io::Result<u64> {
            match *self {}
        }

        pub(crate) fn set_len(&self, _: u64) -> std::io::Result<()> {
            match *self {}
        }

        pub(crate) fn sync_all(&self) -> std::io::Result<()> {
            match *self {}
        }
    }

    #[cfg(not(target_os = "macos"))]
    impl std::io::Read for PartialFile {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            match *self {}
        }
    }

    #[cfg(not(target_os = "macos"))]
    impl std::io::Seek for PartialFile {
        fn seek(&mut self, _: std::io::SeekFrom) -> std::io::Result<u64> {
            match *self {}
        }
    }

    #[cfg(not(target_os = "macos"))]
    impl std::io::Write for PartialFile {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            match *self {}
        }

        fn flush(&mut self) -> std::io::Result<()> {
            match *self {}
        }
    }

    /// What a refused publish left, as in storage.
    #[cfg(not(target_os = "macos"))]
    pub(crate) enum Left {
        Partial(PartialFile),
        #[expect(
            dead_code,
            reason = "only storage's publish leaves a final, and nothing publishes here"
        )]
        Final(File),
    }

    /// No marker is ever found where nothing can read one.
    #[cfg(not(target_os = "macos"))]
    #[derive(Debug)]
    pub(crate) enum Marker {}

    #[cfg(not(target_os = "macos"))]
    impl Marker {
        pub(crate) fn len(&self) -> Result<u64, Untrusted> {
            match *self {}
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn hold_chain(_: &Path) -> Result<Vec<File>, Untrusted> {
        Err(Untrusted::Unsupported)
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn owner_only_dir(_: &Path) -> Result<File, Untrusted> {
        Err(Untrusted::Unsupported)
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn private_dir(_: &File) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn mark(_: &Path) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn mark_len(_: &Path, _: u64) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    /// No marker reads as none, so a profile that never owed anything opens; one that exists
    /// can't be trusted here, so it never reads as nothing owed.
    pub(crate) fn marker(path: &Path) -> Result<Option<Marker>, Untrusted> {
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            _ => Err(Untrusted::Unsupported),
        }
    }

    pub(crate) fn unmark(_: Marker) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn remove_tree(_: &Path) -> Result<(), Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn hold_plain(_: &Path) -> Result<Option<File>, Untrusted> {
        Err(Untrusted::Unsupported)
    }

    pub(crate) fn hold_or_create_plain(_: &Path) -> Result<File, Untrusted> {
        Err(Untrusted::Unsupported)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn protected_paths_refuse_without_creating_or_mutating_entries() {
            let root = crate::scratch::dir("unsupported-protected");
            let kept = root.join("keep");
            let absent = root.join("absent");
            std::fs::write(&kept, b"fixture").unwrap();
            #[cfg(not(target_os = "macos"))]
            {
                let file = File::open(&kept).unwrap();
                assert_eq!(hold_chain(root.path()).err(), Some(Untrusted::Unsupported));
                assert_eq!(owner_only_dir(&absent).err(), Some(Untrusted::Unsupported));
                assert_eq!(private_dir(&file), Err(Untrusted::Unsupported));
            }
            assert!(
                matches!(marker(&absent), Ok(None)),
                "no marker owes nothing"
            );
            assert_eq!(
                marker(&kept).err(),
                Some(Untrusted::Unsupported),
                "one that exists can't be read as nothing"
            );
            assert_eq!(hold_plain(&kept).err(), Some(Untrusted::Unsupported));
            assert_eq!(
                hold_or_create_plain(&absent).err(),
                Some(Untrusted::Unsupported)
            );
            for result in [
                mark(&absent),
                mark_len(&absent, 1),
                remove_tree(root.path()),
            ] {
                assert_eq!(result, Err(Untrusted::Unsupported));
            }

            assert_eq!(std::fs::read(&kept).unwrap(), b"fixture");
            assert_eq!(root.read_dir().unwrap().count(), 1);
        }
    }
}

#[cfg(not(windows))]
pub(crate) use unsupported::{
    hold_or_create_plain, hold_plain, mark, mark_len, marker, remove_tree, unmark,
};

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) use unsupported::{Left, PartialFile, hold_chain, owner_only_dir, private_dir};

/// Deletes a model folder as a tree and anything else as one file. Each removal refuses the
/// other kind on both platforms, so whatever is at a model name goes by its kind.
pub(crate) fn remove_model_entry(path: &std::path::Path) -> Result<(), Untrusted> {
    if std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        remove_model_tree(path)
    } else {
        remove_model_file(path)
    }
}
