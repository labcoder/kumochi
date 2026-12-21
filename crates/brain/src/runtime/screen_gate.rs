//! The image gate on every route: whether a hold shows its model the screen now, or why not.
//! `ChatGPT` reads its account's catalog except in the offline marks replay. Other routes and
//! the marks replay read their own availability (docs/development/screen.md, "The brain's hold
//! client").

use kumochi_protocol::message::{
    ConnectionKind, ModelSlug, NoticeRevision, ScreenHolds, ScreenOff,
};

use crate::coordinator::{Availability, PictureRoutes};

impl super::Brain {
    /// The gate for a hold for `recipient`, a model on a route, with `capture` whether this platform and its worker can
    /// capture that kind of hold and `enabled` the user's switch for it.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the platform's capture and the user's switch for that kind of hold"
    )]
    pub(super) fn picture_gate(
        &self,
        recipient: Option<(ConnectionKind, &ModelSlug)>,
        capture: bool,
        enabled: bool,
    ) -> ScreenHolds {
        #[cfg(draw_replay)]
        let offline_marks = self.marks;
        #[cfg(not(draw_replay))]
        let offline_marks = false;
        match recipient {
            Some(recipient) if recipient.0 != ConnectionKind::ChatGpt || offline_marks => {
                available_offer(
                    self.coordinator.availability_of(recipient.0),
                    recipient,
                    self.coordinator.pictures(),
                    capture,
                    enabled,
                )
            }
            _ => self.account.screen_holds(recipient, capture, enabled),
        }
    }
}

/// A gate backed by route availability, checked in `Accounts::screen_holds`' order:
/// capture, the user's switch, a ready route, then the chosen model listed there with the route's
/// switch on and the route's fresh fact that it takes pictures.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the caller supplies the platform's capture and the user's switch"
)]
fn available_offer(
    availability: &Availability,
    (connection, slug): (ConnectionKind, &ModelSlug),
    pictures: PictureRoutes,
    capture: bool,
    enabled: bool,
) -> ScreenHolds {
    if !capture {
        return ScreenHolds::Off(ScreenOff::Unsupported);
    }
    if !enabled {
        return ScreenHolds::Off(ScreenOff::TurnedOff);
    }
    let Availability::Ready(ready) = availability else {
        return ScreenHolds::Off(ScreenOff::NotReady);
    };
    ready
        .models
        .iter()
        .find(|info| info.slug == *slug)
        .filter(|_| pictures.allows(connection) && ready.images.contains(slug))
        .map_or(ScreenHolds::Off(ScreenOff::ModelCantSee), |info| {
            ScreenHolds::On {
                model: info.display_name.clone(),
                connection,
                slug: slug.clone(),
                revision: NoticeRevision::FIRST,
            }
        })
}

#[cfg(test)]
#[path = "screen_gate_tests.rs"]
mod tests;
