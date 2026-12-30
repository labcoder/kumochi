#![expect(
    clippy::float_cmp,
    reason = "these words are copied constants and exact products, so they compare exactly"
)]

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use kumochi_protocol::message::{AppearanceSettings, KumoRate, ReplyMood};
use kumochi_shell_core::link::LinkState;
use kumochi_shell_core::presence::frame_rate::Focus;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::{RoundedRect, Visibility};
use kumochi_shell_core::presence::kumo::{
    Facts, FrameState, Mood, Motion, Presenter, Run, Voice, Wake,
};
use kumochi_shell_core::presence::role::Report;
use kumochi_shell_core::voice::level::VoiceLevel;
use nsh_core::element::{
    Component, IntoElement, NoEvent, ParentElement, Scope, SignalEquals, signal, signal_with,
    spawn, view,
};
use nsh_core::time::now;

use super::view::{displayed_facts, on_peek};
use super::{
    Body, DockPlacement, Input, KumoTravel, Place, Preset, SPREAD, Stage, Words, pull_body, words,
};
use crate::platform::shell::pointer::PullInput;
use crate::platform::shell::pull::{KumoPull, Origin};
use crate::platform::shell::{DockGeometry, PeekCopy, Told};
use crate::ui::motion::Reveal;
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

pub(super) fn place(
    geometry: DockGeometry,
    width: Option<f32>,
    travel: f32,
    header: f32,
) -> Option<Place> {
    let at = (travel, header);
    Some(
        DockPlacement::new(geometry, width, false, super::BOX)?.at(KumoTravel {
            glass: at,
            body: at,
        }),
    )
}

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

pub(super) fn open(position: Position, scale: f32) -> DockGeometry {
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
            lid_support: 0.0,
            drift: 0.0,
            cloud: super::Cloud::default(),
            skylight: None,
            fallback: None,
        }
    );
}

#[test]
fn only_fleece_adds_a_rest_deadline_and_never_in_a_still_drawing() {
    use kumochi_protocol::message::KumoStyle;

    let now = Instant::now();
    for style in [
        KumoStyle::Current,
        KumoStyle::Relief,
        KumoStyle::Solid,
        KumoStyle::Cotton,
        KumoStyle::CottonOutline,
    ] {
        let mut stage = Stage::new(Facts::READY, now, VoiceLevel::default());
        let mut input = live(Facts::READY);
        input.style = style;
        input.focus = Focus::Ambient;
        let rest = stage.step(input, now);
        let later = now + Duration::from_millis(68);
        let next = stage.step(input, later);
        if matches!(style, KumoStyle::Cotton | KumoStyle::CottonOutline) {
            assert_eq!(
                rest.wake,
                Wake::At(now + Duration::from_secs_f32(1.0 / 15.0))
            );
            assert_ne!(rest.words.cloud, next.words.cloud);
            assert_eq!(rest.words.eyes, next.words.eyes);
        } else {
            assert_eq!(rest.wake, Wake::None);
            assert_eq!(next.words, rest.words);
        }
        input.motion = Motion::Reduced;
        let still = stage.step(input, later);
        assert_eq!(still.wake, Wake::None);
        assert_eq!(still, stage.step(input, later + Duration::from_secs(20)));
        input.motion = Motion::Full;
        let back = later + Duration::from_secs(21);
        assert_eq!(stage.step(input, back).words.cloud, rest.words.cloud);
        input.shader = false;
        assert_eq!(still, stage.step(input, later + Duration::from_secs(21)));
    }
}

#[test]
fn a_look_leads_with_the_eyes_then_holds_without_a_clock_and_returns_on_exit() {
    use kumochi_protocol::message::KumoStyle;

    let now = Instant::now();
    let mut stage = Stage::new(Facts::READY, now, VoiceLevel::default());
    let mut input = live(Facts::READY);
    input.focus = Focus::Ambient;
    input.style = KumoStyle::Solid;
    let rest = stage.step(input, now);
    assert!(stage.turn.look([0.8, -0.4], now));
    assert_eq!(stage.step(input, now).wake, Wake::Frame);
    let first = stage.step(input, now + Duration::from_millis(50));
    assert!(
        !stage
            .turn
            .look([0.8, -0.4], now + Duration::from_millis(55))
    );
    let later = now + Duration::from_secs(1);
    let held = stage.step(input, later);
    assert_eq!(held.wake, Wake::None);
    let [yaw, pitch, ..] = held.words.cloud.packed();
    assert!(yaw > 0.2 && pitch < -0.05);
    let eye = |words: Words| words.eyes[1][0] - rest.words.eyes[1][0];
    assert!(eye(first.words) / eye(held.words) > first.words.cloud.packed()[0] / yaw);
    assert!(stage.turn.look([0.0; 2], later));
    assert_eq!(stage.step(input, later + Duration::from_secs(1)), rest);
}

#[test]
fn a_private_field_closes_both_eyes_immediately_even_when_still_or_plain_except_on_current() {
    use kumochi_protocol::message::KumoStyle;

    let now = Instant::now();
    for style in [
        KumoStyle::Current,
        KumoStyle::Relief,
        KumoStyle::Solid,
        KumoStyle::Cotton,
        KumoStyle::CottonOutline,
        KumoStyle::Skylight,
    ] {
        for (motion, shader) in [
            (Motion::Full, true),
            (Motion::Reduced, true),
            (Motion::Full, false),
        ] {
            let mut stage = Stage::new(Facts::READY, now, VoiceLevel::default());
            let mut input = live(Facts::READY);
            input.style = style;
            input.motion = motion;
            input.shader = shader;
            let rest = stage.step(input, now);
            input.averted = true;
            let closed = stage.step(input, now);
            if style == KumoStyle::Current {
                assert_eq!(closed, rest);
            } else {
                assert!(closed.words.eyes.into_iter().all(|eye| eye[3] < 0.02));
                assert!(closed.words.lids.into_iter().all(|lid| lid[3] > 0.0));
                assert_eq!(closed.wake, rest.wake);
            }
            input.averted = false;
            assert_eq!(stage.step(input, now), rest);
        }
    }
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
        got.packed(0.0),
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
        assert_eq!(shown.words.lids.map(|lid| lid[3].to_bits()), [0; 2]);
        assert!((shown.words.pose[2] - lift * 1.14).abs() < 1e-6, "{mood:?}");
    }
}

