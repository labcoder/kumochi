//! Where the keyboard focus goes as the Tasks tab's parts come and go: it moves only when it was
//! inside the part that went, and then to the Tasks tab (or, for the question, the reply field).

use std::cell::Cell;

use kumochi_protocol::message::ThreadId;
use nsh_core::element::{Component, NoEvent, Root, Scope, provide_context};
use nsh_core::tailwind::state::FOCUSED;
use nsh_core::{Core, MountItem, NodeId, Points, Size as Extent};

use super::edits_tests::{field, focused, press, settled};
use super::tests::{CardDesk, pressable, shown};
use super::*;
use crate::platform::TextEngine;
use crate::platform::shell::chat::compose::Asking;
use crate::ui::focus::Home;
use crate::ui::theme as palette;

thread_local! {
    static HEIRS: Cell<u32> = const { Cell::new(0) };
    static WIDE: Cell<bool> = const { Cell::new(false) };
}

fn core_of<C: Component<Props = ()>>() -> (Core<TextEngine>, Vec<MountItem>) {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1600.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.set_tree_order_tracking(true);
    core.mount_root(&Root::new::<C>(|| ()));
    let items = core.commit().expect("the tab mounted").items;
    (core, items)
}

/// A button by its label, or a field by its name.
fn find(core: &Core<TextEngine>, items: &[MountItem], label: &str) -> NodeId {
    if label.starts_with("Search") || label.starts_with("Reply") {
        field(items, label)
    } else {
        pressable(core, items, label)
    }
}

/// Puts the focus on `label`'s node and lets the core hear it.
fn focus_on(core: &mut Core<TextEngine>, items: &mut Vec<MountItem>, label: &str) {
    let node = find(core, items, label);
    core.set_states(node, FOCUSED);
    settled(core, items);
}

/// Presses `label` and returns what the commit and the frame after it focused.
fn pressed(core: &mut Core<TextEngine>, items: &mut Vec<MountItem>, label: &str) -> Vec<NodeId> {
    let node = find(core, items, label);
    assert!(press(core, node), "{label}");
    focused(&settled(core, items))
}

/// A part that goes when "hide" is pressed, beside a control outside it.
struct Hiding;

impl Component for Hiding {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let shown = signal(true);
        let part = element_ref();
        keep_focus(part, move || shown.get(), || HEIRS.set(HEIRS.get() + 1));
        view()
            .child(when(shown, move || {
                view()
                    .element_ref(&part)
                    .child(button().accessibility_label("inside"))
            }))
            .child(button().accessibility_label("away"))
            .child(
                button()
                    .accessibility_label("hide")
                    .on_press(move || shown.set(false)),
            )
    }
}

/// How many times the heir ran once "hide" was pressed with the focus on each of `held` in turn.
fn heirs_after(held: &[&str]) -> u32 {
    HEIRS.set(0);
    let (mut core, mut items) = core_of::<Hiding>();
    for label in held {
        focus_on(&mut core, &mut items, label);
    }
    pressed(&mut core, &mut items, "hide");
    HEIRS.get()
}

/// Mutations: ignore `inside` (the heir runs for every part that goes); read the focus after the
/// frame, when the part's own focus-out has already cleared it.
#[test]
fn the_heir_takes_the_focus_only_from_a_part_that_held_it() {
    assert_eq!(heirs_after(&["inside"]), 1);
    assert_eq!(heirs_after(&["away"]), 0, "focus elsewhere stays");
    assert_eq!(heirs_after(&[]), 0, "no focus stays none");
}

/// The list or board, the head and the sidebar around the Tasks tab, which "Cross" flips between
/// the panel's list and the wide board.
struct Crossing;

impl Component for Crossing {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::fixture();
        state.cards.set(Cards {
            open: Opened::Task {
                id: ThreadId(4),
                title: "Clouds deck".into(),
                group: Some(Group::Done),
                stopped: None,
            },
            ..shown()
        });
        let tab = element_ref();
        provide_context(Home(tab));
        let wide = signal(WIDE.get());
        let laid = move || wide.get();
        view()
            .size_full()
            .child(button().accessibility_label("Tasks tab").element_ref(&tab))
            .child(
                button()
                    .accessibility_label("Cross")
                    .on_press(move || wide.update(|w| *w = !*w)),
            )
            .child(task_header(state, laid, |_| {}))
            .child(sidebar(state, laid, |_| {}))
            .child(content(state, laid, |_| {}))
    }
}

#[derive(Clone, Copy)]
enum Laid {
    List,
    Board,
}

/// What the window crossing 720 focused, from `laid` with the focus on `held`, and the tab's node.
fn crossing_from(laid: Laid, held: &str) -> (Vec<NodeId>, NodeId) {
    WIDE.set(matches!(laid, Laid::Board));
    let (mut core, mut items) = core_of::<Crossing>();
    focus_on(&mut core, &mut items, held);
    let moved = pressed(&mut core, &mut items, "Cross");
    (moved, find(&core, &items, "Tasks tab"))
}

