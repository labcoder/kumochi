//! The shared windows' Mac half, on the UI thread: the typing panel's opening, its one claim of the
//! keyboard as a panel that never activates the app, and where the keyboard went. The pop-out and
//! the quit question aren't shown here yet.

use std::cell::Cell;
use std::time::Instant;

use kumochi_shell_core::presence::geometry::Position;
use nsh_core::NodeId;
use nsh_core::desktop::{WindowAttributes, WindowLevel, WindowPointerEvents, Workspaces};
use nsh_platform_macos::native_view;
use nsh_platform_macos::objc2::MainThreadMarker;
use nsh_platform_macos::objc2::runtime::NSObjectProtocol;
use nsh_platform_macos::objc2_app_kit::{
    NSApplication, NSRunningApplication, NSScreen, NSWorkspace,
};
use nsh_platform_macos::objc2_foundation::NSRect;

use super::{binding, dock};
use crate::platform::panel::{self, Location, Placement, Shaped};
use crate::platform::shell::{DockGeometry, TypingAsk, TypingEvent};

/// Where the opening's one claim of the keyboard is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Claim {
    #[default]
    Ready,
    TakingKey,
    Tried,
    FieldConfirmed,
}

/// The opening the UI thread serves, and whether its panel took the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Serving {
    opening: u64,
    claim: Claim,
    key: bool,
}

thread_local! {
    static SERVING: Cell<Option<Serving>> = const { Cell::new(None) };
}

/// Serves `opening` from now, unless the dock is busy or the previous opening still holds or is
/// taking the keyboard; whether it does.
fn serve(opening: u64) -> bool {
    if dock::busy()
        || SERVING
            .get()
            .is_some_and(|s| s.claim == Claim::TakingKey || s.key)
    {
        return false;
    }
    SERVING.set(Some(Serving {
        opening,
        claim: Claim::Ready,
        key: false,
    }));
    true
}

/// Claims the keyboard for the opening served, once: `Activated` when `take_key` reads it back
/// key, else `Refused`. `Shown` for another opening or one already tried, `None` while the dock is
/// busy.
fn claim(opening: u64, take_key: impl FnOnce() -> bool) -> Option<TypingEvent> {
    if dock::busy() {
        return None;
    }
    let Some(serving) = SERVING
        .get()
        .filter(|s| s.opening == opening && s.claim == Claim::Ready)
    else {
        return Some(TypingEvent::Shown(opening));
    };
    SERVING.set(Some(Serving {
        claim: Claim::TakingKey,
        ..serving
    }));
    let key = take_key();
    if let Some(serving) = SERVING.get().filter(|s| s.opening == opening) {
        SERVING.set(Some(Serving {
            claim: Claim::Tried,
            key,
            ..serving
        }));
    }
    Some(if key {
        TypingEvent::Activated(opening)
    } else {
        TypingEvent::Refused(opening)
    })
}

/// Confirms the field once the panel that took the keyboard for `opening` still holds it (`key`).
fn confirm(opening: u64, key: impl FnOnce() -> bool) -> bool {
    let Some(serving) = SERVING
        .get()
        .filter(|s| s.opening == opening && s.claim == Claim::Tried && s.key)
    else {
        return false;
    };
    if !key() {
        return false;
    }
    SERVING.set(Some(Serving {
        claim: Claim::FieldConfirmed,
        ..serving
    }));
    true
}

/// Stops serving the hide's opening: `Some(false)` for another opening or ask, `None` while the
/// dock is busy or the keyboard is being taken.
// shortcut: the keyboard goes back to the app in front, which a non-activating panel never took
// it from, only as the panel orders out after its fade; until then keys reach the blurred panel.
// Order the panel out on a restore hide if first light shows keys lost during the fade.
fn stop(ask: &TypingAsk) -> Option<bool> {
    if dock::busy() {
        return None;
    }
    let TypingAsk::Hide { opening, .. } = *ask else {
        return Some(false);
    };
    let Some(serving) = SERVING.get().filter(|s| s.opening == opening) else {
        return Some(false);
    };
    if serving.claim == Claim::TakingKey {
        return None;
    }
    SERVING.set(None);
    Some(true)
}

/// What holds the keyboard as the panel's opening is checked.
#[derive(Clone, Copy)]
struct Keyboard {
    /// The panel is key.
    panel: bool,
    /// Another of this app's windows is key, or this app is in front.
    own: bool,
    /// The app in front, by its identity.
    front: Option<usize>,
}

