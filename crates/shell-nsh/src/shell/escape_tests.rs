//! Kumo's speech through the pump: the lease it reads, the facts and Esc ask that follow it, and
//! Esc's stop of a live run or an ended run's tail. Shell-core's tests own the press's decision;
//! the message box's tests (`compose_tests`) show the press's route around an open question.

use crate::platform::shell::Pick;
use kumochi_protocol::message::{
    ControlToBrain, DataToShell, DockPosition, Phase, RunId, SegmentId, ThreadId,
};
use kumochi_shell_core::escape::{Escape, SpeechEscapeOwner};
use kumochi_shell_core::speaker::{Command, Frontier};

use super::hold_tests::{
    ANSWER, G1, G2, answer, collected, gesture_cancels, key, keys_up, keys_up_of, leave_for_task,
    listening, placed_ready, released_on, sent, thinking_in_chat, warm,
};
use super::*;
use kumochi_protocol::message::{HoldFailure, HoldStatus};
use kumochi_shell_core::platform::microphone::MicError;

const OUTSIDE: SpeechEscapeOwner = SpeechEscapeOwner::Outside;
const LONG: Duration = Duration::from_secs(5);

/// A placed shell on pair 1, its controls recorded, with nothing owed yet.
fn spoken() -> (Shell, Receiver<ControlToBrain>) {
    let (link, heard) = recording();
    let (mut shell, _) = placed(link, Instant::now());
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    shell.owed.clear();
    (shell, heard)
}

/// The output presents `run` on pair 1 until `until`, or nothing.
pub(in crate::platform::shell) fn speak(shell: &Shell, lease: Option<(u64, Instant)>) {
    shell.link.output().speech_for_tests(|speech| {
        speech.lease = lease.map(|(run, until)| (1, RunId(run), until));
    });
}

/// The speaker stops of the lease's run so far, each true for a local one.
pub(in crate::platform::shell) fn speaker_stops(shell: &Shell) -> Vec<(RunId, bool)> {
    shell
        .link
        .output()
        .speech_for_tests(|speech| std::mem::take(&mut speech.stops))
}

/// One output change's turn, as `playback_wakes` ticks the pump.
pub(super) fn tick(shell: &mut Shell, now: Instant) {
    assert!(shell.native(NativeEvent::Tick, now).is_none());
}

fn run_state(run: u64, phase: Phase) -> LinkEvent {
    LinkEvent::RunState {
        generation: 1,
        run: RunId(run),
        thread: ThreadId(1),
        phase,
        error: None,
        origin: None,
    }
}

/// Plain Esc's held press, from `owner`.
pub(super) fn press(shell: &mut Shell, owner: SpeechEscapeOwner) {
    let effect = KeyEffect::Escape(owner);
    assert!(
        shell
            .native(NativeEvent::Keys { stamp: 1, effect }, Instant::now())
            .is_none()
    );
}

/// The plain Esc asks the next settle owes.
fn escape_asks(shell: &mut Shell) -> Vec<EscapeAsk> {
    shell.escape_settle();
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Escape(want)) => Some(want),
            _ => None,
        })
        .collect()
}

/// Kumo's last told voice and what follows it.
type Heard = Option<(Voice, Option<(Instant, Voice)>)>;

/// Kumo's last told voice and what follows it, and the pump wakes owed.
fn voice(shell: &mut Shell) -> (Heard, Vec<Instant>) {
    let (facts, wakes) = told(shell);
    let last = facts.last().map(|told| {
        (
            told.facts.voice,
            told.then.map(|(at, then)| (at, then.voice)),
        )
    });
    (last, wakes)
}

/// Mutations: drop `voice = Speaking`; tell the lease's end as `then`.
#[test]
fn a_playing_run_shows_speaking_until_its_lease_ends() {
    let (mut shell, _heard) = spoken();
    let now = Instant::now();
    let until = now + LONG;
    speak(&shell, Some((5, until)));
    tick(&mut shell, now);
    assert_eq!(
        voice(&mut shell),
        (Some((Voice::Speaking, None)), vec![until]),
        "Speaking with no end told, since the speaker moves it; the pump wakes at it"
    );
    speak(&shell, None);
    tick(&mut shell, until);
    assert_eq!(
        voice(&mut shell),
        (Some((Voice::On, None)), vec![]),
        "the wake reads the lease gone and tells Kumo quiet"
    );
}

