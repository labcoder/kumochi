//! Applies capture and consent to the coordinator's picture availability.

use kumochi_protocol::message::{
    ConnectionKind, ModelSlug, NoticeRevision, ScreenHolds, ScreenOff,
};

use crate::coordinator::Coordinator;

/// What the user lets show the model the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Consent {
    /// Holds, and typed messages that ask.
    Standing,
    /// Only a typed message that asks.
    Typed,
    /// Nothing.
    Off,
}

impl Consent {
    /// By the user's switch, and whether typed messages may ask at all.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the caller supplies the user's switch and the release's"
    )]
    pub(super) const fn new(switch: bool, typed: bool) -> Self {
        match (switch, typed) {
            (true, _) => Self::Standing,
            (false, true) => Self::Typed,
            (false, false) => Self::Off,
        }
    }
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the caller supplies the platform's capture"
)]
pub(super) fn picture_gate(
    coordinator: &Coordinator,
    recipient: Option<(ConnectionKind, &ModelSlug)>,
    capture: bool,
    consent: Consent,
) -> ScreenHolds {
    if !capture {
        return ScreenHolds::Off(ScreenOff::Unsupported);
    }
    if consent == Consent::Off {
        return ScreenHolds::Off(ScreenOff::TurnedOff);
    }
    let found = recipient
        .ok_or(ScreenOff::NotReady)
        .and_then(|(kind, slug)| coordinator.picture_model(kind, slug));
    let (route, info) = match found {
        Ok(found) => found,
        Err(off) if consent == Consent::Standing => return ScreenHolds::Off(off),
        // A hold's reason is the user's switch, whatever the model could take.
        Err(_) => return ScreenHolds::Off(ScreenOff::TurnedOff),
    };
    let (model, connection) = (info.display_name.clone(), route.kind);
    let (slug, revision) = (info.slug.clone(), NoticeRevision::FIRST);
    if consent == Consent::Typed {
        ScreenHolds::TypedOnly {
            model,
            connection,
            slug,
            revision,
        }
    } else {
        ScreenHolds::On {
            model,
            connection,
            slug,
            revision,
        }
    }
}

#[cfg(test)]
#[path = "screen_gate_tests.rs"]
mod tests;
