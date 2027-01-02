#[expect(
    unsafe_code,
    reason = "loads ScreenCaptureKit, reads the OS version and calls the capture APIs"
)]
pub(super) mod capture;
#[expect(
    unsafe_code,
    reason = "the guard can recover a suspended child by its audit token"
)]
pub(super) mod claude_group;
pub(super) mod claude_install;
#[expect(
    unsafe_code,
    reason = "calls the Security framework's file keychain API"
)]
pub(super) mod claude_keychain;
pub(super) mod clock;
#[expect(
    unsafe_code,
    reason = "the Keychain store calls Security and LocalAuthentication"
)]
pub(super) mod credential;
#[expect(
    unsafe_code,
    reason = "installs the held store's hooks in SQLite's call table, which SQLite calls"
)]
pub(super) mod held_store;
pub(super) mod instance;
#[expect(
    unsafe_code,
    reason = "the leaf checks inherited descriptors and code identity and ends with _exit"
)]
pub(super) mod leaf;
pub(super) mod log;
#[expect(unsafe_code, reason = "reads the installed memory from sysctl")]
pub(super) mod memory;
#[expect(unsafe_code, reason = "calls Vision on an in-memory bitmap")]
pub(super) mod ocr;
#[expect(
    unsafe_code,
    reason = "the parent watch owns Darwin process and kqueue calls"
)]
pub(super) mod parent;
pub(super) mod settings;
#[cfg(not(speech_leaf_fixture))]
mod speech;
#[cfg(not(speech_leaf_fixture))]
pub use speech::serve_speech_leaf;
#[cfg(speech_leaf_fixture)]
pub mod speech_fixture;
#[expect(
    unsafe_code,
    reason = "Security validates signed speech code and its live status"
)]
mod speech_package;
pub(super) mod update;

/// Serves the screen worker once the brain that started it has admitted it on `socket`, the
/// inherited admission socket. A refused admission exits without serving. The seat is held while
/// it serves. It opens no log: a leaf has no environment to find one in.
///
/// # Errors
/// `Unsupported` unless this edition admits a parent-bound start; then a framing or transport
/// failure.
pub fn serve_screen_leaf(
    socket: std::os::fd::OwnedFd,
) -> Result<(), kumochi_protocol::frame::FrameError> {
    use kumochi_protocol::constants::ProductIdentity;

    if !super::admits_parent_bound(ProductIdentity::ACTIVE) {
        return Err(kumochi_protocol::frame::FrameError::Io(
            std::io::ErrorKind::Unsupported.into(),
        ));
    }
    let _seat = leaf::admit(super::unix::process::LeafRole::Screen, socket);
    crate::screen::actor::serve_admitted()
}

/// Parent-bound is the one launch with an adapter here: a private process group and the
/// original-parent watch, on every build.
pub(super) const fn launch_containment(mode: super::Mode) -> super::Containment {
    match mode {
        super::Mode::ParentBound => {
            super::Containment::RuntimeEnabled(super::ContainmentTier::Group)
        }
        super::Mode::Detached => super::Containment::Unsupported,
    }
}

#[cfg(test)]
#[test]
fn only_parent_bound_has_a_group_tier_and_every_build_enables_it() {
    use super::{Containment, ContainmentTier, Mode, containment, supports};

    assert!(!supports(Mode::Detached));
    assert!(supports(Mode::ParentBound));
    assert_eq!(containment(Mode::Detached), Containment::Unsupported);
    assert_eq!(
        containment(Mode::ParentBound),
        Containment::RuntimeEnabled(ContainmentTier::Group)
    );
}
