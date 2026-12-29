use std::cell::{Cell, RefCell};
use std::time::Instant;

use kumochi_protocol::message::{
    AccountView, ClaudeCodeView, ConnectionsView, KeyRejection, KeyView,
};
use kumochi_shell_core::connections::{Action, ActionKind, Connections, Provider, Surface};
use kumochi_shell_core::key_paste::Removal;
use kumochi_shell_core::link::LinkEvent;
use nsh_core::element::{
    Component, Interactive, IntoElement, NoEvent, ParentElement, Root, Scope, view,
};
use nsh_core::{Core, EventKind, MountItem, Points, Size};

use super::{Mode, Mount, Projection, Settings};
use crate::platform::TextEngine;
use crate::platform::shell::connections::{Admission, Input};
use crate::words::catalog;

struct ProviderRows;

thread_local! {
    static GIVEN: Cell<Option<(Mode, KeyView)>> = const { Cell::new(None) };
    static INLINE: Cell<Option<crate::platform::shell::connections::Inline>> = const { Cell::new(None) };
    static SESSION: Cell<Option<Admission>> = const { Cell::new(None) };
}

impl Component for ProviderRows {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl nsh_core::element::IntoElement {
        let (mode, key) = GIVEN.take().expect("one Connections fixture");
        let now = Instant::now();
        let mut model = Connections::default();
        model.set_session(Some(1));
        model.admit_key_paste();
        model.open(Surface::Settings, |_| false);
        for event in [
            LinkEvent::Account {
                generation: 1,
                view: AccountView::SignedOut {
                    revocation_unconfirmed: false,
                },
            },
            LinkEvent::Connections {
                generation: 1,
                view: ConnectionsView {
                    anthropic: key,
                    anthropic_revision: Some(1),
                    claude_code: ClaudeCodeView::NotFound,
                },
            },
            LinkEvent::GitHub {
                generation: 1,
                view: kumochi_protocol::message::GitHubView::ConnectedUnlisted {
                    login: kumochi_protocol::message::GitHubLogin::new("example").unwrap(),
                    listing: false,
                },
                received_at: now,
            },
        ] {
            model.receive(&event, now, |_| false);
        }
        let settings = Settings::new(crate::platform::shortcut_section);
        settings.connections.set(Projection {
            rows: model.rows(now),
            inline: INLINE.take(),
            ..Projection::default()
        });
        let mount = Mount::new(|| true, |_| {});
        let rows = view()
            .child(mount.section(settings, || true, |_| {}, mode))
            .child(mount.confirmation(settings.connections, || true, |_| {}));
        if SESSION.take().is_some() {
            return view()
                .on_press(move |(): &()| {
                    settings
                        .connections
                        .update(|p| p.admission = SESSION.take());
                })
                .child(rows)
                .into_element();
        }
        rows.into_element()
    }
}

#[test]
fn reconnect_remounts_an_empty_editor_on_the_same_connections_visit() {
    use crate::platform::shell::connections::Inline;
    use std::sync::Arc;
    let mut core = Core::new(TextEngine::default(), Size::new(Points(332.), Points(900.)));
    core.set_tokens(crate::ui::theme::tokens().unwrap());
    let first = Arc::new(());
    let second = Arc::new(());
    SESSION.set(Some(Admission(Arc::downgrade(&first))));
    GIVEN.set(Some((Mode::Settings, KeyView::Ready)));
    INLINE.set(Some(Inline {
        access: crate::platform::shell::connections::KeyAccess::Editable,
        removal: Removal::None,
        failure: None,
        view: KeyView::Missing,
        revision: None,
        attempt: None,
    }));
    core.mount_root(&Root::new::<ProviderRows>(|| ()));
    let initial = core.commit().unwrap().items;
    let field = |items: &[MountItem]| {
        items
            .iter()
            .find_map(|item| match item {
                MountItem::Input { id, config } if config.sensitive => Some(*id),
                _ => None,
            })
            .expect("fresh editor")
    };
    let trigger = initial
        .iter()
        .find_map(|item| match item {
            MountItem::Create { id, .. } if core.listens(*id, EventKind::Press) => Some(*id),
            _ => None,
        })
        .unwrap();
    let mut old = field(&initial);
    for generation in [Some(&first), None, Some(&second)] {
        SESSION.set(generation.map(|a| Admission(Arc::downgrade(a))));
        assert!(core.component_event(
            trigger,
            EventKind::Press,
            &nsh_core::EventPayload::Press(nsh_core::PressEvent::default())
        ));
        let items = core.commit().map_or_default(|batch| batch.items);
        assert!(!core.listens(old, EventKind::SubmitEditing));
        let new = field(&items);
        assert_ne!(old, new);
        assert!(items.iter().any(|item| matches!(item, MountItem::InputValue {id, text, count: 0, .. } if *id == new && text.is_empty())));
        old = new;
    }
}

#[test]
fn welcome_names_disconnect_not_chatgpts_retry_for_an_unconfirmed_key_removal() {
    use crate::platform::shell::connections::{Inline, KeyAccess};
    let mut core = Core::new(TextEngine::default(), Size::new(Points(332.), Points(900.)));
    core.set_tokens(crate::ui::theme::tokens().unwrap());
    GIVEN.set(Some((Mode::Welcome, KeyView::Ready)));
    INLINE.set(Some(Inline {
        access: KeyAccess::Locked,
        removal: Removal::Retry,
        failure: None,
        view: KeyView::Ready,
        revision: Some(1),
        attempt: None,
    }));
    core.mount_root(&Root::new::<ProviderRows>(|| ()));
    let items = core.commit().unwrap().items;
    assert!(says(&items, "Disconnect again in Settings → Connections."));
    assert!(!says(&items, "Retry is in Settings → Connections."));
}

