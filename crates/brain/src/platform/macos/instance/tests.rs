use super::*;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::PathBuf;

use kumochi_protocol::constants::DATA_DIR;

use crate::startup::custody::SessionCustody;
use crate::test_support::Scratch;

#[test]
fn gate_refuses_before_any_folder_lookup_and_dev_and_release_get_to_it() {
    let refused = custody_in(ProductIdentity::GATE, StartMode::Normal, || {
        panic!("no folder lookup")
    });
    assert_eq!(refused.map(drop), Err(CustodyError::NotAdmitted));
    for identity in [ProductIdentity::DEV, ProductIdentity::RELEASE] {
        let mut looked = false;
        let refused = custody_in(identity, StartMode::Normal, || {
            looked = true;
            Err(ApplicationSupportError::Unavailable)
        });
        assert_eq!(
            refused.map(drop),
            Err(CustodyError::Unavailable),
            "{identity:?}"
        );
        assert!(looked, "{identity:?} never asked for the folder");
    }
}

/// Dev and Release hold custody together under one Support folder, each still Busy to a second
/// brain of its own edition, and make nothing in common: not a folder, a lock or `logs`. The
/// store and the settings live in the product folder custody names. Mutation: any of those names
/// comes from the active edition.
#[test]
fn dev_and_release_hold_custody_together_and_share_no_file() {
    let scratch = Scratch::trusted("editions-apart");
    let support = scratch.dir();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(support)
        .expect("a private Support fixture");
    let editions = [ProductIdentity::DEV, ProductIdentity::RELEASE];
    let lock = |identity| lock_in(support, identity, StartMode::Normal);
    let held = editions.map(|identity| lock(identity).expect("each edition's custody"));
    for custody in &held {
        custody.helpers_lock().expect("the helpers lock");
        custody.open_logs().expect("the logs folder");
    }
    for identity in editions {
        assert_eq!(lock(identity).map(drop), Err(CustodyError::Busy));
    }
    assert_eq!(
        entries(support),
        [
            "Kumochi",
            "Kumochi Dev",
            "Kumochi Dev.helpers.lock",
            "Kumochi Dev.instance.lock",
            "Kumochi.helpers.lock",
            "Kumochi.instance.lock",
        ]
    );
    for (custody, name) in held.iter().zip(["Kumochi Dev", "Kumochi"]) {
        assert_eq!(custody.product(), support.join(name));
        assert_eq!(entries(custody.product()), ["logs", SESSION_LOCK]);
    }
}

#[test]
#[ignore = "calls SecTask on this process: run only in the signed, provisioned Dev brain host"]
fn signed_host_admits_the_dev_brain_before_any_item_call() {
    assert!(KeychainItem::admit().is_ok());
}

fn fixture_parent(parent: Option<std::ffi::OsString>) -> Option<PathBuf> {
    parent.map(PathBuf::from).filter(|path| path.is_absolute())
}

#[test]
fn scratch_requires_an_explicit_absolute_parent() {
    for value in [None, Some(""), Some("relative")] {
        assert_eq!(fixture_parent(value.map(Into::into)), None);
    }
    assert_eq!(
        fixture_parent(Some("/scratch".into())),
        Some(PathBuf::from("/scratch"))
    );
}

/// A fresh private Support folder under the commissioned fixture parent.
pub(crate) fn support(label: &str) -> PathBuf {
    let parent = fixture_parent(std::env::var_os("STORAGE_ADMISSION_FIXTURE_PARENT"))
        .expect("an explicitly commissioned absolute fixture parent");
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).expect("fixture name entropy");
    let support = parent.join(format!(
        "custody-{label}-{:032x}",
        u128::from_ne_bytes(random)
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&support)
        .expect("exclusive fixture anchor");
    support
}

/// Removes what a fixture made by exact name, including the two edition locks beside it.
pub(crate) fn clean(support: &Path, names: &[&str]) {
    let product = support.join(DATA_DIR);
    for name in names {
        std::fs::remove_file(product.join(name)).expect("remove a fixture entry");
    }
    if product.exists() {
        std::fs::remove_dir(&product).expect("remove the fixture product folder");
    }
    for suffix in ["helpers", "instance"] {
        match std::fs::remove_file(support.join(format!("{DATA_DIR}.{suffix}.lock"))) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                panic!("remove the edition lock: {error}")
            }
            _ => {}
        }
    }
    std::fs::remove_dir(support).expect("remove the fixture anchor");
}