#[test]
fn quiets_closed_lids_bow_down_at_peek_size_but_offline_and_blinks_stay_flat() {
    let now = Instant::now();
    let ready = live(Facts::READY);
    let quiet = Facts {
        voice: Voice::Off,
        ..Facts::READY
    };
    let offline = Facts {
        link: LinkState::Reconnecting,
        ..quiet
    };
    let unit = place(open(Position::TopCenter, 1.0), Some(64.0), 1.0, 0.0)
        .expect("the peek fits")
        .k[2];
    let mut stage = Stage::new(Facts::READY, now, VoiceLevel::default());
    let open = stage.step(ready, now);
    let Wake::At(blink_at) = open.wake else {
        panic!("Ready waits for an idle blink");
    };
    assert_eq!(stage.step(ready, blink_at).wake, Wake::Frame);
    let blink = stage.step(ready, blink_at + Duration::from_millis(60));
    assert!(blink.words.eyes[0][3] < open.words.eyes[0][3] / 2.0);
    assert_eq!(blink.words.lids, [[0.0; 4]; 2]);

    let at = blink_at + Duration::from_secs(1);
    stage.step(live(quiet), at);
    let settled = stage.step(live(quiet), at + Duration::from_secs(1));
    assert_eq!((settled.state, settled.wake), (Mood::Quiet, Wake::None));
    let still = |facts| {
        let mut stage = Stage::new(facts, now, VoiceLevel::default());
        stage.step(Input::new(None, Told::only(facts), true, true), now)
    };
    assert_eq!(settled, still(quiet));
    for [lid, smile, droop, bend] in settled.words.lids {
        assert_eq!([lid, smile, droop], [0.0; 3]);
        assert!(
            (1.5..=2.5).contains(&(bend * unit)),
            "the closed lid's center should bow down by 1.5–2.5 px, got {}",
            bend * unit
        );
    }
    let offline = still(offline);
    assert_eq!((offline.state, offline.wake), (Mood::Offline, Wake::None));
    assert_eq!(offline.words.lids, [[0.0; 4]; 2]);

    for mood in [ReplyMood::Happy, ReplyMood::Sad] {
        let reply = still(Facts {
            reply_expression: Some(mood),
            ..quiet
        });
        assert!(reply.words.lids.iter().all(|lid| lid[3] == 0.0), "{mood:?}");
    }
}

#[test]
fn excited_over_quiet_arches_both_closed_lids_until_the_reply_leaves() {
    let now = Instant::now();
    let end = now + Duration::from_secs(2);
    let quiet = Facts {
        voice: Voice::Off,
        ..Facts::READY
    };
    let excited = Facts {
        reply_expression: Some(ReplyMood::Excited),
        ..quiet
    };
    let timed = Told {
        facts: excited,
        then: Some((end, quiet)),
    };
    let unit = place(open(Position::TopCenter, 1.0), Some(64.0), 1.0, 0.0)
        .expect("the peek fits")
        .k[2];
    let mut stage = Stage::new(quiet, now, VoiceLevel::default());
    let rest = stage.step(live(quiet), now);
    let full = Input::new(None, timed, false, true);
    assert_eq!(stage.step(full, now).words, rest.words);
    let during = stage.step(full, now + Duration::from_millis(200));
    let hold = stage.step(full, now + Duration::from_secs(1));
    for (shown, rise) in [(during, 0.75..=1.5), (hold, 1.5..=2.5)] {
        assert_eq!(shown.state, Mood::Quiet);
        assert_eq!(shown.words.pose[3], 0.8);
        for [lid, smile, droop, bend] in shown.words.lids {
            assert_eq!([lid, smile, droop], [0.0; 3]);
            assert!(
                rise.contains(&(-bend * unit)),
                "a closed lid should arch up at peek size, got {} px",
                -bend * unit
            );
        }
    }
    assert_eq!((during.wake, hold.wake), (Wake::Frame, Wake::At(end)));
    let mut still = Stage::new(quiet, now, VoiceLevel::default());
    let reduced = Input::new(None, timed, true, true);
    assert_eq!(still.step(reduced, now), hold);
    assert_eq!(still.step(reduced, end), rest);
    assert_eq!(stage.step(full, end).words, hold.words);
    assert_eq!(stage.step(full, end + Duration::from_secs(1)), rest);

    let mut interrupted = Stage::new(quiet, now, VoiceLevel::default());
    interrupted.step(live(excited), now);
    interrupted.step(live(excited), now + Duration::from_millis(200));
    let stopped = now + Duration::from_millis(250);
    interrupted.step(live(quiet), stopped);
    assert_eq!(
        interrupted.step(live(quiet), stopped + Duration::from_secs(1)),
        rest
    );
}

