//! The operating system behind the models: the plain host and input types, and the calls the
//! models make themselves (folders, the credential store, the microphone). Windows only for now.

#[cfg_attr(
    not(any(test, target_os = "macos")),
    expect(dead_code, reason = "only macOS starts its brain as a child")
)]
mod child;
pub(crate) mod clip;
pub mod clipboard;
mod connect;
pub mod credential;
pub mod delivery;
pub mod host;
pub mod input;
pub(crate) mod key_sealer;
#[cfg(test)]
#[path = "keys_conformance_tests.rs"]
mod keys_conformance_tests;
#[cfg_attr(
    not(any(test, target_os = "macos")),
    expect(
        dead_code,
        reason = "only the Mac's event tap reads a focused editor's keys through it"
    )
)]
mod mac_focused;
#[cfg_attr(
    not(any(test, target_os = "macos")),
    expect(dead_code, reason = "only the Mac's window list is read through it")
)]
mod mac_host;
#[cfg_attr(
    not(any(test, target_os = "macos")),
    expect(dead_code, reason = "only the Mac's event tap decodes through it")
)]
mod mac_keys;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod microphone;
pub mod screen_watch;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub mod speaker_cpal;

#[cfg(unix)]
mod unix;
#[cfg(not(windows))]
mod unsupported;

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "Win32 calls are isolated to this platform adapter"
)]
mod windows;

#[cfg(all(test, windows))]
pub(crate) mod connect_test {
    pub(crate) use super::connect::detached::connect_with;
    pub(crate) use super::connect::{LinkError, handshake_pair, read_shell_tuning, welcome};
}

pub(crate) use child::{ChildOwner, Exit, Settled, SpawnWord, Unconnected};
pub(crate) use connect::LinkError;
pub(crate) use connect::{Connection, Failed, HANDSHAKE_TIMEOUT, RETRY_DELAY, connect};
#[cfg(windows)]
#[cfg(debug_assertions)]
#[cfg(any(test, feature = "test-support"))]
pub(crate) use connect::{detached::open, handshake_pair};
#[cfg(windows)]
pub use kumochi_process::ShutdownOrder;
#[cfg(windows)]
pub use kumochi_storage::GateRun;
#[cfg(target_os = "macos")]
pub use macos::foreground;
#[cfg(target_os = "macos")]
pub use macos::session_id;
#[cfg(target_os = "macos")]
pub(crate) use macos::{picked, picked::read as read_picked, picture_path};
#[cfg(target_os = "macos")]
pub(crate) use unix::contained::{self, picture_lock, picture_workers};
#[cfg(target_os = "macos")]
pub(crate) use unix::instance::{try_acquire_existing_lock, try_acquire_instance_lock};
#[cfg(target_os = "macos")]
pub(crate) use unix::leg::PipeClient;
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) use unsupported::PipeClient;
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) use unsupported::contained;
#[cfg(not(any(windows, target_os = "macos")))]
use unsupported::launch_detached;
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) use unsupported::picked;
#[cfg(not(any(windows, target_os = "macos")))]
pub use unsupported::session_id;
#[cfg(windows)]
pub(crate) use windows::PipeClient;
#[cfg(windows)]
pub use windows::activation::Listener as ActivationListener;
#[cfg(windows)]
pub use windows::keys;
#[cfg(windows)]
use windows::launch_detached;
#[cfg(windows)]
#[cfg(any(test, feature = "test-support"))]
pub(crate) use windows::pipe::test_pair;
#[cfg(windows)]
pub use windows::presence;
#[cfg(windows)]
pub(crate) use windows::{contained, picked};
#[cfg(windows)]
pub use windows::{data_dir, keyboard_ticks, run_brain, session_id};

/// One role and memory budget. Windows also names its container profile.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    expect(dead_code, reason = "no contained worker on this platform")
)]
pub(crate) struct ContainedWorker<'a> {
    pub(crate) exe: &'a std::path::Path,
    pub(crate) arg: &'a str,
    #[cfg_attr(
        all(target_os = "macos", not(test)),
        expect(dead_code, reason = "only Windows names a container profile")
    )]
    pub(crate) profile: &'a str,
    pub(crate) memory: usize,
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn picture_workers() -> bool {
    cfg!(windows)
}

#[cfg(not(target_os = "macos"))]
pub(crate) use brain_path as picture_path;

