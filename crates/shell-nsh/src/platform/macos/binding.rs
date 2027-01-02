//! The dock window's binding, on the UI thread. `run_app`'s window is an invisible host, and the
//! root's dock window is a window of its own that `NativeShell` moves the root's views into, so the
//! dock mounts an empty marker view and the bind takes the window that view sits in, once, unless
//! it's the host's. That window stays the surface's until its retire or the marker's end, and only
//! while the marker still sits in it; nothing else finds it. The typing panel's marker names the
//! panel's window the same way, never the host's or the dock's, and the pop-out's names its own.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::thread::LocalKey;

use async_channel::Sender;
use kumochi_shell_core::platform::host::HostId;
use kumochi_shell_core::platform::macos::desktop::ShowingWatch;
use kumochi_shell_core::presence::exclusion::machine::Slot;
use kumochi_shell_core::presence::surface::{Failure, Op, Outcome, Receipt, Request, SurfaceId};
use nsh_core::{JsonValue, NodeId, ROOT_ID};
use nsh_platform_macos::objc2::MainThreadMarker;
use nsh_platform_macos::objc2::rc::{Retained, Weak};
use nsh_platform_macos::objc2_app_kit::{
    NSApplication, NSNormalWindowLevel, NSStatusWindowLevel, NSTextView, NSView, NSWindow,
    NSWindowOrderingMode,
};
use nsh_platform_macos::{ComponentContext, Components, NativeComponent, native_view};
use objc2_quartz_core::CATransaction;

use super::{dock, handle};
use crate::platform::capture::{self, Held, Reply};
use crate::platform::popout::visibility::{SAMPLE, SHOWING, Sight};
use crate::platform::shell::NativeEvent;
use crate::platform::{
    DOCK_MARKER, KUMO_MARKER, PANEL_MARKER, PUFF_MARKER, QUIT_MARKER, WINDOW_MARKER,
};

/// One marker's binding: asked once, then holding the window it bound until that surface retires.
#[derive(Debug)]
pub(super) struct Witness<W> {
    used: bool,
    bound: Option<(SurfaceId, W)>,
}

impl<W: Clone + PartialEq> Witness<W> {
    pub(super) const fn new() -> Self {
        Self {
            used: false,
            bound: None,
        }
    }

    /// Binds `surface` to `parent`, the window the marker sits in now. Only the first ask binds,
    /// whatever its answer; a marker in no window, or in the framework's `host`, is refused.
    pub(super) fn bind(
        &mut self,
        surface: SurfaceId,
        parent: Option<W>,
        host: Option<&W>,
    ) -> Outcome {
        if std::mem::replace(&mut self.used, true) {
            return Outcome::Failed(Failure::Refused);
        }
        let Some(parent) = parent.filter(|parent| Some(parent) != host) else {
            return Outcome::Failed(Failure::Refused);
        };
        self.bound = Some((surface, parent));
        Outcome::Done
    }

    /// The window `surface` is bound to, while the marker still sits in it (`parent`).
    pub(super) fn window(&self, surface: SurfaceId, parent: Option<&W>) -> Option<W> {
        let (bound, window) = self.bound.as_ref()?;
        (*bound == surface && parent == Some(window)).then(|| window.clone())
    }

    /// Forgets the binding if `surface` holds it, handing back its window; any other retire changes
    /// nothing.
    pub(super) fn retire(&mut self, surface: SurfaceId) -> Option<W> {
        let (bound, _) = self.bound.as_ref()?;
        if *bound != surface {
            return None;
        }
        self.bound.take().map(|(_, window)| window)
    }

    /// The marker ended: the surface still bound and its window, if any.
    pub(super) fn end(self) -> Option<(SurfaceId, W)> {
        self.bound
    }
}

/// The dock marker's view and its binding, from the marker's making until its owner drops.
struct Life {
    view: Retained<NSView>,
    witness: Witness<Retained<NSWindow>>,
}

