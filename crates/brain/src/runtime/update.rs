//! Updates on the brain's side: when a copy that updates itself asks for a newer version, the
//! download of the one it's offered, and what it tells the shell
//! (`docs/development/updates.md`). Nothing here runs at start: the first check waits
//! `[tuning.update] first_check_s`, and until then no client, file or task exists.

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kumochi_protocol::message::{
    ControlToBrain, ControlToShell, UpdateCheck, UpdateDownload, UpdateView,
};
use kumochi_protocol::update::{Answer, File, Version};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::connections::Connections;
use super::settings::{BRAIN, Change, Queued};
use super::{Brain, Full, Link};
use crate::config::tuning::UpdateTuning;
use crate::config::{Config, UpdateState};
use crate::connections::clock::Clock;
use crate::update::{CheckError, Source, reviewed_models, running};
use crate::voice::download::{DownloadError, FetchPhase, Progress};

/// The longest the daily wait goes without asking the wall clock. The timer stops while a Mac
/// sleeps, so a day on it can be a week on a laptop; a check is at most this late instead.
const NAP: Duration = Duration::from_mins(15);

/// This copy's updates. Without a `source` it doesn't update itself: nothing is asked, nothing
/// is told, and the switch is refused.
pub(super) struct Updates {
    pub(super) source: Option<Source>,
    tuning: UpdateTuning,
    clock: Arc<dyn Clock>,
    /// The profile's folder for a newer version's file.
    folder: PathBuf,
    /// When the next daily check is due: on the timer, and by the wall clock when it can be read.
    due: (Instant, Option<u64>),
    /// The check asking now, and who asked for it.
    check: Option<(JoinHandle<Checked>, Asked)>,
    /// What the answers so far left: the serial, the time, and the version when it's higher
    /// than this copy's.
    state: UpdateState,
    /// The last check the person pressed for brought no answer.
    failed: bool,
    /// The file the last answer offered this computer. The two below are about this file and
    /// no other.
    offer: Option<File>,
    /// Its download on its way.
    download: Option<Download>,
    /// Where it stands once nothing is on its way.
    file: UpdateDownload,
    /// The person chose Restart to update: the Quit that follows on that connection ends with a
    /// fresh shell.
    pub(super) restart: bool,
}

impl std::fmt::Debug for Updates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Updates").finish_non_exhaustive()
    }
}

/// A download in flight. Dropping it stops it; what arrived stays on disk for the next try.
struct Download {
    task: JoinHandle<Result<(), DownloadError>>,
    progress: watch::Receiver<Progress>,
    /// A later answer that offered this same file: once the file is whole it is kept beside it
    /// in the first one's place, since an install trusts only the latest.
    later: Option<Vec<u8>>,
}

impl Drop for Download {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Who asked for a check: the day, or the person with Check for updates. Only the person's
/// says when it got no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    Daily,
    Pressed,
}

/// How a check ended: the answer, and the file it was read from as it was signed.
type Checked = Result<(Answer, Vec<u8>), CheckError>;

/// What [`Updates::next`] waits for.
pub(super) enum Event {
    /// The daily check is due.
    Due,
    /// A check ended.
    Checked(Checked, Asked),
    /// More of the download has arrived.
    Progress,
    /// The download ended.
    Downloaded(Result<(), DownloadError>),
}

