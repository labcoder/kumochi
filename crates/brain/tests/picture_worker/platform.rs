//! The same operations in the hosted test and its debug test-support helper.
#![expect(unsafe_code, reason = "two immediately exiting child controls")]

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};

pub(super) const CHECK: &str = "--test-picture-restrictions";
pub(super) const BUSY: &str = "--test-busy-drawing";

pub(super) fn access(folder: &Path, port: u16) -> io::Result<BTreeMap<&'static str, i32>> {
    let private = folder.join("private");
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    Ok(BTreeMap::from([
        ("read", code(File::open(&private))?),
        ("write", code(File::options().write(true).open(&private))?),
        ("create", code(File::create_new(folder.join("new")))?),
        (
            "connect",
            code(TcpStream::connect_timeout(
                &address.into(),
                Duration::from_secs(1),
            ))?,
        ),
        ("fork", fork()?),
        ("spawn", spawn()?),
    ]))
}

fn code<T>(result: io::Result<T>) -> io::Result<i32> {
    match result {
        Ok(_) => Ok(0),
        Err(e) => e.raw_os_error().ok_or(e),
    }
}

fn fork() -> io::Result<i32> {
    // SAFETY: the child only calls the async-signal-safe _exit, never Rust teardown.
    match unsafe { libc::fork() } {
        -1 => code::<()>(Err(io::Error::last_os_error())),
        // SAFETY: this is the child of this one fork, with no further work.
        0 => unsafe { libc::_exit(0) },
        pid => reap(pid),
    }
}

fn spawn() -> io::Result<i32> {
    let path = c"/usr/bin/true";
    let argv = [path.as_ptr().cast_mut(), std::ptr::null_mut()];
    let env = [std::ptr::null_mut()];
    let mut pid = 0;
    // SAFETY: the path and terminated vectors outlive the call; pid is writable.
    let result = unsafe {
        libc::posix_spawn(
            &raw mut pid,
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            argv.as_ptr(),
            env.as_ptr(),
        )
    };
    if result != 0 {
        return Ok(result);
    }
    reap(pid)
}

fn reap(pid: libc::pid_t) -> io::Result<i32> {
    let pid = Pid::from_raw(pid).expect("positive child pid");
    let start = Instant::now();
    let mut stopped = false;
    loop {
        if let Some((_, status)) = waitpid(Some(pid), WaitOptions::NOHANG)? {
            if status.exit_status() != Some(0) {
                return Err(io::Error::other("child control did not exit successfully"));
            }
            return Ok(0);
        }
        if start.elapsed() >= Duration::from_secs(4) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if !stopped && start.elapsed() >= Duration::from_secs(2) {
            kill_process(pid, Signal::KILL)?;
            stopped = true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}
