//! A hold's reply that nothing speaks, from the key-up to the peek's close.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{ControlToBrain, DataToShell, Phase, RunId, ThreadId};
use kumochi_shell_core::link::{LinkEvent, LinkState};
use kumochi_shell_core::presence::geometry::peek::Visibility;
use kumochi_shell_core::presence::wanted::PeekEvent;
use kumochi_shell_core::voice::owner::Step;

use super::super::hold::tests::{
    ANSWER, G1, answer, answer_on, leave_for_task, placed_ready, released, released_on, tell,
};
use super::super::{Announcement, NativeEvent, Next, Owed, PeekCopy, Shell, TypingEvent};

type Heard = async_channel::Receiver<ControlToBrain>;

const LONG: &str = "**Sentinel** draft: the last thing you changed was the pricing table, and two \
                    of its rows are still guesses. The rest matches the sheet.";
const LONG_SAID: &str = "Sentinel draft: the last thing you changed was the pricing table, and two \
                         of its rows are still guesses. The rest matches the sheet.";
const MORE: &str = "Click for the rest in Chat";

/// What the pump asked for: the peek's visibility, its last copy and what a screen reader hears.
#[derive(Default)]
struct Asked {
    peek: Vec<Option<Visibility>>,
    copy: Option<PeekCopy>,
    said: Vec<Announcement>,
    escape: usize,
}

impl Asked {
    fn lines(&self) -> Option<(&str, &str, bool)> {
        (self.copy.as_ref()).map(|copy| (&*copy.first, &*copy.second, copy.reply))
    }

    fn said(&self) -> Vec<&str> {
        self.said.iter().map(Announcement::text).collect()
    }
}

fn at(shell: &mut Shell, now: Instant) -> Asked {
    shell.native(NativeEvent::Tick, now);
    let mut asked = Asked::default();
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Next(Next::Present(want)) => asked.peek.push(want.peek),
            Owed::Next(Next::PeekCopy(copy)) => asked.copy = Some(copy),
            Owed::Next(Next::Announce(said)) => asked.said.push(said),
            Owed::Next(Next::Escape(_)) => asked.escape += 1,
            _ => {}
        }
    }
    asked
}

fn text(shell: &mut Shell, delta: &str) {
    let delta = delta.into();
    tell(shell, DataToShell::AssistantText { run: ANSWER, delta });
}

fn end(shell: &mut Shell) {
    answer(shell, Phase::Done);
    tell(shell, DataToShell::RunEnd { run: ANSWER });
}

fn answering(now: Instant) -> (Shell, Heard) {
    let (mut shell, heard) = released(now);
    answer(&mut shell, Phase::Answering);
    assert_eq!(at(&mut shell, now).peek, [], "the answer keeps the turn");
    (shell, heard)
}

/// The peek closes `seconds` after `from`, and not a moment sooner.
#[track_caller]
fn closes_after(shell: &mut Shell, from: [Instant; 2], seconds: u64) -> Asked {
    let time = Duration::from_secs(seconds);
    let almost = from[0] + time.saturating_sub(Duration::from_millis(1));
    assert_eq!(at(shell, almost).peek, [], "still open");
    let asked = at(shell, from[1] + time);
    assert_eq!(asked.peek, [Some(Visibility::Rest)]);
    asked
}

/// A short reply shows as it comes, waits for its end, is said once and closes after its reading
/// time, and plain Esc stays with the app the user is in. Mutations: drop the turn at the first
/// text, as before; start the time at the first text; hold Esc for the card.
#[test]
fn a_short_reply_shows_until_it_has_been_read() {
    let now = Instant::now();
    let (mut shell, _heard) = answering(now);
    text(&mut shell, "Yes, ");
    let first = at(&mut shell, now);
    assert_eq!(first.lines(), Some(("Yes,", "", true)));
    text(&mut shell, "at **six**.");
    let rest = at(&mut shell, now + Duration::from_secs(60));
    assert_eq!(rest.lines(), Some(("Yes, at six.", "", true)));
    assert_eq!((rest.peek, rest.said.len()), (vec![], 0), "it isn't over");
    answer(&mut shell, Phase::Done);
    assert_eq!(
        at(&mut shell, now).said(),
        [""; 0],
        "its text may still come"
    );
    let before = Instant::now();
    tell(&mut shell, DataToShell::RunEnd { run: ANSWER });
    let after = Instant::now();
    let done = at(&mut shell, after);
    assert_eq!(done.said(), ["Yes, at six."]);
    let closed = closes_after(&mut shell, [before, after], 6);
    assert_eq!(closed.said(), [""; 0], "said once");
    assert_eq!(first.escape + done.escape + closed.escape, 0);
    let later = at(&mut shell, after + Duration::from_secs(7));
    assert_ne!(later.lines().map(|(.., reply)| reply), Some(true));
}

