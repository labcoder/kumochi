//! The dock's pointer on the Mac, on the UI thread: borderless panels over the rectangles that
//! hold the rows the confirmed dock owns, which take the pointer there and nowhere else, and tell
//! the pump the hover and clicks shell-core's peek rules find in them, and the bar's drag. The rest
//! of the dock passes the pointer through.

use std::cell::RefCell;
use std::sync::Weak;

use kumochi_protocol::message::DockPosition;
use kumochi_shell_core::platform::input::{Button, Input, input};
use kumochi_shell_core::presence::drag::Event;
use kumochi_shell_core::presence::drag::bar::{Action, BarDrag};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::{Press, Visibility};
use nsh_platform_macos::objc2_foundation::NSPoint;

use super::{binding, dock};
use crate::platform::shell::pointer::PeekPointer;
use crate::platform::shell::{DockGeometry, NativeEvent};

/// What the pointer did, at a point in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Contact {
    Moved([i32; 2]),
    Down([i32; 2]),
    Dragged([i32; 2]),
    Up([i32; 2]),
    Left,
    /// Another button went down.
    Other,
}

/// What a contact asks of the dock once the pointer is let go.
enum Heard {
    Told(NativeEvent),
    /// The bar's preview moved or ended.
    Moved,
    /// The bar was let go at a new place.
    Dropped {
        from: Position,
        position: DockPosition,
        stamp: u64,
    },
}

/// The confirmed dock the pointer acts on, the shared rules' press and hover, the bar's drag and
/// the Retry offer.
#[derive(Default)]
struct Pointer {
    geometry: Option<DockGeometry>,
    rules: PeekPointer,
    drag: BarDrag,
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
        if geometry.is_none() {
            self.drag.cancel();
        }
        if std::mem::replace(&mut self.geometry, geometry) != geometry {
            self.rules.drop_press();
        }
        if !geometry.is_some_and(|g| g.visibility == Some(Visibility::Open)) {
            self.retry = Weak::new();
        }
        // The bar moves under the pointer while it previews; the drop's next move enters again.
        if geometry.is_some_and(|g| g.preview.is_some()) {
            self.rules.forget_hover();
            return None;
        }
        let inside = at.and_then(|at| self.target(at)).is_some();
        self.rules.hover(inside, holds_peek)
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

    /// Acts on `contact`; a drop waiting for its replay ignores the pointer.
    fn on(&mut self, contact: Contact, holds_peek: fn() -> bool) -> Option<Heard> {
        if self.drag.awaiting_replay().is_some() {
            return None;
        }
        if self.drag.held_stamp().is_some() {
            return self.dragging(contact);
        }
        let told = match contact {
            Contact::Moved(at) => {
                self.rules.drop_press();
                self.rules.hover(self.target(at).is_some(), holds_peek)
            }
            Contact::Left => {
                self.rules.drop_press();
                self.rules.hover(false, holds_peek)
            }
            Contact::Down(at) => {
                let target = self.target(at);
                let corridor = |g: DockGeometry| g.shapes.bar_or_corridor(at);
                let start = self.geometry.is_some_and(corridor).then_some(at);
                self.rules.press(target, start);
                if let (Some(g), Some(_), Some(_)) = (self.geometry, target, start) {
                    self.drag.press(at, g.area, g.scale, input(Input::stamp));
                }
                None
            }
            Contact::Dragged(at) => {
                let target = self.target(at);
                self.retain_tap(target, at);
                self.rules.hover(target.is_some(), holds_peek)
            }
            Contact::Up(at) => {
                let target = self.target(at);
                self.retain_tap(target, at);
                self.rules.release(target)
            }
            Contact::Other => {
                self.rules.drop_press();
                None
            }
        };
        told.map(Heard::Told)
    }

