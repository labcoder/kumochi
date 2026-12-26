#[expect(
    unsafe_code,
    reason = "loads ScreenCaptureKit, reads the OS version and calls the capture APIs"
)]
pub(super) mod capture;
#[cfg(test)]
#[expect(
    unsafe_code,
    reason = "the guard fixture adopts inherited descriptors and sets a signal handler"
)]
pub(super) mod claude_group;
pub(super) mod claude_install;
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
#[cfg_attr(
    not(any(test, speech_leaf_fixture)),
    expect(
        dead_code,
        reason = "Mac leaf routes stay dormant until the signed composition passes"
    )
)]
#[expect(
    unsafe_code,
    reason = "the leaf checks inherited descriptors and code identity and ends with _exit"
)]
pub(super) mod leaf;
pub(super) mod log;
#[expect(unsafe_code, reason = "reads the installed memory from sysctl")]
pub(super) mod memory;
#[expect(
    unsafe_code,
    reason = "the parent watch owns Darwin process and kqueue calls"
)]
pub(super) mod parent;
pub(super) mod settings;
#[cfg(speech_leaf_fixture)]
pub mod speech_fixture;
#[cfg(speech_leaf_fixture)]
#[expect(
    unsafe_code,
    reason = "Security validates signed speech code and its live status"
)]
mod speech_package;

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
