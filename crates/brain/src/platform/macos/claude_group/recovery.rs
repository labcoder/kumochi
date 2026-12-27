use std::io;
use std::path::Path;

use rustix::process::Pid;

use crate::platform::library::{Library, RawExport};

// SAFETY: mach_init.h, mach_traps.h and mach_port.h use 32-bit port names and kern_return_t.
unsafe extern "C" {
    static mach_task_self_: libc::mach_port_t;
    fn task_name_for_pid(task: u32, pid: i32, name: *mut u32) -> i32;
    fn mach_port_deallocate(task: u32, name: u32) -> i32;
}

#[repr(C, align(4))]
pub(super) struct Token(pub(super) [u8; 32]);

type Signal = unsafe extern "C" fn(*mut Token, i32) -> i32;

pub(super) struct Recovery {
    _system: Library,
    signal: Signal,
}

impl Recovery {
    pub(super) fn lookup() -> Option<Self> {
        let system = Library::load(Path::new("/usr/lib/libSystem.B.dylib")).ok()?;
        let raw = system.export(c"proc_signal_with_audittoken")?;
        // SAFETY: libproc.h declares this signature. The library stays open through the call.
        let signal = unsafe { std::mem::transmute::<RawExport, Signal>(raw) };
        Some(Self {
            _system: system,
            signal,
        })
    }
}

impl Token {
    pub(super) fn suspended(child: Pid) -> io::Result<Self> {
        const TASK_AUDIT_TOKEN: u32 = 15;
        // SAFETY: libSystem initializes this process's own task port before main.
        let task = unsafe { mach_task_self_ };
        let mut name = 0;
        // SAFETY: the guard still owns the unreaped child; name receives one send right.
        if unsafe { task_name_for_pid(task, child.as_raw_pid(), &raw mut name) } != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut token = Self([0; 32]);
        let mut words = 8;
        // SAFETY: token is aligned for the eight natural_t words of audit_token_t.
        let result = unsafe {
            libc::task_info(
                name,
                TASK_AUDIT_TOKEN,
                (&raw mut token).cast(),
                &raw mut words,
            )
        };
        // SAFETY: task_name_for_pid transferred this right; this is its only release.
        if unsafe { mach_port_deallocate(task, name) } != 0 || result != 0 || words != 8 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(token)
    }

    pub(super) fn recover(&mut self, recovery: Option<&Recovery>) -> io::Result<()> {
        let Some(recovery) = recovery else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        // SAFETY: the private control socket carried the guard's complete kernel token.
        let error = unsafe { (recovery.signal)(self, libc::SIGKILL) };
        match error {
            0 => Ok(()),
            _ => Err(io::Error::from_raw_os_error(error)),
        }
    }
}