impl Updates {
    /// `state` is what the profile kept and `folder` where it keeps a newer version's file. The
    /// first check waits `first_check`, and longer while the last answer is under a
    /// `check_every` old, unless a newer version is known or the signed list is missing. A last
    /// answer in the future, left by a clock that was wrong, counts as none and isn't shown. A
    /// kept version this copy has reached since is forgotten, and one an earlier run downloaded
    /// whole is ready from the start.
    pub(super) fn new(
        source: Option<Source>,
        tuning: UpdateTuning,
        mut state: UpdateState,
        clock: Arc<dyn Clock>,
        profile: &Path,
        connections: &mut Connections,
    ) -> Self {
        let folder = profile.join(crate::update::FOLDER);
        let mut missing_reviews = false;
        if source.is_some() {
            let reviews = crate::update::reviews(profile, &mut state);
            missing_reviews = state.serial > 0 && reviews.is_none();
            if missing_reviews {
                tracing::warn!("no saved model list matches the accepted update serial");
            }
            connections.review(reviews.unwrap_or_default());
        }
        state.newer = state
            .newer
            .filter(|newer| newer.cmp_precedence(&running()).is_gt());
        let kept = source
            .as_ref()
            .and_then(|_| crate::update::kept(&folder, state.serial));
        let (offer, file) = match kept {
            Some((version, file)) => {
                state.newer = Some(version);
                (Some(file), UpdateDownload::Ready)
            }
            None => (None, UpdateDownload::None),
        };
        let now = clock.unix_seconds();
        state.checked = state
            .checked
            .filter(|&checked| now.is_none_or(|now| checked <= now));
        let since = now
            .zip(
                state
                    .checked
                    .filter(|_| state.newer.is_none() && !missing_reviews),
            )
            .map(|(now, checked)| now - checked);
        let wait = since.map_or(tuning.first_check, |since| {
            let left = tuning
                .check_every
                .saturating_sub(Duration::from_secs(since));
            tuning.first_check.max(left)
        });
        let mut updates = Self {
            source,
            tuning,
            clock,
            folder,
            due: (Instant::now(), None),
            check: None,
            state,
            failed: false,
            offer,
            download: None,
            file,
            restart: false,
        };
        updates.wait(wait);
        updates
    }

    /// Puts the next daily check `wait` away.
    fn wait(&mut self, wait: Duration) {
        let by_clock = self.clock.unix_seconds().map(|now| now + wait.as_secs());
        self.due = (Instant::now() + wait, by_clock);
    }

    /// A check or the download ending, the download moving on, or the daily check coming due
    /// while `config` has the switch on. Never in a copy that doesn't update itself.
    pub(super) async fn next(&mut self, config: &Config) -> Event {
        let daily = self.source.is_some() && config.auto_update() && self.check.is_none();
        let ((due, by_clock), clock) = (self.due, &*self.clock);
        tokio::select! {
            result = async {
                match &mut self.check {
                    Some((check, _)) => check.await,
                    None => std::future::pending().await,
                }
            } => {
                let (_, asked) = self.check.take().expect("the check that ended");
                // A check that panicked brought no answer either.
                Event::Checked(result.unwrap_or(Err(CheckError::Transport)), asked)
            }
            event = async {
                match &mut self.download {
                    Some(download) => download.next().await,
                    None => std::future::pending().await,
                }
            } => event,
            () = async {
                while Instant::now() < due
                    && clock.unix_seconds().zip(by_clock).is_none_or(|(now, due)| now < due)
                {
                    tokio::time::sleep_until(due.min(Instant::now() + NAP)).await;
                }
            }, if daily => Event::Due,
        }
    }

    /// Ends a check that is asking and a download on its way, as Quit and Delete everything
    /// do, and says whether there was either. What a download left on disk stays.
    pub(super) fn stop(&mut self) -> bool {
        let asking = self.check.take().map(|(check, _)| check.abort());
        asking.is_some() | self.download.take().is_some()
    }

    /// Starts fetching `file`, the newer version the answer `signed` offered this computer,
    /// unless it's on its way already, what came for it wasn't what the answer named, or this
    /// copy can't be replaced where it is.
    fn fetch(&mut self, file: &File, signed: Vec<u8>) {
        let Some(source) = self.source.clone() else {
            return;
        };
        if let Some(download) = &mut self.download {
            download.later = Some(signed);
            return;
        }
        if self.file == UpdateDownload::Refused {
            return;
        }
        if !(source.place)() {
            self.file = UpdateDownload::NoPlace;
            return;
        }
        let (progress, shown) = watch::channel(Progress {
            phase: FetchPhase::Verifying,
            done: 0,
            total: file.size,
        });
        let (folder, file, most) = (self.folder.clone(), file.clone(), self.tuning.download);
        let task = tokio::spawn(async move {
            let fetched = source.download(folder, &file, &signed, most, &progress);
            fetched.await
        });
        self.download = Some(Download {
            task,
            progress: shown,
            later: None,
        });
    }
}

