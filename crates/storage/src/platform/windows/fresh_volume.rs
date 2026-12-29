//! A newly formatted volume for tests, on a virtual disk this makes, attaches and takes away.
//! Ordinary scratch folders can't show how a volume's root is judged: its rights come from
//! formatting, and only a real root is checked as one.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Only the CI step that runs these tests sets it, so no one attaches a disk by accident.
const ASKED: &str = "KUMOCHI_TEST_FRESH_VOLUME";

/// A 64 MB NTFS volume at a drive letter that was free, its root's rights as formatting left
/// them. Dropping it detaches and deletes its disk, after a failed test too.
#[derive(Debug)]
pub struct FreshVolume {
    disk: PathBuf,
    root: PathBuf,
}

impl FreshVolume {
    /// Makes, attaches and formats the disk.
    ///
    /// # Panics
    /// Unless `KUMOCHI_TEST_FRESH_VOLUME` is set, when no drive letter is free, and when
    /// `diskpart` fails, as it does in a process that isn't elevated.
    #[must_use]
    pub fn attach() -> Self {
        assert!(
            std::env::var_os(ASKED).is_some(),
            "set {ASKED} to let this test attach a virtual disk"
        );
        let letter = (b'D'..=b'Z')
            .rev()
            .map(char::from)
            .find(|letter| !Path::new(&format!(r"{letter}:\")).exists())
            .expect("a free drive letter");
        let disk = std::env::temp_dir().join(format!(
            "kumochi-fresh-{}-{letter}.vhdx",
            std::process::id()
        ));
        // Made before the disk is, so a step that fails here still detaches and deletes it.
        let volume = Self {
            disk,
            root: PathBuf::from(format!(r"{letter}:\")),
        };
        let made = volume.diskpart(&format!(
            "create vdisk file=\"{}\" maximum=64 type=expandable\nattach vdisk\n\
             create partition primary\nformat fs=ntfs quick\nassign letter={letter}\n",
            volume.disk.display()
        ));
        assert!(made, "diskpart makes and attaches the volume");
        volume
    }

    /// The volume's root, as `X:\`.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether `diskpart` ran `script` to its end.
    fn diskpart(&self, script: &str) -> bool {
        let file = self.disk.with_extension("txt");
        let ran = std::fs::write(&file, script).is_ok()
            && Command::new("diskpart")
                .arg("/s")
                .arg(&file)
                .status()
                .is_ok_and(|status| status.success());
        // The script names only the disk; a leftover one is harmless, so its removal isn't checked.
        drop(std::fs::remove_file(&file));
        ran
    }
}

impl Drop for FreshVolume {
    fn drop(&mut self) {
        let detached = self.diskpart(&format!(
            "select vdisk file=\"{}\"\ndetach vdisk\n",
            self.disk.display()
        ));
        let deleted = std::fs::remove_file(&self.disk).is_ok() || !self.disk.exists();
        // A failing test already says why; a second panic would only abort its report.
        assert!(
            (detached && deleted) || std::thread::panicking(),
            "the test volume's disk is detached and deleted"
        );
    }
}
