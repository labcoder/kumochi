use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use tokio::sync::watch;

use super::{Unconfirmed, Verdict, bind_to_brain, bind_with, end_on_loss};

const BOUND: Duration = Duration::from_secs(5);
const KILLED_BRAIN: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(100);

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

/// The worker writes its pid once armed and never exits on its own, so the end of its output
/// is its exit.
struct Brain {
    child: Child,
    worker: Option<Pid>,
}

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
        (
            Self {
                child,
                worker: None,
            },
            output,
        )
    }
}

impl Drop for Brain {
    fn drop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
        if let Some(worker) = self.worker
            && kill_process(worker, Signal::KILL).is_err()
        {
            eprintln!("the fixture worker was already gone");
        }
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
    let pid = loop {
        let line = read
            .recv_timeout(BOUND)
            .expect("the worker reports in")
            .expect("the worker armed before its output ended");
        // libtest's unterminated "test ... " line shares the pipe, so the marker can follow it.
        if let Some((_, pid)) = line.split_once("armed ") {
            break pid.trim().parse::<i32>().expect("a pid");
        }
    };
    brain.worker = Pid::from_raw(pid);
    assert!(brain.worker.is_some());
    assert_eq!(
        read.recv_timeout(QUIET),
        Err(RecvTimeoutError::Timeout),
        "an armed worker outlives its bind while its brain lives"
    );

    let killed = Instant::now();
    brain.child.kill().unwrap();
    brain.child.wait().unwrap();
    loop {
        match read.recv_timeout(KILLED_BRAIN.saturating_sub(killed.elapsed())) {
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                panic!("the worker outlived its brain by {KILLED_BRAIN:?}")
            }
        }
    }
    brain.worker = None;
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
    let Ok(()) = bind_to_brain() else {
        out.write_all(b"refused\n").unwrap();
        return;
    };
    out.write_all(format!("armed {}\n", std::process::id()).as_bytes())
        .unwrap();
    out.flush().unwrap();
    loop {
        thread::park();
    }
}
