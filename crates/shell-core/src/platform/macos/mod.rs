//! macOS candidates for shell-owned platform resources.

pub(super) mod above;
#[expect(
    unsafe_code,
    reason = "checks local volumes and requests Quick Look thumbnails"
)]
pub(super) mod clip;
#[expect(
    unsafe_code,
    reason = "the pasteboard shim's calls are isolated to this platform adapter"
)]
pub(super) mod clipboard;
#[expect(
    unsafe_code,
    reason = "reads and asks for the permission to use other apps through the accessibility API"
)]
pub mod control;
#[expect(
    unsafe_code,
    reason = "reads Quartz's display list and watches AppKit's display changes"
)]
pub mod desktop;
#[expect(
    unsafe_code,
    reason = "holds plain Esc as a Carbon hot key and hears its presses"
)]
pub mod escape;
#[expect(
    unsafe_code,
    reason = "reads AppKit's frontmost-application notice and constant"
)]
pub mod foreground;
#[expect(
    unsafe_code,
    reason = "makes the invisible window that tells an ordinary Space from a full-screen one"
)]
pub mod full_screen;
#[expect(
    unsafe_code,
    reason = "reads Quartz's window list and polls it on a run-loop timer"
)]
pub(super) mod host;
#[cfg_attr(
    not(any(test, feature = "key-paste-acceptance")),
    expect(
        dead_code,
        reason = "the Mac key row writes through it once the signed paste checks admit it"
    )
)]
pub(super) mod key_stage;
#[expect(
    unsafe_code,
    reason = "reads the keyboard clock and hears the keyboard through an event tap"
)]
pub mod keys;
mod logging;
#[expect(unsafe_code, reason = "reads the Core Audio host clock")]
pub mod microphone;
#[expect(
    unsafe_code,
    reason = "reads and requests microphone permission through AVFAudio"
)]
pub mod permission;
#[expect(
    unsafe_code,
    reason = "checks the picked reader thread's I/O policy and the file and volume identity"
)]
pub(crate) mod picked;
pub mod privacy;
pub mod screen_access;
#[expect(
    unsafe_code,
    reason = "hears other apps' mouse presses through AppKit's global monitor"
)]
pub(super) mod screen_watch;
#[expect(
    unsafe_code,
    reason = "reads the window list and the workspace's exported names"
)]
pub mod settings_window;
#[expect(
    unsafe_code,
    reason = "observes the shared workspace's VoiceOver state by key-value observing"
)]
pub mod voice_over;

pub use host::front_window;
pub(crate) use keys::{keyboard_ticks, layout_current};
pub use kumochi_storage::application_support_dir as support_dir;
pub use logging::Admitted;

/// The shell's session for the link: always 0. The Mac's instance item and lock are per user, not
/// per login session, so nothing on the pair path is named by it; a second login's brain exits
/// Busy instead.
///
/// # Errors
/// Never; the signature is the platforms' shared one.
pub fn session_id() -> std::io::Result<u32> {
    Ok(0)
}

/// The session channel of this build's edition. Gate identity has no wire value, so it refuses.
pub(crate) fn channel() -> std::io::Result<kumochi_session::Channel> {
    channel_of(kumochi_protocol::constants::ProductIdentity::ACTIVE)
}

fn channel_of(
    identity: kumochi_protocol::constants::ProductIdentity,
) -> std::io::Result<kumochi_session::Channel> {
    use kumochi_protocol::constants::ProductIdentity;
    match identity {
        identity if identity == ProductIdentity::RELEASE => Ok(kumochi_session::Channel::Release),
        identity if identity == ProductIdentity::DEV => Ok(kumochi_session::Channel::Dev),
        _ => Err(std::io::ErrorKind::Unsupported.into()),
    }
}

/// The brain helper nested in the shell's bundle: from an absolute
/// `<name>.app/Contents/MacOS/<shell>` up to `Contents`, then down
/// [`BRAIN_HELPER`](kumochi_protocol::constants::BRAIN_HELPER).
///
/// # Errors
/// `NotFound` when `exe` isn't an absolute path inside that layout.
pub(crate) fn brain_helper(exe: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    bundle_contents(exe)
        .map(|contents| contents.join(kumochi_protocol::constants::BRAIN_HELPER))
        .ok_or_else(|| std::io::ErrorKind::NotFound.into())
}

pub(crate) fn picture_path(exe: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    use kumochi_protocol::constants::PICTURE_EXE;

    let nested = format!("Helpers/{PICTURE_EXE}.app/Contents/MacOS/{PICTURE_EXE}");
    bundle_contents(exe)
        .map(|contents| contents.join(nested))
        .ok_or_else(|| std::io::ErrorKind::NotFound.into())
}

