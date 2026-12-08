//! The dock's pointer on the Mac, on the UI thread: borderless panels over the rectangles that
//! hold the rows the confirmed dock owns, which take the pointer there and nowhere else, and tell
//! the pump the hover and clicks shell-core's peek rules find in them, and the bar's drag. The rest
//! of the dock passes the pointer through.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Weak;

use kumochi_shell_core::escape;
use kumochi_shell_core::platform::input::{Button, Input, input};
use kumochi_shell_core::presence::drag::Event;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::{Press, Visibility};
use nsh_platform_macos::objc2_foundation::NSPoint;

use super::{binding, dock};
use crate::platform::shell::pointer::{Dragged, PeekPointer};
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
    Drag(Dragged),
}

type EscapeLease = escape::EscapeLease<(), native::Escape, native::EscapeRefused>;
type DragEscape = escape::DragEscape<(), native::Escape, native::EscapeRefused>;

/// The confirmed dock the pointer acts on, the shared rules' press, hover and bar drag, the
/// Retry offer, and plain Esc while the bar is held.
struct Pointer {
    geometry: Option<DockGeometry>,
    rules: PeekPointer,
    retry: Weak<u64>,
    escape: Rc<EscapeLease>,
    held: Option<DragEscape>,
}

impl Default for Pointer {
    fn default() -> Self {
        Self {
            geometry: None,
            rules: PeekPointer::default(),
            retry: Weak::new(),
            escape: EscapeLease::new(native::escape),
            held: None,
        }
    }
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
            self.rules.cancel();
            self.give_back();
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

    /// Acts on `contact`, and gives plain Esc back once the bar isn't held.
    fn on(&mut self, contact: Contact, holds_peek: fn() -> bool) -> Option<Heard> {
        let heard = self.contact(contact, holds_peek);
        self.give_back();
        heard
    }

    /// Acts on `contact`; a drop waiting for its replay ignores the pointer.
    fn contact(&mut self, contact: Contact, holds_peek: fn() -> bool) -> Option<Heard> {
        if self.rules.awaiting_replay().is_some() {
            return None;
        }
        if self.rules.held_stamp().is_some() {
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
                if let (Some(g), Some(_), Some(_)) = (self.geometry, target, start)
                    && self
                        .rules
                        .press_bar(at, g.area, g.scale, input(Input::stamp))
                {
                    // shortcut: a drag whose Esc is refused goes on without it, unlike Windows',
                    // whose drag is a capture that needs the hot key; AppKit's needs none.
                    self.held = self.escape.drag(());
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
                return self.rules.cancel().then_some(Heard::Drag(Dragged::Lost));
            }
        };
        let target = self.target(at);
        self.retain_tap(target, at);
        Some(Heard::Drag(self.rules.dragged(
            event,
            target,
            self.geometry,
        )))
    }

    /// Plain Esc while the bar is held ends its drag and press; whether a preview ended. Esc with
    /// no drag in progress leaves the pointer alone.
    fn interrupt(&mut self) -> bool {
        if self.rules.held_stamp().is_none() {
            return false;
        }
        let moved = self.rules.cancel();
        self.give_back();
        moved
    }

    /// Gives plain Esc back once the bar isn't held.
    fn give_back(&mut self) {
        if self.rules.held_stamp().is_none() {
            self.held = None;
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
        Heard::Drag(Dragged::Still | Dragged::Clicked(None)) => {}
        Heard::Drag(Dragged::Previewed | Dragged::Lost) => dock::moved(),
        Heard::Drag(Dragged::Clicked(Some(click))) => binding::tell(click),
        Heard::Drag(Dragged::Dropped { told, stamp }) => {
            if !binding::try_tell(told) && settle(stamp) {
                dock::moved();
            }
        }
    }
}

/// Where the bar's drag shows the dock, until its release is replayed.
pub(super) fn preview() -> Option<Position> {
    POINTER.with_borrow(|pointer| pointer.rules.preview())
}

/// Ends the bar's drag and any press; whether a preview ended.
pub(super) fn cancel() -> bool {
    POINTER.with_borrow_mut(|pointer| {
        let moved = pointer.rules.cancel();
        pointer.give_back();
        moved
    })
}

/// Plain Esc was pressed: it ends the bar's drag, and the dock shows at its place again.
fn escape_pressed() {
    if POINTER.with_borrow_mut(Pointer::interrupt) {
        dock::moved();
    }
}

/// Ends the preview of the release `stamp`; whether it did.
pub(super) fn settle(stamp: u64) -> bool {
    POINTER.with_borrow(|pointer| pointer.rules.settle(stamp))
}

/// Presses the bar at `from` and drags it to `to`, as the panels would hear it, for the dock's
/// tests.
#[cfg(test)]
pub(super) fn drag(from: [i32; 2], to: [i32; 2]) {
    hear(Contact::Down(from));
    hear(Contact::Dragged(to));
}

/// Presses another button, as the panels would hear it, for the dock's tests.
#[cfg(test)]
pub(super) fn press_other() {
    hear(Contact::Other);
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

    use kumochi_shell_core::platform::macos::escape::on_press;
    pub(super) use kumochi_shell_core::platform::macos::escape::{
        MacEscape as Escape, MacEscapeRefused as EscapeRefused,
    };

    use super::super::dock;
    use super::{Contact, DockGeometry, POINTER, act, escape_pressed, owned, physical};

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

    /// Holds plain Esc for the bar's drag, its presses going to the pointer.
    pub(super) fn escape((): ()) -> Result<Escape, EscapeRefused> {
        let mtm = MainThreadMarker::new().ok_or(EscapeRefused)?;
        on_press(mtm, escape_pressed);
        Escape::register(mtm)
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

/// Without `AppKit` or Carbon: no panels, a pointer where the test puts it, and a plain Esc the
/// test counts and can refuse.
#[cfg(test)]
pub(super) mod native {
    use std::cell::Cell;

    pub(super) use kumochi_shell_core::platform::macos::escape::MacEscapeRefused as EscapeRefused;

    use super::DockGeometry;

    thread_local! {
        pub(in crate::platform::macos) static AT: Cell<Option<[i32; 2]>> = const { Cell::new(None) };
        /// The plain Esc registrations held now.
        pub(super) static ESCAPES: Cell<u32> = const { Cell::new(0) };
        /// Whether the system refuses plain Esc.
        pub(super) static REFUSE: Cell<bool> = const { Cell::new(false) };
    }

    #[derive(Debug)]
    pub(super) struct Escape;

    impl Drop for Escape {
        fn drop(&mut self) {
            ESCAPES.set(ESCAPES.get() - 1);
        }
    }

    pub(super) fn escape((): ()) -> Result<Escape, EscapeRefused> {
        if REFUSE.get() {
            return Err(EscapeRefused);
        }
        ESCAPES.set(ESCAPES.get() + 1);
        Ok(Escape)
    }

    pub(super) fn show(_g: Option<DockGeometry>) -> Option<[i32; 2]> {
        AT.get()
    }
}

#[cfg(test)]
#[path = "pointer_tests.rs"]
mod tests;