/// Mutation: owe a wake on every turn that reads a lease.
#[test]
fn a_lease_that_grows_owes_one_wake_until_that_wake_comes() {
    let (mut shell, _heard) = spoken();
    let now = Instant::now();
    let (first, later) = (now + LONG, now + LONG + Duration::from_secs(1));
    speak(&shell, Some((5, first)));
    tick(&mut shell, now);
    assert_eq!(
        voice(&mut shell),
        (Some((Voice::Speaking, None)), vec![first])
    );
    speak(&shell, Some((5, later)));
    tick(&mut shell, now + Duration::from_millis(1));
    assert_eq!(
        voice(&mut shell),
        (None, vec![]),
        "the wake owed already reads the newer end"
    );
    tick(&mut shell, first);
    assert_eq!(
        voice(&mut shell),
        (None, vec![later]),
        "still Speaking, and the turn at that wake owes the next"
    );
}

/// Mutation: leave `escape_wanted` drawing-only.
#[test]
fn plain_escape_is_asked_while_kumo_speaks_and_given_back_after() {
    let (mut shell, _heard) = spoken();
    assert_eq!(escape_asks(&mut shell), [], "nothing to hold yet");
    speak(&shell, Some((5, Instant::now() + LONG)));
    tick(&mut shell, Instant::now());
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    speak(&shell, None);
    tick(&mut shell, Instant::now());
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Release]);
}

#[test]
fn esc_on_a_live_run_fences_it_stops_its_speaker_and_kumo_is_ready_once_it_is_quiet() {
    let (mut shell, heard) = spoken();
    let _ = shell.apply(run_state(5, Phase::Answering));
    speak(&shell, Some((5, Instant::now() + LONG)));
    tick(&mut shell, Instant::now());
    shell.owed.clear();
    press(&mut shell, OUTSIDE);
    assert!(
        matches!(
            controls(&heard).as_slice(),
            [ControlToBrain::Stop { run: RunId(5), .. }]
        ),
        "the brain is told"
    );
    assert_eq!(
        speaker_stops(&shell),
        [(RunId(5), false)],
        "its speaker stop follows the brain's, which ends the lease"
    );
    let now = Instant::now();
    tick(&mut shell, now);
    let (facts, _) = told(&mut shell);
    assert_eq!(
        facts
            .last()
            .map(|told| (told.facts.voice, told.facts.mood(now))),
        Some((Voice::On, Mood::Ready)),
        "the speaker's quiet turn tells Ready"
    );
}

/// Mutation: let Kumo's stop come before what is expanded.
#[test]
fn esc_closes_what_is_expanded_first_and_stops_kumo_on_the_next_press() {
    let (mut shell, heard) = spoken();
    let _ = shell.apply(run_state(5, Phase::Answering));
    speak(&shell, Some((5, Instant::now() + LONG)));
    tick(&mut shell, Instant::now());
    shell.chat.expand(Some(1));
    let before = shell.chat.version();
    press(&mut shell, SpeechEscapeOwner::Panel);
    assert_eq!(shell.chat.expanded(), None);
    assert_ne!(shell.chat.version(), before, "the view hears of it");
    assert!(controls(&heard).is_empty() && speaker_stops(&shell).is_empty());
    press(&mut shell, SpeechEscapeOwner::Panel);
    assert!(matches!(
        controls(&heard).as_slice(),
        [ControlToBrain::Stop { run: RunId(5), .. }]
    ));
}

/// The view closes what is expanded a moment after its visit ends or a message is sent, and an Esc
/// between the two may be meant for Kumo. Mutations: ask only whether something is expanded; leave
/// out the visit; leave out the sends.
#[test]
fn esc_stops_kumo_once_what_was_expanded_is_on_its_way_out() {
    use crate::platform::shell::chat::{Chat, Input};
    let ends: [fn(&Chat); 2] = [
        |chat| chat.fixture_input(&Input::Leave),
        |chat| chat.fixture_sent(ThreadId(1)),
    ];
    for (n, ends) in ends.into_iter().enumerate() {
        let (mut shell, heard) = spoken();
        let _ = shell.apply(run_state(5, Phase::Answering));
        speak(&shell, Some((5, Instant::now() + LONG)));
        tick(&mut shell, Instant::now());
        shell
            .chat
            .fixture_update(|threads, _| threads.show_for(Some(ThreadId(1))));
        shell.chat.fixture_input(&Input::Enter);
        shell.chat.expand(Some(1));
        assert!(shell.chat.expanded_takes_escape(), "end {n}");
        ends(&shell.chat);
        press(&mut shell, SpeechEscapeOwner::Panel);
        assert!(
            matches!(
                controls(&heard).as_slice(),
                [ControlToBrain::Stop { run: RunId(5), .. }]
            ),
            "end {n}"
        );
    }
}

