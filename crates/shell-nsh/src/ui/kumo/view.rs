//! Kumo's view: one shader box for Kumo and the trail, its word on the card, plain views where no
//! shader draws, and the task that waits for whatever the presenter asked for.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Weak;
use std::time::{Duration, Instant};

use kumochi_protocol::message::{AppearanceSettings, ReplyMood};
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::presence::frame_rate::Focus;
use kumochi_shell_core::presence::geometry::peek::{Action, KUMO_SILHOUETTE as SILHOUETTE};
use kumochi_shell_core::presence::kumo::{DONE, Facts, Mood, Motion, Run, Wake};
use kumochi_shell_core::voice::level::VoiceLevel;
use nsh_base::theme;
use nsh_core::TransformKind;
use nsh_core::animation::Easing;
use nsh_core::color::{Hsla, Rgba};
use nsh_core::element::desktop::{displays, window_state};
use nsh_core::element::{
    Accessible, AdaptiveColor, AnimatedNode, AnimatedRef, AnimatedValue, Animation, AnyElement,
    Element, Idiom, IntoElement, Memo, ParentElement, ShaderErrorEvent, Signal, Styled, Timing,
    View, animated_value, batch, blocking, cleanup, color, computed, dark, dynamic, effect,
    element_ref, font_scale, idiom, layout_rtl, lifecycle, next_frame, os, px, reduce_motion,
    shader, shaders_available, signal, spawn, timer, timer_until, untracked, use_context, view,
    when,
};
use nsh_core::geometry::{deg, percentage};
use nsh_core::platform::Lifecycle;
use nsh_core::shader::{Shader, UniformValue};
use nsh_core::time::now;

use super::away::{Picture, off_the_peek};
use super::palette::{self, SKYLIGHT, Shade};
use super::puffs;
use super::turn::CLOSED;
use super::{DockPlacement, Input, Place, Preset, Shown, Smoke, Stage, Words};
use crate::platform::shell::pull::{KumoPull, Off};
use crate::platform::shell::{DockGeometry, PeekCopy, Told};
use crate::platform::{Os, Timers};
use crate::ui::attention::{Attention, AttentionInput};
use crate::ui::card;
use crate::ui::control::inked;
use crate::ui::motion::{
    LIGHT_MS, Reveal, greeting_expression, welcome_arrival, welcome_departure, welcome_idle,
};

const DRAWING: &str = include_str!("../kumo.wgsl");
const GREY_WEIGHT: f32 = 0.333;
const COOL_GREY: [f32; 3] = [0.84, 0.84, 0.95];

/// One Gate epoch for both the status light and the peek, after its requested form can show.
pub(crate) fn displayed_facts(
    live: Signal<Told>,
    reveal: Reveal,
    preset: Option<Preset>,
) -> Memo<Told> {
    let mounted = OnceCell::new();
    computed(move || {
        let Some(preset) = preset else {
            return live.get();
        };
        if let Some(told) = mounted.get() {
            return *told;
        }
        if reveal.preset_placed(preset) {
            return *mounted.get_or_init(|| preset.facts_at_mount(now()));
        }
        Told::UNLINKED
    })
}

/// How long the warm-up's point stays after a chord's key-down: past the 300 ms recognition and
/// the 180 ms a device and pipeline take (docs/development/kumo.md).
const WARM_FOR: Duration = Duration::from_secs(1);
/// The first shaded frame took 331–392 ms on a cold device; allow about 100 ms more.
const FIRST_FRAME_WITHIN: Duration = Duration::from_millis(500);

#[derive(Clone, Copy)]
pub(super) enum LateFrame {
    Dock(Signal<bool>, Reveal),
    /// Whether the plain body stands in, and whether his first shaded frame has come.
    Fixed(Signal<bool>, Signal<bool>),
    /// Another view shows him until then.
    Elsewhere,
}

fn shader_source() -> String {
    let [r, g, b] = COOL_GREY;
    let names = palette::indexes();
    format!(
        "const GREY_WEIGHT: f32 = {GREY_WEIGHT};\nconst GREY: vec3f = vec3f({r}, {g}, {b});\n{names}{DRAWING}"
    )
}

pub(super) type Program = Memo<Option<Shader>>;

/// Kumo's one program, compiled when something first needs it and kept for the whole run.
fn program(needed: impl Fn() -> bool + 'static) -> Program {
    static COMPILED: std::sync::OnceLock<Option<Shader>> = std::sync::OnceLock::new();
    computed(move || {
        if COMPILED.get().is_none() && !needed() {
            return None;
        }
        COMPILED
            .get_or_init(|| {
                let shader = Shader::compile(&shader_source()).ok();
                if shader.is_none() {
                    drop(blocking(|| {
                        tracing::warn!("Kumo's shader didn't compile; using the still drawing");
                    }));
                }
                shader
            })
            .clone()
    })
}

