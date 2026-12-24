//! A hold's reply that nothing speaks, from the key-up to the peek's close.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{ControlToBrain, DataToShell, Phase, RunId, ThreadId};
use kumochi_shell_core::link::{LinkEvent, LinkState};
use kumochi_shell_core::presence::geometry::peek::Visibility;
use kumochi_shell_core::presence::wanted::{Front, PeekEvent};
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

/// What the pump asked for: the peek's visibility, its last copy and what a screen reader hears.
#[derive(Default)]
struct Asked {
    peek: Vec<Option<Visibility>>,
    copy: Option<PeekCopy>,
    said: Vec<Announcement>,
    escape: usize,
    wakes: Vec<Instant>,
}

impl Asked {
    /// Line one, line two, and whether a reply is written there to its end.
    fn lines(&self) -> Option<(&str, &str, Option<bool>)> {
        let copy = self.copy.as_ref()?;
        let written = copy.reply.map(|written| written.whole);
        Some((&copy.first, &copy.second, written))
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
            Owed::Next(Next::Wake(at)) => asked.wakes.push(at),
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

fn open_chat(shell: &mut Shell, now: Instant) -> (u64, Asked) {
    shell.native(NativeEvent::OpenTyping, now);
    let id = shell.panel().expect("the panel opens").opening.id();
    shell.native(NativeEvent::Typing(TypingEvent::Shown(id)), now);
    (id, at(shell, now))
}

/// Closes Chat as another app coming to the front does.
fn close_chat(shell: &mut Shell, id: u64, now: Instant) {
    let left = TypingEvent::Deactivated(id, Front::Other);
    for event in [TypingEvent::Activated(id), left, TypingEvent::Hidden(id)] {
        shell.native(NativeEvent::Typing(event), now);
    }
    assert!(shell.panel().is_none(), "Chat closed");
}

/// Steps the pump at each wake it asks for from `from` until the reply is written out, and says
/// when that was, what it asked for on the way and how many steps it took.
#[track_caller]
fn written(shell: &mut Shell, from: Instant) -> (Instant, Asked, usize) {
    let (mut now, mut steps) = (from.max(Instant::now()), 1);
    let mut all = at(shell, now);
    while let Some(next) = (shell.hold.answered.as_ref())
        .filter(|answer| answer.outcome.is_none() && answer.writing.next().is_some())
        .and_then(|answer| answer.wake)
    {
        assert!(next > now, "it wakes to write on");
        now = next;
        steps += 1;
        let asked = at(shell, now);
        all.copy = asked.copy.or(all.copy);
        all.peek.extend(asked.peek);
        all.said.extend(asked.said);
        all.wakes.extend(asked.wakes);
        all.escape += asked.escape;
    }
    (now, all, steps)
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

/// A short reply is written out as it comes, waits for its end, is said once and closes after its
/// reading time, and plain Esc stays with the app the user is in. Mutations: drop the turn at the
/// first text; start the time at the first text; hold Esc for the card.
#[test]
fn a_short_reply_shows_until_it_has_been_read() {
    let now = Instant::now();
    let (mut shell, _heard) = answering(now);
    text(&mut shell, "Yes, ");
    let (now, first, _) = written(&mut shell, now);
    assert_eq!(first.lines(), Some(("Yes,", "", Some(false))));
    text(&mut shell, "at **six**.");
    let (now, rest, _) = written(&mut shell, now + Duration::from_secs(60));
    assert_eq!(rest.lines(), Some(("Yes, at six.", "", Some(false))));
    assert_eq!((rest.peek, rest.said.len()), (vec![], 0), "it isn't over");
    answer(&mut shell, Phase::Done);
    assert_eq!(
        at(&mut shell, now).said(),
        [""; 0],
        "its text may still come"
    );
    let before = Instant::now();
    tell(&mut shell, DataToShell::RunEnd { run: ANSWER });
    let now = Instant::now();
    let done = at(&mut shell, now);
    let closed = closes_after(&mut shell, [before, now], 6);
    let said = [&first, &done, &closed].map(|asked| asked.said().join("/"));
    assert_eq!(said.concat(), "Yes, at six.", "said once");
    assert_eq!(first.escape + done.escape + closed.escape, 0);
    let later = at(&mut shell, now + Duration::from_secs(7));
    assert!(later.wakes.is_empty() && later.copy.is_none(), "all quiet");
}

/// The words that take the reply's place as the peek closes say it's closing, and the next hold's
/// don't. Mutation: call no words closing.
#[test]
fn the_words_after_a_reply_say_the_card_is_closing() {
    let now = Instant::now();
    let (mut shell, _heard) = answering(now);
    text(&mut shell, "Yes.");
    end(&mut shell);
    let (now, shown, _) = written(&mut shell, now);
    let closing = |asked: Asked| asked.copy.map(|copy| (copy.reply.is_some(), copy.closing));
    assert_eq!(closing(shown), Some((true, false)));
    let closed = at(&mut shell, now + Duration::from_secs(7));
    assert_eq!(closed.peek, [Some(Visibility::Rest)]);
    assert_eq!(closing(closed), Some((false, true)));
    shell.native(NativeEvent::Pointer(PeekEvent::HoverEntered), now);
    assert_eq!(closing(at(&mut shell, now)), Some((false, false)));
}

/// So do the words that take Thinking's place when the answer is only in Chat.
#[test]
fn the_words_after_thinking_say_the_card_is_closing() {
    let now = Instant::now();
    let (mut shell, _heard) = released(now);
    answer(&mut shell, Phase::Thinking);
    let copy = at(&mut shell, now).copy.expect("the state's words change");
    assert_eq!((&*copy.first, copy.closing), ("Thinking", false));
    let (id, _) = open_chat(&mut shell, now);
    close_chat(&mut shell, id, now);
    assert_eq!(at(&mut shell, now).peek, [Some(Visibility::Open)]);
    text(&mut shell, "Yes.");
    end(&mut shell);
    let closed = at(&mut shell, now);
    assert_eq!(closed.peek, [Some(Visibility::Rest)]);
    let copy = closed.copy.expect("they change again");
    assert!(copy.closing && copy.first != "Thinking", "{}", copy.first);
}

/// A run of blank lines is said as one, in code too, and only what Markdown calls blank is: spaces
/// and tabs, not a no-break space. Mutations: read them all for the announcement; call every
/// Unicode space blank.
#[test]
fn a_run_of_blank_lines_is_said_as_one() {
    let run = |line: &str| format!("```\none{}two\n```", line.repeat(100));
    for (markdown, said) in [
        (run("\n"), "one\n\ntwo"),
        (run("\r\n"), "one\n\ntwo"),
        (run("\r"), "one\n\ntwo"),
        (
            "Intro\n\u{a0}\n\n    [keep](required)".to_owned(),
            "Intro\n\u{a0}\n\n[keep](required)",
        ),
        ("One\r\n\r\nTwo".to_owned(), "One\n\nTwo"),
    ] {
        let now = Instant::now();
        let (mut shell, _heard) = answering(now);
        text(&mut shell, &markdown);
        end(&mut shell);
        let done = at(&mut shell, Instant::now());
        assert_eq!(done.said(), [said], "{markdown:?}");
    }
}

/// A long reply that comes at once is said whole when it's complete, written out to its last
/// words, and closes after the time to read them. Nothing wakes the pump to write after that.
/// Mutations: start the time at the reply's end; announce the written words; wake again; ask for a
/// wake at every turn of the pump.
#[test]
fn a_long_reply_is_written_out_then_read() {
    let now = Instant::now();
    let (mut shell, _heard) = answering(now);
    text(&mut shell, LONG);
    end(&mut shell);
    let now = Instant::now();
    let begun = at(&mut shell, now);
    assert_eq!(begun.said(), [LONG_SAID], "at its end, not the card's");
    assert_eq!(begun.lines(), Some(("Sentinel", "", Some(false))));
    assert!(begun.said[0].is_current(None), "with no peek open");
    let shown = format!("{:?} {:?}", begun.said, begun.copy);
    assert!(!shown.contains("Sentinel"), "{shown}");
    let again = at(&mut shell, now).wakes;
    assert!(again.is_empty(), "one wake at a time: {again:?}");
    let (end, all, steps) = written(&mut shell, now);
    let letters = LONG_SAID.chars().filter(|c| *c != ' ').count();
    assert_eq!(all.lines(), Some((LONG_SAID, "", Some(true))));
    assert_eq!((all.said.len(), all.peek.len()), (0, 0));
    assert!(steps > 40, "{letters} letters in {steps} steps");
    let took = (end - now).as_secs_f32();
    assert!(
        (2.5..4.0).contains(&took),
        "{letters} letters took {took} s"
    );
    let close = end + Duration::from_secs(11);
    assert!(all.wakes.iter().all(|at| *at <= end || *at == close));
    let closed = closes_after(&mut shell, [end, end], 11);
    assert!(closed.said.is_empty());
}

/// Each way a reply can end without its words has its own line, once, for 6 seconds. Mutations:
/// end them all alike; call an unfinished reply complete when the pair goes.
#[test]
fn a_reply_that_did_not_come_says_so() {
    type Case = (&'static str, u64, fn(&mut Shell), &'static str);
    let cases: [Case; 6] = [
        ("empty", 1, |shell| end(shell), "No answer came back."),
        (
            "stopped",
            1,
            |shell| answer(shell, Phase::Interrupted),
            "Stopped",
        ),
        (
            "stopped midway",
            1,
            |shell| {
                text(shell, "Yes, ");
                answer(shell, Phase::Interrupted);
            },
            "Stopped",
        ),
        (
            "failed in a task",
            9,
            |shell| {
                text(shell, "Yes, ");
                answer_on(shell, ThreadId(9), Phase::Failed);
            },
            "The reply failed.",
        ),
        (
            "pair lost",
            1,
            |shell| {
                text(shell, "Yes, ");
                shell.apply(LinkEvent::State(LinkState::Reconnecting));
            },
            "The answer broke off.",
        ),
        (
            "pair lost while it is written",
            1,
            |shell| {
                text(shell, LONG);
                shell.apply(LinkEvent::State(LinkState::Reconnecting));
            },
            "The answer broke off.",
        ),
    ];
    for (name, thread, then, line) in cases {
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
            ("Offline", line, None)
        } else {
            (line, "", None)
        };
        assert_eq!(asked.lines(), Some(lines), "{name}");
        assert_eq!(asked.said(), [line], "{name}");
        let closed = closes_after(&mut shell, [before, after], 6);
        assert_eq!(closed.said(), [""; 0], "{name}");
    }
}

/// Opening Chat first takes the reply off the card and out of the screen reader's queue, for good,
/// even before its first word. Mutations: keep the announcement once Chat shows; bring the card
/// back when Chat closes; forget a Chat that closed before the first word.
#[test]
fn a_reply_leaves_for_good_once_chat_opens() {
    for (begun, complete) in [(false, false), (true, false), (true, true)] {
        let now = Instant::now();
        let (mut shell, _heard) = answering(now);
        if begun {
            text(&mut shell, LONG);
        }
        if complete {
            end(&mut shell);
        }
        let shown = at(&mut shell, now);
        assert_eq!(shown.said.len(), usize::from(complete));
        let (id, opened) = open_chat(&mut shell, now);
        assert!(shown.said.iter().all(|said| !said.is_current(None)));
        if begun && !complete {
            end(&mut shell);
        }
        close_chat(&mut shell, id, now);
        let mut closed = at(&mut shell, now);
        if !begun {
            text(&mut shell, LONG);
            end(&mut shell);
            closed = at(&mut shell, now);
        }
        assert!(closed.copy.is_none_or(|copy| copy.reply.is_none()));
        assert_eq!(opened.said.len() + closed.said.len(), 0, "{complete}");
        assert!(shell.hold.answered.is_none(), "{complete}");
    }
}

/// A hold that began in Chat, or went there while Kumo was thinking, keeps its reply off the peek
/// once Chat closes; the next hold on the bare peek shows its own. Mutations: watch for Chat only
/// from the first word; never forget it; start a hold over with Chat open.
#[test]
fn a_reply_stays_off_the_peek_when_chat_showed_during_its_hold() {
    for began in [true, false] {
        let now = Instant::now();
        let (mut shell, heard) = placed_ready(now);
        let before = began.then(|| open_chat(&mut shell, now).0);
        let (mut shell, _heard) = released_on((shell, heard), now);
        answer(&mut shell, Phase::Thinking);
        let id = before.unwrap_or_else(|| open_chat(&mut shell, now).0);
        close_chat(&mut shell, id, now);
        let _ = at(&mut shell, now);
        answer(&mut shell, Phase::Answering);
        text(&mut shell, LONG);
        end(&mut shell);
        let asked = at(&mut shell, now);
        assert!(asked.copy.is_none_or(|copy| copy.reply.is_none()));
        assert_eq!((asked.said.len(), shell.hold.covered), (0, true));
        shell.apply_hold([Step::TurnBegan], now);
        let _ = at(&mut shell, now);
        assert!(!shell.hold.covered, "a new hold starts over");
        let _ = open_chat(&mut shell, now);
        shell.apply_hold([Step::TurnBegan], now);
        assert!(shell.hold.covered, "from its start, before the next event");
    }
}

/// A newer hold takes the card, and the older reply neither returns nor is said. Mutation: keep
/// following the older run.
#[test]
fn a_newer_hold_takes_the_card_from_the_reply() {
    let now = Instant::now();
    let (mut shell, _heard) = answering(now);
    text(&mut shell, "Yes, ");
    assert_eq!(at(&mut shell, now).lines(), Some(("Yes,", "", Some(false))));
    shell.apply_hold([Step::TurnBegan], now);
    end(&mut shell);
    let asked = at(&mut shell, now + Duration::from_secs(20));
    assert_eq!((asked.said(), &asked.peek), (vec![], &vec![]));
    assert_eq!(asked.lines().map(|(.., reply)| reply), Some(None));
}

/// The pointer on the card keeps the words there. Mutation: close at the end of the time.
#[test]
fn the_pointer_keeps_the_reply_open() {
    let now = Instant::now();
    let (mut shell, _heard) = answering(now);
    text(&mut shell, "Yes.");
    end(&mut shell);
    let (now, ..) = written(&mut shell, now);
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
    assert_eq!(at(&mut shell, now).lines(), Some(("Yes,", "", Some(false))));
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
    assert!(copy.reply.is_none() && copy.first != "Other");
}
