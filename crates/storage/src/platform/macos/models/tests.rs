use super::*;
use std::cell::Cell;
use std::ffi::OsStr;
use std::fs;
use std::io::{Read as _, Seek as _, Write as _};
use std::path::PathBuf;

use crate::platform::macos::files::tests::Scratch as TempScratch;
use crate::platform::macos::protected::tests::{Scratch, carries_acl, install_acl};

const DENY: &CStr = c"!#acl 1\ngroup:11111111-2222-3333-4444-555555555555:::deny:write\n";

fn anchor(scratch: &Scratch) -> PathBuf {
    let parent = std::env::var_os("STORAGE_ADMISSION_FIXTURE_PARENT")
        .expect("an explicitly commissioned fixture parent");
    PathBuf::from(parent).join(OsStr::from_bytes(scratch.residual.to_bytes()))
}

fn mode(path: &Path) -> (u32, u64) {
    use std::os::unix::fs::MetadataExt as _;
    let found = fs::symlink_metadata(path).expect("fixture entry");
    (found.mode() & 0o7777, found.nlink())
}

fn absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

fn read_all(mut file: &File) -> Vec<u8> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).expect("read fixture file");
    bytes
}

/// A publish's result by its error alone, dropping whatever it handed back.
fn published(result: Result<File, PublishRefused>) -> Result<(), Untrusted> {
    result.map(drop).map_err(|refused| refused.why)
}

/// A partial with `bytes` in it, made through the adapter.
fn partial(support: &Path, path: &Path, bytes: &[u8]) -> PartialFile {
    let mut file = create_private_file(support, path).expect("exclusive partial");
    file.write_all(bytes).expect("partial bytes");
    file.sync_all().expect("partial flush");
    file
}

thread_local! {
    static RACE_CREATOR: Cell<bool> = const { Cell::new(false) };
    static SWAP_ON_REOPEN: Cell<bool> = const { Cell::new(false) };
    static MOVE_AFTER_RENAME: Cell<bool> = const { Cell::new(false) };
    static CONTENDER: Cell<Option<File>> = const { Cell::new(None) };
}

pub(super) fn race_creator(folder: &File, name: &CStr) -> Option<File> {
    RACE_CREATOR.take().then(|| {
        let mut winner =
            open_at(folder.as_raw_fd(), name, WRITE_FLAGS, 0).expect("independent open");
        winner.try_lock().expect("win the race to the lock");
        winner.write_all(b"winner").expect("winner's bytes");
        winner
    })
}

pub(super) fn after_unseal(folder: &File, name: &CStr) {
    if SWAP_ON_REOPEN.take() {
        rename(folder, name, c"moved.part").expect("move the unsealed original");
        rename(folder, c"other.part", name).expect("replace it before the writable open");
    }
}

/// Moves the published final to `moved.bin` between the rename and its name check, as another
/// process could. It keeps its one link, so only the name check can refuse it.
pub(super) fn after_rename(folder: &File, name: &CStr) {
    if MOVE_AFTER_RENAME.take() {
        super::rename(folder, name, c"moved.bin").expect("move the final after its rename");
    }
}

#[track_caller]
fn blocked(contender: &File) {
    match contender.try_lock() {
        Err(fs::TryLockError::WouldBlock) => {}
        Ok(()) => panic!("expected WouldBlock, got Ok(())"),
        Err(fs::TryLockError::Error(error)) => panic!(
            "expected WouldBlock, got Error({:?}, errno {:?})",
            error.kind(),
            error.raw_os_error()
        ),
    }
}

fn witnesses(partial: &PartialFile, path: &Path) -> (File, File) {
    let passive = partial
        .lock
        .file()
        .try_clone()
        .expect("an inherited descriptor");
    let contender = File::open(path).expect("independent open");
    assert!(same_object(
        &stat(passive.as_raw_fd()).expect("owner"),
        &stat(contender.as_raw_fd()).expect("contender"),
    ));
    blocked(&contender);
    (passive, contender)
}

fn watch_settlement(partial: &PartialFile, path: &Path) -> impl FnOnce() + use<> {
    let (passive, contender) = witnesses(partial, path);
    CONTENDER.set(Some(contender.try_clone().expect("retain the contender")));
    move || {
        assert!(CONTENDER.take().is_none(), "checked through settlement");
        contender.try_lock().expect("released on return");
        drop(passive);
    }
}

#[track_caller]
pub(super) fn settled() {
    if let Some(contender) = CONTENDER.take() {
        blocked(&contender);
    }
}

#[test]
fn paths_refuse_outside_the_anchor_and_dots_before_opening_anything() {
    let support = Path::new("/kumochi-never-exists/Support");
    assert_eq!(
        validate_private_path(support, &support.join("product/models/part")),
        Ok(())
    );
    for path in [
        "/kumochi-never-exists/Support",
        "/kumochi-never-exists/Supporter/models",
        "/kumochi-never-exists/models",
        "/kumochi-never-exists/Support/./models",
        "/kumochi-never-exists/Support/../models",
        "//kumochi-never-exists/Support/models",
        "kumochi-never-exists/Support/models",
    ] {
        assert_eq!(
            validate_private_path(support, Path::new(path)),
            Err(Untrusted::Unsafe),
            "{path}"
        );
    }
    assert_eq!(
        validate_private_path(Path::new("Support"), Path::new("Support/models")),
        Err(Untrusted::Unsafe),
        "a relative anchor"
    );
    assert_eq!(
        hold_private_chain(support, Path::new("/kumochi-never-exists/models")).err(),
        Some(Untrusted::Unsafe),
        "lexical refusal comes before admitting the anchor, which would be Missing"
    );
    assert_eq!(
        create_private_file(support, &support.join("model.bin.part")).err(),
        Some(Untrusted::Unsafe),
        "a file directly in the anchor, outside every private folder"
    );
}