/// Kumo on the open peek, mounted and gone with it, and the warm-up after each of the shortcut's
/// `chords`, which counts its key-downs. `facts` are the same ones the bar reads; `heard` is the
/// pending hold's level and `spoken` the link speaker's. `pulls` says where he is off his perch.
#[expect(
    clippy::too_many_arguments,
    reason = "the peek's Kumo reads each root-owned signal and level it shows"
)]
pub(crate) fn on_peek(
    facts: Memo<Told>,
    geometry: Signal<Option<DockGeometry>>,
    preset: Option<Preset>,
    reveal: Reveal,
    copy: Signal<PeekCopy>,
    appearance: Signal<AppearanceSettings>,
    publish: fn(Weak<Action>),
    (heard, spoken): (Signal<VoiceLevel>, VoiceLevel),
    chords: Signal<u64>,
    pulls: KumoPull,
) -> [AnyElement; 2] {
    let placement = computed(move || {
        let geometry = geometry.get()?;
        if geometry.preview.is_some() {
            return None;
        }
        let width = match preset {
            Some(preset) => Some(theme().number(preset.width.token())?),
            None => None,
        };
        DockPlacement::new(geometry, width, layout_rtl())
    });
    let place = computed(move || {
        if !reveal.open() && !reveal.panel_requested() && reveal.visible() <= 0.0 {
            return None;
        }
        Some(placement.get()?.at(reveal.kumo_travel()))
    });
    // He outlives the peek he left, so what draws him does too.
    let away = signal(false);
    let told: Rc<dyn Fn(bool)> = Rc::new(move |is| {
        if away.get_untracked() != is {
            away.set(is);
        }
    });
    pulls.watch_away(&told);
    cleanup(move || drop(told));
    // The surface opens its GPU device off the UI thread when a shader mounts and it holds none
    // (it releases one that nothing has used for one to two minutes). The chord's
    // key-down comes about 300 ms before the hold or the double tap that opens the peek, so a
    // transparent point mounted then opens the device and builds the pipeline before the cloud
    // mounts; at rest, or for a chord before this mount, nothing mounts.
    let warming = signal(false);
    let seen = chords.get_untracked();
    effect(move || {
        if chords.get() <= seen {
            return;
        }
        warming.set(true);
        spawn(async move {
            timer(WARM_FOR).await;
            warming.set(false);
        });
    });
    let warm =
        computed(move || warming.get() && geometry.with(Option::is_some) && shaders_available());
    let show = computed(move || place.with(Option::is_some) || away.get());
    let program = program(move || warm.get() || show.get());
    [
        when(
            move || warm.get(),
            move || {
                program.get().map_or_else(
                    || view().into_element(),
                    |program| {
                        let point = shader().source(program).absolute();
                        point.w(px(1.0)).h(px(1.0)).into_element()
                    },
                )
            },
        )
        .into_element(),
        when(
            move || show.get(),
            move || {
                mounted(
                    facts,
                    (place, geometry),
                    preset,
                    (program, appearance),
                    reveal,
                    copy,
                    publish,
                    (heard, spoken.clone()),
                    pulls.clone(),
                )
            },
        )
        .into_element(),
    ]
}

/// The open peek's Kumo: the stage and its clock, the cloud's box and the word.
#[expect(
    clippy::too_many_arguments,
    reason = "the open peek's Kumo reads each root-owned signal and level it shows"
)]
fn mounted(
    facts: Memo<Told>,
    (place, geometry): (Memo<Option<Place>>, Signal<Option<DockGeometry>>),
    preset: Option<Preset>,
    (program, appearance): (Program, Signal<AppearanceSettings>),
    reveal: Reveal,
    copy: Signal<PeekCopy>,
    publish: fn(Weak<Action>),
    (heard, spoken): (Signal<VoiceLevel>, VoiceLevel),
    pulls: KumoPull,
) -> [AnyElement; 2] {
    let start = now();
    let plain_only = signal(false);
    let underlay = signal(untracked(|| reveal.open()));
    // A memo, so a place that moves and still holds the cloud doesn't step the presenter.
    let lifted = signal(None::<Off>);
    let waiting = computed(move || underlay.get() && lifted.with(Option::is_none));
    let fits = computed(move || {
        lifted.with(Option::is_some) || place.with(|place| place.is_some_and(Place::drawn))
    });
    let smoke = computed(move || {
        if lifted.with(Option::is_some) || !place.with(|p| p.is_some_and(|p| p.puffs[0][3] > 0.0)) {
            Smoke::Off
        } else if reveal.panel_at_rest() {
            Smoke::Panel
        } else {
            Smoke::Flow
        }
    });
    // Read after the mount too: the platform learns it has no GPU when its first shader mounts.
    let read = move || {
        let mut input = Input::new(
            preset,
            facts.get(),
            reduce_motion() || waiting.get(),
            program.with(Option::is_some) && !plain_only.get() && shaders_available() && fits.get(),
        );
        if reveal.panel_requested() {
            input.focus = Focus::Ambient;
        }
        input.smoke = smoke.get();
        input
    };
    let (words, mood) = staged(
        read,
        start,
        appearance,
        (heard, spoken),
        move |attention| dock_direction(attention, place, lifted, reveal),
        Some((pulls.clone(), lifted, reveal)),
    );
    let card = computed(move || place.get().map(|p| p.card));
    let perch = computed(move || {
        let place = place.get()?;
        Some(match (lifted.get(), geometry.get()) {
            (Some(off), Some(geometry)) => {
                let mut place = place.lifted(off.body, geometry);
                for [.., alpha] in &mut place.puffs {
                    *alpha *= off.trail;
                }
                place
            }
            _ => place,
        })
    });
    let drawn = computed(move || read().shader);
    let picture = Picture {
        program,
        words,
        drawn,
    };
    let away = off_the_peek(lifted, geometry, pulls.clone(), picture.clone());
    puffs::behind(lifted, pulls, picture, away);
    let place = on_the_peek(place, perch, away);
    let cloud = cloud(
        program,
        place,
        words,
        (drawn, plain_only),
        LateFrame::Dock(underlay, reveal),
        || {},
    );
    // Words that come as the peek is asked to close wait until it's asked to open again.
    let kept = RefCell::new(None);
    let lines = computed(move || {
        if preset.is_some() {
            return PeekCopy::preset(mood.get());
        }
        let next = copy.get();
        if next.closing {
            return kept.borrow().clone().unwrap_or(next);
        }
        kept.replace(Some(next.clone()));
        next
    });
    let cloud = view()
        .absolute()
        .pointer_events(nsh_core::PointerEvents::None)
        .accessibility_elements_hidden(true)
        .opacity(move || reveal.visible())
        .style_with(move |style| {
            let Some(place) = place.get() else {
                return style.hidden();
            };
            let [left, top, width, height] = place.frame;
            style.left(px(left)).top(px(top)).w(px(width)).h(px(height))
        })
        .child(cloud);
    [
        cloud.into_element(),
        card::lines(card, lines, reveal, publish).into_element(),
    ]
}

/// How long the peek's box stays where its trail ended before it goes home. A picture is on screen a
/// frame or two after it is sent, in the box as that is by then, and nobody sees an empty box wait.
/// shortcut: a renderer that falls further behind can still show the last trail at home; upgrade to a
/// word from it if one is seen.
const CLEARED_IN: Duration = Duration::from_millis(200);

