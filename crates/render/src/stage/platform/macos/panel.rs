//! The host's panel on main (docs/development/render.md): a clear, click-through panel over the
//! primary display that hosts the stage's `CAMetalLayer` under a plain root layer, ordered by
//! window numbers. The layer's delegate is [`NoWindow`], so wgpu's occlusion probe on the stage
//! thread messages no view or window; the panel's occlusion notes reach the stage through its
//! lane instead.

use std::{
    ptr::{self, NonNull},
    sync::{Arc, OnceLock},
};

use block2::RcBlock;
use kumochi_protocol::geometry::WindowRef;
use objc2::{
    AnyThread as _, MainThreadMarker, MainThreadOnly as _, Message, define_class, msg_send,
    rc::{self, Retained, autoreleasepool},
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSApplication, NSApplicationDidChangeScreenParametersNotification, NSBackingStoreType, NSColor,
    NSEvent, NSEventModifierFlags, NSEventType, NSPanel, NSStatusWindowLevel, NSView, NSWindow,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior,
    NSWindowDidChangeOcclusionStateNotification, NSWindowLevel, NSWindowNumberListOptions,
    NSWindowOcclusionState, NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNotificationName, NSPoint, NSRect, NSSize,
};
use objc2_metal::MTLPixelFormat;
use objc2_quartz_core::{CALayer, CALayerDelegate, CAMetalLayer, CATransaction};

use super::hosts::{Lane, Opener, Panel};
use crate::stage::{Opened, Stack};

#[cfg(test)]
mod tests;

define_class!(
    /// A layer delegate whose `window` is nil, and which answers no optional
    /// `CALayerDelegate` method, so Core Animation asks it nothing.
    // SAFETY: NSObject's real ancestry; the class adds one method with the signature wgpu-hal
    // sends, and keeps no state.
    #[unsafe(super(NSObject))]
    #[name = "StageNoWindow"]
    pub(super) struct NoWindow;

    // SAFETY: an NSObject subclass meets NSObjectProtocol through NSObject.
    unsafe impl NSObjectProtocol for NoWindow {}

    // SAFETY: every method of the protocol is optional, and none is implemented.
    unsafe impl CALayerDelegate for NoWindow {}

    impl NoWindow {
        #[unsafe(method(window))]
        fn window(&self) -> *mut AnyObject {
            ptr::null_mut()
        }
    }
);

impl NoWindow {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        // SAFETY: NSObject's init, on an object of this class that `alloc` just made.
        unsafe { msg_send![super(this), init] }
    }
}

// SAFETY: `NoWindow` has no ivars and its one method answers nil, so any thread may hold it,
// share it or send it its message.
unsafe impl Send for NoWindow {}
// SAFETY: as above.
unsafe impl Sync for NoWindow {}

/// The process's one `NoWindow`, made once and never let go: a layer holds its delegate weakly,
/// so a delegate that could go would read back nil.
static NO_WINDOW: OnceLock<Retained<NoWindow>> = OnceLock::new();

/// The immortal `NoWindow`.
pub(super) fn no_window() -> &'static NoWindow {
    NO_WINDOW.get_or_init(NoWindow::new)
}

/// Whether a delegate read back from a layer is the immortal `NoWindow`.
pub(super) fn is_no_window(read: Option<&AnyObject>) -> bool {
    let one: &AnyObject = no_window().as_ref();
    read.is_some_and(|read| ptr::eq(read, one))
}

/// Makes `NoWindow` `layer`'s delegate, then whether it reads back as that.
pub(super) fn adopt(layer: &CALayer) -> bool {
    layer.setDelegate(Some(ProtocolObject::from_ref(no_window())));
    let read = layer.delegate();
    is_no_window(read.as_deref().map(AsRef::as_ref))
}

/// Opens an explicit Core Animation transaction with implicit actions off: `NoWindow` gives no
/// action for any key, so Core Animation would otherwise animate each change.
pub(super) fn begin() {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
}

/// Where a host numbered `host` reads in `list`, this Space's windows of every app front to
/// back, against `behind`: `Behind` when the anchor's number comes right before the host's,
/// `Unanchored` when none was asked and the host is listed, else `Wrong`.
pub(super) fn stacked(list: &[isize], host: isize, behind: Option<isize>) -> Stack {
    let Some(at) = list.iter().position(|&number| number == host) else {
        return Stack::Wrong;
    };
    match behind {
        None => Stack::Unanchored,
        Some(anchor) if at.checked_sub(1).and_then(|above| list.get(above)) == Some(&anchor) => {
            Stack::Behind
        }
        Some(_) => Stack::Wrong,
    }
}

/// The panel's frame in points over the main display, `size` pixels at `scale`; none for an
/// empty size or a scale that isn't a positive number, which Core Animation would refuse.
pub(super) fn frame(size: [u32; 2], scale: f32) -> Option<NSRect> {
    if size.contains(&0) || !(scale.is_finite() && scale > 0.0) {
        return None;
    }
    let scale = f64::from(scale);
    let [width, height] = size.map(|side| f64::from(side) / scale);
    Some(NSRect::new(NSPoint::ZERO, NSSize::new(width, height)))
}

