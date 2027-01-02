//! Session-fenced Claude Code account controls, without transport or UI state.

use kumochi_protocol::message::{ClaudeCodeView, ConnectionOp, Unsupported};

#[derive(Default, Debug)]
pub struct ClaudeAccounts {
    pub generation: Option<u64>,
    pub view: Option<ClaudeCodeView>,
    pub send_failed: bool,
    pub connect_screen: bool,
    waiting: Option<ConnectionOp>,
}

impl ClaudeAccounts {
    pub(crate) fn pending(&self) -> Option<ConnectionOp> {
        self.waiting
    }

    pub fn receive(&mut self, current: Option<u64>, generation: u64, view: ClaudeCodeView) -> bool {
        if current != Some(generation) {
            return false;
        }
        let before_cleanup = matches!(
            (self.waiting, self.view, view),
            (
                Some(ConnectionOp::DisconnectClaudeCode),
                _,
                ClaudeCodeView::Ready { .. }
                    | ClaudeCodeView::FolderUnavailable
                    | ClaudeCodeView::Unsupported(Unsupported::SignInStore)
            ) | (
                Some(ConnectionOp::FindClaudeCode),
                Some(ClaudeCodeView::CleanupPending),
                ClaudeCodeView::CleanupPending
            )
        );
        if self.generation == Some(generation) && before_cleanup {
            return true;
        }
        let reviewing = match view {
            ClaudeCodeView::SignedOut { .. } | ClaudeCodeView::SigningIn => true,
            // The Mac's line takes the review's place once, as the sign-in ends; the same view
            // again, or a shell that says nothing more, closes no review the person opened.
            ClaudeCodeView::SignInUnfinished { .. } => {
                !crate::platform::CLAUDE_SAYS_UNFINISHED || self.view == Some(view)
            }
            _ => false,
        };
        self.generation = Some(generation);
        self.view = Some(view);
        self.waiting = None;
        if !reviewing {
            self.connect_screen = false;
        }
        true
    }

    /// Found and not signed in, whether or not a sign-in just ended that way.
    pub(crate) fn signed_out(&self) -> bool {
        matches!(
            self.view,
            Some(ClaudeCodeView::SignedOut { .. } | ClaudeCodeView::SignInUnfinished { .. })
        )
    }

    pub fn disconnected(&mut self) {
        *self = Self::default();
    }

    pub fn open_connect(&mut self) {
        if self.waiting.is_none() && self.signed_out() {
            self.connect_screen = true;
        }
    }

    pub fn allows(&self, op: ConnectionOp) -> bool {
        if self.generation.is_none() || self.waiting.is_some() {
            return false;
        }
        match (self.view, op) {
            (
                Some(ClaudeCodeView::SignedOut { .. } | ClaudeCodeView::SignInUnfinished { .. }),
                ConnectionOp::ConnectClaudeCode,
            ) => self.connect_screen,
            (Some(ClaudeCodeView::SigningIn), ConnectionOp::CancelClaudeSignIn)
            // A sign-in Kumochi can't find may still have left a folder and entries that are.
            | (
                Some(
                    ClaudeCodeView::Ready { .. }
                    | ClaudeCodeView::FolderUnavailable
                    | ClaudeCodeView::Unsupported(Unsupported::SignInStore),
                ),
                ConnectionOp::DisconnectClaudeCode,
            )
            | (
                Some(
                    ClaudeCodeView::CleanupPending
                    | ClaudeCodeView::NotFound
                    | ClaudeCodeView::SignedOut { .. }
                    | ClaudeCodeView::SignInUnfinished { .. }
                    | ClaudeCodeView::Unsupported(_)
                    | ClaudeCodeView::Failed
                    | ClaudeCodeView::FolderUnavailable
                    | ClaudeCodeView::InUse
                    | ClaudeCodeView::Busy,
                ),
                ConnectionOp::FindClaudeCode,
            ) => true,
            _ => false,
        }
    }

    pub fn send(&mut self, op: ConnectionOp, send: impl FnOnce(ConnectionOp) -> bool) -> bool {
        if !self.allows(op) {
            return false;
        }
        if !send(op) {
            self.send_failed = true;
            return false;
        }
        self.send_failed = false;
        self.waiting = Some(op);
        true
    }

