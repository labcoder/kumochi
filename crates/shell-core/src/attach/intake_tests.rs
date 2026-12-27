use std::io::{self, Cursor, Read};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::{
    CHUNK, INPUT_CAP, RECANCEL, Refusal, SealError, Unread, cancel_reader, read, seal_file, until,
};
use zeroize::Zeroizing;

use crate::attach::{Fit, SealCancel, SealWorker};
use crate::worker::Stop;

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

/// Stops at `deadline`, or at a cancel.
fn by(deadline: Instant) -> Stop {
    Stop {
        deadline,
        cancel: SealCancel::new(),
    }
}

/// Cancels `stop` after `wait`, from another thread.
fn cancel_after(stop: &Stop, wait: Duration) {
    let cancel = stop.cancel.clone();
    thread::spawn(move || {
        thread::sleep(wait);
        cancel.cancel();
    });
}

/// A source that must not be read: reading it fails, which no refusal below reports.
struct Untouched;

impl Read for Untouched {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("read before the length was checked"))
    }
}

/// A source that gives one chunk per read, after `wait`.
struct Slow(Duration);

impl Read for Slow {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        thread::sleep(self.0);
        into.fill(1);
        Ok(into.len())
    }
}

/// A source that fails.
struct Failing;

impl Read for Failing {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::Other.into())
    }
}

/// A source whose every other read is interrupted before it gives anything.
struct Interrupting<R> {
    inner: R,
    next: bool,
}

impl<R: Read> Read for Interrupting<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        self.next = !self.next;
        if self.next {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.inner.read(into)
    }
}

#[test]
fn a_file_is_read_whole_across_chunks() {
    let bytes: Vec<u8> = (0..3 * CHUNK + 5)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect();
    let len = u64::try_from(bytes.len()).unwrap();
    let input = read(Cursor::new(bytes.clone()), len, &by(soon())).unwrap();
    assert_eq!(*input, bytes);
}

#[test]
fn an_interrupted_read_is_read_again() {
    let bytes = vec![3; 2 * CHUNK];
    let len = u64::try_from(bytes.len()).unwrap();
    let source = Interrupting {
        inner: Cursor::new(bytes.clone()),
        next: false,
    };
    assert_eq!(*read(source, len, &by(soon())).unwrap(), bytes);
}

#[test]
fn a_file_shorter_or_longer_than_its_length_is_unreadable() {
    assert_eq!(
        read(Cursor::new([1; 10]), 11, &by(soon())).map(drop),
        Err(SealError::Unreadable(Unread::Changed))
    );
    assert_eq!(
        read(Cursor::new([1; 11]), 10, &by(soon())).map(drop),
        Err(SealError::Unreadable(Unread::Changed))
    );
    assert_eq!(
        read(Failing, 10, &by(soon())).map(drop),
        Err(SealError::Unreadable(Unread::Failed))
    );
}

#[test]
fn a_file_at_the_cap_is_read_and_one_past_it_is_refused() {
    let cap = u64::try_from(INPUT_CAP).unwrap();
    let whole = read(io::repeat(1).take(cap), cap, &by(soon())).unwrap();
    assert_eq!(whole.len(), INPUT_CAP);
    let grown = read(io::repeat(1).take(cap + 1), cap, &by(soon())).map(drop);
    assert_eq!(grown, Err(SealError::Refused(Refusal::InputTooLarge)));
}

#[test]
fn a_length_over_the_cap_or_none_is_refused_unread() {
    let cap = u64::try_from(INPUT_CAP).unwrap();
    for (len, refusal) in [
        (cap + 1, Refusal::InputTooLarge),
        (u64::MAX, Refusal::InputTooLarge),
        (0, Refusal::UnsupportedFormat),
    ] {
        assert_eq!(
            read(Untouched, len, &by(soon())).map(drop),
            Err(refusal.into()),
            "{len}"
        );
    }
}

