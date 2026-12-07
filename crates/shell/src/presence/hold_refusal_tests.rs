//! The order a hold's refusals run in (`Presence::recognize_voice`), one row per refusal in code
//! order: what the hold reads, what reached the brain and in which order, whether the panels were
//! dismissed, and what of the talk Esc and the pending hold each refusal leaves. Which refusal
//! answers first, and whether it tells the brain the hold stopped, are what these rows pin.

use std::sync::Arc;
use std::sync::mpsc::Receiver;

use gpui_kit::{Entity, TestAppContext};
use kumochi_protocol::message::{
    ControlToBrain, GestureId, PartState, Phase, RunId, ThreadId, VoiceView,
};
use kumochi_shell_core::speaker::{Command, Snapshot, Tail};

use super::Presence;
use super::voice::Stamp;
use super::voice_wiring_tests::{gate, hold, ready};
use crate::input::TalkHeld;
use crate::input::hold::Intent;
use crate::link::{Batch, LinkEvent};
use crate::platform::microphone::MicError;
use crate::strings::Text;

/// The run whose speech is playing when a hold's keys go down.
const RUN: u64 = 7;

/// A control written to the brain, by kind and the gesture or run it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent {
    KeyDown(u32),
    Stop(u64),
    Stopped(u32),
    Cancel(u32),
    Recognized(u32),
}

fn sent(controls: &async_channel::Receiver<ControlToBrain>) -> Vec<Sent> {
    std::iter::from_fn(|| controls.try_recv().ok())
        .map(|message| match message {
            ControlToBrain::KeyDown { gesture, .. } => Sent::KeyDown(gesture.0),
            ControlToBrain::Stop { run, .. } => Sent::Stop(run.0),
            ControlToBrain::VoiceHoldStopped { gesture } => Sent::Stopped(gesture.0),
            ControlToBrain::GestureCancel { gesture } => Sent::Cancel(gesture.0),
            ControlToBrain::VoiceHoldRecognized { gesture, .. } => Sent::Recognized(gesture.0),
            other => panic!("unexpected control {other:?}"),
        })
        .collect()
}

/// Each refusal of `recognize_voice`, in the order the code tries them.
#[derive(Clone, Copy, Debug)]
enum Refusal {
    /// The recognition brought no microphone generation.
    Unarmed,
    /// The gesture holds no capture inhibit.
    NoInhibit,
    /// A task on another thread is working.
    TaskReplacement,
    /// Held back: speech input isn't ready.
    SpeechNotReady,
    /// Held back: an earlier hold's stop is still owed.
    StopOwed,
    NoSession,
    /// The typing panel can't be hidden.
    DismissFails,
    /// The fence on the spoken run can't be sent.
    FenceFails,
    /// Admission refused: the talk Esc can't be leased.
    EscapeRefused,
    /// Admission refused while a run speaks: the fence still goes first.
    EscapeRefusedWhileSpeaking,
}

/// What one refusal left.
#[derive(Debug, PartialEq)]
struct Left {
    notice: Option<Text>,
    sent: Vec<Sent>,
    /// The typing panel, open before the recognition, was hidden.
    dismissed: bool,
    escape_held: bool,
    pending: bool,
}

fn run_state(owner: &Entity<Presence>, run: u64, thread: u64, cx: &mut TestAppContext) {
    owner.update(cx, |owner, cx| {
        owner
            .link_events(
                Batch::Plain(vec![LinkEvent::RunState {
                    generation: 1,
                    origin: None,
                    run: RunId(run),
                    thread: ThreadId(thread),
                    phase: Phase::Answering,
                    error: None,
                }]),
                cx,
            )
            .expect("run state batch");
    });
}

/// `RUN` answers on the hold's thread and its speech is playing.
fn speak(owner: &Entity<Presence>, cx: &mut TestAppContext) -> (Receiver<Command>, Arc<Tail>) {
    run_state(owner, RUN, 1, cx);
    owner.update(cx, |owner, _| {
        assert_eq!(owner.runs.stoppable(), Some(RunId(RUN)));
        let (commands, tail) = owner.link.output().scripted(1);
        tail.publish(&Snapshot {
            exposed: 480,
            played: 0,
            flight: 0,
            quiet: 0,
            flags: 0,
            spoken: RUN,
        });
        (commands, tail)
    })
}