fn dock_direction(
    attention: Attention,
    place: Memo<Option<Place>>,
    lifted: Signal<Option<Off>>,
    reveal: Reveal,
) -> [f32; 2] {
    let Some(at) = place.get().filter(|_| lifted.with(Option::is_none)) else {
        return [0.0; 2];
    };
    let [x, y, unit] = at.k;
    let [left, top, ..] = at.frame;
    let eyes = [left + x, top + y - super::EYE[1] * unit];
    if !reveal.panel_requested() {
        return attention.get().direction(eyes);
    }
    let (Some(pointer), Some(frame)) = (reveal.panel_pointer.get(), reveal.composer_frame()) else {
        return [0.0; 2];
    };
    AttentionInput::Pointer(pointer).direction([eyes[0] - frame.panel[0], eyes[1] - frame.panel[1]])
}

/// What the peek draws of him: all of it until his own window shows him, then the trail he left,
/// and then nothing, back at his `place`. `perch` follows him.
fn on_the_peek(
    place: Memo<Option<Place>>,
    perch: Memo<Option<Place>>,
    away: Memo<bool>,
) -> Memo<Option<Place>> {
    // Whether the last picture with a trail is off the screen.
    let cleared = signal(false);
    let last = Cell::new(None);
    let shown = computed(move || {
        let at = perch.get()?;
        let gone = away.get();
        let at = if gone { at.vacated() } else { at };
        if !gone || !at.empty() {
            last.set(Some(at.frame));
            return Some(at);
        }
        // Its box follows him no further, so the dock isn't drawn again for a picture of nothing.
        let puffs = [[0.0; 4]; 3];
        let mut home = Place {
            puffs,
            ..place.get()?
        }
        .vacated();
        if !cleared.get() {
            home.frame = last.get().unwrap_or(home.frame);
        }
        Some(home)
    });
    effect(move || {
        let empty = shown.with(|shown| shown.is_some_and(Place::empty));
        if empty && !cleared.get_untracked() {
            spawn(async move {
                timer(CLEARED_IN).await;
                cleared.set(true);
            });
        } else if !empty && cleared.get_untracked() {
            cleared.set(false);
        }
    });
    shown
}

/// A mount's stage: the presenter stepped as `read` changes and when the wake it asked for comes,
/// following `heard` while it listens and `spoken` while it speaks; the words and mood it shows.
/// With a `pull`, it also steps when that wakes it, and says where the body is off its perch.
fn staged(
    read: impl Fn() -> Input + Copy + 'static,
    start: Instant,
    appearance: Signal<AppearanceSettings>,
    (heard, spoken): (Signal<VoiceLevel>, VoiceLevel),
    direction: impl Fn(Attention) -> [f32; 2] + 'static,
    pull: Option<(KumoPull, Signal<Option<Off>>, Reveal)>,
) -> (Signal<Words>, Signal<Mood>) {
    let attention = Attention::current();
    let read = move || {
        let mut input = read();
        input.averted = attention.is_some_and(Attention::averted);
        if lifecycle() == Lifecycle::Background {
            input.motion = Motion::Reduced;
        }
        input
    };
    let first = untracked(read);
    let facts = first.told.at(start);
    let stage = Rc::new(RefCell::new(Stage::new(facts, start, spoken)));
    let pacing = Rc::clone(&stage);
    effect(move || pacing.borrow_mut().rate = appearance.with(|settings| settings.kumo_rate));
    let hearing = Rc::clone(&stage);
    effect(move || hearing.borrow_mut().heard = heard.get());
    let begun = stage.borrow_mut().step(first, start);
    let (words, mood) = (signal(begun.words), signal(begun.state));
    let show = move |next: Shown| {
        if words.with_untracked(|words| *words != next.words) {
            words.set(next.words);
        }
        if mood.with_untracked(|mood| *mood != next.state) {
            mood.set(next.state);
        }
        next.wake
    };
    let kicks = signal(0_u64);
    if let Some(attention) = attention {
        let stage = Rc::clone(&stage);
        effect(move || {
            let input = read();
            if input.shader && input.motion == Motion::Full && !input.averted {
                let target = direction(attention);
                if stage.borrow_mut().turn.look(target, now()) {
                    kicks.update(|count| *count += 1);
                }
            }
        });
    }
    if let Some((pulls, ..)) = &pull {
        let wake: Rc<dyn Fn()> = Rc::new(move || kicks.update(|count| *count += 1));
        pulls.mount(&wake);
        cleanup(move || drop(wake));
    }
    let clock = pull.is_some().then(native_clock);
    let start_clock = clock.clone();
    let step = Rc::new(move |stage: &RefCell<Stage>, input: Input, now: Instant| {
        let Some((pulls, lifted, reveal)) = &pull else {
            return show(stage.borrow_mut().step(input, now));
        };
        let motion = if input.shader && !reveal.reduced() {
            Motion::Full
        } else {
            Motion::Reduced
        };
        let (off, frames) = pulls.sample(now, motion);
        let mut next = stage.borrow_mut().dock_step(input, now, frames);
        if stage.borrow().delegated.is_some() {
            next.words.clock = start_clock.as_ref().map(begin);
        }
        batch(|| {
            if lifted.with_untracked(|shown| *shown != off) {
                lifted.set(off);
            }
            show(next)
        })
    });
    effect(move || {
        let (input, refresh, _) = (read(), refresh(), kicks.get());
        let returning = clock
            .as_ref()
            .and_then(|clock| stop(clock, &mut stage.borrow_mut(), input, words));
        let first = returning.is_none().then(|| step(&stage, input, now()));
        let (stage, step) = (Rc::clone(&stage), Rc::clone(&step));
        // This run's task ends at the effect's next run and when the mount goes, so at most one
        // wake is ever pending and a gone mount leaves none.
        spawn(async move {
            let mut wake = if let Some((reply, deadline)) = returning {
                let elapsed = held_phase(reply, deadline).await;
                let at = now();
                stage.borrow_mut().reclaim(at, elapsed);
                step(&stage, input, at)
            } else {
                first.unwrap_or(Wake::None)
            };
            loop {
                let now = match wake {
                    Wake::Frame => admitted(&stage, input, refresh).await,
                    Wake::At(at) => {
                        timer_until(at).await;
                        let now = now();
                        debug_assert!(now >= at, "the wake came on another clock than its timer's");
                        now
                    }
                    Wake::None => return,
                };
                wake = step(&stage, input, now);
            }
        });
    });
    (words, mood)
}

