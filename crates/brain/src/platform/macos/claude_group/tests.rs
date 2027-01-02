use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::os::fd::{AsFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::Path;
use std::process::{self, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, getpgrp, getpid, getsid, kill_process};

use super::recovery::{Recovery, Token};
use super::{Guard, Image, Invocation, POLL};
use crate::platform::{self, Launch, Stdio, claude};
use crate::test_support::Scratch;

mod bridge;

const LIMIT: Duration = Duration::from_secs(8);
pub(super) const GUARD: [&str; 4] = [
    "--exact",
    "platform::macos::claude_group::tests::guard_entry",
    "--ignored",
    "--test-threads=1",
];
pub(crate) const ROOT: [&str; 4] = [
    "--exact",
    "platform::macos::claude_group::tests::root_entry",
    "--ignored",
    "--test-threads=1",
];
const CHILD: [&str; 4] = [
    "--exact",
    "platform::macos::claude_group::tests::child_entry",
    "--ignored",
    "--test-threads=1",
];
const BRAIN: [&str; 4] = [
    "--exact",
    "platform::macos::claude_group::tests::brain_entry",
    "--ignored",
    "--test-threads=1",
];
const REPLACEMENT: [&str; 4] = [
    "--exact",
    "platform::macos::claude_group::tests::replacement_entry",
    "--ignored",
    "--test-threads=1",
];

fn inherited(fd: i32) -> File {
    // SAFETY: fcntl accepts any descriptor number and returns a new, owned one on success.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 7) };
    assert!(copy >= 7);
    // SAFETY: the successful duplication transferred copy to us.
    unsafe { File::from_raw_fd(copy) }
}

#[test]
#[ignore = "subprocess entry: runs one guard for the group tests"]
fn guard_entry() {
    if !std::env::args_os().skip(1).eq(GUARD) {
        return;
    }
    if Path::new("wrong-guard").exists() {
        let socket = std::os::unix::net::UnixStream::from(OwnedFd::from(inherited(0)));
        socket.set_nonblocking(false).unwrap();
        let _held = platform::spawn_lock();
        let error = Command::new("/bin/sh")
            .args(["-c", r"printf '\001'; read -r -t 6 line"])
            .env_clear()
            .stdout(OwnedFd::from(socket))
            .exec();
        panic!("replacement failed: {error}");
    }
    if Path::new("before-ready").exists() {
        fs::write("waiting", []).unwrap();
        wait_for(|| Path::new("continue").exists());
    }
    if Path::new("before-watch").exists() {
        wait_for(|| Path::new("replaced").exists());
    }
    if Path::new("sigchld").exists() {
        std::thread::spawn(|| {
            extern "C" fn notice(_: libc::c_int) {}
            wait_for(|| Path::new("entered").exists());
            #[expect(
                clippy::as_conversions,
                reason = "libc takes the address of the C handler as usize"
            )]
            let handler = (notice as *const ()).expose_provenance();
            // SAFETY: Only this disposable guard receives this no-op, non-reaping handler.
            let previous = unsafe { libc::signal(libc::SIGCHLD, handler) };
            assert_ne!(previous, libc::SIG_ERR);
            fs::write("changed", []).unwrap();
        });
    }
    let result = super::serve_claude_guard(&inherited(3), [4, 5, 6].map(inherited));
    if result
        .as_ref()
        .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
    {
        fs::write("refused", []).unwrap();
    }
    process::exit(if result.is_ok() { 0 } else { 125 });
}

