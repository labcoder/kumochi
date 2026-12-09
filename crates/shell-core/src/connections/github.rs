//! The GitHub row's code, Copy and repository listing.

use std::time::Instant;

use kumochi_protocol::message::{ControlToBrain, GitHubOp, GitHubView, RepoName, UserCode};

use super::{Action, ActionKind, Connections, Provider};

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
}
