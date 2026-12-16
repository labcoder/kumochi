use std::cell::{Cell, RefCell};
use std::ffi::CStr;
use std::fs::{self, DirBuilder};
use std::io::Read as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use super::*;

type Hook = Box<dyn FnMut(&CStr)>;

thread_local! {
    static STEP: RefCell<Option<Hook>> = RefCell::new(None);
    static FLUSHES: Cell<usize> = const { Cell::new(0) };
}

/// Counts parent flushes on this test's thread.
pub(super) fn flushed() {
    FLUSHES.with(|count| count.set(count.get() + 1));
}

fn flushes() -> usize {
    FLUSHES.with(Cell::get)
}

/// Lets a test change the namespace after a look and before its open.
pub(super) fn step(name: &CStr) {
    let hook = STEP.with(|slot| slot.borrow_mut().take());
    if let Some(mut hook) = hook {
        hook(name);
        STEP.with(|slot| {
            slot.borrow_mut().get_or_insert(hook);
        });
    }
}

/// Clears the hook when the test ends, so a later test on this thread never runs it.
struct Hooked;

impl Drop for Hooked {
    fn drop(&mut self) {
        STEP.with(|slot| slot.borrow_mut().take());
    }
}

#[must_use]
fn on_step(hook: impl FnMut(&CStr) + 'static) -> Hooked {
    STEP.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    Hooked
}

/// Makes a folder writable again when the test ends, so the scratch folder can be removed.
struct Writable(PathBuf);

impl Drop for Writable {
    fn drop(&mut self) {
        fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700)).expect("writable again");
    }
}

/// A fresh folder under this user's own temporary folder, never `$TMPDIR` or `/tmp`, removed on drop.
pub(in crate::platform::macos) struct Scratch(PathBuf);

impl Scratch {
    pub(in crate::platform::macos) fn new() -> Self {
        let mut buffer = [0_u8; 1024];
        // SAFETY: the buffer is writable for its full length; confstr writes at most that many bytes.
        let len = unsafe {
            libc::confstr(
                libc::_CS_DARWIN_USER_TEMP_DIR,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
            )
        };
        assert!(
            len > 0 && len <= buffer.len(),
            "this user's temporary folder"
        );
        let folder = CStr::from_bytes_until_nul(&buffer).expect("a terminated path");
        let base = fs::canonicalize(folder.to_str().expect("a UTF-8 path")).expect("it exists");
        let mut random = [0_u8; 16];
        // SAFETY: the array is writable for its full length.
        unsafe { libc::arc4random_buf(random.as_mut_ptr().cast(), random.len()) };
        let path = base.join(format!(
            "kumochi-files-{:032x}",
            u128::from_ne_bytes(random)
        ));
        DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .expect("a fresh scratch folder");
        Self(path)
    }

    pub(in crate::platform::macos) fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("the scratch folder is removed");
    }
}

fn file(path: &Path, bytes: &[u8], mode: u32) {
    fs::write(path, bytes).expect("a fixture file");
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("its mode");
}

fn mode_and_len(path: &Path) -> (u32, u64) {
    let found = fs::symlink_metadata(path).expect("the entry");
    (found.mode() & 0o7777, found.len())
}

fn absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

#[test]
fn mark_makes_a_private_marker_and_takes_an_existing_one() {
    let scratch = Scratch::new();
    let path = scratch.join("marker");
    mark(&path).expect("a new marker");
    assert_eq!(mode_and_len(&path), (0o600, 0));
    fs::write(&path, b"kept").expect("content an earlier stop left");
    mark(&path).expect("the existing marker");
    assert_eq!(fs::read(&path).expect("the marker"), b"kept");
    mark_len(&path, 7).expect("a length");
    assert_eq!(mode_and_len(&path), (0o600, 7));
}

