use std::fs::File;
use std::io::{ErrorKind, Read as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Component, Path, PathBuf, Prefix};

use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_FLAG_BACKUP_SEMANTICS, SetFileAttributesW,
};
use windows::core::HSTRING;

use super::{check, open, options};
use crate::scratch;

/// `ERROR_SHARING_VIOLATION`.
const SHARED: i32 = 32;
/// `ERROR_PRIVILEGE_NOT_HELD`: making a symbolic link needs admin or Developer Mode.
const NO_LINK_PRIVILEGE: i32 = 1314;

fn refused(result: std::io::Result<impl Sized>, what: &str) {
    let error = result.map(drop).expect_err(what);
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{what}: {error:?}");
}

/// A file holding `abc`, marked offline as a placeholder whose content isn't here would be.
fn offline(dir: &Path) -> PathBuf {
    let path = dir.join("offline.png");
    std::fs::write(&path, b"abc").expect("written");
    // SAFETY: the path is a NUL-terminated wide string that outlives the call.
    unsafe { SetFileAttributesW(&HSTRING::from(path.as_path()), FILE_ATTRIBUTE_OFFLINE) }
        .expect("marked offline");
    path
}

#[test]
fn a_local_regular_file_opens_with_its_length() {
    let dir = scratch::dir("picked-plain");
    let path = dir.join("picture.png");
    std::fs::write(&path, b"abc").expect("written");
    let (mut file, len) = open(&path).expect("opened");
    let mut read = Vec::new();
    file.read_to_end(&mut read).expect("read");
    assert_eq!((len, read.as_slice()), (3, &b"abc"[..]));
}

#[test]
fn a_directory_or_an_offline_file_is_refused() {
    let dir = scratch::dir("picked-refused");
    refused(open(&dir), "a directory");
    refused(open(&offline(&dir)), "an offline file");
}

#[test]
fn a_file_someone_is_writing_is_refused() {
    let dir = scratch::dir("picked-written");
    let path = dir.join("picture.png");
    let writer = File::create(&path).expect("created");
    let refused = open(&path).map(drop).expect_err("refused");
    assert_eq!(refused.raw_os_error(), Some(SHARED));
    drop(writer);
}

#[test]
fn a_handle_on_a_directory_a_device_or_an_offline_file_is_refused() {
    let dir = scratch::dir("picked-handles");
    let directory = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(&dir)
        .expect("the directory opens");
    refused(check(&directory), "a directory");
    let device = options().open(r"\\.\NUL").expect("the device opens");
    refused(check(&device), "a device");
    let offline = options().open(offline(&dir)).expect("the file opens");
    refused(check(&offline), "an offline file");
}

#[test]
fn a_file_reached_through_a_share_is_refused() {
    let dir = scratch::dir("picked-share");
    let path = dir.join("picture.png");
    std::fs::write(&path, b"abc").expect("written");
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        panic!("a local path starts with its drive");
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        panic!("the scratch folder is on a lettered drive");
    };
    let share = format!(r"\\localhost\{}$", char::from(drive));
    let remote: PathBuf = std::iter::once(Path::new(&share))
        .chain(components.map(|part| Path::new(part.as_os_str())))
        .collect();
    let file = options()
        .open(&remote)
        .expect("the drive's administrative share opens it");
    refused(check(&file), "a file on a share");
}

#[test]
fn a_link_is_refused_on_its_path_and_its_handle() {
    let dir = scratch::dir("picked-link");
    let target = dir.join("target.png");
    std::fs::write(&target, b"abc").expect("written");
    let link = dir.join("link.png");
    if let Err(error) = std::os::windows::fs::symlink_file(&target, &link) {
        assert_eq!(error.raw_os_error(), Some(NO_LINK_PRIVILEGE), "{error:?}");
        eprintln!("skipped: making a symbolic link needs admin or Developer Mode");
        return;
    }
    refused(open(&link), "a link's path");
    let handle = options().open(&link).expect("the link itself opens");
    refused(check(&handle), "a link opened as itself");
}