struct NamedView {
    view: Retained<NSView>,
    parked: Option<Weak<NSWindow>>,
}

/// Where a naming marker's view is kept, while its first owner lives.
type Named = LocalKey<RefCell<Option<NamedView>>>;

/// The quit question its marker named last: its ticket, the marker's view, and the window the
/// view was first found in. The window outlives the marker, so neither is held.
struct Question {
    ticket: u64,
    view: Weak<NSView>,
    window: Option<Weak<NSWindow>>,
}

impl Question {
    /// Keeps the window the marker sits in, unless that's the host's or the dock's, the first
    /// time it is found there.
    fn find(&mut self, mtm: MainThreadMarker) {
        if self.window.is_none()
            && let Some(view) = self.view.load()
        {
            let host = native_view(mtm, ROOT_ID).and_then(|root| root.window());
            let dock = DOCK.with_borrow(|life| life.as_ref()?.view.window());
            self.window = apart(view.window(), [host.as_ref(), dock.as_ref()])
                .map(|window| Weak::from_retained(&window));
        }
    }
}

thread_local! {
    static DOCK: RefCell<Option<Life>> = const { RefCell::new(None) };
    /// The typing panel's marker view.
    static PANEL: RefCell<Option<NamedView>> = const { RefCell::new(None) };
    /// The pop-out's marker view.
    static POPOUT: RefCell<Option<NamedView>> = const { RefCell::new(None) };
    /// The marker view of Kumo's own window.
    static KUMO: RefCell<Option<NamedView>> = const { RefCell::new(None) };
    /// The marker view of the puffs' sheet.
    static PUFFS: RefCell<Option<NamedView>> = const { RefCell::new(None) };
    static QUESTION: RefCell<Option<Question>> = const { RefCell::new(None) };
    /// Where the bound marker's end is told, once the root has handed it over.
    static NOTICES: OnceCell<Sender<NativeEvent>> = const { OnceCell::new() };
}

/// The capture lease's answer on the Mac. A capture here leaves the whole process out through
/// its content filter, not one window at a time, so a cover changes no window, keeps nothing
/// and puts nothing back: it says only what the slot's marker finds now. `found` is none while
/// the slot has no marker, and else whether that marker sits in its window. A marker without its
/// window fails, never `Read(None)`, which would free its slot and let the lease go on without it.
fn covered(op: capture::Op, found: Option<bool>) -> Reply {
    match (op, found) {
        (capture::Op::Snapshot, None) => Reply::Read(None),
        (capture::Op::Snapshot, Some(true)) => Reply::Read(Some(Held { life: 0 })),
        (capture::Op::Restore, _) | (capture::Op::Exclude, Some(true)) => Reply::Done,
        _ => Reply::Failed,
    }
}

/// What `slot`'s marker finds: none without a marker, and else whether it sits in its window.
fn found(slot: Slot, mtm: MainThreadMarker) -> Option<bool> {
    let (named, window) = match slot {
        Slot::Dock => {
            let host = native_view(mtm, ROOT_ID).and_then(|root| root.window());
            return DOCK.with_borrow(|life| {
                let window = life.as_ref()?.view.window();
                Some(apart(window, [host.as_ref()]).is_some())
            });
        }
        Slot::Text => (&PANEL, panel(mtm)),
        Slot::Threads => (&POPOUT, popout(mtm)),
        Slot::Kumo => (&KUMO, kumo(mtm)),
        Slot::Proxy | Slot::Status | Slot::Settings | Slot::Drawing | Slot::Onboarding => {
            return None;
        }
    };
    named
        .with_borrow(Option::is_some)
        .then_some(window.is_some())
}

