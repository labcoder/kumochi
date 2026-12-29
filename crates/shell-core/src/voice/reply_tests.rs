use std::cell::Cell;
use std::time::{Duration, Instant};

use kumochi_protocol::message::Phase;

use super::{Outcome, Reply, WORD, Writing, Written, letters};
use crate::presence::wanted::Ending;
use crate::strings::Text;

/// A reply written out from `start`, stepped when it asks to be, with no marks to take out.
struct Run {
    writing: Writing,
    now: Instant,
    /// Each step's time in seconds, and the letters written by then.
    steps: Vec<(f32, usize)>,
    window: String,
    at: Written,
}

impl Run {
    fn new() -> Self {
        Self {
            writing: Writing::default(),
            now: Instant::now(),
            steps: Vec::new(),
            window: String::new(),
            at: Written::default(),
        }
    }

    /// Writes `text` until nothing asks to go on, or for `time`.
    fn write(&mut self, (text, whole): (&str, bool), time: Duration) {
        let start = self.now;
        loop {
            let (window, at) = self.writing.write(
                Reply {
                    text,
                    part: 0,
                    whole,
                },
                self.now,
                str::to_owned,
            );
            (self.window, self.at) = (window, at);
            self.steps
                .push(((self.now - start).as_secs_f32(), self.writing.letters()));
            match self.writing.next() {
                Some(next) if next < start + time => self.now = next,
                _ => break,
            }
        }
        self.now = self.now.max(start + time);
    }
}

const FOREVER: Duration = Duration::from_secs(600);

/// A burst is written two letters at a time at 35 a second, and nothing asks to go on once the
/// last is written. Mutations: show what came at once; ask for a step with nothing left.
#[test]
fn a_burst_is_written_out_evenly() {
    let text = "word ".repeat(40);
    let mut run = Run::new();
    run.write((&text, true), FOREVER);
    assert_eq!(run.steps[0].1, 0);
    for pair in run.steps.windows(2) {
        assert!(pair[1].1 - pair[0].1 <= 2, "{pair:?}");
    }
    let (end, written) = *run.steps.last().expect("steps");
    assert_eq!((written, run.at.whole), (160, true));
    assert!((4.4..4.8).contains(&end), "160 letters took {end} s");
    assert_eq!(run.writing.next(), None);
}

/// However far ahead the reply is, the last letter comes about 10 seconds after its end, and the
/// pace grows into it. Mutations: keep the steady pace; jump to the faster one.
#[test]
fn a_reply_far_ahead_is_caught_up_within_ten_seconds() {
    for words in [100, 800, 6000] {
        let text = "word ".repeat(words);
        let mut run = Run::new();
        run.write((&text, true), FOREVER);
        let (end, written) = *run.steps.last().expect("steps");
        assert_eq!((written, run.at.whole), (words * 4, true));
        assert!(end <= 10.5, "{words} words took {end} s");
        let paces: Vec<f32> = (run.steps.windows(2))
            .take(20)
            .map(|pair| f32::from(u16::try_from(pair[1].1 - pair[0].1).expect("few")))
            .collect();
        let last = paces.last().expect("steps");
        assert!(paces[0] <= 2.0 + last / 4.0, "{words}: {paces:?}");
    }
}

/// Waiting for more text costs nothing and saves up no letters. Mutation: count the wait.
#[test]
fn text_that_comes_late_is_written_from_when_it_comes() {
    let mut run = Run::new();
    run.write(("Yes, ", false), Duration::from_secs(5));
    assert_eq!((run.writing.letters(), run.at.whole), (4, false));
    assert_eq!(run.writing.next(), None, "nothing to write");
    run.steps.clear();
    run.write(("Yes, at six in the evening.", true), FOREVER);
    assert!(run.steps.iter().all(|(at, n)| *at > 0.1 || *n < 10));
    assert_eq!((run.writing.letters(), run.at.whole), (22, true));
}

/// The words handed on start near the newest: the blocks before are let go of, whatever their size,
/// with their letters counted. Mutations: hand on the whole reply; stop reading at the first
/// window; lose count of the letters let go.
#[test]
fn only_the_newest_words_are_handed_on() {
    let blocks = "A block of some words.\n\n".repeat(200);
    let solid = "雲".repeat(5000);
    let line = "word ".repeat(3000);
    for text in [&blocks, &solid, &line] {
        let mut run = Run::new();
        run.write((text, true), FOREVER);
        assert_eq!(run.writing.letters(), letters(text));
        assert_eq!(run.at.before + letters(&run.window), letters(text));
        assert!(run.at.whole && run.window.len() <= 2048);
        assert!(text.replace("\n\n", "\n").trim_end().ends_with(&run.window));
    }
    let shown = format!("{:?} {:?}", Writing::default(), Written::default());
    assert!(!shown.contains("text"), "a place, no text: {shown}");
}

