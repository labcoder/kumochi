//! The state, words and pose of one Kumo, independent of its renderer.

use std::time::{Duration, Instant};

use crate::link::LinkState;
use crate::presence::frame_rate::{Focus, FrameLoop, Pace, kumo_pace};
use crate::strings::Text;
use crate::voice::level::VoiceLevel;
use kumochi_protocol::message::{KumoRate, ReplyMood};

mod expression;
mod frame;
mod lift;
mod math;
pub mod task;
pub mod trail;

#[cfg(test)]
mod presenter_tests;

pub use expression::{Animator, Mood, Motion, eased};
pub use frame::{Eye, FrameState};
pub use lift::{Body, HELD_WIDTH, Lift, PEEK_WIDTH, PERCH_WIDTH, SWING};
pub use math::{Rect, Vec2, v2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voice {
    On,
    Speaking,
    Off,
}

/// The current foreground run or outstanding task notice. Times belong to the
/// event, not to the surface that happens to show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    None,
    Thinking,
    Working,
    Done(Instant),
    NeedsYou(Instant),
    Failed(Instant),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub link: LinkState,
    pub listening: bool,
    pub voice: Voice,
    pub run: Run,
    pub reply_expression: Option<ReplyMood>,
}

/// Kumo's facts as a shell is told them: what holds now, and what takes their place at an end
/// no event marks, such as a completion's hop or a reply's Done window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told {
    pub facts: Facts,
    pub then: Option<(Instant, Facts)>,
}

impl Told {
    /// Before the link has connected, which is where a shell starts.
    pub const UNLINKED: Self = Self::only(Facts {
        link: LinkState::Connecting,
        ..Facts::READY
    });

    /// Facts nothing is known to follow.
    pub const fn only(facts: Facts) -> Self {
        Self { facts, then: None }
    }

    /// As told, until what follows has taken the hop's place.
    #[must_use]
    pub fn settled(self, now: Instant) -> Self {
        match self.then {
            Some((end, next)) if now >= end => Self::only(next),
            _ => self,
        }
    }

    /// The facts at `now`.
    pub fn at(self, now: Instant) -> Facts {
        self.settled(now).facts
    }
}

/// How long the Done hop names its task before the standing mood takes its place.
pub const DONE: Duration = Duration::from_millis(1500);
/// How long a Ready Kumo with full motion rests between blinks.
pub const IDLE_BLINK: Duration = Duration::from_millis(3600);
/// The bend of Quiet's closed eyes, in cloud units.
pub const QUIET_BEND: f32 = 0.055;
const NEEDS_YOU: Duration = Duration::from_secs(4);
const FAILED: Duration = Duration::from_secs(5);
/// An excited reply's two quick hops each take this long; its lift holds after them.
const EXCITED_HOP: Duration = Duration::from_millis(350);
const EXCITED_LIFT: f32 = 0.05;

impl Facts {
    pub const READY: Self = Self {
        link: LinkState::Connected,
        listening: false,
        voice: Voice::On,
        run: Run::None,
        reply_expression: None,
    };

    pub fn mood(self, now: Instant) -> Mood {
        if self.link != LinkState::Connected {
            return Mood::Offline;
        }
        if self.listening {
            return Mood::Listening;
        }
        if self.voice == Voice::Speaking {
            return Mood::Speaking;
        }
        match self.run {
            Run::Thinking => Mood::Thinking,
            Run::Working => Mood::Working,
            Run::NeedsYou(_) => Mood::NeedsYou,
            Run::Failed(_) => Mood::Failed,
            Run::Done(at) if now.saturating_duration_since(at) < DONE => Mood::Done,
            Run::Done(_) | Run::None if self.voice == Voice::Off => Mood::Quiet,
            Run::Done(_) | Run::None => Mood::Ready,
        }
    }

    /// When the run's event happened, or `now` for a run that has none.
    fn since(self, now: Instant) -> Instant {
        match self.run {
            Run::Done(at) | Run::NeedsYou(at) | Run::Failed(at) => at,
            Run::None | Run::Thinking | Run::Working => now,
        }
    }
}