#[test]
fn partial_and_sealed_names_are_disjoint_ignoring_case_before_opening_anything() {
    let support = Path::new("/kumochi-never-exists/Support");
    let file = |name: &str| support.join("product/part").join(name);
    for name in ["model.bin", "model.part.bin", "part", ""] {
        assert_eq!(
            create_private_file(support, &file(name)).err(),
            Some(Untrusted::Unsafe),
            "create {name}"
        );
        assert_eq!(
            open_private_write(support, &file(name)).err(),
            Some(Untrusted::Unsafe),
            "resume {name}"
        );
    }
    for name in ["model.part", "model.PART", "model.Part", ".part"] {
        assert_eq!(
            open_sealed(support, &file(name), Seal::ReadOnly).err(),
            Some(Untrusted::Unsafe),
            "sealed {name}"
        );
    }
    assert_eq!(
        open_sealed(support, &file("model.bin"), Seal::ReadOnly).err(),
        Some(Untrusted::Missing),
        "a final's name passes, then the absent anchor"
    );
    assert_eq!(
        open_private_write(support, &file("model.bin.PART")).err(),
        Some(Untrusted::Missing),
        "a partial's name in any case passes, then the absent anchor"
    );
}

#[test]
fn a_file_removal_refuses_the_anchor_and_outside_it_before_opening_anything() {
    let support = Path::new("/kumochi-never-exists/Support");
    for path in [
        "/kumochi-never-exists/Support/left.part",
        "/kumochi-never-exists/Support",
        "/kumochi-never-exists/models/left.part",
        "/kumochi-never-exists/Support/product/../left.part",
    ] {
        assert_eq!(
            remove_private_file(support, Path::new(path)),
            Err(Untrusted::Unsafe),
            "{path}"
        );
    }
    assert_eq!(
        remove_private_file(support, &support.join("product/part/left.part")),
        Err(Untrusted::Missing),
        "a file in a private folder passes, then the absent anchor"
    );
}

#[test]
fn a_partial_owner_excludes_others_and_its_drop_frees_the_lock_despite_a_copy() {
    let scratch = TempScratch::new();
    let path = scratch.join("model.bin.part");
    fs::write(&path, b"partial").expect("a fixture file");
    let open = || File::options().write(true).open(&path).expect("the file");

    let owner = PartialFile::acquire(open()).expect("the first lock");
    let copy = owner.lock.file().try_clone().expect("a passive copy");
    assert_eq!(
        PartialFile::acquire(open()).err(),
        Some(Untrusted::Io),
        "a second owner while the first holds it"
    );
    drop(owner);
    let second = PartialFile::acquire(open()).expect("the lock is free once its owner drops");
    drop((second, copy));
}

#[test]
fn a_partial_owner_writes_reads_seeks_and_truncates_through_one_descriptor() {
    let scratch = TempScratch::new();
    let file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(scratch.join("model.bin.part"))
        .expect("a fixture file");
    crate::platform::partial::conformance::operations_go_through_the_owner(
        PartialFile::acquire(file).expect("the lock"),
    );
}

/// The tree's look at one file in a temporary folder: what the removal would admit, deleting
/// nothing.
fn gathered(folder: &File, name: &CStr) -> Result<(), Untrusted> {
    let seen = look(folder, name)?;
    let mut tree = Tree {
        // SAFETY: getuid has no arguments or ownership effects.
        user: unsafe { libc::getuid() },
        device: stat(folder.as_raw_fd())?.st_dev,
        nodes: Vec::new(),
        listed: 0,
    };
    tree.gather(folder, None, name.to_owned(), &seen, 0)
}

#[test]
fn a_removal_takes_any_permission_bits_but_never_an_acl_or_a_second_name() {
    use std::os::unix::fs::PermissionsExt as _;

    let scratch = TempScratch::new();
    let folder = File::open(scratch.join("")).expect("the scratch folder");
    for (name, mode) in [(c"store", 0o644), (c"open", 0o777), (c"sealed", 0o400)] {
        let path = scratch.join(name.to_str().expect("an ASCII name"));
        fs::write(&path, b"x").expect("a fixture file");
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("its mode");
        assert_eq!(gathered(&folder, name), Ok(()), "{name:?} at {mode:o}");
        assert_eq!(
            no_acl_at(&folder, name, &look(&folder, name).expect("the look")),
            Ok(())
        );
    }
    fs::set_permissions(scratch.join("sealed"), fs::Permissions::from_mode(0o600))
        .expect("removable again");

    let acl = scratch.join("acl");
    fs::write(&acl, b"x").expect("a fixture file");
    install_acl(&File::open(&acl).expect("the file"), DENY).expect("an ACL on a file");
    assert_eq!(gathered(&folder, c"acl"), Err(Untrusted::Unsafe));

    let mut stale = look(&folder, c"store").expect("the look");
    stale.st_mode ^= 0o100;
    assert_eq!(
        no_acl_at(&folder, c"store", &stale),
        Err(Untrusted::Io),
        "a file changed since its look"
    );
    std::os::unix::fs::symlink(scratch.join("store"), scratch.join("link")).expect("a link");
    assert_eq!(gathered(&folder, c"link"), Err(Untrusted::Reparse));
    fs::hard_link(scratch.join("store"), scratch.join("second")).expect("a second name");
    assert_eq!(gathered(&folder, c"store"), Err(Untrusted::Unsafe));
}

#[test]
fn a_removal_deletes_nothing_once_a_name_changes_hands_between_its_passes() {
    use std::os::unix::fs::DirBuilderExt as _;

    let scratch = TempScratch::new();
    let folder = File::open(scratch.join("")).expect("the scratch folder");
    let part = scratch.join("part");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&part)
        .expect("a private folder");
    fs::write(part.join("model.bin"), b"seen").expect("a fixture file");
    // SAFETY: getuid has no arguments or ownership effects.
    let user = unsafe { libc::getuid() };
    let remove = |between: &dyn Fn()| {
        remove_checked_at(&folder, c"part".to_owned(), user, None, || {
            between();
            Ok(())
        })
    };

    let swapped = remove(&|| {
        fs::rename(part.join("model.bin"), scratch.join("moved")).expect("move the seen file");
        fs::write(part.join("model.bin"), b"arrival").expect("another file at its name");
    });
    assert_eq!(swapped, Err(Untrusted::Io));
    assert_eq!(
        fs::read(part.join("model.bin")).expect("kept"),
        b"arrival",
        "the arrival is never deleted"
    );
    assert_eq!(remove(&|| {}), Ok(()));
    assert!(absent(&part), "the same tree goes when nothing changes");
}

