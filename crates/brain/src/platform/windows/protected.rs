//! The brain's protected operations on a held chain: model storage and the user's known folders,
//! built from kumochi-storage's chain check, which documents the threat model. Marker files,
//! plain holds and deletion live in kumochi-storage and are re-exported here.

use std::io;
use std::path::PathBuf;

#[cfg(test)]
pub(crate) use kumochi_storage::checked::final_path_matches;
use kumochi_storage::checked::{
    Kind, Trusted, attributes, check, names, open, same_final_path, unlink_on_close,
};
pub(in crate::platform) use kumochi_storage::checked::{check_marker, file_id};
use kumochi_storage::known_folder;
#[cfg(test)]
use kumochi_storage::user_sid;
#[cfg(test)]
pub(crate) use kumochi_storage::{DaclEntry, dacl_entries, dacl_sddl, set_dacl};
pub(crate) use kumochi_storage::{hold_chain, hold_chain as hold_model_chain, owner_only_dir};
pub(crate) use kumochi_storage::{
    hold_file, hold_or_create_plain, hold_plain, mark, mark_len, marker, private_dir, remove_tree,
    unmark,
};
#[cfg(test)]
pub(crate) use kumochi_storage::{pause_after_check, paused};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_RoamingAppData,
};

use crate::platform::{Untrusted, UserFolders};

mod models;
pub(crate) use models::{
    check_model_final, create_model_dir, create_model_write, discard_model, hold_model_creation,
    keep_model_final, model_file, model_final, open_model_write, publish_model, remove_model_tree,
    resume_model_write, validate_model_path,
};

/// The local application data folder as the shell knows it, for path-sensitive test scratch.
/// Product code takes its folders from kumochi-storage's resolver.
#[cfg(test)]
pub(crate) fn local_app_data() -> io::Result<PathBuf> {
    known_folder(FOLDERID_LocalAppData)
}

/// The user's profile folder as the shell knows it, not as `USERPROFILE` says.
pub(crate) fn profile_dir() -> io::Result<PathBuf> {
    known_folder(FOLDERID_Profile)
}

/// The user's own profile, roaming and local application data folders as the shell knows them,
/// never as the brain's environment says.
pub(crate) fn user_folders() -> io::Result<UserFolders> {
    Ok(UserFolders {
        profile: profile_dir()?,
        appdata: known_folder(FOLDERID_RoamingAppData)?,
        local_appdata: known_folder(FOLDERID_LocalAppData)?,
    })
}

/// This user's SID, for tests to expect.
#[cfg(test)]
pub(crate) fn this_user() -> String {
    user_sid().expect("this user's SID")
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use crate::scratch::Scratch;

    /// An owner-only tree under a trusted root; other accounts may change the temp folder.
    fn scratch(name: &str) -> (Scratch, PathBuf) {
        let scratch = Scratch::under(&super::local_app_data().expect("local app data"), name);
        let root = scratch.join("owner-only");
        drop(super::owner_only_dir(&root).expect("an owner-only folder"));
        fs::write(root.join("file"), b"contents").expect("a file");
        fs::create_dir(root.join("folder")).expect("a folder");
        (scratch, root)
    }

    #[test]
    fn the_default_local_app_data_chain_passes_the_existing_boundary() {
        let (_scratch, root) = scratch("local-app-data-chain");
        let roaming_profile = root.join("Profile");
        let local = roaming_profile.join("AppData").join("Local");
        fs::create_dir_all(&local).expect("ordinary profile chain");
        super::models::validate_model_path(&local).expect("ordinary local profile drive");

        let moved = root.join("Moved");
        let held = super::hold_chain(&local).expect("ordinary local application data");
        assert!(
            fs::rename(&roaming_profile, &moved).is_err(),
            "a held ancestor cannot move"
        );
        assert!(
            local.is_dir(),
            "a refused move preserves the original chain"
        );
        assert!(!moved.exists());
        drop(held);
        fs::rename(&roaming_profile, &moved).expect("releasing the chain allows the move");
        assert!(moved.join("AppData").join("Local").is_dir());
    }
}
