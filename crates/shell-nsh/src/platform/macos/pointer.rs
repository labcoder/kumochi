//! The dock's pointer on the Mac, on the UI thread: borderless panels over the rectangles that
//! hold the rows the confirmed dock owns, which take the pointer there and nowhere else, and tell
//! the pump the hover and clicks shell-core's peek rules find in them. The rest of the dock passes
//! the pointer through.

use std::cell::RefCell;
use std::sync::Weak;

use kumochi_shell_core::presence::drag::bar::within_tap;
use kumochi_shell_core::presence::geometry::peek::{Click, Press, Visibility};
use kumochi_shell_core::presence::wanted::PeekEvent;
use nsh_platform_macos::objc2_foundation::NSPoint;

use crate::platform::shell::{DockGeometry, NativeEvent, Pick};

/// What the pointer did, at a point in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Contact {
    Moved([i32; 2]),
    Down([i32; 2]),
    Dragged([i32; 2]),
    Up([i32; 2]),
    Left,
}

/// The confirmed dock the pointer acts on, the press it holds and whether it hovers.
#[derive(Default)]
struct Pointer {
    geometry: Option<DockGeometry>,
    /// The press, and where it began while it may still be a tap on the bar or corridor.
    pressed: Option<(Press, Option<[i32; 2]>)>,
    hovered: bool,
    retry: Weak<u64>,
}

thread_local! {
    static POINTER: RefCell<Pointer> = RefCell::default();
}

/// The rectangles the pointer owns over `g`: the open corridor and card, else the band, which a
/// panel grown from the peek never covers; none while the dock shows nothing.
// shortcut: rectangles, so the card's rounded corners take the pointer too; a native input
// region would let them through (OSC-435).
fn owned(g: &DockGeometry) -> [Option<[i32; 4]>; 2] {
    match g.visibility {
        None => [None; 2],
        Some(_) if g.peek_open() => g.shapes.owned_rects(Visibility::Open),
        Some(_) => g.shapes.owned_rects(Visibility::Rest),
    }
}

fn contains([x, y, width, height]: [i32; 4], [px, py]: [i32; 2]) -> bool {
    (x..x + width).contains(&px) && (y..y + height).contains(&py)
}

impl Pointer {
    /// Acts on `geometry` from now, the pointer at `at`; a changed dock drops the press.
    fn set(
        &mut self,
        geometry: Option<DockGeometry>,
        at: Option<[i32; 2]>,
        holds_peek: fn() -> bool,
    ) -> Option<NativeEvent> {
        let geometry = geometry.filter(|g| g.visibility.is_some());
        if std::mem::replace(&mut self.geometry, geometry) != geometry {
            self.pressed = None;
        }
        if !geometry.is_some_and(|g| g.visibility == Some(Visibility::Open)) {
            self.retry = Weak::new();
        }
        self.hover(at.and_then(|at| self.target(at)), holds_peek)
    }

    /// What the pointer at `at` would press: only a shape an owned rectangle holds.
    fn target(&self, at: [i32; 2]) -> Option<Press> {
        let g = self.geometry?;
        if !owned(&g)
            .into_iter()
            .flatten()
            .any(|rect| contains(rect, at))
        {
            return None;
        }
        let retry = self.retry.upgrade().map(|id| *id);
        let hit = g.shapes.hit_with_retry(at, g.visibility?, g.scale, retry)?;
        Some(Press {
            hit,
            touch_or_pen: false,
        })
    }

