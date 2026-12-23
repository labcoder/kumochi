use kumochi_protocol::message::{
    ConnectionKind, Effort, ErrorKey, ModelChoice, ModelInfo, ModelName, ModelSlug, RunId,
    ScreenHolds, ScreenOff, ThreadId, UserError,
};

use super::{Consent, picture_gate};
use crate::coordinator::{Availability, Coordinator, Input, PictureRoutes, Ready};

fn offer(
    availability: Availability,
    recipient: (ConnectionKind, &ModelSlug),
    pictures: PictureRoutes,
    (capture, enabled): (bool, bool),
) -> ScreenHolds {
    let consent = Consent::new(enabled, false);
    gate(availability, recipient, pictures, (capture, consent))
}

fn gate(
    availability: Availability,
    recipient: (ConnectionKind, &ModelSlug),
    pictures: PictureRoutes,
    (capture, consent): (bool, Consent),
) -> ScreenHolds {
    let mut coordinator = Coordinator::new(ThreadId(1), ThreadId(1), RunId(0), Vec::new());
    coordinator.set_pictures(pictures);
    coordinator
        .handle(Input::Engines(recipient.0, availability))
        .unwrap();
    picture_gate(&coordinator, Some(recipient), capture, consent)
}

fn slug(text: &str) -> ModelSlug {
    ModelSlug::new(text).expect("slug")
}

fn choice(connection: ConnectionKind) -> ModelChoice {
    ModelChoice {
        model: slug("seen"),
        effort: Effort::High,
        connection,
    }
}

fn route(choice: &ModelChoice) -> (ConnectionKind, &ModelSlug) {
    (choice.connection, &choice.model)
}

/// A ready route listing `seen` and `blind`, with `images` the models its fact says see.
fn ready(images: &[&str]) -> Availability {
    let info = |text: &str, name: &str| ModelInfo {
        slug: slug(text),
        display_name: ModelName::new(name).expect("name"),
        supported_efforts: None,
    };
    let mut ready = Ready::fixture();
    ready.models = vec![info("seen", "Seen"), info("blind", "Blind")];
    ready.images = Some(images.iter().map(|text| slug(text)).collect());
    Availability::Ready(ready)
}

fn unavailable() -> Availability {
    Availability::Unavailable(
        UserError::new(ErrorKey::ModelUnavailable, Vec::new(), Vec::new()).expect("error"),
    )
}

fn on(connection: ConnectionKind) -> ScreenHolds {
    ScreenHolds::On {
        model: ModelName::new("Seen").expect("name"),
        connection,
        slug: slug("seen"),
        revision: kumochi_protocol::message::NoticeRevision::FIRST,
    }
}

const BOTH: PictureRoutes = PictureRoutes::new(true, true);

#[test]
fn the_shipped_claude_routes_show_their_picture_capable_models() {
    use ConnectionKind::{AnthropicKey, ClaudeCode};

    assert!(PictureRoutes::SHIPPED.allows(ConnectionKind::ChatGpt));
    for (kind, images, expected) in [
        (AnthropicKey, &["seen"][..], on(AnthropicKey)),
        (
            AnthropicKey,
            &["blind"][..],
            ScreenHolds::Off(ScreenOff::ModelCantSee),
        ),
        (
            AnthropicKey,
            &[][..],
            ScreenHolds::Off(ScreenOff::ModelCantSee),
        ),
        (ClaudeCode, &["seen"][..], on(ClaudeCode)),
        (
            ClaudeCode,
            &[][..],
            ScreenHolds::Off(ScreenOff::ModelCantSee),
        ),
    ] {
        assert_eq!(
            offer(
                ready(images),
                route(&choice(kind)),
                PictureRoutes::SHIPPED,
                (true, true)
            ),
            expected,
            "{kind:?}, {images:?}",
        );
    }
}

