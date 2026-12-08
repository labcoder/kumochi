//! Protected filesystem operations: Windows' application data roots, folder chain check, marker
//! files, private folders, deletion and model storage, and dormant macOS shell-file primitives.

#![cfg(any(target_os = "macos", windows))]

mod platform;
#[cfg(all(test, windows))]
#[path = "../../../tests/support/scratch.rs"]
#[expect(
    dead_code,
    clippy::print_stderr,
    reason = "the shared fixture serves several crates and reports cleanup failures during unwind"
)]
mod scratch;

pub use platform::Untrusted;
#[cfg(target_os = "macos")]
pub use platform::macos::{
    AcquisitionError, Added, AdmittedLock, AdmittedLog, ApplicationSupportError, HeldFolder,
    INSTANCE_LEN, InstanceItem, InstanceWriter, ItemError, Marker, Product, ProductFolder,
    Retention, Role, Seal, SettingsWriteError, ShellStorage, StageReader, StageWriter, Support,
    admit_support, application_support_dir, check_named, check_product_folder, create_private_dir,
    create_private_file, discard_entry, hold_chain, hold_or_create_plain, hold_plain,
    hold_private_chain, instance_edition, keep_sealed, mark, mark_len, marker, open_private_write,
    open_sealed, open_shell_storage, owner_only_dir, private_tree, read_settings,
    remove_private_tree, remove_tree, replace_settings, resume_private_write, seal_and_publish,
    unmark, validate_private_path, wiped_view,
};
#[cfg(windows)]
pub use platform::windows::{
    AppDataError, Marker, SQLITE_FILES, Today, admit_leaf, check_leaf, check_model_final,
    create_model_dir, create_model_write, discard_model, hold_chain, hold_file,
    hold_model_creation, hold_or_create_plain, hold_plain, keep_model_final, known_folder,
    local_app_data, mark, mark_len, marker, model_file, model_final, new_owner_only_dir,
    open_model_write, owner_only_dir, private_dir, product_folder, publish_model,
    remove_model_tree, remove_tree, resume_model_write, roaming_app_data, unmark, user_sid,
    validate_model_path,
};
#[cfg(all(windows, any(test, feature = "test-support")))]
pub use platform::windows::{
    DaclEntry, dacl_entries, dacl_sddl, pause_after_check, paused, set_dacl, set_junction,
};

/// The checks [`hold_chain`] is built from, for the brain's own protected operations.
#[cfg(windows)]
pub mod checked {
    pub use crate::platform::windows::{
        Aces, Kind, Security, Trusted, check, check_marker, file_id, final_path_matches, open,
        open_checked, same_final_path,
    };
}