#[test]
fn quiet_to_excited_keeps_weight_while_the_lid_bend_reverses() {
    let now = Instant::now();
    let quiet = Facts {
        voice: Voice::Off,
        ..Facts::READY
    };
    let excited = live(Facts {
        reply_expression: Some(ReplyMood::Excited),
        ..quiet
    });
    let mut stage = Stage::new(quiet, now, VoiceLevel::default());
    stage.step(excited, now);
    for (tick, bend) in [(5, 0.006..0.009), (6, -0.001..0.001), (7, -0.009..-0.006)] {
        let shown = stage.step(excited, now + Duration::from_nanos(16_666_667) * tick);
        assert_eq!(shown.wake, Wake::Frame);
        let [_, left, left_lid, right, right_lid, ..] = shown.words.packed(1.0);
        for (eye, lid) in [(left, left_lid), (right, right_lid)] {
            assert!(bend.contains(&lid[3]), "+{tick:02}: bend {}", lid[3]);
            assert!(
                (0.016..=0.020).contains(&eye[3]),
                "+{tick:02}: eye half-height input {}",
                eye[3]
            );
        }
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
    let [left, top, ..] = at.frame;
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
    assert_eq!(at.frame, [0.0, 0.0, 366.0, 109.0]);
    // The trail climbs from the crown to where the bar was, 8 points under the edge.
    let ys = at.puffs.map(|[_, y, ..]| y);
    assert!(ys[0] > ys[1] && ys[1] > ys[2] && ys[2] > 8.0 && ys[0] < top + y - unit);
    let sizes = at.puffs.map(|[.., unit, _]| (unit * 1.82).round());
    assert_eq!(
        (sizes, at.puffs.map(|[.., alpha]| alpha)),
        ([13.0, 11.0, 8.0], [1.0; 3])
    );
}

/// Mutations: call it empty for his body alone, or for the trail alone.
#[test]
fn a_picture_is_empty_once_his_body_and_the_trail_are_both_gone() {
    let geometry = open(Position::TopCenter, 1.0);
    let at = place(geometry, None, 1.0, 0.0).expect("an open peek");
    let home = pull_body(geometry).expect("open");
    let lifted = |down: f64| {
        let [x, y] = home.floor;
        let floor = [x, y + down];
        at.lifted(Body { floor, ..home }, geometry)
    };
    assert!(!at.empty() && !at.vacated().empty(), "the trail stays");
    assert!(!lifted(12.0).vacated().empty(), "half gone");
    assert!(!lifted(60.0).empty(), "his body is there");
    assert!(lifted(60.0).vacated().empty());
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
fn skylight_fits_the_turned_gather_and_rain_at_every_dock_edge() {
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
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for width in [32.0, 48.0, 64.0] {
                let geometry = open(position, scale);
                let dock = DockPlacement::new(geometry, Some(width), false, super::CLOUD_BOX)
                    .expect("a placed dock");
                for header in [0.0, 0.5, 1.0] {
                    let at = dock.at(KumoTravel {
                        glass: (1.0, header),
                        body: (1.0, header),
                    });
                    let [x, y, unit, _] = at.k;
                    let [_, _, w, h] = at.frame;
                    let pad = 0.5 / scale;
                    assert!(
                        x.min(w - x) >= 1.06 * unit + pad
                            && y >= 1.31 * unit + pad
                            && h - y >= 0.47 * unit + pad,
                        "{position:?} at {scale} and {width}, header {header}: {at:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn private_focus_closes_the_eyes_before_the_head_has_turned_back() {
    use kumochi_protocol::message::KumoStyle;

    let now = Instant::now();
    for style in [
        KumoStyle::Relief,
        KumoStyle::Solid,
        KumoStyle::Cotton,
        KumoStyle::CottonOutline,
        KumoStyle::Skylight,
    ] {
        let mut stage = Stage::new(Facts::READY, now, VoiceLevel::default());
        let mut input = live(Facts::READY);
        input.style = style;
        stage.step(input, now);
        stage.turn.look([0.9, 0.0], now);
        let held = now + Duration::from_secs(1);
        let turned = stage.step(input, held).words.cloud.packed()[0];
        assert!(turned > 0.2);
        input.averted = true;
        let first = stage.step(input, held);
        assert!(first.words.eyes.iter().all(|eye| eye[3] < 0.02));
        assert!((first.words.cloud.packed()[0] - turned).abs() < 1e-6);
        let mid = stage.step(input, held + Duration::from_millis(70));
        assert!((0.01..turned).contains(&mid.words.cloud.packed()[0]));
        let end = stage.step(input, held + Duration::from_secs(1));
        assert!(end.words.cloud.packed()[0].abs() < 1e-6);
    }
}

#[test]
fn the_turning_cloud_keeps_one_tighter_box_for_the_whole_trip_and_its_smoke() {
    for position in [
        Position::TopCenter,
        Position::BottomRight,
        Position::MiddleLeft,
    ] {
        for scale in [1.0, 1.25, 2.0] {
            for rtl in [true, false] {
                let geometry = open(position, scale);
                let make = |bounds| {
                    DockPlacement::new(geometry, Some(64.0), rtl, bounds).expect("a placed dock")
                };
                let dock = make(super::CLOUD_BOX);
                let [left, top, width, height] = dock.frame;
                let [_, _, wide, high] = make(super::BOX).frame;
                assert!(width * height < wide * high);
                let [right, bottom] = [dock.window[0] - left, dock.window[1] - top];
                for travel in [0.0, 0.125, 0.5, 0.75, 1.0] {
                    for header in [0.0, 0.5, 1.0] {
                        let at = dock.at(KumoTravel {
                            glass: (travel, header),
                            body: (travel, header),
                        });
                        assert_eq!(at.frame, dock.frame);
                        let inside = |x: f32, y: f32, side: f32, up: f32, down: f32| {
                            assert!(x - side >= 0.0 || left == 0.0);
                            assert!(y - up >= 0.0 || top == 0.0);
                            assert!(x + side <= width || width == right);
                            assert!(y + down <= height || height == bottom);
                        };
                        let [x, y, unit, _] = at.k;
                        inside(x, y, 1.35 * unit, 1.70 * unit, 0.6 * unit);
                        for phase in [0.0, 0.25, 0.49, 0.51, 0.75] {
                            for [x, y, unit, _] in super::smoke::sample(at.puffs, phase) {
                                inside(x, y, 1.4 * unit, 1.5 * unit, 0.4 * unit);
                            }
                        }
                    }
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

#[test]
fn welcome_kumo_without_a_microphone_check_has_no_idle_wake() {
    let now = Instant::now();
    let input = super::view::welcome_input(false, false, true);
    let mut stage = listening_stage(input.told.at(now), now, &QUIET);
    let shown = stage.step(input, now);
    assert_eq!(shown.state, Mood::Ready);
    assert_eq!(shown.wake, Wake::None);
    assert_eq!(stage.step(input, now + Duration::from_secs(10)), shown);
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

/// The panel's header keeps his space at the side the layout starts at. Mutation: draw him at the
/// left in both directions.
#[test]
fn the_header_kumo_stands_at_the_side_the_layout_starts_at() {
    let geometry = open(Position::TopCenter, 1.0);
    let [left, _, width, ..] = geometry.local_shape(geometry.shapes.panel());
    let whole = KumoTravel {
        glass: (1.0, 1.0),
        body: (1.0, 1.0),
    };
    for (rtl, expected) in [(false, left + 40.0), (true, left + width - 40.0)] {
        let place = DockPlacement::new(geometry, None, rtl, super::BOX)
            .expect("the panel fits")
            .at(whole);
        let across = place.frame[0] + place.k[0];
        assert!((across - expected).abs() < 1e-3, "rtl={rtl}: {across}");
    }
}

/// Both header paths carry the header factor into the placement: the docked panel from the
/// reveal's panel share, the pop-out header from the size the header draws at. Mutation: leave
/// the header out of `Place`'s construction.
#[test]
fn both_header_paths_place_at_the_header_factor() {
    let geometry = open(Position::TopCenter, 1.0);
    let header = |at| place(geometry, None, 1.0, at).expect("an open peek").header;
    assert_eq!(header(0.0), 0.0);
    assert_eq!(header(0.5), 0.5);
    assert_eq!(header(1.0), 1.0);
}

/// Both headers send a Day crown that separates from the card without flattening into the mid,
/// while the Dusk header and the docked peek keep their shared tones.
///
/// Needs the shader compiler (`nsh-core/shader`), enabled by the native desktop adapters.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one fixture mounts both header paths and checks their palettes together"
)]
fn both_header_paths_send_the_header_palette() {
    use std::time::SystemTime;

    use kumochi_protocol::message::AppearanceSettings;
    use nsh_core::element::{
        Component, Environment, IntoElement, NoEvent, ParentElement, Root, Scope, SignalEquals,
        computed, signal, signal_with, spawn, timer_until, view,
    };
    use nsh_core::time::Clock;
    use nsh_core::{ApproxTextEngine, Core, EventKind, MountItem, Points, Size};

    use super::view::{HeaderKumo, displayed_facts, header_face, listening_face, on_peek};
    use crate::platform::shell::PeekCopy;
    use crate::ui::motion::Reveal;

    const FRAME: Duration = Duration::from_nanos(16_666_667);
    const REPLY_AT: u32 = 150;

    thread_local! {
        static PLACEMENT: std::cell::Cell<Option<(DockGeometry, Option<[DockGeometry; 2]>)>> =
            const { std::cell::Cell::new(None) };
    }

    struct Popout;

    impl Component for Popout {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            header_face(
                HeaderKumo {
                    facts: computed(|| Told::only(Facts::READY)),
                    spoken: VoiceLevel::default(),
                },
                signal(AppearanceSettings::default()),
                signal_with(VoiceLevel::default(), SignalEquals::Never),
            )
        }
    }

    struct Welcome;

    impl Component for Welcome {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            listening_face(
                || true,
                signal_with(VoiceLevel::default(), SignalEquals::Never),
                signal(AppearanceSettings::default()),
            )
        }
    }

    struct Docked;

    impl Component for Docked {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let (initial, toward) = PLACEMENT.take().expect("the dock's placement");
            let geometry = signal(Some(initial));
            let reveal = Reveal::new(geometry, None);
            let live = signal(Told::only(Facts::READY));
            let appearance = signal(AppearanceSettings::default());
            if let Some([from, toward]) = toward {
                let quiet = Facts {
                    voice: Voice::Off,
                    ..Facts::READY
                };
                live.set(Told::only(quiet));
                appearance.update(|settings| settings.kumo_rate = KumoRate::Uncapped);
                let closing = nsh_core::time::now() + FRAME * (REPLY_AT - 8);
                let opening = closing + FRAME * 7;
                spawn(async move {
                    timer_until(closing).await;
                    geometry.set(Some(from));
                    timer_until(opening).await;
                    geometry.set(Some(toward));
                    timer_until(opening + FRAME).await;
                    live.set(Told::only(Facts {
                        reply_expression: Some(ReplyMood::Excited),
                        ..quiet
                    }));
                });
            }
            let facts = displayed_facts(live, reveal, None);
            let heard = signal_with(VoiceLevel::default(), SignalEquals::Never);
            view().children(on_peek(
                facts,
                geometry,
                None,
                reveal,
                signal(PeekCopy::default()),
                appearance,
                |_| {},
                (heard, VoiceLevel::default()),
                signal(0),
                KumoPull::default(),
            ))
        }
    }

    /// Which look a mount resolves the palette in.
    #[derive(Clone, Copy)]
    enum Shown {
        Day,
        Dusk,
    }

    fn submitted(root: &Root, shown: Shown, frames: u32) -> [f32; 76] {
        let dark = matches!(shown, Shown::Dusk);
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.set_environment(Environment {
            dark,
            ..Default::default()
        });
        core.mount_root(root);
        let mut words = None;
        for frame in 0..=frames {
            if frame != 0 {
                let at = clock.now() + FRAME;
                clock.advance_to(at);
                if core.wants_frame() {
                    core.run_frame(at);
                }
                core.run_component_tasks();
            }
            for item in core.commit().into_iter().flat_map(|batch| batch.items) {
                if let MountItem::Shader {
                    id,
                    layer: Some(layer),
                } = item
                {
                    let packed: [u32; 76] = layer.uniforms.as_ref().try_into().expect("19 vec4s");
                    words = Some(packed.map(f32::from_bits));
                    if let Some(payload) = core.shader_first_frame(id, layer.source_revision) {
                        assert!(core.component_event(id, EventKind::Ready, &payload));
                    }
                }
            }
        }
        words.expect("the cloud sends its words")
    }

    /// The six palette words: top, mid, low, ink, shadow and ground.
    fn palette(words: &[f32; 76]) -> [[f32; 4]; 6] {
        std::array::from_fn(|i| words[4 * (13 + i)..4 * (14 + i)].try_into().expect("four"))
    }

    let luminance = |c: [f32; 4]| {
        let channel = |v: f32| {
            if v <= 0.039_28 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c[0]) + 0.7152 * channel(c[1]) + 0.0722 * channel(c[2])
    };
    let contrast = |a: [f32; 4], b: [f32; 4]| {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    };

    // The shader compiler is the platform crate's feature: where it is compiled in, this runs
    // unconditionally; where it is not, there is no shader to read. Only that absence skips:
    // any other error is a broken probe or shader and fails here.
    let probe = "fn shade(uv: vec2f) -> vec4f { return vec4f(uv, 0.0, 1.0); }";
    match nsh_core::shader::Shader::compile(probe) {
        Ok(_) => {}
        Err(error) if error.message.contains("no shader compiler") => return,
        Err(error) => panic!("the shader probe did not compile: {}", error.message),
    }

    let peek = open(Position::TopCenter, 1.0);
    let panel = DockGeometry {
        panel: Some(19),
        ..peek
    };
    let both_looks =
        |root: Root| [Shown::Day, Shown::Dusk].map(|shown| palette(&submitted(&root, shown, 0)));
    let dock =
        |initial, toward| Root::new::<Docked>(move || PLACEMENT.set(Some((initial, toward))));
    let [peek_day, peek_dusk] = both_looks(dock(peek, None));
    let [welcome_day, welcome_dusk] = both_looks(Root::new::<Welcome>(|| ()));
    assert_eq!(welcome_day, peek_day, "Welcome Day");
    assert_eq!(welcome_dusk, peek_dusk, "Welcome Dusk");
    let [panel_day, panel_dusk] = both_looks(dock(panel, None));
    let [popout_day, popout_dusk] = both_looks(Root::new::<Popout>(|| ()));

    // Both header paths send the same palette.
    assert_eq!(panel_day, popout_day, "Day");
    assert_eq!(panel_dusk, popout_dusk, "Dusk");
    // The peek keeps the shared tones: its crown is the theme's white top.
    assert_eq!(peek_day[0], [1.0; 4], "the peek's Day crown is unchanged");
    assert_eq!(peek_dusk[0], [1.0; 4], "the peek's Dusk crown is unchanged");
    let [crown, mid, floor, _, _, ground] = panel_day;
    // The prior relit inputs: at 40 pt the Day crown and body were still too close to the card.
    let relit_crown = [219_u8, 215, 252, 255].map(|c| f32::from(c) / 255.0);
    let relit_mid = [201_u8, 195, 250, 255].map(|c| f32::from(c) / 255.0);
    let dome = contrast(crown, mid);
    let edge = contrast(crown, ground);
    assert!(
        luminance(ground) > luminance(crown)
            && edge > contrast(relit_crown, ground)
            && luminance(crown) > luminance(mid)
            && dome > contrast(relit_crown, relit_mid),
        "Day needs more crown separation and dome depth than the relit inputs \
         (ground/crown {edge:.3}:1, crown/mid {dome:.3}:1)"
    );
    assert!(
        luminance(crown) > luminance(relit_mid) && luminance(mid) > luminance(floor),
        "the Day ramp keeps a light crown and rolls through lavender to sky"
    );
    assert_eq!(
        panel_day[2..],
        peek_day[2..],
        "only Day crown and mid change"
    );
    assert_eq!(panel_dusk, peek_dusk, "Dusk keeps its illustrated tones");
    assert_eq!(
        [crown, mid],
        [[214_u8, 210, 252, 255], [191, 186, 241, 255]]
            .map(|rgb| rgb.map(|c| f32::from(c) / 255.0)),
        "both Day headers send the pinned crown and mid"
    );

    let bar = DockGeometry {
        visibility: Some(Visibility::Rest),
        ..peek
    };
    let crossing = |from, toward, shown| {
        let root = dock(from, Some([from, toward]));
        submitted(&root, shown, REPLY_AT + 6)
    };
    let peek_crossing = crossing(peek, peek, Shown::Day);
    let panel_crossing = crossing(panel, panel, Shown::Day);
    let cold = crossing(bar, peek, Shown::Day);
    assert_eq!(palette(&cold), peek_day);
    assert!(cold[34] > peek_crossing[34] * 0.35 && cold[34] < peek_crossing[34]);
    let rising = submitted(&dock(peek, Some([bar, peek])), Shown::Day, REPLY_AT + 6);
    let direct = crossing(bar, panel, Shown::Day);
    let blending = crossing(peek, panel, Shown::Day);

    assert_eq!(
        [peek_crossing[34], panel_crossing[34]],
        [64.0 / 1.82, 40.0 / 1.82],
        "settled dock widths in body units"
    );
    assert!(direct[34] > peek_crossing[34] * 0.35 && direct[34] < panel_crossing[34]);
    let [full, bare] = [peek_crossing[7], panel_crossing[7]];
    assert!(
        full - bare > 0.007,
        "at bend {}, the settled peek supports the crossing: {full} vs {bare}",
        peek_crossing[11]
    );
    let travel = (rising[34] / peek_crossing[34] - 0.35) / 0.65;
    let header = (peek_crossing[34] - blending[34]) / (peek_crossing[34] - panel_crossing[34]);
    assert!(travel > 0.0 && travel < 1.0, "opening at {travel}");
    assert!(header > 0.0 && header < 1.0, "blending at {header}");
    for (name, pack, share) in [
        ("peek", peek_crossing, 1.0),
        ("header", panel_crossing, 0.0),
        ("bar to peek", rising, travel),
        ("bar to panel", direct, 0.0),
        ("peek to panel", blending, 1.0 - header),
    ] {
        assert!(
            pack[11].abs() < 0.001,
            "{name}: near-flat bend {}",
            pack[11]
        );
        assert_eq!(
            [pack[11], pack[19]],
            [peek_crossing[11]; 2],
            "{name}: same signed bend"
        );
        let height = bare + (full - bare) * share;
        assert!(
            near([pack[7], pack[15], 0.0, 0.0], [height, height, 0.0, 0.0]),
            "{name}: expected half-height {height}, got {}/{}",
            pack[7],
            pack[15]
        );
    }
    assert_eq!(palette(&rising), peek_day, "bar to peek keeps its paint");
    assert_eq!(palette(&direct), panel_day, "bar to panel has header paint");
    let partial = palette(&blending);
    assert!(
        luminance(panel_day[0]) < luminance(partial[0])
            && luminance(partial[0]) < luminance(peek_day[0]),
        "travel blends the Day crown"
    );
    assert_eq!(
        partial[2..],
        peek_day[2..],
        "travel leaves the lower tones alone"
    );
    assert_eq!(
        palette(&crossing(peek, panel, Shown::Dusk)),
        peek_dusk,
        "Dusk stays exact in travel"
    );
}

/// The palette's path from the peek to the header keeps its hue: from white toward the Day mid,
/// blue never falls below red, which an HSL mix breaks by turning pink halfway.
/// Mutation: mix in HSL (`Hsla::mix`).
#[test]
fn the_header_mix_keeps_its_hue() {
    use nsh_core::element::AdaptiveColor;

    let white = AdaptiveColor::rgb(0x00ff_ffff, 0x00ff_ffff);
    let mid = AdaptiveColor::rgb(0x00c9_c3fa, 0x00c9_c3fa);
    let shared = [white; 5];
    let header = [white, mid, white, white, white];
    for step in 0..=10_u16 {
        let at = f32::from(step) / 10.0;
        let mixed = super::view::mixed(shared, header, at);
        let c = mixed[1].light.to_rgb();
        assert!(c.b >= c.r, "at {at}: {c:?}");
    }
}

/// A press takes Kumo where he is drawn and nowhere else, and only on the open peek. Mutations:
/// the body in points; one for a peek that Chat covers.
#[test]
fn the_body_a_press_takes_is_the_one_drawn_on_the_open_peek() {
    for scale in [1.0, 1.5, 2.0] {
        for position in [
            Position::TopCenter,
            Position::MiddleLeft,
            Position::BottomRight,
        ] {
            let g = open(position, scale);
            let body = pull_body(g).expect("the open peek has Kumo");
            let [x, top, side, _] = g.shapes.kumo();
            let scale = f64::from(scale);
            assert!((body.width - 64.0 * scale).abs() < 1e-3);
            let floor = [
                f64::from(x) + f64::from(side) / 2.0,
                f64::from(top + side) + 6.0 * scale,
            ];
            for (got, want) in body.floor.into_iter().zip(floor) {
                assert!(
                    (got - want).abs() < 0.1 * scale,
                    "{position:?} at {scale}: {got} not {want}"
                );
            }
        }
    }
    let peek = open(Position::TopCenter, 1.0);
    for gone in [
        DockGeometry {
            visibility: Some(Visibility::Rest),
            ..peek
        },
        DockGeometry {
            panel: Some(1),
            ..peek
        },
        DockGeometry {
            preview: Some(Position::TopLeft),
            ..peek
        },
    ] {
        assert_eq!(pull_body(gone), None);
    }
}

/// Mutations: leave the box behind; keep the puffs with the body; stretch the box to the width.
#[test]
fn a_lifted_body_takes_its_box_along_and_leaves_its_puffs_and_shadow_behind() {
    let g = open(Position::TopCenter, 2.0);
    let rest = place(g, None, 1.0, 0.0).expect("the peek holds Kumo");
    let home = pull_body(g).expect("open");
    let same = rest.lifted(home, g);
    assert!(near(same.frame, rest.frame) && near(same.k, rest.k));
    let away = Body {
        floor: [home.floor[0] + 60.0, home.floor[1] + 80.0],
        width: 96.0,
    };
    let lifted = rest.lifted(away, g);
    let [left, top, width, height] = rest.frame;
    let far = 1e-3;
    assert!(
        (lifted.frame[0] - left - 30.0).abs() < far && (lifted.frame[1] - top - 40.0).abs() < far
    );
    assert_eq!(lifted.frame[2..], [width, height]);
    assert_eq!(lifted.k[..2], rest.k[..2]);
    assert!((lifted.k[2] - 48.0 / 1.82).abs() < far, "48 points wide");
    assert!(lifted.k[3] < -1.0, "nothing under him catches his shadow");
    for (puff, still) in lifted.puffs.into_iter().zip(rest.puffs) {
        assert!((puff[0] + 30.0 - still[0]).abs() < far && (puff[1] + 40.0 - still[1]).abs() < far);
        assert_eq!(puff[3], 0.0, "50 points away the trail is gone");
    }
}

/// What the pump does to the pull next.
type Act = fn(&KumoPull, Instant);

thread_local! {
    pub(super) static PULL: RefCell<Option<(KumoPull, async_channel::Receiver<Act>)>> =
        const { RefCell::new(None) };
    /// The dock as confirmed next, for a test that changes it.
    pub(super) static DOCK: RefCell<Option<async_channel::Receiver<DockGeometry>>> =
        const { RefCell::new(None) };
    /// The words the card is given next, for a test that changes them.
    static COPY: RefCell<Option<async_channel::Receiver<PeekCopy>>> = const { RefCell::new(None) };
    /// What Kumo is told: Quiet, who holds still, unless a test needs him to move.
    pub(super) static FACTS: Cell<Facts> = const {
        Cell::new(Facts {
            voice: Voice::Off,
            ..Facts::READY
        })
    };
}

/// The open peek at the top centre with a pull, whose further steps `PULL` hands over.
pub(super) struct Peek;

impl Component for Peek {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (pulls, inputs) = PULL.take().expect("the pull");
        let pump = pulls.clone();
        spawn(async move {
            while let Ok(act) = inputs.recv().await {
                act(&pump, now());
            }
        });
        let geometry = signal(Some(open(Position::TopCenter, 1.0)));
        if let Some(docks) = DOCK.take() {
            spawn(async move {
                while let Ok(next) = docks.recv().await {
                    geometry.set(Some(next));
                }
            });
        }
        let copy = signal(PeekCopy::default());
        if let Some(words) = COPY.take() {
            spawn(async move {
                while let Ok(next) = words.recv().await {
                    copy.set(next);
                }
            });
        }
        let reveal = Reveal::new(geometry, None);
        let told = signal(Told::only(FACTS.get()));
        view().children(on_peek(
            displayed_facts(told, reveal, None),
            geometry,
            None,
            reveal,
            copy,
            signal(AppearanceSettings::default()),
            |_| {},
            (
                signal_with(VoiceLevel::default(), SignalEquals::Never),
                VoiceLevel::default(),
            ),
            signal(0),
            pulls,
        ))
    }
}

#[test]
fn the_open_peek_drifts_between_blinks_and_stops_with_the_card() {
    use nsh_core::element::Root;
    use nsh_core::time::{Clock, FRAME};
    use nsh_core::{ApproxTextEngine, Core, EventKind, MountItem, Points, Size};

    let clock = Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let (_tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((KumoPull::default(), inputs)));
    let (place, docks) = async_channel::unbounded();
    DOCK.replace(Some(docks));
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
    core.set_tokens(crate::ui::theme::tokens().expect("theme"));
    core.mount_root(&Root::new::<Peek>(|| ()));
    let mut puffs = Vec::new();
    for frame in 0..300 {
        if frame == 120 || frame == 270 {
            place
                .try_send(DockGeometry {
                    visibility: Some(Visibility::Rest),
                    panel: (frame == 120).then_some(7),
                    ..open(Position::TopCenter, 1.0)
                })
                .expect("place");
        }
        clock.advance_to(clock.now() + FRAME);
        if core.wants_frame() {
            core.run_frame(clock.now());
        }
        core.run_component_tasks();
        for item in core.commit().into_iter().flat_map(|batch| batch.items) {
            if let MountItem::Shader {
                id,
                layer: Some(layer),
            } = item
            {
                if let Some(payload) = core.shader_first_frame(id, layer.source_revision) {
                    core.component_event(id, EventKind::Ready, &payload);
                }
                assert!(frame < 281, "the closed dock painted");
                if frame < 120 {
                    puffs.push(f32::from_bits(layer.uniforms[41]));
                }
            }
        }
        if frame == 260 {
            assert!(!core.wants_frame());
            assert_eq!(core.next_task_timer(), None, "the open panel came to rest");
        }
    }
    assert!(
        puffs.windows(2).filter(|p| p[1] < p[0]).count() > 20,
        "{puffs:?}"
    );
    assert!(!core.wants_frame());
    assert_eq!(core.next_task_timer(), None);
}

#[test]
fn each_puff_hands_over_its_place_while_the_end_puff_is_invisible() {
    let nominal = place(open(Position::TopCenter, 1.0), None, 1.0, 0.0)
        .expect("peek")
        .puffs;
    let sample = |phase| super::smoke::sample(nominal, phase);
    let [near, mid, leaving] = sample(0.499_99);
    let [born, next, far] = sample(0.5);
    assert!(leaving[3] < 0.001 && born[3] == 0.0);
    for (a, b) in [(near, next), (mid, far)] {
        assert!(a.into_iter().zip(b).all(|(x, y)| (x - y).abs() < 0.001));
    }
    assert!(sample(0.25)[2][3] < nominal[2][3]);
    assert!(sample(0.75)[0][3] < nominal[0][3]);
    assert_eq!(sample(1.0), nominal);
}

#[test]
fn the_panel_trail_follows_live_moods_but_not_reduced_motion() {
    let now = Instant::now();
    for (preset, moves) in [
        ("ready", false),
        ("listening", true),
        ("thinking", true),
        ("working", true),
        ("speaking", true),
        ("working:still", false),
    ] {
        let preset = Preset::parse(preset).expect("preset");
        let mut input = Input::new(Some(preset), preset.facts_at_mount(now), false, true);
        input.smoke = super::Smoke::Panel;
        let mut stage = Stage::new(input.told.facts, now, VoiceLevel::default());
        stage.step(input, now);
        assert_eq!(
            stage
                .step(input, now + Duration::from_millis(100))
                .words
                .drift
                > 0.0,
            moves,
            "{preset:?}"
        );
    }
}

/// The view draws a pull that began with no view, follows it, and sleeps once it is held still and
/// once it is home. Mutations: keep the pull in the mount; ask for a frame while a grip is still;
/// never wake the view for a move.
#[test]
fn a_view_mounted_during_a_pull_draws_it_and_sleeps_when_nothing_moves() {
    use std::time::SystemTime;

    use nsh_core::element::Root;
    use nsh_core::time::Clock;
    use nsh_core::{ApproxTextEngine, Core, EventKind, MountItem, Points, Size};

    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let pulls = KumoPull::enabled();
    pulls.placed(Some(open(Position::TopCenter, 1.0)), clock.now());
    assert!(pulls.grab(7, Origin::Dock, [800, 60], clock.now()));
    pulls.step(PullInput::Move([830, 160]), clock.now());
    let (tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((pulls, inputs)));

    let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
    core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<Peek>(|| ()));
    let mut unit = 0.0;
    let mut run = |frames: u32| {
        let mut asked = 0;
        for _ in 0..frames {
            let at = clock.now() + Duration::from_nanos(16_666_667);
            clock.advance_to(at);
            if core.wants_frame() {
                asked += 1;
                core.run_frame(at);
            }
            core.run_component_tasks();
            for item in core.commit().into_iter().flat_map(|batch| batch.items) {
                if let MountItem::Shader {
                    id,
                    layer: Some(layer),
                } = item
                {
                    unit = f32::from_bits(layer.uniforms[4 * 8 + 2]);
                    if let Some(payload) = core.shader_first_frame(id, layer.source_revision) {
                        core.component_event(id, EventKind::Ready, &payload);
                    }
                }
            }
        }
        (asked, unit * 1.82)
    };
    let (_, held) = run(90);
    assert!((held - 48.0).abs() < 0.3, "drawn as held: {held}");
    assert_eq!(run(30).0, 0, "a grip held still asks for nothing");
    tell.try_send(|pulls, at| pulls.step(PullInput::Move([840, 170]), at))
        .expect("pumped");
    let asked = run(30).0;
    assert!((1..=2).contains(&asked), "one move, then sleep: {asked}");
    tell.try_send(|pulls, at| pulls.step(PullInput::Lost, at))
        .expect("pumped");
    let (_, home) = run(90);
    assert!((home - 64.0).abs() < 1e-3, "home on the peek: {home}");
    assert_eq!(run(30).0, 0, "and asleep");
}

/// Another window of ours can keep frames coming while Chat's is out of sight. Kumo asks for none
/// then, draws a change of state once, so he is right as soon as he shows, and moves again from
/// there. Mutation: leave `visible` or `covered` out of `out_of_sight`.
#[test]
fn kumo_rests_while_nobody_can_see_the_window_he_is_in() {
    use std::time::SystemTime;

    use nsh_core::desktop::{WindowMode, WindowPlacement, WindowState};
    use nsh_core::element::{Environment, Root, computed, timer};
    use nsh_core::platform::Os;
    use nsh_core::time::{Clock, FRAME};
    use nsh_core::{ApproxTextEngine, Bounds, Core, EventKind, MountItem, Point, Points, Size};

    use super::view::{HeaderKumo, header_face};

    type Change = fn(&mut WindowState);

    const WORKS_AFTER: Duration = Duration::from_secs(5);

    struct Chat;

    impl Component for Chat {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let live = signal(Told::only(Facts::READY));
            spawn(async move {
                timer(WORKS_AFTER).await;
                let working = Preset::parse("working").expect("a state");
                live.set(working.facts_at_mount(now()));
            });
            header_face(
                HeaderKumo {
                    facts: computed(move || live.get()),
                    spoken: VoiceLevel::default(),
                },
                signal(AppearanceSettings::default()),
                signal_with(VoiceLevel::default(), SignalEquals::Never),
            )
        }
    }

    /// The frames asked for in `frames` steps, and the pictures drawn.
    fn run(core: &mut Core<ApproxTextEngine>, clock: &Clock, frames: u32) -> [u32; 2] {
        let [mut asked, mut drawn] = [0; 2];
        for _ in 0..frames {
            clock.advance_to(clock.now() + FRAME);
            if core.wants_frame() {
                asked += 1;
                core.run_frame(clock.now());
            }
            core.run_component_tasks();
            for item in core.commit().into_iter().flat_map(|batch| batch.items) {
                if let MountItem::Shader {
                    id,
                    layer: Some(layer),
                } = item
                {
                    drawn += 1;
                    if let Some(payload) = core.shader_first_frame(id, layer.source_revision) {
                        core.component_event(id, EventKind::Ready, &payload);
                    }
                }
            }
        }
        [asked, drawn]
    }

    let size = Size::new(Points(584.0), Points(656.0));
    let bounds = Bounds::new(Point::new(Points(0.0), Points(0.0)), size);
    let window = |update: Change| {
        let mut state = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        update(&mut state);
        Environment {
            os: Os::MacOs,
            window_state: Some(state),
            ..Environment::default()
        }
    };
    let mount = |root: Root| {
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.set_environment(window(|_| {}));
        core.mount_root(&root);
        core
    };

    let unseen: [(&str, Change); 3] = [
        ("covered", |state| state.covered = true),
        ("minimized", |state| {
            state.minimized = true;
            state.visible = false;
        }),
        ("hidden", |state| state.visible = false),
    ];
    for (name, away) in unseen {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let mut chat = mount(Root::new::<Chat>(|| ()));
        run(&mut chat, &clock, 30);
        chat.set_environment(window(away));
        let [_, drawn] = run(&mut chat, &clock, 330);
        assert_eq!(drawn, 1, "{name}: only the change to Working");
        assert_eq!(run(&mut chat, &clock, 30), [0, 0], "{name}: at rest");
        chat.set_environment(window(|_| {}));
        assert!(run(&mut chat, &clock, 30)[1] > 10, "{name}: seen again");
        chat.set_environment(window(away));
        run(&mut chat, &clock, 5);
        assert_eq!(run(&mut chat, &clock, 30), [0, 0], "{name}: at rest again");
    }
}

/// The words that take a card's place come as it's asked to close, a moment before it moves. They
/// wait until it's asked to open again, halfway through closing too. Mutations: show them as they
/// come; keep the old ones once it opens again.
#[test]
fn a_closing_card_keeps_the_words_it_had() {
    use std::time::SystemTime;

    use kumochi_shell_core::presence::geometry::peek::Visibility;
    use nsh_core::element::Root;
    use nsh_core::time::Clock;
    use nsh_core::{ApproxTextEngine, Core, MountItem, Points, Size};

    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let (_tell, inputs) = async_channel::unbounded();
    PULL.replace(Some((KumoPull::default(), inputs)));
    let (place, docks) = async_channel::unbounded();
    DOCK.replace(Some(docks));
    let (say, words) = async_channel::unbounded();
    COPY.replace(Some(words));
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
    core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<Peek>(|| ()));
    let mut shown = |frames: u32| {
        let mut texts = Vec::new();
        for _ in 0..frames {
            let at = clock.now() + Duration::from_nanos(16_666_667);
            clock.advance_to(at);
            if core.wants_frame() {
                core.run_frame(at);
            }
            core.run_component_tasks();
            for item in core.commit().into_iter().flat_map(|batch| batch.items) {
                if let MountItem::Text { text, .. } = item
                    && !text.text.is_empty()
                {
                    texts.push(text.text.clone());
                }
            }
        }
        texts
    };
    let words = |first: &str, closing| {
        let copy = PeekCopy {
            first: first.into(),
            closing,
            ..PeekCopy::default()
        };
        say.try_send(copy).expect("mounted");
    };
    let dock = |visibility| {
        let geometry = DockGeometry {
            visibility: Some(visibility),
            ..open(Position::TopCenter, 1.0)
        };
        place.try_send(geometry).expect("mounted");
    };
    let _ = shown(30);
    words("Yes, at six.", false);
    assert_eq!(shown(1), ["Yes, at six."]);
    words("Ready", true);
    assert_eq!(shown(1), [""; 0], "before the card moves");
    dock(Visibility::Rest);
    assert_eq!(shown(4), [""; 0], "while it closes");
    words("Listening", false);
    dock(Visibility::Open);
    assert_eq!(shown(30), ["Listening"], "it opens again");
    words("Ready", true);
    dock(Visibility::Rest);
    assert_eq!(shown(30), [""; 0], "until it's gone");
}
