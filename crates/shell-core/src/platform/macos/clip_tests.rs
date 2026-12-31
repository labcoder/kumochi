use std::io::Read as _;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use super::{on_this_device, open};
use crate::attach::Unread;
use crate::scratch;

#[test]
fn previews_allow_home_folders_that_ask_for_permission_but_not_libraries_or_other_volumes() {
    let home = Path::new("/Users/example");
    for (folder, allowed) in [
        ("Movies", true),
        ("Projects/July/Recordings", true),
        ("Desktop", true),
        ("downloads/projects", true),
        ("DOCUMENTS", true),
        ("Vídeos", true),
        ("Library/CloudStorage", false),
        ("LIbrary", false),
        ("Pictures/Photos Library.photoslibrary/originals", false),
        ("Pictures/Library.photoſlibrary", false),
        (".Trash", false),
        ("", false),
        ("/Users/other/Movies", false),
        ("/Volumes/Media", false),
    ] {
        let path = home.join(folder).join("clip.mp4");
        assert_eq!(super::preview::ordinary(&path, home), allowed, "{folder}");
    }
}

/// `dir` with its links followed: the Mac's own temporary folder is behind one.
fn root(dir: &Path) -> PathBuf {
    dir.canonicalize().expect("a folder")
}

fn refused(path: &Path, why: Unread, what: &str) {
    assert_eq!(open(path).map(drop), Err(why), "{what}");
}

#[test]
fn a_local_file_opens() {
    let dir = scratch::dir("clip-plain");
    let path = root(&dir).join("My clip.mp4");
    std::fs::write(&path, b"abc").expect("written");
    let mut read = Vec::new();
    open(&path)
        .expect("opened")
        .1
        .read_to_end(&mut read)
        .expect("read");
    assert_eq!(read, b"abc");
}

#[test]
fn what_is_no_file_says_why() {
    let dir = scratch::dir("clip-none");
    let root = root(&dir);
    refused(&root.join("none.mp4"), Unread::Missing, "no file");
    refused(&root.join("no/a.mp4"), Unread::Missing, "no folder");
    std::fs::create_dir(root.join("folder.mp4")).expect("made");
    refused(&root.join("folder.mp4"), Unread::NotAFile, "a folder");
}

#[test]
fn a_link_is_refused_at_the_end_and_on_the_way() {
    let dir = scratch::dir("clip-link");
    let root = root(&dir);
    std::fs::create_dir(root.join("real")).expect("made");
    std::fs::write(root.join("real/a.mp4"), b"abc").expect("written");
    symlink(root.join("real"), root.join("folder")).expect("linked");
    symlink(root.join("real/a.mp4"), root.join("file.mp4")).expect("linked");
    refused(&root.join("file.mp4"), Unread::NotAFile, "a linked file");
    for name in ["a.mp4", "none.mp4"] {
        let path = root.join("folder").join(name);
        refused(&path, Unread::NotAFile, "through a linked folder");
    }
}

/// The automounter's folder looks its names up on the network.
#[test]
fn a_folder_that_mounts_from_elsewhere_is_not_local() {
    assert_eq!(on_this_device(Path::new("/")), Ok(()));
    assert_eq!(on_this_device(Path::new("/Users")), Ok(()));
    assert_eq!(
        on_this_device(Path::new("/System/Volumes/Data/home")),
        Err(Unread::NotHere)
    );
}