#[cfg(not(target_os = "macos"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "only the Mac reader needs an edition lock"
)]
pub(crate) fn picture_lock() -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn read_picked<T>(
    path: &std::path::Path,
    read: impl FnOnce(&std::fs::File, u64) -> Result<T, crate::attach::SealError>,
) -> Result<T, crate::attach::SealError> {
    let (file, len) = picked::open(path)
        .inspect_err(|error| tracing::warn!(?error, "a picked file wasn't opened"))?;
    read(&file, len)
}

/// Whether an installer at work keeps everyone else from opening the install's lock, as
/// Windows' Setup does. Elsewhere the lock opens, and only a try to lock it tells.
pub(crate) const INSTALL_LOCK_OPENS_ALONE: bool = cfg!(windows);

/// Whether this system can take a screenshot for a typed message, as the brain's
/// `DISPLAY_CAPTURE` says of its worker. Known before the brain connects, so where it can't, the
/// screen button never shows and then goes.
pub const CAPTURES_DISPLAYS: bool = cfg!(any(windows, target_os = "macos"));

/// A started contained worker: its stdin and stdout, and what ends and reaps it.
#[derive(Debug)]
pub(crate) struct ContainedChild {
    pub(crate) stdin: std::fs::File,
    pub(crate) stdout: std::fs::File,
    pub(crate) end: contained::Ender,
}

#[derive(Debug, thiserror::Error)]
#[error("picture worker exit unconfirmed")]
pub(crate) struct Unreaped(pub(crate) contained::Ender);

impl crate::worker::End for contained::Ender {
    fn end(&self) {
        self.end();
    }

    fn ended_within(&self, wait: std::time::Duration) -> bool {
        self.ended_within(wait)
    }

    #[cfg(target_os = "macos")]
    fn accept_seal(&self, stop: &crate::worker::Stop, grace: std::time::Duration) -> bool {
        if stop.left().is_none() {
            return false;
        }
        let by = std::time::Instant::now() + grace;
        let timely = || !stop.cancel.cancelled() && std::time::Instant::now() < by;
        while timely() {
            if self.ended_within(std::time::Duration::from_millis(1)) {
                return self.succeeded() && timely();
            }
        }
        false
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos::{keyboard_ticks, layout_current};
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) use unsupported::layout_current;
#[cfg(windows)]
pub(crate) use windows::keys::raw::layout_current;

/// The profile's folder, for the system's file manager to open: this edition's product folder in
/// the per-user data root, only while it's there and admitted, held as [`ProfileFolder`]. Reads
/// the file system, so never on the UI thread.
#[cfg(target_os = "macos")]
pub use unix::instance::profile_folder;

/// The profile's folder, for the system's file manager to open: this edition's product folder in
/// the per-user data root, only while it's there and admitted, held as [`ProfileFolder`]. Reads
/// the file system, so never on the UI thread.
#[cfg(windows)]
pub use windows::profile_folder;

/// No system here keeps a profile folder the shell knows.
#[cfg(not(any(windows, target_os = "macos")))]
pub const fn profile_folder() -> Option<ProfileFolder> {
    None
}

/// A failed attempt's `refusal` with the folder to name for it. For a data folder the brain
/// refused, the folder its chain stops at now; a chain that holds on this second look leaves a
/// plain connection failure. Reads the file system, so never on the UI thread.
#[cfg(windows)]
pub(crate) use windows::named_refusal;

/// Only Windows can say which folder a refused chain stops at.
#[cfg(not(windows))]
pub(crate) const fn named_refusal(
    refusal: crate::link::Refusal,
) -> (crate::link::Refusal, Option<crate::link::RefusedFolder>) {
    (refusal, None)
}

/// The admitted profile folder and what admitted it, held until it drops: keep it until the open
/// answers. On Windows the held folder itself can't be renamed or removed, so the open names the
/// folder that was admitted; folders above it aren't pinned. A Mac descriptor can't pin a name, so
/// there the open follows the admission by one hop off the blocking pool. Either way the file
/// manager looks the name up again itself.
#[must_use = "dropping the folder releases what admitted it"]
pub struct ProfileFolder {
    path: std::path::PathBuf,
    _held: Box<dyn Send>,
}

impl ProfileFolder {
    #[cfg_attr(
        not(any(windows, target_os = "macos")),
        expect(dead_code, reason = "no system here keeps a profile folder")
    )]
    fn new(path: std::path::PathBuf, held: impl Send + 'static) -> Self {
        Self {
            path,
            _held: Box::new(held),
        }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) const fn keyboard_ticks() -> u64 {
    0
}