impl Download {
    async fn next(&mut self) -> Event {
        tokio::select! {
            biased;
            // A download that panicked left no whole file either.
            ended = &mut self.task => Event::Downloaded(ended.unwrap_or(Err(DownloadError::Io))),
            Ok(()) = self.progress.changed() => Event::Progress,
        }
    }

    /// How much is here, in hundredths.
    fn percent(&self) -> u8 {
        let Progress { done, total, .. } = *self.progress.borrow();
        u8::try_from(done.saturating_mul(100) / total.max(1)).unwrap_or(100)
    }
}

impl Brain {
    /// Acts on what [`Updates::next`] gave.
    pub(super) fn update_event(
        &mut self,
        event: Event,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        match event {
            Event::Due => self.check_for_updates(Asked::Daily, link),
            Event::Checked(result, asked) => self.update_checked(result, asked, link),
            Event::Progress => self.tell_update(link),
            Event::Downloaded(result) => self.update_downloaded(result, link),
        }
    }

    /// Asks for the answer now, unless a check is already asking. Either way the next daily
    /// check is a whole `check_every` away.
    pub(super) fn check_for_updates(
        &mut self,
        asked: Asked,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let pressed = asked == Asked::Pressed;
        // Delete everything or Quit is under way: nothing new reaches out or writes to the
        // profile.
        if self.erase_fenced() || self.settings_owed.is_some() {
            self.update.wait(self.update.tuning.first_check);
            return Ok(());
        }
        let update = &mut self.update;
        update.wait(update.tuning.check_every);
        if let Some((_, was)) = &mut update.check {
            if pressed {
                *was = asked;
            }
            return Ok(());
        }
        let Some(source) = update.source.clone() else {
            return Ok(());
        };
        let (accepted, within) = (update.state.serial, update.tuning.answer);
        let check = tokio::spawn(async move { source.check(accepted, within).await });
        update.check = Some((check, asked));
        update.failed &= !pressed;
        self.tell_update(link)
    }

    fn update_checked(
        &mut self,
        result: Checked,
        asked: Asked,
        mut link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        match result {
            Ok((answer, signed)) => {
                let offered = answer.newer(&running(), &crate::update::system());
                let update = &mut self.update;
                let state = UpdateState {
                    serial: answer.serial,
                    checked: update.clock.unix_seconds(),
                    newer: offered.map(|_| answer.version.clone()),
                    // How often an install was tried counts for the file it was tried for, as
                    // long as an answer names that file: also in the copy it installed.
                    tried: update.state.tried.take().filter(|(tried, _)| {
                        let named = answer.files.get(&crate::update::system());
                        named.is_some_and(|named| named.sha256 == *tried)
                    }),
                };
                // Another file, or none: the last one's download and where it stood aren't
                // this one's, whatever the version is called.
                if offered != update.offer.as_ref() {
                    update.offer = offered.cloned();
                    update.download = None;
                    update.file = UpdateDownload::None;
                }
                update.state = state.clone();
                update.failed = false;
                // A check runs only while the switch is on, so the file may be fetched. With
                // nothing newer, what the installed version's download left goes.
                match offered {
                    Some(file) => update.fetch(file, signed.clone()),
                    None => drop(crate::update::clear_others(&update.folder, "")),
                }
                self.settings_ops.push_back(Queued {
                    change: Change::Update(state, kumochi_protocol::Secret::new(signed)),
                    epoch: BRAIN,
                });
                if self.account.connections.review(reviewed_models(answer)) {
                    self.key_route_changed(link.as_deref_mut())?;
                    if let Some(link) = link.as_deref_mut() {
                        self.key_models(link)?;
                    }
                }
            }
            // A daily check that fails says nothing and waits for the next one.
            Err(error) => {
                tracing::warn!(%error, ?asked, "the update check brought no answer");
                self.update.failed |= asked == Asked::Pressed;
            }
        }
        self.tell_update(link.as_deref_mut())?;
        self.pump_settings(link)
    }

