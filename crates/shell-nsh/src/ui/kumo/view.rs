//! Kumo's view: one shader box for Kumo and the trail, its word on the card, plain views where no
//! shader draws, and the task that waits for whatever the presenter asked for.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Weak;
use std::time::{Duration, Instant};

use kumochi_protocol::message::AppearanceSettings;
use kumochi_shell_core::presence::frame_rate::Focus;
use kumochi_shell_core::presence::geometry::peek::Action;
use kumochi_shell_core::presence::kumo::{Facts, Mood, Wake};
use kumochi_shell_core::voice::level::VoiceLevel;
use nsh_base::theme;
use nsh_core::color::{Hsla, Rgba};
use nsh_core::element::desktop::{displays, window_state};
use nsh_core::element::{
    Accessible, AdaptiveColor, AnyElement, IntoElement, Memo, ParentElement, ShaderErrorEvent,
    Signal, Styled, View, blocking, color, computed, effect, next_frame, px, reduce_motion, shader,
    shaders_available, signal, spawn, timer, timer_until, untracked, view, when,
};
use nsh_core::shader::{Shader, UniformValue};
use nsh_core::time::now;

use super::{Input, Place, Preset, Shown, Stage, Words};
use crate::platform::shell::{DockGeometry, PeekCopy, Told};
use crate::platform::{Os, Timers};
use crate::ui::card;
use crate::ui::control::inked;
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
/// How long Kumo waits for the cloud's first shaded frame before showing the plain Kumo: a cold
/// device took 331 to 392 ms on the reference machine (docs/development/kumo.md).
const FIRST_FRAME_WITHIN: Duration = Duration::from_millis(500);

fn shader_source() -> String {
    let [r, g, b] = COOL_GREY;
    format!(
        "const GREY_WEIGHT: f32 = {GREY_WEIGHT};\nconst GREY: vec3f = vec3f({r}, {g}, {b});\n{SOURCE}"
    )
}

/// The shader's palette from the theme, in the order `kumo.wgsl` indexes it after the placement:
/// top, mid, low, ink and shadow. The ground follows them.
const PALETTE: [Tone; 5] = [
    Tone::KumoTop,
    Tone::KumoMid,
    Tone::KumoFloor,
    Tone::KumoEye,
    Tone::KumoShadow,
];

/// The five tones as the theme has them.
fn shared_palette() -> [AdaptiveColor; 5] {
    PALETTE.map(tint)
}

/// `shared` on the peek, the header's cut at the header pose, and the two mixed between: the
/// dock's Kumo keeps one material as it rises into the panel's header.
pub(crate) fn mixed(
    shared: [AdaptiveColor; 5],
    header: [AdaptiveColor; 5],
    at: f32,
) -> [AdaptiveColor; 5] {
    if at <= 0.0 {
        return shared;
    }
    if at >= 1.0 {
        return header;
    }
    // Oklab, so white to lavender keeps its hue instead of passing through pink.
    std::array::from_fn(|i| {
        AdaptiveColor::new(
            shared[i].light.mix_oklab(header[i].light, 1.0 - at),
            shared[i].dark.mix_oklab(header[i].dark, 1.0 - at),
        )
    })
}

/// Tint the Day crown off the card and shade its lavender mid so the dome stays lit.
fn header_palette(
    [mut top, mut mid, floor, eye, shadow]: [AdaptiveColor; 5],
) -> [AdaptiveColor; 5] {
    top.light = top.light.mix_oklab(mid.light, 0.25);
    mid.light = mid.light.mix_oklab(shadow.light, 0.92);
    [top, mid, floor, eye, shadow]
}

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
/// pending hold's level and `spoken` the link speaker's.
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
                    place,
                    preset,
                    (program(), appearance),
                    reveal,
                    copy,
                    publish,
                    (heard, spoken.clone()),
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
    place: Memo<Option<Place>>,
    preset: Option<Preset>,
    (program, appearance): (Option<Shader>, Signal<AppearanceSettings>),
    reveal: Reveal,
    copy: Signal<PeekCopy>,
    publish: fn(Weak<Action>),
    (heard, spoken): (Signal<VoiceLevel>, VoiceLevel),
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
    let (words, mood) = staged(read, start, appearance, (heard, spoken));
    let drawn = computed(move || read().shader);
    let cloud = cloud(program, place, words, (drawn, refused));
    let lines = computed(move || match preset {
        Some(_) => PeekCopy::preset(mood.get()),
        None => copy.get(),
    });
    let card = computed(move || place.get().map(|p| p.card));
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

