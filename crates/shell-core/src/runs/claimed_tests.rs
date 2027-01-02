//! A turn sent under input custody, which holds its words: `Runs` keeps only its number, thread and
//! run.

use kumochi_protocol::message::{
    Action, AudioSession, DataToBrain, DataToShell, ErrorKey, Incarnation, Phase, RunId, RunOrigin,
    ThreadId, UserError, WorkingTask,
};

use super::{Claimed, Refused, Runs, Target};
use crate::custody::{Audience, End, Heard};

const MAIN: ThreadId = ThreadId(1);
const CLOUD: Audience = Audience::Any;

fn connected() -> Runs {
    let mut runs = Runs::default();
    runs.met(Incarnation(1));
    runs.connected(1);
    runs.settings(MAIN);
    runs.apply_scenes(&[]).expect("valid");
    runs
}

fn claimed(runs: &mut Runs, text: &str) -> u32 {
    runs.submit_claimed(
        text,
        AudioSession::QueuedRequired,
        Claimed::Plain,
        &CLOUD,
        |_| Ok(()),
    )
    .expect("sent")
}

/// Sending a replacement stops nothing: a refusal of another turn or thread settles nothing, and its
/// own settles it and leaves the working task running.
#[test]
fn a_refused_replacement_leaves_the_working_task_running() {
    let mut runs = connected();
    let working = WorkingTask {
        thread: ThreadId(8),
        run: RunId(2),
    };
    runs.apply_state(working.run, working.thread, Phase::Thinking, None);
    let target = Some(ThreadId(3));
    assert!(runs.select_thread(target));
    let offer = runs
        .offer_task_replacement("stop it")
        .expect("admitted")
        .expect("a task works");
    let mut frame = None;
    let sent = runs.submit_claimed(
        "stop it",
        AudioSession::QueuedRequired,
        Claimed::Replacing(offer),
        &CLOUD,
        |sent| {
            frame = Some(sent);
            Ok(())
        },
    );
    assert_eq!(sent, Ok(1));
    assert_eq!(
        frame,
        Some(DataToBrain::ReplaceTask {
            turn: 1,
            target,
            working,
            text: "stop it".into(),
        })
    );
    for (turn, thread, owed) in [
        (1, Some(ThreadId(2)), true),
        (2, target, true),
        (1, target, false),
        (1, target, false),
    ] {
        runs.refused(turn, thread, None);
        assert_eq!(runs.turn_owed(), owed, "turn {turn} to {thread:?}");
        assert_eq!(runs.stoppable(), Some(working.run));
    }
}

#[test]
fn queued_turns_map_to_their_own_runs() {
    let mut runs = connected();
    let turns = [claimed(&mut runs, "a"), claimed(&mut runs, "bb")];
    for (run, turn) in (1..).map(RunId).zip(turns) {
        let typed = Some(RunOrigin::Typed { turn });
        runs.apply_state(run, MAIN, Phase::Thinking, typed);
        assert_eq!(
            runs.live.map(|live| (live.run, live.typed)),
            Some((run, Some((turn, runs.revision()))))
        );
        assert_eq!(runs.turn_owed(), turn != turns[1], "only its own");
    }
}

/// A turn belongs to the thread it was typed to, so a run of another thread never takes it, even
/// with no new selection.
#[test]
fn a_run_of_another_thread_never_takes_a_turn() {
    // Typed while Kumo was thread 1; new settings moved Kumo to 3 before the run was named.
    let mut runs = connected();
    let turn = claimed(&mut runs, "for one");
    runs.settings(ThreadId(3));
    let typed = Some(RunOrigin::Typed { turn });
    runs.apply_state(RunId(1), ThreadId(3), Phase::Thinking, typed);
    let owed: Vec<_> = (runs.submitted.iter())
        .map(|sent| (sent.turn, sent.thread))
        .collect();
    assert_eq!(owed, [(turn, Some(MAIN))]);
    assert!(!runs.focus(RunId(1), ThreadId(9)));
}

