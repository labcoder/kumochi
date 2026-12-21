use std::io::{self, Cursor, Read};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use super::{CHUNK, INPUT_CAP, Refusal, SealError, read, seal_file};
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
fn a_file_shorter_or_longer_than_its_length_is_unreadable() {
    assert_eq!(
        read(Cursor::new([1; 10]), 11, soon()).map(drop),
        Err(SealError::Unreadable)
    );
    assert_eq!(
        read(Cursor::new([1; 11]), 10, soon()).map(drop),
        Err(SealError::Unreadable)
    );
    assert_eq!(
        read(Failing, 10, soon()).map(drop),
        Err(SealError::Unreadable)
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
fn a_missing_file_is_unreadable() {
    let sealed = seal_file(
        Path::new("kumochid"),
        Path::new("no such picture.png"),
        Fit::Default,
        soon(),
    );
    assert_eq!(sealed.map(drop), Err(SealError::Unreadable));
}
