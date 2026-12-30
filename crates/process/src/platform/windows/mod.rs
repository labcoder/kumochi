//! Win32 Job Objects, `AppContainer` profiles and the starts that use them.

use std::io;
use std::os::windows::io::{FromRawHandle as _, OwnedHandle};

use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_ACCESS_RIGHTS, SetProcessShutdownParameters,
};

mod container;
mod dump;
mod env;
mod job;
mod logon;

pub use container::Container;
pub use dump::DumpExclusion;
pub use env::{environment_block, system_env};
#[cfg(target_arch = "x86_64")]
pub use job::own_process_limit;
pub use job::{AttributeList, Helper, Job, size_u32};
pub use logon::SameLogon;

/// Below 0x280 so ordinary apps can refuse sign-out before the shell tells the brain to quit.
#[derive(Debug)]
pub struct ShutdownOrder(u32);

impl ShutdownOrder {
    /// The shell goes first to send Quit.
    pub const SHELL: Self = Self(0x27f);
    /// The detached brain and its workers follow the shell so it can ask for the clear.
    pub const BRAIN: Self = Self(0x27e);

    /// Requests this process's place in Windows' shutdown order.
    pub fn apply(self) {
        let level = self.0;
        // SAFETY: only the current process is affected; both arguments are scalars.
        if unsafe { SetProcessShutdownParameters(level, 0) } == 0 {
            tracing::warn!(level, "Windows refused the shutdown order");
        } else {
            tracing::debug!(level, "Windows shutdown order set");
        }
    }
}

#[test]
fn ordinary_apps_can_refuse_before_the_shell_quits_and_the_brain_is_last() {
    let shell = ShutdownOrder::SHELL.0;
    let brain = ShutdownOrder::BRAIN.0;
    assert!(0x280 > shell && shell > brain);
}

/// Opens process `pid` with `rights`.
///
/// # Errors
/// The OS's refusal.
pub fn open_process(pid: u32, rights: PROCESS_ACCESS_RIGHTS) -> io::Result<OwnedHandle> {
    // SAFETY: plain call; a null result is checked below.
    let raw = unsafe { OpenProcess(rights, 0, pid) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a process handle we own; OwnedHandle closes it once.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}
