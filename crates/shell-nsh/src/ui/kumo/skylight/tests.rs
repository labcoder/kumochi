use super::*;
use crate::platform::shell::Told;
use crate::ui::kumo::{Input, KumoStyle, Place, Stage, VoiceLevel, Wake};
use kumochi_protocol::message::ReplyMood;
use kumochi_shell_core::presence::kumo::Voice;

fn same_drawing(before: Words, after: Words) {
    let packed = |w: Words| w.skylight.unwrap().packed(w, 0.0, false);
    let projection = |w| Place::default().packed(KumoStyle::Skylight, w);
    assert_eq!(packed(before), packed(after));
    assert_eq!(projection(before), projection(after));
}

fn at(facts: Facts, start: Instant) -> (Stage, Input) {
    let mut input = Input::new(None, Told::only(facts), false, true);
    input.style = KumoStyle::Skylight;
    let mut stage = Stage::new(facts, start, VoiceLevel::default());
    stage.step(input, start);
    (stage, input)
}

#[test]
fn the_shoulder_gathers_only_once_while_the_drift_keeps_its_phase() {
    let start = Instant::now();
    let (mut stage, mut input) = at(Facts::READY, start);
    let enter = start + Duration::from_secs(1);
    let before = stage.step(input, enter);
    assert_eq!(
        before.wake,
        Wake::At(enter + Duration::from_secs_f32(1.0 / 15.0))
    );
    input.told.facts.run = Run::Thinking;
    let first = stage.step(input, enter);
    same_drawing(before.words, first.words);
    let peak = stage.step(input, enter + Duration::from_millis(1460)).words;
    let form = peak.skylight.unwrap();
    assert!((form.gather[1] - 1.0).abs() < 1e-6);
    assert!((peak.eyes[0][0] + 0.15846).abs() < 0.00001);
    assert!((peak.glow[0] - 0.06366).abs() < 0.00001);
    assert!((peak.light[3] - 0.96771).abs() < 0.00001);
    for ms in [3840, 18_960] {
        let held = stage.step(input, enter + Duration::from_millis(ms)).words;
        assert_eq!(held.skylight.unwrap().gather, [0.0; 3]);
        if ms == 18_960 {
            assert_eq!(held.skylight.unwrap().drift, form.drift);
        }
    }
}

#[test]
fn interruption_folds_the_visible_puff_and_a_second_change_starts_there() {
    let now = Instant::now();
    let (mut stage, mut input) = at(
        Facts {
            run: Run::Thinking,
            ..Facts::READY
        },
        now,
    );
    let peak = now + Duration::from_millis(1460);
    let puff = stage.step(input, peak).words;
    input.told.facts.run = Run::Working;
    same_drawing(puff, stage.step(input, peak).words);
    let mid = peak + Duration::from_millis(310);
    let folding = stage.step(input, mid).words;
    assert!((folding.skylight.unwrap().gather[1] - 0.5).abs() < 1e-6);
    input.told.facts.run = Run::Failed(mid);
    same_drawing(folding, stage.step(input, mid).words);
    let rain = stage.step(input, mid + Duration::from_secs(1)).words;
    assert_eq!(rain.skylight.unwrap().gather, [0.0; 3]);
    assert!((rain.fx[2] - 1.0).abs() < 1e-6);
    let held = stage.step(input, mid + Duration::from_secs(4)).words;
    assert!(held.fx[2].abs() < 1e-6);
    assert!((held.skylight.unwrap().overcast - 1.0).abs() < 1e-6);
}

#[test]
fn missing_the_last_frames_of_done_does_not_relight_the_cloud_on_recovery() {
    let now = Instant::now();
    let (mut stage, mut input) = at(
        Facts {
            run: Run::Done(now),
            ..Facts::READY
        },
        now,
    );
    input.told.then = Some((now + DONE, Facts::READY));
    let lifted = stage.step(input, now + DONE / 2);
    assert!(lifted.words.pose[2] > 0.08 && lifted.words.light[3] > 0.6);
    let recovered = stage.step(input, now + DONE);
    assert_eq!(recovered.state, Mood::Ready);
    assert!(recovered.words.light[3].abs() < 1e-6);
}

#[test]
fn a_held_thought_does_not_gather_again_after_a_change_of_style() {
    let now = Instant::now();
    let (mut stage, mut input) = at(Facts::READY, now);
    input.style = KumoStyle::Current;
    input.told.facts.run = Run::Thinking;
    stage.step(input, now);
    input.style = KumoStyle::Skylight;
    for secs in [5, 6, 7] {
        let pose = stage.step(input, now + Duration::from_secs(secs)).words;
        assert_eq!(pose.skylight.unwrap().gather, [0.0; 3]);
        assert!(pose.light[3] > 0.9);
    }
}

