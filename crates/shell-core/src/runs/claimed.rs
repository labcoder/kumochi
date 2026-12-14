//! The words of sent turns that input custody may still bring home. Kept apart from the
//! selection-bound submissions, so neither a switch nor a newer send from another conversation
//! takes them, and given back only by turn, once.

use std::fmt;

use kumochi_protocol::message::{AudioSession, Content, DataToBrain, RunId, ThreadId};

use super::{Refused, Runs, TaskReplacement};

/// One claimed turn's words, until its run answers or ends, or the turn is returned or let go.
pub(super) struct Claimed {
    pair: Option<u64>,
    turn: u32,
    run: Option<RunId>,
    thread: Option<ThreadId>,
    text: Content,
}

impl fmt::Debug for Claimed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Claimed")
            .field("pair", &self.pair)
            .field("turn", &self.turn)
            .field("run", &self.run)
            .field("thread", &self.thread)
            .field("text_len", &self.text.len())
            .finish()
    }
}

impl Runs {
    /// Sends `text` as [`Runs::submit_with_audio`] does, or as the replacement `consent`
    /// confirms, and keeps its words for custody under the turn it returns.
    ///
    /// # Errors
    /// [`Refused`] says why the turn wasn't sent; nothing is kept then.
    pub fn submit_claimed(
        &mut self,
        text: &str,
        audio: AudioSession,
        consent: Option<TaskReplacement>,
        send: impl FnOnce(DataToBrain) -> bool,
    ) -> Result<u32, Refused> {
        let thread = self.thread();
        match consent {
            Some(offer) => self.confirm_task_replacement(offer, text, audio, send)?,
            None => self.submit_with_audio(text, audio, send)?,
        }
        self.claimed.push(Claimed {
            pair: self.connection,
            turn: self.turns_sent,
            run: None,
            thread,
            text: text.into(),
        });
        Ok(self.turns_sent)
    }

    /// The words of `pair`'s claimed `turn`, given back once, whatever is selected or was sent
    /// since.
    pub fn returned(&mut self, pair: u64, turn: u32) -> Option<Content> {
        let at = self
            .claimed
            .iter()
            .position(|c| c.pair == Some(pair) && c.turn == turn)?;
        Some(self.claimed.remove(at).text)
    }

    /// Custody no longer brings claimed `turn` home.
    pub fn dispose(&mut self, turn: u32) {
        self.claimed.retain(|c| c.turn != turn);
    }

    pub(super) fn claimed_named(&mut self, turn: u32, run: RunId) {
        if let Some(claimed) = self
            .claimed
            .iter_mut()
            .find(|c| c.turn == turn && c.run.is_none())
        {
            claimed.run = Some(run);
        }
    }

    /// `run` answers or ended: its words are the brain's now, or custody has already taken them.
    pub(super) fn claimed_settled(&mut self, run: RunId) {
        self.claimed.retain(|c| c.run != Some(run));
    }

    /// `thread` was deleted or cleared: its turns' words are gone with it.
    pub(in crate::runs) fn claimed_dropped(&mut self, thread: ThreadId) {
        self.claimed.retain(|c| c.thread != Some(thread));
    }
}
