//! The user's known folders, beside the protected operations on a held chain, which live in
//! kumochi-storage and are re-exported here: marker files, plain holds, deletion and model storage.

use std::io;
use std::path::PathBuf;

#[cfg(test)]
pub(crate) use kumochi_storage::checked::final_path_matches;
pub(in crate::platform) use kumochi_storage::checked::{check_marker, file_id};
use kumochi_storage::known_folder;
#[cfg(test)]
use kumochi_storage::user_sid;
#[cfg(test)]
pub(crate) use kumochi_storage::{DaclEntry, dacl_entries, dacl_sddl, set_dacl};
pub(crate) use kumochi_storage::{
    check_model_final, create_model_dir, create_model_write, discard_model, hold_model_creation,
    keep_model_final, model_file, model_final, open_model_write, publish_model, remove_model_tree,
    resume_model_write, validate_model_path,
};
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

use crate::platform::UserFolders;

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
