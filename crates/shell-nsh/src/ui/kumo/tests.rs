#![expect(
    clippy::float_cmp,
    reason = "these words are copied constants and exact products, so they compare exactly"
)]

use std::time::{Duration, Instant};

use kumochi_protocol::message::{KumoRate, ReplyMood};
use kumochi_shell_core::link::LinkState;
use kumochi_shell_core::presence::frame_rate::Focus;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::{RoundedRect, Visibility};
use kumochi_shell_core::presence::kumo::{
    Facts, FrameState, Mood, Motion, Presenter, Run, Voice, Wake,
};
use kumochi_shell_core::presence::role::Report;
use kumochi_shell_core::voice::level::VoiceLevel;

use super::{Input, Place, Preset, SPREAD, Stage, Words, place, words};
use crate::platform::shell::{DockGeometry, Told};
use crate::ui::theme::{Backdrop, Look, Size};
use crate::words::catalog;

const STATES: [(&str, Mood); 10] = [
    ("ready", Mood::Ready),
    ("listening", Mood::Listening),
    ("speaking", Mood::Speaking),
    ("thinking", Mood::Thinking),
    ("working", Mood::Working),
    ("done", Mood::Done),
    ("needs-you", Mood::NeedsYou),
    ("failed", Mood::Failed),
    ("offline", Mood::Offline),
    ("quiet", Mood::Quiet),
];

const AREA: [i32; 4] = [0, 0, 1600, 900];

fn live(facts: Facts) -> Input {
    Input::new(None, Told::only(facts), false, true)
}

fn run(run: Run) -> Facts {
    Facts {
        run,
        ..Facts::READY
    }
}

/// Whether each word of `got` is `want`'s, to the rounding of a few f32 steps.
fn near(got: [f32; 4], want: [f32; 4]) -> bool {
    got.iter()
        .zip(want)
        .all(|(got, want)| (got - want).abs() < 1e-6)
}

fn open(position: Position, scale: f32) -> DockGeometry {
    DockGeometry::new(position, AREA, scale, Some(Visibility::Open)).expect("the desktop fits it")
}

thread_local! {
    /// The host report the next mounted card states.
    static REPORT: std::cell::Cell<Option<Report>> = const { std::cell::Cell::new(None) };
}

/// The open card's accessibility hint, then the one after a key loss, on a host whose report is
/// `report`.
fn open_hints(report: Report) -> [Option<String>; 2] {
    use nsh_core::element::{Component, IntoElement, NoEvent, Root, Scope, computed, signal};
    use nsh_core::{ApproxTextEngine, Core, MountItem, Points};

    use crate::platform::shell::PeekCopy;
    use crate::ui::{card, motion::Reveal};

    struct Card;

    impl Component for Card {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            if let Some(report) = REPORT.take() {
                crate::platform::shortcut::report_keys(report);
            }
            crate::platform::shortcut::lose_keys_later();
            let geometry = open(Position::TopCenter, 1.0);
            let reveal = Reveal::new(signal(Some(geometry)), None);
            card::lines(
                computed(move || place(geometry, None, 1.0, 0.0).map(|p| p.card)),
                computed(PeekCopy::default),
                reveal,
                |_| {},
            )
        }
    }

    let mut core = Core::new(
        ApproxTextEngine,
        nsh_core::Size::new(Points(440.0), Points(200.0)),
    );
    core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
    REPORT.set(Some(report));
    core.mount_root(&Root::new::<Card>(|| ()));
    let hint = |core: &mut Core<ApproxTextEngine>| {
        let items = core.commit()?.items;
        items.into_iter().rev().find_map(|item| match item {
            MountItem::ViewProps { props, .. }
                if props.accessibility.label.as_deref() == Some("Open Kumochi") =>
            {
                props.accessibility.hint.as_deref().map(str::to_owned)
            }
            _ => None,
        })
    };
    let shown = hint(&mut core);
    crate::platform::shortcut::lose_keys_now();
    core.run_component_tasks();
    [shown, hint(&mut core)]
}

#[test]
fn the_peek_only_advertises_opening_by_shortcut_on_a_host_with_keys() {
    use kumochi_shell_core::presence::role::Role;
    use kumochi_shell_core::strings::Text;

    let strings = catalog();
    let keyboard = Some(strings.with_app(Text::PeekKeyboardOpen));
    let menu = Some(strings.with_app(Text::PeekMenuOpen));
    assert_eq!(open_hints(Report::wired(&[Role::Keys]))[0], keyboard);
    assert_eq!(open_hints(Report::wired(&[]))[0], menu);
}

