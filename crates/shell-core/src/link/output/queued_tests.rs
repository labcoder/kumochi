use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use kumochi_protocol::message::{
    AssistantName, DockPosition, GestureId, MaxFrameRate, OnboardingStep, RunId, RunOrigin,
    SceneId, SegmentId, SettingsView, StepRef, SttUnload, ThreadId,
};

use super::super::{Abort, Output, Retirement};
use super::{
    Active, Delivery, LOCAL_QUIET, NarratedReservation, OutputOwner, Queued, RECEIPT_QUEUED, Speech,
};
use crate::link::{
    Attendance, HANDSHAKE_TIMEOUT, SendDenied, Shared, narrated::Narrated, queued::MetadataFrame,
};
use crate::speaker::conductor::Assignment;

#[path = "voice_stop_tests.rs"]
mod voice_stop;

/// A registered, acknowledged Plain pair with Talk-back on and Show Screen off.
fn speaking(deadline: Instant) -> Queued {
    let (ack, _) = mpsc::sync_channel(1);
    let mut owner = Queued::new(
        deadline,
        ack,
        Arc::new(OnceLock::new()),
        (
            Arc::new(AtomicBool::new(false)),
            Arc::default(),
            Arc::default(),
        ),
        None,
    );
    owner.ack = None;
    owner.talk_back = Some(true);
    owner.show_screen = Some(false);
    owner
}

fn silent_owner() -> OutputOwner {
    let owner = OutputOwner::default();
    assert!(
        owner
            .begin_queued(
                7,
                Arc::new(|| {}),
                Instant::now() + Duration::from_secs(5),
                || false,
                |deadline| {
                    let mut pair = speaking(deadline);
                    pair.talk_back = Some(false);
                    pair
                },
            )
            .is_some()
    );
    owner
}

fn settings_modes() -> (SettingsView, SettingsView) {
    let off = SettingsView {
        assistant_name: AssistantName::new("Cloud").unwrap(),
        user_name: None,
        onboarded: true,
        main_thread: ThreadId(1),
        max_frame_rate: MaxFrameRate::AUTOMATIC,
        default_model: None,
        dock_position: DockPosition::TopCenter,
        show_in_taskbar: false,
        talk_back: false,
        stt_unload: SttUnload::Kept,
        hold_to_talk: true,
        onboarding_from: OnboardingStep::Welcome,
        screen_holds: true,
        show_screen: false,
        shortcut: kumochi_protocol::message::ShortcutView::Default,
        appearance: kumochi_protocol::message::AppearanceSettings::default(),
        microphone: None,
        warn_on_working_quit: true,
        help_instructions: None,
        spoken_language: kumochi_protocol::message::SpokenLanguage::English,
    };
    let on = SettingsView {
        talk_back: true,
        ..off.clone()
    };
    (off, on)
}

/// One preview at a time while Talk-back is off, and no turn until it retires.
fn off_mode_preview_excludes_turns(owner: &OutputOwner, session: u64) {
    use kumochi_protocol::message::{
        VoicePreviewAction::{Play, Stop},
        VoicePreviewState,
    };

    assert_eq!(owner.try_preview_ready(session), Ok(true));
    assert!(!owner.queued_preview(session + 1, 1, Play, || true));
    assert!(owner.queued_preview(session, 1, Play, || true));
    assert_eq!(
        owner.queued_turn(session, Some(1), || Ok(())),
        Err(SendDenied::Busy)
    );
    assert!(!owner.queued_preview(session, 2, Play, || true));
    assert!(!owner.queued_preview(session, 2, Stop, || true));
    assert!(owner.queued_preview(session, 1, Stop, || true));
    assert!(!owner.preview_finished(session, 1, VoicePreviewState::Finished));
    {
        let mut state = owner.lock();
        let (_, queued) = state
            .speech_queue(session)
            .expect("explicit preview can speak while off");
        let mut active = bound(LOCAL_QUIET);
        active.preview = true;
        active.delivery = None;
        queued.preview.as_mut().unwrap().run = Some(active.id);
        queued.active = Some(active);
    }
    assert!(!owner.preview_finished(session, 2, VoicePreviewState::Finished));
    assert!(owner.preview_finished(session, 1, VoicePreviewState::Finished));
    assert_eq!(owner.try_preview_ready(session), Ok(false));
    {
        let state = owner.lock();
        state
            .queued
            .as_ref()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .proof
            .fetch_or(RECEIPT_QUEUED, Ordering::Release);
    }
    assert!(
        owner.queued_turn(session, Some(1), || Ok(())) == Err(SendDenied::Busy),
        "quiet control alone cannot replace the preview before its data tail"
    );
    assert!(owner.end_queued_run(session, RunId(1)));
    assert_eq!(
        owner
            .lock()
            .queued
            .as_mut()
            .unwrap()
            .preview_completion
            .take(),
        Some((1, VoicePreviewState::Finished))
    );
    assert_eq!(owner.try_preview_ready(session), Ok(true));
    assert!(
        !owner.queued_preview(session, 1, Play, || true),
        "a completed request cannot reserve the pair again"
    );
    assert!(
        owner.queued_preview(session, 2, Play, || true),
        "a new request can reserve it"
    );
}

#[test]
fn voice_preview_works_with_talk_back_off_but_excludes_turns_until_it_is_retired() {
    off_mode_preview_excludes_turns(&silent_owner(), 7);
}

#[test]
fn a_conducted_pair_auditions_with_talk_back_off_too() {
    let (shared, _opened) = narrated_shared();
    shared
        .output
        .lock()
        .queued
        .as_mut()
        .expect("the pair")
        .talk_back = Some(false);
    off_mode_preview_excludes_turns(&shared.output, 1);
}

