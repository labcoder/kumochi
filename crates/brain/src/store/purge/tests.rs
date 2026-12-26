#![cfg(target_os = "macos")]

use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use kumochi_protocol::constants::STORE_FILE;
use kumochi_protocol::message::{RunId, ThreadId};
use tokio::time::timeout;

use super::{CLEAN, Cancel, Swap, sidecar, snapshot};
use crate::platform;
use crate::platform::SessionLock;
use crate::runtime::{Schedule, StoreThread};
use crate::startup::custody::SessionCustody;
use crate::store::{Pages, Pause, Pauses, Point, RunEnd, Store, StoreError};
use crate::test_support::Scratch;

const PATIENCE: Duration = Duration::from_secs(15);
const STOPPED: i32 = 91;
const STAGE: &str = "KUMOCHI_TEST_PURGE_STOP";

fn profile(support: &Path) -> Arc<SessionLock> {
    let custody = SessionCustody::bootstrap_at(support).expect("a private profile");
    let profile = custody.lend_fixture().unwrap();
    let names = crate::store::held_names(
        &profile.data_dir().join(STORE_FILE),
        profile.authority_path(),
    );
    assert!(profile.custody().unwrap().hold_store(&names));
    profile
}

fn deleted(profile: &SessionLock) -> Store {
    let mut store = Store::open(&profile.data_dir().join(STORE_FILE)).unwrap();
    store.recover().unwrap();
    let main = store.main_thread().unwrap();
    for (id, title, text) in [
        (main, None, "clearedmarker"),
        (ThreadId(2), Some("task"), "deletedmarker"),
        (ThreadId(3), Some("kept"), "retainedmarker"),
    ] {
        store.begin_turn(id, title, RunId(id.0), text).unwrap();
        store.end_run(id, RunId(id.0), &[], RunEnd::Done).unwrap();
    }
    store.clear_main(main).unwrap();
    store.begin_delete(ThreadId(2)).unwrap();
    store.finish_delete(ThreadId(2)).unwrap();
    store
}

#[test]
#[ignore = "private child; run cargo test -p kumochi-brain every_interrupted_purge_reopens_and_finishes"]
fn interrupted() {
    let Ok(stage) = std::env::var(STAGE) else {
        return;
    };
    let support = std::env::current_dir().unwrap();
    assert_eq!(fs::read_dir(&support).unwrap().count(), 0);
    let profile = profile(&support);
    let mut store = deleted(&profile);
    let stop = |step| {
        if stage == step {
            std::process::exit(STOPPED);
        }
    };
    stop("committed");
    let cancel = Arc::new(Cancel::default());
    if stage == "snapshot" {
        assert!(snapshot(store.path(), &cancel).unwrap());
        std::process::exit(STOPPED);
    }
    let copy = store
        .owed()
        .unwrap()
        .unwrap()
        .copy(&cancel)
        .unwrap()
        .unwrap();
    stop("compacted");
    let result = store.swap_with(&copy, |db, old| {
        platform::link_file(db, old)?;
        stop("linked");
        if stage == "renamed" {
            platform::replace_file(&sidecar(db, CLEAN), db)?;
            std::process::exit(STOPPED);
        }
        Ok(())
    });
    assert_eq!(result.unwrap(), Swap::Done);
    store.leftovers().remove().unwrap();
    stop("removed");
    panic!("unknown stop");
}

