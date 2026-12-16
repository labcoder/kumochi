//! Open at login: the app bundle's login item, `SMAppService.mainApp`, through `NativeShell`'s
//! Mac backend. System Settings' Login Items is the setting's only record, as Task Manager's
//! Startup apps is on Windows: an item waiting there for the user's approval is theirs to turn on.

use std::io;

use nsh_core::desktop::{LoginItemBackend as _, LoginItemStatus};
use nsh_platform_macos::LoginItem;

use super::Mac;
use crate::platform::{Login, LoginChange, LoginState};

impl Login for Mac {
    // shortcut: off until a signed bundle's register, approval and removal are checked on a Mac;
    // turn it on after that check, with General's approval line naming Login Items.
    const LOGIN: bool = false;

    fn login() -> Option<LoginState> {
        state(LoginItem.status())
    }

    fn set_login(to: LoginChange) -> bool {
        done(to, LoginItem.set(to == LoginChange::On))
    }
}

/// The row's state for the item's `status`; none when it can't be read or this run has no item.
fn state(status: io::Result<LoginItemStatus>) -> Option<LoginState> {
    match status.ok()? {
        LoginItemStatus::Enabled => Some(LoginState::On),
        LoginItemStatus::Disabled => Some(LoginState::Off),
        LoginItemStatus::RequiresApproval => Some(LoginState::OffInStartupApps),
        _ => None,
    }
}

/// Whether a change `to` that left `status` did what it asked: a registration waiting for the
/// user's approval didn't, since only they can turn it on.
fn done(to: LoginChange, status: io::Result<LoginItemStatus>) -> bool {
    matches!(
        (to, status),
        (LoginChange::On, Ok(LoginItemStatus::Enabled))
            | (LoginChange::Off, Ok(LoginItemStatus::Disabled))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed() -> io::Result<LoginItemStatus> {
        Err(io::ErrorKind::PermissionDenied.into())
    }

    /// Mutations: read an approval wait as on or off, or an unavailable item as off.
    #[test]
    fn the_row_reads_the_items_status_and_nothing_it_cant_read() {
        assert_eq!(
            [
                LoginItemStatus::Enabled,
                LoginItemStatus::Disabled,
                LoginItemStatus::RequiresApproval,
                LoginItemStatus::Unavailable,
            ]
            .map(|status| state(Ok(status))),
            [
                Some(LoginState::On),
                Some(LoginState::Off),
                Some(LoginState::OffInStartupApps),
                None,
            ]
        );
        assert_eq!(state(failed()), None);
    }

    /// Mutations: count an approval wait as on, or a refusal as done.
    #[test]
    fn a_change_is_done_only_when_the_item_is_what_it_asked() {
        use LoginChange::{Off, On};
        use LoginItemStatus::{Disabled, Enabled, RequiresApproval, Unavailable};
        let cases = [
            (On, Ok(Enabled), true),
            (On, Ok(RequiresApproval), false),
            (On, Ok(Disabled), false),
            (On, Ok(Unavailable), false),
            (On, failed(), false),
            (Off, Ok(Disabled), true),
            (Off, Ok(Enabled), false),
            (Off, Ok(RequiresApproval), false),
            (Off, failed(), false),
        ];
        for (to, status, expected) in cases {
            let shown = format!("{to:?} {status:?}");
            assert_eq!(done(to, status), expected, "{shown}");
        }
    }
}