#[test]
fn seals_have_exact_modes() {
    assert_eq!(
        (Seal::ReadOnly.mode(), Seal::ReadExecute.mode()),
        (0o400, 0o500)
    );
}

#[test]
#[ignore = "requires exact-head review and a fresh commissioned canonical private empty 0700 \
            APFS parent: STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-storage --lib -- --ignored --exact \
            platform::macos::models::tests::native_dropping_a_partial_releases_its_lock_despite_a_passive_copy \
            --test-threads=1"]
fn native_dropping_a_partial_releases_its_lock_despite_a_passive_copy() {
    let mut scratch = Scratch::new();
    let support = anchor(&scratch);
    let folder = scratch.directory(c"models");
    let path = support.join("models/voice.part");
    let owner = create_private_file(&support, &path).expect("exclusive locked partial");
    let passive = owner
        .lock
        .file()
        .try_clone()
        .expect("an inherited descriptor");
    let (held, name) = file_parent(&support, &path).expect("held parent");
    let contender = existing(&held, &name, WRITE_FLAGS, PARTIAL).expect("independent open");
    assert!(same_object(
        &stat(owner.lock.file().as_raw_fd()).expect("owner"),
        &stat(contender.as_raw_fd()).expect("contender"),
    ));
    scratch.record(&folder, &name).expect("record the partial");

    let before = contender.try_lock();
    drop(owner);
    let after = contender.try_lock();
    drop(passive);
    drop(contender);
    scratch.cleanup().expect("remove only the recorded fixture");
    assert!(matches!(before, Err(std::fs::TryLockError::WouldBlock)));
    after.expect("the owner released the lock even with the passive copy still open");
}

#[test]
#[ignore = "requires a private empty 0700 APFS parent: STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" \
            cargo test --locked --offline -p kumochi-storage --lib -- --ignored --exact \
            platform::macos::models::tests::native_a_creator_that_loses_the_lock_keeps_the_winners_file \
            --test-threads=1"]
fn native_a_creator_that_loses_the_lock_keeps_the_winners_file() {
    let mut scratch = Scratch::new();
    let support = anchor(&scratch);
    let folder = scratch.directory(c"models");
    let path = support.join("models/voice.part");
    RACE_CREATOR.set(true);
    let result = create_private_file(&support, &path);
    let bytes = fs::read(&path);
    if bytes.is_ok() {
        scratch
            .record(&folder, c"voice.part")
            .expect("record winner");
    }
    scratch.cleanup().expect("remove only the recorded fixture");
    assert_eq!(result.err(), Some(Untrusted::Io));
    assert_eq!(
        bytes.expect("the loser must not retry to delete"),
        b"winner"
    );
}

#[test]
#[ignore = "requires a private empty 0700 APFS parent: STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" \
            cargo test --locked --offline -p kumochi-storage --lib -- --ignored --exact \
            platform::macos::models::tests::native_resume_keeps_the_original_lock_for_both_seals \
            --test-threads=1"]