/// Mutations: tell the brain about a tail; stop a tail as a live run.
#[test]
fn esc_on_an_ended_runs_tail_stops_only_its_speaker() {
    let (mut shell, heard) = spoken();
    let _ = shell.apply(run_state(5, Phase::Answering));
    let _ = shell.apply(run_state(5, Phase::Done));
    speak(&shell, Some((5, Instant::now() + LONG)));
    tick(&mut shell, Instant::now());
    press(&mut shell, OUTSIDE);
    assert_eq!(controls(&heard), [], "the brain is told nothing");
    assert_eq!(speaker_stops(&shell), [(RunId(5), true)]);
}

/// Mutations: no doubling; keep an ended lease while busy.
#[test]
fn a_busy_read_keeps_a_live_lease_and_retries_after_a_doubling_wait() {
    let (mut shell, _heard) = spoken();
    let now = Instant::now();
    let until = now + LONG;
    speak(&shell, Some((5, until)));
    tick(&mut shell, now);
    drop(told(&mut shell));
    let busy = |shell: &mut Shell, at: Instant| {
        shell
            .link
            .output()
            .speech_for_tests(|speech| speech.busy = true);
        tick(shell, at);
        (voice(shell), shell.speech.lease)
    };
    let lease = Some((1, RunId(5), until));
    let first = now + Duration::from_millis(1);
    let retry = first + Duration::from_millis(10);
    assert_eq!(
        busy(&mut shell, first),
        ((None, vec![retry]), lease),
        "the lease stays, so Kumo is told nothing new"
    );
    assert_eq!(
        busy(&mut shell, retry),
        ((None, vec![retry + Duration::from_millis(20)]), lease),
        "the retry's turn owes the next, twice as far"
    );
    assert_eq!(
        busy(&mut shell, until),
        (
            (
                Some((Voice::On, None)),
                vec![until + Duration::from_millis(40)]
            ),
            None
        ),
        "a busy read at the lease's end keeps nothing, so Kumo is quiet"
    );
}

/// The peek's state line, as the newest copy the pump owes shows it.
fn state_line(shell: &mut Shell) -> Option<String> {
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::PeekCopy(copy)) => Some(copy.first),
            _ => None,
        })
        .next_back()
}

/// Mutation: show the hint whenever Kumo speaks, held or not.
#[test]
fn the_peek_says_esc_stops_while_kumo_speaks_with_plain_esc_held_and_not_once_it_is_refused() {
    let (mut shell, _heard) = spoken();
    speak(&shell, Some((5, Instant::now() + LONG)));
    tick(&mut shell, Instant::now());
    assert_eq!(
        state_line(&mut shell).as_deref(),
        Some("Speaking · Esc to stop")
    );
    press_refused(&mut shell);
    assert_eq!(
        state_line(&mut shell).as_deref(),
        Some("Speaking"),
        "the peek's own Stop control covers a refused Esc"
    );
}

/// Mutation: show the hint whenever Kumo speaks, held or not.
#[test]
fn the_peek_shows_no_esc_hint_while_kumo_speaks_and_plain_esc_failed() {
    let (mut shell, _heard) = spoken();
    shell.plain_escape.failed = true;
    speak(&shell, Some((5, Instant::now() + LONG)));
    tick(&mut shell, Instant::now());
    assert_eq!(state_line(&mut shell).as_deref(), Some("Speaking"));
}

fn press_refused(shell: &mut Shell) {
    let effect = KeyEffect::EscapeRefused(true);
    shell.native(NativeEvent::Keys { stamp: 1, effect }, Instant::now());
}

/// A spoken reply of two sentences, run 7 on pair 1, as the pump sees it: its text and segments
/// received, Kumo's speech lease live until `until`, and the speaker scripted, so its stops are
/// read from `speaker` and its frontier is moved by hand.
///
/// What it can't cover: the queued speaker and its device. Their fixtures are Windows- and
/// debug-only, so the lease is the output owner's test lease and the frontier is set by the test;
/// the speaker's quiet receipt, real audio and a hold cutting speech (OSC-1495) aren't exercised.
struct Reply {
    shell: Shell,
    heard: Receiver<ControlToBrain>,
    speaker: std::sync::mpsc::Receiver<Command>,
    until: Instant,
}

