//! Kumo's view: one shader box for Kumo and the trail, its word on the card, plain views where no
//! shader draws, and the task that waits for whatever the presenter asked for.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Weak;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use kumochi_protocol::message::AppearanceSettings;
use kumochi_shell_core::presence::frame_rate::Focus;
use kumochi_shell_core::presence::geometry::peek::Action;
use kumochi_shell_core::presence::kumo::{Facts, Mood, Motion, Wake};
use kumochi_shell_core::voice::level::VoiceLevel;
use nsh_base::theme;
use nsh_core::color::Rgba;
use nsh_core::element::desktop::{displays, window_state};
use nsh_core::element::{
    Accessible, AdaptiveColor, AnyElement, IntoElement, Memo, ParentElement, ShaderErrorEvent,
    Signal, Styled, View, blocking, color, computed, effect, next_frame, px, reduce_motion, shader,
    shaders_available, signal, spawn, timer, timer_until, untracked, view, when,
};
use nsh_core::shader::{Shader, UniformValue};
use nsh_core::time::now;

use super::{Input, Place, Preset, Shown, Stage, Words};
use crate::platform::shell::pointer::PullInput;
use crate::platform::shell::{DockGeometry, PeekCopy, Told};
use crate::platform::{Os, Timers};
use crate::ui::card;
use crate::ui::motion::Reveal;
use crate::ui::theme::Tone;

const SOURCE: &str = include_str!("../kumo.wgsl");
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

fn shader_source() -> String {
    let [r, g, b] = COOL_GREY;
    format!(
        "const GREY_WEIGHT: f32 = {GREY_WEIGHT};\nconst GREY: vec3f = vec3f({r}, {g}, {b});\n{SOURCE}"
    )
}

/// The shader's palette from the theme, in the order `kumo.wgsl` indexes it after the placement:
/// top, mid, low, ink and shadow.
const PALETTE: [Tone; 5] = [
    Tone::KumoTop,
    Tone::KumoMid,
    Tone::KumoFloor,
    Tone::KumoEye,
    Tone::KumoShadow,
];

/// The body's base and three lobes as the shader joins them, each a centre and half size in body
/// units, for the plain Kumo.
const SILHOUETTE: [[f32; 4]; 4] = [
    [0.01, 0.19, 0.56, 0.19],
    [-0.542, 0.365, 0.365, 0.365],
    [-0.021, 0.542, 0.542, 0.542],
    [0.5625, 0.333, 0.354, 0.354],
];

