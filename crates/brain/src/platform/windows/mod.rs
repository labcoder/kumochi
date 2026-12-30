//! Win32 implementations of the brain's platform functions.

mod capture;
mod clock;
mod container;
mod credential;
mod elements;
#[cfg(feature = "test-support")]
pub use elements::measurement::{WindowProbe, WindowSample, WindowSession};
#[cfg(test)]
pub(crate) mod fake_claude;
mod fault;
mod folders;
mod fs;
mod library;
mod memory;
#[expect(dead_code, reason = "A6 opens OCR; tests never run native recognition")]
pub(crate) mod ocr;
mod pipe;
mod process;
mod protected;
mod spawn;

pub(crate) use capture::{DISPLAY_CAPTURE, display_at, screen_capturer};
#[cfg(draw_replay)]
pub(crate) use capture::{MARKS_PICTURE, marks_capturer};
#[cfg(draw_replay)]
pub(crate) use clock::qpc_now;
pub(crate) use clock::{qpc_age, qpc_at, qpc_left};
pub use container::Container;
pub(crate) use credential::WindowsCredentialStore;
pub use credential::{delete_instance, store_instance};
pub(crate) use elements::screen_elements;
#[cfg(debug_assertions)]
pub(crate) use fault::call_throwing_export;
pub use fault::quiet_failures;
#[cfg(debug_assertions)]
pub use fault::raise_access_violation;
pub(crate) use folders::account_config_dir;
pub use folders::{config_dir, data_dir, product_folder, session_lock_path};
pub use fs::{STORE_SWAP, free_space, links_unsupported, model_free_space, replace_file};
pub(crate) use fs::{
    confirm_file, create_new_file, entry_is_file, flush_file, len, link_file, publish_file,
    remove_file,
};
#[cfg(target_arch = "x86_64")]
pub(crate) use kumochi_process::own_process_limit;
pub use kumochi_process::system_env;
pub use kumochi_process::{Helper, Job};
pub(super) use library::{Library, RawExport, missing_dependency, modules, system_dir};
pub(crate) use memory::{free_card_memory, installed_memory};
#[cfg(test)]
pub(crate) use pipe::test_pair;
pub(crate) use pipe::{
    GATE_SHELL, PipeClient, ShellOwner, admit_gate, bridge_peer, open_bridge, shell_connection,
};
pub use pipe::{
    PipeServer, client_image, client_process, create_owner_only, exit_code, has_exited,
    process_image, server_image, session_id,
};
pub use process::{detached_command, launch_detached, run_installer};
#[cfg(test)]
pub(super) use protected::final_path_matches;
#[cfg(test)]
pub(crate) use protected::local_app_data;
#[cfg(test)]
pub(crate) use protected::{DaclEntry, dacl_entries, dacl_sddl, set_dacl, this_user};
pub(super) use protected::{check_marker, file_id};
pub(crate) use protected::{profile_dir, user_folders};
pub use spawn::spawn;
pub(crate) use spawn::spawn_if;
#[cfg(test)]
pub(crate) use spawn::{SpawnEdge, observe_next_spawn};

pub(crate) fn session_ending() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};

    // SAFETY: reads one scalar metric of the current session.
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

/// Detached is the one launch with an adapter here, runtime-enabled: its helpers join a Job from
/// creation.
pub(super) const fn launch_containment(mode: super::Mode) -> super::Containment {
    match mode {
        super::Mode::Detached => super::Containment::RuntimeEnabled(super::ContainmentTier::Kernel),
        super::Mode::ParentBound => super::Containment::Unsupported,
    }
}

#[cfg(test)]
#[test]
fn only_detached_starts_have_a_runtime_enabled_kernel_tier() {
    use super::{Containment, ContainmentTier, Mode, containment, supports};

    assert!(supports(Mode::Detached));
    assert!(!supports(Mode::ParentBound));
    assert_eq!(
        containment(Mode::Detached),
        Containment::RuntimeEnabled(ContainmentTier::Kernel)
    );
    assert_eq!(containment(Mode::ParentBound), Containment::Unsupported);
}
