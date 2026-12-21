use std::io::{PipeReader, PipeWriter, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use super::{End, Fit, INPUT_CAP, Refusal, WorkerError, exchange, seal_in_worker};

/// A whole sealed reply: a 1×1 image of two bytes.
const SEALED: [u8; 15] = [0, 1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 0xFF, 0xD8];
/// More than any pipe's buffer, so a worker that doesn't read it blocks the writer.
const LARGE: usize = 1024 * 1024;

/// A worker played by the test: it holds its ends of the pipes, reading nothing, until it is
/// ended, which closes them. `exits` says whether it would exit by itself.
struct Fake {
    ends: Mutex<Option<(PipeReader, Option<PipeWriter>)>>,
    ended: AtomicBool,
    exits: bool,
}

impl End for Fake {
    fn end(&self) {
        self.ended.store(true, Ordering::SeqCst);
        drop(self.ends.lock().expect("the ends").take());
    }

    fn ended_within(&self, _: Duration) -> bool {
        self.exits || self.ended.load(Ordering::SeqCst)
    }
}

/// What the fake worker has done before the exchange starts, and whether it would exit itself.
#[derive(Clone, Copy)]
struct Worker {
    reply: &'static [u8],
    closes: bool,
    exits: bool,
}

struct Run {
    result: Result<[u32; 2], WorkerError>,
    ended: bool,
    took: Duration,
}

/// Runs the exchange against a worker that has written its reply and, if it `closes`, closed
/// its stdout, failing if the call hasn't returned in 10 s.
fn run(worker: Worker, input: usize, within: Duration) -> Run {
    let Worker {
        reply,
        closes,
        exits,
    } = worker;
    let (worker_in, stdin) = std::io::pipe().expect("a pipe");
    let (stdout, mut worker_out) = std::io::pipe().expect("a pipe");
    worker_out
        .write_all(reply)
        .expect("the reply fits the pipe");
    let fake = Fake {
        ends: Mutex::new(Some((worker_in, (!closes).then_some(worker_out)))),
        ended: AtomicBool::new(false),
        exits,
    };
    let (sent, outcome) = mpsc::channel();
    let started = Instant::now();
    std::thread::spawn(move || {
        let input = vec![7; input];
        let result = exchange(stdin, stdout, &fake, Fit::Default, &input, started + within);
        let result = result.map(|sealed| sealed.size());
        sent.send((result, fake.ended.load(Ordering::SeqCst)))
            .expect("the test waits");
    });
    let (result, ended) = outcome
        .recv_timeout(Duration::from_secs(10))
        .expect("the exchange returns");
    Run {
        result,
        ended,
        took: started.elapsed(),
    }
}

#[test]
fn a_worker_that_breaks_its_reply_and_never_reads_is_ended_at_once() {
    let run = run(
        Worker {
            reply: &[9],
            closes: false,
            exits: false,
        },
        LARGE,
        Duration::from_secs(30),
    );
    assert_eq!((run.result, run.ended), (Err(WorkerError::Lost), true));
    assert!(run.took < Duration::from_secs(5), "{:?}", run.took);
}

#[test]
fn a_worker_that_replies_whole_but_never_reads_is_ended_at_the_deadline() {
    let run = run(
        Worker {
            reply: &SEALED,
            closes: true,
            exits: false,
        },
        LARGE,
        Duration::from_millis(300),
    );
    assert_eq!((run.result, run.ended), (Err(WorkerError::TimedOut), true));
    assert!(run.took >= Duration::from_millis(300), "{:?}", run.took);
}

#[test]
fn a_silent_worker_is_ended_at_the_deadline() {
    let run = run(
        Worker {
            reply: &[],
            closes: false,
            exits: false,
        },
        3,
        Duration::from_millis(300),
    );
    assert_eq!((run.result, run.ended), (Err(WorkerError::TimedOut), true));
    assert!(run.took >= Duration::from_millis(300), "{:?}", run.took);
}

#[test]
fn a_worker_that_lingers_after_its_reply_is_ended() {
    let run = run(
        Worker {
            reply: &SEALED,
            closes: true,
            exits: false,
        },
        3,
        Duration::from_secs(30),
    );
    assert_eq!((run.result, run.ended), (Ok([1, 1]), true));
}

#[test]
fn a_worker_that_exits_after_its_reply_is_left_alone() {
    let run = run(
        Worker {
            reply: &SEALED,
            closes: true,
            exits: true,
        },
        3,
        Duration::from_secs(30),
    );
    assert_eq!((run.result, run.ended), (Ok([1, 1]), false));
}

#[test]
fn an_input_over_the_cap_is_refused_before_any_worker_starts() {
    let deadline = Instant::now() + Duration::from_secs(5);
    let missing = Path::new("no such worker");
    let sealed = seal_in_worker(missing, Fit::Default, &vec![0; INPUT_CAP + 1], deadline);
    assert_eq!(
        sealed.map(drop),
        Err(WorkerError::Refused(Refusal::InputTooLarge))
    );
    let at_cap = seal_in_worker(missing, Fit::Default, &vec![0; INPUT_CAP], deadline);
    assert_eq!(at_cap.map(drop), Err(WorkerError::Unavailable));
}

#[cfg(not(windows))]
#[test]
fn sealing_fails_closed_without_a_contained_worker() {
    let deadline = Instant::now() + Duration::from_secs(5);
    let sealed = seal_in_worker(Path::new("kumochid"), Fit::Default, b"\x89PNG", deadline);
    assert_eq!(sealed.map(drop), Err(WorkerError::Unavailable));
}
