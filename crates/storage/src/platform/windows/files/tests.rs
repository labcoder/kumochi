use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use super::{
    DELETE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, Kind, READ_CONTROL, Untrusted, granted,
};
use crate::scratch::Scratch;
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;

/// What reading an entry's attributes and security needs. Opening by name always adds
/// SYNCHRONIZE and read-attributes.
const LOOK: u32 = READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
/// What listing a folder needs.
const LIST: u32 = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
/// An `AppContainer` capability's SID, as a browser's sandbox has.
const SANDBOX: &str = "S-1-15-3-1024-1-2-3-4-5-6-7-8";

/// An owner-only tree under a trusted root; other accounts may change the temp folder.
fn scratch(name: &str) -> (Scratch, PathBuf) {
    let scratch = super::super::trusted_scratch(name);
    let root = scratch.join("owner-only");
    drop(super::owner_only_dir(&root).expect("an owner-only folder"));
    fs::write(root.join("file"), b"contents").expect("a file");
    fs::create_dir(root.join("folder")).expect("a folder");
    (scratch, root)
}

#[test]
fn the_delete_reads_no_file_data_and_lists_only_a_folder() {
    let (_scratch, root) = scratch("delete");
    super::remove_tree(&root).expect("deleted");
    assert!(!root.exists(), "the tree is gone");
    assert_eq!(granted(&root), [LOOK | DELETE, LIST]);
    assert_eq!(granted(&root.join("file")), [LOOK | DELETE]);
    assert_eq!(granted(&root.join("folder")), [LOOK | DELETE, LIST]);
}

/// A browser's cache file grants its sandbox (an `AppContainer` capability) Modify.
#[test]
fn a_tree_holding_a_file_a_sandbox_may_change_is_deleted() {
    let (_scratch, root) = scratch("delete-sandboxed");
    let cache = root.join("folder").join("cache");
    fs::write(&cache, b"cache").expect("a file");
    crate::set_dacl(&cache, |user| {
        format!("D:P(A;;FA;;;{user})(A;;0x1301bf;;;{SANDBOX})")
    });
    super::remove_tree(&root).expect("deleted");
    assert!(!root.exists(), "the tree is gone");
}

#[test]
fn a_link_in_the_tree_is_deleted_and_its_target_kept() {
    let (scratch, root) = scratch("delete-link");
    let outside = scratch.join("outside");
    fs::create_dir(&outside).expect("outside");
    fs::write(outside.join("kept.txt"), b"kept").expect("a file outside");
    let link = root.join("folder").join("link");
    fs::create_dir(&link).expect("an empty folder");
    crate::set_junction(&link, &outside).expect("a junction");
    super::remove_tree(&root).expect("deleted");
    assert!(!root.exists(), "the tree is gone");
    assert_eq!(
        fs::read(outside.join("kept.txt")).expect("still there"),
        b"kept"
    );
}

/// A folder made a junction between two entries' deletes takes the walk outside the tree; the
/// final-path check refuses what the junction reaches.
#[test]
fn an_entry_reached_through_a_junction_is_refused_and_kept() {
    let (scratch, root) = scratch("delete-through-junction");
    let outside = scratch.join("outside");
    fs::create_dir(&outside).expect("outside");
    fs::write(outside.join("kept.txt"), b"kept").expect("a file outside");
    let link = root.join("link");
    fs::create_dir(&link).expect("an empty folder");
    crate::set_junction(&link, &outside).expect("a junction");
    let through = link.join("kept.txt");
    let mixed = format!("{}/kept.txt", link.display());
    for path in [through.as_path(), Path::new(&mixed)] {
        assert_eq!(super::remove_tree(path), Err(Untrusted::Reparse));
    }
    assert_eq!(
        fs::read(outside.join("kept.txt")).expect("still there"),
        b"kept"
    );
}

/// Outside model storage, a delete stays unfinished while anyone still holds a file.
#[test]
fn a_tree_stays_while_another_handle_reads_a_file() {
    let (_scratch, root) = scratch("delete-held");
    let reader = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(root.join("file"))
        .expect("a reader");
    assert_eq!(super::remove_tree(&root), Err(Untrusted::Io));
    assert!(root.exists(), "the folder stays while the file is held");
    drop(reader);
    super::remove_tree(&root).expect("deleted once the reader closes");
    assert!(!root.exists(), "the tree is gone");
}

#[test]
fn a_folder_swapped_after_its_check_is_never_listed() {
    let (_scratch, root) = scratch("swap");
    let folder = root.join("folder");
    let entry = super::open(&folder, Kind::Folder, 0).expect("the folder opens");
    fs::rename(&folder, root.join("moved")).expect("moved while open for its attributes");
    fs::create_dir(&folder).expect("another folder at its name");
    let listed = |entry| super::listing(entry, &folder, FILE_SHARE_READ).err();
    assert_eq!(listed(&entry), Some(Untrusted::Reparse));
    fs::remove_dir(&folder).expect("that folder removed");
    fs::write(&folder, b"contents").expect("a file at its name");
    assert_eq!(
        listed(&entry),
        Some(Untrusted::Io),
        "a file never opens to be listed"
    );
}

/// A folder that would let everyone append to whatever is made in it, so what's made there is
/// refused.
fn untrusted_heirs(root: &std::path::Path) -> PathBuf {
    let folder = root.join("folder");
    crate::set_dacl(&folder, |user| {
        format!("D:P(A;OICI;FA;;;{user})(A;OICI;0x4;;;WD)")
    });
    folder
}

#[test]
fn a_marker_its_check_refuses_is_removed() {
    let (_scratch, root) = scratch("mark-refused");
    let marker = untrusted_heirs(&root).join("marker");
    assert_eq!(super::mark_len(&marker, 3), Err(Untrusted::Unsafe));
    assert_eq!(
        fs::symlink_metadata(&marker).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
}

#[test]
fn a_plain_file_its_check_refuses_is_removed() {
    let (_scratch, root) = scratch("plain-refused");
    let plain = untrusted_heirs(&root).join("lock");
    assert_eq!(
        super::hold_or_create_plain(&plain).err(),
        Some(Untrusted::Unsafe)
    );
    assert_eq!(
        fs::symlink_metadata(&plain).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
}

#[test]
fn a_made_plain_file_is_held_without_delete_access() {
    let (_scratch, root) = scratch("plain-made");
    let plain = root.join("lock");
    let held = super::hold_or_create_plain(&plain).expect("made and held");
    // A later opener that never shares deleting, as SQLite's, still reaches the file.
    File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&plain)
        .expect("opened beside the hold");
    assert!(fs::remove_file(&plain).is_err(), "the hold denies deleting");
    drop(held);
}
