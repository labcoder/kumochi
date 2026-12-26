//! Each bound case runs in its own child process: a process binds one folder, once.

use std::collections::BTreeMap;
use std::ffi::{CStr, OsString, c_char, c_int};
use std::fs::{self, File};
use std::io;
use std::os::fd::{FromRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use kumochi_protocol::constants::{AUTHORITY_FILE, LEGACY_STORE_FILE, STORE_FILE};
use kumochi_protocol::message::{RunId, ThreadId};
use rusqlite::{Connection, ErrorCode, ffi};

use super::*;
use crate::store::{Cancel, RunEnd, Store, Swap};
use crate::test_support::ran_in_child;

const HERE: &str = "platform::macos::held_store::tests::";

fn child(name: &str) -> bool {
    ran_in_child(&format!("{HERE}{name}"))
}

/// A fresh product folder under a scratch root with no link in its path.
struct Product {
    _scratch: crate::scratch::Scratch,
    root: PathBuf,
    path: PathBuf,
}

impl Product {
    fn new(label: &str) -> Self {
        let scratch = crate::scratch::dir(label);
        let root = scratch.path().canonicalize().expect("a plain scratch path");
        let path = root.join("product");
        fs::create_dir(&path).expect("the product folder");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("private");
        Self {
            _scratch: scratch,
            root,
            path,
        }
    }

    fn store(&self) -> PathBuf {
        self.path.join(STORE_FILE)
    }

    fn names(&self) -> Vec<OsString> {
        crate::store::held_names(&self.store(), &self.path.join(AUTHORITY_FILE))
    }

    fn bind(&self) {
        let held = OwnedFd::from(File::open(&self.path).expect("the product folder"));
        bind(held, &self.path, &self.names()).expect("bound");
    }

    /// Moves the held folder aside, so its name is free; the held folder's new path.
    fn move_aside(&self) -> PathBuf {
        let moved = self.root.join("moved");
        fs::rename(&self.path, &moved).expect("move the held folder aside");
        moved
    }

    /// Moves the held folder aside and makes another profile at its name, with a file at every
    /// store name; the held folder's new path.
    fn swap(&self) -> PathBuf {
        let moved = self.move_aside();
        fs::create_dir(&self.path).expect("another profile at the old name");
        for name in self.names() {
            fs::write(self.path.join(&name), name.as_encoded_bytes()).expect("another's file");
        }
        moved
    }
}

/// Every name in \`folder\` with its bytes.
fn contents(folder: &Path) -> BTreeMap<OsString, Vec<u8>> {
    fs::read_dir(folder)
        .expect("list the folder")
        .map(|entry| {
            let entry = entry.expect("an entry");
            (
                entry.file_name(),
                fs::read(entry.path()).expect("its bytes"),
            )
        })
        .collect()
}

fn identity_of(path: &Path) -> (u64, u64) {
    let metadata = fs::symlink_metadata(path).expect("metadata");
    (metadata.dev(), metadata.ino())
}

fn vfs_name(conn: &Connection) -> String {
    let mut name: *mut c_char = std::ptr::null_mut();
    // SAFETY: the connection's live handle, for one call on this thread.
    let handle = unsafe { conn.handle() };
    // SAFETY: the main database's VFS name, written to a pointer this test owns.
    let code = unsafe {
        ffi::sqlite3_file_control(
            handle,
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_VFSNAME,
            (&raw mut name).cast(),
        )
    };
    assert_eq!(code, ffi::SQLITE_OK, "the VFS name");
    // SAFETY: SQLite wrote a nul-terminated string it allocated.
    let text = unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned();
    // SAFETY: the string SQLite allocated, freed once.
    unsafe { ffi::sqlite3_free(name.cast()) };
    text
}

fn posix() -> *mut ffi::sqlite3_vfs {
    // SAFETY: a nul-terminated name.
    unsafe { ffi::sqlite3_vfs_find(c"unix-posix".as_ptr()) }
}

fn default_vfs() -> *mut ffi::sqlite3_vfs {
    // SAFETY: a null name asks for the default VFS.
    unsafe { ffi::sqlite3_vfs_find(std::ptr::null()) }
}

/// The call the table holds under \`name\`.
fn call(name: &CStr) -> ffi::sqlite3_syscall_ptr {
    // SAFETY: SQLite's registered VFS lives for the process.
    let get = unsafe { (*posix()).xGetSystemCall }.expect("xGetSystemCall");
    // SAFETY: a nul-terminated call name.
    unsafe { get(posix(), name.as_ptr()) }
}

/// Every call in the table, by name.
fn calls() -> Vec<(&'static CStr, ffi::sqlite3_syscall_ptr)> {
    REVIEWED_CALLS
        .iter()
        .map(|&name| (name, call(name)))
        .collect()
}

fn same_calls(
    left: &[(&CStr, ffi::sqlite3_syscall_ptr)],
    right: &[(&CStr, ffi::sqlite3_syscall_ptr)],
) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|((a, x), (b, y))| {
            a == b
                && match (x, y) {
                    (Some(x), Some(y)) => std::ptr::fn_addr_eq(*x, *y),
                    (None, None) => true,
                    _ => false,
                }
        })
}