const FIRST: usize = 5;
const WHOLE: usize = 9;

fn reply() -> Reply {
    let (link, heard) = recording();
    let (mut shell, _) = placed(link.clone(), Instant::now());
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let (speaker, _tail) = link.output().scripted(1);
    let run = RunId(7);
    let data = |message| LinkEvent::Data {
        generation: 1,
        message,
        bytes: 8,
    };
    for event in [
        run_state(7, Phase::Answering),
        data(DataToShell::ReplySpeech { run, spoken: true }),
        data(DataToShell::AssistantText {
            run,
            delta: "One. Two.".into(),
        }),
        data(DataToShell::ReplySegment {
            run,
            segment: SegmentId(0),
            text_end: 5,
        }),
        data(DataToShell::ReplySegment {
            run,
            segment: SegmentId(1),
            text_end: 9,
        }),
    ] {
        let _ = shell.apply(event);
    }
    let until = Instant::now() + LONG;
    speak(&shell, Some((7, until)));
    tick(&mut shell, Instant::now());
    shell.chat_settle(Instant::now());
    drop(controls(&heard));
    Reply {
        shell,
        heard,
        speaker,
        until,
    }
}

/// What the pump owed since the last look: Kumo's last told voice, the plain Esc asks, and the
/// peek's state line.
fn settled(shell: &mut Shell) -> (Option<Voice>, Vec<EscapeAsk>, Option<String>) {
    shell.escape_settle();
    let (mut voice, mut asks, mut line) = (None, Vec::new(), None);
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Next(Next::Kumo(told)) => voice = Some(told.facts.voice),
            Owed::Next(Next::Escape(ask)) => asks.push(ask),
            Owed::Next(Next::PeekCopy(copy)) => line = Some(copy.first),
            _ => {}
        }
    }
    (voice, asks, line)
}

/// How much of the reply the chat shows now.
fn revealed(shell: &mut Shell) -> Option<usize> {
    shell.chat_settle(Instant::now());
    shell
        .chat
        .read(|_, _, shown| shown.map(|shown| shown.pacing.revealed()))
}

/// The speaker has started `segment` and finished the one before it.
fn started(shell: &mut Shell, segment: u32) {
    let level = Frontier {
        run: RunId(7),
        started: Some(SegmentId(segment)),
        finished: segment.checked_sub(1).map(SegmentId),
        silent: false,
        heard: false,
        unspoken: [0; kumochi_shell_core::speaker::SEGMENT_WORDS],
    };
    shell.chat.runs_mut().frontier(level, Instant::now());
}

/// Mutations: show the text unpaced; ignore the speaker's frontier; drop `voice = Speaking`; keep
/// plain Esc held once the lease is gone; tell the brain or the speaker anything while no one
/// stops.
#[test]
fn a_spoken_reply_shows_as_its_speech_reaches_it_and_ends_quiet_with_nothing_stopped() {
    let Reply {
        mut shell,
        heard,
        speaker,
        until,
    } = reply();
    assert_eq!(
        settled(&mut shell),
        (
            Some(Voice::Speaking),
            vec![EscapeAsk::Hold],
            Some("Speaking · Esc to stop".to_owned())
        )
    );
    assert_eq!(
        revealed(&mut shell),
        Some(0),
        "the text waits for its speech"
    );
    started(&mut shell, 0);
    assert_eq!(
        revealed(&mut shell),
        Some(FIRST),
        "the first sentence is reached"
    );
    started(&mut shell, 1);
    assert_eq!(revealed(&mut shell), Some(WHOLE), "and then the second");
    let _ = shell.apply(run_state(7, Phase::Done));
    speak(&shell, None);
    tick(&mut shell, until);
    assert_eq!(
        settled(&mut shell),
        (
            Some(Voice::On),
            vec![EscapeAsk::Release],
            Some("Ready".to_owned())
        ),
        "the lease gone, Kumo is quiet and plain Esc is given back"
    );
    assert_eq!(controls(&heard), []);
    assert!(speaker.try_recv().is_err(), "nothing was stopped");
}