/// The preview is not complete until the worker's quiet receipt is queued, whatever ran before.
fn late_quiet_finishes_preview(shared: &Arc<Shared>, session: u64) {
    use super::offer_queued_report;
    use kumochi_protocol::message::{ControlToBrain, VoicePreviewAction::Play, VoicePreviewState};

    let owner = &shared.output;
    assert!(owner.queued_preview(session, 1, Play, || true));
    let proof = {
        let mut state = owner.lock();
        let (_, queued) = state.queue(session).unwrap();
        let mut active = bound(0);
        active.preview = true;
        active.delivery = None;
        queued.preview.as_mut().unwrap().run = Some(active.id);
        let proof = Arc::clone(&active.proof);
        queued.active = Some(active);
        proof
    };
    assert!(owner.end_queued_run(session, RunId(1)));
    assert!(owner.preview_finished(session, 1, VoicePreviewState::Finished));
    assert!(!owner.preview_finished(session, 1, VoicePreviewState::Finished));
    assert_eq!(
        owner.lock().queued.as_ref().unwrap().preview_completion,
        None
    );
    let (out, _messages) = async_channel::bounded(1);
    assert!(offer_queued_report(
        &Arc::downgrade(shared),
        &proof,
        session,
        RunId(1),
        &out,
        ControlToBrain::SpeechStopped {
            run: RunId(1),
            cursor: None,
        },
    ));
    let mut finished = None;
    owner.watch_preview_end(session, |notice| {
        assert_eq!(owner.try_preview_ready(session), Ok(true));
        finished = Some(notice);
        false
    });
    assert_eq!(
        finished,
        Some(super::PreviewNotice::Completed(
            1,
            VoicePreviewState::Finished
        ))
    );
}

#[test]
fn voice_preview_finishes_only_when_its_late_quiet_receipt_is_queued() {
    late_quiet_finishes_preview(
        &Arc::new(Shared {
            output: silent_owner(),
            ..Shared::default()
        }),
        7,
    );
}

#[test]
fn a_conducted_previews_late_quiet_receipt_finishes_it() {
    let (shared, _opened) = narrated_shared();
    late_quiet_finishes_preview(&shared, 1);
}

#[test]
fn voice_preview_reopens_when_the_previous_ordinary_run_queues_quiet() {
    use super::{CONTROL_ENDED, DATA_ENDED, offer_queued_report};
    use kumochi_protocol::message::ControlToBrain;

    let shared = Arc::new(Shared {
        output: silent_owner(),
        ..Shared::default()
    });
    let owner = &shared.output;
    let proof = {
        let mut state = owner.lock();
        let (_, queued) = state.queue(7).unwrap();
        queued.talk_back = Some(true);
        let active = bound(DATA_ENDED | CONTROL_ENDED);
        let proof = Arc::clone(&active.proof);
        queued.active = Some(active);
        proof
    };
    assert_eq!(owner.try_preview_ready(7), Ok(false));
    let (out, _messages) = async_channel::bounded(1);
    assert!(offer_queued_report(
        &Arc::downgrade(&shared),
        &proof,
        7,
        RunId(1),
        &out,
        ControlToBrain::SpeechStopped {
            run: RunId(1),
            cursor: None,
        },
    ));
    assert!(owner.lock().queued.as_ref().unwrap().preview_ready_notice);
    let mut received = None;
    owner.watch_preview_end(7, |notice| {
        assert_eq!(owner.try_preview_ready(7), Ok(true));
        received = Some(notice);
        false
    });
    assert_eq!(received, Some(super::PreviewNotice::Ready));
}

#[test]
fn voice_preview_failed_stop_fences_a_late_started_before_aborting_the_pair() {
    use super::BindingOrigin;
    use kumochi_protocol::message::VoicePreviewAction::{Play, Stop};

    let shared = Arc::new(Shared::default());
    let owner = &shared.output;
    let aborted = Arc::new(AtomicBool::new(false));
    let witness = Arc::clone(&aborted);
    let started = owner.begin_queued(
        7,
        Arc::new(move || witness.store(true, Ordering::Release)),
        Instant::now() + Duration::from_secs(2),
        || false,
        |deadline| {
            let mut pair = speaking(deadline);
            pair.talk_back = Some(false);
            pair
        },
    );
    assert!(started.is_some());
    assert!(owner.queued_preview(7, 1, Play, || true));
    assert!(!owner.queued_preview(7, 1, Stop, || false));
    assert!(
        aborted.load(Ordering::Acquire),
        "a refused Stop must fail the pair"
    );
    let (out, _) = async_channel::bounded(1);
    assert!(!owner.bind_queued(
        7,
        RunId(1),
        BindingOrigin::Preview(1),
        &out,
        |_| {},
        Arc::downgrade(&shared)
    ));
}

/// A preview whose exact data end never comes is ended by its own deadline, with no Ping.
fn local_deadline_aborts_preview(owner: &OutputOwner, session: u64, aborted: &AtomicBool) {
    use kumochi_protocol::message::{VoicePreviewAction::Play, VoicePreviewState};

    assert!(owner.queued_preview(session, 1, Play, || true));
    {
        let mut state = owner.lock();
        let (_, queued) = state.queue(session).unwrap();
        let mut active = bound(RECEIPT_QUEUED | LOCAL_QUIET);
        active.preview = true;
        active.delivery = None;
        active.run_end_by = Some(Instant::now() + Duration::from_millis(10));
        queued.preview.as_mut().unwrap().run = Some(active.id);
        queued.active = Some(active);
    }
    assert!(owner.preview_finished(session, 1, VoicePreviewState::Finished));
    owner.watch_preview_end(session, |_| panic!("no completion without the data tail"));
    assert!(aborted.load(Ordering::Acquire));
    assert_eq!(owner.try_preview_ready(session), Ok(false));
}