fn native_clock() -> (AnimatedValue, Animation) {
    let value = animated_value(0.0);
    let lap =
        Animation::timing(&value, 2100.0, Timing::new(2_100_000.0, Easing::Linear)).looped(None);
    let active = lap.clone();
    cleanup(move || active.stop());
    (value, lap)
}

fn begin((clock, lap): &(AnimatedValue, Animation)) -> u32 {
    clock.set(0.0);
    drop(lap.start());
    AnimatedRef::from(*clock).id()
}

fn stop(
    (clock, lap): &(AnimatedValue, Animation),
    stage: &mut Stage,
    input: Input,
    words: Signal<Words>,
) -> Option<(nsh_core::element::Answer<f32>, Instant)> {
    let (_, _, deadline) = stage.delegated.as_mut()?;
    lap.stop();
    if input.motion == Motion::Reduced || !input.shader {
        stage.delegated = None;
        return None;
    }
    if input.averted {
        words.update(Words::close_eyes);
    }
    let until = deadline.get_or_insert_with(|| now() + Duration::from_millis(50));
    Some((clock.value(), *until))
}

async fn held_phase(reply: impl Future<Output = f32>, deadline: Instant) -> Option<f32> {
    let mut reply = std::pin::pin!(reply);
    let mut limit = std::pin::pin!(timer_until(deadline));
    std::future::poll_fn(|cx| {
        if let std::task::Poll::Ready(value) = reply.as_mut().poll(cx) {
            std::task::Poll::Ready(Some(value))
        } else {
            limit.as_mut().poll(cx).map(|()| None)
        }
    })
    .await
}

/// The cloud where shaders draw and `drawn` holds, else the plain Kumo.
pub(super) fn cloud(
    program: Program,
    place: Memo<Option<Place>>,
    words: Signal<Words>,
    (drawn, plain_only): (Memo<bool>, Signal<bool>),
    late_frame: LateFrame,
    art_ready: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    let fallback = move || {
        art_ready();
        plain(place, words)
    };
    let still = computed(move || !drawn.get() && place.with(|p| p.is_some_and(Place::drawn)));
    dynamic(move || {
        let Some(program) = program.get().filter(|_| drawn.get()) else {
            if still.get()
                && let Some(art) = super::fallback::view(place, words)
            {
                art_ready();
                return art.into_element();
            }
            return fallback().into_element();
        };
        // Every word goes as one uniform: each bound uniform is a binding the pin resolves again
        // when it changes, so one costs fewer allocation requests than two.
        let cloud = shader()
            .source(program)
            .size_full()
            .on_error(move |_: &ShaderErrorEvent| plain_only.set(true))
            .uniform("w", move || {
                let placed = place.get().unwrap_or_default();
                // A picture of nothing is the same in every pose, so none redraws it.
                let pose = if placed.empty() {
                    super::words(&super::FrameState::IDLE)
                } else {
                    words.get()
                };
                let body = pose.form.packed(pose, placed.header, dark());
                let numbers = body
                    .into_iter()
                    .chain(placed.packed(pose))
                    .chain([pose.form.movement()]);
                let ground = color(theme().background).into();
                let mut packed: Vec<_> = numbers
                    .map(|v| {
                        if v.iter().all(|n| *n == 0.0) {
                            UniformValue::Color(nsh_core::Color::TRANSPARENT)
                        } else {
                            v.into()
                        }
                    })
                    .chain(SKYLIGHT.colors(dark()))
                    .chain([ground])
                    .collect();
                if let Some(clock) = pose.clock
                    && let UniformValue::List(k) = &mut packed[8]
                {
                    k[3] = UniformValue::Animated(clock);
                }
                UniformValue::List(packed)
            });
        let shading = match late_frame {
            LateFrame::Dock(_, reveal) if untracked(|| reveal.open()) => Some(shading(reveal)),
            _ => None,
        };
        let cloud = match shading {
            Some((opacity, _)) => cloud.opacity(move || opacity.get()),
            None => cloud,
        };
        let ready = match late_frame {
            LateFrame::Fixed(_, arrived) => {
                arrived.set(false);
                arrived
            }
            _ => signal(false),
        };
        let underlay = match late_frame {
            LateFrame::Elsewhere => None,
            LateFrame::Dock(late, _) | LateFrame::Fixed(late, _) => Some(when(
                move || !ready.get(),
                move || {
                    cleanup(move || {
                        late.try_set(false);
                    });
                    if shading.is_some() {
                        late.set(true);
                    } else {
                        spawn(async move {
                            timer(FIRST_FRAME_WITHIN).await;
                            late.set(true);
                        });
                    }
                    when(move || late.get(), move || fallback().absolute())
                },
            )),
        };
        view()
            .size_full()
            .children(underlay)
            .child(cloud.on_ready(move |(): &()| {
                if let LateFrame::Dock(late, reveal) = late_frame
                    && late.get()
                {
                    finish_handoff(ready, shading, reveal);
                } else {
                    ready.set(true);
                }
                art_ready();
            }))
            .into_element()
    })
}

fn shading(reveal: Reveal) -> (Signal<f32>, Signal<Option<Instant>>) {
    let opacity = signal(0.0);
    let landed = signal(None);
    let previous = Cell::new(None);
    effect(move || {
        let amount = opacity.get_untracked();
        if amount >= 1.0 {
            return;
        }
        let bounds = reveal.bounds.get();
        let last = previous.replace(bounds);
        if amount > 0.0 {
            if bounds == last {
                return;
            }
            opacity.set(0.0);
        }
        landed.set(None);
        if reveal.card_at_rest() {
            if last.is_none() || reveal.reduced() {
                landed.set(Some(now()));
            } else {
                spawn(async move {
                    next_frame().await;
                    landed.set(Some(next_frame().await));
                });
            }
        }
    });
    (opacity, landed)
}