/// Registers the dock's marker, the quit question's and the naming ones with the app's native
/// components.
pub(super) fn register(components: &Components, mtm: MainThreadMarker) {
    components.register(DOCK_MARKER, Rc::new(move |_| Box::new(Marker::new(mtm))));
    components.register(
        QUIT_MARKER,
        Rc::new(move |_| Box::new(QuitMarker(marker_view(mtm), mtm))),
    );
    for (name, named) in [
        (PANEL_MARKER, &PANEL),
        (WINDOW_MARKER, &POPOUT),
        (KUMO_MARKER, &KUMO),
        (PUFF_MARKER, &PUFFS),
    ] {
        components.register(
            name,
            Rc::new(move |context| {
                Box::new(NamingMarker::new(
                    mtm,
                    named,
                    (name == WINDOW_MARKER).then_some(context),
                ))
            }),
        );
    }
}

/// Whether the quit question `ticket`'s own window is gone or hidden. No named question, another
/// ticket's, or one whose window was never found proves nothing.
pub(super) fn quit_hidden(ticket: u64) -> bool {
    QUESTION.with_borrow_mut(|question| {
        let Some(question) = question.as_mut().filter(|named| named.ticket == ticket) else {
            return false;
        };
        if let Some(mtm) = MainThreadMarker::new() {
            question.find(mtm);
        }
        question.window.as_ref().is_some_and(|window| {
            window
                .load()
                .is_none_or(|window| hidden(window.isVisible(), window.isMiniaturized()))
        })
    })
}

/// The typing panel's window: the one its marker sits in, unless that's the host's or the dock's.
pub(super) fn panel(mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
    let window = named_view(&PANEL).and_then(|view| view.window());
    let host = native_view(mtm, ROOT_ID).and_then(|root| root.window());
    let dock = DOCK.with_borrow(|life| life.as_ref()?.view.window());
    apart(window, [host.as_ref(), dock.as_ref()])
}

/// The window `named`'s marker sits in, unless that's the host's or the dock's.
fn own(named: &'static Named, mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
    let window = named_view(named).and_then(|view| view.window());
    let host = native_view(mtm, ROOT_ID).and_then(|root| root.window());
    let dock = DOCK.with_borrow(|life| life.as_ref()?.view.window());
    apart(window, [host.as_ref(), dock.as_ref()])
}

pub(super) fn kumo(mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
    own(&KUMO, mtm)
}

/// Moves Kumo's own window to `frame`, and says whether it is there now.
pub(super) fn place_kumo(frame: [i32; 4], scale: f32) -> bool {
    moved(&KUMO, frame, scale).is_some()
}

/// Moves the puffs' sheet to `frame`, directly behind Kumo's own window while that is there.
pub(super) fn place_puffs(frame: [i32; 4], scale: f32) -> bool {
    let (Some(mtm), Some(sheet)) = (MainThreadMarker::new(), moved(&PUFFS, frame, scale)) else {
        return false;
    };
    kumo(mtm).is_none_or(|kumo| {
        handle::unless_hidden(|| {
            sheet.orderWindow_relativeTo(NSWindowOrderingMode::Below, kumo.windowNumber());
        })
    })
}

/// The window `named`'s marker sits in, once moved to `frame`.
fn moved(named: &'static Named, frame: [i32; 4], scale: f32) -> Option<Retained<NSWindow>> {
    let mtm = MainThreadMarker::new()?;
    let frame = dock::primary(mtm).and_then(|primary| dock::frame(frame, scale, primary));
    let (window, frame) = (own(named, mtm)?, frame?);
    window.setFrame_display(frame, false);
    // AppKit rounds a window's corner to a whole point.
    let at = window.frame().origin;
    ((at.x - frame.origin.x).abs() < 1.0 && (at.y - frame.origin.y).abs() < 1.0).then_some(window)
}

/// Shows Kumo's own window directly above `host`'s, or on the dock's level above every window;
/// none when it can't go there.
pub(super) fn stand_kumo(host: Option<HostId>) -> Option<()> {
    let window = kumo(MainThreadMarker::new()?)?;
    let Some(host) = host else {
        let raised = handle::unless_hidden(|| {
            window.setLevel(NSStatusWindowLevel);
            window.orderFrontRegardless();
            // Sent now: the next order goes by how the system's list has him standing.
            CATransaction::flush();
        });
        return raised.then_some(());
    };
    // On any other level he would show over every window.
    window.setLevel(NSNormalWindowLevel);
    let own = usize::try_from(window.windowNumber()).ok()?;
    handle::stand(own, host).then_some(())
}

