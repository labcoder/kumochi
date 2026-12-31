// Modified for Kumochi: shader views on visuals (docs/development/shell-nsh.md).
//! Fill shaders a window composes instead of drawing. A fill that has kept
//! drawing for [`SETTLED`] where a window of the app's own puts it presents
//! its frames to a DirectComposition visual of its own
//! ([`ShaderView::show_on_visual`]), which the window places like a web
//! view's ([`crate::compose`]): a frame where only the shader changed then
//! draws nothing of the window. Any frame that finds it moved, or no longer
//! [`eligible`], draws it again.
//!
//! Every switch is made before the old path breaks, so each frame of the
//! window shows the fill one way or the other:
//!
//! - promoting: the window composes the visual and still draws the fill's
//!   shared frame under it (a whole frame); only once that frame placed the
//!   visual do the fill's frames go to it, and once it shows one the next
//!   window frame stops drawing the fill;
//! - leaving: frames go back to shared textures, and the visual stays
//!   placed until one of them can be drawn; that frame drops it.
//!
//! The pass only reads the view, so what it decides is asked
//! ([`Ask`]) and done once the window's frame is presented
//! ([`window_drawn`]).

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use nsh_core::NodeId;
use windows::{
    Win32::{Foundation::HWND, Graphics::DirectComposition::IDCompositionVisual2},
    core::Interface,
};

use super::ShaderState;
use crate::{
    compose::{Placement, Portal, RoundedClip},
    render::DrawCx,
    surface::Surface,
    view::{Hosted, NshView, ViewState},
};

/// How long a fill keeps drawing new frames in one place before it is
/// hosted, whatever the display's rate: each move ends its hosting, and
/// hosting makes a swap chain, so one that only pauses on its way, or changes
/// for a moment now and then, is drawn by its window.
pub(crate) const SETTLED: Duration = Duration::from_millis(500);

/// A new frame this long after the last one starts the count again: well over
/// the 40 ms between frames of an animation kept to 25 a second.
const PAUSED: Duration = Duration::from_millis(100);

/// How long a fill has kept drawing where it is, as its window's frames found
/// it.
#[derive(Clone, Copy, Default)]
pub(super) struct Settle {
    /// Where the last frame could compose it.
    at: Option<Placement>,
    /// The frame of its own it showed last.
    serial: u64,
    /// When it showed the first and the last new frame there with no pause
    /// between.
    drew: Option<(Instant, Instant)>,
}

impl Settle {
    /// After a frame at `now` that could compose it `at` and showed its
    /// frame `serial`.
    fn seen(self, at: Option<Placement>, serial: u64, now: Instant) -> Settle {
        let stayed = at.is_some() && at == self.at;
        if stayed && serial == self.serial {
            return self;
        }
        let drawing = (self.drew).filter(|(_, last)| stayed && now.duration_since(*last) < PAUSED);
        Settle {
            at,
            serial,
            drew: Some((drawing.map_or(now, |(first, _)| first), now)),
        }
    }

    fn settled(self) -> bool {
        (self.drew).is_some_and(|(first, last)| last.duration_since(first) >= SETTLED)
    }
}

/// How a fill's frames reach its window.
#[derive(Default)]
pub(crate) enum Host {
    /// Drawn by the window, from shared textures or read back.
    #[default]
    Drawn,
    /// Composed, and still drawn until the visual shows a frame.
    Promoting(Rc<HostedShader>),
    /// Composed only: its frames ask nothing of the window.
    Hosted(Rc<HostedShader>),
    /// Frames on shared textures again, composed until one can be drawn.
    Leaving(Rc<HostedShader>),
}

/// What a window's frame asks of a fill's hosting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    Promote,
    /// A window frame placed the visual: the fill's frames go to it.
    Show,
    Leave,
    Drop,
}

thread_local! {
    /// What the window's frame asked, done once it is presented.
    static ASKED: RefCell<Vec<(Weak<Surface>, NodeId, Ask)>> = const { RefCell::new(Vec::new()) };
}

fn ask(surface: &Weak<Surface>, id: NodeId, what: Ask) {
    ASKED.with(|a| a.borrow_mut().push((surface.clone(), id, what)));
}

/// A fill's visual in its window's composition.
pub(crate) struct HostedShader {
    portal: Portal,
    surface: Weak<Surface>,
    id: NodeId,
    /// The fill's frames go to the visual.
    shown_on: Cell<bool>,
}

