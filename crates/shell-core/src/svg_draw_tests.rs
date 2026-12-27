use std::io::{ErrorKind, PipeReader, PipeWriter, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::{
    DrawError, Exit, Fit, Refusal, Slot, SvgWorker, draw_in_worker, exchange, retire, unstarted,
};
use crate::svg_check::{CheckedSvg, check};
use crate::worker::{Cancel, End, Stop};

/// A whole reply: a picture of one pixel.
const DRAWN: [u8; 13] = [0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 2, 3, 4];
const SOON: Duration = Duration::from_secs(30);

fn source() -> CheckedSvg<'static> {
    check(r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#).unwrap()
}

fn fit() -> Fit {
    Fit::new([4, 4], 1.0).unwrap()
}

/// The worker's ends of its stdin and, unless it has closed it, its stdout.
type Ends = (PipeReader, Option<PipeWriter>);

/// A worker played by the test. It holds its ends of the pipes until it's ended, and its process
/// is gone once `gone` is set, by itself or by the test.
#[derive(Clone)]
struct Fake {
    ends: Arc<Mutex<Option<Ends>>>,
    ended: Arc<AtomicBool>,
    gone: Arc<AtomicBool>,
    succeeds: bool,
}

impl End for Fake {
    fn end(&self) {
        self.ended.store(true, Ordering::SeqCst);
        drop(self.ends.lock().unwrap().take());
    }

    fn ended_within(&self, wait: Duration) -> bool {
        let gone = self.gone.load(Ordering::SeqCst);
        if !gone {
            std::thread::sleep(wait);
        }
        gone
    }
}

impl Exit for Fake {
    fn succeeded(&self) -> bool {
        self.succeeds
    }
}

/// How a played worker behaves after writing its reply.
#[derive(Clone, Copy)]
struct Plays {
    reply: &'static [u8],
    closes: bool,
    exits: bool,
    succeeds: bool,
}

const WELL: Plays = Plays {
    reply: &DRAWN,
    closes: true,
    exits: true,
    succeeds: true,
};

/// The picture's size or the error, whether the worker was ended during the exchange, and how
/// long that took; fails if it hasn't returned in 10 s.
fn run(plays: Plays, svg: String, stop: Stop) -> (Result<[u32; 2], DrawError>, bool, Duration) {
    let (worker_in, stdin) = std::io::pipe().unwrap();
    let (stdout, mut worker_out) = std::io::pipe().unwrap();
    worker_out.write_all(plays.reply).unwrap();
    let ends = (worker_in, (!plays.closes).then_some(worker_out));
    let fake = Fake {
        ends: Arc::new(Mutex::new(Some(ends))),
        ended: Arc::default(),
        gone: Arc::new(AtomicBool::new(plays.exits)),
        succeeds: plays.succeeds,
    };
    let (sent, outcome) = mpsc::channel();
    let started = Instant::now();
    std::thread::spawn(move || {
        let drawn = exchange(stdin, stdout, &fake, &svg, fit(), &stop);
        let drawn = drawn.map(|picture| picture.size());
        sent.send((drawn, fake.ended.load(Ordering::SeqCst)))
            .unwrap();
    });
    let (drawn, ended) = outcome.recv_timeout(Duration::from_secs(10)).unwrap();
    (drawn, ended, started.elapsed())
}

fn within(time: Duration) -> Stop {
    Stop {
        deadline: Instant::now() + time,
        cancel: Cancel::new(),
    }
}

fn small() -> String {
    source().source().to_owned()
}

/// More than any pipe's buffer, so a worker that doesn't read it blocks the writer.
fn large() -> String {
    " ".repeat(kumochi_svg_draw::SOURCE_CAP)
}

#[test]
fn a_whole_reply_counts_only_with_a_clean_exit() {
    let refused = Plays {
        reply: &[3],
        ..WELL
    };
    let failed = Plays {
        succeeds: false,
        ..WELL
    };
    let failed_refusal = Plays {
        succeeds: false,
        ..refused
    };
    for (plays, result) in [
        (WELL, Ok([1, 1])),
        (refused, Err(DrawError::Refused(Refusal::Incomplete))),
        (failed, Err(DrawError::Lost)),
        (failed_refusal, Err(DrawError::Lost)),
    ] {
        assert_eq!(run(plays, small(), within(SOON)).0, result);
    }
}

/// Sealing gives its worker more time after its reply and then takes the reply anyway; drawing
/// doesn't.
#[test]
fn one_deadline_covers_the_write_the_read_and_the_exit() {
    let time = Duration::from_millis(300);
    let lingers = Plays {
        exits: false,
        ..WELL
    };
    let silent = Plays {
        reply: &[],
        closes: false,
        ..lingers
    };
    for (name, plays, svg) in [
        ("never reads", WELL, large()),
        ("never replies", silent, small()),
        ("never exits", lingers, small()),
    ] {
        let started = Instant::now();
        let (drawn, ..) = run(plays, svg, within(time));
        let took = started.elapsed();
        assert_eq!(drawn, Err(DrawError::TimedOut), "{name}");
        assert!(took >= time, "{name}: {took:?}");
        assert!(took < Duration::from_secs(2), "{name}: {took:?}");
    }
}

/// A drawing that ran out of time is tried again, and what is known to fail isn't.
#[test]
fn a_known_failure_stays_one_past_the_deadline() {
    let refused = Plays {
        reply: &[3],
        exits: false,
        ..WELL
    };
    let (drawn, ..) = run(refused, small(), within(Duration::from_millis(300)));
    assert_eq!(drawn, Err(DrawError::Refused(Refusal::Incomplete)));

    let late = within(Duration::ZERO);
    for (kind, why) in [
        (ErrorKind::Interrupted, DrawError::TimedOut),
        (ErrorKind::PermissionDenied, DrawError::Unavailable),
    ] {
        assert_eq!(unstarted(&kind.into(), &late), why);
    }
    let gave_up = ErrorKind::Interrupted.into();
    assert_eq!(unstarted(&gave_up, &within(SOON)), DrawError::Unavailable);
    late.cancel.cancel();
    assert_eq!(unstarted(&gave_up, &late), DrawError::Cancelled);
}

#[test]
fn a_reply_with_bytes_after_it_or_out_of_bounds_ends_the_worker_at_once() {
    const TRAILING: [u8; 14] = [0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 2, 3, 4, 5];
    const WIDE: [u8; 9] = [0, 5, 0, 0, 0, 1, 0, 0, 0];
    for reply in [&TRAILING[..], &WIDE, &[9], &DRAWN[..12]] {
        let (drawn, ended, took) = run(Plays { reply, ..WELL }, small(), within(SOON));
        assert_eq!((drawn, ended), (Err(DrawError::Lost), true), "{reply:?}");
        assert!(took < Duration::from_secs(5), "{took:?}");
    }
}

#[test]
fn a_cancel_stops_a_drawing_at_once_even_after_its_reply() {
    let silent = Plays {
        reply: &[],
        closes: false,
        exits: false,
        ..WELL
    };
    let lingers = Plays {
        exits: false,
        ..WELL
    };
    let refused = Plays {
        reply: &[3],
        ..lingers
    };
    for plays in [silent, lingers, refused] {
        let stop = within(SOON);
        let cancel = stop.cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            cancel.cancel();
        });
        let (drawn, _, took) = run(plays, small(), stop);
        assert_eq!(drawn, Err(DrawError::Cancelled));
        assert!(took < Duration::from_secs(5), "{took:?}");
    }
}

