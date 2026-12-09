//! The host's panel on main (docs/development/render.md): a clear, click-through panel over the
//! primary display that hosts the stage's `CAMetalLayer` under a plain root layer, ordered by
//! window numbers. The layer's delegate is [`NoWindow`], so wgpu's occlusion probe on the stage
//! thread messages no view or window.

use std::ptr;

use kumochi_protocol::geometry::WindowRef;
use objc2::{
    AnyThread as _, MainThreadMarker, MainThreadOnly as _, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSColor, NSPanel, NSStatusWindowLevel, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWindowNumberListOptions, NSWindowOcclusionState,
    NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_metal::MTLPixelFormat;
use objc2_quartz_core::{CALayer, CALayerDelegate, CAMetalLayer, CATransaction};

use super::hosts::Panel;
use crate::stage::Stack;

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

thread_local! {
    /// The one `NoWindow` of the thread that opens panels, main, made once and never let go: a
    /// layer holds its delegate weakly, so a delegate that could go would read back nil.
    static NO_WINDOW: &'static NoWindow = Box::leak(Box::new(NoWindow::new()));
}

/// The immortal `NoWindow`.
pub(super) fn no_window() -> &'static NoWindow {
    NO_WINDOW.with(|one| *one)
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

/// A host's panel, its metal layer under a root layer, and the anchor its place kept.
pub(super) struct AppPanel {
    panel: Retained<NSPanel>,
    layer: Retained<CAMetalLayer>,
    anchor: Option<Retained<NSWindow>>,
    mtm: MainThreadMarker,
}

impl AppPanel {
    /// Makes the panel over the primary display, `size` pixels at `scale`, ordered out, with
    /// `layer` under its root layer. Every property of the layer the stage's configure doesn't
    /// own is set here, before it joins the root. None when `NoWindow` doesn't read back as the
    /// layer's delegate, with the panel closed.
    #[expect(
        dead_code,
        reason = "D5b2's main-queue post runs the opener that calls it"
    )]
    pub(super) fn open(
        mtm: MainThreadMarker,
        layer: Retained<CAMetalLayer>,
        size: [u32; 2],
        scale: f32,
    ) -> Option<Self> {
        let scale = f64::from(scale);
        let points = NSSize::new(f64::from(size[0]) / scale, f64::from(size[1]) / scale);
        let frame = NSRect::new(NSPoint::ZERO, points);
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: the entry holds the panel until main no longer finds it, so a close must not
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
        let root = CALayer::new();
        begin();
        layer.setOpaque(false);
        layer.setContentsScale(scale);
        layer.setFrame(frame);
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
        Some(Self {
            panel,
            layer,
            anchor: None,
            mtm,
        })
    }

    /// Orders the panel behind its kept anchor, at the anchor's level, or in front with none.
    fn order(&self) {
        match &self.anchor {
            Some(anchor) => {
                self.panel.setLevel(anchor.level());
                self.panel
                    .orderWindow_relativeTo(NSWindowOrderingMode::Below, anchor.windowNumber());
            }
            None => self.panel.orderFrontRegardless(),
        }
    }
}

impl Panel for AppPanel {
    /// An anchor must be a live window of this app on the active Space; any other leaves the
    /// panel as it was and reads `Wrong`.
    fn place(&mut self, behind: Option<WindowRef>) -> Stack {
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
        self.anchor = anchor;
        if !self.panel.isVisible() {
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
        self.panel.isVisible().then(|| {
            self.panel
                .occlusionState()
                .contains(NSWindowOcclusionState::Visible)
        })
    }

    fn stack(&mut self, behind: Option<WindowRef>) -> Stack {
        let Some(list) = NSWindow::windowNumbersWithOptions(
            NSWindowNumberListOptions::AllApplications,
            self.mtm,
        ) else {
            return Stack::Wrong;
        };
        let list: Vec<isize> = list.iter().map(|number| number.integerValue()).collect();
        let behind = match behind.map(|number| isize::try_from(number.0)) {
            None => None,
            Some(Ok(number)) => Some(number),
            Some(Err(_)) => return Stack::Wrong,
        };
        stacked(&list, self.panel.windowNumber(), behind)
    }

    fn hide(&mut self) -> bool {
        self.panel.orderOut(None);
        !self.panel.isVisible()
    }

    /// Takes the layer off its root, orders the panel out and closes it, then reads whether this
    /// app still finds a window by its number.
    fn close(&mut self) -> bool {
        let number = self.panel.windowNumber();
        begin();
        self.layer.removeFromSuperlayer();
        CATransaction::commit();
        self.panel.orderOut(None);
        self.panel.close();
        NSApplication::sharedApplication(self.mtm)
            .windowWithWindowNumber(number)
            .is_none()
    }
}
