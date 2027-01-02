use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kumochi_protocol::constants::{CLAUDE_CODE_DELETING, CLAUDE_CODE_DIR, CLAUDE_CODE_LOCK};
use kumochi_storage::with_sync_root;

use super::{
    Call, Failure, Host, LaunchData, Outcome, Run, Work, Worker, owned_folders, supervisor,
};
use crate::platform::claude::FakeKeychain;
use crate::platform::{
    FoldersFor, Stdio, Untrusted, UserFolders, claude, native_workers, owner_only_dir,
};
use crate::test_support::Scratch;

pub(crate) fn host(base: &Scratch, runtime: &tokio::runtime::Runtime) -> Host {
    let _entered = runtime.enter();
    let mut host = native_workers::mac_host(
        base.dir(),
        claude::Parent::Fixture(Arc::new(true.into())),
        Arc::new(AtomicBool::new(true)),
    )
    .expect("stand-in host");
    host.find = Box::new(|| panic!("no discovery"));
    // A keychain and a home of the test's own: the lane asks the one for its sign-in's entries
    // and looks under the other for each launch's log.
    host.keychain = Some(Arc::<Mutex<FakeKeychain>>::default());
    let home = base.dir().join("home");
    host.user_folders = Box::new(move |_| Ok(Some(UserFolders::Home(home.clone()))));
    host
}

/// The brain's own host tells a launch of the account's home, from the user database.
#[test]
fn the_brains_host_tells_every_launch_of_the_accounts_home() {
    let base = Scratch::trusted("claude-account-home");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let host = native_workers::mac_host(
        base.dir(),
        claude::Parent::Fixture(Arc::new(true.into())),
        Arc::new(AtomicBool::new(true)),
    )
    .unwrap();
    for launch in [FoldersFor::SignIn, FoldersFor::Other] {
        assert_eq!(
            (host.user_folders)(launch).ok().flatten(),
            kumochi_storage::account_home().ok().map(UserFolders::Home)
        );
    }
}

fn worker(base: &Scratch, runtime: &tokio::runtime::Runtime) -> Worker {
    Worker {
        host: host(base, runtime),
        guard: None,
        stuck: false,
        found: None,
        current: Arc::new(AtomicU64::new(0)),
        closing: Arc::new(AtomicBool::new(false)),
    }
}

fn fixture() -> LaunchData {
    LaunchData {
        args: claude::ROOT.map(Into::into).into(),
        env: vec![("FIXTURE".into(), "one=two".into())],
    }
}

#[test]
fn a_spawn_lock_timeout_is_retryable_not_a_stuck_lane() {
    let base = Scratch::trusted("claude-start-budget");
    owner_only_dir(base.dir()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = worker(&base, &runtime);
    worker.guard = Some(Arc::new(claude::lock(&base.dir().join("lock")).unwrap()));
    let data = fixture();
    let call = Call {
        generation: 0,
        run: Run::new,
        stdio: Stdio::Piped,
        cap: 0,
        deadline: Duration::from_millis(50),
        recheck: None,
    };
    let busy = crate::platform::spawn_lock();
    let exe = claude::Executable::fixture();
    assert_eq!(
        worker.run_call(&exe, base.dir(), &data, call),
        Err(Failure::Deadline)
    );
    assert!(!worker.stuck);
    drop(busy);
    fs::write(base.dir().join("stay"), []).unwrap();
    let retry = Call {
        deadline: Duration::from_secs(2),
        ..call
    };
    assert_eq!(worker.run_call(&exe, base.dir(), &data, retry), Ok(None));
    assert!(base.dir().join("entered").exists());
}

#[test]
fn a_missing_program_leaves_the_lane_open_for_retry() {
    let base = Scratch::trusted("claude-missing");
    owner_only_dir(base.dir()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = worker(&base, &runtime);
    worker.guard = Some(Arc::new(claude::lock(&base.dir().join("lock")).unwrap()));
    let data = fixture();
    let call = Call {
        generation: 0,
        run: Run::new,
        stdio: Stdio::Piped,
        cap: super::VERSION_CAP,
        deadline: super::DEADLINE,
        recheck: None,
    };
    let missing = base.dir().join("missing-cli");
    fs::write(&missing, []).unwrap();
    let exe = claude::Executable::fixture_at(&missing);
    assert_eq!(
        worker.run_call(&exe, base.dir(), &data, call),
        Err(Failure::Spawn)
    );
    assert!(!worker.stuck);
    fs::remove_file(missing).unwrap();
    let exe = claude::Executable::fixture();
    fs::write(base.dir().join("stay"), []).unwrap();
    fs::write(base.dir().join("release"), []).unwrap();
    assert!(matches!(
        worker.run_call(&exe, base.dir(), &data, call),
        Ok(Some((0, _)))
    ));
}

#[test]
fn a_replaced_cli_refuses_the_call_until_a_fresh_look() {
    let base = Scratch::trusted("claude-swapped");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    worker.guard = Some(Arc::new(claude::lock(&base.dir().join("lock")).unwrap()));
    let file = base.dir().join("candidate");
    fs::copy(&worker.host.brain_exe, &file).unwrap();
    let exe = claude::Executable::fixture_at(&file);
    fs::rename(&file, base.dir().join("old")).unwrap();
    fs::copy(&worker.host.brain_exe, &file).unwrap();
    let call = Call {
        generation: 0,
        run: Run::new,
        stdio: Stdio::Piped,
        cap: super::VERSION_CAP,
        deadline: super::DEADLINE,
        recheck: None,
    };
    assert_eq!(
        worker.run_call(&exe, base.dir(), &fixture(), call),
        Err(Failure::Changed)
    );
    assert!(!worker.stuck);
    assert!(!base.dir().join("entered").exists());
}

#[test]
fn a_superseded_call_and_shutdown_interrupt_the_account_lock_wait() {
    let base = Scratch::trusted("claude-withdraw");
    owner_only_dir(base.dir()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _held = claude::lock(&base.dir().join(CLAUDE_CODE_LOCK)).unwrap();
    for closing in [false, true] {
        let mut worker = worker(&base, &runtime);
        let current = Arc::clone(&worker.current);
        let shutdown = Arc::clone(&worker.closing);
        let began = Instant::now();
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                if closing {
                    shutdown.store(true, Ordering::Release);
                } else {
                    current.store(1, Ordering::Release);
                }
            });
            worker.run(0, Work::Version, None)
        });
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "waited {:?}",
            began.elapsed()
        );
        assert_eq!(result, Err(Failure::Refused));
    }
}

