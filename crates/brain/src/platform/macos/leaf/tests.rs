use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::watch;

use super::super::parent::ParentWatch;
use super::super::speech_package::tests::package;
use super::channel::{Nonce, grant};
use super::{AuditToken, Channel, LeafRole, Refusal, Seat, exchange, io};
use super::{Unconfirmed, Verdict, end, end_on_verdict};

const BOUND: Duration = Duration::from_secs(5);
const KILLED_BRAIN: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(100);
/// A fixture worker the bond failed to end leaves by itself after this, so nothing leaks.
const WORKER_LIFETIME: Duration = Duration::from_secs(30);
const ROLE: LeafRole = LeafRole::Speech;
const PARENT: u32 = 42;
const LAUNCH: u64 = 0x1234_5678_90ab_cdef;
const NONCE: Nonce = [0xab; 16];

fn token(pid: u32, version: u32) -> AuditToken {
    let mut bytes = [0; 32];
    bytes[20..24].copy_from_slice(&pid.to_ne_bytes());
    bytes[28..32].copy_from_slice(&version.to_ne_bytes());
    AuditToken(bytes)
}

fn transcript(
    (parent, role): (u32, LeafRole),
    reply: &[u8],
    peer: impl FnMut(&UnixStream) -> io::Result<AuditToken>,
    verify: impl FnOnce(&AuditToken) -> bool,
    terminal: impl FnOnce() -> Result<bool, Refusal>,
) -> (Result<Seat, Refusal>, Vec<u8>) {
    let (leaf, mut brain) = UnixStream::pair().unwrap();
    brain.set_read_timeout(Some(BOUND)).unwrap();
    brain.write_all(reply).unwrap();
    brain.shutdown(Shutdown::Write).unwrap();
    let scratch = crate::scratch::dir("leaf-transcript");
    let seat = exchange(
        Channel::new(leaf, Instant::now() + BOUND),
        (parent, role),
        NONCE,
        peer,
        || {
            assert_eq!(role, LeafRole::Speech);
            Ok(package(&scratch, "Test.app"))
        },
        verify,
        terminal,
    );
    let mut out = Vec::new();
    brain.read_to_end(&mut out).unwrap();
    (seat, out)
}

fn only_hello(out: &[u8]) {
    assert_eq!(out.len(), 17, "no acknowledgment or worker output");
    assert_eq!(out[0], 1);
    assert_eq!(out[1..], NONCE);
}

pub(in crate::platform::macos) fn refusal_after_parent_event(
    decision: &super::DecisionWatch,
    trigger: impl FnOnce(),
) -> Box<dyn FnOnce()> {
    let pid = decision.pid();
    let (result, out) = transcript(
        (pid, ROLE),
        &grant(NONCE, ROLE, LAUNCH),
        |_| Ok(token(pid, 1)),
        |_| {
            trigger();
            true
        },
        || super::parent_ended(decision),
    );
    only_hello(&out);
    Box::new(move || {
        super::admit_or_exit(result);
        panic!("a recorded terminal parent event earned a seat");
    })
}

#[test]
fn speech_admission_refuses_an_unbundled_image_before_the_parent_code_check() {
    let (leaf, mut brain) = UnixStream::pair().unwrap();
    brain.set_read_timeout(Some(BOUND)).unwrap();
    brain.write_all(&grant(NONCE, ROLE, LAUNCH)).unwrap();
    brain.shutdown(Shutdown::Write).unwrap();
    let result = exchange(
        Channel::new(leaf, Instant::now() + BOUND),
        (PARENT, ROLE),
        NONCE,
        |_| Ok(token(PARENT, 1)),
        std::env::current_exe,
        |_| panic!("asked macOS about the parent before checking the package"),
        || Ok(false),
    );
    assert_eq!(result, Err(Refusal::Unverified));
    let mut out = Vec::new();
    brain.read_to_end(&mut out).unwrap();
    only_hello(&out);
}

