//! The answer to a hold on the bare peek. Its speech holds the peek's turn as shell-core's
//! `owner::answered_ending` decides, with the sentence being said written on the card at the voice's
//! pace. A reply nothing speaks is written out on the card, ends the turn
//! as its `Outcome` says, and is announced once, whole, when it's complete.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Instant;

use kumochi_protocol::message::{GestureId, Phase, RunId, ThreadId};
use kumochi_shell_core::link::Session;
use kumochi_shell_core::presence::wanted::{Ending, Event as SurfaceEvent, PeekEvent};
use kumochi_shell_core::runs::Shown;
use kumochi_shell_core::speaker::Frontier;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::owner;
use kumochi_shell_core::voice::reply::{Outcome, Reply, Writing, Written, squeezed};

use super::peek::Peek;
use super::{Announcement, Next, Owed, Scenes, Shell};
use crate::platform::chat_view::plain;
use crate::words::catalog;

/// The run that took the last hold over, on its pair.
#[derive(Default)]
pub(super) struct Answered {
    pair: u64,
    run: RunId,
    thread: Option<ThreadId>,
    speaks: Option<bool>,
    ended: Option<Phase>,
    writing: Writing,
    /// The written words the card may show.
    words: Option<(String, Written)>,
    /// The wake asked for to write on.
    wake: Option<Instant>,
    /// None while it holds the peek's turn.
    outcome: Option<Outcome>,
    /// The peek closed on its outcome.
    closed: bool,
    /// Kept while the announcement may be said; none before it's owed.
    told: Option<Arc<()>>,
}

impl Answered {
    /// The line that takes the words' place on the card. A failure has its own line, and so has the
    /// connection.
    pub(super) fn word(&self) -> Option<Text> {
        (self.outcome.filter(|_| !self.closed))
            .filter(|outcome| matches!(outcome, Outcome::Empty | Outcome::Stopped))
            .and_then(Outcome::word)
    }

    /// The words the card shows in the state's place, and how much of them is written.
    pub(super) fn words(&self) -> Option<(Cow<'_, str>, Written)> {
        (self.words.as_ref())
            .filter(|_| !self.closed && matches!(self.outcome, None | Some(Outcome::Said)))
            .map(|(words, written)| (Cow::Borrowed(&**words), *written))
    }

    /// Its pair, while that is the open one.
    fn open_on<'a>(&self, session: Option<&'a Session>) -> Option<&'a Session> {
        session.filter(|session| session.generation() == self.pair && session.open())
    }

    /// Whether Kumo speaks it.
    pub(super) fn spoken(&self) -> bool {
        self.speaks == Some(true)
    }

    /// Whether Kumo still has some of it to speak, also in a pause between its sentences.
    pub(super) fn unsaid(&self) -> bool {
        self.spoken() && self.outcome.is_none()
    }

    /// The wake to ask for while words wait to be written, unless one is still to come.
    fn wakes(&mut self, now: Instant) -> Option<Instant> {
        let at = self.writing.next().filter(|_| self.outcome.is_none())?;
        let due = self.wake.is_none_or(|wake| wake <= now);
        due.then(|| *self.wake.insert(at))
    }
}

/// Where `shown`'s newest words begin: after its last work, once that says anything.
fn newest(shown: &Shown) -> Option<usize> {
    let part = (0..=shown.turn.groups().len())
        .rev()
        .find(|part| !shown.part(*part).0.trim().is_empty())?;
    Some(shown.turn.part(part).start)
}

/// Writes `shown` on in the sentence the voice last started at `level`, or at once to its end when
/// its sound is over. The turn's `ending` is `Spoken` once all of the reply was heard.
fn say(
    writing: &mut Writing,
    shown: &Shown,
    level: Frontier,
    ending: Option<Ending>,
    now: Instant,
) -> Option<(String, Written)> {
    let over = level.finished >= level.started;
    let said = shown.pacing.sentence(level.started?)?;
    let [start, end] = [said.start, said.end].map(|at| shown.text.floor_char_boundary(at));
    let part = (0..=shown.turn.groups().len())
        .rev()
        .map(|part| shown.turn.part(part).start)
        .find(|part| *part <= start)?;
    let reply = Reply {
        text: &shown.text[..end],
        part,
        whole: ending == Some(Ending::Spoken),
    };
    (start < end).then(|| writing.say(reply, if over { end } else { start }, now, plain))
}

