//! A task's Rename and Delete… as the views show them: the question, the cards' delete lines and
//! the name's editor, each posting only what the pump decides on.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kumochi_protocol::message::ThreadId;
use nsh_core::element::{Component, NoEvent, Root, Scope, provide_context};
use nsh_core::{
    Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue, Points, Size as Extent,
};

use super::tests::{shown, texts};
use super::*;
use crate::platform::TextEngine;
use crate::ui::focus;
use crate::ui::theme as palette;

thread_local! {
    static POSTED: RefCell<Vec<TasksInput>> = const { RefCell::new(Vec::new()) };
    static CONFIRMED: Cell<u32> = const { Cell::new(0) };
    static CARDS: RefCell<Option<Cards>> = const { RefCell::new(None) };
    static ESCAPES: Cell<u32> = const { Cell::new(0) };
}

fn post(input: TasksInput) {
    POSTED.with_borrow_mut(|all| all.push(input));
}

/// `CARDS` under a task's head, the overview and the question, beside two fields whose edits are
/// the pump refusing and then taking task 4's rename.
struct Tab;

impl Component for Tab {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        provide_context(focus::Escape(Rc::new(|| {
            ESCAPES.set(ESCAPES.get() + 1);
        })));
        let state = TasksState::fixture();
        state.cards.set(CARDS.take().expect("cards for the tab"));
        view()
            .size_full()
            .child(task_header(state, || false, || false, post))
            .child(content(state, || false, post))
            .child(delete_question(state, post, || {
                CONFIRMED.set(CONFIRMED.get() + 1);
            }))
            .child(text_input().label("refuse").on_change(move |_: &str| {
                state.renamed(ThreadId(4), Some(Text::RenameEmpty));
            }))
            .child(
                text_input()
                    .label("take")
                    .on_change(move |_: &str| state.renamed(ThreadId(4), None)),
            )
            .child(
                text_input()
                    .label("elsewhere")
                    .on_change(move |_: &str| state.renamed(ThreadId(5), None)),
            )
    }
}

/// The overview with task 4, Clouds deck, open.
fn task_open() -> Cards {
    Cards {
        open: Opened::Task {
            id: ThreadId(4),
            title: "Clouds deck".into(),
            group: Some(Group::Done),
            stopped: None,
            app: None,
        },
        assistant: "Kumo".into(),
        ..shown()
    }
}

fn mount(cards: Cards) -> (Core<TextEngine>, Vec<MountItem>) {
    POSTED.take();
    CONFIRMED.set(0);
    CARDS.set(Some(cards));
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1600.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.set_environment(nsh_core::element::Environment {
        os: nsh_core::platform::Os::Windows,
        ..nsh_core::element::Environment::default()
    });
    core.set_tree_order_tracking(true);
    core.mount_root(&Root::new::<Tab>(|| ()));
    let items = core.commit().expect("the tab mounted").items;
    (core, items)
}

pub(super) fn press(core: &mut Core<TextEngine>, node: NodeId) -> bool {
    core.component_event(
        node,
        EventKind::Press,
        &EventPayload::Press(nsh_core::PressEvent::default()),
    )
}

/// The newest button named `label`, or holding a text that reads it, disabled or not.
pub(super) fn pressable(items: &[MountItem], label: &str) -> NodeId {
    let named = items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props }
            if props.accessibility.label.as_deref() == Some(label)
                && props.accessibility.role == nsh_core::AccessibilityRole::Button =>
        {
            Some(*id)
        }
        _ => None,
    });
    if let Some(named) = named {
        return named;
    }
    let text = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == label => Some(*id),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no text reads {label:?}"));
    let parent = |child: NodeId| {
        items.iter().rev().find_map(|item| match item {
            MountItem::Insert {
                parent, child: of, ..
            } if *of == child => Some(*parent),
            _ => None,
        })
    };
    std::iter::successors(Some(text), |node| parent(*node))
        .find(|node| {
            items.iter().any(|item| {
                matches!(item, MountItem::ViewProps { id, props } if id == node
                    && props.accessibility.role == nsh_core::AccessibilityRole::Button)
            })
        })
        .unwrap_or_else(|| panic!("{label:?} is in no button"))
}

fn press_on(core: &mut Core<TextEngine>, items: &[MountItem], label: &str) -> bool {
    press(core, pressable(items, label))
}

