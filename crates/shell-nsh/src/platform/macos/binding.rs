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
use crate::platform::popout::visibility::{SAMPLE, Sight};
use crate::platform::shell::NativeEvent;
use crate::platform::{DOCK_MARKER, KUMO_MARKER, PANEL_MARKER, PUFF_MARKER, WINDOW_MARKER};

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
    /// Where the bound marker's end is told, once the root has handed it over.
    static NOTICES: OnceCell<Sender<NativeEvent>> = const { OnceCell::new() };
}

/// Registers the dock's marker and the naming ones with the app's native components.
pub(super) fn register(components: &Components, mtm: MainThreadMarker) {
    components.register(DOCK_MARKER, Rc::new(move |_| Box::new(Marker::new(mtm))));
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

/// Whether the pop-out is on screen, or would be if Kumochi weren't hidden, and whether it is
/// minimized.
pub(super) fn popout_seen(mtm: MainThreadMarker) -> Option<(bool, bool)> {
    let window = own(&POPOUT, mtm)?;
    let app_hidden = NSApplication::sharedApplication(mtm).isHidden();
    Some((window.isVisible() || app_hidden, window.isMiniaturized()))
}

/// Takes the keyboard for the pop-out from the app in front, out of the Dock if it is minimized.
pub(super) fn bring_popout(mtm: MainThreadMarker) {
    if let Some(window) = own(&POPOUT, mtm) {
        #[expect(
            deprecated,
            reason = "macOS can turn down a plain activate() from an app that isn't in front"
        )]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        window.makeKeyAndOrderFront(None);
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

/// The dock's marker: an empty view with nothing to draw. Only the first marker while one's owner
/// lives can bind.
struct Marker {
    view: Retained<NSView>,
    owner: bool,
}

impl Marker {
    fn new(mtm: MainThreadMarker) -> Self {
        let view = NSView::new(mtm);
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
}

impl NamingMarker {
    fn new(
        mtm: MainThreadMarker,
        named: &'static Named,
        context: Option<ComponentContext>,
    ) -> Self {
        let view = NSView::new(mtm);
        let owner = named.with_borrow_mut(|held| {
            held.is_none().then(|| {
                *held = Some(NamedView {
                    view: view.clone(),
                    parked: None,
                });
            })
        });
        Self {
            view,
            named,
            owner: owner.is_some(),
            context,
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
        let app = NSApplication::sharedApplication(mtm);
        let sight = if window.isMiniaturized() {
            Sight::Minimized
        } else if app.isHidden() || !window.isVisible() {
            Sight::Hidden
        } else if app.isActive() && window.isKeyWindow() {
            Sight::Focused
        } else {
            Sight::Visible
        };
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

    /// Never `Read(None)`, which would free an unattached slot and let the lease go on with
    /// nothing excluded.
    fn exclude(
        _slot: kumochi_shell_core::presence::exclusion::machine::Slot,
        _op: crate::platform::capture::Op,
        _held: Option<crate::platform::capture::Held>,
    ) -> crate::platform::capture::Reply {
        crate::platform::capture::Reply::Failed
    }
}

#[cfg(test)]
mod tests {
    use kumochi_shell_core::presence::exclusion::machine::Slot;

    use super::*;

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
