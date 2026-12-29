//! Windows: the application data roots, holding a folder chain, the checks it's built from, and
//! the marker, plain-hold, deletion and model operations on a held chain.

mod admit;
mod files;
mod folders;
#[cfg(any(test, feature = "test-support"))]
mod fresh_volume;
mod gate;
mod models;
mod protected;

pub use super::partial::{Left, PartialFile, PublishRefused};
pub use admit::{SQLITE_FILES, admit_leaf};
pub use files::claim_panics;
pub use files::{
    Marker, check_marker, file_id, hold_or_create_plain, hold_plain, mark, mark_len, marker,
    private_dir, remove_tree, same_entry, save_panic, unmark,
};
pub use folders::{
    AppDataError, Today, account_roaming_app_data, local_app_data, roaming_app_data,
};
pub use gate::GateRun;
pub use models::{
    check_model_final, create_model_dir, create_model_write, discard_model, discard_model_partial,
    hold_model_creation, keep_model_final, model_file, model_final, open_model_write,
    publish_model, remove_model_file, remove_model_tree, resume_model_write, validate_model_path,
};

#[cfg(any(test, feature = "test-support"))]
pub use fresh_volume::FreshVolume;
pub use protected::{
    Aces, Kind, Refused, Security, Trusted, check, check_leaf, existing_product_folder,
    final_path_matches, hold_chain, known_folder, new_owner_only_dir, open, open_checked,
    owner_only_dir, product_folder, refused_at, same_final_path, user_sid,
};
#[cfg(any(test, feature = "test-support"))]
pub use protected::{DaclEntry, dacl_entries, dacl_sddl, set_dacl, set_junction};

/// A scratch folder under the local application data folder, a trusted root; other accounts may
/// change the temp folder.
#[cfg(test)]
fn trusted_scratch(name: &str) -> crate::scratch::Scratch {
    crate::scratch::Scratch::under(
        &known_folder(windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData)
            .expect("local app data"),
        name,
    )
}
