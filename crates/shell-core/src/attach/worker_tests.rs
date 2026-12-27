use std::io::{PipeReader, PipeWriter, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use super::{End, Fit, INPUT_CAP, Refusal, SealError, SealWorker, exchange, seal_in_worker};
use crate::attach::SealCancel;
use crate::worker::Stop;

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
    result: Result<[u32; 2], SealError>,
    ended: bool,
    took: Duration,
}

/// Runs the exchange against a worker that has written its reply and, if it `closes`, closed
/// its stdout, failing if the call hasn't returned in 10 s.
fn run(worker: Worker, input: usize, within: Duration) -> Run {
    run_cancelled(worker, input, within, None)
}

/// [`run`], cancelled after `cancelled` when there is one.
fn run_cancelled(
    worker: Worker,
    input: usize,
    within: Duration,
    cancelled: Option<Duration>,
) -> Run {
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
    let stop = Stop {
        deadline: started + within,
        cancel: SealCancel::new(),
    };
    if let Some(wait) = cancelled {
        let cancel = stop.cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            cancel.cancel();
        });
    }
    std::thread::spawn(move || {
        let input = vec![7; input];
        let result = exchange(stdin, stdout, &fake, Fit::Default, &input, &stop);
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
    assert_eq!((run.result, run.ended), (Err(SealError::Lost), true));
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
    assert_eq!((run.result, run.ended), (Err(SealError::TimedOut), true));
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
    assert_eq!((run.result, run.ended), (Err(SealError::TimedOut), true));
    assert!(run.took >= Duration::from_millis(300), "{:?}", run.took);
}

#[test]
fn a_cancel_ends_a_silent_worker_at_once() {
    let run = run_cancelled(
        Worker {
            reply: &[],
            closes: false,
            exits: false,
        },
        LARGE,
        Duration::from_secs(30),
        Some(Duration::from_millis(50)),
    );
    assert_eq!((run.result, run.ended), (Err(SealError::Cancelled), true));
    assert!(run.took < Duration::from_secs(5), "{:?}", run.took);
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
fn a_complete_seal_rejected_at_exit_is_never_published() {
    struct Refused(AtomicBool);

    impl End for Refused {
        fn end(&self) {
            self.0.store(true, Ordering::SeqCst);
        }
        fn ended_within(&self, _: Duration) -> bool {
            true
        }
        fn accept_seal(&self, _: &Stop, _: Duration) -> bool {
            false
        }
    }

    let end = Refused(AtomicBool::new(false));
    let stop = Stop {
        deadline: Instant::now() + Duration::from_secs(5),
        cancel: SealCancel::new(),
    };
    let sealed = exchange(
        std::io::sink(),
        &SEALED[..],
        &end,
        Fit::Default,
        b"x",
        &stop,
    );
    assert_eq!(sealed.map(drop), Err(SealError::Lost));
    assert!(end.0.load(Ordering::SeqCst));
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
    let profile = format!("KumochiTest.{}.over-cap", std::process::id());
    let missing = SealWorker::in_profile(Path::new("no such worker"), &profile);
    let cancel = SealCancel::new();
    let sealed = seal_in_worker(
        missing,
        Fit::Default,
        &vec![0; INPUT_CAP + 1],
        deadline,
        &cancel,
    );
    assert_eq!(
        sealed.map(drop),
        Err(SealError::Refused(Refusal::InputTooLarge))
    );
    let at_cap = seal_in_worker(
        missing,
        Fit::Default,
        &vec![0; INPUT_CAP],
        deadline,
        &cancel,
    );
    #[cfg(windows)]
    kumochi_process::Container::delete(&profile).expect("the test's profile is deleted");
    assert_eq!(at_cap.map(drop), Err(SealError::Unavailable));
}

#[test]
fn a_seal_out_of_time_or_cancelled_starts_no_worker() {
    let profile = format!("KumochiTest.{}.never-started", std::process::id());
    let worker = SealWorker::in_profile(Path::new("no such worker"), &profile);
    let late = seal_in_worker(
        worker,
        Fit::Default,
        b"x",
        Instant::now(),
        &SealCancel::new(),
    );
    assert_eq!(late.map(drop), Err(SealError::TimedOut));
    let cancel = SealCancel::new();
    cancel.cancel();
    let soon = Instant::now() + Duration::from_secs(5);
    let cancelled = seal_in_worker(worker, Fit::Default, b"x", soon, &cancel);
    assert_eq!(cancelled.map(drop), Err(SealError::Cancelled));
}

#[cfg(not(windows))]
#[test]
fn sealing_fails_closed_without_a_contained_worker() {
    let deadline = Instant::now() + Duration::from_secs(5);
    let worker = SealWorker::in_profile(Path::new("kumochid"), "KumochiTest.never-started");
    let sealed = seal_in_worker(
        worker,
        Fit::Default,
        b"\x89PNG",
        deadline,
        &SealCancel::new(),
    );
    assert_eq!(sealed.map(drop), Err(SealError::Unavailable));
}

/// A sealed image is kept out of the shell's crash dumps while it's held. Mutation: no
/// The reply's JPEG buffer is kept out of the shell's crash dumps before its first byte is read.
/// Mutation: no registration.
#[test]
fn a_sealed_image_is_kept_out_of_crash_dumps_from_its_first_byte() {
    let mut asked = None;
    let sealed =
        kumochi_attach_seal::worker::read_reply_in(&mut &SEALED[..], Fit::Default, |len| {
            let jpeg = super::excluded(len)?;
            asked = Some((len, jpeg.excluded(), jpeg.iter().all(|byte| *byte == 0)));
            Ok(jpeg)
        })
        .expect("a whole reply")
        .expect("sealed");
    assert_eq!(asked, Some((2, cfg!(windows), true)));
    assert_eq!(sealed.jpeg(), [0xFF, 0xD8]);
}
