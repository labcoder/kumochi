//! A system with no `NativeShell` backend here yet, the Mac included: the brain's 69 for
//! unsupported, before anything is admitted, opened or logged. Past `start`, each answer refuses
//! honestly: nothing is bound, shown, watched or said, and every role is failed.

use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Weak};
use std::time::Instant;

use async_channel::Sender;
use kumochi_shell_core::input::shortcut::binding::{Action, Route};
use kumochi_shell_core::instance::InstanceLock;
use kumochi_shell_core::link::LinkHandle;
use kumochi_shell_core::presence::exclusion::machine::Slot;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::role::Report;
use kumochi_shell_core::presence::surface::{Failure, Outcome, Receipt, Request};
use nsh_core::NodeId;
use nsh_core::element::{Owner, Root};

use super::capture::{Held, Op, Reply};
use super::panel::{Location, Placement, Shaped};
use super::shell::tray::{self, Ticket};
use super::shell::voice_settings::{Observation, PrivacyLaunch, Work};
use super::shell::{
    Announcement, DockGeometry, NativeEvent, Presentation, TypingAsk, TypingEvent, WatchAsk,
};
use super::{Aids, Dock, Host, Keys, Log, Panels, Surfaces, Watch};
use crate::launch::{Launch, LaunchError};

pub(crate) struct Unsupported;

impl Host for Unsupported {
    /// No role: the pump asks no bind, and fails the keys and the screen watch.
    const REPORT: Report = Report::wired(&[]);

    fn start(_launch: Result<Launch, LaunchError>) -> Result<(Launch, InstanceLock), ExitCode> {
        Err(ExitCode::from(crate::UNSUPPORTED))
    }

    /// Never reached, since `start` refuses first; it answers unsupported too.
    fn run(_root: Root) -> ExitCode {
        ExitCode::from(crate::UNSUPPORTED)
    }
}

/// The system's transparency setting isn't followed here: the dock stays Solid.
pub(crate) struct Unwatched;

impl Log for Unwatched {
    fn log(self) {
        tracing::warn!("the system backdrop isn't followed on this system");
    }
}

/// No window is bound here: the pump asks nothing, since Surfaces isn't in `REPORT`.
impl Surfaces for Unsupported {
    fn watch(_route: Sender<NativeEvent>) {}

    fn answer(request: Request, _node: Option<NodeId>) -> Option<Receipt> {
        Some(request.answer(Outcome::Failed(Failure::Refused)))
    }

    /// Never `Read(None)`, which would free an unattached slot and let the lease go on with
    /// nothing excluded.
    fn exclude(_slot: Slot, _op: Op, _held: Option<Held>) -> Reply {
        Reply::Failed
    }
}

/// No dock is bound to present, and no tray is shown.
impl Dock for Unsupported {
    type CleanupFailure = ();

    fn present(_want: Presentation) {}

    fn settle(_id: u64) {}

    fn offer(_id: Option<u64>) -> Option<bool> {
        Some(false)
    }

    fn tooltip(_text: &str) {}

    fn tray_menu(ticket: Ticket, _at: [i32; 2], _root: Owner, natives: &Sender<NativeEvent>) {
        drop(natives.try_send(NativeEvent::Tray(tray::Reply::MenuClosed(ticket, None))));
    }

    /// Drops `reports`, so the root's cleanup writer ends at once.
    fn watch_cleanup(_reports: Sender<()>) {}

    fn finish_cleanup() {}

    fn peek_retry(_offer: Weak<u64>) {}
}

/// Nothing on the screen is watched.
impl Watch for Unsupported {
    type Summary = ();
    type Unwatched = Unwatched;

    fn screen_prepare(_route: &Sender<NativeEvent>) {}

    fn screen_run(ask: WatchAsk, route: &Sender<NativeEvent>) {
        if let WatchAsk::Start { lease, .. } = ask {
            drop(route.try_send(NativeEvent::WatchStarted {
                lease,
                started: false,
            }));
        }
    }

    fn screen_shutdown() {}

    fn fullscreen_start() {}

    fn fullscreen_stop() -> Option<()> {
        None
    }

    fn backdrop_start(_route: Sender<NativeEvent>) -> Result<(), Unwatched> {
        Err(Unwatched)
    }

    fn backdrop_stop() {}
}

