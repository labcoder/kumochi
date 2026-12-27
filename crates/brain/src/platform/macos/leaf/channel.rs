//! One bounded, bootstrap-only exchange on the socket beside the worker's framing pipes.

use std::io::{self, Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use kumochi_protocol::BUILD_ID;
use rustix::net::{RecvFlags, recv};

use crate::platform::unix::process::LeafRole;

pub(in crate::platform) const ADMIT_WAIT: Duration = Duration::from_secs(2);
pub(in crate::platform) const ADMISSION_FD: i32 = 3;
pub(in crate::platform) const LOCK_FD: i32 = 4;

const HELLO: u8 = 1;
const ADMIT: u8 = 2;
const ADMITTED: u8 = 3;
const BUILD_BYTES: usize = 96;
const _: () = assert!(BUILD_ID.len() <= BUILD_BYTES, "build ID must fit in Admit");
const NONCE_END: usize = 17;
const ROLE: usize = NONCE_END;
const LAUNCH: usize = ROLE + 1;
const BUILD: usize = LAUNCH + 8;

pub(super) type Nonce = [u8; NONCE_END - 1];
pub(super) type Grant = [u8; BUILD + BUILD_BYTES];

#[derive(Debug)]
pub(in crate::platform) struct Channel {
    socket: UnixStream,
    by: Instant,
}

impl Channel {
    pub(in crate::platform) const fn new(socket: UnixStream, by: Instant) -> Self {
        Self { socket, by }
    }

    pub(super) const fn socket(&self) -> &UnixStream {
        &self.socket
    }

    fn remaining(&self) -> io::Result<Duration> {
        self.by
            .checked_duration_since(Instant::now())
            .filter(|time| !time.is_zero())
            .ok_or_else(|| io::ErrorKind::TimedOut.into())
    }

    pub(super) fn read<const N: usize>(&self) -> io::Result<[u8; N]> {
        let mut record = [0; N];
        let mut tail = &mut record[..];
        while !tail.is_empty() {
            let read = match self.socket.set_read_timeout(Some(self.remaining()?)) {
                Ok(()) => (&self.socket).read(tail),
                // Darwin can refuse a timeout change after peer close but still has data or EOF.
                Err(error) if error.raw_os_error() == Some(libc::EINVAL) => {
                    recv(&self.socket, &mut *tail, RecvFlags::DONTWAIT)
                        .map(|(count, _)| count)
                        .map_err(io::Error::from)
                }
                Err(error) => return Err(error),
            };
            match read {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(read) => tail = &mut tail[read..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        self.remaining()?;
        Ok(record)
    }

    pub(super) fn write(&self, mut tail: &[u8]) -> io::Result<()> {
        while !tail.is_empty() {
            self.socket.set_write_timeout(Some(self.remaining()?))?;
            match (&self.socket).write(tail) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(wrote) => tail = &tail[wrote..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(in crate::platform) fn admit(self, role: LeafRole, launch: u64) -> io::Result<()> {
        self.introduce(role, launch)?;
        if self.read::<1>()? != [ADMITTED] {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.close();
        Ok(())
    }

    fn introduce(&self, role: LeafRole, launch: u64) -> io::Result<()> {
        let [tag, nonce @ ..] = self.read::<NONCE_END>()?;
        if tag != HELLO {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.write(&grant(nonce, role, launch))
    }

    #[cfg(all(speech_leaf_fixture, feature = "test-support"))]
    pub(in crate::platform) fn refuses_after_grant(
        self,
        role: LeafRole,
        launch: u64,
    ) -> io::Result<bool> {
        self.introduce(role, launch)?;
        match self.read::<1>() {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(true),
            Err(error) => Err(error),
            Ok(_) => Ok(false),
        }
    }

    pub(super) fn challenge(&self, nonce: Nonce) -> io::Result<Grant> {
        let mut hello = [HELLO; NONCE_END];
        hello[1..].copy_from_slice(&nonce);
        self.write(&hello)?;
        self.read()
    }

    pub(super) fn acknowledge(self) -> io::Result<()> {
        self.acknowledge_at(Instant::now)
    }

    fn acknowledge_at(self, now: impl FnOnce() -> Instant) -> io::Result<()> {
        let by = self.by;
        self.write(&[ADMITTED])?;
        self.close();
        if now() >= by {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(())
        }
    }

    fn close(self) {
        self.socket.shutdown(Shutdown::Both).ok();
    }
}

fn role_tag(role: LeafRole) -> u8 {
    match role {
        LeafRole::Speech => 1,
        LeafRole::Screen => 2,
    }
}

pub(super) fn grant(nonce: Nonce, role: LeafRole, launch: u64) -> Grant {
    let mut record = [0; BUILD + BUILD_BYTES];
    record[0] = ADMIT;
    record[1..NONCE_END].copy_from_slice(&nonce);
    record[ROLE] = role_tag(role);
    record[LAUNCH..BUILD].copy_from_slice(&launch.to_be_bytes());
    record[BUILD..][..BUILD_ID.len()].copy_from_slice(BUILD_ID.as_bytes());
    record
}

pub(super) fn agreed(nonce: Nonce, role: LeafRole, record: Grant) -> Option<u64> {
    let launch = u64::from_be_bytes(record[LAUNCH..BUILD].try_into().ok()?);
    (record == grant(nonce, role, launch)).then_some(launch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peer_already_closed_before_the_read_yields_eof() {
        let (brain, leaf) = UnixStream::pair().unwrap();
        drop(leaf);
        let received = Channel::new(brain, Instant::now() + ADMIT_WAIT).read::<1>();
        assert_eq!(
            received.map_err(|error| error.kind()),
            Err(io::ErrorKind::UnexpectedEof)
        );
    }

    #[test]
    fn a_queued_ack_survives_peer_close_but_not_the_deadline() {
        for timely in [true, false] {
            let (brain, mut leaf) = UnixStream::pair().unwrap();
            leaf.write_all(&[ADMITTED]).unwrap();
            leaf.shutdown(Shutdown::Both).unwrap();
            drop(leaf);
            let by = Instant::now() + if timely { ADMIT_WAIT } else { Duration::ZERO };
            let expected = if timely {
                Ok([ADMITTED])
            } else {
                Err(io::ErrorKind::TimedOut)
            };
            assert_eq!(
                Channel::new(brain, by)
                    .read::<1>()
                    .map_err(|error| error.kind()),
                expected
            );
        }
    }

    #[test]
    fn the_ack_must_complete_before_the_absolute_deadline() {
        let by = Instant::now() + ADMIT_WAIT;
        let tick = Duration::from_nanos(1);
        for (finished, expected) in [
            (by.checked_sub(tick).unwrap(), Ok(())),
            (by, Err(io::ErrorKind::TimedOut)),
            (by + tick, Err(io::ErrorKind::TimedOut)),
        ] {
            let (leaf, _brain) = UnixStream::pair().unwrap();
            let acknowledged = Channel::new(leaf, by).acknowledge_at(|| finished);
            assert_eq!(acknowledged.map_err(|error| error.kind()), expected);
        }
    }
}
