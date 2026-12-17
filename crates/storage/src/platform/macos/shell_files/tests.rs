use super::*;
use std::os::fd::FromRawFd as _;

#[test]
fn names_and_prefixes_cannot_escape_or_prune_another_namespace() {
    for name in ["", ".", "..", "a/b", "a\\b", "a\0b"] {
        assert_eq!(basename(name), Err(Untrusted::Unsafe), "{name:?}");
    }
    assert_eq!(basename("Kumochi Dev"), Ok(c"Kumochi Dev".to_owned()));
    for name in [
        b"kumochi-brain.1970-01-01.log".as_slice(),
        b"kumochi-shell-other.1970-01-01.log",
        b"kumochi-shell.1970-01-01.log.old",
        b"kumochi-shell.1970-01-01.log/child",
        b"kumochi-shell.1970-01-01.lock",
        b"kumochi-shell.1970-1-01.log",
        b"kumochi-shell.1970-01-01\0.log",
    ] {
        assert_eq!(log_date("kumochi-shell", name), None, "{name:?}");
    }
    assert_eq!(log_date("../shell", b"../shell.1970-01-01.log"), None);
}

#[test]
fn date_fallback_uses_literal_utc_boundaries() {
    assert_eq!(log_date("shell", b"shell.1970-01-01.log"), Some(UNIX_EPOCH));
    assert_eq!(
        log_date("shell", b"shell.1969-12-31.log"),
        UNIX_EPOCH.checked_sub(Duration::from_hours(24))
    );
    assert_eq!(
        log_date("shell", b"shell.2000-02-29.log"),
        UNIX_EPOCH.checked_add(Duration::from_hours(264_384))
    );
    assert_eq!(
        log_date("shell", b"shell.2024-02-29.log"),
        UNIX_EPOCH.checked_add(Duration::from_hours(474_768))
    );
    for date in [
        "0000-01-01",
        "1900-02-29",
        "2100-02-29",
        "2026-00-01",
        "2026-13-01",
        "2026-04-31",
        "2026-01-00",
    ] {
        assert_eq!(
            log_date("shell", format!("shell.{date}.log").as_bytes()),
            None,
            "{date}"
        );
    }
}

#[test]
fn dirent_names_use_only_the_name_and_terminator_inside_the_record() {
    let header = u16::try_from(DIRENT_NAME_OFFSET).unwrap();
    let bytes = b"ab\0padding";
    assert_eq!(
        bounded_dirent_name(header + 3, 2, |len| &bytes[..len]),
        Some(c"ab")
    );
    for bytes in [b"abc", b"a\0\0"] {
        assert_eq!(
            bounded_dirent_name(header + 3, 2, |len| &bytes[..len]),
            None
        );
    }
    let mut longest = [b'a'; 1024];
    longest[1023] = 0;
    assert_eq!(
        bounded_dirent_name(header + 1024, 1023, |len| &longest[..len])
            .map(|name| name.to_bytes().len()),
        Some(1023)
    );
}

#[test]
fn dirent_name_bounds_refuse_without_reading_the_name() {
    let header = u16::try_from(DIRENT_NAME_OFFSET).unwrap();
    for (reclen, namlen) in [
        (header - 1, 0),
        (header, 0),
        (header + 2, 2),
        (header + 1025, 1024),
    ] {
        assert_eq!(
            bounded_dirent_name(reclen, namlen, |_| panic!("invalid name extent")),
            None,
            "{reclen}/{namlen}"
        );
    }
}

#[test]
fn every_consumed_entry_spends_the_finite_budget() {
    let mut result = Retention::default();
    let mut consumed = 0;
    while result.can_read() {
        consumed += 1;
        result.scanned += 1;
        result.skipped += 1;
    }
    assert_eq!(consumed, 256);
    assert_eq!(
        result,
        Retention {
            scanned: 256,
            skipped: 256,
            removed: 0,
            incomplete: true
        }
    );
    assert!(!result.can_read());
    let mut just_below = Retention {
        scanned: 255,
        ..Retention::default()
    };
    assert!(just_below.can_read());
    assert!(!just_below.incomplete);
}

