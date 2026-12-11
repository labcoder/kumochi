//! Kumo on the dock's peek. The presenter in `kumochi_shell_core::presence::kumo` decides what Kumo
//! shows and when; this turns its pose into the words `kumo.wgsl` draws, finds Kumo's place on the
//! peek and steps the presenter for the view. Nothing here models Kumo a second time. How it
//! works: docs/development/kumo.md.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use kumochi_protocol::message::KumoRate;
use kumochi_shell_core::link::LinkState;
use kumochi_shell_core::platform::input::Button;
use kumochi_shell_core::presence::drag::Event;
use kumochi_shell_core::presence::frame_rate::Focus;
use kumochi_shell_core::presence::geometry::peek::RoundedRect;
use kumochi_shell_core::presence::kumo::{
    DONE, Facts, FrameState, IDLE_BLINK, Mood, Motion, PEEK_WIDTH, Presenter, Pull, Run, Vec2,
    Voice, Wake, voice_level,
};
use kumochi_shell_core::presence::pulling::{Grab, PullSpace, Pulling};
use kumochi_shell_core::voice::level::VoiceLevel;

use crate::platform::shell::pointer::PullInput;
use crate::platform::shell::{DockGeometry, Told};
use crate::ui::motion::between;
use crate::ui::theme::{Backdrop, Look, Size};

#[cfg(all(test, windows))]
mod mounted_tests;
#[cfg(test)]
mod tests;
pub(crate) mod view;

/// Whether a Ready Kumo blinks at rest in the panel's header, where it's ambient. Off for now;
/// the peek still blinks.
const HEADER_BLINKS: bool = false;

/// The drawn body's width in its own units, with the floor at 0. Kumo's width in points over
/// this is the points in one unit.
const BODY: f32 = 1.82;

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
    /// Stretch across and up, lift off the floor, and brightness.
    pub(crate) pose: [f32; 4],
    /// Each eye's centre, half width and half height, left then right.
    pub(crate) eyes: [[f32; 4]; 2],
    /// Each eye's lid, smile and droop.
    pub(crate) lids: [[f32; 4]; 2],
    /// The inner light's colour and strength.
    pub(crate) light: [f32; 4],
    /// The inner light's centre and radius, and the rim's strength.
    pub(crate) glow: [f32; 4],
    /// Grey mix, the mouth's opening, the rain and the rain's seconds.
    pub(crate) fx: [f32; 4],
    /// Where a pull has taken the body, which moves its place rather than its pose.
    pub(crate) lift: Option<Lift>,
}

/// Kumo pulled out of the peek: the body's centre from home in points, y down, its width over
/// the peek's, and the neck's stretch about the body's floor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lift {
    pub(crate) offset: [f32; 2],
    pub(crate) scale: f32,
    pub(crate) squash: [f32; 2],
}

impl Lift {
    fn of(pull: &Pull, home: Vec2) -> Self {
        let offset = pull.body() - home;
        let squash = pull.neck().body_scale();
        Self {
            offset: [offset.x, offset.y],
            scale: pull.width() / PEEK_WIDTH,
            squash: [squash.x, squash.y],
        }
    }
}

impl Words {
    /// The words in the order `kumo.wgsl` indexes them, first in its one uniform.
    pub(crate) fn packed(self) -> [[f32; 4]; 8] {
        let ([left, right], [left_lid, right_lid]) = (self.eyes, self.lids);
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
        lids: pose.eyes.map(|eye| [eye.lid, eye.smile, eye.droop, 0.0]),
        light: [red, green, blue, pose.glow_k],
        glow: [
            LIGHT[0] + (pose.glow_pos.x - idle.glow_pos.x) * RATIO,
            LIGHT[1] + (pose.glow_pos.y - idle.glow_pos.y) * RATIO,
            LIGHT[2] * (pose.glow_r / idle.glow_r),
            pose.rim_k,
        ],
        fx: [1.0 - pose.saturation, pose.mouth, pose.rain, pose.rain_secs],
        lift: None,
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
    /// The body's stretch about its floor, less one on each axis, while it's pulled.
    pub(crate) squash: [f32; 2],
}

impl Place {
    /// Whether the cloud has a box to draw in.
    pub(crate) fn drawn(self) -> bool {
        self.frame[2] > 0.0
    }

    /// The words the shader places by, in the order `kumo.wgsl` indexes them after the pose's.
    pub(crate) fn packed(self) -> [[f32; 4]; 5] {
        let [near, mid, far] = self.puffs;
        let [across, up] = self.squash;
        [self.k, [self.reach, across, up, 0.0], near, mid, far]
    }