#[test]
fn voice_preview_local_deadline_aborts_an_idle_pair_without_data_end_or_ping() {
    let owner = OutputOwner::default();
    let aborted = Arc::new(AtomicBool::new(false));
    let witness = Arc::clone(&aborted);
    assert!(
        owner
            .begin_queued(
                7,
                Arc::new(move || witness.store(true, Ordering::Release)),
                Instant::now() + Duration::from_secs(2),
                || false,
                speaking,
            )
            .is_some()
    );
    local_deadline_aborts_preview(&owner, 7, &aborted);
}

#[test]
fn a_conducted_previews_local_deadline_still_ends_the_pair() {
    let aborted = Arc::new(AtomicBool::new(false));
    let witness = Arc::clone(&aborted);
    let (shared, _opened) = narrated_shared_aborting(Arc::new(move || {
        witness.store(true, Ordering::Release);
    }));
    local_deadline_aborts_preview(&shared.output, 1, &aborted);
}

#[test]
fn the_install_notice_neither_switches_modes_nor_answers_an_explicit_change() {
    let owner = silent_owner();
    let (off, on) = settings_modes();
    let (out, frames) = async_channel::bounded(1);
    assert!(!owner.defer_spoken_replies(6, &on));
    assert!(owner.defer_spoken_replies(7, &on));
    assert!(!owner.defer_spoken_replies(7, &on));
    assert!(!owner.queued_speaking(7));
    let inhibit = owner
        .acquire(GestureId(1))
        .expect("no spoken reply to stop");
    assert!(
        owner.queued_turn(7, Some(1), || Ok(())) == Ok(()),
        "the registered silent mode is unchanged"
    );
    owner.queued_refused(7, 1);
    assert_eq!(owner.retire(inhibit, Retirement::NoMic), Ok(()));
    assert_eq!(owner.switch_talk_back(7, false, || true), Ok(()));
    assert_eq!(owner.register_queued(7, &on, false, &out), Ok(()));
    assert!(
        owner.queued_turn(7, Some(2), || Ok(())) == Err(SendDenied::Busy),
        "still waiting for the Off answer"
    );
    assert_eq!(owner.register_queued(7, &off, true, &out), Ok(()));
    assert_eq!(owner.queued_turn(7, Some(2), || Ok(())), Ok(()));
    assert!(
        !owner.defer_spoken_replies(7, &on),
        "later Off can't be undone by replay"
    );
    assert_eq!(
        owner.register_queued(7, &on, false, &out),
        Err(Attendance::Lost)
    );
    assert!(frames.is_empty(), "registration was never offered again");
}

#[test]
fn an_explicit_on_racing_the_default_reconnects_only_if_written() {
    for written in [false, true] {
        let owner = silent_owner();
        let (_, on) = settings_modes();
        let (out, frames) = async_channel::bounded(1);
        assert_eq!(owner.switch_talk_back(7, true, || true), Ok(()));
        assert!(owner.defer_spoken_replies(7, &on));
        assert!(!owner.queued_speaking(7));
        if written {
            owner.refuse_talk_back(6);
        } else {
            owner.refuse_talk_back(7);
        }
        assert!(
            owner.queued_turn(7, Some(1), || Ok(())) == Err(SendDenied::Busy),
            "the setting still owes its own answer"
        );
        if written {
            assert_eq!(
                owner.register_queued(7, &on, true, &out),
                Err(Attendance::TalkBackChanged)
            );
        } else {
            assert_eq!(owner.register_queued(7, &on, true, &out), Ok(()));
            assert_eq!(owner.queued_turn(7, Some(1), || Ok(())), Ok(()));
        }
        assert!(frames.is_empty());
    }
}

#[test]
fn a_speaking_hold_needs_the_previous_runs_queued_receipt_not_its_local_quiet() {
    let mut owner = speaking(Instant::now() + Duration::from_secs(5));
    let proof = Arc::new(AtomicU8::new(LOCAL_QUIET));
    owner.active = Some(Active {
        id: RunId(1),
        preview: false,
        input: None,
        proof: Arc::clone(&proof),
        delivery: None,
        stop_accepted: false,
        run_end_by: None,
        speech: Speech::new(
            async_channel::bounded(1).0,
            crate::voice::level::VoiceLevel::default(),
        ),
    });
    assert!(!owner.hold_ready(), "local quiet alone admits no hold");
    proof.fetch_or(RECEIPT_QUEUED, Ordering::AcqRel);
    assert!(owner.hold_ready(), "the queued receipt does");
}

#[test]
fn a_typed_turn_cannot_reserve_a_speaking_pair_while_a_gesture_holds_the_inhibit() {
    let owner = OutputOwner::default();
    let opened = owner.begin_queued(
        1,
        Arc::new(|| {}),
        Instant::now() + Duration::from_secs(5),
        || false,
        speaking,
    );
    assert!(opened.is_some());
    let token = owner
        .acquire(GestureId(1))
        .expect("a quiet speaking pair lends the inhibit");
    assert!(
        owner.queued_turn(1, Some(1), || Ok(())) == Err(SendDenied::Busy),
        "refused under the inhibit"
    );
    assert_eq!(owner.retire(token, Retirement::NoMic), Ok(()));
    assert!(
        owner.queued_turn(1, Some(1), || Ok(())) == Ok(()),
        "free once it retired"
    );
}

