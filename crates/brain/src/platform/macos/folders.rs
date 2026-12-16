use std::path::PathBuf;

use kumochi_protocol::constants;
use kumochi_storage::application_support_dir;

/// The per-user data candidate beneath the OS's Application Support folder.
#[must_use]
pub fn data_dir() -> Option<PathBuf> {
    Some(application_support_dir().ok()?.join(constants::DATA_DIR))
}

/// The root trusted test scratch goes under: the commissioned fixture parent a native run names,
/// else the temp folder, spelled canonically because storage never follows a link. Model storage
/// is anchored there, so tests never reach Application Support: storage refuses, before any
/// scratch is made, a root that shares a folder with it.
#[cfg(test)]
pub(crate) fn trusted_fixture_root() -> PathBuf {
    let root = std::env::var_os("STORAGE_ADMISSION_FIXTURE_PARENT")
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .canonicalize()
        .expect("an existing fixture root");
    kumochi_storage::anchor_models_at(&root);
    root
}

/// Configuration and data share the same per-user Application Support candidate.
#[must_use]
pub fn config_dir() -> Option<PathBuf> {
    data_dir()
}