#[test]
fn inline_entry_replaces_only_the_key_actions_and_never_prefills_a_saved_key() {
    use crate::platform::shell::connections::Inline;
    for (mode, width) in [(Mode::Settings, 332.0), (Mode::Welcome, 304.0)] {
        for verified in [false, true] {
            let mut core = Core::new(
                TextEngine::default(),
                Size::new(Points(width), Points(900.0)),
            );
            core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
            GIVEN.set(Some((mode, KeyView::Ready)));
            INLINE.set(Some(Inline {
                access: crate::platform::shell::connections::KeyAccess::Editable,
                removal: Removal::None,
                failure: None,
                view: KeyView::Ready,
                revision: verified.then_some(1),
                attempt: None,
            }));
            core.mount_root(&Root::new::<ProviderRows>(|| ()));
            let items = core.commit().expect("inline connections").items;
            let fields = items
                .iter()
                .filter_map(|item| match item {
                    MountItem::Input { id, config } if config.sensitive => Some((*id, config)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let [(node, config)] = fields.as_slice() else {
                panic!("one sensitive field")
            };
            assert_eq!(config.submit(), nsh_core::SubmitBehavior::Submit);
            assert_eq!(config.paste_behavior, nsh_core::PasteBehavior::Request);
            assert_eq!(config.max_length, Some(2048));
            assert!(config.secure);
            assert_eq!(
                config.placeholder,
                if verified {
                    "••••••••"
                } else {
                    "Type or paste a key"
                }
            );
            let values = items
                .iter()
                .filter_map(|item| match item {
                    MountItem::InputValue {
                        id, text, count, ..
                    } if id == node => Some((text.as_str(), *count)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(values, [("", 0)]);
            for event in [
                EventKind::SensitiveChange,
                EventKind::PasteRequest,
                EventKind::SubmitEditing,
            ] {
                assert!(core.listens(*node, event));
            }
            let labels = items
                .iter()
                .filter_map(|item| match item {
                    MountItem::ViewProps { props, .. } => props.accessibility.label.as_deref(),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(labels.contains(&"ChatGPT plan, Continue with ChatGPT"));
            assert!(!labels.contains(&"Anthropic API key, Paste and check key"));
            assert_eq!(
                labels.contains(&"Anthropic API key, Disconnect"),
                mode == Mode::Settings
            );
            let words = items
                .iter()
                .filter_map(|item| match item {
                    MountItem::Text { text, .. } => Some(text.text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(words.contains(&"Anthropic bills your account for model usage."));
            assert!(words.contains(&"Kumochi checks the key with Anthropic before saving it and each time Kumochi starts."));
            assert!(!words.contains(&"Only verified keys are saved."));
            assert!(!words.contains(&"Kumochi checks saved keys with Anthropic at startup."));
            assert!(items.iter().any(|item| matches!(item, MountItem::ViewProps { id, props }
                if id == node && props.accessibility.hint.as_deref() == Some(if verified { "Key saved" } else { config.placeholder.as_str() }))));
            assert_eq!(words.contains(&"Verified"), verified);
        }
    }
}

#[test]
fn native_observations_update_the_eye_without_replacing_the_field_or_rolling_back() {
    use crate::platform::shell::connections::Inline;
    use nsh_core::sensitive::SensitiveState;
    let mut core = Core::new(TextEngine::default(), Size::new(Points(304.), Points(900.)));
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    GIVEN.set(Some((Mode::Welcome, KeyView::Ready)));
    INLINE.set(Some(Inline {
        access: crate::platform::shell::connections::KeyAccess::Editable,
        removal: Removal::None,
        failure: None,
        view: KeyView::Ready,
        revision: Some(1),
        attempt: None,
    }));
    core.mount_root(&Root::new::<ProviderRows>(|| ()));
    let items = core.commit().expect("mounted connections").items;
    let node = items
        .iter()
        .find_map(|item| match item {
            MountItem::Input { id, config } if config.sensitive => Some(*id),
            _ => None,
        })
        .expect("one editor");
    let eye = items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some("Show key") =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("named toggle");
    let parent = |child| {
        items
            .iter()
            .find_map(|item| match item {
                MountItem::Insert {
                    child: id, parent, ..
                } if *id == child => Some(*parent),
                _ => None,
            })
            .unwrap()
    };
    let submit = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == "Submit" => Some(parent(*id)),
            _ => None,
        })
        .expect("Submit stays mounted while verified");
    for button in [eye, submit] {
        let wrapper = parent(button);
        assert_eq!(parent(wrapper), parent(node));
        assert!(!core.listens(button, EventKind::Press));
        assert!(items.iter().any(|item| matches!(item,
            MountItem::ViewProps { id, props } if *id == button && props.accessibility.state.disabled
        )));
        assert!(items.iter().any(|item| matches!(item,
            MountItem::ViewProps { id, props } if *id == wrapper && props.focusable == Some(false)
        )));
        assert!(items.iter().any(|item| matches!(item,
            MountItem::ViewStyle { id, style } if *id == wrapper && style.hidden
        )));
    }
    for (epoch, shown) in [(2, true), (1, false), (3, false)] {
        let state = SensitiveState {
            visit: 1,
            epoch,
            shown,
            filled: true,
        };
        core.component_event(node, EventKind::SensitiveChange, &state.to_payload());
        let items = core.commit().map_or_default(|batch| batch.items);
        for button in [eye, submit] {
            assert!(!items.iter().any(|i| matches!(i, MountItem::Delete { id } | MountItem::Remove { id } if *id == button)));
            if epoch == 2 {
                assert!(items.iter().any(|i| matches!(i, MountItem::ViewStyle { id, style } if *id == parent(button) && !style.hidden)));
            }
        }
        assert!(
            !items
                .iter()
                .any(|item| matches!(item, MountItem::Remove { id } if *id == node))
        );
        let pressed = items.iter().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == eye => props.accessibility.state.pressed,
            _ => None,
        });
        assert_eq!(
            pressed,
            match epoch {
                2 => Some(nsh_core::Checked::True),
                1 => None,
                _ => Some(nsh_core::Checked::False),
            }
        );
    }
}

#[test]
fn disconnect_consent_retires_the_field_but_keeps_the_originating_button() {
    use crate::platform::shell::connections::Inline;
    use kumochi_protocol::message::KeyCheckOutcome;
    let clock = nsh_core::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let mut core = Core::new(TextEngine::default(), Size::new(Points(332.), Points(900.)));
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    GIVEN.set(Some((Mode::Settings, KeyView::Ready)));
    INLINE.set(Some(Inline {
        access: crate::platform::shell::connections::KeyAccess::Editable,
        removal: Removal::None,
        failure: None,
        view: KeyView::Ready,
        revision: Some(1),
        attempt: Some((1, KeyCheckOutcome::Unverified)),
    }));
    core.mount_root(&Root::new::<ProviderRows>(|| ()));
    let items = core.commit().expect("mounted connections").items;
    let refusal = "Couldn’t verify this key. Try again.";
    assert!(says(&items, refusal));
    core.run_component_tasks();
    clock.advance_to(clock.now() + std::time::Duration::from_secs(10));
    core.run_component_tasks();
    assert!(!says(
        &core.commit().map_or_default(|batch| batch.items),
        "Verified"
    ));
    let field = items
        .iter()
        .find_map(|item| match item {
            MountItem::Input { id, config } if config.sensitive => Some(*id),
            _ => None,
        })
        .expect("one editor");
    let remove = items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref()
                    == Some("Anthropic API key, Disconnect") =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("removal button");
    assert!(core.component_event(
        remove,
        EventKind::Press,
        &nsh_core::EventPayload::Press(nsh_core::PressEvent::default())
    ));
    let dialog = core.commit().expect("dialog coverage").items;
    assert!(!core.listens(field, EventKind::PasteRequest));
    assert!(core.listens(remove, EventKind::Press));
    let cancel = dialog
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some("Cancel") =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("cancel");
    assert!(core.component_event(
        cancel,
        EventKind::Press,
        &nsh_core::EventPayload::Press(nsh_core::PressEvent::default())
    ));
    assert!(says(&core.commit().unwrap().items, refusal));
}

#[test]
fn narrow_connections_keep_all_offered_actions_in_bounds_and_in_tab_order() {
    // 520pt Settings minus panel padding, tabs, gap, and scroll-content padding;
    // 360pt Welcome minus the 28pt window padding on each side.
    for (mode, width) in [(Mode::Settings, 332.0), (Mode::Welcome, 304.0)] {
        for key in [KeyView::Ready, KeyView::Rejected(KeyRejection::Refused)] {
            let mut core = Core::new(
                TextEngine::default(),
                Size::new(Points(width), Points(900.0)),
            );
            core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
            core.set_tree_order_tracking(true);
            GIVEN.set(Some((mode, key)));
            core.mount_root(&Root::new::<ProviderRows>(|| ()));
            let items = core.commit().expect("provider rows mounted").items;
            let order = items
                .iter()
                .find_map(|item| match item {
                    MountItem::TreeOrder(order) => Some(order),
                    _ => None,
                })
                .expect("tab traversal order");
            let frame = |node| {
                items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::Frame { id, frame } if *id == node => Some(*frame),
                        _ => None,
                    })
                    .expect("action laid out")
            };
            let mut labels = Vec::new();
            for node in order {
                let Some(props) = items.iter().rev().find_map(|item| match item {
                    MountItem::ViewProps { id, props } if id == node => Some(props),
                    _ => None,
                }) else {
                    continue;
                };
                if props.accessibility.role != nsh_core::AccessibilityRole::Button {
                    continue;
                }
                let label = props.accessibility.label.as_deref().expect("named action");
                assert!(
                    props.focus_stop(core.listens(*node, EventKind::Press)),
                    "{label}"
                );
                let parent = items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::Insert { parent, child, .. } if child == node => Some(*parent),
                        _ => None,
                    })
                    .expect("action strip");
                let button = frame(*node);
                let strip = frame(parent);
                assert!(
                    button.origin.x >= Points(0.0)
                        && button.origin.y >= Points(0.0)
                        && button.size.width > Points(0.0)
                        && button.right() <= strip.size.width
                        && button.bottom() <= strip.size.height
                        && strip.right() <= Points(width),
                    "{label}: {button:?} outside {strip:?} at {width}pt"
                );
                labels.push(label);
            }
            let mut expected = vec![
                "ChatGPT plan, Continue with ChatGPT",
                "Via Claude Code, Look again",
                "Anthropic API key, Paste and check key",
                "Anthropic API key, Check connection",
            ];
            if mode == Mode::Settings {
                expected.extend([
                    "Anthropic API key, Disconnect",
                    "GitHub, Refresh",
                    "GitHub, Disconnect",
                ]);
            }
            assert_eq!(labels, expected, "{width}pt, {key:?}");
        }
    }
}

thread_local! {
    static NEXT: Cell<Option<Projection>> = const { Cell::new(None) };
    static PRESSED: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
}

/// Settings' Connections: a press on the whole shows `NEXT`, and one on a row's button joins `PRESSED`.
struct LiveRows;

impl Component for LiveRows {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let settings = Settings::new(crate::platform::shortcut_section);
        if let Some(initial) = NEXT.take() {
            settings.connections.set(initial);
        }
        let send = |input| {
            if let Input::Press(_, action) | Input::ConfirmDisconnect(_, action) = input {
                PRESSED.with_borrow_mut(|pressed| pressed.push(action));
            }
        };
        let mount = Mount::new(|| true, |_| {});
        view()
            .on_press(move |(): &()| {
                settings
                    .connections
                    .set(NEXT.take().expect("the next rows"));
            })
            .child(mount.section(settings, || true, send, Mode::Settings))
            .child(mount.confirmation(settings.connections, || true, send))
    }
}

fn saved_key_projection(
    attempt: Option<(u64, kumochi_protocol::message::KeyCheckOutcome)>,
) -> Projection {
    use crate::platform::shell::connections::Inline;
    Projection {
        admission: SESSION.take(),
        inline: Some(Inline {
            access: crate::platform::shell::connections::KeyAccess::Editable,
            removal: Removal::None,
            failure: None,
            view: KeyView::Ready,
            revision: Some(4),
            attempt,
        }),
        ..Projection::default()
    }
}

fn live_rows() -> (Core<TextEngine>, nsh_core::NodeId, Vec<MountItem>) {
    let mut core = Core::new(TextEngine::default(), Size::new(Points(332.), Points(900.)));
    core.set_tokens(crate::ui::theme::tokens().unwrap());
    core.mount_root(&Root::new::<LiveRows>(|| ()));
    let items = core.commit().unwrap().items;
    let whole = items
        .iter()
        .find_map(|item| match item {
            MountItem::Create { id, .. } if core.listens(*id, EventKind::Press) => Some(*id),
            _ => None,
        })
        .unwrap();
    (core, whole, items)
}

fn press(core: &mut Core<TextEngine>, id: nsh_core::NodeId) -> Vec<MountItem> {
    assert!(core.component_event(
        id,
        EventKind::Press,
        &nsh_core::EventPayload::Press(nsh_core::PressEvent::default())
    ));
    core.commit().map_or_default(|b| b.items)
}

#[test]
fn checking_after_a_refused_entry_shows_checking_then_verified() {
    after_refusal(ActionKind::Check);
}

#[test]
fn only_confirming_disconnect_replaces_a_refusal_with_the_removal_result() {
    after_refusal(ActionKind::Disconnect);
}

fn after_refusal(kind: ActionKind) {
    use kumochi_protocol::message::KeyCheckOutcome;
    let now = Instant::now();
    let mut model = Connections::default();
    model.set_session(Some(1));
    model.open(Surface::Settings, |_| false);
    model.admit_key_entry_for_test();
    let check = kind == ActionKind::Check;
    let initial = if check {
        KeyView::Unconfirmed
    } else {
        KeyView::Ready
    };
    model.receive(
        &LinkEvent::Connections {
            generation: 1,
            view: ConnectionsView {
                anthropic: initial,
                anthropic_revision: Some(4),
                claude_code: ClaudeCodeView::NotFound,
            },
        },
        now,
        |_| true,
    );
    let (mut core, whole, _) = live_rows();
    let show = |core: &mut Core<TextEngine>, view, removal, attempt| {
        let mut next = saved_key_projection(attempt);
        let key = next.inline.as_mut().unwrap();
        key.view = view;
        key.removal = removal;
        next.rows = model.rows(now);
        NEXT.set(Some(next));
        press(core, whole)
    };
    let button = |items: &[MountItem], name: &str| {
        items
            .iter()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref() == Some(name) =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {name}"))
    };
    let refusal = "Couldn’t verify this key. Try again.";
    let items = show(
        &mut core,
        initial,
        Removal::None,
        Some((1, KeyCheckOutcome::Unverified)),
    );
    assert!(says(&items, refusal));
    if check {
        press(
            &mut core,
            button(&items, "Anthropic API key, Check connection"),
        );
    } else {
        let disconnect = button(&items, "Anthropic API key, Disconnect");
        let question = press(&mut core, disconnect);
        assert!(says(
            &press(&mut core, button(&question, "Cancel")),
            refusal
        ));
        assert_eq!(PRESSED.take(), []);
        let question = press(&mut core, disconnect);
        press(&mut core, button(&question, "Disconnect"));
    }
    assert!(matches!(PRESSED.take().as_slice(), [a] if a.kind() == kind));
    let steps = if check {
        [
            (KeyView::Checking, Removal::None, "Checking key"),
            (KeyView::Ready, Removal::None, "Verified"),
        ]
    } else {
        [
            (KeyView::Checking, Removal::Waiting, "Removing key"),
            (
                KeyView::Checking,
                Removal::Retry,
                "Couldn't confirm the disconnect. Try again.",
            ),
        ]
    };
    for (view, removal, expected) in steps {
        let items = show(&mut core, view, removal, None);
        assert!(says(&items, expected), "{expected}");
        assert!(!says(&items, refusal));
    }
}

#[test]
fn verified_is_announced_only_on_the_transition_from_checking_to_ready() {
    use crate::platform::shell::connections::KeyAccess;
    use kumochi_protocol::message::KeyCheckOutcome;
    NEXT.set(Some(saved_key_projection(None)));
    let (mut core, whole, items) = live_rows();
    let polite = |node| {
        items.iter().any(|item| matches!(item,
        MountItem::ViewProps { id, props }
            if *id == node && props.accessibility.live_region == nsh_core::LiveRegion::Polite
    ))
    };
    let node = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text.is_empty() && polite(*id) => Some(*id),
            _ => None,
        })
        .expect("the key row mounts its empty announcement text before checking");
    let mut show = |view, revision, attempt| {
        let mut next = saved_key_projection(attempt);
        let key = next.inline.as_mut().unwrap();
        key.view = view;
        key.revision = Some(revision);
        if matches!(
            attempt,
            Some((_, KeyCheckOutcome::Checked | KeyCheckOutcome::ReadyToSubmit))
        ) {
            key.access = KeyAccess::Checking;
        }
        NEXT.set(Some(next));
        press(&mut core, whole)
            .into_iter()
            .filter_map(|item| match item {
                MountItem::Text { id, text, .. } if id == node && !text.text.is_empty() => {
                    Some(text.text.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let silent: [&str; 0] = [];
    assert_eq!(show(KeyView::Ready, 4, None), silent);
    assert_eq!(show(KeyView::Checking, 4, None), ["Checking key"]);
    assert_eq!(show(KeyView::Checking, 4, None), silent);
    assert_eq!(show(KeyView::Ready, 4, None), ["Verified"]);
    assert_eq!(show(KeyView::Ready, 4, None), silent);
    assert_eq!(
        show(KeyView::Ready, 4, Some((1, KeyCheckOutcome::ReadyToSubmit))),
        ["Checking key"]
    );
    assert_eq!(show(KeyView::Ready, 4, None), silent);
    let saving = Some((2, KeyCheckOutcome::Checked));
    assert_eq!(show(KeyView::Checking, 4, saving), ["Checking key"]);
    assert_eq!(show(KeyView::Ready, 5, saving), silent);
    assert_eq!(show(KeyView::Ready, 5, None), ["Verified"]);
    assert_eq!(show(KeyView::Ready, 5, None), silent);
    let refused = Some((3, KeyCheckOutcome::Unverified));
    assert_eq!(
        show(KeyView::Ready, 5, refused),
        ["Couldn’t verify this key. Try again."]
    );
    assert_eq!(show(KeyView::Ready, 5, refused), silent);
}

#[test]
fn a_lost_replacement_reports_once_when_the_saved_key_is_usable_again() {
    use crate::platform::shell::connections::KeyAccess::{Checking, Editable, Locked, Unavailable};
    use kumochi_protocol::message::KeyCheckOutcome::{ReadyToSubmit, Unverified};
    let (mut core, whole, _) = live_rows();
    let mut show = |access, view, outcome| {
        let mut next = saved_key_projection(Some((1, outcome)));
        let key = next.inline.as_mut().unwrap();
        key.access = access;
        key.view = view;
        if view == KeyView::Missing {
            key.revision = None;
        }
        NEXT.set(Some(next));
        press(&mut core, whole)
    };
    let retry = "Couldn’t verify this key. Try again.";
    assert!(says(
        &show(Checking, KeyView::Ready, ReadyToSubmit),
        "Checking key"
    ));
    let offline = show(Unavailable, KeyView::Missing, Unverified);
    assert!(says(&offline, "Kumochi can't accept a key right now."));
    assert!(!says(&offline, retry));
    assert!(!says(&show(Locked, KeyView::Missing, Unverified), retry));
    assert!(!says(&show(Locked, KeyView::Checking, Unverified), retry));
    let back = show(Editable, KeyView::Ready, Unverified);
    assert!(says(&back, retry));
    assert!(!says(&back, "Verified"));
    show(Unavailable, KeyView::Missing, Unverified);
    assert!(says(
        &show(Editable, KeyView::Ready, Unverified),
        "Verified"
    ));
}

#[test]
fn a_failed_replacement_keeps_the_reason_instead_of_restoring_the_saved_placeholder() {
    use kumochi_protocol::message::{
        KeyCheckFailure,
        KeyCheckOutcome::{Failed, ReadyToSubmit, Rejected, Unverified},
    };
    use std::time::{Duration, SystemTime};
    let clock = nsh_core::time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let (mut core, whole, _) = live_rows();
    let publish = |core: &mut Core<TextEngine>, attempt| {
        NEXT.set(Some(saved_key_projection(attempt)));
        assert!(core.component_event(
            whole,
            EventKind::Press,
            &nsh_core::EventPayload::Press(nsh_core::PressEvent::default())
        ));
        core.run_component_tasks();
        core.commit().map_or_default(|batch| batch.items)
    };
    let dots = |items: &[MountItem]| {
        items.iter().any(|item| {
            matches!(item, MountItem::Input { config, .. }
        if config.sensitive && config.placeholder == "••••••••")
        })
    };
    let says = |items: &[MountItem], expected: &str| {
        items
            .iter()
            .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == expected))
    };
    assert!(dots(&publish(&mut core, None)));
    for (id, outcome, reason) in [
        (
            1,
            Rejected(KeyRejection::Refused),
            "Anthropic didn't accept this API key.",
        ),
        (2, Unverified, "Couldn’t verify this key. Try again."),
    ] {
        let checking = publish(&mut core, Some((id, ReadyToSubmit)));
        assert!(says(&checking, "Checking key"));
        let failed = publish(&mut core, Some((id, outcome)));
        assert!(says(&failed, reason));
        assert!(!dots(&failed));
        assert!(!dots(&publish(&mut core, None)));
        core.run_component_tasks();
        clock.advance_to(clock.now() + Duration::from_secs(9));
        core.run_component_tasks();
        assert!(!dots(&core.commit().map_or_default(|batch| batch.items)));
    }
    clock.advance_to(clock.now() + Duration::from_secs(1));
    core.run_component_tasks();
    assert!(!dots(&core.commit().map_or_default(|batch| batch.items)));
    let retry = "Couldn’t verify this key. Try again.";
    for (id, outcome, expected) in [
        (
            3,
            Rejected(KeyRejection::Format),
            "That doesn't look like an Anthropic API key.",
        ),
        (4, Unverified, retry),
        (5, Failed(KeyCheckFailure::Unavailable), retry),
        (6, Unverified, retry),
    ] {
        if id == 6 {
            let reading = publish(&mut core, Some((id, Failed(KeyCheckFailure::Unknown))));
            assert!(says(&reading, "Checking saved key"));
        }
        let failed = publish(&mut core, Some((id, outcome)));
        assert!(says(&failed, expected), "attempt {id}");
        core.run_component_tasks();
        clock.advance_to(clock.now() + Duration::from_secs(10));
        core.run_component_tasks();
        assert!(!dots(&core.commit().map_or_default(|batch| batch.items)));
        publish(&mut core, None);
        let admission = std::sync::Arc::new(());
        SESSION.set(Some(Admission(std::sync::Arc::downgrade(&admission))));
        assert!(says(&publish(&mut core, Some((id, outcome))), expected));
    }
    let mut offline = saved_key_projection(Some((6, Unverified)));
    offline.inline.as_mut().unwrap().access =
        crate::platform::shell::connections::KeyAccess::Unavailable;
    NEXT.set(Some(offline));
    assert!(core.component_event(
        whole,
        EventKind::Press,
        &nsh_core::EventPayload::Press(nsh_core::PressEvent::default())
    ));
    assert!(says(
        &core.commit().unwrap().items,
        "Kumochi can't accept a key right now."
    ));
    assert!(says(&publish(&mut core, None), "Verified"));
}

#[test]
fn a_failed_native_clear_replaces_the_dead_input_and_explains_the_loss() {
    use crate::platform::shell::connections::Inline;
    use nsh_core::sensitive::SensitiveState;
    let mut core = Core::new(TextEngine::default(), Size::new(Points(332.), Points(900.)));
    core.set_tokens(crate::ui::theme::tokens().unwrap());
    GIVEN.set(Some((Mode::Settings, KeyView::Ready)));
    INLINE.set(Some(Inline {
        access: crate::platform::shell::connections::KeyAccess::Editable,
        removal: Removal::None,
        failure: None,
        view: KeyView::Ready,
        revision: Some(4),
        attempt: None,
    }));
    core.mount_root(&Root::new::<ProviderRows>(|| ()));
    let id = core
        .commit()
        .unwrap()
        .items
        .into_iter()
        .find_map(|item| match item {
            MountItem::Input { id, config } if config.sensitive => Some(id),
            _ => None,
        })
        .unwrap();
    for (epoch, visit, filled) in [(11, 1, true), (12, 2, false)] {
        let state = SensitiveState {
            epoch,
            visit,
            filled,
            shown: false,
        };
        assert!(core.component_event(id, EventKind::SensitiveChange, &state.to_payload()));
    }
    let items = core.commit().unwrap().items;
    assert!(!core.listens(id, EventKind::SubmitEditing));
    assert!(items.iter().any(|item| matches!(item, MountItem::Input { id: new, config } if *new != id && config.sensitive && config.placeholder == "Type or paste a key")));
    assert!(items.iter().any(|item| matches!(item, MountItem::Text { text, .. } if text.text == "Couldn’t verify this key. Try again.")));
}

#[test]
fn removal_and_retry_override_the_saved_key_even_while_the_model_says_checking() {
    use crate::platform::shell::connections::Inline;
    use kumochi_protocol::message::{
        ConnectionOp, ControlToBrain, ControlToShell, KeyRemovalFailure,
    };
    let now = Instant::now();
    let mut model = Connections::default();
    model.set_session(Some(1));
    model.open(Surface::Settings, |_| false);
    model.receive(
        &LinkEvent::Connections {
            generation: 1,
            view: ConnectionsView {
                anthropic: KeyView::Ready,
                anthropic_revision: Some(4),
                claude_code: ClaudeCodeView::NotFound,
            },
        },
        now,
        |_| false,
    );
    let disconnect = model
        .rows(now)
        .into_iter()
        .find(|r| r.provider == Provider::ClaudeKey)
        .unwrap()
        .actions
        .into_iter()
        .find(|a| a.kind() == ActionKind::Disconnect)
        .unwrap();
    let mut request = None;
    assert!(model.disconnect_confirmed(&disconnect, |op| {
        if let ControlToBrain::Connection(ConnectionOp::RemoveAnthropicKey {
            request: id, ..
        }) = op
        {
            request = Some(id);
        }
        true
    }));
    let mut core = Core::new(TextEngine::default(), Size::new(Points(332.), Points(900.)));
    core.set_tokens(crate::ui::theme::tokens().unwrap());
    core.mount_root(&Root::new::<LiveRows>(|| ()));
    let whole = core
        .commit()
        .unwrap()
        .items
        .into_iter()
        .find_map(|item| match item {
            MountItem::Create { id, .. } if core.listens(id, EventKind::Press) => Some(id),
            _ => None,
        })
        .unwrap();
    for notice in [
        "Removing key",
        "Couldn't confirm the disconnect. Try again.",
    ] {
        NEXT.set(Some(Projection {
            rows: model.rows(now),
            inline: Some(Inline {
                access: crate::platform::shell::connections::KeyAccess::Editable,
                removal: model.key_paste().removal(),
                failure: model.key_paste().failure(),
                view: model.key_paste().view().unwrap(),
                revision: Some(4),
                attempt: None,
            }),
            ..Projection::default()
        }));
        assert!(core.component_event(
            whole,
            EventKind::Press,
            &nsh_core::EventPayload::Press(nsh_core::PressEvent::default())
        ));
        let items = core.commit().unwrap().items;
        assert!(
            items
                .iter()
                .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == notice)),
            "{notice}"
        );
        assert!(!items.iter().any(|item| matches!(item, MountItem::Input { config, .. } if config.sensitive && (config.editable || config.placeholder == "••••••••"))));
        model.receive(
            &LinkEvent::KeyStage {
                generation: 1,
                reply: ControlToShell::AnthropicKeyRemoved {
                    request: request.unwrap(),
                    result: Err(KeyRemovalFailure::Unconfirmed),
                },
            },
            now,
            |_| false,
        );
    }
}

/// A row's buttons stay mounted, and so keep the focus, while the row's words change, and a press is
/// for the row as it shows then. Mutation: read the whole row where the buttons are made, or press the
/// action a button was made with.
#[test]
fn a_rows_buttons_stay_while_the_row_says_something_else() {
    use crate::platform::shell::connections::Inline;
    let typed = Inline {
        access: crate::platform::shell::connections::KeyAccess::Editable,
        removal: Removal::None,
        failure: None,
        view: KeyView::Missing,
        revision: None,
        attempt: None,
    };
    for inline in [None, Some(typed)] {
        let now = Instant::now();
        let mut model = Connections::default();
        model.set_session(Some(1));
        model.open(Surface::Settings, |_| false);
        let mut core = Core::new(TextEngine::default(), Size::new(Points(332.), Points(900.)));
        core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
        core.mount_root(&Root::new::<LiveRows>(|| ()));
        let mut items = core.commit().expect("mounted connections").items;
        let whole = items.iter().find_map(|item| match item {
            MountItem::Create { id, .. } if core.listens(*id, EventKind::Press) => Some(*id),
            _ => None,
        });
        let whole = whole.expect("the rows' own press");
        let press = nsh_core::EventPayload::Press(nsh_core::PressEvent::default());
        let mut mounted = None;
        let mut checks = Vec::new();
        for refused in [KeyRejection::Credit, KeyRejection::RateLimited] {
            let event = LinkEvent::Connections {
                generation: 1,
                view: ConnectionsView {
                    anthropic: KeyView::Rejected(refused),
                    anthropic_revision: Some(1),
                    claude_code: ClaudeCodeView::NotFound,
                },
            };
            model.receive(&event, now, |_| false);
            let rows = model.rows(now);
            let row = rows.iter().find(|row| row.provider == Provider::ClaudeKey);
            let row = row.expect("the key's row").clone();
            NEXT.set(Some(Projection {
                rows,
                inline: inline.map(|key| Inline {
                    view: KeyView::Rejected(refused),
                    revision: Some(1),
                    ..key
                }),
                ..Projection::default()
            }));
            assert!(core.component_event(whole, EventKind::Press, &press));
            items.extend(core.commit().map_or_default(|batch| batch.items));

            let says = catalog().get(row.notice.expect("why it was refused"));
            assert!(
                items.iter().any(
                    |item| matches!(item, MountItem::Text { text, .. } if text.text.as_str() == says)
                ),
                "{says}"
            );
            let buttons = [ActionKind::Check, ActionKind::Disconnect].map(|kind| {
                let action = row.actions.iter().find(|action| action.kind() == kind);
                let label = catalog().get(action.expect("offered").label());
                let name = format!("{}, {label}", catalog().get(row.provider.title()));
                let named = items.iter().rev().find_map(|item| match item {
                    MountItem::ViewProps { id, props }
                        if props.accessibility.label.as_deref() == Some(name.as_str()) =>
                    {
                        Some(*id)
                    }
                    _ => None,
                });
                named.unwrap_or_else(|| panic!("no {name}"))
            });
            assert_eq!(*mounted.get_or_insert(buttons), buttons, "{says}");
            assert!(core.listens(buttons[1], EventKind::Press), "{says}");
            assert!(core.component_event(buttons[0], EventKind::Press, &press));
            checks.extend(
                row.actions
                    .iter()
                    .find(|action| action.kind() == ActionKind::Check)
                    .cloned(),
            );
        }
        assert_eq!(PRESSED.take(), checks);
        assert_ne!(checks[0], checks[1]);
    }
}

thread_local! {
    static ASKED: Cell<Option<(Mode, AccountView)>> = const { Cell::new(None) };
}

/// Connections with its question, for an account in the view `ASKED` holds. An answer joins
/// `PRESSED`.
struct Asking;

impl Component for Asking {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (mode, account) = ASKED.take().expect("one account");
        let now = Instant::now();
        let mut model = Connections::default();
        model.set_session(Some(1));
        model.open(Surface::Settings, |_| false);
        let event = LinkEvent::Account {
            generation: 1,
            view: account,
        };
        model.receive(&event, now, |_| false);
        let settings = Settings::new(crate::platform::shortcut_section);
        settings.connections.set(Projection {
            rows: model.rows(now),
            ..Projection::default()
        });
        let send = |input| {
            if let Input::ConfirmDisconnect(_, action) = input {
                PRESSED.with_borrow_mut(|pressed| pressed.push(action));
            }
        };
        let mount = Mount::new(|| true, |_| {});
        view()
            .child(mount.section(settings, || true, send, mode))
            .child(mount.confirmation(settings.connections, || true, send))
    }
}

