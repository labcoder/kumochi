//! Reads only the text needed for an explicit Anthropic key paste.

use std::time::Instant;

use kumochi_protocol::constants::ProductIdentity;
use zeroize::Zeroizing;

#[cfg_attr(
    not(any(
        test,
        windows,
        all(target_os = "macos", feature = "key-paste-acceptance")
    )),
    expect(dead_code, reason = "only a native key clipboard reader drives it")
)]
pub(in crate::platform) mod board;

pub(crate) const MAX_KEY_CLIPBOARD_BYTES: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClipboardRefusal {
    #[error("this platform has no bounded key clipboard reader")]
    Unsupported,
    #[error("the clipboard is unavailable")]
    Unavailable,
    #[error("the clipboard changed")]
    Changed,
    #[error("expected one valid clipboard text value")]
    Invalid,
    #[error("the clipboard text exceeds the key paste limit")]
    TooLong,
}

pub type KeyClipboardResult = Result<Zeroizing<String>, ClipboardRefusal>;

/// Whether the key row offers Paste: only a Mac Dev debug build made for the owner's acceptance
/// run, until the signed paste checks admit the product. Off on Windows until the new shell
/// Connections ship; the GPUI shell's own Paste doesn't ask.
pub fn key_paste_admitted() -> bool {
    cfg!(all(
        target_os = "macos",
        debug_assertions,
        feature = "first-light",
        feature = "key-paste-acceptance"
    )) && ProductIdentity::ACTIVE == ProductIdentity::DEV
}

pub struct KeyClipboardRead {
    #[cfg(windows)]
    sequence: u32,
    /// The general pasteboard's change count at the paste action.
    #[cfg(all(target_os = "macos", feature = "key-paste-acceptance"))]
    change_count: isize,
}

impl KeyClipboardRead {
    #[cfg(windows)]
    pub fn capture() -> Result<Self, ClipboardRefusal> {
        let sequence = super::windows::clipboard::sequence();
        if sequence == 0 {
            return Err(ClipboardRefusal::Unavailable);
        }
        Ok(Self { sequence })
    }

    #[cfg(all(target_os = "macos", feature = "key-paste-acceptance"))]
    pub fn capture() -> Result<Self, ClipboardRefusal> {
        // A GPUI build that unifies the feature still lacks the admitted Dev first-light build.
        if !key_paste_admitted() {
            return Err(ClipboardRefusal::Unsupported);
        }
        super::macos::clipboard::capture().map(|change_count| Self { change_count })
    }

    #[cfg(not(any(windows, all(target_os = "macos", feature = "key-paste-acceptance"))))]
    pub fn capture() -> Result<Self, ClipboardRefusal> {
        Err(ClipboardRefusal::Unsupported)
    }

    #[cfg(windows)]
    pub fn read(self, deadline: Instant, is_current: impl Fn() -> bool) -> KeyClipboardResult {
        super::windows::clipboard::read(self.sequence, deadline, is_current)
    }

    #[cfg(all(target_os = "macos", feature = "key-paste-acceptance"))]
    pub fn read(self, deadline: Instant, is_current: impl Fn() -> bool) -> KeyClipboardResult {
        super::macos::clipboard::read(self.change_count, deadline, is_current)
    }

    #[cfg(not(any(windows, all(target_os = "macos", feature = "key-paste-acceptance"))))]
    pub fn read(self, _: Instant, _: impl Fn() -> bool) -> KeyClipboardResult {
        let Self {} = self;
        Err(ClipboardRefusal::Unsupported)
    }
}

#[cfg(all(
    test,
    not(any(windows, all(target_os = "macos", feature = "key-paste-acceptance")))
))]
mod tests {
    use super::*;

    #[test]
    fn unsupported_platform_refuses_a_key_clipboard_read() {
        assert_eq!(
            KeyClipboardRead::capture().err(),
            Some(ClipboardRefusal::Unsupported)
        );
    }
}
