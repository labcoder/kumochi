use std::io;
use std::os::fd::AsRawFd as _;
use std::os::unix::process::CommandExt as _;
use std::process::Command;

#[expect(
    unsafe_code,
    reason = "maps only the guard fixture's inherited descriptors"
)]
pub(super) fn guard_handles(command: &mut Command) {
    let null = std::fs::File::options()
        .read(true)
        .write(true)
        .open("/dev/null")
        .expect("the fixture's inert file");
    let source = rustix::io::fcntl_dupfd_cloexec(null, 7).expect("above the guard descriptors");
    let map = move || {
        for fd in 3..=6 {
            // SAFETY: source is held above the four targets and dup2 is async-signal-safe.
            if unsafe { libc::dup2(source.as_raw_fd(), fd) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    };
    // SAFETY: the child calls only dup2 and captures errno on failure, without allocation.
    unsafe { command.pre_exec(map) };
}
