//! Reads only the text needed for an explicit Anthropic key paste.

use std::time::Instant;

use kumochi_protocol::constants::ProductIdentity;
use zeroize::{Zeroize, Zeroizing};

#[cfg_attr(
    not(any(test, windows, target_os = "macos")),
    expect(dead_code, reason = "only a native key clipboard reader drives it")
)]
pub(in crate::platform) mod board;

/// The most raw UTF-8 bytes a key may arrive as, before trimming or validation, from the clipboard
/// or the entry field alike. A field converts and copies its text only within this bound.
pub const MAX_KEY_CLIPBOARD_BYTES: usize = 2048;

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

pub fn entry_line(mut text: Zeroizing<String>) -> KeyClipboardResult {
    if text.len() > MAX_KEY_CLIPBOARD_BYTES {
        return Err(ClipboardRefusal::TooLong);
    }
    let endings = ['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'];
    let line = text.trim_end_matches(endings);
    if line.is_empty() || line.contains('\0') || line.contains(endings) {
        return Err(ClipboardRefusal::Invalid);
    }
    let end = line.len();
    text[end..].zeroize();
    text.truncate(end);
    Ok(text)
}

/// Admission for the old staged paste, not a paste into the sensitive field.
pub fn key_paste_admitted() -> bool {
    Build::this().admits()
}

/// What a build is, as far as the key row's Paste admission reads it.
#[derive(Clone, Copy, Debug)]
struct Build {
    os: Os,
    debug: bool,
    first_light: bool,
    acceptance: bool,
    identity: ProductIdentity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Os {
    Windows,
    Macos,
    Other,
}

impl Build {
    fn this() -> Self {
        Self {
            os: if cfg!(windows) {
                Os::Windows
            } else if cfg!(target_os = "macos") {
                Os::Macos
            } else {
                Os::Other
            },
            debug: cfg!(debug_assertions),
            first_light: cfg!(feature = "first-light"),
            acceptance: cfg!(feature = "key-paste-acceptance"),
            identity: ProductIdentity::ACTIVE,
        }
    }

    fn admits(self) -> bool {
        match self.os {
            Os::Windows => true,
            Os::Macos => {
                self.debug
                    && self.first_light
                    && self.acceptance
                    && self.identity == ProductIdentity::DEV
            }
            Os::Other => false,
        }
    }
}

pub struct KeyClipboardRead {
    #[cfg(windows)]
    sequence: u32,
    /// The general pasteboard's change count at the paste action.
    #[cfg(target_os = "macos")]
    change_count: isize,
}

impl KeyClipboardRead {
    /// Capture a native paste into an admitted field, without admitting a staged write.
    pub fn capture_for_entry() -> Result<Self, ClipboardRefusal> {
        if !super::key_sealer::KeySealer::ENABLED {
            return Err(ClipboardRefusal::Unsupported);
        }
        #[cfg(target_os = "macos")]
        {
            if kumochi_protocol::constants::AppleIds::admitted(ProductIdentity::ACTIVE).is_none() {
                return Err(ClipboardRefusal::Unsupported);
            }
            Self::stamp()
        }
        #[cfg(not(target_os = "macos"))]
        Self::capture()
    }

    #[cfg(windows)]
    pub fn capture() -> Result<Self, ClipboardRefusal> {
        let sequence = super::windows::clipboard::sequence();
        if sequence == 0 {
            return Err(ClipboardRefusal::Unavailable);
        }
        Ok(Self { sequence })
    }

    #[cfg(target_os = "macos")]
    pub fn capture() -> Result<Self, ClipboardRefusal> {
        // Another build that unifies the feature still isn't the admitted Dev first-light build.
        if !key_paste_admitted() {
            return Err(ClipboardRefusal::Unsupported);
        }
        Self::stamp()
    }

    #[cfg(target_os = "macos")]
    fn stamp() -> Result<Self, ClipboardRefusal> {
        super::macos::clipboard::capture().map(|change_count| Self { change_count })
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    pub fn capture() -> Result<Self, ClipboardRefusal> {
        Err(ClipboardRefusal::Unsupported)
    }

    #[cfg(windows)]
    pub fn read(self, deadline: Instant, is_current: impl Fn() -> bool) -> KeyClipboardResult {
        super::windows::clipboard::read(self.sequence, deadline, is_current)
    }

    #[cfg(target_os = "macos")]
    pub fn read(self, deadline: Instant, is_current: impl Fn() -> bool) -> KeyClipboardResult {
        super::macos::clipboard::read(self.change_count, deadline, is_current)
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    pub fn read(self, _: Instant, _: impl Fn() -> bool) -> KeyClipboardResult {
        let Self {} = self;
        Err(ClipboardRefusal::Unsupported)
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;

    /// Windows admits every build; the Mac only its Dev debug acceptance build; no other system.
    /// Mutations: refuse Windows; drop any one Mac condition; admit another system.
    #[test]
    fn paste_is_admitted_on_every_windows_build_and_only_the_mac_acceptance_build() {
        let (dev, release, gate) = (
            ProductIdentity::DEV,
            ProductIdentity::RELEASE,
            ProductIdentity::GATE,
        );
        let build = |os, debug, first_light, acceptance, identity| {
            Build {
                os,
                debug,
                first_light,
                acceptance,
                identity,
            }
            .admits()
        };
        let table = [
            build(Os::Windows, false, false, false, release),
            build(Os::Windows, true, false, false, dev),
            build(Os::Windows, true, true, false, gate),
            build(Os::Macos, true, true, true, dev),
            build(Os::Macos, false, true, true, dev),
            build(Os::Macos, true, false, true, dev),
            build(Os::Macos, true, true, false, dev),
            build(Os::Macos, true, true, true, release),
            build(Os::Macos, true, true, true, gate),
            build(Os::Macos, false, false, false, release),
            build(Os::Other, true, true, true, dev),
            build(Os::Other, false, false, false, release),
        ];
        assert_eq!(
            table,
            [
                true, true, true, true, false, false, false, false, false, false, false, false
            ]
        );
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
