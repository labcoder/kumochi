//! The shell's per-user lock, opened through admitted Application Support storage.

use std::fs::TryLockError;
use std::path::{Path, PathBuf};

use kumochi_protocol::constants::{self, ProductIdentity};
use kumochi_storage::{AdmittedLock, ProductFolder, ShellStorage};

use crate::instance::{FirstTouchError, SessionLockError};
use crate::platform::ProfileFolder;

/// The profile's folder in Application Support, as [`profile_folder_in`] admits it.
pub fn profile_folder() -> Option<ProfileFolder> {
    profile_folder_in(&kumochi_storage::application_support_dir().ok()?)
}

/// This product's folder in `support` when it's there and admitted: held through plain names
/// from the root, the user's own, no link out of the profile. Creates nothing.
fn profile_folder_in(support: &Path) -> Option<ProfileFolder> {
    let anchor = kumochi_storage::admit_support(support).ok()?;
    match anchor.product_folder(constants::DATA_DIR).ok()? {
        ProductFolder::Held(held) => {
            Some(ProfileFolder::new(support.join(constants::DATA_DIR), held))
        }
        ProductFolder::Missing(_) => None,
    }
}

/// Takes `<SHELL_LOCK>.lock` in the product folder without waiting, or returns `None` when
/// another shell of this user and identity holds it. The storage stays with the lock.
pub(crate) fn try_acquire_instance_lock()
-> Result<Option<(AdmittedLock, ShellStorage)>, SessionLockError> {
    try_acquire_under(kumochi_storage::application_support_dir().ok())
}

/// Takes `<SHELL_LOCK>.lock` in the existing product folder under `support` without waiting,
/// then makes `logs`; never creates the product folder. The storage stays with the lock, and the
/// lock stays held with none when `logs` fails.
pub(crate) fn try_acquire_existing_lock(
    support: &Path,
) -> Result<(AdmittedLock, Option<ShellStorage>), FirstTouchError> {
    existing_lock_in(support, ProductIdentity::ACTIVE)
}

fn existing_lock_in(
    support: &Path,
    identity: ProductIdentity,
) -> Result<(AdmittedLock, Option<ShellStorage>), FirstTouchError> {
    let anchor = kumochi_storage::admit_support(support).map_err(|_| FirstTouchError::Refused)?;
    match anchor
        .product_folder(identity.data_dir)
        .map_err(|_| FirstTouchError::Refused)?
    {
        ProductFolder::Missing(_) => Err(FirstTouchError::Missing),
        ProductFolder::Held(product) => product
            .try_lock_storage(&format!("{}.lock", identity.shell_lock))
            .map_err(|_| FirstTouchError::Refused)?
            .ok_or(FirstTouchError::Busy),
    }
}