#[test]
fn the_deadline_stops_the_read() {
    assert_eq!(
        read(Untouched, 10, &by(Instant::now())).map(drop),
        Err(SealError::TimedOut)
    );
    let len = u64::try_from(20 * CHUNK).unwrap();
    let started = Instant::now();
    let slow = read(
        Slow(Duration::from_millis(20)),
        len,
        &by(started + Duration::from_millis(100)),
    );
    assert_eq!(slow.map(drop), Err(SealError::TimedOut));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn the_deadline_stops_the_check_for_more() {
    let at = Instant::now() + Duration::from_millis(100);
    let last = read(Slow(Duration::from_millis(150)), 10, &by(at));
    assert_eq!(last.map(drop), Err(SealError::TimedOut));
}

#[test]
fn the_deadline_bounds_an_intake_that_never_returns() {
    static READING: AtomicBool = AtomicBool::new(false);
    let started = Instant::now();
    let held = until(&READING, &by(started + Duration::from_millis(100)), || {
        thread::sleep(Duration::from_secs(30));
        Ok(Zeroizing::new(vec![1]))
    });
    assert_eq!(held.map(drop), Err(SealError::TimedOut));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn an_intake_before_the_deadline_returns_its_own_answer() {
    static READING: AtomicBool = AtomicBool::new(false);
    let read = until(&READING, &by(soon()), || Ok(Zeroizing::new(vec![1, 2])));
    assert_eq!(read.map(|input| input.to_vec()), Ok(vec![1, 2]));
    let refused = until::<()>(&READING, &by(soon()), || {
        Err(SealError::Unreadable(Unread::Failed))
    });
    assert_eq!(
        refused.map(drop),
        Err(SealError::Unreadable(Unread::Failed))
    );
}

#[test]
fn an_intake_that_panics_is_unavailable() {
    static READING: AtomicBool = AtomicBool::new(false);
    let panicked = until::<()>(&READING, &by(soon()), || panic!("the intake failed"));
    assert_eq!(panicked.map(drop), Err(SealError::Unavailable));
    let after = until(&READING, &by(soon()), || Ok(Zeroizing::new(vec![1])));
    assert_eq!(after.map(|input| input.to_vec()), Ok(vec![1]));
}

#[test]
fn a_new_intake_is_busy_while_a_reader_still_runs() {
    static READING: AtomicBool = AtomicBool::new(false);
    let (began, running) = mpsc::channel::<()>();
    let (release, held) = mpsc::channel::<()>();
    let first = thread::spawn(move || {
        until::<()>(&READING, &by(soon()), move || {
            began.send(()).expect("the test listens");
            held.recv().expect("released");
            Err(SealError::Unreadable(Unread::Failed))
        })
    });
    running.recv().expect("the first reader runs");
    let (ran, started) = mpsc::channel::<()>();
    let refused = until(&READING, &by(soon()), move || {
        ran.send(()).expect("the test listens");
        Ok(Zeroizing::new(vec![1]))
    });
    assert_eq!(refused.map(drop), Err(SealError::Busy));
    assert_eq!(started.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    release.send(()).expect("the first reader still runs");
    let answered = first.join().expect("the first intake returned");
    assert_eq!(
        answered.map(drop),
        Err(SealError::Unreadable(Unread::Failed))
    );
    let again = until(&READING, &by(soon()), || Ok(Zeroizing::new(vec![2])));
    assert_eq!(again.map(|input| input.to_vec()), Ok(vec![2]));
}

#[test]
fn a_reader_started_after_the_deadline_opens_nothing() {
    static READING: AtomicBool = AtomicBool::new(false);
    let (ran, started) = mpsc::channel::<()>();
    let late = until(&READING, &by(Instant::now()), move || {
        ran.send(()).expect("the test listens");
        Ok(Zeroizing::new(vec![1]))
    });
    assert_eq!(late.map(drop), Err(SealError::TimedOut));
    assert_eq!(
        started.recv_timeout(Duration::from_secs(5)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}

#[test]
#[cfg(target_os = "macos")]
fn picture_lock_outlives_cancellation_of_a_blocked_reader() {
    use std::fs::{File, TryLockError};

    static READING: AtomicBool = AtomicBool::new(false);
    let dir = crate::scratch::dir("picture-read");
    let path = dir.join("lock");
    let witness = File::create(&path).unwrap();
    let acquire = move || {
        let file = File::open(path)?;
        file.try_lock_shared()?;
        Ok(file)
    };
    let stop = by(soon());
    let reading = stop.clone();
    let (release, held) = mpsc::channel();
    let result = until(&READING, &stop, move || {
        super::guarded(&reading, acquire, || {
            reading.cancel.cancel();
            held.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(Zeroizing::new(vec![1]))
        })
    });
    assert_eq!(result.map(drop), Err(SealError::Cancelled));
    assert!(matches!(witness.try_lock(), Err(TryLockError::WouldBlock)));
    release.send(()).unwrap();
    let deadline = soon();
    while let Err(error) = witness.try_lock() {
        assert!(matches!(error, TryLockError::WouldBlock));
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_cancel_stops_an_intake_that_never_returns_at_once() {
    static READING: AtomicBool = AtomicBool::new(false);
    let stop = by(soon());
    cancel_after(&stop, Duration::from_millis(50));
    let started = Instant::now();
    let held = until(&READING, &stop, || {
        thread::sleep(Duration::from_secs(30));
        Ok(Zeroizing::new(vec![1]))
    });
    assert_eq!(held.map(drop), Err(SealError::Cancelled));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_cancel_stops_the_read_and_one_before_the_start_reads_nothing() {
    static READING: AtomicBool = AtomicBool::new(false);
    /// Cancels its seal from inside its first read.
    struct Cancelling(SealCancel);
    impl Read for Cancelling {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            self.0.cancel();
            into.fill(1);
            Ok(into.len())
        }
    }
    let stop = by(soon());
    let len = u64::try_from(20 * CHUNK).unwrap();
    let cancelled = read(Cancelling(stop.cancel.clone()), len, &stop);
    assert_eq!(cancelled.map(drop), Err(SealError::Cancelled));
    assert_eq!(
        read(Untouched, 10, &stop).map(drop),
        Err(SealError::Cancelled)
    );
    let (ran, started) = mpsc::channel::<()>();
    let late = until(&READING, &stop, move || {
        ran.send(()).expect("the test listens");
        Ok(Zeroizing::new(vec![1]))
    });
    assert_eq!(late.map(drop), Err(SealError::Cancelled));
    assert_eq!(
        started.recv_timeout(Duration::from_secs(5)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}

#[cfg(windows)]
#[test]
fn a_range_another_app_locked_is_in_use() {
    struct Locked;
    impl Read for Locked {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::from_raw_os_error(33))
        }
    }
    assert_eq!(
        read(Locked, 10, &by(soon())).map(drop),
        Err(SealError::Unreadable(Unread::InUse))
    );
}

/// Seals the missing file `missing.png` in a fresh folder.
fn seal_missing() -> Result<(), SealError> {
    let dir = crate::scratch::dir("intake-missing");
    seal_file(
        SealWorker::in_profile(Path::new("kumochid"), "KumochiTest.never-started"),
        &dir.join("missing.png"),
        Fit::Default,
        soon(),
        &SealCancel::new(),
    )
    .map(drop)
}

#[cfg(windows)]
#[test]
fn a_missing_file_is_unreadable() {
    assert_eq!(seal_missing(), Err(SealError::Unreadable(Unread::Missing)));
}

#[cfg(not(windows))]
#[test]
fn intake_fails_closed_off_windows() {
    assert_eq!(seal_missing(), Err(SealError::Unavailable));
}

#[test]
fn a_stopped_reader_is_cancelled_again_until_it_ends_for_a_bounded_time() {
    // The reader ends only at the second cancel, as one met between two calls would.
    let cancels = std::sync::atomic::AtomicU32::new(0);
    let (ends, end) = mpsc::channel::<()>();
    let count = |_: &thread::JoinHandle<()>| {
        if cancels.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
            ends.send(()).expect("the reader waits");
        }
    };
    let ending = thread::spawn(move || end.recv().expect("ended"));
    cancel_reader(&ending, count);
    assert!(ending.is_finished());
    assert!(cancels.load(std::sync::atomic::Ordering::SeqCst) >= 2);
    let (release, held) = mpsc::channel::<()>();
    let stuck = thread::spawn(move || held.recv().is_err());
    let started = Instant::now();
    cancel_reader(&stuck, |_| {});
    let took = started.elapsed();
    assert!(took >= RECANCEL && took < RECANCEL * 10, "{took:?}");
    assert!(!stuck.is_finished());
    drop(release);
}

/// Picked bytes are kept out of the shell's crash dumps while held. Mutation: no registration.
#[test]
fn picked_bytes_are_kept_out_of_crash_dumps() {
    let picked = read(Cursor::new([1; 10]), 10, &by(soon())).unwrap();
    assert_eq!(picked.excluded(), cfg!(windows));
    assert_eq!(*picked, [1; 10]);
}
