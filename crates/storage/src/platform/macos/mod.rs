mod anchored_models;
mod erase;
mod files;
mod folders;
mod instance;
mod item;
mod models;
mod private;
mod protected;
mod settings;
mod shell_files;
mod stage;

pub use super::partial::{Left, PartialFile, PublishRefused};
pub use crate::platform::unix::AcquisitionError;
#[cfg(any(test, feature = "test-support"))]
pub use anchored_models::anchor_models_at;
#[cfg(debug_assertions)]
pub use anchored_models::apart_from_support;
pub use anchored_models::{
    check_model_final, create_model_dir, create_model_write, discard_model, discard_model_partial,
    hold_model_chain, hold_model_creation, keep_model_final, model_file, model_final,
    open_model_write, publish_model, remove_model_file, remove_model_tree, resume_model_write,
    validate_model_path,
};
pub use files::{
    Marker, hold_or_create_plain, hold_plain, mark, mark_len, marker, remove_tree, unmark,
};
pub use folders::{ApplicationSupportError, account_home, application_support_dir};
pub use instance::{Added, INSTANCE_LEN, InstanceItem, InstanceWriter};
pub use item::{ItemError, Role, instance_edition, wiped_view};
pub use models::{
    Seal, check_named, create_private_dir, create_private_file, discard_entry, hold_private_chain,
    keep_sealed, open_private_write, open_sealed, remove_private_file, remove_private_tree,
    resume_private_write, seal_and_publish, validate_private_path,
};
#[cfg(any(test, feature = "test-support"))]
pub use private::with_sync_root;
pub use private::{hold_local_chain, owner_only_dir, private_tree};
pub use protected::{check_product_folder, hold_chain};
pub use settings::{SettingsWriteError, read_settings, replace_settings};
pub use shell_files::claim_panics;
pub use shell_files::{
    AdmittedLock, AdmittedLog, HeldFolder, Product, ProductFolder, Retention, ShellStorage,
    Support, admit_support, open_shell_storage,
};
pub use stage::{StageReader, StageWriter};