/// An opened narrated speaking pair, session 1.
fn narrated() -> OutputOwner {
    let owner = OutputOwner::default();
    let opened = owner.begin_queued(
        1,
        Arc::new(|| {}),
        Instant::now() + Duration::from_secs(5),
        || false,
        |deadline| {
            let mut owner = speaking(deadline);
            owner.narrated = Some(Arc::new(Narrated::new()));
            owner
        },
    );
    assert!(opened.is_some());
    owner
}

/// Run 1 as control binds it on a narrated pair: no promise yet.
fn bound(proof: u8) -> Active {
    Active {
        id: RunId(1),
        preview: false,
        input: None,
        proof: Arc::new(AtomicU8::new(proof)),
        delivery: Some(Delivery::default()),
        stop_accepted: false,
        run_end_by: None,
        speech: Speech::new(
            async_channel::bounded(1).0,
            crate::voice::level::VoiceLevel::default(),
        ),
    }
}

#[test]
fn the_narration_gate_waits_for_input_and_room_and_only_an_enqueued_allow_admits_sound() {
    use super::super::Denied;
    use crate::speaker::conductor::Binding;
    use crate::speaker::queued::{Command, Packet, unattended};
    use kumochi_protocol::message::SpeechPcm;

    let owner = narrated();
    let Output::Queued(output) = owner.lock().output else {
        panic!("a queued pair");
    };
    let a = Assignment {
        session: 1,
        output,
        run: RunId(1),
        segment: SegmentId(0),
        step: StepRef {
            scene: SceneId(1),
            index: 0,
        },
    };
    let binding = Binding {
        assignment: a,
        nonce: 1,
    };
    owner.lock().queued.as_mut().expect("the pair").active = Some(bound(0));
    for frame in [MetadataFrame::Commit, MetadataFrame::Announcement] {
        assert!(matches!(
            owner.narrated_metadata(a, frame),
            Ok(NarratedReservation::Reserved)
        ));
    }
    assert_eq!(
        owner.narrated_gate(Command::Narrate(a), || true),
        Err(Denied::Opening),
        "a missing input is pending, not lost"
    );
    let (input, commands, _packets) = unattended();
    owner
        .lock()
        .queued
        .as_mut()
        .and_then(|q| q.active.as_mut())
        .expect("run 1")
        .input = Some(input);
    let mut queued = 0;
    let full = loop {
        match owner.narrated_gate(Command::Narrate(a), || true) {
            Ok(true) => queued += 1,
            refused => break refused,
        }
    };
    assert_eq!((queued, full), (16, Err(Denied::Busy)));
    let sound = || {
        Some(Packet::wire(
            SpeechPcm {
                run: RunId(1),
                segment: a.segment,
                output_generation: output,
                seq: 0,
                samples: vec![9; 480],
                last: None,
            },
            1,
            1_024,
        ))
    };
    let mut published = false;
    assert_eq!(
        owner.narrated_gate(Command::Allow(binding), || {
            published = true;
            true
        }),
        Err(Denied::Busy)
    );
    assert!(!published, "a full mailbox publishes no decision");
    assert_eq!(
        owner.queued_feed(1, RunId(1), output, a.segment, &mut sound()),
        Err(()),
        "sound for an announced step nothing allowed ends the pair"
    );
    commands.recv().expect("one queued command");
    assert_eq!(
        owner.narrated_gate(Command::Allow(binding), || {
            published = true;
            true
        }),
        Ok(true)
    );
    assert!(published);
    assert_eq!(
        owner.queued_feed(1, RunId(1), output, a.segment, &mut sound()),
        Ok(true)
    );
    drop(commands);
    assert_eq!(
        owner.narrated_gate(Command::Revoke(binding), || true),
        Err(Denied::Lost)
    );
}

#[test]
fn a_released_holds_early_promise_waits_for_control_to_bind_its_run() {
    let owner = narrated();
    let Output::Queued(output) = owner.lock().output else {
        panic!("a queued pair");
    };
    let assignment = Assignment {
        session: 1,
        output,
        run: RunId(1),
        segment: SegmentId(0),
        step: StepRef {
            scene: SceneId(1),
            index: 0,
        },
    };
    let promise = || owner.narrated_metadata(assignment, MetadataFrame::Commit);
    assert!(promise().is_err(), "nothing names the run");
    owner.hold_released.store(true, Ordering::Release);
    assert!(
        matches!(promise(), Ok(NarratedReservation::Waiting)),
        "a released hold's promise waits unaccepted"
    );
    owner.hold_released.store(false, Ordering::Release);
    owner.lock().queued.as_mut().expect("the pair").active = Some(bound(0));
    assert!(
        matches!(promise(), Ok(NarratedReservation::Reserved)),
        "accepted once control bound the run"
    );
}

#[test]
fn a_hold_after_esc_before_the_first_promise_waits_for_that_runs_run_end() {
    let owner = narrated();
    let mut state = owner.lock();
    let queued = state.queued.as_mut().expect("the pair");
    queued.active = Some(bound(LOCAL_QUIET | RECEIPT_QUEUED));
    assert!(queued.stop(RunId(1)), "Esc stops the run");
    drop(state);
    let hold = || owner.lock().queued_hold().is_some();
    let late = Instant::now() + HANDSHAKE_TIMEOUT;
    assert!(
        !hold(),
        "the stopped run's quiet receipt alone admits no hold"
    );
    assert!(!owner.run_end_overdue(1, Instant::now()));
    assert!(
        owner.run_end_overdue(1, late),
        "a missing RunEnd ends the pair"
    );
    assert!(owner.end_queued_run(1, RunId(1)));
    assert!(hold(), "the exact RunEnd admits the hold");
    assert!(!owner.run_end_overdue(1, late));
}

