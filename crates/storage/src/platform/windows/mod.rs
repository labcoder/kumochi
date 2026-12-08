//! Windows: the application data roots, holding a folder chain, the checks it's built from, and
//! the marker, plain-hold and deletion operations on a held chain.

mod admit;
mod files;
mod folders;
mod protected;

pub use admit::{SQLITE_FILES, admit_leaf};
pub use files::{
    check_marker, file_id, hold_file, hold_or_create_plain, hold_plain, mark, mark_len, marker,
    names, private_dir, remove_tree, unlink_on_close, unmark,
};
#[cfg(any(test, feature = "test-support"))]
pub use files::{pause_after_check, paused};
pub use folders::{AppDataError, Today, local_app_data, roaming_app_data};

pub use protected::{
    Aces, Kind, Security, Trusted, attributes, check, check_leaf, final_path_matches, hold_chain,
    known_folder, new_owner_only_dir, open, open_checked, owner_only_dir, product_folder,
    same_final_path, user_sid,
};
#[cfg(any(test, feature = "test-support"))]
pub use protected::{DaclEntry, dacl_entries, dacl_sddl, set_dacl, set_junction};