#[test]
fn wrong_or_unreadable_peer_never_reaches_code_validation() {
    for who in [
        Ok(token(PARENT + 1, 1)),
        Err(io::ErrorKind::NotConnected.into()),
    ] {
        let mut who = Some(who);
        let (seat, out) = transcript(
            (PARENT, ROLE),
            &grant(NONCE, ROLE, LAUNCH),
            |_| who.take().expect("refused after the first observation"),
            |_| panic!("an unverified peer reaches the code check"),
            || panic!("nothing can be decided"),
        );
        assert_eq!(seat, Err(Refusal::Unverified));
        only_hello(&out);
    }
}

#[test]
fn code_nonce_role_build_and_record_shape_must_all_agree() {
    let record = grant(NONCE, ROLE, LAUNCH);
    let mut wrong = [record; 4];
    wrong[0] = grant([0xcd; 16], ROLE, LAUNCH);
    wrong[1][17] = 2; // another role
    wrong[2][26] ^= 1; // another build
    wrong[3][0] = 1; // a Hello isn't an Admit
    let rejects = |role, reply: &[u8], signed| {
        let (seat, out) = transcript(
            (PARENT, role),
            reply,
            |_| Ok(token(PARENT, 1)),
            |_| signed,
            || panic!("agreement is required"),
        );
        assert_eq!(seat, Err(Refusal::Unverified));
        only_hello(&out);
    };
    for role in [LeafRole::Speech, LeafRole::Screen] {
        rejects(role, &grant(NONCE, role, LAUNCH), false);
    }
    for record in wrong {
        rejects(ROLE, &record, true);
    }
    rejects(ROLE, &[], true);
    rejects(ROLE, &record[..record.len() - 1], true);
}

#[test]
fn the_last_look_requires_the_same_live_execution() {
    let record = grant(NONCE, ROLE, LAUNCH);
    for (later, observed_end, refusal) in [
        (Ok(token(PARENT, 2)), false, Refusal::Unverified),
        (Ok(token(PARENT + 1, 1)), false, Refusal::Unverified),
        (Ok(token(PARENT, 1)), true, Refusal::ParentEnded),
        (
            Err(io::ErrorKind::NotConnected.into()),
            true,
            Refusal::ParentEnded,
        ),
    ] {
        let mut tokens = [Ok(token(PARENT, 1)), later].into_iter();
        let (seat, out) = transcript(
            (PARENT, ROLE),
            &record,
            |_| tokens.next().unwrap(),
            |_| true,
            || Ok(observed_end),
        );
        assert_eq!(seat, Err(refusal));
        assert_eq!(refusal.status(), if observed_end { 70 } else { 76 });
        only_hello(&out);
    }
}

#[test]
fn a_partial_admit_cannot_refresh_the_absolute_deadline() {
    let (leaf, mut brain) = UnixStream::pair().unwrap();
    let by = Instant::now() + QUIET;
    brain.write_all(&[2]).unwrap();
    assert_eq!(
        exchange(
            Channel::new(leaf, by),
            (PARENT, ROLE),
            NONCE,
            |_| panic!("partial record"),
            || panic!("partial record"),
            |_| true,
            || Ok(false)
        ),
        Err(Refusal::Unverified)
    );
    assert!(Instant::now() >= by);
    let mut out = Vec::new();
    brain.read_to_end(&mut out).unwrap();
    only_hello(&out);
}

#[test]
fn a_healthy_exchange_returns_the_launch_and_acknowledges_the_brain() {
    let (leaf, brain) = UnixStream::pair().unwrap();
    let by = Instant::now() + BOUND;
    let scratch = crate::scratch::dir("leaf-exchange");
    let launcher = thread::spawn(move || Channel::new(brain, by).admit(ROLE, LAUNCH));
    assert_eq!(
        exchange(
            Channel::new(leaf, by),
            (PARENT, ROLE),
            NONCE,
            |_| Ok(token(PARENT, 1)),
            || Ok(package(&scratch, "Test.app")),
            |_| true,
            || Ok(false)
        ),
        Ok(Seat {
            parent: token(PARENT, 1),
            role: ROLE,
            launch: LAUNCH
        })
    );
    assert_eq!(
        launcher.join().unwrap().map_err(|error| error.kind()),
        Ok(())
    );
}