/// A mount's stage: the presenter stepped as `read` changes and when the wake it asked for comes,
/// following `heard` while it listens and `spoken` while it speaks; the words and mood it shows.
fn staged(
    read: impl Fn() -> Input + Copy + 'static,
    start: Instant,
    appearance: Signal<AppearanceSettings>,
    (heard, spoken): (Signal<VoiceLevel>, VoiceLevel),
) -> (Signal<Words>, Signal<Mood>) {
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
    effect(move || {
        let (input, refresh) = (read(), refresh());
        let mut wake = show(stage.borrow_mut().step(input, now()));
        let stage = Rc::clone(&stage);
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
    (words, mood)
}

/// The cloud where shaders draw and `drawn` holds, else the plain Kumo. A pipeline the device
/// refuses sets `refused`, which `drawn` reads.
fn cloud(
    program: Option<Shader>,
    place: Memo<Option<Place>>,
    words: Signal<Words>,
    (drawn, refused): (Memo<bool>, Signal<bool>),
) -> impl IntoElement {
    // Per theme change, not per frame: the two ends of the palette, mixed by the placement's
    // header. A memo keeps a runtime token change rerunning the binding with both new.
    let palettes = computed(move || {
        let shared = shared_palette();
        [shared, header_palette(shared)]
    });
    when(
        move || drawn.get(),
        move || {
            let Some(program) = program.clone() else {
                return view().into_element();
            };
            // Kumo waits for its first shaded frame, so the plain Kumo never steps in for one that
            // comes in time; past the bound it stands in under the cloud until that frame.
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
                    let numbers = pose
                        .packed(placed.peek_share)
                        .into_iter()
                        .chain(placed.packed());
                    let [shared, header] = palettes.get();
                    let palette =
                        mixed(shared, header, placed.header).map(|tone| color(tone).into());
                    let ground = color(theme().background).into();
                    UniformValue::List(
                        numbers
                            .map(UniformValue::from)
                            .chain(palette)
                            .chain([ground])
                            .collect(),
                    )
                });
            view()
                .size_full()
                .child(when(
                    move || !ready.get(),
                    move || {
                        let late = signal(false);
                        // Ends with the wait, at the first frame or when the mount goes.
                        spawn(async move {
                            timer(FIRST_FRAME_WITHIN).await;
                            late.set(true);
                        });
                        when(move || late.get(), move || plain(place, words).absolute())
                    },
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
    live_face(
        WELCOME,
        move |shader| welcome_input(listening(), reduce_motion(), shader),
        appearance,
        (heard, VoiceLevel::default()),
        0.0,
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
    live_face(
        HEADER,
        // Small beside other content: the header's pace, and no blink at rest.
        move |shader| {
            let mut input = Input::new(None, facts.get(), reduce_motion(), shader);
            input.focus = Focus::Ambient;
            input
        },
        appearance,
        (heard, kumo.spoken),
        1.0,
    )
}

/// Kumo's size in the window's header, in points.
const HEADER: f32 = 40.0;

/// A still-placed Kumo `size` points square, shaded while `input(shader)` asks for it.
fn live_face(
    size: f32,
    input: impl Fn(bool) -> Input + Copy + 'static,
    appearance: Signal<AppearanceSettings>,
    voices: (Signal<VoiceLevel>, VoiceLevel),
    header: f32,
) -> View {
    let place = computed(move || Some(quiet_place(size, header)));
    // Its own compile, beside the peek's: the cost of a second pipeline, measured at the desk.
    let program = Shader::compile(&shader_source()).ok();
    let compiles = program.is_some();
    let refused = signal(false);
    let read = move || input(compiles && !refused.get() && shaders_available());
    let (words, _) = staged(read, now(), appearance, voices);
    let drawn = computed(move || read().shader);
    view().items_center().child(
        view()
            .size(px(size))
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
fn quiet_place(size: f32, header: f32) -> Place {
    let k = [size * 0.5, size * (49.0 / 64.0), size * (28.0 / 64.0), 0.0];
    Place {
        frame: [0.0, 0.0, size, size],
        k,
        reach: k[1] / k[2],
        header,
        ..Place::default()
    }
}

pub(crate) fn about_face() -> View {
    quiet_face(160.0)
}

fn quiet_face(size: f32) -> View {
    let place = computed(move || Some(quiet_place(size, 0.0)));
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

/// `tint` as the shader draws it: greyed by the pose's grey word (the body only), then faded
/// toward the ground by its opacity, staying opaque so the card's edge never shows through.
// shortcut: the ground is a proxy, the theme's background. Most of Kumo (about 37 of its 43 body
// points at the peek) sits above the card, over the desktop, which can be any colour; over Blurred
// glass only the tint is near the background, not the tint over blurred content. #997's opaque
// contract decides it: a fade that knew the real ground would show the card's edge through Kumo.
// Revisit if a desk look over a busy desktop reads wrong.
fn plain_fill(tint: AdaptiveColor, tone: Tone, words: &Words) -> AdaptiveColor {
    let opacity = words.pose[3];
    let grey = if tone == Tone::KumoEye {
        0.0
    } else {
        words.fx[0]
    };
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
        assert_eq!(declared, [("w", UniformType::Vec4Array(19))]);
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
