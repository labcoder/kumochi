//! The roles a backend doesn't serve yet. Each answer refuses honestly: nothing is bound, shown,
//! watched or said, and every role is failed. A system with no `NativeShell` backend here answers
//! them all; the Mac answers them until each of its roles lands.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Weak};
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect};
use kumochi_protocol::message::GestureId;
use kumochi_shell_core::input::shortcut::binding::{Action, Route};
use kumochi_shell_core::link::LinkHandle;
use kumochi_shell_core::platform::screen_watch::Unstarted;
use kumochi_shell_core::presence::exclusion::machine::Slot;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::surface::{Failure, Outcome, Receipt, Request};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::gates::CutView;
use nsh_core::NodeId;
use nsh_core::desktop::{WindowAttributes, WindowPointerEvents};
use nsh_core::element::Owner;

use super::ComposerFocus;
use super::capture::{Held, Op, Reply};
use super::panel::{Location, Shaped};
use super::shell::tray::{self, Ticket};
use super::shell::voice_settings::{Observation, PrivacyLaunch, Work};
use super::shell::{
    Announcement, DockGeometry, EscapeAsk, NativeEvent, Presentation, TypingAsk, TypingEvent,
    WatchAsk,
};
use super::{Aids, Dock, EscapeSource, Keys, Log, Panels, Surfaces, Watch};

/// A backend that watches nothing on the screen yet. The pump fails the screen watch.
pub(crate) trait DormantWatch {}

/// A backend that keeps no sign-in entry yet.
pub(crate) trait DormantLogin {}

/// A backend that says nothing and lists no microphone yet.
pub(crate) trait DormantAids {}

/// A backend with no dock keys yet, whose plain Esc, if `REPORT` wires it, is a lease of its own.
pub(crate) trait DormantKeys {
    /// Holds or gives back plain Esc for a shown drawing; nothing is held by default.
    fn escape(_ask: EscapeAsk) {}
}

/// A backend that binds no window yet.
pub(crate) trait DormantSurfaces {}

/// A backend that presents no dock and shows no tray yet.
pub(crate) trait DormantDock {}

/// A backend that shows none of the shared windows yet.
pub(crate) trait DormantPanels {}

/// The system's transparency setting isn't followed here: the dock stays Solid.
pub(crate) struct Unwatched;

impl Log for Unwatched {
    fn log(self) {
        tracing::warn!("the system backdrop isn't followed on this system");
    }
}

/// No window is bound here: the pump asks nothing, since Surfaces isn't in `REPORT`.
impl<T: DormantSurfaces> Surfaces for T {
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
impl<T: DormantDock> Dock for T {
    type CleanupFailure = ();
    type TrayAnchor = [i32; 2];

    #[cfg(test)]
    fn test_tray_anchor(point: [i32; 2]) -> [i32; 2] {
        point
    }

    fn present(_want: Presentation) {}

    fn settle(_id: u64) {}

    fn offer(_id: Option<u64>) -> Option<bool> {
        Some(false)
    }

    fn tooltip(_text: String, _natives: &Sender<NativeEvent>) {}

    fn tray_menu(
        ticket: Ticket,
        _at: [i32; 2],
        _escape: Option<(kumochi_shell_core::escape::Escape, u64)>,
        _root: Owner,
        natives: &Sender<NativeEvent>,
    ) {
        drop(natives.try_send(NativeEvent::Tray(tray::Reply::MenuClosed(ticket, None))));
    }

    /// Drops `reports`, so the root's cleanup writer ends at once.
    fn watch_cleanup(_reports: Sender<()>) {}

    fn finish_cleanup() {}

    fn peek_action(_offer: Weak<kumochi_shell_core::presence::geometry::peek::Action>) {}
}

/// Nothing on the screen is watched.
impl<T: DormantWatch> Watch for T {
    type Summary = ();
    type Unwatched = Unwatched;

    fn screen_prepare(_route: &Sender<NativeEvent>) {}

    fn screen_run(ask: WatchAsk, route: &Sender<NativeEvent>) {
        if let WatchAsk::Start { lease, .. } = ask {
            drop(route.try_send(NativeEvent::WatchStarted {
                lease,
                started: Err(Unstarted::Gone),
            }));
        }
    }

    fn screen_shutdown() {}

    fn fullscreen_start(_route: &Sender<NativeEvent>) {}

