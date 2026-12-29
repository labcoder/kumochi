use std::fs;
use std::io::Read as _;
use std::os::unix::fs::symlink;
use std::thread;

use super::*;

fn intake(path: &Path, during: impl FnOnce() + Send) -> Result<Vec<u8>, SealError> {
    thread::scope(|scope| {
        scope
            .spawn(|| {
                read(path, |mut file, len| {
                    let mut bytes = vec![0; usize::try_from(len).unwrap()];
                    file.read_exact(&mut bytes[..1]).unwrap();
                    during();
                    file.read_exact(&mut bytes[1..]).unwrap();
                    Ok(bytes)
                })
            })
            .join()
            .unwrap()
    })
}

#[test]
fn only_the_reader_thread_turns_downloads_off() {
    fn policy(scope: i32) -> i32 {
        // SAFETY: sys/resource.h accepts integer process (0) and thread (1) scopes for this policy.
        unsafe { getiopolicy_np(MATERIALIZE_DATALESS, scope) }
    }
    let dir = crate::scratch::dir("pick-policy");
    let path = dir.canonicalize().unwrap().join("chosen");
    fs::write(&path, b"here").unwrap();
    let before = (policy(0), policy(THREAD));
    intake(&path, || {
        assert_eq!(policy(THREAD) & 3, 1);
        assert_eq!(policy(0), before.0);
    })
    .unwrap();
    assert_eq!((policy(0), policy(THREAD)), before);
}

#[test]
fn the_open_takes_the_current_file_but_a_same_length_swap_during_the_read_is_refused() {
    let dir = crate::scratch::dir("pick-swap");
    let root = dir.canonicalize().unwrap();
    let path = root.join("chosen");
    let other = root.join("replacement");
    fs::write(&path, b"before").unwrap();
    fs::write(&other, b"chosen").unwrap();
    fs::rename(&other, &path).unwrap();
    assert_eq!(intake(&path, || {}).unwrap(), b"chosen");
    fs::write(&other, b"second").unwrap();
    assert_eq!(
        intake(&path, || fs::rename(other, &path).unwrap()),
        Err(SealError::Unreadable(Unread::Changed))
    );
}

#[test]
fn editing_the_open_file_or_linking_its_parent_invalidates_the_read() {
    let dir = crate::scratch::dir("pick-change");
    let root = dir.canonicalize().unwrap();
    let folder = root.join("folder");
    let moved = root.join("moved");
    fs::create_dir(&folder).unwrap();
    let path = folder.join("chosen");
    fs::write(&path, b"before").unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let changed = Err(SealError::Unreadable(Unread::Changed));
    assert_eq!(
        intake(&path, || {
            fs::write(&path, b"second").unwrap();
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(modified)
                .unwrap();
            assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        }),
        changed
    );
    assert_eq!(
        intake(&path, || {
            fs::rename(&folder, &moved).unwrap();
            symlink(&moved, &folder).unwrap();
        }),
        changed
    );
}

#[test]
fn links_and_non_files_never_reach_the_reader() {
    let dir = crate::scratch::dir("pick-links");
    let root = dir.canonicalize().unwrap();
    let path = root.join("chosen");
    let linked = root.join("linked");
    fs::write(&path, b"file").unwrap();
    symlink(&path, &linked).unwrap();
    symlink(&root, root.join("folder")).unwrap();
    for name in [&linked, &root.join("folder/chosen")] {
        assert_eq!(
            intake(name, || panic!("no read")),
            Err(SealError::Unreadable(Unread::Linked))
        );
    }
    fs::hard_link(&path, root.join("other")).unwrap();
    assert_eq!(
        intake(&path, || panic!("no read")),
        Err(SealError::Unreadable(Unread::Linked))
    );
    assert_eq!(
        intake(&root, || panic!("no read")),
        Err(SealError::Unreadable(Unread::NotAFile))
    );
}

#[test]
fn a_local_folder_does_not_vouch_for_the_volume_of_the_open_image() {
    let dir = crate::scratch::dir("pick-volume");
    let path = dir.canonicalize().unwrap().join("chosen");
    fs::write(&path, b"here").unwrap();
    let inode = fs::metadata(&path).unwrap().st_ino();
    let result = thread::spawn(move || {
        read_with_volume::<()>(
            &path,
            |file| {
                assert_eq!(file.metadata().unwrap().st_ino(), inode);
                Ok(0)
            },
            |_, _| panic!("no read"),
        )
    })
    .join()
    .unwrap();
    assert_eq!(result, Err(SealError::Unreadable(Unread::NotHere)));
}

#[test]
fn an_evicted_file_or_a_remote_volume_is_not_here() {
    assert_eq!(clip::downloaded(0x4000_0000), Err(Unread::NotHere));
    assert_eq!(clip::downloaded(0), Ok(()));
    assert_eq!(clip::local(0), Err(Unread::NotHere));
}
