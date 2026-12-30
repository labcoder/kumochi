use std::fmt;
use std::io::{self, Write as _};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use kumochi_protocol::frame::{self, Pipe};

use super::super::leaf::parent_code::{AuditToken, code_matches, peer};
use super::{Image, pause};
use crate::engines::claude_code::policy::LaunchData;
use crate::platform::{Launch, Stdio};

#[cfg(test)]
mod tests;

#[derive(serde::Deserialize)]
pub(super) struct Invocation {
    pub(super) image: Image,
    pub(super) data: LaunchData,
}

impl fmt::Debug for Invocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invocation")
            .field("data", &self.data)
            .finish_non_exhaustive()
    }
}

impl Invocation {
    pub(super) fn encode(launch: &Launch<'_, Image>) -> io::Result<Vec<u8>> {
        if launch.stdio != Stdio::Piped || !launch.jobs.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let record = (launch.exe, launch.args, launch.env);
        if postcard::experimental::serialized_size(&record)
            .map_err(|_| io::ErrorKind::InvalidInput)?
            > Pipe::Control.max_payload()
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        frame::encode(&record, Pipe::Control).map_err(|_| io::ErrorKind::InvalidInput.into())
    }

    pub(super) fn receive(
        mut socket: &UnixStream,
        left: &dyn Fn() -> Option<Duration>,
    ) -> io::Result<Self> {
        left().ok_or(io::ErrorKind::TimedOut)?;
        socket.write_all(&[READY])?;
        let header = super::receive(socket, left)?;
        let len =
            frame::payload_len(header, Pipe::Control).map_err(|_| io::ErrorKind::InvalidData)?;
        let mut body = vec![0; len];
        super::read(socket, &mut body, left)?;
        frame::decode(&body).map_err(|_| io::ErrorKind::InvalidData.into())
    }
}

const READY: u8 = 1;

pub(super) fn authenticate(socket: &UnixStream, expected: u32) -> io::Result<AuditToken> {
    let token = peer(socket)?;
    if token.pid() != expected
        || !token.our_user()
        || !Image::same_build(&token)
        || !code_matches(&token)
        || !token.same_execution(&peer(socket)?)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(token)
}

pub(super) fn send(
    mut socket: &UnixStream,
    guard: u32,
    mut bytes: &[u8],
    left: &dyn Fn() -> Option<Duration>,
) -> io::Result<()> {
    if super::receive::<1>(socket, left)? != [READY] {
        return Err(io::ErrorKind::InvalidData.into());
    }
    authenticate(socket, guard)?;
    while !bytes.is_empty() {
        let time = left().ok_or(io::ErrorKind::TimedOut)?;
        match socket.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if !super::open(socket) {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                pause(Some(time))?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