    /// The body moved by `lift` from its place in the peek, at its size, with the box grown to
    /// hold it. The card's top stays where it is, and the trail fades as the body leaves.
    // shortcut: the box isn't cut to the window, which clips it; cut it if its cost shows.
    pub(crate) fn lifted(self, lift: Lift) -> Self {
        if !self.drawn() {
            return self;
        }
        let [left, top, width, height] = self.frame;
        let [x, y, unit, perch] = self.k;
        let [dx, dy] = lift.offset;
        let (x, y, lifted) = (x + dx, y + dy, unit * lift.scale);
        let lo = [
            (x - BOX[0] * lifted).min(0.0).floor(),
            (y - BOX[1] * lifted).min(0.0).floor(),
        ];
        let hi = [
            (x + BOX[0] * lifted).max(width).ceil(),
            (y + BOX[2] * lifted).max(height).ceil(),
        ];
        let trail = (1.0 - dx.hypot(dy) / TRAIL_FADE).max(0.0);
        Self {
            frame: [left + lo[0], top + lo[1], hi[0] - lo[0], hi[1] - lo[1]],
            k: [
                x - lo[0],
                y - lo[1],
                lifted,
                (perch * unit + dy) / lifted,
            ],
            reach: BOX[1],
            puffs: self
                .puffs
                .map(|[px, py, u, alpha]| [px - lo[0], py - lo[1], u, alpha * trail]),
            card: self.card,
            squash: lift.squash.map(|part| part - 1.0),
        }
    }
}

/// How far, in points, the body leaves home before the trail is gone.
const TRAIL_FADE: f32 = 24.0;

/// Kumo on the foot of the dock's square for it (`Shapes::kumo`), as wide as the square or a
/// preset's `width` points, with three still puffs from its crown, or from the card's side
/// nearest the bar, to where the bar was. Where the window leaves less room above the card than
/// the tallest pose needs, Kumo sits deeper in the card, so nothing is cut. `None` unless the
/// dock's picture has left the bar. `header` blends the peek perch into the panel header.
pub(crate) fn place(
    geometry: DockGeometry,
    width: Option<f32>,
    travel: f32,
    header: f32,
) -> Option<Place> {
    let local = |rect| geometry.local_shape(RoundedRect { rect, radius: 0.0 });
    let [square_left, _, square_width, ..] = local(geometry.shapes.kumo());
    let width = width.unwrap_or(square_width);
    if travel <= 0.0 || !width.is_finite() || width <= 0.0 {
        return None;
    }
    let [left, top, card_width, card_height, _] = geometry.local_shape(geometry.shapes.card());
    let [bar_left, bar_top, bar_width, bar_height, _] =
        geometry.local_shape(geometry.shapes.pill());
    let [_, _, window_width, window_height, _] = local(geometry.envelope);
    let [px, py, pw, ph, _] = geometry.local_shape(geometry.shapes.panel());
    let peek_unit = width / BODY;
    let settled_unit = between(peek_unit, 40.0 / BODY, header);
    let header_x = px + 40.0_f32.min(pw * 0.5);
    let header_y = py + 41.0_f32.min(ph);
    let peek_x = square_left + square_width / 2.0;
    let peek_y = (top + SINK * peek_unit).max(HEAD * peek_unit);
    let (perch_x, perch_y) = (
        between(peek_x, header_x, header),
        between(peek_y, header_y, header),
    );
    // A work area too small for the card can leave a window too small for Kumo: its word alone
    // then, not a cut cloud.
    let [across, sag] = SPREAD.map(|part| part * settled_unit);
    if perch_x < across || perch_x + across > window_width || perch_y + sag > window_height {
        return Some(Place {
            card: [left, top, card_width],
            ..Place::default()
        });
    }
    let bar = [bar_left + bar_width / 2.0, bar_top + bar_height / 2.0];
    let unit = between(peek_unit * 0.35, settled_unit, travel);
    let x = between(bar[0], perch_x, travel);
    let y = between(bar[1], perch_y, travel);
    let reach = (BOX[1] * unit).min(y);
    let surface = between(bar[1], between(top, header_y, header), travel);
    let near = if bar[1] < top {
        [peek_x, peek_y - 1.014 * peek_unit]
    } else if bar[1] > top + card_height {
        [peek_x, top + card_height]
    } else if bar[0] < left {
        [left, top + card_height / 2.0]
    } else {
        [left + card_width, top + card_height / 2.0]
    };
    let panel_near = [bar[0].clamp(px, px + pw), bar[1].clamp(py, py + ph)];
    let near =
        std::array::from_fn(|i| between(bar[i], between(near[i], panel_near[i], header), travel));
    let mut puffs = trail(near, bar, travel);
    let mut edges = [
        x - BOX[0] * unit,
        y - reach,
        x + BOX[0] * unit,
        y + BOX[2] * unit,
    ];
    for [x, y, unit, alpha] in puffs {
        if alpha > 0.0 {
            edges = [
                edges[0].min(x - 1.5 * unit),
                edges[1].min(y - 1.6 * unit),
                edges[2].max(x + 1.5 * unit),
                edges[3].max(y + 0.5 * unit),
            ];
        }
    }
    let [x0, y0] = [edges[0].floor().max(0.0), edges[1].floor().max(0.0)];
    let [x1, y1] = [
        edges[2].ceil().min(window_width),
        edges[3].ceil().min(window_height),
    ];
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    for puff in &mut puffs {
        puff[0] -= x0;
        puff[1] -= y0;
    }
    Some(Place {
        frame: [x0, y0, x1 - x0, y1 - y0],
        k: [x - x0, y - y0, unit, (y - surface) / unit],
        reach: reach / unit,
        puffs,
        card: [left, top, card_width],
    })
}

fn trail(near: [f32; 2], bar: [f32; 2], travel: f32) -> [[f32; 4]; 3] {
    let (across, down) = (bar[0] - near[0], bar[1] - near[1]);
    let length = across.hypot(down).max(1.0);
    [(0.2_f32, 0.0_f32), (0.5, 2.1), (0.8, 4.2)].map(|(along, turn)| {
        // Smaller toward the bar, and a little off the line so it isn't a row of circles.
        let unit = (15.0 - 9.0 * along) * (length / 26.0).clamp(0.3, 1.5) / BODY;
        let wobble = (along * TAU + turn).sin() * 2.0 / length;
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

/// The mounted Kumo's presenter, which paces its own frames, and its pull. The view that owns it
/// steps it when its input changes and when the wake it last asked for comes, every frame while
/// a pull exists.
pub(crate) struct Stage {
    presenter: Presenter,
    rate: KumoRate,
    /// What the pending hold hears, which Kumo follows while listening: a silent level while no
    /// hold is pending.
    heard: VoiceLevel,
    /// What the link's speaker plays, which Kumo follows while speaking.
    spoken: VoiceLevel,
    pulling: Pulling,
    /// The pulled body's home in pull space, from its grab.
    home: Vec2,
    /// When it last stepped.
    stepped: Instant,
}

impl std::fmt::Debug for Stage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stage")
            .field("rate", &self.rate)
            .field("pull", &self.pulling.phase())
            .finish_non_exhaustive()
    }
}

/// The grab of Kumo from `g`, and its home: the centre of the peek's square. The line is the
/// pill, and the body stays inside the overlay it's drawn in.
fn grab(g: DockGeometry, motion: Motion) -> (Grab, Vec2) {
    let space = PullSpace {
        area: g.area,
        scale: g.scale,
    };
    let [x, y, width, height] = g.shapes.kumo();
    let home = space.point([x + width / 2, y + height / 2], [0.0; 2]);
    let line = g.shapes.pill().rect;
    let grab = Grab::new(space, line, line, home, motion).within(g.envelope);
    (grab, home)
}

impl Stage {
    /// Kumo as `facts` have it at `now`, already in that state's pose, following `spoken` while
    /// it speaks.
    pub(crate) fn new(facts: Facts, now: Instant, spoken: VoiceLevel) -> Self {
        Self {
            presenter: Presenter::new(facts.mood(now), 1),
            rate: KumoRate::Balanced,
            heard: VoiceLevel::default(),
            spoken,
            pulling: Pulling::default(),
            home: Vec2::default(),
            stepped: now,
        }
    }

    /// Takes a step of the pull on the dock confirmed as `geometry`; whether it grabbed Kumo. The
    /// proxy's points are physical, so each is its own origin.
    pub(crate) fn pull(
        &mut self,
        input: PullInput,
        geometry: Option<DockGeometry>,
        motion: Motion,
    ) -> bool {
        const AT: [f32; 2] = [0.0; 2];
        let (event, at) = match input {
            PullInput::Press { stamp, at } => {
                let Some((grab, home)) = geometry.map(|g| grab(g, motion)) else {
                    return false;
                };
                let grabbed = self.pulling.press(Button::Left, stamp, at, AT, grab);
                if grabbed.is_some() {
                    self.home = home;
                }
                return grabbed.is_some();
            }
            PullInput::Move(at) => (
                Event::Move {
                    at: AT,
                    pressed: Some(Button::Left),
                },
                at,
            ),
            PullInput::Up(at) => (
                Event::Up {
                    button: Button::Left,
                    at: AT,
                },
                at,
            ),
            PullInput::Lost => (Event::SourceClosed, [0; 2]),
            PullInput::Escaped => (Event::Escape, [0; 2]),
        };
        self.pulling.handle(event, at);
        false
    }

    /// The dock is now `geometry`: a pull grabbed at another work area or scale, or with no
    /// dock, is lost.
    pub(crate) fn placed(&mut self, geometry: Option<DockGeometry>) {
        match geometry {
            Some(g) => self.pulling.rescale(PullSpace {
                area: g.area,
                scale: g.scale,
            }),
            None => self.pulling.handle(Event::SourceClosed, [0; 2]),
        };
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
        let level = voice_level(input.told.at(now).mood(now), &self.heard, &self.spoken);
        let shown = self.presenter.present(input.told, now, motion, level);
        let dt = now.saturating_duration_since(self.stepped).as_secs_f32();
        self.stepped = now;
        let home = self.home;
        let mut lift = self.pulling.step(dt).map(|pull| Lift::of(pull, home));
        if self.pulling.rested() {
            lift = None;
        }
        Shown {
            state: shown.state,
            words: Words {
                lift,
                ..words(&shown.pose)
            },
            wake: if lift.is_some() {
                Wake::Frame
            } else {
                shown.next_wake
            },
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