#[test]
fn creation_errors_are_not_security_inspection_failures() {
    let ordinary = AcquisitionError::Open(io::ErrorKind::StorageFull);
    let inspection = AcquisitionError::Admission(Untrusted::Io);
    assert_ne!(ordinary, inspection);
    assert_eq!(
        ordinary.to_string(),
        "private object creation or open failed"
    );
    assert_eq!(
        inspection.to_string(),
        "private object admission failed: a path component can't be opened or read"
    );
}

#[test]
fn log_writes_borrow_the_opaque_owner_through_arc() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<AdmittedLog>();
    send_sync::<AdmittedLock>();
    let _: fn(Arc<AdmittedLog>) -> io::Result<()> = |log| {
        let mut borrowed = log.as_ref();
        borrowed.write_all(b"content-free\n")?;
        borrowed.flush()
    };
    let _: fn(&ShellStorage, &str) -> Result<AdmittedLock, AcquisitionError> =
        ShellStorage::open_instance_lock;
    let _: fn(&ShellStorage, &str, usize, &AdmittedLog) -> Result<Retention, AcquisitionError> =
        ShellStorage::retain_logs;
}

#[test]
fn volume_policy_requires_local_apfs_with_ownership_and_writable_descendants() {
    // SAFETY: zero initializes all integer fields/arrays in this fixture statfs.
    let mut metadata: libc::statfs = unsafe { std::mem::zeroed() };
    metadata.f_fstypename[..5].copy_from_slice(&[97, 112, 102, 115, 0]);
    metadata.f_flags = 0x1000;
    assert_eq!(filesystem_policy(&metadata, true), Ok(()));
    metadata.f_flags = 0x1001;
    assert_eq!(filesystem_policy(&metadata, false), Ok(()));
    assert_eq!(filesystem_policy(&metadata, true), Err(Untrusted::Unsafe));
    metadata.f_flags = 0;
    assert_eq!(filesystem_policy(&metadata, false), Err(Untrusted::Unsafe));
    metadata.f_flags = 0x20_1000;
    assert_eq!(filesystem_policy(&metadata, true), Err(Untrusted::Unsafe));
    metadata.f_flags = 0x1000;
    metadata.f_fstypename[0] = 104;
    assert_eq!(filesystem_policy(&metadata, false), Err(Untrusted::Unsafe));
}

#[test]
fn private_directory_requires_the_current_owner_and_exact_mode() {
    // SAFETY: all-zero integer stat storage is a fixture, not an inspection result.
    let mut metadata: libc::stat = unsafe { std::mem::zeroed() };
    metadata.st_mode = libc::S_IFDIR | 0o700;
    metadata.st_uid = 501;
    assert_eq!(private_directory(&metadata, 501), Ok(()));
    assert_eq!(private_directory(&metadata, 502), Err(Untrusted::Unsafe));
    for mode in [0o750, 0o770, 0o707, 0o1700, 0o4700] {
        metadata.st_mode = libc::S_IFDIR | mode;
        assert_eq!(private_directory(&metadata, 501), Err(Untrusted::Unsafe));
    }
}