    fn on(&mut self, contact: Contact, holds_peek: fn() -> bool) -> Option<NativeEvent> {
        match contact {
            Contact::Moved(at) => {
                self.pressed = None;
                self.hover(self.target(at), holds_peek)
            }
            Contact::Left => {
                self.pressed = None;
                self.hover(None, holds_peek)
            }
            Contact::Down(at) => {
                let corridor = |g: DockGeometry| g.shapes.bar_or_corridor(at);
                let start = self.geometry.is_some_and(corridor).then_some(at);
                self.pressed = self.target(at).map(|press| (press, start));
                None
            }
            Contact::Dragged(at) => {
                let target = self.target(at);
                self.retain_tap(target, at);
                self.hover(target, holds_peek)
            }
            Contact::Up(at) => {
                let target = self.target(at);
                self.retain_tap(target, at);
                Some(match self.pressed.take()?.0.released_on(target)? {
                    Click::OpenTyping => NativeEvent::PeekClicked,
                    Click::Retry(id) => NativeEvent::Picked(Pick::Retry(id)),
                    Click::BarTapped => NativeEvent::Pointer(PeekEvent::BarTapped),
                })
            }
        }
    }

    /// Drops the press once the pointer leaves its shape, or a tap on the bar or corridor moves
    /// off it or too far.
    fn retain_tap(&mut self, target: Option<Press>, at: [i32; 2]) {
        let Some(g) = self.geometry else {
            self.pressed = None;
            return;
        };
        if self.pressed.is_some_and(|(press, start)| {
            Some(press) != target
                || start.is_some_and(|start| {
                    !g.shapes.bar_or_corridor(at) || !within_tap(start, at, g.scale)
                })
        }) {
            self.pressed = None;
        }
    }

    /// Tells the pump the pointer entered or left the owned shapes; a preset holding the peek
    /// open makes leaving tell nothing.
    fn hover(&mut self, target: Option<Press>, holds_peek: fn() -> bool) -> Option<NativeEvent> {
        let inside = target.is_some();
        let changed = std::mem::replace(&mut self.hovered, inside) != inside;
        (changed && (inside || !holds_peek())).then_some(NativeEvent::Pointer(if inside {
            PeekEvent::HoverEntered
        } else {
            PeekEvent::HoverLeft
        }))
    }
}

/// `at`, in points from the primary display's bottom-left, as the physical pixel it falls in on
/// a display `primary` points high at `scale`.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a floored coordinate already checked to fit an i32"
)]
fn physical(at: NSPoint, scale: f32, primary: f64) -> Option<[i32; 2]> {
    let scale = f64::from(scale);
    let point = [at.x * scale, (primary - at.y) * scale].map(f64::floor);
    let fits = |v: f64| (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&v);
    point
        .iter()
        .all(|&v| fits(v))
        .then(|| point.map(|v| v as i32))
}

/// Puts the pointer's panels over what the confirmed dock `g` owns, or orders them out for
/// none; what to tell the pump about the pointer over them now, once it knows the dock.
#[must_use]
pub(super) fn set(g: Option<DockGeometry>) -> Option<NativeEvent> {
    let at = native::show(g);
    POINTER.with_borrow_mut(|pointer| pointer.set(g, at, crate::platform::app::holds_peek))
}

/// The confirmed dock the pointer acts on now.
#[cfg(test)]
pub(super) fn acts_on() -> Option<DockGeometry> {
    POINTER.with_borrow(|pointer| pointer.geometry)
}

/// Keeps the peek's visible Retry `offer`, so a press can take it while it lives.
pub(super) fn retry(offer: Weak<u64>) {
    if offer.strong_count() != 0 {
        POINTER.with_borrow_mut(|pointer| pointer.retry = offer);
    }
}

#[cfg(not(test))]
#[expect(
    unsafe_code,
    reason = "the pointer panel's own view class, the view's initializer and its tracking area"
)]
mod native {
    use std::cell::{Cell, RefCell};

    use nsh_platform_macos::objc2::rc::Retained;
    use nsh_platform_macos::objc2::runtime::{AnyObject, NSObjectProtocol};
    use nsh_platform_macos::objc2::{
        AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    };
    use nsh_platform_macos::objc2_app_kit::{
        NSBackingStoreType, NSColor, NSEvent, NSPanel, NSResponder, NSScreen, NSStatusWindowLevel,
        NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindowCollectionBehavior,
        NSWindowStyleMask,
    };
    use nsh_platform_macos::objc2_foundation::{NSObject, NSPoint, NSRect};