fn native_resume_keeps_the_original_lock_for_both_seals() {
    for seal in [Seal::ReadOnly, Seal::ReadExecute] {
        let mut scratch = Scratch::new();
        let support = anchor(&scratch);
        let folder = scratch.directory(c"models");
        let path = support.join("models/voice.part");
        let file = partial(&support, &path, b"bytes");
        scratch
            .record(&folder, c"voice.part")
            .expect("record the partial");
        chmod(file.file(), seal.mode()).expect("a stopped publish");
        drop(file);
        let opened = open_private_write(&support, &path).expect("open sealed");
        let (passive, contender) = witnesses(&opened, &path);
        drop(File::open(&path).expect("independent spare"));
        blocked(&contender);
        let resumed = resume_private_write(&support, opened, &path).expect("unseal and reopen");
        blocked(&contender);
        let mut resumed = resume_private_write(&support, resumed, &path).expect("resume again");
        assert_eq!(
            writable(resumed.lock.file()),
            Ok(false),
            "the read-only lock remains"
        );
        resumed
            .write_all(b"voice")
            .expect("the new descriptor writes");
        resumed.sync_all().expect("flush the writer");
        blocked(&contender);
        drop(resumed);
        let after = contender.try_lock();
        let bytes = fs::read(&path).expect("resumed bytes");
        drop((passive, contender));
        scratch.cleanup().expect("remove only the recorded fixture");
        after.expect("the original lock was released");
        assert_eq!(bytes, b"voice");
    }
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-storage --lib -- --ignored --test-threads=1 \
            native_a_partial_is_published_sealed_and_an_arrival_is_kept"]
#[expect(
    clippy::too_many_lines,
    reason = "one publish's whole sequence, from the arrival it keeps to the final it seals"
)]
fn native_a_partial_is_published_sealed_and_an_arrival_is_kept() {
    let scratch = Scratch::new();
    let support = anchor(&scratch);
    let part = support.join("product/models/part");
    let held = create_private_dir(&support, &part).expect("private folders");
    let parent = held.last().expect("part folder");
    assert_eq!(mode(&part).0, 0o700);
    assert_eq!(mode(&support.join("product/models")).0, 0o700);
    let source = part.join("model.bin.part");
    let target = part.join("model.bin");

    let file = partial(&support, &source, b"verified");
    assert_eq!(mode(&source), (0o600, 1));
    assert_eq!(
        create_private_file(&support, &source).err(),
        Some(Untrusted::Io),
        "an existing partial is never reopened by creation"
    );
    assert_eq!(
        open_private_write(&support, &source).err(),
        Some(Untrusted::Io),
        "the first handle's lock"
    );

    fs::write(&target, b"arrival").expect("an unexpected arrival");
    let released = watch_settlement(&file, &source);
    assert_eq!(
        published(seal_and_publish(
            &support,
            file,
            parent,
            &source,
            &target,
            Seal::ReadOnly
        )),
        Err(Untrusted::Io)
    );
    released();
    assert_eq!(fs::read(&target).expect("arrival"), b"arrival");
    assert_eq!(
        mode(&source),
        (0o600, 1),
        "a failed publish leaves the partial resumable"
    );
    fs::remove_file(&target).expect("remove the arrival");

    let other = support.join("product/models/other");
    let elsewhere = create_private_dir(&support, &other).expect("another folder");
    let file = open_private_write(&support, &source).expect("resume the partial");
    assert_eq!(
        published(seal_and_publish(
            &support,
            file,
            elsewhere.last().expect("other folder"),
            &source,
            &target,
            Seal::ReadOnly
        )),
        Err(Untrusted::Reparse)
    );
    let file = open_private_write(&support, &source).expect("resume the partial");
    assert_eq!(
        published(seal_and_publish(
            &support,
            file,
            parent,
            &source,
            &other.join("model.bin"),
            Seal::ReadOnly
        )),
        Err(Untrusted::Unsafe),
        "names in different folders"
    );

    let file = open_private_write(&support, &source).expect("resume the partial");
    let released = watch_settlement(&file, &source);
    assert_eq!(
        published(seal_and_publish(
            &support,
            file,
            parent,
            &source,
            &target,
            Seal::ReadOnly
        )),
        Ok(())
    );
    released();
    assert!(absent(&source));
    assert_eq!(mode(&target), (0o400, 1), "published sealed");
    let sealed = open_sealed(&support, &target, Seal::ReadOnly).expect("the sealed final");
    assert_eq!(read_all(&sealed), b"verified");
    assert_eq!(
        keep_sealed(&support, &sealed, &target, Seal::ReadOnly),
        Ok(())
    );
    assert_eq!(check_named(&support, &sealed, &target), Ok(()));
    assert_eq!(
        open_private_write(&support, &target).err(),
        Some(Untrusted::Unsafe),
        "a sealed final is never unsealed"
    );
    assert_eq!(mode(&target), (0o400, 1));
    assert_eq!(
        open_sealed(&support, &target, Seal::ReadExecute).err(),
        Some(Untrusted::Unsafe),
        "the exact sealed mode"
    );

    drop((sealed, held, elsewhere));
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Ok(())
    );
    assert!(absent(&support.join("product")));
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-storage --lib -- --ignored --test-threads=1 \
            native_a_final_moved_after_its_rename_comes_back_as_left_final"]
fn native_a_final_moved_after_its_rename_comes_back_as_left_final() {
    use std::os::unix::fs::MetadataExt as _;

    let scratch = Scratch::new();
    let support = anchor(&scratch);
    let part = support.join("product/models/part");
    let held = create_private_dir(&support, &part).expect("private folders");
    let parent = held.last().expect("part folder");
    let source = part.join("model.bin.part");
    let target = part.join("model.bin");
    fs::write(part.join("neighbour.bin"), b"neighbour").expect("an unrelated file");
    let file = partial(&support, &source, b"verified");
    let partial_id = {
        let made = file.file().metadata().expect("the partial");
        (made.dev(), made.ino())
    };

    MOVE_AFTER_RENAME.set(true);
    let refused = seal_and_publish(&support, file, parent, &source, &target, Seal::ReadOnly)
        .expect_err("a final whose name moved is refused");
    assert!(!MOVE_AFTER_RENAME.get(), "the hook ran");
    assert_eq!(refused.why, Untrusted::Io);
    let Left::Final(handle) = refused.left else {
        panic!("a refusal after the rename hands back the final");
    };
    let held_final = handle.metadata().expect("the final's handle");
    assert_eq!(
        (held_final.dev(), held_final.ino()),
        partial_id,
        "the handle is the sealed partial"
    );
    assert_eq!(held_final.mode() & 0o7777, 0o400, "sealed");
    assert_eq!(held_final.nlink(), 1, "only the name check can refuse it");
    assert_eq!(read_all(&handle), b"verified");
    assert!(absent(&source) && absent(&target));
    let moved = fs::symlink_metadata(part.join("moved.bin")).expect("the moved final");
    assert_eq!(
        (moved.dev(), moved.ino()),
        partial_id,
        "the moved name is the final"
    );
    assert_eq!(
        fs::read(part.join("neighbour.bin")).expect("the unrelated file stays"),
        b"neighbour"
    );

    drop((handle, held));
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Ok(())
    );
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "sets the process umask, so it runs alone, with STORAGE_ADMISSION_FIXTURE_PARENT \
            commissioned: `cargo test -p kumochi-storage --lib \
            platform::macos::models::tests::umask_a_partial_refused_once_made_is_removed \
            -- --ignored --exact --test-threads=1`"]
fn umask_a_partial_refused_once_made_is_removed() {
    let scratch = Scratch::new();
    let support = anchor(&scratch);
    let part = support.join("product/models/part");
    create_private_dir(&support, &part).expect("private folders");
    let source = part.join("model.bin.part");
    // SAFETY: umask only swaps the process's creation mask; this test runs alone.
    let previous = unsafe { libc::umask(0o277) };
    let refused = create_private_file(&support, &source).err();
    // SAFETY: as above, putting the previous mask back.
    unsafe { libc::umask(previous) };
    assert_eq!(refused, Some(Untrusted::Unsafe), "made at 0400, not 0600");
    assert!(absent(&source), "the refused partial is removed");
    drop(partial(&support, &source, b"retry"));
    assert_eq!(mode(&source), (0o600, 1), "the name is free for a retry");
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Ok(())
    );
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-storage --lib -- --ignored --test-threads=1 \
            native_only_a_partial_name_is_published_and_only_to_a_final_name"]