pub(super) fn hide_kumo() {
    if let Some(window) = MainThreadMarker::new().and_then(kumo) {
        window.orderOut(None);
    }
    handle::retire();
}

/// The text view of the multi-line input `node` mounts in `window`. Single-line,
/// secure and sensitive fields edit in other classes, so they're never returned.
pub(super) fn area_editor(
    mtm: MainThreadMarker,
    node: NodeId,
    window: &NSWindow,
) -> Option<Retained<NSTextView>> {
    let mut views = vec![native_view(mtm, node)?];
    while let Some(view) = views.pop() {
        if view.class().name().to_bytes() == b"NshTextView" {
            return view
                .downcast::<NSTextView>()
                .ok()
                .filter(|editor| editor.window().as_deref() == Some(window));
        }
        views.extend(view.subviews().iter());
    }
    None
}

fn named_view(named: &'static Named) -> Option<Retained<NSView>> {
    named.with_borrow(|held| Some(held.as_ref()?.view.clone()))
}

pub(super) fn popout(mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
    own(&POPOUT, mtm)
}

/// How `window` reads now.
pub(super) fn sight(window: &NSWindow, mtm: MainThreadMarker) -> Sight {
    let app = NSApplication::sharedApplication(mtm);
    if window.isMiniaturized() {
        Sight::Minimized
    } else if app.isHidden() || !window.isVisible() {
        Sight::Hidden
    } else if app.isActive() && window.isKeyWindow() {
        Sight::Focused
    } else {
        Sight::Visible
    }
}

/// The hide readback can exclude the framework host while the Run's surface is current.
pub(super) fn popout_hidden(mtm: MainThreadMarker) -> bool {
    let Some(view) = named_view(&POPOUT) else {
        return false;
    };
    let Some(host) = native_view(mtm, ROOT_ID).and_then(|root| root.window()) else {
        return false;
    };
    let dock = DOCK.with_borrow(|life| Some(life.as_ref()?.view.clone()));
    let dock = dock.and_then(|view| view.window());
    let panel = named_view(&PANEL).and_then(|view| view.window());
    let Some(window) = apart(view.window(), [Some(&host), dock.as_ref(), panel.as_ref()]) else {
        return false;
    };
    if !hidden(window.isVisible(), window.isMiniaturized())
        || !view
            .window()
            .is_some_and(|current| std::ptr::eq(&raw const *current, &raw const *window))
    {
        return false;
    }
    let parked = Weak::from_retained(&window);
    POPOUT.with_borrow_mut(|held| {
        let Some(held) = held
            .as_mut()
            .filter(|held| std::ptr::eq(&raw const *held.view, &raw const *view))
        else {
            return false;
        };
        held.parked = Some(parked);
        true
    })
}

/// Whether a window that is `visible` or `minimized` is hidden: only one that is neither, since
/// `AppKit` calls a minimized window not visible.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the native visibility readback"
)]
pub(super) fn hidden(visible: bool, minimized: bool) -> bool {
    !visible && !minimized
}

/// `window`, unless it's one of `others`.
fn apart<W: PartialEq, const N: usize>(window: Option<W>, others: [Option<&W>; N]) -> Option<W> {
    window.filter(|window| !others.contains(&Some(window)))
}

/// Applies `request` on the UI thread and answers it, once.
pub(super) fn answer(request: Request, mtm: MainThreadMarker) -> Receipt {
    let outcome = match request.op {
        Op::Bind => bind(request.surface, mtm),
        Op::Place(position) => match window(request.surface) {
            Some(window) => dock::place(&window, request.surface, position, mtm),
            None => Outcome::Failed(Failure::Gone),
        },
        Op::Hide => match window(request.surface) {
            Some(window) => dock::hide(&window),
            None => Outcome::Failed(Failure::Gone),
        },
        Op::Retire => {
            retire(request.surface);
            Outcome::Done
        }
    };
    request.answer(outcome)
}