fn finish_handoff(
    ready: Signal<bool>,
    shading: Option<(Signal<f32>, Signal<Option<Instant>>)>,
    reveal: Reveal,
) {
    let submitted = now();
    let advance = move |at: Instant| {
        let Some((opacity, landed)) = shading else {
            return true;
        };
        let Some(start) = landed.get() else {
            return false;
        };
        let elapsed = at.saturating_duration_since(start.max(submitted));
        let amount = (elapsed.as_secs_f32() * 1000.0 / LIGHT_MS).min(1.0);
        let progress = if reveal.reduced() { 1.0 } else { amount };
        opacity.set(progress);
        progress >= 1.0
    };
    let mut shaded = advance(submitted);
    spawn(async move {
        for frame in 1.. {
            let at = next_frame().await;
            shaded = shaded || advance(at);
            if frame >= 2 && shaded {
                ready.set(true);
                break;
            }
        }
    });
}

/// Kumo from plain views: the silhouette in one colour and the pose's eyes.
fn plain(place: Memo<Option<Place>>, words: Signal<Words>) -> View {
    view()
        .size_full()
        .children(SILHOUETTE.map(|shape| {
            plain_piece(place, words, move |_| shape)
                .bg(move || words.with(|words| plain_fill(SKYLIGHT.flat, words.fx[0], words)))
        }))
        .children([0, 1].map(|eye| plain_eye(place, words, eye)))
}

/// The mount's own window shows: shown and not minimized, or a mount with no window to report.
fn window_on_screen() -> Memo<bool> {
    computed(|| match window_state() {
        Some(state) => state.visible && !state.minimized,
        None => !os().is_desktop() || idiom() == Idiom::Terminal,
    })
}

/// Whether the system says any of the mount's own window shows, for a window that reports it: the
/// Mac's pop-out.
#[derive(Clone, Copy)]
pub(crate) struct Showing(pub(crate) Signal<bool>);

/// Nobody can see the mount's own window: hidden, minimized or, where it reports [`Showing`],
/// covered whole by other windows. Other windows of ours may still show and keep frames coming,
/// so what moves here rests by this.
pub(in crate::ui) fn out_of_sight() -> Memo<bool> {
    let showing = use_context::<Showing>();
    let seen = Cell::new(false);
    computed(move || {
        let visible = window_state().is_none_or(|state| state.visible);
        let showing = showing.is_none_or(|Showing(said)| said.get());
        // Asked while hidden too, which is what forgets that the window was seen.
        let covered = covered(&seen, visible.then_some(showing));
        !visible || covered
    })
}

/// Whether other windows cover all of a window: `showing` is whether the system says some of it
/// shows, or `None` while it is hidden or minimized. The system says so late after a window is
/// ordered in, and of some never, so only a window `seen` since then counts as covered: without
/// its word, what moves keeps moving.
pub(super) fn covered(seen: &Cell<bool>, showing: Option<bool>) -> bool {
    seen.set(showing.is_some_and(|showing| showing || seen.get()));
    seen.get() && showing == Some(false)
}

/// Ready's Kumo, which leaves toward the dock once `leaving` says which way it lies.
pub(crate) fn leaving_face(step: Welcome, leaving: impl Fn() -> Option<[i8; 2]> + 'static) -> View {
    let [across, down, scale, opacity] = welcome_departure(leaving, window_on_screen());
    view()
        .bind_translate_x(&across)
        .bind_translate_y(&down)
        .bind_scale(&scale)
        .bind_opacity(&opacity)
        .child(welcome_face(step))
}

pub(crate) fn welcome_face(step: Welcome) -> View {
    let visible = window_on_screen();
    let arrival = welcome_arrival(move || visible.get());
    let unseen = out_of_sight();
    let (float, blink, look) = welcome_idle(computed(move || visible.get() && !unseen.get()));
    let place = computed(move || Some(guide_place(step)));
    let down = look.mul(3.0);
    let art = if step == Welcome::Greeting {
        greeting_art(place, &greeting_expression(&arrival), &down, &blink)
    } else {
        let across = look.mul(if step.field().is_some() { 0.0 } else { 2.5 });
        plain_welcome_art(place, &across, &down, &blink)
    };
    view().items_center().child(
        view()
            .style_with(move |style| {
                let [_, _, width, height] = place.get().unwrap_or_default().frame;
                style.w(px(width)).h(px(height))
            })
            .accessibility_elements_hidden(true)
            .bind_scale(&arrival)
            .bind_translate_y(&float)
            .child(art),
    )
}

fn plain_welcome_art(
    place: Memo<Option<Place>>,
    across: &AnimatedNode,
    down: &AnimatedNode,
    blink: &AnimatedNode,
) -> View {
    let words = signal(super::words(&super::FrameState::IDLE));
    let covered = signal(Words {
        eyes: CLOSED,
        ..words.get_untracked()
    });
    let attention = Attention::current();
    let averted = computed(move || attention.is_some_and(Attention::averted));
    view()
        .size_full()
        .children(SILHOUETTE.map(|shape| {
            greeting_body(
                plain_piece(place, words, move |_| shape),
                shape,
                WelcomeBody::SmallGuide,
            )
        }))
        .children([0, 1].map(|eye| {
            let [across, down, blink] = [*across, *down, *blink];
            dynamic(move || {
                if averted.get() {
                    return plain_eye(place, covered, eye);
                }
                plain_eye(place, words, eye)
                    .bind_translate_x(&across)
                    .bind_translate_y(&down)
                    .bind_transform(TransformKind::ScaleY, &blink)
            })
        }))
}

