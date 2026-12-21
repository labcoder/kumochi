use std::io::{self, Cursor, Read};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::{CHUNK, INPUT_CAP, Refusal, SealError, Unread, read, seal_file, until};
use zeroize::Zeroizing;

use crate::attach::Fit;

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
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
    let input = read(Cursor::new(bytes.clone()), len, soon()).unwrap();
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
    assert_eq!(*read(source, len, soon()).unwrap(), bytes);
}

#[test]
fn a_file_shorter_or_longer_than_its_length_is_unreadable() {
    assert_eq!(
        read(Cursor::new([1; 10]), 11, soon()).map(drop),
        Err(SealError::Unreadable(Unread::Changed))
    );
    assert_eq!(
        read(Cursor::new([1; 11]), 10, soon()).map(drop),
        Err(SealError::Unreadable(Unread::Changed))
    );
    assert_eq!(
        read(Failing, 10, soon()).map(drop),
        Err(SealError::Unreadable(Unread::Failed))
    );
}

#[test]
fn a_file_at_the_cap_is_read_and_one_past_it_is_refused() {
    let cap = u64::try_from(INPUT_CAP).unwrap();
    let whole = read(io::repeat(1).take(cap), cap, soon()).unwrap();
    assert_eq!(whole.len(), INPUT_CAP);
    let grown = read(io::repeat(1).take(cap + 1), cap, soon()).map(drop);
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
            read(Untouched, len, soon()).map(drop),
            Err(refusal.into()),
            "{len}"
        );
    }
}

#[test]
fn the_deadline_stops_the_read() {
    assert_eq!(
        read(Untouched, 10, Instant::now()).map(drop),
        Err(SealError::TimedOut)
    );
    let len = u64::try_from(20 * CHUNK).unwrap();
    let started = Instant::now();
    let slow = read(
        Slow(Duration::from_millis(20)),
        len,
        started + Duration::from_millis(100),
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
    let last = read(Slow(Duration::from_millis(150)), 10, at);
    assert_eq!(last.map(drop), Err(SealError::TimedOut));
}

#[test]
fn the_deadline_bounds_an_intake_that_never_returns() {
    static READING: AtomicBool = AtomicBool::new(false);
    let started = Instant::now();
    let held = until(&READING, started + Duration::from_millis(100), || {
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
    let read = until(&READING, soon(), || Ok(Zeroizing::new(vec![1, 2])));
    assert_eq!(read.map(|input| input.to_vec()), Ok(vec![1, 2]));
    let refused = until(&READING, soon(), || {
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
    let panicked = until(&READING, soon(), || panic!("the intake failed"));
    assert_eq!(panicked.map(drop), Err(SealError::Unavailable));
    let after = until(&READING, soon(), || Ok(Zeroizing::new(vec![1])));
    assert_eq!(after.map(|input| input.to_vec()), Ok(vec![1]));
}

#[test]
fn a_new_intake_is_busy_while_a_reader_still_runs() {
    static READING: AtomicBool = AtomicBool::new(false);
    let (began, running) = mpsc::channel::<()>();
    let (release, held) = mpsc::channel::<()>();
    let first = thread::spawn(move || {
        until(&READING, soon(), move || {
            began.send(()).expect("the test listens");
            held.recv().expect("released");
            Err(SealError::Unreadable(Unread::Failed))
        })
    });
    running.recv().expect("the first reader runs");
    let (ran, started) = mpsc::channel::<()>();
    let refused = until(&READING, soon(), move || {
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
    let again = until(&READING, soon(), || Ok(Zeroizing::new(vec![2])));
    assert_eq!(again.map(|input| input.to_vec()), Ok(vec![2]));
}

#[test]
fn a_reader_started_after_the_deadline_opens_nothing() {
    static READING: AtomicBool = AtomicBool::new(false);
    let (ran, started) = mpsc::channel::<()>();
    let late = until(&READING, Instant::now(), move || {
        ran.send(()).expect("the test listens");
        Ok(Zeroizing::new(vec![1]))
    });
    assert_eq!(late.map(drop), Err(SealError::TimedOut));
    assert_eq!(
        started.recv_timeout(Duration::from_secs(5)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}

/// Seals the missing file `missing.png` in a fresh folder.
fn seal_missing() -> Result<(), SealError> {
    let dir = crate::scratch::dir("intake-missing");
    seal_file(
        Path::new("kumochid"),
        &dir.join("missing.png"),
        Fit::Default,
        soon(),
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