/// The level the panel orders in at: its anchor's, so it can go right behind it, or the status
/// level with none.
pub(super) fn level(anchor: Option<NSWindowLevel>) -> NSWindowLevel {
    anchor.unwrap_or(NSStatusWindowLevel)
}

/// Lets go of `held` inside an autorelease pool, so nothing the pool kept outlives it, then
/// whether `weak` proves the object deallocated.
pub(super) fn released<T: Message>(held: Option<Retained<T>>, weak: &rc::Weak<T>) -> bool {
    autoreleasepool(|_| drop(held));
    weak.load().is_none()
}

/// `AppKit` can retain a closed window through its current event turn even while dispatch blocks
/// run. A windowless app-local event lets the turn finish without waiting for user input.
pub(super) fn wake_event_loop(mtm: MainThreadMarker) {
    autoreleasepool(|_| {
        let wake = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined,
            NSPoint::ZERO,
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            0,
            0,
            0,
        );
        if let Some(wake) = wake {
            NSApplication::sharedApplication(mtm).postEvent_atStart(&wake, false);
        }
    });
}

/// The stage's layer on its way to main.
pub(super) struct Handed(pub(super) Retained<CAMetalLayer>);

// SAFETY: Core Animation layers are thread-safe, and each thread writes this one inside an
// explicit transaction: main its render-tree properties at open, the stage its making, wgpu's
// configure and its fix-up. Main's pixel format is render's Bgra8Unorm, the one wgpu's configure sets again
// along with `framebufferOnly`, so neither undoes the other.
unsafe impl Send for Handed {}

impl Handed {
    fn take(self) -> Retained<CAMetalLayer> {
        self.0
    }
}

/// The opener of a host's panel over the display the stage `opened`, hosting `layer`.
pub(super) fn opener(layer: Handed, opened: Opened) -> Opener {
    Box::new(move |mtm, lane, generation| {
        let panel = AppPanel::open(mtm, layer.take(), opened, Arc::clone(lane), generation)?;
        Some(Box::new(panel))
    })
}

/// A block observing one notification of one center until it drops.
pub(super) struct Observer {
    center: Retained<NSNotificationCenter>,
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl Observer {
    /// Observes `name` from `object`, or from anything with none, with no queue, so the center
    /// runs `noted` on the posting thread before the post returns.
    pub(super) fn new(
        center: Retained<NSNotificationCenter>,
        name: &NSNotificationName,
        object: Option<&AnyObject>,
        noted: impl Fn(NonNull<NSNotification>) + Send + Sync + 'static,
    ) -> Self {
        let block = RcBlock::new(noted);
        // SAFETY: with no queue the block runs on whichever thread posts, which its bounds allow;
        // the center keeps the block until the drop removes the token.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(name), object, None, &block)
        };
        Self { center, token }
    }
}

/// Counts each change of the screens main notes into `lane`, waking the stage.
pub(super) fn screens(lane: Arc<Lane>) -> Observer {
    Observer::new(
        NSNotificationCenter::defaultCenter(),
        // SAFETY: a constant AppKit exports.
        unsafe { NSApplicationDidChangeScreenParametersNotification },
        None,
        move |_| {
            lane.screened(|wake| {
                wake.signal();
            });
        },
    )
}

impl Drop for Observer {
    fn drop(&mut self) {
        let token: &AnyObject = (*self.token).as_ref();
        // SAFETY: the token is the one the center returned for this observer.
        unsafe { self.center.removeObserver(token) };
    }
}

/// A host's panel until its close, its metal layer under a root layer, the anchor its place
/// kept, what proves the panel gone (a weak reference to it, and its window number), and the
/// observers of its occlusion and of the screens, which go with it.
pub(super) struct AppPanel {
    panel: Option<Retained<NSPanel>>,
    gone: rc::Weak<NSPanel>,
    number: isize,
    layer: Retained<CAMetalLayer>,
    anchor: Option<Retained<NSWindow>>,
    _occlusion: Observer,
    _screens: Observer,
    mtm: MainThreadMarker,
}