#[test]
fn a_revoked_question_stops_waiting_for_the_account_lock() {
    let base = Scratch::trusted("claude-withdraw-question");
    owner_only_dir(base.dir()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _held = claude::lock(&base.dir().join(CLAUDE_CODE_LOCK)).unwrap();
    let mut worker = worker(&base, &runtime);
    let (start, mut launch) =
        supervisor::admit(supervisor::tests::question(super::DEADLINE)).unwrap();
    let began = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| worker.launch(start));
        std::thread::sleep(Duration::from_millis(100));
        launch.lease().revoke();
    });
    assert!(
        began.elapsed() < Duration::from_secs(2),
        "waited {:?}",
        began.elapsed()
    );
    assert!(matches!(
        runtime.block_on(launch.started()),
        Some(Err(supervisor::LaunchFailed::Revoked))
    ));
    assert_eq!(runtime.block_on(launch.end()), supervisor::Teardown::Done);
}

#[test]
fn stop_ends_the_stand_in_and_the_run_holds_the_lock_through_retirement() {
    let base = Scratch::trusted("claude-stop");
    owner_only_dir(base.dir()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let host = host(&base, &runtime);
    let lock = base.dir().join("lock");
    fs::write(base.dir().join("stay"), []).unwrap();
    let mut run = Run::new(Arc::new(claude::lock(&lock).unwrap())).unwrap();
    let data = fixture();
    let by = Instant::now() + Duration::from_secs(10);
    let left = || by.checked_duration_since(Instant::now());
    let _pipes = run
        .start(
            &host.parent,
            &data.launch(&claude::Executable::fixture(), base.dir(), Stdio::Piped),
            &left,
        )
        .unwrap();
    while !base.dir().join("entered").exists() {
        assert!(left().is_some());
        assert!(!run.exits_within(super::POLL).unwrap());
    }
    run.end(host.terminate, super::PIPE_GRACE).unwrap();
    assert!(run.exits_within(Duration::ZERO).unwrap());
    assert!(claude::lock(&lock).is_none());
    drop(run);
    claude::wait_for(|| claude::lock(&lock).is_some());
}

#[test]
fn a_sync_root_blocks_starts_but_not_disconnect_or_its_retry() {
    let base = Scratch::trusted("claude-sync");
    let parent = owner_only_dir(base.dir()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = Worker {
        host: host(&base, &runtime),
        guard: None,
        stuck: false,
        found: None,
        current: Arc::new(AtomicU64::new(0)),
        closing: Arc::new(AtomicBool::new(false)),
    };
    let config = worker.preflight().unwrap().paths.config;
    with_sync_root(&fs::File::open(config).unwrap(), || {
        assert_eq!(worker.preflight().err(), Some(Failure::Folders));
    });
    let root = base.dir().join(CLAUDE_CODE_DIR);
    let marker = base.dir().join(CLAUDE_CODE_DELETING);
    with_sync_root(&parent, || {
        assert_eq!(worker.preflight().err(), Some(Failure::Spawn));
        assert_eq!(worker.run(0, Work::Disconnect, None), Ok(Outcome::Removed));
        assert!(!root.exists() && !marker.exists());
        owner_only_dir(&root).unwrap();
        crate::platform::mark(&marker).unwrap();
        assert_eq!(worker.run(0, Work::Cleanup, None), Ok(Outcome::Removed));
        assert!(!root.exists() && !marker.exists());
    });
}

#[test]
fn a_missing_profile_is_not_a_refusal_of_its_claude_folder() {
    let base = Scratch::trusted("claude-no-profile");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = worker(&base, &runtime);
    worker.host.base.push("missing");
    assert_eq!(worker.run(0, Work::Version, None), Err(Failure::Spawn));
}

#[test]
fn a_profile_lost_after_settle_is_not_a_claude_folder_refusal() {
    let base = Scratch::trusted("claude-moved-profile");
    owner_only_dir(base.dir()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = worker(&base, &runtime);
    worker.host.base.push("profile");
    owner_only_dir(&worker.host.base).unwrap();
    worker.settle(|_| Ok(())).unwrap();
    fs::rename(&worker.host.base, base.dir().join("moved")).unwrap();
    assert_eq!(worker.preflight().err(), Some(Failure::Spawn));
    for work in [Work::Cleanup, Work::Disconnect] {
        assert_eq!(worker.run(0, work, None), Err(Failure::Spawn), "{work:?}");
    }
    assert!(!worker.host.base.exists());
}

fn found(base: &Scratch, runtime: &tokio::runtime::Runtime) -> Worker {
    owner_only_dir(base.dir()).expect("a trusted profile");
    let mut worker = worker(base, runtime);
    worker.found = Some((
        super::Program {
            exe: claude::Executable::fixture(),
            prefix: Vec::new(),
        },
        super::TEST_VERSION,
    ));
    worker
}

const SIGN_IN: [&str; 4] = [
    "--exact",
    "engines::claude_code::lane::macos_tests::sign_in_entry",
    "--ignored",
    "--test-threads=1",
];

/// Stands in for `claude auth login`. It leaves `signed-in` in its config folder only when the
/// lane gave it what a sign-in needs; its exit can't say, since any exit ends a sign-in.
#[test]
#[ignore = "subprocess entry: stands in for `claude auth login` under the lane"]
fn sign_in_entry() {
    use std::io::{Read as _, Write as _};

    let mut args = std::env::args_os().skip(1);
    if !args.by_ref().take(SIGN_IN.len()).eq(SIGN_IN) || !args.eq(["auth", "login"]) {
        return;
    }
    let path = |name| std::env::var_os(name).map(std::path::PathBuf::from);
    let config = path("CLAUDE_CONFIG_DIR").unwrap();
    let root = config.parent().unwrap();
    assert_eq!(path("HOME"), root.parent().map(|base| base.join("home")));
    assert_eq!(path("TMPDIR").unwrap(), root.join("tmp"));
    assert_eq!(path("XDG_CONFIG_HOME").unwrap(), root.join("appdata"));
    assert_eq!(path("XDG_CACHE_HOME").unwrap(), root.join("local"));
    assert_eq!(
        path("PATH").unwrap().as_os_str(),
        "/usr/bin:/bin:/usr/sbin:/sbin"
    );
    assert_eq!(path("USERPROFILE"), None);
    assert_eq!(path("CARGO_MANIFEST_DIR"), None, "nothing is inherited");
    let work = std::env::current_dir().unwrap().canonicalize().unwrap();
    assert_eq!(work, root.join("work").canonicalize().unwrap());
    // Input is closed, so a sign-in that asks for a pasted code reads its end, not a wait.
    assert_eq!(std::io::stdin().read_to_end(&mut Vec::new()).unwrap(), 0);
    // More than any cap, as a link and a prompt would be: the lane reads it and fails nothing.
    let printed = vec![b'-'; super::STDERR_CAP + 1];
    std::io::stdout().write_all(&printed).unwrap();
    std::io::stderr().write_all(&printed).unwrap();
    fs::write(config.join("signed-in"), []).unwrap();
}

/// Before this, a Mac sign-in stopped at the Windows-only user folders and never reached the
/// guard.
#[test]
fn a_sign_in_runs_in_the_guard_with_the_home_its_told_and_its_input_closed() {
    assert!(
        std::env::var_os("CARGO_MANIFEST_DIR").is_some(),
        "cargo gives the test process a variable to look for"
    );
    let base = Scratch::trusted("claude-sign-in");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    worker.found = Some((
        super::Program {
            exe: claude::Executable::fixture(),
            prefix: SIGN_IN.map(Into::into).into(),
        },
        super::TEST_VERSION,
    ));
    assert_eq!(worker.run(0, Work::Login, None), Ok(Outcome::LoginEnded));
    assert!(!worker.stuck);
    let config = base.dir().join(CLAUDE_CODE_DIR).join("config");
    assert!(config.join("signed-in").exists());
}

/// A sign-in whose folders couldn't be read started nothing, yet it counted as one that ended:
/// the Status after it put the row back to signed out, with no word of the failure.
#[test]
fn a_sign_in_whose_folders_cant_be_read_fails_and_is_not_one_that_ended() {
    let base = Scratch::trusted("claude-sign-in-no-folders");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    worker.host.user_folders = Box::new(|_| Err(std::io::ErrorKind::NotFound.into()));
    assert_eq!(worker.run(0, Work::Login, None), Err(Failure::Spawn));
    assert!(!worker.stuck);
}

#[test]
fn disabled_leaves_unmarked_launches_alone_and_only_finishes_an_owed_deletion() {
    let base = Scratch::trusted("claude-disabled");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    let root = base.dir().join(CLAUDE_CODE_DIR);
    let engine = root.join(super::ENGINE_DIR);
    let left = engine.join("left");
    for path in [&root, &engine, &left] {
        owner_only_dir(path).unwrap();
    }
    let marker = base.dir().join(CLAUDE_CODE_DELETING);
    let lock = base.dir().join(CLAUDE_CODE_LOCK);
    assert_eq!(worker.run(0, Work::Cleanup, None), Ok(Outcome::Removed));
    assert!(left.exists());
    assert!(!lock.exists());
    crate::platform::mark(&marker).unwrap();
    worker.host.vault_held.store(false, Ordering::Release);
    assert_eq!(worker.run(0, Work::Cleanup, None), Err(Failure::Busy));
    assert!(left.exists() && marker.exists() && !lock.exists());
    worker.host.vault_held.store(true, Ordering::Release);
    assert_eq!(worker.run(0, Work::Cleanup, None), Ok(Outcome::Removed));
    assert!(!root.exists() && !marker.exists() && lock.exists());
}

#[test]
fn ordinary_discovery_sweeps_but_a_lost_vault_cannot_mark_or_remove_under_a_prior_lock() {
    let base = Scratch::trusted("claude-vault-lost");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    let root = base.dir().join(CLAUDE_CODE_DIR);
    let engine = root.join(super::ENGINE_DIR);
    let left = engine.join("left");
    for path in [&root, &engine, &left] {
        owner_only_dir(path).unwrap();
    }
    worker.host.find = Box::new(|| Err(super::FindError::NotFound));
    assert_eq!(
        worker.run(0, Work::Version, None),
        Err(Failure::Find(super::FindError::NotFound))
    );
    assert!(!left.exists());
    worker.host.vault_held.store(false, Ordering::Release);
    assert_eq!(worker.run(0, Work::Disconnect, None), Err(Failure::Busy));
    assert!(root.exists() && !base.dir().join(CLAUDE_CODE_DELETING).exists());
}

#[test]
fn a_lost_held_profile_refuses_even_a_trusted_replacement_at_the_same_name() {
    let base = Scratch::trusted("claude-replaced-root");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    let (start, mut launch) =
        supervisor::admit(supervisor::tests::question(super::DEADLINE)).unwrap();
    let ready = worker.ready(&start).unwrap();
    worker.host.parent = claude::Parent::Fixture(Arc::default());
    let marker = base.dir().join(CLAUDE_CODE_DELETING);
    assert_eq!(worker.run(0, Work::Cleanup, None), Err(Failure::Spawn));
    crate::platform::mark(&marker).unwrap();
    let root = base.dir().join(CLAUDE_CODE_DIR);
    assert_eq!(worker.run(0, Work::Cleanup, None), Err(Failure::Spawn));
    supervisor::run(start, Ok(ready), &worker.host, &worker.closing);
    assert_eq!(
        runtime.block_on(launch.started()).unwrap().err(),
        Some(supervisor::LaunchFailed::Lane(Failure::Spawn))
    );
    assert_eq!(runtime.block_on(launch.end()), supervisor::Teardown::Done);
    assert!(root.exists() && marker.exists() && !root.join(super::ENGINE_DIR).exists());
}

/// Custody lost while leftovers are swept stops at the next entry: nothing more is deleted under
/// a folder that may no longer be Kumochi's. Mutation: check once before the sweep, not per entry.
#[test]
fn custody_lost_during_the_sweep_leaves_the_entries_not_yet_deleted() {
    let base = Scratch::trusted("claude-sweep-custody");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    let intact = Arc::new(AtomicBool::new(true));
    worker.host.parent = claude::Parent::Fixture(Arc::clone(&intact));
    let root = base.dir().join(CLAUDE_CODE_DIR);
    let engine = root.join(super::ENGINE_DIR);
    let left = [engine.join("one"), engine.join("two")];
    for path in [&root, &engine, &left[0], &left[1]] {
        owner_only_dir(path).unwrap();
    }
    // Whichever leftover the sweep reaches first takes custody away as its deletion starts.
    for path in &left {
        let intact = Arc::clone(&intact);
        crate::platform::pause_after_check(
            path.clone(),
            Box::new(move || intact.store(false, Ordering::Release)),
        );
    }
    worker.host.find = Box::new(|| Err(super::FindError::NotFound));
    assert_eq!(worker.run(0, Work::Version, None), Err(Failure::Spawn));
    assert_eq!(left.iter().filter(|path| path.exists()).count(), 1);
}

/// A launch's folder is deleted at its teardown only while custody holds: lost by then, the
/// folder stays for a later sweep. Mutation: drop the check before the deletion.
#[test]
fn custody_lost_by_the_teardown_leaves_the_launch_folder() {
    use kumochi_protocol::constants::ENGINE_DIR;

    for lost in [false, true] {
        let base = Scratch::trusted("claude-teardown-custody");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .unwrap();
        let mut worker = found(&base, &runtime);
        let intact = Arc::new(AtomicBool::new(true));
        worker.host.parent = claude::Parent::Fixture(Arc::clone(&intact));
        let (mut start, launch) =
            supervisor::admit(supervisor::tests::question(super::DEADLINE)).unwrap();
        let (made, folder) = supervisor::tests::barrier();
        let (ending, teardown) = supervisor::tests::barrier();
        start.hooks.folder = Some(made);
        start.hooks.terminate = Some(ending);
        let dir = base
            .dir()
            .join(CLAUDE_CODE_DIR)
            .join(ENGINE_DIR)
            .join(launch.id().hex());
        std::thread::scope(|scope| {
            scope.spawn(|| worker.launch(start));
            assert!(folder.reached_within(super::DEADLINE));
            // The launch stops at its bridge config, so its teardown has only the folder to end.
            fs::create_dir(dir.join("work/mcp.json")).unwrap();
            folder.release();
            assert!(teardown.reached_within(super::DEADLINE));
            intact.store(!lost, Ordering::Release);
            teardown.release();
        });
        let ended = runtime.block_on(launch.end());
        if lost {
            assert_eq!(ended, supervisor::Teardown::FolderLeft);
            assert!(dir.exists());
        } else {
            assert_eq!(ended, supervisor::Teardown::Done);
            assert!(!dir.exists());
        }
    }
}

/// Makes the log folder Claude Code would leave under the home `base`'s host tells of, for a
/// question asked from the launch folder at `launch`.
fn log_under(base: &Scratch, launch: &std::path::Path) -> PathBuf {
    let home = base.dir().join("home");
    let log = super::policy::question_log(&home, &launch.join("work")).expect("a nameable path");
    fs::create_dir_all(log.join("mcp-logs-kumochi")).expect("a log folder");
    fs::write(log.join("mcp-logs-kumochi").join("one.jsonl"), b"{}").expect("a log");
    log
}

/// A found worker with leftover launch folders `names` in its engine folder.
fn with_leftovers<const N: usize>(
    base: &Scratch,
    runtime: &tokio::runtime::Runtime,
    names: [&str; N],
) -> (Worker, [PathBuf; N]) {
    let mut worker = found(base, runtime);
    worker.host.find = Box::new(|| Err(super::FindError::NotFound));
    let root = base.dir().join(CLAUDE_CODE_DIR);
    let engine = root.join(super::ENGINE_DIR);
    let left = names.map(|name| engine.join(name));
    for path in [&root, &engine].into_iter().chain(&left) {
        owner_only_dir(path).expect("a leftover folder");
    }
    (worker, left)
}

/// With the real home, each question leaves a log folder outside Kumochi's that nothing
/// removed. The sweep deletes a leftover launch's by its exact name before the launch folder,
/// touches nothing beside it, and leaves a link at its name alone.
#[test]
fn the_sweep_deletes_a_leftover_launchs_log_by_name_before_its_folder() {
    let base = Scratch::trusted("claude-sweep-log");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let (mut worker, [left, linked]) = with_leftovers(&base, &runtime, ["left", "linked"]);
    let log = log_under(&base, &left);
    let beside = log.with_file_name("the-persons-own");
    fs::create_dir(&beside).unwrap();
    let link = log_under(&base, &linked);
    let elsewhere = base.dir().join("elsewhere");
    fs::rename(&link, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    assert_eq!(
        worker.run(0, Work::Version, None),
        Err(Failure::Find(super::FindError::NotFound))
    );
    assert!(!left.exists() && !log.exists());
    assert!(beside.exists());
    assert!(!linked.exists() && link.is_symlink());
    assert!(
        elsewhere
            .join("mcp-logs-kumochi")
            .join("one.jsonl")
            .exists()
    );
}

/// A log that can't be deleted keeps its launch folder, in the sweep and in a Disconnect: the
/// folder's name is the only key to the log's, so deleting it first would leave the log for good.
#[test]
fn a_log_that_cant_be_deleted_keeps_its_launch_folder_and_the_disconnect() {
    let base = Scratch::trusted("claude-log-kept");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let (mut worker, [left]) = with_leftovers(&base, &runtime, ["left"]);
    let log = log_under(&base, &left);
    // The folder the logs are in is a link, which the deletion walk never goes through.
    let logs = log.parent().unwrap();
    let moved = base.dir().join("moved");
    fs::rename(logs, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, logs).unwrap();
    assert_eq!(
        worker.run(0, Work::Version, None),
        Err(Failure::Find(super::FindError::NotFound))
    );
    assert!(left.exists() && log.exists());
    assert_eq!(worker.run(0, Work::Disconnect, None), Err(Failure::Cleanup));
    assert!(left.exists() && log.exists());
    assert!(base.dir().join(CLAUDE_CODE_DELETING).exists());

    fs::remove_file(logs).unwrap();
    fs::rename(&moved, logs).unwrap();
    assert_eq!(worker.run(0, Work::Cleanup, None), Ok(Outcome::Removed));
    assert!(!log.exists() && logs.exists());
    assert!(!base.dir().join(CLAUDE_CODE_DIR).exists());
    assert!(!base.dir().join(CLAUDE_CODE_DELETING).exists());
}

/// Ends a launch that stopped at its bridge config, so its teardown has only the folders to end.
/// `started` gets its log folder once it has begun. Gives the launch folder and the log folder too.
fn torn_down(
    base: &Scratch,
    started: impl FnOnce(&std::path::Path),
) -> (supervisor::Teardown, PathBuf, PathBuf) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .expect("a runtime");
    let mut worker = found(base, &runtime);
    let (mut start, launch) =
        supervisor::admit(supervisor::tests::question(super::DEADLINE)).expect("a question");
    let (made, folder) = supervisor::tests::barrier();
    start.hooks.folder = Some(made);
    let dir = supervisor::launch_folder(base.dir(), launch.id());
    let log = log_under(base, &dir);
    std::thread::scope(|scope| {
        scope.spawn(|| worker.launch(start));
        assert!(folder.reached_within(super::DEADLINE), "no launch folder");
        started(&log);
        fs::create_dir(dir.join("work/mcp.json")).expect("a folder at the config's name");
        folder.release();
    });
    (runtime.block_on(launch.end()), dir, log)
}

/// A launch's own teardown deletes its log with its folder, and nothing beside the log.
#[test]
fn a_launchs_log_goes_with_its_folder_at_teardown() {
    let base = Scratch::trusted("claude-teardown-log");
    let (ended, dir, log) = torn_down(&base, |_| {});
    assert_eq!(ended, supervisor::Teardown::Done);
    assert!(!dir.exists() && !log.exists());
    assert!(log.parent().unwrap().exists());
}

/// The teardown deletes the log first: one that can't be deleted keeps the launch folder, whose
/// name the next sweep needs to find it.
#[test]
fn a_teardown_that_cant_delete_the_log_leaves_the_launch_folder() {
    let base = Scratch::trusted("claude-teardown-kept");
    let (ended, dir, log) = torn_down(&base, |log| {
        // The folder the logs are in became a link, which the deletion walk never goes through.
        let logs = log.parent().unwrap();
        let moved = logs.with_file_name("moved");
        fs::rename(logs, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, logs).unwrap();
    });
    assert_eq!(ended, supervisor::Teardown::FolderLeft);
    assert!(dir.exists() && log.exists());
}

/// The deletion holds the folder the logs go in, from the root, and refuses one it can't trust:
/// one others may write to, as Claude Code makes it under a group-writable umask, or a link, as
/// when the caches were moved to another disk. There every question would leave its launch folder
/// and a Disconnect would stay owed, so nothing starts. Not there yet is fine.
#[test]
fn a_logs_folder_the_deletion_would_refuse_starts_nothing() {
    let base = Scratch::trusted("claude-logs-refused");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    let caches = base.dir().join("home/Library/Caches");
    let logs = caches.join("claude-cli-nodejs");
    let elsewhere = base.dir().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    assert!(worker.preflight().is_ok(), "no home folder yet");
    fs::create_dir_all(&logs).unwrap();
    assert!(worker.preflight().is_ok(), "a folder only its owner writes");

    let refused = |worker: &mut Worker| {
        assert_eq!(worker.preflight().err(), Some(Failure::Folders));
        assert_eq!(worker.run(0, Work::Status, None), Err(Failure::Folders));
    };
    fs::set_permissions(&logs, fs::Permissions::from_mode(0o775)).unwrap();
    refused(&mut worker);
    for link in [&logs, &caches] {
        fs::remove_dir(link).unwrap();
        std::os::unix::fs::symlink(&elsewhere, link).unwrap();
        refused(&mut worker);
        fs::remove_file(link).unwrap();
    }
    assert!(worker.preflight().is_ok(), "no caches folder again");
}

/// Once Kumochi's folder is gone, a launch folder that couldn't be listed would leave its log
/// with nothing to find it by. So a name that can't be listed fails the whole removal, and lost
/// custody stops it before the next log.
#[test]
fn a_launch_that_cant_be_listed_fails_the_removal_of_the_logs() {
    let base = Scratch::trusted("claude-logs-unlisted");
    owner_only_dir(base.dir()).unwrap();
    let home = base.dir().join("home");
    let left = supervisor::launch_folder(base.dir(), crate::bridge::LaunchId(7));
    let name = || left.file_name().map(ToOwned::to_owned).ok_or(());
    let log = log_under(&base, &left);
    assert_eq!(
        super::remove_logs(base.dir(), &home, [name()], || false),
        Err(Untrusted::Unsafe)
    );
    assert!(log.exists());
    assert_eq!(
        super::remove_logs(base.dir(), &home, [name(), Err(())], || true),
        Err(Untrusted::Io)
    );
    assert!(!log.exists() && log.parent().unwrap().exists());
}

/// Something that isn't a folder where the launch folders would be holds no launch: a
/// Disconnect deletes it with the rest, as it did before there were logs to look for.
#[test]
fn a_disconnect_deletes_a_file_where_the_launch_folders_would_be() {
    let base = Scratch::trusted("claude-engine-file");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    let root = base.dir().join(CLAUDE_CODE_DIR);
    owner_only_dir(&root).unwrap();
    fs::write(root.join(super::ENGINE_DIR), []).unwrap();
    assert_eq!(worker.run(0, Work::Disconnect, None), Ok(Outcome::Removed));
    assert!(!root.exists());
}

/// Entries that aren't this folder's: the person's own, and one with another folder's ending.
const OTHERS: [&str; 2] = [
    "Claude Code-credentials",
    "Claude Code-credentials-00000000",
];

/// Gives the worker a stand-in keychain holding both names of its own config folder and
/// [`OTHERS`] beside them.
fn keychain_of(worker: &mut Worker) -> Arc<Mutex<FakeKeychain>> {
    let config = worker.host.base.join(CLAUDE_CODE_DIR).join("config");
    let own = super::policy::keychain_names(&config).expect("an ASCII path");
    let names = own.iter().map(|name| name.as_str().to_owned());
    let fake = Arc::new(Mutex::new(FakeKeychain {
        names: names.chain(OTHERS.map(Into::into)).collect(),
        locked: false,
    }));
    worker.host.keychain = Some(Arc::<Mutex<FakeKeychain>>::clone(&fake));
    fake
}

/// On the Mac the sign-in is in the keychain, which deleting Kumochi's folder doesn't touch, so a
/// Disconnect left it behind. It now deletes both names of its own folder first, and no other
/// entry. A keychain that gives no answer, as a locked one, leaves the clean-up owed.
#[test]
fn a_disconnect_deletes_both_of_its_folders_entries_and_no_other() {
    let base = Scratch::trusted("claude-entries");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    let root = base.dir().join(CLAUDE_CODE_DIR);
    owner_only_dir(&root).unwrap();
    let fake = keychain_of(&mut worker);
    fake.lock().unwrap().locked = true;
    assert_eq!(worker.run(0, Work::Disconnect, None), Err(Failure::Cleanup));
    assert!(root.exists() && base.dir().join(CLAUDE_CODE_DELETING).exists());
    assert_eq!(fake.lock().unwrap().names.len(), 4);

    fake.lock().unwrap().locked = false;
    assert_eq!(worker.run(0, Work::Cleanup, None), Ok(Outcome::Removed));
    assert_eq!(fake.lock().unwrap().names, OTHERS);
    assert!(!root.exists() && !base.dir().join(CLAUDE_CODE_DELETING).exists());
}

/// An entry already at this folder's names before a sign-in is its own leftover. It goes first,
/// so the entry found afterwards is the one that sign-in made; if it can't go, nothing starts.
#[test]
fn a_sign_in_first_deletes_an_entry_left_at_its_folders_names() {
    let base = Scratch::trusted("claude-sign-in-leftover");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    worker.found = Some((
        super::Program {
            exe: claude::Executable::fixture(),
            prefix: SIGN_IN.map(Into::into).into(),
        },
        super::TEST_VERSION,
    ));
    let fake = keychain_of(&mut worker);
    fake.lock().unwrap().locked = true;
    assert_eq!(worker.run(0, Work::Login, None), Err(Failure::Spawn));
    let signed_in = base.dir().join(CLAUDE_CODE_DIR).join("config/signed-in");
    assert!(!signed_in.exists(), "a sign-in started");

    fake.lock().unwrap().locked = false;
    assert_eq!(worker.run(0, Work::Login, None), Ok(Outcome::LoginEnded));
    assert_eq!(fake.lock().unwrap().names, OTHERS);
    assert!(signed_in.exists());
}

/// A sign-in Claude Code reports but Kumochi can't find is one a Disconnect couldn't remove, so
/// it isn't used: neither the entry at this folder's name nor Claude Code's own file is there.
/// With either, it's signed in. A keychain that gives no answer isn't taken for "not there".
#[test]
fn a_reported_sign_in_kumochi_cant_find_is_not_used() {
    let base = Scratch::trusted("claude-sign-in-store");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    let config = base.dir().join(CLAUDE_CODE_DIR).join("config");
    fs::create_dir_all(&config).unwrap();
    let status = |worker: &Worker, signed_in: bool| {
        let printed = serde_json::json!({ "loggedIn": signed_in, "configDirectory": config });
        worker.signed_in(
            printed.to_string().as_bytes(),
            0,
            &config,
            super::TEST_VERSION,
        )
    };
    let fake = keychain_of(&mut worker);
    assert_eq!(status(&worker, true), Ok(true));
    fake.lock().unwrap().locked = true;
    assert_eq!(status(&worker, true), Err(Failure::Spawn));
    assert_eq!(
        status(&worker, false),
        Ok(false),
        "signed out asks no keychain"
    );

    *fake.lock().unwrap() = FakeKeychain {
        names: OTHERS.map(Into::into).into(),
        locked: false,
    };
    assert_eq!(status(&worker, true), Err(Failure::SignInStore));
    fs::write(config.join(".credentials.json"), []).unwrap();
    assert_eq!(status(&worker, true), Ok(true));
}

/// Where the keychain names of a sign-in couldn't be told, nothing starts, whatever the home.
#[test]
fn a_folder_whose_keychain_names_cant_be_told_starts_nothing() {
    let base = Scratch::trusted("claude-entries-unnamed");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    worker.host.user_folders = Box::new(|_| Ok(None));
    assert!(worker.preflight().is_ok(), "an ASCII folder");
    worker.host.base = base.dir().join("caf\u{e9}");
    owner_only_dir(&worker.host.base).unwrap();
    assert_eq!(worker.preflight().err(), Some(Failure::Folders));
    worker.host.keychain = None;
    assert!(
        worker.preflight().is_ok(),
        "no keychain to name anything in"
    );
}

/// No question is asked from a folder whose log couldn't be named: the check comes before
/// anything starts, and Disconnect still works there.
#[test]
fn a_folder_whose_log_cant_be_named_starts_nothing() {
    let base = Scratch::trusted("claude-log-unnamed");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    worker.host.base = base.dir().join("caf\u{e9}");
    owner_only_dir(&worker.host.base).unwrap();
    assert_eq!(worker.run(0, Work::Status, None), Err(Failure::Folders));
    assert_eq!(worker.run(0, Work::Login, None), Err(Failure::Folders));
    assert!(!worker.host.base.join(CLAUDE_CODE_DIR).exists());
    assert_eq!(worker.run(0, Work::Disconnect, None), Ok(Outcome::Removed));
}

#[test]
fn a_profile_ancestor_replaced_after_admission_is_not_a_claude_folder_refusal() {
    let base = Scratch::trusted("claude-replaced-parent");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    let parent = base.dir().join("parent");
    owner_only_dir(&parent).unwrap();
    worker.host.base = parent.join("profile");
    owner_only_dir(&worker.host.base).unwrap();
    let (start, mut launch) =
        supervisor::admit(supervisor::tests::question(super::DEADLINE)).unwrap();
    let ready = worker.ready(&start).unwrap();
    let moved = base.dir().join("moved");
    fs::rename(&parent, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &parent).unwrap();
    supervisor::run(start, Ok(ready), &worker.host, &worker.closing);
    assert_eq!(
        runtime.block_on(launch.started()).unwrap().err(),
        Some(supervisor::LaunchFailed::Lane(Failure::Spawn))
    );
    assert_eq!(runtime.block_on(launch.end()), supervisor::Teardown::Done);
}

#[test]
fn a_failed_launch_mkdir_is_not_a_claude_folder_refusal() {
    let base = Scratch::trusted("claude-launch-mkdir");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    let (start, mut launch) =
        supervisor::admit(supervisor::tests::question(super::DEADLINE)).unwrap();
    let ready = worker.ready(&start).unwrap();
    fs::rename(base.dir().join(CLAUDE_CODE_DIR), base.dir().join("moved")).unwrap();
    supervisor::run(start, Ok(ready), &worker.host, &worker.closing);
    assert_eq!(
        runtime.block_on(launch.started()).unwrap().err(),
        Some(supervisor::LaunchFailed::Lane(Failure::Spawn))
    );
    assert_eq!(runtime.block_on(launch.end()), supervisor::Teardown::Done);
}

#[test]
fn a_failed_launch_write_is_not_a_claude_folder_refusal() {
    use kumochi_protocol::constants::ENGINE_DIR;

    let base = Scratch::trusted("claude-launch-write");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .unwrap();
    let mut worker = found(&base, &runtime);
    let (mut start, mut launch) =
        supervisor::admit(supervisor::tests::question(super::DEADLINE)).unwrap();
    let (pause, barrier) = supervisor::tests::barrier();
    start.hooks.folder = Some(pause);
    let dir = base
        .dir()
        .join(CLAUDE_CODE_DIR)
        .join(ENGINE_DIR)
        .join(launch.id().hex());
    std::thread::scope(|scope| {
        scope.spawn(|| worker.launch(start));
        let reached = barrier.reached_within(super::DEADLINE);
        let blocked = fs::create_dir(dir.join("work/mcp.json"));
        barrier.release();
        assert!(reached);
        blocked.unwrap();
    });
    assert_eq!(
        runtime.block_on(launch.started()).unwrap().err(),
        Some(supervisor::LaunchFailed::Spawn)
    );
    assert_eq!(runtime.block_on(launch.end()), supervisor::Teardown::Done);
    assert!(!dir.exists());
}

#[test]
fn a_finder_file_refuses_discovery_but_disconnect_removes_only_the_claude_folder() {
    use crate::runtime::claude::{Claude, SIGN_IN};
    use kumochi_protocol::message::{ClaudeCodeView, ConnectionOp};

    let base = Scratch::trusted("claude-finder");
    owner_only_dir(base.dir()).unwrap();
    let root = base.dir().join(CLAUDE_CODE_DIR);
    owner_only_dir(&root).unwrap();
    let finder = root.join(".DS_Store");
    fs::write(&finder, []).unwrap();
    fs::set_permissions(&finder, fs::Permissions::from_mode(0o644)).unwrap();
    let other = base.dir().join("other");
    fs::write(&other, []).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let mut host = host(&base, &runtime);
    host.find = Box::new(|| {
        Ok(super::Program {
            exe: claude::Executable::fixture(),
            prefix: Vec::new(),
        })
    });
    let mut connection = Claude::start(super::Lane::start(host).unwrap(), SIGN_IN);
    runtime.block_on(async {
        let by = tokio::time::Instant::now() + super::DEADLINE;
        let first = tokio::time::timeout_at(by, connection.next())
            .await
            .unwrap();
        connection.wake(first);
        assert_eq!(connection.view(), ClaudeCodeView::FolderUnavailable);
        assert!(finder.exists());
        connection.op(ConnectionOp::DisconnectClaudeCode);
        let removal = tokio::time::timeout_at(by, connection.next())
            .await
            .unwrap();
        assert!(!finder.exists());
        assert!(other.exists());
        connection.wake(removal);
        assert!(connection.close(by).await);
    });
}

#[test]
fn a_nested_sign_in_file_must_be_private_before_another_call() {
    let base = Scratch::trusted("claude-private");
    owner_only_dir(base.dir()).unwrap();
    let config = owned_folders(base.dir()).unwrap().paths.config;
    let file = config.join("saved");
    fs::write(&file, b"fixture").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        kumochi_storage::private_tree(&config),
        Err(Untrusted::Unsafe)
    );
    assert_eq!(owned_folders(base.dir()).err(), Some(Failure::Folders));
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o644);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(owned_folders(base.dir()).is_ok());
}

#[test]
fn the_bridge_config_is_private_and_cannot_replace_an_existing_file() {
    let base = Scratch::trusted("claude-mcp");
    owner_only_dir(base.dir()).unwrap();
    let work = owned_folders(base.dir()).unwrap().paths.work;
    let path = work.join("mcp.json");
    claude::write_config(&path, b"first").unwrap();
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(claude::write_config(&path, b"second").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"first");
    let moved = work.join("moved");
    fs::rename(&path, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &path).unwrap();
    assert!(claude::write_config(&path, b"third").is_err());
    assert_eq!(fs::read(moved).unwrap(), b"first");
}

#[test]
fn the_bridge_config_is_not_written_after_an_ancestor_starts_syncing() {
    let base = Scratch::trusted("claude-mcp-sync");
    let parent = owner_only_dir(base.dir()).unwrap();
    let work = owned_folders(base.dir()).unwrap().paths.work;
    let path = work.join("mcp.json");
    with_sync_root(&parent, || {
        assert!(claude::write_config(&path, b"fixture").is_err());
        assert!(!path.exists());
    });
    let neighbor = work.join("open");
    fs::write(&neighbor, []).unwrap();
    fs::set_permissions(&neighbor, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(claude::write_config(&path, b"fixture").is_err());
    assert_eq!(fs::metadata(path).unwrap().len(), 0);
}
