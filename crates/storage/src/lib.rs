//! Protected filesystem operations: Windows' application data roots, folder chain check, marker
//! files, private folders, deletion and model storage, and macOS shell and protected file operations.
//! Other systems get only the shared `Untrusted` refusal.

#[cfg(any(test, feature = "test-support"))]
mod pause;
mod platform;
#[cfg(all(test, windows))]
#[path = "../../../tests/support/scratch.rs"]
#[expect(
    dead_code,
    clippy::print_stderr,
    reason = "the shared fixture serves several crates and reports cleanup failures during unwind"
)]
mod scratch;

// A build that selects test targets turns `test-support` on for its binaries too, and these hooks
// can stall or re-anchor a protected write, so no optimized build may carry them.
#[cfg(all(feature = "test-support", not(debug_assertions)))]
compile_error!(
    "kumochi-storage's test-support hooks are for debug test builds: build release binaries \
     without test targets, as in `cargo build --release`"
);

#[cfg(any(test, feature = "test-support"))]
pub use pause::{pause_after_check, paused};
pub use platform::Untrusted;

/// Disposable shader data in the local profile, including any incomplete write.
pub const SHADER_CACHE_DIR: &str = "ShaderCache";

/// The complete set of panic records in an edition's logs folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanicFile {
    /// The window process.
    Shell,
    /// The main background process, never its helpers.
    Brain,
}

impl PanicFile {
    /// Maximum bytes in one complete record.
    pub const MAX_BYTES: usize = 1023;

    /// A reserved basename, outside the daily log rotation.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Shell => "shell-panic.txt",
            Self::Brain => "brain-panic.txt",
        }
    }
}
#[cfg(all(target_os = "macos", debug_assertions))]
pub use platform::macos::apart_from_support;
#[cfg(target_os = "macos")]
pub use platform::macos::{
    AcquisitionError, Added, AdmittedLock, AdmittedLog, ApplicationSupportError, HeldFolder,
    INSTANCE_LEN, InstanceItem, InstanceWriter, ItemError, Left, Marker, PartialFile, Product,
    ProductFolder, PublishRefused, Retention, Role, Seal, SettingsWriteError, ShellStorage,
    StageReader, StageWriter, Support, account_home, admit_support, application_support_dir,
    check_model_final, check_named, check_product_folder, claim_panics, create_model_dir,
    create_model_write, create_private_dir, create_private_file, discard_entry, discard_model,
    discard_model_partial, hold_chain, hold_local_chain, hold_model_chain, hold_model_creation,
    hold_or_create_plain, hold_plain, hold_private_chain, instance_edition, keep_model_final,
    keep_sealed, mark, mark_len, marker, model_file, model_final, open_model_write,
    open_private_write, open_sealed, open_shell_storage, owner_only_dir, private_tree,
    publish_model, read_settings, remove_model_file, remove_model_tree, remove_private_file,
    remove_private_tree, remove_tree, replace_settings, resume_model_write, resume_private_write,
    seal_and_publish, unmark, validate_model_path, validate_private_path, wiped_view,
};
#[cfg(all(target_os = "macos", any(test, feature = "test-support")))]
pub use platform::macos::{anchor_models_at, with_sync_root};
#[cfg(windows)]
pub use platform::windows::{
    AppDataError, GateRun, Left, Marker, PartialFile, PublishRefused, Refused, SQLITE_FILES, Today,
    account_roaming_app_data, admit_leaf, check_leaf, check_model_final, claim_panics,
    create_model_dir, create_model_write, discard_model, discard_model_partial,
    existing_product_folder, hold_chain, hold_model_creation, hold_or_create_plain, hold_plain,
    keep_model_final, known_folder, local_app_data, mark, mark_len, marker, model_file,
    model_final, new_owner_only_dir, open_model_write, owner_only_dir, private_dir, product_folder,
    publish_model, refused_at, remove_model_file, remove_model_tree, remove_tree,
    resume_model_write, roaming_app_data, save_panic, unmark, user_sid, validate_model_path,
};
#[cfg(all(windows, any(test, feature = "test-support")))]
pub use platform::windows::{DaclEntry, dacl_entries, dacl_sddl, set_dacl, set_junction};

/// The checks [`hold_chain`] is built from, for the brain's own protected operations.
#[cfg(windows)]
pub mod checked {
    pub use crate::platform::windows::{
        Aces, Kind, Security, Trusted, check, check_marker, file_id, final_path_matches, open,
        open_checked, same_entry, same_final_path,
    };
}