/// The next commit's items, after any frame it asked for ran.
pub(super) fn settled(core: &mut Core<TextEngine>, items: &mut Vec<MountItem>) -> Vec<MountItem> {
    let mut batch = core.commit().map_or_else(Vec::new, |batch| batch.items);
    core.run_component_tasks();
    core.run_frame(nsh_core::time::now());
    core.run_component_tasks();
    batch.extend(core.commit().map_or_else(Vec::new, |batch| batch.items));
    items.extend(batch.iter().cloned());
    batch
}

pub(super) fn focused(batch: &[MountItem]) -> Vec<NodeId> {
    batch
        .iter()
        .filter_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Focus,
            } => Some(*id),
            _ => None,
        })
        .collect()
}

pub(super) fn field(items: &[MountItem], label: &str) -> NodeId {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some(label)
                    && items.iter().any(
                        |item| matches!(item, MountItem::Input { id: input, .. } if input == id),
                    ) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no field named {label:?}"))
}

pub(super) fn disabled(items: &[MountItem], node: NodeId) -> Option<bool> {
    items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props } if *id == node => {
            Some(props.accessibility.state.disabled)
        }
        _ => None,
    })
}

#[test]
fn delete_asks_first_with_cancel_focused_and_its_answer_posts_once() {
    let (mut core, mut items) = mount(task_open());
    assert!(press_on(&mut core, &items, "Delete\u{2026}"));
    let opened = settled(&mut core, &mut items);
    assert_eq!(POSTED.take(), [], "asking sends nothing");
    assert!(texts(&items).contains(&"Delete this task?".to_owned()));
    let cancel = pressable(&items, "Cancel");
    assert_eq!(focused(&opened), [cancel], "Cancel takes the focus");
    let delete = pressable(&items, "Delete");
    assert!(press(&mut core, delete));
    let _ = press(&mut core, delete);
    let _closed = settled(&mut core, &mut items);
    assert_eq!(POSTED.take(), [TasksInput::Delete(ThreadId(4))]);
    assert_eq!(CONFIRMED.get(), 1, "the focus moves once");
    assert!(!texts(&items).contains(&"Delete this task?".to_owned()));
}

#[test]
fn cancel_closes_the_question_and_posts_nothing() {
    let (mut core, mut items) = mount(task_open());
    assert!(press_on(&mut core, &items, "Delete\u{2026}"));
    let _opened = settled(&mut core, &mut items);
    assert!(press_on(&mut core, &items, "Cancel"));
    let _closed = settled(&mut core, &mut items);
    assert_eq!(POSTED.take(), []);
    assert_eq!(CONFIRMED.get(), 0);
    assert!(!texts(&items).contains(&"Delete this task?".to_owned()));
}

#[test]
fn delete_waits_and_says_why_while_every_slot_is_held() {
    let (_core, items) = mount(Cards {
        deletes_full: true,
        ..task_open()
    });
    let delete = pressable(&items, "Delete\u{2026}");
    assert_eq!(disabled(&items, delete), Some(true));
    assert!(texts(&items).contains(&"Wait for the other deletes to finish.".to_owned()));
}

#[test]
fn a_deleting_card_says_so_and_a_refused_one_asks_again() {
    let mut cards = shown();
    for (_, group) in &mut cards.groups {
        for card in group {
            card.pending = match card.id.0 {
                4 => Pending::Deleting,
                5 => Pending::DeleteFailed,
                _ => Pending::None,
            };
        }
    }
    let (mut core, mut items) = mount(cards);
    let said = texts(&items);
    assert!(said.contains(&"Deleting\u{2026}".to_owned()));
    assert!(said.contains(&"Couldn't delete the task. It's still here; try again.".to_owned()));
    let deleting = pressable(&items, "Clouds deck, Done, Deleting\u{2026}");
    assert_eq!(
        disabled(&items, deleting),
        Some(true),
        "a deleting task can't open"
    );
    let refused = pressable(
        &items,
        "Blog outline, Done, Couldn't delete the task. It's still here; try again.",
    );
    assert_eq!(disabled(&items, refused), Some(false));
    assert!(press_on(&mut core, &items, "Try again"));
    let _opened = settled(&mut core, &mut items);
    assert!(texts(&items).contains(&"Delete this task?".to_owned()));
    assert!(press_on(&mut core, &items, "Delete"));
    let _closed = settled(&mut core, &mut items);
    assert_eq!(POSTED.take(), [TasksInput::Delete(ThreadId(5))]);
}

