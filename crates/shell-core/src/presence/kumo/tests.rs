use super::*;
use crate::strings::Strings;

const FRAME_60: Duration = Duration::from_nanos(16_666_667);

#[test]
fn the_visible_turn_wins_over_a_run_and_quiet_is_only_the_fallback() {
    let now = Instant::now();
    let mut facts = Facts {
        link: LinkState::Reconnecting,
        listening: true,
        voice: Voice::Speaking,
        run: Run::Working,
        reply_expression: None,
    };
    for down in [
        LinkState::Connecting,
        LinkState::Reconnecting,
        LinkState::Failed,
        LinkState::OutputUnavailable,
        LinkState::StoreFull,
    ] {
        facts.link = down;
        assert_eq!(facts.mood(now), Mood::Offline);
    }
    facts.link = LinkState::Connected;
    assert_eq!(facts.mood(now), Mood::Listening);
    facts.listening = false;
    assert_eq!(facts.mood(now), Mood::Speaking);
    facts.voice = Voice::Off;
    assert_eq!(facts.mood(now), Mood::Working);
    facts.run = Run::None;
    assert_eq!(facts.mood(now), Mood::Quiet);
}

#[test]
fn reduced_poses_keep_their_words_and_only_done_needs_a_timer() {
    let now = Instant::now();
    let strings = Strings::english();
    let mut presenter = Presenter::new(Mood::Ready, 1);
    let ready = Facts::READY;
    let run = |run| Facts { run, ..ready };
    let voice = |voice| Facts { voice, ..ready };
    let held = Facts {
        listening: true,
        ..ready
    };
    let down = Facts {
        link: LinkState::Reconnecting,
        ..ready
    };
    for (facts, state, word, lid, lift, opacity) in [
        (ready, Mood::Ready, "Ready", 0.0, 0.0, 1.0),
        (held, Mood::Listening, "Listening", 0.0, 0.025, 1.0),
        (
            voice(Voice::Speaking),
            Mood::Speaking,
            "Speaking",
            0.0,
            0.0,
            1.0,
        ),
        (
            run(Run::Thinking),
            Mood::Thinking,
            "Thinking",
            0.3,
            0.0,
            1.0,
        ),
        (run(Run::Working), Mood::Working, "Working", 0.5, 0.0, 1.0),
        (run(Run::Done(now)), Mood::Done, "Done", 0.0, 0.0, 1.0),
        (
            run(Run::NeedsYou(now)),
            Mood::NeedsYou,
            "Needs you",
            0.0,
            0.055,
            1.0,
        ),
        (
            run(Run::Failed(now)),
            Mood::Failed,
            "Something failed",
            0.55,
            -0.03,
            1.0,
        ),
        (down, Mood::Offline, "Offline", 0.0, 0.0, 0.5),
        (voice(Voice::Off), Mood::Quiet, "Quiet", 0.0, 0.0, 0.8),
    ] {
        let got = presenter.present(Told::only(facts), now, Motion::Reduced, 0.0);
        assert_eq!(got.state, state);
        assert_eq!(strings.get(got.word()), word);
        assert_eq!(
            (got.pose.eyes[0].lid, got.pose.body_lift, got.pose.opacity),
            (lid, lift, opacity)
        );
        let wake = if state == Mood::Done {
            Wake::At(now + Duration::from_millis(1500))
        } else {
            Wake::None
        };
        assert_eq!(got.next_wake, wake);
        assert_eq!(
            presenter.present(
                Told::only(facts),
                now + Duration::from_millis(700),
                Motion::Reduced,
                1.0
            ),
            got
        );
    }
}

