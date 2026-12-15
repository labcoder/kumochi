//! The per-user data folder, from the resolver the brain shares: today's route in an ordinary
//! build, and in Gate and debug builds the override pair, admitted before the first write, or
//! the Known Folder.

use std::path::{Path, PathBuf};

use kumochi_protocol::constants;
use kumochi_storage::{Today, local_app_data};

use crate::platform::ProfileFolder;

/// This product's folder in the local application data root, unless the resolver refuses.
pub fn data_dir() -> Option<PathBuf> {
    Some(
        local_app_data(Today::Environment)
            .ok()?
            .join(constants::DATA_DIR),
    )
}

/// The profile's folder in the local application data root, as [`profile_folder_in`] admits it.
pub fn profile_folder() -> Option<ProfileFolder> {
    profile_folder_in(&local_app_data(Today::Environment).ok()?)
}

/// This product's folder in `root` when it's there and admitted, held: a folder of the user's
/// own, no junction or link out of the profile. Creates nothing.
fn profile_folder_in(root: &Path) -> Option<ProfileFolder> {
    let folder = root.join(constants::DATA_DIR);
    let held = kumochi_storage::existing_product_folder(&folder).ok()?;
    Some(ProfileFolder::new(folder, held))
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    /// Only an existing, admitted product folder is the profile's: a missing one isn't made, a
    /// file or a junction in its place opens nothing, and the admitted one can't be moved while
    /// it's held. Mutations: look it up with the creating `product_folder` (the missing folder is
    /// made); drop the admission (the junction is followed out).
    #[test]
    fn only_an_admitted_product_folder_is_the_profile_folder() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("after the epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("profile-{}-{nanos}", std::process::id()));
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("a fresh root");
        let folder = root.join(constants::DATA_DIR);
        let missing = profile_folder_in(&root);
        let made = folder.exists();
        std::fs::write(&folder, b"").expect("a file in the folder's place");
        let file = profile_folder_in(&root);
        std::fs::remove_file(&folder).expect("remove the file");
        std::fs::create_dir(&folder).expect("the junction's folder");
        kumochi_storage::set_junction(&folder, &elsewhere).expect("a junction out of the profile");
        let junction = profile_folder_in(&root);
        std::fs::remove_dir(&folder).expect("remove the junction");
        kumochi_storage::product_folder(&folder).expect("the brain's product folder");
        let admitted = profile_folder_in(&root);
        let moved = std::fs::rename(&folder, root.join("moved")).is_ok();
        let path = admitted.as_ref().map(|held| held.path().to_owned());
        drop(admitted);
        std::fs::remove_dir_all(&root).expect("remove the fixture root");
        assert_eq!((missing.is_none(), made), (true, false), "nothing made");
        assert!(file.is_none());
        assert!(junction.is_none());
        assert_eq!(path, Some(folder));
        assert!(!moved, "the held folder stays where it was admitted");
    }
}