fn asking(mode: Mode, account: AccountView) -> (Core<TextEngine>, Vec<MountItem>) {
    let mut core = Core::new(TextEngine::default(), Size::new(Points(332.), Points(900.)));
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    ASKED.set(Some((mode, account)));
    core.mount_root(&Root::new::<Asking>(|| ()));
    let items = core.commit().expect("mounted connections").items;
    (core, items)
}

fn says(items: &[MountItem], words: &str) -> bool {
    (items.iter()).any(|item| matches!(item, MountItem::Text { text, .. } if text.text == words))
}

#[test]
fn disconnect_explains_only_what_happens_to_this_connection() {
    use kumochi_shell_core::strings::Text;

    thread_local! {
        static PROVIDER: Cell<Option<Provider>> = const { Cell::new(None) };
    }
    struct Disconnect;
    impl Component for Disconnect {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            super::confirm(
                PROVIDER.take().unwrap(),
                Text::ConnectionDisconnect,
                || {},
                || {},
            )
        }
    }

    let explanations = [
        (Provider::ChatGptPlan, Text::AccountSignOutBody),
        (Provider::ChatGptPlan, Text::AccountSignOutRegistration),
        (Provider::ClaudePlan, Text::ClaudeDisconnectBody),
        (Provider::ClaudeKey, Text::AnthropicRemoveBody),
        (Provider::GitHub, Text::ConnectionDisconnectHelp),
    ];
    for provider in [
        Provider::ChatGptPlan,
        Provider::ClaudePlan,
        Provider::ClaudeKey,
        Provider::GitHub,
    ] {
        let mut core = Core::new(TextEngine::default(), Size::new(Points(332.), Points(480.)));
        core.set_tokens(crate::ui::theme::tokens().unwrap());
        PROVIDER.set(Some(provider));
        core.mount_root(&Root::new::<Disconnect>(|| ()));
        let items = core.commit().expect("disconnect question").items;
        for (owner, text) in explanations {
            assert_eq!(
                says(&items, &catalog().get(text)),
                provider == owner,
                "{provider:?} {text:?}"
            );
        }
    }
}

