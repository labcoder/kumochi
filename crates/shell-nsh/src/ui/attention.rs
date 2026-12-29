//! The point inside one native window that Kumo can see, or the need to look away.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Weak};

use async_channel::Sender;
use kumochi_protocol::message::{AppearanceSettings, KumoStyle};
use nsh_base::Input;
use nsh_core::element::desktop::{WindowRef, current_window};
use nsh_core::element::{
    Interactive, Owner, Signal, View, cleanup, computed, effect, global, lifecycle, point,
    provide_context, reduce_motion, run_on_main_thread, signal, spawn, stored, use_context,
};
use nsh_core::platform::Lifecycle;
use nsh_core::{MouseEvent, Point, Points};

#[cfg(any(windows, target_os = "macos"))]
use crate::platform::shell::DockGeometry;

/// The current input, in the face's window coordinates (right and down are positive).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum AttentionInput {
    /// Nothing to look at.
    Rest,
    /// A native pointer position in window points.
    Pointer(Point<Points>),
    /// A private field has the focus.
    Averted,
}

impl fmt::Debug for AttentionInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Rest => "Rest",
            Self::Pointer(_) => "Pointer",
            Self::Averted => "Averted",
        })
    }
}

impl AttentionInput {
    pub(super) fn direction(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let Self::Pointer(at) = self else {
            return [0.0; 2];
        };
        let delta = [at.x.0 - x, at.y.0 - y];
        if !delta.into_iter().all(f32::is_finite) {
            return [0.0; 2];
        }
        let radius = delta[0].hypot(delta[1]).hypot(100.0);
        delta.map(|d| d / radius)
    }
}

pub(crate) type Pointer = Signal<Option<Point<Points>>>;

#[derive(Clone, Copy, Default)]
struct PrivateFields(usize);

/// One mounted window's attention. Capture this once from the face's context.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Attention {
    owner: Owner,
    pointer: Pointer,
    private: Signal<PrivateFields>,
}

impl Attention {
    /// The window owning the face, if this mount provides attention.
    pub(crate) fn current() -> Option<Self> {
        use_context()
    }

    /// Reads live attention. Only the styles that respond to it should subscribe.
    pub(crate) fn get(self) -> AttentionInput {
        if !self.owner.is_live() {
            return AttentionInput::Rest;
        }
        if self.averted() {
            return AttentionInput::Averted;
        }
        self.pointer
            .try_get()
            .flatten()
            .map_or(AttentionInput::Rest, AttentionInput::Pointer)
    }

    /// Reads private focus without subscribing to pointer movement.
    pub(crate) fn averted(self) -> bool {
        self.owner.is_live() && self.private.try_get().is_some_and(|count| count.0 != 0)
    }

    fn provide(pointer: Pointer) -> Self {
        let attention = Self {
            owner: Owner::current(),
            pointer,
            private: global::<PrivateFields>(),
        };
        provide_context(attention);
        attention
    }

    fn tell(self, next: Option<Point<Points>>) {
        if self.pointer.get_untracked() != next {
            self.pointer.set(next);
        }
    }
}

fn enabled(appearance: Signal<AppearanceSettings>) -> bool {
    appearance.with(|style| style.kumo_style != KumoStyle::Current)
        && !reduce_motion()
        && lifecycle() != Lifecycle::Background
}

fn live(window: &WindowRef) -> Option<nsh_core::Size<Points>> {
    window
        .state()
        .filter(|state| state.focused && state.visible && !state.minimized)
        .map(|state| state.content_bounds.size)
}

/// Observes an existing content root without introducing a hit target.
pub(crate) fn watch_window(root: View, appearance: Signal<AppearanceSettings>) -> View {
    watch(root, appearance, signal(None))
}

pub(crate) fn watch(root: View, appearance: Signal<AppearanceSettings>, pointer: Pointer) -> View {
    let attention = Attention::provide(pointer);
    cleanup(move || {
        pointer.try_set(None);
    });
    let window = current_window();
    let accepts = stored(None);
    effect(move || {
        let bounds = (enabled(appearance) && !attention.averted())
            .then(|| live(&window))
            .flatten();
        if accepts.replace(bounds) != bounds {
            attention.tell(None);
        }
    });
    root.on_mouse_move(move |event: &MouseEvent| {
        if let Some(size) = accepts.get()
            && attention.private.get_untracked().0 == 0
        {
            let at = event.page_position;
            let inside =
                (0.0..size.width.0).contains(&at.x.0) && (0.0..size.height.0).contains(&at.y.0);
            attention.tell(inside.then_some(at));
        }
    })
    .on_mouse_leave(move |_: &MouseEvent| attention.tell(None))
}

