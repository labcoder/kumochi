//! A hold's reply on the peek, from the key-up to the peek's close: one that nothing speaks, and
//! one Kumo speaks.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{
    ControlToBrain, DataToShell, ErrorKey, Phase, RunId, RunOrigin, SegmentId, ThreadId,
};
use kumochi_shell_core::escape::SpeechEscapeOwner;
use kumochi_shell_core::link::{LinkEvent, LinkState};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::Visibility;
use kumochi_shell_core::presence::wanted::{Front, PeekEvent, Primary};
use kumochi_shell_core::speaker::{Frontier, SEGMENT_WORDS};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::owner::Step;

use super::super::hold::tests::{
    ANSWER, G1, answer, answer_on, leave_for_task, placed_ready, released, released_on, tell,
};
use super::super::{
    Announcement, DockGeometry, KeyEffect, NativeEvent, Next, Owed, PeekCopy, Shell, TypingEvent,
};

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
    write_on(shell, from.max(Instant::now()))
}

/// The same from `now` exactly, on a clock of the test's own.
#[track_caller]
fn write_on(shell: &mut Shell, mut now: Instant) -> (Instant, Asked, usize) {
    let mut steps = 1;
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

/// Why a hold's screen was left out stays under the answer to that hold for as long as the peek
/// shows it, since an answer can start the moment the reason lands. A screen reader hears it once,
/// though the answer began before the peek had said it. A newer hold takes it with the card.
/// Mutations: let the line go with the hold; keep it for the next hold; never say it; say it twice.
#[test]
fn a_hold_s_screen_reason_stays_under_its_answer() {
    const WHY: &str = "Screen not included: you turned screen sharing off";
    let now = Instant::now();
    let (mut shell, _heard) = released(now);
    let mut open = DockGeometry::new(
        Position::TopCenter,
        [0, 0, 2560, 1440],
        1.0,
        Some(Visibility::Open),
    )
    .expect("the display fits the dock");
    open.peek_opening = std::num::NonZeroU64::new(1);
    shell.native(NativeEvent::DockPlaced(Some(open)), now);
    assert_eq!(at(&mut shell, now).said().len(), 1, "the opening's status");
    shell.chat.runs_mut().hold_screen_turned_off();
    answer(&mut shell, Phase::Answering);
    let began = at(&mut shell, now);
    assert_eq!(began.lines().map(|(_, second, _)| second), Some(WHY));
    assert_eq!(began.said().join("/").matches(WHY).count(), 1, "said once");
    text(&mut shell, "Yes, at six.");
    let (now, wrote, _) = written(&mut shell, now);
    assert_eq!(wrote.lines(), Some(("Yes, at six.", WHY, Some(false))));
    assert!(
        wrote.copy.as_ref().is_some_and(|copy| copy.notice),
        "two lines"
    );
    assert!(!wrote.said().join("/").contains(WHY), "not again");
    shell.apply_hold([Step::TurnBegan], now);
    let next = at(&mut shell, now);
    assert!(next.lines().is_some_and(|(_, second, _)| second != WHY));
}

/// What the second line says once `then` has happened to the answer to a hold whose screen was
/// left out, the reason having shown under that answer first.
fn under_a_kept_reason(then: fn(&mut Shell)) -> String {
    const WHY: &str = "Screen not included: you turned screen sharing off";
    let now = Instant::now();
    let (mut shell, _heard) = released(now);
    shell.chat.runs_mut().hold_screen_turned_off();
    answer(&mut shell, Phase::Answering);
    let began = at(&mut shell, now);
    assert_eq!(began.lines().map(|(_, second, _)| second), Some(WHY));
    then(&mut shell);
    let after = at(&mut shell, Instant::now());
    let (_, second, _) = after.lines().expect("the card's lines");
    second.to_owned()
}

/// Once its hold is over, why the screen was left out has the last claim on the card: an answer
/// that broke off says that instead, and one that was stopped or came back empty has nothing
/// under it. Mutations: keep the reason over the line that the answer broke off; keep it under
/// an answer that is no longer on the card.
#[test]
fn a_kept_screen_reason_gives_way_to_what_went_wrong_with_the_answer() {
    let seen = [
        under_a_kept_reason(|shell| {
            text(shell, "Yes, ");
            shell.apply(LinkEvent::State(LinkState::Reconnecting));
        }),
        under_a_kept_reason(|shell| answer(shell, Phase::Interrupted)),
        under_a_kept_reason(|shell| end(shell)),
    ];
    assert_eq!(seen, ["The answer broke off.", "", ""]);
}

/// A drawing that failed takes the two lines from the reason kept under an answer, which would
/// otherwise hide it for the whole reply. Mutation: put the kept reason before a drawing's notice.
#[test]
fn a_drawing_s_notice_takes_the_card_from_a_kept_screen_reason() {
    let second = under_a_kept_reason(|shell| {
        text(shell, "Yes, ");
        shell.apply(LinkEvent::DrawingNotice {
            generation: 1,
            key: ErrorKey::DrawingNotReturned,
            thread: ThreadId(1),
            run: ANSWER,
        });
    });
    assert_eq!(second, "No drawing came back.");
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

const FIRST: &str = "It rains until six this evening. ";
const SECOND: &str = "After that it stays dry.";
const SPEAKING: &str = "Speaking · Esc to stop";

/// A hold's answer that Kumo speaks: two sentences, announced and not yet heard, on a speaker the
/// test moves by hand.
struct Spoken {
    shell: Shell,
    reached: Box<dyn Fn(Frontier)>,
    now: Instant,
    /// The card as last told.
    card: PeekCopy,
    _heard: Heard,
}

fn level(started: Option<u32>, finished: Option<u32>) -> Frontier {
    Frontier {
        run: ANSWER,
        started: started.map(SegmentId),
        finished: finished.map(SegmentId),
        silent: false,
        heard: false,
        unspoken: [0; SEGMENT_WORDS],
    }
}

/// All that was made of both sentences has played, and the output closed.
fn heard() -> Frontier {
    Frontier {
        silent: true,
        heard: true,
        ..level(Some(1), Some(1))
    }
}

impl Spoken {
    fn new() -> Self {
        Self::of(&[FIRST, SECOND])
    }

    fn of(sentences: &[&str]) -> Self {
        let now = Instant::now();
        Self::with_shell(answering(now), sentences, now)
    }

    fn with_shell((mut shell, heard): (Shell, Heard), sentences: &[&str], now: Instant) -> Self {
        let reached = (shell.session.as_ref().expect("connected")).speak_for_tests(ANSWER);
        // This desk's keys have no plain Esc role, so the state would give way to its Stop button.
        shell.plain_escape.failed = false;
        lease(&shell, Some(now + Duration::from_secs(3600)));
        let run = ANSWER;
        tell(&mut shell, DataToShell::ReplySpeech { run, spoken: true });
        let mut end = 0;
        for (id, sentence) in (0..).zip(sentences) {
            text(&mut shell, sentence);
            end += u32::try_from(sentence.len()).expect("short");
            let segment = DataToShell::ReplySegment {
                run,
                segment: SegmentId(id),
                text_end: end,
            };
            tell(&mut shell, segment);
        }
        Self {
            shell,
            reached: Box::new(reached),
            // The run stamps what it is told with the real time, so the clock starts after that.
            now: Instant::now(),
            card: PeekCopy::default(),
            _heard: heard,
        }
    }

    /// The pump's turn as the speaker gets to `level`, `ms` after the last one.
    fn reaches(&mut self, level: Frontier, ms: u64) -> Asked {
        (self.reached)(level);
        self.after(ms)
    }

    fn after(&mut self, ms: u64) -> Asked {
        self.now += Duration::from_millis(ms);
        let asked = at(&mut self.shell, self.now);
        self.shell.chat_settle(self.now);
        self.card = asked.copy.clone().unwrap_or(self.card.clone());
        asked
    }

    /// The run ends, which the shell times by the real clock. The test's clock goes on from just
    /// before that, and this is a time just after it, so no delay in between counts.
    fn end(&mut self) -> Instant {
        self.now = Instant::now();
        end(&mut self.shell);
        Instant::now()
    }

    /// Steps the pump until no word waits to be written, and says how long that took.
    fn written(&mut self) -> (Duration, Asked) {
        let from = self.now;
        let (now, asked, _) = write_on(&mut self.shell, from);
        self.now = now;
        self.card = asked.copy.clone().unwrap_or(self.card.clone());
        (now - from, asked)
    }

    /// The wakes asked for to write on, among those for the voice's lease and Chat's own limits.
    fn writes(&self, asked: &Asked) -> usize {
        let soon = self.now + Duration::from_millis(50);
        asked.wakes.iter().filter(|at| **at <= soon).count()
    }

    /// The reply's words on the card.
    fn words(&self) -> Option<&str> {
        self.card.reply.map(|_| &*self.card.first)
    }
}

/// Kumo's voice plays the answer until `until`, or nothing plays.
fn lease(shell: &Shell, until: Option<Instant>) {
    shell.link.output().speech_for_tests(|speech| {
        speech.lease = until.map(|until| (1, ANSWER, until));
    });
}

/// Each sentence of a spoken answer shows as its sound starts, is written on at the voice's pace
/// and rests at its end with no wake asked for. Once all of it was heard the last words stay
/// through the peek's linger, and a screen reader is told nothing. Mutations: write past the
/// sentence; write at the unspoken pace; wait for the next event to follow the voice; wake between
/// sentences; drop the words with the sound; announce the reply.
#[test]
fn a_spoken_answer_shows_each_sentence_as_its_sound_starts() {
    let mut spoken = Spoken::new();
    let before = spoken.after(0);
    assert_eq!(
        before.lines(),
        Some((SPEAKING, "Voice on", None)),
        "no sound yet"
    );
    let first = spoken.reaches(level(Some(0), None), 10);
    assert_eq!(first.lines(), Some(("It", SPEAKING, Some(false))));
    let (took, asked) = spoken.written();
    assert_eq!(asked.lines(), Some((FIRST.trim(), SPEAKING, Some(false))));
    assert!((1700..2000).contains(&took.as_millis()), "{took:?}");
    let gap = spoken.reaches(level(Some(0), Some(0)), 100);
    assert_eq!((spoken.writes(&gap), gap.lines()), (0, None), "it rests");
    let second = spoken.reaches(level(Some(1), Some(0)), 100);
    let words = format!("{FIRST}After");
    assert_eq!(second.lines(), Some((&*words, SPEAKING, Some(false))));
    lease(&spoken.shell, None);
    let _ = spoken.reaches(heard(), 100);
    let ended = spoken.end();
    let after = spoken.after(1);
    let whole = format!("{FIRST}{SECOND}");
    assert_eq!(spoken.words(), Some(&*whole));
    assert_eq!((after.said(), &after.peek), (vec![], &vec![]));
    let shown = &spoken.card;
    assert_eq!((&*shown.first, &*shown.second), (&*whole, ""));
    spoken.now = ended;
    let closed = spoken.after(2000);
    assert_eq!(closed.peek, [Some(Visibility::Rest)]);
    assert_eq!((closed.said(), spoken.words()), (vec![], None));
}

/// A sentence whose sound ends before its words are written is written to its end at once, and
/// nothing wakes the pump to write until the next one starts. Mutation: write on through the gap.
#[test]
fn a_sentence_s_words_are_all_there_when_its_sound_ends() {
    let mut spoken = Spoken::new();
    let _ = spoken.reaches(level(Some(0), None), 0);
    let _ = spoken.after(200);
    assert_ne!(spoken.words(), Some(FIRST.trim()), "still being written");
    let gap = spoken.reaches(level(Some(0), Some(0)), 50);
    assert_eq!(spoken.words(), Some(FIRST.trim()));
    assert_eq!(spoken.writes(&gap), 0, "nothing left to write");
    let gap = spoken.after(300);
    assert_eq!((spoken.writes(&gap), gap.lines()), (0, None), "it rests");
    let next = spoken.reaches(level(Some(1), Some(0)), 50);
    let words = format!("{FIRST}After");
    assert_eq!(next.lines(), Some((&*words, SPEAKING, Some(false))));
    assert_eq!(spoken.writes(&next), 1, "and it goes on");
}

/// So it is when dropping the text's old start makes the rest read longer: a link's definition gone,
/// its link shows its marks. Mutation: count the letters to write only before that.
#[test]
fn a_sentence_that_grows_as_old_text_goes_is_still_all_there() {
    let sentence = format!(
        "[ref]: /guide\n\n[this page][ref] {}.",
        "readable ".repeat(24)
    );
    let mut spoken = Spoken::of(&[&sentence]);
    let _ = spoken.reaches(level(Some(0), None), 0);
    let _ = spoken.after(200);
    for _ in 0..3 {
        let gap = spoken.reaches(level(Some(0), Some(0)), 100);
        assert_eq!(spoken.writes(&gap), 0, "nothing left to write");
        let words = spoken.words().expect("the sentence");
        assert!(words.ends_with("readable ."), "{words}");
    }
}

/// On a card with no room for the words and the way to stop them, the state has the card alone
/// until the answer is over, through a pause that outlasts the voice's lease, and with the Stop
/// button where plain Esc isn't held. Then the last words show. Mutations: show the words in the
/// pause; say Kumo is speaking in it; drop the button, or a notice; hide the words over a button
/// with room for both; keep the state through the linger.
#[test]
fn a_cramped_card_keeps_the_state_until_a_spoken_answer_is_over() {
    let cramped = |spoken: &Spoken| crate::ui::card::tests::texts(spoken.card.clone(), 1.5);
    let mut spoken = Spoken::new();
    let _ = spoken.reaches(level(Some(0), None), 0);
    assert_eq!(cramped(&spoken), [SPEAKING]);
    lease(&spoken.shell, None);
    let _ = spoken.reaches(level(Some(0), Some(0)), 600);
    assert_eq!(cramped(&spoken), ["Ready"], "the pause");
    let second = crate::words::catalog().get(Text::SettingsNotSaved);
    let notice = PeekCopy {
        second: second.clone(),
        notice: true,
        ..spoken.card.clone()
    };
    let noticed = crate::ui::card::tests::texts(notice, 1.15);
    assert_eq!(noticed, ["Ready", &*second], "a notice stays under it");
    lease(&spoken.shell, Some(spoken.now + Duration::from_secs(3600)));
    spoken.shell.plain_escape.failed = true;
    let _ = spoken.reaches(level(Some(1), Some(0)), 50);
    assert_eq!(cramped(&spoken), ["Speaking", "Stop"]);
    let roomy = crate::ui::card::tests::texts(spoken.card.clone(), 1.0);
    assert!(roomy[0].starts_with(FIRST.trim()), "{roomy:?}");
    assert_eq!(roomy[1..], ["Stop"], "room for both");
    lease(&spoken.shell, None);
    let _ = spoken.reaches(heard(), 50);
    let _ = spoken.end();
    let _ = spoken.after(1);
    assert_eq!(cramped(&spoken), [&*format!("{FIRST}{SECOND}")]);
}

/// A voice that fails inside a sentence withdraws the reply's speech, and every sample it did make
/// is heard: the sentence it cut short leaves the card and doesn't come back as said. Mutation:
/// take the withdrawal for the run's ordinary end.
#[test]
fn a_sentence_cut_short_is_not_shown_as_said() {
    let mut spoken = Spoken::new();
    let first = spoken.reaches(level(Some(0), None), 0);
    assert_eq!(first.lines(), Some(("It", SPEAKING, Some(false))));
    let withdrawn = DataToShell::ReplySpeech {
        run: ANSWER,
        spoken: false,
    };
    tell(&mut spoken.shell, withdrawn);
    let asked = spoken.after(50);
    assert_eq!((spoken.writes(&asked), spoken.words()), (0, None));
    let _ = spoken.reaches(heard(), 50);
    let _ = spoken.end();
    let _ = spoken.after(1);
    assert_eq!(spoken.words(), None, "nor once the run is done");
}

/// The card only reads how far the voice is: the run Chat shows hears of it at Chat's own settle,
/// so its deadline and what it shows come when they did. Mutation: feed the level to the run as
/// the card reads it.
#[test]
fn the_card_s_look_at_the_voice_leaves_chat_s_timing_alone() {
    let mut spoken = Spoken::new();
    let _ = spoken.reaches(level(Some(0), None), 0);
    let chat = |spoken: &Spoken| {
        let runs = spoken.shell.chat.runs();
        (
            runs.shown().map(|shown| shown.pacing.clone()),
            runs.pace_deadline(),
        )
    };
    let before = chat(&spoken);
    (spoken.reached)(level(Some(0), Some(0)));
    let _ = at(&mut spoken.shell, spoken.now);
    assert!(chat(&spoken) == before, "the card's turn");
    let settled = spoken.now + Duration::from_millis(40);
    spoken.shell.chat_settle(settled);
    let late = settled + Duration::from_millis(500);
    assert_eq!(chat(&spoken).1, Some(late), "timed from Chat's turn");
}

/// A voice that starts its next sentence after more than half a second still moves the card on, and
/// the card doesn't run ahead with Chat in between. Mutations: write what Chat shows; follow the
/// voice only while Chat is paced.
#[test]
fn a_late_sentence_still_moves_the_card_on() {
    let mut spoken = Spoken::new();
    let _ = spoken.reaches(level(Some(0), None), 0);
    let _ = spoken.written();
    let _ = spoken.reaches(level(Some(0), Some(0)), 0);
    let _ = spoken.after(600);
    let paced = |spoken: &Spoken| {
        (spoken.shell.chat.runs().shown()).is_some_and(|shown| shown.pacing.paced())
    };
    assert!(!paced(&spoken), "Chat shows all of it");
    let gap = spoken.after(100);
    assert_eq!(spoken.writes(&gap), 0, "nothing to write");
    assert_eq!(spoken.words(), Some(FIRST.trim()));
    let next = spoken.reaches(level(Some(1), Some(0)), 100);
    let words = format!("{FIRST}After");
    assert_eq!(next.lines(), Some((&*words, SPEAKING, Some(false))));
}

/// The words leave with the sound, however it ends, and a voice that fails before its first sound
/// shows none. Mutations: keep the last sentence; show the reply nothing speaks any more; let the
/// older words stay under a newer hold.
#[test]
fn a_spoken_answer_s_words_end_with_its_sound() {
    type Case = (&'static str, bool, Box<dyn Fn(&mut Spoken)>);
    let silenced = Frontier {
        silent: true,
        ..level(Some(0), None)
    };
    let failed = Frontier {
        silent: true,
        ..level(None, None)
    };
    let cases: [Case; 5] = [
        (
            "Esc",
            true,
            Box::new(|spoken| {
                let owner = SpeechEscapeOwner::Outside;
                let effect = KeyEffect::Escape(owner);
                let _ = (spoken.shell).native(NativeEvent::Keys { stamp: 1, effect }, spoken.now);
            }),
        ),
        (
            "failed partway",
            true,
            Box::new(move |spoken| (spoken.reached)(silenced)),
        ),
        (
            "failed before a sound",
            false,
            Box::new(move |spoken| (spoken.reached)(failed)),
        ),
        (
            "a new hold",
            true,
            Box::new(|spoken| {
                spoken.shell.apply_hold([Step::TurnBegan], spoken.now);
            }),
        ),
        (
            "the run failed",
            true,
            Box::new(|spoken| answer(&mut spoken.shell, Phase::Failed)),
        ),
    ];
    for (name, sounded, ends) in cases {
        let mut spoken = Spoken::new();
        if sounded {
            let first = spoken.reaches(level(Some(0), None), 0);
            assert_eq!(first.lines(), Some(("It", SPEAKING, Some(false))), "{name}");
        }
        ends(&mut spoken);
        let first = spoken.after(50);
        assert_eq!((spoken.writes(&first), spoken.words()), (0, None), "{name}");
        let after = spoken.after(1000);
        assert_eq!((spoken.writes(&after), spoken.words()), (0, None), "{name}");
        assert!(!spoken.card.first.starts_with("It"), "{name}");
    }
}

/// Without a text range for the current segment, the card says only that Kumo is speaking.
/// Mutation: keep the sentence before it.
#[test]
fn a_segment_without_text_leaves_the_state_on_the_card() {
    let mut spoken = Spoken::new();
    let _ = spoken.reaches(level(Some(0), None), 0);
    assert_eq!(spoken.words(), Some("It"));
    let line = spoken.reaches(level(Some(2), Some(1)), 100);
    assert_eq!(line.lines(), Some((SPEAKING, "Voice on", None)));
}

#[test]
fn a_drawing_sentence_shows_in_chat_but_only_a_hold_writes_it_on_the_peek() {
    const LINE: &str = "Look here.";
    const NO_ANNOUNCEMENTS: [&str; 0] = [];
    for held in [false, true] {
        let now = Instant::now();
        let ready = if held {
            answering(now)
        } else {
            let (mut shell, heard) = placed_ready(now);
            shell.apply(LinkEvent::RunState {
                generation: 1,
                run: ANSWER,
                thread: ThreadId(1),
                phase: Phase::Answering,
                error: None,
                origin: Some(RunOrigin::Typed { turn: 1 }),
            });
            shell.native(NativeEvent::Pointer(PeekEvent::HoverEntered), now);
            (shell, heard)
        };
        let mut spoken = Spoken::with_shell(ready, &[LINE], now);
        let chat = |spoken: &Spoken| {
            spoken
                .shell
                .chat
                .runs()
                .shown()
                .map(|shown| shown.part(0).0.to_owned())
        };
        assert_eq!(chat(&spoken).as_deref(), Some(""));
        assert_eq!(spoken.after(0).said(), NO_ANNOUNCEMENTS);
        let heard = spoken.reaches(level(Some(0), None), 0);
        assert_eq!(chat(&spoken).as_deref(), Some(LINE));
        assert_eq!(heard.said(), NO_ANNOUNCEMENTS);
        if held {
            assert!(
                spoken.words().is_some(),
                "the hold's sentence is being written"
            );
            assert_eq!(
                crate::ui::card::tests::texts(spoken.card.clone(), 1.5),
                [SPEAKING],
                "status wins when both won't fit"
            );
            let (_, written) = spoken.written();
            assert_eq!(written.said(), NO_ANNOUNCEMENTS);
            assert_eq!(spoken.words(), Some(LINE));
        } else {
            assert!(spoken.words().is_none());
            assert!(spoken.shell.hold.answered.is_none());
            assert_eq!(spoken.card.first.as_str(), SPEAKING);
        }
    }
}

/// With the peek hidden, by Chat or by a fullscreen app, a spoken sentence asks for no wake, and
/// the voice's place is taken up again once a fullscreen app has gone. Mutations: write on behind
/// Chat; write on behind the fullscreen app; ask at a time that has passed.
#[test]
fn a_hidden_peek_writes_nothing() {
    let mut spoken = Spoken::new();
    let _ = spoken.reaches(level(Some(0), None), 0);
    let full = |primary| NativeEvent::Fullscreen(primary);
    (spoken.shell).native(full(Primary::Fullscreen), spoken.now);
    for _ in 0..3 {
        let asked = spoken.after(100);
        assert_eq!(spoken.writes(&asked), 0, "behind a fullscreen app");
    }
    (spoken.shell).native(full(Primary::Clear), spoken.now);
    let _ = spoken.reaches(level(Some(1), Some(0)), 100);
    assert_eq!(spoken.words(), Some(&*format!("{FIRST}After")));
    let (_, asked) = open_chat(&mut spoken.shell, spoken.now);
    assert_eq!(asked.lines().map(|(.., reply)| reply), Some(None));
    let asked = spoken.after(100);
    assert_eq!(spoken.writes(&asked), 0, "behind Chat");
}
