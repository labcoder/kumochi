//! A system with no `NativeShell` backend here yet, the Mac included: the brain's 69 for
//! unsupported, before anything is admitted, opened or logged.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use kumochi_shell_core::input::shortcut::binding::Action;
use kumochi_shell_core::instance::InstanceLock;
use nsh_core::NodeId;

use super::backstop::Backstop;
use super::{Host, Keys, Panels};
use crate::launch::{Launch, LaunchError};

pub(crate) struct Unsupported;

impl Host for Unsupported {
    fn start(_launch: Result<Launch, LaunchError>) -> Result<(Launch, InstanceLock), ExitCode> {
        Err(ExitCode::from(crate::UNSUPPORTED))
    }

    /// Never reached, since `start` refuses first; it answers unsupported too.
    fn run(_deadline: Option<Instant>, _backstop: Backstop) -> ExitCode {
        ExitCode::from(crate::UNSUPPORTED)
    }
}

impl Keys for Unsupported {
    /// Dropped, as Windows drops a press before its key listener is wired: none is wired here.
    fn press(
        _opening: u64,
        _node: Option<NodeId>,
        _serial: u64,
        _action: Action,
        _live: Option<Arc<AtomicBool>>,
    ) {
    }
}

/// No window of this app exists here to hide or restore, so neither is ever confirmed.
impl Panels for Unsupported {
    fn popout_hidden() -> bool {
        false
    }

    fn popout_restore(_current: impl Fn() -> bool) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_refuses_with_the_brains_unsupported_code_whatever_the_flags() {
        for launch in [Launch::parse(std::iter::empty()), Err(LaunchError::Unknown)] {
            assert_eq!(Unsupported::start(launch).err(), Some(ExitCode::from(69)));
        }
    }

    #[test]
    fn the_popout_is_never_confirmed_hidden_or_restored() {
        assert!(
            !Unsupported::popout_hidden(),
            "an unconfirmed hide takes the pop-out's close path"
        );
        assert!(!Unsupported::popout_restore(|| true));
    }
}
