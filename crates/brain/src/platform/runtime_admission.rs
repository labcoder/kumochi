use std::io;

use kumochi_protocol::constants::{AppleIds, ProductIdentity};

/// The brain's launch and lifetime contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The brain runs independently of the shell that starts it.
    Detached,
    /// The shell starts the brain with an inherited pair and owns its lifetime.
    ParentBound,
}

/// Whether this build has the native adapters for the requested mode and admits it at runtime,
/// as the platform backend's containment states.
#[must_use]
pub const fn supports(mode: Mode) -> bool {
    matches!(
        super::containment(mode),
        super::Containment::RuntimeEnabled(_)
    )
}

/// Whether a parent-bound start may take its descriptors as `identity`, an edition
/// [`AppleIds::admitted`] allows on the Mac.
#[must_use]
pub fn admits_parent_bound(identity: ProductIdentity) -> bool {
    supports(Mode::ParentBound) && AppleIds::admitted(identity).is_some()
}

/// The ordinary parent-bound speech workers, independent of the signed fixture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechMode {
    /// No speech worker.
    Off,
    /// Only the worker for spoken replies in the languages Phonon doesn't speak.
    Replies,
    /// Every speech leaf: speech input's and that one.
    Leaf,
}

/// Which speech path this parent-bound build may start and serve.
#[must_use]
pub fn speech_mode() -> SpeechMode {
    speech(super::MAC_SPEECH, ProductIdentity::ACTIVE)
}

fn speech(selected: SpeechMode, identity: ProductIdentity) -> SpeechMode {
    #[cfg(target_os = "macos")]
    let supported = objc2::available!(macos = 14.0);
    #[cfg(not(target_os = "macos"))]
    let supported = false;
    if supported
        && identity == ProductIdentity::DEV
        && cfg!(all(
            debug_assertions,
            target_arch = "aarch64",
            not(feature = "first-light"),
            not(feature = "speech-leaf-fixture"),
            not(feature = "gate-fixture")
        ))
    {
        selected
    } else {
        SpeechMode::Off
    }
}

pub(crate) fn require_mode(mode: Mode) -> io::Result<()> {
    if supports(mode) {
        Ok(())
    } else {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(windows)]
pub(crate) use crate::speech::windows::serve as serve_speech;

#[cfg(not(windows))]
pub(crate) fn serve_speech() -> Result<(), kumochi_protocol::frame::FrameError> {
    Err(io::Error::from(io::ErrorKind::Unsupported).into())
}

#[cfg(windows)]
pub(crate) use super::voice_worker::serve as serve_voice;

#[cfg(not(windows))]
pub(crate) fn serve_voice() -> Result<(), kumochi_protocol::frame::FrameError> {
    Err(io::Error::from(io::ErrorKind::Unsupported).into())
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::constants::ProductIdentity;

    use super::{Mode, admits_parent_bound, supports};

    #[test]
    fn ordinary_speech_requires_an_enabled_dev_without_fixtures() {
        use super::{
            SpeechMode::{Leaf, Off, Replies},
            speech,
        };

        assert_eq!(speech(Off, ProductIdentity::DEV), Off);
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let eligible = objc2::available!(macos = 14.0)
            && cfg!(debug_assertions)
            && !cfg!(any(
                draw_replay,
                speech_leaf_fixture,
                feature = "gate-fixture"
            ));
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        let eligible = false;
        for on in [Replies, Leaf] {
            assert_eq!(speech(on, ProductIdentity::GATE), Off);
            assert_eq!(speech(on, ProductIdentity::RELEASE), Off);
            let dev = speech(on, ProductIdentity::DEV);
            assert_eq!(dev, if eligible { on } else { Off });
        }
    }

    #[test]
    fn a_supporting_build_admits_dev_and_release_parent_bound_and_never_gate() {
        let supported = supports(Mode::ParentBound);
        for (identity, admitted) in [
            (ProductIdentity::DEV, supported),
            (ProductIdentity::GATE, false),
            (ProductIdentity::RELEASE, supported),
        ] {
            assert_eq!(admits_parent_bound(identity), admitted);
        }
    }
}
