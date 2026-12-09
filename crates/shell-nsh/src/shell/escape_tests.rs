//! Kumo's speech through the pump: the lease it reads, the facts and Esc ask that follow it, and
//! Esc's stop of a live run or an ended run's tail. Shell-core's tests own the press's decision;
//! the message box's tests (`compose_tests`) show the press's route around an open question.

use kumochi_protocol::message::{ControlToBrain, Phase, RunId, ThreadId};
use kumochi_shell_core::escape::SpeechEscapeOwner;

use super::*;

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
pub(super) fn speak(shell: &Shell, lease: Option<(u64, Instant)>) {
    shell.link.output().speech_for_tests(|speech| {
        speech.lease = lease.map(|(run, until)| (1, RunId(run), until));
    });
}

/// The speaker stops of the lease's run so far, each true for a local one.
pub(super) fn speaker_stops(shell: &Shell) -> Vec<(RunId, bool)> {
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
