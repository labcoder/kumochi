//! The same operations in the hosted test and its debug test-support helper.
#![expect(
    unsafe_code,
    reason = "name-only Mach lookups and two immediately exiting child controls"
)]

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};

pub(super) const CHECK: &str = "--test-picture-restrictions";

pub(super) fn access(folder: &Path, port: u16) -> io::Result<BTreeMap<&'static str, i32>> {
    let private = folder.join("private");
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let mut results = BTreeMap::from([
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
    ]);
    for name in [
        "com.apple.windowserver.active",
        "com.apple.pasteboard.1",
        "com.apple.pbs.fetch_services",
        "com.apple.cfprefsd.agent",
        "com.apple.cfprefsd.daemon",
        "com.apple.SystemConfiguration.configd",
    ] {
        results.insert(name, lookup(name)?);
    }
    Ok(results)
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

// SAFETY: declarations from servers/bootstrap.h, mach_init.h and mach_port.h.
unsafe extern "C" {
    static bootstrap_port: u32;
    static mach_task_self_: u32;
    fn bootstrap_look_up(port: u32, name: *const libc::c_char, service: *mut u32) -> i32;
    fn mach_port_deallocate(task: u32, port: u32) -> i32;
}

fn lookup(name: &str) -> io::Result<i32> {
    let mut key = [0_u8; 128];
    key[..name.len()].copy_from_slice(name.as_bytes());
    let mut service = 0;
    // SAFETY: libSystem's initialized bootstrap send right for this process.
    let bootstrap = unsafe { bootstrap_port };
    // SAFETY: key is a zero-padded name_t, service a writable port. No message is sent to it.
    let result = unsafe { bootstrap_look_up(bootstrap, key.as_ptr().cast(), &raw mut service) };
    if result == 0 {
        // SAFETY: this process's task port is live.
        let task = unsafe { mach_task_self_ };
        // SAFETY: a successful lookup transferred one send right.
        if service == 0 || unsafe { mach_port_deallocate(task, service) } != 0 {
            return Err(io::Error::other("invalid service right"));
        }
    }
    Ok(result)
}
