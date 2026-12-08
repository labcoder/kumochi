use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::PathBuf;

use super::{
    DELETE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, Kind, READ_CONTROL, Untrusted, granted,
};
use crate::known_folder;
use crate::scratch::Scratch;
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData;

/// What reading an entry's attributes and security needs. Opening by name always adds
/// SYNCHRONIZE and read-attributes.
const LOOK: u32 = READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
/// What listing a folder needs.
const LIST: u32 = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
/// An `AppContainer` capability's SID, as a browser's sandbox has.
const SANDBOX: &str = "S-1-15-3-1024-1-2-3-4-5-6-7-8";

/// An owner-only tree under a trusted root; other accounts may change the temp folder.
fn scratch(name: &str) -> (Scratch, PathBuf) {
    let scratch = Scratch::under(
        &known_folder(FOLDERID_LocalAppData).expect("local app data"),
        name,
    );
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
    assert_eq!(
        super::remove_tree(&link.join("kept.txt")),
        Err(Untrusted::Reparse)
    );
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
