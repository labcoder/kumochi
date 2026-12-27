//! One local connection per launch. The address routes it; only the live peer checks admit it.

use std::ffi::{CStr, OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::AsFd as _;
use std::os::unix::net::{SocketAddr, UnixStream as StdStream};
use std::path::Path;

use rustix::fs::{AtFlags, FileType, statat, unlinkat};
use rustix::io::{Errno, retry_on_intr};
use rustix::net::SocketAddrUnix;
use rustix::process::{Pid, geteuid, getpgid, getsid};
use tokio::io::AsyncReadExt as _;
use tokio::net::{UnixListener, UnixSocket, UnixStream};
use tokio::sync::watch;

use super::{Image, RunWatch, code_matches, peer};
use crate::platform::{BridgeConnectError, ClientRefused, owner_only_dir};

pub(crate) type PipeClient = UnixStream;

pub(crate) fn name(launch: &str) -> io::Result<String> {
    let mut buf = [0; 1024];
    // SAFETY: confstr writes at most the supplied length into this writable buffer.
    let len = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    let temp = buf
        .get(..len)
        .and_then(|bytes| CStr::from_bytes_with_nul(bytes).ok())
        .and_then(|path| path.to_str().ok())
        .ok_or(io::ErrorKind::InvalidData)?;
    let dir = std::fs::canonicalize(temp)?;
    address(&dir, launch)
}

pub(super) fn address(dir: &Path, launch: &str) -> io::Result<String> {
    if launch.len() != 32
        || !launch
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = dir.join(format!("{launch}.sock"));
    SocketAddr::from_pathname(&path)?;
    path.into_os_string()
        .into_string()
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

struct Address {
    dir: File,
    name: OsString,
    inode: Option<libc::ino_t>,
}

impl Address {
    fn remove(&self) -> rustix::io::Result<()> {
        if let Some(inode) = self.inode {
            let stat = statat(&self.dir, &self.name, AtFlags::SYMLINK_NOFOLLOW)?;
            if stat.st_ino != inode || FileType::from_raw_mode(stat.st_mode) != FileType::Socket {
                return Ok(());
            }
        }
        unlinkat(&self.dir, &self.name, AtFlags::empty())
    }
}

impl Drop for Address {
    fn drop(&mut self) {
        if !matches!(retry_on_intr(|| self.remove()), Ok(()) | Err(Errno::NOENT)) {
            tracing::warn!("could not remove the Claude Code bridge socket");
        }
    }
}

pub(crate) struct Server {
    bound: Option<(UnixListener, Address)>,
    stream: Option<UnixStream>,
}

fn directory(name: &str) -> io::Result<File> {
    let dir = Path::new(name)
        .parent()
        .ok_or(io::ErrorKind::InvalidInput)?;
    owner_only_dir(dir).map_err(|_| io::ErrorKind::PermissionDenied.into())
}

pub(crate) fn bind(name: &str) -> io::Result<Server> {
    bind_with(name, |dir, leaf| {
        retry_on_intr(|| statat(dir, leaf, AtFlags::SYMLINK_NOFOLLOW)).map(|s| s.st_ino)
    })
}

pub(super) fn bind_with(
    name: &str,
    inode: impl FnOnce(&File, &OsStr) -> rustix::io::Result<libc::ino_t>,
) -> io::Result<Server> {
    let dir = directory(name)?;
    let leaf = Path::new(name)
        .file_name()
        .ok_or(io::ErrorKind::InvalidInput)?;
    let socket = UnixSocket::new_stream()?;
    socket.bind(name)?;
    let mut address = Address {
        dir,
        name: leaf.to_owned(),
        inode: None,
    };
    address.inode = Some(inode(&address.dir, leaf)?);
    Ok(Server {
        bound: Some((socket.listen(1)?, address)),
        stream: None,
    })
}

pub(crate) async fn accept<'a>(
    server: &'a mut Server,
    membership: &Membership,
) -> io::Result<&'a mut UnixStream> {
    let (listener, address) = server.bound.take().ok_or(io::ErrorKind::NotConnected)?;
    let (mut stream, _) = listener.accept().await?;
    drop((listener, address));
    let mut state = membership.0.subscribe();
    let mut byte = [0];
    tokio::select! {
        ready = state.wait_for(|s| !matches!(s, State::Pending)) => {
            if !matches!(ready.as_deref(), Ok(State::Live(..))) {
                return Err(io::ErrorKind::Interrupted.into());
            }
        }
        _ = stream.read(&mut byte) => return Err(io::ErrorKind::InvalidData.into()),
    }
    Ok(server.stream.insert(stream))
}

