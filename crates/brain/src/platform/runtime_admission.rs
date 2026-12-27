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

pub(crate) fn require_mode(mode: Mode) -> io::Result<()> {
    if supports(mode) {
        Ok(())
    } else {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(windows)]
pub(crate) use crate::speech::staged::serve as serve_speech;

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
