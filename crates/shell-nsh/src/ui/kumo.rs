//! Kumo on the dock's peek. The presenter in `kumochi_shell_core::presence::kumo` decides what Kumo
//! shows and when; this turns its pose into the words `kumo.wgsl` draws, finds Kumo's place on the
//! peek and steps the presenter for the view. Nothing here models Kumo a second time. How it
//! works: docs/development/kumo.md.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use kumochi_protocol::message::{KumoRate, KumoStyle};
use kumochi_shell_core::link::LinkState;
use kumochi_shell_core::presence::frame_rate::Focus;
use kumochi_shell_core::presence::geometry::peek::{KUMO_UNITS as BODY, RoundedRect};
use kumochi_shell_core::presence::kumo::{
    Body, DONE, Facts, FrameState, IDLE_BLINK, Mood, Motion, Presenter, Run, Voice, Wake,
    voice_level,
};
use kumochi_shell_core::voice::level::VoiceLevel;

use crate::platform::shell::{DockGeometry, Told};
use crate::ui::motion::{KumoTravel, between};
use crate::ui::theme::{Backdrop, Look, Size};

mod away;
pub(crate) use away::Sheet;
mod cloud;
use cloud::{Cloud, Turn};
mod fallback;
#[cfg(all(test, windows))]
mod mounted_tests;
mod puffs;
mod skylight;
pub(crate) use puffs::display_at;
#[cfg(test)]
pub(crate) use puffs::tests::DISPLAYS;
mod smoke;
use smoke::{Drift, Smoke};
#[cfg(test)]
mod tests;
pub(crate) mod view;

/// Whether a Ready Kumo blinks at rest in the panel's header, where it's ambient. Off for now;
/// the peek still blinks.
const HEADER_BLINKS: bool = false;

/// The drawn body's width over the presenter's cloud's, 1.82 to about 1.6: an offset in the
/// presenter's units times this is the same offset in the drawing's.
const RATIO: f32 = 1.14;

/// The approved rest face: an eye's distance from the middle, its height above the floor and
/// its half width and half height.
const EYE: [f32; 4] = [0.2, 0.4, 0.052, 0.101];

/// Where the presenter's resting light falls in the drawn body, and its radius.
const LIGHT: [f32; 3] = [0.08, 0.62, 0.59];

/// The presenter's pose as `kumo.wgsl`'s words.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Words {
    /// Stretch across and up, lift off the floor, and opacity: how far it stands out of the ground.
    pub(crate) pose: [f32; 4],
    /// Each eye's centre, half width and half height, left then right.
    pub(crate) eyes: [[f32; 4]; 2],
    /// Each eye's lid, smile, droop and signed bend (positive down).
    pub(crate) lids: [[f32; 4]; 2],
    /// The inner light's colour and strength.
    pub(crate) light: [f32; 4],
    /// The inner light's centre and radius, and the rim's strength.
    pub(crate) glow: [f32; 4],
    /// Grey mix, the mouth's opening, the rain and the rain's seconds.
    pub(crate) fx: [f32; 4],
    lid_support: f32,
    drift: f32,
    cloud: Cloud,
    skylight: Option<skylight::Form>,
    fallback: Option<fallback::Pose>,
}

impl Words {
    /// The words in the order `kumo.wgsl` indexes them, first in its one uniform.
    pub(crate) fn packed(self, peek_share: f32) -> [[f32; 4]; 8] {
        let ([mut left, mut right], [left_lid, right_lid]) = (self.eyes, self.lids);
        let support = self.lid_support * peek_share;
        left[3] += support;
        right[3] += support;
        [
            self.pose, left, left_lid, right, right_lid, self.light, self.glow, self.fx,
        ]
    }
}