    /// Acts on `contact` while the bar is pressed. `AppKit` sends the pressing panel the drag and
    /// its release wherever the pointer goes, so no capture is needed.
    // shortcut: no Esc during a drag, since the panels never take the keyboard; a local key
    // monitor while it's held could add it, if first light wants it.
    fn dragging(&mut self, contact: Contact) -> Option<Heard> {
        let (event, at) = match contact {
            Contact::Dragged(at) => (
                Event::Move {
                    at,
                    pressed: Some(Button::Left),
                },
                at,
            ),
            Contact::Up(at) => (
                Event::Up {
                    at,
                    button: Button::Left,
                },
                at,
            ),
            // Passing from one panel into another or out of them is no move of the bar.
            Contact::Moved(_) | Contact::Left => return None,
            // Another button, or a press whose release went unseen.
            Contact::Down(_) | Contact::Other => {
                self.rules.drop_press();
                return self.drag.cancel().then_some(Heard::Moved);
            }
        };
        let target = self.target(at);
        self.retain_tap(target, at);
        match self.drag.handle(event) {
            Action::None => None,
            Action::Click => self.rules.release(target).map(Heard::Told),
            Action::Preview | Action::Lost => {
                self.rules.drop_press();
                Some(Heard::Moved)
            }
            Action::Save { stamp, position } => {
                self.rules.drop_press();
                let Some(g) = self.geometry else {
                    self.drag.cancel();
                    return Some(Heard::Moved);
                };
                Some(Heard::Dropped {
                    from: g.position,
                    position,
                    stamp,
                })
            }
        }
    }