/// A shown card's hint turns from the shortcut to the menu once the keys are lost. Mutation:
/// read the build's report instead of the keys' state.
#[test]
fn the_peek_points_at_the_menu_once_the_keys_are_lost() {
    use kumochi_shell_core::presence::role::Role;
    use kumochi_shell_core::strings::Text;

    let strings = catalog();
    assert_eq!(
        open_hints(Report::wired(&[Role::Keys])),
        [Text::PeekKeyboardOpen, Text::PeekMenuOpen].map(|hint| Some(strings.with_app(hint)))
    );
}

#[test]
fn the_idle_pose_is_exactly_the_approved_rest_face() {
    assert_eq!(
        words(&FrameState::IDLE),
        Words {
            pose: [1.0, 1.0, 0.0, 1.0],
            eyes: [[-0.2, 0.4, 0.052, 0.101], [0.2, 0.4, 0.052, 0.101]],
            lids: [[0.0; 4]; 2],
            light: [183.0 / 255.0, 164.0 / 255.0, 1.0, 0.7],
            glow: [0.08, 0.62, 0.59, 1.0],
            fx: [0.0; 4],
        }
    );
}

#[test]
fn each_channel_of_a_pose_reaches_its_word_in_the_drawing_s_units() {
    let mut pose = FrameState::IDLE;
    pose.body_scale.x = 0.97;
    pose.body_scale.y = 1.05;
    pose.body_lift = 0.075;
    pose.opacity = 0.5;
    pose.saturation = 0.25;
    pose.eyes[1].center.x += 0.1;
    pose.eyes[1].center.y -= 0.05;
    pose.eyes[1].half_w = 0.0275;
    pose.eyes[1].half_h = 0.049;
    pose.eyes[1].lid = 0.3;
    pose.eyes[0].smile = 1.0;
    pose.eyes[0].droop = 0.4;
    pose.glow_k = 1.6;
    pose.glow_pos.x += 0.1;
    pose.glow_pos.y -= 0.1;
    pose.glow_r *= 2.0;
    pose.rim_k = 1.5;
    pose.mouth = 0.25;
    let got = words(&pose);
    // An offset of 0.1 in the presenter's units is 0.114 here; half a size is half the rest.
    assert!(near(got.pose, [0.97, 1.05, 0.0855, 0.5]), "{:?}", got.pose);
    assert!(
        near(got.eyes[1], [0.314, 0.343, 0.026, 0.0505]),
        "{:?}",
        got.eyes[1]
    );
    assert_eq!(got.eyes[0], [-0.2, 0.4, 0.052, 0.101]);
    assert_eq!(got.lids, [[0.0, 1.0, 0.4, 0.0], [0.3, 0.0, 0.0, 0.0]]);
    assert_eq!(got.light[3], 1.6);
    assert!(near(got.glow, [0.194, 0.506, 1.18, 1.5]), "{:?}", got.glow);
    assert_eq!(got.fx, [0.75, 0.25, 0.0, 0.0]);
    // The rain falls by its own clock, not the surface drift's.
    pose.time = 3.0;
    assert_eq!(words(&pose).fx[3], 0.0);
    pose.rain = 0.5;
    pose.rain_secs = 2.0;
    assert_eq!(words(&pose).fx, [0.75, 0.25, 0.5, 2.0]);
    // The light's colour is the state's own: Listening's #6FE0EE at its still strength.
    let held = Facts {
        listening: true,
        ..Facts::READY
    };
    let listening = Presenter::new(Mood::Listening, 1).present(
        Told::only(held),
        Instant::now(),
        Motion::Reduced,
        0.0,
    );
    let light = words(&listening.pose).light;
    assert!(
        near(light, [111.0 / 255.0, 224.0 / 255.0, 238.0 / 255.0, 0.55]),
        "{light:?}"
    );
    // The shader reads them in this order.
    assert_eq!(
        got.packed(),
        [
            got.pose,
            got.eyes[0],
            got.lids[0],
            got.eyes[1],
            got.lids[1],
            got.light,
            got.glow,
            got.fx
        ]
    );
}