/// The words for `pose`. A place is its rest in the drawing plus the pose's offset from
/// [`FrameState::IDLE`], and a size is its rest times the pose's ratio to it, so the idle pose
/// is exactly the approved rest face. `blush` and each eye's `sparkle` have no word: the
/// presenter never sets them.
pub(crate) fn words(pose: &FrameState) -> Words {
    let idle = FrameState::IDLE;
    let eyes = [0, 1].map(|i| {
        let (eye, rest) = (pose.eyes[i], idle.eyes[i]);
        [
            eye.side * EYE[0] + (eye.center.x - rest.center.x) * RATIO,
            EYE[1] + (eye.center.y - rest.center.y) * RATIO,
            EYE[2] * (eye.half_w / rest.half_w),
            EYE[3] * (eye.half_h / rest.half_h),
        ]
    });
    let [red, green, blue] = pose.glow_rgb();
    Words {
        pose: [
            pose.body_scale.x,
            pose.body_scale.y,
            pose.body_lift * RATIO,
            pose.opacity,
        ],
        eyes,
        lids: pose
            .eyes
            .map(|eye| [eye.lid, eye.smile, eye.droop, eye.lid_bend * RATIO]),
        light: [red, green, blue, pose.glow_k],
        glow: [
            LIGHT[0] + (pose.glow_pos.x - idle.glow_pos.x) * RATIO,
            LIGHT[1] + (pose.glow_pos.y - idle.glow_pos.y) * RATIO,
            LIGHT[2] * (pose.glow_r / idle.glow_r),
            pose.rim_k,
        ],
        fx: [1.0 - pose.saturation, pose.mouth, pose.rain, pose.rain_secs],
        lid_support: 0.0,
        drift: 0.0,
        cloud: Cloud::default(),
        skylight: None,
        fallback: None,
    }
}

/// How deep Kumo's floor sits in the card, in body units: 6 points at the peek's 64.
const SINK: f32 = 6.0 / 35.0;

/// The crown at its tallest pose above the floor, in body units: stretched and at a hop's top.
const HEAD: f32 = 1.23;

/// The body at its widest pose, half across, and at its lowest below the floor, in body units:
/// the right lobe's edge, 0.9165, at the breath's widest, 1.0096 across, and Failed's sag.
const SPREAD: [f32; 2] = [0.93, 0.06];

/// The box the shader draws around Kumo, in body units from the floor's centre: its half width,
/// its rise and its drop. The light fades to nothing inside it.
const BOX: [f32; 3] = [2.1, 2.4, 1.1];
const CLOUD_BOX: [f32; 3] = [1.38, 1.79, 0.78];
const HEADER_UNIT: f32 = 40.0 / BODY;
/// Where Kumo's floor sits in an open panel, from the side the layout starts at and from the top.
/// Text size doesn't move him.
const HEADER_FLOOR: [f32; 2] = [40.0, 41.0];
/// The width at that side of the panel that Kumo stands in, with the gap to what is beside him.
pub(crate) const HEADER_ROOM: f32 = 68.0;

const PUFF_WIDTH: f32 = 15.0;
const PUFF_SCALE: f32 = 1.5;
const PUFF_WOBBLE: f32 = 2.0;

/// Where Kumo and the trail go in the overlay, in points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Place {
    /// The box the shader draws: left, top, width and height. Nothing where the window can't
    /// hold the whole body: then only the card's word shows.
    pub(crate) frame: [f32; 4],
    /// In the box: the floor's centre, the points in a body unit, and the card's top above the
    /// floor in units.
    pub(crate) k: [f32; 4],
    /// How far the box rises above the floor, in units.
    pub(crate) reach: f32,
    /// The trail's three puffs, each a floor centre in the box, the points in its unit and alpha.
    pub(crate) puffs: [[f32; 4]; 3],
    /// The card: left, top and width.
    pub(crate) card: [f32; 3],
    peek_share: f32,
    header: f32,
}

impl Place {
    /// Whether the cloud has a box to draw in.
    pub(crate) fn drawn(self) -> bool {
        self.frame[2] > 0.0
    }

    /// The words the shader places by, in the order `kumo.wgsl` indexes them after the pose's.
    fn packed(self, style: KumoStyle, pose: Words) -> [[f32; 4]; 5] {
        let [near, mid, far] = smoke::sample(self.puffs, pose.drift);
        let projection = match (style, pose.skylight) {
            (KumoStyle::Current, _) => [self.reach, 0.0, 0.0, 0.0],
            (KumoStyle::Skylight, Some(form)) => {
                let [yaw, pitch, ..] = pose.cloud.packed();
                [yaw, pitch, form.phase, form.overcast]
            }
            _ => pose.cloud.packed(),
        };
        [self.k, projection, near, mid, far]
    }