fn native_only_a_partial_name_is_published_and_only_to_a_final_name() {
    let scratch = Scratch::new();
    let support = anchor(&scratch);
    let part = support.join("product/part");
    let held = create_private_dir(&support, &part).expect("private folders");
    let parent = held.last().expect("part folder");
    let source = part.join("model.bin.part");
    let target = part.join("model.bin");
    drop(partial(&support, &source, b"bytes"));

    for name in ["final.part", "final.PART"] {
        let file = open_private_write(&support, &source).expect("resume the partial");
        assert_eq!(
            published(seal_and_publish(
                &support,
                file,
                parent,
                &source,
                &part.join(name),
                Seal::ReadOnly
            )),
            Err(Untrusted::Unsafe),
            "a published name never ends like a partial's: {name}"
        );
        assert_eq!(mode(&source), (0o600, 1));
    }
    let file = open_private_write(&support, &source).expect("resume the partial");
    let unstaged = part.join("model.tmp");
    fs::rename(&source, &unstaged).expect("a partial at a name that isn't a partial's");
    assert_eq!(
        published(seal_and_publish(
            &support,
            file,
            parent,
            &unstaged,
            &target,
            Seal::ReadOnly
        )),
        Err(Untrusted::Unsafe),
        "only a partial's name is published, so a stop after its seal is resumable"
    );
    assert_eq!(mode(&unstaged), (0o600, 1));
    assert!(absent(&target));

    drop(held);
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Ok(())
    );
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "requires a private empty 0700 APFS parent: STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" \
            cargo test --locked --offline -p kumochi-storage --lib -- --ignored --exact \
            platform::macos::models::tests::native_a_file_removal_deletes_only_a_checked_file \
            --test-threads=1"]
fn native_a_file_removal_deletes_only_a_checked_file() {
    let scratch = Scratch::new();
    let support = anchor(&scratch);
    let part = support.join("product/part");
    let held = create_private_dir(&support, &part).expect("private folders");
    let parent = held.last().expect("part folder");
    let left = part.join("left.part");
    drop(partial(&support, &left, b"partial"));
    let source = part.join("model.bin.part");
    let target = part.join("model.bin");
    let file = partial(&support, &source, b"sealed");
    seal_and_publish(&support, file, parent, &source, &target, Seal::ReadOnly).expect("final");
    let sub = create_private_dir(&support, &part.join("sub")).expect("a subfolder");
    drop(partial(&support, &part.join("sub/deep.part"), b"deep"));
    let shared = part.join("shared.bin");
    fs::write(&shared, b"shared").expect("a file");
    fs::set_permissions(&shared, std::os::unix::fs::PermissionsExt::from_mode(0o644))
        .expect("a foreign mode");
    let linked = part.join("linked.bin");
    fs::hard_link(&target, &linked).expect("a second name");
    let link = part.join("link.part");
    std::os::unix::fs::symlink(&left, &link).expect("a link");

    let acl = part.join("acl.bin");
    fs::write(&acl, b"acl").expect("a file");
    install_acl(&File::open(&acl).expect("the file"), DENY).expect("an ACL on a file");
    for (path, refused) in [
        (part.join("sub"), Untrusted::Unsafe),
        (acl.clone(), Untrusted::Unsafe),
        (linked.clone(), Untrusted::Unsafe),
        (link.clone(), Untrusted::Reparse),
    ] {
        assert_eq!(
            remove_private_file(&support, &path),
            Err(refused),
            "{path:?}"
        );
    }
    assert_eq!(fs::read(part.join("sub/deep.part")).expect("kept"), b"deep");
    assert_eq!(fs::read(&acl).expect("kept"), b"acl");
    assert_eq!(fs::read(&linked).expect("kept"), b"sealed");
    assert_eq!(fs::read(&left).expect("kept"), b"partial");
    fs::remove_file(&linked).expect("drop the second name");

    let reader = open_sealed(&support, &target, Seal::ReadOnly).expect("a reader");
    assert_eq!(remove_private_file(&support, &left), Ok(()));
    assert_eq!(remove_private_file(&support, &target), Ok(()));
    assert_eq!(
        remove_private_file(&support, &shared),
        Ok(()),
        "permission bits don't gate removal"
    );
    assert!(absent(&left) && absent(&target) && absent(&shared));
    assert_eq!(
        read_all(&reader),
        b"sealed",
        "an open reader keeps its bytes"
    );
    assert_eq!(
        remove_private_file(&support, &left),
        Ok(()),
        "an absent file counts as removed"
    );
    assert_eq!(
        remove_private_file(&support, &support.join("product/absent/left.part")),
        Err(Untrusted::Missing),
        "a missing folder above the file isn't a removal"
    );

    fs::remove_file(&link).expect("drop the link");
    fs::remove_file(&acl).expect("drop the ACL file");
    drop((reader, held, sub));
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Ok(())
    );
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-storage --lib -- --ignored --test-threads=1 \
            native_unsealed_linked_and_link_finals_refuse_before_opening"]