#[test]
fn a_moved_store_opens_creates_and_syncs_only_in_the_held_folder() {
    if child("a_moved_store_opens_creates_and_syncs_only_in_the_held_folder") {
        return;
    }
    let product = Product::new("held-store-moved");
    product.bind();
    let moved = product.move_aside();
    assert!(
        crate::platform::free_space(&product.path).is_ok_and(|bytes| bytes > 0),
        "the capacity belongs to the held volume even after a rename"
    );
    assert_eq!(
        crate::platform::free_space(&moved).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied,
        "a path custody didn't walk cannot select the volume"
    );
    let store = Store::open(&product.store()).expect("the store opens through the held folder");
    assert!(
        fs::symlink_metadata(&product.path).is_err(),
        "nothing is made at the old name"
    );
    let held = contents(&moved);
    for name in ["history.db", "history.db-wal", "history.db-shm"] {
        assert!(held.contains_key(&OsString::from(name)), "{name} is held");
    }
    assert!(observed(&product.store()), "the hook served the first open");
    let side_vfs = store
        .side()
        .read(|conn| Ok(vfs_name(conn)))
        .expect("a side connection");
    assert_eq!(side_vfs, "unix-posix");
    let plain = Connection::open(product.store()).expect("a default connection");
    assert_eq!(vfs_name(&plain), "unix-posix");
}

#[test]
fn a_swapped_name_leaves_the_other_profile_byte_for_byte() {
    if child("a_swapped_name_leaves_the_other_profile_byte_for_byte") {
        return;
    }
    let product = Product::new("held-store-swapped");
    product.bind();
    drop(Store::open(&product.path.join(LEGACY_STORE_FILE)).expect("an old-named store"));
    let moved = product.swap();
    let other = contents(&product.path);

    let store = Store::open(&product.store()).expect("adopted and migrated in the held folder");
    let old = crate::store::purge_files(&product.store())
        .next()
        .expect("a purge's old store");
    let old = moved.join(old.file_name().expect("a name"));
    fs::write(&old, b"a purge's old store").expect("a leftover");
    store
        .side()
        .read(|conn| Ok(conn.query_row("SELECT 1", [], |row| row.get::<_, i64>(0))?))
        .expect("the reader");
    store.side().checkpoint().expect("the checkpoint helper");
    store.leftovers().remove().expect("the leftovers go");
    drop(Connection::open(product.path.join(AUTHORITY_FILE)).expect("the authority"));
    drop(store);
    let reopened = Store::open_existing(&product.store()).expect("reopened");
    drop(reopened);

    assert_eq!(
        contents(&product.path),
        other,
        "the other profile is unchanged"
    );
    let held = contents(&moved);
    assert!(
        held.contains_key(&OsString::from(STORE_FILE)),
        "adopted here"
    );
    assert!(
        held.contains_key(&OsString::from(AUTHORITY_FILE)),
        "made here"
    );
    assert!(
        !held.contains_key(old.file_name().expect("a name")),
        "the leftover went from the held folder"
    );
}