/// A stretch with too few letters to fill the window, as blank lines or a long link have, is read
/// past, to the last word and then to rest. Mutations: read no more than the window; stop asking to
/// go on with text unread.
#[test]
fn a_stretch_without_letters_is_read_past() {
    let link = format!("[Early.](https://example.com/{}) Late.", "a".repeat(5000));
    let bare = |text: &str| match text.split_once("](") {
        Some((name, rest)) => {
            let after = rest.split_once(')').map_or("", |(_, after)| after);
            format!("{}{after}", name.trim_start_matches('['))
        }
        None => text.to_owned(),
    };
    for text in [format!("Early.{}Late.", "\n".repeat(3000)), link] {
        let reply = Reply {
            text: &text,
            part: 0,
            whole: true,
        };
        let (mut writing, mut now) = (Writing::default(), Instant::now());
        let mut last = writing.write(reply, now, bare);
        for _ in 0..400 {
            let Some(next) = writing.next() else { break };
            now = next;
            last = writing.write(reply, now, bare);
        }
        assert_eq!(writing.next(), None);
        assert!(last.0.ends_with("Late.") && last.1.whole, "{last:?}");
        assert_eq!(writing.letters(), 11);
    }
}

/// A step reads one blank line of a run, however long, and no more of one repeated character than
/// its windows. Only a run of spaces is read to its end, at twice its length. Mutations: read every
/// blank line; read them all in a block let go of; read on in the repeated character.
#[test]
fn a_step_reads_little_of_a_long_run() {
    let blank = |line: &str| format!("Early.\n{}Late.", line.repeat(32_000));
    for (name, text, most) in [
        ("blank lines", blank("\n"), 53),
        ("lines of spaces", blank("  \n"), 85),
        ("returns", blank("\r"), 52),
        ("returns and line feeds", blank("\r\n"), 61),
        (
            "spaces",
            format!("Early.{}Late.", " ".repeat(32_000)),
            63_755,
        ),
        ("one letter", "a".repeat(32_000), 4096),
        ("one mark", ">".repeat(32_000), 4096),
    ] {
        let read = Cell::new(0);
        let count = |text: &str| {
            read.set(read.get() + text.len());
            text.to_owned()
        };
        let reply = Reply {
            text: &text,
            part: 0,
            whole: true,
        };
        let (mut writing, mut now) = (Writing::default(), Instant::now());
        let mut worst = 0;
        loop {
            read.set(0);
            let _ = writing.write(reply, now, count);
            worst = worst.max(read.get());
            let Some(next) = writing.next() else { break };
            now = next;
        }
        assert_eq!(writing.letters(), letters(&text), "{name}");
        assert_eq!(worst, most, "{name}");
    }
}

/// Words after a tool's work start the card over, with the ones before counted. Mutation: go on
/// with the older words first.
#[test]
fn newer_words_after_work_take_over() {
    let mut writing = Writing::default();
    let now = Instant::now();
    let write = |writing: &mut Writing, text: &str, part, ms| {
        let now = now + Duration::from_millis(ms);
        writing.write(
            Reply {
                text,
                part,
                whole: false,
            },
            now,
            str::to_owned,
        )
    };
    let _ = write(&mut writing, "Let me check.", 0, 0);
    let (words, at) = write(&mut writing, "Let me check.", 0, 200);
    assert_eq!(words, "Let me check.");
    assert_eq!((at.before, writing.letters()), (0, 7));
    let (words, at) = write(&mut writing, "Let me check.It's six.", 13, 228);
    assert_eq!((words.as_str(), at.before), ("It's", 7));
    assert!(writing.letters() <= 9, "{writing:?}");
}

fn seconds(count: u64) -> Ending {
    Ending::Read(Duration::from_secs(count))
}

