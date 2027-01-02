//! The stage thread's host on the Mac (docs/development/render.md): a generation of the stage's
//! one `Remote`, kept in a stage-thread local so its generations and its occlusion outlive each
//! host, the `CAMetalLayer` wgpu's surface draws to, and the transaction it is made and its
//! surface configured in. Every op on the panel itself runs on main.

use std::{
    cell::{Cell, RefCell},
    marker::PhantomData,
    ops::ControlFlow,
    time::Instant,
};

use dispatch2::{DispatchRetained, DispatchSemaphore};
use kumochi_protocol::geometry::WindowRef;
use objc2::rc::Retained;
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayCopyDisplayMode, CGDisplayMode, CGMainDisplayID,
};
use objc2_quartz_core::{CAMetalLayer, CATransaction};

use super::{
    hosts::{self, Op, Opener, Posted, Remote, Reply, Retirement},
    panel::{self, Handed},
};
use crate::limits::MAIN_OP_DEADLINE;
use crate::stage::RETIRE_PROOF_GRACE;
use crate::stage::{HostFailure, OpenFailure, Opened, Stack};

#[cfg(test)]
mod tests;

/// Whether this build may open a host panel: on since first light's replay drew through one
/// (docs/development/render.md). While it is false every open answers `Window`, with nothing made
/// and nothing posted to main.
pub(crate) const HOSTING: bool = true;

/// No panel was made, or none is left.
const WINDOW: OpenFailure = OpenFailure {
    kind: HostFailure::Window,
    gone: true,
};

thread_local! {
    /// The stage thread's end of its host on main. The stage thread is the stage, so this is the
    /// stage's one remote.
    static STAGE: RefCell<Remote<fn(Posted)>> = RefCell::new(Remote::new(hosts::post));
}

/// Hands the stage thread's `semaphore` to its remote, so main's host notes wake its wait.
pub(super) fn wake(semaphore: &DispatchRetained<DispatchSemaphore>) {
    STAGE.with_borrow(|remote| remote.wake(semaphore));
}

/// Whether main noted the stage's host since the wait last asked.
pub(super) fn news() -> bool {
    STAGE.with_borrow(Remote::news)
}

/// The stage's `CAMetalLayer`, which main hosts under the panel's root layer.
pub(crate) struct Visual(Retained<CAMetalLayer>);

impl Visual {
    /// A new layer, made inside an explicit transaction: `CAMetalLayer`'s init writes the layer,
    /// and this thread has no run loop to commit the implicit transaction that write would open.
    /// The window server composites no drawable of a layer made outside one, whatever main and
    /// the configure commit after.
    fn new() -> Self {
        let _committed = Transaction::begin();
        Self(CAMetalLayer::new())
    }

    /// True: the layer joined its root on main as the panel was made.
    #[expect(
        clippy::unused_self,
        reason = "Windows' visual is put in its tree here"
    )]
    pub(crate) fn attach(&self) -> bool {
        true
    }

    /// True, with no hop: the hide that always follows orders the panel out on main, and takes
    /// no drawable, so a retire's blank and hide are one op.
    #[expect(
        clippy::unused_self,
        reason = "Windows' visual is taken out of its tree here"
    )]
    pub(crate) fn blank(&self) -> bool {
        true
    }
}

/// Nothing about the layer is the drawing's.
impl std::fmt::Debug for Visual {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Visual(..)")
    }
}

/// A wgpu surface on `visual`'s layer, not yet configured. wgpu keeps its own reference to it.
pub(crate) fn surface(
    instance: &wgpu::Instance,
    visual: &Visual,
) -> Option<wgpu::Surface<'static>> {
    let layer = Retained::as_ptr(&visual.0).cast_mut().cast();
    // SAFETY: a live `CAMetalLayer`, which wgpu retains for the surface's life.
    unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer)) }
        .ok()
}

/// Runs `configure` once, on this thread, so the caller's error scope sees its errors, inside one
/// explicit transaction with implicit actions off, as every property write this thread makes to
/// the layer is: it has no run loop to commit an implicit one. After it, and inside the
/// transaction, the layer's acquire is bounded.
pub(crate) fn configure(surface: &wgpu::Surface<'_>, configure: impl FnOnce()) {
    let _committed = Transaction::begin();
    configure();
    fix(surface);
}