    fn fullscreen_stop() -> Option<()> {
        None
    }

    fn backdrop_start(_route: Sender<NativeEvent>) -> Result<(), Unwatched> {
        Err(Unwatched)
    }

    fn backdrop_stop() {}

    const INPUT_COUNTER: Option<fn() -> i64> = None;

    fn cursor() -> Option<PhysicalPoint> {
        None
    }

    fn primary_display() -> Option<(PhysicalRect, f32)> {
        None
    }
}

/// No sign-in entry is kept, so General shows no row for one, and nothing asks the system.
impl<T: DormantLogin> super::Login for T {
    const LOGIN: bool = false;

    // Never read: without an entry the row isn't drawn.
    const WORDS: super::LoginWords = super::LoginWords {
        label: Text::SettingsOpenAtLoginMacos,
        refused: Text::SettingsLoginRefusedMacos,
        held: Text::SettingsLoginItems,
        unread: Text::SettingsLoginUnreadMacos,
    };

    fn login() -> Option<super::LoginState> {
        None
    }

    fn set_login(_to: super::LoginChange) -> bool {
        false
    }
}

/// Nothing is said and no microphone is listed.
impl<T: DormantAids> Aids for T {
    const MICROPHONE_SETTINGS: Text = Text::VoiceMicrophoneOpenSystemSettings;

    // shortcut: no package places the documents beside the executable here, so About offers
    // neither; look for them once the Mac's packaging decides where they live.
    const DOCUMENTS: bool = false;

    /// A sender whose receiver is gone: every announcement is dropped.
    fn announce_start(_link: Option<LinkHandle>, _root: Owner) -> Sender<(Announcement, Instant)> {
        async_channel::bounded(1).0
    }

    fn microphones(natives: &Sender<NativeEvent>, work: Work) {
        no_microphones(natives, work);
    }
}

/// No microphone is listed, and the privacy settings aren't opened.
fn no_microphones(natives: &Sender<NativeEvent>, work: Work) {
    drop(natives.try_send(match work {
        Work::Observe(ticket) => NativeEvent::MicrophoneObserved(ticket, Observation::Unavailable),
        Work::Privacy(ticket) => NativeEvent::MicrophonePrivacy(ticket, PrivacyLaunch::Unavailable),
    }));
}

impl<T: DormantKeys> Keys for T {
    /// No keys hold it: the backend's plain Esc, if wired, is its own lease.
    const PLAIN_ESCAPE: EscapeSource = EscapeSource::Own;

    /// Nothing listens: `REPORT` leaves the keys unwired.
    fn watch(_link: LinkHandle, _route: Sender<NativeEvent>, _cuts: CutView) {}

    /// Nothing listens, so nothing is wired.
    fn wire(_route: Sender<NativeEvent>) {}

    /// No lease becomes current here, so shortcut opens are refused.
    fn route(_to: Route) {}

    /// The backend's own plain Esc, if any.
    fn escape(ask: EscapeAsk) {
        <T as DormantKeys>::escape(ask);
    }

    /// Nothing listens, so no talk Esc is held.
    fn release_talk(_gesture: GestureId) {}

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
impl<T: DormantPanels> Panels for T {
    fn popout_hidden() -> bool {
        false
    }

    fn popout_restore(_asked: bool, _current: impl Fn() -> bool) -> Option<bool> {
        Some(false)
    }

    fn dock_geometry(_opening: u64) -> Option<DockGeometry> {
        None
    }

    fn dock_busy() -> bool {
        false
    }

    fn frame(
        _opening: u64,
        _position: Position,
        _permit: Option<kumochi_shell_core::presence::stage::admission::Permit>,
    ) -> Option<crate::platform::PanelFrame> {
        Some(Ok(None))
    }

    fn ensure_shape(_opening: u64, _due: Instant) -> Option<Shaped> {
        Some(Shaped::Gone)
    }

    fn panel_input(pointer: WindowPointerEvents) -> WindowAttributes {
        super::panel::input_attributes(pointer)
    }

    fn lays_out_in_panel(_node: NodeId) -> bool {
        false
    }

    fn show(opening: u64, _field: Option<NodeId>) -> Option<(TypingEvent, ComposerFocus)> {
        Some((TypingEvent::Refused(opening), ComposerFocus::Deferred))
    }