/// A worker whose end fails keeps its pipes open, here for a while: the call returns once they
/// close, never with a picture, and the slot is still held until the process is gone.
#[test]
fn a_worker_whose_end_fails_gives_no_picture_and_keeps_its_slot() {
    /// Its end is refused; the test closes its pipes later.
    #[derive(Clone)]
    struct Stubborn(Fake);

    impl End for Stubborn {
        fn end(&self) {
            self.0.ended.store(true, Ordering::SeqCst);
        }

        fn ended_within(&self, wait: Duration) -> bool {
            self.0.ended_within(wait)
        }
    }

    impl Exit for Stubborn {
        fn succeeded(&self) -> bool {
            false
        }
    }

    static SLOT: Slot = Slot::new();
    assert!(SLOT.take());
    let (worker_in, stdin) = std::io::pipe().unwrap();
    let (stdout, worker_out) = std::io::pipe().unwrap();
    let fake = Fake {
        ends: Arc::new(Mutex::new(Some((worker_in, Some(worker_out))))),
        ended: Arc::default(),
        gone: Arc::default(),
        succeeds: false,
    };
    let stubborn = Stubborn(fake.clone());
    let (sent, outcome) = mpsc::channel();
    std::thread::spawn(move || {
        let stop = within(Duration::from_millis(50));
        let drawn = exchange(stdin, stdout, &stubborn, &small(), fit(), &stop);
        retire(&SLOT, stubborn);
        sent.send(drawn.map(drop)).unwrap();
    });
    let until = Instant::now() + Duration::from_secs(5);
    while !fake.ended.load(Ordering::SeqCst) {
        assert!(Instant::now() < until, "never ended");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(outcome.recv_timeout(Duration::from_millis(100)).is_err());
    fake.end();
    let drawn = outcome.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(drawn, Err(DrawError::TimedOut));
    assert!(!SLOT.take(), "the process still runs");
    fake.gone.store(true, Ordering::SeqCst);
    while !SLOT.take() {
        assert!(Instant::now() < until, "the slot is never freed");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The worker is ended when its drawing is over, but its slot waits for the process itself.
#[test]
fn a_slot_is_freed_only_once_its_process_is_gone() {
    static SLOT: Slot = Slot::new();
    assert!(SLOT.take());
    let fake = Fake {
        ends: Arc::default(),
        ended: Arc::default(),
        gone: Arc::default(),
        succeeds: true,
    };
    retire(&SLOT, fake.clone());
    assert!(fake.ended.load(Ordering::SeqCst));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!SLOT.take(), "the process still runs");
    let worker = SvgWorker::in_profile(Path::new("no such worker"), "unused", &SLOT, SOON);
    let second = draw_in_worker(worker, source(), fit(), &Cancel::new());
    assert_eq!(second.map(drop), Err(DrawError::Busy));
    fake.gone.store(true, Ordering::SeqCst);
    let until = Instant::now() + Duration::from_secs(5);
    while !SLOT.take() {
        assert!(Instant::now() < until, "the slot is never freed");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[cfg(target_os = "macos")]
fn an_unconfirmed_start_keeps_the_slot_until_the_late_reap() {
    static SLOT: Slot = Slot::new();
    assert!(SLOT.take());
    let (end, reaped) = super::contained::Ender::pending();
    SLOT.failed_start(std::io::Error::other(super::Unreaped(end)));
    assert!(!SLOT.take(), "an end request isn't a reap");
    reaped.set(false).unwrap();
    let by = Instant::now() + Duration::from_secs(5);
    while !SLOT.take() {
        assert!(Instant::now() < by, "the late reap didn't free the slot");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_worker_that_doesnt_start_frees_its_slot_and_one_out_of_time_takes_none() {
    static SLOT: Slot = Slot::new();
    let profile = format!("KumochiTest.{}.svg.never-started", std::process::id());
    let exe = Path::new("no such worker");
    let draw = |time, cancel: &Cancel| {
        let worker = SvgWorker::in_profile(exe, &profile, &SLOT, time);
        draw_in_worker(worker, source(), fit(), cancel).map(drop)
    };
    for _ in 0..2 {
        assert_eq!(draw(SOON, &Cancel::new()), Err(DrawError::Unavailable));
    }
    #[cfg(windows)]
    kumochi_process::Container::delete(&profile).expect("the test's profile is deleted");
    assert_eq!(
        draw(Duration::ZERO, &Cancel::new()),
        Err(DrawError::TimedOut)
    );
    let cancelled = Cancel::new();
    cancelled.cancel();
    assert_eq!(draw(SOON, &cancelled), Err(DrawError::Cancelled));
}

#[test]
fn the_products_worker_has_its_own_profile_memory_and_time() {
    let worker = SvgWorker::new(Path::new("kumochid"));
    let contained = worker.contained();
    assert_eq!(
        (contained.arg, contained.memory, worker.time),
        ("--svg-worker", 268_435_456, Duration::from_secs(2))
    );
    assert_ne!(
        contained.profile,
        kumochi_protocol::constants::SEAL_CONTAINER
    );
}