fn refuse(refusal: Refusal, cx: &mut TestAppContext) -> Left {
    let (owner, _data, controls) = ready(cx);
    let _speaker = matches!(
        refusal,
        Refusal::FenceFails | Refusal::EscapeRefusedWhileSpeaking
    )
    .then(|| speak(&owner, cx));
    if matches!(refusal, Refusal::TaskReplacement) {
        run_state(&owner, 9, 2, cx);
    }
    let gesture = GestureId(1);
    owner.update(cx, |owner, cx| {
        owner.text.as_mut().expect("typing panel").typing.open();
        if !matches!(refusal, Refusal::NoInhibit) {
            gate(owner, 1, cx);
        }
        if matches!(
            refusal,
            Refusal::EscapeRefused | Refusal::EscapeRefusedWhileSpeaking
        ) {
            owner.native.refuse_talk_escape_for_test();
        }
        let token = owner
            .link
            .microphone_gate()
            .arm(gesture)
            .expect("fresh hold");
        owner.link.track_input(gesture);
        let stamp = Stamp {
            target: (owner.runs.thread(), owner.runs.revision()),
            session: 1,
            choice: owner.link.choice_revision(),
        };
        owner.voice_intent(
            Intent::Warm(gesture),
            stamp,
            0,
            None,
            TalkHeld::default(),
            cx,
        );
        match refusal {
            Refusal::SpeechNotReady => owner.settings.update(cx, |settings, _| {
                assert!(settings.receive_voice(
                    Some(1),
                    1,
                    VoiceView {
                        speech_input: PartState::NotInstalled,
                        spoken_replies: PartState::Ready,
                    },
                ));
            }),
            Refusal::StopOwed => {
                // An earlier hold was recognized, and the brain hasn't answered its stop.
                let session = owner.session.clone().expect("session");
                let earlier = ControlToBrain::VoiceHoldRecognized {
                    gesture: GestureId(9),
                    thread: Some(ThreadId(1)),
                    selection: 1,
                };
                assert!(owner.link.send_control(&session, earlier));
                assert!(owner.link.voice_stop_pending());
            }
            Refusal::NoSession => owner.session = None,
            Refusal::DismissFails => {
                let window = owner.text.as_ref().expect("typing panel").window;
                window
                    .update(cx, |_, window, _| window.remove_window())
                    .expect("the typing panel's window");
            }
            Refusal::FenceFails => {
                assert_eq!(sent(&controls), [Sent::KeyDown(1)]);
                controls.close();
            }
            _ => {}
        }
        let generation = if matches!(refusal, Refusal::Unarmed) {
            Err(MicError::Stale)
        } else {
            Ok(token)
        };
        owner.voice_intent(
            Intent::Recognized {
                gesture,
                generation,
            },
            stamp,
            0,
            None,
            TalkHeld::default(),
            cx,
        );
    });
    cx.run_until_parked();
    owner.read_with(cx, |owner, _| Left {
        notice: owner.voice.state.status,
        sent: sent(&controls),
        dismissed: !owner.text.as_ref().expect("typing panel").typing.visible,
        escape_held: owner.talk_escape.held(),
        pending: owner.voice.state.pending.is_some(),
    })
}