#[test]
fn retention_routing_never_downgrades_observed_parent_refusal() {
    use std::cell::Cell;

    // SAFETY: zeroed integer stat storage is a fixture, not an acquired object.
    let mut parent: libc::stat = unsafe { std::mem::zeroed() };
    parent.st_mode = libc::S_IFDIR | 0o700;
    parent.st_uid = 501;
    let mut candidate = parent;
    candidate.st_mode = libc::S_IFREG | 0o644;
    candidate.st_nlink = 1;
    let parent = Cell::new(parent);
    let opened = Cell::new(false);
    let check_parent = || private_directory(&parent.get(), 501).map_err(AcquisitionError::from);
    let mut unsafe_parent = parent.get();
    unsafe_parent.st_mode = libc::S_IFDIR | 0o750;
    parent.set(unsafe_parent);
    let refused = checked_candidate(check_parent, || {
        opened.set(true);
        unix::safe_regular(&candidate, 501).map_err(AcquisitionError::from)
    });
    assert_eq!(refused, Err(AcquisitionError::Admission(Untrusted::Unsafe)));
    assert!(!opened.get());
    let mut restored_parent = parent.get();
    restored_parent.st_mode = libc::S_IFDIR | 0o700;
    parent.set(restored_parent);
    assert_eq!(check_parent(), Ok(()));
    assert_eq!(refused, Err(AcquisitionError::Admission(Untrusted::Unsafe)));
    assert_eq!(
        checked_candidate(check_parent, || unix::safe_regular(&candidate, 501)
            .map_err(AcquisitionError::from)),
        Ok(None)
    );
    for candidate_succeeds in [false, true] {
        parent.set(restored_parent);
        let refused_after_open = checked_candidate(check_parent, || {
            parent.set(unsafe_parent);
            if candidate_succeeds {
                Ok(())
            } else {
                unix::safe_regular(&candidate, 501).map_err(AcquisitionError::from)
            }
        });
        assert_eq!(
            refused_after_open,
            Err(AcquisitionError::Admission(Untrusted::Unsafe))
        );
        parent.set(restored_parent);
        assert_eq!(check_parent(), Ok(()));
        assert_eq!(
            refused_after_open,
            Err(AcquisitionError::Admission(Untrusted::Unsafe))
        );
    }
}

#[test]
#[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
fn native_a_folder_keeps_its_name_while_its_link_count_changes() {
    use crate::platform::macos::protected::tests::Scratch;

    let mut scratch = Scratch::new();
    let root = scratch.root.try_clone().expect("retain scratch root");
    let busy = scratch.directory(c"busy");
    let before = unix::stat(busy.as_raw_fd()).expect("folder identity");
    // SAFETY: busy is a held fixture folder and the name is fixed; creation is exclusive.
    let made = unsafe { libc::mkdirat(busy.as_raw_fd(), c"child".as_ptr(), 0o700) };
    assert_eq!(made, 0, "a sibling makes a subfolder");
    scratch.record(&busy, c"child").expect("record subfolder");
    let after = unix::stat(busy.as_raw_fd()).expect("folder identity");
    assert_ne!(
        before.st_nlink, after.st_nlink,
        "the fixture moved the link count"
    );
    let folder = named(&root, c"busy", &before);

    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: root is the held scratch folder and the name is fixed; creation is exclusive.
    let fd = unsafe { libc::openat(root.as_raw_fd(), c"file".as_ptr(), flags, 0o600) };
    assert!(fd >= 0, "exclusive fixture file");
    // SAFETY: the successful open transferred a fresh, uniquely owned descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    scratch.record(&root, c"file").expect("record file");
    let single = unix::stat(file.as_raw_fd()).expect("file identity");
    // SAFETY: root is the held scratch folder; both names are fixed fixture components.
    let linked = unsafe {
        libc::linkat(
            root.as_raw_fd(),
            c"file".as_ptr(),
            root.as_raw_fd(),
            c"second".as_ptr(),
            0,
        )
    };
    assert_eq!(linked, 0, "fixture hard link");
    scratch.record(&root, c"second").expect("record hard link");
    let gained = named(&root, c"file", &single);

    drop((busy, file));
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
    assert_eq!(folder, Ok(()), "a folder whose link count moved");
    assert_eq!(gained, Err(Untrusted::Unsafe), "a file that gained a name");
}