#[test]
fn each_claude_switch_opens_only_its_own_route() {
    let key = PictureRoutes::new(true, false);
    let code = PictureRoutes::new(false, true);
    let gate = |kind, routes| offer(ready(&["seen"]), route(&choice(kind)), routes, (true, true));
    assert_eq!(
        gate(ConnectionKind::AnthropicKey, key),
        on(ConnectionKind::AnthropicKey)
    );
    assert_eq!(
        gate(ConnectionKind::ClaudeCode, key),
        ScreenHolds::Off(ScreenOff::ModelCantSee)
    );
    assert_eq!(
        gate(ConnectionKind::ClaudeCode, code),
        on(ConnectionKind::ClaudeCode)
    );
    assert_eq!(
        gate(ConnectionKind::AnthropicKey, code),
        ScreenHolds::Off(ScreenOff::ModelCantSee)
    );
}

#[test]
fn the_claude_gate_checks_capture_then_the_setting_then_the_route_then_the_model() {
    let kind = ConnectionKind::AnthropicKey;
    let cases = [
        (
            ready(&["seen"]),
            false,
            true,
            ScreenHolds::Off(ScreenOff::Unsupported),
        ),
        (
            unavailable(),
            false,
            false,
            ScreenHolds::Off(ScreenOff::Unsupported),
        ),
        (
            ready(&["seen"]),
            true,
            false,
            ScreenHolds::Off(ScreenOff::TurnedOff),
        ),
        (
            unavailable(),
            true,
            false,
            ScreenHolds::Off(ScreenOff::TurnedOff),
        ),
        (
            unavailable(),
            true,
            true,
            ScreenHolds::Off(ScreenOff::NotReady),
        ),
        (
            Availability::Finding,
            true,
            true,
            ScreenHolds::Off(ScreenOff::NotReady),
        ),
        (
            Availability::Ready(Ready::fixture()),
            true,
            true,
            ScreenHolds::Off(ScreenOff::NotReady),
        ),
        (
            ready(&[]),
            true,
            true,
            ScreenHolds::Off(ScreenOff::ModelCantSee),
        ),
        (
            ready(&["blind"]),
            true,
            true,
            ScreenHolds::Off(ScreenOff::ModelCantSee),
        ),
        (ready(&["seen"]), true, true, on(kind)),
    ];
    for (index, (availability, capture, enabled, expected)) in cases.into_iter().enumerate() {
        assert_eq!(
            offer(availability, route(&choice(kind)), BOTH, (capture, enabled)),
            expected,
            "case {index}",
        );
    }
}

/// With the switch off, a model that takes pictures is offered to typed messages only, and a hold
/// reads that as turned off; with no such model a typed message gets the model's reason and a hold
/// still the switch. Mutations: offer it to holds; give typed messages the switch as the reason.
#[test]
fn a_switched_off_screen_is_offered_to_typed_messages_only() {
    let model = choice(ConnectionKind::ChatGpt);
    let typed = |images: &[&str], capture| {
        gate(
            ready(images),
            route(&model),
            BOTH,
            (capture, Consent::Typed),
        )
    };
    let offered = typed(&["seen"], true);
    assert_eq!(
        offered,
        ScreenHolds::TypedOnly {
            model: ModelName::new("Seen").expect("name"),
            connection: model.connection,
            slug: slug("seen"),
            revision: kumochi_protocol::message::NoticeRevision::FIRST,
        }
    );
    assert_eq!(offered.for_hold(), Err(ScreenOff::TurnedOff));
    let blind = typed(&[], true);
    assert_eq!(blind, ScreenHolds::TypedOff(ScreenOff::ModelCantSee));
    assert_eq!(blind.for_hold(), Err(ScreenOff::TurnedOff));
    let consent = (true, Consent::Typed);
    let unread = gate(Availability::Finding, route(&model), BOTH, consent);
    assert_eq!(unread, ScreenHolds::TypedOff(ScreenOff::NotReady));
    assert_eq!(
        typed(&["seen"], false),
        ScreenHolds::Off(ScreenOff::Unsupported)
    );
}

#[test]
fn a_picture_fact_for_an_unlisted_model_shows_nothing() {
    let mut chosen = choice(ConnectionKind::ClaudeCode);
    chosen.model = slug("gone");
    assert_eq!(
        offer(ready(&["gone"]), route(&chosen), BOTH, (true, true)),
        ScreenHolds::Off(ScreenOff::ModelCantSee),
    );
}