    /// Sends `CancelClaudeSignIn` without asking `allows`, for a dismissal that must cancel a
    /// sign-in the brain hasn't answered yet. The brain ignores it when nothing is signing in.
    pub fn cancel_sign_in(&mut self, send: impl FnOnce(ConnectionOp) -> bool) -> bool {
        if !send(ConnectionOp::CancelClaudeSignIn) {
            return false;
        }
        self.waiting = Some(ConnectionOp::CancelClaudeSignIn);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumochi_protocol::message::{ClaudeVersion, Unsupported};

    const VERSION: ClaudeVersion = ClaudeVersion {
        major: 2,
        minor: 1,
        patch: 306,
    };
    const OUT: ClaudeCodeView = ClaudeCodeView::SignedOut { version: VERSION };

    #[test]
    fn connect_requires_the_notice_and_a_settled_discovery() {
        let mut state = ClaudeAccounts::default();
        state.receive(Some(1), 1, OUT);
        assert!(!state.send(ConnectionOp::ConnectClaudeCode, |_| panic!(
            "notice not shown"
        )));
        state.open_connect();
        assert!(state.connect_screen);
        state.receive(Some(1), 1, ClaudeCodeView::Finding);
        assert!(!state.connect_screen);
        assert!(!state.send(ConnectionOp::ConnectClaudeCode, |_| panic!("discovery")));
        state.receive(Some(1), 1, OUT);
        state.open_connect();
        let mut sent = Vec::new();
        assert!(state.send(ConnectionOp::ConnectClaudeCode, |op| {
            sent.push(op);
            true
        }));
        assert!(!state.send(ConnectionOp::ConnectClaudeCode, |_| panic!("duplicate")));
        assert_eq!(sent, [ConnectionOp::ConnectClaudeCode]);
        assert_eq!(state.view, Some(OUT));
    }

    /// An unfinished sign-in closed every open review: the same view sent again for another
    /// account's change hid the notes, and Windows, which says nothing more, lost the review it
    /// keeps when a sign-in ends signed out. Only the Mac's line, the first time, takes its place.
    #[test]
    fn an_unfinished_sign_in_closes_the_review_only_for_the_macs_line_and_only_once() {
        let unfinished = ClaudeCodeView::SignInUnfinished { version: VERSION };
        let mut state = ClaudeAccounts::default();
        state.receive(Some(1), 1, OUT);
        state.open_connect();
        state.receive(Some(1), 1, ClaudeCodeView::SigningIn);
        state.receive(Some(1), 1, unfinished);
        assert_eq!(state.connect_screen, !cfg!(target_os = "macos"));
        state.open_connect();
        state.receive(Some(1), 1, unfinished);
        assert!(state.connect_screen, "the same view again closes nothing");
        assert!(state.allows(ConnectionOp::ConnectClaudeCode));
    }

    #[test]
    fn each_snapshot_has_only_its_applicable_actions() {
        for (view, allowed) in [
            (ClaudeCodeView::Finding, vec![]),
            (ClaudeCodeView::NotFound, vec![ConnectionOp::FindClaudeCode]),
            (OUT, vec![ConnectionOp::FindClaudeCode]),
            (
                ClaudeCodeView::SignInUnfinished { version: VERSION },
                vec![ConnectionOp::FindClaudeCode],
            ),
            (
                ClaudeCodeView::SigningIn,
                vec![ConnectionOp::CancelClaudeSignIn],
            ),
            (
                ClaudeCodeView::Ready { version: VERSION },
                vec![ConnectionOp::DisconnectClaudeCode],
            ),
            (
                ClaudeCodeView::CleanupPending,
                vec![ConnectionOp::FindClaudeCode],
            ),
            (ClaudeCodeView::TurnedOff, vec![]),
            (ClaudeCodeView::Unavailable, vec![]),
            (ClaudeCodeView::Busy, vec![ConnectionOp::FindClaudeCode]),
            (ClaudeCodeView::InUse, vec![ConnectionOp::FindClaudeCode]),
            (
                ClaudeCodeView::Unsupported(Unsupported::Shim),
                vec![ConnectionOp::FindClaudeCode],
            ),
            (
                ClaudeCodeView::Unsupported(Unsupported::SignInStore),
                vec![
                    ConnectionOp::FindClaudeCode,
                    ConnectionOp::DisconnectClaudeCode,
                ],
            ),
            (ClaudeCodeView::Failed, vec![ConnectionOp::FindClaudeCode]),
        ] {
            let mut state = ClaudeAccounts::default();
            assert!(state.receive(Some(8), 8, view));
            assert_eq!(state.view, Some(view));
            for op in [
                ConnectionOp::FindClaudeCode,
                ConnectionOp::ConnectClaudeCode,
                ConnectionOp::CancelClaudeSignIn,
                ConnectionOp::DisconnectClaudeCode,
            ] {
                assert_eq!(state.allows(op), allowed.contains(&op), "{view:?} {op:?}");
            }
        }
    }

    #[test]
    fn stale_snapshots_and_failed_sends_do_not_connect() {
        let mut state = ClaudeAccounts::default();
        state.receive(Some(3), 3, OUT);
        state.open_connect();
        assert!(!state.send(ConnectionOp::ConnectClaudeCode, |_| false));
        assert!(state.send_failed);
        assert_eq!(state.view, Some(OUT));
        assert!(!state.receive(Some(3), 2, ClaudeCodeView::SigningIn));
        assert!(state.send_failed);
        state.receive(Some(3), 3, OUT);
        assert!(state.send_failed);
        state.disconnected();
        assert!(!state.receive(None, 3, OUT));
        assert!(!state.allows(ConnectionOp::ConnectClaudeCode));
        state.receive(Some(4), 4, OUT);
        assert!(!state.connect_screen);
    }
}
