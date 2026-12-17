//! The helpers lock and its gate through the real spawn: a leaf holds the lock on 4 whatever its
//! brain does, and the gate opens only on a free lock.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use super::{HelpersLock, Job, faults, lock};
use crate::runtime::Stage;
use crate::startup::parent_bound::gate::admitting;
use crate::startup::parent_bound::{HelpersGate, joined};
use crate::test_support::Scratch;

const BOUND: Duration = Duration::from_secs(10);
const SPEECH: &str = crate::SPEECH_WORKER;
const BRAIN: &str = "KUMOCHI_HELPERS_TEST_BRAIN";
const HERE: &str = "platform::process::macos::helpers_tests::";

/// The lock file and an executable leaf image in a fresh scratch folder.
fn fixture(label: &str, leaf: &str) -> (Scratch, PathBuf, PathBuf) {
    let scratch = Scratch::new(label);
    std::fs::create_dir_all(scratch.dir()).expect("scratch");
    let lock = scratch.dir().join("edition.helpers.lock");
    let image = scratch.dir().join("leaf");
    std::fs::write(&image, format!("#!/bin/sh\n{leaf}")).expect("the leaf image");
    std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o700)).expect("executable");
    (scratch, lock, image)
}

fn open(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .expect("the lock file")
}

fn held(path: &Path) -> HelpersLock {
    HelpersLock::try_hold(open(path)).expect("a free lock")
}

/// Whether a fresh open of `path` still finds its lock taken.
fn busy(path: &Path) -> bool {
    matches!(
        open(path).try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    )
}

fn frees_within(path: &Path, bound: Duration) -> bool {
    let by = Instant::now() + bound;
    while busy(path) {
        if Instant::now() >= by {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

/// A production job starts only the image it recorded, with one argument naming a leaf role; the
/// leaf gets the lock on 4 and nothing on 3 or 5. Mutation: drop the image check.
#[test]
fn an_admitted_job_starts_only_its_own_image_in_a_leaf_role() {
    let leaf =
        "[ -e /dev/fd/4 ] && [ ! -e /dev/fd/3 ] && [ ! -e /dev/fd/5 ] && printf '%s' \"$1\"\n";
    let (_scratch, path, image) = fixture("helpers-launch", leaf);
    let job = Job::admitted(held(&path), image.clone()).expect("the job");
    let foreign = Path::new("/bin/sh");
    for (exe, arg) in [
        (foreign, SPEECH),
        (image.as_path(), "--screen"),
        (image.as_path(), ""),
    ] {
        assert_eq!(
            Job::spawn_piped(exe, arg, &[&job])
                .map(drop)
                .map_err(|error| error.kind()),
            Err(ErrorKind::Unsupported),
            "{exe:?} {arg:?}"
        );
    }
    let (helper, mut pipes) = Job::spawn_piped(&image, SPEECH, &[&job]).expect("a leaf");
    assert!(helper.exits_within(BOUND).expect("the wait"));
    let mut out = String::new();
    pipes.stdout.read_to_string(&mut out).expect("its output");
    assert_eq!(
        (helper.exit_code().expect("its code"), out.as_str()),
        (0, SPEECH)
    );
}

/// Stands in for a brain when the parent test runs it: holds the lock, starts one leaf, prints its
/// pid and exits without its job's cleanup, as a crashed brain would.
fn brain_child(scratch: &Path) {
    let path = scratch.join("edition.helpers.lock");
    let job = Job::admitted(held(&path), scratch.join("leaf")).expect("the job");
    let (helper, _pipes) =
        Job::spawn_piped(&scratch.join("leaf"), SPEECH, &[&job]).expect("a leaf");
    println!("leaf={}", helper.pid());
    // The leaf stops itself or sleeps; either way it is running or stopped when the brain goes.
    std::thread::sleep(Duration::from_millis(200));
    std::process::exit(0);
}

#[expect(
    clippy::disallowed_methods,
    reason = "the brain stand-in is spawned under the shared spawn lock"
)]
fn run_brain(test: &str, scratch: &Path) -> libc::pid_t {
    let spawning = crate::platform::spawn_lock();
    let child = Command::new(std::env::current_exe().expect("the test binary"))
        .args(["--exact", &format!("{HERE}{test}"), "--nocapture"])
        .env(BRAIN, scratch)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the brain stand-in");
    drop(spawning);
    let output = child.wait_with_output().expect("its output");
    assert!(output.status.success(), "the brain stand-in exited 0");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("leaf="))
        .and_then(|pid| pid.parse().ok())
        .expect("the leaf's pid")
}

/// A leaf whose brain is gone, running or stopped, keeps the edition's helpers lock, so a second
/// root's gate stays shut; once the leaf ends the lock frees at the next try. Mutation: no lock on
/// 4 in the leaf.
#[test]
fn a_leaf_keeps_the_lock_after_its_brain_is_gone_running_or_stopped() {
    if let Some(scratch) = std::env::var_os(BRAIN) {
        brain_child(Path::new(&scratch));
        return;
    }
    for (label, leaf) in [
        ("helpers-running", "exec /bin/sleep 30\n"),
        ("helpers-stopped", "kill -STOP $$\nexec /bin/sleep 30\n"),
    ] {
        let (scratch, path, _) = fixture(label, leaf);
        let pid = run_brain(
            "a_leaf_keeps_the_lock_after_its_brain_is_gone_running_or_stopped",
            scratch.dir(),
        );
        let kept = busy(&path);
        // SAFETY: the stand-in's own leaf, now orphaned; a plain signal by pid.
        let killed = unsafe { libc::kill(pid, libc::SIGKILL) };
        assert!(kept, "{label}: the leaf still holds the lock");
        assert_eq!(killed, 0, "{label}: the leaf was still there");
        assert!(
            frees_within(&path, BOUND),
            "{label}: its end frees the lock"
        );
    }
}

