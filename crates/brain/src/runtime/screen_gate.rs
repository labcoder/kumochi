//! Applies capture and consent to the coordinator's picture availability.

use kumochi_protocol::message::{
    ConnectionKind, ModelSlug, NoticeRevision, ScreenHolds, ScreenOff,
};

use crate::coordinator::Coordinator;

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the caller supplies the platform's capture and the user's switch"
)]
pub(super) fn picture_gate(
    coordinator: &Coordinator,
    recipient: Option<(ConnectionKind, &ModelSlug)>,
    capture: bool,
    enabled: bool,
) -> ScreenHolds {
    if !capture {
        return ScreenHolds::Off(ScreenOff::Unsupported);
    }
    if !enabled {
        return ScreenHolds::Off(ScreenOff::TurnedOff);
    }
    let Some((kind, slug)) = recipient else {
        return ScreenHolds::Off(ScreenOff::NotReady);
    };
    match coordinator.picture_model(kind, slug) {
        Ok((route, model)) => ScreenHolds::On {
            model: model.display_name.clone(),
            connection: route.kind,
            slug: model.slug.clone(),
            revision: NoticeRevision::FIRST,
        },
        Err(off) => ScreenHolds::Off(off),
    }
}

#[cfg(test)]
#[path = "screen_gate_tests.rs"]
mod tests;