/// Mutations: leave the speaker's stop unqueued once the brain took the stop; send no stop to the
/// brain; leave the text paced after a stop; leave plain Esc held after the speech ends.
#[test]
fn esc_on_a_spoken_reply_stops_the_brain_then_the_speaker_and_shows_the_whole_reply() {
    let Reply {
        mut shell,
        heard,
        speaker,
        ..
    } = reply();
    started(&mut shell, 0);
    assert_eq!(revealed(&mut shell), Some(FIRST));
    press(&mut shell, OUTSIDE);
    assert_eq!(
        controls(&heard),
        [ControlToBrain::Stop {
            run: RunId(7),
            revealed: Vec::new()
        }]
    );
    assert_eq!(speaker.try_recv(), Ok(Command::Stop(RunId(7))));
    assert!(speaker.try_recv().is_err(), "the speaker is stopped once");
    tick(&mut shell, Instant::now());
    assert_eq!(
        settled(&mut shell),
        (Some(Voice::On), vec![], Some("Ready".to_owned())),
        "Kumo is quiet once the stopped speech is gone"
    );
    assert_eq!(
        shell.plain_escape.ask,
        EscapeAsk::Release,
        "and plain Esc is given back"
    );
    assert_eq!(
        revealed(&mut shell),
        Some(WHOLE),
        "a stopped speech opens the whole reply"
    );
    press(&mut shell, OUTSIDE);
    assert_eq!(controls(&heard), [], "a second press stops nothing more");
    assert!(speaker.try_recv().is_err());
}

/// With plain Esc refused the peek offers its own Stop, which cuts a spoken reply as Esc does.
/// Mutations: ignore the peek's pick; stop the speaker without the brain.
#[test]
fn the_peeks_stop_cuts_a_spoken_reply_as_esc_does_when_plain_esc_is_refused() {
    let Reply {
        mut shell,
        heard,
        speaker,
        ..
    } = reply();
    started(&mut shell, 0);
    press_refused(&mut shell);
    assert_eq!(
        settled(&mut shell).2.as_deref(),
        Some("Speaking"),
        "the peek's own Stop covers the refused Esc"
    );
    shell.native(
        NativeEvent::Picked(Pick::Escape(Escape::Stop, 1)),
        Instant::now(),
    );
    assert_eq!(
        controls(&heard),
        [ControlToBrain::Stop {
            run: RunId(7),
            revealed: Vec::new()
        }]
    );
    assert_eq!(speaker.try_recv(), Ok(Command::Stop(RunId(7))));
    assert_eq!(revealed(&mut shell), Some(WHOLE));
}

#[test]
fn the_peek_accepts_speech_only_stop_before_lease_expiry() {
    let (mut shell, heard) = spoken();
    press_refused(&mut shell);
    let until = Instant::now();
    let before = until
        .checked_sub(Duration::from_millis(1))
        .expect("one millisecond before the lease ends");
    speak(&shell, Some((5, until)));
    shell.speech.lease = Some((1, RunId(5), until));

    shell.native(NativeEvent::Picked(Pick::Escape(Escape::Stop, 1)), before);
    assert_eq!(speaker_stops(&shell), [(RunId(5), true)]);
    assert_eq!(controls(&heard), []);
}

/// A shell ready for holds whose system gives it plain Esc.
fn holdable(now: Instant) -> (Shell, Receiver<ControlToBrain>) {
    let (mut shell, heard) = placed_ready(now);
    shell.plain_escape.failed = false;
    (shell, heard)
}