/// A gate on a busy lock runs no start until the lock frees, then runs each with a live job, at once
/// once open; after teardown no start runs, and the job refuses workers.
#[test]
fn a_gate_opens_only_on_a_free_lock_and_never_after_teardown() {
    let (_scratch, path, image) = fixture("helpers-gate", "exec /bin/sleep 30\n");
    let other = open(&path);
    other.try_lock().expect("another root holds the lock");
    let retry = Duration::from_millis(20);
    let gate = HelpersGate::open(admitting(open(&path), image.clone()), retry).expect("the gate");
    let (sent, ran) = mpsc::channel();
    let first = sent.clone();
    gate.when_open(Box::new(move |job| {
        first.send(job.is_shut_down()).expect("sent");
    }));
    assert!(
        ran.recv_timeout(Duration::from_millis(200)).is_err(),
        "shut while busy"
    );
    drop(other);
    assert_eq!(
        ran.recv_timeout(BOUND),
        Ok(false),
        "open once the lock frees"
    );
    gate.when_open(Box::new(move |job| {
        sent.send(job.is_shut_down()).expect("sent");
    }));
    assert_eq!(ran.recv_timeout(BOUND), Ok(false), "at once while open");

    let job = gate.stop().expect("the gate made the job");
    assert!(job.is_shut_down(), "teardown refuses new workers");
    assert_eq!(
        Job::spawn_piped(&image, SPEECH, &[&job])
            .map(drop)
            .map_err(|error| error.kind()),
        Err(ErrorKind::Other),
        "a refusing job starts nothing"
    );
    let late = HelpersGate::open(admitting(open(&path), image), retry).expect("a second gate");
    let (sent, ran) = mpsc::channel();
    late.when_open(Box::new(move |_| sent.send(()).expect("sent")));
    assert!(late.stop().is_none(), "the held lock kept it shut");
    drop(job);
    assert!(frees_within(&path, BOUND), "the job's end frees the lock");
    assert!(
        ran.recv_timeout(Duration::from_millis(200)).is_err(),
        "no start after teardown"
    );
}

/// A retirement that reports short but whose leaves were reaped still confirms the join.
/// Mutation: the join decides from the retirement's result.
#[test]
fn a_retirement_short_of_its_target_still_confirms_a_reaped_join() {
    let (_scratch, path, image) = fixture("helpers-late", "exec /bin/sleep 30\n");
    let job = Arc::new(Job::admitted(held(&path), image.clone()).expect("the job"));
    let (_helper, _pipes) = Job::spawn_piped(&image, SPEECH, &[&job]).expect("a leaf");
    job.refuse();
    let retire = Arc::clone(&job);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    let stage = runtime.block_on(async move {
        let retiring = tokio::task::spawn_blocking(move || {
            retire
                .retire_by(Instant::now() + BOUND)
                .and(Err(ErrorKind::TimedOut.into()))
        });
        joined(job, retiring).await
    });
    assert_eq!(stage, Stage::Confirmed);
}

/// A reap that lands only after the retirement's target is seen at the next look. Mutation: the
/// look reads only the reaps already recorded.
#[test]
fn a_reap_after_the_target_is_seen_at_the_next_look() {
    let (_scratch, path, image) = fixture("helpers-reap", "exec /bin/sleep 30\n");
    let job = Job::admitted(held(&path), image.clone()).expect("the job");
    let (_helper, _pipes) = Job::spawn_piped(&image, SPEECH, &[&job]).expect("a leaf");
    let _ = job.retire_by(Instant::now());
    let by = Instant::now() + BOUND;
    while job.all_reaped().is_err() && Instant::now() < by {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(job.all_reaped().map_err(|error| error.kind()), Ok(()));
}

/// A leaf the retirement couldn't end fails the join. Mutation: the join counts a running child as
/// ended.
#[test]
fn a_leaf_left_running_fails_the_join() {
    let (_scratch, path, image) = fixture("helpers-unreaped", "exec /bin/sleep 30\n");
    let job = Job::admitted(held(&path), image.clone()).expect("the job");
    let (helper, _pipes) = Job::spawn_piped(&image, SPEECH, &[&job]).expect("a leaf");
    let pid = libc::pid_t::try_from(helper.pid()).expect("a pid fits");
    lock(&faults::REFUSED).push(pid);
    let retired = job.retire_by(Instant::now() + Duration::from_millis(50));
    let joined = job.all_reaped().map_err(|error| error.kind());
    lock(&faults::REFUSED).retain(|&other| other != pid);
    job.terminate().expect("ended for the next test");
    assert_eq!(
        retired.map_err(|error| error.kind()),
        Err(ErrorKind::PermissionDenied)
    );
    assert_eq!(joined, Err(ErrorKind::TimedOut), "unreaped at the join");
}