#[test]
#[ignore = "requires a fixture parent: STORAGE_ADMISSION_FIXTURE_PARENT=<dir> cargo test -p kumochi-storage --lib dropping_the_lock_owner_releases_it_while_a_copy_of_the_descriptor_lives -- --ignored"]
fn dropping_the_lock_owner_releases_it_while_a_copy_of_the_descriptor_lives() {
    use crate::platform::macos::protected::tests::Scratch;
    use crate::{ProductFolder, admit_support};
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let mut scratch = Scratch::new();
    let parent = std::env::var_os("STORAGE_ADMISSION_FIXTURE_PARENT")
        .expect("an explicitly commissioned fixture parent");
    let support =
        std::path::PathBuf::from(parent).join(OsStr::from_bytes(scratch.residual.to_bytes()));
    let product = scratch.directory(c"product");
    let held = || match admit_support(&support)
        .expect("admit the fixture anchor")
        .product_folder("product")
    {
        Ok(ProductFolder::Held(product)) => product,
        other => panic!("expected the product folder held, not {other:?}"),
    };
    let owner = held()
        .into_lock("shell.lock")
        .expect("open the fixture lock");
    scratch
        .record(&product, c"shell.lock")
        .expect("record the lock");
    owner.try_lock().expect("the owner holds it");
    let child_copy = owner
        .file
        .file()
        .try_clone()
        .expect("a descriptor a child would inherit");

    let contender = held().into_lock("shell.lock").expect("second handle");
    assert!(
        matches!(contender.try_lock(), Err(TryLockError::WouldBlock)),
        "the owner holds it"
    );
    drop(owner);
    contender
        .try_lock()
        .expect("released although a copy of the descriptor is still open");

    drop((contender, child_copy, product));
    scratch.cleanup().expect("remove recorded fixture objects");
}

/// A fixture anchor in the commissioned parent with one product folder, and that folder held as
/// custody holds it: locked, its chain ending at the product.
fn held_product(
    scratch: &mut crate::platform::macos::protected::tests::Scratch,
    product: &CStr,
) -> (std::path::PathBuf, File, AdmittedLock) {
    use crate::{ProductFolder, admit_support};
    use std::os::unix::ffi::OsStrExt as _;

    let parent = std::env::var_os("STORAGE_ADMISSION_FIXTURE_PARENT")
        .expect("an explicitly commissioned fixture parent");
    let support =
        std::path::PathBuf::from(parent).join(OsStr::from_bytes(scratch.residual.to_bytes()));
    let folder = scratch.directory(product);
    let Ok(ProductFolder::Held(held)) = admit_support(&support)
        .expect("admit the fixture anchor")
        .product_folder(product.to_str().expect("a fixture name"))
    else {
        panic!("expected the product folder held");
    };
    let lock = held.into_lock("shell.lock").expect("open the fixture lock");
    scratch
        .record(&folder, c"shell.lock")
        .expect("record the lock");
    lock.try_lock().expect("the fixture holds its lock");
    (support, folder, lock)
}

fn fixture_file(
    scratch: &mut crate::platform::macos::protected::tests::Scratch,
    folder: &File,
    name: &CStr,
    bytes: &[u8],
) {
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: folder is a held fixture folder and name one fixed component; creation is exclusive.
    let fd = unsafe { libc::openat(folder.as_raw_fd(), name.as_ptr(), flags, 0o600) };
    assert!(fd >= 0, "exclusive fixture file");
    // SAFETY: the successful open transferred a fresh, uniquely owned descriptor.
    let mut file = unsafe { File::from_raw_fd(fd) };
    scratch
        .record(folder, name)
        .expect("record the fixture file");
    file.write_all(bytes).expect("fixture bytes");
}

fn fixture_link(
    scratch: &mut crate::platform::macos::protected::tests::Scratch,
    folder: &File,
    name: &CStr,
    target: &CStr,
) {
    // SAFETY: folder is a held fixture folder; both names are fixed and terminated.
    let made = unsafe { libc::symlinkat(target.as_ptr(), folder.as_raw_fd(), name.as_ptr()) };
    assert_eq!(made, 0, "exclusive fixture link");
    scratch
        .record(folder, name)
        .expect("record the fixture link");
}

fn fixture_rename(folder: &File, from: &CStr, to: &CStr) {
    // SAFETY: folder is the held scratch root; both names are fixed fixture components.
    let renamed = unsafe {
        libc::renameat(
            folder.as_raw_fd(),
            from.as_ptr(),
            folder.as_raw_fd(),
            to.as_ptr(),
        )
    };
    assert_eq!(renamed, 0, "fixture rename");
}

