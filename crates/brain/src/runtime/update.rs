//! Updates on the brain's side: when a copy that updates itself asks for a newer version, and
//! what it tells the shell (`docs/development/updates.md`). Nothing here runs at start: the
//! first check waits `[tuning.update] first_check_s`, and until then no client, file or task
//! exists.

#[cfg(test)]
mod tests;

use std::time::Duration;

use kumochi_protocol::message::{ControlToShell, UpdateCheck, UpdateView};
use kumochi_protocol::update::{Answer, Version};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::settings::{BRAIN, Change, Queued};
use super::{Brain, Full, Link};
use crate::config::tuning::UpdateTuning;
use crate::config::{Config, UpdateState};
use crate::update::{CheckError, Source};

/// This copy's updates. Without a `source` it doesn't update itself: nothing is asked, nothing
/// is told, and the switch is refused.
#[derive(Debug)]
pub(super) struct Updates {
    pub(super) source: Option<Source>,
    tuning: UpdateTuning,
    /// When the next daily check is due.
    due: Instant,
    /// The check asking now, and who asked for it.
    check: Option<(JoinHandle<Result<Answer, CheckError>>, Asked)>,
    /// What the answers so far left: the serial, the time, and the version when it's higher
    /// than this copy's.
    state: UpdateState,
    /// The last check the person pressed for brought no answer.
    failed: bool,
}

/// The version of this copy.
fn running() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("this build's version")
}

/// Who asked for a check: the day, or the person with Check for updates. Only the person's
/// says when it got no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    Daily,
    Pressed,
}

/// A check that ended, with who asked for it; `None` when the daily one is due.
pub(super) type Checked = Option<(Result<Answer, CheckError>, Asked)>;

impl Updates {
    /// `state` is what the profile kept; `now` is the wall clock. The first check waits
    /// `first_check`, and longer while the last answer is under a `check_every` old. A last
    /// answer in the future, left by a clock that was wrong, counts as none and isn't shown. A
    /// kept version this copy has reached since is forgotten.
    pub(super) fn new(
        source: Option<Source>,
        tuning: UpdateTuning,
        mut state: UpdateState,
        now: Option<u64>,
    ) -> Self {
        state.newer = state
            .newer
            .filter(|newer| newer.cmp_precedence(&running()).is_gt());
        state.checked = state
            .checked
            .filter(|&checked| now.is_none_or(|now| checked <= now));
        let since = now.zip(state.checked).map(|(now, checked)| now - checked);
        let wait = since.map_or(tuning.first_check, |since| {
            let left = tuning
                .check_every
                .saturating_sub(Duration::from_secs(since));
            tuning.first_check.max(left)
        });
        Self {
            source,
            tuning,
            due: Instant::now() + wait,
            check: None,
            state,
            failed: false,
        }
    }

    /// The check that ended, or the daily one coming due while `config` has the switch on.
    /// Never in a copy that doesn't update itself.
    pub(super) async fn next(&mut self, config: &Config) -> Checked {
        let Some((check, _)) = &mut self.check else {
            if self.source.is_none() || !config.auto_update() {
                return std::future::pending().await;
            }
            tokio::time::sleep_until(self.due).await;
            return None;
        };
        // A check that panicked brought no answer either.
        let result = check.await.unwrap_or(Err(CheckError::Transport));
        let (_, asked) = self.check.take().expect("the check that ended");
        Some((result, asked))
    }
}

impl Brain {
    /// Acts on what [`Updates::next`] gave.
    pub(super) fn update_event(
        &mut self,
        checked: Checked,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        match checked {
            None => self.check_for_updates(Asked::Daily, link),
            Some((result, asked)) => self.update_checked(result, asked, link),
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
        let update = &mut self.update;
        update.due = Instant::now() + update.tuning.check_every;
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
        result: Result<Answer, CheckError>,
        asked: Asked,
        mut link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        match result {
            Ok(answer) => {
                let offered = answer.newer(&running(), &crate::update::system());
                let state = UpdateState {
                    serial: answer.serial,
                    checked: self.account.net.clock.unix_seconds(),
                    newer: offered.map(|_| answer.version.clone()),
                };
                self.update.state = state.clone();
                self.update.failed = false;
                self.settings_ops.push_back(Queued {
                    change: Change::Update(state),
                    epoch: BRAIN,
                });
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

    /// The switch changed: off ends a check that is asking.
    pub(super) fn update_switched(&mut self, link: Option<&mut Link<'_, '_>>) -> Result<(), Full> {
        if !self.config.auto_update() {
            if let Some((check, _)) = self.update.check.take() {
                check.abort();
            }
            self.update.failed = false;
        }
        self.tell_update(link)
    }

    /// Tells the shell where this copy stands, when it updates itself.
    pub(super) fn tell_update(&self, link: Option<&mut Link<'_, '_>>) -> Result<(), Full> {
        let update = &self.update;
        let (Some(link), Some(source)) = (link, &update.source) else {
            return Ok(());
        };
        link.control(&ControlToShell::Update(UpdateView {
            automatic: self.config.auto_update(),
            checked: update.state.checked,
            newer: update.state.newer.as_ref().map(Version::to_string),
            check: match (&update.check, update.failed) {
                (Some(_), _) => UpdateCheck::Running,
                (None, true) => UpdateCheck::Failed,
                (None, false) => UpdateCheck::Idle,
            },
            page: source.page.to_owned(),
        }))
    }
}
