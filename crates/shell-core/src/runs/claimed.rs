//! Turns sent from a box under input custody, which holds their words until its own rules settle
//! them. `Runs` keeps only what Retry needs.

use kumochi_protocol::message::{
    AudioSession, DataToBrain, Phase, RunId, RunOrigin, ThreadId, UserError,
};

use super::{RECONNECT, Refused, Runs, TaskReplacement, UNKEPT};
use crate::custody::{End, Facts, Heard};
use crate::presence::typing::Admission;

impl Runs {
    /// Sends `text` as [`Runs::submit_with_audio`] does, or as the replacement `consent`
    /// confirms, and returns its turn. Custody holds the words from here: a refusal or an unkept
    /// end gives nothing back through [`Runs::refused`] or `Applied::restore`.
    ///
    /// # Errors
    /// [`Refused`] says why the turn wasn't sent.
    pub fn submit_claimed(
        &mut self,
        text: &str,
        audio: AudioSession,
        consent: Option<TaskReplacement>,
        send: impl FnOnce(DataToBrain) -> bool,
    ) -> Result<u32, Refused> {
        match consent {
            Some(offer) => self.confirm_task_replacement(offer, text, audio, send)?,
            None => self.submit_with_audio(text, audio, send)?,
        }
        if let Some(sent) = self.submitted.back_mut() {
            sent.claimed = true;
        }
        Ok(self.turns_sent)
    }

    /// Whether [`Runs::submit_claimed`] would send `text` now, as the replacement `consent`
    /// confirms when given, changing nothing. Read before a send cuts speech, so a refused one
    /// stops none.
    ///
    /// # Errors
    /// [`Refused`] says why the turn wouldn't be sent.
    pub fn check_claimed(
        &self,
        text: &str,
        consent: Option<&TaskReplacement>,
    ) -> Result<(), Refused> {
        let Some(offer) = consent else {
            return self.check_draft(text);
        };
        if !self.replacement_matches(offer)
            || offer.draft.as_str() != text
            || self.next_turn(text)? != offer.turn
        {
            return Err(Refused::Busy);
        }
        Ok(())
    }

    /// What a box press reads from `Runs` now, beside the pair's `admission` and the tasks whose
    /// card needs the user.
    pub fn facts<'a>(&self, admission: Admission, needs_you: &'a [ThreadId]) -> Facts<'a> {
        Facts {
            pair: self.connection,
            admission,
            main: self.main,
            turn: self.turns_sent.saturating_add(1),
            working: self.hold_warning(),
            needs_you,
        }
    }

    /// `pair`'s run state as custody hears it: the one place a failure is split into the ends
    /// that bring a claimed turn's words home and the ones its run or Retry keeps.
    pub fn heard(
        pair: u64,
        run: RunId,
        thread: ThreadId,
        phase: Phase,
        error: Option<&UserError>,
        origin: Option<RunOrigin>,
    ) -> Option<Heard> {
        let end = match phase {
            Phase::Thinking => {
                let Some(RunOrigin::Typed { turn }) = origin else {
                    return None;
                };
                return Some(Heard::Named {
                    pair,
                    turn,
                    run,
                    thread,
                });
            }
            Phase::Answering => return Some(Heard::Answering { pair, run, thread }),
            Phase::Listening | Phase::Transcribing => return None,
            Phase::Done => End::Done,
            Phase::Interrupted => End::Other,
            Phase::Failed => match error.map(UserError::key) {
                Some(key) if UNKEPT.contains(&key) => End::Unkept,
                Some(key) if RECONNECT.contains(&key) => End::SignIn,
                _ => End::Other,
            },
        };
        Some(Heard::Ended {
            pair,
            run,
            thread,
            end,
        })
    }
}