    /// The same picture with the body at `body` instead of on its perch: the box moves with it at
    /// its own size, its shadow and light leave the perch, and the trail fades.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a place on the overlay fits layout points"
    )]
    fn lifted(self, body: Body, geometry: DockGeometry) -> Self {
        if !self.drawn() {
            return self;
        }
        let [left, top, width, height] = self.frame;
        let [x, y, unit, perch] = self.k;
        let scale = f64::from(geometry.scale);
        let home = [left + x, top + y];
        let [across, down] = [0, 1].map(|i| {
            let at = (body.floor[i] - f64::from(geometry.envelope[i])) / scale;
            at as f32 - home[i]
        });
        let away = across.hypot(down);
        let held = (body.width / scale) as f32 / BODY;
        let trail = (1.0 - away / TRAIL_FADE).max(0.0);
        Self {
            frame: [left + across, top + down, width, height],
            k: [x, y, held, (perch * unit - away) / held],
            puffs: self
                .puffs
                .map(|[x, y, unit, alpha]| [x - across, y - down, unit, alpha * trail]),
            ..self
        }
    }

    /// The same picture with his body out of sight, for where he isn't drawn: the trail stays.
    fn vacated(self) -> Self {
        let [_, y, unit, perch] = self.k;
        Self {
            k: [NOBODY, y, unit, perch],
            ..self
        }
    }

    /// Whether nothing shows in it: his body is out of sight and so is the trail.
    fn empty(self) -> bool {
        self.k[0] <= NOBODY && self.puffs.iter().all(|[.., alpha]| *alpha <= 0.0)
    }
}

/// Where in its box a body is that nobody sees.
const NOBODY: f32 = -1e5;

/// How far, in points, Kumo leaves his perch before the trail is gone.
pub(crate) const TRAIL_FADE: f32 = 24.0;

/// Kumo as he rests on the open peek, which is what a press can take; none where the peek isn't
/// open or has no room for him.
pub(crate) fn pull_body(geometry: DockGeometry) -> Option<Body> {
    body_at(geometry.peek_open().then_some(geometry)?, 1.0)
}

/// Kumo as he goes into the bar of a closed dock; none while the panel or a preview shows.
pub(crate) fn bar_body(geometry: DockGeometry) -> Option<Body> {
    let closed = geometry.visibility.is_some()
        && !geometry.peek_open()
        && geometry.panel.is_none()
        && geometry.preview.is_none();
    body_at(closed.then_some(geometry)?, 0.0)
}

/// Kumo `travel` of the way from the bar to the peek.
fn body_at(geometry: DockGeometry, travel: f32) -> Option<Body> {
    let step = (travel, 0.0);
    let place = DockPlacement::new(geometry, None, false, BOX)?.at(KumoTravel {
        glass: step,
        body: step,
    });
    let scale = f64::from(geometry.scale);
    place.drawn().then(|| Body {
        floor: [0, 1].map(|i| {
            f64::from(geometry.envelope[i]) + f64::from(place.frame[i] + place.k[i]) * scale
        }),
        width: f64::from(place.k[2] * BODY) * scale,
    })
}

/// The fixed shader box and perches for one dock placement. The body and puffs move inside it,
/// so a renderer still showing its last bitmap never stretches it to a different aspect ratio.
#[derive(Clone, Copy, PartialEq)]
struct DockPlacement {
    frame: [f32; 4],
    window: [f32; 2],
    card: [f32; 3],
    bar: [f32; 2],
    peek: [f32; 2],
    head: [f32; 2],
    near: [[f32; 2]; 2],
    peek_unit: f32,
}