#[expect(
    clippy::disallowed_methods,
    reason = "isolated test child under the spawn lock"
)]
fn stop_child(support: &Path, stage: &str) {
    let mut child = {
        let _lock = platform::spawn_lock();
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored", "store::purge::tests::interrupted"])
            .current_dir(support)
            .env_clear()
            .env(STAGE, stage)
            .spawn()
            .unwrap()
    };
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(exit) = child.try_wait().unwrap() {
            assert_eq!(exit.code(), Some(STOPPED), "{stage}");
            return;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("stop deadline at {stage}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn contains(folder: &Path, marker: &str) -> bool {
    fs::read_dir(folder).unwrap().any(|entry| {
        let entry = entry.unwrap();
        entry
            .file_name()
            .as_encoded_bytes()
            .starts_with(STORE_FILE.as_bytes())
            && fs::read(entry.path())
                .unwrap()
                .windows(marker.len())
                .any(|w| w == marker.as_bytes())
    })
}

fn assert_clean(folder: &Path, stage: &str) {
    assert!(!contains(folder, "clearedmarker"), "{stage}");
    assert!(!contains(folder, "deletedmarker"), "{stage}");
    assert!(contains(folder, "retainedmarker"), "{stage}");
}

#[tokio::test]
async fn every_interrupted_purge_reopens_and_finishes() {
    for (case, stage) in [
        "committed",
        "snapshot",
        "compacted",
        "linked",
        "renamed",
        "removed",
    ]
    .into_iter()
    .enumerate()
    {
        if crate::test_support::ran_case_in_child(
            "store::purge::tests::every_interrupted_purge_reopens_and_finishes",
            case,
        ) {
            continue;
        }
        let scratch = Scratch::trusted("purge-recovery");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(scratch.dir())
            .unwrap();
        stop_child(scratch.dir(), stage);
        let profile = profile(scratch.dir());
        let db = profile.data_dir().join(STORE_FILE);
        if stage == "committed" {
            assert!(contains(profile.data_dir(), "clearedmarker"));
            assert!(contains(profile.data_dir(), "deletedmarker"));
        } else if stage == "renamed" {
            platform::FAIL_PURGE_SYNC.store(1, Ordering::Relaxed);
            assert!(matches!(
                Store::open_existing(&db),
                Err(StoreError::Purge(_))
            ));
            assert!(super::old(&db).exists());
        } else if stage == "removed" {
            assert!(
                sidecar(&db, "-wal").exists(),
                "the child never closed SQLite"
            );
            assert_clean(profile.data_dir(), stage);
        }
        let mut store = Store::open_existing(&db).unwrap();
        store.recover().unwrap();
        assert_eq!(
            store.purge_pending(),
            !matches!(stage, "renamed" | "removed"),
            "{stage}"
        );
        assert_eq!(
            store.leftovers().exist(),
            !matches!(stage, "committed" | "removed"),
            "{stage}"
        );
        assert_eq!(
            store.pages().search_ids("retainedmarker").unwrap(),
            [ThreadId(3)]
        );
        let (heard, attempts) = mpsc::channel();
        let (acks, _) = tokio::sync::mpsc::unbounded_channel();
        let schedule = Schedule {
            attempts: Some(heard),
            ..Schedule::default()
        };
        let thread = StoreThread::spawn(store, Arc::clone(&profile), acks, schedule).unwrap();
        if stage != "removed" {
            attempts.recv_timeout(PATIENCE).expect("restart settles");
        }
        assert!(!*thread.history_cleanup().borrow(), "{stage}");
        timeout(PATIENCE, thread.close()).await.unwrap().unwrap();
        assert_clean(profile.data_dir(), stage);
        let store = Store::open_existing(&db).unwrap();
        assert!(
            !store.purge_pending() && !store.leftovers().exist(),
            "{stage}"
        );
        assert_eq!(
            store.pages().search_ids("retainedmarker").unwrap(),
            [ThreadId(3)]
        );
    }
}

#[derive(Clone, Copy, Debug)]
enum Fault {
    MovedBeforeSwap,
    BeforeRenameSync,
    PublicationSync,
    RemovalSync,
}

#[tokio::test]
async fn a_moved_folder_or_failed_barrier_keeps_the_warning_until_retry() {
    const TEST: &str =
        "store::purge::tests::a_moved_folder_or_failed_barrier_keeps_the_warning_until_retry";
    for (case, fault) in [
        Fault::MovedBeforeSwap,
        Fault::BeforeRenameSync,
        Fault::PublicationSync,
        Fault::RemovalSync,
    ]
    .into_iter()
    .enumerate()
    {
        if !crate::test_support::ran_case_in_child(TEST, case) {
            retry(fault).await;
        }
    }
}

async fn retry(fault: Fault) {
    let scratch = Scratch::trusted("held-purge-retry");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(scratch.dir())
        .unwrap();
    let profile = profile(scratch.dir());
    let store = deleted(&profile);
    let side = store.side();
    let root = profile.data_dir();
    let original = fs::metadata(store.path()).unwrap().ino();
    let old = sidecar(store.path(), super::OLD);
    let moved = scratch.dir().join("moved");
    let (heard, attempts) = mpsc::channel();
    let (reached, copying) = mpsc::channel();
    let (resume, release) = mpsc::channel();
    let schedule = Schedule {
        first_retry: if matches!(fault, Fault::PublicationSync) {
            Schedule::default().first_retry
        } else {
            Duration::from_secs(1)
        },
        attempts: Some(heard),
        pauses: matches!(fault, Fault::MovedBeforeSwap).then_some(Pauses {
            at: Mutex::new(vec![Pause {
                at: Point::Clean,
                reached,
                release,
            }]),
            waiting: None,
        }),
        ..Schedule::default()
    };
    let fail_at = match fault {
        Fault::MovedBeforeSwap => 0,
        Fault::BeforeRenameSync => 1,
        Fault::PublicationSync => 2,
        Fault::RemovalSync => 3,
    };
    platform::FAIL_PURGE_SYNC.store(fail_at, Ordering::Relaxed);
    let (acks, _) = tokio::sync::mpsc::unbounded_channel();
    let thread = StoreThread::spawn(store, Arc::clone(&profile), acks, schedule).unwrap();
    let mut pending = thread.history_cleanup();
    if matches!(fault, Fault::MovedBeforeSwap) {
        copying.recv_timeout(PATIENCE).unwrap();
        fs::rename(root, &moved).unwrap();
        fs::create_dir(root).unwrap();
        fs::write(root.join(STORE_FILE), b"another profile").unwrap();
        resume.send(()).unwrap();
    }
    attempts.recv_timeout(PATIENCE).expect("first attempt");
    assert!(*pending.borrow(), "{fault:?}");
    match fault {
        Fault::MovedBeforeSwap => {
            assert_eq!(
                fs::metadata(moved.join(STORE_FILE)).unwrap().ino(),
                original
            );
            assert_eq!(fs::read(root.join(STORE_FILE)).unwrap(), b"another profile");
            fs::remove_file(root.join(STORE_FILE)).unwrap();
            fs::remove_dir(root).unwrap();
            fs::rename(&moved, root).unwrap();
        }
        Fault::BeforeRenameSync => {
            assert_eq!(fs::metadata(root.join(STORE_FILE)).unwrap().ino(), original);
            assert!(!old.exists());
        }
        Fault::PublicationSync | Fault::RemovalSync => {
            assert_ne!(fs::metadata(root.join(STORE_FILE)).unwrap().ino(), original);
            assert_eq!(old.exists(), matches!(fault, Fault::PublicationSync));
            if matches!(fault, Fault::PublicationSync) {
                assert!(matches!(side.read(|_| Ok(())), Err(StoreError::Closed)));
            }
        }
    }
    drop(
        timeout(PATIENCE, pending.wait_for(|owed| !*owed))
            .await
            .unwrap()
            .unwrap(),
    );
    assert!(!old.exists());
    assert_eq!(
        side.read(|conn| Pages(conn).search_ids("retainedmarker"))
            .expect("reads resume without a write"),
        [ThreadId(3)]
    );
    drop(side);
    timeout(PATIENCE, thread.close()).await.unwrap().unwrap();
    assert_clean(root, "retry");
}
