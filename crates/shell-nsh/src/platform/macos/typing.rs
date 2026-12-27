//! The shared windows' Mac half, on the UI thread: the typing panel's opening, its one claim of the
//! keyboard as a panel that never activates the app, and where the keyboard went. The pop-out's
//! hide and its shortcut restore are confirmed here; the quit question isn't answered yet.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use kumochi_shell_core::presence::geometry::Position;
use nsh_core::NodeId;
use nsh_core::desktop::{WindowAttributes, WindowLevel, WindowPointerEvents, Workspaces};
use nsh_platform_macos::native_view;
use nsh_platform_macos::objc2::MainThreadMarker;
use nsh_platform_macos::objc2::rc::{Retained, Weak};
use nsh_platform_macos::objc2::runtime::NSObjectProtocol;
use nsh_platform_macos::objc2_app_kit::{
    NSApplication, NSRunningApplication, NSScreen, NSWindow, NSWorkspace,
};
use nsh_platform_macos::objc2_foundation::{NSRect, NSUserDefaults};

use super::{binding, dock};
use crate::platform::ComposerFocus;
use crate::platform::panel::serving::{self, Slot};
use crate::platform::panel::{self, Location, Placement, Shaped};
use crate::platform::popout::visibility::Sight;
use crate::platform::shell::connections::{Host, KeyBinding};
use crate::platform::shell::{DockGeometry, TypingAsk, TypingEvent};

mod focus;

thread_local! {
    /// The opening served; what its claim holds is the panel taking the keyboard.
    static SERVING: Slot<(), ()> = const { Cell::new(None) };
    static CLAIMED: RefCell<Option<(u64, Weak<NSWindow>)>> = const { RefCell::new(None) };
}

#[cfg(test)]
type PopoutSeen = fn() -> Option<(bool, bool)>;

#[cfg(test)]
thread_local! {
    /// What a test has the pop-out's window report, in `AppKit`'s place.
    static POPOUT_SEEN: Cell<Option<PopoutSeen>> = const { Cell::new(None) };
}

/// Whether the typing panel holds the keyboard its opening claimed, which it does until its hide
/// stops serving it.
pub(super) fn holds_keyboard() -> bool {
    SERVING.get().is_some_and(|s| s.held.is_some())
}

/// Has the typing panel hold the keyboard for `opening`, as a claim that took it does.
#[cfg(test)]
pub(crate) fn hold(opening: u64) {
    assert!(SERVING.with(|slot| serving::serve(slot, opening, || false, ())));
    assert_eq!(
        SERVING.with(|slot| serving::claim(slot, opening, || false, || Some(()))),
        Some(TypingEvent::Activated(opening))
    );
}

/// `popout_restore` for the window `seen` may still be restored, read again before each step: one can
/// run code of ours that ends the request. `AppKit` does what the two ask in turns of its own.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "whether the window was asked for before"
)]
fn restore<W>(
    asked: bool,
    seen: impl Fn() -> Option<W>,
    activate: impl FnOnce(W),
    order: impl FnOnce(W),
    front: impl FnOnce(W) -> bool,
) -> Option<bool> {
    let gone = Some(false);
    if !asked {
        let Some(window) = seen() else { return gone };
        activate(window);
        let Some(window) = seen() else { return gone };
        order(window);
    }
    seen().map_or(gone, |window| front(window).then_some(true))
}

fn key_panel_and_field(opening: u64, field: Option<NodeId>) -> Option<ComposerFocus> {
    let mtm = MainThreadMarker::new()?;
    let window =
        binding::panel(mtm).filter(|window| window.isVisible() && window.ignoresMouseEvents())?;
    let editor = field.and_then(|node| binding::area_editor(mtm, node, &window));
    let focused = focus::take(&window, editor.as_deref())?;
    CLAIMED.set(Some((opening, Weak::from_retained(&window))));
    Some(match (field, focused) {
        (Some(node), true) => ComposerFocus::Already(node),
        (Some(_), false) => ComposerFocus::Request,
        (None, _) => ComposerFocus::Deferred,
    })
}

