//! Which target folder a gate build uses.

use std::hash::{Hash as _, Hasher};
use std::path::{Path, PathBuf};

/// The gate profile folder under `base` for the checkout at `root`.
///
/// Cargo keys a local path crate by its path relative to the workspace, not by the checkout, so a
/// target directory shared between checkouts can reuse another checkout's code (OSC-1817). One
/// folder per checkout keeps them apart, and third-party artifacts stay reusable inside it.
pub(crate) fn gate_target(base: &Path, root: &Path) -> PathBuf {
    base.join(format!("gate-{:016x}", checkout_key(root)))
}

/// FNV-1a over the checkout's path: stable across runs and Rust releases, unlike `DefaultHasher`.
fn checkout_key(root: &Path) -> u64 {
    let mut key = Key(0xcbf2_9ce4_8422_2325);
    root.hash(&mut key);
    key.0
}

struct Key(u64);

impl Hasher for Key {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_checkout_gets_its_own_gate_target() {
        let base = Path::new("target");
        let first = gate_target(base, Path::new("checkouts/capsula"));
        let second = gate_target(base, Path::new("other/capsula"));
        assert_ne!(
            first, second,
            "checkouts with the same folder name must not share a gate target"
        );
        assert_eq!(first, gate_target(base, Path::new("checkouts/capsula")));
        assert!(first.starts_with(base) && second.starts_with(base));
    }
}
