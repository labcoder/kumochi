use std::collections::VecDeque;
use std::io::{self, Read};
use std::time::Duration;

use super::{Failure, VERSION_CAP, drain, output};

/// A pipe that gives each step in turn, then its end.
struct Script(VecDeque<io::Result<Vec<u8>>>);

impl Script {
    fn new(steps: impl IntoIterator<Item = io::Result<Vec<u8>>>) -> Self {
        Self(steps.into_iter().collect())
    }
}

impl Read for Script {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.pop_front() {
            None => Ok(0),
            Some(Err(error)) => Err(error),
            Some(Ok(bytes)) => {
                buf[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
        }
    }
}

const ANSWER: &[u8] = b"2.1.306 (Claude Code)\n";

fn drained(pipe: Script) -> Option<super::Drained> {
    drain(pipe, VERSION_CAP, VERSION_CAP)
        .recv_timeout(Duration::from_secs(5))
        .ok()
}

fn whole() -> Script {
    Script::new([Ok(ANSWER.to_vec())])
}

fn broken() -> Script {
    Script::new([Ok(ANSWER.to_vec()), Err(io::ErrorKind::Other.into())])
}

#[test]
fn a_pipe_that_fails_after_a_whole_answer_fails_the_call() {
    assert_eq!(
        output(drained(broken()), drained(Script::new([]))),
        Err(Failure::Pipe),
        "stdout"
    );
    assert_eq!(
        output(drained(whole()), drained(broken())),
        Err(Failure::Pipe),
        "stderr"
    );
}

/// A sign-in's pipes, and every call's stderr, carry the link and the code Claude Code prints
/// for the person: the lane reads them to their end and holds none of it.
#[test]
fn a_pipe_read_for_nothing_keeps_no_byte_and_still_counts_to_its_cap() {
    let read = |keep, cap| {
        drain(
            Script::new([Ok(ANSWER.to_vec()), Ok(ANSWER.to_vec())]),
            keep,
            cap,
        )
        .recv_timeout(Duration::from_secs(5))
        .expect("the pipe ended")
    };
    let none = read(0, 2 * ANSWER.len());
    assert!(none.bytes.is_empty() && none.bytes.capacity() == 0);
    assert!(!none.over && !none.broken);
    assert!(read(0, 2 * ANSWER.len() - 1).over, "one byte past the cap");
}

/// A pipe that gives one answer, then says whether the buffer it's read into next still holds
/// any of it.
struct Waits {
    given: bool,
    held: std::sync::mpsc::Sender<bool>,
}

impl Read for Waits {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if std::mem::replace(&mut self.given, true) {
            self.held.send(buf.iter().any(|&byte| byte != 0)).ok();
            return Ok(0);
        }
        buf[..ANSWER.len()].copy_from_slice(ANSWER);
        Ok(ANSWER.len())
    }
}

/// A sign-in prints its link and then waits for the browser, up to five minutes, in the next
/// read. That read's buffer held the link until then, though no byte of it is kept.
#[test]
fn a_read_waits_on_a_buffer_that_holds_nothing_of_the_read_before() {
    let (held, said) = std::sync::mpsc::channel();
    drain(Waits { given: false, held }, 0, 0)
        .recv_timeout(Duration::from_secs(5))
        .expect("the pipe ended");
    assert_eq!(said.try_recv(), Ok(false));
}

#[test]
fn an_interrupted_read_is_retried_to_the_end() {
    let interrupted = Script::new([
        Ok(ANSWER[..4].to_vec()),
        Err(io::ErrorKind::Interrupted.into()),
        Ok(ANSWER[4..].to_vec()),
    ]);
    assert_eq!(
        output(drained(interrupted), drained(Script::new([]))),
        Ok(ANSWER.to_vec())
    );
}