pub(crate) fn disconnect(server: &mut Server) {
    server.stream = None;
}

enum State {
    Pending,
    Live(Pid, RunWatch),
    Ended,
}

pub(crate) struct Membership(watch::Sender<State>);

impl Membership {
    pub(super) fn new() -> Self {
        Self(watch::Sender::new(State::Pending))
    }

    pub(super) fn admit(&self, root: Pid, watch: RunWatch) {
        self.0.send_replace(State::Live(root, watch));
    }

    pub(super) fn end(&self) {
        self.0.send_replace(State::Ended);
    }

    pub(super) fn check(&self, pid: Pid) -> Result<(), ClientRefused> {
        let state = self.0.borrow();
        let State::Live(root, _) = *state else {
            return Err(ClientRefused::Exited);
        };
        let session = getsid(Some(pid)).map_err(|_| ClientRefused::Query)?;
        let group = getpgid(Some(pid)).map_err(|_| ClientRefused::Query)?;
        if session != root || group != root {
            tracing::warn!(
                "Claude Code bridge refused: outside the launch session or process group"
            );
            return Err(ClientRefused::OutsideRun);
        }
        Ok(())
    }
}

pub(super) fn authenticate(
    stream: &UnixStream,
    expected: &Path,
    member: impl FnOnce(Pid) -> Result<(), ClientRefused>,
) -> Result<(), ClientRefused> {
    let query = |_| ClientRefused::Query;
    if stream.peer_cred().map_err(query)?.uid() != geteuid().as_raw()
        || std::env::current_exe().map_err(query)? != expected
    {
        return Err(ClientRefused::NotOurImage);
    }
    let socket = StdStream::from(stream.as_fd().try_clone_to_owned().map_err(query)?);
    let token = peer(&socket).map_err(query)?;
    let pid = i32::try_from(token.pid())
        .ok()
        .and_then(Pid::from_raw)
        .ok_or(ClientRefused::Query)?;
    if !code_matches(&token) || !Image::same_build(&token) {
        return Err(ClientRefused::NotOurImage);
    }
    member(pid)?;
    let current = peer(&socket).map_err(query)?;
    if !token.same_execution(&current) || !code_matches(&current) {
        return Err(ClientRefused::Exited);
    }
    Ok(())
}

pub(crate) fn bridge_peer(
    stream: &UnixStream,
    membership: &Membership,
    expected: &Path,
) -> Result<(), ClientRefused> {
    authenticate(stream, expected, |pid| membership.check(pid))?;
    let State::Live(_, watch) = membership.0.send_replace(State::Ended) else {
        return Err(ClientRefused::Exited);
    };
    watch.live().then_some(()).ok_or(ClientRefused::Exited)
}

pub(crate) fn open_bridge(name: &str, expected: &Path) -> Result<PipeClient, BridgeConnectError> {
    let _dir = directory(name)?;
    let socket = UnixSocket::new_stream()?;
    let addr = SocketAddrUnix::new(name).map_err(io::Error::from)?;
    rustix::net::connect(&socket, &addr).map_err(io::Error::from)?;
    let stream = UnixStream::from_std(StdStream::from(socket.as_fd().try_clone_to_owned()?))?;
    authenticate(&stream, expected, |_| Ok(())).map_err(|_| BridgeConnectError::NotOurBrain)?;
    Ok(stream)
}
