#[expect(
    unsafe_code,
    reason = "loads ScreenCaptureKit, reads the OS version and calls the capture APIs"
)]
pub(super) mod capture;
pub(super) mod claude_install;
pub(super) mod clock;
#[expect(
    unsafe_code,
    reason = "the Keychain store calls Security and LocalAuthentication"
)]
pub(super) mod credential;
pub(super) mod entry;
#[expect(
    unsafe_code,
    reason = "installs the held store's hooks in SQLite's call table, which SQLite calls"
)]
pub(super) mod held_store;
pub(super) mod instance;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the macOS speech worker loop arms it before serving (OSC-1159)"
    )
)]
#[expect(unsafe_code, reason = "a worker whose brain is gone ends with _exit")]
pub(super) mod leaf;
pub(super) mod log;
#[expect(unsafe_code, reason = "reads the inherited sockets' options")]
pub(super) mod pair;
#[expect(
    unsafe_code,
    reason = "the parent watch owns Darwin process and kqueue calls"
)]
pub(super) mod parent;
pub(super) mod settings;
pub(super) mod stream;

/// Parent-bound is the one launch with an adapter here: a private process group and the
/// original-parent watch. It's runtime-enabled only in a `first-light` build, until a held store
/// and an admitted log land, and staged otherwise.
pub(super) const fn launch_containment(mode: super::Mode) -> super::Containment {
    match mode {
        super::Mode::ParentBound if cfg!(feature = "first-light") => {
            super::Containment::RuntimeEnabled(super::ContainmentTier::Group)
        }
        super::Mode::ParentBound => super::Containment::Staged(super::ContainmentTier::Group),
        super::Mode::Detached => super::Containment::Unsupported,
    }
}

#[cfg(test)]
#[test]
fn only_parent_bound_has_a_group_tier_and_first_light_enables_it() {
    use super::{Containment, ContainmentTier, Mode, containment, supports};

    let first_light = cfg!(feature = "first-light");
    assert!(!supports(Mode::Detached));
    assert_eq!(supports(Mode::ParentBound), first_light);
    assert_eq!(containment(Mode::Detached), Containment::Unsupported);
    assert_eq!(
        containment(Mode::ParentBound),
        if first_light {
            Containment::RuntimeEnabled(ContainmentTier::Group)
        } else {
            Containment::Staged(ContainmentTier::Group)
        }
    );
}