/// A narrated speaking pair on a real `Shared`, so bind can start its fake speaker.
fn narrated_shared() -> (
    Arc<Shared>,
    mpsc::Receiver<crate::speaker::queued::FixturePlayback>,
) {
    narrated_shared_aborting(Arc::new(|| {}))
}

fn narrated_shared_aborting(
    abort: Abort,
) -> (
    Arc<Shared>,
    mpsc::Receiver<crate::speaker::queued::FixturePlayback>,
) {
    let (device, opened) = mpsc::sync_channel(1);
    let shared = Arc::new(Shared {
        narrated: true,
        fake_playback: device.into(),
        ..Shared::default()
    });
    let pair = shared.output.begin_queued(
        1,
        abort,
        Instant::now() + Duration::from_secs(5),
        || false,
        |deadline| {
            let mut owner = speaking(deadline);
            owner.narrated = Some(Arc::new(Narrated::new()));
            owner
        },
    );
    assert!(pair.is_some());
    (shared, opened)
}

#[test]
fn a_conducted_pair_auditions_while_narration_is_idle() {
    use kumochi_protocol::message::VoicePreviewAction::Play;

    let (shared, _opened) = narrated_shared();
    let owner = &shared.output;
    assert_eq!(
        owner.try_preview_ready(1),
        Ok(true),
        "an idle conducted pair can play the sample"
    );
    assert!(owner.queued_preview(1, 1, Play, || true));
    assert_eq!(
        owner.try_preview_ready(1),
        Ok(false),
        "one audition at a time"
    );
}

#[test]
fn a_conducted_preview_waits_for_quiet_run_end_and_handoff() {
    use super::{CONTROL_ENDED, DATA_ENDED};

    let (shared, _opened) = narrated_shared();
    let owner = &shared.output;
    let settled = DATA_ENDED | CONTROL_ENDED | RECEIPT_QUEUED;
    for (proof, delivery, expected) in [
        (settled, Some(Delivery::default()), false),
        (DATA_ENDED | CONTROL_ENDED, None, false),
        (settled, None, true),
    ] {
        let mut state = owner.lock();
        let queued = state.queued.as_mut().expect("the pair");
        let mut active = bound(proof);
        active.delivery = delivery;
        queued.active = Some(active);
        drop(state);
        assert_eq!(
            owner.try_preview_ready(1),
            Ok(expected),
            "quiet, RunEnd and handoff are separate facts: proof {proof:#b}"
        );
    }
}

#[test]
fn a_conducted_preview_waits_for_the_promised_runs_handoff() {
    use super::{CONTROL_ENDED, DATA_ENDED};

    let (shared, _opened) = narrated_shared();
    let owner = &shared.output;
    let bridge = owner
        .lock()
        .queued
        .as_ref()
        .and_then(|queued| queued.narrated.clone())
        .expect("a conducted pair");
    let Output::Queued(output) = owner.lock().output else {
        panic!("a queued pair");
    };
    let assignment = Assignment {
        session: 1,
        output,
        run: RunId(1),
        segment: SegmentId(0),
        step: StepRef {
            scene: SceneId(1),
            index: 0,
        },
    };
    assert!(bridge.promised(assignment));
    {
        let mut state = owner.lock();
        let mut active = bound(DATA_ENDED | CONTROL_ENDED | RECEIPT_QUEUED);
        active.delivery = None;
        state.queued.as_mut().expect("the pair").active = Some(active);
    }
    assert_eq!(
        owner.try_preview_ready(1),
        Ok(false),
        "a promised run that hasn't handed off still owns narration"
    );
    bridge.stop(RunId(1));
    bridge.run_end(RunId(1));
    assert_eq!(
        owner.try_preview_ready(1),
        Ok(true),
        "its exact RunEnd hands off"
    );
}

/// A promised run 1 at its exact end on `owner`, its input retired and nothing left to deliver.
fn promised_end(owner: &OutputOwner) -> (Arc<Narrated>, Assignment) {
    use super::{CONTROL_ENDED, DATA_ENDED};

    let bridge = owner
        .lock()
        .queued
        .as_ref()
        .and_then(|queued| queued.narrated.clone())
        .expect("a conducted pair");
    let Output::Queued(output) = owner.lock().output else {
        panic!("a queued pair");
    };
    let assignment = Assignment {
        session: 1,
        output,
        run: RunId(1),
        segment: SegmentId(0),
        step: StepRef {
            scene: SceneId(1),
            index: 0,
        },
    };
    assert!(bridge.promised(assignment));
    {
        let mut state = owner.lock();
        let mut active = bound(DATA_ENDED | CONTROL_ENDED | RECEIPT_QUEUED);
        active.delivery = None;
        state.queued.as_mut().expect("the pair").active = Some(active);
    }
    (bridge, assignment)
}