#[test]
fn each_state_shows_its_word_and_sets_no_channel_the_shader_lacks() {
    let now = Instant::now();
    let strings = catalog();
    for ((name, state), word) in STATES.into_iter().zip([
        "Ready",
        "Listening",
        "Speaking",
        "Thinking",
        "Working",
        "Done",
        "Needs you",
        "Something failed",
        "Offline",
        "Quiet",
    ]) {
        let preset = Preset::parse(name).expect(name);
        let facts = preset.facts_at_mount(now).at(now);
        assert_eq!(facts.mood(now), state, "{name}");
        let mut stage = Stage::new(facts, now, VoiceLevel::default());
        let shown = stage.step(live(facts), now);
        assert_eq!(strings.get(shown.state.word()), word);
        // `words` has no place for blush or sparkle; a presenter that starts setting them needs one.
        let mut presenter = Presenter::new(state, 1);
        for motion in [Motion::Full, Motion::Reduced] {
            let pose = presenter.present(Told::only(facts), now, motion, 1.0).pose;
            assert_eq!(
                (pose.blush, pose.eyes[0].sparkle, pose.eyes[1].sparkle),
                (0.0, 0.0, 0.0),
                "{name}"
            );
        }
    }
}

#[test]
fn a_reply_mood_reaches_the_eyes_words_and_keeps_the_state_s_word() {
    let now = Instant::now();
    let rows = [
        (
            ReplyMood::Happy,
            [-0.2, 0.4, 0.052, 0.101],
            [0.0, 1.0, 0.0, 0.0],
            0.04,
        ),
        (
            ReplyMood::Sad,
            [-0.2, 0.4, 0.052, 0.101],
            [0.45, 0.0, 1.0, 0.0],
            -0.035,
        ),
        (
            ReplyMood::Excited,
            [-0.2, 0.4, 0.052 * 1.30, 0.101 * 1.35],
            [0.0; 4],
            0.05,
        ),
    ];
    for (mood, left_eye, lids, lift) in rows {
        let facts = Facts {
            reply_expression: Some(mood),
            ..Facts::READY
        };
        let mut stage = Stage::new(Facts::READY, now, VoiceLevel::default());
        // Reduced motion shows the mood's still pose at once.
        let shown = stage.step(Input::new(None, Told::only(facts), true, true), now);
        assert_eq!(shown.state, Mood::Ready, "{mood:?}");
        assert!(
            near(shown.words.eyes[0], left_eye),
            "{mood:?}: {:?}",
            shown.words.eyes[0]
        );
        assert!(
            near(shown.words.lids[0], lids),
            "{mood:?}: {:?}",
            shown.words.lids[0]
        );
        assert!(
            near(shown.words.lids[1], lids),
            "{mood:?}: {:?}",
            shown.words.lids[1]
        );
        assert!((shown.words.pose[2] - lift * 1.14).abs() < 1e-6, "{mood:?}");
    }
}

#[test]
fn a_settled_state_holds_equal_words_and_asks_for_no_frame() {
    let now = Instant::now();
    for (facts, wake) in [
        (
            Facts {
                voice: Voice::Off,
                ..Facts::READY
            },
            Wake::None,
        ),
        (
            Facts {
                link: LinkState::Reconnecting,
                ..Facts::READY
            },
            Wake::None,
        ),
        // A notice past its motion stands still for as long as it stands.
        (run(Run::NeedsYou(now)), Wake::None),
        (run(Run::Failed(now)), Wake::None),
        // Ready sleeps until its next blink.
        (
            Facts::READY,
            Wake::At(now + Duration::from_secs(10) + Duration::from_millis(3600)),
        ),
    ] {
        let start = now + Duration::from_secs(10);
        let mut stage = Stage::new(facts, start, VoiceLevel::default());
        let first = stage.step(live(facts), start);
        assert_eq!(first.wake, wake, "{facts:?}");
        let later = stage.step(live(facts), start + Duration::from_secs(1));
        assert_eq!(later, first, "{facts:?}");
    }
}

#[test]
fn a_change_of_state_eases_over_frames_and_a_loop_keeps_moving() {
    let now = Instant::now();
    let mut stage = Stage::new(Facts::READY, now, VoiceLevel::default());
    let rest = stage.step(live(Facts::READY), now);
    let working = live(run(Run::Working));
    // Three seconds of rest move nothing: the first Working frame still shows Ready's lids.
    let at = now + Duration::from_secs(3);
    let first = stage.step(working, at);
    assert_eq!(
        (first.state, first.wake, first.words.lids),
        (Mood::Working, Wake::Frame, rest.words.lids)
    );
    // One frame on, the lids are on their way and not there.
    let second = stage.step(working, at + Duration::from_millis(16));
    assert!(0.0 < second.words.lids[0][0] && second.words.lids[0][0] < 0.25);
    let mut last = second;
    for frame in 2..=120 {
        last = stage.step(working, at + Duration::from_millis(16) * frame);
    }
    // Settled into Working's half lids, and still bobbing.
    assert_eq!((last.words.lids[0][0], last.wake), (0.5, Wake::Frame));
    let next = stage.step(working, at + Duration::from_millis(16) * 121);
    assert_ne!(next.words.pose[2], last.words.pose[2]);
}