/// Keeps where the bound marker's end is told; the root's one call is queued before its bind.
pub(super) fn watch(notices: Sender<NativeEvent>) {
    NOTICES.with(|cell| cell.set(notices)).ok();
}

/// Where [`tell`] goes, for another thread.
pub(super) fn natives() -> Option<Sender<NativeEvent>> {
    NOTICES
        .try_with(|notices| notices.get().cloned())
        .ok()
        .flatten()
}

/// Tells the pump `event`, once the root handed over where. A local already torn down, as the
/// thread ends, means nobody is left to tell.
pub(super) fn tell(event: NativeEvent) {
    try_tell(event);
}

/// Tells the pump `event`; whether it was sent.
pub(super) fn try_tell(event: NativeEvent) -> bool {
    NOTICES
        .try_with(|notices| {
            notices
                .get()
                .is_some_and(|route| route.try_send(event).is_ok())
        })
        .unwrap_or(false)
}

/// Binds `surface` to the window the marker sits in now, never the framework's host; a missing
/// marker is gone.
fn bind(surface: SurfaceId, mtm: MainThreadMarker) -> Outcome {
    let host = native_view(mtm, ROOT_ID).and_then(|root| root.window());
    DOCK.with_borrow_mut(|life| match life {
        Some(life) => {
            let parent = life.view.window();
            life.witness.bind(surface, parent, host.as_ref())
        }
        None => Outcome::Failed(Failure::Gone),
    })
}

/// The window `surface` is bound to, while the marker sits in it.
pub(super) fn window(surface: SurfaceId) -> Option<Retained<NSWindow>> {
    DOCK.with_borrow(|life| {
        let life = life.as_ref()?;
        life.witness.window(surface, life.view.window().as_ref())
    })
}

/// Forgets the binding if `surface` holds it, and hides the dock it placed.
fn retire(surface: SurfaceId) {
    let window = DOCK.with_borrow_mut(|life| life.as_mut()?.witness.retire(surface));
    if let Some(window) = window {
        dock::retire(&window);
    }
}

#[expect(
    unsafe_code,
    reason = "the marker view's own class and its initializer"
)]
mod view {
    use nsh_platform_macos::objc2::rc::Retained;
    use nsh_platform_macos::objc2::runtime::NSObject;
    use nsh_platform_macos::objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use nsh_platform_macos::objc2_app_kit::{NSResponder, NSView, NSWindowAnimationBehavior};
    use nsh_platform_macos::objc2_foundation::NSObjectProtocol;

    define_class!(
        /// A marker's empty view. Kumochi draws the coming and going of the window it joins,
        /// so AppKit's own animation of that window is off: while both ran, the window server
        /// held the app's layer commits back, 65 to 100 ms at a time on a 120 Hz display.
        // SAFETY: NSView's real ancestry and AppKit's signature.
        #[unsafe(super(NSView, NSResponder, NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "KumochiMarkerView"]
        struct MarkerView;

        // SAFETY: an NSView subclass meets NSObjectProtocol through NSObject.
        unsafe impl NSObjectProtocol for MarkerView {}

        impl MarkerView {
            #[unsafe(method(viewDidMoveToWindow))]
            fn joined(&self) {
                if let Some(window) = self.window() {
                    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
                }
            }
        }
    );

    pub(super) fn marker_view(mtm: MainThreadMarker) -> Retained<NSView> {
        // SAFETY: initializes the allocated NSView subclass.
        let view: Retained<MarkerView> = unsafe { msg_send![MarkerView::alloc(mtm), init] };
        Retained::into_super(view)
    }
}
use view::marker_view;

