//! Which target folder a gate build uses.

use std::hash::{Hash as _, Hasher};
use std::path::{Path, PathBuf};

/// The gate profile folder under `base` for the checkout at `root`.
///
/// Cargo keys a local path crate by its path relative to the workspace, not by the checkout, so a
/// target directory shared between checkouts can reuse another checkout's code (OSC-1817). One
/// folder per checkout keeps them apart, and third-party artifacts stay reusable inside it.
/// It is only a cache: delete a checkout's folder once you finish with that checkout.
pub(crate) fn gate_target(base: &Path, root: &Path) -> PathBuf {
    base.join(format!("gate-{:016x}", checkout_key(root)))
}

/// FNV-1a over the checkout's canonical path: stable across runs and Rust releases, unlike
/// `DefaultHasher`.
fn checkout_key(root: &Path) -> u64 {
    // One checkout, one key: a relative path, another case or a verbatim prefix still names it.
    let canonical = std::fs::canonicalize(root).expect("the checkout being built exists");
    let mut key = Key(0xcbf2_9ce4_8422_2325);
    canonical.hash(&mut key);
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
    use std::fs;

    use super::*;

    #[test]
    fn each_checkout_gets_its_own_gate_target() {
        let base = Path::new("target");
        let scratch = crate::scratch::dir("gate-target");
        let first = scratch.path().join("capsula");
        let second = scratch.path().join("other/capsula");
        fs::create_dir_all(&first).expect("the first checkout");
        fs::create_dir_all(&second).expect("the second checkout");
        let first_target = gate_target(base, &first);
        let second_target = gate_target(base, &second);
        assert_ne!(
            first_target, second_target,
            "checkouts with the same folder name must not share a gate target"
        );
        assert_eq!(first_target, gate_target(base, &first));
        assert!(first_target.starts_with(base) && second_target.starts_with(base));
    }

    #[test]
    fn a_relative_path_names_the_same_checkout() {
        let base = Path::new("target");
        let here = std::env::current_dir().expect("a working directory");
        assert_eq!(gate_target(base, Path::new(".")), gate_target(base, &here));
    }

    #[cfg(windows)]
    #[test]
    fn windows_spellings_of_one_checkout_share_a_gate_target() {
        let base = Path::new("target");
        let checkout = crate::scratch::dir("gate-target-case");
        let path = checkout.path();
        let name = path
            .file_name()
            .expect("a checkout folder name")
            .to_string_lossy()
            .to_uppercase();
        let loud = path.with_file_name(name);
        let verbatim = PathBuf::from(format!(r"\\?\{}", path.display()));
        assert_eq!(gate_target(base, path), gate_target(base, &loud), "case");
        assert_eq!(
            gate_target(base, path),
            gate_target(base, &verbatim),
            "verbatim prefix"
        );
    }
}