fn key_panel(opening: u64, window: &NSWindow, mtm: MainThreadMarker) -> bool {
    let claimed = CLAIMED.with_borrow(|claim| {
        let (served, held) = claim.as_ref()?;
        (*served == opening).then(|| held.load()).flatten()
    });
    claimed.as_deref() == Some(window)
        && binding::panel(mtm).as_deref() == Some(window)
        && window.isVisible()
        && window.isKeyWindow()
        && SERVING.with(|slot| {
            serving::served(slot, opening)
                .is_some_and(|s| s.claim == serving::Claim::FieldConfirmed && s.held.is_some())
        })
}

/// What holds the keyboard as the panel's opening is checked.
#[derive(Clone, Copy)]
struct Keyboard {
    /// The panel has a sheet, even if a different app is in front.
    sheet: bool,
    /// The panel is key.
    panel: bool,
    /// Another of this app's windows is key, or this app is in front.
    own: bool,
    /// The app in front, by its identity.
    front: Option<usize>,
}

impl Keyboard {
    fn location(self) -> Location {
        if self.sheet {
            Location::Transient
        } else if self.panel {
            Location::Panel
        } else if self.own {
            Location::Transient
        } else {
            self.front.map_or(Location::Unknown, Location::Elsewhere)
        }
    }
}

/// Whether `frame`, bottom-left in points on a primary display `primary` points high, is the
/// panel's top-left `points` to within half a point.
fn fits(frame: NSRect, points: [f32; 4], primary: f64) -> bool {
    let [x, y, width, height] = points.map(f64::from);
    [
        frame.origin.x - x,
        frame.origin.y - (primary - y - height),
        frame.size.width - width,
        frame.size.height - height,
    ]
    .iter()
    .all(|off| off.abs() <= 0.5)
}

impl crate::platform::Panels for super::Mac {
    fn bind_key(
        host: Host,
        binding: KeyBinding,
        ticket: nsh_core::sensitive::Ticket,
        eye: (NodeId, std::sync::Arc<std::sync::atomic::AtomicU64>),
        submit: (
            NodeId,
            impl Fn() -> bool + 'static,
            impl Fn(nsh_core::sensitive::Ticket) -> bool + 'static,
        ),
        paste: impl Fn(u64, std::sync::Weak<()>) -> Option<std::sync::Weak<()>> + 'static,
        intent: impl Fn(nsh_core::sensitive::SensitiveState) -> bool + 'static,
    ) -> bool {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        if !binding.live() {
            return false;
        }
        nsh_platform_macos::bind_sensitive(
            mtm,
            ticket,
            (eye, submit),
            (
                move |window| match host {
                    Host::Panel(opening) => key_panel(opening, window, mtm),
                    Host::Welcome(_) | Host::Window(_) => {
                        NSApplication::sharedApplication(mtm).isActive()
                    }
                },
                matches!(host, Host::Welcome(_)),
            ),
            move || binding.live(),
            paste,
            intent,
        )
        .is_ok()
    }

    fn popout_hidden() -> bool {
        #[cfg(test)]
        if let Some(seen) = POPOUT_SEEN.get() {
            return seen().is_some_and(|(visible, minimized)| binding::hidden(visible, minimized));
        }
        MainThreadMarker::new().is_some_and(binding::popout_hidden)
    }