/// Runs the brain nested in this shell's app with `args`, apart from any link, and waits at
/// most `within` for its exit code: none once it was ended at that limit. For the brain's
/// one-shot modes, which end by themselves; it blocks, so only a start or a quit's end asks.
///
/// # Errors
/// Fails when the brain can't be found, started or waited for.
#[expect(clippy::disallowed_methods, reason = "a std start, under the lock")]
pub fn run_brain(args: &[&str], within: std::time::Duration) -> std::io::Result<Option<i32>> {
    use std::process::{Command, Stdio};

    let mut brain = Command::new(brain_helper(&std::env::current_exe()?)?);
    brain.args(args).stdin(Stdio::null());
    brain.stdout(Stdio::null()).stderr(Stdio::null());
    let child = {
        let _spawning = kumochi_process::spawn_lock();
        brain.spawn()?
    };
    kumochi_process::ended_within(child, within)
}

/// The `Contents` directory of an absolute `<name>.app/Contents/MacOS/<executable>` path.
pub fn bundle_contents(exe: &std::path::Path) -> Option<&std::path::Path> {
    use std::ffi::OsStr;
    use std::path::Path;
    let macos = exe.parent().filter(|_| exe.is_absolute());
    let contents = macos
        .filter(|dir| dir.file_name() == Some(OsStr::new("MacOS")))
        .and_then(Path::parent)
        .filter(|dir| dir.file_name() == Some(OsStr::new("Contents")));
    contents.filter(|dir| dir.parent().and_then(Path::extension) == Some(OsStr::new("app")))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use kumochi_protocol::constants::BRAIN_EXE;

    #[test]
    fn the_picture_worker_is_a_nested_app_and_never_the_brain() {
        use kumochi_protocol::constants::PICTURE_EXE;

        let contents = Path::new("/Test.app/Contents");
        let exe = contents.join("MacOS/test");
        let picture = contents
            .join("Helpers")
            .join(format!("{PICTURE_EXE}.app"))
            .join("Contents/MacOS")
            .join(PICTURE_EXE);
        assert_eq!(super::picture_path(&exe).unwrap(), picture);
        assert!(super::picture_path(Path::new("/test")).is_err());
    }

    #[test]
    fn the_session_is_0_and_a_link_outside_a_bundle_has_no_brain() {
        assert_eq!(super::session_id().expect("no session to read"), 0);
        let (events, _) = async_channel::unbounded();
        let prepared = crate::link::prepare(
            events,
            kumochi_protocol::message::AudioSession::Legacy,
            kumochi_protocol::message::Narration::Plain,
        );
        assert_eq!(
            prepared.map(drop).map_err(|error| error.kind()),
            Err(std::io::ErrorKind::NotFound)
        );
    }

    #[test]
    fn each_identity_has_its_own_channel_and_gate_has_none() {
        use kumochi_protocol::constants::ProductIdentity;
        use kumochi_session::Channel;
        let mut active = 0;
        for (identity, channel) in [
            (ProductIdentity::RELEASE, Ok(Channel::Release)),
            (ProductIdentity::DEV, Ok(Channel::Dev)),
            (ProductIdentity::GATE, Err(std::io::ErrorKind::Unsupported)),
        ] {
            assert_eq!(
                super::channel_of(identity).map_err(|error| error.kind()),
                channel,
                "{identity:?}"
            );
            if identity == ProductIdentity::ACTIVE {
                active += 1;
                assert_eq!(
                    super::channel().map_err(|error| error.kind()),
                    channel,
                    "the build's own"
                );
            }
        }
        assert_eq!(active, 1, "the build's identity is one of the three");
    }

    #[test]
    fn the_brain_is_the_helper_nested_in_the_shell_bundle() {
        let exe = Path::new("/X/Kumochi.app/Contents/MacOS/kumochi");
        let expected = PathBuf::from(format!(
            "/X/Kumochi.app/Contents/Helpers/{BRAIN_EXE}.app/Contents/MacOS/{BRAIN_EXE}"
        ));
        assert_eq!(
            expected,
            Path::new("/X/Kumochi.app/Contents/Helpers/kumochid.app/Contents/MacOS/kumochid")
        );
        assert_eq!(super::brain_helper(exe).expect("resolved"), expected);
    }

    #[test]
    fn an_absolute_exe_outside_an_app_bundle_has_no_helper() {
        for exe in [
            "/kumochi",
            "/tmp/tools/kumochi",
            "/X/Kumochi/Contents/MacOS/kumochi",
            "/X/Kumochi.app/Contents/Resources/kumochi",
            "/X/Kumochi.app/Other/MacOS/kumochi",
            "/X/.app/Contents/MacOS/kumochi",
        ] {
            assert_eq!(
                super::brain_helper(Path::new(exe)).map_err(|error| error.kind()),
                Err(std::io::ErrorKind::NotFound),
                "{exe}"
            );
        }
    }

    #[test]
    fn a_relative_exe_has_no_helper_even_in_the_bundle_layout() {
        assert_eq!(
            super::brain_helper(Path::new("Kumochi.app/Contents/MacOS/kumochi"))
                .map_err(|error| error.kind()),
            Err(std::io::ErrorKind::NotFound)
        );
    }
}
