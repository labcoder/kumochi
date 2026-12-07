//! A system with no `NativeShell` backend here yet, the Mac included: the brain's 69 for
//! unsupported, before anything is admitted, opened or logged.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use async_channel::Sender;
use kumochi_shell_core::input::shortcut::binding::{Action, Route};
use kumochi_shell_core::instance::InstanceLock;
use kumochi_shell_core::link::LinkHandle;
use kumochi_shell_core::presence::geometry::Position;
use nsh_core::NodeId;

use super::backstop::Backstop;
use super::panel::{Location, Placement, Shaped};
use super::shell::{DockGeometry, NativeEvent, TypingAsk, TypingEvent};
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
    /// Never reached: `start` refuses first.
    fn watch(_link: LinkHandle, _route: Sender<NativeEvent>) {}

    /// Never reached: `start` refuses first.
    fn wire(_route: Sender<NativeEvent>) {}

    /// Never reached: `start` refuses first. No lease becomes current here, so shortcut opens are
    /// refused.
    fn route(_to: Route) {}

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

/// No window of this app exists here to hide or restore, so neither is ever confirmed, and no
/// dock is placed for the typing panel, so every opening is refused.
impl Panels for Unsupported {
    fn popout_hidden() -> bool {
        false
    }

    fn popout_restore(_current: impl Fn() -> bool) -> bool {
        false
    }

    fn dock_geometry(_opening: u64) -> Option<DockGeometry> {
        None
    }

    fn dock_busy() -> bool {
        false
    }

    fn frame(_opening: u64, _position: Position) -> Option<Option<Placement>> {
        Some(None)
    }

    fn ensure_shape(_opening: u64, _due: Instant) -> Option<Shaped> {
        Some(Shaped::Gone)
    }

    fn lays_out_in_panel(_node: NodeId) -> bool {
        false
    }

    fn show(opening: u64) -> Option<TypingEvent> {
        Some(TypingEvent::Refused(opening))
    }

    fn confirm_field(_opening: u64) -> bool {
        false
    }

    fn depart(_opening: u64) -> Option<Location> {
        None
    }

    fn hide(_ask: &TypingAsk) -> Option<bool> {
        Some(false)
    }

    fn panel_shown() -> Option<bool> {
        None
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

    #[test]
    fn the_typing_panel_is_refused_at_every_step() {
        let ask = TypingAsk::Hide {
            opening: 4,
            restore: true,
        };
        assert_eq!(
            (
                Unsupported::dock_geometry(4),
                Unsupported::dock_busy(),
                Unsupported::frame(4, Position::BottomCenter).map(|frame| frame.is_none()),
                Unsupported::show(4),
                Unsupported::lays_out_in_panel(nsh_core::ROOT_ID),
                Unsupported::confirm_field(4),
                Unsupported::depart(4),
                Unsupported::hide(&ask),
                Unsupported::panel_shown(),
            ),
            (
                None,
                false,
                Some(true),
                Some(TypingEvent::Refused(4)),
                false,
                false,
                None,
                Some(false),
                None,
            )
        );
        assert!(matches!(
            Unsupported::ensure_shape(4, Instant::now()),
            Some(Shaped::Gone)
        ));
    }
}