/// The question says what its answer does, Cancel sends nothing, and the answer sends the row's own
/// action. Mutations: ask every one as Disconnect; send on Cancel.
#[test]
fn each_chatgpt_question_says_what_its_answer_does() {
    use kumochi_protocol::message::{Cleanup, PlanState, SavedSignInFailure};
    let leaving = AccountView::SigningOut {
        cleanup: Cleanup::Refused,
        revocation_unconfirmed: false,
    };
    let missing = AccountView::SavedSignInUnavailable {
        reason: SavedSignInFailure::Missing,
        checkable: true,
        forget: Some(4),
        checking: false,
        revocation_unconfirmed: false,
    };
    let ready = AccountView::SignedIn {
        plan: PlanState::Enabled,
        email: None,
        recovery: None,
    };
    for (account, control, title, answer) in [
        (leaving, "Retry", "Retry the ChatGPT sign-out?", "Retry"),
        (
            missing,
            "Forget saved sign-in",
            "Forget the saved ChatGPT sign-in?",
            "Forget",
        ),
        (
            ready,
            "Disconnect",
            "Disconnect this connection?",
            "Disconnect",
        ),
    ] {
        let (mut core, mut items) = asking(Mode::Settings, account);
        let mut press = |label: &str| {
            let named = items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref() == Some(label) =>
                {
                    Some(*id)
                }
                _ => None,
            });
            let named = named.unwrap_or_else(|| panic!("no {label}"));
            let press = nsh_core::EventPayload::Press(nsh_core::PressEvent::default());
            assert!(
                core.component_event(named, EventKind::Press, &press),
                "{label}"
            );
            let shown = core.commit().map_or_default(|batch| batch.items);
            items.extend(shown.iter().cloned());
            shown
        };
        let row = format!("ChatGPT plan, {control}");
        assert!(says(&press(&row), title), "{title}");
        press("Cancel");
        assert_eq!(PRESSED.take(), [], "{title}: Cancel sends nothing");
        assert!(says(&press(&row), title), "{title}");
        press(answer);
        let sent = PRESSED.take();
        let sent: Vec<_> = sent.iter().map(|it| catalog().get(it.label())).collect();
        assert_eq!(sent, [control]);
    }
}

