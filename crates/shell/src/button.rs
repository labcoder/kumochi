//! The shell's button, Buttons v2: five kinds, each drawn from `kumochi_shell_core::button`, the
//! tokens `NativeShell`'s button reads too. A change of state eases from what is on screen to the
//! new face, requesting frames only while it runs; a button at rest draws no frames.
//!
//! Interaction, focus, keyboard activation and accessibility are `gpui_kit::base::Button`'s; this
//! adds the look and the motion. Enter and Space click without any motion.

use std::time::Instant;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::{Disableable, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, BoxShadow, ClickEvent, Div, ElementId, Entity,
    FocusHandle, FontWeight, Hsla, InteractiveElement, Interactivity, IntoElement, MouseButton,
    ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, StyleRefinement, Styled,
    Transformation, Window, div, linear_color_stop, linear_gradient, percentage, point, px,
    relative,
};
use kumochi_shell_core::button::{
    self as tokens, DAY, DISABLED_WEIGHT, DUSK, Face, Kind, LABEL_WEIGHT, Palette, Rgba, Shadow,
    Size, motion,
};

/// Whether a button takes activation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Availability {
    Ready,
    /// Shown disabled; takes nothing.
    Disabled,
    /// Keeps its look and width, with a spinner for its label; takes nothing meanwhile.
    Loading,
}

/// A Buttons v2 button.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    base: gpui_kit::base::Button,
    label: SharedString,
    /// What a screen reader says, when not the label.
    spoken: Option<SharedString>,
    kind: Kind,
    size: Size,
    availability: Availability,
    focus: Option<FocusHandle>,
    children: Vec<AnyElement>,
}

impl Button {
    /// A button of `kind` that reads `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: Kind) -> Self {
        let id = id.into();
        Self {
            base: gpui_kit::base::Button::new(id.clone()),
            id,
            label: label.into(),
            spoken: None,
            kind,
            size: Size::Default,
            availability: Availability::Ready,
            focus: None,
            children: Vec::new(),
        }
    }

    /// The dense size, for headers, rows and the message box.
    #[must_use]
    pub fn compact(mut self) -> Self {
        self.size = Size::Compact;
        self
    }

    /// Keeps its width and shows a spinner instead of its label; takes no activation meanwhile.
    #[must_use]
    pub fn loading(mut self) -> Self {
        if self.availability == Availability::Ready {
            self.availability = Availability::Loading;
        }
        self
    }

    /// Runs `handler` on a click, Enter or Space.
    #[must_use]
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.base = self.base.on_click(handler);
        self
    }

    /// Uses the caller's focus handle.
    #[must_use]
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// Its place in keyboard traversal.
    #[must_use]
    pub fn tab_index(mut self, index: isize) -> Self {
        self.base = self.base.tab_index(index);
        self
    }

    /// What a screen reader says instead of the label.
    #[must_use]
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.spoken = Some(label.into());
        self
    }
}

impl Disableable for Button {
    /// Takes no pointer or keyboard activation, and shows it.
    fn disabled(mut self, disabled: bool) -> Self {
        if disabled {
            self.availability = Availability::Disabled;
        } else if self.availability == Availability::Disabled {
            self.availability = Availability::Ready;
        }
        self
    }
}

