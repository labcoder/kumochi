//! Settings changes on the brain's side: one write in flight off the core loop, and exactly
//! one answer per change, in order, to the connection that sent it. A change outlives its
//! connection: it's still written while no shell is connected and during Quit, and a later
//! connection only hears the settled settings, never an answer meant for another shell.

use std::path::Path;

use kumochi_protocol::message::{ControlToShell, ErrorKey, ModelChoice, SettingsOp, VoiceView};
use kumochi_protocol::voice::VoicePart;
use tokio::task::{JoinError, JoinHandle};

use super::{Brain, Full, Link, Stage, controls::Registration};
use crate::config::{ConfigError, Pending};
use crate::connections::github::device::DefaultRepo;
use crate::voice::installer::Folder;
use crate::voice::installer::{Installer, RemoveAnswer};

/// The epoch of a change the brain makes itself. Connections count from 1, so a shell hears only
/// the settled settings.
pub(super) const BRAIN: u64 = 0;

/// A change to `config.toml`: the user's, or one the voice installer makes.
#[derive(Debug)]
pub(super) enum Change {
    User(SettingsOp),
    SupersededVoiceSetup,
    VoiceInstallCancelled(VoiceView),
    Voice(VoiceWrite),
    GitHub(GitHubWrite),
    /// What a read update answer leaves behind.
    Update(
        crate::config::UpdateState,
        kumochi_protocol::Secret<Vec<u8>>,
    ),
}

#[derive(Clone, Debug)]
pub(super) struct GitHubWrite {
    pub(super) generation: u64,
    pub(super) default: DefaultRepo,
}

/// A write the voice installer makes; its result goes back to the installer.
#[derive(Clone, Copy, Debug)]
pub(super) enum VoiceWrite {
    /// Adds a part to `installed`, for the install with this token.
    Activate { part: VoicePart, token: u64 },
    /// Moves a part from `installed` to `removing`, for the removal with this token.
    RemoveIntent { part: VoicePart, token: u64 },
    /// A part's folder is gone, so its removal is finished.
    RemoveDone(VoicePart),
}

/// A settings change waiting its turn, with the connection that sent it.
#[derive(Debug)]
pub(super) struct Queued {
    pub(super) change: Change,
    pub(super) epoch: u64,
}

/// The settings writes owed since shutdown began: whether one was refused or failed, and when
/// the last save was seen.
#[derive(Debug, Default)]
pub(super) struct Owed {
    failed: bool,
    saved: Option<tokio::time::Instant>,
}

/// The one settings write in flight.
#[derive(Debug)]
pub(super) struct Write {
    epoch: u64,
    model: bool,
    /// The user's change being written, if it is one.
    op: Option<SettingsOp>,
    voice: Option<VoiceWrite>,
    github: Option<GitHubWrite>,
    handle: JoinHandle<(Pending, Result<(), ConfigError>)>,
}

#[cfg(test)]
impl Write {
    pub(super) fn diagnostics(&self) -> (Option<VoiceWrite>, bool) {
        (self.voice, self.handle.is_finished())
    }
}

/// What a held test write does once released.
#[cfg(test)]
#[derive(Debug)]
pub(crate) enum Gate {
    /// Write as usual.
    Write,
    WriteAndSignal(tokio::sync::oneshot::Sender<bool>),
    /// Panic with the test sentinel, as a bug in the write would.
    Panic,
    /// Write, then answer unconfirmed, as a failed barrier after the rename would.
    Unconfirmed,
}

/// Whether a change became the settings, and why not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Applied,
    /// Taken with no write, so the settings didn't change.
    Accepted,
    Refused(ErrorKey),
}

/// How a write ended, the connection whose change it was, and the installer's write it was.
pub(super) type Written = (
    u64,
    Option<VoiceWrite>,
    Option<GitHubWrite>,
    Result<(Pending, Result<(), ConfigError>), JoinError>,
);