pub(super) fn private_field(field: Input) -> Input {
    let focused = signal(false);
    let counted = Rc::new(Cell::new(false));
    let private = global::<PrivateFields>();
    let window = current_window();
    let change = Rc::clone(&counted);
    effect(move || {
        let active = focused.get() && live(&window).is_some();
        if change.replace(active) != active {
            private.update(|fields| {
                if active {
                    fields.0 += 1;
                } else {
                    fields.0 -= 1;
                }
            });
        }
    });
    cleanup(move || {
        if counted.get()
            && let Some(PrivateFields(active)) = private.try_get()
        {
            private.try_set(PrivateFields(active - 1));
        }
    });
    field
        .on_focus(move || focused.set(true))
        .on_blur(move || focused.set(false))
}

const EMPTY: u64 = u64::MAX;
const BLOCKED: u64 = EMPTY - 1;

struct DockSample {
    point: AtomicU64,
    #[cfg_attr(
        not(any(windows, target_os = "macos", test)),
        expect(dead_code, reason = "only a native dock proxy can publish positions")
    )]
    changed: Sender<()>,
}

impl DockSample {
    fn get(&self) -> Option<Point<Points>> {
        let bits = self.point.load(Relaxed);
        if matches!(bits, EMPTY | BLOCKED) {
            return None;
        }
        let [x0, x1, x2, x3, y0, y1, y2, y3] = bits.to_le_bytes();
        Some(point(
            Points(f32::from_le_bytes([x0, x1, x2, x3])),
            Points(f32::from_le_bytes([y0, y1, y2, y3])),
        ))
    }

    #[cfg(any(windows, target_os = "macos", test))]
    fn tell(&self, point: Option<Point<Points>>) {
        let bits = point.map_or(EMPTY, |at| {
            u64::from(at.x.0.to_bits()) | (u64::from(at.y.0.to_bits()) << 32)
        });
        if self
            .point
            .try_update(Relaxed, Relaxed, |old| {
                (old != BLOCKED && old != bits).then_some(bits)
            })
            .is_ok()
            && matches!(
                self.changed.try_send(()),
                Err(async_channel::TrySendError::Closed(()))
            )
        {
            self.point.store(BLOCKED, Relaxed);
        }
    }
}

thread_local! {
    static DOCK: RefCell<Weak<DockSample>> = const { RefCell::new(Weak::new()) };
}

/// Provides the dock's input while its existing native proxy owns the pointer.
pub(crate) fn watch_dock(appearance: Signal<AppearanceSettings>) {
    let attention = Attention::provide(signal(None));
    let follows = computed(move || enabled(appearance));
    effect(move || {
        attention.tell(None);
        if !follows.get() {
            return;
        }
        let (changed, moves) = async_channel::bounded(1);
        let sample = Arc::new(DockSample {
            point: AtomicU64::new(BLOCKED),
            changed,
        });
        let route = Arc::downgrade(&sample);
        drop(run_on_main_thread(move || {
            DOCK.with_borrow_mut(|dock| *dock = route);
        }));
        let gate = Arc::clone(&sample);
        effect(move || {
            let mode = if attention.averted() { BLOCKED } else { EMPTY };
            gate.point.store(mode, Relaxed);
            attention.tell(None);
        });
        let gate = Arc::clone(&sample);
        cleanup(move || gate.point.store(BLOCKED, Relaxed));
        spawn(async move {
            while moves.recv().await.is_ok() {
                attention.tell(sample.get());
            }
        });
    });
}

/// Accepts only points from the confirmed native proxy, within the dock's drawing window.
#[cfg(any(windows, target_os = "macos"))]
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "window-local device pixels fit in layout points"
)]
pub(crate) fn dock_move(geometry: &DockGeometry, at: [i32; 2]) {
    tell_dock(|| {
        let [left, top, width, height] = geometry.envelope;
        let [x, y] = at;
        let (x, y) = x.checked_sub(left).zip(y.checked_sub(top))?;
        (geometry.peek_open() && (0..width).contains(&x) && (0..height).contains(&y)).then(|| {
            point(
                Points(x as f32 / geometry.scale),
                Points(y as f32 / geometry.scale),
            )
        })
    });
}

/// Clears the dock's position on native exit, cancellation, or replacement.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn dock_leave() {
    tell_dock(|| None);
}

#[cfg(any(windows, target_os = "macos"))]
fn tell_dock(at: impl FnOnce() -> Option<Point<Points>>) {
    if let Some(sample) = DOCK.with_borrow(Weak::upgrade)
        && sample.point.load(Relaxed) != BLOCKED
    {
        sample.tell(at());
    }
}

#[cfg(test)]
#[path = "attention_tests.rs"]
mod tests;