impl Mood {
    pub const fn word(self) -> Text {
        match self {
            Self::Ready => Text::KumoReady,
            Self::Listening => Text::KumoListening,
            Self::Speaking => Text::KumoSpeaking,
            Self::Thinking => Text::KumoThinking,
            Self::Working => Text::KumoWorking,
            Self::Done => Text::KumoDone,
            Self::NeedsYou => Text::KumoNeedsYou,
            Self::Failed => Text::KumoFailed,
            Self::Offline => Text::KumoOffline,
            Self::Quiet => Text::KumoQuiet,
        }
    }
}

/// A frame uses the surface's pacer; a deadline needs just one timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    Frame,
    At(Instant),
    None,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Presentation {
    pub state: Mood,
    /// The last mood change, not a change of expression over it. None for the initial mood.
    pub face_since: Option<Instant>,
    pub pose: FrameState,
    pub next_wake: Wake,
    /// A reply's eased changes to the underlying eye shape, already applied in `pose`.
    pub eye_scale: Vec2,
    pub extra_lid: f32,
    /// Extra eye half-height during a bend reversal, in cloud units.
    pub lid_support: f32,
}

impl Presentation {
    pub const fn word(self) -> Text {
        self.state.word()
    }
}

/// What the ten states add to the face, eased on a state change like the face is. A state's own
/// motion (Done's hop, Needs you's pulse, the rain and sag, Thinking's lean and Working's bob) is
/// part of it, so a change eases from whatever that motion showed.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Accent {
    /// The share of the face's inner light that shows: none in Ready.
    light: f32,
    /// Light on top of that: Needs you's pulse.
    glow: f32,
    lift: f32,
    /// Both eyes' sideways lean.
    lean: f32,
    smile: f32,
    droop: f32,
    lid_bend: f32,
    lid_weight: f32,
    /// How much further the right lid comes down: Thinking's asymmetry.
    skew: f32,
    /// How much further both lids come down: a sad reply's heavy eyes.
    lid: f32,
    /// How much wider and taller both eyes open, 0..=1: an excited reply's.
    wide: f32,
    /// The mouth's opening with no voice.
    mouth: f32,
    opacity: f32,
    saturation: f32,
    rain: f32,
}

impl Accent {
    const PLAIN: Self = Self {
        light: 1.0,
        glow: 0.0,
        lift: 0.0,
        lean: 0.0,
        smile: 0.0,
        droop: 0.0,
        lid_bend: 0.0,
        lid_weight: 0.0,
        skew: 0.0,
        lid: 0.0,
        wide: 0.0,
        mouth: 0.0,
        opacity: 1.0,
        saturation: 1.0,
        rain: 0.0,
    };

    /// What a reply's mood adds to the state it shows over, which shell-core's precedence
    /// keeps to Ready, Quiet or Kumo speaking that reply.
    const fn with_reply(self, mood: ReplyMood) -> Self {
        let expressive = Self {
            lid_bend: 0.0,
            lid_weight: 0.0,
            ..self
        };
        match mood {
            ReplyMood::Neutral => self,
            ReplyMood::Happy => Self {
                smile: 1.0,
                lift: self.lift + 0.04,
                ..expressive
            },
            ReplyMood::Sad => Self {
                droop: 1.0,
                lid: 0.45,
                lift: self.lift - 0.035,
                ..expressive
            },
            ReplyMood::Excited => Self {
                wide: 1.0,
                lift: self.lift + EXCITED_LIFT,
                lid_bend: if self.lid_bend > 0.0 {
                    -self.lid_bend
                } else {
                    0.0
                },
                lid_weight: self.lid_weight,
                ..expressive
            },
        }
    }