    fn retain_tap(&self, target: Option<Press>, at: [i32; 2]) {
        match self.geometry {
            Some(g) => self.rules.retain_tap(target, at, g),
            None => self.rules.drop_press(),
        }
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

/// Does what `heard` asks: a release the pump can't hear is never replayed, so its preview ends.
fn act(heard: Heard) {
    match heard {
        Heard::Told(event) => binding::tell(event),
        Heard::Moved => dock::moved(),
        Heard::Dropped {
            from,
            position,
            stamp,
        } => {
            let released = NativeEvent::BarReleased {
                from,
                position,
                stamp,
            };
            if !binding::try_tell(released) && settle(stamp) {
                dock::moved();
            }
        }
    }
}

/// Where the bar's drag shows the dock, until its release is replayed.
pub(super) fn preview() -> Option<Position> {
    POINTER.with_borrow(|pointer| pointer.drag.preview())
}

/// Ends the bar's drag and any press; whether a preview ended.
pub(super) fn cancel() -> bool {
    POINTER.with_borrow_mut(|pointer| {
        pointer.rules.drop_press();
        pointer.drag.cancel()
    })
}

/// Ends the preview of the release `stamp`; whether it did.
pub(super) fn settle(stamp: u64) -> bool {
    POINTER.with_borrow_mut(|pointer| pointer.drag.settle(stamp))
}

/// Presses the bar at `from` and drags it to `to`, as the panels would hear it, for the dock's
/// tests.
#[cfg(test)]
pub(super) fn drag(from: [i32; 2], to: [i32; 2]) {
    hear(Contact::Down(from));
    hear(Contact::Dragged(to));
}

/// Lets the bar go at `at`, as the panels would hear it, for the dock's tests.
#[cfg(test)]
pub(super) fn let_go(at: [i32; 2]) {
    hear(Contact::Up(at));
}

#[cfg(test)]
fn hear(contact: Contact) {
    let heard = POINTER.with_borrow_mut(|pointer| pointer.on(contact, || false));
    if let Some(heard) = heard {
        act(heard);
    }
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
        NSBackingStoreType, NSColor, NSEvent, NSPanel, NSResponder, NSStatusWindowLevel,
        NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindowCollectionBehavior,
        NSWindowStyleMask,
    };
    use nsh_platform_macos::objc2_foundation::{NSObject, NSPoint, NSRect};

    use super::super::dock;
    use super::{Contact, DockGeometry, POINTER, act, owned, physical};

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

            #[unsafe(method(rightMouseDown:))]
            fn right_mouse_down(&self, event: &NSEvent) {
                heard(self, |_| Contact::Other, event);
            }

            #[unsafe(method(otherMouseDown:))]
            fn other_mouse_down(&self, event: &NSEvent) {
                heard(self, |_| Contact::Other, event);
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

    /// Frames a panel over each rectangle `g` owns and shows it, and orders the rest out; where
    /// the pointer is now, in physical pixels.
    pub(super) fn show(g: Option<DockGeometry>) -> Option<[i32; 2]> {
        let mtm = MainThreadMarker::new()?;
        let primary = dock::primary(mtm);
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
        let heard = POINTER.with_borrow_mut(|pointer| {
            let g = pointer.geometry?;
            let contact = physical(at, g.scale, primary).map_or(Contact::Left, contact);
            pointer.on(contact, crate::platform::app::holds_peek)
        });
        if let Some(heard) = heard {
            act(heard);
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

    use kumochi_protocol::message::DockEdge;
    use kumochi_shell_core::presence::geometry::Position;
    use kumochi_shell_core::presence::geometry::peek::Hit;
    use kumochi_shell_core::presence::wanted::PeekEvent;

    use super::*;
    use crate::platform::shell::Pick;

    const AWAY: fn() -> bool = || false;
    const HELD: fn() -> bool = || true;
    const ENTERED: Option<Told> = Some(Told::Entered);
    const LEFT: Option<Told> = Some(Told::Left);
    const CLICKED: Option<Told> = Some(Told::Clicked);
    const MOVED: Option<Told> = Some(Told::Moved);
    /// On the left side, halfway down.
    const SIDE: [i32; 2] = [5, 450];

    /// What the pump is told, for comparing.
    #[derive(Debug, PartialEq, Eq)]
    enum Told {
        Entered,
        Left,
        Clicked,
        Retry(u64),
        Tapped,
        /// The bar's preview moved or ended.
        Moved,
        Dropped {
            from: Position,
            position: DockPosition,
            stamp: u64,
        },
    }

    fn told(event: Option<NativeEvent>) -> Option<Told> {
        event.map(|event| match event {
            NativeEvent::Pointer(PeekEvent::HoverEntered) => Told::Entered,
            NativeEvent::Pointer(PeekEvent::HoverLeft) => Told::Left,
            NativeEvent::Pointer(PeekEvent::BarTapped) => Told::Tapped,
            NativeEvent::PeekClicked => Told::Clicked,
            NativeEvent::Picked(Pick::Retry(id)) => Told::Retry(id),
            NativeEvent::BarReleased {
                from,
                position,
                stamp,
            } => Told::Dropped {
                from,
                position,
                stamp,
            },
            _ => panic!("only hover, clicks and drops are told"),
        })
    }

    fn heard(heard: Option<Heard>) -> Option<Told> {
        match heard? {
            Heard::Told(event) => told(Some(event)),
            Heard::Moved => Some(Told::Moved),
            Heard::Dropped {
                from,
                position,
                stamp,
            } => Some(Told::Dropped {
                from,
                position,
                stamp,
            }),
        }
    }

    impl Pointer {
        fn at(&mut self, contact: Contact, holds_peek: fn() -> bool) -> Option<Told> {
            heard(self.on(contact, holds_peek))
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

    /// The top-centre bar let go where it stays, under `stamp`.
    fn dropped(stamp: u64) -> Told {
        Told::Dropped {
            from: Position::TopCenter,
            position: DockPosition::TopCenter,
            stamp,
        }
    }

    /// The pump replays the drop the pointer waits on.
    fn replayed(pointer: &mut Pointer) {
        let stamp = pointer
            .drag
            .awaiting_replay()
            .expect("a drop awaits replay");
        assert!(pointer.drag.settle(stamp));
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
        assert_eq!(
            open.at(Contact::Up([700, 40]), AWAY),
            Some(dropped(1)),
            "past a tap, the bar drags"
        );
        replayed(&mut open);
        open.at(Contact::Down(CORRIDOR), AWAY);
        assert_eq!(
            open.at(Contact::Up([707, 40]), AWAY),
            Some(dropped(2)),
            "released past a tap"
        );
        replayed(&mut open);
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
            Some(dropped(2)),
            "12 px is not"
        );
        replayed(&mut open);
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
    fn a_bar_dragged_past_six_logical_pixels_previews_and_drops_where_it_is_let_go() {
        let mut rest = pointer(Visibility::Rest);
        assert_eq!(rest.at(Contact::Moved(BAND), AWAY), ENTERED);
        assert_eq!(rest.at(Contact::Down(BAND), AWAY), None);
        assert_eq!(rest.at(Contact::Dragged([705, 10]), AWAY), None, "a tap");
        assert_eq!(rest.drag.preview(), None);
        assert_eq!(rest.at(Contact::Dragged([706, 10]), AWAY), MOVED);
        assert_eq!(
            rest.drag.preview(),
            Some(Position::Along {
                edge: DockEdge::Top,
                permille: 489
            })
        );
        assert_eq!(rest.at(Contact::Dragged(SIDE), AWAY), MOVED);
        assert_eq!(rest.at(Contact::Moved(BESIDE), AWAY), None, "a panel left");
        assert_eq!(rest.at(Contact::Left, AWAY), None);
        let dropped = Some(Told::Dropped {
            from: Position::TopCenter,
            position: DockPosition::MiddleLeft,
            stamp: 1,
        });
        assert_eq!(rest.at(Contact::Up(SIDE), AWAY), dropped);
        assert_eq!(rest.at(Contact::Down(BAND), AWAY), None);
        assert_eq!(rest.drag.held_stamp(), None, "no press before the replay");
        assert_eq!(rest.at(Contact::Moved(BESIDE), AWAY), None, "nor hover");
        assert!(!rest.drag.settle(2), "another drop's replay");
        assert!(rest.drag.settle(1));
        assert_eq!(rest.drag.preview(), None);
        assert_eq!(rest.at(Contact::Moved(BESIDE), AWAY), LEFT);
    }

    #[test]
    fn another_button_or_an_unseen_release_cancels_the_drag_and_its_tap() {
        let mut open = pointer(Visibility::Open);
        open.at(Contact::Down(CORRIDOR), AWAY);
        assert_eq!(open.at(Contact::Other, AWAY), None, "nothing previewed");
        assert_eq!(open.drag.held_stamp(), None);
        assert_eq!(open.at(Contact::Up(CORRIDOR), AWAY), None, "no click");
        open.at(Contact::Down(CORRIDOR), AWAY);
        open.at(Contact::Dragged(SIDE), AWAY);
        assert_eq!(open.at(Contact::Other, AWAY), MOVED);
        assert_eq!(open.drag.preview(), None);
        assert_eq!(open.at(Contact::Up(SIDE), AWAY), None, "nothing dropped");
        open.at(Contact::Down(CORRIDOR), AWAY);
        open.at(Contact::Dragged(SIDE), AWAY);
        assert_eq!(
            open.at(Contact::Down(BAND), AWAY),
            MOVED,
            "an unseen release"
        );
        assert_eq!((open.drag.held_stamp(), open.drag.preview()), (None, None));
        open.at(Contact::Down(CARD), AWAY);
        assert_eq!(open.at(Contact::Other, AWAY), None);
        assert_eq!(open.at(Contact::Up(CARD), AWAY), None, "nor a card click");
    }

    #[test]
    fn its_own_preview_keeps_the_drag_and_forgets_the_hover_and_no_dock_ends_it() {
        let mut rest = Pointer::default();
        assert_eq!(rest.to(Some(placed(Visibility::Rest)), Some(BAND)), ENTERED);
        rest.at(Contact::Down(BAND), AWAY);
        rest.at(Contact::Dragged(SIDE), AWAY);
        let previewing = DockGeometry {
            preview: rest.drag.preview(),
            ..placed(Visibility::Rest)
        };
        let [x, y, ..] = owned(&previewing)[0].expect("the previewed band");
        assert_eq!(rest.to(Some(previewing), Some([x, y])), None, "no hover");
        assert_eq!(rest.to(Some(previewing), Some(BESIDE)), None, "no leave");
        assert_eq!(rest.drag.held_stamp(), Some(1));
        assert_eq!(rest.to(None, None), None);
        assert_eq!((rest.drag.held_stamp(), rest.drag.preview()), (None, None));
        assert_eq!(
            rest.to(Some(placed(Visibility::Rest)), Some(BAND)),
            ENTERED,
            "entered again"
        );
    }

    #[test]
    fn a_drop_the_pump_cannot_hear_ends_its_preview_and_one_it_hears_waits() {
        POINTER.with_borrow_mut(|pointer| pointer.to(Some(placed(Visibility::Rest)), None));
        drag(BAND, SIDE);
        let_go(SIDE);
        assert_eq!(preview(), None, "never replayed");
        let (notices, heard) = async_channel::unbounded();
        binding::watch(notices);
        drag(BAND, SIDE);
        let previewed = preview();
        let_go(SIDE);
        assert!(previewed.is_some());
        assert_eq!(preview(), previewed);
        assert_eq!(
            told(heard.try_recv().ok()),
            Some(Told::Dropped {
                from: Position::TopCenter,
                position: DockPosition::MiddleLeft,
                stamp: 2,
            })
        );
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