impl Brain {
    /// Whether `off` is queued or being written, so its setting already counts as off.
    fn turning_off(&self, off: &SettingsOp) -> bool {
        self.config_write
            .as_ref()
            .is_some_and(|write| write.op.as_ref() == Some(off))
            || self
                .settings_ops
                .iter()
                .any(|queued| matches!(&queued.change, Change::User(op) if op == off))
    }

    pub(super) fn hold_pair_supported(&self, link: &Link<'_, '_>) -> bool {
        if link.registration.is_none() {
            return true;
        }
        Registration::admits(link.registration)
            && link.queued_talk_back.is_some()
            && self.config.queued_hold_preferences_known()
            && !self.hold_consent_pending()
    }

    pub(super) fn hold_consent_pending(&self) -> bool {
        let activates_talk_back = |write| matches!(write, VoiceWrite::Activate { part, .. } if self.config.turns_on_talk_back(part));
        self.config_write.as_ref().is_some_and(|write| {
            write
                .op
                .as_ref()
                .is_some_and(SettingsOp::changes_hold_consent)
                || write.voice.is_some_and(activates_talk_back)
        }) || self.settings_ops.iter().any(|queued| match &queued.change {
            Change::User(op) => op.changes_hold_consent(),
            Change::Voice(write) => activates_talk_back(*write),
            _ => false,
        })
    }

    pub(super) fn hold_to_talk_enabled(&self) -> bool {
        self.config.view().hold_to_talk && !self.turning_off(&SettingsOp::SetHoldToTalk(false))
    }

    /// Show-screen as display admission reads it: off from the moment an Off is taken until it
    /// fails, so neither a slow save nor a queued On lets a fresh hold capture early.
    pub(super) fn show_screen_enabled(&self) -> bool {
        self.config.view().show_screen && !self.screen_turning_off()
    }

    /// Whether show-screen is off for certain, so typed messages alone may be offered the screen:
    /// its Off is saved, and none is still out, whose commit would withdraw their pictures.
    pub(super) fn show_screen_settled_off(&self) -> bool {
        self.config.show_screen_saved_off() && !self.screen_turning_off()
    }

    /// Whether an Off of show-screen is taken and its save not settled.
    fn screen_turning_off(&self) -> bool {
        self.turning_off(&SettingsOp::SetShowScreen(false))
    }

    pub(super) fn changing_model(&self) -> bool {
        self.config_write.as_ref().is_some_and(|write| write.model)
            || self
                .settings_ops
                .iter()
                .any(|queued| matches!(queued.change, Change::User(SettingsOp::SetDefaultModel(_))))
    }

    /// Holds the next settings write before it touches the file, until the returned sender
    /// sends or drops.
    #[cfg(test)]
    pub(crate) fn hold_config_write(&mut self) -> std::sync::mpsc::Sender<Gate> {
        let (release, held) = std::sync::mpsc::channel();
        self.config_gate = Some(held);
        release
    }

    /// The settings as the shell shows them: with no default model saved, the one that stands in
    /// for it ([`Brain::default_choice`]).
    fn settings_view(&self) -> kumochi_protocol::message::SettingsView {
        kumochi_protocol::message::SettingsView {
            default_model: self.config.view().default_model.clone().or_else(|| {
                self.implied_default().map(|model| ModelChoice {
                    model: model.clone(),
                    effort: kumochi_protocol::message::Effort::Low,
                    connection: kumochi_protocol::message::ConnectionKind::LocalChat,
                })
            }),
            ..self.config.view().clone()
        }
    }

    /// Tells the shell the settings again once the model standing in for a default none is saved
    /// for came or went: the server here was saved or removed, or a `ChatGPT` account came or went.
    pub(super) fn tell_implied_default(
        &mut self,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let implied = self.implied_default().cloned();
        if implied == self.local.implied {
            return Ok(());
        }
        self.local.implied = implied;
        link.map_or(Ok(()), |link| self.settings_now(link))
    }

    /// Sends the settings as they are now, answering no change.
    pub(super) fn settings_now(&self, link: &mut Link<'_, '_>) -> Result<(), Full> {
        link.control(&ControlToShell::Settings {
            view: self.settings_view(),
            answer: false,
        })
    }

