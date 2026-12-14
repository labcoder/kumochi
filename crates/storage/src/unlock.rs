//! A file whose lock ends before its close, the one unlock-before-close owner in storage.

use std::fs::File;

/// A file that unlocks before it closes. A `flock` belongs to the open file description, so a
/// copy another process inherited (until its exec) would otherwise keep the lock past our close.
/// Taking the lock stays the owner's. Only a Windows publish takes the file out, keeping it as
/// the final's handle.
pub(crate) struct UnlockOnDrop(pub(crate) Option<File>);

impl UnlockOnDrop {
    pub(crate) fn new(file: File) -> Self {
        Self(Some(file))
    }

    pub(crate) fn file(&self) -> &File {
        self.0
            .as_ref()
            .expect("the file is held until it's released")
    }
}

impl Drop for UnlockOnDrop {
    fn drop(&mut self) {
        if let Some(file) = &self.0 {
            unlock(file);
        }
    }
}

/// A failed unlock leaves the release to the last close, so it's reported, by its kind alone.
pub(crate) fn unlock(file: &File) {
    if let Err(error) = file.unlock() {
        tracing::warn!(kind = ?error.kind(), "unlocking a file failed; its close releases it");
    }
}
