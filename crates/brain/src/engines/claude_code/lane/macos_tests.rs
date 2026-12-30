use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use kumochi_protocol::constants::{CLAUDE_CODE_DELETING, CLAUDE_CODE_DIR, CLAUDE_CODE_LOCK};
use kumochi_storage::with_sync_root;

use super::{
    Call, Failure, Host, LaunchData, Outcome, Run, Work, Worker, owned_folders, supervisor,
};
use crate::platform::{Job, Stdio, Untrusted, claude, owner_only_dir};
use crate::test_support::Scratch;

pub(crate) fn host(base: &Scratch, runtime: &tokio::runtime::Runtime) -> Host {
    Host {
        find: Box::new(|| panic!("no discovery")),
        base: base.dir().to_owned(),
        vault_held: Arc::new(AtomicBool::new(true)),
        brain_job: Arc::new(Job::new().expect("fixture brain job")),
        console: Stdio::Null,
        terminate: Job::terminate,
        brain_exe: std::env::current_exe().expect("fixture image"),
        runtime: runtime.handle().clone(),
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
            &host.brain_job,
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