#[test]
fn rename_edits_in_place_shows_the_pumps_refusal_and_gives_the_focus_back() {
    let (mut core, mut items) = mount(task_open());
    let rename = pressable(&items, "Rename");
    assert!(press(&mut core, rename));
    let opened = settled(&mut core, &mut items);
    assert_eq!(
        POSTED.take(),
        [TasksInput::RenameStarted {
            thread: ThreadId(4)
        }]
    );
    let name = field(&items, "Rename");
    let fault = crate::platform::panel::ring_fault(&mut core, name);
    assert_eq!(fault, None, "its focus ring");
    assert_eq!(focused(&opened), [name], "the field takes the focus");
    let typed = EventPayload::Text {
        text: "Trip".into(),
        count: 1,
        stamp: core.input_stamp(name),
        splice: None,
    };
    core.component_event(name, EventKind::ChangeText, &typed);
    let _typed = settled(&mut core, &mut items);
    assert!(press_on(&mut core, &items, "Save"));
    core.component_event(name, EventKind::SubmitEditing, &typed);
    let words = || TasksInput::Rename {
        thread: ThreadId(4),
        title: "Trip".into(),
    };
    assert_eq!(
        POSTED.take(),
        [words(), words()],
        "Save and Enter each send the words"
    );
    let edit = EventPayload::Text {
        text: "x".into(),
        count: 1,
        stamp: core.input_stamp(field(&items, "refuse")),
        splice: None,
    };
    core.component_event(field(&items, "refuse"), EventKind::ChangeText, &edit);
    let _refused = settled(&mut core, &mut items);
    assert!(texts(&items).contains(&"Enter a name.".to_owned()));
    core.component_event(field(&items, "take"), EventKind::ChangeText, &edit);
    let closed = settled(&mut core, &mut items);
    let again = pressable(&items, "Rename");
    assert_eq!(focused(&closed), [again], "Rename takes the focus back");
    assert_eq!(POSTED.take(), []);
}

/// An Esc as the focused field reports it to its own `on_key_press`.
fn escape(core: &mut Core<TextEngine>, field: NodeId) {
    let press = EventPayload::Map(vec![("key", PayloadValue::Str("Escape".into()))]);
    core.component_event(field, EventKind::KeyPress, &press);
}

#[test]
fn escape_routes_to_the_host_and_leaves_the_editor_open() {
    let (mut core, mut items) = mount(task_open());
    ESCAPES.set(0);
    assert!(press_on(&mut core, &items, "Rename"));
    let _opened = settled(&mut core, &mut items);
    assert_eq!(
        POSTED.take(),
        [TasksInput::RenameStarted {
            thread: ThreadId(4)
        }],
        "the open editor is reported"
    );
    escape(&mut core, field(&items, "Rename"));
    let _pressed = settled(&mut core, &mut items);
    assert_eq!(ESCAPES.get(), 1, "the host decides the press");
    assert!(
        texts(&items).contains(&"Save".to_owned()),
        "the editor stays for the pump's answer"
    );
}

#[test]
fn an_answer_closes_only_the_editor_it_names() {
    let (mut core, mut items) = mount(task_open());
    assert!(press_on(&mut core, &items, "Rename"));
    let _opened = settled(&mut core, &mut items);
    let edit = EventPayload::Text {
        text: "x".into(),
        count: 1,
        stamp: core.input_stamp(field(&items, "elsewhere")),
        splice: None,
    };
    core.component_event(field(&items, "elsewhere"), EventKind::ChangeText, &edit);
    let _ = settled(&mut core, &mut items);
    assert!(
        texts(&items).contains(&"Save".to_owned()),
        "another task's answer leaves it open"
    );
}

#[test]
fn cancel_closes_the_editor_and_posts_no_rename() {
    let (mut core, mut items) = mount(task_open());
    assert!(press_on(&mut core, &items, "Rename"));
    let _opened = settled(&mut core, &mut items);
    assert!(texts(&items).contains(&"Save".to_owned()));
    assert!(press_on(&mut core, &items, "Cancel"));
    let closed = settled(&mut core, &mut items);
    assert_eq!(
        POSTED.take(),
        [
            TasksInput::RenameStarted {
                thread: ThreadId(4)
            },
            TasksInput::RenameEnded {
                thread: ThreadId(4)
            }
        ]
    );
    let said = texts(&items);
    assert!(!said.contains(&"Save".to_owned()), "the editor closed");
    assert!(
        said.contains(&"Clouds deck".to_owned()),
        "the name shows again"
    );
    assert_eq!(focused(&closed), [pressable(&items, "Rename")]);
}