/// A named way to move a shell on.
type Case = (&'static str, fn(&mut Shell));

/// The brain says `status` of hold 1.
fn told_of_hold(shell: &mut Shell, status: HoldStatus) {
    shell.apply(LinkEvent::VoiceHold {
        generation: 1,
        gesture: G1,
        status,
    });
}

/// Esc belongs to other apps while the talk keys are down, to Kumochi from letting go until the
/// question ends, and to them again at every end. The system is asked once for each change, however
/// many events come between. Mutations: leave the waiting question out of `escape_wanted`; hold Esc
/// from recognition; ask on every settle.
#[test]
fn esc_is_held_from_letting_go_until_the_question_ends_and_asked_for_once() {
    let ends: [Case; 10] = [
        ("answer begun", |shell| answer(shell, Phase::Answering)),
        ("run failed", |shell| answer(shell, Phase::Failed)),
        ("run stopped", |shell| answer(shell, Phase::Interrupted)),
        ("refused", |shell| {
            told_of_hold(shell, HoldStatus::Failed(HoldFailure::Busy));
        }),
        ("not understood", |shell| {
            told_of_hold(shell, HoldStatus::Failed(HoldFailure::DecodeFailed));
        }),
        ("empty", |shell| told_of_hold(shell, HoldStatus::Empty)),
        ("cancelled", |shell| {
            told_of_hold(shell, HoldStatus::Cancelled);
        }),
        ("connection lost", |shell| {
            shell.apply(LinkEvent::State(LinkState::Reconnecting));
        }),
        ("conversation left", |shell| {
            leave_for_task(shell, Instant::now());
        }),
        ("quit", |shell| shell.hold_quit()),
    ];
    for (end, ends) in ends {
        let now = Instant::now();
        let (mut shell, _heard) = holdable(now);
        let join = listening(&mut shell, G1, now);
        assert_eq!(escape_asks(&mut shell), [], "{end}: its keys are down");
        keys_up(&mut shell, now);
        assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold], "{end}: let go");
        collected(&mut shell, join, now);
        for _ in 0..3 {
            tick(&mut shell, now);
            assert_eq!(escape_asks(&mut shell), [], "{end}: it still waits");
        }
        ends(&mut shell);
        assert_eq!(escape_asks(&mut shell), [EscapeAsk::Release], "{end}");
        tick(&mut shell, now);
        assert_eq!(escape_asks(&mut shell), [], "{end}: once");
    }
}

/// An Esc from another app ends a question let go, as its microphone closes, as it waits for a run
/// and as that run thinks, and gives Esc back in the same turn: the brain never answers here.
/// Mutations: give Esc back on the brain's word; leave a hold that still closes its microphone
/// waiting.
#[test]
fn an_outside_esc_ends_the_waiting_question_and_gives_esc_back_without_the_brain() {
    let stages: [Case; 3] = [
        ("closing", |shell| {
            let now = Instant::now();
            drop(listening(shell, G1, now));
            keys_up(shell, now);
        }),
        ("sent", sent),
        ("thinking", thinking_in_chat),
    ];
    for (stage, reach) in stages {
        let (mut shell, heard) = holdable(Instant::now());
        shell.link.set_recorded_generation(1);
        reach(&mut shell);
        assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold], "{stage}");
        drop(controls(&heard));
        press(&mut shell, OUTSIDE);
        assert_eq!(escape_asks(&mut shell), [EscapeAsk::Release], "{stage}");
        assert_eq!(gesture_cancels(&heard), [G1], "{stage}");
        assert_eq!(shell.chat.runs().stoppable(), None, "{stage}");
        press(&mut shell, OUTSIDE);
        assert_eq!(controls(&heard), [], "{stage}: a second press does nothing");
    }
}

/// A question asked while an earlier one waits takes its place. Esc is given back while the newer
/// one's keys are down, held again once they are up, and ends the newer one; then no question is
/// open and Esc stays with other apps. Mutation: hold Esc for any hold let go since the last end.
#[test]
fn a_newer_question_takes_the_waiting_ones_esc() {
    let now = Instant::now();
    let (mut shell, heard) = holdable(now);
    shell.link.set_recorded_generation(1);
    sent(&mut shell);
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    let session = shell.session.clone().expect("connected");
    let stopped = ControlToBrain::VoiceHoldStopped { gesture: G1 };
    assert!(shell.link.send_control(&session, stopped));
    shell.link.accept_recorded_microphone_stop(1, G1);
    let join = listening(&mut shell, G2, now);
    assert_eq!(gesture_cancels(&heard), [G1], "the newer one replaced it");
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Release]);
    keys_up_of(&mut shell, G2, now);
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    press(&mut shell, OUTSIDE);
    assert_eq!(gesture_cancels(&heard), [G2]);
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Release]);
    drop(join);
    tick(&mut shell, now);
    assert_eq!(escape_asks(&mut shell), []);
}

/// A newer hold that is refused leaves the earlier question open, so Kumochi keeps Esc for it and
/// asks nothing of the system. Mutation: give Esc back when any hold is refused.
#[test]
fn a_refused_newer_hold_leaves_esc_with_the_waiting_question() {
    let now = Instant::now();
    let (mut shell, heard) = holdable(now);
    shell.link.set_recorded_generation(1);
    sent(&mut shell);
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    let refused = HoldKey::Recognized {
        gesture: G2,
        released_at: std::sync::Arc::default(),
        generation: Err(MicError::Unavailable),
        qpc: 4,
        checked: None,
        cut: None,
        pointer: None,
    };
    warm(&mut shell, G2, now);
    key(&mut shell, refused, now);
    assert_eq!(escape_asks(&mut shell), [], "the first still waits");
    drop(controls(&heard));
    press(&mut shell, OUTSIDE);
    assert_eq!(gesture_cancels(&heard), [G1]);
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Release]);
}

