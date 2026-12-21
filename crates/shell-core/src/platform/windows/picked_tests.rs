use std::io::{ErrorKind, Read as _};

use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, SetFileAttributesW};
use windows::core::HSTRING;

use super::open;
use crate::scratch;

/// `ERROR_SHARING_VIOLATION`.
const SHARED: i32 = 32;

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
fn a_directory_a_link_or_an_offline_file_is_refused() {
    let dir = scratch::dir("picked-refused");
    let target = dir.join("target.png");
    std::fs::write(&target, b"abc").expect("written");
    let link = dir.join("link.png");
    std::os::windows::fs::symlink_file(&target, &link)
        .expect("the link is made, which needs the symbolic-link privilege");
    let offline = dir.join("offline.png");
    std::fs::write(&offline, b"abc").expect("written");
    // SAFETY: the path is a NUL-terminated wide string that outlives the call.
    unsafe { SetFileAttributesW(&HSTRING::from(offline.as_path()), FILE_ATTRIBUTE_OFFLINE) }
        .expect("marked offline");
    for path in [dir.to_path_buf(), link, offline] {
        let refused = open(&path).map(drop).expect_err("refused");
        assert_eq!(
            refused.kind(),
            ErrorKind::InvalidInput,
            "{}",
            path.display()
        );
    }
}

#[test]
fn a_file_someone_is_writing_is_refused() {
    let dir = scratch::dir("picked-written");
    let path = dir.join("picture.png");
    let writer = std::fs::File::create(&path).expect("created");
    let refused = open(&path).map(drop).expect_err("refused");
    assert_eq!(refused.raw_os_error(), Some(SHARED));
    drop(writer);
}