/// The dock's marker: an empty view with nothing to draw. Only the first marker while one's owner
/// lives can bind.
struct Marker {
    view: Retained<NSView>,
    owner: bool,
}

impl Marker {
    fn new(mtm: MainThreadMarker) -> Self {
        let view = marker_view(mtm);
        let owner = DOCK.with_borrow_mut(|life| {
            life.is_none().then(|| {
                *life = Some(Life {
                    view: view.clone(),
                    witness: Witness::new(),
                });
            })
        });
        Self {
            view,
            owner: owner.is_some(),
        }
    }
}

impl NativeComponent for Marker {
    fn view(&self) -> Retained<NSView> {
        self.view.clone()
    }

    fn set_prop(&mut self, _name: &str, _value: Option<&JsonValue>) {}
}

impl Drop for Marker {
    /// The owner's end frees the place and, while a surface is bound, retires it and tells the pump.
    fn drop(&mut self) {
        if !self.owner {
            return;
        }
        let Some(life) = DOCK.try_with(RefCell::take).ok().flatten() else {
            return;
        };
        if let Some((surface, window)) = life.witness.end() {
            dock::retire(&window);
            tell(NativeEvent::Destroyed(surface));
        }
    }
}

/// The typing panel's, the pop-out's or Kumo's marker: an empty view that names the window it sits in.
/// Only the first marker of its kind while one's owner lives counts.
struct NamingMarker {
    view: Retained<NSView>,
    named: &'static Named,
    owner: bool,
    context: Option<ComponentContext>,
    /// Tells the pop-out's content whether the system says any of its window shows.
    _showing: Option<ShowingWatch>,
}

impl NamingMarker {
    fn new(
        mtm: MainThreadMarker,
        named: &'static Named,
        context: Option<ComponentContext>,
    ) -> Self {
        let view = marker_view(mtm);
        let owner = named.with_borrow_mut(|held| {
            held.is_none().then(|| {
                *held = Some(NamedView {
                    view: view.clone(),
                    parked: None,
                });
            })
        });
        let showing = context.clone().map(|context| {
            let view = view.clone();
            let tell = move |number, showing: bool| {
                if view
                    .window()
                    .is_some_and(|own| own.windowNumber() == number)
                {
                    context.emit(SHOWING, showing.into());
                }
            };
            ShowingWatch::new(tell, mtm)
        });
        Self {
            view,
            named,
            owner: owner.is_some(),
            context,
            _showing: showing,
        }
    }

    fn parked(&self) -> Option<Retained<NSWindow>> {
        let parked = POPOUT.with_borrow(|held| {
            let held = held.as_ref()?;
            std::ptr::eq(&raw const *held.view, &raw const *self.view)
                .then(|| held.parked.clone())
                .flatten()
        })?;
        let window = parked.load()?;
        self.view
            .window()
            .is_some_and(|parent| std::ptr::eq(&raw const *parent, &raw const *window))
            .then_some(window)
    }

    fn popout_sight(&self, mtm: MainThreadMarker) -> Option<Sight> {
        let window = self.parked()?;
        let sight = sight(&window, mtm);
        self.parked()
            .is_some_and(|current| std::ptr::eq(&raw const *current, &raw const *window))
            .then_some(sight)
    }
}

impl NativeComponent for NamingMarker {
    fn view(&self) -> Retained<NSView> {
        self.view.clone()
    }

    /// Windows' `ADOPTED` pin has no Mac step: the window holds its marker from the start.
    fn set_prop(&mut self, _name: &str, _value: Option<&JsonValue>) {}

    fn command(&mut self, name: &str, args: &JsonValue) {
        if self.owner
            && name == SAMPLE
            && let Some(context) = &self.context
            && let Some(serial) = args.as_u64()
            && let Some(sight) = MainThreadMarker::new().and_then(|mtm| self.popout_sight(mtm))
        {
            context.emit(SAMPLE, sight.reply(serial));
        }
    }
}

