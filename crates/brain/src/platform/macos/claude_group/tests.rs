use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::os::fd::{AsFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::Path;
use std::process::{self, Command};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, getpgrp, getpid, getsid, kill_process};

use super::{Guard, Image, POLL, supervise};
use crate::engines::claude_code::lane::StandardPipes;
use crate::platform::{self, Launch, Stdio, claude};
use crate::test_support::Scratch;

const LIMIT: Duration = Duration::from_secs(8);
const GUARD: [&str; 4] = [
    "--exact",
    "platform::macos::claude_group::tests::guard_entry",
    "--ignored",
    "--test-threads=1",
];
const ROOT: [&str; 4] = [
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
    let control = UnixStream::from(io::stdin().as_fd().try_clone_to_owned().unwrap());
    let exe = std::env::current_exe().unwrap();
    let args = ROOT.map(OsString::from);
    let cwd = std::env::current_dir().unwrap();
    let env = [("FIXTURE".into(), "one=two".into())];
    let cli = Launch {
        env: &env,
        ..guard(&exe, &args, &cwd)
    };
    let pipes = [inherited(4), inherited(5), inherited(6)];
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
    let result = supervise(control, &cli, &inherited(3), pipes);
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

fn wait_for(mut ready: impl FnMut() -> bool) {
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

pub(crate) fn spawn(
    slot: &mut Option<Guard>,
    launch: &Launch<'_>,
    lock: &File,
    remaining: &dyn Fn() -> Option<Duration>,
) -> io::Result<StandardPipes> {
    let exe = std::env::current_exe()?;
    if launch.exe != exe
        || !launch.args.is_empty()
        || !launch.env.is_empty()
        || launch.stdio != Stdio::Piped
    {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let image = Image::verify(&exe, "always").ok_or(io::ErrorKind::PermissionDenied)?;
    let args = GUARD.map(OsString::from);
    let start = guard(&exe, &args, launch.cwd);
    let (input, stdin) = io::pipe()?;
    let (stdout, output) = io::pipe()?;
    let (stderr, error) = io::pipe()?;
    let files = [
        OwnedFd::from(input),
        OwnedFd::from(output),
        OwnedFd::from(error),
    ]
    .map(File::from);
    let run = slot.insert(Guard::prepare(&start, lock, files.each_ref(), remaining)?);
    let root = run.suspended(remaining)?;
    run.resume(root, &image, remaining)?;
    Ok((Some(stdin), Some(stdout), Some(stderr)))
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
    let root = run.suspended(&left).unwrap();
    run.resume(root, &image, &left).unwrap();
    drop(lock);
    assert_eq!(run.wait(by).unwrap().code(), Some(17));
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
    assert_eq!(
        platform::spawn_if(&guard(&exe, &[], Path::new("/")), &|| Some(LIMIT))
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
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
    let guard = prepared(cwd);
    let by = Instant::now() + LIMIT;
    let left = || by.checked_duration_since(Instant::now());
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
fn a_root_that_exits_alone_reports_its_own_status() {
    let dir = fixture();
    let guard = started(dir.dir(), LIMIT);
    fs::write(dir.dir().join("release"), []).unwrap();
    assert_eq!(guard.wait(Instant::now() + LIMIT).unwrap().code(), Some(0));
    assert!(claude::lock(&dir.dir().join("lock")).is_some());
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
    assert_eq!(ended.unwrap().signal(), Some(libc::SIGKILL));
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
    assert_eq!(guard.end().unwrap().signal(), Some(libc::SIGKILL));
    assert!(claude::lock(&dir.dir().join("lock")).is_some());
}

#[test]
fn a_late_grant_is_refused_without_losing_custody() {
    let dir = fixture();
    let (mut guard, pid) = pending(dir.dir());
    let image = Image::verify(&std::env::current_exe().unwrap(), "always").unwrap();
    wait_for(|| super::exited(guard.pid).unwrap());
    assert!(guard.resume(pid, &image, &|| Some(LIMIT)).is_err());
    assert_eq!(guard.end().unwrap().signal(), Some(libc::SIGKILL));
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn an_expired_grant_gets_no_resume_ack() {
    let dir = fixture();
    let (mut guard, _) = pending(dir.dir());
    guard.control.write_all(&1_u64.to_ne_bytes()).unwrap();
    let by = Instant::now() + LIMIT;
    let answer = super::receive::<1>(&guard.control, &|| {
        by.checked_duration_since(Instant::now())
    });
    assert_eq!(answer.unwrap(), [0]);
    assert_eq!(guard.end().unwrap().signal(), Some(libc::SIGKILL));
    assert!(!dir.dir().join("entered").exists());
}

#[test]
fn a_job_control_stop_is_not_an_exit() {
    let dir = fixture();
    fs::write(dir.dir().join("pause"), []).unwrap();
    let guard = started(dir.dir(), LIMIT);
    assert!(!guard.exits_within(Duration::from_millis(300)).unwrap());
    assert_eq!(guard.end().unwrap().signal(), Some(libc::SIGKILL));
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
    assert!(guard.wait(Instant::now()).unwrap().code().is_none());
    assert!(claude::lock(&dir.dir().join("lock")).is_some());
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
