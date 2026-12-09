//! The GitHub row: its copy, code, Copy, repository listing and default-repository choice.

use std::sync::Arc;
use std::time::Instant;

use kumochi_protocol::constants::GITHUB_CLIENT_ID;
use kumochi_protocol::message::{ControlToBrain, GitHubOp, GitHubView, RepoName, UserCode};

use super::{Action, ActionKind, Connections, Line, Provider, Status};
use crate::github_connections::GitHubConnections;
use crate::strings::Text;

/// Whether this build can connect GitHub: release builds have no registered client ID.
pub(super) struct GitHubAdmission(pub(super) bool);

impl Default for GitHubAdmission {
    fn default() -> Self {
        Self(GITHUB_CLIENT_ID.is_some())
    }
}

/// A complete listing to choose the default repository from, bound to the view it was read from.
#[derive(Clone, Debug)]
pub struct RepoChoices {
    pub repos: Vec<RepoName>,
    pub default: Option<RepoName>,
    origin: Arc<()>,
}

impl PartialEq for RepoChoices {
    fn eq(&self, other: &Self) -> bool {
        self.repos == other.repos
            && self.default == other.default
            && Arc::ptr_eq(&self.origin, &other.origin)
    }
}

impl Eq for RepoChoices {}

impl Connections {
    /// The current code for display, with seconds remaining, for this open section only.
    pub fn device_code(&self, now: Instant) -> Option<(&UserCode, u64)> {
        self.open
            .then(|| self.github.code(self.session, now))
            .flatten()
    }

    /// The current code and its exact expiry, only during an open visit.
    pub fn device_challenge(&self, now: Instant) -> Option<(&UserCode, Instant)> {
        if !self.open {
            return None;
        }
        self.github.active_challenge(self.session, now)
    }

    /// Resolve a Copy click at the time of the click; never put code text in the action itself.
    pub fn copy_code(&self, action: &Action, now: Instant) -> Option<&UserCode> {
        if action.kind != ActionKind::CopyCode || !self.current(action) {
            return None;
        }
        self.device_code(now).map(|(code, _)| code)
    }

    /// The last listed repositories, or none while unlisted or disconnecting.
    pub fn repositories(&self) -> Option<&[RepoName]> {
        if self.github.disconnecting() {
            return None;
        }
        match self.github.view.as_ref() {
            Some(GitHubView::Connected { repos, .. }) => Some(repos),
            _ => None,
        }
    }

    pub(super) fn list_repositories(&mut self, send: impl FnOnce(ControlToBrain) -> bool) {
        if self.github.list_on_accounts_visit(self.session) {
            self.invalidate(Provider::GitHub);
            self.github
                .send(self.session, GitHubOp::ListReposIfUnlisted, |op| {
                    send(ControlToBrain::GitHub(op))
                });
        }
    }

    /// The GitHub owner, for readers outside Connections.
    pub fn github(&self) -> &GitHubConnections {
        &self.github
    }

    /// The default-repository choice: an open visit to a complete, non-empty listing that isn't
    /// being disconnected.
    pub fn repo_choices(&self) -> Option<RepoChoices> {
        if !self.open || self.github.disconnecting() {
            return None;
        }
        match self.github.view.as_ref() {
            Some(GitHubView::Connected {
                repos,
                default,
                truncated: false,
                ..
            }) if !repos.is_empty() => Some(RepoChoices {
                repos: repos.to_vec(),
                default: default.clone(),
                origin: Arc::clone(&self.github.controls_origin),
            }),
            _ => None,
        }
    }

    /// Save `repo` as the default from the choices currently shown; the owner's send is the gate.
    pub fn choose_repository(
        &mut self,
        choices: &RepoChoices,
        repo: &RepoName,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) -> bool {
        if self.repo_choices().as_ref() != Some(choices) {
            return false;
        }
        self.invalidate(Provider::GitHub);
        self.github
            .send(self.session, GitHubOp::SetDefaultRepo(repo.clone()), |op| {
                send(ControlToBrain::GitHub(op))
            })
    }

    /// Refuse Connect in a test whatever the build's client ID says.
    #[cfg(test)]
    pub fn refuse_github_connect(&mut self) {
        self.github_admitted.0 = false;
    }

    /// Why the row needs attention, first match wins.
    pub(super) fn github_notice(&self, status: Status) -> Option<Text> {
        if !self.github_admitted.0 {
            return Some(Text::GitHubConfiguration);
        }
        self.github
            .error_text()
            .or(self.github.send_failed.then_some(Text::AccountSendFailed))
            .or((status == Status::Failed
                && matches!(self.github.view, Some(GitHubView::AwaitingUser { .. })))
            .then_some(Text::GitHubCodeExpired))
    }

    /// The owner's own heading once it has a view, and why there's no repository to choose.
    pub(super) fn github_copy(&self, status: Status) -> (Text, Vec<Line>) {
        let Some(view) = &self.github.view else {
            return (status.text(), Vec::new());
        };
        let note = match view {
            _ if self.github.pending().is_some() => None,
            GitHubView::Connected {
                truncated: true, ..
            } => Some(Text::GitHubTruncatedRepositories),
            GitHubView::Connected { repos, .. } if repos.is_empty() => {
                Some(Text::GitHubEmptyRepositories)
            }
            GitHubView::ConnectedUnlisted { listing: false, .. } => {
                Some(Text::GitHubUnlistedRepositories)
            }
            _ => None,
        };
        (
            self.github.status(),
            note.map(Line::Text).into_iter().collect(),
        )
    }
}