#[test]
fn a_link_at_a_store_name_is_not_followed() {
    if child("a_link_at_a_store_name_is_not_followed") {
        return;
    }
    let product = Product::new("held-store-link");
    product.bind();
    let outside = product.root.join("outside");
    fs::write(&outside, b"outside").expect("a file outside");
    std::os::unix::fs::symlink(&outside, product.store()).expect("a link at the store's name");
    assert!(
        Connection::open(product.store())
            .and_then(|conn| conn.execute_batch("CREATE TABLE t(x)"))
            .is_err(),
        "SQLite refuses the link"
    );
    let open = call(c"open").expect("the open call");
    // SAFETY: the table's open has the signature of `open_hook`.
    let open = unsafe { std::mem::transmute::<Syscall, OpenCall>(open) };
    let link = CString::new(product.store().into_os_string().into_vec()).expect("a C path");
    // SAFETY: a nul-terminated path, opened for writing as SQLite opens a store.
    let opened = unsafe { open(link.as_ptr(), libc::O_RDWR, 0o600) };
    assert_eq!(
        (opened, io::Error::last_os_error().raw_os_error()),
        (-1, Some(libc::ELOOP)),
        "the hook doesn't follow the link"
    );
    assert_eq!(
        crate::platform::flush_file(&product.store()).map_err(|error| error.raw_os_error()),
        Err(Some(libc::ELOOP)),
        "nor does the flush"
    );
    assert_eq!(fs::read(&outside).expect("outside"), b"outside");
}

#[test]
fn a_path_outside_the_names_refuses_and_makes_nothing() {
    if child("a_path_outside_the_names_refuses_and_makes_nothing") {
        return;
    }
    let product = Product::new("held-store-outside");
    product.bind();
    let strays = [
        product.path.join("other.db"),
        product.root.join(STORE_FILE),
        product.path.join("nested").join(STORE_FILE),
    ];
    for stray in &strays {
        assert!(
            Connection::open(stray)
                .and_then(|conn| conn.execute_batch("CREATE TABLE t(x)"))
                .is_err(),
            "{stray:?} refuses"
        );
        assert!(
            fs::symlink_metadata(stray).is_err(),
            "{stray:?} wasn't made"
        );
        assert_eq!(
            crate::platform::remove_file(stray).map_err(|error| error.kind()),
            Err(io::ErrorKind::PermissionDenied)
        );
    }
    let open = call(c"open").expect("the open call");
    // SAFETY: the table's open has the signature of `open_hook`.
    let open = unsafe { std::mem::transmute::<Syscall, OpenCall>(open) };
    // SAFETY: a nul-terminated path, read-only.
    let random = unsafe { open(c"/dev/urandom".as_ptr(), libc::O_RDONLY, 0) };
    assert!(random >= 0, "SQLite's randomness still opens");
    // SAFETY: the descriptor the call just returned, owned here.
    drop(unsafe { OwnedFd::from_raw_fd(random) });
}

#[test]
fn the_folder_sqlite_syncs_after_a_move_is_the_held_one() {
    if child("the_folder_sqlite_syncs_after_a_move_is_the_held_one") {
        return;
    }
    let product = Product::new("held-store-sync");
    product.bind();
    let moved = product.swap();
    let directory = call(c"openDirectory").expect("the openDirectory call");
    // SAFETY: the table's openDirectory has the signature of `open_directory_hook`.
    let directory = unsafe { std::mem::transmute::<Syscall, DirectoryCall>(directory) };
    for name in [STORE_FILE, "history.db-wal", "history.db-journal"] {
        let file =
            CString::new(product.path.join(name).into_os_string().into_vec()).expect("a C path");
        let mut synced: c_int = -1;
        // SAFETY: a nul-terminated path and a descriptor slot this test owns.
        let code = unsafe { directory(file.as_ptr(), &raw mut synced) };
        assert_eq!(code, ffi::SQLITE_OK, "{name}'s folder opens");
        // SAFETY: the descriptor SQLite would sync and close, owned here.
        let synced = unsafe { File::from_raw_fd(synced) };
        let synced = synced.metadata().expect("the synced folder");
        assert_eq!(
            (synced.dev(), synced.ino()),
            identity_of(&moved),
            "{name}'s folder is the held one"
        );
    }
}

