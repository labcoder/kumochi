//! Motion tokens and the shared reveal of the peek and Chat surfaces.

use std::cell::{Cell, RefCell};
use std::hash::{BuildHasher, RandomState};
use std::rc::Rc;
use std::time::Duration;

use kumochi_shell_core::presence::geometry::peek::Visibility;
use kumochi_shell_core::presence::kumo::Motion;
use nsh_core::animation::{AnimationOp, Driver, Easing, Finished, Graph};
use nsh_core::element::{
    AnimatedNode, AnimatedValue, Memo, Signal, Spring, Timing, animated_value, computed, effect,
    next_frame, reduce_motion, signal, spawn, timer_until, untracked,
};
use nsh_core::time::now;

use crate::platform::shell::DockGeometry;
use crate::platform::{Aids as _, Os};
use crate::ui::kumo::Preset;

/// Settling the bar's state light, in milliseconds.
pub(crate) const LIGHT_MS: f32 = 120.0;

const SURFACE_MS: f32 = 150.0;
const GROW_EASING: Easing = Easing::EaseOut;
const SHRINK_EASING: Easing = Easing::EaseIn;
const PANEL_COPY_START: f32 = 0.9375;
const KUMO_PILL_CONTACT: f32 = 0.1875;
const WELCOME_ARRIVAL_MS: f32 = 240.0;
const WELCOME_ARRIVAL_SCALE: f32 = 0.9;
/// Shorter than the pump's wait before it closes Welcome, so the fade ends in view.
const WELCOME_DEPARTURE_MS: f32 = 240.0;
/// How far Kumo drifts toward the dock on each axis as it leaves, in points.
const WELCOME_DEPARTURE_DRIFT: f32 = 28.0;
const WELCOME_DEPARTURE_SCALE: f32 = 0.6;

/// The window: 0.44 s, 0.84.
pub(crate) fn window() -> Spring {
    Spring::new(440.0).damping_ratio(0.84)
}

/// The art alone settles once, when it first has something to show on this Welcome visit.
pub(super) fn welcome_arrival(displayable: impl Fn() -> bool + 'static) -> AnimatedValue {
    let scale = animated_value(if untracked(reduce_motion) {
        1.0
    } else {
        WELCOME_ARRIVAL_SCALE
    });
    let arrived = Cell::new(false);
    effect(move || {
        let ready = displayable();
        if reduce_motion() || (!ready && arrived.get()) {
            scale.set(1.0);
        } else if !arrived.get() {
            scale.set(WELCOME_ARRIVAL_SCALE);
            if ready {
                drop(scale.timing(1.0, WELCOME_ARRIVAL_MS, GROW_EASING));
            }
        }
        if ready {
            arrived.set(true);
        }
    });
    scale
}

/// Kumo leaving Welcome for the dock: its slot's offset across and down, its scale and its
/// opacity. Once per mount, when `leaving` first says which way the dock lies and the window
/// shows; reduced motion only fades.
pub(super) fn welcome_departure(
    leaving: impl Fn() -> Option<[i8; 2]> + 'static,
    visible: Memo<bool>,
) -> [AnimatedValue; 4] {
    let [across, down, opacity] = [0.0, 0.0, 1.0].map(animated_value);
    let scale = animated_value(1.0);
    let left = Cell::new(false);
    effect(move || {
        let Some(toward) = leaving() else {
            return;
        };
        if left.replace(true) || !visible.get_untracked() {
            return;
        }
        if untracked(reduce_motion) {
            drop(opacity.timing(0.0, LIGHT_MS, Easing::Linear));
            return;
        }
        let [x, y] = toward.map(|axis| f32::from(axis) * WELCOME_DEPARTURE_DRIFT);
        for (value, to) in [
            (across, x),
            (down, y),
            (scale, WELCOME_DEPARTURE_SCALE),
            (opacity, 0.0),
        ] {
            drop(value.timing(to, WELCOME_DEPARTURE_MS, SHRINK_EASING));
        }
    });
    [across, down, scale, opacity]
}

/// The Greeting's eyes lift and settle on the existing arrival driver.
pub(super) fn greeting_expression(arrival: &AnimatedValue) -> AnimatedNode {
    arrival.interpolate(
        &[WELCOME_ARRIVAL_SCALE, 0.936, 0.980, 1.0],
        &[0.0, 1.0, 1.0, 0.0],
    )
}