/// Both arrival orders release the exact run, and the control thread's bind takes the preview
/// reservation. A ready snapshot is not a Ready event: Stop unparks the data reader only, so the
/// next probe or bind sees the release, not an automatic `VoicePreviewReady`.
#[test]
fn a_stop_and_the_exact_run_end_release_the_run_through_bind_in_either_order() {
    use super::BindingOrigin;
    use kumochi_protocol::message::VoicePreviewAction::Play;

    for stop_first in [true, false] {
        let (shared, _opened) = narrated_shared();
        let owner = &shared.output;
        let (bridge, _assignment) = promised_end(owner);
        if stop_first {
            bridge.stop(RunId(1));
        } else {
            bridge.run_end(RunId(1));
        }
        assert_eq!(
            owner.try_preview_ready(1),
            Ok(false),
            "neither the Stop nor the exact RunEnd releases it alone: stop_first={stop_first}"
        );
        if stop_first {
            bridge.run_end(RunId(1));
        } else {
            bridge.stop(RunId(1));
        }
        assert_eq!(
            owner.try_preview_ready(1),
            Ok(true),
            "the exact RunEnd and Stop release it in either order: stop_first={stop_first}"
        );
        assert!(owner.queued_preview(1, 1, Play, || true));
        let (out, _control) = async_channel::bounded(8);
        assert!(
            owner.bind_queued(
                1,
                RunId(2),
                BindingOrigin::Preview(1),
                &out,
                |_| {},
                Arc::downgrade(&shared)
            ),
            "the control-thread bind takes the preview reservation: stop_first={stop_first}"
        );
        let state = owner.lock();
        let active = state
            .queued
            .as_ref()
            .and_then(|queued| queued.active.as_ref())
            .expect("the bound preview");
        assert!(active.preview);
        assert_eq!(active.id, RunId(2));
    }
}

#[test]
fn a_released_runs_stop_does_not_release_its_successor() {
    for stop_first in [true, false] {
        let (shared, _opened) = narrated_shared();
        let owner = &shared.output;
        let (bridge, assignment) = promised_end(owner);
        if stop_first {
            bridge.stop(RunId(1));
            bridge.run_end(RunId(1));
        } else {
            bridge.run_end(RunId(1));
            bridge.stop(RunId(1));
        }
        assert_eq!(owner.try_preview_ready(1), Ok(true));
        let successor = Assignment {
            run: RunId(2),
            segment: SegmentId(1),
            step: StepRef {
                scene: SceneId(2),
                index: 0,
            },
            ..assignment
        };
        assert!(bridge.promised(successor));
        bridge.run_end(successor.run);
        assert_eq!(
            owner.try_preview_ready(1),
            Ok(false),
            "the first run's Stop does not release its successor: stop_first={stop_first}"
        );
    }
}

#[test]
fn a_conducted_preview_is_plain_and_returns_the_pair_to_narration() {
    use super::{BindingOrigin, offer_queued_report};
    use kumochi_protocol::message::{
        ControlToBrain,
        VoicePreviewAction::{Play, Stop},
        VoicePreviewState,
    };

    let (shared, _opened) = narrated_shared();
    let owner = &shared.output;
    let (out, _control) = async_channel::bounded(8);
    assert!(owner.queued_preview(1, 1, Play, || true));
    assert!(owner.bind_queued(
        1,
        RunId(1),
        BindingOrigin::Preview(1),
        &out,
        |_| {},
        Arc::downgrade(&shared)
    ));
    let proof = {
        let state = owner.lock();
        let queued = state.queued.as_ref().expect("the pair");
        let active = queued.active.as_ref().expect("the started preview");
        assert!(active.preview);
        assert!(
            active.delivery.is_none(),
            "a preview speaks plainly, never through the conductor"
        );
        Arc::clone(&active.proof)
    };
    assert!(
        !owner.can_reserve_hold(1),
        "a preview excludes holds while it sounds"
    );
    assert!(
        !owner.bind_queued(
            1,
            RunId(2),
            RunOrigin::Hold {
                gesture: GestureId(1)
            },
            &out,
            |_| {},
            Arc::downgrade(&shared)
        ),
        "a preview is exclusive"
    );
    assert!(owner.queued_preview(1, 1, Stop, || true));
    assert!(offer_queued_report(
        &Arc::downgrade(&shared),
        &proof,
        1,
        RunId(1),
        &out,
        ControlToBrain::SpeechStopped {
            run: RunId(1),
            cursor: None,
        },
    ));
    assert!(owner.end_queued_run(1, RunId(1)));
    assert!(owner.preview_finished(1, 1, VoicePreviewState::Finished));
    assert_eq!(
        owner
            .lock()
            .queued
            .as_mut()
            .expect("the pair")
            .preview_completion
            .take(),
        Some((1, VoicePreviewState::Finished))
    );
    assert_eq!(owner.try_preview_ready(1), Ok(true));
    assert!(owner.bind_queued(
        1,
        RunId(2),
        RunOrigin::Hold {
            gesture: GestureId(1)
        },
        &out,
        |_| {},
        Arc::downgrade(&shared)
    ));
    let state = owner.lock();
    let active = state
        .queued
        .as_ref()
        .and_then(|queued| queued.active.as_ref())
        .expect("the next narrated run");
    assert_eq!(active.id, RunId(2));
    assert!(!active.preview);
    assert!(
        active.delivery.is_some(),
        "narration resumes with its promise"
    );
}

/// What `act` returns on another thread while this one holds the bridge's state, or `None` if it
/// waits for it.
fn with_the_bridge_held<T: Send + 'static>(
    shared: &Arc<Shared>,
    act: impl FnOnce(&Arc<Shared>) -> T + Send + 'static,
) -> Option<T> {
    let bridge = shared
        .output
        .lock()
        .queued
        .as_ref()
        .and_then(|queued| queued.narrated.clone())
        .expect("a narrated pair");
    let _held = bridge.hold_state();
    let (sent, answer) = mpsc::channel();
    let shared = Arc::clone(shared);
    std::thread::spawn(move || sent.send(act(&shared)));
    answer.recv_timeout(Duration::from_secs(5)).ok()
}

fn binds_with_the_bridge_held(shared: &Arc<Shared>, origin: super::BindingOrigin) -> Option<bool> {
    with_the_bridge_held(shared, |shared| {
        let (out, _control) = async_channel::bounded(8);
        let weak = Arc::downgrade(shared);
        shared
            .output
            .bind_queued(1, RunId(1), origin, &out, |_| {}, weak)
    })
}