impl DockPlacement {
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the layout's direction, as the platform gives it"
    )]
    fn new(
        geometry: DockGeometry,
        width: Option<f32>,
        rtl: bool,
        [side, up, down]: [f32; 3],
    ) -> Option<Self> {
        let local = |rect| geometry.local_shape(RoundedRect { rect, radius: 0.0 });
        let [square_left, _, square_width, ..] = local(geometry.shapes.kumo());
        let width = width.unwrap_or(square_width);
        if !width.is_finite() || width <= 0.0 {
            return None;
        }
        let [left, top, card_width, card_height, _] = geometry.local_shape(geometry.shapes.card());
        let [x, y, w, h, _] = geometry.local_shape(geometry.shapes.pill());
        let [_, _, window_width, window_height, _] = local(geometry.envelope);
        let [px, py, pw, ph, _] = geometry.local_shape(geometry.shapes.panel());
        let peek_unit = width / BODY;
        let bar = [x + w / 2.0, y + h / 2.0];
        let peek = [
            square_left + square_width / 2.0,
            (top + SINK * peek_unit).max(HEAD * peek_unit),
        ];
        let lead = HEADER_FLOOR[0].min(pw * 0.5);
        let head = [
            px + if rtl { pw - lead } else { lead },
            py + HEADER_FLOOR[1].min(ph),
        ];
        let card_near = if bar[1] < top {
            [peek[0], peek[1] - 1.014 * peek_unit]
        } else if bar[1] > top + card_height {
            [peek[0], top + card_height]
        } else if bar[0] < left {
            [left, top + card_height / 2.0]
        } else {
            [left + card_width, top + card_height / 2.0]
        };
        let panel_near = [bar[0].clamp(px, px + pw), bar[1].clamp(py, py + ph)];
        let unit = peek_unit.max(HEADER_UNIT);
        let mut edges = [
            bar[0].min(peek[0]).min(head[0]) - side * unit,
            bar[1].min(peek[1]).min(head[1]) - up * unit,
            bar[0].max(peek[0]).max(head[0]) + side * unit,
            bar[1].max(peek[1]).max(head[1]) + down * unit,
        ];
        let pad = PUFF_WOBBLE + 1.6 * PUFF_WIDTH * PUFF_SCALE / BODY;
        for [x, y] in [bar, card_near, panel_near] {
            edges = [
                edges[0].min(x - pad),
                edges[1].min(y - pad),
                edges[2].max(x + pad),
                edges[3].max(y + pad),
            ];
        }
        let x = edges[0].floor().max(0.0);
        let y = edges[1].floor().max(0.0);
        let w = edges[2].ceil().min(window_width) - x;
        let h = edges[3].ceil().min(window_height) - y;
        (w > 0.0 && h > 0.0).then_some(Self {
            frame: [x, y, w, h],
            window: [window_width, window_height],
            card: [left, top, card_width],
            bar,
            peek,
            head,
            near: [card_near, panel_near],
            peek_unit,
        })
    }

    fn at(self, journey: KumoTravel) -> Place {
        let KumoTravel {
            glass: (travel, header),
            body: (body_travel, body_header),
        } = journey;
        let settled_unit = between(self.peek_unit, HEADER_UNIT, header);
        let [perch_x, perch_y] =
            std::array::from_fn(|i| between(self.peek[i], self.head[i], body_header));
        let [across, sag] = SPREAD.map(|part| part * settled_unit);
        if perch_x < across || perch_x + across > self.window[0] || perch_y + sag > self.window[1] {
            return Place {
                card: self.card,
                header,
                ..Place::default()
            };
        }
        let [x0, y0, ..] = self.frame;
        let [bar_x, bar_y] = self.bar;
        let unit = between(self.peek_unit * 0.35, settled_unit, travel);
        let x = between(bar_x, perch_x, body_travel);
        let y = between(bar_y, perch_y, body_travel);
        let surface = between(
            bar_y,
            between(self.card[1], self.head[1], body_header),
            body_travel,
        );
        let near = std::array::from_fn(|i| {
            between(
                self.bar[i],
                between(self.near[0][i], self.near[1][i], header),
                travel,
            )
        });
        let puffs =
            trail(near, self.bar, travel).map(|[x, y, unit, alpha]| [x - x0, y - y0, unit, alpha]);
        Place {
            frame: self.frame,
            k: [x - x0, y - y0, unit, (y - surface) / unit],
            reach: (BOX[1] * unit).min(y) / unit,
            puffs,
            card: self.card,
            peek_share: travel * (1.0 - header),
            header,
        }
    }
}

/// How far Kumo reaches at his widest and lowest in an open panel, from the side the layout starts
/// at and from the top.
#[cfg(test)]
pub(crate) fn header_reach() -> [f32; 2] {
    std::array::from_fn(|i| HEADER_FLOOR[i] + SPREAD[i] * HEADER_UNIT)
}

