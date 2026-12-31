//! Platform steps for a parent-bound brain and the Windows picture workers.

use kumochi_brain::platform::InheritedFds;

#[path = "platform/fonts.rs"]
mod fonts;
pub(crate) use fonts::picture_fonts;

pub(crate) fn order_detached_shutdown() {
    #[cfg(windows)]
    kumochi_process::ShutdownOrder::BRAIN.apply();
}

pub(crate) fn admit_picture(_: crate::Picture) -> Result<(), std::process::ExitCode> {
    kumochi_brain::platform::quiet_failures();
    kumochi_brain::platform::Container::holds_this_process()
        .then_some(())
        .ok_or(std::process::ExitCode::FAILURE)
}

/// Descriptors 3 and 4 weren't both open.
pub(crate) struct Unclaimed;

/// Takes descriptors 3 (control) and 4 (data) once both are open, and neither otherwise. Private to
/// the executable and called once, by `main` at startup, before anything in the process makes an
/// owner for either. Whether they really are the shell's pair is for adoption and the handshake.
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "checks and takes ownership of the two inherited descriptors"
)]
pub(crate) fn claim_inherited() -> Result<InheritedFds, Unclaimed> {
    use std::os::fd::{FromRawFd as _, OwnedFd, RawFd};

    const CONTROL: RawFd = 3;
    const DATA: RawFd = 4;
    // SAFETY: F_GETFD only reads the descriptor's flags; no memory is passed.
    let control_open = unsafe { libc::fcntl(CONTROL, libc::F_GETFD) } != -1;
    // SAFETY: as above.
    let data_open = unsafe { libc::fcntl(DATA, libc::F_GETFD) } != -1;
    if !(control_open && data_open) {
        return Err(Unclaimed);
    }
    // SAFETY: 3 is open, and this private function runs once, at startup, before anything in the
    // process makes an owner for 3, so this handle is its only owner.
    let control = unsafe { OwnedFd::from_raw_fd(CONTROL) };
    // SAFETY: as above, for 4.
    let data = unsafe { OwnedFd::from_raw_fd(DATA) };
    Ok(InheritedFds::new(control, data))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn claim_inherited() -> Result<InheritedFds, Unclaimed> {
    Err(Unclaimed)
}

/// Whether the screen and speech workers run as leaves of their brain's helpers' job.
pub(crate) const PARENT_BOUND_LEAVES: bool = cfg!(target_os = "macos");

pub(crate) fn speech_entry_mode() -> super::SpeechMode {
    if cfg!(speech_leaf_fixture) {
        super::SpeechMode::Leaf
    } else {
        kumochi_brain::platform::speech_mode()
    }
}

/// No leaf runs here.
#[cfg(not(target_os = "macos"))]
pub(crate) fn screen_leaf() -> u8 {
    super::UNAVAILABLE
}

#[cfg(not(target_os = "macos"))]
pub(crate) use screen_leaf as speech_leaf;

#[cfg(not(target_os = "macos"))]
pub(crate) use screen_leaf as claude_guard;

#[cfg(all(test, not(target_os = "macos")))]
#[test]
fn the_guard_never_runs_outside_the_mac() {
    assert_eq!(claude_guard(), super::UNAVAILABLE);
}

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "claims the guard's four inherited handles at entry"
)]
pub(crate) fn claude_guard() -> u8 {
    use std::fs::File;
    use std::os::fd::FromRawFd as _;
    let inputs = [3, 4, 5, 6];
    for fd in inputs {
        // SAFETY: F_GETFD checks that the descriptor is open, without accessing memory.
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } == -1 {
            return super::UNAVAILABLE;
        }
    }
    // SAFETY: all four are open. Main takes them once, before any other owner exists.
    let [lock, input, output, error] = inputs.map(|fd| unsafe { File::from_raw_fd(fd) });
    kumochi_brain::platform::serve_claude_guard(&lock, [input, output, error])
        .map_or(super::UNAVAILABLE, |()| 0)
}

#[cfg(target_os = "macos")]
pub(crate) fn screen_leaf() -> u8 {
    leaf(kumochi_brain::platform::serve_screen_leaf)
}