/// What the card shows and for how long, for every way a reply nothing speaks can go: 2 seconds
/// and one more for every 12 letters, within 6 to 12. Mutations: call a drawing empty; end them
/// all alike; count a long reply's time without a limit.
#[test]
fn a_reply_nothing_speaks_ends_the_turn_as_its_outcome_says() {
    let (done, failed, stopped) = (Phase::Done, Phase::Failed, Phase::Interrupted);
    for (name, ended, drawings, letters, want) in [
        ("done", done, 0, 1, (Outcome::Said, None, seconds(6))),
        ("59 letters", done, 0, 59, (Outcome::Said, None, seconds(6))),
        ("60 letters", done, 0, 60, (Outcome::Said, None, seconds(7))),
        (
            "119 letters",
            done,
            0,
            119,
            (Outcome::Said, None, seconds(11)),
        ),
        ("long", done, 0, 30_000, (Outcome::Said, None, seconds(12))),
        (
            "drew only",
            done,
            1,
            0,
            (Outcome::Said, None, Ending::Dropped),
        ),
        (
            "empty",
            done,
            0,
            0,
            (Outcome::Empty, Some(Text::PeekReplyEmpty), seconds(6)),
        ),
        (
            "stopped",
            stopped,
            0,
            400,
            (Outcome::Stopped, Some(Text::ChatStopped), seconds(6)),
        ),
        (
            "failed",
            failed,
            0,
            9,
            (Outcome::Failed, Some(Text::PeekReplyFailed), Ending::Failed),
        ),
    ] {
        let outcome = Outcome::of(Some(ended), letters + drawings).expect("it ended");
        let got = (outcome, outcome.word(), outcome.ending(letters));
        assert_eq!(got, want, "{name}");
    }
    assert_eq!(Outcome::of(None, 1), None);
    let lost = Outcome::BrokeOff;
    assert_eq!(
        (lost.word(), lost.ending(9)),
        (Some(Text::ChatBrokeOff), Ending::Failed)
    );
}

/// Words show whole, and a run without a space a few letters at a time; blank lines take no room.
/// Mutations: cut inside a word; wait for a space that never comes; keep the blank line.
#[test]
fn words_show_whole() {
    let mut run = Run::new();
    let mut seen = Vec::new();
    for _ in 0..40 {
        run.write(
            ("Rain until six.\n\nThen dry.", true),
            Duration::from_millis(50),
        );
        if seen.last() != Some(&run.window) {
            seen.push(run.window.clone());
        }
    }
    let want = [
        "Rain",
        "Rain until",
        "Rain until six.",
        "Rain until six.\nThen",
    ];
    assert_eq!(seen[..4], want);
    assert_eq!(seen[4..], ["Rain until six.\nThen dry."]);
    let mut run = Run::new();
    run.write((&"雲".repeat(100), true), Duration::from_millis(500));
    assert_eq!(letters(&run.window), run.writing.letters() + WORD);
}

/// Each sentence of a spoken reply is written from its start at 15 letters a second, also a long
/// one, and rests at its end. The next one's start writes what is left of it at once. Mutations:
/// write at the unspoken pace; catch up as an unspoken reply does; go on from where the last
/// sentence was left; ask to go on with the sentence written.
#[test]
fn a_spoken_sentence_is_written_from_its_start_at_the_voice_s_pace() {
    let first = "word ".repeat(60);
    let both = format!("{first}Then this one.");
    let mut writing = Writing::default();
    let start = Instant::now();
    let mut say = |text: &str, said, now| {
        let reply = Reply {
            text,
            part: 0,
            whole: false,
        };
        let (words, _) = writing.say(reply, said, now, str::to_owned);
        (words, writing.letters(), writing.next())
    };
    assert_eq!(say(&first, 0, start).0, "word", "it shows as it starts");
    let mut now = start;
    while let (_, written, Some(next)) = say(&first, 0, now) {
        let even = (now - start).as_millis() * 15 / 1000;
        assert!(even.abs_diff(u128::try_from(written).expect("few")) <= 1);
        now = next;
    }
    let took = (now - start).as_secs_f32();
    assert!((15.9..16.2).contains(&took), "240 letters took {took} s");

    let mut writing = Writing::default();
    let mut say = |text: &str, said, now| {
        let reply = Reply {
            text,
            part: 0,
            whole: false,
        };
        let (words, _) = writing.say(reply, said, now, str::to_owned);
        (words, writing.letters())
    };
    let _ = say(&first, 0, start);
    let (words, written) = say(&both, first.len(), start + Duration::from_secs(1));
    assert!(words.ends_with("word Then"), "{words}");
    assert_eq!(written, 240);
}