impl Drop for NamingMarker {
    fn drop(&mut self) {
        if self.owner {
            self.named.try_with(RefCell::take).ok();
            // Nothing takes a press for a Kumo whose window nobody finds any more.
            if handle::seat().is_some()
                && MainThreadMarker::new().is_some_and(|mtm| kumo(mtm).is_none())
            {
                handle::retire();
            }
        }
    }
}

/// The quit question's marker: an empty view that names the window it sits in as its ticket's.
struct QuitMarker(Retained<NSView>, MainThreadMarker);

impl NativeComponent for QuitMarker {
    fn view(&self) -> Retained<NSView> {
        self.0.clone()
    }

    /// The question sends its ticket once its window has a state.
    fn set_prop(&mut self, _name: &str, value: Option<&JsonValue>) {
        if let Some(ticket) = value.and_then(JsonValue::as_u64) {
            let mut question = Question {
                ticket,
                view: Weak::from_retained(&self.0),
                window: None,
            };
            question.find(self.1);
            QUESTION.set(Some(question));
        }
    }
}

impl crate::platform::Surfaces for super::Mac {
    fn watch(route: Sender<NativeEvent>) {
        watch(route);
    }

    fn answer(request: Request, _node: Option<nsh_core::NodeId>) -> Option<Receipt> {
        Some(match MainThreadMarker::new() {
            Some(mtm) => answer(request, mtm),
            None => request.answer(Outcome::Failed(Failure::Refused)),
        })
    }