/// A reply past the card closes 12 seconds after the card is full, though it's still being
/// written; once it's complete a screen reader hears all of it, with the card closed. Mutations:
/// wait for the end of a cut reply; announce the excerpt; drop the announcement with the card.
#[test]
fn a_long_reply_closes_without_its_end_and_is_said_whole() {
    let now = Instant::now();
    let (mut shell, _heard) = answering(now);
    let (some, rest) = LONG.split_at(110);
    let before = Instant::now();
    text(&mut shell, some);
    let after = Instant::now();
    let full = at(&mut shell, after);
    let (first, second, reply) = full.lines().expect("the card changed");
    assert_eq!(
        (first, second, reply),
        (
            "Sentinel draft: the last thing you changed was the pricing table, and two of its…",
            MORE,
            true
        )
    );
    let closed = closes_after(&mut shell, [before, after], 12);
    assert_eq!(full.said().len() + closed.said().len(), 0, "not complete");
    text(&mut shell, rest);
    end(&mut shell);
    let done = at(&mut shell, after + Duration::from_secs(13));
    assert_eq!((done.said(), &done.peek), (vec![LONG_SAID], &vec![]));
    assert!(done.said[0].is_current(None), "with no peek open");
    let shown = format!("{:?} {:?}", done.said, full.copy);
    assert!(!shown.contains("Sentinel"), "{shown}");
}

/// Each way a reply can end without its words has its own line, once, for 6 seconds. Mutations:
/// end them all alike; call an unfinished reply complete when the pair goes.
#[test]
fn a_reply_that_did_not_come_says_so() {
    type Case = (&'static str, u64, fn(&mut Shell), &'static str, bool);
    let cases: [Case; 6] = [
        ("empty", 1, |shell| end(shell), "No answer came back.", true),
        (
            "stopped",
            1,
            |shell| answer(shell, Phase::Interrupted),
            "Stopped",
            true,
        ),
        (
            "stopped midway",
            1,
            |shell| {
                text(shell, "Yes, ");
                answer(shell, Phase::Interrupted);
            },
            "Stopped",
            true,
        ),
        (
            "failed in a task",
            9,
            |shell| {
                text(shell, "Yes, ");
                answer_on(shell, ThreadId(9), Phase::Failed);
            },
            "The reply failed.",
            false,
        ),
        (
            "pair lost",
            1,
            |shell| {
                text(shell, "Yes, ");
                shell.apply(LinkEvent::State(LinkState::Reconnecting));
            },
            "The answer broke off.",
            false,
        ),
        (
            "pair lost once full",
            1,
            |shell| {
                text(shell, LONG);
                shell.apply(LinkEvent::State(LinkState::Reconnecting));
            },
            "The answer broke off.",
            false,
        ),
    ];
    for (name, thread, then, line, reply) in cases {
        let now = Instant::now();
        let (mut shell, heard) = placed_ready(now);
        if thread == 9 {
            leave_for_task(&mut shell, now);
        }
        let (mut shell, _heard) = released_on((shell, heard), now);
        answer_on(&mut shell, ThreadId(thread), Phase::Answering);
        let _ = at(&mut shell, now);
        tell(&mut shell, DataToShell::HoldStored { gesture: G1 });
        let before = Instant::now();
        then(&mut shell);
        let after = Instant::now();
        let asked = at(&mut shell, after);
        let lines = if name.starts_with("pair lost") {
            ("Offline", line, reply)
        } else {
            (line, "", reply)
        };
        assert_eq!(asked.lines(), Some(lines), "{name}");
        assert_eq!(asked.said(), [line], "{name}");
        if name == "pair lost once full" {
            continue;
        }
        let closed = closes_after(&mut shell, [before, after], 6);
        assert_eq!(closed.said(), [""; 0], "{name}");
    }
}

