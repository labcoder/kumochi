use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::process::ExitCode;
use std::ptr;

use core_foundation::base::TCFType as _;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use kumochi_process::SigningInfo;
use kumochi_protocol::constants::{AppleIds, ProductIdentity};
use kumochi_svg_draw::Fonts;
use objc2_security::SecTask;
use rustix::process::{geteuid, getppid, getuid};
use security_framework::os::macos::code_signing::{Flags, SecCode};

use super::entry::Picture;

#[cfg(all(debug_assertions, feature = "test-support"))]
#[path = "../../../tests/picture_worker/platform.rs"]
mod hosted;

const WRONG_SIGNATURE: u8 = 75;
const WRONG_GRANTS: u8 = 76;
const NOT_CONFINED: u8 = 77;
const WRONG_PROCESS_LIMIT: u8 = 78;
const WRONG_CPU_LIMIT: u8 = 79;
const NO_WATCH: u8 = 80;
const PARENT_EXIT: i32 = 81;
const SANDBOX: &str = "com.apple.security.app-sandbox";

fn signed(id: &str) -> Option<SecCode> {
    let own = SecCode::for_self(Flags::NONE).ok()?;
    let requirement = format!("identifier \"{id}\"").parse().ok()?;
    own.check_validity(Flags::NO_NETWORK_ACCESS, &requirement)
        .ok()?;
    Some(own)
}

fn restricted(own: &SecCode) -> Option<()> {
    // SAFETY: create an owned task for this process using the default allocator.
    let task = unsafe { SecTask::from_self(None) }?;
    let key = objc2_core_foundation::CFString::from_static_str(SANDBOX);
    // SAFETY: this is our live task, the key is retained and no error object is requested.
    let active = unsafe { task.value_for_entitlement(&key, std::ptr::null_mut()) }?;
    if !active
        .downcast_ref::<objc2_core_foundation::CFBoolean>()?
        .value()
    {
        return None;
    }
    let grants = SigningInfo::running(own)?.entitlements()?;
    sandbox_only(&grants).then_some(())
}

fn confined() -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .is_err_and(|error| error.raw_os_error() == Some(libc::EPERM))
}

fn sandbox_only(grants: &CFDictionary) -> bool {
    let expected =
        CFDictionary::from_CFType_pairs(&[(CFString::new(SANDBOX), CFBoolean::true_value())]);
    expected.as_CFType() == grants.as_CFType()
}

fn limit(resource: i32, value: u64) -> bool {
    let requested = libc::rlimit {
        rlim_cur: value,
        rlim_max: value,
    };
    // SAFETY: requested holds both limits for this process.
    if unsafe { libc::setrlimit(resource, &raw const requested) } != 0 {
        return false;
    }
    let mut actual = libc::rlimit {
        rlim_cur: libc::RLIM_INFINITY,
        rlim_max: libc::RLIM_INFINITY,
    };
    // SAFETY: actual is writable; unlike rustix's infallible getter, check for a failed read.
    let result = unsafe { libc::getrlimit(resource, &raw mut actual) };
    result == 0 && actual.rlim_cur == value && actual.rlim_max == value
}

fn cpu_signal_ends_process() -> bool {
    let mut action = libc::sigaction {
        sa_sigaction: libc::SIG_DFL,
        sa_mask: 0,
        sa_flags: 0,
    };
    let mut mask = 0;
    // SAFETY: a null action only queries the disposition into writable storage.
    let read = unsafe { libc::sigaction(libc::SIGXCPU, ptr::null(), &raw mut action) };
    // SAFETY: a null new mask only queries the calling thread's mask.
    let masked = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, ptr::null(), &raw mut mask) };
    // SAFETY: mask is initialized and SIGXCPU is a valid signal.
    let blocked = unsafe { libc::sigismember(&raw const mask, libc::SIGXCPU) };
    read == 0 && action.sa_sigaction == libc::SIG_DFL && masked == 0 && blocked == 0
}

