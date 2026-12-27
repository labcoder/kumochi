#![expect(unsafe_code, reason = "Darwin physical footprint query")]

use std::io;
use std::mem::MaybeUninit;

pub(super) fn read(pid: libc::pid_t) -> io::Result<usize> {
    let mut usage = MaybeUninit::<libc::rusage_info_v0>::uninit();
    // SAFETY: the caller holds this child; the writable buffer matches the requested flavor.
    if unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V0, usage.as_mut_ptr().cast()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful V0 query filled the structure.
    let bytes = unsafe { usage.assume_init() }.ri_phys_footprint;
    usize::try_from(bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}