/// A purge's copy, swap and sweep act only in the held folder, after it was moved and another
/// profile made at its name, and the store reopens there. Mutations: the compact step removes the
/// snapshot or flushes the clean copy by pathname, the swap links, checks the WAL or moves by
/// pathname.
#[test]
fn a_held_purge_copies_swaps_and_sweeps_only_in_the_held_folder() {
    if child("a_held_purge_copies_swaps_and_sweeps_only_in_the_held_folder") {
        return;
    }
    let product = Product::new("held-store-purge");
    product.bind();
    let mut store = Store::open(&product.store()).expect("the store");
    let (thread, run) = store.high_water().expect("the high water");
    let (thread, run) = (ThreadId(thread.0 + 1), RunId(run.0 + 1));
    store
        .begin_turn(thread, Some("deleted"), run, "a deleted turn")
        .expect("a turn");
    store
        .end_run(thread, run, &[], RunEnd::Done)
        .expect("ended");
    store.begin_delete(thread).expect("the delete begins");
    store.finish_delete(thread).expect("the delete ends");
    let moved = product.swap();
    // So a flush by pathname finds nothing to open there.
    fs::remove_file(product.path.join(format!("{STORE_FILE}.purge-clean"))).expect("no clean copy");
    let other = contents(&product.path);

    let copied = store
        .owed()
        .expect("owed")
        .expect("a purge is owed")
        .copy(&Arc::new(Cancel::default()))
        .expect("the copy")
        .expect("nothing stopped it");
    assert_eq!(store.swap(&copied).expect("the swap"), Swap::Done);
    store.leftovers().remove().expect("the purge's files go");
    assert!(!store.purge_pending());
    drop(store);
    assert!(
        !Store::open_existing(&product.store())
            .expect("reopened in the held folder")
            .purge_pending()
    );

    assert_eq!(
        contents(&product.path),
        other,
        "the other profile is unchanged"
    );
    let held = contents(&moved);
    assert!(
        held.contains_key(&OsString::from(STORE_FILE)),
        "swapped here"
    );
    assert!(
        held.keys()
            .all(|name| !name.to_string_lossy().contains(".purge-")),
        "{:?}",
        held.keys()
    );
}

const PROBE: &str = "KUMOCHI_HELD_STORE_LOCK_PROBE";

/// A file the hooks served stays locked to another process after the store's own operations ask
/// about it: none of them opens and closes the file, which on macOS drops every lock this process
/// holds on it. Mutation: the held `len` opens the file to read its length.
#[test]
fn a_second_process_stays_locked_out_after_the_held_calls() {
    if let Some(path) = std::env::var_os(PROBE) {
        let conn = Connection::open(PathBuf::from(path)).expect("another process opens");
        conn.busy_timeout(Duration::ZERO).expect("no wait");
        let read = conn.query_row("SELECT count(*) FROM t", [], |row| row.get::<_, i64>(0));
        assert_eq!(
            read.map_err(|error| error.sqlite_error_code()),
            Err(Some(ErrorCode::DatabaseBusy))
        );
        return;
    }
    if child("a_second_process_stays_locked_out_after_the_held_calls") {
        return;
    }
    let product = Product::new("held-store-lock");
    product.bind();
    let store = product.store();
    let conn = Connection::open(&store).expect("opened through the hook");
    conn.execute_batch(
        "PRAGMA locking_mode = EXCLUSIVE; CREATE TABLE t(x); BEGIN EXCLUSIVE; COMMIT;",
    )
    .expect("the exclusive lock");
    assert!(observed(&store), "the hook served the open");
    assert!(entry_is_file(&store).expect("a file"));
    assert_eq!(len(&store).expect("its length"), 8192);
    assert!(!crate::platform::missing(&store));
    confirm_file(&store).expect("the folder syncs");
    assert!(locked_out(&store), "another process reads SQLITE_BUSY");
    drop(conn);
}