    use super::super::binding;
    use super::super::dock;
    use super::{Contact, DockGeometry, POINTER, owned, physical};

    thread_local! {
        /// One panel per owned rectangle, made as first needed.
        static PANELS: RefCell<[Option<Retained<NSPanel>>; 2]> = const { RefCell::new([None, None]) };
        /// The primary display's height in points the panels were framed with.
        static PRIMARY: Cell<f64> = const { Cell::new(0.0) };
    }

    define_class!(
        /// The pointer panel's view: takes each press and move over the panel, a first click
        /// included, and hands it to the pointer.
        // SAFETY: NSView's real ancestry; the view overrides only event methods, with AppKit's
        // signatures, and keeps no state.
        #[unsafe(super(NSView, NSResponder, NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "DockPointerView"]
        struct View;

        // SAFETY: an NSView subclass meets NSObjectProtocol through NSObject.
        unsafe impl NSObjectProtocol for View {}

        impl View {
            #[unsafe(method(acceptsFirstMouse:))]
            fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
                true
            }

            #[unsafe(method(mouseDown:))]
            fn mouse_down(&self, event: &NSEvent) {
                heard(self, Contact::Down, event);
            }

            #[unsafe(method(mouseDragged:))]
            fn mouse_dragged(&self, event: &NSEvent) {
                heard(self, Contact::Dragged, event);
            }

            #[unsafe(method(mouseUp:))]
            fn mouse_up(&self, event: &NSEvent) {
                heard(self, Contact::Up, event);
            }

            #[unsafe(method(mouseMoved:))]
            fn mouse_moved(&self, event: &NSEvent) {
                heard(self, Contact::Moved, event);
            }

            #[unsafe(method(mouseEntered:))]
            fn mouse_entered(&self, event: &NSEvent) {
                heard(self, Contact::Moved, event);
            }

            /// Where it went: from one panel into the other is no leave.
            #[unsafe(method(mouseExited:))]
            fn mouse_exited(&self, event: &NSEvent) {
                heard(self, Contact::Moved, event);
            }
        }
    );

    /// The view, tracking the pointer over all of itself whether or not the app is active.
    fn view(mtm: MainThreadMarker) -> Retained<View> {
        let view = View::alloc(mtm).set_ivars(());
        // SAFETY: NSView's designated initializer, on a view just allocated.
        let view: Retained<View> = unsafe { msg_send![super(view), initWithFrame: NSRect::ZERO] };
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        let owner: &AnyObject = view.as_ref();
        // SAFETY: the view owns the area and keeps it while it lives; there is no user info.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(owner),
                None,
            )
        };
        view.addTrackingArea(&area);
        view
    }

    /// A clear panel that never activates the app or takes the keyboard, above the dock on every
    /// workspace, taking the pointer over all of itself.
    fn new_panel(mtm: MainThreadMarker) -> Retained<NSPanel> {
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            NSRect::ZERO,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setLevel(NSStatusWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        panel.setHidesOnDeactivate(false);
        // Said outright, so the clear pixels take the pointer too, which AppKit is reported to
        // do only after an explicit no; if a launch shows them passing it through, fill them at
        // about 0.01 alpha.
        panel.setIgnoresMouseEvents(false);
        panel.setContentView(Some(&view(mtm)));
        panel
    }

    fn primary(mtm: MainThreadMarker) -> Option<f64> {
        Some(NSScreen::screens(mtm).firstObject()?.frame().size.height)
    }

    /// Frames a panel over each rectangle `g` owns and shows it, and orders the rest out; where
    /// the pointer is now, in physical pixels.
    pub(super) fn show(g: Option<DockGeometry>) -> Option<[i32; 2]> {
        let mtm = MainThreadMarker::new()?;
        let primary = primary(mtm);
        if let Some(height) = primary {
            PRIMARY.set(height);
        }
        let rects = g.map_or([None; 2], |g| owned(&g));
        let mut panels = PANELS.with_borrow(Clone::clone);
        for (slot, rect) in panels.iter_mut().zip(rects) {
            let frame = g
                .zip(rect)
                .zip(primary)
                .and_then(|((g, rect), primary)| dock::frame(rect, g.scale, primary));
            let Some(frame) = frame else {
                if let Some(panel) = slot {
                    panel.orderOut(None);
                }
                continue;
            };
            let panel = slot.get_or_insert_with(|| new_panel(mtm));
            if panel.frame() != frame {
                panel.setFrame_display(frame, false);
            }
            if !panel.isVisible() {
                panel.orderFrontRegardless();
            }
        }
        PANELS.with_borrow_mut(|slots| *slots = panels);
        physical(NSEvent::mouseLocation(), g?.scale, primary?)
    }

    /// Acts on `event` in `view` as `contact` at its point, or as leaving where it has none.
    fn heard(view: &View, contact: fn([i32; 2]) -> Contact, event: &NSEvent) {
        let Some(window) = view.window() else {
            return;
        };
        let primary = PRIMARY.get();
        let at: NSPoint = window.convertPointToScreen(event.locationInWindow());
        let told = POINTER.with_borrow_mut(|pointer| {
            let g = pointer.geometry?;
            let contact = physical(at, g.scale, primary).map_or(Contact::Left, contact);
            pointer.on(contact, crate::platform::app::holds_peek)
        });
        if let Some(event) = told {
            binding::tell(event);
        }
    }
}

