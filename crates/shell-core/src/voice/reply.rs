//! A hold's reply on the peek's card: how fast its newest words are written there, and how one that
//! nothing speaks ends.

use std::time::{Duration, Instant};

use kumochi_protocol::message::Phase;

use crate::presence::wanted::{Ending, FAILED_LINGER};
use crate::strings::Text;

/// Time to notice the last words, before reading them.
const NOTICE: Duration = Duration::from_secs(2);
const LETTERS_A_SECOND: usize = 12;
const LONGEST: Duration = Duration::from_secs(12);

/// Letters written a second while the reply isn't ahead [tuned by eye].
const PACE: usize = 35;
/// The same for a reply Kumo speaks.
/// shortcut: an estimate of the voices' own pace, corrected as each sentence starts; measure them
/// if the words are heard to drift inside a sentence.
const SPOKEN_PACE: usize = 15;
/// How far behind the reply the writing may finish.
const CATCH_UP: Duration = Duration::from_secs(10);
/// How long the pace takes to change, so it never jumps.
const EASE: Duration = Duration::from_millis(500);
const TICK: Duration = Duration::from_millis(50);
/// The Markdown read at once, and more only where it holds too few letters to write on.
const READ: usize = 2048;
/// Written letters kept for the card, more than its lines hold.
const KEPT: usize = 200;
/// A longer run without a space is written in part, as in a script without them.
const WORD: usize = 16;

/// How far a reply has been written. It holds a place in the reply's text and no text.
#[derive(Clone, Debug, Default)]
pub struct Writing {
    /// The first byte still read. It stays inside the reply because `Runs::for_chat_history` only
    /// ever adds to one, unlike the default's kept tail.
    from: usize,
    /// The letters before it.
    before: usize,
    /// The thousandths of a letter written, from the reply's start.
    thousandths: usize,
    /// Letters a second.
    pace: usize,
    /// The last step while words wait to be written.
    stepped: Option<Instant>,
    due: Option<Instant>,
    /// Where the sentence being spoken begins, in a reply Kumo speaks, or ends once it was.
    said: Option<usize>,
}

/// A reply as far as it has come.
#[derive(Clone, Copy)]
pub struct Reply<'a> {
    pub text: &'a str,
    /// The byte its newest words begin at.
    pub part: usize,
    /// No more of it will come.
    pub whole: bool,
}

/// Where a reply's written words stand in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// The letters before them. Spaces aren't letters.
    pub before: usize,
    /// Nothing more will be written.
    pub whole: bool,
}