#[test]
fn marking_refuses_a_link_a_folder_a_second_name_and_a_shared_file() {
    let scratch = Scratch::new();
    let outside = scratch.join("outside");
    file(&outside, b"target", 0o600);
    symlink(&outside, scratch.join("link")).expect("a link");
    fs::create_dir(scratch.join("folder")).expect("a folder");
    file(&scratch.join("named"), b"", 0o600);
    fs::hard_link(scratch.join("named"), scratch.join("again")).expect("a second name");
    file(&scratch.join("shared"), b"", 0o620);
    for (name, refused) in [
        ("link", Untrusted::Reparse),
        ("folder", Untrusted::Unsafe),
        ("named", Untrusted::Unsafe),
        ("shared", Untrusted::Unsafe),
    ] {
        let path = scratch.join(name);
        assert_eq!(mark(&path), Err(refused), "mark {name}");
        assert_eq!(marker(&path).err(), Some(refused), "marker {name}");
        assert_eq!(hold_plain(&path).err(), Some(refused), "hold {name}");
    }
    assert_eq!(fs::read(&outside).expect("the target"), b"target");
}

#[test]
fn a_link_put_in_after_the_look_is_never_opened() {
    let scratch = Scratch::new();
    let path = scratch.join("marker");
    let outside = scratch.join("outside");
    file(&path, b"", 0o600);
    file(&outside, b"target", 0o600);
    let (swapped, target) = (path.clone(), outside.clone());
    let _hook = on_step(move |_| {
        fs::remove_file(&swapped).expect("the looked-at file");
        symlink(&target, &swapped).expect("a link in its place");
    });
    assert_eq!(mark_len(&path, 3), Err(Untrusted::Reparse));
    assert_eq!(mode_and_len(&outside), (0o600, 6));
}

#[test]
fn a_second_name_made_after_the_look_is_refused() {
    let scratch = Scratch::new();
    let path = scratch.join("plain");
    file(&path, b"text", 0o600);
    let (original, second) = (path.clone(), scratch.join("second"));
    let _hook = on_step(move |_| fs::hard_link(&original, &second).expect("a second name"));
    assert_eq!(hold_plain(&path).err(), Some(Untrusted::Unsafe));
}

#[test]
fn marker_is_none_when_absent_and_unmark_deletes_only_the_checked_marker() {
    let scratch = Scratch::new();
    assert!(matches!(marker(&scratch.join("absent")), Ok(None)));
    assert!(matches!(
        marker(&scratch.join("no-folder/absent")),
        Ok(None)
    ));
    let path = scratch.join("marker");
    mark_len(&path, 3).expect("a marker");
    let held = marker(&path).expect("it checks").expect("it's there");
    assert_eq!(held.len(), Ok(3));
    unmark(held).expect("deleted");
    assert!(absent(&path));

    mark(&path).expect("a marker");
    let held = marker(&path).expect("it checks").expect("it's there");
    fs::remove_file(&path).expect("someone deletes it");
    file(&path, b"other", 0o600);
    assert_eq!(unmark(held), Err(Untrusted::Unsafe));
    assert_eq!(fs::read(&path).expect("the new file survives"), b"other");
}

#[test]
fn hold_plain_reads_a_file_only_this_user_may_change() {
    let scratch = Scratch::new();
    assert!(matches!(hold_plain(&scratch.join("absent")), Ok(None)));
    let path = scratch.join("store");
    file(&path, b"text", 0o644);
    let mut held = hold_plain(&path).expect("it checks").expect("it's there");
    let mut text = String::new();
    held.read_to_string(&mut text).expect("readable");
    assert_eq!(text, "text");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).expect("group write");
    assert_eq!(hold_plain(&path).err(), Some(Untrusted::Unsafe));
}

#[test]
fn hold_or_create_plain_creates_once_and_then_holds() {
    let scratch = Scratch::new();
    let path = scratch.join("lock");
    let made = hold_or_create_plain(&path).expect("made");
    assert_eq!(mode_and_len(&path), (0o600, 0));
    let held = hold_or_create_plain(&path).expect("held");
    assert_eq!(
        held.metadata().expect("held").ino(),
        made.metadata().expect("made").ino()
    );
}

#[test]
fn remove_tree_deletes_everything_and_never_follows_a_link() {
    let scratch = Scratch::new();
    assert_eq!(remove_tree(&scratch.join("absent")), Ok(()));
    assert_eq!(remove_tree(&scratch.join("no-folder/absent")), Ok(()));
    let outside = scratch.join("outside");
    fs::create_dir(&outside).expect("a folder outside");
    file(&outside.join("sentinel"), b"kept", 0o644);
    let tree = scratch.join("tree");
    fs::create_dir_all(tree.join("a/b")).expect("nested folders");
    file(&tree.join("a/b/deep"), b"", 0o400);
    file(&tree.join("top"), b"", 0o666);
    symlink(&outside, tree.join("a/link")).expect("a link out");
    assert_eq!(remove_tree(&tree), Ok(()));
    assert!(absent(&tree));
    assert_eq!(
        fs::read(outside.join("sentinel")).expect("untouched"),
        b"kept"
    );
}