impl std::fmt::Debug for Button {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Button")
            .field("kind", &self.kind)
            .field("size", &self.size)
            .field("availability", &self.availability)
            .finish_non_exhaustive()
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Button {}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Button {
    #[expect(
        refining_impl_trait,
        reason = "the concrete base button lets a test read what accessibility gets"
    )]
    fn render(self, window: &mut Window, cx: &mut App) -> gpui_kit::base::Button {
        let palette = if cx.theme().mode.is_dark() {
            &DUSK
        } else {
            &DAY
        };
        let pace = if cx.reduce_motion() {
            Pace::Reduced
        } else {
            Pace::Full
        };
        let held = window.use_keyed_state(self.id.clone(), cx, |_, cx| Held {
            motion: Motion::default(),
            focus: cx.focus_handle(),
        });
        let focus = self.focus.unwrap_or_else(|| held.read(cx).focus.clone());
        let disabled = self.availability == Availability::Disabled;
        let loading = self.availability == Availability::Loading;
        let ready = self.availability == Availability::Ready;
        let (pose, moving, state) = held.update(cx, |Held { motion, .. }, _| {
            if !ready {
                // It hears no pointer meanwhile, so it comes back at rest, not in a stale hover.
                motion.hovered = false;
                motion.pressed = false;
            }
            let state = motion.state(self.availability);
            let (pose, moving) = motion.step(
                state,
                Pose::of(palette, self.kind, state, pace),
                pace,
                Instant::now(),
            );
            (pose, moving, state)
        });
        let underline = self.kind == Kind::Link && matches!(state, State::Hover | State::Pressed);
        if moving {
            window.request_animation_frame();
        }
        let ring = !disabled && focus.is_focused(window) && window.last_input_was_keyboard();
        let face = pose.face;
        let metrics = self.size.metrics();
        let spoken = self.spoken.unwrap_or_else(|| self.label.clone());

        self.base
            .disabled(!ready)
            .accessibility_label(spoken)
            .track_focus(&focus)
            .relative()
            .flex_none()
            .h(px(metrics.height))
            .px(px(self.kind.padding_x(metrics)))
            .text_size(px(tokens::LABEL_SIZE))
            .when(ready, |button| follow_pointer(button, &held))
            .child(chrome(face, pose.scale, metrics.radius).when(disabled, Styled::border_dashed))
            .when(ring, |button| {
                button.child(focus_ring(palette.ring, metrics.radius))
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .whitespace_nowrap()
                    .text_color(hsla(face.label))
                    .font_weight(FontWeight(f32::from(if disabled {
                        DISABLED_WEIGHT
                    } else {
                        LABEL_WEIGHT
                    })))
                    .when(underline, Styled::underline)
                    .when(loading, |label| label.opacity(0.0))
                    .child(self.label)
                    .children(self.children),
            )
            .when(loading, |button| button.child(spinner(face.label)))
    }
}

/// Keeps the motion told where the pointer is and whether it presses.
fn follow_pointer(button: gpui_kit::base::Button, held: &Entity<Held>) -> gpui_kit::base::Button {
    let press = |pressed| {
        let held = held.clone();
        move |cx: &mut App| {
            held.update(cx, |held, cx| {
                if held.motion.pressed != pressed {
                    held.motion.pressed = pressed;
                    cx.notify();
                }
            });
        }
    };
    let (down, up, up_out) = (press(true), press(false), press(false));
    let hover = held.clone();
    button
        .on_hover(move |hovered, _, cx| {
            hover.update(cx, |held, cx| {
                if held.motion.hovered != *hovered {
                    held.motion.hovered = *hovered;
                    cx.notify();
                }
            });
        })
        .on_mouse_down(MouseButton::Left, move |_, _, cx| down(cx))
        .on_mouse_up(MouseButton::Left, move |_, _, cx| up(cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| up_out(cx))
}

/// The fill, edge, top light and depth, drawn under the label. A press shrinks it toward the
/// middle; the label keeps its size.
// shortcut: GPUI has no transform for a div, so the label doesn't sink with the press; it would
// with a scale transform on elements, which NativeShell has.
fn chrome(face: Face, scale: f32, radius: f32) -> Div {
    let inset = relative((1.0 - scale) / 2.0);
    div()
        .absolute()
        .top(inset)
        .bottom(inset)
        .left(inset)
        .right(inset)
        .rounded(px(radius))
        .border_1()
        .border_color(hsla(face.edge))
        .bg(hsla(face.fill))
        .shadow(
            [
                box_shadow(face.shadow),
                BoxShadow {
                    inset: true,
                    ..box_shadow(face.inset)
                },
            ]
            .into_iter()
            .filter(|shadow| shadow.color.a > 0.0)
            .collect::<Vec<_>>(),
        )
        .when(!face.light.is_clear(), |chrome| {
            chrome.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(radius - 1.0))
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(hsla(face.light), 0.0),
                        linear_color_stop(hsla(face.light.faded()), tokens::LIGHT_STOP),
                    )),
            )
        })
}

/// The keyboard focus ring, with a gap that shows the surface under it.
fn focus_ring(color: Rgba, radius: f32) -> impl IntoElement {
    let out = px(-2.0 * tokens::RING);
    div()
        .debug_selector(|| "focus-ring".into())
        .absolute()
        .top(out)
        .bottom(out)
        .left(out)
        .right(out)
        .rounded(px(radius + 2.0 * tokens::RING))
        .border(px(tokens::RING))
        .border_color(hsla(color))
}

