use std::cell::Cell;
use std::time::Instant;

use kumochi_protocol::message::{
    AccountView, ClaudeCodeView, ConnectionsView, KeyRejection, KeyView,
};
use kumochi_shell_core::connections::Connections;
use kumochi_shell_core::link::LinkEvent;
use nsh_core::element::{Component, NoEvent, Root, Scope};
use nsh_core::{Core, EventKind, MountItem, Points, Size};

use super::{Mode, Mount, Projection, Settings};
use crate::platform::TextEngine;

struct ProviderRows;

thread_local! {
    static GIVEN: Cell<Option<(Mode, KeyView)>> = const { Cell::new(None) };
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
        model.open(|_| false);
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
            ..Projection::default()
        });
        Mount::new(|| true, |_| {}).section(settings, || true, |_| {}, mode)
    }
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
                "Claude plan, Look again",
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