/// Mutations: drop each `keep_focus` of the list, the board, the head's bar and the sidebar.
#[test]
fn crossing_720_moves_the_focus_to_the_tab_only_from_the_part_that_went() {
    let card = "Clouds deck, Done, Here are your slides";
    for (laid, held, part) in [
        (Laid::List, card, "the list"),
        (Laid::Board, card, "the board"),
        (Laid::List, "All tasks", "the head's bar"),
        (Laid::Board, "Overview", "the sidebar"),
    ] {
        let (moved, tab) = crossing_from(laid, held);
        assert_eq!(moved, [tab], "{part}");
    }
    for laid in [Laid::List, Laid::Board] {
        let (moved, _) = crossing_from(laid, "Search tasks");
        assert!(moved.is_empty(), "the search field stays through the swap");
    }
}

/// Task 2's reply open on its words, and "Answer" closing it as the clear of a sent reply does.
struct Replying;

impl Component for Replying {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::fixture();
        state.cards.set(shown());
        let send = CardDesk::new(state, |_| {})
            .parked(ThreadId(2), "21 to 25")
            .send();
        state.toggle(ThreadId(2));
        let tab = element_ref();
        provide_context(Home(tab));
        view()
            .size_full()
            .child(button().accessibility_label("Tasks tab").element_ref(&tab))
            .child(button().accessibility_label("Answer").on_press(move || {
                state.answering.set(None);
            }))
            .child(content(state, || false, send))
    }
}

/// Mutation: drop the card's `keep_focus`.
#[test]
fn a_sent_reply_gives_the_focus_to_the_tab_and_never_takes_it_from_elsewhere() {
    for (held, to_tab) in [
        ("Reply to Trip to Lisbon", true),
        ("Send", true),
        ("Search tasks", false),
    ] {
        let (mut core, mut items) = core_of::<Replying>();
        focus_on(&mut core, &mut items, held);
        let moved = pressed(&mut core, &mut items, "Answer");
        let tab = find(&core, &items, "Tasks tab");
        assert_eq!(moved, if to_tab { vec![tab] } else { Vec::new() }, "{held}");
    }
}

/// Task 2's reply open on the one-task question, and "Withdraw" closing it (the working task ended).
struct Withdrawn;

impl Component for Withdrawn {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::fixture();
        state.cards.set(Cards {
            asking: Some((
                ThreadId(2),
                Asking {
                    task: Some("Pricing notes".into()),
                    offer: None,
                },
            )),
            ..shown()
        });
        state.toggle(ThreadId(2));
        view()
            .size_full()
            .child(button().accessibility_label("Withdraw").on_press(move || {
                state.cards.update(|c| c.asking = None);
            }))
            .child(content(state, || false, |_| {}))
    }
}

/// Mutation: close with an unconditional `field.focus()`, as before.
#[test]
fn a_question_that_closes_returns_the_focus_to_the_field_only_from_inside_it() {
    for (held, to_field) in [
        ("Not now", true),
        ("Send and stop it", true),
        ("Search tasks", false),
    ] {
        let (mut core, mut items) = core_of::<Withdrawn>();
        focus_on(&mut core, &mut items, held);
        let moved = pressed(&mut core, &mut items, "Withdraw");
        let reply = find(&core, &items, "Reply to Trip to Lisbon");
        assert_eq!(
            moved,
            if to_field { vec![reply] } else { Vec::new() },
            "{held}"
        );
    }
}

/// Task 2's reply open, and "Repair" showing a page without its card, then one with it again.
struct Displaced;

impl Component for Displaced {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::fixture();
        state.cards.set(shown());
        let send = CardDesk::new(state, |_| {})
            .parked(ThreadId(2), "21 to 25")
            .send();
        state.toggle(ThreadId(2));
        let tab = element_ref();
        provide_context(Home(tab));
        view()
            .size_full()
            .child(button().accessibility_label("Tasks tab").element_ref(&tab))
            .child(button().accessibility_label("Repair").on_press(move || {
                let mut cards = shown();
                cards.groups.retain(|(group, _)| *group != Group::NeedsYou);
                state.show(cards);
            }))
            .child(button().accessibility_label("Return").on_press(move || {
                state.show(shown());
            }))
            .child(content(state, || false, send))
    }
}

/// Mutation: keep `answering` when its card leaves the page.
#[test]
fn a_reply_whose_card_leaves_the_page_gives_its_focus_to_the_tab_and_stays_closed() {
    for (held, to_tab) in [("Reply to Trip to Lisbon", true), ("Search tasks", false)] {
        let (mut core, mut items) = core_of::<Displaced>();
        focus_on(&mut core, &mut items, held);
        let moved = pressed(&mut core, &mut items, "Repair");
        let tab = find(&core, &items, "Tasks tab");
        assert_eq!(moved, if to_tab { vec![tab] } else { Vec::new() }, "{held}");
        let moved = pressed(&mut core, &mut items, "Return");
        assert_eq!(
            moved,
            Vec::<NodeId>::new(),
            "the returning card's reply stays closed and takes no focus"
        );
    }
}