#[gpui::test]
fn each_refusal_answers_in_code_order_and_says_whether_the_hold_stopped(cx: &mut TestAppContext) {
    use Refusal::*;
    use Sent::{KeyDown, Recognized, Stop, Stopped};
    // Refusals before the session is read discard the generation with no session, so the brain
    // hears nothing; from the held-back check on, a refusal with a session tells it the hold
    // stopped. The panels are dismissed before admission, so every refusal after it finds the
    // typing panel hidden, and the fence on a spoken run goes before admission's refusal.
    let rows: [(Refusal, Text, &[Sent], bool); 10] = [
        (Unarmed, Text::TurnBusy, &[KeyDown(1)], false),
        (NoInhibit, Text::TurnBusy, &[KeyDown(1)], false),
        (
            TaskReplacement,
            Text::AnotherTaskWorking,
            &[KeyDown(1)],
            false,
        ),
        (
            SpeechNotReady,
            Text::VoiceNotInstalled,
            &[KeyDown(1), Stopped(1)],
            false,
        ),
        (
            StopOwed,
            Text::TurnBusy,
            &[KeyDown(1), Recognized(9), Stopped(1)],
            false,
        ),
        (NoSession, Text::HoldFailed, &[KeyDown(1)], false),
        (
            DismissFails,
            Text::HoldFailed,
            &[KeyDown(1), Stopped(1)],
            false,
        ),
        (FenceFails, Text::HoldFailed, &[], true),
        (
            EscapeRefused,
            Text::HoldFailed,
            &[KeyDown(1), Stopped(1)],
            true,
        ),
        (
            EscapeRefusedWhileSpeaking,
            Text::HoldFailed,
            &[KeyDown(1), Stop(RUN), Stopped(1)],
            true,
        ),
    ];
    for (refusal, notice, sent, dismissed) in rows {
        let expected = Left {
            notice: Some(notice),
            sent: sent.to_vec(),
            dismissed,
            escape_held: false,
            pending: false,
        };
        assert_eq!(refuse(refusal, cx), expected, "{refusal:?}");
    }
}

#[gpui::test]
fn a_recognition_that_replaces_a_finished_microphone_s_hold_ends_it_and_starts_its_own(
    cx: &mut TestAppContext,
) {
    use Sent::{Cancel, KeyDown, Recognized, Stopped};
    let (owner, _data, controls) = ready(cx);
    let (first, _) = hold(&owner, 1, cx);
    assert_eq!(sent(&controls), [Recognized(1)]);
    // Its microphone is done and the brain has its stop, as after its release: only then can
    // the next gesture arm and be admitted.
    first.discard_unstarted().expect("an unstarted generation");
    owner.update(cx, |owner, _| {
        let session = owner.session.clone().expect("session");
        let stopped = ControlToBrain::VoiceHoldStopped {
            gesture: GestureId(1),
        };
        assert!(owner.link.send_control(&session, stopped));
        owner.link.accept_recorded_microphone_stop(1, GestureId(1));
        assert!(!owner.link.voice_stop_pending());
    });
    assert_eq!(sent(&controls), [Stopped(1)]);
    owner.update(cx, |owner, cx| {
        let gesture = GestureId(2);
        gate(owner, 2, cx);
        let token = owner
            .link
            .microphone_gate()
            .arm(gesture)
            .expect("fresh hold");
        owner.link.track_input(gesture);
        let stamp = Stamp {
            target: (owner.runs.thread(), owner.runs.revision()),
            session: 1,
            choice: owner.link.choice_revision(),
        };
        owner.voice_intent(
            Intent::Warm(gesture),
            stamp,
            0,
            None,
            TalkHeld::default(),
            cx,
        );
        owner.voice_intent(
            Intent::Recognized {
                gesture,
                generation: Ok(token),
            },
            stamp,
            0,
            None,
            TalkHeld::default(),
            cx,
        );
    });
    cx.run_until_parked();
    owner.read_with(cx, |owner, _| {
        assert_eq!(owner.voice.state.status, Some(Text::HoldPreparing));
        let pending = owner.voice.state.pending.as_ref().expect("the new hold");
        assert_eq!(pending.token().gesture(), GestureId(2));
        assert!(owner.talk_escape.held());
    });
    // The replaced hold's generation retired already, so its discard tells the brain again
    // (`voice::discard`), through its gate's dispatcher, after the new recognition.
    assert_eq!(
        sent(&controls),
        [KeyDown(2), Cancel(1), Recognized(2), Stopped(1)]
    );
}