    /// The download ended. A file that is whole and passed its check stays; one that isn't what
    /// the answer named is already deleted, and that file isn't fetched again.
    fn update_downloaded(
        &mut self,
        result: Result<(), DownloadError>,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let download = self.update.download.take();
        let later = download.and_then(|mut download| download.later.take());
        self.update.file = match result {
            Ok(()) => UpdateDownload::Ready,
            Err(DownloadError::NoSpace { .. }) => UpdateDownload::NoSpace,
            Err(DownloadError::Size | DownloadError::Hash) => UpdateDownload::Refused,
            Err(_) => UpdateDownload::Cut,
        };
        if let Err(error) = result {
            tracing::warn!(?error, "the newer version wasn't downloaded");
        } else if let (Some(signed), Some(file)) = (later, self.update.offer.clone()) {
            // The file is whole, so this only reads it once more and keeps the later answer.
            self.update.fetch(&file, signed);
        }
        self.tell_update(link)
    }

    /// The switch changed: off ends a check that is asking and a download on its way. What
    /// has arrived stays, and a file already whole stays ready. On, with a newer version known
    /// and not here whole, the next check is `first_check` away and goes on with the download.
    pub(super) fn update_switched(&mut self, link: Option<&mut Link<'_, '_>>) -> Result<(), Full> {
        let update = &mut self.update;
        if !self.config.auto_update() {
            update.stop();
            update.failed = false;
        } else if update.state.newer.is_some() && update.file != UpdateDownload::Ready {
            update.wait(update.tuning.first_check);
        }
        self.tell_update(link)
    }

    /// Delete everything is fenced: a check that is asking and a download on its way end. When
    /// there was either, the shell hears where updates stand now, and the next check is
    /// `first_check` away for an erase that doesn't go through.
    pub(super) fn fence_updates(&mut self) -> Option<ControlToShell> {
        if !self.update.stop() {
            return None;
        }
        self.update.wait(self.update.tuning.first_check);
        self.update_view()
    }

    /// Whether `message` is the person's Restart to update, which a copy that updates itself
    /// keeps for the Quit that follows.
    pub(super) fn restart_to_update(&mut self, message: &ControlToBrain) -> bool {
        let asked = *message == ControlToBrain::RestartToUpdate;
        self.update.restart |= asked && self.update.source.is_some();
        asked
    }

    /// The person chose Restart to update on the connection that ended.
    pub(crate) fn restarts_to_update(&self) -> bool {
        self.update.restart
    }

    /// Tells the shell where this copy stands, when it updates itself.
    pub(super) fn tell_update(&self, link: Option<&mut Link<'_, '_>>) -> Result<(), Full> {
        match (link, self.update_view()) {
            (Some(link), Some(view)) => link.control(&view),
            _ => Ok(()),
        }
    }

    fn update_view(&self) -> Option<ControlToShell> {
        let update = &self.update;
        let source = update.source.as_ref()?;
        Some(ControlToShell::Update(UpdateView {
            automatic: self.config.auto_update(),
            checked: update.state.checked,
            newer: update.state.newer.as_ref().map(Version::to_string),
            check: match (&update.check, update.failed) {
                (Some(_), _) => UpdateCheck::Running,
                (None, true) => UpdateCheck::Failed,
                (None, false) => UpdateCheck::Idle,
            },
            download: update.download.as_ref().map_or(update.file, |download| {
                UpdateDownload::Fetching(download.percent())
            }),
            page: source.page.to_owned(),
            tried: match (&update.offer, &update.state.tried) {
                (Some(file), Some((of, count))) if file.sha256 == *of => *count,
                _ => 0,
            },
        }))
    }
}
