//! The per-user data folder, from the resolver the brain shares: today's route in an ordinary
//! build, and in Gate and debug builds the override pair, admitted before the first write, or
//! the Known Folder.

use std::path::{Path, PathBuf};

use kumochi_protocol::constants;
use kumochi_storage::{Today, local_app_data};

use crate::instance::SessionLockError;
use crate::link::{Refusal, RefusedFolder};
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

/// Admits this edition's product folder at `folder`, the shell's first write, so it's owner-only
/// from its creation. One that is a link, or that others may change, is named: the brain never
/// starts to say so, and nothing is written under it.
pub(crate) fn admit_data_dir(folder: &Path) -> Result<(), SessionLockError> {
    use kumochi_storage::Untrusted;

    kumochi_storage::product_folder(folder).map_err(|check| match check {
        Untrusted::Io | Untrusted::Missing => SessionLockError::DataDirectory,
        Untrusted::Reparse | Untrusted::Unsafe => SessionLockError::Folder(RefusedFolder {
            path: folder.display().to_string(),
            link: check == Untrusted::Reparse,
        }),
    })
}

/// `refusal` with the folder to name for it, as [`crate::platform::named_refusal`] says.
pub(crate) fn named_refusal(refusal: Refusal) -> (Refusal, Option<RefusedFolder>) {
    if refusal != Refusal::FolderUntrusted {
        return (refusal, None);
    }
    named(data_dir().as_deref())
}

/// The folder `local`'s chain stops at now, logged by its place and the check that refused it
/// and never by its path, which names the person's account.
fn named(local: Option<&Path>) -> (Refusal, Option<RefusedFolder>) {
    use kumochi_storage::Untrusted;

    let refused = local
        .and_then(kumochi_storage::refused_at)
        .filter(|refused| refused.check != Untrusted::Missing);
    let Some(refused) = refused else {
        tracing::warn!("the data folder's chain holds now");
        return (Refusal::Connect, None);
    };
    let check = match refused.check {
        _ if refused.link => "link",
        Untrusted::Reparse => "resolves_elsewhere",
        Untrusted::Unsafe => "unsafe",
        Untrusted::Io | Untrusted::Missing => "unreadable",
    };
    tracing::warn!(
        component = refused.component,
        of = refused.of,
        check,
        "the data folder's chain refuses"
    );
    let folder = RefusedFolder {
        path: refused.folder.display().to_string(),
        link: refused.link,
    };
    (Refusal::FolderUntrusted, Some(folder))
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
    /// A refused data folder is named by the folder its chain stops at, a junction as a link. A
    /// chain that holds on this look, one that is gone, or no data folder at all leaves a plain
    /// connection failure, so the peek never names a folder that passes (OSC-2124). Mutations:
    /// name the data folder itself; keep the refusal when the chain holds; call a junction no link.
    #[test]
    fn a_refused_data_folder_names_where_its_chain_stops() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("after the epoch")
            .as_nanos();
        let root = local_app_data(Today::Environment)
            .expect("local application data")
            .join(format!("named-refusal-{}-{nanos}", std::process::id()));
        let open = root.join("open");
        std::fs::create_dir_all(open.join("below")).expect("a fresh chain");
        kumochi_storage::set_dacl(&open, |user| {
            format!("D:P(A;OICI;FA;;;{user})(A;;0x2;;;WD)")
        });
        let link = root.join("link");
        std::fs::create_dir(&link).expect("the junction's folder");
        kumochi_storage::set_junction(&link, &open).expect("a junction on the chain");
        let answers = [
            named(Some(&open.join("below"))),
            named(Some(&link.join("below"))),
            named(Some(&root)),
            named(Some(&root.join("missing"))),
            named(None),
        ];
        std::fs::remove_dir(&link).expect("remove the junction");
        std::fs::remove_dir_all(&root).expect("remove the fixture root");
        let folder = |path: &Path, link| {
            let path = path.display().to_string();
            (Refusal::FolderUntrusted, Some(RefusedFolder { path, link }))
        };
        let plain = (Refusal::Connect, None);
        assert_eq!(
            answers,
            [
                folder(&open, false),
                folder(&link, true),
                plain.clone(),
                plain.clone(),
                plain
            ]
        );
    }

    /// The shell's own data folder is named when it's a link or when others may change it, and
    /// nothing is made in it; a missing one is made, and a place that can't be reached names
    /// nothing (OSC-2132: the shell ended without a word). Mutations: answer `DataDirectory`
    /// for a refused folder; call the junction no link; name a folder that couldn't be made.
    #[test]
    fn the_shells_own_refused_data_folder_is_named() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("after the epoch")
            .as_nanos();
        let root = local_app_data(Today::Environment)
            .expect("local application data")
            .join(format!("admit-data-dir-{}-{nanos}", std::process::id()));
        let [fresh, shared, link, file] =
            ["fresh", "shared", "link", "file"].map(|name| root.join(name));
        std::fs::create_dir_all(&shared).expect("a folder others may add files to");
        kumochi_storage::set_dacl(&shared, |user| {
            format!("D:P(A;OICI;FA;;;{user})(A;;0x2;;;WD)")
        });
        std::fs::create_dir(&link).expect("the junction's folder");
        kumochi_storage::set_junction(&link, &shared).expect("a junction for a data folder");
        std::fs::write(&file, []).expect("a file where a folder would go");
        let answers =
            [&fresh, &shared, &link, &file.join("below")].map(|folder| admit_data_dir(folder));
        let made = (
            fresh.is_dir(),
            std::fs::read_dir(&shared).expect("listed").count(),
        );
        std::fs::remove_dir(&link).expect("remove the junction");
        std::fs::remove_dir_all(&root).expect("remove the fixture root");
        let named = |answer: &Result<(), SessionLockError>, path: &Path, link| {
            let path = path.display().to_string();
            matches!(answer, Err(SessionLockError::Folder(folder)) if *folder == RefusedFolder { path, link })
        };
        assert!(answers[0].is_ok(), "a missing folder is made");
        assert!(named(&answers[1], &shared, false), "{:?}", answers[1]);
        assert!(named(&answers[2], &link, true), "{:?}", answers[2]);
        assert!(
            matches!(answers[3], Err(SessionLockError::DataDirectory)),
            "{:?}",
            answers[3]
        );
        assert_eq!(made, (true, 0), "only the missing folder is made");
    }
}