    fn popout_restore(asked: bool, current: impl Fn() -> bool) -> Option<bool> {
        let Some(mtm) = MainThreadMarker::new() else {
            return Some(false);
        };
        let app = NSApplication::sharedApplication(mtm);
        let seen = || {
            let window = binding::popout(mtm).filter(|_| current())?;
            // One on screen before Kumochi was hidden comes back with it.
            let up = window.isVisible() || app.isHidden();
            (!binding::hidden(up, window.isMiniaturized())).then_some(window)
        };
        #[expect(
            deprecated,
            reason = "macOS can turn down a plain activate() from an app that isn't in front"
        )]
        let activate = |_| app.activateIgnoringOtherApps(true);
        let order = |window: Retained<NSWindow>| window.makeKeyAndOrderFront(None);
        let front = |window: Retained<NSWindow>| binding::sight(&window, mtm) == Sight::Focused;
        restore(asked, seen, activate, order, front)
    }

    const POPOUT_CAN_REOPEN: bool = true;

    fn popout_reopens() -> bool {
        super::quit_keeps_windows(&NSUserDefaults::standardUserDefaults())
    }

    fn dock_geometry(opening: u64) -> Option<DockGeometry> {
        dock::panel_geometry(opening)
    }

    fn dock_busy() -> bool {
        dock::busy()
    }

    fn frame(
        opening: u64,
        position: Position,
        permit: Option<kumochi_shell_core::presence::stage::admission::Permit>,
    ) -> Option<crate::platform::PanelFrame> {
        if !SERVING.with(|slot| serving::serve(slot, opening, dock::busy, ())) {
            return None;
        }
        Some(dock::admit_placed_panel(opening, position, permit).map(|g| g.map(Placement::from)))
    }

    fn ensure_shape(opening: u64, due: Instant) -> Option<Shaped> {
        if Instant::now() >= due || SERVING.get().is_none_or(|s| s.opening != opening) {
            return Some(Shaped::Gone);
        }
        if dock::busy() {
            return None;
        }
        let Some(place) = Placement::confirmed(opening) else {
            return Some(Shaped::Gone);
        };
        let mtm = MainThreadMarker::new()?;
        let window = binding::panel(mtm)?;
        let primary = NSScreen::screens(mtm).firstObject()?.frame().size.height;
        // shortcut: the panel takes the pointer over its whole rectangle, corners included, until
        // the Mac has an input region (OSC-923).
        (window.isVisible()
            && window.ignoresMouseEvents()
            && fits(window.frame(), place.points(), primary))
        .then_some(Shaped::Installed(place))
    }

    /// A panel that never activates the app, so it takes the keyboard while another app stays in
    /// front: focusable even while it takes no pointer, above the dock and on every workspace.
    fn panel_input(pointer: WindowPointerEvents) -> WindowAttributes {
        let mut attrs = panel::input_attributes(pointer);
        attrs.focusable = Some(true);
        attrs.activate = Some(false);
        attrs.level = Some(WindowLevel::AboveDock);
        attrs.workspaces = Some(Workspaces::All);
        attrs
    }

    fn lays_out_in_panel(node: NodeId) -> bool {
        MainThreadMarker::new().is_some_and(|mtm| {
            let window = native_view(mtm, node).and_then(|view| view.window());
            window.is_some() && window == binding::panel(mtm)
        })
    }

    fn show(opening: u64, field: Option<NodeId>) -> Option<(TypingEvent, ComposerFocus)> {
        let mut focused = ComposerFocus::Deferred;
        SERVING
            .with(|slot| {
                serving::claim(slot, opening, dock::busy, || {
                    focused = key_panel_and_field(opening, field)?;
                    Some(())
                })
            })
            .map(|event| (event, focused))
    }

    fn confirm_field(opening: u64, field: Option<NodeId>) -> bool {
        SERVING.with(|slot| {
            serving::confirm(slot, opening, |()| {
                MainThreadMarker::new().is_some_and(|mtm| {
                    binding::panel(mtm).is_some_and(|window| {
                        window.isVisible()
                            && window.isKeyWindow()
                            && field.is_none_or(|node| {
                                binding::area_editor(mtm, node, &window)
                                    .is_some_and(|editor| focus::holds(&window, &editor))
                            })
                    })
                })
            })
        })
    }

    fn depart(opening: u64) -> Option<Location> {
        SERVING
            .get()
            .filter(|s| s.opening == opening && s.held.is_some())?;
        let mtm = MainThreadMarker::new()?;
        let Some(window) = binding::panel(mtm) else {
            return Some(Location::Elsewhere(0));
        };
        let sheet = window.attachedSheet().is_some();
        if !sheet && !window.isVisible() {
            return Some(Location::Elsewhere(0));
        }
        let key = NSApplication::sharedApplication(mtm).keyWindow();
        let front = NSWorkspace::sharedWorkspace().frontmostApplication();
        let own = key.is_some_and(|key| key != window)
            || front.as_ref() == Some(&NSRunningApplication::currentApplication());
        let keyboard = Keyboard {
            sheet,
            panel: window.isKeyWindow(),
            own,
            // -hash agrees with -isEqual:, the documented way to compare running apps.
            front: front.map(|app| NSObjectProtocol::hash(&*app)),
        };
        Some(keyboard.location())
    }

    // shortcut: the keyboard goes back to the app in front, which a non-activating panel never
    // took it from, only as the panel orders out after its fade; until then keys reach the
    // blurred panel. Order the panel out on a restore hide if first light shows keys lost during
    // the fade. After Back to the dock this app is in front until the release drops it to
    // Accessory.
    fn hide(ask: &TypingAsk) -> Option<bool> {
        let stopped = SERVING.with(|slot| serving::stop(slot, ask, dock::busy, |()| {}));
        if stopped == Some(true) {
            super::keyboard_released();
        }
        stopped
    }

    fn panel_shown() -> Option<bool> {
        MainThreadMarker::new()
            .and_then(binding::panel)
            .map(|window| window.isVisible())
    }

    fn quit_hidden(ticket: u64) -> bool {
        binding::quit_hidden(ticket)
    }

    fn quit_activate(_ticket: u64) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use nsh_platform_macos::objc2_foundation::{NSPoint, NSSize};

    use super::*;
    use crate::platform::Panels;
    use crate::platform::macos::Mac;

    fn hide(opening: u64) -> TypingAsk {
        TypingAsk::Hide {
            opening,
            restore: true,
        }
    }

    /// Mutation: answer `false` whatever the window reports, as the Mac did before it read one.
    #[test]
    fn the_popouts_hide_is_confirmed_only_by_a_window_neither_shown_nor_minimized() {
        let cases: [(PopoutSeen, bool); 5] = [
            (|| None, false),
            (|| Some((true, false)), false),
            // AppKit calls a minimized window not visible.
            (|| Some((false, true)), false),
            (|| Some((true, true)), false),
            (|| Some((false, false)), true),
        ];
        for (seen, hidden) in cases {
            POPOUT_SEEN.set(Some(seen));
            assert_eq!(<Mac as Panels>::popout_hidden(), hidden, "{:?}", seen());
        }
    }

    /// Mutations: answer `false` at once, as the Mac did; confirm a window that was only asked for;
    /// ask again on a later look; go on to order it, or confirm it, once the request is over.
    #[test]
    fn a_restore_asks_for_the_window_once_and_confirms_it_only_in_front() {
        // Whether it was asked for before, the steps its request outlives and the one that has it in
        // front, then the answer and the steps taken.
        for (asked, lives, front, answer, taken) in [
            (false, 9, 2, Some(true), 2),
            (false, 9, 9, None, 2),
            (true, 9, 0, Some(true), 0),
            (true, 9, 9, None, 0),
            (false, 0, 0, Some(false), 0),
            (false, 1, 1, Some(false), 1),
            (false, 2, 2, Some(false), 2),
            (true, 0, 0, Some(false), 0),
        ] {
            let steps = Cell::new(0);
            let step = |nth: u32| assert_eq!(steps.replace(nth + 1), nth, "in order");
            let restored = restore(
                asked,
                || (steps.get() < lives).then_some(()),
                |()| step(0),
                |()| step(1),
                |()| steps.get() >= front,
            );
            assert_eq!(
                (restored, steps.get()),
                (answer, taken),
                "{asked} {lives} {front}"
            );
        }
    }

    /// Dropping to Accessory deactivates the app and takes the keyboard from the panel that Back to
    /// the dock keyed while the window had the app active (OSC-1874), so it waits for the panel's
    /// hide. With no claim held it applies at once, as when the close button ends the last window.
    /// Mutation: apply Accessory whatever the panel holds.
    #[test]
    fn the_app_leaves_the_dock_only_once_the_typing_panel_lets_go_of_the_keyboard() {
        use nsh_platform_macos::objc2_app_kit::NSApplicationActivationPolicy as Policy;

        use super::super::{Asked, POLICY_SETTER, ask_policy};
        thread_local! {
            static SET: RefCell<Vec<Policy>> = const { RefCell::new(Vec::new()) };
        }
        POLICY_SETTER.set(Some(|policy| {
            SET.with_borrow_mut(|set| set.push(policy));
            true
        }));
        let set = || SET.take();
        let waits = |policy| match ask_policy(policy) {
            Asked::WaitsForPanel(released) => released,
            Asked::Set | Asked::Refused => panic!("{policy:?} didn't wait"),
        };

        assert!(matches!(ask_policy(Policy::Accessory), Asked::Set));
        assert_eq!(set(), [Policy::Accessory]);

        hold(1);
        let released = waits(Policy::Accessory);
        assert_eq!(<Mac as Panels>::hide(&hide(2)), Some(false));
        assert!(!released.is_closed());
        assert_eq!(<Mac as Panels>::hide(&hide(1)), Some(true));
        assert!(released.is_closed());
        assert_eq!(set(), []);
        assert!(matches!(ask_policy(Policy::Accessory), Asked::Set));
        assert_eq!(set(), [Policy::Accessory]);

        hold(3);
        let released = waits(Policy::Accessory);
        assert!(matches!(ask_policy(Policy::Regular), Asked::Set));
        assert!(released.is_closed());
        assert_eq!(set(), [Policy::Regular]);
    }

    #[test]
    fn every_typing_ask_waits_while_the_dock_is_busy() {
        assert!(
            dock::while_placing(|| <Mac as Panels>::frame(1, Position::TopCenter, None)).is_none()
        );
        assert_eq!(dock::while_placing(|| <Mac as Panels>::show(1, None)), None);
        assert_eq!(
            dock::while_placing(|| <Mac as Panels>::hide(&hide(1))),
            None
        );
    }

    #[test]
    fn the_keyboard_is_found_in_the_panel_this_app_or_another_app() {
        let at = |panel, own, front| {
            Keyboard {
                sheet: false,
                panel,
                own,
                front,
            }
            .location()
        };
        assert_eq!(at(true, true, Some(9)), Location::Panel);
        assert_eq!(at(false, true, Some(9)), Location::Transient);
        assert_eq!(at(false, false, Some(9)), Location::Elsewhere(9));
        assert_eq!(at(false, false, None), Location::Unknown);
    }

    #[test]
    fn an_app_switch_does_not_dismiss_chat_under_its_sheet() {
        let away = Keyboard {
            sheet: true,
            panel: false,
            own: false,
            front: Some(9),
        };
        assert_eq!(away.location(), Location::Transient);
        assert_eq!(
            Keyboard {
                panel: true,
                ..away
            }
            .location(),
            Location::Transient
        );
    }

    #[test]
    fn the_panel_fits_its_placement_flipped_to_within_half_a_point() {
        let at = |x, y| NSRect::new(NSPoint::new(x, y), NSSize::new(300.0, 100.0));
        let points = [50.0, 40.0, 300.0, 100.0];
        assert!(fits(at(50.0, 760.0), points, 900.0));
        assert!(fits(at(50.4, 759.6), points, 900.0));
        assert!(!fits(at(50.0, 40.0), points, 900.0));
        assert!(!fits(at(51.0, 760.0), points, 900.0));
        assert!(fits(at(50.5, 759.5), points, 900.0));
        assert!(!fits(at(50.51, 760.0), points, 900.0));
        assert!(!fits(at(50.0, 759.49), points, 900.0));
        let sized =
            |width, height| NSRect::new(NSPoint::new(50.0, 760.0), NSSize::new(width, height));
        assert!(!fits(sized(301.0, 100.0), points, 900.0));
        assert!(!fits(sized(300.0, 99.0), points, 900.0));
    }

    #[test]
    fn the_panel_never_activates_and_sits_above_the_dock_on_every_workspace() {
        for pointer in [WindowPointerEvents::None, WindowPointerEvents::Auto] {
            let mut want = WindowAttributes::default();
            want.pointer_events = Some(pointer);
            want.focusable = Some(true);
            want.activate = Some(false);
            want.level = Some(WindowLevel::AboveDock);
            want.workspaces = Some(Workspaces::All);
            assert_eq!(<Mac as Panels>::panel_input(pointer), want);
        }
    }

    #[test]
    fn a_frame_asks_again_while_the_dock_is_busy_and_is_refused_unplaced() {
        assert!(
            dock::while_placing(|| <Mac as Panels>::frame(1, Position::TopCenter, None)).is_none()
        );
        assert!(matches!(
            <Mac as Panels>::frame(1, Position::TopCenter, None),
            Some(Ok(None))
        ));
    }

    #[test]
    fn a_shape_past_its_deadline_or_for_another_opening_is_gone_even_while_the_dock_is_busy() {
        let later = Instant::now() + Duration::from_secs(60);
        assert!(SERVING.with(|slot| serving::serve(slot, 1, || false, ())));
        let shape =
            |opening, due| dock::while_placing(|| <Mac as Panels>::ensure_shape(opening, due));
        assert!(shape(1, later).is_none());
        assert!(matches!(shape(1, Instant::now()), Some(Shaped::Gone)));
        assert!(matches!(shape(2, later), Some(Shaped::Gone)));
    }
}