#[test]
#[ignore = "subprocess entry: root for the group tests"]
fn root_entry() {
    if !std::env::args_os().skip(1).eq(ROOT) {
        return;
    }
    assert_eq!(getpid(), getpgrp());
    assert_eq!(getpid(), getsid(None).unwrap());
    assert_eq!(std::env::var("FIXTURE").unwrap(), "one=two");
    assert_eq!(
        inherited(3).metadata().unwrap().ino(),
        fs::metadata("lock").unwrap().ino()
    );
    fs::write("entered", []).unwrap();
    assert_eq!(fs::metadata("entered").unwrap().mode() & 0o777, 0o600);
    if Path::new("pause").exists() {
        kill_process(getpid(), Signal::STOP).unwrap();
    }
    if Path::new("bridge").exists() {
        let mut client = subprocess(bridge::CLIENT, Path::new("."));
        if Path::new("replace-leader").exists() {
            wait_for(|| Path::new("accepted").exists());
            let _held = platform::spawn_lock();
            let error = Command::new(std::env::current_exe().unwrap())
                .args(REPLACEMENT)
                .env_clear()
                .exec();
            panic!("leader replacement failed: {error}");
        }
        wait_for(|| client.try_wait().unwrap().is_some_and(|s| s.success()));
        fs::write("client-ended", []).unwrap();
    }
    if Path::new("stay").exists() {
        let by = Instant::now() + LIMIT * 2;
        while Instant::now() < by && !Path::new("release").exists() {
            std::thread::sleep(POLL);
        }
        return;
    }
    let child = subprocess(CHILD, Path::new("."));
    wait_for(|| Path::new("descendant-started").exists());
    drop(child);
    process::exit(17);
}

#[expect(
    clippy::disallowed_methods,
    reason = "the spawn lock is held for this fixture"
)]
fn subprocess(args: [&str; 4], cwd: &Path) -> process::Child {
    let _held = platform::spawn_lock();
    Command::new(std::env::current_exe().unwrap())
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .stdin(process::Stdio::null())
        .stdout(process::Stdio::null())
        .stderr(process::Stdio::null())
        .spawn()
        .expect("fixture child")
}

#[test]
#[ignore = "subprocess entry: outlives the test root unless its group ends"]
fn child_entry() {
    if !std::env::args_os().skip(1).eq(CHILD) {
        return;
    }
    assert_eq!(
        inherited(3).metadata().unwrap().ino(),
        fs::metadata("lock").unwrap().ino()
    );
    fs::write("descendant-started", []).unwrap();
    std::thread::sleep(LIMIT * 2);
}

pub(crate) fn wait_for(mut ready: impl FnMut() -> bool) {
    let by = Instant::now() + LIMIT;
    while !ready() {
        assert!(Instant::now() < by);
        std::thread::sleep(POLL);
    }
}

fn fixture() -> Scratch {
    let dir = Scratch::trusted("claude-group");
    platform::owner_only_dir(dir.dir()).unwrap();
    fs::write(dir.dir().join("stay"), []).unwrap();
    dir
}

fn guard<'a>(exe: &'a Path, args: &'a [OsString], cwd: &'a Path) -> Launch<'a> {
    Launch {
        exe,
        args,
        cwd,
        env: &[],
        stdio: Stdio::Piped,
        jobs: &[],
    }
}

fn request(image: &Image, cwd: &Path) -> Vec<u8> {
    Invocation::encode(&Launch {
        exe: image,
        args: &ROOT.map(OsString::from),
        env: &[("FIXTURE".into(), "one=two".into())],
        cwd,
        stdio: Stdio::Piped,
        jobs: &[],
    })
    .unwrap()
}

#[test]
fn a_guard_finishes_the_group_even_when_the_root_exits_first() {
    let dir = Scratch::trusted("claude-group");
    platform::owner_only_dir(dir.dir()).unwrap();
    let path = dir.dir().join("lock");
    let lock = claude::lock(&path).unwrap();
    let exe = std::env::current_exe().unwrap();
    let args = GUARD.map(OsString::from);
    let start = guard(&exe, &args, dir.dir());
    let image = Image::verify(&exe, "always").unwrap();
    let input = File::open("/dev/null").unwrap();
    let output = File::create(dir.dir().join("out")).unwrap();
    let by = Instant::now() + LIMIT;
    let left = || by.checked_duration_since(Instant::now());
    let mut run = Guard::prepare(&start, &lock, [&input, &output, &output], &left)
        .expect("a contained start");
    run.send(&request(&image, dir.dir()), &left).unwrap();
    let root = run.suspended(&left).unwrap();
    run.resume(root, &image, &left).unwrap();
    drop(lock);
    assert_eq!(run.wait(by).unwrap().unwrap().code(), Some(17));
    assert!(dir.dir().join("descendant-started").exists());
    wait_for(|| claude::lock(&path).is_some());
}