impl AppPanel {
    /// Makes the panel over the main display the stage `opened`, ordered out, with `layer` under
    /// its root layer, and observes its occlusion for `generation` and the screens into `lane`.
    /// Every property of the layer the stage's configure doesn't own is set here, before it joins
    /// the root. None for a display [`frame`] refuses, with nothing made, or when `NoWindow`
    /// doesn't read back as the layer's delegate, with the panel closed.
    fn open(
        mtm: MainThreadMarker,
        layer: Retained<CAMetalLayer>,
        opened: Opened,
        lane: Arc<Lane>,
        generation: u64,
    ) -> Option<Self> {
        let frame = frame(opened.size, opened.scale)?;
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: the entry holds the panel until its close lets go of it, so the close must not
        // release it too.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setIgnoresMouseEvents(true);
        panel.setLevel(NSStatusWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        panel.setHidesOnDeactivate(false);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        let root = CALayer::new();
        begin();
        layer.setOpaque(false);
        layer.setContentsScale(f64::from(opened.scale));
        layer.setFrame(frame);
        // Render's surface format, Bgra8Unorm, which wgpu's configure sets again.
        layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        layer.setFramebufferOnly(true);
        let adopted = adopt(&layer);
        if adopted {
            root.addSublayer(&layer);
        }
        CATransaction::commit();
        if !adopted {
            panel.close();
            return None;
        }
        let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
        // Layer-hosting: the root is set before the view wants a layer, so AppKit keeps it.
        view.setLayer(Some(&root));
        view.setWantsLayer(true);
        panel.setContentView(Some(&view));
        let screens = screens(Arc::clone(&lane));
        let occlusion = Observer::new(
            NSNotificationCenter::defaultCenter(),
            // SAFETY: a constant AppKit exports.
            unsafe { NSWindowDidChangeOcclusionStateNotification },
            Some(&panel),
            move |note: NonNull<NSNotification>| {
                // A window is read only on main, where AppKit posts its notes.
                if MainThreadMarker::new().is_none() {
                    return;
                }
                // SAFETY: the center passes a live notification for the block's call.
                let window = unsafe { note.as_ref() }.object();
                let visible = window
                    .and_then(|window| window.downcast::<NSWindow>().ok())
                    .is_some_and(|window| {
                        window
                            .occlusionState()
                            .contains(NSWindowOcclusionState::Visible)
                    });
                lane.note(generation, visible, |wake| {
                    wake.signal();
                });
            },
        );
        Some(Self {
            gone: rc::Weak::from_retained(&panel),
            number: panel.windowNumber(),
            panel: Some(panel),
            layer,
            anchor: None,
            _occlusion: occlusion,
            _screens: screens,
            mtm,
        })
    }

    /// Orders the panel behind its kept anchor, at the anchor's level, or in front at the status
    /// level with none. A closed panel stays closed.
    fn order(&self) {
        let Some(panel) = &self.panel else {
            return;
        };
        panel.setLevel(level(self.anchor.as_ref().map(|anchor| anchor.level())));
        match &self.anchor {
            Some(anchor) => {
                panel.orderWindow_relativeTo(NSWindowOrderingMode::Below, anchor.windowNumber());
            }
            None => panel.orderFrontRegardless(),
        }
    }
}

impl Panel for AppPanel {
    /// An anchor must be a live window of this app on the active Space; any other leaves the
    /// panel as it was and reads `Wrong`, as a closed panel does.
    fn place(&mut self, behind: Option<WindowRef>) -> Stack {
        let Some(panel) = &self.panel else {
            return Stack::Wrong;
        };
        let anchor = match behind {
            None => None,
            Some(number) => {
                let window = isize::try_from(number.0).ok().and_then(|number| {
                    NSApplication::sharedApplication(self.mtm).windowWithWindowNumber(number)
                });
                match window {
                    Some(window) if window.isOnActiveSpace() => Some(window),
                    _ => return Stack::Wrong,
                }
            }
        };
        let shown = panel.isVisible();
        self.anchor = anchor;
        if !shown {
            return if behind.is_some() {
                Stack::Behind
            } else {
                Stack::Unanchored
            };
        }
        self.order();
        self.stack(behind)
    }

    fn show(&mut self) -> Option<bool> {
        self.order();
        let panel = self.panel.as_ref()?;
        panel.isVisible().then(|| {
            panel
                .occlusionState()
                .contains(NSWindowOcclusionState::Visible)
        })
    }

    fn stack(&mut self, behind: Option<WindowRef>) -> Stack {
        let list = NSWindow::windowNumbersWithOptions(
            NSWindowNumberListOptions::AllApplications,
            self.mtm,
        );
        let (Some(list), Some(_)) = (list, &self.panel) else {
            return Stack::Wrong;
        };
        let list: Vec<isize> = list.iter().map(|number| number.integerValue()).collect();
        let behind = match behind.map(|number| isize::try_from(number.0)) {
            None => None,
            Some(Ok(number)) => Some(number),
            Some(Err(_)) => return Stack::Wrong,
        };
        stacked(&list, self.number, behind)
    }

    fn hide(&mut self) -> bool {
        self.panel.as_ref().is_none_or(|panel| {
            panel.orderOut(None);
            !panel.isVisible()
        })
    }

    /// Takes the layer off its root, orders the panel out and closes it inside an autorelease
    /// pool, and lets go of it. Gone only once the weak reference proves it deallocated and this
    /// app no longer finds a window by its number; a later close reads both again.
    fn close(&mut self) -> bool {
        let closed = self.panel.take().inspect(|panel| {
            autoreleasepool(|_| {
                begin();
                self.layer.removeFromSuperlayer();
                CATransaction::commit();
                panel.orderOut(None);
                panel.close();
            });
        });
        released(closed, &self.gone)
            && NSApplication::sharedApplication(self.mtm)
                .windowWithWindowNumber(self.number)
                .is_none()
    }
}