fn native_unsealed_linked_and_link_finals_refuse_before_opening() {
    let scratch = Scratch::new();
    let support = anchor(&scratch);
    let part = support.join("product/part");
    let held = create_private_dir(&support, &part).expect("private folders");
    let target = part.join("model.bin");

    fs::write(&target, b"bytes").expect("a final");
    fs::set_permissions(&target, std::os::unix::fs::PermissionsExt::from_mode(0o600))
        .expect("an unsealed final");
    assert_eq!(
        open_sealed(&support, &target, Seal::ReadOnly).err(),
        Some(Untrusted::Unsafe),
        "an unsealed 0600 final"
    );
    fs::set_permissions(&target, std::os::unix::fs::PermissionsExt::from_mode(0o400))
        .expect("seal the fixture");
    let linked = part.join("second");
    fs::hard_link(&target, &linked).expect("a second name");
    assert_eq!(
        open_sealed(&support, &target, Seal::ReadOnly).err(),
        Some(Untrusted::Unsafe),
        "a final with two names"
    );
    fs::remove_file(&linked).expect("drop the second name");
    assert_eq!(
        open_sealed(&support, &target, Seal::ReadOnly).map(|file| read_all(&file)),
        Ok(b"bytes".to_vec())
    );

    let link = part.join("link.bin");
    std::os::unix::fs::symlink(&target, &link).expect("a link to the final");
    assert_eq!(
        open_sealed(&support, &link, Seal::ReadOnly).err(),
        Some(Untrusted::Reparse)
    );
    let staged_link = part.join("link.part");
    std::os::unix::fs::symlink(&target, &staged_link).expect("a link at a partial's name");
    assert_eq!(
        open_private_write(&support, &staged_link).err(),
        Some(Untrusted::Reparse)
    );
    fs::remove_file(&staged_link).expect("drop the partial-named link");
    assert_eq!(
        open_sealed(&support, &part.join("absent"), Seal::ReadOnly).err(),
        Some(Untrusted::Missing)
    );
    fs::remove_file(&link).expect("drop the link");

    drop(held);
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Ok(())
    );
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-storage --lib -- --ignored --test-threads=1 \
            native_an_acl_or_a_shared_mode_on_a_model_folder_refuses"]
