//! Win32 implementations of the core's platform functions.

pub(super) mod clipboard;
mod credential;
mod folders;
pub mod keys;
pub(super) mod microphone;
pub(super) mod pipe;
pub mod presence;
mod process;
pub(super) mod screen_watch;

#[cfg(test)]
pub(crate) use credential::assert_offline_native_header;
pub(crate) use credential::{WindowsKeyStageWriter, read_instance};
pub use folders::{data_dir, profile_folder};
pub(crate) use pipe::PipeClient;
pub use pipe::session_id;
pub(crate) use process::{launch_detached, launch_gate};

/// Milliseconds since boot, on the clock used for Windows message timestamps.
pub fn keyboard_ticks() -> u64 {
    use windows::Win32::System::SystemInformation::GetTickCount64;

    // SAFETY: the system clock read takes no arguments and writes no memory.
    unsafe { GetTickCount64() }
}

/// What a log line or a `Debug` shows of a Win32 failure: its code, never the OS message.
fn os_code(error: &windows::core::Error) -> impl std::fmt::Display {
    error.code()
}

#[cfg(test)]
mod owned_link_tests {
    use kumochi_protocol::constants::{ProductIdentity, StartMode};

    use crate::link::{AtReady, Relaunch};

    /// Windows has a transport and a session, so only the owned link's own guard refuses here,
    /// for either mode and whatever the policy.
    #[test]
    fn an_owned_link_is_unsupported_before_any_worker() {
        for mode in [StartMode::Normal, StartMode::Draw] {
            let (events, _) = async_channel::unbounded();
            let prepared = crate::link::prepare_owned(
                events,
                kumochi_protocol::message::AudioSession::QueuedRequired,
                kumochi_protocol::message::Narration::Plain,
                AtReady::new(|| Ok(())),
                mode,
            );
            assert_eq!(
                prepared.map(drop).map_err(|error| error.kind()),
                Err(std::io::ErrorKind::Unsupported),
                "{mode:?}"
            );
        }
    }

    #[test]
    fn no_relaunch_policy_admits_an_owned_link() {
        for mode in [StartMode::Normal, StartMode::Draw] {
            for normal in [Relaunch::Ordinary, Relaunch::Never] {
                let route =
                    crate::link::owned(AtReady::new(|| Ok(())), mode, ProductIdentity::DEV, normal);
                assert_eq!(
                    route.map(drop).map_err(|error| error.kind()),
                    Err(std::io::ErrorKind::Unsupported),
                    "{mode:?} {normal:?}"
                );
            }
        }
    }
}
