//! What the shell is told about updates (`docs/development/updates.md`).

use serde::{Deserialize, Serialize};

/// Where this copy stands with updates, for Settings → About.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateView {
    /// The switch: check once a day and download.
    pub automatic: bool,
    /// When an answer was last read, in Unix seconds.
    pub checked: Option<u64>,
    /// The version the last answer named, when it is higher than this copy's.
    pub newer: Option<String>,
    /// The check running now, or how the last pressed one ended.
    pub check: UpdateCheck,
    /// The page where a person gets the latest version themselves.
    pub page: String,
}

/// A check for a newer version.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateCheck {
    /// None runs, and the last pressed one, if any, got its answer.
    #[default]
    Idle,
    /// One is asking now.
    Running,
    /// The one the person pressed got no answer. A daily check that fails says nothing.
    Failed,
}

#[cfg(test)]
mod tests {
    use super::{UpdateCheck, UpdateView};
    use crate::message::{ControlToShell, SettingsOp};

    #[test]
    fn the_update_messages_are_appended() {
        for (op, bytes) in [
            (SettingsOp::SetAutoUpdate(false), &[29, 0][..]),
            (SettingsOp::SetAutoUpdate(true), &[29, 1]),
            (SettingsOp::CheckForUpdates, &[30]),
        ] {
            assert_eq!(postcard::to_allocvec(&op).expect("encodes"), bytes);
            assert_eq!(
                postcard::from_bytes::<SettingsOp>(bytes).expect("decodes"),
                op
            );
        }
        let view = ControlToShell::Update(UpdateView {
            automatic: true,
            checked: Some(5),
            newer: Some("1.1.0".to_owned()),
            check: UpdateCheck::Failed,
            page: "https://p".to_owned(),
        });
        let bytes = [&[56, 1, 1, 5, 1, 5][..], b"1.1.0", &[2, 9], b"https://p"].concat();
        assert_eq!(postcard::to_allocvec(&view).expect("encodes"), bytes);
        assert_eq!(
            postcard::from_bytes::<ControlToShell>(&bytes).expect("decodes"),
            view
        );
    }
}