#[test]
fn our_own_binary_is_not_a_vendor_install() {
    use security_framework::os::macos::code_signing::SecRequirement;

    super::image::VENDOR
        .parse::<SecRequirement>()
        .expect("valid vendor requirement");
    let exe = std::env::current_exe().unwrap();
    assert!(Image::discover(&exe).is_none());
    let dir = fixture();
    let bin = dir.dir().join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(exe, bin.join("claude")).unwrap();
    assert!(super::super::claude_install::locate(dir.dir()).is_ok());
    assert!(matches!(
        Image::installed(dir.dir()),
        Err(crate::engines::claude_code::install::FindError::Untrusted)
    ));
}

fn prepared(cwd: &Path) -> Guard {
    let exe = std::env::current_exe().unwrap();
    let args = GUARD.map(OsString::from);
    let start = guard(&exe, &args, cwd);
    let lock = claude::lock(&cwd.join("lock")).unwrap();
    let null = File::options()
        .read(true)
        .write(true)
        .open("/dev/null")
        .unwrap();
    let by = Instant::now() + LIMIT;
    let left = || by.checked_duration_since(Instant::now());
    Guard::prepare(&start, &lock, [&null; 3], &left).unwrap()
}

fn pending(cwd: &Path) -> (Guard, Pid) {
    pending_image(cwd, &Image::fixture())
}

fn pending_image(cwd: &Path, image: &Image) -> (Guard, Pid) {
    let mut guard = prepared(cwd);
    let by = Instant::now() + LIMIT;
    let left = || by.checked_duration_since(Instant::now());
    guard.send(&request(image, cwd), &left).unwrap();
    let root = guard.suspended(&left).unwrap();
    (guard, root)
}

fn started(cwd: &Path, budget: Duration) -> Guard {
    let image = Image::verify(&std::env::current_exe().unwrap(), "always").unwrap();
    let (mut guard, pid) = pending(cwd);
    let by = Instant::now() + budget;
    guard
        .resume(pid, &image, &|| by.checked_duration_since(Instant::now()))
        .unwrap();
    wait_for(|| cwd.join("entered").exists());
    guard
}

#[test]
fn a_program_that_could_not_start_needs_no_retirement() {
    let dir = fixture();
    let mut guard = prepared(dir.dir());
    let by = Instant::now() + LIMIT;
    let missing = dir.dir().join("missing-cli");
    fs::write(&missing, []).unwrap();
    let image = Image::fixture_at(&missing);
    guard
        .send(&request(&image, dir.dir()), &|| {
            by.checked_duration_since(Instant::now())
        })
        .unwrap();
    assert!(
        guard
            .suspended(&|| by.checked_duration_since(Instant::now()))
            .is_err()
    );
    assert!(guard.end().expect("no program to retire").is_none());
    assert!(guard.exit_code().is_err());
    wait_for(|| claude::lock(&dir.dir().join("lock")).is_some());
}