/// Welcome can't end a sign-out, so its row says where the Retry it names is. Mutation: say it in
/// Settings too, or nowhere.
#[test]
fn welcome_says_where_an_unfinished_sign_outs_retry_is() {
    use kumochi_protocol::message::Cleanup;
    for (mode, offered) in [(Mode::Settings, true), (Mode::Welcome, false)] {
        let leaving = AccountView::SigningOut {
            cleanup: Cleanup::Refused,
            revocation_unconfirmed: false,
        };
        let (_core, items) = asking(mode, leaving);
        let button = items.iter().any(|item| {
            matches!(item, MountItem::ViewProps { props, .. }
                if props.accessibility.label.as_deref() == Some("ChatGPT plan, Retry"))
        });
        assert_eq!(button, offered);
        assert_eq!(
            says(&items, "Retry is in Settings → Connections."),
            !offered
        );
    }
}

type CheckedRow = (
    Provider,
    Option<crate::platform::shell::connections::Inline>,
    [LinkEvent; 3],
    [&'static str; 2],
);

/// Each kind of row that offers Check, takes it away while it checks, then offers it again: what it
/// hears for each, and the button's name before and after.
fn checked_rows() -> [CheckedRow; 4] {
    use crate::platform::shell::connections::Inline;
    use kumochi_protocol::message::{AccountRecovery, Cleanup, GitHubLogin, GitHubView, PlanState};
    let key = |anthropic| LinkEvent::Connections {
        generation: 1,
        view: ConnectionsView {
            anthropic,
            anthropic_revision: Some(1),
            claude_code: ClaudeCodeView::NotFound,
        },
    };
    let login = || GitHubLogin::new("example").expect("fixture login");
    let github = |view| LinkEvent::GitHub {
        generation: 1,
        view,
        received_at: Instant::now(),
    };
    let refused = || key(KeyView::Rejected(KeyRejection::Credit));
    let typed = Inline {
        access: crate::platform::shell::connections::KeyAccess::Editable,
        removal: Removal::None,
        failure: None,
        view: KeyView::Missing,
        revision: None,
        attempt: None,
    };
    let key_name = "Anthropic API key, Check connection";
    let account = |view| LinkEvent::Account {
        generation: 1,
        view,
    };
    [
        (
            Provider::ChatGptPlan,
            None,
            [
                account(AccountView::Busy),
                account(AccountView::SigningOut {
                    cleanup: Cleanup::Running,
                    revocation_unconfirmed: false,
                }),
                account(AccountView::SignedIn {
                    plan: PlanState::Enabled,
                    email: None,
                    recovery: Some(AccountRecovery::Retry),
                }),
            ],
            ["ChatGPT plan, Try again", "ChatGPT plan, Retry"],
        ),
        (
            Provider::ClaudeKey,
            None,
            [refused(), key(KeyView::Checking), refused()],
            [key_name; 2],
        ),
        (
            Provider::ClaudeKey,
            Some(typed),
            [refused(), key(KeyView::Checking), refused()],
            [key_name; 2],
        ),
        (
            Provider::GitHub,
            None,
            [
                github(GitHubView::ConnectedUnlisted {
                    login: login(),
                    listing: false,
                }),
                github(GitHubView::ConnectedUnlisted {
                    login: login(),
                    listing: true,
                }),
                github(GitHubView::NotVerified { login: login() }),
            ],
            ["GitHub, Refresh", "GitHub, Check again"],
        ),
    ]
}

/// Someone who presses Check stays on it while the row checks and offers nothing, and as it comes back
/// under other words. Until then its name says it's unavailable and a press does nothing, and it goes
/// once the focus leaves. Mutations: offer only what the row does; keep it without the focus; send its
/// press; know it by its words; name it the same throughout.
#[test]
fn a_focused_check_stays_while_its_row_checks() {
    for (provider, inline, events, [before, after]) in checked_rows() {
        let now = Instant::now();
        let mut model = Connections::default();
        model.set_session(Some(1));
        model.open(Surface::Settings, |_| false);
        let mut core = Core::new(TextEngine::default(), Size::new(Points(332.), Points(900.)));
        core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
        core.mount_root(&Root::new::<LiveRows>(|| ()));
        let mut items = core.commit().expect("mounted connections").items;
        let whole = items.iter().find_map(|item| match item {
            MountItem::Create { id, .. } if core.listens(*id, EventKind::Press) => Some(*id),
            _ => None,
        });
        let whole = whole.expect("the rows' own press");
        let press = nsh_core::EventPayload::Press(nsh_core::PressEvent::default());
        let mut show =
            |core: &mut Core<TextEngine>, items: &mut Vec<MountItem>, event: &LinkEvent| {
                model.receive(event, now, |_| false);
                let rows = model.rows(now);
                let row = rows.iter().find(|row| row.provider == provider);
                let mut offered = row.expect("the row").actions.iter();
                let offered = offered.find(|it| it.kind() == ActionKind::Check).cloned();
                NEXT.set(Some(Projection {
                    rows,
                    inline,
                    ..Projection::default()
                }));
                assert!(core.component_event(whole, EventKind::Press, &press));
                items.extend(core.commit().map_or_default(|batch| batch.items));
                offered
            };
        let named = |items: &[MountItem], id| {
            items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id: it, props } if *it == id => {
                    props.accessibility.label.as_deref().map(str::to_owned)
                }
                MountItem::AccessibilityLabel { id: it, label } if *it == id => {
                    label.as_deref().map(str::to_owned)
                }
                _ => None,
            })
        };
        assert!(show(&mut core, &mut items, &events[0]).is_some());
        let check = items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some(before) =>
            {
                Some(*id)
            }
            _ => None,
        });
        let check = check.unwrap_or_else(|| panic!("no {before}"));
        let focus = |core: &mut Core<TextEngine>, items: &mut Vec<MountItem>, states, event| {
            core.set_states(check, states);
            core.component_event(check, event, &nsh_core::EventPayload::None);
            core.run_frame(nsh_core::time::now());
            items.extend(core.commit().map_or_default(|batch| batch.items));
        };
        core.run_frame(nsh_core::time::now());
        items.extend(core.commit().map_or_default(|batch| batch.items));
        focus(
            &mut core,
            &mut items,
            nsh_core::tailwind::state::FOCUSED,
            EventKind::Focus,
        );

        assert_eq!(show(&mut core, &mut items, &events[1]), None);
        assert_eq!(named(&items, check), Some(format!("{before}, unavailable")));
        assert!(core.component_event(check, EventKind::Press, &press));
        assert_eq!(PRESSED.take(), []);

        let back = show(&mut core, &mut items, &events[2]);
        assert!(back.is_some());
        assert_eq!(named(&items, check).as_deref(), Some(after));
        assert!(core.component_event(check, EventKind::Press, &press));
        assert_eq!(PRESSED.take(), Vec::from_iter(back));

        assert_eq!(show(&mut core, &mut items, &events[1]), None);
        assert_eq!(named(&items, check), Some(format!("{after}, unavailable")));
        focus(&mut core, &mut items, 0, EventKind::Blur);
        assert!(
            !core.listens(check, EventKind::Press),
            "gone with the focus"
        );
    }
}