async fn guide_glance(look: AnimatedValue) {
    drop(look.timing(1.0, 120.0, Easing::EaseInOut));
    timer_until(now() + Duration::from_millis(840)).await;
    drop(look.timing(0.0, 120.0, Easing::EaseInOut));
}

pub(super) fn welcome_idle(visible: Memo<bool>) -> (AnimatedValue, AnimatedNode, AnimatedValue) {
    const HALF_BREATH: Duration = Duration::from_millis(560);
    let float = animated_value(0.0);
    let blink = animated_value(1.0);
    let look = animated_value(0.0);
    let introduced = Cell::new(false);
    let jitter = RandomState::new();
    effect(move || {
        let visible = visible.get();
        let reduced = reduce_motion();
        let first_show = visible && !introduced.replace(true);
        if !visible || reduced {
            float.set(0.0);
            blink.set(1.0);
            look.set(0.0);
            return;
        }
        let jitter = jitter.clone();
        let mut blink_at = now();
        spawn(async move {
            let breathe = |to| {
                drop(float.timing_with(to, Timing::new(560.0, Easing::EaseInOut).frame_rate(24.0)));
            };
            if first_show {
                timer_until(blink_at + Duration::from_millis(280)).await;
                guide_glance(look).await;
            }
            timer_until(blink_at + Duration::from_millis(480)).await;
            breathe(-3.0);
            timer_until(now() + HALF_BREATH).await;
            breathe(0.0);
            let mut beat = 0_u64;
            let mut jitter_ms = 0;
            loop {
                jitter_ms = (jitter_ms + 375 + jitter.hash_one(beat) % 2251) % 3001;
                let gap = Duration::from_millis(3000 + jitter_ms);
                beat = beat.wrapping_add(1);
                timer_until(blink_at + gap.saturating_sub(HALF_BREATH)).await;
                breathe(-3.0);
                timer_until(blink_at + gap).await;
                blink_at = now();
                breathe(0.0);
                blink.set(0.0);
                drop(blink.timing_with(1.0, Timing::new(160.0, Easing::Linear).frame_rate(60.0)));
                if beat.is_multiple_of(3) {
                    timer_until(blink_at + Duration::from_millis(180)).await;
                    guide_glance(look).await;
                }
            }
        });
    });
    (
        float,
        blink.interpolate(&[0.0, 0.38, 1.0], &[1.0, 0.18, 1.0]),
        look,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Hidden,
    Rest,
    Peek,
    Panel,
}

/// Two coordinates of one picture: how far it is from the bar, and how much of that
/// distance belongs to the panel. Direct bar-to-panel travel never visits the peek.
#[derive(Clone, Copy, PartialEq)]
struct Picture {
    visible: f32,
    panel: f32,
    words: f32,
}

impl Target {
    fn from_geometry(g: Option<DockGeometry>) -> Self {
        match g
            .filter(|g| g.preview.is_none())
            .map(|g| (g.panel, g.visibility))
        {
            Some((Some(_), _)) => Self::Panel,
            Some((_, Some(Visibility::Open))) => Self::Peek,
            Some((_, Some(Visibility::Rest))) => Self::Rest,
            _ => Self::Hidden,
        }
    }

    fn picture(self) -> Picture {
        let peek = self == Self::Peek;
        let panel = self == Self::Panel;
        Picture {
            visible: f32::from(peek || panel),
            panel: f32::from(panel),
            words: f32::from(peek),
        }
    }
}

impl Picture {
    fn at(self, visible: f32, panel: f32, target: Target, motion: Motion) -> Self {
        let panel = panel.clamp(0.0, visible);
        let words = if motion == Motion::Reduced {
            visible - panel
        } else {
            (2.0 * visible - 1.0).min(1.0 - panel / 0.4).max(0.0)
        };
        Self {
            visible,
            panel,
            words: if target == Target::Peek {
                words
            } else {
                words.min(self.words)
            },
        }
    }

    fn panel_content(self, motion: Motion) -> f32 {
        if motion == Motion::Reduced {
            self.panel
        } else {
            fraction(self.panel, PANEL_COPY_START, 1.0)
        }
    }
}

const PROGRESS: u32 = 1;

struct SurfaceTiming {
    graph: Graph,
    finished: Vec<Finished>,
}

impl SurfaceTiming {
    fn new() -> Self {
        let mut timing = Self {
            graph: Graph::default(),
            finished: Vec::new(),
        };
        timing.graph.apply(
            AnimationOp::CreateValue {
                node: PROGRESS,
                value: 0.0,
            },
            &mut timing.finished,
        );
        timing
    }

    fn reset(&mut self) {
        self.finished.clear();
        self.graph.set(PROGRESS, 0.0, &mut self.finished);
    }

    fn aim(&mut self, start: Picture, target: Target, motion: Motion, at: f64, g: DockGeometry) {
        let (duration_ms, easing) = match motion {
            Motion::Reduced => (LIGHT_MS, Easing::Linear),
            Motion::Full => {
                let area = |p| {
                    let [_, _, width, height, _] =
                        surface_bounds(g, layout(p, target, Motion::Full));
                    width * height
                };
                let easing = if area(target.picture()) > area(start) {
                    GROW_EASING
                } else {
                    SHRINK_EASING
                };
                (SURFACE_MS, easing)
            }
        };
        // A new segment starts now at the last published picture, not at the old driver's timestamp.
        self.reset();
        self.graph.apply(
            AnimationOp::Start {
                node: PROGRESS,
                animation: PROGRESS,
                driver: Driver::Timing {
                    to: 1.0,
                    duration_ms,
                    easing,
                    delay_ms: 0.0,
                    frame_rate: None,
                },
            },
            &mut self.finished,
        );
        self.graph.tick(at, &mut self.finished);
    }

    fn step(&mut self, start: Picture, target: Target, motion: Motion, at: f64) -> Picture {
        self.graph.tick(at, &mut self.finished);
        let end = target.picture();
        let progress = self
            .graph
            .value(PROGRESS)
            .expect("the reveal owns its progress");
        if !self.graph.is_animating() {
            end
        } else if progress <= 0.0 {
            start
        } else {
            start.at(
                between(start.visible, end.visible, progress),
                between(start.panel, end.panel, progress),
                target,
                motion,
            )
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ComposerFrame {
    pub(crate) glass: [f32; 5],
    pub(crate) panel: [f32; 5],
    pub(crate) opacity: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct KumoTravel {
    pub(crate) glass: (f32, f32),
    pub(crate) body: (f32, f32),
}

/// The bounds, Kumo and both surfaces' copy read the same reversible journey.
#[derive(Clone, Copy)]
pub(crate) struct Reveal {
    geometry: Signal<Option<DockGeometry>>,
    picture: Signal<Picture>,
    target: Memo<Target>,
    motion: Memo<Motion>,
    pub(crate) preparing: Option<Signal<Option<u64>>>,
    pub(crate) panel_hover: Signal<Option<u64>>,
    pub(crate) panel_pointer: super::attention::Pointer,
    pub(crate) bounds: Memo<Option<[f32; 5]>>,
}

impl Reveal {
    pub(crate) fn new(geometry: Signal<Option<DockGeometry>>, preset: Option<Preset>) -> Self {
        let motion = computed(move || {
            if preset.is_some_and(|p| p.still) || reduce_motion() {
                Motion::Reduced
            } else {
                Motion::Full
            }
        });
        let target = computed(move || Target::from_geometry(geometry.get()));
        let placement = computed(move || geometry.get().map(|g| (g.position, g.area, g.scale)));
        let previous = Cell::new(placement.get_untracked());
        let picture = signal(target.get_untracked().picture());
        let preparing = Os::GROW_AFTER_ADMISSION.then(|| signal(None));
        let timing = Rc::new(RefCell::new(SurfaceTiming::new()));
        let epoch = now();
        effect(move || {
            let target = target.get();
            let motion = motion.get();
            let display = placement.get();
            let moved = previous.replace(display) != display;
            let start = picture.get_untracked();
            let end = target.picture();
            let Some(g) = geometry
                .get_untracked()
                .filter(|_| !moved && target != Target::Hidden && start != end)
            else {
                timing.borrow_mut().reset();
                if start != end {
                    picture.set(end);
                }
                return;
            };
            if target == Target::Panel
                && motion == Motion::Full
                && preparing.is_some_and(|pending| pending.get() == g.panel)
            {
                return;
            }
            timing.borrow_mut().aim(
                start,
                target,
                motion,
                now().duration_since(epoch).as_secs_f64(),
                g,
            );
            let timing = Rc::clone(&timing);
            spawn(async move {
                loop {
                    let at = next_frame().await;
                    let next = timing.borrow_mut().step(
                        start,
                        target,
                        motion,
                        at.duration_since(epoch).as_secs_f64(),
                    );
                    if next == end {
                        picture.set(end);
                        break;
                    }
                    if picture.get_untracked() != next {
                        picture.set(next);
                    }
                }
            });
        });
        let bounds = computed(move || {
            let g = geometry.get().filter(|g| g.preview.is_none())?;
            let p = picture.get();
            let target = target.get();
            // An asked surface has its starting bounds before it moves (the bar's, or the whole
            // card's under reduced motion), so its first layout is not a moving frame's.
            let asked = matches!(target, Target::Peek | Target::Panel);
            if target == Target::Hidden || (p.visible <= 0.0 && !asked) {
                return None;
            }
            Some(surface_bounds(g, layout(p, target, motion.get())))
        });
        Self {
            geometry,
            picture,
            target,
            motion,
            preparing,
            panel_hover: signal(None),
            panel_pointer: signal(None),
            bounds,
        }
    }

    pub(crate) fn reduced(self) -> bool {
        self.motion.get() == Motion::Reduced
    }

    pub(crate) fn open(self) -> bool {
        self.target.get() == Target::Peek
    }

    pub(crate) fn card_at_rest(self) -> bool {
        let target = Target::from_geometry(self.geometry.get());
        matches!(target, Target::Peek | Target::Panel) && self.picture.get() == target.picture()
    }

    pub(crate) fn preset_placed(self, preset: Preset) -> bool {
        self.target.get()
            == if preset.bar {
                Target::Rest
            } else {
                Target::Peek
            }
    }

    pub(crate) fn panel_requested(self) -> bool {
        self.target.get() == Target::Panel
    }

    pub(crate) fn panel_at_rest(self) -> bool {
        self.panel_requested()
            && self.picture.get() == Target::Panel.picture()
            && self.panel_hover.get() != self.geometry.get().and_then(|g| g.panel)
    }

    pub(crate) fn panel_content(self) -> f32 {
        self.picture.get().panel_content(self.motion.get())
    }

    pub(crate) fn composer_frame(self) -> Option<ComposerFrame> {
        let glass = self.bounds.get()?;
        let g = self.geometry.get()?;
        Some(ComposerFrame {
            glass,
            panel: g.local_shape(g.shapes.panel()),
            opacity: self.panel_content(),
        })
    }

    /// How many times its usual text the placed peek has room for.
    pub(crate) fn text(self) -> f32 {
        self.geometry
            .with(|g| g.map_or(1.0, |g| g.area.text.factor()))
    }

    pub(crate) fn visible(self) -> f32 {
        self.picture.get().visible
    }

    /// The body is in its header slot while the tabs can show, and meets the pill before the
    /// overlay retires it. Both fractions follow the current picture through interruptions.
    pub(crate) fn kumo_travel(self) -> KumoTravel {
        let p = self.picture.get();
        let motion = self.motion.get();
        let (travel, header) = layout(p, self.target.get(), motion);
        let body = if motion == Motion::Reduced || header <= 0.0 {
            (travel, header)
        } else {
            let from_pill = fraction(travel, KUMO_PILL_CONTACT, PANEL_COPY_START);
            let along_panel = fraction(p.panel, KUMO_PILL_CONTACT, PANEL_COPY_START);
            let at_header = (p.panel / PANEL_COPY_START).max(header).min(1.0);
            (
                between(travel, from_pill, header).max(along_panel),
                at_header,
            )
        };
        KumoTravel {
            glass: (travel, header),
            body,
        }
    }

    pub(crate) fn words(self) -> f32 {
        self.picture.get().words
    }
}

fn fraction(value: f32, from: f32, to: f32) -> f32 {
    ((value - from) / (to - from)).clamp(0.0, 1.0)
}

fn surface_bounds(g: DockGeometry, (travel, header): (f32, f32)) -> [f32; 5] {
    let pill = g.local_shape(g.shapes.pill());
    let card = g.local_shape(g.shapes.card());
    let panel = g.local_shape(g.shapes.panel());
    std::array::from_fn(|i| between(pill[i], between(card[i], panel[i], header), travel))
}

fn layout(p: Picture, target: Target, motion: Motion) -> (f32, f32) {
    if motion == Motion::Reduced {
        let header = target == Target::Panel || target == Target::Rest && p.panel > 0.0;
        (1.0, f32::from(header))
    } else {
        (
            p.visible,
            if p.visible > 0.0 {
                p.panel / p.visible
            } else {
                0.0
            },
        )
    }
}

/// Keeps even a fractional-DPI endpoint bit-for-bit the placed shape.
#[expect(clippy::float_cmp, reason = "one is the exact settled pose")]
pub(crate) fn between(start: f32, end: f32, fraction: f32) -> f32 {
    if fraction == 1.0 {
        end
    } else {
        start + (end - start) * fraction
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumochi_shell_core::presence::geometry::Position;

    fn dock() -> DockGeometry {
        DockGeometry::new(Position::TopCenter, [0, 0, 2560, 1392], 1.0, None)
            .expect("room for all three surfaces")
    }

    #[test]
    fn surfaces_grow_quickly_and_shrink_gradually_in_150_ms() {
        for (from, to) in [
            (Target::Rest, Target::Peek),
            (Target::Peek, Target::Panel),
            (Target::Rest, Target::Panel),
            (Target::Panel, Target::Peek),
            (Target::Panel, Target::Rest),
            (Target::Peek, Target::Rest),
        ] {
            let start = from.picture();
            let end = to.picture();
            let mut motion = SurfaceTiming::new();
            motion.aim(start, to, Motion::Full, 0.0, dock());
            let halfway = motion.step(start, to, Motion::Full, 0.075);
            let (from_value, value, to_value) = if from == Target::Panel || to == Target::Panel {
                (start.panel, halfway.panel, end.panel)
            } else {
                (start.visible, halfway.visible, end.visible)
            };
            let progress = (value - from_value) / (to_value - from_value);
            if to_value > from_value {
                assert!(progress > 0.5 && progress < 1.0, "growth: {progress}");
            } else {
                assert!(progress > 0.0 && progress < 0.5, "shrink: {progress}");
            }
            assert!(motion.step(start, to, Motion::Full, 0.149) != end);
            assert!(motion.step(start, to, Motion::Full, 0.150) == end);
        }
    }

    #[test]
    fn reopening_between_frames_restarts_from_the_picture_on_screen() {
        let panel = Target::Panel;
        let rest = Target::Rest;
        let mut motion = SurfaceTiming::new();
        motion.aim(panel.picture(), rest, Motion::Full, 0.0, dock());
        let shown = motion.step(panel.picture(), rest, Motion::Full, 0.075);
        assert!((0.0..1.0).contains(&shown.panel));

        motion.aim(shown, panel, Motion::Full, 0.083, dock());
        assert!(motion.step(shown, panel, Motion::Full, 0.083) == shown);
        let next = motion.step(shown, panel, Motion::Full, 0.099);
        assert!(next.panel > shown.panel && next.panel < 1.0);
        assert!(next.panel_content(Motion::Full) >= shown.panel_content(Motion::Full));
        assert!(motion.step(shown, panel, Motion::Full, 0.232) != panel.picture());
        assert!(motion.step(shown, panel, Motion::Full, 0.233) == panel.picture());
    }

    #[test]
    fn from_the_bar_the_panel_takes_one_path_without_flashing_the_hint() {
        let rest = Target::Rest.picture();
        let panel = Target::Panel;
        let mut timing = SurfaceTiming::new();
        timing.aim(rest, panel, Motion::Full, 0.0, dock());
        let mut before_seating = false;
        let mut fading_in = false;
        for ms in (5..=150).step_by(5) {
            let p = timing.step(rest, panel, Motion::Full, f64::from(ms) / 1000.0);
            assert_eq!(p.words.to_bits(), 0);
            assert_eq!(
                p.visible.to_bits(),
                p.panel.to_bits(),
                "never visits the peek"
            );
            let opacity = p.panel_content(Motion::Full);
            if p.visible <= 0.9375 {
                assert_eq!(opacity.to_bits(), 0);
                before_seating = true;
            } else if p.visible < 1.0 {
                assert!(opacity > 0.0 && opacity < 1.0);
                fading_in = true;
            }
        }
        assert!(before_seating && fading_in);
        let closing = panel
            .picture()
            .at(0.96875, 0.96875, Target::Rest, Motion::Full);
        assert_eq!(
            closing.panel_content(Motion::Full).to_bits(),
            0.5_f32.to_bits()
        );
        let reversed = closing.at(0.96875, 0.96875, panel, Motion::Full);
        assert_eq!(
            reversed.panel_content(Motion::Full).to_bits(),
            closing.panel_content(Motion::Full).to_bits()
        );
        assert_eq!(
            panel
                .picture()
                .at(0.9375, 0.9375, Target::Rest, Motion::Full)
                .panel_content(Motion::Full)
                .to_bits(),
            0
        );
    }
}