/// Kumo on the open peek, mounted and gone with it, and the warm-up after each of the shortcut's
/// `chords`, which counts its key-downs. `facts` are the same ones the bar reads; `heard` is the
/// pending hold's level and `spoken` the link speaker's; `pulls` are the steps of its pull.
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
    pulls: Receiver<PullInput>,
) -> [AnyElement; 2] {
    let place = computed(move || {
        let geometry = geometry.get()?;
        if geometry.preview.is_some()
            || !reveal.open() && !reveal.panel_requested() && reveal.visible() <= 0.0
        {
            return None;
        }
        let width = match preset {
            Some(preset) => Some(theme().number(preset.width.token())?),
            None => None,
        };
        let (travel, header) = reveal.travel();
        super::place(geometry, width, travel, header)
    });
    // Compiled once, by the warm-up or the first peek, whichever comes first.
    let compiled = Rc::new(OnceCell::new());
    let program = move || {
        compiled
            .get_or_init(|| {
                let program = Shader::compile(&shader_source()).ok();
                if program.is_none() {
                    drop(blocking(|| {
                        tracing::warn!("Kumo's shader didn't compile; drawing the plain Kumo");
                    }));
                }
                program
            })
            .clone()
    };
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
    let warm = program.clone();
    [
        when(
            move || warming.get() && geometry.with(Option::is_some) && shaders_available(),
            move || {
                warm().map_or_else(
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
            move || place.with(Option::is_some),
            move || {
                mounted(
                    facts,
                    (place, geometry),
                    preset,
                    (program(), appearance),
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

/// The open peek's Kumo: the stage and its clock, its pull, the cloud's box and the word.
#[expect(
    clippy::too_many_arguments,
    reason = "the open peek's Kumo reads each root-owned signal and level it shows"
)]
fn mounted(
    facts: Memo<Told>,
    (place, geometry): (Memo<Option<Place>>, Signal<Option<DockGeometry>>),
    preset: Option<Preset>,
    (program, appearance): (Option<Shader>, Signal<AppearanceSettings>),
    reveal: Reveal,
    copy: Signal<PeekCopy>,
    publish: fn(Weak<Action>),
    (heard, spoken): (Signal<VoiceLevel>, VoiceLevel),
    pulls: Receiver<PullInput>,
) -> [AnyElement; 2] {
    let start = now();
    let compiles = program.is_some();
    let refused = signal(false);
    // A memo, so a place that moves and still holds the cloud doesn't step the presenter.
    let fits = computed(move || place.with(|place| place.is_some_and(Place::drawn)));
    // Read after the mount too: the platform learns it has no GPU when its first shader mounts.
    let read = move || {
        let mut input = Input::new(
            preset,
            facts.get(),
            reduce_motion(),
            compiles && !refused.get() && shaders_available() && fits.get(),
        );
        if reveal.panel_requested() {
            input.focus = Focus::Ambient;
        }
        input
    };
    let (words, mood, stage) = staged(read, start, appearance, (heard, spoken));
    follow(pulls, geometry, stage, move || {
        let input = read();
        if input.shader {
            input.motion
        } else {
            Motion::Reduced
        }
    });
    let card = computed(move || place.get().map(|p| p.card));
    let place = computed(move || {
        let place = place.get()?;
        Some(words.with(|words| words.lift.map_or(place, |lift| place.lifted(lift))))
    });
    let drawn = computed(move || read().shader);
    let cloud = cloud(program, place, words, (drawn, refused));
    let lines = computed(move || match preset {
        Some(_) => PeekCopy::preset(mood.get()),
        None => copy.get(),
    });
    let cloud = view()
        .absolute()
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

/// A mount's stage, with the signal that steps it at once.
type Staged = (Rc<RefCell<Stage>>, Signal<u64>);

/// Feeds the pull's steps to the mount's stage: a press grabs Kumo from the dock placed last, at
/// the stage's `motion`, and starts its frames, and a new dock loses a pull grabbed on another.
fn follow(
    pulls: Receiver<PullInput>,
    geometry: Signal<Option<DockGeometry>>,
    (stage, kick): Staged,
    motion: impl Fn() -> Motion + 'static,
) {
    // An earlier mount's steps: its pull went with it.
    while pulls.try_recv().is_ok() {}
    let placed = Rc::clone(&stage);
    effect(move || placed.borrow_mut().placed(geometry.get()));
    spawn(async move {
        while let Ok(input) = pulls.recv().await {
            let (g, motion) = untracked(|| (geometry.get(), motion()));
            if stage.borrow_mut().pull(input, g, motion) {
                kick.update(|count| *count += 1);
            }
        }
    });
}

/// A mount's stage: the presenter stepped as `read` changes, when the wake it asked for comes and
/// when kicked, following `heard` while it listens and `spoken` while it speaks; the words and
/// mood it shows.
fn staged(
    read: impl Fn() -> Input + Copy + 'static,
    start: Instant,
    appearance: Signal<AppearanceSettings>,
    (heard, spoken): (Signal<VoiceLevel>, VoiceLevel),
) -> (Signal<Words>, Signal<Mood>, Staged) {
    let first = untracked(read);
    let stage = Rc::new(RefCell::new(Stage::new(
        first.told.at(start),
        start,
        spoken,
    )));
    {
        let stage = Rc::clone(&stage);
        effect(move || stage.borrow_mut().rate = appearance.with(|settings| settings.kumo_rate));
    }
    let hearing = Rc::clone(&stage);
    effect(move || hearing.borrow_mut().heard = heard.get());
    let kick = signal(0_u64);
    let begun = stage.borrow_mut().step(first, start);
    let (words, mood) = (signal(begun.words), signal(begun.state));
    let show = move |next: Shown| {
        // The pin's write allocates before it compares, so an equal one is skipped here.
        if words.with_untracked(|words| *words != next.words) {
            words.set(next.words);
        }
        if mood.with_untracked(|mood| *mood != next.state) {
            mood.set(next.state);
        }
        next.wake
    };
    let stepped = Rc::clone(&stage);
    effect(move || {
        let (input, refresh, _) = (read(), refresh(), kick.get());
        let mut wake = show(stepped.borrow_mut().step(input, now()));
        let stage = Rc::clone(&stepped);
        // This run's task ends at the effect's next run and when the mount goes, so at most one
        // wake is ever pending and a gone mount leaves none.
        spawn(async move {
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
                wake = show(stage.borrow_mut().step(input, now));
            }
        });
    });
    (words, mood, (stage, kick))
}

/// The cloud where shaders draw and `drawn` holds, else the plain Kumo. A pipeline the device
/// refuses sets `refused`, which `drawn` reads.
fn cloud(
    program: Option<Shader>,
    place: Memo<Option<Place>>,
    words: Signal<Words>,
    (drawn, refused): (Memo<bool>, Signal<bool>),
) -> impl IntoElement {
    when(
        move || drawn.get(),
        move || {
            let Some(program) = program.clone() else {
                return view().into_element();
            };
            // The plain Kumo stays under the cloud until its first shaded frame, which a device
            // opening with the peek holds back for about 180 ms.
            let ready = signal(false);
            // Every word goes as one uniform: each bound uniform is a binding the pin resolves
            // again when it changes, so one costs fewer allocation requests than eleven.
            let cloud = shader()
                .source(program)
                .size_full()
                .on_error(move |_: &ShaderErrorEvent| refused.set(true))
                .on_ready(move |(): &()| ready.set(true))
                .uniform("w", move || {
                    let placed = place.get().unwrap_or_default();
                    let pose = words.get();
                    let numbers = pose.packed().into_iter().chain(placed.packed());
                    let palette = PALETTE.map(|tone| color(tint(tone)).into());
                    UniformValue::List(numbers.map(UniformValue::from).chain(palette).collect())
                });
            view()
                .size_full()
                .child(when(
                    move || !ready.get(),
                    move || plain(place, words).absolute(),
                ))
                .child(cloud)
                .into_element()
        },
    )
    .otherwise(move || plain(place, words))
}

/// Kumo from plain views, for a machine whose shaders don't draw: the silhouette in one tone and
/// the pose's eyes, still.
fn plain(place: Memo<Option<Place>>, words: Signal<Words>) -> View {
    view()
        .size_full()
        .children(SILHOUETTE.map(|shape| blob(place, words, Tone::KumoMid, move |_| shape)))
        .children([0, 1].map(|eye| blob(place, words, Tone::KumoEye, move |words| words.eyes[eye])))
}

pub(crate) fn welcome_face() -> View {
    quiet_face(WELCOME)
}

/// Kumo's size on Welcome, in points.
const WELCOME: f32 = 64.0;

/// Welcome's Kumo on the Voice step: listening while the microphone check does, its light
/// following `heard` once per frame the cap admits; under reduced motion, the still Listening pose.
pub(crate) fn listening_face(
    listening: impl Fn() -> bool + Copy + 'static,
    heard: Signal<VoiceLevel>,
    appearance: Signal<AppearanceSettings>,
) -> View {
    let place = computed(|| Some(quiet_place(WELCOME)));
    // Its own compile, beside the peek's: the cost of a second pipeline, measured at the desk.
    let program = Shader::compile(&shader_source()).ok();
    let compiles = program.is_some();
    let refused = signal(false);
    let read = move || {
        welcome_input(
            listening(),
            reduce_motion(),
            compiles && !refused.get() && shaders_available(),
        )
    };
    let (words, _, _) = staged(read, now(), appearance, (heard, VoiceLevel::default()));
    let drawn = computed(move || read().shader);
    view().items_center().child(
        view()
            .size(px(WELCOME))
            .accessibility_elements_hidden(true)
            .child(cloud(program, place, words, (drawn, refused))),
    )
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
    Input::new(None, Told::only(facts), reduced, shader)
}

/// A still Kumo `size` points square, its floor's centre and unit as Welcome and About draw it.
fn quiet_place(size: f32) -> Place {
    let k = [size * 0.5, size * (49.0 / 64.0), size * (28.0 / 64.0), 0.0];
    Place {
        frame: [0.0, 0.0, size, size],
        k,
        reach: k[1] / k[2],
        ..Place::default()
    }
}

pub(crate) fn about_face() -> View {
    quiet_face(160.0)
}

pub(crate) fn header_face() -> View {
    quiet_face(40.0)
}

fn quiet_face(size: f32) -> View {
    let place = computed(move || Some(quiet_place(size)));
    let words = signal(super::words(&super::FrameState::IDLE));
    view()
        .items_center()
        .child(view().size(px(size)).child(plain(place, words)))
}

/// One rounded piece of the plain Kumo: `shape`'s centre and half size in body units.
fn blob(
    place: Memo<Option<Place>>,
    words: Signal<Words>,
    tone: Tone,
    shape: impl Fn(&Words) -> [f32; 4] + 'static,
) -> View {
    view()
        .absolute()
        .bg(move || {
            let tint = tint(tone);
            words.with(|words| plain_fill(tint, tone, words))
        })
        .style_with(move |style| {
            let Some(place) = place.get() else {
                return style.hidden();
            };
            let [x, y, unit, _] = place.k;
            let [across, up, half_width, half_height] = shape(&words.get());
            style
                .left(px(x + (across - half_width) * unit))
                .top(px(y - (up + half_height) * unit))
                .w(px(2.0 * half_width * unit))
                .h(px(2.0 * half_height * unit))
                .rounded(px(half_width.min(half_height) * unit))
        })
}

fn tint(tone: Tone) -> AdaptiveColor {
    let theme = theme();
    theme.color(tone.token()).unwrap_or(theme.primary)
}

fn plain_fill(tint: AdaptiveColor, tone: Tone, words: &Words) -> AdaptiveColor {
    let brightness = words.pose[3];
    // The shader puts the eyes over the greyed body, then dims both together.
    let grey = if tone == Tone::KumoEye {
        0.0
    } else {
        words.fx[0]
    };
    if grey <= 0.0 && brightness >= 1.0 {
        return tint;
    }
    tint.map(|shade| {
        let shade = shade.to_rgb();
        let rgb = [shade.r, shade.g, shade.b];
        let mean = (rgb[0] + rgb[1] + rgb[2]) * GREY_WEIGHT;
        let [r, g, b] = std::array::from_fn(|i| {
            (rgb[i] * (1.0 - grey) + mean * COOL_GREY[i] * grey) * brightness
        });
        Rgba { r, g, b, ..shade }.to_hsla()
    })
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

/// The refresh interval of the display the dock is on, or the primary one's, if either tells.
fn refresh() -> Option<Duration> {
    let on = window_state().and_then(|window| window.display);
    let displays = displays();
    let display = displays
        .iter()
        .find(|display| Some(&display.id) == on.as_ref())
        .or_else(|| displays.iter().find(|display| display.primary))?;
    let hertz = display.refresh_rate.filter(|hertz| *hertz >= 1.0)?;
    Some(Duration::from_secs_f32(hertz.recip()))
}

#[cfg(all(test, windows))]
mod tests {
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
        assert_eq!(declared, [("w", UniformType::Vec4Array(18))]);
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