fn trail(near: [f32; 2], bar: [f32; 2], travel: f32) -> [[f32; 4]; 3] {
    let (across, down) = (bar[0] - near[0], bar[1] - near[1]);
    let length = across.hypot(down).max(1.0);
    [(0.2_f32, 0.0_f32), (0.5, 2.1), (0.8, 4.2)].map(|(along, turn)| {
        // Smaller toward the bar, and a little off the line so it isn't a row of circles.
        let unit = (PUFF_WIDTH - 9.0 * along) * (length / 26.0).clamp(0.3, PUFF_SCALE) / BODY;
        let wobble = (along * TAU + turn).sin() * PUFF_WOBBLE / length;
        [
            near[0] + across * along - down * wobble,
            near[1] + down * along + across * wobble + 0.54 * unit,
            unit,
            if length > 10.0 { travel } else { 0.0 },
        ]
    })
}

/// A Gate launch's Kumo: a state the shell has no live source for yet, a size no surface shows
/// yet, or a pace and drawing no setting picks yet. The peek stays open unless it names the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Preset {
    state: PresetState,
    pub(crate) width: Size,
    pub(crate) look: Option<Look>,
    pub(crate) focus: Focus,
    /// As the system's reduced motion.
    pub(crate) still: bool,
    /// As a machine whose shaders don't draw.
    pub(crate) plain: bool,
    /// Show the bar without holding the peek open.
    pub(crate) bar: bool,
    /// As a person who chose the Solid backdrop.
    pub(crate) backdrop: Option<Backdrop>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PresetState {
    Fixed(Facts),
    Done,
    NeedsYou,
    Failed,
}

impl Preset {
    /// A state's name, then any of `32`, `48`, `day`, `dusk`, `ambient`, `still`,
    /// `plain`, `bar` and `solid`, joined by colons, the last of a repeated kind winning.
    pub(crate) fn parse(value: &str) -> Option<Self> {
        let mut parts = value.split(':');
        let ready = Facts::READY;
        let fixed = PresetState::Fixed;
        let run = |run| fixed(Facts { run, ..ready });
        let state = match parts.next()? {
            "ready" => fixed(ready),
            "listening" => fixed(Facts {
                listening: true,
                ..ready
            }),
            "speaking" => fixed(Facts {
                voice: Voice::Speaking,
                ..ready
            }),
            "thinking" => run(Run::Thinking),
            "working" => run(Run::Working),
            "done" => PresetState::Done,
            "needs-you" => PresetState::NeedsYou,
            "failed" => PresetState::Failed,
            "offline" => fixed(Facts {
                link: LinkState::Reconnecting,
                ..ready
            }),
            "quiet" => fixed(Facts {
                voice: Voice::Off,
                ..ready
            }),
            _ => return None,
        };
        let mut preset = Self {
            state,
            width: Size::KumoPeek,
            look: None,
            focus: Focus::Main,
            still: false,
            plain: false,
            bar: false,
            backdrop: None,
        };
        for part in parts {
            match part {
                "32" => preset.width = Size::KumoPerch,
                "48" => preset.width = Size::KumoCarried,
                "day" => preset.look = Some(Look::Day),
                "dusk" => preset.look = Some(Look::Dusk),
                "ambient" => preset.focus = Focus::Ambient,
                "still" => preset.still = true,
                "plain" => preset.plain = true,
                "bar" => preset.bar = true,
                "solid" => preset.backdrop = Some(Backdrop::Solid),
                _ => return None,
            }
        }
        Some(preset)
    }

    pub(crate) fn facts_at_mount(self, at: Instant) -> Told {
        let run = match self.state {
            PresetState::Fixed(facts) => return Told::only(facts),
            PresetState::Done => Run::Done(at),
            PresetState::NeedsYou => Run::NeedsYou(at),
            PresetState::Failed => Run::Failed(at),
        };
        Told {
            facts: Facts {
                run,
                ..Facts::READY
            },
            then: (self.state == PresetState::Done).then(|| (at + DONE, Facts::READY)),
        }
    }
}