#[test]
fn a_hold_binds_through_brief_bridge_contention() {
    let (shared, _opened) = narrated_shared();
    let origin = RunOrigin::Hold {
        gesture: GestureId(1),
    };
    assert_eq!(
        binds_with_the_bridge_held(&shared, origin.into()),
        Some(true),
        "a busy bridge neither refuses nor delays the bind"
    );
}

/// A run bound with talk-back off says no sound is coming from the start, so no reader waits on its
/// speech. Mutation: bind it without silencing its speech.
#[test]
fn a_run_bound_with_talk_back_off_is_silent_from_the_start() {
    let owner = silent_owner();
    let (out, _control) = async_channel::bounded(8);
    let origin = RunOrigin::Hold {
        gesture: GestureId(1),
    };
    assert!(owner.bind_queued(7, RunId(1), origin, &out, |_| {}, std::sync::Weak::new()));
    let state = owner.lock();
    let speaking = state.queued.as_ref().expect("the pair").speaking.load();
    let (run, speech) = speaking.as_deref().expect("bound");
    assert_eq!((*run, speech.frontier(*run).silent), (RunId(1), true));
}

#[test]
fn a_typed_successor_keeps_the_stopped_runs_run_end_bound() {
    let (shared, _opened) = narrated_shared();
    let owner = &shared.output;
    let (out, _control) = async_channel::bounded(8);
    let mut state = owner.lock();
    let queued = state.queued.as_mut().expect("the pair");
    queued.active = Some(bound(LOCAL_QUIET | RECEIPT_QUEUED));
    assert!(queued.stop(RunId(1)), "Esc stops the run");
    drop(state);
    let late = Instant::now() + HANDSHAKE_TIMEOUT;
    assert!(
        owner.queued_turn(1, Some(1), || Ok(())) == Ok(()),
        "quiet admits a typed turn"
    );
    let typed = RunOrigin::Typed { turn: 1 };
    assert!(owner.bind_queued(1, RunId(2), typed, &out, |_| {}, Arc::downgrade(&shared)));
    assert!(!owner.run_end_overdue(1, Instant::now()));
    assert!(
        owner.run_end_overdue(1, late),
        "the stopped run's missing RunEnd still ends the pair"
    );
    assert!(owner.end_queued_run(1, RunId(1)));
    assert!(
        !owner.run_end_overdue(1, late),
        "its exact RunEnd clears the bound"
    );
}

#[test]
fn only_an_acknowledged_conducted_registration_to_speak_is_narrating() {
    for (narrated, talk_back, acknowledged, expected) in [
        (true, true, true, true),
        (true, true, false, false),
        (true, false, true, false),
        (false, true, true, false),
    ] {
        let owner = OutputOwner::default();
        assert!(
            owner
                .begin_queued(
                    7,
                    Arc::new(|| {}),
                    Instant::now() + Duration::from_secs(5),
                    || false,
                    |deadline| {
                        let mut pair = speaking(deadline);
                        pair.narrated = narrated.then(|| Arc::new(Narrated::new()));
                        pair.talk_back = Some(talk_back);
                        if !acknowledged {
                            pair.ack = Some(mpsc::sync_channel(1).0);
                        }
                        pair
                    },
                )
                .is_some()
        );
        assert_eq!(owner.try_queued_narrating(7), expected);
        assert!(
            !owner.try_queued_narrating(6),
            "another pair's registration"
        );
        let held = owner.state.lock().unwrap();
        assert!(!owner.try_queued_narrating(7), "a busy owner never waits");
        drop(held);
    }
}

#[test]
fn a_turn_lost_between_admission_and_enqueue_is_reported_as_gone() {
    let owner = silent_owner();
    assert_eq!(
        owner.queued_turn(7, Some(1), || Err(SendDenied::Offline)),
        Err(SendDenied::Offline),
        "the owner admitted the turn; the send's own denial is the answer"
    );
    assert_eq!(
        owner.queued_turn(7, Some(1), || Ok(())),
        Ok(()),
        "the lost send reserved nothing"
    );
}

#[test]
fn a_turn_after_the_owner_was_ended_is_reported_as_gone() {
    let owner = silent_owner();
    owner.end(7);
    assert_eq!(
        owner.queued_turn(7, Some(1), || Ok(())),
        Err(SendDenied::Offline),
        "the owner is gone even before the session is marked closed"
    );
}

#[test]
fn a_silent_turn_leaves_the_conducted_audition_window_open() {
    use super::BindingOrigin;
    use kumochi_protocol::message::VoicePreviewAction::Play;

    let (shared, _opened) = narrated_shared();
    let owner = &shared.output;
    let (out, _control) = async_channel::bounded(8);
    owner.lock().queued.as_mut().expect("the pair").talk_back = Some(false);
    let run = RunId(1);
    assert!(owner.bind_queued(
        1,
        run,
        RunOrigin::Hold {
            gesture: GestureId(1)
        },
        &out,
        |_| {},
        Arc::downgrade(&shared)
    ));
    assert!(owner.end_queued_run(1, run));
    assert_eq!(
        owner.try_preview_ready(1),
        Ok(false),
        "terminal control is still missing"
    );
    owner.queued_terminal(1, run);
    assert_eq!(
        owner.try_preview_ready(1),
        Ok(true),
        "both ends, with no quiet receipt owed by a silent run"
    );
    assert!(owner.queued_preview(1, 1, Play, || true));
    assert!(owner.bind_queued(
        1,
        RunId(2),
        BindingOrigin::Preview(1),
        &out,
        |_| {},
        Arc::downgrade(&shared)
    ));
}