    /// Off the UI thread no marker can be read, so the ask fails.
    fn exclude(slot: Slot, op: capture::Op, _held: Option<Held>) -> Reply {
        match MainThreadMarker::new() {
            Some(mtm) => covered(op, found(slot, mtm)),
            None => Reply::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Surfaces as _;
    use crate::platform::capture::Op as Ask;

    /// Mutations: answer `Read(None)` for a marker without its window; cover a slot whose marker
    /// finds no window.
    #[test]
    fn a_cover_answers_only_for_a_window_its_slots_marker_finds() {
        assert_eq!(covered(Ask::Snapshot, None), Reply::Read(None), "no marker");
        assert_eq!(
            covered(Ask::Snapshot, Some(false)),
            Reply::Failed,
            "a marker without its window keeps its slot"
        );
        assert!(matches!(
            covered(Ask::Snapshot, Some(true)),
            Reply::Read(Some(_))
        ));
        assert_eq!(covered(Ask::Exclude, Some(true)), Reply::Done);
        for found in [None, Some(false), Some(true)] {
            if found != Some(true) {
                assert_eq!(covered(Ask::Exclude, found), Reply::Failed, "{found:?}");
            }
            // Nothing was changed, so a restore owes nothing, even for a window that is gone.
            assert_eq!(covered(Ask::Restore, found), Reply::Done, "{found:?}");
        }
    }

    #[test]
    fn an_ask_off_the_ui_thread_fails() {
        for op in [Ask::Snapshot, Ask::Exclude, Ask::Restore] {
            assert_eq!(
                super::super::Mac::exclude(Slot::Dock, op, None),
                Reply::Failed
            );
        }
    }

    /// Mutations: answer for another ticket's window; take a window never found as gone.
    #[test]
    fn a_quit_question_is_hidden_only_by_its_own_tickets_window() {
        use crate::platform::Panels as _;

        let named = |window| {
            QUESTION.set(Some(Question {
                ticket: 7,
                view: Weak::default(),
                window,
            }));
        };
        assert!(!super::super::Mac::quit_hidden(7), "no question was named");
        named(None);
        assert!(
            !super::super::Mac::quit_hidden(7),
            "a window never found proves nothing"
        );
        named(Some(Weak::default()));
        assert!(super::super::Mac::quit_hidden(7), "its window is gone");
        assert!(
            !super::super::Mac::quit_hidden(8),
            "it says nothing about a later question"
        );
    }

    const ONE: SurfaceId = SurfaceId {
        slot: Slot::Dock,
        life: 1,
    };
    const TWO: SurfaceId = SurfaceId {
        slot: Slot::Dock,
        life: 2,
    };

    #[test]
    fn the_panel_is_the_markers_window_unless_its_the_hosts_or_the_docks() {
        assert_eq!(apart(Some(3), [Some(&1), Some(&2)]), Some(3));
        assert_eq!(apart(Some(3), [None, None]), Some(3));
        assert_eq!(apart(Some(1), [Some(&1), Some(&2)]), None);
        assert_eq!(apart(Some(2), [Some(&1), Some(&2)]), None);
        assert_eq!(apart(None, [Some(&1), Some(&2)]), None);
    }

    #[test]
    fn the_popout_is_its_markers_window_unless_its_the_hosts_the_docks_or_the_panels() {
        let others = [Some(&1), Some(&2), Some(&3)];
        assert_eq!(apart(Some(4), others), Some(4));
        assert_eq!(apart(Some(4), [None, None, None]), Some(4));
        for taken in [1, 2, 3] {
            assert_eq!(apart(Some(taken), others), None);
        }
        assert_eq!(apart(None, others), None);
    }

    fn bound() -> Witness<u32> {
        let mut witness = Witness::new();
        assert_eq!(witness.bind(ONE, Some(7), None), Outcome::Done);
        witness
    }

    #[test]
    fn a_bind_keeps_the_markers_window_only_while_the_marker_sits_in_it() {
        let witness = bound();
        assert_eq!(witness.window(ONE, Some(&7)), Some(7));
        assert_eq!(witness.window(ONE, Some(&8)), None);
        assert_eq!(witness.window(ONE, None), None);
        assert_eq!(witness.window(TWO, Some(&7)), None);
    }

    #[test]
    fn only_the_first_bind_binds_even_after_a_refusal() {
        let mut witness = Witness::new();
        assert_eq!(
            witness.bind(ONE, None, None),
            Outcome::Failed(Failure::Refused)
        );
        assert_eq!(
            witness.bind(ONE, Some(7), None),
            Outcome::Failed(Failure::Refused)
        );
        assert_eq!(witness.end(), None);
        let mut witness = bound();
        assert_eq!(
            witness.bind(TWO, Some(8), None),
            Outcome::Failed(Failure::Refused)
        );
        assert_eq!(witness.window(ONE, Some(&7)), Some(7));
    }

    #[test]
    fn only_its_own_retire_forgets_the_binding_and_hands_back_its_window() {
        let mut witness = bound();
        assert_eq!(witness.retire(TWO), None);
        assert_eq!(witness.window(ONE, Some(&7)), Some(7));
        assert_eq!(witness.retire(ONE), Some(7));
        assert_eq!(witness.window(ONE, Some(&7)), None);
        assert_eq!(witness.retire(ONE), None);
        assert_eq!(
            witness.bind(ONE, Some(7), None),
            Outcome::Failed(Failure::Refused)
        );
    }

    #[test]
    fn the_hosts_window_is_refused_and_uses_the_bind_up() {
        let mut witness = Witness::new();
        assert_eq!(
            witness.bind(ONE, Some(7), Some(&7)),
            Outcome::Failed(Failure::Refused)
        );
        assert_eq!(
            witness.bind(ONE, Some(8), Some(&7)),
            Outcome::Failed(Failure::Refused)
        );
        assert_eq!(witness.end(), None);
        let mut witness = Witness::new();
        assert_eq!(witness.bind(ONE, Some(8), Some(&7)), Outcome::Done);
        assert_eq!(witness.window(ONE, Some(&8)), Some(8));
    }

    #[test]
    fn only_a_bound_markers_end_hands_back_its_surface_and_window() {
        assert_eq!(bound().end(), Some((ONE, 7)));
        let mut retired = bound();
        assert_eq!(retired.retire(ONE), Some(7));
        assert_eq!(retired.end(), None);
        assert_eq!(Witness::<u32>::new().end(), None);
    }
}
