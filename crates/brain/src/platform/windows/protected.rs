//! The user's known folders, the Windows-only checks the host machine's files use, and the test
//! hooks of kumochi-storage's protected operations, which the brain reaches through its shared
//! facade in `platform::protected`.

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
use windows_sys::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_RoamingAppData, FOLDERID_Windows,
};

use crate::platform::{FoldersFor, UserFolders};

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

/// For a sign-in only, the user's own profile, roaming and local application data folders and
/// the Windows folder, as the shell knows them, never as the brain's environment says.
pub(crate) fn user_folders(launch: FoldersFor) -> io::Result<Option<UserFolders>> {
    if launch != FoldersFor::SignIn {
        return Ok(None);
    }
    Ok(Some(UserFolders::SignIn {
        profile: profile_dir()?,
        appdata: known_folder(FOLDERID_RoamingAppData)?,
        local_appdata: known_folder(FOLDERID_LocalAppData)?,
        work: known_folder(FOLDERID_Windows)?,
    }))
}

/// This user's SID, for tests to expect.
#[cfg(test)]
pub(crate) fn this_user() -> String {
    user_sid().expect("this user's SID")
}