/// Runs the lock test's probe on `path` in another process; true once it read `SQLITE_BUSY`.
#[expect(
    clippy::disallowed_methods,
    reason = "the probe is spawned under the shared spawn lock"
)]
fn locked_out(path: &Path) -> bool {
    let spawn = crate::platform::spawn_lock();
    let probe = Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            &format!("{HERE}a_second_process_stays_locked_out_after_the_held_calls"),
        ])
        .env(PROBE, path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the probe");
    drop(spawn);
    let output = probe.wait_with_output().expect("the probe's output");
    output.status.success()
        && String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed")
}

/// Sorts more than a sort keeps in memory, so it spills to a temp file unless the temp store is
/// in memory; the number of rows.
fn spilling_sort(conn: &Connection) -> rusqlite::Result<usize> {
    let mut sort = conn.prepare(
        "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n LIMIT 100000)
         SELECT randomblob(64) FROM n ORDER BY 1",
    )?;
    let rows = sort.query_map([], |_| Ok(()))?;
    rows.collect::<rusqlite::Result<Vec<()>>>()
        .map(|rows| rows.len())
}

/// A temp file refuses under the hold, so a statement that spills works only on a connection with
/// the memory temp store, which every store connection sets. Mutation: the `open`, `stat` and
/// `access` hooks pass a temp path outside the names through.
#[test]
fn a_spill_refuses_a_temp_file_and_works_in_memory() {
    if child("a_spill_refuses_a_temp_file_and_works_in_memory") {
        return;
    }
    let product = Product::new("held-store-spill");
    product.bind();
    let store = Store::open(&product.store()).expect("the store");
    let conn = Connection::open(product.store()).expect("a default connection");
    assert_eq!(
        spilling_sort(&conn).map_err(|error| error.sqlite_error_code()),
        Err(Some(ErrorCode::SystemIoFailure)),
        "no temp file is made"
    );
    conn.execute_batch("PRAGMA temp_store = MEMORY;")
        .expect("the memory temp store");
    assert_eq!(spilling_sort(&conn).expect("sorted in memory"), 100_000);
    assert_eq!(
        store
            .side()
            .read(|conn| Ok(spilling_sort(conn)?))
            .expect("the store's reader sorts"),
        100_000
    );
}

#[test]
fn every_failed_install_puts_the_prior_calls_and_default_back() {
    if child("every_failed_install_puts_the_prior_calls_and_default_back") {
        return;
    }
    let product = Product::new("held-store-install");
    let prior = (calls(), default_vfs());
    let faults = [
        (Step::Version, BindError::Unreviewed),
        (Step::Table, BindError::Unreviewed),
        (Step::Set(4), BindError::Install),
        (Step::ReadBack(4), BindError::Install),
        (Step::Default, BindError::Install),
    ];
    for (step, refused) in faults {
        let held = OwnedFd::from(File::open(&product.path).expect("the product folder"));
        assert_eq!(
            bind_with(held, &product.path, &product.names(), |at| at == step),
            Err(refused),
            "{step:?}"
        );
        assert!(same_calls(&calls(), &prior.0), "{step:?}: the prior calls");
        assert_eq!(default_vfs(), prior.1, "{step:?}: the prior default VFS");
        assert!(!bound(), "{step:?}: nothing is bound");
    }
    product.bind();
    assert_eq!(
        default_vfs(),
        posix(),
        "unix-posix is the default once bound"
    );
    assert!(!same_calls(&calls(), &prior.0), "the hooks are in");
    let other = Product::new("held-store-other");
    let held = OwnedFd::from(File::open(&other.path).expect("another folder"));
    assert_eq!(
        bind(held, &other.path, &other.names()),
        Err(BindError::Bound),
        "one bound folder per process"
    );
    product.bind();
}

#[test]
fn the_first_open_observation_refuses_a_bypassed_hook() {
    if child("the_first_open_observation_refuses_a_bypassed_hook") {
        return;
    }
    let product = Product::new("held-store-bypass");
    product.bind();
    unhook_open();
    drop(Store::open(&product.store()).expect("opened by pathname"));
    assert!(
        product.store().exists(),
        "the store was opened, around the hook"
    );
    assert!(
        !observed(&product.store()),
        "an open around the hook refuses"
    );
}