fn native_an_acl_or_a_shared_mode_on_a_model_folder_refuses() {
    let mut scratch = Scratch::new();
    let support = anchor(&scratch);
    let acl = scratch.directory(c"acl");
    install_acl(&acl, DENY).expect("install fixed UUID deny fixture");
    assert_eq!(
        carries_acl(&acl),
        Ok(true),
        "the volume test's ACL probe sees it"
    );
    assert_eq!(
        hold_private_chain(&support, &support.join("acl")).err(),
        Some(Untrusted::Unsafe),
        "a DENY-only ACL still refuses a model folder"
    );
    assert_eq!(
        create_private_dir(&support, &support.join("acl/part")).err(),
        Some(Untrusted::Unsafe),
        "nothing is created under it"
    );
    assert!(absent(&support.join("acl/part")));

    let shared = scratch.directory(c"shared");
    // SAFETY: shared is the held fixture folder; the mode is a fixed fixture value.
    assert_eq!(unsafe { libc::fchmod(shared.as_raw_fd(), 0o755) }, 0);
    assert_eq!(
        hold_private_chain(&support, &support.join("shared")).err(),
        Some(Untrusted::Unsafe),
        "a root-like 0755 folder isn't private"
    );
    drop((acl, shared));
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-storage --lib -- --ignored --test-threads=1 \
            native_discard_deletes_only_the_object_it_holds"]
fn native_discard_deletes_only_the_object_it_holds() {
    let scratch = Scratch::new();
    let support = anchor(&scratch);
    let part = support.join("product/part");
    let held = create_private_dir(&support, &part).expect("private folders");
    let parent = held.last().expect("part folder");
    let name = part.join("model.bin.part");
    let moved = part.join("moved.part");

    let first = partial(&support, &name, b"first");
    fs::rename(&name, &moved).expect("move the held partial away");
    let second = partial(&support, &name, b"second");
    assert_eq!(
        discard_entry(&support, first, parent, &name),
        Err(Untrusted::Unsafe)
    );
    assert_eq!(fs::read(&name).expect("kept"), b"second");

    let other = create_private_dir(&support, &support.join("product/other")).expect("folder");
    let swapped = open_private_write(&support, &moved).expect("the moved partial reopens");
    assert_eq!(
        discard_entry(&support, swapped, other.last().expect("other"), &moved),
        Err(Untrusted::Reparse)
    );
    assert_eq!(fs::read(&moved).expect("kept"), b"first");

    let released = watch_settlement(&second, &name);
    assert_eq!(discard_entry(&support, second, parent, &name), Ok(()));
    released();
    assert!(absent(&name));

    let final_name = part.join("final");
    let file = open_private_write(&support, &moved).expect("still a partial");
    fs::rename(&moved, &final_name).expect("move to a final name");
    assert_eq!(
        discard_entry(&support, file, parent, &final_name),
        Err(Untrusted::Unsafe)
    );
    assert_eq!(fs::read(&final_name).expect("kept"), b"first");

    drop((held, other));
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Ok(())
    );
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-storage --lib -- --ignored --test-threads=1 \
            native_removal_checks_the_whole_tree_before_deleting_anything"]
fn native_removal_checks_the_whole_tree_before_deleting_anything() {
    let scratch = Scratch::new();
    let support = anchor(&scratch);
    let part = support.join("product/models/part");
    let held = create_private_dir(&support, &part).expect("private folders");
    let parent = held.last().expect("part folder");
    let source = part.join("model.bin.part");
    let target = part.join("model.bin");
    let file = partial(&support, &source, b"sealed");
    seal_and_publish(&support, file, parent, &source, &target, Seal::ReadOnly).expect("final");
    drop(partial(&support, &part.join("next.part"), b"partial"));
    let sub = create_private_dir(&support, &part.join("sub")).expect("a subfolder");
    drop(partial(&support, &part.join("sub/deep.part"), b"deep"));

    // SAFETY: the subfolder is held and both names are fixed and terminated.
    let made = unsafe {
        libc::symlinkat(
            c"elsewhere".as_ptr(),
            sub.last().expect("sub").as_raw_fd(),
            c"link".as_ptr(),
        )
    };
    assert_eq!(made, 0, "fixture link");
    assert_eq!(
        remove_private_tree(&support, &part),
        Err(Untrusted::Reparse)
    );
    for (kept, bytes) in [
        ("model.bin", &b"sealed"[..]),
        ("next.part", b"partial"),
        ("sub/deep.part", b"deep"),
    ] {
        assert_eq!(
            fs::read(part.join(kept)).expect("kept"),
            bytes,
            "{kept} survives a refused removal"
        );
    }
    fs::remove_file(part.join("sub/link")).expect("drop the link");

    let reader = open_sealed(&support, &target, Seal::ReadOnly).expect("a reader");
    assert_eq!(remove_private_tree(&support, &part), Ok(()));
    assert!(absent(&part));
    assert_eq!(
        read_all(&reader),
        b"sealed",
        "an open reader keeps its bytes"
    );
    assert_eq!(
        remove_private_tree(&support, &part),
        Ok(()),
        "an absent part counts as removed"
    );
    assert_eq!(
        remove_private_tree(&support, &support.join("product/absent/part")),
        Err(Untrusted::Missing),
        "a missing folder above the part isn't a removal"
    );

    drop((reader, held, sub));
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Ok(())
    );
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "requires a private empty 0700 APFS parent: STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" \
            cargo test --locked --offline -p kumochi-storage --lib -- --ignored --exact \
            platform::macos::models::tests::native_removal_refuses_an_acl_child_or_file_and_takes_a_foreign_mode \
            --test-threads=1"]
fn native_removal_refuses_an_acl_child_or_file_and_takes_a_foreign_mode() {
    let scratch = Scratch::new();
    let support = anchor(&scratch);
    let part = support.join("product/part");
    let held = create_private_dir(&support, &part).expect("private folders");
    drop(partial(&support, &part.join("kept.part"), b"kept"));
    let child = create_private_dir(&support, &part.join("child")).expect("child folder");
    install_acl(child.last().expect("child"), DENY).expect("install fixed UUID deny fixture");
    assert_eq!(remove_private_tree(&support, &part), Err(Untrusted::Unsafe));
    assert_eq!(fs::read(part.join("kept.part")).expect("kept"), b"kept");
    drop(child);
    fs::remove_dir(part.join("child")).expect("drop the ACL child");

    let listed = part.join("listed.bin");
    fs::write(&listed, b"acl").expect("a file");
    install_acl(&File::open(&listed).expect("the file"), DENY).expect("an ACL on a file");
    assert_eq!(remove_private_tree(&support, &part), Err(Untrusted::Unsafe));
    assert_eq!(fs::read(part.join("kept.part")).expect("kept"), b"kept");
    assert_eq!(fs::read(&listed).expect("kept"), b"acl");
    fs::remove_file(&listed).expect("drop the ACL file");

    // Finder's .DS_Store, at 0644, doesn't hold a removal back.
    fs::write(part.join(".DS_Store"), b"finder").expect("a foreign mode");
    fs::set_permissions(
        part.join(".DS_Store"),
        std::os::unix::fs::PermissionsExt::from_mode(0o644),
    )
    .expect("a foreign mode");
    assert_eq!(remove_private_tree(&support, &part), Ok(()));
    assert!(absent(&part));

    drop(held);
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Ok(())
    );
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-storage --lib -- --ignored --test-threads=1 \
            native_a_file_at_the_removed_folder_survives_and_keep_needs_the_seal"]
fn native_a_file_at_the_removed_folder_survives_and_keep_needs_the_seal() {
    let scratch = Scratch::new();
    let support = anchor(&scratch);
    let part = support.join("product/part");
    let held = create_private_dir(&support, &support.join("product")).expect("private folder");
    fs::write(&part, b"not a folder").expect("a file at the folder's name");
    fs::set_permissions(&part, std::os::unix::fs::PermissionsExt::from_mode(0o600))
        .expect("a private file");
    assert_eq!(remove_private_tree(&support, &part), Err(Untrusted::Unsafe));
    assert_eq!(fs::read(&part).expect("kept"), b"not a folder");
    fs::remove_file(&part).expect("drop the fixture file");

    let held_part = create_private_dir(&support, &part).expect("part folder");
    let source = part.join("model.bin.part");
    let file = partial(&support, &source, b"bytes");
    assert_eq!(
        keep_sealed(&support, file.file(), &source, Seal::ReadOnly),
        Err(Untrusted::Unsafe),
        "a writable partial isn't a sealed final"
    );

    // A publish between its seal and its rename, still holding the lock, then one that stopped.
    fs::set_permissions(&source, std::os::unix::fs::PermissionsExt::from_mode(0o400))
        .expect("seal the held partial");
    assert_eq!(
        open_private_write(&support, &source).err(),
        Some(Untrusted::Io),
        "the publisher's lock"
    );
    assert_eq!(mode(&source), (0o400, 1), "a locked partial keeps its seal");
    drop(file);
    let opened = open_private_write(&support, &source).expect("the stranded partial opens");
    assert_eq!(mode(&source), (0o400, 1), "opening changes nothing");
    assert_eq!(
        open_private_write(&support, &source).err(),
        Some(Untrusted::Io),
        "the opened partial's lock"
    );
    let resumed =
        resume_private_write(&support, opened, &source).expect("the stranded partial resumes");
    assert_eq!(mode(&source), (0o600, 1));
    assert_eq!(read_all(resumed.file()), b"bytes");
    let resumed =
        resume_private_write(&support, resumed, &source).expect("a writable partial is kept");
    assert_eq!(mode(&source), (0o600, 1));
    let target = part.join("model.bin");
    assert_eq!(
        published(seal_and_publish(
            &support,
            resumed,
            held_part.last().expect("part"),
            &source,
            &target,
            Seal::ReadOnly
        )),
        Ok(())
    );
    assert_eq!(mode(&target), (0o400, 1));

    drop((held, held_part));
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Ok(())
    );
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "requires a private 0700 APFS fixture parent under trusted ancestors (P): \
            STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
            -p kumochi-storage --lib -- --ignored --test-threads=1 \
            native_resume_needs_the_lock_and_the_same_file"]
fn native_resume_needs_the_lock_and_the_same_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let scratch = Scratch::new();
    let support = anchor(&scratch);
    let part = support.join("product/part");
    let held = create_private_dir(&support, &part).expect("private folders");
    let source = part.join("model.bin.part");
    drop(partial(&support, &source, b"bytes"));
    fs::set_permissions(&source, fs::Permissions::from_mode(0o400)).expect("a stopped publish");

    let opened = open_private_write(&support, &source).expect("the stranded partial opens");
    let stray = File::open(&source).expect("another descriptor");
    assert_eq!(
        PartialFile::acquire(stray)
            .and_then(|file| resume_private_write(&support, file, &source))
            .err(),
        Some(Untrusted::Io),
        "the opener's lock"
    );
    assert_eq!(mode(&source), (0o400, 1), "a refused resume keeps the seal");

    let moved = part.join("moved.part");
    fs::rename(&source, &moved).expect("the opened partial moves away");
    fs::write(&source, b"other").expect("another file at the name");
    fs::set_permissions(&source, fs::Permissions::from_mode(0o400)).expect("sealed too");
    assert_eq!(
        resume_private_write(&support, opened, &source).err(),
        Some(Untrusted::Unsafe),
        "the name no longer gives the opened file"
    );
    assert_eq!((mode(&source), mode(&moved)), ((0o400, 1), (0o400, 1)));
    assert_eq!(fs::read(&source).expect("kept"), b"other");
    fs::remove_file(&source).expect("drop the other file");
    fs::rename(&moved, &source).expect("back at its name");

    let opened = open_private_write(&support, &source).expect("the sealed original");
    let (passive, contender) = witnesses(&opened, &source);
    drop(partial(&support, &part.join("other.part"), b"arrival"));
    SWAP_ON_REOPEN.set(true);
    assert_eq!(
        resume_private_write(&support, opened, &source).err(),
        Some(Untrusted::Unsafe),
        "a different writable file at the reopen"
    );
    assert_eq!((mode(&source), mode(&moved)), ((0o600, 1), (0o400, 1)));
    assert_eq!(fs::read(&source).expect("untouched arrival"), b"arrival");
    assert_eq!(fs::read(&moved).expect("resealed original"), b"bytes");
    contender
        .try_lock()
        .expect("the failed resume released the lock");
    drop((passive, contender));
    fs::remove_file(&source).expect("drop the arrival");
    fs::rename(&moved, &source).expect("restore the resealed original");

    let opened = open_private_write(&support, &source).expect("opens again");
    let mut resumed = resume_private_write(&support, opened, &source).expect("resumes");
    assert_eq!(mode(&source), (0o600, 1));
    resumed.file().seek(io::SeekFrom::End(0)).expect("seek");
    resumed
        .write_all(b"more")
        .expect("the resumed handle writes");
    assert_eq!(
        open_private_write(&support, &source).err(),
        Some(Untrusted::Io),
        "the resumed handle holds the lock"
    );
    drop(resumed);
    assert_eq!(fs::read(&source).expect("bytes"), b"bytesmore");
    let read_only = File::open(&source).expect("a read-only descriptor");
    assert_eq!(
        PartialFile::acquire(read_only)
            .and_then(|file| resume_private_write(&support, file, &source))
            .err(),
        Some(Untrusted::Unsafe),
        "a writable partial must be open for writing"
    );

    drop(held);
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Ok(())
    );
    scratch
        .cleanup()
        .expect("identity-checked cleanup; uncertainty leaves reported residual");
}