/// What one step reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Input {
    pub(crate) told: Told,
    pub(crate) motion: Motion,
    /// Whether the shader draws. The plain views hold still, so they take no frames.
    pub(crate) shader: bool,
    pub(crate) focus: Focus,
    style: KumoStyle,
    averted: bool,
    smoke: Smoke,
}

impl Input {
    /// The displayed facts and presentation preferences, with Gate's drawing overrides.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "reduced motion and whether shaders draw, as the platform reports them"
    )]
    pub(crate) fn new(preset: Option<Preset>, told: Told, reduced: bool, shader: bool) -> Self {
        let still = reduced || preset.is_some_and(|preset| preset.still);
        Self {
            told,
            motion: if still { Motion::Reduced } else { Motion::Full },
            shader: shader && !preset.is_some_and(|preset| preset.plain),
            focus: preset.map_or(Focus::Main, |preset| preset.focus),
            style: KumoStyle::Current,
            averted: false,
            smoke: Smoke::Off,
        }
    }
}

/// What the view shows after a step, and when the presenter wants the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shown {
    pub(crate) state: Mood,
    pub(crate) words: Words,
    pub(crate) wake: Wake,
}

/// The mounted Kumo's presenter, which paces its own frames. The view that owns it steps it when
/// its input changes and when the wake it last asked for comes.
#[derive(Debug)]
pub(crate) struct Stage {
    presenter: Presenter,
    drift: Drift,
    turn: Turn,
    skylight: skylight::Skylight,
    rate: KumoRate,
    /// What the pending hold hears, which Kumo follows while listening: a silent level while no
    /// hold is pending.
    heard: VoiceLevel,
    /// What the link's speaker plays, which Kumo follows while speaking.
    spoken: VoiceLevel,
}

impl Stage {
    /// Kumo as `facts` have it at `now`, already in that state's pose, following `spoken` while
    /// it speaks.
    pub(crate) fn new(facts: Facts, now: Instant, spoken: VoiceLevel) -> Self {
        Self {
            presenter: Presenter::new(facts.mood(now), 1),
            drift: Drift::default(),
            turn: Turn::default(),
            skylight: skylight::Skylight::new(now),
            rate: KumoRate::Balanced,
            heard: VoiceLevel::default(),
            spoken,
        }
    }

    /// Presents `input` at `now`.
    pub(crate) fn step(&mut self, input: Input, now: Instant) -> Shown {
        let motion = if input.shader {
            input.motion
        } else {
            Motion::Reduced
        };
        let idle_blink = (HEADER_BLINKS || input.focus != Focus::Ambient).then_some(IDLE_BLINK);
        self.presenter.set_idle_blink(idle_blink);
        let facts = input.told.at(now);
        let level = voice_level(facts.mood(now), &self.heard, &self.spoken);
        let shown = self.presenter.present(input.told, now, motion, level);
        let mut words = words(&shown.pose);
        words.lid_support = shown.lid_support * RATIO;
        if input.style == KumoStyle::Skylight {
            words.fallback = Some(fallback::Pose::new(
                shown.state,
                facts
                    .reply_expression
                    .unwrap_or(kumochi_protocol::message::ReplyMood::Neutral),
                input.averted,
            ));
        }
        if input.style == KumoStyle::Skylight && input.shader {
            self.skylight.draw(now, facts, &shown, motion, &mut words);
        } else {
            self.skylight.hide();
        }
        let mut wake = shown.next_wake;
        let smoke = if motion == Motion::Full {
            input.smoke
        } else {
            Smoke::Off
        };
        words.drift = self
            .drift
            .step(now, smoke, shown.state, self.rate, &mut wake);
        self.turn.step(input, now, &mut words, &mut wake);
        Shown {
            state: shown.state,
            words,
            wake,
        }
    }

    /// When to ask for the next display frame, so refreshes the cap passes over wake nothing.
    pub(crate) fn request_at(&self, input: Input) -> Option<Instant> {
        self.presenter.request_at(self.rate, input.focus)
    }

    /// Whether the display's frame at `now` is one to step on: every frame when uncapped, else
    /// those the cap admits at this `refresh`.
    pub(crate) fn admits(&mut self, input: Input, now: Instant, refresh: Option<Duration>) -> bool {
        self.presenter.admits(self.rate, input.focus, now, refresh)
    }
}
