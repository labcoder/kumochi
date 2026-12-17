//! Which target folder a gate build uses.

use std::hash::{Hash as _, Hasher};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

/// The gate profile folder under `base` for the checkout at `root`.
///
/// Cargo keys a local path crate by its path relative to the workspace, not by the checkout, so a
/// target directory shared between checkouts can reuse another checkout's code (OSC-1817). One
/// folder per checkout keeps them apart, and third-party artifacts stay reusable inside it.
/// It is only a cache: delete a checkout's folder once you finish with that checkout.
pub(crate) fn gate_target(base: &Path, root: &Path) -> Result<PathBuf> {
    Ok(base.join(format!("gate-{:016x}", checkout_key(root)?)))
}

/// FNV-1a over the checkout's canonical path: stable across runs and Rust releases, unlike
/// `DefaultHasher`.
fn checkout_key(root: &Path) -> Result<u64> {
    // One checkout, one key: a relative path, another case or a verbatim prefix still names it.
    let canonical = std::fs::canonicalize(root)
        .with_context(|| format!("canonicalizing the checkout at {}", root.display()))?;
    let mut key = Key(0xcbf2_9ce4_8422_2325);
    canonical.hash(&mut key);
    Ok(key.0)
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

    fn target(root: &Path) -> PathBuf {
        gate_target(Path::new("target"), root).expect("an existing checkout has a gate target")
    }

    #[test]
    fn each_checkout_gets_its_own_gate_target() {
        let scratch = crate::scratch::dir("gate-target");
        let first = scratch.path().join("capsula");
        let second = scratch.path().join("other/capsula");
        fs::create_dir_all(&first).expect("the first checkout");
        fs::create_dir_all(&second).expect("the second checkout");
        let first_target = target(&first);
        let second_target = target(&second);
        assert_ne!(
            first_target, second_target,
            "checkouts with the same folder name must not share a gate target"
        );
        assert_eq!(first_target, target(&first));
        assert!(
            first_target.starts_with("target") && second_target.starts_with("target"),
            "both stay under the base"
        );
    }

    #[test]
    fn a_relative_path_names_the_same_checkout() {
        let here = std::env::current_dir().expect("a working directory");
        assert_eq!(target(Path::new(".")), target(&here));
    }

    #[test]
    fn a_missing_checkout_is_an_error_naming_it() {
        let scratch = crate::scratch::dir("gate-target-missing");
        let missing = scratch.path().join("missing");
        let error = gate_target(Path::new("target"), &missing).expect_err("a missing checkout");
        assert!(
            format!("{error:#}").contains("missing"),
            "the error names the path: {error:#}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_spellings_of_one_checkout_share_a_gate_target() {
        let checkout = crate::scratch::dir("gate-target-case");
        let path = checkout.path();
        let name = path
            .file_name()
            .expect("a checkout folder name")
            .to_string_lossy()
            .to_uppercase();
        let loud = path.with_file_name(name);
        assert_ne!(path, loud.as_path(), "the fixture name must differ in case");
        let verbatim = PathBuf::from(format!(r"\\?\{}", path.display()));
        assert_eq!(target(path), target(&loud), "case");
        assert_eq!(target(path), target(&verbatim), "verbatim prefix");
    }
}
