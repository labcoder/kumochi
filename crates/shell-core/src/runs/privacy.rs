use super::{ClearChatUpdate, EraseUpdate, Runs};
use crate::link::{LinkEvent, LinkState};
use crate::voice;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivacyUpdate {
    Clear(ClearChatUpdate),
    Erase(EraseUpdate),
}

impl Runs {
    /// Applies privacy receipts and drops held words before a loss can restore them.
    pub fn apply_privacy(
        &mut self,
        voice: &mut voice::State,
        event: &LinkEvent,
    ) -> Option<PrivacyUpdate> {
        match *event {
            LinkEvent::MainChatCleared {
                generation,
                request,
                thread,
                outcome,
            } => {
                let update = self.main_chat_cleared(generation, request, thread, outcome)?;
                if let ClearChatUpdate::CleanupPending { thread, .. } = update {
                    voice.discard_thread_recovery(thread);
                }
                Some(PrivacyUpdate::Clear(update))
            }
            LinkEvent::ProfileErase {
                generation,
                request,
                state,
                maintenance,
            } => {
                let update = self.profile_erased(generation, request, state, maintenance)?;
                if update == EraseUpdate::Restarting {
                    voice.forget_recovery();
                }
                Some(PrivacyUpdate::Erase(update))
            }
            LinkEvent::State(LinkState::Restarting) => {
                voice.forget_recovery();
                None
            }
            LinkEvent::State(_) => {
                self.discard_unconfirmed_voice_recovery(voice);
                None
            }
            _ => None,
        }
    }

    /// An unanswered privacy request may have committed before its receipt was lost.
    pub(crate) fn discard_unconfirmed_voice_recovery(&self, voice: &mut voice::State) {
        if self.erase.pending() {
            voice.forget_recovery();
        } else if let Some(thread) = self.unconfirmed_main_chat_clear() {
            voice.discard_thread_recovery(thread);
        }
    }
}