/// An Esc pressed in another app as Kumo's speech ends leaves the answer it was reading to go on,
/// whether the pump has read the end of that speech or only its time has passed. The panel's own
/// Esc still stops it. Mutation: let another app's press through with nothing left to hold Esc for.
#[test]
fn an_outside_esc_as_the_speech_ends_leaves_the_answer_being_written() {
    for heard_end in [true, false] {
        let (mut shell, heard) = spoken();
        let _ = shell.apply(run_state(5, Phase::Answering));
        let until = Instant::now() + LONG;
        speak(&shell, Some((5, until)));
        tick(&mut shell, Instant::now());
        if heard_end {
            speak(&shell, None);
            tick(&mut shell, until);
        }
        shell.key_escape(OUTSIDE, until);
        assert_eq!(controls(&heard), [], "heard {heard_end}");
        assert_eq!(speaker_stops(&shell), [], "heard {heard_end}");
        assert_eq!(shell.chat.runs().stoppable(), Some(RunId(5)));
        shell.key_escape(SpeechEscapeOwner::Panel, until);
        assert!(
            matches!(
                controls(&heard).as_slice(),
                [ControlToBrain::Stop { run: RunId(5), .. }]
            ),
            "heard {heard_end}"
        );
    }
}

/// The same press as a question's answer begins, before it speaks. Mutation: as above.
#[test]
fn an_outside_esc_as_the_answer_begins_leaves_it_being_written() {
    let now = Instant::now();
    let (mut shell, heard) = released_on(holdable(now), now);
    answer(&mut shell, Phase::Thinking);
    answer(&mut shell, Phase::Answering);
    drop(controls(&heard));
    press(&mut shell, OUTSIDE);
    assert_eq!(controls(&heard), []);
    assert_eq!(shell.chat.runs().stoppable(), Some(ANSWER));
    press(&mut shell, SpeechEscapeOwner::Panel);
    assert!(matches!(
        controls(&heard).as_slice(),
        [ControlToBrain::Stop { run: ANSWER, .. }]
    ));
}

/// With plain Esc refused, Kumochi offers Stop for a question once its keys are up, and not while
/// they are down, when its own talk Esc ends it. The peek shows it in place of the warning that the
/// question stops a working task, which says Esc cancels. The pick ends the question. Mutations:
/// offer Stop for any pending hold; let the warning cover the Stop.
#[test]
fn a_refused_esc_offers_stop_once_the_question_is_let_go() {
    for warned in [false, true] {
        let now = Instant::now();
        let (mut shell, heard) = holdable(now);
        shell.link.set_recorded_generation(1);
        if warned {
            let _ = shell.apply(LinkEvent::RunState {
                generation: 1,
                run: RunId(1),
                thread: ThreadId(2),
                phase: Phase::Thinking,
                error: None,
                origin: None,
            });
        }
        let join = listening(&mut shell, G1, now);
        assert_eq!(shell.chat.hold_stops().is_some(), warned);
        press_refused(&mut shell);
        assert_eq!(shell.escape_control(now), None, "its keys are down");
        keys_up(&mut shell, now);
        collected(&mut shell, join, now);
        assert_eq!(shell.escape_control(now), Some((Escape::Stop, 1)));
        let shown = shell
            .owed
            .drain(..)
            .filter_map(|owed| match owed {
                Owed::Next(Next::PeekCopy(copy)) => Some((copy.second, copy.action)),
                _ => None,
            })
            .next_back();
        let stop = kumochi_shell_core::presence::geometry::peek::Action::Escape(Escape::Stop, 1);
        assert_eq!(
            shown,
            Some(("Stop".to_owned(), Some(stop))),
            "warned {warned}"
        );
        drop(controls(&heard));
        shell.native(NativeEvent::Picked(Pick::Escape(Escape::Stop, 1)), now);
        assert_eq!(gesture_cancels(&heard), [G1]);
        assert_eq!(shell.escape_control(now), None);
    }
}