    /// Tells the connected shell how a change from connection `epoch` went: its own change gets
    /// its answer, after the refusal's `Error` if it was refused; another connection's gets
    /// nothing, unless it changed the settings, and then only the settled settings.
    fn settled(
        &self,
        epoch: u64,
        outcome: Outcome,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let Some(link) = link else {
            return Ok(());
        };
        if !self
            .voice
            .as_ref()
            .is_some_and(|voice| voice.deferred_talk_back)
            && link.queued_talk_back != Some(self.config.view().talk_back)
        {
            link.queued_talk_back = None;
        }
        if epoch == self.epoch {
            if let Outcome::Refused(key) = outcome {
                link.control(&ControlToShell::Error(key.into()))?;
            }
            link.control(&ControlToShell::Settings {
                view: self.settings_view(),
                answer: true,
            })
        } else if outcome == Outcome::Applied {
            self.settings_now(link)
        } else {
            Ok(())
        }
    }

    fn start_settings_write(
        &mut self,
        pending: Pending,
        epoch: u64,
        op: Option<SettingsOp>,
        voice: Option<VoiceWrite>,
        github: Option<GitHubWrite>,
        reviews: Option<(u64, kumochi_protocol::Secret<Vec<u8>>)>,
    ) {
        self.local.saving = matches!(op, Some(SettingsOp::SetLocalServer(_)));
        #[cfg(test)]
        let gate = self.config_gate.take();
        let profile = std::sync::Arc::clone(&self.profile);
        let handle = tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            let (completed, unconfirmed) = held(gate);
            if let Some((serial, signed)) = reviews
                && let Err(error) = crate::update::keep_reviews(
                    &profile.data_dir().join(crate::update::FOLDER),
                    serial,
                    signed.expose(),
                )
            {
                tracing::warn!(%error, "the reviewed models weren't saved; keeping the serial anyway");
            }
            let written = pending.write_for(&profile);
            #[cfg(test)]
            let written = if unconfirmed {
                written.and(Err(ConfigError::Unconfirmed))
            } else {
                written
            };
            // Held until the write stops, even after the brain and its deadline are gone.
            drop(profile);
            #[cfg(test)]
            if let Some(completed) = completed {
                completed
                    .send(written.is_ok())
                    .expect("write completion is observed");
            }
            (pending, written)
        });
        self.config_write = Some(Write {
            epoch,
            model: matches!(op, Some(SettingsOp::SetDefaultModel(_))),
            op,
            voice,
            github,
            handle,
        });
    }

    pub(super) fn changing_local_server(&self) -> bool {
        self.local.saving
            || self
                .settings_ops
                .iter()
                .any(|queued| matches!(queued.change, Change::User(SettingsOp::SetLocalServer(_))))
    }

    /// Stops superseded installs and manual loads at receipt, without reordering their replies.
    pub(super) fn queue_settings(
        &mut self,
        op: SettingsOp,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), super::Ended> {
        let off = op == SettingsOp::SetShowScreen(false);
        let local = matches!(op, SettingsOp::SetLocalServer(_));
        let change = if matches!(op, SettingsOp::CancelVoiceInstall)
            && let Some(before) = self.fence_voice_installs()
        {
            for queued in &mut self.settings_ops {
                if matches!(
                    queued.change,
                    Change::User(SettingsOp::InstallVoice(_) | SettingsOp::LoadSpeechInput)
                ) {
                    queued.change = Change::SupersededVoiceSetup;
                }
            }
            Change::VoiceInstallCancelled(before)
        } else {
            Change::User(op)
        };
        self.settings_ops.push_back(Queued {
            change,
            epoch: self.epoch,
        });
        // Off withdraws as it's taken, so a slow, queued or refused save keeps no granted send
        // going; the commit's withdrawal then finds nothing left to close.
        if off {
            self.show_screen_off(link)?;
        } else if local {
            self.withdraw_local_pictures(link)
                .map_err(|_| super::Ended::Lost)?;
        }
        Ok(())
    }

    /// Starts the next waiting settings change, unless a write is in flight. A refused one is
    /// settled at once with the settings unchanged.
    #[expect(clippy::too_many_lines, reason = "one ordered settings write pump")]
    pub(super) fn pump_settings(
        &mut self,
        mut link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        while self.config_write.is_none() {
            let Some(Queued { mut change, epoch }) = self.settings_ops.pop_front() else {
                break;
            };
            // A queued repair is recomputed here, so it never replaces a choice written since; with
            // nothing left to repair, or only the other connection's half, it changes nothing,
            // pending holds included.
            if epoch == BRAIN
                && let Change::User(SettingsOp::SetDefaultModel(choice)) = &mut change
            {
                let Some(repaired) = self
                    .repaired_default()
                    .filter(|repaired| repaired.connection == choice.connection)
                else {
                    continue;
                };
                *choice = repaired;
            }
            // Only a model the server here is ready to answer with becomes a local default; a
            // shipped build has none. One saved earlier stays while its server is away.
            if let Change::User(SettingsOp::SetDefaultModel(choice)) = &change
                && choice.connection == kumochi_protocol::message::ConnectionKind::LocalChat
                && !self.coordinator.local_serves(&choice.model)
            {
                self.settled(
                    epoch,
                    Outcome::Refused(ErrorKey::ModelUnavailable),
                    link.as_deref_mut(),
                )?;
                continue;
            }
            let model = matches!(&change, Change::User(SettingsOp::SetDefaultModel(_)));
            let op = match &change {
                Change::User(op) => Some(op.clone()),
                _ => None,
            };
            // A server this build may not open is never saved.
            if let Some(SettingsOp::SetLocalServer(Some(server))) = &op
                && let Err(failure) = (self.local.endpoint)(server.address)
            {
                let reason = failure.user_error().key();
                self.refused_before_write(epoch, op.as_ref(), reason, link.as_deref_mut())?;
                continue;
            }
            // A repair ends no hold: one keeps the model it began on, listed or not.
            if model && epoch != BRAIN {
                self.holds
                    .invalidate(kumochi_protocol::message::HoldStatus::Failed(
                        kumochi_protocol::message::HoldFailure::ChoiceChanged,
                    ));
                if let Some(link) = link.as_deref_mut() {
                    self.hold_voice_changed(link)?;
                }
                let effects = self.coordinator.cancel_current_hold();
                self.apply(effects, link.as_deref_mut()).map_err(|_| Full)?;
            }
            let mut reviews = None;
            let (staged, voice, github) = match change {
                // Popped, so it applies even when its answer can't be sent; no Voice frame
                // goes ahead of a missing answer.
                Change::User(SettingsOp::InstallVoice(part)) if self.voice.is_some() => {
                    let answered = self.settled(epoch, Outcome::Accepted, link.as_deref_mut());
                    let link = if answered.is_ok() {
                        link.as_deref_mut()
                    } else {
                        None
                    };
                    self.voice_op(|installer| installer.install(part), link)?;
                    answered?;
                    continue;
                }
                Change::User(SettingsOp::LoadSpeechInput) => {
                    if let Some(refusal) = self.voice_input_load_refusal() {
                        self.settled(epoch, Outcome::Refused(refusal), link.as_deref_mut())?;
                    } else {
                        let answered = self.settled(epoch, Outcome::Accepted, link.as_deref_mut());
                        let link = if answered.is_ok() {
                            link.as_deref_mut()
                        } else {
                            None
                        };
                        self.voice_op(Installer::reload_input, link)?;
                        answered?;
                    }
                    continue;
                }
                Change::User(SettingsOp::CheckLocalServer) => {
                    self.settled(epoch, Outcome::Accepted, link.as_deref_mut())?;
                    self.check_saved_server(link.as_deref_mut())?;
                    continue;
                }
                // A copy that doesn't update itself has no switch, and with it off nothing asks.
                Change::User(op @ (SettingsOp::SetAutoUpdate(_) | SettingsOp::CheckForUpdates))
                    if self.update.source.is_none()
                        || (matches!(op, SettingsOp::CheckForUpdates)
                            && !self.config.auto_update()) =>
                {
                    let refused = Outcome::Refused(ErrorKey::SettingsRefused);
                    self.settled(epoch, refused, link.as_deref_mut())?;
                    continue;
                }
                Change::User(SettingsOp::CheckForUpdates) => {
                    self.settled(epoch, Outcome::Accepted, link.as_deref_mut())?;
                    self.check_for_updates(super::update::Asked::Pressed, link.as_deref_mut())?;
                    continue;
                }
                Change::User(SettingsOp::ListLocalModels(address)) => {
                    let outcome = match (self.local.endpoint)(address) {
                        Ok(endpoint) => {
                            self.list_local_models(address, endpoint, epoch);
                            Outcome::Accepted
                        }
                        Err(failure) => Outcome::Refused(failure.user_error().key()),
                    };
                    self.settled(epoch, outcome, link.as_deref_mut())?;
                    continue;
                }
                Change::SupersededVoiceSetup => {
                    self.settled(epoch, Outcome::Accepted, link.as_deref_mut())?;
                    continue;
                }
                Change::VoiceInstallCancelled(before) => {
                    self.settled(epoch, Outcome::Accepted, link.as_deref_mut())?;
                    self.voice_apply(before, Vec::new(), link.as_deref_mut())?;
                    continue;
                }
                Change::User(SettingsOp::RemoveVoice(part)) if self.voice.is_some() => {
                    let (answer, before, effects) =
                        self.voice_remove(part).expect("voice is attached");
                    let outcome = match answer {
                        RemoveAnswer::Intent { token } => {
                            // The intent's write answers the op, in the op's place in the queue.
                            self.settings_ops.push_front(Queued {
                                change: Change::Voice(VoiceWrite::RemoveIntent { part, token }),
                                epoch,
                            });
                            self.voice_apply(before, effects, link.as_deref_mut())?;
                            continue;
                        }
                        RemoveAnswer::Accepted => Outcome::Accepted,
                        RemoveAnswer::Refused => Outcome::Refused(ErrorKey::VoiceUnavailable),
                        RemoveAnswer::Unsupported => {
                            Outcome::Refused(ErrorKey::UnsupportedPlatform)
                        }
                    };
                    let answered = self.settled(epoch, outcome, link.as_deref_mut());
                    let link = if answered.is_ok() {
                        link.as_deref_mut()
                    } else {
                        None
                    };
                    self.voice_apply(before, effects, link)?;
                    answered?;
                    continue;
                }
                Change::User(op) => (self.config.stage(op), None, None),
                // A removal committed since the load: writing it would put the part back.
                Change::Voice(VoiceWrite::Activate { part, token })
                    if !self.voice_activating(part, token) =>
                {
                    continue;
                }
                Change::Voice(write @ VoiceWrite::Activate { part, .. }) => {
                    (self.config.stage_activate(part), Some(write), None)
                }
                Change::Voice(write @ VoiceWrite::RemoveIntent { part, .. }) => {
                    (self.config.stage_remove_intent(part), Some(write), None)
                }
                Change::Voice(write @ VoiceWrite::RemoveDone(part)) => {
                    (self.config.stage_remove_done(part), Some(write), None)
                }
                Change::GitHub(write) => (
                    self.config.stage_github_default(&write.default),
                    None,
                    Some(write),
                ),
                Change::Update(state, signed) => {
                    reviews = Some((state.serial, signed));
                    (self.config.stage_update(&state), None, None)
                }
            };
            match staged {
                Ok(pending) => {
                    self.start_settings_write(pending, epoch, op, voice, github, reviews);
                }
                Err(error) => {
                    self.owed_failed();
                    tracing::warn!(%error, "settings change refused");
                    if let Some(write) = github {
                        self.github_default_written(
                            write,
                            Err(error.key()),
                            epoch,
                            link.as_deref_mut(),
                        )?;
                        continue;
                    }
                    if let Some(write) = voice {
                        self.voice_written(write, Err(error.key()), link.as_deref_mut())?;
                    }
                    self.refused_before_write(
                        epoch,
                        op.as_ref(),
                        error.key(),
                        link.as_deref_mut(),
                    )?;
                }
            }
        }
        Ok(())
    }

    fn refused_before_write(
        &mut self,
        epoch: u64,
        op: Option<&SettingsOp>,
        reason: ErrorKey,
        mut link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let answered = self.settled(epoch, Outcome::Refused(reason), link.as_deref_mut());
        if matches!(op, Some(SettingsOp::SetLocalServer(_))) && self.config.local_server().is_some()
        {
            self.check_saved_server(if answered.is_ok() { link } else { None })?;
        }
        answered
    }

    /// A write whose outcome isn't known: its change is taken with the screen off, and every
    /// later change is refused until a restart reads the file again. Whether the link took what
    /// was sent to it; the write's own follow-ups still run when it didn't.
    fn settings_unconfirmed(
        &mut self,
        pending: Pending,
        epoch: u64,
        github: Option<&GitHubWrite>,
        mut link: Option<&mut Link<'_, '_>>,
    ) -> bool {
        self.config.unconfirmed(pending);
        self.voice_policy();
        tracing::warn!("a settings change may not be saved; refusing changes until restart");
        // With the switch already off, typed messages may still have been offered the screen.
        if self.show_screen_off(link.as_deref_mut()).is_err() {
            return false;
        }
        // Only a change this link sent gets the view as its answer; any other link still shows
        // the old one.
        match link {
            Some(link) if epoch != self.epoch || github.is_some() => {
                self.settings_now(link).is_ok()
            }
            _ => true,
        }
    }

    /// The write in flight finished: its change becomes the settings only if it's on disk.
    #[expect(
        clippy::too_many_lines,
        reason = "one write's outcome settles its voice, GitHub and screen effects in order"
    )]
    pub(super) fn settings_done(
        &mut self,
        (epoch, voice, github, written): Written,
        mut link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        self.owed_written(&written);
        let input_was_enabled = self.config.view().hold_to_talk;
        let server_was = self.config.local_server();
        let updated = self.config.auto_update();
        let mut defaulted = false;
        let mut lost = false;
        let outcome = match written {
            Ok((pending, Ok(()))) => {
                let show_screen = self.config.view().show_screen;
                let first_spoken_install = matches!(
                    voice,
                    Some(VoiceWrite::Activate { part, .. }) if self.config.turns_on_talk_back(part)
                );
                let model_before = self.config.view().default_model.clone();
                self.config.commit(pending);
                if let Some(choice) = noted_default(
                    epoch,
                    model_before.as_ref(),
                    self.config.view().default_model.as_ref(),
                ) {
                    let note = crate::coordinator::StoreOp::NoteDefaultModel(choice);
                    self.apply(
                        vec![crate::coordinator::Effect::Store(note)],
                        link.as_deref_mut(),
                    )
                    .map_err(|_| Full)?;
                }
                defaulted = first_spoken_install
                    && self.config.view().talk_back
                    && link
                        .as_ref()
                        .is_some_and(|link| link.queued_talk_back == Some(false));
                if let Some(voice) = &mut self.voice {
                    voice.deferred_talk_back =
                        self.config.view().talk_back && (voice.deferred_talk_back || defaulted);
                }
                self.voice_policy();
                if show_screen && !self.config.view().show_screen {
                    self.show_screen_off(link.as_deref_mut())
                        .map_err(|_| Full)?;
                }
                #[cfg(test)]
                self.observer.send(super::Seen::SettingsCommitted).ok();
                Outcome::Applied
            }
            Ok((pending, Err(ConfigError::Unconfirmed))) => {
                if !self.settings_unconfirmed(pending, epoch, github.as_ref(), link.as_deref_mut())
                {
                    link = None;
                    lost = true;
                }
                Outcome::Refused(ErrorKey::SettingsRefused)
            }
            Ok((_, Err(error))) => {
                #[cfg(test)]
                if let crate::config::ConfigError::Write(source) = &error {
                    eprintln!(
                        "settings write refused: kind={:?} os_code={:?}",
                        source.kind(),
                        source.raw_os_error()
                    );
                }
                tracing::warn!(%error, "settings change refused");
                Outcome::Refused(error.key())
            }
            Err(error) => {
                // A panic's message could quote the settings, so only its kind is logged.
                tracing::error!(
                    panicked = error.is_panic(),
                    cancelled = error.is_cancelled(),
                    "the settings write didn't finish"
                );
                Outcome::Refused(ErrorKey::SettingsRefused)
            }
        };
        if let Some(write) = github {
            self.github_default_written(
                write,
                match outcome {
                    Outcome::Applied => Ok(()),
                    Outcome::Refused(key) => Err(key),
                    Outcome::Accepted => Err(ErrorKey::SettingsRefused),
                },
                epoch,
                link.as_deref_mut(),
            )?;
            let pumped = self.pump_settings(link);
            return if lost { Err(Full) } else { pumped };
        }
        if let Some(write) = voice {
            let result = match outcome {
                Outcome::Refused(key) => Err(key),
                Outcome::Applied | Outcome::Accepted => Ok(()),
            };
            self.voice_written(write, result, link.as_deref_mut())?;
        }
        let answered = match link.as_deref_mut() {
            Some(link) if defaulted => link.control(&ControlToShell::SpokenRepliesDefaulted(
                self.settings_view(),
            )),
            link => self.settled(epoch, outcome, link),
        };
        let input_enabled = self.config.view().hold_to_talk;
        if input_enabled != input_was_enabled {
            let voice_link = if answered.is_ok() {
                link.as_deref_mut()
            } else {
                None
            };
            self.voice_op(
                |installer| installer.set_input_enabled(input_enabled),
                voice_link,
            )?;
        }
        // Every save checks its server, an unchanged one too: it may be running now. A removed or
        // replaced server is retired with its settings, in the same step.
        if std::mem::take(&mut self.local.saving) || self.config.local_server() != server_was {
            let link = if answered.is_ok() {
                link.as_deref_mut()
            } else {
                None
            };
            self.check_saved_server(link)?;
        }
        if self.config.auto_update() != updated {
            let link = if answered.is_ok() {
                link.as_deref_mut()
            } else {
                None
            };
            self.update_switched(link)?;
        }
        answered?;
        let pumped = self.pump_settings(link);
        if lost { Err(Full) } else { pumped }
    }

    /// Finishes each removal that a crash or a failed delete left: the part's folder under
    /// `models` is deleted, and then its `RemoveDone` is queued. Every folder from the volume root
    /// down to `models` is held while the part's folder is deleted through handles that never
    /// follow a reparse point, so a junction on the way, or a folder someone else could change,
    /// deletes nothing. A folder that's already gone counts as deleted. A part whose folder can't
    /// be deleted stays listed with the refusal, so only ordinary cleanup failures can retry.
    pub(crate) fn finish_removals(&mut self, models: &Path) -> Vec<(VoicePart, Folder)> {
        let removed = super::voice::sweep(models, self.config.removing(), &self.profile);
        let stuck = self.record_removals(removed);
        self.pump_settings_offline();
        stuck
    }

    pub(super) fn record_removals(
        &mut self,
        mut removed: Vec<(VoicePart, Folder)>,
    ) -> Vec<(VoicePart, Folder)> {
        removed.retain(|&(part, folder)| {
            if folder != Folder::Missing {
                return true;
            }
            self.settings_ops.push_back(Queued {
                change: Change::Voice(VoiceWrite::RemoveDone(part)),
                epoch: BRAIN,
            });
            false
        });
        removed
    }

    /// Notes, once shutdown began, a write's save as it's seen, or its failure.
    fn owed_written(&mut self, written: &Result<(Pending, Result<(), ConfigError>), JoinError>) {
        if !matches!(written, Ok((_, Ok(())))) {
            self.owed_failed();
        } else if let Some(owed) = &mut self.settings_owed {
            owed.saved = Some(tokio::time::Instant::now());
        }
    }

    /// Notes, once shutdown began, a refused change; nothing later undoes it.
    fn owed_failed(&mut self) {
        if let Some(owed) = &mut self.settings_owed {
            owed.failed = true;
        }
    }

    /// Advances settings with no shell to tell.
    pub(super) fn pump_settings_offline(&mut self) {
        let pumped = self.pump_settings(None);
        debug_assert!(pumped.is_ok(), "settling without a shell can't fail");
    }

    /// A replacement pair must not advertise the saved default before a pending Off settles.
    pub(super) async fn settle_deferred_talk_back(&mut self) {
        let off = SettingsOp::SetTalkBack(false);
        while self
            .voice
            .as_ref()
            .is_some_and(|voice| voice.deferred_talk_back)
            && self.turning_off(&off)
        {
            self.pump_settings_offline();
            if self.config_write.is_none() {
                break;
            }
            let done = written(&mut self.config_write).await;
            let settled = self.settings_done(done, None);
            debug_assert!(settled.is_ok(), "settling without a shell can't fail");
        }
    }

    /// Writes every waiting settings change, one after another, with no shell to tell.
    pub(super) async fn drain_settings(&mut self) {
        self.pump_settings_offline();
        while self.config_write.is_some() {
            let done = written(&mut self.config_write).await;
            let settled = self.settings_done(done, None);
            debug_assert!(settled.is_ok(), "settling without a shell can't fail");
        }
    }

    /// Drains the settings by `deadline`; what's still unsaved then is logged, never dropped
    /// silently. A write already started may still finish before the process exits, and the
    /// file is replaced whole either way. Failed when anything owed since shutdown began was
    /// refused or failed to save; otherwise graded by when its last save was seen.
    pub(super) async fn drain_settings_by(&mut self, deadline: tokio::time::Instant) -> Stage {
        let drained = tokio::time::timeout_at(deadline, self.drain_settings())
            .await
            .is_ok();
        let owed = self.settings_owed.take().unwrap_or_default();
        if !drained {
            let unsaved = self.settings_ops.len() + usize::from(self.config_write.is_some());
            tracing::warn!(
                unsaved,
                "settings changes weren't saved before shutting down"
            );
            return Stage::Outstanding;
        }
        if owed.failed {
            Stage::Failed
        } else {
            owed.saved
                .map_or(Stage::Confirmed, |saved| Stage::seen(saved, deadline))
        }
    }
}