impl Shell {
    /// Why the screen was left out of the hold whose answer the peek shows: the hold is gone by
    /// then, and its reason stays readable while the card has that answer, coming or said, on
    /// its open pair. An answer that was stopped, failed, came back empty or broke off says that
    /// instead, and the reason doesn't come back.
    pub(super) fn answer_reason(&self) -> Option<(GestureId, Text)> {
        let answer = (self.hold.answered.as_ref()).filter(|answer| {
            !answer.closed
                && matches!(answer.outcome, None | Some(Outcome::Said))
                && answer.open_on(self.session.as_ref()).is_some()
        })?;
        self.chat.runs().answer_screen_reason(answer.run)
    }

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
        let (hosted, held) = (self.peek.as_ref()).map_or((false, false), Peek::shows);
        self.hold.covered |= hosted;
        let Some(mut answer) = self.hold.answered.take() else {
            return;
        };
        let runs = self.chat.runs();
        let shown = runs.shown().filter(|shown| shown.run == answer.run);
        answer.speaks = answer.speaks.or(shown.and_then(|shown| shown.speaks));
        if let Some((_, phase)) = state.filter(|(run, phase)| {
            *run == answer.run && matches!(phase, Phase::Done | Phase::Failed | Phase::Interrupted)
        }) {
            answer.ended = Some(phase);
        }
        if answer.spoken() {
            drop(runs);
            return self.answer_spoken(answer, now);
        }
        let pair = answer.open_on(self.session.as_ref());
        answer.closed |= answer.outcome.is_some() && !held;
        let said = answer.words.is_some();
        let complete = answer.ended == Some(Phase::Done) && !runs.state_ended(answer.run);
        let words = shown.and_then(|shown| {
            let part = newest(shown)?;
            let words = answer.words.take_if(|_| answer.outcome.is_some());
            Some(words.unwrap_or_else(|| {
                let reply = Reply {
                    text: &shown.text,
                    part,
                    whole: complete,
                };
                answer.writing.write(reply, now, plain)
            }))
        });
        let (outcome, left) = if pair.is_none() {
            let whole = match answer.outcome {
                None => answer.told.is_some(),
                outcome => outcome != Some(Outcome::BrokeOff),
            };
            (Some(Outcome::BrokeOff), whole || answer.closed)
        } else {
            let written = words.as_ref().is_none_or(|(_, written)| written.whole);
            let ended =
                (answer.ended).filter(|phase| *phase != Phase::Done || (complete && written));
            let drawn =
                matches!(&self.scenes, Scenes::Drawn(drawings) if drawings.presenter().drawn());
            let cleared = said && words.is_none();
            (
                Outcome::of(ended, usize::from(words.is_some() || drawn)),
                cleared || runs.thread() != answer.thread,
            )
        };
        if left || (self.hold.covered && (words.is_some() || outcome.is_some())) {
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
                None => (shown.filter(|_| complete && words.is_some()))
                    .map(|shown| plain(&squeezed(&shown.text))),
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
            let ending = outcome.ending(answer.writing.letters());
            if outcome == Outcome::Failed && self.hold.failed(now).is_none() {
                self.hold.failed = word.map(|word| (now, word));
            }
            match (before, word) {
                (None, _) => self.peek_event(PeekEvent::TurnEnded(ending), now),
                (Some(_), Some(_)) => self.peek_event(PeekEvent::Failed(now), now),
                (Some(_), None) => {}
            }
        }
        let wake = answer.wakes(now).map(Next::Wake);
        self.owed.extend(wake.map(Owed::Next));
        self.hold.answered = Some(answer);
    }

    /// Follows a spoken answer: writes the sentence being said while the peek is open, and ends the
    /// turn, and the words with it unless all of it was heard. Those stay through the linger.
    fn answer_spoken(&mut self, mut answer: Answered, now: Instant) {
        let peek = self.peek.as_ref();
        let open = peek.is_some_and(Peek::asks_open);
        let pair = answer.open_on(self.session.as_ref());
        if answer.outcome.is_some() {
            answer.closed |= !peek.is_some_and(|peek| peek.shows().1);
            if pair.is_some() && !self.hold.covered {
                self.hold.answered = Some(answer);
            }
            return;
        }
        let level = (pair.and_then(Session::frontier)).filter(|level| level.run == answer.run);
        let ending = owner::answered_ending(level, answer.ended);
        if self.hold.covered || !matches!(ending, None | Some(Ending::Spoken)) {
            answer.words = None;
        } else if open {
            let runs = self.chat.runs();
            let shown = runs.shown().filter(|shown| shown.run == answer.run);
            // The level is only read here: Chat's own settle feeds it to the run's pacing.
            answer.words = shown
                .zip(level)
                .and_then(|(shown, level)| say(&mut answer.writing, shown, level, ending, now));
            drop(runs);
            if answer.words.is_some() {
                let wake = answer.wakes(now).map(Next::Wake);
                self.owed.extend(wake.map(Owed::Next));
            }
        }
        if open && ending == Some(Ending::Spoken) && answer.words.is_some() {
            answer.outcome = Some(Outcome::Said);
        }
        if ending.is_none() || answer.outcome.is_some() {
            self.hold.answered = Some(answer);
        }
        if let Some(ending) = ending {
            self.peek_event(PeekEvent::TurnEnded(ending), now);
        }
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