impl Keyboard {
    fn location(self) -> Location {
        if self.panel {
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
    fn popout_hidden() -> bool {
        false
    }

    fn popout_restore(_current: impl Fn() -> bool) -> bool {
        false
    }

    fn dock_geometry(opening: u64) -> Option<DockGeometry> {
        dock::panel_geometry(opening)
    }

    fn dock_busy() -> bool {
        dock::busy()
    }

    fn frame(opening: u64, position: Position) -> Option<Option<Placement>> {
        serve(opening).then(|| dock::admit_panel(opening, position).map(Placement::from))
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

    fn show(opening: u64) -> Option<TypingEvent> {
        claim(opening, || {
            MainThreadMarker::new()
                .and_then(binding::panel)
                .filter(|window| window.isVisible() && window.ignoresMouseEvents())
                .is_some_and(|window| {
                    window.makeKeyWindow();
                    window.isKeyWindow()
                })
        })
    }

    fn confirm_field(opening: u64) -> bool {
        confirm(opening, || {
            MainThreadMarker::new()
                .and_then(binding::panel)
                .is_some_and(|window| window.isVisible() && window.isKeyWindow())
        })
    }

    fn depart(opening: u64) -> Option<Location> {
        SERVING.get().filter(|s| s.opening == opening && s.key)?;
        let mtm = MainThreadMarker::new()?;
        let Some(window) = binding::panel(mtm).filter(|window| window.isVisible()) else {
            return Some(Location::Elsewhere(0));
        };
        let key = NSApplication::sharedApplication(mtm).keyWindow();
        let front = NSWorkspace::sharedWorkspace().frontmostApplication();
        let own = key.is_some_and(|key| key != window)
            || front.as_ref() == Some(&NSRunningApplication::currentApplication());
        let keyboard = Keyboard {
            panel: window.isKeyWindow(),
            own,
            // -hash agrees with -isEqual:, the documented way to compare running apps.
            front: front.map(|app| NSObjectProtocol::hash(&*app)),
        };
        Some(keyboard.location())
    }

    fn hide(ask: &TypingAsk) -> Option<bool> {
        stop(ask)
    }

    fn panel_shown() -> Option<bool> {
        MainThreadMarker::new()
            .and_then(binding::panel)
            .map(|window| window.isVisible())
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

    #[test]
    fn an_opening_takes_the_keyboard_once_and_a_refusal_stays() {
        assert!(serve(1));
        assert_eq!(claim(1, || true), Some(TypingEvent::Activated(1)));
        assert_eq!(claim(1, || true), Some(TypingEvent::Shown(1)));
        assert_eq!(claim(2, || true), Some(TypingEvent::Shown(2)));
        assert!(
            !serve(2),
            "the opening holding the keyboard is served until hidden"
        );
        assert_eq!(stop(&hide(1)), Some(true));
        assert!(serve(2));
        assert_eq!(claim(2, || false), Some(TypingEvent::Refused(2)));
        assert_eq!(claim(2, || true), Some(TypingEvent::Shown(2)));
        assert!(
            !confirm(2, || true),
            "a refused opening never confirms its field"
        );
    }

    #[test]
    fn a_busy_dock_or_a_claim_in_progress_asks_again() {
        assert!(!dock::while_placing(|| serve(1)));
        assert!(serve(1));
        assert_eq!(dock::while_placing(|| claim(1, || true)), None);
        let during = claim(1, || {
            assert!(
                !serve(2),
                "no new opening while the keyboard is being taken"
            );
            assert_eq!(stop(&hide(1)), None);
            true
        });
        assert_eq!(during, Some(TypingEvent::Activated(1)));
        assert_eq!(dock::while_placing(|| stop(&hide(1))), None);
        assert_eq!(stop(&hide(2)), Some(false));
        let open = TypingAsk::Open {
            opening: 1,
            position: Position::TopCenter,
        };
        assert_eq!(stop(&open), Some(false));
        assert_eq!(stop(&hide(1)), Some(true));
        assert_eq!(stop(&hide(1)), Some(false));
    }

    #[test]
    fn the_field_confirms_once_while_the_panel_still_holds_the_keyboard() {
        assert!(serve(3));
        assert!(!confirm(3, || true), "not before the claim");
        claim(3, || true);
        assert!(!confirm(4, || true));
        assert!(!confirm(3, || false));
        assert!(confirm(3, || true));
        assert!(!confirm(3, || true));
    }

    #[test]
    fn the_keyboard_is_found_in_the_panel_this_app_or_another_app() {
        let at = |panel, own, front| Keyboard { panel, own, front }.location();
        assert_eq!(at(true, true, Some(9)), Location::Panel);
        assert_eq!(at(false, true, Some(9)), Location::Transient);
        assert_eq!(at(false, false, Some(9)), Location::Elsewhere(9));
        assert_eq!(at(false, false, None), Location::Unknown);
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
        assert!(dock::while_placing(|| <Mac as Panels>::frame(1, Position::TopCenter)).is_none());
        assert!(matches!(
            <Mac as Panels>::frame(1, Position::TopCenter),
            Some(None)
        ));
    }

    #[test]
    fn a_shape_past_its_deadline_or_for_another_opening_is_gone_even_while_the_dock_is_busy() {
        let later = Instant::now() + Duration::from_secs(60);
        assert!(serve(1));
        let shape =
            |opening, due| dock::while_placing(|| <Mac as Panels>::ensure_shape(opening, due));
        assert!(shape(1, later).is_none());
        assert!(matches!(shape(1, Instant::now()), Some(Shaped::Gone)));
        assert!(matches!(shape(2, later), Some(Shaped::Gone)));
    }
}