#[test]
fn uncovering_starts_at_rest_without_restarting_a_thought_or_the_light_cycle() {
    let start = Instant::now();
    for run in [Run::None, Run::Thinking, Run::Working] {
        let (mut stage, mut input) = at(
            Facts {
                run,
                ..Facts::READY
            },
            start,
        );
        let moving = stage.step(input, start + Duration::from_millis(1460));
        if run == Run::Thinking {
            assert!(moving.words.skylight.unwrap().gather[1] > 0.99);
        }
        input.motion = Motion::Reduced;
        let rest = stage.step(input, start + Duration::from_secs(2));
        assert_eq!(rest.wake, Wake::None);
        let back = start + Duration::from_millis(6250);
        input.motion = Motion::Full;
        let first = stage.step(input, back).words;
        assert_eq!(first.skylight, rest.words.skylight);
        assert_eq!(first.light, rest.words.light);
        assert_eq!(first.glow, rest.words.glow);
        let later = stage.step(input, back + Duration::from_millis(1460)).words;
        assert_eq!(
            later.skylight.unwrap().drift,
            moving.words.skylight.unwrap().drift
        );
        assert_eq!(later.skylight.unwrap().gather, [0.0; 3]);
        if run == Run::Working {
            let expected = Sample::target(Mood::Working, 7.71, 0.0, Motion::Full);
            assert!((later.light[3] - expected.light[3]).abs() < 1e-5);
        }
    }
}

#[test]
fn a_private_field_bends_the_eyes_without_changing_the_trails_rim() {
    let now = Instant::now();
    let (mut stage, mut input) = at(Facts::READY, now);
    let before = stage.step(input, now).words;
    input.averted = true;
    let after = stage.step(input, now).words;
    assert_ne!(before.lids, after.lids);
    for words in [before, after] {
        let packed = words.skylight.unwrap().packed(words, 0.0, false);
        assert!((packed[6][3] - 1.0).abs() < 1e-6);
    }
}

#[test]
fn a_gather_in_progress_eases_from_still_but_finishes_on_time() {
    let start = Instant::now();
    let (mut stage, mut input) = at(
        Facts {
            run: Run::Thinking,
            ..Facts::READY
        },
        start,
    );
    input.motion = Motion::Reduced;
    let still = stage.step(input, start + Duration::from_millis(500));
    input.motion = Motion::Full;
    let back = start + Duration::from_secs(1);
    let first = stage.step(input, back);
    assert_eq!(first.words.skylight, still.words.skylight);
    let mid = stage.step(input, back + Duration::from_millis(310));
    assert!((0.4..0.5).contains(&mid.words.skylight.unwrap().gather[1]));
    let end = stage.step(input, start + Duration::from_millis(3840));
    assert_eq!(end.words.skylight.unwrap().gather, [0.0; 3]);
}

#[test]
fn a_reply_eases_over_the_pose_but_a_private_field_closes_both_eyes_at_once() {
    let now = Instant::now();
    let (mut stage, mut input) = at(Facts::READY, now);
    let ready = stage.step(input, now).words;
    input.told.facts.reply_expression = Some(ReplyMood::Excited);
    same_drawing(ready, stage.step(input, now).words);
    let next = now + Duration::from_secs(1);
    let excited = stage.step(input, next).words;
    assert!(excited.eyes[0][2] > ready.eyes[0][2]);
    input.told.facts.reply_expression = Some(ReplyMood::Sad);
    same_drawing(excited, stage.step(input, next).words);
    input.motion = Motion::Reduced;
    input.averted = true;
    let closed = stage.step(input, next);
    assert_eq!(closed.wake, Wake::None);
    assert!(closed.words.lids.iter().all(|lid| lid[3] > 0.99));
    input.averted = false;
    let heavy = stage.step(input, next).words;
    assert!(
        heavy
            .lids
            .iter()
            .all(|lid| lid[0] > 0.4 && lid[3].abs() < 1e-6)
    );
}

#[test]
fn microphone_and_speaker_levels_drive_their_own_light_and_face() {
    let now = Instant::now();
    for listening in [true, false] {
        let facts = Facts {
            listening,
            voice: Voice::Speaking,
            ..Facts::READY
        };
        let (mut stage, input) = at(facts, now);
        let quiet = stage.step(input, now).words;
        if listening {
            stage.heard.hear_for_tests(&[i16::MAX; 64]);
        } else {
            stage.spoken.play_for_tests(&[1.0; 64]);
        }
        let loud = stage.step(input, now + Duration::from_millis(100)).words;
        assert!(loud.light[3] > quiet.light[3]);
        if listening {
            assert!(loud.eyes[0][3] > quiet.eyes[0][3]);
            assert!(loud.fx[1].abs() < 1e-6);
        } else {
            assert!(loud.eyes[0][3] < quiet.eyes[0][3]);
            assert!(loud.fx[1] > quiet.fx[1]);
        }
    }
}

#[test]
fn full_motion_keeps_event_time_and_still_motion_keeps_only_the_next_fact() {
    let start = Instant::now();
    for (run, ms, power) in [
        (Run::NeedsYou(start), 2000, 1.6),
        (Run::NeedsYou(start), 4000, 1.0),
        (Run::Done(start), 750, 0.68),
        (Run::Working, 500, 0.81),
    ] {
        let (mut stage, mut input) = at(
            Facts {
                run,
                ..Facts::READY
            },
            start,
        );
        let now = start + Duration::from_millis(ms);
        let shown = stage.step(input, now);
        assert!((shown.words.light[3] - power).abs() < 1e-5);
        if run == Run::Working {
            assert!((shown.words.glow[0] - 0.135).abs() < 1e-6);
            assert!(
                shown
                    .words
                    .lids
                    .iter()
                    .all(|eye| (eye[0] - 0.5).abs() < 1e-6)
            );
        }
        input.motion = Motion::Reduced;
        let still = stage.step(input, now);
        assert_eq!(still, stage.step(input, now + Duration::from_millis(100)));
        assert_eq!(
            still.wake,
            if run == Run::Done(start) {
                Wake::At(start + DONE)
            } else {
                Wake::None
            }
        );
    }
}