fn greeting_art(
    place: Memo<Option<Place>>,
    expression: &AnimatedNode,
    down: &AnimatedNode,
    blink: &AnimatedNode,
) -> View {
    let words = signal(super::words(&super::FrameState::IDLE));
    let rise = expression.mul(-4.0).add(down);
    let left = (expression.mul(-2.5), expression.mul(60.0));
    let right = (expression.mul(2.5), expression.mul(-60.0));
    let second_stroke = expression.interpolate(&[0.35, 0.85], &[0.0, 1.0]);
    view()
        .size_full()
        .children(SILHOUETTE.map(|shape| {
            greeting_body(
                plain_piece(place, words, move |_| shape),
                shape,
                WelcomeBody::Greeting,
            )
        }))
        .child(
            view()
                .absolute()
                .pointer_events(nsh_core::PointerEvents::None)
                .style_with(move |style| {
                    let [x, y, unit] = place.get().unwrap_or_default().k;
                    let light = inked(SKYLIGHT.pale.adaptive(), SKYLIGHT.pearl.adaptive(), 0.48);
                    style
                        .left(px(x - 0.418 * unit))
                        .top(px(y - 0.784 * unit))
                        .w(px(0.836 * unit))
                        .h(px(0.528 * unit))
                        .bg_radial()
                        .gradient_from(light)
                        .gradient_via(light.opacity(0.44))
                        .gradient_via_position(percentage(0.36))
                        .gradient_to(light.opacity(0.0))
                        .gradient_to_position(percentage(0.70))
                })
                .opacity(0.0)
                .bind_opacity(&expression.mul(0.60)),
        )
        .children([0, 1].into_iter().flat_map(|eye| {
            let stroke = |slide, turn| {
                plain_eye(place, words, eye)
                    .bind_translate_x(slide)
                    .bind_translate_y(&rise)
                    .bind_rotate(turn)
                    .bind_transform(TransformKind::ScaleY, blink)
            };
            [
                stroke(&left.0, &left.1),
                stroke(&right.0, &right.1).bind_opacity(&second_stroke),
            ]
        }))
}

enum WelcomeBody {
    SmallGuide,
    Greeting,
}

/// Sample one diagonal crown-to-floor ramp in each rounded piece's local coordinates.
fn greeting_body(
    piece: View,
    [across, up, half_width, half_height]: [f32; 4],
    body: WelcomeBody,
) -> View {
    const CROWN: f32 = -1.22;
    const MID: f32 = -0.53;
    const FLOOR: f32 = 0.57;
    let angle = deg(144.0);
    let (right, down) = angle.0.sin_cos();
    let down = -down;
    let center = across * right - up * down;
    let half = half_width * right + half_height * down;
    let start = center - half;
    let end = center + half;
    let middle = MID.clamp(start, end);
    piece.style_with(move |style| {
        let mut mid = SKYLIGHT.flat.adaptive();
        // His own flat colour is too close to the Day ground at this size.
        mid.light = inked(mid, SKYLIGHT.sky.adaptive(), 0.65).light;
        let crown = inked(mid, SKYLIGHT.pearl.adaptive(), 0.24);
        let sky = inked(mid, SKYLIGHT.sky.adaptive(), 0.45);
        let mut foot = inked(sky, SKYLIGHT.edge.adaptive(), 0.12);
        if matches!(body, WelcomeBody::SmallGuide) {
            foot.dark = sky.dark;
        }
        let sample = |p: f32| {
            if p <= MID {
                inked(crown, mid, ((p - CROWN) / (MID - CROWN)).clamp(0.0, 1.0))
            } else {
                inked(mid, foot, ((p - MID) / (FLOOR - MID)).clamp(0.0, 1.0))
            }
        };
        style
            .bg_linear(angle)
            .gradient_from(sample(start))
            .gradient_via(sample(middle))
            .gradient_via_position(percentage((middle - start) / (end - start)))
            .gradient_to(sample(end))
    })
}

fn guide_place(step: Welcome) -> Place {
    let room = if font_scale() <= 1.0 {
        window_state().map_or(0.0, |state| {
            ((f32::from(state.content_bounds.size.height) - 416.0) / 204.0).clamp(0.0, 1.0)
        })
    } else {
        0.0
    };
    let (width, row) = if step == Welcome::Greeting {
        (60.0_f32.mul_add(room, 116.0), 32.0_f32.mul_add(room, 64.0))
    } else {
        (16.0_f32.mul_add(room, 96.0), 64.0)
    };
    let mut place = quiet_place(width);
    place.frame[3] = row;
    place.k[1] = f32::midpoint(row, 2.0 * SILHOUETTE[2][1] * place.k[2]);
    place
}

const WELCOME_WIDTH: f32 = 80.0;
const WELCOME_ROW: f32 = 64.0;

fn voice_place() -> Place {
    let mut place = quiet_place(WELCOME_WIDTH);
    place.frame[3] = WELCOME_ROW;
    place.k[1] -= WELCOME_WIDTH - WELCOME_ROW;
    place
}

fn welcome_frame(
    place: Place,
    art: impl IntoElement,
    displayable: impl Fn() -> bool + 'static,
) -> View {
    welcome_art_frame(place, art, &welcome_arrival(displayable))
}

fn welcome_art_frame(place: Place, art: impl IntoElement, arrival: &AnimatedValue) -> View {
    view().items_center().child(
        face_box(place, art)
            .accessibility_elements_hidden(true)
            .bind_scale(arrival),
    )
}

/// Welcome's Kumo on the Voice step: listening while the microphone check does, its light
/// following `heard` once per frame the cap admits; under reduced motion, the still Listening pose.
pub(crate) fn listening_face(
    listening: impl Fn() -> bool + Copy + 'static,
    heard: Signal<VoiceLevel>,
    appearance: Signal<AppearanceSettings>,
) -> View {
    let place = voice_place();
    let displayable = signal(false);
    welcome_frame(
        place,
        live_art(
            place,
            move |shader| move || welcome_input(listening(), reduce_motion(), shader.get()),
            appearance,
            (heard, VoiceLevel::default()),
            move || {
                if !displayable.get_untracked() {
                    displayable.set(true);
                }
            },
        ),
        move || displayable.get(),
    )
}

/// What the root gives the pop-out window's header Kumo: the peek's facts and the voice he speaks
/// with.
#[derive(Clone)]
pub(crate) struct HeaderKumo {
    pub(crate) facts: Memo<Told>,
    pub(crate) spoken: VoiceLevel,
}