/// Nothing is said and no microphone is listed.
impl Aids for Unsupported {
    /// A sender whose receiver is gone: every announcement is dropped.
    fn announce_start(_link: Option<LinkHandle>, _root: Owner) -> Sender<(Announcement, Instant)> {
        async_channel::bounded(1).0
    }

    fn microphones(natives: &Sender<NativeEvent>, work: Work) {
        drop(natives.try_send(match work {
            Work::Observe(ticket) => {
                NativeEvent::MicrophoneObserved(ticket, Observation::Unavailable)
            }
            Work::Privacy(ticket) => {
                NativeEvent::MicrophonePrivacy(ticket, PrivacyLaunch::Unavailable)
            }
        }));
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

    fn quit_hidden(_ticket: u64) -> bool {
        false
    }

    fn quit_activate(_ticket: u64) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::LeaseGeneration;
    use kumochi_shell_core::input::TalkHeld;
    use kumochi_shell_core::platform::screen_watch::Changed;
    use kumochi_shell_core::presence::role::{Capability, Reason, Role};
    use kumochi_shell_core::presence::surface::Binding;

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
        assert_eq!(
            (Unsupported::quit_hidden(4), Unsupported::quit_activate(4)),
            (false, false),
            "the quit question is never proved hidden or brought forward"
        );
    }

    #[test]
    fn no_role_is_wired() {
        for role in [
            Role::Surfaces,
            Role::Pointer,
            Role::Dock,
            Role::Tray,
            Role::Keys,
        ] {
            assert_eq!(
                Unsupported::REPORT.get(role),
                Capability::Unavailable(Reason::NoBackend),
                "{role:?}"
            );
        }
    }

    #[test]
    fn a_bind_is_refused_and_an_exclusion_fails() {
        let bind = Binding::new(Slot::Dock)
            .bind(Report::wired(&[Role::Surfaces]), Instant::now())
            .expect("wired");
        assert_eq!(
            Unsupported::answer(bind, None),
            Some(bind.answer(Outcome::Failed(Failure::Refused)))
        );
        for op in [Op::Snapshot, Op::Exclude, Op::Restore] {
            assert_eq!(Unsupported::exclude(Slot::Dock, op, None), Reply::Failed);
        }
    }

    #[test]
    fn the_tray_offers_nothing_and_its_menu_closes_unpicked() {
        assert_eq!(Unsupported::offer(Some(3)), Some(false));
        let (natives, heard) = async_channel::unbounded();
        let ticket = Ticket::new(9);
        Unsupported::tray_menu(ticket, [0, 0], Owner::detached(), &natives);
        assert!(matches!(
            heard.try_recv(),
            Ok(NativeEvent::Tray(tray::Reply::MenuClosed(closed, None))) if closed == ticket
        ));
        let (reports, cleanups) = async_channel::unbounded();
        Unsupported::watch_cleanup(reports);
        assert!(cleanups.is_closed(), "the cleanup writer ends at once");
    }

    #[test]
    fn the_screen_watch_never_starts_and_the_backdrop_stays_solid() {
        let (route, heard) = async_channel::unbounded();
        let start = WatchAsk::Start {
            lease: LeaseGeneration(7),
            held: TalkHeld::default(),
            changed: Changed::default(),
        };
        Unsupported::screen_run(start, &route);
        Unsupported::screen_run(WatchAsk::Stop, &route);
        assert!(matches!(
            heard.try_recv(),
            Ok(NativeEvent::WatchStarted {
                lease: LeaseGeneration(7),
                started: false
            })
        ));
        assert!(heard.is_empty(), "a stop is answered by nobody");
        assert_eq!(Unsupported::fullscreen_stop(), None);
        assert!(matches!(Unsupported::backdrop_start(route), Err(Unwatched)));
    }

    #[test]
    fn nothing_is_said_and_no_microphone_is_found() {
        let said = Unsupported::announce_start(None, Owner::detached());
        assert!(said.is_closed(), "every announcement is dropped");
        let (natives, heard) = async_channel::unbounded();
        Unsupported::microphones(&natives, Work::Observe(1));
        Unsupported::microphones(&natives, Work::Privacy(2));
        assert!(matches!(
            heard.try_recv(),
            Ok(NativeEvent::MicrophoneObserved(1, Observation::Unavailable))
        ));
        assert!(matches!(
            heard.try_recv(),
            Ok(NativeEvent::MicrophonePrivacy(
                2,
                PrivacyLaunch::Unavailable
            ))
        ));
    }
}