#[test]
fn reduced_motion_and_the_plain_kumo_take_no_frames_and_keep_done_s_deadline() {
    let now = Instant::now();
    let done = run(Run::Done(now));
    let end = now + Duration::from_millis(1500);
    for input in [
        Input::new(None, Told::only(done), true, true),
        Input::new(None, Told::only(done), false, false),
    ] {
        let mut stage = Stage::new(done, now, VoiceLevel::default());
        let shown = stage.step(input, now + Duration::from_millis(200));
        assert_eq!((shown.state, shown.wake), (Mood::Done, Wake::At(end)));
        // The still pose is Done's smile, not a hop's middle.
        assert_eq!((shown.words.lids[0][1], shown.words.pose[2]), (1.0, 0.0));
        let after = stage.step(input, end);
        assert_eq!((after.state, after.wake), (Mood::Ready, Wake::None));
    }
    // Shaders that stop drawing mid-hop leave the same one deadline.
    let mut stage = Stage::new(done, now, VoiceLevel::default());
    let hop = stage.step(live(done), now + Duration::from_millis(200));
    assert_eq!(hop.wake, Wake::Frame);
    let fell_back = stage.step(
        Input::new(None, Told::only(done), false, false),
        now + Duration::from_millis(216),
    );
    assert_eq!(
        (fell_back.state, fell_back.wake),
        (Mood::Done, Wake::At(end))
    );
}

#[test]
fn a_peek_reopened_after_done_ended_shows_ready_and_arms_only_its_blink() {
    let now = Instant::now();
    let done = run(Run::Done(now));
    let mut stage = Stage::new(done, now, VoiceLevel::default());
    assert_eq!(stage.step(live(done), now).wake, Wake::Frame);
    // The peek closed, which dropped that stage and its wake; it opens again after the hop's end.
    let later = now + Duration::from_secs(4);
    let mut stage = Stage::new(done, later, VoiceLevel::default());
    let shown = stage.step(live(done), later);
    assert_eq!(
        (shown.state, shown.wake),
        (Mood::Ready, Wake::At(later + Duration::from_millis(3600)))
    );
    // The pump's facts change at the hop's end shows nothing new.
    let cleared = stage.step(live(Facts::READY), later);
    assert_eq!(cleared, shown);
}

#[test]
fn a_hop_gives_way_to_what_follows_it_at_its_own_end_and_never_to_ready() {
    let now = Instant::now();
    let end = now + Duration::from_millis(1500);
    let told = Told {
        facts: run(Run::Done(now)),
        then: Some((end, run(Run::NeedsYou(now)))),
    };
    for (reduced, during) in [(false, Wake::Frame), (true, Wake::At(end))] {
        let input = Input::new(None, told, reduced, true);
        let mut stage = Stage::new(told.at(now), now, VoiceLevel::default());
        let hop = stage.step(input, now + Duration::from_millis(1499));
        assert_eq!((hop.state, hop.wake), (Mood::Done, during));
        // The wake the hop asked for is the only one: no word from the pump comes between.
        assert_eq!(stage.step(input, end).state, Mood::NeedsYou);
    }
}

#[test]
fn a_bottom_or_side_dock_s_window_leaves_kumo_six_points_into_the_card() {
    for position in [
        Position::BottomLeft,
        Position::BottomCenter,
        Position::BottomRight,
        Position::MiddleLeft,
        Position::MiddleRight,
    ] {
        for scale in [1.0, 1.25, 1.5] {
            let at = place(open(position, scale), Some(64.0), 1.0, 0.0).expect("an open peek");
            let [.., unit, perch] = at.k;
            assert!((perch * unit - 6.0).abs() < 0.05, "{position:?} at {scale}");
        }
    }
}

#[test]
fn kumo_steps_at_the_cap_for_its_focus_and_on_every_frame_uncapped() {
    let refresh = Some(Duration::from_secs_f64(1.0 / 144.0));
    let now = Instant::now();
    let working = run(Run::Working);
    for (preset, rate, steps) in [
        ("working", KumoRate::Balanced, 288),
        ("working:ambient", KumoRate::Balanced, 72),
        ("working", KumoRate::Uncapped, 288),
    ] {
        let preset = Preset::parse(preset).expect(preset);
        let input = Input::new(Some(preset), preset.facts_at_mount(now), false, true);
        let mut stage = Stage::new(working, now, VoiceLevel::default());
        stage.rate = rate;
        assert_eq!(stage.step(input, now).wake, Wake::Frame);
        // Two seconds of a 144 Hz display's frames: every one in focus, 36 a second ambient.
        let stepped = (1..=288_u32)
            .filter(|frame| {
                let at = now + Duration::from_secs_f64(f64::from(*frame) / 144.0);
                let admitted = stage.admits(input, at, refresh);
                if admitted {
                    stage.step(input, at);
                }
                admitted
            })
            .count();
        assert_eq!(stepped, steps, "{preset:?}, {rate:?}");
    }
}

