//! A system with no `NativeShell` backend here: the brain's 69 for unsupported, before anything is
//! admitted, opened or logged. Past `start`, every role answers dormant.

use std::process::ExitCode;

use async_channel::Sender;
use kumochi_protocol::message::Narration;
use kumochi_shell_core::instance::InstanceLock;
use kumochi_shell_core::link::{LinkEvent, LinkHandle, LinkStart};
use kumochi_shell_core::presence::role::Report;
use nsh_core::desktop::QuitRequestOptions;
use nsh_core::element::Root;

use super::dormant::{
    DormantAids, DormantDock, DormantKeys, DormantLogin, DormantPanels, DormantSurfaces,
    DormantWatch,
};
use super::{Grants, Host, Scheme, Timers};
use crate::launch::{Launch, LaunchError};

pub(crate) struct Unsupported;

/// Nothing to hold: no frame loop runs here.
pub(crate) struct OnTime;

impl Timers for Unsupported {
    type Fine = OnTime;

    fn fine() -> OnTime {
        OnTime
    }
}

impl Scheme for Unsupported {
    /// No system scheme is read here, so the palette's default, Dusk's dark.
    fn system_dark() -> bool {
        true
    }
}

impl DormantKeys for Unsupported {}

impl DormantSurfaces for Unsupported {}

impl DormantDock for Unsupported {}

impl DormantPanels for Unsupported {}

impl DormantWatch for Unsupported {}

impl DormantLogin for Unsupported {}

impl DormantAids for Unsupported {}

impl Grants for Unsupported {}

impl Host for Unsupported {
    /// No brain here erases anything.
    const DELETE_EVERYTHING: bool = false;

    const REPORT: Report = Report::wired(&[]);

    /// Never made: `start` refuses first.
    type Held = InstanceLock;

    fn start(_launch: Result<Launch, LaunchError>) -> Result<(Launch, InstanceLock), ExitCode> {
        Err(ExitCode::from(crate::UNSUPPORTED))
    }

    /// Never reached, since `start` refuses first.
    fn link(
        _events: Sender<LinkEvent>,
        _narration: Narration,
        _live_budget: Option<u32>,
    ) -> std::io::Result<(LinkHandle, LinkStart)> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    fn quit_requests() -> QuitRequestOptions {
        QuitRequestOptions::default()
    }

    fn release() {}

    /// Never reached, since `start` refuses first; it answers unsupported too.
    fn run(_root: Root) -> ExitCode {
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