#[test]
#[ignore = "requires a commissioned volume fixture: an anchor whose product/part is another mounted volume"]
fn other_volume_native_a_model_folder_on_another_volume_refuses_and_survives() {
    use std::os::unix::fs::MetadataExt as _;
    let support = PathBuf::from(
        std::env::var_os("STORAGE_VOLUME_ANCHOR")
            .expect("an explicitly commissioned volume anchor"),
    );
    let part = support.join("product/part");
    let kept = part.join("kept.part");
    let (root, above) = (
        fs::symlink_metadata(&part).expect("the mount root"),
        fs::symlink_metadata(support.join("product")).expect("the folder above"),
    );
    assert_ne!(root.dev(), above.dev(), "another volume");
    // SAFETY: getuid has no arguments or ownership effects.
    let user = unsafe { libc::getuid() };
    assert_eq!(root.uid(), user, "this user's mount root");
    assert_eq!(mode(&part).0, 0o700, "the mount root passes the mode check");
    assert_eq!(mode(&kept), (0o600, 1));
    for path in [&part, &kept] {
        let file = File::open(path).expect("a mount fixture entry");
        assert_eq!(carries_acl(&file), Ok(false), "only the volume can refuse");
    }
    assert_eq!(
        hold_private_chain(&support, &support.join("product")).map(|held| held.len()),
        Ok(support.components().count() + 1),
        "the folder above the mount is admitted"
    );
    assert_eq!(
        hold_private_chain(&support, &part).err(),
        Some(Untrusted::Unsafe)
    );
    assert_eq!(
        create_private_dir(&support, &part).err(),
        Some(Untrusted::Unsafe)
    );
    assert_eq!(
        open_private_write(&support, &kept).err(),
        Some(Untrusted::Unsafe)
    );
    let opened = File::options()
        .read(true)
        .write(true)
        .open(&kept)
        .expect("a descriptor opened outside the checks");
    assert_eq!(
        PartialFile::acquire(opened)
            .and_then(|file| resume_private_write(&support, file, &kept))
            .err(),
        Some(Untrusted::Unsafe)
    );
    assert_eq!(
        create_private_file(&support, &part.join("model.bin.part")).err(),
        Some(Untrusted::Unsafe)
    );
    assert_eq!(
        remove_private_tree(&support, &support.join("product")),
        Err(Untrusted::Unsafe)
    );
    assert_eq!(fs::read(&kept).expect("kept"), b"kept");
    assert!(absent(&part.join("model.bin.part")));
}