fn try_acquire_under(
    support: Option<PathBuf>,
) -> Result<Option<(AdmittedLock, ShellStorage)>, SessionLockError> {
    let support = support.ok_or(SessionLockError::DataDirectory)?;
    let storage = kumochi_storage::open_shell_storage(&support, constants::DATA_DIR)
        .map_err(SessionLockError::Admission)?;
    let lock = storage
        .open_instance_lock(&format!("{}.lock", constants::SHELL_LOCK))
        .map_err(SessionLockError::Admission)?;
    match lock.try_lock() {
        Ok(()) => Ok(Some((lock, storage))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(SessionLockError::Lock(error)),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::DirBuilderExt as _;
    use std::time::{SystemTime, UNIX_EPOCH};

    use kumochi_storage::{AcquisitionError, Untrusted};

    use super::*;

    /// A fresh private Support folder under the commissioned fixture parent.
    fn support(label: &str) -> PathBuf {
        let parent = std::env::var_os("STORAGE_ADMISSION_FIXTURE_PARENT")
            .expect("an explicitly commissioned fixture parent");
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("after the epoch")
            .as_nanos();
        let support = Path::new(&parent).join(format!(
            "first-touch-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&support)
            .expect("exclusive fixture anchor");
        support
    }

    #[test]
    #[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
                STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
                -p kumochi-shell-core --lib -- --ignored --test-threads=1 \
                native_first_touch_creates_no_product_folder"]
    fn native_first_touch_creates_no_product_folder() {
        let support = support("missing");
        let touched = try_acquire_existing_lock(&support).map(drop);
        let made = std::fs::read_dir(&support)
            .expect("list the anchor")
            .count();
        std::fs::remove_dir(&support).expect("remove the fixture anchor");
        assert_eq!(touched, Err(FirstTouchError::Missing));
        assert_eq!(made, 0, "nothing was created");
    }

    #[test]
    #[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
                STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
                -p kumochi-shell-core --lib -- --ignored --test-threads=1 \
                native_first_touch_is_busy_while_another_shell_holds_the_lock"]
    fn native_first_touch_is_busy_while_another_shell_holds_the_lock() {
        let support = support("busy");
        let product = support.join(constants::DATA_DIR);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&product)
            .expect("the brain's product folder");
        let held = try_acquire_existing_lock(&support).expect("the first shell holds the lock");
        let second = try_acquire_existing_lock(&support).map(drop);
        drop(held);
        let after = try_acquire_existing_lock(&support).map(drop);
        std::fs::remove_dir(product.join("logs")).expect("remove the fixture logs folder");
        std::fs::remove_file(product.join(format!("{}.lock", constants::SHELL_LOCK)))
            .expect("remove the fixture lock");
        std::fs::remove_dir(&product).expect("remove the fixture product folder");
        std::fs::remove_dir(&support).expect("remove the fixture anchor");
        assert_eq!(second, Err(FirstTouchError::Busy));
        assert_eq!(after, Ok(()), "dropping the lock releases it");
    }

    #[test]
    #[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
                STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
                -p kumochi-shell-core --lib -- --ignored --test-threads=1 \
                native_a_logs_leaf_that_isnt_a_folder_leaves_the_lock_held"]
    fn native_a_logs_leaf_that_isnt_a_folder_leaves_the_lock_held() {
        let support = support("logs-leaf");
        let product = support.join(constants::DATA_DIR);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&product)
            .expect("the brain's product folder");
        let leaf = product.join("logs");
        std::fs::write(&leaf, b"").expect("a logs leaf that isn't a folder");
        let held = try_acquire_existing_lock(&support);
        let storage = held
            .as_ref()
            .map(|(_, storage)| storage.is_some())
            .map_err(|error| *error);
        let contender = try_acquire_existing_lock(&support).map(drop);
        drop(held);
        let after = try_acquire_existing_lock(&support).map(drop);
        std::fs::remove_file(&leaf).expect("remove the fixture leaf");
        std::fs::remove_file(product.join(format!("{}.lock", constants::SHELL_LOCK)))
            .expect("remove the fixture lock");
        std::fs::remove_dir(&product).expect("remove the fixture product folder");
        std::fs::remove_dir(&support).expect("remove the fixture anchor");
        assert_eq!(storage, Ok(false), "the lock is held without its storage");
        assert_eq!(
            contender,
            Err(FirstTouchError::Busy),
            "the lock stays held while its owner settles"
        );
        assert_eq!(after, Ok(()), "dropping it releases the lock");
    }

    /// A later READY's check refuses a root that moved after first touch, and passes it back in
    /// place. Mutation: the check answers Ok without inspecting.
    #[test]
    #[ignore = "needs STORAGE_ADMISSION_FIXTURE_PARENT set to a private native folder; run: cargo test -p kumochi-shell-core --lib -- --ignored --exact platform::macos::instance::tests::native_a_held_lock_refuses_its_root_once_moved"]
    fn native_a_held_lock_refuses_its_root_once_moved() {
        let support = support("moved");
        let product = support.join(constants::DATA_DIR);
        let aside = support.join("aside");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&product)
            .expect("the brain's product folder");
        let held = crate::instance::InstanceLock::try_acquire_existing(&support)
            .expect("first touch takes the lock");
        let before = held.check();
        std::fs::rename(&product, &aside).expect("move the product folder aside");
        let moved = held.check();
        std::fs::rename(&aside, &product).expect("put the product folder back");
        let back = held.check();
        drop(held);
        std::fs::remove_dir(product.join("logs")).expect("remove the fixture logs folder");
        std::fs::remove_file(product.join(format!("{}.lock", constants::SHELL_LOCK)))
            .expect("remove the fixture lock");
        std::fs::remove_dir(&product).expect("remove the fixture product folder");
        std::fs::remove_dir(&support).expect("remove the fixture anchor");
        assert_eq!(before, Ok(()));
        assert_eq!(moved, Err(FirstTouchError::Refused));
        assert_eq!(
            back,
            Ok(()),
            "the same folder, named where it was, passes again"
        );
    }

    /// Dev's and Release's shells hold their locks together under one Support folder, each still
    /// Busy to a second shell of its own edition, with the lock and `logs` in its own product
    /// folder. Mutation: the folder comes from the active edition.
    #[test]
    fn dev_and_release_shells_hold_their_locks_together() {
        let scratch = crate::scratch::dir("editions-apart");
        let support = scratch
            .canonicalize()
            .expect("a resolved root")
            .join("support");
        let private = |path: &Path| {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(path)
                .expect("a private fixture folder");
        };
        private(&support);
        let editions = [
            (
                ProductIdentity::DEV,
                "Kumochi Dev",
                "kumochi-dev-shell.lock",
            ),
            (ProductIdentity::RELEASE, "Kumochi", "kumochi-shell.lock"),
        ];
        let held = editions.map(|(identity, folder, _)| {
            private(&support.join(folder));
            existing_lock_in(&support, identity).expect("each edition's lock")
        });
        for (identity, folder, lock) in editions {
            assert_eq!(
                existing_lock_in(&support, identity).map(drop),
                Err(FirstTouchError::Busy)
            );
            let mut made: Vec<_> = std::fs::read_dir(support.join(folder))
                .expect("list the product folder")
                .map(|entry| entry.expect("entry").file_name())
                .collect();
            made.sort();
            assert_eq!(made, [lock, constants::LOGS_DIR]);
        }
        drop(held);
    }

    #[test]
    fn a_missing_support_folder_is_refused_before_any_file() {
        assert!(matches!(
            try_acquire_under(None),
            Err(SessionLockError::DataDirectory)
        ));
    }

    #[test]
    fn a_relative_support_candidate_is_refused_before_any_file() {
        assert!(matches!(
            try_acquire_under(Some(PathBuf::from("Library/Application Support"))),
            Err(SessionLockError::Admission(AcquisitionError::Admission(
                Untrusted::Unsafe
            )))
        ));
    }
}

#[cfg(test)]
mod profile_tests {
    use std::os::unix::fs::DirBuilderExt as _;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn the_shell_claims_a_private_panic_once_in_the_admitted_profile() {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let support = crate::scratch::Scratch::under(&parent, "panic-claim");
        let check = || crate::logging::claim_panics(profile_folder_in(&support));
        assert!(!check());
        let storage = kumochi_storage::open_shell_storage(&support, constants::DATA_DIR).unwrap();
        let log = storage.append_log("shell.2000-01-01.log").unwrap();
        let record = format!(
            "panic-v1 shell unix-ms=1\nbuild=0.1.0+123456789abc macos unknown {}\nstack\n",
            std::env::consts::ARCH
        );
        log.save_panic(kumochi_storage::PanicFile::Shell, record.as_bytes())
            .unwrap();
        assert!(check());
        assert!(!check());
    }

    /// Only an existing, admitted product folder is the profile's: a missing one isn't made, and a
    /// file or a link in its place opens nothing. Mutations: open a missing folder's path; follow
    /// the link out.
    #[test]
    fn only_an_admitted_product_folder_is_the_profile_folder() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("after the epoch")
            .as_nanos();
        let temp = std::env::temp_dir()
            .canonicalize()
            .expect("the temp folder");
        let support = temp.join(format!("profile-{}-{nanos}", std::process::id()));
        let elsewhere = support.join("elsewhere");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&elsewhere)
            .expect("a fresh private anchor");
        let folder = support.join(constants::DATA_DIR);
        let missing = profile_folder_in(&support);
        let made = folder.exists();
        std::fs::write(&folder, b"").expect("a file in the folder's place");
        let file = profile_folder_in(&support);
        std::fs::remove_file(&folder).expect("remove the file");
        std::os::unix::fs::symlink(&elsewhere, &folder).expect("a link out of the profile");
        let link = profile_folder_in(&support);
        std::fs::remove_file(&folder).expect("remove the link");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&folder)
            .expect("the brain's product folder");
        let admitted = profile_folder_in(&support);
        let admitted = admitted.as_ref().map(ProfileFolder::path);
        assert_eq!(admitted, Some(folder.as_path()));
        std::fs::remove_dir_all(&support).expect("remove the fixture anchor");
        assert_eq!((missing.is_none(), made), (true, false), "nothing made");
        assert!(file.is_none());
        assert!(link.is_none());
    }
}