fn letters(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

/// `markdown` with every run of blank lines as one and its line endings as the Markdown reader reads
/// them. The card shows no blank line, and the reader takes far longer over a run than its length.
#[must_use]
pub fn squeezed(markdown: &str) -> String {
    let mut blank = false;
    let kept = |line: &&str| {
        let empty = line.trim_matches([' ', '\t', '\n']).is_empty();
        !(std::mem::replace(&mut blank, empty) && empty)
    };
    let markdown = markdown.replace("\r\n", "\n").replace('\r', "\n");
    markdown.split_inclusive('\n').filter(kept).collect()
}

/// Where the text after the first block of `rest` begins, so letting go of the block rewraps
/// nothing.
/// shortcut: a block too long to read at once is cut at a line or a space, where the lines on the
/// card wrap anew once and the marks around the cut show; carry both over if that is seen.
fn next_block(rest: &str) -> Option<usize> {
    let half = &rest[..rest.floor_char_boundary(READ / 2)];
    let cut = |at: &str| half.rfind(at).map(|start| start + at.len());
    let blank = half.find("\n\n");
    let next = blank.map(|at| rest.len() - rest[at..].trim_start_matches('\n').len());
    next.or_else(|| {
        (rest.len() > READ).then(|| cut("\n").or_else(|| cut(" ")).unwrap_or(half.len()))
    })
}

/// `words` as far as `written` letters, to the end of the word there.
fn revealed(mut words: String, written: usize) -> String {
    let mut seen = 0;
    let end = words.char_indices().find_map(|(at, letter)| {
        let space = letter.is_whitespace();
        seen += usize::from(!space);
        (seen > written && space || seen > written + WORD).then_some(at)
    });
    words.truncate(end.unwrap_or(words.len()));
    words
}

impl Writing {
    /// Writes on in a reply Kumo speaks, whose text ends with the sentence begun at `said`: what
    /// comes before that sentence is written at once, and the sentence at the voice's pace. With
    /// `said` at the text's end no sentence is being spoken, and none of it waits.
    pub fn say(
        &mut self,
        reply: Reply<'_>,
        said: usize,
        now: Instant,
        plain: impl Fn(&str) -> String,
    ) -> (String, Written) {
        if self.said.replace(said) != Some(said) {
            self.start_at(reply.part);
            let past = reply.text.get(self.from..said).unwrap_or_default();
            let past = self.before + letters(&plain(&squeezed(past)));
            self.thousandths = self.thousandths.max(past * 1000);
            self.stepped = None;
        }
        self.write(reply, now, plain)
    }

    /// Lets go of what comes before `part`.
    fn start_at(&mut self, part: usize) {
        if self.from < part {
            self.from = part;
            self.before = self.thousandths.div_ceil(1000);
            self.thousandths = self.before * 1000;
        }
    }

    /// Writes on in the reply and says the newest words written. `plain` takes the marks out.
    pub fn write(
        &mut self,
        Reply { text, part, whole }: Reply<'_>,
        now: Instant,
        plain: impl Fn(&str) -> String,
    ) -> (String, Written) {
        let plain = |text: &str| plain(&squeezed(text));
        self.start_at(part);
        while let Some(end) = next_block(&text[self.from..]) {
            let gone = self.before + letters(&plain(&text[self.from..self.from + end]));
            if self.letters() < gone + KEPT {
                break;
            }
            self.from += end;
            self.before = gone;
        }
        let over = self.said == Some(text.len());
        let rest = &text[self.from..];
        let mut read = rest.floor_char_boundary(READ);
        let mut words = plain(&rest[..read]);
        while read < rest.len() && (over || self.before + letters(&words) <= self.letters()) {
            read = rest.floor_char_boundary(read * 2);
            words = plain(&rest[..read]);
        }
        let lines = words.lines().map(str::trim).filter(|line| !line.is_empty());
        let words = lines.collect::<Vec<_>>().join("\n");
        let here = self.before + letters(&words);
        let mut due = now + CATCH_UP;
        if whole {
            due = *self.due.get_or_insert(due);
        }
        if over {
            self.thousandths = here * 1000;
            self.stepped = None;
        } else {
            self.step(here, rest.len() - read, due, now);
        }
        let written = Written {
            before: self.before,
            whole: whole && self.stepped.is_none(),
        };
        (revealed(words, self.letters() - self.before), written)
    }

    fn step(&mut self, here: usize, unread: usize, due: Instant, now: Instant) {
        let left = millis(due.saturating_duration_since(now).max(TICK));
        let past = millis(self.stepped.map_or(Duration::ZERO, |at| now - at));
        let behind = ((here + unread) * 1000).saturating_sub(self.thousandths);
        let (eased, ease) = (past.min(millis(EASE)), millis(EASE));
        let (least, wanted) = match self.said {
            Some(_) => (SPOKEN_PACE, SPOKEN_PACE),
            None => (PACE, (behind / left).max(PACE)),
        };
        let pace = self.pace.max(least) * (ease - eased) + wanted * eased;
        self.pace = pace.div_ceil(ease);
        self.thousandths = (self.thousandths + self.pace * past).min(here * 1000);
        self.stepped = (self.thousandths < here * 1000 || unread > 0).then_some(now);
    }

    /// The letters written, from the reply's start.
    #[must_use]
    pub fn letters(&self) -> usize {
        self.thousandths / 1000
    }

    /// When to write on, or `None` with nothing left to write.
    #[must_use]
    pub fn next(&self) -> Option<Instant> {
        self.stepped.map(|at| at + TICK)
    }
}

fn millis(time: Duration) -> usize {
    usize::try_from(time.as_millis()).unwrap_or(usize::MAX)
}

/// What a reply nothing speaks has come to, as the card shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It's complete, in words, drawings or both, and its words are all written.
    Said,
    Empty,
    Stopped,
    Failed,
    /// Its pair went before it was complete.
    BrokeOff,
}

impl Outcome {
    /// The outcome of a reply whose run's terminal phase is `ended`, `Done` only once its words are
    /// all written, or `None` while the card waits on it. `came` counts its letters and drawings.
    #[must_use]
    pub fn of(ended: Option<Phase>, came: usize) -> Option<Self> {
        match ended? {
            Phase::Failed => Some(Self::Failed),
            Phase::Interrupted => Some(Self::Stopped),
            _ if came > 0 => Some(Self::Said),
            _ => Some(Self::Empty),
        }
    }

    /// What says it in place of the reply's words.
    #[must_use]
    pub fn word(self) -> Option<Text> {
        match self {
            Self::Said => None,
            Self::Empty => Some(Text::PeekReplyEmpty),
            Self::Stopped => Some(Text::ChatStopped),
            Self::Failed => Some(Text::PeekReplyFailed),
            Self::BrokeOff => Some(Text::ChatBrokeOff),
        }
    }

    /// How the peek's turn ends on it, after `letters` were written.
    #[must_use]
    pub fn ending(self, letters: usize) -> Ending {
        match self {
            Self::Said if letters == 0 => Ending::Dropped,
            Self::Said => {
                let seconds = u64::try_from(letters / LETTERS_A_SECOND).unwrap_or(u64::MAX);
                let time = NOTICE.saturating_add(Duration::from_secs(seconds));
                Ending::Read(time.clamp(FAILED_LINGER, LONGEST))
            }
            Self::Empty | Self::Stopped => Ending::Read(FAILED_LINGER),
            Self::Failed | Self::BrokeOff => Ending::Failed,
        }
    }
}

#[cfg(test)]
#[path = "reply_tests.rs"]
mod tests;