#[test]
#[ignore = "requires a fixture parent: STORAGE_ADMISSION_FIXTURE_PARENT=<dir> cargo test -p kumochi-storage --lib native_a_held_lock_reads_markers -- --ignored"]
fn native_a_held_lock_reads_markers_only_as_plain_files_in_its_product_folder() {
    use crate::platform::macos::protected::tests::Scratch;
    use std::os::unix::ffi::OsStrExt as _;

    let mut scratch = Scratch::new();
    let (_, product, lock) = held_product(&mut scratch, c"product");
    fixture_file(&mut scratch, &product, c"marker", b"fixture");
    fixture_file(&mut scratch, &product, c"empty", b"");
    fixture_file(&mut scratch, &product, c"named", b"");
    // SAFETY: product is a held fixture folder; both names are fixed fixture components.
    let linked = unsafe {
        libc::linkat(
            product.as_raw_fd(),
            c"named".as_ptr(),
            product.as_raw_fd(),
            c"second".as_ptr(),
            0,
        )
    };
    assert_eq!(linked, 0, "fixture hard link");
    scratch
        .record(&product, c"second")
        .expect("record the hard link");
    fixture_link(&mut scratch, &product, c"link", c"marker");
    let folder = {
        // SAFETY: product is a held fixture folder and the name is fixed; creation is exclusive.
        let made = unsafe { libc::mkdirat(product.as_raw_fd(), c"folder".as_ptr(), 0o700) };
        assert_eq!(made, 0, "exclusive fixture folder");
        scratch
            .record(&product, c"folder")
            .expect("record the folder");
        lock.marker_len(OsStr::new("folder"))
    };

    let len = |name: &str| lock.marker_len(OsStr::new(name));
    let absent = len("absent");
    let marker = len("marker");
    let empty = len("empty");
    let second_name = len("named");
    let link = len("link");
    let invalid: Vec<_> = ["", ".", "..", "a/b", "shell.lock/x"]
        .into_iter()
        .map(len)
        .chain([lock.marker_len(OsStr::from_bytes(b"\xff"))])
        .collect();

    drop((lock, product));
    scratch.cleanup().expect("remove recorded fixture objects");
    assert_eq!(absent, Ok(None), "an absent name is nothing owed");
    assert_eq!(marker, Ok(Some(7)), "a plain file gives its length");
    assert_eq!(empty, Ok(Some(0)), "an empty marker is present, not absent");
    let unsafe_object = Err(AcquisitionError::Admission(Untrusted::Unsafe));
    assert_eq!(
        second_name, unsafe_object,
        "a file with a second name refuses"
    );
    assert_eq!(folder, unsafe_object, "a folder at the name refuses");
    assert_eq!(
        link,
        Err(AcquisitionError::Admission(Untrusted::Reparse)),
        "a link at the name refuses, not followed"
    );
    assert_eq!(
        invalid,
        vec![unsafe_object; 6],
        "only one plain component is a name"
    );
}