/// Without `AppKit`: no panels, and a pointer where the test puts it.
#[cfg(test)]
pub(super) mod native {
    use std::cell::Cell;

    use super::DockGeometry;

    thread_local! {
        pub(in crate::platform::macos) static AT: Cell<Option<[i32; 2]>> = const { Cell::new(None) };
    }

    pub(super) fn show(_g: Option<DockGeometry>) -> Option<[i32; 2]> {
        AT.get()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kumochi_shell_core::presence::geometry::Position;
    use kumochi_shell_core::presence::geometry::peek::Hit;

    use super::*;

    const AWAY: fn() -> bool = || false;
    const HELD: fn() -> bool = || true;
    const ENTERED: Option<Told> = Some(Told::Entered);
    const LEFT: Option<Told> = Some(Told::Left);
    const CLICKED: Option<Told> = Some(Told::Clicked);

    /// What the pump is told, for comparing.
    #[derive(Debug, PartialEq, Eq)]
    enum Told {
        Entered,
        Left,
        Clicked,
        Retry(u64),
    }

    fn told(event: Option<NativeEvent>) -> Option<Told> {
        event.map(|event| match event {
            NativeEvent::Pointer(PeekEvent::HoverEntered) => Told::Entered,
            NativeEvent::Pointer(PeekEvent::HoverLeft) => Told::Left,
            NativeEvent::PeekClicked => Told::Clicked,
            NativeEvent::Picked(Pick::Retry(id)) => Told::Retry(id),
            _ => panic!("only hover and clicks are told"),
        })
    }

    impl Pointer {
        fn at(&mut self, contact: Contact, holds_peek: fn() -> bool) -> Option<Told> {
            told(self.on(contact, holds_peek))
        }

        fn to(&mut self, g: Option<DockGeometry>, at: Option<[i32; 2]>) -> Option<Told> {
            told(self.set(g, at, AWAY))
        }

        fn held_to(&mut self, g: Option<DockGeometry>, at: Option<[i32; 2]>) -> Option<Told> {
            told(self.set(g, at, HELD))
        }
    }
    /// On the band, in the corridor, on the card, and right of the band at rest.
    const BAND: [i32; 2] = [700, 10];
    const CORRIDOR: [i32; 2] = [700, 40];
    const CARD: [i32; 2] = [720, 110];
    const BESIDE: [i32; 2] = [800, 10];

    /// The top-centre dock on a 1440 by 900 work area at 1x: band 672..768 by 0..24, corridor
    /// 672..768 by 0..64, card 550..890 by 64..156.
    fn placed(visibility: Visibility) -> DockGeometry {
        DockGeometry::new(
            Position::TopCenter,
            [0, 0, 1440, 900],
            1.0,
            Some(visibility),
        )
        .expect("a geometry")
    }

    fn pointer(visibility: Visibility) -> Pointer {
        let mut pointer = Pointer::default();
        assert_eq!(pointer.to(Some(placed(visibility)), None), None);
        pointer
    }

    fn click(pointer: &mut Pointer, down: [i32; 2], up: [i32; 2]) -> Option<Told> {
        assert_eq!(pointer.at(Contact::Down(down), AWAY), None);
        pointer.at(Contact::Up(up), AWAY)
    }

    #[test]
    fn the_pointer_owns_the_band_at_rest_and_the_open_corridor_and_card_unless_a_panel_grew() {
        let band = Some([672, 0, 96, 24]);
        assert_eq!(owned(&placed(Visibility::Rest)), [band, None]);
        assert_eq!(
            owned(&placed(Visibility::Open)),
            [Some([672, 0, 96, 64]), Some([550, 64, 340, 92])]
        );
        let grown = DockGeometry {
            panel: Some(3),
            ..placed(Visibility::Open)
        };
        assert_eq!(owned(&grown), [band, None]);
        let hidden = DockGeometry {
            visibility: None,
            ..placed(Visibility::Open)
        };
        assert_eq!(owned(&hidden), [None, None]);
    }

    #[test]
    fn only_a_shape_inside_the_owned_rectangle_is_a_target() {
        let open = pointer(Visibility::Open);
        let card = |press: Option<Press>| press.map(|press| press.hit);
        assert_eq!(card(open.target(CARD)), Some(Hit::Peek));
        assert_eq!(card(open.target(BAND)), Some(Hit::Bar));
        assert_eq!(open.target([551, 65]), None, "the card's rounded corner");
        assert_eq!(open.target([549, 100]), None);
        let rest = pointer(Visibility::Rest);
        assert_eq!(rest.target(CORRIDOR), None);
        assert_eq!(rest.target(CARD), None);
        assert_eq!(card(rest.target([672, 23])), Some(Hit::Bar));
        assert_eq!(rest.target([768, 0]), None);
        assert_eq!(rest.target([700, 24]), None);
        let mut grown = Pointer::default();
        let panel = DockGeometry {
            panel: Some(3),
            ..placed(Visibility::Open)
        };
        grown.to(Some(panel), None);
        assert_eq!(card(grown.target([700, 23])), Some(Hit::Bar));
        assert_eq!(
            grown.target([700, 24]),
            None,
            "the corridor under the panel"
        );
        assert_eq!(grown.target(CARD), None, "the card under the panel");
    }

    #[test]
    fn hovering_tells_entering_and_leaving_once_and_a_held_peek_hides_leaving() {
        let mut rest = pointer(Visibility::Rest);
        assert_eq!(rest.at(Contact::Moved(BAND), AWAY), ENTERED);
        assert_eq!(rest.at(Contact::Moved([701, 11]), AWAY), None);
        assert_eq!(rest.at(Contact::Moved(BESIDE), AWAY), LEFT);
        assert_eq!(rest.at(Contact::Left, AWAY), None);
        assert_eq!(rest.at(Contact::Moved(BAND), AWAY), ENTERED);
        assert_eq!(rest.at(Contact::Left, HELD), None);
        assert_eq!(rest.at(Contact::Moved(BAND), HELD), ENTERED);
        assert_eq!(rest.at(Contact::Dragged(BESIDE), AWAY), LEFT);
    }

    #[test]
    fn a_new_dock_reads_where_the_pointer_is_now() {
        let mut pointer = Pointer::default();
        assert_eq!(
            pointer.to(Some(placed(Visibility::Open)), Some(CARD)),
            ENTERED
        );
        assert_eq!(pointer.to(Some(placed(Visibility::Rest)), Some(BAND)), None);
        assert_eq!(pointer.to(Some(placed(Visibility::Rest)), Some(CARD)), LEFT);
        assert_eq!(
            pointer.to(Some(placed(Visibility::Rest)), Some(BAND)),
            ENTERED
        );
        assert_eq!(pointer.to(None, Some(BAND)), LEFT);
        assert_eq!(
            pointer.at(Contact::Moved(BAND), AWAY),
            None,
            "no dock, no hover"
        );
    }

    #[test]
    fn a_card_or_corridor_click_opens_typing_and_a_mouse_click_on_the_bar_does_nothing() {
        let mut open = pointer(Visibility::Open);
        assert_eq!(click(&mut open, CARD, [721, 111]), CLICKED);
        assert_eq!(click(&mut open, CORRIDOR, [705, 40]), CLICKED);
        assert_eq!(click(&mut open, BAND, BAND), None);
        assert_eq!(click(&mut open, CARD, BESIDE), None);
        assert_eq!(click(&mut open, [100, 100], CARD), None);
        assert_eq!(open.at(Contact::Up(CARD), AWAY), None, "no press, no click");
    }

    #[test]
    fn a_press_ends_when_it_leaves_its_shape_moves_past_a_tap_or_the_dock_changes() {
        let mut open = pointer(Visibility::Open);
        open.at(Contact::Down(CARD), AWAY);
        open.at(Contact::Dragged(BESIDE), AWAY);
        assert_eq!(
            open.at(Contact::Up(CARD), AWAY),
            None,
            "dragged off and back"
        );
        open.at(Contact::Down(CORRIDOR), AWAY);
        open.at(Contact::Dragged([706, 40]), AWAY);
        assert_eq!(open.at(Contact::Up([700, 40]), AWAY), None, "past a tap");
        open.at(Contact::Down(CORRIDOR), AWAY);
        assert_eq!(
            open.at(Contact::Up([707, 40]), AWAY),
            None,
            "released past a tap"
        );
        open.at(Contact::Down(CARD), AWAY);
        open.at(Contact::Moved(CARD), AWAY);
        assert_eq!(
            open.at(Contact::Up(CARD), AWAY),
            None,
            "a release lost elsewhere"
        );
        open.at(Contact::Down(CARD), AWAY);
        open.at(Contact::Dragged([800, 140]), AWAY);
        assert_eq!(
            open.at(Contact::Up([800, 140]), AWAY),
            CLICKED,
            "a card press may move within the card"
        );
        open.at(Contact::Down(CARD), AWAY);
        open.at(Contact::Left, AWAY);
        assert_eq!(open.at(Contact::Up(CARD), AWAY), None, "left the panel");
        open.at(Contact::Down(CARD), AWAY);
        open.to(Some(placed(Visibility::Open)), Some(CARD));
        assert_eq!(open.at(Contact::Up(CARD), AWAY), CLICKED);
        open.at(Contact::Down(CARD), AWAY);
        let reopened = DockGeometry {
            peek_opening: std::num::NonZeroU64::new(2),
            ..placed(Visibility::Open)
        };
        open.to(Some(reopened), Some(CARD));
        assert_eq!(open.at(Contact::Up(CARD), AWAY), None, "the peek reopened");
    }

    #[test]
    fn beside_the_open_corridor_above_the_card_nothing_is_pressed_or_hovered() {
        let mut open = pointer(Visibility::Open);
        assert_eq!(open.target([671, 10]), None);
        assert_eq!(open.target([768, 63]), None);
        assert_eq!(open.target([600, 30]), None);
        assert_eq!(open.at(Contact::Moved([600, 30]), AWAY), None);
        assert_eq!(click(&mut open, [600, 30], [600, 30]), None);
    }

    #[test]
    fn a_held_peek_hides_the_leave_a_new_dock_reads() {
        let mut pointer = Pointer::default();
        assert_eq!(
            pointer.held_to(Some(placed(Visibility::Rest)), Some(BAND)),
            ENTERED
        );
        assert_eq!(
            pointer.held_to(Some(placed(Visibility::Rest)), Some(BESIDE)),
            None
        );
        assert_eq!(
            pointer.to(Some(placed(Visibility::Rest)), Some(BAND)),
            ENTERED
        );
    }

    #[test]
    fn at_2x_a_tap_and_the_retry_link_scale() {
        let doubled = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 2880, 1800],
            2.0,
            Some(Visibility::Open),
        )
        .expect("a geometry");
        let mut open = Pointer::default();
        open.to(Some(doubled), None);
        assert_eq!(
            click(&mut open, [1400, 80], [1411, 80]),
            CLICKED,
            "11 px is a tap"
        );
        assert_eq!(
            click(&mut open, [1400, 80], [1412, 80]),
            None,
            "12 px is not"
        );
        let offer = Arc::new(4);
        open.retry = Arc::downgrade(&offer);
        let retried = Some(Told::Retry(4));
        assert_eq!(click(&mut open, [1360, 228], [1519, 275]), retried);
        assert_eq!(click(&mut open, [1360, 228], [1520, 275]), None);
        assert_eq!(click(&mut open, [1359, 228], [1359, 228]), CLICKED);
    }

    #[test]
    fn only_a_live_offer_replaces_the_one_kept() {
        let offer = Arc::new(9);
        POINTER.with_borrow_mut(|pointer| pointer.to(Some(placed(Visibility::Open)), None));
        retry(Arc::downgrade(&offer));
        retry(Weak::new());
        let mut kept = POINTER.take();
        assert_eq!(
            click(&mut kept, [680, 114], [680, 114]),
            Some(Told::Retry(9))
        );
    }

    #[test]
    fn a_visible_retry_offer_is_pressed_while_it_lives_and_closing_the_peek_drops_it() {
        let link = [680, 114];
        let mut open = pointer(Visibility::Open);
        let offer = Arc::new(7);
        open.retry = Arc::downgrade(&offer);
        let retried = Some(Told::Retry(7));
        assert_eq!(click(&mut open, link, [759, 137]), retried);
        open.to(Some(placed(Visibility::Rest)), None);
        open.to(Some(placed(Visibility::Open)), None);
        assert_eq!(click(&mut open, link, link), CLICKED);
        open.retry = Arc::downgrade(&offer);
        drop(offer);
        assert_eq!(click(&mut open, link, link), CLICKED);
    }

    #[test]
    fn a_screen_point_falls_in_the_physical_pixel_under_it() {
        let rect = [100, 40, 600, 200];
        let frame = super::super::dock::frame(rect, 2.0, 982.0).expect("a frame");
        let top = frame.origin.y + frame.size.height;
        let right = frame.origin.x + frame.size.width;
        assert_eq!(
            physical(NSPoint::new(frame.origin.x, top - 0.25), 2.0, 982.0),
            Some([100, 40])
        );
        assert_eq!(
            physical(
                NSPoint::new(right - 0.25, frame.origin.y + 0.25),
                2.0,
                982.0
            ),
            Some([699, 239])
        );
        assert_eq!(physical(NSPoint::new(1e12, 0.0), 1.0, 900.0), None);
        assert_eq!(physical(NSPoint::new(f64::NAN, 0.0), 1.0, 900.0), None);
    }
}