#[cfg(target_os = "macos")]
pub(crate) fn speech_leaf() -> u8 {
    if speech_entry_mode() == super::SpeechMode::Off {
        return super::UNAVAILABLE;
    }
    leaf(kumochi_brain::platform::serve_speech_leaf)
}

/// Takes descriptor 3, the admission socket, before anything else in the process can own it.
#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "takes only the inherited admission descriptor")]
fn leaf(serve: fn(std::os::fd::OwnedFd) -> Result<(), kumochi_protocol::frame::FrameError>) -> u8 {
    use std::os::fd::{FromRawFd as _, OwnedFd, RawFd};

    use kumochi_brain::platform::admits_parent_bound;
    use kumochi_protocol::constants::ProductIdentity;

    const ADMISSION: RawFd = 3;
    if !admits_parent_bound(ProductIdentity::ACTIVE) {
        return super::UNAVAILABLE;
    }
    // SAFETY: F_GETFD only reads the descriptor's flags; no memory is passed.
    if unsafe { libc::fcntl(ADMISSION, libc::F_GETFD) } == -1 {
        return super::REFUSED;
    }
    // SAFETY: 3 is open, and main calls this once, before anything in the process makes an
    // owner for 3, so this handle is its only owner.
    let socket = unsafe { OwnedFd::from_raw_fd(ADMISSION) };
    if serve(socket).is_ok() {
        0
    } else {
        super::INCOMPLETE
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::os::fd::{AsRawFd as _, IntoRawFd as _};
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::process::Command;

    const CLAIM_CHILD: &str = "KUMOCHI_TEST_CLAIM_CHILD";

    /// Run only by the test below, as a child with nothing on 3 or 4: it opens a pair onto them,
    /// gives up its ownership of 3, closes 4 and goes through the parent-bound entry, which must
    /// leave 3 open.
    #[test]
    #[ignore = "subprocess fixture that owns descriptors 3 and 4"]
    fn missing_data_leg_child() {
        if std::env::var_os(CLAIM_CHILD).is_none() {
            return;
        }
        let (control, data) = UnixStream::pair().expect("socketpair");
        assert_eq!((control.as_raw_fd(), data.as_raw_fd()), (3, 4));
        let _unowned = control.into_raw_fd();
        drop(data);
        let before = open_descriptors();
        let code = crate::parent_bound(kumochi_brain::StartMode::Normal.into());
        assert!(Path::new("/dev/fd/3").exists(), "a refused claim closed 3");
        assert!(!Path::new("/dev/fd/4").exists(), "4 stays closed");
        assert_eq!(
            open_descriptors(),
            before,
            "a refused claim leaves no parent watch, lock or other descriptor open"
        );
        std::process::exit(i32::from(code));
    }

    /// This process's open descriptors, listing's own included, in order.
    fn open_descriptors() -> Vec<u32> {
        let mut open: Vec<u32> = std::fs::read_dir("/dev/fd")
            .expect("the descriptor folder")
            .map(|entry| {
                let name = entry.expect("an entry").file_name();
                name.to_str()
                    .and_then(|name| name.parse().ok())
                    .expect("a descriptor number")
            })
            .collect();
        open.sort_unstable();
        open
    }

    #[test]
    fn a_parent_bound_start_missing_its_data_leg_is_refused() {
        #[expect(
            clippy::disallowed_methods,
            reason = "this macOS test runs its own fixture child, which inherits no handles"
        )]
        let child = Command::new(std::env::current_exe().expect("this test binary"))
            .args([
                "--ignored",
                "--exact",
                "platform::tests::missing_data_leg_child",
            ])
            .env_clear()
            .env(CLAIM_CHILD, "1")
            .output()
            .expect("run the fixture child");
        // Dev and Release builds admit parent-bound; Gate refuses before the claim.
        let refused = if kumochi_protocol::constants::ProductIdentity::ACTIVE
            == kumochi_protocol::constants::ProductIdentity::GATE
        {
            69
        } else {
            76
        };
        assert_eq!(child.status.code(), Some(refused), "{child:?}");
    }
}