/// Waits for a test to release a held write, panicking as a bug in the write would when asked.
#[cfg(test)]
fn held(
    gate: Option<std::sync::mpsc::Receiver<Gate>>,
) -> (Option<tokio::sync::oneshot::Sender<bool>>, bool) {
    match gate.and_then(|gate| gate.recv().ok()) {
        Some(Gate::WriteAndSignal(completed)) => (Some(completed), false),
        Some(Gate::Panic) => panic!("{}", crate::test_support::SENTINEL),
        Some(Gate::Unconfirmed) => (None, true),
        Some(Gate::Write) | None => (None, false),
    }
}

/// The default model a committed write notes in Kumo's conversation: only a change the user made,
/// since the brain's own repair changed nothing they did.
pub(super) fn noted_default(
    epoch: u64,
    before: Option<&ModelChoice>,
    after: Option<&ModelChoice>,
) -> Option<ModelChoice> {
    after
        .filter(|after| epoch != BRAIN && before != Some(after))
        .cloned()
}

/// The settings write in flight, once it ends; never while there's none.
pub(super) async fn written(write: &mut Option<Write>) -> Written {
    let Some(Write {
        epoch,
        voice,
        github,
        handle,
        ..
    }) = write.as_mut()
    else {
        return std::future::pending().await;
    };
    let (epoch, voice, github) = (*epoch, *voice, github.clone());
    let done = handle.await;
    *write = None;
    (epoch, voice, github, done)
}