#[test]
#[ignore = "requires a fixture parent: STORAGE_ADMISSION_FIXTURE_PARENT=<dir> cargo test -p kumochi-storage --lib native_a_held_lock_opens_logs -- --ignored"]
fn native_a_held_lock_opens_logs_on_a_chain_the_lock_does_not_check() {
    use crate::platform::macos::protected::tests::Scratch;

    let mut scratch = Scratch::new();
    let (support, product, lock) = held_product(&mut scratch, c"product");
    let logs = support.join("product").join("logs");
    let before = std::fs::symlink_metadata(&logs)
        .map(drop)
        .map_err(|e| e.kind());

    let storage = lock.open_logs().expect("make logs through the held lock");
    scratch.record(&product, c"logs").expect("record logs");
    let made = std::fs::symlink_metadata(&logs).map(|m| m.is_dir());
    let folder = File::open(&logs).expect("open the fixture logs");
    let log = storage.append_log("brain-dev.2026-12-16.log").map(drop);
    scratch
        .record(&folder, c"brain-dev.2026-12-16.log")
        .expect("record the log");
    let again = lock.open_logs().map(drop);
    let other = storage
        .open_instance_lock("other.lock")
        .expect("a lock on the storage's longer chain");
    scratch
        .record(&product, c"other.lock")
        .expect("record the other lock");
    let beneath_product = other.open_logs().map(drop);
    let nested = std::fs::symlink_metadata(logs.join("logs"))
        .map(drop)
        .map_err(|e| e.kind());
    // SAFETY: folder is the fixture's own logs folder; the mode is a fixed fixture value.
    let widened = unsafe { libc::fchmod(folder.as_raw_fd(), 0o755) };
    let lock_after = lock.check();
    let storage_after = storage.append_log("brain-dev.2026-12-17.log").map(drop);
    let reopened = lock.open_logs().map(drop);

    drop((storage, lock, other, folder, product));
    scratch.cleanup().expect("remove recorded fixture objects");
    assert_eq!(
        before,
        Err(io::ErrorKind::NotFound),
        "the lock alone makes no logs"
    );
    assert!(matches!(made, Ok(true)), "open_logs makes the logs folder");
    assert_eq!(log, Ok(()), "the storage writes in it");
    assert_eq!(again, Ok(()), "an existing private logs is admitted");
    assert_eq!(
        beneath_product,
        Ok(()),
        "a lock taken in storage opens the same logs"
    );
    assert_eq!(
        nested,
        Err(io::ErrorKind::NotFound),
        "never a logs inside logs"
    );
    assert_eq!(widened, 0, "fixture damage applied");
    assert_eq!(
        lock_after,
        Ok(()),
        "a damaged logs doesn't fail the lock's chain"
    );
    let refused = Err(AcquisitionError::Admission(Untrusted::Unsafe));
    assert_eq!(storage_after, refused, "the storage's own chain refuses it");
    assert_eq!(
        reopened, refused,
        "an unsafe logs is refused, never repaired"
    );
}

#[test]
#[ignore = "requires a fixture parent: STORAGE_ADMISSION_FIXTURE_PARENT=<dir> cargo test -p kumochi-storage --lib native_an_edition_lock -- --ignored"]
fn native_an_edition_lock_is_one_private_file_beside_every_product_folder() {
    use crate::platform::macos::protected::tests::Scratch;
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    const NAME: &str = "edition.helpers.lock";
    let mut scratch = Scratch::new();
    let (support, product, lock) = held_product(&mut scratch, c"product");
    let root = scratch.root.try_clone().expect("the root");
    let first = lock.open_edition_lock(NAME).expect("made in Support");
    scratch
        .record(&root, c"edition.helpers.lock")
        .expect("record the edition lock");
    let held = first.try_lock().map_err(|error| error.to_string());
    let metadata = std::fs::symlink_metadata(support.join(NAME)).expect("by name");
    let in_product = std::fs::symlink_metadata(support.join("product").join(NAME))
        .map(drop)
        .map_err(|e| e.kind());

    // Another product folder under the same Support folder stands for one made at the moved
    // folder's name: the edition lock is keyed to Support, not to the product folder.
    fixture_rename(&scratch.root, c"product", c"moved");
    let moved = lock.open_edition_lock(NAME).map(drop);
    let (_, replaced, replaced_lock) = held_product(&mut scratch, c"other");
    let second = replaced_lock
        .open_edition_lock(NAME)
        .expect("the same name from another product folder");
    let busy = matches!(second.try_lock(), Err(std::fs::TryLockError::WouldBlock));
    let same = (
        second.metadata().expect("second").ino(),
        first.metadata().expect("first").ino(),
    );
    drop(first);
    let freed = second.try_lock().map_err(|error| error.to_string());

    fixture_link(&mut scratch, &root, c"linked.lock", c"edition.helpers.lock");
    let linked = replaced_lock.open_edition_lock("linked.lock").map(drop);
    // An ordinary private file at the name, so only the suffix rule can refuse it.
    fixture_file(&mut scratch, &root, c"edition.helpers", b"");
    let unsuffixed = replaced_lock.open_edition_lock("edition.helpers").map(drop);
    let nested = replaced_lock.open_edition_lock("product/x.lock").map(drop);

    drop((second, replaced_lock, replaced, lock, product, root));
    fixture_rename(&scratch.root, c"moved", c"product");
    scratch.cleanup().expect("remove recorded fixture objects");
    assert_eq!(held, Ok(()), "the first holder takes it");
    assert!(metadata.is_file(), "a plain file");
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600, "private");
    assert_eq!(metadata.len(), 0, "it holds no bytes");
    assert_eq!(
        in_product,
        Err(io::ErrorKind::NotFound),
        "not in the product folder"
    );
    assert_eq!(
        moved,
        Err(AcquisitionError::Admission(Untrusted::Io)),
        "a moved product folder opens nothing"
    );
    assert!(busy, "a replaced product folder meets the held lock");
    assert_eq!(same.0, same.1, "one file for both product folders");
    assert_eq!(freed, Ok(()), "the last close frees it");
    let unsafe_name = Err(AcquisitionError::Admission(Untrusted::Unsafe));
    assert_eq!(linked, unsafe_name, "a link at the name refuses");
    assert_eq!(unsuffixed, unsafe_name, "only a .lock name");
    assert_eq!(nested, unsafe_name, "only one component");
}

