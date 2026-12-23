//! The answer to a hold on the bare peek. Its speech holds the peek's turn as shell-core's
//! `owner::answered_ending` decides. A reply nothing speaks shows on the card, ends the turn as its
//! `Outcome` says, and is announced once, whole, when it's complete.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Instant;

use kumochi_protocol::message::{Phase, RunId, ThreadId};
use kumochi_shell_core::link::Session;
use kumochi_shell_core::presence::wanted::{Ending, Event as SurfaceEvent, PeekEvent};
use kumochi_shell_core::runs::Shown;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::owner;
use kumochi_shell_core::voice::reply::{Excerpt, Outcome};

use super::peek::Peek;
use super::{Announcement, Next, Owed, Scenes, Shell};
use crate::platform::chat_view::plain;
use crate::words::catalog;

/// How much of a reply's Markdown is read for the card, which holds far less.
const READ: usize = 1024;

/// The run that took the last hold over, on its pair.
#[derive(Default)]
pub(super) struct Answered {
    pair: u64,
    run: RunId,
    thread: Option<ThreadId>,
    speaks: Option<bool>,
    ended: Option<Phase>,
    words: Option<Excerpt>,
    /// None while it holds the peek's turn.
    outcome: Option<Outcome>,
    /// The peek closed on its outcome.
    closed: bool,
    /// Kept while the announcement may be said; none before it's owed.
    told: Option<Arc<()>>,
}

impl Answered {
    /// What the card says in the state's place, and whether the reply goes on in Chat. A failure
    /// has its own line, and so has the connection.
    pub(super) fn card(&self) -> Option<(Cow<'_, str>, bool)> {
        match self.outcome {
            _ if self.closed => None,
            Some(Outcome::Failed | Outcome::BrokeOff) => None,
            Some(outcome) if let Some(word) = outcome.word() => {
                Some((Cow::Owned(catalog().get(word)), false))
            }
            _ => (self.words.as_ref()).map(|words| (Cow::Borrowed(&*words.text), words.cut)),
        }
    }
}

/// The beginning of `shown`'s newest words: what follows its last work, once that says anything.
fn excerpt(shown: &Shown) -> Option<Excerpt> {
    (0..=shown.turn.groups().len()).rev().find_map(|part| {
        let (text, _) = shown.part(part);
        let read = &text[..text.floor_char_boundary(READ)];
        let words = Excerpt::of(&plain(read)).or_else(|| Excerpt::of(read))?;
        Some(Excerpt {
            cut: words.cut || read.len() < text.len(),
            ..words
        })
    })
}

impl Shell {
    /// `run` took the hold over, on the open pair or none.
    pub(super) fn hold_answered(&mut self, run: RunId) -> bool {
        self.hold.answered = (self.session.as_ref())
            .filter(|session| session.open())
            .map(|session| Answered {
                pair: session.generation(),
                run,
                thread: self.chat.runs().thread(),
                ..Answered::default()
            });
        self.hold.answered.is_some()
    }

    /// Follows the answer to the last hold, with the run state just applied if any: ends the
    /// peek's turn it holds, keeps its words for the card, and owes its one announcement.
    pub(super) fn answer_settle(&mut self, state: Option<(RunId, Phase)>, now: Instant) {
        let Some(mut answer) = self.hold.answered.take() else {
            return;
        };
        let pair = (self.session.as_ref())
            .filter(|session| session.generation() == answer.pair && session.open());
        let runs = self.chat.runs();
        let shown = runs.shown().filter(|shown| shown.run == answer.run);
        answer.speaks = answer.speaks.or(shown.and_then(|shown| shown.speaks));
        if let Some((_, phase)) = state.filter(|(run, phase)| {
            *run == answer.run && matches!(phase, Phase::Done | Phase::Failed | Phase::Interrupted)
        }) {
            answer.ended = Some(phase);
        }
        if answer.speaks == Some(true) {
            drop(runs);
            let level = pair
                .and_then(Session::frontier)
                .filter(|level| level.run == answer.run);
            match owner::answered_ending(level, answer.ended) {
                Some(ending) => self.peek_event(PeekEvent::TurnEnded(ending), now),
                None => self.hold.answered = Some(answer),
            }
            return;
        }
        let (hosted, held) = (self.peek.as_ref()).map_or((false, false), Peek::shows);
        answer.closed |= answer.outcome.is_some() && !held;
        let words = shown.and_then(excerpt);
        let (outcome, left) = if pair.is_none() {
            let whole = !matches!(
                answer.outcome,
                None | Some(Outcome::Full | Outcome::BrokeOff)
            );
            (Some(Outcome::BrokeOff), whole || answer.closed)
        } else {
            let ended = (answer.ended)
                .filter(|phase| *phase != Phase::Done || !runs.state_ended(answer.run));
            let drawn =
                matches!(&self.scenes, Scenes::Drawn(drawings) if drawings.presenter().drawn());
            let cleared = answer.words.is_some() && words.is_none();
            (
                Outcome::of(ended, words.as_ref(), drawn),
                cleared || runs.thread() != answer.thread,
            )
        };
        if left || (hosted && (words.is_some() || outcome.is_some())) {
            drop(runs);
            if answer.outcome.is_none() {
                self.peek_event(PeekEvent::TurnEnded(Ending::Dropped), now);
            }
            return;
        }
        // The main chat's failure says its own cause, and Chat says what came after the card.
        let main = self.prefs.view().map(|view| view.main_thread);
        let word = (outcome.and_then(Outcome::word)).filter(|word| {
            !answer.closed && (*word != Text::PeekReplyFailed || answer.thread != main)
        });
        if answer.told.is_none()
            && let Some(said) = match word {
                Some(word) => Some(catalog().get(word)),
                None => (shown.filter(|_| outcome == Some(Outcome::Said) && words.is_some()))
                    .map(|shown| plain(&shown.text)),
            }
        {
            let live = answer.told.insert(Arc::new(()));
            let said = Announcement::reply(said, live);
            self.owed.push(Owed::Next(Next::Announce(said)));
        }
        drop(runs);
        answer.words = words;
        let before = std::mem::replace(&mut answer.outcome, outcome);
        if let Some(outcome) = outcome.filter(|_| !answer.closed && before != outcome) {
            let ending = outcome.ending(answer.words.as_ref());
            if outcome == Outcome::Failed && self.hold.failed(now).is_none() {
                self.hold.failed = word.map(|word| (now, word));
            }
            match (before, word) {
                (None, _) => self.peek_event(PeekEvent::TurnEnded(ending), now),
                (Some(_), Some(_)) => self.peek_event(PeekEvent::Failed(now), now),
                (Some(_), None) => {}
            }
        }
        self.hold.answered = Some(answer);
    }

    /// The second line's word on the last answer: that it broke off, under the connection's status,
    /// or that its marks were skipped.
    pub(super) fn answer_line(&self) -> Option<Text> {
        (self.hold.answered.as_ref())
            .filter(|answer| !answer.closed && answer.outcome == Some(Outcome::BrokeOff))
            .and_then(|_| Outcome::BrokeOff.word())
            .or_else(|| self.marks_line())
    }

    fn peek_event(&mut self, event: PeekEvent, now: Instant) {
        self.surface(SurfaceEvent::Peek(event), now);
    }
}

#[cfg(test)]
#[path = "reply_tests.rs"]
mod tests;
