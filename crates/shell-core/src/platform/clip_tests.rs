use std::cell::RefCell;
use std::path::PathBuf;

use super::real_folders;
use crate::attach::Unread;
use crate::scratch;

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_thumbnail_must_fit_on_both_axes_before_a_copy_is_allocated() {
    use super::{SIDE, pixels};
    assert_eq!(pixels(SIDE, SIDE).unwrap().len(), 1024 * 1024);
    for (w, h) in [
        (SIDE + 1, 1),
        (1, SIDE + 1),
        (0, 1),
        (1, 0),
        (u32::MAX, u32::MAX),
    ] {
        assert!(pixels(w, h).is_none());
    }
}

#[test]
fn folders_are_checked_from_the_root_down_and_the_file_is_left_alone() {
    let dir = scratch::dir("clip-folders");
    let root = dir.canonicalize().expect("a folder");
    let inner = root.join("inner");
    std::fs::create_dir(&inner).expect("made");
    let seen = RefCell::new(Vec::<PathBuf>::new());
    let also = |folder: &std::path::Path, _: &std::fs::Metadata| {
        seen.borrow_mut().push(folder.to_owned());
        Ok(())
    };
    assert_eq!(real_folders(&inner.join("none.mp4"), also), Ok(()));
    let mut want: Vec<_> = inner.ancestors().map(PathBuf::from).collect();
    want.reverse();
    assert_eq!(*seen.borrow(), want);
}

#[test]
fn a_folder_that_fails_is_not_looked_into() {
    let dir = scratch::dir("clip-stop");
    let root = dir.canonicalize().expect("a folder");
    let file = root.join("none").join("a.mp4");
    let stop = |folder: &std::path::Path, _: &std::fs::Metadata| {
        if folder == root {
            return Err(Unread::NotHere);
        }
        Ok(())
    };
    assert_eq!(real_folders(&file, stop), Err(Unread::NotHere));
    assert_eq!(real_folders(&file, |_, _| Ok(())), Err(Unread::Missing));
    std::fs::write(root.join("none"), b"").expect("a file");
    assert_eq!(real_folders(&file, |_, _| Ok(())), Err(Unread::NotAFile));
}

#[cfg(unix)]
#[test]
fn a_linked_folder_is_refused_wherever_it_is() {
    let dir = scratch::dir("clip-linked");
    let root = dir.canonicalize().expect("a folder");
    let real = root.join("real");
    std::fs::create_dir_all(real.join("inner")).expect("made");
    std::os::unix::fs::symlink(&real, root.join("link")).expect("linked");
    // Neither path has a file, so a check that went through the link would say `Missing`.
    for file in ["link/a.mp4", "link/inner/a.mp4", "link/none/a.mp4"] {
        let refused = real_folders(&root.join(file), |_, _| Ok(()));
        assert_eq!(refused, Err(Unread::NotAFile), "{file}");
    }
}