/// The pop-out window's header Kumo: the peek's facts at a header's pace, with no blink at rest.
pub(crate) fn header_face(
    kumo: HeaderKumo,
    appearance: Signal<AppearanceSettings>,
    heard: Signal<VoiceLevel>,
) -> View {
    let facts = kumo.facts;
    let place = Place {
        header: 1.0,
        ..quiet_place(HEADER)
    };
    let art = live_art(
        place,
        // Small beside other content: the header's pace, and no blink at rest.
        move |shader| {
            move || {
                let mut input = Input::new(None, facts.get(), reduce_motion(), shader.get());
                input.focus = Focus::Ambient;
                input
            }
        },
        appearance,
        (heard, kumo.spoken),
        || {},
    );
    view()
        .items_center()
        .child(face_box(place, art).accessibility_elements_hidden(true))
}

/// Kumo's size in the window's header, in points.
const HEADER: f32 = 40.0;

/// Kumo at a fixed placement, shaded while `input(shader)` asks for it.
fn live_art<F: Fn() -> Input + Copy + 'static>(
    place: Place,
    input: impl FnOnce(Memo<bool>) -> F,
    appearance: Signal<AppearanceSettings>,
    voices: (Signal<VoiceLevel>, VoiceLevel),
    art_ready: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    let place = computed(move || Some(place));
    let program = program(|| true);
    let refused = signal(false);
    let shader =
        computed(move || program.with(Option::is_some) && !refused.get() && shaders_available());
    let input = input(shader);
    let frame = element_ref();
    let face = view().size_full().element_ref(&frame);
    let unseen = out_of_sight();
    let read = move || {
        let mut next = input();
        if unseen.get() {
            next.motion = Motion::Reduced;
        }
        next
    };
    // The plain body can't turn its head, so he faces front until the shader draws him.
    let arrived = signal(false);
    let target = signal([0.0; 2]);
    if let Some(attention) = Attention::current() {
        effect(move || {
            let point = attention.get();
            if !matches!(point, AttentionInput::Pointer(_))
                || !shader.get()
                || !arrived.get()
                || read().motion != Motion::Full
            {
                target.set([0.0; 2]);
                return;
            }
            let [x, y, unit] = place.get().unwrap_or_default().k;
            let measure = frame.measure();
            spawn(async move {
                target.set(measure.await.map_or([0.0; 2], |m| {
                    point.direction([m.page.x.0 + x, m.page.y.0 + y - super::EYE[1] * unit])
                }));
            });
        });
    }
    let (words, _) = staged(read, now(), appearance, voices, move |_| target.get(), None);
    let drawn = computed(move || read().shader);
    face.child(cloud(
        program,
        place,
        words,
        (drawn, refused),
        LateFrame::Fixed(signal(false), arrived),
        art_ready,
    ))
}

/// What Welcome's Kumo reads: ready, or listening while the check does.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the check listening, reduced motion and whether shaders draw"
)]
pub(crate) fn welcome_input(listening: bool, reduced: bool, shader: bool) -> Input {
    let facts = Facts {
        listening,
        ..Facts::READY
    };
    let mut input = Input::new(None, Told::only(facts), reduced, shader);
    if !listening {
        input.focus = Focus::Ambient;
    }
    input
}

/// A still Kumo `size` points square, its floor's centre and unit as Welcome and About draw it.
fn quiet_place(size: f32) -> Place {
    Place {
        frame: [0.0, 0.0, size, size],
        k: [size * 0.5, size * (49.0 / 64.0), size * (28.0 / 64.0)],
        ..Place::default()
    }
}

/// How About's Kumo rests between his moves: a smile, with Ready's blink.
const SMILING: Facts = Facts {
    reply_expression: Some(ReplyMood::Happy),
    ..Facts::READY
};
/// How long he rests, which leaves room for one blink, and how long he stays excited.
const BETWEEN_MOVES: Duration = Duration::from_secs(4);
const EXCITED_FOR: Duration = Duration::from_secs(2);

/// About's large Kumo, who smiles, blinks and hops now and then. He is mounted only while `shown`
/// holds in a window on screen and the app isn't in the background (as when the display is off), so
/// out of sight he costs nothing, and holds still under reduced motion.
pub(crate) fn about_face(
    shown: impl Fn() -> bool + Copy + 'static,
    appearance: Signal<AppearanceSettings>,
    heard: Signal<VoiceLevel>,
) -> View {
    let place = about_place();
    let on_screen = window_on_screen();
    let art = when(
        move || on_screen.get() && lifecycle() != Lifecycle::Background && shown(),
        move || {
            live_art(
                place,
                move |shader| {
                    let told = happy_moves(shader);
                    move || Input::new(None, told.get(), reduce_motion(), shader.get())
                },
                appearance,
                (heard, VoiceLevel::default()),
                || {},
            )
        },
    );
    let [left, top, width, height] = place.frame;
    let art = view()
        .absolute()
        .pointer_events(nsh_core::PointerEvents::None)
        .left(px(left))
        .top(px(top))
        .w(px(width))
        .h(px(height))
        .child(art);
    view().items_center().child(
        view()
            .w(px(ABOUT))
            .h(px(ABOUT))
            .accessibility_elements_hidden(true)
            .child(art),
    )
}

/// The square About lays Kumo out in, in points.
const ABOUT: f32 = 160.0;

/// Kumo where [`quiet_place`] puts him in About's square, in a box that reaches past it on every
/// side, with room for a hop.
fn about_place() -> Place {
    let [x, floor, unit] = quiet_place(ABOUT).k;
    let [half, rise, drop] = super::BOX;
    Place {
        frame: [
            x - half * unit,
            floor - rise * unit,
            2.0 * half * unit,
            (rise + drop) * unit,
        ],
        k: [half * unit, rise * unit, unit],
        ..Place::default()
    }
}