    /// A state's accent at rest.
    const fn of(state: Mood) -> Self {
        let plain = Self::PLAIN;
        match state {
            Mood::Ready => Self {
                light: 0.0,
                ..plain
            },
            Mood::Listening => Self {
                lift: 0.025,
                ..plain
            },
            Mood::Speaking => Self {
                mouth: 0.25,
                ..plain
            },
            // Two pixels lower at the peek's 64 px; 0.1 was under one.
            Mood::Thinking => Self { skew: 0.5, ..plain },
            Mood::Working => plain,
            Mood::Done => Self {
                smile: 1.0,
                ..plain
            },
            Mood::NeedsYou => Self {
                lift: 0.055,
                ..plain
            },
            Mood::Failed => Self {
                lift: -0.03,
                droop: 0.4,
                ..plain
            },
            Mood::Offline => Self {
                opacity: 0.5,
                saturation: 0.0,
                ..plain
            },
            Mood::Quiet => Self {
                opacity: 0.8,
                lid_bend: QUIET_BEND,
                lid_weight: QUIET_BEND,
                ..plain
            },
        }
    }

    fn channels(self) -> [f32; 14] {
        [
            self.light,
            self.glow,
            self.lift,
            self.lean,
            self.smile,
            self.droop,
            self.lid_bend,
            self.skew,
            self.lid,
            self.wide,
            self.mouth,
            self.opacity,
            self.saturation,
            self.rain,
        ]
    }

    /// Puts this accent on the face's `pose`, the mouth opening further with the voice's `level`.
    fn apply(self, pose: &mut FrameState, level: f32) -> Vec2 {
        pose.glow_k = pose.glow_k * self.light + self.glow;
        pose.body_lift = self.lift;
        let scale = v2(1.0 + 0.30 * self.wide, 1.0 + 0.35 * self.wide);
        for eye in &mut pose.eyes {
            eye.center.x += self.lean;
            eye.half_w *= scale.x;
            eye.half_h *= scale.y;
            eye.lid += self.lid;
            eye.smile = self.smile;
            eye.droop = self.droop;
            eye.lid_bend = self.lid_bend;
        }
        pose.eyes[1].lid += self.skew;
        pose.mouth = self.mouth * (1.0 + 3.0 * level);
        pose.opacity = self.opacity;
        pose.saturation = self.saturation;
        pose.rain = self.rain;
        scale
    }

    /// `self` eased toward `to` by `k`, landing on `to` once no channel is visibly off.
    fn toward(self, to: Self, k: f32) -> Self {
        let (from, to_channels) = (self.channels(), to.channels());
        let [
            light,
            glow,
            lift,
            lean,
            smile,
            droop,
            lid_bend,
            skew,
            lid,
            wide,
            mouth,
            opacity,
            saturation,
            rain,
        ] = std::array::from_fn(|i| math::mix(from[i], to_channels[i], k));
        let eased = Self {
            light,
            glow,
            lift,
            lean,
            smile,
            droop,
            lid_bend,
            lid_weight: math::mix(self.lid_weight, to.lid_weight, k),
            skew,
            lid,
            wide,
            mouth,
            opacity,
            saturation,
            rain,
        };
        let off = eased
            .channels()
            .into_iter()
            .zip(to_channels)
            .fold(0.0, |far: f32, (a, b)| far.max((a - b).abs()));
        if off <= expression::SETTLED {
            to
        } else {
            eased
        }
    }
}

/// When a state moves on its own, which is when the motion clock runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moves {
    Not,
    Until(Instant),
    On,
}

impl Moves {
    /// `state` since its event at `since`, with `reply`'s mood over it since it began: an excited
    /// reply's hops move a state that is otherwise still.
    fn of(
        state: Mood,
        since: Instant,
        reply: Option<(ReplyMood, Instant)>,
        motion: Motion,
    ) -> Self {
        if motion == Motion::Reduced {
            return Self::Not;
        }
        match (state, reply) {
            (Mood::Listening | Mood::Speaking | Mood::Thinking | Mood::Working, _) => Self::On,
            (Mood::Done, _) => Self::Until(since + DONE),
            (Mood::NeedsYou, _) => Self::Until(since + NEEDS_YOU),
            (Mood::Failed, _) => Self::Until(since + FAILED),
            (Mood::Ready | Mood::Offline | Mood::Quiet, Some((ReplyMood::Excited, began))) => {
                Self::Until(began + EXCITED_HOP * 2)
            }
            (Mood::Ready | Mood::Offline | Mood::Quiet, _) => Self::Not,
        }
    }