#[test]
fn a_preset_names_a_state_and_its_options_and_nothing_else() {
    let preset =
        Preset::parse("thinking:48:day:ambient:still:plain:bar:solid").expect("every option");
    let now = Instant::now();
    let told = preset.facts_at_mount(now);
    assert_eq!(
        (told.facts.mood(now), preset.width, preset.look),
        (Mood::Thinking, Size::KumoCarried, Some(Look::Day))
    );
    assert_eq!(
        (preset.focus, preset.still, preset.plain),
        (Focus::Ambient, true, true)
    );
    let plain = Preset::parse("ready").expect("a state alone");
    assert!(preset.bar && !plain.bar);
    assert_eq!(
        (preset.backdrop, plain.backdrop),
        (Some(Backdrop::Solid), None)
    );
    assert_eq!(
        (plain.width, plain.look, plain.focus),
        (Size::KumoPeek, None, Focus::Main)
    );
    assert_eq!(
        Preset::parse("ready:32:dusk").map(|p| (p.width, p.look)),
        Some((Size::KumoPerch, Some(Look::Dusk)))
    );
    // The last of a repeated kind wins.
    assert_eq!(
        Preset::parse("ready:32:day:48:dusk").map(|p| (p.width, p.look)),
        Some((Size::KumoCarried, Some(Look::Dusk)))
    );
    for refused in [
        "",
        "sleepy",
        "ready:",
        "ready:64",
        "ready:Day",
        ":day",
        "ready,day",
        "ready:uncapped",
    ] {
        assert_eq!(Preset::parse(refused), None, "{refused:?}");
    }
    let input = Input::new(Some(preset), told, false, true);
    assert_eq!(
        (input.told, input.motion, input.shader, input.focus),
        (told, Motion::Reduced, false, Focus::Ambient)
    );
    let live = Input::new(None, Told::only(Facts::READY), false, true);
    assert_eq!(
        (live.told, live.motion, live.shader, live.focus),
        (Told::only(Facts::READY), Motion::Full, true, Focus::Main)
    );
}

#[test]
fn kumo_perches_on_the_middle_of_the_card_s_top_edge_six_points_in() {
    let at = place(open(Position::TopCenter, 1.0), Some(64.0), 1.0, 0.0).expect("an open peek");
    let unit = 64.0 / 1.82;
    assert_eq!(at.card, [122.0, 64.0, 340.0]);
    let [left, top, width, height] = at.frame;
    let [x, y, per_unit, perch] = at.k;
    assert_eq!((left + x, per_unit), (292.0, unit));
    assert!(
        (top + y - 70.0).abs() < 0.05,
        "the floor is 6 points into the card"
    );
    assert!((perch * unit - 6.0).abs() < 0.05);
    // Under the top edge the box stops at the window's top, and the light fades before it.
    assert_eq!(top, 0.0);
    assert!((at.reach * unit - (top + y)).abs() < 1e-3);
    assert!(left >= 90.0 && left + width <= 494.0 && top + height <= 188.0);
    // The trail climbs from the crown to where the bar was, 8 points under the edge.
    let ys = at.puffs.map(|[_, y, ..]| y);
    assert!(ys[0] > ys[1] && ys[1] > ys[2] && ys[2] > 8.0 && ys[0] < top + y - unit);
    let sizes = at.puffs.map(|[.., unit, _]| (unit * 1.82).round());
    assert_eq!(
        (sizes, at.puffs.map(|[.., alpha]| alpha)),
        ([13.0, 11.0, 8.0], [1.0; 3])
    );
}

