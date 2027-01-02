//! Closed Claude Code state and reason labels.

use fluent_bundle::FluentArgs;
use kumochi_protocol::message::{ClaudeCodeView, ErrorKey, Unsupported};

use super::{Strings, Text, error_id};

/// Where Claude Code keeps its sign-in in a keychain, not in Kumochi's folder, what is said of
/// removing it has words of its own.
const KEYCHAIN: bool = crate::platform::CLAUDE_KEYCHAIN;
pub(super) const FOLDER: &str = if KEYCHAIN {
    "error-claude-code-folder-macos"
} else {
    "error-claude-code-folder"
};
pub(super) const CLEANUP_PENDING: &str = if KEYCHAIN {
    "error-claude-code-cleanup-pending-macos"
} else {
    "error-claude-code-cleanup-pending"
};

impl Text {
    /// What a Disconnect of Claude Code removes, said before it does.
    pub const CLAUDE_DISCONNECT: Self = if KEYCHAIN {
        Self::ClaudeDisconnectBodyMacos
    } else {
        Self::ClaudeDisconnectBody
    };
}

/// Whether `key` is Claude Code's own state on this computer, which its catalog id says; what
/// Anthropic answered through it has other ids, and its own saved cause.
pub fn claude_code_state(key: ErrorKey) -> bool {
    error_id(key).starts_with("error-claude-code-")
}

impl Strings {
    pub fn claude_status(&self, view: Option<ClaudeCodeView>) -> String {
        let mut args = FluentArgs::new();
        let id = match view {
            None => "claude-status-waiting",
            Some(ClaudeCodeView::Finding) => "claude-status-finding",
            Some(ClaudeCodeView::NotFound) => "claude-status-not-found",
            Some(ClaudeCodeView::TurnedOff) => "claude-status-off",
            Some(ClaudeCodeView::SigningIn) => "claude-status-signing",
            Some(ClaudeCodeView::CleanupPending) => CLEANUP_PENDING,
            Some(ClaudeCodeView::Disconnecting) => "claude-status-disconnecting",
            Some(ClaudeCodeView::InUse) => "claude-status-in-use",
            Some(ClaudeCodeView::Unavailable) => "claude-status-unavailable",
            Some(ClaudeCodeView::Busy) => "error-claude-code-busy",
            Some(ClaudeCodeView::Failed) => "error-claude-code-failed",
            Some(ClaudeCodeView::FolderUnavailable) => FOLDER,
            Some(ClaudeCodeView::SignInUnfinished { .. }) => "claude-status-unfinished",
            Some(
                view @ (ClaudeCodeView::SignedOut { version }
                | ClaudeCodeView::Ready { version, .. }),
            ) => {
                args.set("version", version.to_string());
                if matches!(view, ClaudeCodeView::SignedOut { .. }) {
                    "claude-status-out"
                } else {
                    "claude-status-ready"
                }
            }
            Some(ClaudeCodeView::Unsupported(reason)) => {
                let reason = match reason {
                    Unsupported::Shim => "shim",
                    Unsupported::SignInStore if KEYCHAIN => "elsewhere",
                    Unsupported::SignInStore => "store",
                };
                args.set("reason", reason);
                "claude-status-unsupported"
            }
        };
        self.format(id, Some(&args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumochi_protocol::message::ClaudeVersion;

    /// A new Claude Code key reaches Chat by its catalog id, unless history saves its cause.
    #[test]
    fn every_claude_code_key_is_its_state_or_has_a_saved_cause() {
        use ErrorKey::{
            ClaudeCodeAccess, ClaudeCodeAuth, ClaudeCodeBilling, ClaudeCodeInvalid,
            ClaudeCodeOverloaded, ClaudeCodeRateLimited,
        };
        let saved = [
            ClaudeCodeAccess,
            ClaudeCodeAuth,
            ClaudeCodeBilling,
            ClaudeCodeInvalid,
            ClaudeCodeOverloaded,
            ClaudeCodeRateLimited,
        ];
        for key in ErrorKey::ALL {
            let claude = format!("{key:?}").starts_with("ClaudeCode");
            assert_eq!(
                claude_code_state(key),
                claude && !saved.contains(&key),
                "{key:?}"
            );
        }
    }

    #[test]
    fn every_closed_state_and_reason_has_localized_copy() {
        let strings = Strings::english();
        let version = ClaudeVersion {
            major: 2,
            minor: 1,
            patch: 306,
        };
        assert_eq!(
            strings.claude_status(Some(ClaudeCodeView::Finding)),
            "Looking for Claude Code…"
        );
        assert_eq!(
            strings.claude_status(Some(ClaudeCodeView::SignedOut { version })),
            "Claude Code 2.1.306 is signed out."
        );
        assert_eq!(
            strings.claude_status(Some(ClaudeCodeView::Ready { version })),
            "Claude Code 2.1.306 is ready."
        );
        for (view, text) in [
            (None, "Waiting for Claude Code status…"),
            (
                Some(ClaudeCodeView::TurnedOff),
                "Claude Code is turned off in config.",
            ),
            (Some(ClaudeCodeView::NotFound), "Claude Code was not found."),
            (Some(ClaudeCodeView::SigningIn), "Signing in…"),
            (
                Some(ClaudeCodeView::CleanupPending),
                if KEYCHAIN {
                    "Kumochi couldn’t finish removing its Claude Code sign-in. Unlock your login keychain and close anything using Kumochi’s Claude Code folder, then choose Disconnect again in Settings → Connections."
                } else {
                    "Kumochi couldn't finish removing its Claude Code folder. Close anything using it, then choose Disconnect again in Settings → Connections."
                },
            ),
            (
                Some(ClaudeCodeView::FolderUnavailable),
                if KEYCHAIN {
                    "Claude Code can’t be used here, because Kumochi couldn’t be sure to remove everything it saves on this Mac. To remove Kumochi’s Claude Code folder, choose Disconnect in Settings → Connections."
                } else {
                    "Kumochi can't use its Claude Code folder. To remove just that folder, choose Disconnect in Settings → Connections."
                },
            ),
            (
                Some(ClaudeCodeView::Disconnecting),
                "Removing Kumochi’s Claude Code sign-in…",
            ),
            (
                Some(ClaudeCodeView::InUse),
                "Another Kumochi session is using Claude Code. Close that session, then look again.",
            ),
            (
                Some(ClaudeCodeView::Unavailable),
                "Claude Code is unavailable. Restart Kumochi before trying again.",
            ),
            (
                Some(ClaudeCodeView::Busy),
                "Claude Code is still finishing an earlier question. Try again in a moment.",
            ),
            (
                Some(ClaudeCodeView::Unsupported(Unsupported::Shim)),
                "This Claude Code installation is a wrapper or shim, not the native executable.",
            ),
            (
                Some(ClaudeCodeView::Unsupported(Unsupported::SignInStore)),
                if KEYCHAIN {
                    "Claude Code saved this sign-in where Kumochi can’t find it, so Kumochi can’t use it. Disconnect removes what Kumochi can find, but the sign-in may stay on this Mac. You can end it on your Claude account page."
                } else {
                    "This build cannot use Claude Code’s sign-in store."
                },
            ),
            (
                Some(ClaudeCodeView::Failed),
                "Claude Code didn't start correctly. Update Claude Code or try again.",
            ),
            (
                Some(ClaudeCodeView::SignInUnfinished { version }),
                "Sign-in didn’t finish. Try again and finish it in your browser. Kumochi can’t take a pasted code on a Mac.",
            ),
        ] {
            assert_eq!(strings.claude_status(view), text, "{view:?}");
        }
    }
}