#[test]
fn remove_tree_stops_at_a_folder_swapped_after_its_look() {
    let scratch = Scratch::new();
    let tree = scratch.join("tree");
    fs::create_dir_all(tree.join("sub")).expect("a folder");
    let sub = tree.join("sub");
    let moved = scratch.join("moved");
    let _hook = on_step(move |name| {
        if name == c"sub" {
            fs::rename(&sub, &moved).expect("moved away");
            fs::create_dir(&sub).expect("another folder");
            file(&sub.join("sentinel"), b"kept", 0o600);
        }
    });
    assert_eq!(remove_tree(&tree), Err(Untrusted::Reparse));
    assert_eq!(
        fs::read(tree.join("sub/sentinel")).expect("untouched"),
        b"kept"
    );
}

#[test]
fn remove_tree_refuses_past_its_depth() {
    let scratch = Scratch::new();
    let nested = |root: &Path, levels: usize| {
        let mut path = root.to_path_buf();
        for level in 0..levels {
            path.push(format!("{level}"));
        }
        fs::create_dir_all(&path).expect("nested folders");
    };
    let deep = scratch.join("deep");
    nested(&deep, LIMITS.depth);
    assert_eq!(remove_tree(&deep), Err(Untrusted::Unsafe));
    assert!(!absent(&deep), "nothing is deleted before the refusal");
    let shallow = scratch.join("shallow");
    nested(&shallow, LIMITS.depth - 1);
    assert_eq!(remove_tree(&shallow), Ok(()));
    assert!(absent(&shallow));
}

#[test]
fn remove_tree_stops_at_a_folder_it_cannot_empty() {
    let scratch = Scratch::new();
    let tree = scratch.join("tree");
    let locked = tree.join("locked");
    fs::create_dir_all(&locked).expect("a folder");
    file(&locked.join("inside"), b"", 0o600);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).expect("read-only");
    let writable = Writable(locked);
    assert_eq!(remove_tree(&tree), Err(Untrusted::Io));
    drop(writable);
    assert_eq!(remove_tree(&tree), Ok(()));
}

#[test]
fn removing_a_tree_already_gone_still_flushes_its_folder() {
    let scratch = Scratch::new();
    let tree = scratch.join("tree");
    fs::create_dir(&tree).expect("a folder");
    fs::remove_dir(&tree).expect("deleted by an earlier call whose flush failed");
    let before = flushes();
    assert_eq!(remove_tree(&tree), Ok(()));
    assert_eq!(flushes(), before + 1);
}

#[test]
fn an_absent_marker_flushes_its_folder() {
    let scratch = Scratch::new();
    let path = scratch.join("marker");
    mark(&path).expect("a marker");
    fs::remove_file(&path).expect("deleted by an unmark whose flush failed");
    let before = flushes();
    assert!(matches!(marker(&path), Ok(None)));
    assert_eq!(flushes(), before + 1);
}

#[test]
fn a_held_absent_marker_flushes_its_folder() {
    let scratch = Scratch::new();
    let (folder, name, user) = held_parent(&scratch.join("marker")).expect("the held folder");
    let before = flushes();
    assert_eq!(held_marker_len(&folder, &name, user), Ok(None));
    assert_eq!(flushes(), before + 1);
}

#[test]
fn a_held_marker_gone_after_its_look_is_an_error_not_absent() {
    let scratch = Scratch::new();
    let path = scratch.join("marker");
    mark_len(&path, 3).expect("a marker");
    let (folder, name, user) = held_parent(&path).expect("the held folder");
    let gone = path.clone();
    let _hook = on_step(move |_| fs::remove_file(&gone).expect("deleted after the look"));
    let before = flushes();
    assert_eq!(held_marker_len(&folder, &name, user), Err(Untrusted::Io));
    assert_eq!(flushes(), before, "an error flushes nothing");
}