#[test]
fn kumo_and_its_trail_stay_inside_the_window_at_every_edge_and_scale() {
    for position in [
        Position::TopLeft,
        Position::TopCenter,
        Position::TopRight,
        Position::MiddleLeft,
        Position::MiddleRight,
        Position::BottomLeft,
        Position::BottomCenter,
        Position::BottomRight,
    ] {
        for scale in [1.0, 1.25, 1.5] {
            for width in [32.0, 48.0, 64.0] {
                let geometry = open(position, scale);
                let [_, _, window_width, window_height, _] = geometry.local_shape(RoundedRect {
                    rect: geometry.envelope,
                    radius: 0.0,
                });
                let at = place(geometry, Some(width), 1.0, 0.0).expect("an open peek");
                let [left, top, across, down] = at.frame;
                let [x, y, unit, perch] = at.k;
                let context = format!("{position:?} at {scale} and {width}");
                assert!(left >= 0.0 && top >= 0.0, "{context}");
                assert!(
                    left + across <= window_width + 1e-3 && top + down <= window_height + 1e-3,
                    "{context}"
                );
                // The crown at its tallest pose, 1.23 units, clears the window's top and the box's.
                assert!(
                    top + y >= 1.23 * unit - 1e-3 && y >= 1.23 * unit - 1e-3,
                    "{context}"
                );
                assert!(perch * unit >= 6.0 * width / 64.0 - 0.05, "{context}");
                assert!(
                    x - width / 2.0 >= -1e-3 && x + width / 2.0 <= across + 1e-3,
                    "{context}"
                );
                for [x, y, unit, alpha] in at.puffs {
                    assert!(
                        alpha == 1.0 && x > unit && x < across - unit && y > unit && y <= down,
                        "{context}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_perch_and_header_share_one_moving_cloud_and_the_header_keeps_the_small_trail() {
    for position in [
        Position::TopCenter,
        Position::BottomCenter,
        Position::MiddleRight,
    ] {
        let mut g = open(position, 1.25);
        g.visibility = None;
        g.panel = Some(9);
        let peek = place(g, None, 1.0, 0.0).expect("the perch fits");
        let mid = place(g, None, 1.0, 0.5).expect("the moving cloud fits");
        let head = place(g, None, 1.0, 1.0).expect("the header fits");
        let [x, y, ..] = g.local_shape(g.shapes.panel());
        let floor = |p: Place| [p.frame[0] + p.k[0], p.frame[1] + p.k[1]];
        let end = floor(head);
        assert!((end[0] - (x + 40.0)).abs() < 0.01 && (end[1] - (y + 41.0)).abs() < 0.01);
        for (axis, end) in end.into_iter().enumerate() {
            assert!((floor(mid)[axis] - f32::midpoint(floor(peek)[axis], end)).abs() < 0.01);
        }
        assert!((head.k[2] * 1.82 - 40.0).abs() < 0.01);
        assert!((mid.k[2] * 1.82 - 52.0).abs() < 0.01);
        for [_, _, size, alpha] in head.puffs {
            assert!(size > 0.0 && size * 1.82 < 15.0 && alpha == 1.0);
        }
    }
}

/// An opening mounts Kumo before it moves: at no travel he stands on the bar's centre with no
/// trail. Whether a resting dock mounts him is `on_peek`'s, which the mounted tests cover.
/// Mutation: place nothing until the picture has left the bar.
#[test]
fn before_it_moves_kumo_is_on_the_bar_and_a_width_of_nothing_places_no_kumo() {
    for visibility in [None, Some(Visibility::Rest), Some(Visibility::Open)] {
        let geometry = DockGeometry::new(Position::TopCenter, AREA, 1.0, visibility).expect("fits");
        let at = place(geometry, None, 0.0, 0.0).expect("mounted before it moves");
        let [left, top, across, down, _] = geometry.local_shape(geometry.shapes.pill());
        let floor = [at.frame[0] + at.k[0], at.frame[1] + at.k[1]];
        assert!((floor[0] - (left + across / 2.0)).abs() < 1e-3, "{floor:?}");
        assert!((floor[1] - (top + down / 2.0)).abs() < 1e-3, "{floor:?}");
        assert!(at.drawn());
        assert_eq!(at.puffs.map(|[.., alpha]| alpha), [0.0; 3]);
    }
    for width in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(
            place(open(Position::TopCenter, 1.0), Some(width), 1.0, 0.0),
            None
        );
    }
}

#[test]
fn without_a_preset_kumo_is_as_wide_as_the_dock_s_square_and_stands_on_its_middle() {
    // At 125% the square is 80 pixels, 64 points, 138 points into the 340-point card.
    let at = place(open(Position::TopCenter, 1.25), None, 1.0, 0.0).expect("an open peek");
    assert!((at.frame[0] + at.k[0] - 292.0).abs() < 1e-3, "{at:?}");
    assert_eq!(at.k[2], 64.0 / 1.82);
}

#[test]
fn a_window_too_small_for_the_whole_body_shows_the_word_alone() {
    let small = |position, area, scale| {
        let geometry = DockGeometry::new(position, area, scale, Some(Visibility::Open))
            .expect("a small work area still fits a smaller card");
        place(geometry, Some(64.0), 1.0, 0.0).expect("an open peek")
    };
    // 66 points across hold the body at its widest, 65.4 points, on a square that stands a
    // point right of the middle; 65 don't.
    let at = small(Position::TopCenter, [0, 0, 66, 900], 1.0);
    assert_eq!((at.frame[0], at.frame[2], at.k[0]), (0.0, 66.0, 33.0));
    let word = small(Position::TopCenter, [0, 0, 65, 900], 1.0);
    let card = [12.0, 64.0, 41.0];
    assert_eq!(
        word,
        Place {
            card,
            ..Place::default()
        }
    );
    assert!(at.drawn() && !word.drawn());
    // A window 46 points down holds Failed's sag under a floor 43.25 down; 45 don't. No work
    // area the dock accepts is that short, so the window is cut by hand.
    let short = |down| {
        let area = [0, 0, 1600, 60];
        let mut geometry =
            DockGeometry::new(Position::MiddleLeft, area, 1.0, Some(Visibility::Open))
                .expect("60 points fit a side dock");
        geometry.envelope[3] = down;
        place(geometry, Some(64.0), 1.0, 0.0).is_some_and(Place::drawn)
    };
    assert!(short(46) && !short(45));
    // At 150% a 100-pixel window is 66 and two thirds points: the box ends there, not a point on.
    let scaled = small(Position::TopCenter, [0, 0, 100, 900], 1.5);
    assert_eq!((scaled.frame[0], scaled.frame[2]), (0.0, 100.0 / 1.5));
    // At 200% a 131-pixel window is 65.5 points: the breath's widest, 32.54 points from a
    // middle at 33, would pass its edge by a hair, so the word alone.
    let breath = small(Position::TopCenter, [0, 0, 131, 900], 2.0);
    assert!(!breath.drawn());
}

#[test]
fn every_state_s_widest_pose_stays_inside_the_room_kept_for_it() {
    // The right lobe's edge at rest in `kumo.wgsl`: its centre, 0.5625, and its radius, 0.354.
    const EDGE: f32 = 0.5625 + 0.354;
    let now = Instant::now();
    let mut widest = 0.0_f32;
    for (name, _) in STATES {
        let facts = Preset::parse(name).expect(name).facts_at_mount(now).at(now);
        let mut stage = Stage::new(facts, now, VoiceLevel::default());
        for frame in 0..900 {
            let shown = stage.step(live(facts), now + Duration::from_millis(16) * frame);
            widest = widest.max(shown.words.pose[0] * EDGE);
        }
    }
    // A voice state's breath, 1.6% tall, is 0.96% wide at its trough.
    assert!((widest - EDGE * 1.0096).abs() < 1e-4, "{widest}");
    assert!(widest <= SPREAD[0], "{widest}");
}

/// A speaker buffer of silence, and one at full scale.
const SILENT: [f32; 64] = [0.0; 64];
const LOUD: [f32; 64] = [1.0; 64];

/// A stage for `facts` at `now` whose speaker last played `played`.
fn speaking_stage(facts: Facts, now: Instant, played: &[f32]) -> Stage {
    let spoken = VoiceLevel::default();
    spoken.play_for_tests(played);
    Stage::new(facts, now, spoken)
}

#[test]
fn a_speaking_kumo_s_light_and_mouth_follow_the_spoken_level() {
    let now = Instant::now();
    let facts = Preset::parse("speaking")
        .expect("speaking")
        .facts_at_mount(now)
        .at(now);
    // The second frame, a second on, has eased the level all the way to the speaker's.
    let later = now + Duration::from_secs(1);
    let [silent, loud] = [SILENT, LOUD].map(|played| {
        let mut stage = speaking_stage(facts, now, &played);
        stage.step(live(facts), now);
        stage.step(live(facts), later).words
    });
    // Speaking's mouth, 0.25, opens by three more of itself at full level; the light's radius
    // grows by a quarter of its level glow, 0.9, and the rim by six tenths of it.
    assert_eq!((silent.fx[1], loud.fx[1]), (0.25, 1.0));
    assert!(
        near(silent.glow, [silent.glow[0], silent.glow[1], 0.59, 1.0]),
        "{silent:?}"
    );
    assert!(
        near(
            loud.glow,
            [silent.glow[0], silent.glow[1], 0.59 * 1.225, 1.54]
        ),
        "{loud:?}"
    );
}

#[test]
fn only_a_speaking_kumo_follows_the_speaker() {
    let now = Instant::now();
    for (name, state) in STATES
        .into_iter()
        .filter(|(_, state)| *state != Mood::Speaking)
    {
        let facts = Preset::parse(name).expect(name).facts_at_mount(now).at(now);
        let [silent, loud] = [SILENT, LOUD].map(|played| {
            let mut stage = speaking_stage(facts, now, &played);
            let first = stage.step(live(facts), now).words;
            (
                first,
                stage.step(live(facts), now + Duration::from_secs(1)).words,
            )
        });
        assert_eq!(silent, loud, "{state:?}");
    }
}

/// A microphone chunk of silence, and one at full scale.
const QUIET: [i16; 64] = [0; 64];
const SHOUT: [i16; 64] = [i16::MAX; 64];

/// A stage for `facts` at `now` whose hold last heard `heard`, as the view hands it the hold's
/// level.
fn listening_stage(facts: Facts, now: Instant, heard: &[i16]) -> Stage {
    let stage = Stage::new(facts, now, VoiceLevel::default());
    stage.heard.hear_for_tests(heard);
    stage
}

#[test]
fn a_listening_kumo_s_light_follows_the_heard_level() {
    let now = Instant::now();
    let facts = Preset::parse("listening")
        .expect("listening")
        .facts_at_mount(now)
        .at(now);
    // The second frame, a second on, has eased the level all the way to the hold's.
    let later = now + Duration::from_secs(1);
    let [silent, loud] = [QUIET, SHOUT].map(|heard| {
        let mut stage = listening_stage(facts, now, &heard);
        stage.step(live(facts), now);
        stage.step(live(facts), later).words
    });
    // The light's radius grows by a quarter of Listening's level glow, 1.1, and the rim by six
    // tenths of it.
    assert!(
        near(silent.glow, [silent.glow[0], silent.glow[1], 0.59, 1.0]),
        "{silent:?}"
    );
    assert!(
        near(
            loud.glow,
            [silent.glow[0], silent.glow[1], 0.59 * 1.275, 1.66]
        ),
        "{loud:?}"
    );
}

#[test]
fn only_a_listening_kumo_follows_what_it_hears() {
    let now = Instant::now();
    // Speaking, a hold's end mid-reply, is the one other state whose light follows a voice.
    for (name, state) in STATES
        .into_iter()
        .filter(|(_, state)| *state != Mood::Listening)
    {
        let facts = Preset::parse(name).expect(name).facts_at_mount(now).at(now);
        let [silent, loud] = [QUIET, SHOUT].map(|heard| {
            let mut stage = listening_stage(facts, now, &heard);
            let first = stage.step(live(facts), now).words;
            (
                first,
                stage.step(live(facts), now + Duration::from_secs(1)).words,
            )
        });
        assert_eq!(silent, loud, "{state:?}");
    }
}

/// Welcome's face follows the check's level on the frames the pace admits, a store between two
/// frames showing at the next one; under reduced motion it holds the still Listening pose at every
/// level and asks for no frame. Mutation: the welcome input ignores reduced motion.
#[test]
fn the_welcome_face_follows_the_level_only_with_full_motion() {
    let refresh = Some(Duration::from_secs_f64(1.0 / 144.0));
    let now = Instant::now();
    for reduced in [false, true] {
        let input = super::view::welcome_input(true, reduced, true);
        let facts = input.told.at(now);
        let [mut quiet, mut loud] = [0, 1].map(|_| listening_stage(facts, now, &QUIET));
        let [still, first] = [quiet.step(input, now), loud.step(input, now)];
        assert_eq!(still, first, "reduced {reduced}");
        assert_eq!(first.state, Mood::Listening);
        // A store between frames.
        loud.heard.hear_for_tests(&SHOUT);
        if reduced {
            assert_eq!(first.wake, Wake::None, "no frames");
            let later = now + Duration::from_secs(1);
            assert_eq!(loud.step(input, later), quiet.step(input, later));
            assert_eq!(loud.step(input, later).words, first.words, "the still pose");
            continue;
        }
        assert_eq!(first.wake, Wake::Frame);
        // One second of a 144 Hz display's frames, every one admitted in focus.
        let shown: Vec<_> = (1..=144_u32)
            .filter_map(|frame| {
                let at = now + Duration::from_secs_f64(f64::from(frame) / 144.0);
                loud.admits(input, at, refresh).then(|| {
                    assert!(quiet.admits(input, at, refresh));
                    (quiet.step(input, at).words, loud.step(input, at).words)
                })
            })
            .collect();
        assert_eq!(shown.len(), 144);
        assert!(shown.iter().all(|(quiet, loud)| quiet != loud), "{shown:?}");
    }
}