impl Hosted for HostedShader {
    fn draw(&self, _cx: &mut DrawCx<'_>, _size: (f32, f32)) {}

    fn hit(&self, _x: f32, _y: f32, _size: (f32, f32)) -> bool {
        false
    }

    fn composed(&self) -> bool {
        true
    }

    fn visual(&self) -> Option<IDCompositionVisual2> {
        Some(self.portal.visual().clone())
    }

    fn compose_at_in(&self, _owner: HWND, at: Option<&Placement>, clips: &[RoundedClip]) -> bool {
        match at {
            Some(at) => {
                self.portal.place(at, clips);
                true
            }
            None => {
                // Not drawn: out of the tree, and its frames stop.
                self.portal.hidden();
                ask(&self.surface, self.id, Ask::Drop);
                false
            }
        }
    }

    fn released(&self) {
        let Some(view) = self.surface.upgrade().and_then(|s| s.view(self.id)) else {
            return;
        };
        if let Some(mut state) = view.try_state_mut()
            && let Some(shader) = state.shader.as_mut()
        {
            end(shader);
            super::hid(shader, self.id);
        }
    }
}

/// Draws a fill (`state`'s, of `size` points) in the window's pass, or
/// composes its visual there; `draw` draws its last frame and says whether
/// there was one.
pub(super) fn fill(
    cx: &mut DrawCx<'_>,
    view: &NshView,
    state: &ViewState,
    shader: &ShaderState,
    size: (f32, f32),
    draw: impl FnOnce(&mut DrawCx<'_>) -> bool,
) {
    if !cx.hosts {
        // Not a frame of a window that may compose it (a snapshot, a window
        // that cannot): it decides nothing. A hosted fill has no frame in a
        // texture; looking for one forgets the frame it had opened, so the
        // window's next frame finds it ineligible and leaves hosting the usual
        // way, its visual kept until a frame can be drawn.
        // shortcut: snapshots (`nsh test --attach`, popup pictures, synth
        // screenshots) miss a hosted fill; copy its last presented buffer into
        // a shared texture when one asks, if they need it.
        draw(cx);
        return;
    }
    #[cfg(test)]
    let draw = |cx: &mut DrawCx<'_>| {
        let drawn = draw(cx);
        BITMAPS.with(|b| b.set(b.get() + u32::from(drawn)));
        drawn
    };
    if cx.inner {
        offscreen(cx, state, shader, draw);
        return;
    }
    let at = cx.placement(cx.transform, size, state.radii(), false);
    let hostable = at.filter(|at| eligible(cx, view, state, shader, at));
    let serial = shader.view.frame().serial;
    let last = shader.settle.get();
    let at_rest = hostable.filter(|p| last.at == Some(*p));
    let now = Instant::now();
    let settle = last.seen(hostable, serial, now);
    shader.settle.set(settle);
    match &shader.host {
        Host::Drawn => {
            if draw(cx) && settle.settled() && !shader.host_refused {
                ask(&shader.surface, state.id, Ask::Promote);
            }
        }
        Host::Promoting(item) if !shader.view.visual_shown() => {
            draw(cx);
            match at_rest.filter(|_| cx.composes_in(item.portal.composition())) {
                Some(at) => {
                    cx.compose_at(&(item.clone() as Rc<dyn Hosted>), at);
                    if !item.shown_on.get() {
                        ask(&shader.surface, state.id, Ask::Show);
                    }
                }
                None => ask(&shader.surface, state.id, Ask::Drop),
            }
        }
        // A promoting fill whose visual shows its frames (the ticker names it
        // hosted at its next frame) has none left to draw: composed only.
        Host::Promoting(item) | Host::Hosted(item) => {
            let composes = cx.composes_in(item.portal.composition());
            if let Some(at) = at_rest.filter(|_| composes) {
                cx.compose_at(&(item.clone() as Rc<dyn Hosted>), at);
                return;
            }
            ask(&shader.surface, state.id, Ask::Leave);
            // Where the view is now, until a frame can be drawn.
            if let Some(at) = at.filter(|_| composes) {
                cx.compose_at(&(item.clone() as Rc<dyn Hosted>), at);
            }
        }
        Host::Leaving(item) => {
            if draw(cx) {
                ask(&shader.surface, state.id, Ask::Drop);
            } else if let Some(at) = at.filter(|_| cx.composes_in(item.portal.composition())) {
                cx.compose_at(&(item.clone() as Rc<dyn Hosted>), at);
            }
        }
    }
}

/// A fill in a pass the window's frame draws offscreen (a filter, a
/// perspective, a motion cache's capture), where its visual can show
/// neither: it leaves hosting, its visual kept where the window last placed
/// it until a frame of it can be drawn there. It never settles there.
fn offscreen(
    cx: &mut DrawCx<'_>,
    state: &ViewState,
    shader: &ShaderState,
    draw: impl FnOnce(&mut DrawCx<'_>) -> bool,
) {
    shader.settle.take();
    match &shader.host {
        Host::Drawn => {
            draw(cx);
        }
        Host::Promoting(_) if !shader.view.visual_shown() => {
            draw(cx);
            ask(&shader.surface, state.id, Ask::Drop);
        }
        Host::Promoting(item) | Host::Hosted(item) => {
            ask(&shader.surface, state.id, Ask::Leave);
            keep(cx, item);
        }
        Host::Leaving(item) => {
            if draw(cx) {
                ask(&shader.surface, state.id, Ask::Drop);
            } else {
                keep(cx, item);
            }
        }
    }
}

/// Keeps `item`'s visual where the window last placed it.
fn keep(cx: &mut DrawCx<'_>, item: &Rc<HostedShader>) {
    if let Some(at) = (item.portal.placed()).filter(|_| cx.composes_in(item.portal.composition())) {
        cx.keep(&(item.clone() as Rc<dyn Hosted>), at);
    }
}

/// Whether the window may compose the fill at `at` rather than draw it:
/// its frames are shared with the window's device, it draws nothing else
/// (no content, children, items, border or overflow), its frames have the
/// placement's pixels, the clips around it are rectangles its visual can
/// take, it is not turned, and nothing reads what is behind it.
fn eligible(
    cx: &DrawCx<'_>,
    view: &NshView,
    state: &ViewState,
    shader: &ShaderState,
    at: &Placement,
) -> bool {
    let pixels = u32::try_from(at.size.0)
        .ok()
        .zip(u32::try_from(at.size.1).ok());
    cx.clips_are_rects()
        && at.matrix.M12 == 0.0
        && at.matrix.M21 == 0.0
        && shader.renderer.is_some()
        && shader.opened.borrow().is_some()
        && shader.view.overflow().0 == 0.0
        && shader.view.pixel_size() == pixels
        && state.text.is_none()
        && state.image.is_none()
        && state.canvas.is_none()
        && state.input.is_none()
        && state.scroll.is_none()
        && state.natives.is_empty()
        && !state.borders().is_visible()
        && !state.style.outline.is_visible()
        && view.with_children(<[NshView]>::is_empty)
        && shader.surface.upgrade().is_some_and(|s| {
            !s.backdrop_readers
                .borrow()
                .iter()
                .any(crate::view::WeakView::is_alive)
        })
}

/// After a frame of a window of the app's own: does what its pass asked
/// of its fills' hosting.
pub(crate) fn window_drawn() {
    #[cfg(test)]
    PRESENTED.with(|p| p.set(p.get() + 1));
    if ASKED.with(|a| a.borrow().is_empty()) {
        return;
    }
    let asked = ASKED.with(|a| std::mem::take(&mut *a.borrow_mut()));
    for (surface, id, what) in asked {
        let Some(surface) = surface.upgrade() else {
            continue;
        };
        let Some(view) = surface.view(id) else {
            continue;
        };
        apply(&surface, &view, what);
        super::tick(&view);
    }
}

fn apply(surface: &Rc<Surface>, view: &NshView, what: Ask) {
    let drawn = view
        .state()
        .shader
        .as_ref()
        .is_some_and(|s| matches!(s.host, Host::Drawn));
    if what == Ask::Promote {
        if drawn {
            promote(surface, view);
        }
        return;
    }
    let mut state = view.state_mut();
    let Some(shader) = state.shader.as_mut() else {
        return;
    };
    match what {
        Ask::Show => show(shader),
        Ask::Leave => leave(shader),
        Ask::Drop => end(shader),
        Ask::Promote => {}
    }
}

/// Gives the fill of `view` a visual in its window's composition, which
/// its next window frame places; a window that cannot leaves it drawn.
fn promote(surface: &Rc<Surface>, view: &NshView) {
    let composition = crate::app_window::hosting_composition(surface, view);
    let mut state = view.state_mut();
    let id = state.id;
    let Some(shader) = state.shader.as_mut() else {
        return;
    };
    if shader.renderer.is_none() {
        return;
    }
    let portal = composition.map(Portal::new);
    let Some(Ok(portal)) = portal else {
        shader.host_refused = true;
        return;
    };
    let item = Rc::new(HostedShader {
        portal,
        surface: Rc::downgrade(surface),
        id,
        shown_on: Cell::new(false),
    });
    shader.host = Host::Promoting(item);
}

/// The promoting fill's visual is placed: its frames go to it from now; a
/// device that cannot present to it leaves the fill drawn.
fn show(shader: &mut ShaderState) {
    let Host::Promoting(item) = &shader.host else {
        return;
    };
    let item = item.clone();
    let Some(renderer) = shader.renderer.clone() else {
        return;
    };
    let target = std::ptr::NonNull::new(item.portal.target().as_raw());
    // SAFETY: the portal's live visual; the surface wgpu makes on it holds
    // a reference of its own.
    if target.is_some_and(|t| unsafe { shader.view.show_on_visual(&renderer, Some(t)) }) {
        item.shown_on.set(true);
    } else {
        end(shader);
        shader.host_refused = true;
    }
}

/// Sends a hosted fill's frames back to shared textures; its visual keeps
/// the last one until a window frame can draw one of them.
fn leave(shader: &mut ShaderState) {
    let (Host::Promoting(item) | Host::Hosted(item)) = &shader.host else {
        return;
    };
    let Some(renderer) = shader.renderer.clone() else {
        return;
    };
    let item = item.clone();
    // SAFETY: no visual is given.
    unsafe { shader.view.show_on_visual(&renderer, None) };
    shader.host = Host::Leaving(item);
}

/// Ends a fill's hosting at once: drawn from its next frame. Its visual
/// lets go of the swap chain before the surface goes.
pub(super) fn end(shader: &mut ShaderState) {
    let (Host::Promoting(item) | Host::Hosted(item) | Host::Leaving(item)) =
        std::mem::take(&mut shader.host)
    else {
        return;
    };
    item.portal.clear();
    shader.view.drop_visual();
    shader.settle.take();
}

/// Before a window's pass: what an earlier pass asked whose frame was not
/// presented is forgotten (the next pass asks again).
pub(crate) fn pass_begins() {
    ASKED.with(|a| a.borrow_mut().clear());
}

/// After the ticker rendered a fill: `true` when its new frame needs no
/// window frame (its visual shows it). The first frame the visual shows
/// asks for one more, the one that stops drawing the shared frame.
pub(super) fn presented(shader: &mut ShaderState) -> bool {
    match &shader.host {
        Host::Promoting(item) | Host::Hosted(item)
            if item.shown_on.get() && !shader.view.on_visual() =>
        {
            // The visual took no configuration: drawn from now.
            end(shader);
            shader.host_refused = true;
            false
        }
        Host::Promoting(item) if shader.view.visual_shown() => {
            shader.host = Host::Hosted(item.clone());
            false
        }
        Host::Hosted(_) => true,
        _ => false,
    }
}

/// Its size changed: a hosted fill is drawn again rather than its swap
/// chain made again at the new size.
pub(super) fn resized(shader: &mut ShaderState) {
    leave(shader);
}

#[cfg(test)]
thread_local! {
    /// The fills' frames drawn by their windows (tests only).
    static BITMAPS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// The frames of windows of the app's own presented on this thread (tests only).
    static PRESENTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// How many frames of windows of the app's own were presented on this
/// thread, each doing what its pass asked (tests only).
#[cfg(test)]
pub(crate) fn presented_for_test() -> u32 {
    PRESENTED.with(std::cell::Cell::get)
}

/// How many fill frames windows drew on this thread (tests only).
#[cfg(test)]
pub(crate) fn bitmaps_for_test() -> u32 {
    BITMAPS.with(std::cell::Cell::get)
}

/// The serial of the last frame `view`'s fill showed (tests only).
#[cfg(test)]
pub(crate) fn serial_for_test(view: &NshView) -> u64 {
    view.state()
        .shader
        .as_ref()
        .map_or(0, |s| s.view.frame().serial)
}

/// Whether a frame of `view`'s fill is on its way back (tests only).
#[cfg(all(test, feature = "test-support"))]
pub(crate) fn pending_for_test(view: &NshView) -> bool {
    view.state()
        .shader
        .as_ref()
        .is_some_and(|s| s.view.pending())
}

/// Whether the visual `view`'s fill is presented to shows a frame of it
/// (tests only).
#[cfg(test)]
pub(crate) fn visual_shown_for_test(view: &NshView) -> bool {
    view.state()
        .shader
        .as_ref()
        .is_some_and(|s| s.view.visual_shown())
}

/// Names a hosted fill promoting again (tests only): where the ticker
/// presented its first frame to the visual and left the switch to hosted
/// for its next frame.
#[cfg(test)]
pub(crate) fn promoting_for_test(view: &NshView) {
    let mut state = view.state_mut();
    let shader = state.shader.as_mut().expect("a fill");
    if let Host::Hosted(item) = &shader.host {
        shader.host = Host::Promoting(item.clone());
    }
}

/// What a window pass whose frame was never presented asked of `view`'s
/// fill: promoting it (tests only).
#[cfg(test)]
pub(crate) fn unpresented_promote_for_test(view: &NshView) {
    let state = view.state();
    let shader = state.shader.as_ref().expect("a fill");
    ask(&shader.surface, state.id, Ask::Promote);
}

/// Every wait on the swap chain of the visual `view`'s fill presents to
/// fails from now on, as a lost one's does (tests only).
#[cfg(all(test, feature = "test-support"))]
pub(crate) fn fail_visual_waits_for_test(view: &NshView) {
    let mut state = view.state_mut();
    let shader = state.shader.as_mut().expect("a fill");
    shader.view.fail_visual_waits_for_test();
}

/// How `view`'s fill reaches its window (tests only): drawn, promoting,
/// hosted or leaving, and the item when composed.
#[cfg(test)]
pub(crate) fn host_for_test(view: &NshView) -> (&'static str, Option<Rc<dyn Hosted>>) {
    let state = view.state();
    match state.shader.as_ref().map(|s| &s.host) {
        Some(Host::Promoting(i)) => ("promoting", Some(i.clone())),
        Some(Host::Hosted(i)) => ("hosted", Some(i.clone())),
        Some(Host::Leaving(i)) => ("leaving", Some(i.clone())),
        _ => ("drawn", None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(x: f32) -> Option<Placement> {
        Some(Placement {
            matrix: windows_numerics::Matrix3x2::translation(x, 0.0),
            size: (32, 24),
            clip: Default::default(),
            radii: [0.0; 4],
            continuous: false,
            alpha: 1.0,
        })
    }

    /// When a fill that renders on every refresh of a `hz` display, and
    /// moves after each `stay`, is first settled in three seconds.
    fn settles(hz: u32, stay: Duration) -> Option<Duration> {
        let start = Instant::now();
        let mut settle = Settle::default();
        for frame in 0..3 * hz {
            let after = Duration::from_secs(1) * frame / hz;
            let place = after.as_micros() / stay.as_micros();
            settle = settle.seen(placed(place as f32), u64::from(frame), start + after);
            if settle.settled() {
                return Some(after);
            }
        }
        None
    }

    #[test]
    fn a_fill_settles_after_the_same_time_at_every_refresh_rate() {
        for hz in [30, 60, 144, 240] {
            let after = settles(hz, Duration::from_secs(9)).expect("it stays put");
            assert!(
                after >= SETTLED && after < SETTLED + Duration::from_secs(1) / hz,
                "{hz} Hz: {after:?}"
            );
            assert_eq!(settles(hz, SETTLED * 9 / 10), None, "it pauses at {hz} Hz");
        }
    }

    #[test]
    fn a_fill_with_no_new_frames_or_no_place_never_settles() {
        let start = Instant::now();
        let seen = |at, serial: fn(u32) -> u64| {
            (0..90).fold(Settle::default(), |settle, frame| {
                settle.seen(at, serial(frame), start + SETTLED * frame / 30)
            })
        };
        assert!(seen(placed(0.0), u64::from).settled(), "it draws there");
        assert!(!seen(placed(0.0), |_| 1).settled(), "one frame of its own");
        assert!(!seen(None, u64::from).settled(), "nowhere to compose it");
    }

    /// Kumo rests on the open peek and blinks, then changes for a few frames as
    /// he is pulled off it.
    #[test]
    fn a_fill_that_rests_and_changes_now_and_then_never_settles() {
        let mut now = Instant::now();
        let mut serial = 0;
        let mut settle = Settle::default().seen(placed(0.0), serial, now);
        let mut draws = |rest: Duration, frames: u32| {
            now += rest;
            for _ in 0..frames {
                serial += 1;
                settle = settle.seen(placed(0.0), serial, now);
                now += Duration::from_millis(10);
            }
            settle.settled()
        };
        for blink in 0..9 {
            assert!(!draws(SETTLED * 3, 20), "blink {blink}: 190 ms of drawing");
        }
        assert!(
            !draws(Duration::from_millis(90), 41),
            "400 ms: 100 is a pause"
        );
        assert!(draws(Duration::from_millis(89), 2), "509 ms: 99 is not");
    }
}