#[test]
fn the_entry_refuses_when_it_does_not_own_the_inherited_socket() {
    let (leaf, _) = UnixStream::pair().unwrap();
    let misplaced = rustix::io::fcntl_dupfd_cloexec(&leaf, 5).unwrap();
    assert_eq!(super::claim(ROLE, misplaced), Err(Refusal::Unverified));
}

const BRAIN_ARGS: [&str; 4] = [
    "--exact",
    "platform::macos::leaf::tests::brain_entry",
    "--ignored",
    "--test-threads=1",
];
const WORKER_ARGS: [&str; 4] = [
    "--exact",
    "platform::macos::leaf::tests::worker_entry",
    "--ignored",
    "--test-threads=1",
];
const REFUSAL_ARGS: [&str; 4] = [
    "--exact",
    "platform::macos::leaf::tests::misplaced_socket_entry",
    "--ignored",
    "--test-threads=1",
];

#[test]
#[ignore = "subprocess entry: checks the descriptor refusal's real exit status"]
fn misplaced_socket_entry() {
    if !std::env::args_os().skip(1).eq(REFUSAL_ARGS) {
        return;
    }
    let (leaf, _) = UnixStream::pair().unwrap();
    let misplaced = rustix::io::fcntl_dupfd_cloexec(&leaf, 5).unwrap();
    super::admit(ROLE, misplaced);
    panic!("a misplaced socket earned a seat");
}

#[test]
fn the_descriptor_refusal_exits_the_entry_with_76() {
    let mut entry = Brain(spawn_fixture(REFUSAL_ARGS, Stdio::null(), Stdio::null()));
    let by = Instant::now() + BOUND;
    loop {
        if let Some(status) = entry.0.try_wait().unwrap() {
            assert_eq!(status.code(), Some(76));
            break;
        }
        assert!(Instant::now() < by, "the rejected entry must exit");
        thread::sleep(Duration::from_millis(10));
    }
}

fn bind_with(
    arm: impl FnOnce() -> Result<(u32, ParentWatch), Unconfirmed>,
    end: impl FnOnce() + Send + 'static,
) -> Result<(), Unconfirmed> {
    let (_, watch) = arm()?;
    end_on_loss(watch.receiver(), move || {
        let _held = watch;
        end();
    })
}

fn end_on_loss(
    loss: watch::Receiver<Verdict>,
    end: impl FnOnce() + Send + 'static,
) -> Result<(), Unconfirmed> {
    end_on_verdict(loss, std::future::pending(), move |_| end())
}

#[test]
fn the_admission_clock_ends_a_stalled_decision_but_not_a_seated_leaf() {
    for makes_decision in [false, true] {
        let (send, loss) = watch::channel(Verdict::Watching);
        let (decide, waiting) = tokio::sync::oneshot::channel();
        let clock = super::expire_unless_complete(Instant::now() + QUIET, waiting);
        let (ended, done) = mpsc::channel();
        if makes_decision {
            decide.send(()).unwrap();
            end_on_verdict(loss, clock, move |verdict| ended.send(verdict).unwrap()).unwrap();
            assert_eq!(done.recv_timeout(QUIET * 2), Err(RecvTimeoutError::Timeout));
            send.send_replace(Verdict::Exited);
            assert_eq!(done.recv_timeout(BOUND), Ok(Some(Verdict::Exited)));
        } else {
            end_on_verdict(loss, clock, move |verdict| ended.send(verdict).unwrap()).unwrap();
            assert_eq!(done.recv_timeout(BOUND), Ok(None));
            assert_eq!(
                decide.send(()),
                Err(()),
                "the stalled check outlived the deadline"
            );
        }
    }
}

#[test]
fn a_loss_or_a_closed_watch_ends_the_worker_and_watching_does_not() {
    for close in [false, true] {
        let (send, loss) = watch::channel(Verdict::Watching);
        let (ended, done) = mpsc::channel();
        end_on_loss(loss, move || ended.send(()).unwrap()).unwrap();
        assert_eq!(done.recv_timeout(QUIET), Err(RecvTimeoutError::Timeout));
        if close {
            drop(send);
        } else {
            send.send_replace(Verdict::Exited);
        }
        assert_eq!(done.recv_timeout(BOUND), Ok(()), "close={close}");
    }
}