    /// How long it moves between `from` and `to`.
    fn within(self, from: Instant, to: Instant) -> Duration {
        let end = match self {
            Self::Not => return Duration::ZERO,
            Self::Until(end) => to.min(end),
            Self::On => to,
        };
        end.saturating_duration_since(from)
    }

    fn at(self, now: Instant) -> bool {
        match self {
            Self::Not => false,
            Self::Until(end) => now < end,
            Self::On => true,
        }
    }
}

/// Kumo on an absolute clock: the ten states' projection of the face, the wake each asks for
/// and the pace its frames keep. A state change eases over the seconds since it, from what the
/// state before showed at that instant, and a state's motion runs on a clock that counts only
/// its own window, so what an instant shows doesn't depend on which frames the cap let through.
/// The face's delta-stepped [`Animator`] sits inside, out of reach.
#[derive(Debug)]
pub struct Presenter {
    animator: Animator,
    /// The accent when the state or the reply's mood last changed, and when that was.
    accent_from: Accent,
    changed_at: Option<Instant>,
    /// When the state last changed, which the face's ease counts from; a reply's mood alone
    /// leaves the face's pose where it is.
    face_at: Option<Instant>,
    /// What it was told, and the state's event and motion preference, as last presented.
    told: Option<Told>,
    since: Option<Instant>,
    motion: Motion,
    /// How long states have moved on their own, counted up to `moved_until`, and when the state
    /// last presented moves.
    moved: Duration,
    moved_until: Option<Instant>,
    moves: Moves,
    /// The failure whose rain shows.
    rain_at: Option<Instant>,
    /// The reply's mood that shows over the state, and when it began to.
    reply: Option<(ReplyMood, Instant)>,
    sampled_at: Option<Instant>,
    /// How long Ready rests between blinks, or `None` for no blink at rest.
    idle_blink: Option<Duration>,
    blink_at: Option<Instant>,
    /// Whether the pose last presented asked for a frame, so the gap since it steps blinks.
    framed: bool,
    /// Whether the body moves beside its pose, which draws every refresh, even while the pose
    /// rests.
    carried: bool,
    frames: FrameLoop,
}

impl Presenter {
    /// Kumo already in `state`'s pose; `seed` sets its blinks.
    pub fn new(state: Mood, seed: u32) -> Self {
        Self {
            animator: Animator::new(state, seed),
            accent_from: Accent::of(state),
            changed_at: None,
            face_at: None,
            told: None,
            since: None,
            motion: Motion::Full,
            moved: Duration::ZERO,
            moved_until: None,
            moves: Moves::Not,
            rain_at: None,
            reply: None,
            sampled_at: None,
            idle_blink: Some(IDLE_BLINK),
            blink_at: None,
            framed: false,
            carried: false,
            frames: FrameLoop::default(),
        }
    }

    /// Sets how long Ready rests between blinks from the next presentation on; `None` stops the
    /// blink at rest, and any blink under way finishes.
    pub fn set_idle_blink(&mut self, gap: Option<Duration>) {
        self.idle_blink = gap;
    }