fn watch_parent() -> io::Result<()> {
    let parent = getppid()
        .filter(|p| !p.is_init())
        .ok_or(io::ErrorKind::NotFound)?;
    // SAFETY: kqueue takes no arguments and returns a fresh descriptor on success.
    let raw = unsafe { libc::kqueue() };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: only this queue owns the newly opened descriptor.
    let queue = unsafe { OwnedFd::from_raw_fd(raw) };
    let pid = usize::try_from(parent.as_raw_pid()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let change = libc::kevent {
        ident: pid,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: ptr::null_mut(),
    };
    // SAFETY: one valid change and no output slots; registration errors return directly.
    if unsafe { libc::kevent(raw, &raw const change, 1, ptr::null_mut(), 0, ptr::null()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if getppid() != Some(parent) {
        return Err(io::ErrorKind::NotFound.into());
    }
    std::thread::Builder::new().spawn(move || {
        let mut event = std::mem::MaybeUninit::uninit();
        // SAFETY: the queue stays open and event has space for the one registered exit.
        let got = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                ptr::null(),
                0,
                event.as_mut_ptr(),
                1,
                ptr::null(),
            )
        };
        let status = if got == 1 {
            // SAFETY: kevent initialized the single returned event.
            let note = unsafe { event.assume_init() };
            if note.ident == pid
                && note.filter == libc::EVFILT_PROC
                && note.flags & libc::EV_ERROR == 0
                && note.fflags & libc::NOTE_EXIT != 0
            {
                PARENT_EXIT
            } else {
                i32::from(NO_WATCH)
            }
        } else {
            i32::from(NO_WATCH)
        };
        // SAFETY: terminate the whole helper without waiting on locks held by the decoder.
        unsafe { libc::_exit(status) }
    })?;
    Ok(())
}

pub(crate) fn admit_picture(role: Picture) -> Result<(), ExitCode> {
    let Some(own) = AppleIds::admitted(ProductIdentity::ACTIVE).and_then(|ids| signed(ids.picture))
    else {
        return Err(ExitCode::from(WRONG_SIGNATURE));
    };
    if restricted(&own).is_none() {
        return Err(ExitCode::from(WRONG_GRANTS));
    }
    if !confined() {
        return Err(ExitCode::from(NOT_CONFINED));
    }
    if getuid().is_root() || geteuid().is_root() || !limit(libc::RLIMIT_NPROC, 0) {
        return Err(ExitCode::from(WRONG_PROCESS_LIMIT));
    }
    let seconds = match role {
        Picture::Svg => 2,
        Picture::Seal => 15,
    };
    if !cpu_signal_ends_process() || !limit(libc::RLIMIT_CPU, seconds) {
        return Err(ExitCode::from(WRONG_CPU_LIMIT));
    }
    watch_parent().map_err(|_| ExitCode::from(NO_WATCH))
}

pub(crate) fn picture_fonts() -> Option<Fonts> {
    let [text, mono] = ["Helvetica", "Menlo"]
        .map(|name| std::fs::read(format!("/System/Library/Fonts/{name}.ttc")));
    Fonts::new([text.ok()?, mono.ok()?], "Helvetica", "Menlo")
}

pub(crate) fn run() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let arg = args.next();
    if let Some(role) = arg.as_deref().and_then(Picture::named)
        && args.next().is_none()
    {
        return role.run();
    }
    if let Err(status) = admit_picture(Picture::Svg) {
        return status;
    }
    #[cfg(all(debug_assertions, feature = "test-support"))]
    if let Some(arg) = arg
        && check(&arg, args).is_ok()
    {
        return ExitCode::SUCCESS;
    }
    ExitCode::FAILURE
}

#[cfg(all(debug_assertions, feature = "test-support"))]
fn check(
    arg: &std::ffi::OsStr,
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> io::Result<()> {
    use rustix::process::{Resource, Rlimit, setrlimit};

    if arg == hosted::BUSY {
        let fonts = picture_fonts().ok_or(io::ErrorKind::NotFound)?;
        let request = kumochi_svg_draw::exchange::read_request(&mut io::stdin().lock())?
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        let draw = || kumochi_svg_draw::draw(&request.svg, request.fit, &fonts);
        kumochi_svg_draw::exchange::write_reply(&mut io::stdout().lock(), &draw())?;
        loop {
            draw().map_err(|_| io::ErrorKind::InvalidData)?;
        }
    }
    if arg == hosted::CHECK {
        let folder = args.next().ok_or(io::ErrorKind::InvalidInput)?;
        let port = args
            .next()
            .and_then(|p| p.to_str()?.parse().ok())
            .ok_or(io::ErrorKind::InvalidInput)?;
        let mut results = hosted::access(std::path::Path::new(&folder), port)?;
        let one = Rlimit {
            current: Some(1),
            maximum: Some(1),
        };
        let raise = setrlimit(Resource::Nproc, one);
        results.insert(
            "raise",
            raise.err().map_or(0, rustix::io::Errno::raw_os_error),
        );
        serde_json::to_writer(io::stdout().lock(), &results)?;
        return Ok(());
    }
    Err(io::ErrorKind::InvalidInput.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_process_is_not_confined() {
        assert!(!confined());
    }

    #[test]
    fn only_an_explicit_sandbox_without_inheritance_or_other_grants_is_admitted() {
        let sandbox = (CFString::new(SANDBOX), CFBoolean::true_value());
        let valid =
            |pairs: &[_]| sandbox_only(&CFDictionary::from_CFType_pairs(pairs).into_untyped());
        assert!(valid(std::slice::from_ref(&sandbox)));
        assert!(!valid(&[]));
        assert!(!valid(&[(
            CFString::new(SANDBOX),
            CFBoolean::false_value()
        )]));
        for extra in ["inherit", "network.client", "files.user-selected.read-only"] {
            let name = CFString::new(&format!("com.apple.security.{extra}"));
            assert!(!valid(&[sandbox.clone(), (name, CFBoolean::true_value())]));
        }
    }
}
