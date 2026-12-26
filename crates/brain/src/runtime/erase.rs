//! Delete everything's live phase (OSC-917): the fence, the store's check, the marker, then the
//! answer. Once the marker may be made the brain stops serving and exits through Quit. The next
//! start finishes the local erase; the live brain does not sign out with providers.

use std::path::Path;

use kumochi_protocol::message::{ControlToShell, EraseState};
use tokio::time::Instant;

use super::{Brain, close_wait};
use crate::coordinator::{Effect, EraseKey, StoreOp};
use crate::erase::Models;
use crate::platform::SessionLock;
use crate::voice::installer::Installer;

/// The brain's side of Delete everything.
#[derive(Debug, Default)]
pub(super) struct Live {
    /// An erase that ended serving.
    ending: Option<Instant>,
    /// The connection whose one request was used, refused or not.
    pub(super) asked: Option<u64>,
    /// The folders a maintenance start erases, when the profile's are those, so a recorded erase
    /// can end; the live check reads the same settings folder the start does.
    pub(super) roots: Option<crate::erase::Profile>,
    /// The `Complete` this process's maintenance start reached, owed to its first connection.
    receipt: Option<EraseState>,
}

impl Live {
    pub(super) fn new(local: &Path) -> Self {
        Self {
            roots: crate::startup::erase_roots(local).ok(),
            ..Self::default()
        }
    }
}

fn answer(request: u32, state: EraseState) -> Vec<Effect> {
    vec![Effect::Control(ControlToShell::ProfileErase {
        request: Some(request),
        state,
    })]
}

impl Brain {
    /// The shell asked to delete everything: Failed where the credential store can't list what an
    /// erase must find or the folders aren't the ones a start erases, then the open vault's
    /// refusal: Failed with none open and `TooOld` for v5, whose credentials may be a copied
    /// profile's too (OSC-1345, OSC-1352), then `SettingsUnreadable` when the models are to be kept
    /// while the settings that list them can't be read, Busy while network work, credential-issuing
    /// work or a key paste is under way, otherwise fenced and sent to the store. Each connection
    /// gets one request, so a refused one isn't retried on it.
    pub(super) fn erase_profile(&mut self, request: u32, models: Models) -> Vec<Effect> {
        if self.erase.asked.replace(self.epoch) == Some(self.epoch) {
            return answer(request, EraseState::Busy);
        }
        // The platform first: without custody a fresh vault is v5, yet nothing is erasable there.
        let Some(roots) = self
            .erase
            .roots
            .as_ref()
            .filter(|_| crate::platform::credential::LISTS_NAMES)
        else {
            return answer(request, EraseState::Failed);
        };
        if let Some(refused) = self.account.opened().erase_refusal() {
            return answer(request, refused);
        }
        // An erase that couldn't finish is never recorded; one that removes the models can be.
        if models == Models::Keep
            && !crate::erase::can_keep_models(
                &self.profile,
                roots.settings.dir(self.profile.data_dir()),
            )
        {
            return answer(request, EraseState::SettingsUnreadable);
        }
        let key = EraseKey {
            epoch: self.epoch,
            request,
            models,
        };
        if self.filing.pending()
            || self.account.connections.pasting()
            || self.voice_fetching()
            || !self.coordinator.fence_erase(key)
        {
            return answer(request, EraseState::Busy);
        }
        // Credential-issuing work queued or out keeps it Busy; once fenced, none starts.
        if !self.account.fence_issuing() {
            self.coordinator.release_erase();
            return answer(request, EraseState::Busy);
        }
        let held = self.voice_op(Installer::hold_fetches, None);
        debug_assert!(held.is_ok(), "applying without a shell can't fail");
        vec![
            Effect::RetirePreviews { thread: None },
            Effect::Store(StoreOp::EraseAdmits { key }),
        ]
    }

    /// An erase that wasn't recorded lets its fence go: turns, asks and network work start again.
    fn release_erase(&mut self) {
        self.coordinator.release_erase();
        drop(self.account.release_issuing());
        let released = self.voice_op(Installer::release_fetches, None);
        debug_assert!(released.is_ok(), "applying without a shell can't fail");
    }

    /// The store's check. Only an admitted one records the erase; anything else lets the fence
    /// go. The fence goes with its connection too, so a check that outlived it is stale.
    pub(super) fn erase_checked(
        &mut self,
        key: EraseKey,
        admitted: Option<bool>,
    ) -> Option<Vec<Effect>> {
        if self.coordinator.erasing() != Some(key) || self.erase.ending.is_some() {
            return None;
        }
        let state = match admitted {
            Some(true) => return Some(self.record_erase(key)),
            Some(false) => EraseState::Busy,
            None => EraseState::Failed,
        };
        self.release_erase();
        Some(answer(key.request, state))
    }

    /// A connection ended: an erase it fenced and didn't record is dropped, never replayed.
    pub(super) fn drop_unrecorded_erase(&mut self) {
        if self.erase.ending.is_none() && self.erase_fenced() {
            self.release_erase();
        }
    }

    /// Makes the marker before anything answers. A marker that failed and is read as absent lets
    /// the fence go with Failed; one that may still have been made keeps it and ends serving with
    /// Restarting, so the next start decides.
    fn record_erase(&mut self, key: EraseKey) -> Vec<Effect> {
        self.record_erase_by(key, crate::erase::mark_profile)
    }

    /// [`Self::record_erase`] with the marker made by `mark`; tests pass failing ones.
    pub(super) fn record_erase_by(
        &mut self,
        key: EraseKey,
        mark: impl FnOnce(&SessionLock, Models) -> Result<(), crate::platform::Untrusted>,
    ) -> Vec<Effect> {
        let deadline = Instant::now() + close_wait();
        if let Err(error) = mark(&self.profile, key.models) {
            if matches!(crate::erase::owed_profile(&self.profile), Ok(None)) {
                tracing::warn!(?error, "the erase couldn't be recorded");
                self.release_erase();
                return answer(key.request, EraseState::Failed);
            }
            tracing::error!(
                ?error,
                "the erase may be recorded; this brain stops serving"
            );
            self.late_speech.stop();
            self.erase.ending = Some(deadline);
            return answer(key.request, EraseState::Restarting);
        }
        tracing::info!("the erase is recorded; this brain exits");
        self.late_speech.stop();
        self.account.retire_after_erase();
        self.claude.stop();
        self.erase.ending = Some(deadline);
        answer(key.request, EraseState::Restarting)
    }

    /// The `Complete` a maintenance start reached, for the first connection only.
    pub(super) fn erase_receipt(&mut self) -> Option<ControlToShell> {
        Some(ControlToShell::ProfileErase {
            request: None,
            state: self.erase.receipt.take()?,
        })
    }

    /// Owes `complete` to the first shell that connects.
    pub(crate) fn owe_erase_receipt(&mut self, complete: EraseState) {
        self.erase.receipt = Some(complete);
    }

    /// An erase is fenced or recorded, so nothing starts network work it can't take back.
    pub(super) fn erase_fenced(&self) -> bool {
        self.coordinator.erasing().is_some()
    }

    /// The erase ended serving: the Quit's deadline.
    pub(crate) fn erase_ended(&self) -> Option<Instant> {
        self.erase.ending
    }
}