/// An explicit transaction with implicit actions off, committed when it drops, an unwind's
/// included, so no path leaves this thread's transaction open. Not `Send`: a transaction is its
/// thread's, so the commit runs where the begin did.
struct Transaction(PhantomData<*const ()>);

impl Transaction {
    fn begin() -> Self {
        panel::begin();
        Self(PhantomData)
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        CATransaction::commit();
    }
}

/// Lets a drawable that doesn't come in a second answer nil, which wgpu's configure turns off.
/// wgpu's configure already set `opaque = NO` for the post-multiplied alpha. The layer's lock is
/// taken only now, after wgpu's configure released it.
fn fix(surface: &wgpu::Surface<'_>) {
    // SAFETY: the surface is only read for its layer; wgpu keeps owning it.
    let metal = unsafe { surface.as_hal::<wgpu::hal::api::Metal>() };
    // Never none: the stage's instance has only the Metal backend.
    let Some(metal) = metal else {
        return;
    };
    metal
        .render_layer()
        .lock()
        .setAllowsNextDrawableTimeout(true);
}

/// A count of screen changes `moved` hasn't read the display at: one short of `screens`, so the
/// first `moved` after an open reads it, and sees a change from before the panel observed them.
fn unread(screens: u64) -> Cell<u64> {
    Cell::new(screens.wrapping_sub(1))
}

/// The main display's ID, and its size in pixels and its scale, its pixels per point; none when it
/// reads as nothing.
fn display() -> Option<(CGDirectDisplayID, Opened)> {
    let main = CGMainDisplayID();
    let mode = CGDisplayCopyDisplayMode(main)?;
    let mode = Some(&*mode);
    let [Ok(width), Ok(height), Ok(points)] = [
        CGDisplayMode::pixel_width(mode),
        CGDisplayMode::pixel_height(mode),
        CGDisplayMode::width(mode),
    ]
    .map(u16::try_from) else {
        return None;
    };
    (width != 0 && height != 0 && points != 0).then(|| {
        let opened = Opened {
            scale: f32::from(width) / f32::from(points),
            size: [u32::from(width), u32::from(height)],
            origin: [0, 0],
            excluded: None,
        };
        (main, opened)
    })
}

/// Opens `remote`'s next host with `opener`. A failed open made nothing. One main doesn't answer
/// in time is destroyed with a grace of one op, so a late open main has since closed reads gone,
/// and only one main still holds, or never ran, is left.
fn open<P: Fn(Posted)>(remote: &mut Remote<P>, opener: Opener) -> Result<(), OpenFailure> {
    match remote.open(opener, Instant::now() + MAIN_OP_DEADLINE, MAIN_OP_DEADLINE) {
        Ok(Reply::Ran(true)) => Ok(()),
        Ok(_) => Err(WINDOW),
        Err(gone) => Err(OpenFailure {
            kind: HostFailure::Window,
            gone,
        }),
    }
}

/// A stage thread's host: the panel main holds for this generation, the layer it hosts, the
/// display it opened over, and the screen changes `moved` last read it at.
pub(crate) struct Window {
    visual: Visual,
    main: CGDirectDisplayID,
    opened: Opened,
    gone: bool,
    retiring: Option<Retirement>,
    screens: Cell<u64>,
}

impl Window {
    /// Opens a panel over the main display on main, hosting a new layer, and waits a bounded
    /// time for it.
    ///
    /// # Errors
    /// `Window`, and whether a panel is left of it.
    pub(crate) fn open() -> Result<Self, OpenFailure> {
        // A test has no window server, so it opens nothing, `HOSTING` or not.
        if !HOSTING || cfg!(test) {
            return Err(WINDOW);
        }
        let (main, opened) = display().ok_or(WINDOW)?;
        let visual = Visual::new();
        let make = panel::opener(Handed(visual.0.clone()), opened);
        let screens = STAGE.with_borrow_mut(|remote| {
            open(remote, make)?;
            Ok(remote.screens())
        })?;
        Ok(Self {
            visual,
            main,
            opened,
            gone: false,
            retiring: None,
            screens: unread(screens),
        })
    }

