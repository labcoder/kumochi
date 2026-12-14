//! Turns sent from a box under input custody, which holds their words until its own rules settle
//! them. `Runs` keeps only what Retry needs.

use kumochi_protocol::message::{AudioSession, DataToBrain};

use super::{Refused, Runs, TaskReplacement};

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
}