/// The brain the shell starts: the sibling of its executable, or on macOS the helper nested in
/// its bundle.
#[cfg_attr(
    not(target_os = "macos"),
    expect(
        clippy::unnecessary_wraps,
        reason = "only the macOS helper can be missing, when no bundle holds the shell"
    )
)]
pub(crate) fn brain_path(exe: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    #[cfg(target_os = "macos")]
    {
        macos::brain_helper(exe)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(exe.with_file_name(kumochi_protocol::constants::BRAIN_EXE))
    }
}

/// Whether a link may own its brain as a child as `identity`: only the macOS pair runs first touch
/// at READY, for an edition [`AppleIds::admitted`] allows.
///
/// [`AppleIds::admitted`]: kumochi_protocol::constants::AppleIds::admitted
#[must_use]
pub fn admits_owned(identity: kumochi_protocol::constants::ProductIdentity) -> bool {
    cfg!(target_os = "macos") && kumochi_protocol::constants::AppleIds::admitted(identity).is_some()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn instance_lock_path() -> Result<std::path::PathBuf, crate::instance::SessionLockError>
{
    use crate::instance::SessionLockError;

    #[cfg(windows)]
    {
        let data_dir = data_dir().ok_or(SessionLockError::DataDirectory)?;
        windows::admit_data_dir(&data_dir)?;
        let session = session_id().map_err(SessionLockError::Session)?;
        let name = kumochi_protocol::constants::SHELL_LOCK;
        let path = if kumochi_protocol::constants::SCOPED_GATE {
            let lock = GateRun::name(format!("{name}-{session}"))
                .map_err(|_| SessionLockError::DataDirectory)?;
            data_dir.join(format!("{lock}.lock"))
        } else {
            data_dir.join(format!("{name}-{session}.lock"))
        };
        kumochi_storage::admit_leaf(&path).map_err(|_| SessionLockError::DataDirectory)?;
        Ok(path)
    }
    #[cfg(not(windows))]
    {
        Err(SessionLockError::Unsupported)
    }
}

/// Each chord modifier's bit with the names a keyboard prints for it: its keycap, then its sided
/// name.
pub(crate) type KeyNames = [(u8, crate::strings::Text, crate::strings::Text); 7];

/// A PC keyboard's names: Ctrl, Alt and Win.
pub(crate) const PC_KEYS: KeyNames = {
    use crate::strings::Text::{
        KeycapAlt, KeycapCtrl, KeycapRightCtrl, KeycapRightShift, KeycapRightWin, KeycapShift,
        KeycapWin, ShortcutLeftAlt, ShortcutLeftCtrl, ShortcutLeftShift, ShortcutLeftWin,
        ShortcutRightCtrl, ShortcutRightShift, ShortcutRightWin,
    };
    [
        (1, KeycapCtrl, ShortcutLeftCtrl),
        (2, KeycapRightCtrl, ShortcutRightCtrl),
        (4, KeycapAlt, ShortcutLeftAlt),
        (16, KeycapShift, ShortcutLeftShift),
        (32, KeycapRightShift, ShortcutRightShift),
        (64, KeycapWin, ShortcutLeftWin),
        (128, KeycapRightWin, ShortcutRightWin),
    ]
};

/// A Mac keyboard's names for the same keys: Control, Option and Command.
pub(crate) const MAC_KEYS: KeyNames = {
    use crate::strings::Text::{
        KeycapCommand, KeycapControl, KeycapOption, KeycapRightCommand, KeycapRightControl,
        KeycapRightShift, KeycapShift, ShortcutLeftCommand, ShortcutLeftControl,
        ShortcutLeftOption, ShortcutLeftShift, ShortcutRightCommand, ShortcutRightControl,
        ShortcutRightShift,
    };
    [
        (1, KeycapControl, ShortcutLeftControl),
        (2, KeycapRightControl, ShortcutRightControl),
        (4, KeycapOption, ShortcutLeftOption),
        (16, KeycapShift, ShortcutLeftShift),
        (32, KeycapRightShift, ShortcutRightShift),
        (64, KeycapCommand, ShortcutLeftCommand),
        (128, KeycapRightCommand, ShortcutRightCommand),
    ]
};

/// The names this platform's keyboards print, every chord's keycaps and words.
pub(crate) const KEY_NAMES: KeyNames = if cfg!(target_os = "macos") {
    MAC_KEYS
} else {
    PC_KEYS
};

/// The talk chord while none is stored: left Control + left Command on a Mac, where Control +
/// Option is `VoiceOver`'s modifier, and left Ctrl + left Alt elsewhere.
pub(crate) const DEFAULT_KEYS: [crate::input::shortcut::Modifier; 2] = {
    use crate::input::shortcut::Modifier;
    if cfg!(target_os = "macos") {
        [Modifier::LeftControl, Modifier::LeftWin]
    } else {
        [Modifier::LeftControl, Modifier::LeftAlt]
    }
};

pub(crate) const DEFAULT_CHORD: kumochi_protocol::message::ShortcutChord = {
    let modifiers = DEFAULT_KEYS[0].bit() | DEFAULT_KEYS[1].bit();
    match kumochi_protocol::message::ShortcutChord::new(modifiers, None) {
        Ok(chord) => chord,
        Err(_) => panic!("the default chord is valid"),
    }
};

/// The last function key this platform's keyboards can send: a Mac's keycodes end at F20.
pub(crate) const LAST_FUNCTION: u8 = if cfg!(target_os = "macos") { 20 } else { 24 };

/// The Esc combination this platform keeps for itself that a saved chord's modifiers can make, one
/// bit for each of its modifiers whichever side, and the line that says what it opens.
pub const SYSTEM_ESCAPE: (u8, crate::strings::Text) = if cfg!(target_os = "macos") {
    (4 | 64, crate::strings::Text::ShortcutEscapeForceQuit)
} else {
    (1, crate::strings::Text::ShortcutEscapeStart)
};

/// The name people know for the app's tray menu on this platform, every message's `$tray`.
#[cfg(windows)]
pub(crate) const TRAY_MENU: crate::strings::Text = crate::strings::Text::TrayMenuWindows;
/// The name people know for the app's tray menu on this platform, every message's `$tray`.
#[cfg(target_os = "macos")]
pub(crate) const TRAY_MENU: crate::strings::Text = crate::strings::Text::TrayMenuMacos;
/// The name people know for the app's tray menu on this platform, every message's `$tray`.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) const TRAY_MENU: crate::strings::Text = crate::strings::Text::TrayMenuOther;

/// Claude Code's sign-in notes in this platform's words: before, during and what to do when the
/// browser doesn't open. Windows signs in through a console window.
#[cfg(not(target_os = "macos"))]
pub(crate) const CLAUDE_NOTES: [crate::strings::Text; 3] = [
    crate::strings::Text::ClaudeBefore,
    crate::strings::Text::ClaudeDuring,
    crate::strings::Text::ClaudeFallback,
];
/// Claude Code's sign-in notes in this platform's words: before, during and what to do when the
/// browser doesn't open. The Mac's sign-in has no window, shows no link and takes no pasted code.
#[cfg(target_os = "macos")]
pub(crate) const CLAUDE_NOTES: [crate::strings::Text; 3] = [
    crate::strings::Text::ClaudeBeforeMacos,
    crate::strings::Text::ClaudeDuringMacos,
    crate::strings::Text::ClaudeFallbackMacos,
];
/// Whether the row says so when a sign-in ended by itself signed out. Only the Mac's does: it
/// has no window the person closed, and a page that asked for a pasted code couldn't get one.
pub(crate) const CLAUDE_SAYS_UNFINISHED: bool = cfg!(target_os = "macos");
/// Whether Claude Code keeps its sign-in outside Kumochi's folder here, in the login keychain.
pub(crate) const CLAUDE_KEYCHAIN: bool = cfg!(target_os = "macos");

pub(crate) fn logging_data_dir() -> Result<std::path::PathBuf, crate::logging::LoggingError> {
    #[cfg(windows)]
    {
        use crate::logging::LoggingError;

        let data_dir = data_dir().ok_or(LoggingError::NoLocalAppData)?;
        kumochi_storage::product_folder(&data_dir).map_err(|_| LoggingError::NoLocalAppData)?;
        Ok(data_dir)
    }
    #[cfg(not(windows))]
    {
        Err(crate::logging::LoggingError::Unsupported)
    }
}
