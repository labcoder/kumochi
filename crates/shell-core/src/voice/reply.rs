//! The part of a hold's unspoken reply the peek's card shows, and how long that takes to read.

use std::fmt;
use std::time::Duration;

use kumochi_protocol::message::Phase;

use crate::presence::wanted::{Ending, FAILED_LINGER};
use crate::strings::Text;

/// What the card's two lines hold at the default text size, in Latin letters.
const CARD: usize = 80;
/// Time to notice the words, before reading them.
const NOTICE: Duration = Duration::from_secs(2);
const LETTERS_A_SECOND: usize = 12;
/// A cut reply's time: its words, the way to the rest, and choosing to follow it.
const CUT: Duration = Duration::from_secs(12);

/// A reply's beginning on one line, cut at a word to what the card holds.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Excerpt {
    pub text: String,
    /// The reply goes on past the card, so no later text changes what shows.
    pub cut: bool,
}

impl fmt::Debug for Excerpt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Excerpt")
            .field("text_len", &self.text.len())
            .field("cut", &self.cut)
            .finish()
    }
}

impl Excerpt {
    /// The beginning of `reply`, its marks already gone; none while it has no words.
    #[must_use]
    pub fn of(reply: &str) -> Option<Self> {
        let (mut text, mut used) = (String::new(), 0);
        for word in reply.split_whitespace() {
            let before = text.len();
            if before > 0 {
                text.push(' ');
                used += 1;
            }
            for letter in word.chars() {
                used += width(letter);
                if used > CARD {
                    // A word longer than half the card, as in a script without spaces, is cut inside.
                    if before * 2 > text.len() {
                        text.truncate(before);
                    }
                    text.push('…');
                    return Some(Self { text, cut: true });
                }
                text.push(letter);
            }
        }
        (!text.is_empty()).then_some(Self { text, cut: false })
    }

    /// How long the card stays once these words won't change.
    #[must_use]
    pub fn reading(&self) -> Duration {
        if self.cut {
            return CUT;
        }
        let letters: usize = self.text.chars().map(width).sum();
        let seconds = u64::try_from(letters.div_ceil(LETTERS_A_SECOND)).unwrap_or(u64::MAX);
        NOTICE
            .saturating_add(Duration::from_secs(seconds))
            .clamp(FAILED_LINGER, CUT)
    }
}

/// What a reply nothing speaks has come to, as the card shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It's still being written, past what the card holds.
    Full,
    /// It's complete, in words, drawings or both.
    Said,
    Empty,
    Stopped,
    Failed,
    /// Its pair went before it was complete.
    BrokeOff,
}

impl Outcome {
    /// The outcome of a reply with `words` so far, or `None` while the card waits on it. `ended` is
    /// its run's terminal phase, `Done` only once its text is all in too.
    #[must_use]
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether a drawing shows, which the shell reads from its presenter"
    )]
    pub fn of(ended: Option<Phase>, words: Option<&Excerpt>, drawn: bool) -> Option<Self> {
        match (ended, words) {
            (Some(Phase::Failed), _) => Some(Self::Failed),
            (Some(Phase::Interrupted), _) => Some(Self::Stopped),
            (Some(_), None) if !drawn => Some(Self::Empty),
            (Some(_), _) => Some(Self::Said),
            (None, words) => words.is_some_and(|words| words.cut).then_some(Self::Full),
        }
    }

    /// What says it in place of the reply's words.
    #[must_use]
    pub fn word(self) -> Option<Text> {
        match self {
            Self::Full | Self::Said => None,
            Self::Empty => Some(Text::PeekReplyEmpty),
            Self::Stopped => Some(Text::ChatStopped),
            Self::Failed => Some(Text::PeekReplyFailed),
            Self::BrokeOff => Some(Text::ChatBrokeOff),
        }
    }

    /// How the peek's turn ends on it.
    #[must_use]
    pub fn ending(self, words: Option<&Excerpt>) -> Ending {
        match self {
            Self::Full | Self::Said => words.map_or(Ending::Dropped, |w| Ending::Read(w.reading())),
            Self::Empty | Self::Stopped => Ending::Read(FAILED_LINGER),
            Self::Failed | Self::BrokeOff => Ending::Failed,
        }
    }
}

/// East Asian letters and emoji are drawn about twice as wide as Latin ones.
fn width(letter: char) -> usize {
    if letter >= '\u{2E80}' { 2 } else { 1 }
}

#[cfg(test)]
#[path = "reply_tests.rs"]
mod tests;
