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
    /// Where the newer version's file stands on this computer.
    pub download: UpdateDownload,
    /// The page where a person gets the latest version themselves.
    pub page: String,
    /// How many times installing the file that is here was started and left this copy as it is.
    pub tried: u8,
}

impl UpdateView {
    /// Whether Restart to update is offered: a newer version is here whole, and its installer
    /// may still be started.
    #[must_use]
    pub fn installs(&self) -> bool {
        let ready = self.newer.is_some() && self.download == UpdateDownload::Ready;
        ready && self.tried < crate::constants::UPDATE_INSTALL_TRIES
    }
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

/// The newer version's file on this computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateDownload {
    /// None is on its way, and none is known to be here.
    #[default]
    None,
    /// It is on its way, with so many hundredths here.
    Fetching(u8),
    /// It is here whole and is what the answer named.
    Ready,
    /// It didn't all arrive. The next check goes on from what did.
    Cut,
    /// What arrived wasn't what the answer named, and was deleted.
    Refused,
    /// The disk has no room for it.
    NoSpace,
    /// This copy can't be replaced where it is, so nothing was asked for. Appended.
    NoPlace,
}

#[cfg(test)]
mod tests {
    use super::{UpdateCheck, UpdateDownload, UpdateView};
    use crate::message::{ControlToBrain, ControlToShell, SettingsOp};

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
        let restart = postcard::to_allocvec(&ControlToBrain::RestartToUpdate).expect("encodes");
        assert_eq!(restart, [55]);
        let view = ControlToShell::Update(UpdateView {
            automatic: true,
            checked: Some(5),
            newer: Some("1.1.0".to_owned()),
            check: UpdateCheck::Failed,
            download: UpdateDownload::Fetching(42),
            page: "https://p".to_owned(),
            tried: 1,
        });
        let bytes = [
            &[56, 1, 1, 5, 1, 5][..],
            b"1.1.0",
            &[2, 1, 42, 9],
            b"https://p",
            &[1],
        ]
        .concat();
        assert_eq!(postcard::to_allocvec(&view).expect("encodes"), bytes);
        assert_eq!(
            postcard::from_bytes::<ControlToShell>(&bytes).expect("decodes"),
            view
        );
        let last = postcard::to_allocvec(&UpdateDownload::NoPlace).expect("encodes");
        assert_eq!(last, [6], "after every state an older reader knows");
    }
}
