use std::cell::RefCell;

use kumochi_protocol::message::{TaskCounts, ThreadId};
use kumochi_shell_core::presence::typing::Submission;
use nsh_core::element::{Component, NoEvent, Root, Runtime, Scope};
use nsh_core::{Core, EventKind, EventPayload, MountItem, Points, Size as Extent};

use super::*;
use crate::platform::TextEngine;
use crate::ui::theme as palette;

fn card(id: u64, title: &str, line: Option<CardLine>) -> Card {
    Card {
        id: ThreadId(id),
        title: title.into(),
        line,
        moved_ms: now_ms(),
    }
}

fn ready(groups: Vec<(Group, Vec<Card>)>, sleeping: u32) -> Cards {
    Cards {
        groups,
        counts: Some(TaskCounts {
            needs_you: 1,
            sleeping,
        }),
        list: List::Ready,
        ..Cards::default()
    }
}

fn said(cards: &Cards, words: &str) -> (String, String) {
    status(cards, words, &Strings::english())
}

#[test]
fn the_list_says_its_state_and_the_empty_line_only_once_a_page_shows_nothing() {
    let none = || (String::new(), String::new());
    let loading = Cards {
        list: List::Loading,
        ..ready(Vec::new(), 0)
    };
    assert_eq!(said(&loading, ""), ("Loading tasks…".into(), String::new()));
    let offline = Cards {
        list: List::Offline,
        ..ready(Vec::new(), 0)
    };
    assert_eq!(said(&offline, "").0, "Reconnect to load tasks.");
    assert_eq!(
        said(&ready(Vec::new(), 0), ""),
        (
            "No tasks yet".into(),
            "Start one for anything you'd like kept apart from our chat.".into()
        )
    );
    assert_eq!(
        said(&ready(Vec::new(), 2), ""),
        none(),
        "only sleeping tasks: Show sleeping speaks for them"
    );
    let searched = Cards {
        searching: true,
        ..ready(Vec::new(), 2)
    };
    assert_eq!(
        said(&searched, " zebra "),
        ("Nothing matches “zebra”.".into(), String::new())
    );
    let listed = ready(vec![(Group::Done, vec![card(2, "Clouds deck", None)])], 0);
    assert_eq!(said(&listed, ""), none());
    let too_long = Cards {
        too_long: true,
        list: List::Loading,
        ..ready(Vec::new(), 0)
    };
    assert_eq!(said(&too_long, "").0, "That search is too long to send.");
}

struct Overview;

impl Component for Overview {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::new();
        state.cards.set(shown());
        content(state, |_| {})
    }
}

/// Every group but Earlier, with two sleeping tasks hidden.
fn shown() -> Cards {
    ready(
        vec![
            (
                Group::NeedsYou,
                vec![card(
                    2,
                    "Trip to Lisbon",
                    Some(CardLine::Said("Which dates work?".into())),
                )],
            ),
            (
                Group::Working,
                vec![card(
                    3,
                    "Pricing notes",
                    Some(CardLine::Phase(Phase::Answering)),
                )],
            ),
            (
                Group::Done,
                vec![
                    card(
                        4,
                        "Clouds deck",
                        Some(CardLine::Said("Here are your slides".into())),
                    ),
                    card(5, "Blog outline", None),
                ],
            ),
        ],
        2,
    )
}

#[test]
fn the_overview_shows_each_group_with_its_count_then_show_sleeping_at_the_foot() {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1200.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.set_tree_order_tracking(true);
    core.mount_root(&Root::new::<Overview>(|| ()));
    let items = core.commit().expect("the overview mounted").items;
    let order = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::TreeOrder(order) => Some(order.clone()),
            _ => None,
        })
        .expect("the tree's order");
    let texts: Vec<String> = order
        .iter()
        .filter_map(|node| {
            items.iter().rev().find_map(|item| match item {
                MountItem::Text { id, text, .. } if id == node && !text.text.is_empty() => {
                    Some(text.text.clone())
                }
                _ => None,
            })
        })
        .collect();
    assert_eq!(
        texts,
        [
            "Needs you",
            "1",
            "Trip to Lisbon",
            "Now",
            "Which dates work?",
            "Working",
            "1",
            "Pricing notes",
            "Answering",
            "One task works at a time.",
            "\u{2713}",
            "Done",
            "2",
            "\u{2713}",
            "Clouds deck",
            "Here are your slides",
            "\u{2713}",
            "Blog outline",
            "Now",
            "Show sleeping · 2",
        ]
    );
}

#[test]
fn a_reply_keeps_its_words_until_sent_as_they_read_and_then_its_field_closes() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = TasksState::new();
    state.toggle(ThreadId(2));
    state.reply.set("21 to 25".into());
    let told = |submission| Told::Answered {
        sent: "21 to 25".into(),
        submission,
    };
    state.answered(ThreadId(2), told(Submission::Refused(Text::TurnBusy)));
    assert_eq!(state.reply.get_untracked(), "21 to 25");
    assert_eq!(state.notice.get_untracked(), Some(Text::TurnBusy));
    assert_eq!(state.answering.get_untracked(), Some(ThreadId(2)));
    state.answered(ThreadId(3), told(Submission::Sent));
    assert_eq!(
        state.reply.get_untracked(),
        "21 to 25",
        "another card's answer leaves this field"
    );
    state.answered(ThreadId(2), told(Submission::Sent));
    assert_eq!(state.reply.get_untracked(), "");
    assert_eq!(state.notice.get_untracked(), None);
    assert_eq!(state.answering.get_untracked(), None);
}

thread_local! {
    static REPLIED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Replying;

impl Component for Replying {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::new();
        state.cards.set(shown());
        state.toggle(ThreadId(2));
        content(state, |input| {
            if let TasksInput::Answer { thread, words } = input {
                REPLIED.with_borrow_mut(|all| all.push(format!("{}: {words}", thread.0)));
            }
        })
    }
}

#[test]
fn an_open_reply_field_is_named_for_its_task_and_sends_its_words_there() {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1200.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<Replying>(|| ()));
    let items = core.commit().expect("the overview mounted").items;
    let editors: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Input { id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    let [_search, field] = editors[..] else {
        panic!("{} editors", editors.len());
    };
    let label = items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props } if *id == field => props.accessibility.label.clone(),
        _ => None,
    });
    assert_eq!(label.as_deref(), Some("Reply to Trip to Lisbon"));
    let submit = EventPayload::Text {
        text: "21 to 25".into(),
        count: 1,
    };
    core.component_event(field, EventKind::SubmitEditing, &submit);
    assert_eq!(REPLIED.with_borrow(Clone::clone), ["2: 21 to 25"]);
}