    /// Asks `op` of the host on main, for one op's time at most.
    fn ask(op: Op) -> Option<Reply> {
        STAGE.with_borrow_mut(|remote| remote.ask(op, Instant::now() + MAIN_OP_DEADLINE))
    }

    /// The layer the panel hosts.
    pub(crate) fn visual(&self) -> &Visual {
        &self.visual
    }

    /// The display the panel opened over.
    pub(crate) fn opened(&self) -> Opened {
        self.opened
    }

    /// Whether the main display no longer reads as it did at open, or is another one that reads the
    /// same: the panel stays on the old one. Core Graphics is read on this thread, with no hop to
    /// main, only once a screen change main noted since the last read.
    pub(crate) fn moved(&self) -> bool {
        let screens = STAGE.with_borrow(Remote::screens);
        screens != self.screens.replace(screens) && display() != Some((self.main, self.opened))
    }

    /// Anchors the panel behind `behind`, or none; where it reads.
    #[expect(clippy::unused_self, reason = "the shared window's signature")]
    pub(crate) fn place(&self, behind: Option<WindowRef>) -> Stack {
        match Self::ask(Op::Place(behind)) {
            Some(Reply::Stacked(stack)) => stack,
            _ => Stack::Wrong,
        }
    }

    /// Where the panel reads against `behind`.
    #[expect(clippy::unused_self, reason = "the shared window's signature")]
    pub(crate) fn stack(&self, behind: Option<WindowRef>) -> Stack {
        match Self::ask(Op::Stack(behind)) {
            Some(Reply::Stacked(stack)) => stack,
            _ => Stack::Wrong,
        }
    }

    /// Orders the panel in behind its anchor; whether it reads ordered in.
    #[expect(clippy::unused_self, reason = "the shared window's signature")]
    pub(crate) fn show(&self) -> bool {
        Self::ask(Op::Show) == Some(Reply::Ran(true))
    }

    /// Orders the panel out; whether it reads out. One main no longer holds reads out.
    #[expect(clippy::unused_self, reason = "the shared window's signature")]
    pub(crate) fn hide(&self) -> bool {
        matches!(Self::ask(Op::Hide), Some(Reply::Ran(true) | Reply::Gone))
    }

    /// Whether the system shows the panel now, as main last read it.
    #[expect(clippy::unused_self, reason = "the shared window's signature")]
    pub(crate) fn visible(&self) -> bool {
        STAGE.with_borrow(Remote::visible)
    }

    /// Covered, with nothing changed and so nothing to put back: the Mac's capture leaves the
    /// whole shell process out through its content filter, and main made the panel in it.
    #[expect(
        clippy::unused_self,
        clippy::unnecessary_wraps,
        reason = "the shared window's signature"
    )]
    pub(crate) fn exclude(&self) -> Result<u32, Option<u32>> {
        Ok(0)
    }

    /// True: no cover ever changed the panel.
    #[expect(clippy::unused_self, reason = "the shared window's signature")]
    pub(crate) fn restore(&self, _: u32) -> bool {
        true
    }

    /// Retires the host and waits one op's time for main to no longer find its panel. Gone is
    /// final: every later call answers true and posts nothing.
    pub(crate) fn destroy(&mut self) -> bool {
        if !self.gone {
            self.gone = STAGE.with_borrow_mut(|remote| match self.retiring.take() {
                Some(pending) => remote.wait_destroy(pending),
                None => remote.destroy(Instant::now() + MAIN_OP_DEADLINE),
            });
        }
        self.gone
    }

    /// Posts the final destroy once and takes its proof on a later stage turn. Main wakes the
    /// stage when the answer is ready; an unanswered request reports when it is due.
    pub(crate) fn retire(&mut self, now: Instant) -> ControlFlow<bool, Instant> {
        if self.gone {
            return ControlFlow::Break(true);
        }
        STAGE.with_borrow_mut(|remote| {
            let pending = *self
                .retiring
                .get_or_insert_with(|| remote.begin_destroy(now + RETIRE_PROOF_GRACE));
            if let Some(gone) = remote.poll_destroy(pending) {
                self.retiring = None;
                self.gone = gone;
                ControlFlow::Break(gone)
            } else {
                ControlFlow::Continue(pending.until)
            }
        })
    }
}
