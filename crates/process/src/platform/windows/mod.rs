//! Win32 Job Objects, `AppContainer` profiles and the starts that use them.

use std::io;
use std::os::windows::io::{FromRawHandle as _, OwnedHandle};

use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_ACCESS_RIGHTS};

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