#[test]
fn debug_prints_lengths_never_typed_or_answer_text() {
    const MARKER: &str = "kumochi-sentinel-7f3a";
    let redacted = |debug: &str| {
        let bytes = format!("{:?}", MARKER.as_bytes());
        assert!(!debug.contains(MARKER), "{debug}");
        assert!(!debug.contains(bytes.trim_matches(['[', ']'])), "{debug}");
    };
    let mut runs = connected();
    let turn = claimed(&mut runs, MARKER);
    let delta = MARKER.into();
    let run = RunId(1);
    runs.apply_data(DataToShell::AssistantText { run, delta }, 10);
    let pending = format!("{runs:?}");
    redacted(&pending);
    assert!(pending.contains("held: 1"), "{pending}");

    let typed = Some(RunOrigin::Typed { turn });
    runs.apply_state(run, MAIN, Phase::Thinking, typed);
    let shown = runs.shown().expect("the answer shows");
    assert_eq!(shown.text, MARKER);
    let debug = format!("{shown:?}");
    redacted(&debug);
    let length = format!("text_len: {}", MARKER.len());
    assert!(debug.contains(&length), "{debug}");
    redacted(&format!("{runs:?}"));
}

/// Words for the model on this computer go as its own, naming the cloud model the person sent them
/// on to, and a confirmed replacement still names the task it stops. Mutations: send them as any
/// turn's; or leave the named model out.
#[test]
fn words_for_the_model_on_this_computer_say_so() {
    let luna = kumochi_protocol::message::ScreenRecipient {
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
        slug: kumochi_protocol::message::ModelSlug::new("luna").expect("a slug"),
    };
    for (replaces, sent_on) in [
        (false, None),
        (true, None),
        (false, Some(luna.clone())),
        (true, Some(luna)),
    ] {
        let audience = sent_on.clone().map_or(Audience::Local, Audience::SentOn);
        let mut runs = connected();
        let working = WorkingTask {
            thread: ThreadId(8),
            run: RunId(2),
        };
        let mut claim = Claimed::Plain;
        if replaces {
            runs.apply_state(working.run, working.thread, Phase::Thinking, None);
            assert!(runs.select_thread(Some(ThreadId(3))));
            let offer = runs.offer_task_replacement("mine").expect("admitted");
            claim = Claimed::Replacing(offer.expect("a task works"));
        }
        let mut frame = None;
        let sent = runs.submit_claimed(
            "mine",
            AudioSession::QueuedRequired,
            claim,
            &audience,
            |sent| {
                frame = Some(sent);
                Ok(())
            },
        );
        assert_eq!(sent, Ok(1));
        assert_eq!(
            frame,
            Some(DataToBrain::LocalText {
                turn: 1,
                thread: Some(if replaces { ThreadId(3) } else { MAIN }),
                working: replaces.then_some(working),
                sent_on,
                text: "mine".into(),
            })
        );
    }
}

/// A repeat goes with the cloud model the person sent its words on to, and with no other name: a
/// plain one leaves the brain to refuse words that are the local model's. Mutation: send a repeat
/// as it is, whoever its words may go to.
#[test]
fn a_repeat_names_the_cloud_model_its_words_were_sent_on_to() {
    let luna = kumochi_protocol::message::ScreenRecipient {
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
        slug: kumochi_protocol::message::ModelSlug::new("luna").expect("a slug"),
    };
    let (event, how) = (
        kumochi_protocol::message::EventId(4),
        kumochi_protocol::message::RepeatHow::TryAgain,
    );
    let (turn, thread, working) = (1, MAIN, None);
    let plain = DataToBrain::Repeat {
        turn,
        thread,
        event,
        how,
        working,
    };
    let named = DataToBrain::RepeatSentOn {
        turn,
        thread,
        event,
        how,
        working,
        sent_on: luna.clone(),
    };
    for (audience, expected) in [
        (Audience::Any, plain.clone()),
        (Audience::Local, plain),
        (Audience::SentOn(luna), named),
    ] {
        let mut runs = connected();
        assert!(runs.ask_repeat(event, how));
        let mut frame = None;
        let claim = Claimed::Repeat {
            offered: Some(how),
            confirmed: None,
        };
        let audio = AudioSession::QueuedRequired;
        let sent = runs.submit_claimed("", audio, claim, &audience, |sent| {
            frame = Some(sent);
            Ok(())
        });
        assert_eq!((sent, frame), (Ok(1), Some(expected)));
    }
}

#[test]
fn a_refused_claimed_send_uses_no_turn() {
    let mut runs = connected();
    assert_eq!(
        runs.submit_claimed(
            "new",
            AudioSession::QueuedRequired,
            Claimed::Plain,
            &CLOUD,
            |_| { Err(crate::link::SendDenied::Offline) }
        ),
        Err(Refused::Offline)
    );
    assert!(!runs.turn_owed());
    assert_eq!(claimed(&mut runs, "again"), 1);
}

