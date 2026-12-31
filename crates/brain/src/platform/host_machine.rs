//! Local continuity evidence: a nonsecret anchor and separately held authority custody.

use std::fmt;
use std::path::Path;

use sha2::{Digest as _, Sha256};

#[cfg(any(windows, target_os = "macos"))]
#[cfg_attr(
    all(debug_assertions, feature = "test-support", not(test)),
    expect(dead_code, reason = "fixtures never resolve the installed anchor")
)]
mod anchor;
#[cfg(any(windows, target_os = "macos"))]
use anchor::native;

/// Whether a native local anchor and custody adapter ships on this platform.
pub(crate) const SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));

pub(crate) fn admitted_leaf(path: &Path) -> bool {
    match super::entry_is_file(path) {
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        #[cfg(target_os = "macos")]
        Ok(_) => native::admitted_path(path),
        #[cfg(not(target_os = "macos"))]
        Ok(is_file) => is_file,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Ordinary,
    Maintenance,
}

/// The host anchor and the held objects it can bind this authority to.
pub(crate) struct Machine {
    anchor: Option<[u8; 32]>,
    custody: [u8; 32],
    #[cfg(any(windows, target_os = "macos"))]
    held: Option<native::Held>,
}

impl fmt::Debug for Machine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Machine").finish_non_exhaustive()
    }
}

impl Machine {
    /// Binds a host ID to this authority and its anchor, or refuses a custody-only open.
    pub(crate) fn binding(&self, host: &str) -> Option<[u8; 32]> {
        let mut hash = Sha256::new_with_prefix(b"kumochi/profile-host/v2\0");
        hash.update(self.anchor?);
        hash.update(self.custody);
        hash.update(host.as_bytes());
        Some(hash.finalize().into())
    }

    /// The tag to record before writing a credential, independent of the anchor file's bytes.
    pub(crate) const fn custody(&self) -> [u8; 32] {
        self.custody
    }

    /// Rechecks both held objects and their names before granting cleanup authority.
    pub(crate) fn cleanup_custody(&self) -> Option<[u8; 32]> {
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(held) = &self.held {
            return (held.custody()? == self.custody).then_some(self.custody);
        }
        cfg!(any(test, all(debug_assertions, feature = "test-support"))).then_some(self.custody)
    }

    /// Supplies deterministic, independent anchor and custody evidence to authority tests and
    /// fixtures.
    #[cfg(any(
        test,
        all(
            debug_assertions,
            feature = "test-support",
            any(windows, target_os = "macos")
        )
    ))]
    pub(crate) const fn test(id: u8, custody: u8) -> Self {
        Self {
            anchor: Some([id; 32]),
            custody: [custody; 32],
            #[cfg(any(windows, target_os = "macos"))]
            held: None,
        }
    }
}

/// Takes custody of an existing authority. Ordinary startup requires a valid anchor and may
/// create it at a missing canonical name. Maintenance never creates it and can hold custody alone.
#[cfg(all(
    any(windows, target_os = "macos"),
    not(any(test, all(debug_assertions, feature = "test-support")))
))]
pub(crate) fn current(authority_path: &Path, access: Access) -> Option<Machine> {
    anchor::in_root(authority_path, &native::local_root()?, access)
}

/// Test builds, including dependents' fixtures, never touch an installed anchor or depend on
/// where it is; native filesystem tests use scratch.
#[cfg(all(
    any(windows, target_os = "macos"),
    any(test, all(debug_assertions, feature = "test-support"))
))]
pub(crate) fn current(authority_path: &Path, _: Access) -> Option<Machine> {
    authority_path.is_absolute().then_some(Machine::test(1, 1))
}

/// Removes the anchor kept below `root`, for an uninstall that leaves no connections. Anything in
/// its folder that isn't its own stays.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn forget_anchor(root: &Path) -> Result<(), super::Untrusted> {
    anchor::forget(root)
}

/// Unsupported platforms keep no anchor.
#[cfg(not(any(windows, target_os = "macos")))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "uninstall uses the same fallible anchor-removal interface on every target"
)]
pub(crate) const fn forget_anchor(_: &Path) -> Result<(), super::Untrusted> {
    Ok(())
}

/// Unsupported platforms don't configure an inline host.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) const fn current(_: &Path, _: Access) -> Option<Machine> {
    None
}

#[cfg(test)]
mod tests;