#[test]
fn stop_after_the_last_record_byte_does_not_leave_a_stuck_lane() {
    let dir = fixture();
    let mut guard = prepared(dir.dir());
    let by = Instant::now() + LIMIT;
    guard
        .send(&request(&Image::fixture(), dir.dir()), &|| {
            by.checked_duration_since(Instant::now())
        })
        .unwrap();
    if let Some(status) = guard.end().unwrap() {
        assert_eq!(status.signal(), Some(libc::SIGKILL));
    }
    assert!(claude::lock(&dir.dir().join("lock")).is_some());
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn the_guard_refuses_an_excessive_length_before_the_child_offer() {
    use kumochi_protocol::frame::Pipe;
    let dir = fixture();
    let mut guard = prepared(dir.dir());
    let by = Instant::now() + LIMIT;
    let size = u32::try_from(Pipe::Control.max_payload() + 1).unwrap();
    let left = || by.checked_duration_since(Instant::now());
    guard.send(&size.to_le_bytes(), &left).unwrap();
    assert_eq!(
        guard.suspended(&left).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert_eq!(*guard.reply.borrow(), [0]);
    assert!(guard.end().unwrap().is_none());
    assert!(!dir.dir().join("entered").exists());
    assert!(claude::lock(&dir.dir().join("lock")).is_some());
}

#[test]
fn a_root_that_exits_alone_reports_its_own_status() {
    let dir = fixture();
    let guard = started(dir.dir(), LIMIT);
    fs::write(dir.dir().join("release"), []).unwrap();
    assert_eq!(
        guard.wait(Instant::now() + LIMIT).unwrap().unwrap().code(),
        Some(0)
    );
    wait_for(|| claude::lock(&dir.dir().join("lock")).is_some());
}

#[test]
fn a_non_reaping_notification_handler_does_not_abandon_a_live_group() {
    let dir = fixture();
    fs::write(dir.dir().join("sigchld"), []).unwrap();
    let guard = started(dir.dir(), LIMIT);
    wait_for(|| dir.dir().join("changed").exists());
    let ended = guard.end();
    fs::write(dir.dir().join("release"), []).unwrap();
    wait_for(|| claude::lock(&dir.dir().join("lock")).is_some());
    assert_eq!(ended.unwrap().unwrap().signal(), Some(libc::SIGKILL));
}

#[test]
fn a_successful_signal_pass_that_missed_a_member_is_repeated() {
    let dir = fixture();
    let lock = claude::lock(&dir.dir().join("lock")).unwrap();
    let null = File::open("/dev/null").unwrap();
    let files = [null.as_fd(), null.as_fd(), null.as_fd(), lock.as_fd()];
    let exe = std::env::current_exe().unwrap();
    let args = CHILD.map(OsString::from);
    let launch = guard(&exe, &args, dir.dir());
    let root = super::spawn(&launch, &files, super::Role::Guard, &|| Some(LIMIT)).unwrap();
    wait_for(|| dir.dir().join("descendant-started").exists());
    let mut first = true;
    let result = super::retire(root, |pid, signal| {
        if std::mem::take(&mut first) {
            return Ok(());
        }
        super::kill_process_group(pid, signal)
    });
    if result.is_err() && matches!(super::exited(root), Ok(false)) {
        kill_process(root, Signal::KILL).unwrap();
        super::reap(root, Instant::now() + LIMIT).unwrap();
    }
    assert!(result.unwrap().signaled());
}

#[test]
fn stop_after_grant_confirms_retirement_even_without_reading_the_ack() {
    let dir = fixture();
    let (mut guard, _) = pending(dir.dir());
    let deadline = super::qpc_at(LIMIT).unwrap();
    guard.control.write_all(&deadline.to_ne_bytes()).unwrap();
    assert_eq!(guard.end().unwrap().unwrap().signal(), Some(libc::SIGKILL));
    wait_for(|| claude::lock(&dir.dir().join("lock")).is_some());
}

#[test]
fn a_late_grant_is_refused_without_losing_custody() {
    let dir = fixture();
    let (mut guard, pid) = pending(dir.dir());
    let image = Image::verify(&std::env::current_exe().unwrap(), "always").unwrap();
    wait_for(|| super::exited(guard.pid).unwrap());
    assert!(guard.resume(pid, &image, &|| Some(LIMIT)).is_err());
    assert_eq!(guard.end().unwrap().unwrap().signal(), Some(libc::SIGKILL));
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn an_expired_grant_gets_no_resume_ack() {
    let dir = fixture();
    let (mut guard, _) = pending(dir.dir());
    guard.control.write_all(&1_u64.to_ne_bytes()).unwrap();
    let by = Instant::now() + LIMIT;
    guard
        .read_through(super::OFFER + 1, &|| {
            by.checked_duration_since(Instant::now())
        })
        .unwrap();
    assert_eq!(guard.reply.borrow()[super::OFFER], 0);
    assert_eq!(guard.end().unwrap().unwrap().signal(), Some(libc::SIGKILL));
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn a_job_control_stop_is_not_an_exit() {
    let dir = fixture();
    fs::write(dir.dir().join("pause"), []).unwrap();
    let guard = started(dir.dir(), LIMIT);
    assert!(!guard.exits_within(Duration::from_millis(300)).unwrap());
    assert_eq!(guard.end().unwrap().unwrap().signal(), Some(libc::SIGKILL));
}

#[test]
fn dropping_a_guard_after_a_failed_stop_does_not_wait_twice() {
    let dir = fixture();
    let guard = started(dir.dir(), LIMIT * 2);
    let pid = guard.pid;
    kill_process(pid, Signal::STOP).unwrap();
    let stop = guard.end();
    let at = Instant::now();
    drop(guard);
    let elapsed = at.elapsed();
    super::exited(pid).expect("the guard is still our unreaped child");
    kill_process(pid, Signal::CONT).unwrap();
    super::reap(pid, Instant::now() + LIMIT).unwrap();
    assert_eq!(stop.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(elapsed < Duration::from_secs(2), "second wait: {elapsed:?}");
}

#[test]
fn revocation_and_control_eof_end_a_suspended_root_before_entry() {
    let exe = std::env::current_exe().unwrap();
    let image = Image::verify(&exe, "always").unwrap();
    let dir = fixture();
    let (mut guard, pid) = pending(dir.dir());
    let lock = dir.dir().join("lock");
    assert!(claude::lock(&lock).is_none());
    assert_eq!(
        guard.resume(pid, &image, &|| None).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    guard.end().expect("EOF retires the suspended group");
    wait_for(|| claude::lock(&lock).is_some());
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn a_new_file_at_the_checked_name_must_be_discovered_again() {
    let dir = fixture();
    let candidate = dir.dir().join("candidate");
    fs::copy(std::env::current_exe().unwrap(), &candidate).unwrap();
    let image = Image::verify(&candidate, "always").unwrap();
    let (mut guard, pid) = pending(dir.dir());
    assert!(image.matches(pid));
    fs::rename(&candidate, dir.dir().join("old")).unwrap();
    fs::write(candidate, []).unwrap();
    assert_eq!(
        guard
            .resume(pid, &image, &|| Some(LIMIT))
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    drop(guard);
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn the_guard_rechecks_the_pin_even_with_a_valid_grant() {
    let dir = fixture();
    let candidate = dir.dir().join("candidate");
    fs::copy(std::env::current_exe().unwrap(), &candidate).unwrap();
    let image = Image::verify(&candidate, "always").unwrap();
    let (mut guard, root) = pending_image(dir.dir(), &image);
    assert!(image.matches(root));
    fs::rename(&candidate, dir.dir().join("old")).unwrap();
    fs::write(&candidate, []).unwrap();
    let by = Instant::now() + LIMIT;
    let error = guard
        .resume(root, &Image::fixture(), &|| {
            by.checked_duration_since(Instant::now())
        })
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(guard.reply.borrow()[super::OFFER], super::CHANGED);
    assert_eq!(guard.end().unwrap().unwrap().signal(), Some(libc::SIGKILL));
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn a_different_guard_execution_after_the_watch_cannot_receive_the_grant() {
    let dir = fixture();
    let (mut guard, root) = pending(dir.dir());
    let by = Instant::now() + LIMIT;
    let left = || by.checked_duration_since(Instant::now());
    let _watch = super::RunWatch::arm([guard.pid, root], &left).unwrap();
    let (socket, _other) = std::os::unix::net::UnixStream::pair().unwrap();
    guard.sent_to = Some(super::peer(&socket).unwrap());
    assert_eq!(
        guard
            .resume(root, &Image::fixture(), &left)
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(guard.end().unwrap().unwrap().signal(), Some(libc::SIGKILL));
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn a_rejected_running_image_with_an_unchanged_file_does_not_trigger_discovery() {
    let dir = fixture();
    let lock = Arc::new(claude::lock(&dir.dir().join("lock")).unwrap());
    let mut run = super::Run::new(lock).unwrap();
    let image = Image::fixture_at(Path::new("/usr/bin/true"));
    let parent = claude::Parent::Fixture(Arc::new(true.into()));
    let by = Instant::now() + LIMIT;
    let launch = Launch {
        exe: &image,
        cwd: dir.dir(),
        args: &[],
        env: &[],
        stdio: Stdio::Piped,
        jobs: &[],
    };
    let error = run
        .start(&parent, &launch, &|| {
            by.checked_duration_since(Instant::now())
        })
        .unwrap_err();
    assert!(error.needs_end);
    assert!(image.current());
    assert!(!error.changed);
    run.end(platform::Job::terminate, LIMIT).unwrap();
}

/// A run and the launch of the root stand-in, which leaves `entered` once it's resumed.
fn held_root(dir: &Path, start: impl FnOnce(&mut super::Run, &Launch<'_, Image>)) {
    let mut run = super::Run::new(Arc::new(claude::lock(&dir.join("lock")).unwrap())).unwrap();
    let image = Image::fixture();
    let launch = Launch {
        exe: &image,
        cwd: dir,
        args: &ROOT.map(OsString::from),
        env: &[("FIXTURE".into(), "one=two".into())],
        stdio: Stdio::Piped,
        jobs: &[],
    };
    start(&mut run, &launch);
    run.end(platform::Job::terminate, LIMIT).unwrap();
    assert!(!dir.join("entered").exists());
}

/// Custody was only ever lost before a call in tests. Lost before the start, no guard is
/// spawned, so there is nothing to end.
#[test]
fn a_start_without_custody_spawns_no_guard() {
    let dir = fixture();
    held_root(dir.dir(), |run, launch| {
        let error = run
            .start(&claude::Parent::Fixture(Arc::default()), launch, &|| {
                Some(LIMIT)
            })
            .unwrap_err();
        assert!(!error.needs_end && !error.changed);
        assert!(run.guard.is_none());
    });
}

/// Lost while the guard holds the root suspended, the root is never resumed and the start says
/// its guard needs ending. Mutation: drop the check before the resume.
#[test]
fn custody_lost_once_the_guard_is_up_never_resumes_the_root() {
    let dir = fixture();
    let intact = Arc::new(AtomicBool::new(true));
    let parent = claude::Parent::Fixture(Arc::clone(&intact));
    let by = Instant::now() + LIMIT;
    held_root(dir.dir(), |run, launch| {
        // The start first asks for its time left as it spawns the guard, past the first check.
        let error = run
            .start(&parent, launch, &|| {
                intact.store(false, Ordering::Release);
                by.checked_duration_since(Instant::now())
            })
            .unwrap_err();
        assert!(error.needs_end && !error.changed);
        assert!(run.guard.is_some(), "the guard was spawned with custody");
    });
}

#[test]
fn a_different_running_image_cannot_receive_the_grant() {
    let dir = fixture();
    let image = Image::verify(Path::new("/usr/bin/true"), "anchor apple").unwrap();
    let (mut guard, pid) = pending(dir.dir());
    assert_eq!(
        guard
            .resume(pid, &image, &|| Some(LIMIT))
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    drop(guard);
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn the_guard_enforces_the_grant_deadline_without_a_stop() {
    let dir = fixture();
    let guard = started(dir.dir(), Duration::from_secs(2));
    assert!(guard.exits_within(LIMIT).unwrap());
    assert!(
        guard
            .wait(Instant::now())
            .unwrap()
            .unwrap()
            .code()
            .is_none()
    );
    wait_for(|| claude::lock(&dir.dir().join("lock")).is_some());
}

#[test]
fn only_the_suspended_execution_can_be_signalled_on_guard_loss() {
    let dir = fixture();
    let (guard, root) = pending(dir.dir());
    let mut token = Token::suspended(root).unwrap();
    assert_eq!(
        token.recover(None).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    let recovery = Recovery::lookup();
    assert_eq!(recovery.is_some(), objc2::available!(macos = 14.2));
    let Some(recovery) = recovery else {
        guard.end().unwrap();
        return;
    };
    let mut stale = Token(token.0);
    stale.0[28] ^= 1;
    assert!(stale.recover(Some(&recovery)).is_err());
    token.recover(Some(&recovery)).unwrap();
    assert_eq!(guard.end().unwrap().unwrap().signal(), Some(libc::SIGKILL));
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn losing_the_guard_before_resume_releases_the_suspended_childs_lock() {
    let Some(recovery) = Recovery::lookup() else {
        return;
    };
    let dir = fixture();
    let lock = dir.dir().join("lock");
    let (guard, root) = pending(dir.dir());
    let mut cleanup = Token::suspended(root).unwrap();
    assert!(!super::exited(guard.pid).unwrap());
    kill_process(guard.pid, Signal::KILL).unwrap();
    let result = guard.wait(Instant::now() + LIMIT);
    let released = claude::lane_lock(&lock, &|| true).is_some();
    if !released {
        cleanup.recover(Some(&recovery)).unwrap();
        wait_for(|| claude::lock(&lock).is_some());
    }
    assert!(released);
    assert!(result.is_err());
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn an_unread_resume_ack_also_disarms_recovery_when_the_guard_dies() {
    let dir = fixture();
    let lock = dir.dir().join("lock");
    let (mut guard, _) = pending(dir.dir());
    let deadline = super::qpc_at(LIMIT * 2).unwrap();
    guard.control.write_all(&deadline.to_ne_bytes()).unwrap();
    wait_for(|| dir.dir().join("entered").exists());
    wait_for(|| rustix::io::ioctl_fionread(&guard.control).unwrap() == 1);
    assert!(!super::exited(guard.pid).unwrap());
    kill_process(guard.pid, Signal::KILL).unwrap();
    assert!(guard.wait(Instant::now() + LIMIT).is_err());
    assert!(guard.end().is_err());
    assert!(claude::lane_lock(&lock, &|| true).is_none());
    fs::write(dir.dir().join("release"), []).unwrap();
    wait_for(|| claude::lock(&lock).is_some());
}

#[test]
fn losing_the_guard_does_not_release_the_running_childs_lock() {
    let dir = fixture();
    let guard = started(dir.dir(), LIMIT);
    let lock = dir.dir().join("lock");
    assert!(!super::exited(guard.pid).unwrap());
    kill_process(guard.pid, Signal::KILL).unwrap();
    assert!(guard.wait(Instant::now() + LIMIT).is_err());
    assert!(guard.end().is_err());
    assert!(claude::lock(&lock).is_none());
    assert!(claude::lane_lock(&lock, &|| false).is_none());
    assert!(claude::lane_lock(&lock, &|| true).is_none());
    assert!(claude::lock(&lock).is_none());
    fs::write(dir.dir().join("release"), []).unwrap();
    assert!(claude::lane_lock(&lock, &|| true).is_some());
}

#[test]
#[ignore = "subprocess entry: disposable parent for the guard tests"]
fn brain_entry() {
    if !std::env::args_os().skip(1).eq(BRAIN) {
        return;
    }
    let cwd = std::env::current_dir().unwrap();
    if Path::new("before-ready").exists() {
        let _guard = prepared(&cwd);
        std::thread::sleep(LIMIT * 2);
        return;
    }
    if Path::new("before-watch").exists() {
        let guard = prepared(&cwd);
        guard.control.set_nonblocking(false).unwrap();
        let socket = OwnedFd::from(guard.control.try_clone().unwrap());
        let _held = platform::spawn_lock();
        let error = Command::new("/bin/sh")
            .args(["-c", ": >replaced; read -r -t 6 line"])
            .env_clear()
            .stdin(socket)
            .exec();
        panic!("replacement failed: {error}");
    }
    let guard = started(&cwd, LIMIT * 2);
    fs::write("admitted", []).unwrap();
    if Path::new("exec").exists() {
        let socket = OwnedFd::from(guard.control.try_clone().unwrap());
        let _held = platform::spawn_lock();
        let error = Command::new(std::env::current_exe().unwrap())
            .args(REPLACEMENT)
            .env_clear()
            .stdin(socket)
            .exec();
        panic!("replacement failed: {error}");
    }
    std::thread::sleep(LIMIT * 2);
}

#[test]
#[ignore = "subprocess entry: retains the control socket across exec"]
fn replacement_entry() {
    if std::env::args_os().skip(1).eq(REPLACEMENT) {
        fs::write("replaced", []).unwrap();
        std::thread::sleep(LIMIT * 2);
    }
}

#[test]
fn a_different_parent_image_before_the_watch_cannot_start_a_root() {
    let dir = fixture();
    fs::write(dir.dir().join("before-watch"), []).unwrap();
    let mut brain = subprocess(BRAIN, dir.dir());
    wait_for(|| brain.try_wait().unwrap().is_some());
    wait_for(|| dir.dir().join("refused").exists());
}

#[test]
fn the_parent_rejects_a_different_guard_image_at_the_expected_pid() {
    let dir = fixture();
    fs::write(dir.dir().join("wrong-guard"), []).unwrap();
    let mut guard = prepared(dir.dir());
    let by = Instant::now() + LIMIT;
    let result = guard.send(b"marker", &|| by.checked_duration_since(Instant::now()));
    let token = super::peer(&guard.control).unwrap();
    let expected = guard.pid.as_raw_pid().cast_unsigned();
    let same = Image::same_build(&token);
    kill_process(guard.pid, Signal::KILL).unwrap();
    assert!(guard.end().unwrap().is_none());
    assert_eq!(token.pid(), expected);
    assert!(!same);
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn losing_the_brain_before_readiness_releases_the_lock_without_starting_the_cli() {
    let dir = fixture();
    let lock = dir.dir().join("lock");
    fs::write(dir.dir().join("before-ready"), []).unwrap();
    let mut brain = subprocess(BRAIN, dir.dir());
    wait_for(|| dir.dir().join("waiting").exists());
    brain.kill().unwrap();
    wait_for(|| brain.try_wait().unwrap().is_some());
    assert!(claude::lock(&lock).is_none());
    fs::write(dir.dir().join("continue"), []).unwrap();
    wait_for(|| claude::lock(&lock).is_some());
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn death_and_exec_of_the_real_parent_retire_its_group() {
    for exec in [false, true] {
        let dir = fixture();
        let lock = dir.dir().join("lock");
        if exec {
            fs::write(dir.dir().join("exec"), []).unwrap();
        }
        let mut brain = subprocess(BRAIN, dir.dir());
        wait_for(|| dir.dir().join("admitted").exists());
        if exec {
            wait_for(|| dir.dir().join("replaced").exists());
            wait_for(|| claude::lock(&lock).is_some());
            assert!(brain.try_wait().unwrap().is_none());
        } else {
            assert!(claude::lock(&lock).is_none());
        }
        brain.kill().unwrap();
        wait_for(|| brain.try_wait().unwrap().is_some());
        assert!(claude::lane_lock(&lock, &|| true).is_some());
    }
}