#[test]
fn custody_hears_a_failure_alone_as_no_word_on_where_the_words_are() {
    let retry =
        UserError::new(ErrorKey::AccountOffline, Vec::new(), vec![Action::Retry]).expect("bounded");
    let ended = |error: Option<UserError>, phase| {
        Runs::default().heard(1, RunId(5), MAIN, phase, error.as_ref(), None)
    };
    let end = |end| {
        Some(Heard::Ended {
            pair: 1,
            run: RunId(5),
            thread: MAIN,
            end,
        })
    };
    for key in [
        ErrorKey::ConfigUnreadable,
        ErrorKey::LocalOff,
        ErrorKey::SignInNeeded,
        ErrorKey::LocalMoved,
    ] {
        let heard = ended(Some(key.into()), Phase::Failed);
        assert_eq!(heard, end(End::Other), "{key:?}");
    }
    assert_eq!(ended(Some(retry), Phase::Failed), end(End::Other));
    assert_eq!(ended(None, Phase::Interrupted), end(End::Other));
    assert_eq!(ended(None, Phase::Done), end(End::Done));
    assert_eq!(
        ended(None, Phase::Thinking),
        None,
        "an untyped run names no claim"
    );
    assert_eq!(
        Runs::default().heard(
            1,
            RunId(5),
            MAIN,
            Phase::Thinking,
            None,
            Some(RunOrigin::Typed { turn: 3 })
        ),
        Some(Heard::Named {
            pair: 1,
            turn: 3,
            run: RunId(5),
            thread: MAIN,
        })
    );
}

/// Once the brain says it never kept a run's turn, that run's failure brings the words home whatever
/// its error; the same failure of any other run is a kept turn's. Mutations: read the error alone;
/// take the brain's word for another run, or past a lost pair.
#[test]
fn a_turn_the_brain_never_kept_comes_home_whatever_the_error() {
    let mut runs = Runs::default();
    runs.turn_unkept(RunId(5));
    let end = |runs: &Runs, run, key: Option<ErrorKey>| {
        let error = key.map(UserError::from);
        match runs.heard(1, RunId(run), MAIN, Phase::Failed, error.as_ref(), None) {
            Some(Heard::Ended { end, .. }) => end,
            other => panic!("a failure ends the run: {other:?}"),
        }
    };
    for (key, unkept) in [
        (None, End::Unkept),
        (Some(ErrorKey::ModelUnavailable), End::Unkept),
        (Some(ErrorKey::ScreenUnavailable), End::Unkept),
        (Some(ErrorKey::LocalModelGone), End::Unkept),
        (Some(ErrorKey::LocalOff), End::Unkept),
        (Some(ErrorKey::LocalMoved), End::UnkeptLocal),
    ] {
        assert_eq!(end(&runs, 5, key), unkept, "{key:?}");
        assert_eq!(end(&runs, 6, key), End::Other, "{key:?}: another run");
    }
    runs.disconnected();
    assert_eq!(end(&runs, 5, None), End::Other, "the next pair's run 5");
}

/// A task the brain said it kept a turn of stays the target, whatever error its run then fails with and
/// for the next brain; one it said nothing of goes back to New, or to Kumo with a new brain. Mutations:
/// go by the error alone; take the word for another run.
#[test]
fn a_new_target_stays_the_task_whose_turn_the_brain_kept() {
    let task = ThreadId(9);
    for kept in [Some(RunId(1)), Some(RunId(2)), None] {
        let own = kept == Some(RunId(1));
        let sent = || {
            let mut runs = connected();
            assert!(runs.select_thread(None));
            let turn = claimed(&mut runs, "words");
            let typed = Some(RunOrigin::Typed { turn });
            runs.apply_state(RunId(1), task, Phase::Thinking, typed);
            if let Some(run) = kept {
                runs.turn_kept(run);
            }
            runs
        };
        let mut runs = sent();
        let off = Some(ErrorKey::LocalOff.into());
        runs.apply_run_state(RunId(1), task, Phase::Failed, off, None);
        let failed = if own { Target::Task(task) } else { Target::New };
        assert_eq!(runs.target(), failed, "{kept:?}");
        let mut runs = sent();
        runs.disconnected();
        runs.met(Incarnation(2));
        let lost = if own {
            Target::Task(task)
        } else {
            Target::Kumo
        };
        assert_eq!(runs.target(), lost, "{kept:?}");
    }
}