#[test]
fn notice_deadlines_belong_to_the_event_even_if_its_pose_was_hidden() {
    let at = Instant::now();
    let mut presenter = Presenter::new(Mood::Ready, 1);
    for (run, state, end_ms) in [
        (Run::Done(at), Mood::Done, 1500),
        (Run::NeedsYou(at), Mood::NeedsYou, 4000),
        (Run::Failed(at), Mood::Failed, 5000),
    ] {
        let facts = Facts {
            run,
            ..Facts::READY
        };
        let end = at + Duration::from_millis(end_ms);
        let before = presenter.present(
            Told::only(facts),
            end.checked_sub(Duration::from_nanos(1))
                .expect("end follows start"),
            Motion::Full,
            0.0,
        );
        assert_eq!((before.state, before.next_wake), (state, Wake::Frame));
        presenter.present(
            Told::only(Facts {
                listening: true,
                ..facts
            }),
            end,
            Motion::Full,
            0.5,
        );
        let mut after = presenter.present(Told::only(facts), end, Motion::Full, 0.0);
        if state == Mood::Done {
            assert_eq!(after.state, Mood::Ready);
        } else {
            // The way back from Listening eases, but the notice's own motion stays over.
            let mut frames = 0_u32;
            while after.next_wake == Wake::Frame {
                assert_eq!((after.state, after.pose.rain), (state, 0.0));
                frames += 1;
                assert!(frames <= 120, "{state:?} still easing after two seconds");
                after = presenter.present(
                    Told::only(facts),
                    end + FRAME_60 * frames,
                    Motion::Full,
                    0.0,
                );
            }
            assert_eq!((after.state, after.next_wake), (state, Wake::None));
            assert_eq!(
                presenter.present(
                    Told::only(facts),
                    end + Duration::from_secs(60),
                    Motion::Full,
                    0.0
                ),
                after
            );
        }
    }
}

#[test]
fn a_done_hop_peaks_halfway_and_failure_rain_ends_before_the_droop() {
    // Each starts in its state, so no change of state eases under the hop or the rain.
    let at = Instant::now();
    let mut presenter = Presenter::new(Mood::Done, 1);
    let done = Facts {
        run: Run::Done(at),
        ..Facts::READY
    };
    let hop = presenter.present(
        Told::only(done),
        at + Duration::from_millis(750),
        Motion::Full,
        0.0,
    );
    assert_eq!(
        (hop.pose.body_lift, hop.pose.glow_k, hop.pose.eyes[0].smile),
        (0.075, 0.5, 1.0)
    );
    let mut presenter = Presenter::new(Mood::Failed, 1);
    let failed = Facts {
        run: Run::Failed(at),
        ..Facts::READY
    };
    for (ms, rain, wake) in [
        (3500, 0.5, Wake::Frame),
        (4000, 0.0, Wake::Frame),
        (5000, 0.0, Wake::None),
    ] {
        let shown = presenter.present(
            Told::only(failed),
            at + Duration::from_millis(ms),
            Motion::Full,
            0.0,
        );
        assert_eq!(
            (shown.pose.rain, shown.pose.eyes[0].droop, shown.next_wake),
            (rain, 0.4, wake)
        );
    }
}

#[test]
fn a_state_change_after_rest_eases_from_the_pose_on_screen() {
    let at = Instant::now();
    let mut presenter = Presenter::new(Mood::Ready, 1);
    let rest = presenter.present(Told::only(Facts::READY), at, Motion::Full, 0.0);
    let held = Facts {
        listening: true,
        ..Facts::READY
    };
    let later = at + Duration::from_secs(3);
    let first = presenter.present(Told::only(held), later, Motion::Full, 0.0);
    assert_eq!(
        (first.state, first.next_wake, first.pose.eyes[0].half_h),
        (Mood::Listening, Wake::Frame, rest.pose.eyes[0].half_h)
    );
    let next = presenter.present(
        Told::only(held),
        later + Duration::from_millis(16),
        Motion::Full,
        0.0,
    );
    let height = next.pose.eyes[0].half_h;
    assert!(rest.pose.eyes[0].half_h < height && height < 0.118);
}

#[test]
fn a_state_that_arrives_on_a_late_frame_eases_from_the_pose_on_screen() {
    let at = Instant::now();
    let mut presenter = Presenter::new(Mood::Working, 1);
    let run = |run| Facts {
        run,
        ..Facts::READY
    };
    let working = presenter.present(Told::only(run(Run::Working)), at, Motion::Full, 0.0);
    assert_eq!(working.next_wake, Wake::Frame);
    // The frame it asked for comes two seconds late and brings Done: the wait was Working's.
    let late = at + Duration::from_secs(2);
    let done = run(Run::Done(late));
    let first = presenter.present(Told::only(done), late, Motion::Full, 0.0);
    let eye = first.pose.eyes[0];
    assert_eq!(
        (first.state, eye.half_h, eye.lid),
        (Mood::Done, working.pose.eyes[0].half_h, 0.5)
    );
    let next = presenter.present(
        Told::only(done),
        late + Duration::from_millis(16),
        Motion::Full,
        0.0,
    );
    let height = next.pose.eyes[0].half_h;
    assert!(0.06 < height && height < eye.half_h);
    // An ease the late frame cut short isn't finished unseen: Working had drawn Ready's open
    // lids once when Done came, and Done starts from those.
    let mut presenter = Presenter::new(Mood::Ready, 1);
    presenter.present(Told::only(Facts::READY), at, Motion::Full, 0.0);
    let begun = presenter.present(Told::only(run(Run::Working)), at, Motion::Full, 0.0);
    assert_eq!(
        (begun.pose.eyes[0].lid, begun.next_wake),
        (0.0, Wake::Frame)
    );
    let cut = presenter.present(Told::only(done), late, Motion::Full, 0.0);
    assert_eq!((cut.state, cut.pose.eyes[0].lid), (Mood::Done, 0.0));
}

