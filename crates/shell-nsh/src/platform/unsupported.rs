//! A system with no `NativeShell` backend here yet, the Mac included: the brain's 69 for
//! unsupported, before anything is admitted, opened or logged.

use std::process::ExitCode;
use std::time::Instant;

use kumochi_shell_core::instance::InstanceLock;

use super::Host;
use super::backstop::Backstop;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_refuses_with_the_brains_unsupported_code_whatever_the_flags() {
        for launch in [Launch::parse(std::iter::empty()), Err(LaunchError::Unknown)] {
            assert_eq!(Unsupported::start(launch).err(), Some(ExitCode::from(69)));
        }
    }
}