#[test]
fn preview_admission_follows_the_handoff_even_with_the_bridge_held() {
    use kumochi_protocol::message::{ControlToBrain, VoicePreviewAction::Play};

    let (shared, _opened) = narrated_shared();
    let (bridge, _) = promised_end(&shared.output);
    let (out, control) = async_channel::bounded(1);
    let play = ControlToBrain::VoicePreview {
        request: 1,
        action: Play,
    };
    let message = play.clone();
    let press = move |shared: &Arc<Shared>| {
        let owner = &shared.output;
        let ready = owner.try_preview_ready(1);
        let sent = owner.queued_preview(1, 1, Play, || out.try_send(message).is_ok());
        (ready, sent)
    };
    assert_eq!(
        press.clone()(&shared),
        (Ok(false), false),
        "live narration keeps the pair"
    );
    bridge.run_end(RunId(1));
    assert_eq!(
        with_the_bridge_held(&shared, press.clone()),
        Some((Ok(false), false)),
        "the unreleased promise still owns narration"
    );
    assert_eq!(control.try_recv(), Err(async_channel::TryRecvError::Empty));

    bridge.stop(RunId(1));
    assert_eq!(
        with_the_bridge_held(&shared, press),
        Some((Ok(true), true)),
        "an idle conducted pair reserves the audition"
    );
    assert_eq!(control.try_recv(), Ok(play));
}

#[test]
fn a_preview_binds_through_brief_bridge_contention() {
    use super::BindingOrigin;
    use kumochi_protocol::message::VoicePreviewAction::Play;

    let (shared, _opened) = narrated_shared();
    assert!(shared.output.queued_preview(1, 1, Play, || true));
    assert_eq!(
        binds_with_the_bridge_held(&shared, BindingOrigin::Preview(1)),
        Some(true),
        "a busy bridge neither refuses nor delays the preview bind"
    );
}

/// A preview stopped before its `Started` still arms the absolute deadline at bind.
fn stopped_before_started_arms_deadline(shared: &Arc<Shared>, session: u64) {
    use super::BindingOrigin;
    use kumochi_protocol::message::VoicePreviewAction::{Play, Stop};

    let owner = &shared.output;
    assert!(owner.queued_preview(session, 1, Play, || true));
    assert!(owner.queued_preview(session, 1, Stop, || true));
    let (out, _control) = async_channel::bounded(8);
    assert!(owner.bind_queued(
        session,
        RunId(1),
        BindingOrigin::Preview(1),
        &out,
        |_| {},
        Arc::downgrade(shared)
    ));
    let state = owner.lock();
    let active = state
        .queued
        .as_ref()
        .and_then(|queued| queued.active.as_ref())
        .expect("the preview run");
    assert_eq!(active.id, RunId(1));
    assert!(
        active.run_end_by.is_some(),
        "a stopping preview arms its absolute deadline even when the stop came first"
    );
}

#[test]
fn a_preview_stopped_before_it_started_arms_its_deadline_on_a_plain_pair() {
    stopped_before_started_arms_deadline(
        &Arc::new(Shared {
            output: silent_owner(),
            ..Shared::default()
        }),
        7,
    );
}

#[test]
fn a_preview_stopped_before_it_started_arms_its_deadline_on_a_conducted_pair() {
    let (shared, _opened) = narrated_shared();
    stopped_before_started_arms_deadline(&shared, 1);
}

/// A stop of an active preview keeps its already armed deadline and wakes the parked watcher.
fn a_stop_wakes_a_parked_preview_watcher(shared: &Arc<Shared>, session: u64) {
    use super::Preview;

    let owner = &shared.output;
    let run = RunId(1);
    {
        let mut state = owner.lock();
        let (_, queued) = state.queue(session).expect("the pair");
        let mut active = bound(0);
        active.preview = true;
        active.delivery = None;
        queued.preview = Some(Preview {
            request: 1,
            run: Some(run),
            stopping: true,
            terminal: None,
        });
        queued.active = Some(active);
    }
    let (returned, watcher) = mpsc::channel();
    let watching = Arc::clone(shared);
    let parked = std::thread::spawn(move || {
        watching.output.watch_preview_end(session, |_| true);
        returned.send(()).expect("the test waits");
    });
    std::thread::sleep(Duration::from_millis(200));
    {
        let mut state = owner.lock();
        let active = state
            .queued
            .as_mut()
            .and_then(|queued| queued.active.as_mut())
            .expect("the preview run");
        active.run_end_by = Some(Instant::now() + Duration::from_millis(100));
    }
    let armed = owner
        .lock()
        .queued
        .as_ref()
        .and_then(|queued| queued.active.as_ref())
        .and_then(|active| active.run_end_by);
    assert!(owner.revoke_queued(session, run));
    assert_eq!(
        owner
            .lock()
            .queued
            .as_ref()
            .and_then(|queued| queued.active.as_ref())
            .and_then(|active| active.run_end_by),
        armed,
        "the stop keeps the absolute deadline instead of renewing it"
    );
    watcher
        .recv_timeout(Duration::from_secs(2))
        .expect("the stop wakes the parked watcher");
    parked.join().expect("the watcher returned");
    assert!(
        owner.lock().session.is_none(),
        "the deadline ended the pair"
    );
}

#[test]
fn a_stop_wakes_a_parked_preview_watcher_on_a_plain_pair() {
    a_stop_wakes_a_parked_preview_watcher(
        &Arc::new(Shared {
            output: silent_owner(),
            ..Shared::default()
        }),
        7,
    );
}

#[test]
fn a_stop_wakes_a_parked_preview_watcher_on_a_conducted_pair() {
    let (shared, _opened) = narrated_shared();
    a_stop_wakes_a_parked_preview_watcher(&shared, 1);
}