/// The smile, with an excited reply's two hops and a finished task's one taking turns over it while
/// there is a shader to draw them.
fn happy_moves(shader: Memo<bool>) -> Signal<Told> {
    let smiling = Told::only(SMILING);
    let told = signal(smiling);
    effect(move || {
        if reduce_motion() || !shader.get() {
            told.set(smiling);
            return;
        }
        // The effect owns the task, so it ends when motion is reduced or the mount goes.
        spawn(async move {
            loop {
                timer(BETWEEN_MOVES).await;
                told.set(Told::only(Facts {
                    reply_expression: Some(ReplyMood::Excited),
                    ..SMILING
                }));
                timer(EXCITED_FOR).await;
                told.set(smiling);
                timer(BETWEEN_MOVES).await;
                let at = now();
                told.set(Told {
                    facts: Facts {
                        run: Run::Done(at),
                        ..SMILING
                    },
                    then: Some((at + DONE, SMILING)),
                });
                timer(DONE).await;
            }
        });
    });
    told
}

fn face_box(place: Place, art: impl IntoElement) -> View {
    let [_, _, width, height] = place.frame;
    view().w(px(width)).h(px(height)).child(art)
}

/// One of the pose's eyes, plain.
fn plain_eye(place: Memo<Option<Place>>, words: Signal<Words>, eye: usize) -> View {
    plain_piece(place, words, move |words| words.eyes[eye])
        .bg(move || words.with(|words| plain_fill(SKYLIGHT.ink, 0.0, words)))
}

/// One rounded piece of the plain Kumo: `shape`'s centre and half size in body units.
fn plain_piece(
    place: Memo<Option<Place>>,
    words: Signal<Words>,
    shape: impl Fn(&Words) -> [f32; 4] + 'static,
) -> View {
    view().absolute().style_with(move |style| {
        let Some(place) = place.get() else {
            return style.hidden();
        };
        let [x, y, unit] = place.k;
        let words = words.get();
        let [across, up, half_width, half_height] = shape(&words);
        style
            .left(px(x + (across - half_width) * unit))
            .top(px(y - (words.pose[2] + up + half_height) * unit))
            .w(px(2.0 * half_width * unit))
            .h(px(2.0 * half_height * unit))
            .rounded(px(half_width.min(half_height) * unit))
    })
}

/// `shade` as the shader draws it: greyed by `grey`, then faded toward the ground by the pose's
/// opacity, staying opaque so the card's edge never shows through.
// shortcut: the ground is a proxy, the theme's background. Most of Kumo (about 37 of its 43 body
// points at the peek) sits above the card, over the desktop, which can be any colour; over Blurred
// glass only the tint is near the background, not the tint over blurred content. #997's opaque
// contract decides it: a fade that knew the real ground would show the card's edge through Kumo.
// Revisit if a desk look over a busy desktop reads wrong.
fn plain_fill(shade: Shade, grey: f32, words: &Words) -> AdaptiveColor {
    let tint = shade.adaptive();
    let opacity = words.pose[3];
    let greyed = if grey <= 0.0 {
        tint
    } else {
        tint.map(|shade| {
            let shade = shade.to_rgb();
            let rgb = [shade.r, shade.g, shade.b];
            let mean = (rgb[0] + rgb[1] + rgb[2]) * GREY_WEIGHT;
            let [r, g, b] =
                std::array::from_fn(|i| rgb[i] * (1.0 - grey) + mean * COOL_GREY[i] * grey);
            Rgba { r, g, b, ..shade }.to_hsla()
        })
    };
    if opacity >= 1.0 {
        greyed
    } else {
        // Opaque even if a theme's background isn't, so the body never lets the card's edge through.
        let ground = theme().background.map(|c| Hsla { a: 1.0, ..c });
        inked(ground, greyed, opacity)
    }
}

/// The next display frame `stage` steps on, asked for only when its cap would draw one.
async fn admitted(stage: &RefCell<Stage>, input: Input, refresh: Option<Duration>) -> Instant {
    loop {
        // shortcut: a rate change waits out the ask under way, at most one capped interval;
        // cancel the wait on a change if that ever shows.
        let ask = stage.borrow().request_at(input).filter(|&ask| ask > now());
        if let Some(ask) = ask {
            let _fine = Os::fine();
            timer_until(ask).await;
        }
        let at = next_frame().await;
        if stage.borrow_mut().admits(input, at, refresh) {
            return at;
        }
    }
}

/// The refresh interval of the display this window is on, or the primary one's, if either tells.
pub(crate) fn refresh() -> Option<Duration> {
    hertz().map(|hertz| Duration::from_secs_f32(hertz.recip()))
}

/// The refresh rate of the display this window is on, or the primary one's, if either tells.
pub(super) fn hertz() -> Option<f32> {
    let on = window_state().and_then(|window| window.display);
    let displays = displays();
    let display = displays
        .iter()
        .find(|display| Some(&display.id) == on.as_ref())
        .or_else(|| displays.iter().find(|display| display.primary))?;
    display.refresh_rate.filter(|hertz| *hertz >= 1.0)
}

#[cfg(all(test, windows))]
mod tests {
    mod frames;
    use nsh_core::shader::UniformType;

    use super::*;

    #[test]
    fn the_shader_compiles_clockless_with_exactly_the_words_the_view_sets_and_their_types() {
        let program = Shader::compile(&shader_source()).expect("Kumo's shader compiles");
        assert!(
            !program.animated(),
            "it reads no clock, so a still pose draws once"
        );
        let declared: Vec<(&str, UniformType)> = program
            .uniforms()
            .iter()
            .map(|field| (&*field.name, field.ty))
            .collect();
        assert_eq!(declared, [("w", UniformType::Vec4Array(44))]);
        let place = Place::default().packed(super::super::words(&super::super::FrameState::IDLE));
        assert_eq!((9 + place.len(), SKYLIGHT.colors(false).len()), (14, 29));
    }

    #[test]
    fn the_compiler_that_passes_kumo_s_shader_refuses_it_with_one_wrong_type() {
        // The pass above is the validator's the GPU pipeline is built with: the same source
        // with one function returning the wrong type doesn't compile.
        let source = shader_source();
        let broken = source.replacen("fn sq(x: f32) -> f32", "fn sq(x: f32) -> vec2f", 1);
        assert_ne!(broken, source);
        assert!(Shader::compile(&broken).is_err());
    }
}