fn entries(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("list the fixture folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .expect("fixture metadata")
        .permissions()
        .mode()
        & 0o7777
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-brain --lib -- --ignored --test-threads=1 \
            native_custody_makes_only_the_private_product_folder_and_is_busy_until_it_drops"]
fn native_custody_makes_only_the_private_product_folder_and_is_busy_until_it_drops() {
    let support = support("planted-path-sentinel");
    let first = SessionCustody::bootstrap_at(&support);
    let product = support.join(DATA_DIR);
    let made = (mode(&product), entries(&product));
    let second = SessionCustody::bootstrap_at(&support).map(drop);
    let shown = first
        .as_ref()
        .map(|custody| format!("{custody:?}"))
        .map_err(|error| *error);
    drop(first);
    let after = SessionCustody::bootstrap_at(&support).map(drop);
    clean(&support, &[SESSION_LOCK]);
    assert_eq!(
        made,
        (0o700, vec![SESSION_LOCK.to_owned()]),
        "no logs folder"
    );
    assert_eq!(second, Err(CustodyError::Busy));
    assert_eq!(after, Ok(()), "dropping custody releases the lock");
    let shown = shown.expect("custody");
    assert_eq!(shown, "SessionCustody(..)");
    assert!(!shown.contains("sentinel"));
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-brain --lib -- --ignored --test-threads=1 \
            draw_custody_refuses_even_an_empty_root_before_creating_a_lock"]
fn draw_custody_refuses_even_an_empty_root_before_creating_a_lock() {
    let support = support("draw");
    let product = support.join(DATA_DIR);
    drop(
        lock_in(&support, ProductIdentity::ACTIVE, StartMode::Draw)
            .expect("draw creates a new root"),
    );
    std::fs::remove_file(product.join(SESSION_LOCK)).expect("leave the root empty");
    let refused = lock_in(&support, ProductIdentity::ACTIVE, StartMode::Draw).map(drop);
    assert_eq!(entries(&product), Vec::<String>::new());
    clean(&support, &[]);
    assert_eq!(
        refused,
        Err(CustodyError::Open(std::io::ErrorKind::AlreadyExists))
    );
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-brain --lib -- --ignored --test-threads=1 \
            native_custody_refuses_an_unsafe_lock_leaf_or_product_folder_without_repair"]
fn native_custody_refuses_an_unsafe_lock_leaf_or_product_folder_without_repair() {
    let leaf = |label: &str, plant: &dyn Fn(&Path)| {
        let support = support(label);
        let product = support.join(DATA_DIR);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&product)
            .expect("fixture product folder");
        plant(&product.join(SESSION_LOCK));
        let refused = SessionCustody::bootstrap_at(&support).map(drop);
        let kept = std::fs::symlink_metadata(product.join(SESSION_LOCK))
            .expect("the planted leaf")
            .file_type();
        clean(&support, &[SESSION_LOCK]);
        (refused, kept)
    };
    let (refused, kept) = leaf("link", &|path| {
        std::os::unix::fs::symlink("elsewhere", path).expect("fixture link");
    });
    assert_eq!(refused, Err(CustodyError::Untrusted), "a link");
    assert!(kept.is_symlink());
    let (refused, kept) = leaf("fifo", &|path| {
        #[expect(
            clippy::disallowed_methods,
            reason = "a fixture's one child, started before any handle exists to inherit"
        )]
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .args(["-m", "600"])
            .arg(path)
            .status()
            .expect("run mkfifo");
        assert!(made.success(), "fixture FIFO");
    });
    assert_eq!(refused, Err(CustodyError::Untrusted), "a FIFO");
    assert!(!kept.is_file());
    let (refused, _) = leaf("group", &|path| {
        std::fs::write(path, b"").expect("fixture leaf");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))
            .expect("fixture mode");
    });
    assert_eq!(
        refused,
        Err(CustodyError::Untrusted),
        "a group-writable leaf"
    );

    let support = support("open-product");
    let product = support.join(DATA_DIR);
    std::fs::DirBuilder::new()
        .mode(0o755)
        .create(&product)
        .expect("fixture product folder");
    std::fs::set_permissions(&product, std::fs::Permissions::from_mode(0o755))
        .expect("fixture mode");
    let refused = SessionCustody::bootstrap_at(&support).map(drop);
    let (kept, inside) = (mode(&product), entries(&product));
    clean(&support, &[]);
    assert_eq!(refused, Err(CustodyError::Untrusted));
    assert_eq!((kept, inside), (0o755, vec![]), "refused without repair");
}
