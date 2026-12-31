use std::io;

use kumochi_protocol::constants::{AppleIds, ProductIdentity};

use super::native_workers::ClaudeSetting;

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

const MAC_CLAUDE: ClaudeSetting = ClaudeSetting::Disabled;

/// The Claude host and its one-shot bridge require the same build admission.
#[must_use]
pub fn claude_mode() -> Option<Mode> {
    if supports(Mode::Detached) {
        return Some(Mode::Detached);
    }
    parent_claude(MAC_CLAUDE, ProductIdentity::ACTIVE).then_some(Mode::ParentBound)
}

fn parent_claude(setting: ClaudeSetting, identity: ProductIdentity) -> bool {
    matches!(setting, ClaudeSetting::Enabled)
        && admits_parent_bound(identity)
        && cfg!(not(any(
            feature = "first-light",
            feature = "speech-leaf-fixture",
            feature = "gate-fixture"
        )))
        && super::native_workers::contained(Mode::ParentBound, super::ContainmentTier::Group)
            .is_ok()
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
        && identity.mac_speech()
        && cfg!(not(any(
            feature = "first-light",
            feature = "speech-leaf-fixture",
            feature = "gate-fixture"
        )))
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
    fn only_an_enabled_ordinary_parent_build_can_host_claude_and_its_bridge() {
        use super::{ClaudeSetting, parent_claude};
        let ordinary = supports(Mode::ParentBound)
            && !cfg!(any(
                feature = "first-light",
                feature = "speech-leaf-fixture",
                feature = "gate-fixture"
            ));
        for identity in [
            ProductIdentity::DEV,
            ProductIdentity::RELEASE,
            ProductIdentity::GATE,
        ] {
            assert!(!parent_claude(ClaudeSetting::Disabled, identity));
            assert_eq!(
                parent_claude(ClaudeSetting::Enabled, identity),
                ordinary && identity != ProductIdentity::GATE
            );
        }
        let expected = if supports(Mode::Detached) {
            Some(Mode::Detached)
        } else if ordinary
            && ProductIdentity::ACTIVE != ProductIdentity::GATE
            && matches!(super::MAC_CLAUDE, ClaudeSetting::Enabled)
        {
            Some(Mode::ParentBound)
        } else {
            None
        };
        assert_eq!(super::claude_mode(), expected);
    }

    /// Dev and Release each start the ordinary workers only where the one build rule,
    /// `ProductIdentity::mac_speech`, admits that edition, on macOS 14 and without a fixture.
    /// Gate never does.
    #[test]
    fn ordinary_speech_requires_an_edition_the_build_admits_without_fixtures() {
        use super::{
            SpeechMode::{Leaf, Off, Replies},
            speech,
        };

        #[cfg(target_os = "macos")]
        let supported = objc2::available!(macos = 14.0)
            && !cfg!(any(
                feature = "first-light",
                feature = "speech-leaf-fixture",
                feature = "gate-fixture"
            ));
        #[cfg(not(target_os = "macos"))]
        let supported = false;
        assert!(!ProductIdentity::GATE.mac_speech());
        for edition in [
            ProductIdentity::DEV,
            ProductIdentity::RELEASE,
            ProductIdentity::GATE,
        ] {
            assert_eq!(speech(Off, edition), Off);
            let eligible = supported && edition.mac_speech();
            for on in [Replies, Leaf] {
                assert_eq!(speech(on, edition), if eligible { on } else { Off });
            }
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