#[test]
fn a_working_bob_keeps_moving_once_its_pose_has_settled() {
    let at = Instant::now();
    let mut presenter = Presenter::new(Mood::Working, 1);
    let working = Facts {
        run: Run::Working,
        ..Facts::READY
    };
    let still = presenter.present(Told::only(working), at, Motion::Full, 0.0);
    let moved = presenter.present(
        Told::only(working),
        at + Duration::from_millis(100),
        Motion::Full,
        0.0,
    );
    assert_eq!((still.pose.body_lift, still.next_wake), (0.0, Wake::Frame));
    assert!(moved.pose.body_lift > 0.0);
}

#[test]
fn a_ready_blink_sleeps_between_bursts_and_reduced_motion_disarms_it() {
    let at = Instant::now();
    let mut presenter = Presenter::new(Mood::Ready, 1);
    let ready = Facts::READY;
    let deadline = at + Duration::from_millis(3600);
    assert_eq!(
        presenter
            .present(Told::only(ready), at, Motion::Full, 0.0)
            .next_wake,
        Wake::At(deadline)
    );
    assert_eq!(
        presenter
            .present(Told::only(ready), deadline, Motion::Full, 0.0)
            .next_wake,
        Wake::Frame
    );
    assert_eq!(
        presenter
            .present(
                Told::only(ready),
                deadline + Duration::from_millis(200),
                Motion::Full,
                0.0
            )
            .next_wake,
        Wake::At(deadline + Duration::from_millis(3600))
    );
    assert_eq!(
        presenter
            .present(
                Told::only(ready),
                deadline + Duration::from_secs(1),
                Motion::Reduced,
                0.0
            )
            .next_wake,
        Wake::None
    );
}

#[test]
fn a_blink_under_way_finishes_when_the_idle_blink_stops_and_none_follows() {
    let at = Instant::now();
    let mut presenter = Presenter::new(Mood::Ready, 1);
    let ready = Told::only(Facts::READY);
    presenter.present(ready, at, Motion::Full, 0.0);
    let mut now = at + IDLE_BLINK;
    assert_eq!(
        presenter.present(ready, now, Motion::Full, 0.0).next_wake,
        Wake::Frame
    );
    presenter.set_idle_blink(None);
    let mut frames = 0;
    let wake = loop {
        now += Duration::from_millis(16);
        let wake = presenter.present(ready, now, Motion::Full, 0.0).next_wake;
        if wake != Wake::Frame || frames == 120 {
            break wake;
        }
        frames += 1;
    };
    assert_eq!(wake, Wake::None);
    assert!(frames >= 1, "the blink under way kept drawing");
    let later = now + Duration::from_secs(5);
    presenter.set_idle_blink(Some(Duration::from_millis(900)));
    assert_eq!(
        presenter.present(ready, later, Motion::Full, 0.0).next_wake,
        Wake::At(later + Duration::from_millis(900))
    );
}

#[test]
fn listening_follows_what_it_hears_and_speaking_what_it_plays() {
    use crate::voice::level::VoiceLevel;

    let (heard, spoken) = (VoiceLevel::default(), VoiceLevel::default());
    heard.hear_for_tests(&[i16::MIN; 960]);
    // Ten of 250 samples at half scale: a mean square of 0.01, so -20 dBFS.
    let mut quieter = [0; 250];
    quieter[..10].fill(16_384);
    spoken.hear_for_tests(&quieter);
    assert_eq!(
        voice_level(Mood::Listening, &heard, &spoken).to_bits(),
        1.0f32.to_bits(),
        "listening"
    );
    let speaking = voice_level(Mood::Speaking, &heard, &spoken);
    assert!((speaking - 0.75).abs() <= 1e-6, "{speaking}");
    for mood in [Mood::Ready, Mood::Thinking, Mood::Working, Mood::Offline] {
        assert_eq!(
            voice_level(mood, &heard, &spoken).to_bits(),
            0.0f32.to_bits(),
            "{mood:?}"
        );
    }
}