/// Turns while loading, at a constant pace; with less motion it holds still.
fn spinner(color: Rgba) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::new(IconName::Loader)
                .small()
                .text_color(hsla(color))
                .with_animation(
                    "spin",
                    Animation::new(std::time::Duration::from_secs_f32(motion::SPIN_MS / 1000.0))
                        .repeat(),
                    |icon, turn| icon.transform(Transformation::rotate(percentage(turn))),
                ),
        )
}

fn hsla(color: Rgba) -> Hsla {
    let [r, g, b, a] = color.channels();
    gpui_kit::Rgba { r, g, b, a }.into()
}

fn box_shadow(shadow: Shadow) -> BoxShadow {
    BoxShadow {
        color: hsla(shadow.color),
        offset: point(px(0.0), px(shadow.y)),
        blur_radius: px(shadow.blur),
        spread_radius: px(0.0),
        inset: false,
    }
}

/// Whether the person asked for less motion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pace {
    Full,
    Reduced,
}

/// What the pointer is doing to the button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Rest,
    Hover,
    Pressed,
    Disabled,
}

/// What the button shows: its face and how far a press has sunk it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    face: Face,
    scale: f32,
}

impl Pose {
    fn of(palette: &Palette, kind: Kind, state: State, pace: Pace) -> Self {
        let faces = palette.faces(kind);
        let (face, scale) = match state {
            State::Rest => (faces.rest, 1.0),
            State::Hover => (faces.hover, 1.0),
            State::Pressed => (
                faces.pressed,
                if pace == Pace::Reduced || !kind.sinks() {
                    1.0
                } else {
                    motion::PRESS_SCALE
                },
            ),
            State::Disabled => (
                Face {
                    fill: Rgba::CLEAR,
                    edge: if kind == Kind::Link {
                        Rgba::CLEAR
                    } else {
                        palette.disabled
                    },
                    label: palette.disabled,
                    light: Rgba::CLEAR,
                    inset: Shadow::NONE,
                    shadow: Shadow::NONE,
                },
                1.0,
            ),
        };
        Self { face, scale }
    }

    /// `self` moved `t` of the way to `to`. Past 1 only the scale overshoots; the face stops
    /// at its end.
    fn toward(self, to: Self, t: f32) -> Self {
        let f = t.min(1.0);
        Self {
            face: Face {
                fill: mix(self.face.fill, to.face.fill, f),
                edge: mix(self.face.edge, to.face.edge, f),
                label: mix(self.face.label, to.face.label, f),
                light: mix(self.face.light, to.face.light, f),
                inset: shadow_toward(self.face.inset, to.face.inset, f),
                shadow: shadow_toward(self.face.shadow, to.face.shadow, f),
            },
            scale: lerp(self.scale, to.scale, t),
        }
    }
}

/// How long a change takes and how it eases.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Timing {
    ms: f32,
    ease: [f32; 4],
}

impl Timing {
    const AT_ONCE: Self = Self {
        ms: 0.0,
        ease: motion::EASE_OUT,
    };

    fn of(from: State, to: State, pace: Pace) -> Self {
        let reduce = pace == Pace::Reduced;
        let eased = |ms| Self {
            ms,
            ease: motion::EASE_OUT,
        };
        match (from, to) {
            (State::Disabled, _) | (_, State::Disabled) => eased(motion::STATE_MS),
            (_, State::Pressed) if reduce => Self::AT_ONCE,
            (_, State::Pressed) => eased(motion::PRESS_MS),
            (State::Pressed, _) if reduce => eased(motion::STATE_MS),
            (State::Pressed, _) => Self {
                ms: motion::RELEASE_MS,
                ease: motion::RELEASE_EASE,
            },
            (_, State::Hover) => eased(motion::HOVER_IN_MS),
            (_, State::Rest) => eased(motion::HOVER_OUT_MS),
        }
    }
}

/// What a button keeps between frames.
struct Held {
    motion: Motion,
    focus: FocusHandle,
}

/// A button's pointer state and the change it is easing through.
#[derive(Debug)]
struct Motion {
    hovered: bool,
    pressed: bool,
    /// What it settles on, once there.
    to: Option<(State, Pose)>,
    from: Pose,
    since: Instant,
    timing: Timing,
}

