//! Win32 implementations of the core's platform functions.

pub(super) mod above;
pub(super) mod activation;
pub(super) mod app_name;
pub(super) mod clip;
pub(super) mod clipboard;
pub(crate) mod contained;
mod credential;
mod folders;
pub mod foreground;
pub(super) mod host;
pub mod keys;
pub(super) mod microphone;
pub(crate) mod picked;
pub(super) mod pipe;
pub mod presence;
mod process;
pub(super) mod screen_watch;

#[cfg(test)]
pub(crate) use credential::assert_offline_native_header;
pub(crate) use credential::{WindowsKeyStageWriter, read_instance};
pub(crate) use folders::{admit_data_dir, named_refusal};
pub use folders::{data_dir, profile_folder};
pub(crate) use pipe::PipeClient;
pub use pipe::session_id;
pub use process::run_brain;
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
mod quit_tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use kumochi_protocol::message::AudioSession;

    use crate::link::{LinkEvent, LinkState, Refusal, Relaunch, start_scripted_with};
    use crate::platform::{Failed, LinkError};

    const BOUND: Duration = Duration::from_secs(10);

    /// A busy pipe is only that attempt's, never a brain that exited 75: a link that doesn't
    /// relaunch ends on it as a plain connect failure. Mutation: a busy pipe reads as a busy brain.
    #[test]
    fn a_busy_pipe_is_a_plain_connect_failure() {
        let (events, states) = async_channel::unbounded();
        let link = start_scripted_with(events, AudioSession::Legacy, Relaunch::Never, |_, _, _| {
            Err(Failed::from(LinkError::PipeBusy))
        });
        while !matches!(
            states.recv_blocking().expect("the link reports Failed"),
            LinkEvent::State(LinkState::Failed)
        ) {}
        assert_eq!(link.reason(), Some(Refusal::Connect));
    }

    /// A Quit during a failed attempt keeps only the brain's own refusal: a busy pipe is that
    /// attempt's, not a brain that exited 75. Mutation: keep whatever reads as a busy brain.
    #[test]
    fn a_quit_keeps_a_busy_brain_but_not_a_busy_pipe() {
        for relaunch in [Relaunch::Never, Relaunch::Ordinary] {
            for (error, kept) in [
                (LinkError::Busy, Some(Refusal::BrainBusy)),
                (LinkError::PipeBusy, None),
            ] {
                let (entered, failing) = mpsc::channel();
                let (release, released) = mpsc::channel::<()>();
                let (events, _states) = async_channel::unbounded();
                let mut error = Some(error);
                let link =
                    start_scripted_with(events, AudioSession::Legacy, relaunch, move |_, _, _| {
                        entered.send(()).expect("the test waits");
                        let _released = released.recv_timeout(BOUND);
                        Err(Failed::from(error.take().expect("one attempt")))
                    });
                failing.recv_timeout(BOUND).expect("the attempt started");
                assert!(link.begin_quit());
                drop(release);
                link.finish_quit();
                assert_eq!(link.reason(), kept, "{relaunch:?}");
            }
        }
    }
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
                mode.into(),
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
                let route = crate::link::owned(
                    AtReady::new(|| Ok(())),
                    mode.into(),
                    ProductIdentity::DEV,
                    normal,
                );
                assert_eq!(
                    route.map(drop).map_err(|error| error.kind()),
                    Err(std::io::ErrorKind::Unsupported),
                    "{mode:?} {normal:?}"
                );
            }
        }
    }
}