    /// Whether the body moves beside its pose, which then draws on every refresh whatever the
    /// rate, so it never trails the pointer.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the body either moves or stays where it is"
    )]
    pub fn set_carried(&mut self, carried: bool) {
        self.carried = carried;
    }

    /// Projects what it's `told` into a drawable pose and a wake request, at `now`. Its owner
    /// presents whenever what it's told changes, and when the wake it last asked for comes.
    /// Notice times stay with the event, even while another mood wins.
    pub fn present(
        &mut self,
        told: Told,
        now: Instant,
        motion: Motion,
        voice_level: f32,
    ) -> Presentation {
        let facts = told.at(now);
        let state = facts.mood(now);
        let seen = self.sampled_at.replace(now);
        // Rest moves nothing: only a gap the last presentation asked a frame for steps a blink.
        let last = seen.filter(|_| self.framed);
        let dt = last.map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f32());
        let level = if voice_level.is_finite() {
            voice_level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let full = motion == Motion::Full;
        let since = facts.since(now);
        // What was told before changes on its own at the deadlines it named, whichever frame
        // first shows them: a hop runs out, or what was told to follow it takes its place.
        if let (Some(before), Some(seen)) = (self.told, seen) {
            let hop = match before.at(seen).run {
                Run::Done(at) => Some(at + DONE),
                _ => None,
            };
            let mut ends = [hop, before.then.map(|(end, _)| end)];
            ends.sort_unstable();
            for end in ends.into_iter().flatten() {
                let then = before.at(end);
                if seen < end && end <= now && !self.shows(then.mood(end), then.reply_expression) {
                    self.change(then.mood(end), then.reply_expression, then.since(end), end);
                }
            }
        }
        self.told = Some(told);
        // Anything newly told came now.
        if !self.shows(state, facts.reply_expression) {
            self.change(state, facts.reply_expression, since, now);
        }
        if let Some(counted) = self.moved_until.replace(now) {
            self.moved += self.moves.within(counted, now);
        }
        if full && self.motion == Motion::Reduced {
            // An event's own motion goes on meanwhile, so he eases into it from the still pose.
            self.changed_at = Some(now);
        }
        self.moves = Moves::of(state, since, self.reply, motion);
        self.since = Some(since);
        self.motion = motion;
        self.animator.set_motion(motion);
        let mut next_wake = self.idle_wake(state, now);
        let eased = self
            .face_at
            .map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f32());
        let mut pose = self
            .animator
            .step(self.moved.as_secs_f64(), dt, eased, level);
        let target = self.target(state, now.saturating_duration_since(since), now, motion);
        if !full {
            // The still pose is the motion's first instant, so moving again starts without a jump.
            self.moved = Duration::ZERO;
            self.accent_from = target;
        }
        let accent = self.shown(target, now);
        if self.animator.is_animating() || accent != target || self.moves.at(now) {
            next_wake = Wake::Frame;
        }
        if state == Mood::Done && !full {
            next_wake = Wake::At(since + DONE);
        }
        // What was told to follow changes the pose at its end, which no other wake may cover.
        if let Some((end, _)) = told.then.filter(|(end, _)| now < *end) {
            next_wake = match next_wake {
                Wake::None => Wake::At(end),
                Wake::At(at) => Wake::At(at.min(end)),
                Wake::Frame => Wake::Frame,
            };
        }
        let eye_scale = accent.apply(&mut pose, if full { level } else { 0.0 });
        pose.time = expression::drift(self.moved.as_secs_f64());
        if state == Mood::Failed {
            self.rain_at = Some(since);
        }
        if let Some(fell) = self.rain_at.filter(|_| accent.rain > 0.0) {
            pose.rain_secs = now.saturating_duration_since(fell).as_secs_f32();
        }
        self.framed = next_wake == Wake::Frame;
        if self.carried {
            next_wake = Wake::Frame;
        }
        if next_wake == Wake::Frame {
            self.frames.want(now);
        } else {
            self.frames.idle();
        }
        Presentation {
            state,
            face_since: self.face_at,
            pose,
            next_wake,
            eye_scale,
            extra_lid: accent.lid,
            lid_support: 0.25 * (0.5 * accent.lid_weight - accent.lid_bend.abs()).max(0.0),
        }
    }

    fn idle_wake(&mut self, state: Mood, now: Instant) -> Wake {
        let Some(gap) = self
            .idle_blink
            .filter(|_| self.motion == Motion::Full && state == Mood::Ready)
        else {
            self.blink_at = None;
            return Wake::None;
        };
        let mut at = self.blink_at.unwrap_or_else(|| now + gap);
        if now >= at {
            self.animator.engage();
            at = now + gap;
        }
        self.blink_at = Some(at);
        Wake::At(at)
    }

    /// Whether `state` with `reply`'s mood over it is what shows.
    fn shows(&self, state: Mood, reply: Option<ReplyMood>) -> bool {
        state == self.animator.mood() && reply == self.reply.map(|(mood, _)| mood)
    }

    /// Changes to `state`, whose event was at `since`, with `reply`'s mood over it, at `at`: the
    /// motion clock counts what showed before up to then, and the accent eases from it.
    fn change(&mut self, state: Mood, reply: Option<ReplyMood>, since: Instant, at: Instant) {
        if let Some(counted) = self.moved_until.replace(at) {
            self.moved += self.moves.within(counted, at);
        }
        let was = self.animator.mood();
        let age = at.saturating_duration_since(self.since.unwrap_or(at));
        self.accent_from = self.shown(self.target(was, age, at, self.motion), at);
        if state != was {
            self.animator.set_mood(state);
            self.face_at = Some(at);
        }
        self.changed_at = Some(at);
        if reply != self.reply.map(|(mood, _)| mood) {
            self.reply = reply.map(|mood| (mood, at));
        }
        self.moves = Moves::of(state, since, self.reply, self.motion);
        self.since = Some(since);
    }

    /// Whether the display's frame at `now` is one to present on: every frame uncapped, else
    /// those `rate`'s pace for `focus` admits at this `refresh`.
    pub fn admits(
        &mut self,
        rate: KumoRate,
        focus: Focus,
        now: Instant,
        refresh: Option<Duration>,
    ) -> bool {
        if let Some(pace) = self.pace(rate, focus) {
            self.frames.frame(now, pace, refresh).is_some()
        } else {
            self.frames.uncapped_frame(now, refresh);
            true
        }
    }

    /// When the loop stepping at `rate` for `focus` asks for its next display frame; `None` asks at
    /// once, as every frame does uncapped.
    pub fn request_at(&self, rate: KumoRate, focus: Focus) -> Option<Instant> {
        self.pace(rate, focus)
            .and_then(|pace| self.frames.request_at(pace))
    }

    fn pace(&self, rate: KumoRate, focus: Focus) -> Option<Pace> {
        kumo_pace(rate, focus).filter(|_| !self.carried)
    }

    /// What shows at `at` of the way from the last change's accent to `target`.
    fn shown(&self, target: Accent, at: Instant) -> Accent {
        let k = self.changed_at.map_or(1.0, |changed| {
            expression::eased(at.saturating_duration_since(changed).as_secs_f32())
        });
        self.accent_from.toward(target, k)
    }

    /// `state`'s accent `age` into its event with the reply's mood over it, at `now`, with their
    /// own motion at the motion clock's time.
    fn target(&self, state: Mood, age: Duration, now: Instant, motion: Motion) -> Accent {
        let mut accent = match self.reply {
            Some((mood, _)) => Accent::of(state).with_reply(mood),
            None => Accent::of(state),
        };
        if motion == Motion::Reduced {
            return accent;
        }
        let wave = expression::turn(self.moved.as_secs_f64(), 0.5).sin();
        let secs = age.as_secs_f32();
        match state {
            Mood::Thinking => {
                accent.lean = 0.035 * wave;
                accent.light *= 1.0 + 0.08 * wave;
            }
            Mood::Working => accent.lift += 0.02 * wave,
            Mood::Done => {
                let progress = (secs / DONE.as_secs_f32()).min(1.0);
                accent.light *= 1.0 - progress;
                accent.lift += (progress * std::f32::consts::PI).sin() * 0.075;
            }
            Mood::NeedsYou if age < NEEDS_YOU => {
                let pulse = (secs * std::f32::consts::PI * 0.75).sin();
                accent.glow = pulse * pulse * 0.6;
            }
            Mood::Failed if age < FAILED => {
                accent.rain = (4.0 - secs).clamp(0.0, 1.0);
                accent.lift -= (1.0 - secs / 5.0) * 0.02;
            }
            _ => {}
        }
        if let Some((ReplyMood::Excited, began)) = self.reply {
            let hops =
                now.saturating_duration_since(began).as_secs_f32() / EXCITED_HOP.as_secs_f32();
            if hops < 2.0 {
                accent.lift += (hops * std::f32::consts::PI).sin().abs() * 0.03;
            }
        }
        accent
    }
}

/// The voice level Kumo follows in `mood`: what it hears while listening, what it plays while
/// speaking, and nothing otherwise.
pub fn voice_level(mood: Mood, heard: &VoiceLevel, spoken: &VoiceLevel) -> f32 {
    match mood {
        Mood::Listening => heard.read(),
        Mood::Speaking => spoken.read(),
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests;