/// Opening Chat first takes the reply off the card and out of the screen reader's queue, for good.
/// Mutations: keep the announcement once Chat shows; bring the card back when Chat closes.
#[test]
fn a_reply_leaves_for_good_once_chat_opens() {
    for complete in [false, true] {
        let now = Instant::now();
        let (mut shell, _heard) = answering(now);
        text(&mut shell, LONG);
        if complete {
            end(&mut shell);
        }
        let shown = at(&mut shell, now);
        assert_eq!(shown.said.len(), usize::from(complete));
        shell.native(NativeEvent::OpenTyping, now);
        let id = shell.panel().expect("the panel opens").opening.id();
        shell.native(NativeEvent::Typing(TypingEvent::Shown(id)), now);
        let opened = at(&mut shell, now);
        assert!(shown.said.iter().all(|said| !said.is_current(None)));
        if !complete {
            end(&mut shell);
        }
        shell.native(NativeEvent::Typing(TypingEvent::Hidden(id)), now);
        let closed = at(&mut shell, now);
        assert_eq!(opened.said().len() + closed.said().len(), 0, "{complete}");
        assert!(shell.hold.answered.is_none(), "{complete}");
    }
}

/// A newer hold takes the card, and the older reply neither returns nor is said. Mutation: keep
/// following the older run.
#[test]
fn a_newer_hold_takes_the_card_from_the_reply() {
    let now = Instant::now();
    let (mut shell, _heard) = answering(now);
    text(&mut shell, "Yes, ");
    assert_eq!(at(&mut shell, now).lines(), Some(("Yes,", "", true)));
    shell.apply_hold([Step::TurnBegan], now);
    end(&mut shell);
    let asked = at(&mut shell, now + Duration::from_secs(20));
    assert_eq!((asked.said(), &asked.peek), (vec![], &vec![]));
    assert_eq!(asked.lines().map(|(.., reply)| reply), Some(false));
}

/// The pointer on the card keeps the words there. Mutation: close at the end of the time.
#[test]
fn the_pointer_keeps_the_reply_open() {
    let now = Instant::now();
    let (mut shell, _heard) = answering(now);
    text(&mut shell, "Yes.");
    end(&mut shell);
    let _ = at(&mut shell, now);
    shell.native(NativeEvent::Pointer(PeekEvent::HoverEntered), now);
    let asked = at(&mut shell, now + Duration::from_secs(60));
    assert_eq!(
        (asked.peek.len(), asked.lines()),
        (0, None),
        "nothing moved"
    );
    shell.native(
        NativeEvent::Pointer(PeekEvent::HoverLeft),
        now + Duration::from_secs(60),
    );
    let asked = at(&mut shell, now + Duration::from_secs(61));
    assert_eq!(asked.peek, [Some(Visibility::Rest)]);
}

/// A newer run's text never takes the reply's place on the card. Mutation: read the shown run
/// without its id.
#[test]
fn only_the_hold_s_own_reply_shows() {
    let now = Instant::now();
    let (mut shell, _heard) = answering(now);
    text(&mut shell, "Yes, ");
    assert_eq!(at(&mut shell, now).lines(), Some(("Yes,", "", true)));
    let other = RunId(ANSWER.0 + 1);
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: other,
        thread: ThreadId(1),
        phase: Phase::Answering,
        error: None,
        origin: None,
    });
    let delta = "Other".into();
    tell(&mut shell, DataToShell::AssistantText { run: other, delta });
    let shown = shell.chat.runs().shown().map(|shown| shown.text.clone());
    assert_eq!(shown.as_deref(), Some("Other"), "Chat has it");
    let asked = at(&mut shell, now);
    let copy = asked.copy.expect("the reply left the card");
    assert!(!copy.reply && copy.first != "Other");
}