impl Default for Motion {
    fn default() -> Self {
        let rest = Pose::of(&DAY, Kind::Secondary, State::Rest, Pace::Full);
        Self {
            hovered: false,
            pressed: false,
            to: None,
            from: rest,
            since: Instant::now(),
            timing: Timing::AT_ONCE,
        }
    }
}

impl Motion {
    fn state(&self, availability: Availability) -> State {
        if availability == Availability::Disabled {
            State::Disabled
        } else if availability == Availability::Loading {
            State::Rest
        } else if self.pressed && self.hovered {
            State::Pressed
        } else if self.hovered {
            State::Hover
        } else {
            State::Rest
        }
    }

    /// What to draw at `now` heading for `state`, which looks like `pose`, and whether it is
    /// still moving. A new state starts from what is on screen, so an interrupted change turns
    /// back smoothly.
    fn step(&mut self, state: State, pose: Pose, pace: Pace, now: Instant) -> (Pose, bool) {
        let Some((to_state, to_pose)) = self.to else {
            self.settle(state, pose, now);
            return (pose, false);
        };
        if to_state != state {
            self.from = self.at(to_pose, now);
            self.timing = Timing::of(to_state, state, pace);
            self.since = now;
            self.to = Some((state, pose));
        } else if to_pose != pose {
            self.settle(state, pose, now);
            return (pose, false);
        }
        let elapsed = now.duration_since(self.since).as_secs_f32() * 1000.0;
        if elapsed >= self.timing.ms {
            return (pose, false);
        }
        (self.at(pose, now), true)
    }

    fn settle(&mut self, state: State, pose: Pose, now: Instant) {
        self.to = Some((state, pose));
        self.from = pose;
        self.since = now;
        self.timing = Timing::AT_ONCE;
    }

    fn at(&self, to: Pose, now: Instant) -> Pose {
        let elapsed = now.duration_since(self.since).as_secs_f32() * 1000.0;
        if elapsed >= self.timing.ms {
            return to;
        }
        self.from
            .toward(to, bezier(self.timing.ease, elapsed / self.timing.ms))
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// `a` moved `t` of the way to `b`. A clear end takes the other's colour, so a fill fading in
/// or out doesn't pass through black.
fn mix(from: Rgba, to: Rgba, t: f32) -> Rgba {
    let (mut start, mut end) = (from.channels(), to.channels());
    if from.is_clear() {
        start = [end[0], end[1], end[2], 0.0];
    }
    if to.is_clear() {
        end = [start[0], start[1], start[2], 0.0];
    }
    let bytes = [0, 1, 2, 3].map(|i| byte(lerp(start[i], end[i], t)));
    Rgba(u32::from_be_bytes(bytes))
}

/// A channel in `0.0..=1.0` as a byte.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=255 before the cast"
)]
fn byte(channel: f32) -> u8 {
    (channel.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn shadow_toward(a: Shadow, b: Shadow, t: f32) -> Shadow {
    let clear = |s: Shadow| s.color.is_clear();
    let (a, b) = match (clear(a), clear(b)) {
        (true, false) => (
            Shadow {
                color: a.color,
                ..b
            },
            b,
        ),
        (false, true) => (
            a,
            Shadow {
                color: b.color,
                ..a
            },
        ),
        _ => (a, b),
    };
    Shadow {
        color: mix(a.color, b.color, t),
        y: lerp(a.y, b.y, t).max(0.0),
        blur: lerp(a.blur, b.blur, t).max(0.0),
    }
}

/// CSS `cubic-bezier(x1, y1, x2, y2)` at `x` in `0..=1`.
fn bezier([x1, y1, x2, y2]: [f32; 4], x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let (cx, cy) = (3.0 * x1, 3.0 * y1);
    let (bx, by) = (3.0 * (x2 - x1) - cx, 3.0 * (y2 - y1) - cy);
    let (ax, ay) = (1.0 - cx - bx, 1.0 - cy - by);
    let curve_x = |t: f32| ((ax * t + bx) * t + cx) * t;
    // Bisection: x(t) rises monotonically for control points inside 0..=1.
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..24 {
        let mid = lo.midpoint(hi);
        if curve_x(mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let t = lo.midpoint(hi);
    ((ay * t + by) * t + cy) * t
}

#[cfg(test)]
#[path = "button_tests.rs"]
mod tests;
