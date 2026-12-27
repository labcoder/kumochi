//! Only the microphone has a dialog that answers. Its answer may come on the requesting stack.

use kumochi_protocol::constants::{AppleIds, ProductIdentity};
use kumochi_shell_core::grants::{Access, AttemptId, Guide, How, Offer, Refused, Route, Seen};
use kumochi_shell_core::platform::macos::permission::Permission;
use nsh_platform_macos::objc2_foundation::{NSBundle, NSString, ns_string};

use super::{Attempts, GrantReport, carry_out};

pub(super) fn seen(permission: Permission) -> Seen {
    let (access, offer) = match permission {
        Permission::Granted => (Access::On, Offer::Settings),
        Permission::Undetermined => (Access::Off, Offer::Prompt),
        Permission::Denied => (Access::Off, Offer::Settings),
    };
    Seen { access, offer }
}

/// macOS can terminate an app that requests access without a usage description.
pub(super) fn prepared() -> bool {
    let bundle = NSBundle::mainBundle();
    AppleIds::admitted(ProductIdentity::ACTIVE).is_some_and(|ids| {
        bundle
            .bundleIdentifier()
            .is_some_and(|id| id.isEqualToString(&NSString::from_str(ids.shell)))
    }) && bundle
        .objectForInfoDictionaryKey(ns_string!("NSMicrophoneUsageDescription"))
        .and_then(|value| value.downcast::<NSString>().ok())
        .is_some_and(|text| !text.to_string().trim().is_empty())
}

pub(super) fn prepare(
    how: How,
    read: Option<Permission>,
    prepared: impl FnOnce() -> bool,
) -> Result<Permission, Refused> {
    match read {
        Some(Permission::Undetermined) if how == How::Settings => Err(Refused::Unopened),
        Some(Permission::Undetermined) if !prepared() => Err(Refused::Unprepared),
        Some(Permission::Denied) if how == How::Request => Err(Refused::Spent),
        Some(permission) => Ok(permission),
        None => Err(Refused::Unprepared),
    }
}

/// Returns a route for the worker to report unless the attempt ended or we reported it here.
pub(super) fn press<Prompt: FnOnce()>(
    attempts: &Attempts,
    id: AttemptId,
    ready: impl FnOnce() -> Result<Permission, Refused>,
    tell: impl Fn(GrantReport) + Clone + Send + Sync + 'static,
    prompt: impl FnOnce(Box<dyn Fn(bool) + Send + Sync>) -> Option<Prompt>,
    open: impl FnOnce() -> bool,
) -> Option<Result<Route, Refused>> {
    carry_out(attempts, id, ready, |permission, live| match permission {
        Err(why) => Some(Err(why)),
        Ok(Permission::Denied) => Some(if open() {
            Ok(Route::Settings(Guide::Switch))
        } else {
            Err(Refused::Unopened)
        }),
        Ok(Permission::Granted) => {
            tell(GrantReport::MicrophoneAnswered(id, Access::On));
            None
        }
        Ok(Permission::Undetermined) => {
            let answer = tell.clone();
            let Some(ask) = prompt(Box::new(move |granted| {
                let access = if granted { Access::On } else { Access::Off };
                answer(GrantReport::MicrophoneAnswered(id, access));
            })) else {
                return Some(Err(Refused::Unprepared));
            };
            if live() {
                tell(GrantReport::Asked(id, Ok(Route::Prompt)));
                ask();
            }
            None
        }
    })
    .flatten()
}