#[test]
fn a_loss_seen_before_the_thread_starts_still_ends_the_worker() {
    let (send, loss) = watch::channel(Verdict::Unconfirmed(Unconfirmed::Lineage));
    let (ended, done) = mpsc::channel();
    end_on_loss(loss, move || ended.send(()).unwrap()).unwrap();
    assert_eq!(done.recv_timeout(BOUND), Ok(()));
    drop(send);
}

#[test]
fn a_failed_arm_starts_nothing_and_is_reported() {
    let (ended, done) = mpsc::channel();
    assert!(matches!(
        bind_with(
            || Err(Unconfirmed::Lineage),
            move || ended.send(()).unwrap()
        ),
        Err(Unconfirmed::Lineage)
    ));
    assert_eq!(
        done.recv_timeout(QUIET),
        Err(RecvTimeoutError::Disconnected)
    );
}

/// The worker reports once armed and then only waits out its lifetime, so the end of its output
/// within that time is the bond ending it.
struct Brain(Child);

#[expect(
    clippy::disallowed_methods,
    reason = "the spawn lock covers each fixture's launch"
)]
fn spawn_fixture(args: [&str; 4], stdin: Stdio, stdout: Stdio) -> Child {
    let _spawn = crate::platform::spawn_lock();
    Command::new(std::env::current_exe().unwrap())
        .args(args)
        .env_clear()
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::null())
        .spawn()
        .expect("start a fixture")
}

impl Brain {
    fn start() -> (Self, ChildStdout) {
        let mut child = spawn_fixture(BRAIN_ARGS, Stdio::piped(), Stdio::piped());
        let output = child.stdout.take().unwrap();
        (Self(child), output)
    }
}

impl Drop for Brain {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

#[test]
fn native_a_worker_ends_soon_after_its_brain_is_killed() {
    let (mut brain, output) = Brain::start();
    let (lines, read) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            drop(lines.send(line.ok()));
        }
        drop(lines.send(None));
    });
    loop {
        let line = read
            .recv_timeout(BOUND)
            .expect("the worker reports in")
            .expect("the worker armed before its output ended");
        // libtest's unterminated "test ... " line shares the pipe, so the marker can follow it.
        if line.ends_with("armed") {
            break;
        }
    }
    assert_eq!(
        read.recv_timeout(QUIET),
        Err(RecvTimeoutError::Timeout),
        "an armed worker outlives its bind while its brain lives"
    );

    let killed = Instant::now();
    brain.0.kill().unwrap();
    brain.0.wait().unwrap();
    loop {
        match read.recv_timeout(KILLED_BRAIN.saturating_sub(killed.elapsed())) {
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                panic!("the worker outlived its brain by {KILLED_BRAIN:?}")
            }
        }
    }
    eprintln!("worker ended {:?} after its brain's kill", killed.elapsed());
}

#[test]
#[ignore = "entry for the fixture brain; not a standalone test"]
fn brain_entry() {
    if !std::env::args_os().skip(1).eq(BRAIN_ARGS) {
        return;
    }
    let mut worker = spawn_fixture(WORKER_ARGS, Stdio::null(), Stdio::inherit());
    // Only a live brain can see its worker end early; the end of the shared output can't.
    thread::spawn(move || {
        let status = worker.wait().expect("wait for the fixture worker");
        drop(std::io::stdout().write_all(format!("worker exited {status}\n").as_bytes()));
    });
    drop(std::io::stdin().read(&mut [0]));
}

#[test]
#[ignore = "entry for the fixture worker; not a standalone test"]
fn worker_entry() {
    if !std::env::args_os().skip(1).eq(WORKER_ARGS) {
        return;
    }
    let mut out = std::io::stdout();
    let Ok(()) = bind_with(ParentWatch::arm, || end(Refusal::ParentEnded)) else {
        out.write_all(b"refused\n").unwrap();
        return;
    };
    out.write_all(b"armed\n").unwrap();
    out.flush().unwrap();
    thread::sleep(WORKER_LIFETIME);
}