    fn confirm_field(_opening: u64, _field: Option<NodeId>) -> bool {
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
    use kumochi_shell_core::presence::role::{Capability, Reason, Report, Role};
    use kumochi_shell_core::presence::surface::Binding;

    use super::*;
    use crate::platform::{Host as _, Os};

    #[test]
    fn the_popout_is_never_confirmed_hidden_or_restored() {
        assert!(
            !Idle::popout_hidden(),
            "an unconfirmed hide takes the pop-out's close path"
        );
        assert_eq!(Idle::popout_restore(false, || true), Some(false));
    }

    #[test]
    fn the_typing_panel_is_refused_at_every_step() {
        let ask = TypingAsk::Hide {
            opening: 4,
            restore: true,
        };
        assert_eq!(
            (
                Idle::dock_geometry(4),
                Idle::dock_busy(),
                Idle::frame(4, Position::BottomCenter, None).map(|frame| matches!(frame, Ok(None))),
                Idle::show(4, None),
                Idle::lays_out_in_panel(nsh_core::ROOT_ID),
                Idle::confirm_field(4, None),
                Idle::depart(4),
                Idle::hide(&ask),
                Idle::panel_shown(),
            ),
            (
                None,
                false,
                Some(true),
                Some((
                    TypingEvent::Refused(4),
                    crate::platform::ComposerFocus::Deferred
                )),
                false,
                false,
                None,
                Some(false),
                None,
            )
        );
        assert!(matches!(
            Idle::ensure_shape(4, Instant::now()),
            Some(Shaped::Gone)
        ));
        assert_eq!(
            (Idle::quit_hidden(4), Idle::quit_activate(4)),
            (false, false),
            "the quit question is never proved hidden or brought forward"
        );
    }

    /// A backend that binds no window and shows no tray.
    struct Idle;

    impl DormantSurfaces for Idle {}

    impl DormantDock for Idle {}

    impl DormantPanels for Idle {}

    impl DormantAids for Idle {}

    impl DormantWatch for Idle {}

    /// The Mac's keys are its own, and `macos.rs` checks its whole report.
    #[test]
    fn no_dormant_role_is_wired() {
        let keys = (!cfg!(target_os = "macos")).then_some(Role::Keys);
        for role in [Role::Pointer, Role::Dock, Role::Tray]
            .into_iter()
            .chain(keys)
        {
            assert_eq!(
                Os::REPORT.get(role),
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
            Idle::answer(bind, None),
            Some(bind.answer(Outcome::Failed(Failure::Refused)))
        );
        for op in [Op::Snapshot, Op::Exclude, Op::Restore] {
            assert_eq!(Idle::exclude(Slot::Dock, op, None), Reply::Failed);
            assert_eq!(Os::exclude(Slot::Dock, op, None), Reply::Failed);
        }
    }

    #[test]
    fn the_tray_offers_nothing_and_its_menu_closes_unpicked() {
        assert_eq!(Idle::offer(Some(3)), Some(false));
        let (natives, heard) = async_channel::unbounded();
        let ticket = Ticket::new(9);
        Idle::tray_menu(ticket, [0, 0], None, Owner::detached(), &natives);
        assert!(matches!(
            heard.try_recv(),
            Ok(NativeEvent::Tray(tray::Reply::MenuClosed(closed, None))) if closed == ticket
        ));
        let (reports, cleanups) = async_channel::unbounded();
        Idle::watch_cleanup(reports);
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
        Idle::screen_run(start, &route);
        Idle::screen_run(WatchAsk::Stop, &route);
        // `Gone`, which turns screen release off for the run: a dormant backend never has sources.
        assert!(matches!(
            heard.try_recv(),
            Ok(NativeEvent::WatchStarted {
                lease: LeaseGeneration(7),
                started: Err(Unstarted::Gone)
            })
        ));
        assert!(heard.is_empty(), "a stop is answered by nobody");
        assert_eq!(Idle::fullscreen_stop(), None);
        assert!(matches!(Idle::backdrop_start(route), Err(Unwatched)));
    }

    #[test]
    fn nothing_is_said_and_no_microphone_is_found() {
        let said = Idle::announce_start(None, Owner::detached());
        assert!(said.is_closed(), "every announcement is dropped");
        let (natives, heard) = async_channel::unbounded();
        Idle::microphones(&natives, Work::Observe(1));
        Idle::microphones(&natives, Work::Privacy(2));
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