#[test]
#[ignore = "requires a fixture parent: STORAGE_ADMISSION_FIXTURE_PARENT=<dir> cargo test -p kumochi-storage --lib native_a_link_or_a_moved_product -- --ignored"]
fn native_a_link_or_a_moved_product_gets_no_logs() {
    use crate::platform::macos::protected::tests::Scratch;
    use std::os::unix::fs::MetadataExt as _;

    let mut scratch = Scratch::new();
    let (support, linked, linked_lock) = held_product(&mut scratch, c"linked");
    let elsewhere = scratch.directory(c"elsewhere");
    fixture_link(&mut scratch, &linked, c"logs", c"../elsewhere");
    let through_link = linked_lock.open_logs().map(drop);
    let followed = std::fs::read_dir(support.join("elsewhere")).map(Iterator::count);

    let (_, moving, moving_lock) = held_product(&mut scratch, c"moving");
    let lent = moving_lock.lend_product().map(std::fs::File::from);
    let named = std::fs::symlink_metadata(support.join("moving"));
    fixture_rename(&scratch.root, c"moving", c"moved");
    let moved_logs = moving_lock.open_logs().map(drop);
    let moved_marker = moving_lock.marker_len(OsStr::new("marker"));
    let moved_loan = moving_lock.lend_product().map(drop).map_err(|e| e.kind());
    let made_in_moved = std::fs::symlink_metadata(support.join("moved").join("logs"))
        .map(drop)
        .map_err(|e| e.kind());
    fixture_rename(&scratch.root, c"moved", c"moving");

    drop((linked_lock, linked, elsewhere, moving_lock, moving));
    scratch.cleanup().expect("remove recorded fixture objects");
    // Darwin answers a folder open that follows no link with ENOTDIR at a link.
    assert_eq!(
        through_link,
        Err(AcquisitionError::Admission(Untrusted::Unsafe)),
        "a link at logs refuses"
    );
    assert!(
        matches!(followed, Ok(0)),
        "nothing was made through the link"
    );
    let moved = AcquisitionError::Admission(Untrusted::Io);
    assert_eq!(moved_logs, Err(moved), "a moved product refuses logs");
    assert_eq!(
        moved_marker,
        Err(moved),
        "a moved product refuses its markers"
    );
    let (lent, named) = (
        lent.and_then(|lent| lent.metadata())
            .expect("the lent product"),
        named.expect("the product by name"),
    );
    assert_eq!(
        (lent.dev(), lent.ino()),
        (named.dev(), named.ino()),
        "the loan is the held product folder"
    );
    assert_eq!(
        moved_loan,
        Err(io::ErrorKind::PermissionDenied),
        "a moved product lends nothing"
    );
    assert_eq!(
        made_in_moved,
        Err(io::ErrorKind::NotFound),
        "and gets no logs"
    );
}
