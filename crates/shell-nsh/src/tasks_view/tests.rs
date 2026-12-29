use std::cell::RefCell;

use kumochi_protocol::message::AppName;
use kumochi_protocol::message::{TaskCounts, ThreadId};
use kumochi_shell_core::custody::{
    Answer, Custody, EditorId, Entered, Facts, Field, Host, Kind, Pressed, Reader, Shown, Source,
};
use kumochi_shell_core::presence::typing::{Admission, Submission};
use kumochi_shell_core::presence::wanted::Landing;
use kumochi_shell_core::tasks::Tally;
use nsh_core::element::{Component, NoEvent, Root, Runtime, Scope};
use nsh_core::{Core, EventKind, EventPayload, LiveRegion, MountItem, Points, Size as Extent};

use super::*;
use crate::platform::TextEngine;
use crate::platform::shell::chat::boxed::BoxInput;
use crate::platform::shell::chat::tasks::{CardQuestion, Stopped, StoppedBy};
use crate::ui::theme as palette;
use crate::words::catalog;

fn card(id: u64, title: &str, line: Option<CardLine>) -> Card {
    Card {
        id: ThreadId(id),
        title: title.into(),
        line,
        moved_ms: SHOWN_MS,
        pending: Pending::None,
    }
}

/// When the overview in these tests was projected.
const SHOWN_MS: i64 = 1_800_000_000_000;

/// The whole list as these cards: each group's cards and `sleeping` hidden ones.
fn ready(groups: Vec<(Group, Vec<Card>)>, sleeping: u32) -> Cards {
    let mut tally = Tally {
        sleeping,
        ..Tally::default()
    };
    for (group, cards) in &groups {
        let count = u32::try_from(cards.len()).expect("a few cards");
        match group {
            Group::NeedsYou => tally.needs_you += count,
            Group::Working => tally.working += count,
            Group::Done => tally.done += count,
            Group::Earlier => tally.earlier += count,
            Group::Sleeping => {}
        }
    }
    Cards {
        groups,
        tally,
        counts: Some(TaskCounts {
            needs_you: 1,
            sleeping,
        }),
        list: List::Ready,
        hidden: sleeping,
        shown_ms: SHOWN_MS,
        ..Cards::default()
    }
}

fn said(cards: &Cards) -> (String, String) {
    status(cards, &catalog())
}

#[test]
fn the_list_says_its_state_and_the_empty_line_only_once_a_page_shows_nothing() {
    let none = || (String::new(), String::new());
    let loading = Cards {
        list: List::Loading,
        ..ready(Vec::new(), 0)
    };
    assert_eq!(said(&loading), ("Loading tasks…".into(), String::new()));
    let offline = Cards {
        list: List::Offline,
        ..ready(Vec::new(), 0)
    };
    assert_eq!(said(&offline).0, "Reconnect to load tasks.");
    assert_eq!(
        said(&ready(Vec::new(), 0)),
        (
            "No tasks yet".into(),
            "Start one for anything you'd like kept apart from our chat.".into()
        )
    );
    assert_eq!(
        said(&ready(Vec::new(), 2)),
        none(),
        "only sleeping tasks: Show sleeping speaks for them"
    );
    let searched = Cards {
        searched: Some("zebra".into()),
        hidden: 0,
        ..ready(Vec::new(), 2)
    };
    assert_eq!(
        said(&searched),
        ("Nothing matches “zebra”.".into(), String::new())
    );
    let listed = ready(vec![(Group::Done, vec![card(2, "Clouds deck", None)])], 0);
    assert_eq!(said(&listed), none());
    let too_long = Cards {
        too_long: true,
        list: List::Loading,
        ..ready(Vec::new(), 0)
    };
    assert_eq!(said(&too_long).0, "That search is too long to send.");
}

/// Mutation: let a narrowed search say it matched nothing.
#[test]
fn a_narrowed_search_keeps_search_and_never_says_it_matched_nothing() {
    let narrow = Cards {
        list: List::Narrow,
        searched: Some("the".into()),
        ..ready(Vec::new(), 0)
    };
    assert_eq!(
        said(&narrow),
        (String::new(), String::new()),
        "the pager's line says why"
    );
    assert!(!none_yet(&narrow), "Search stays for more words");
    let shown = texts(&mounted(narrow).1);
    assert!(
        !shown.iter().any(|text| text.starts_with("Nothing matches")),
        "{shown:?}"
    );
}

/// The one notice the cards show.
fn notice(state: TasksState) -> Option<(ThreadId, Text, Option<ErrorKey>)> {
    let notices = state.notices.get_untracked();
    assert!(notices.len() <= 1, "{notices:?}");
    notices.first().copied()
}

struct Overview<const REFUSED: bool = false, const REASON: bool = false>;

impl<const REFUSED: bool, const REASON: bool> Component for Overview<REFUSED, REASON> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::fixture();
        state.cards.set(shown());
        if REFUSED {
            state.told(BoxTold::Unsent {
                thread: ThreadId(2),
                text: Text::TurnUnsentKept,
                reason: REASON.then_some(ErrorKey::LocalUnsent),
            });
        }
        content(state, || false, |_| {})
    }
}

/// Every group but Earlier, with two sleeping tasks hidden.
pub(super) fn shown() -> Cards {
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
    use nsh_core::tailwind::state::{HOVERED, PRESSED};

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
            "New task",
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
            "Now",
            "Here are your slides",
            "\u{2713}",
            "Blog outline",
            "Now",
            "Show sleeping · 2",
        ]
    );

    let mut cards = shown();
    let blog = &mut cards.groups[2].1[1];
    blog.pending = Pending::DeleteFailed;
    blog.moved_ms -= 60_000;
    for look in [palette::Look::Day, palette::Look::Dusk] {
        let (mut core, mut items) = mounted_in(cards.clone(), look);
        palette::tests::assert_card_text(
            &core,
            &items,
            look,
            "Couldn't delete the task. It's still here; try again.",
            None,
        );
        for label in [
            "1 min",
            "Answering",
            "Which dates work?",
            "Here are your slides",
        ] {
            let button = pressable(&core, &items, label);
            for state in [0, HOVERED, HOVERED | PRESSED] {
                core.set_states(button, state);
                items.extend(core.commit().map_or_default(|b| b.items));
                palette::tests::assert_card_text(&core, &items, look, label, None);
            }
            core.set_states(button, 0);
            items.extend(core.commit().map_or_default(|b| b.items));
        }
    }
}

/// The line gives the brain's reason after it, when there is one. Mutations: drop the reason in
/// `TasksState::told`, or in `notice_line`.
#[test]
fn an_unsent_reply_stays_readable_and_distinct_on_its_card() {
    let plain = || Root::new::<Overview<true>>(|| ());
    let reasoned = || Root::new::<Overview<true, true>>(|| ());
    let kept = "Not sent. Your message is kept.";
    let why = "Not sent. Your message is kept. The model changed, so this wasn't sent. You wrote \
               it for the model on this computer.";
    for (look, root, message) in [
        (palette::Look::Day, plain(), kept),
        (palette::Look::Dusk, plain(), kept),
        (palette::Look::Day, reasoned(), why),
        (palette::Look::Dusk, reasoned(), why),
    ] {
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(1200.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.set_appearance(palette::appearance(look));
        core.mount_root(&root);
        let items = core.commit().expect("the overview mounted").items;
        let (node, style) = palette::tests::assert_card_text(&core, &items, look, message, None);
        assert_eq!(style.font_size, Points(12.0));
        let ink = nsh_core::color::Rgba::from(style.color);
        assert!(
            ink.r > ink.g && ink.r > ink.b,
            "the notice keeps its error red"
        );
        assert!(items.iter().any(|item| {
            matches!(item, MountItem::ViewProps { id, props }
                if *id == node && props.accessibility.live_region == LiveRegion::Polite)
        }));
    }
}

thread_local! {
    static GIVEN: RefCell<Option<Cards>> = const { RefCell::new(None) };
}

/// The overview of the cards in `GIVEN`, beside a field whose edit moves the projection's clock
/// two hours on.
struct Given;

impl Component for Given {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::fixture();
        state
            .cards
            .set(GIVEN.take().expect("cards for the overview"));
        view()
            .size_full()
            .child(content(state, || false, |_| {}))
            .child(text_input().label("clock").on_change(move |_: &str| {
                let mut later = state.cards.get_untracked();
                later.shown_ms += 2 * 60 * 60 * 1000;
                state.cards.set(later);
            }))
    }
}

/// The overview of `cards`, mounted, and what it mounted.
fn mounted(cards: Cards) -> (Core<TextEngine>, Vec<MountItem>) {
    mounted_in(cards, palette::Look::MatchSystem)
}

fn mounted_in(cards: Cards, look: palette::Look) -> (Core<TextEngine>, Vec<MountItem>) {
    GIVEN.set(Some(cards));
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1200.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.set_appearance(palette::appearance(look));
    core.set_tree_order_tracking(true);
    core.mount_root(&Root::new::<Given>(|| ()));
    let items = core.commit().expect("the overview mounted").items;
    (core, items)
}

/// Every text mounted, in tree order, empty ones included.
pub(super) fn texts(items: &[MountItem]) -> Vec<String> {
    let order = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::TreeOrder(order) => Some(order.clone()),
            _ => None,
        })
        .expect("the tree's order");
    order
        .iter()
        .filter_map(|node| {
            items.iter().rev().find_map(|item| match item {
                MountItem::Text { id, text, .. } if id == node => Some(text.text.clone()),
                _ => None,
            })
        })
        .collect()
}

fn sleeping(choice: Sleeping, groups: Vec<(Group, Vec<Card>)>) -> Cards {
    Cards {
        sleeping: choice,
        ..ready(groups, 0)
    }
}

fn searched(cards: Cards) -> Cards {
    Cards {
        searched: Some("clouds".into()),
        ..cards
    }
}

#[test]
fn a_later_projection_reads_each_cards_time_again() {
    let earlier = ready(
        vec![(Group::Earlier, vec![card(5, "Blog outline", None)])],
        0,
    );
    let (mut core, items) = mounted(earlier);
    assert!(texts(&items).contains(&"Now".to_owned()));
    let clock = items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some("clock") =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("the clock field");
    let edit = EventPayload::Text {
        text: "on".into(),
        count: 1,
        stamp: core.input_stamp(clock),
        splice: None,
    };
    core.component_event(clock, EventKind::ChangeText, &edit);
    let changed = core.commit().expect("the later projection").items;
    assert!(
        changed
            .iter()
            .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == "2 h")),
        "the card reads its time against the later projection"
    );
}

#[test]
fn hide_shows_only_for_the_choice_and_stays_reachable_while_it_holds() {
    let asleep = || vec![(Group::Sleeping, vec![card(6, "Old notes", None)])];
    let hide = |items: &[MountItem]| {
        let texts = texts(items);
        ["Hide", "Hide sleeping"].map(|label| texts.iter().any(|text| text == label))
    };
    assert_eq!(
        hide(&mounted(searched(sleeping(Sleeping::Hidden, asleep()))).1),
        [false, false],
        "a sleeping search hit shows, but there is no choice to undo"
    );
    assert_eq!(
        hide(&mounted(searched(sleeping(Sleeping::Shown, asleep()))).1),
        [false, false]
    );
    for (look, heading, crescent) in [
        (palette::Look::Day, 0x5553_6BFF, 0x6C6A_82FF),
        (palette::Look::Dusk, 0xB4B1_C9FF, 0x8F8C_A6FF),
    ] {
        let (_, items) = mounted_in(sleeping(Sleeping::Shown, asleep()), look);
        assert_eq!(hide(&items), [true, false]);
        for (label, ink) in [("Sleeping", heading), ("\u{263E}", crescent)] {
            let mut colors = items.iter().filter_map(|item| match item {
                MountItem::Text { text, .. } if text.text == label => {
                    Some(text.spans[0].style.color.0)
                }
                _ => None,
            });
            assert_eq!(colors.next(), Some(ink), "{look:?}: {label}");
            assert!(colors.all(|color| color == ink), "{look:?}: {label}");
        }
    }
    assert_eq!(
        hide(
            &mounted(sleeping(
                Sleeping::Shown,
                vec![(Group::Earlier, vec![card(7, "Blog outline", None)])]
            ))
            .1
        ),
        [false, true],
        "no sleeping task on this page carries Hide, so the foot does"
    );
}

#[test]
fn show_sleeping_counts_the_hidden_tasks_on_this_page_not_the_brains_count() {
    let cards = Cards {
        counts: Some(TaskCounts {
            needs_you: 0,
            sleeping: 5,
        }),
        hidden: 1,
        ..ready(vec![(Group::Done, vec![card(4, "Clouds deck", None)])], 0)
    };
    let (_, items) = mounted(cards);
    let shown = texts(&items);
    assert!(shown.contains(&"Show sleeping · 1".to_owned()), "{shown:?}");
    let (_, items) = mounted(Cards {
        hidden: 0,
        ..ready(Vec::new(), 0)
    });
    assert!(
        !texts(&items)
            .iter()
            .any(|text| text.starts_with("Show sleeping")),
        "none hidden here, whatever the brain counts"
    );
}

#[test]
fn nothing_mounts_an_empty_line() {
    let quiet = ready(
        vec![(Group::NeedsYou, vec![card(2, "Trip to Lisbon", None)])],
        0,
    );
    let (_, items) = mounted(quiet);
    let texts = texts(&items);
    let empty: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text.is_empty() => Some(*id),
            _ => None,
        })
        .collect();
    // The page-turn failure's live line and the card's wait mounted and empty, so each is announced.
    assert_eq!(empty.len(), 2, "only those are empty: {texts:?}");
    for waiting in empty {
        let region = parent_of(&items, waiting);
        assert!(items.iter().any(|item| matches!(
            item, MountItem::ViewProps { id, props }
                if [region, waiting].contains(id)
                    && props.accessibility.live_region == LiveRegion::Polite
        )));
        assert_eq!(
            frame_of(&items, region).size.height,
            Points(0.0),
            "it takes no room"
        );
    }
    assert!(texts.contains(&"Trip to Lisbon".to_owned()));
}

#[test]
fn the_search_field_says_search_and_is_named_for_tasks() {
    let (mut core, items) = mounted(ready(Vec::new(), 0));
    let (field, placeholder) = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Input { id, config } => Some((*id, config.placeholder.clone())),
            _ => None,
        })
        .expect("the search field");
    assert_eq!(placeholder, "Search");
    let label = items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props } if *id == field => props.accessibility.label.clone(),
        _ => None,
    });
    assert_eq!(label.as_deref(), Some("Search tasks"));
    let fault = crate::platform::panel::ring_fault(&mut core, field);
    assert_eq!(fault, None, "its focus ring");
}

/// Custody where the pump would be, for the card reply fields a test mounts: each post is decided
/// as it comes, and what custody doesn't answer on its own goes to `kept`.
#[derive(Clone)]
pub(super) struct CardDesk(Rc<RefCell<Desk>>);

struct Desk {
    custody: Custody,
    queue: Vec<TasksInput>,
    draining: bool,
    kept: Rc<dyn Fn(TasksInput)>,
    state: TasksState,
}

/// What a card's press reads: task 2 needs you, and the pair takes turns.
fn card_facts() -> Facts<'static> {
    Facts {
        pair: Some(1),
        admission: Admission::Proceed,
        main: Some(ThreadId(1)),
        turn: 1,
        working: None,
        connected: kumochi_shell_core::threads::chat::Connected::Something,
        needs_you: &[ThreadId(2)],
        to: Reader::Unknown { local: false },
    }
}

impl CardDesk {
    /// Custody showing the overview, `state`'s cards projected under its pane.
    pub(super) fn new(state: TasksState, kept: impl Fn(TasksInput) + 'static) -> Self {
        let mut custody = Custody::default();
        let _ = custody.intent(Shown::Overview);
        let pane = custody.pane();
        state.cards.update(|cards| cards.reply_pane = Some(pane));
        Self(Rc::new(RefCell::new(Desk {
            custody,
            queue: Vec::new(),
            draining: false,
            kept: Rc::new(kept),
            state,
        })))
    }

    /// Where the view sends what its cards post.
    pub(super) fn send(&self) -> impl Fn(TasksInput) + Clone + use<> {
        let desk = self.clone();
        move |input| desk.post(input)
    }

    fn post(&self, input: TasksInput) {
        let mut desk = self.0.borrow_mut();
        desk.queue.push(input);
        if std::mem::replace(&mut desk.draining, true) {
            return;
        }
        drop(desk);
        loop {
            let mut desk = self.0.borrow_mut();
            if desk.queue.is_empty() {
                desk.draining = false;
                return;
            }
            let input = desk.queue.remove(0);
            let Desk {
                custody,
                state,
                kept,
                ..
            } = &mut *desk;
            let (state, kept) = (*state, Rc::clone(kept));
            let told = match input {
                TasksInput::Card(_, BoxInput::Enter { editor, slot, pane }) => {
                    let entered = custody.enter(editor, Host(0), Field::Card, slot, pane);
                    Some(BoxTold::Entered { editor, entered })
                }
                TasksInput::Card(_, BoxInput::Answered { id, answer }) => {
                    custody.answered(id, answer).map(BoxTold::Write)
                }
                TasksInput::Card(_, BoxInput::Leave { source, words }) => {
                    custody.leave(source, words).map(BoxTold::Write)
                }
                other => {
                    drop(desk);
                    kept(other);
                    continue;
                }
            };
            drop(desk);
            if let Some(told) = told {
                state.told(told);
            }
        }
    }

    /// Leaves `words` in `thread`'s draft, as a field that typed them and closed does.
    pub(super) fn parked(self, thread: ThreadId, words: &str) -> Self {
        let mut desk = self.0.borrow_mut();
        let custody = &mut desk.custody;
        let (editor, slot, pane) = (EditorId(u64::MAX), SlotKey::Task(thread), custody.pane());
        let Entered::Took { write, .. } = custody.enter(editor, Host(0), Field::Card, slot, pane)
        else {
            panic!("an idle task slot takes its card");
        };
        let at = Source {
            editor,
            basis: write.generation,
            edits: 0,
        };
        assert_eq!(custody.answered(write.id, Answer::Applied(at)), None);
        assert_eq!(custody.leave(Source { edits: 1, ..at }, words.into()), None);
        drop(desk);
        self
    }

    /// Decides `source`'s press now.
    fn press(&self, source: Source) -> Pressed {
        (self.0.borrow_mut().custody).press(source, Kind::Plain, &card_facts())
    }
}

/// A refused reply keeps its words and says why under its card; the clear of a sent one empties
/// the field and closes it, and the words don't come back when the card opens again. Mutation:
/// drop the close or the notice in `TasksState::told`.
#[test]
fn a_cards_refusal_shows_under_it_and_its_sent_reply_closes_it() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = TasksState::fixture();
    state.cards.set(shown());
    let pressed: Rc<RefCell<Vec<TasksInput>>> = Rc::default();
    let desk = CardDesk::new(state, {
        let pressed = Rc::clone(&pressed);
        move |input| pressed.borrow_mut().push(input)
    });
    let field = BoxEditor::card(state.editors);
    let send = desk.send();
    field.connect(move |input| {
        if let compose::Input::Box(input) = input {
            send(TasksInput::Card(ThreadId(2), input));
        }
    });
    state.toggle(ThreadId(2));
    let pane = state.cards.with_untracked(|cards| cards.reply_pane);
    field.follow(pane.map(|pane| (SlotKey::Task(ThreadId(2)), pane)));
    assert!(field.edited("21 to 25"));
    field.press(Seen::default());
    let [
        TasksInput::Card(
            ThreadId(2),
            BoxInput::Press {
                seen,
                source,
                words,
            },
        ),
    ] = &pressed.take()[..]
    else {
        panic!("the field pressed once");
    };
    assert_eq!(*seen, Seen::default(), "a reply holds no image");
    assert_eq!(words, "21 to 25");
    state.told(BoxTold::Unsent {
        thread: ThreadId(2),
        text: Text::TurnBusy,
        reason: None,
    });
    let shows = |state: TasksState| {
        (
            field.draft.get_untracked(),
            notice(state),
            state.answering.get_untracked(),
        )
    };
    assert_eq!(
        shows(state),
        (
            "21 to 25".into(),
            Some((ThreadId(2), Text::TurnBusy, None)),
            Some(ThreadId(2))
        )
    );
    let Pressed::Send(permit) = desk.press(*source) else {
        panic!("the reply goes to its task");
    };
    let spent = desk
        .0
        .borrow_mut()
        .custody
        .sent(permit, 1, "21 to 25".into());
    state.told(BoxTold::Clear {
        write: spent.clear.expect("the field is cleared"),
        sent: "21 to 25".into(),
    });
    assert_eq!(shows(state), (String::new(), None, None));
    field.unmount();
    state.toggle(ThreadId(2));
    let field = BoxEditor::card(state.editors);
    let send = desk.send();
    field.connect(move |input| {
        if let compose::Input::Box(input) = input {
            send(TasksInput::Card(ThreadId(2), input));
        }
    });
    field.follow(pane.map(|pane| (SlotKey::Task(ThreadId(2)), pane)));
    assert_eq!(field.phase.get_untracked(), Writing::Writes);
    assert_eq!(
        field.draft.get_untracked(),
        "",
        "sent words don't come back"
    );
}

thread_local! {
    static REPLIED: RefCell<Vec<TasksInput>> = const { RefCell::new(Vec::new()) };
}

struct Replying;

impl Component for Replying {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::fixture();
        state.cards.set(shown());
        let send = CardDesk::new(state, |input| {
            REPLIED.with_borrow_mut(|all| all.push(input));
        })
        .send();
        state.toggle(ThreadId(2));
        content(state, || false, send)
    }
}

#[test]
fn a_mounted_reply_reports_only_the_committed_phrase() {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1200.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<Replying>(|| ()));
    let field = reply_field(&core.commit().unwrap().items);
    let stamp = core.input_stamp(field);
    let mark =
        |composing| EventPayload::Map(vec![("composing", nsh_core::PayloadValue::Bool(composing))]);
    core.component_event(field, EventKind::CompositionChange, &mark(true));
    let typed = |count, text: &str| EventPayload::Text {
        text: text.into(),
        count,
        stamp,
        splice: None,
    };
    core.component_event(field, EventKind::ChangeText, &typed(1, "に"));
    core.component_event(field, EventKind::SubmitEditing, &typed(1, "に"));
    assert_eq!(REPLIED.take(), []);
    core.component_event(field, EventKind::ChangeText, &typed(2, "日本"));
    core.component_event(field, EventKind::CompositionChange, &mark(false));
    core.component_event(field, EventKind::SubmitEditing, &typed(2, "日本"));
    let replies = REPLIED.take();
    let [
        TasksInput::Card(
            ThreadId(2),
            BoxInput::Press {
                source,
                words,
                seen,
            },
        ),
    ] = replies.as_slice()
    else {
        panic!("one reply")
    };
    assert_eq!(*seen, Seen::default());
    assert_eq!((source.edits, words.as_str()), (1, "日本"));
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
    let card = "Trip to Lisbon, Needs you, Which dates work?";
    assert!(
        items
            .iter()
            .any(|item| matches!(item, MountItem::ViewProps { props, .. }
            if props.accessibility.label.as_deref() == Some(card))),
        "the card is named for its task, its state and its line"
    );
    for words in ["  ", "21 to 25"] {
        let typed = EventPayload::Text {
            text: words.into(),
            count: 1,
            stamp: core.input_stamp(field),
            splice: None,
        };
        core.component_event(field, EventKind::ChangeText, &typed);
        core.component_event(field, EventKind::SubmitEditing, &typed);
    }
    // An Enter made on words older than the box's newest write presses nothing.
    let older = EventPayload::Text {
        text: "21 to 25".into(),
        count: 1,
        stamp: core.input_stamp(field) - 1,
        splice: None,
    };
    core.component_event(field, EventKind::SubmitEditing, &older);
    drop(core.commit());
    let send = pressable(&core, &items, "Send");
    assert!(core.component_event(
        send,
        EventKind::Press,
        &EventPayload::Press(nsh_core::PressEvent::default())
    ));
    let focused = core.commit().map_or_default(|batch| batch.items);
    assert!(
        focused.iter().any(|item| matches!(
            item, MountItem::Command { id, command: nsh_core::Command::Focus } if *id == field
        )),
        "Send hands the focus back to the field"
    );
    let replies = REPLIED.take();
    let [
        TasksInput::Card(
            ThreadId(2),
            BoxInput::Press {
                seen,
                source,
                words,
            },
        ),
        pressed,
    ] = replies.as_slice()
    else {
        panic!("expected a press from nonblank Enter and one from Send, got {replies:?}");
    };
    assert_eq!(*seen, Seen::default(), "a reply holds no image");
    assert_eq!(words, "21 to 25");
    assert_eq!(source.edits, 2, "the blank words and then the reply");
    assert_eq!(
        pressed,
        &TasksInput::Card(
            ThreadId(2),
            BoxInput::Press {
                seen: Seen::default(),
                source: *source,
                words: "21 to 25".into(),
            }
        ),
        "both gestures pressed the same words at the same source"
    );
}

type CardStep = Box<dyn FnOnce(TasksState)>;

thread_local! {
    static CARD_STEPS: std::cell::Cell<Option<async_channel::Sender<CardStep>>> =
        const { std::cell::Cell::new(None) };
}

/// Task 2's reply open over custody's desk; the test runs each step inside the view.
struct Rejoining;

impl Component for Rejoining {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::fixture();
        state.cards.set(shown());
        let send = CardDesk::new(state, |_| {}).send();
        state.toggle(ThreadId(2));
        let (step, steps) = async_channel::unbounded::<CardStep>();
        CARD_STEPS.set(Some(step));
        drop(nsh_core::element::spawn(async move {
            while let Ok(step) = steps.recv().await {
                step(state);
            }
        }));
        content(state, || false, send)
    }
}

/// A card's reply field leaves its task's slot, refuses a late edit that was already on its way,
/// then takes the slot back with the task's empty draft: the empty words reach the field once and
/// replace the refused edit. Mutation: bind the reply's draft as a plain value.
#[test]
fn a_reply_that_takes_its_slot_back_replaces_a_refused_late_edit() {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1200.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<Rejoining>(|| ()));
    let field = reply_field(&core.commit().expect("the overview mounted").items);
    let values = |core: &mut Core<TextEngine>, step: CardStep| {
        let steps = CARD_STEPS.take().expect("mounted");
        steps.try_send(step).expect("the view runs steps");
        CARD_STEPS.set(Some(steps));
        core.run_component_tasks();
        let items = core.commit().map_or_default(|batch| batch.items);
        assert!(
            !items.iter().any(|i| matches!(i,
                MountItem::Delete { id } | MountItem::Remove { id } if *id == field)),
            "the reply field stays"
        );
        (items.iter())
            .filter_map(|i| match i {
                MountItem::InputValue {
                    id, text, count, ..
                } if *id == field => Some((text.clone(), *count)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let pane = std::rc::Rc::new(std::cell::Cell::new(None));
    let left = values(&mut core, {
        let pane = std::rc::Rc::clone(&pane);
        Box::new(move |state| {
            state
                .cards
                .update(|cards| pane.set(cards.reply_pane.take()));
        })
    });
    assert_eq!(left, [], "leaving writes nothing");
    core.input_changed(field, "x", 1);
    let late = EventPayload::Text {
        text: "x".into(),
        count: 1,
        stamp: core.input_stamp(field),
        splice: None,
    };
    core.component_event(field, EventKind::ChangeText, &late);
    let back = values(
        &mut core,
        Box::new(move |state| state.cards.update(|cards| cards.reply_pane = pane.get())),
    );
    assert_eq!(
        back,
        [(String::new(), 1)],
        "the empty draft replaces the refused edit"
    );
}

/// An open reply field is named for its task's title as it is now. Mutation: read the title once,
/// as the field opens.
#[test]
fn a_renamed_tasks_open_reply_field_takes_the_new_name() {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1200.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<Rejoining>(|| ()));
    let field = reply_field(&core.commit().expect("the overview mounted").items);
    let rename: CardStep = Box::new(|state| {
        state.cards.update(|cards| {
            let held = cards.groups.iter_mut().flat_map(|(_, held)| held);
            held.filter(|card| card.id == ThreadId(2))
                .for_each(|card| card.title = "canary".into());
        });
    });
    let steps = CARD_STEPS.take().expect("mounted");
    steps.try_send(rename).expect("the view runs steps");
    core.run_component_tasks();
    let items = core.commit().expect("the card changed").items;
    let named = items.iter().find_map(|item| match item {
        MountItem::AccessibilityLabel { id, label } if *id == field => label.clone(),
        _ => None,
    });
    let hint = items.iter().find_map(|item| match item {
        MountItem::Input { id, config } if *id == field => Some(config.placeholder.clone()),
        _ => None,
    });
    assert_eq!(named.as_deref(), Some("Reply to canary"));
    assert_eq!(hint.as_deref(), Some("Reply to canary"));
}

/// A platform reads out a text that changes, never a new one, so the first reason a reply gets fills
/// a text its card already had. Mutation: mount the line with its reason.
#[test]
fn a_cards_first_refusal_fills_a_text_a_reader_already_knows() {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1200.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<Rejoining>(|| ()));
    let mounted = core.commit().expect("the overview mounted").items;
    let steps = CARD_STEPS.take().expect("mounted");
    let refuse: CardStep = Box::new(|state| {
        state.told(BoxTold::Unsent {
            thread: ThreadId(2),
            text: Text::ChatNoModelTitle,
            reason: None,
        });
    });
    steps.try_send(refuse).expect("the view runs steps");
    core.run_component_tasks();
    let changed = core.commit().expect("the card says why").items;
    let line = changed.iter().find_map(|item| match item {
        MountItem::Text { id, text, .. } if text.text == "I need a model to think with" => {
            Some(*id)
        }
        _ => None,
    });
    let line = line.expect("the card's line");
    assert!(mounted.iter().any(|item| matches!(
        item, MountItem::Text { id, text, .. } if *id == line && text.text.is_empty()
    )));
    assert!(mounted.iter().any(|item| matches!(
        item, MountItem::ViewProps { id, props }
            if *id == line && props.accessibility.live_region == LiveRegion::Polite
    )));
    let room = mounted.iter().find_map(|item| match item {
        MountItem::Insert { parent, child, .. } if *child == line => Some(*parent),
        _ => None,
    });
    let room = core.measure(room.expect("the line's room"));
    assert!(room.expect("it is laid out").frame.size.height > Points(0.0));
}

/// A card's reply field that left its task's slot still takes keys, since each is late words for
/// that task's draft. Mutation: make the reply field read-only whenever its box doesn't write.
#[test]
fn a_reply_field_that_left_its_slot_still_takes_keys() {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1200.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<Rejoining>(|| ()));
    let items = core.commit().expect("the overview mounted").items;
    let field = reply_field(&items);
    let editable = |items: &[MountItem]| {
        items.iter().rev().find_map(|item| match item {
            MountItem::Input { id, config } if *id == field => Some(config.editable),
            _ => None,
        })
    };
    assert_eq!(
        editable(&items),
        Some(true),
        "the reply writes its task's draft"
    );
    let steps = CARD_STEPS.take().expect("mounted");
    let left: CardStep = Box::new(|state| {
        state.cards.update(|cards| cards.reply_pane = None);
    });
    steps.try_send(left).expect("the view runs steps");
    CARD_STEPS.set(Some(steps));
    core.run_component_tasks();
    let items = core.commit().map_or_default(|batch| batch.items);
    assert_eq!(editable(&items), None, "its keys are late words");
}

thread_local! {
    static CLOSED: RefCell<Vec<TasksInput>> = const { RefCell::new(Vec::new()) };
}

/// Task 2's reply open on the one-task question, telling `CLOSED` what it sends.
struct Questioned;

impl Component for Questioned {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::fixture();
        state.cards.set(Cards {
            asking: Some(CardQuestion {
                thread: ThreadId(2),
                working: Some("Pricing notes".into()),
            }),
            ..shown()
        });
        let send =
            CardDesk::new(state, |input| CLOSED.with_borrow_mut(|all| all.push(input))).send();
        state.toggle(ThreadId(2));
        content(state, || false, send)
    }
}

/// Not now for task 2's card from its field, at `edits` edits since custody's takeover.
fn not_now(edits: u32) -> TasksInput {
    TasksInput::Card(
        ThreadId(2),
        BoxInput::NotNow {
            source: card_source(edits),
            offer: None,
        },
    )
}

/// Where task 2's field stands `edits` edits after a fresh desk's takeover: the first editor, at
/// the slot's first written generation.
fn card_source(edits: u32) -> Source {
    let mut custody = Custody::default();
    let _ = custody.intent(Shown::Overview);
    let pane = custody.pane();
    let Entered::Took { write, .. } = custody.enter(
        EditorId(1),
        Host(0),
        Field::Card,
        SlotKey::Task(ThreadId(2)),
        pane,
    ) else {
        panic!("an idle task slot takes its card");
    };
    Source {
        editor: EditorId(1),
        basis: write.generation,
        edits,
    }
}

/// A card collapsed on its question answers Not now for it, then hands custody its words, so the
/// pump keeps no question that no card shows. Mutation: drop the question's cleanup.
#[test]
fn a_card_collapsed_on_its_question_answers_not_now() {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1600.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<Questioned>(|| ()));
    let items = core.commit().expect("the overview mounted").items;
    pressable(&core, &items, "Not now");
    let card = pressable(
        &core,
        &items,
        "Trip to Lisbon, Needs you, Which dates work?",
    );
    assert!(core.component_event(
        card,
        EventKind::Press,
        &EventPayload::Press(nsh_core::PressEvent::default())
    ));
    drop(core.commit());
    assert_eq!(CLOSED.take(), [not_now(0)]);
}

/// Task 2's reply field, the second editor after Search.
fn reply_field(items: &[MountItem]) -> nsh_core::NodeId {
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
    field
}

/// The words a card's question asked about are the words it stops a task for, so an edit closes it
/// as Not now does, and with no question an edit sends nothing. Mutation: drop the close in the
/// reply's `on_change`, or close without the question.
#[test]
fn editing_a_reply_closes_the_question_that_shows_and_only_that() {
    for (question, closed) in [(true, vec![not_now(1)]), (false, Vec::new())] {
        CLOSED.take();
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(1600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        if question {
            core.mount_root(&Root::new::<Questioned>(|| ()));
        } else {
            core.mount_root(&Root::new::<Replying>(|| ()));
        }
        let items = core.commit().expect("the overview mounted").items;
        let typed = EventPayload::Text {
            text: "21 to 26".into(),
            count: 1,
            stamp: core.input_stamp(reply_field(&items)),
            splice: None,
        };
        core.component_event(reply_field(&items), EventKind::ChangeText, &typed);
        assert_eq!(CLOSED.take(), closed);
    }
}

thread_local! {
    static ESCAPED: RefCell<u32> = const { RefCell::new(0) };
}

/// Task 2's reply open under a host's Esc, which counts in `ESCAPED`.
struct Escaping;

impl Component for Escaping {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        nsh_core::element::provide_context(focus::Escape(std::rc::Rc::new(|| {
            ESCAPED.with_borrow_mut(|n| *n += 1);
        })));
        let state = TasksState::fixture();
        state.cards.set(shown());
        let send = CardDesk::new(state, |_| {}).send();
        state.toggle(ThreadId(2));
        content(state, || false, send)
    }
}

/// A focused field's keys reach only that field, so the reply reports Esc to its host itself, as
/// the box does, and no other key. Mutation: drop the reply's `on_key_press`.
#[test]
fn esc_in_a_focused_reply_reaches_its_host() {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1200.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<Escaping>(|| ()));
    let items = core.commit().expect("the overview mounted").items;
    let field = reply_field(&items);
    let key = |key: &str| EventPayload::Map(vec![("key", nsh_core::PayloadValue::Str(key.into()))]);
    ESCAPED.take();
    core.component_event(field, EventKind::KeyPress, &key("Backspace"));
    assert_eq!(ESCAPED.take(), 0);
    core.component_event(field, EventKind::KeyPress, &key("Escape"));
    assert_eq!(ESCAPED.take(), 1);
}

thread_local! {
    static OPENED: RefCell<Vec<Open>> = const { RefCell::new(Vec::new()) };
}

/// Task 4's head over the overview with task 2's reply open, each telling `OPENED` what it opens.
struct Opening;

impl Component for Opening {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let send = |input| {
            if let TasksInput::Open(open) = input {
                OPENED.with_borrow_mut(|all| all.push(open));
            }
        };
        let (head, overview) = (TasksState::fixture(), TasksState::fixture());
        head.cards.set(Cards {
            open: Opened::Task {
                id: ThreadId(4),
                title: "Clouds deck".into(),
                group: Some(Group::Done),
                stopped: None,
                app: None,
            },
            ..shown()
        });
        overview.cards.set(shown());
        overview.toggle(ThreadId(2));
        view()
            .size_full()
            .child(task_header(head, || false, || false, send))
            .child(content(overview, || false, send))
    }
}

/// The button named `label`, or holding a text that reads it.
pub(super) fn pressable(
    core: &Core<TextEngine>,
    items: &[MountItem],
    label: &str,
) -> nsh_core::NodeId {
    let button = |id: &nsh_core::NodeId| {
        items.iter().any(|item| {
            matches!(item, MountItem::ViewProps { id: of, props } if of == id
                && props.accessibility.role == nsh_core::AccessibilityRole::Button)
        })
    };
    let named = items.iter().find_map(|item| match item {
        MountItem::ViewProps { id, props }
            if props.accessibility.label.as_deref() == Some(label) && button(id) =>
        {
            Some(*id)
        }
        _ => None,
    });
    named
        .or_else(|| {
            let text = items.iter().find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == label => Some(*id),
                _ => None,
            })?;
            let mut path = Vec::new();
            core.key_path(text, &mut path);
            path.into_iter().find(|id| button(id))
        })
        .unwrap_or_else(|| panic!("no button reads {label:?}"))
}

#[test]
fn next_open_the_task_and_a_card_other_than_needs_you_open_their_task() {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(1600.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<Opening>(|| ()));
    let items = core.commit().expect("the head and overview mounted").items;
    let press = |core: &mut Core<TextEngine>, label: &str| {
        let node = pressable(core, &items, label);
        assert!(core.component_event(
            node,
            EventKind::Press,
            &EventPayload::Press(nsh_core::PressEvent::default())
        ));
        OPENED.take()
    };
    assert_eq!(
        press(&mut core, "Next: Trip to Lisbon \u{203a}"),
        [Open::Task(ThreadId(2))]
    );
    assert_eq!(press(&mut core, "Open the task"), [Open::Task(ThreadId(2))]);
    assert_eq!(
        press(&mut core, "Clouds deck, Done, Here are your slides"),
        [Open::Task(ThreadId(4))]
    );
    assert_eq!(
        press(&mut core, "Trip to Lisbon, Needs you, Which dates work?"),
        [],
        "a Needs you card opens its reply in place"
    );
}

/// Task 4's head, Done, beside a field whose edit drops the task to Earlier and links it to Notes.
struct Headed;

impl Component for Headed {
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
                app: None,
            },
            ..shown()
        });
        view()
            .size_full()
            .child(task_header(state, || false, || false, |_| {}))
            .child(text_input().label("later").on_change(move |_: &str| {
                let mut earlier = state.cards.get_untracked();
                earlier.open = Opened::Task {
                    id: ThreadId(4),
                    title: "Clouds deck".into(),
                    group: Some(Group::Earlier),
                    stopped: None,
                    app: Some(Box::new(AppName::new("Notes").expect("a name"))),
                };
                state.cards.set(earlier);
            }))
    }
}

#[test]
fn an_open_task_that_drops_to_earlier_shows_the_overviews_mark_for_it() {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(600.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.set_tree_order_tracking(true);
    core.mount_root(&Root::new::<Headed>(|| ()));
    let mut items = core.commit().expect("the head mounted").items;
    let said = texts(&items);
    assert!(said.contains(&"\u{2713}".to_owned()) && said.contains(&"Done".to_owned()));
    let linked = |said: &[String]| said.iter().any(|text| text.starts_with("Linked"));
    assert!(!linked(&said), "a task linked to no app says nothing");
    let later = items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some("later") =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("the later field");
    let edit = EventPayload::Text {
        text: "on".into(),
        count: 1,
        stamp: core.input_stamp(later),
        splice: None,
    };
    core.component_event(later, EventKind::ChangeText, &edit);
    items.extend(core.commit().expect("the head redrawn").items);
    let said = texts(&items);
    assert!(said.contains(&"Earlier".to_owned()));
    assert!(
        !said.contains(&"\u{2713}".to_owned()),
        "Earlier has no mark"
    );
    assert!(said.contains(&"Linked to Notes".to_owned()), "{said:?}");
}

#[test]
fn the_tab_is_empty_only_with_no_task_and_no_search_so_a_no_match_keeps_search() {
    assert!(none_yet(&ready(Vec::new(), 0)));
    let searched = Cards {
        searched: Some("zebra".into()),
        ..ready(Vec::new(), 0)
    };
    assert!(!none_yet(&searched), "a no-match keeps Search");
    assert!(!none_yet(&ready(Vec::new(), 2)), "sleeping tasks to show");
    let loading = Cards {
        list: List::Loading,
        ..ready(Vec::new(), 0)
    };
    assert!(
        !none_yet(&loading),
        "nothing is known before the first page"
    );
    assert!(!none_yet(&shown()));
}

#[test]
fn next_is_the_first_task_that_needs_you_other_than_the_open_one() {
    let needs_you = |open| Cards {
        open,
        ..ready(
            vec![
                (
                    Group::NeedsYou,
                    vec![card(2, "Trip", None), card(5, "Fix", None)],
                ),
                (Group::Done, vec![card(4, "Deck", None)]),
            ],
            0,
        )
    };
    let next = |cards: &Cards| cards.next().map(|card| card.id);
    assert_eq!(next(&needs_you(Opened::Overview)), Some(ThreadId(2)));
    let open = |id| Opened::Task {
        id: ThreadId(id),
        title: String::new(),
        group: None,
        stopped: None,
        app: None,
    };
    assert_eq!(next(&needs_you(open(2))), Some(ThreadId(5)));
    assert_eq!(next(&needs_you(open(4))), Some(ThreadId(2)));
    let alone = Cards {
        open: open(2),
        ..ready(vec![(Group::NeedsYou, vec![card(2, "Trip", None)])], 0)
    };
    assert_eq!(next(&alone), None);
}

thread_local! {
    static CARRIED: RefCell<u32> = const { RefCell::new(0) };
    static REFUSED: std::cell::Cell<Option<Text>> = const { std::cell::Cell::new(None) };
}

/// Task 4 open and stopped by a send to `by`, its line above a field Carry on focuses.
struct StoppedOpen;

impl Component for StoppedOpen {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = TasksState::fixture();
        state.cards.set(Cards {
            open: Opened::Task {
                id: ThreadId(4),
                title: "Clouds deck".into(),
                group: Some(Group::NeedsYou),
                stopped: Some(Stopped {
                    run: kumochi_protocol::message::RunId(5),
                    by: StoppedBy::Task("Trip to Lisbon".into()),
                    refused: REFUSED.get(),
                }),
                app: None,
            },
            ..shown()
        });
        let field = element_ref();
        let send = |input| {
            if input == TasksInput::CarryOn {
                CARRIED.with_borrow_mut(|n| *n += 1);
            }
        };
        view()
            .size_full()
            .child(stopped_line(state, send, field))
            .child(text_input().label("box").element_ref(&field))
            .child(text_input().label("pump").on_change(move |_: &str| {
                let mut later = state.cards.get_untracked();
                later.shown_ms += 1;
                state.cards.set(later);
            }))
    }
}

fn stopped_open() -> (Core<TextEngine>, Vec<MountItem>) {
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(520.0), Points(600.0)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.mount_root(&Root::new::<StoppedOpen>(|| ()));
    let items = core.commit().expect("the line mounted").items;
    (core, items)
}

/// The frame `node` was laid out in, relative to its parent.
pub(super) fn frame_of(items: &[MountItem], node: nsh_core::NodeId) -> nsh_core::Bounds<Points> {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Frame { id, frame } if *id == node => Some(*frame),
            _ => None,
        })
        .expect("the node was laid out")
}

/// The node `node` was inserted into.
pub(super) fn parent_of(items: &[MountItem], node: nsh_core::NodeId) -> nsh_core::NodeId {
    items
        .iter()
        .find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == node => Some(*parent),
            _ => None,
        })
        .expect("the node's parent")
}

/// The first text that starts with `words`.
pub(super) fn text_with(items: &[MountItem], words: &str) -> nsh_core::NodeId {
    items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text.starts_with(words) => Some(*id),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no text starts {words:?}"))
}

/// A refused Carry on says why under its head, in the words of each refusal a canned press can
/// reach: custody's Offline and Busy, and a send that didn't go. Mutation: map a reachable
/// `Keep` to another text in `kept`.
#[test]
fn a_heads_carry_on_refusal_reads_in_its_own_words() {
    use crate::platform::shell::chat::boxed::kept;
    use kumochi_shell_core::custody::Keep;
    let reachable = [
        (
            kept(Keep::Offline),
            "Not sent: the background process isn't connected.",
        ),
        (
            kept(Keep::Busy),
            "Still answering earlier messages. Try again in a moment.",
        ),
        (Text::TurnNotSent, "Not sent. Try again."),
    ];
    for (refused, words) in reachable {
        REFUSED.set(Some(refused));
        let (_, items) = stopped_open();
        assert!(
            items
                .iter()
                .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == words)),
            "{words}"
        );
    }
    REFUSED.set(None);
}

/// The bar's own height holds Carry on and leaves room under it, so the fade the list draws
/// along its top meets the bar's foot, not the button's. Mutation: drop the bar's bottom padding.
#[test]
fn the_stopped_bar_holds_carry_on_with_room_under_it() {
    let (core, items) = stopped_open();
    let carry = frame_of(&items, pressable(&core, &items, "Carry on"));
    let bar = frame_of(&items, parent_of(&items, text_with(&items, "Stopped when")));
    assert_eq!(
        bar.size.height.0 - (carry.origin.y.0 + carry.size.height.0),
        8.0,
        "eight points under the button inside the bar"
    );
}

/// The stopped line says what stopped the task, politely, and Carry on goes once per projection,
/// handing the focus to the box. Mutations: drop the `used` check, its reset, or the focus.
#[test]
fn a_stopped_task_says_what_stopped_it_and_carries_on_once_into_the_box() {
    let (mut core, items) = stopped_open();
    let line = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. }
                if text.text == "Stopped when you sent to Trip to Lisbon." =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("the line names the task it was sent to");
    assert!(
        items
            .iter()
            .any(|item| matches!(item, MountItem::ViewProps { id, props }
        if *id == line && props.accessibility.live_region == LiveRegion::Polite))
    );
    let carry = pressable(&core, &items, "Carry on");
    for _ in 0..2 {
        core.component_event(
            carry,
            EventKind::Press,
            &EventPayload::Press(nsh_core::PressEvent::default()),
        );
    }
    assert_eq!(CARRIED.take(), 1);
    let pump = labelled_input(&items, "pump");
    let field = items
        .iter()
        .find_map(|item| match item {
            MountItem::Input { id, .. } if *id != pump => Some(*id),
            _ => None,
        })
        .expect("the box");
    let focused: Vec<_> = core
        .commit()
        .map_or_else(Vec::new, |batch| batch.items)
        .into_iter()
        .filter_map(|item| match item {
            MountItem::Command {
                id,
                command: nsh_core::Command::Focus,
            } => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(focused, [field]);
    let edit = EventPayload::Text {
        text: "on".into(),
        count: 1,
        stamp: core.input_stamp(labelled_input(&items, "pump")),
        splice: None,
    };
    core.component_event(labelled_input(&items, "pump"), EventKind::ChangeText, &edit);
    let _ = core.commit();
    core.component_event(
        carry,
        EventKind::Press,
        &EventPayload::Press(nsh_core::PressEvent::default()),
    );
    assert_eq!(CARRIED.take(), 1, "a new projection offers Carry on again");
}

fn labelled_input(items: &[MountItem], label: &str) -> nsh_core::NodeId {
    items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some(label) =>
            {
                Some(*id)
            }
            // A label that alone changed is sent without the rest of the props.
            MountItem::AccessibilityLabel { id, label: now } if now.as_deref() == Some(label) => {
                Some(*id)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no input named {label:?}"))
}

mod detail {
    use super::*;
    use crate::platform::chat_view::Conversation;
    use crate::platform::shell::{NativeEvent, Next, Shell, chat};
    use crate::platform::surface_view::{Header, Mount, ViewState};
    use async_channel::{Receiver, Sender};
    use kumochi_protocol::message::{ControlToBrain, DataToBrain, RunId, WorkingTask};
    use kumochi_shell_core::presence::wanted::Tab;
    use kumochi_shell_core::runs::Target;
    use nsh_core::NodeId;
    use nsh_core::element::spawn;

    use crate::platform::shell::chat::boxed::BoxTold;
    use crate::platform::shell::chat::compose::Told;

    const CARD: ThreadId = ThreadId(3);

    struct Panel {
        shell: Shell,
        sent: Receiver<DataToBrain>,
        controls: Receiver<ControlToBrain>,
        events: Receiver<NativeEvent>,
        posts: Sender<Next>,
        asking: Option<ThreadId>,
        /// Events a pump read but left for the next one.
        held: Vec<NativeEvent>,
    }

    thread_local! {
        static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
        static WORDS: RefCell<(String, String, Option<Text>)> = const { RefCell::new((String::new(), String::new(), None)) };
        /// What the pump told the card's field, and where the field stood when it last wrote.
        static CARD_FIELD: RefCell<(Vec<Submission>, Option<Source>)> = const { RefCell::new((Vec::new(), None)) };
    }

    /// What the pump told the card's reply field: `Sent` for its clear, `Refused` for a kept press.
    fn answers() -> Vec<Submission> {
        CARD_FIELD.with_borrow(|(told, _)| told.clone())
    }

    /// Where the card's field stood when it last wrote.
    fn card_at() -> Source {
        CARD_FIELD.with_borrow(|(_, at)| at.expect("the card's field wrote"))
    }

    /// The words of the card's reply field while it writes (also kept mounted under another pane),
    /// of the box that writes now, and the card's notice.
    fn words() -> (String, String, Option<Text>) {
        WORDS.with_borrow(Clone::clone)
    }

    /// [`words`], then forgets the card's.
    fn take_words() -> (String, String, Option<Text>) {
        WORDS.with_borrow_mut(|(reply, shown, notice)| {
            (std::mem::take(reply), shown.clone(), notice.take())
        })
    }

    struct Reply;

    impl Component for Reply {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let (shell, sent, controls) = Shell::card_panel();
            let (natives, events) = async_channel::unbounded();
            let (posts, updates) = async_channel::unbounded();
            let conversation = Conversation::new(shell.chat.clone());
            let state = ViewState::with_chat(conversation, None);
            let writer = state.claim();
            shell
                .chat
                .park_for_tests(kumochi_shell_core::custody::SlotKey::Kumo, "Kumo words");
            let header = Header::mounted(state.selected(Landing::Tab(Tab::Tasks)), None);
            let tasks = state.tasks();
            tasks.toggle(CARD);
            let chat = header.chat_mount(
                conversation,
                tasks,
                move || state.owns(writer).then_some(chat::Host::Panel(1)),
                natives,
                state.presses(),
            );
            header.admitted.set(true);
            effect(move || {
                let notice = tasks.notices.get().first().map(|(_, text, _)| *text);
                WORDS.with_borrow_mut(|words| words.2 = notice);
            });
            spawn(async move {
                while let Ok(next) = updates.recv().await {
                    match next {
                        Next::ChatChanged => conversation.changed(),
                        Next::Tasks(cards) => state.show_tasks(cards),
                        Next::Composer(composer) => state.composer(*composer),
                        Next::Compose(told) => {
                            if let Told::Box(told) = &told
                                && state.editors().field(told) == Field::Card
                            {
                                let answer = match told {
                                    BoxTold::Clear { .. } => Some(Submission::Sent),
                                    BoxTold::Unsent { text, .. } => {
                                        Some(Submission::Refused(*text))
                                    }
                                    _ => None,
                                };
                                CARD_FIELD.with_borrow_mut(|(all, _)| all.extend(answer));
                            }
                            state.told(told);
                        }
                        _ => {}
                    }
                    // The box's words as the pump left them; read here, where signals run.
                    WORDS.with_borrow_mut(|words| words.1 = state.editors().shown_for_tests());
                    // The card's words while its field writes; none while no card shows.
                    let card = state.editors().writing_for_tests(Field::Card);
                    if let Some((at, _)) = card {
                        CARD_FIELD.with_borrow_mut(|(_, was)| *was = Some(at));
                    }
                    WORDS.with_borrow_mut(|words| {
                        words.0 = card.map_or_default(|(_, w)| w);
                    });
                }
            });
            PANEL.replace(Some(Panel {
                shell,
                sent,
                controls,
                events,
                posts,
                asking: None,
                held: Vec::new(),
            }));
            Mount {
                header,
                field: element_ref(),
                editor: crate::platform::box_editor::BoxEditor::new(state.editors()),
                state,
                mood: None,
                settings: None,
                window: None,
                dismiss_one: None,
                kumo: None,
                chat: Some(chat),
            }
            .bodies(|_| {}, || {}, || {})
        }
    }

    impl Panel {
        /// A round of what the view posted, then rounds of only the box and card traffic custody
        /// answers, so a field's enter, takeover and answers land within the pump that caused them. Other
        /// events wait for the next pump.
        fn pump(&mut self, core: &mut Core<TextEngine>) -> Vec<MountItem> {
            let mut events = std::mem::take(&mut self.held);
            events.extend(std::iter::from_fn(|| self.events.try_recv().ok()));
            let mut items = self.round(core, events);
            loop {
                let (boxed, rest): (Vec<_>, Vec<_>) =
                    std::iter::from_fn(|| self.events.try_recv().ok()).partition(|event| {
                        matches!(
                            event,
                            NativeEvent::Compose(_, chat::compose::Input::Box(_))
                                | NativeEvent::Tasks(_, TasksInput::Card(..))
                        )
                    });
                self.held.extend(rest);
                if boxed.is_empty() {
                    return items;
                }
                items.extend(self.round(core, boxed));
            }
        }

        fn round(
            &mut self,
            core: &mut Core<TextEngine>,
            events: Vec<NativeEvent>,
        ) -> Vec<MountItem> {
            // A later turn of the engine: the display frame the last commit asked for came first.
            if core.wants_frame() {
                core.run_frame(nsh_core::time::now());
            }
            for event in events {
                let (tasks, composer, _) = self.shell.chat.card_route();
                match &event {
                    NativeEvent::Tasks(visit, TasksInput::Enter(_))
                    | NativeEvent::Chat(visit, chat::Input::Enter) => {
                        assert_eq!(visit.host(), chat::Host::Panel(1));
                    }
                    NativeEvent::Tasks(visit, _) => assert!(tasks.as_ref() == Some(visit)),
                    NativeEvent::Compose(visit, _) => assert!(composer.as_ref() == Some(visit)),
                    _ => {}
                }
                self.shell.card_panel_input(event, |next| {
                    if let Next::Tasks(cards) = &next {
                        self.asking = cards.asking.as_ref().map(|q| q.thread);
                    }
                    self.posts.try_send(next).expect("mounted view");
                });
            }
            // Wakes the view's loop, which reads the box's words where signals run.
            (self.posts.try_send(Next::Note("the test reads the box"))).expect("mounted view");
            core.run_component_tasks();
            let items = core.commit().map_or_else(Vec::new, |batch| batch.items);
            for item in &items {
                if let MountItem::InputValue {
                    id,
                    stamp,
                    stage: Some(stage),
                    ..
                } = item
                    && stage.claim()
                {
                    let shown = nsh_core::InputWrite {
                        stamp: *stamp,
                        shown: true,
                    };
                    assert!(core.component_event(*id, EventKind::InputWrite, &shown.payload()));
                }
            }
            items
        }

        fn turns(&self) -> Vec<DataToBrain> {
            assert!(self.controls.is_empty());
            std::iter::from_fn(|| self.sent.try_recv().ok())
                .filter(|frame| !matches!(frame, DataToBrain::PageRequest { .. }))
                .collect()
        }
    }

    /// The rest of the engine's turn after an event: its component tasks, then its one commit.
    fn turn(core: &mut Core<TextEngine>) -> Vec<MountItem> {
        core.run_component_tasks();
        core.commit().map_or_else(Vec::new, |batch| batch.items)
    }

    /// The engine's next turn, a display frame later.
    fn next_frame(core: &mut Core<TextEngine>) -> Vec<MountItem> {
        core.run_frame(nsh_core::time::now());
        turn(core)
    }

    fn press(core: &mut Core<TextEngine>, id: NodeId) {
        assert!(core.component_event(
            id,
            EventKind::Press,
            &EventPayload::Press(nsh_core::PressEvent::default())
        ));
    }

    fn type_and_submit(core: &mut Core<TextEngine>, field: NodeId, words: &str) {
        let typed = EventPayload::Text {
            text: words.into(),
            count: 1,
            stamp: core.input_stamp(field),
            splice: None,
        };
        core.input_changed(field, words, 1);
        assert!(core.component_event(field, EventKind::ChangeText, &typed));
        assert!(core.component_event(field, EventKind::SubmitEditing, &typed));
    }

    fn questioned() -> (Panel, Core<TextEngine>, Vec<MountItem>, u64) {
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(1600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Reply>(|| ()));
        let mut items = core.commit().expect("mounted panel").items;
        let mut panel = PANEL.take().expect("the mounted recording pair");
        items.extend(panel.pump(&mut core));
        assert!(
            matches!(
                panel.controls.try_recv(),
                Ok(ControlToBrain::ReadModel {
                    request: 1,
                    thread: ThreadId(1)
                })
            ),
            "Kumo's model read is queued once, from before the first settle"
        );
        assert!(panel.controls.is_empty());
        type_and_submit(
            &mut core,
            labelled_input(&items, "Reply to task 3"),
            "card words",
        );
        items.extend(panel.pump(&mut core));
        let (target, revision, lent, owed) = panel.shell.chat.card_owner();
        assert_eq!(
            (target, lent, owed),
            (Target::Task(CARD), Some(CARD), false)
        );
        assert_eq!(words().0, "card words");
        assert_eq!(panel.asking, Some(CARD));
        assert_eq!(answers(), []);
        assert_eq!(panel.turns(), []);
        (panel, core, items, revision)
    }

    /// Whether the card's question is confirmed before the detail is entered.
    #[derive(Clone, Copy, PartialEq)]
    enum Asked {
        Confirmed,
        Unanswered,
    }

    fn open_new(asked: Asked) -> (Panel, Core<TextEngine>, NodeId, u64) {
        let confirm = asked == Asked::Confirmed;
        let (mut panel, mut core, items, revision) = questioned();
        let tasks = panel.shell.chat.card_route().0.expect("the asking visit");
        let field = labelled_input(&items, "Message Kumo");
        let new = pressable(&core, &items, "New task");
        let replace = pressable(&core, &items, "Send and stop it");
        press(&mut core, new);
        if confirm {
            press(&mut core, replace);
        }
        let opened = panel.pump(&mut core);
        assert_eq!(labelled_input(&opened, "Start a task"), field);
        let chat = panel.shell.chat.clone();
        assert!(chat.card_route() == (Some(tasks.clone()), None, Open::New));
        assert_eq!(
            chat.card_owner(),
            (Target::Task(CARD), revision, Some(CARD), confirm)
        );
        assert_eq!(panel.asking, (!confirm).then_some(CARD));
        drop(panel.pump(&mut core));
        assert!(
            matches!(chat.card_route(), (Some(current), Some(visit), Open::New)
            if current == tasks && visit.host() == current.host())
        );
        (panel, core, field, revision)
    }

    #[test]
    fn confirmation_queued_before_detail_entry_spends_only_the_card_words() {
        let (panel, _core, _, revision) = open_new(Asked::Confirmed);
        assert_eq!(
            panel.shell.chat.card_owner(),
            (Target::Task(CARD), revision, Some(CARD), true)
        );
        assert_eq!(answers(), [Submission::Sent]);
        assert_eq!(take_words(), (String::new(), String::new(), None));
        assert_eq!(
            panel.turns(),
            [DataToBrain::ReplaceTask {
                turn: 1,
                target: Some(CARD),
                working: WorkingTask {
                    thread: ThreadId(4),
                    run: RunId(4)
                },
                text: "card words".into(),
            }]
        );
    }

    #[test]
    fn an_unspent_card_question_yields_to_the_mounted_new_task_box() {
        let (mut panel, mut core, field, revision) = open_new(Asked::Unanswered);
        type_and_submit(&mut core, field, "box words");
        drop(panel.pump(&mut core));
        assert_eq!(
            take_words(),
            ("card words".into(), "box words".into(), None)
        );
        assert_eq!(answers(), []);
        assert_eq!(panel.turns(), []);
        assert_eq!(
            panel.shell.chat.card_owner(),
            (Target::New, revision + 1, None, false)
        );
        assert_eq!(panel.asking, None);
        assert!(panel.shell.asking(), "the box asks about its own words");
    }

    #[test]
    fn a_switch_to_chat_is_not_entry_to_the_queued_new_task() {
        let (mut panel, mut core, items, revision) = questioned();
        let chat = panel.shell.chat.clone();
        let tasks = chat.card_route().0.expect("the asking visit");
        let new = pressable(&core, &items, "New task");
        press(&mut core, new);
        press(&mut core, labelled_input(&items, "Chat"));
        let open = panel.events.try_recv().expect("New task");
        assert!(matches!(&open, NativeEvent::Tasks(v, TasksInput::Open(Open::New)) if v == &tasks));
        let quiet = |panel: &mut Panel, event| {
            let posts = panel.posts.clone();
            panel.shell.card_panel_input(event, |next| {
                assert!(!matches!(next, Next::Compose(_)));
                posts.try_send(next).expect("mounted view");
            });
        };
        quiet(&mut panel, open);
        quiet(
            &mut panel,
            NativeEvent::Chat(chat::Visit::new(chat::Host::Panel(2)), chat::Input::Enter),
        );
        quiet(
            &mut panel,
            NativeEvent::Tasks(
                chat::Visit::new(tasks.host()),
                TasksInput::Card(
                    CARD,
                    BoxInput::Confirm {
                        source: card_at(),
                        words: "card words".into(),
                        offer: None,
                    },
                ),
            ),
        );
        assert!(chat.card_route() == (Some(tasks.clone()), None, Open::New));
        let mut entered = None;
        let mut left = None;
        while let Ok(event) = panel.events.try_recv() {
            match event {
                NativeEvent::Chat(visit, chat::Input::Enter) => {
                    assert!(entered.replace(visit).is_none());
                }
                NativeEvent::Tasks(visit, TasksInput::Leave) => {
                    assert!(left.replace(visit).is_none());
                }
                _ => panic!("unexpected tab input"),
            }
        }
        let entered = entered.expect("the Chat tab addressed Kumo");
        assert!(left.as_ref() == Some(&tasks));
        assert_eq!(entered.host(), tasks.host());
        quiet(
            &mut panel,
            NativeEvent::Chat(entered.clone(), chat::Input::Enter),
        );
        core.run_component_tasks();
        drop(core.commit());
        let events: Vec<_> = std::iter::from_fn(|| panel.events.try_recv().ok()).collect();
        assert!(
            (events.iter()).all(|event| matches!(
                event,
                NativeEvent::Compose(_, chat::compose::Input::Box(_))
            )),
            "projecting New under Chat cannot enter detail"
        );
        let posts = panel.posts.clone();
        for event in events {
            (panel.shell).card_panel_input(event, |next| posts.try_send(next).expect("mounted"));
        }
        drop(panel.pump(&mut core));
        assert!(chat.card_route() == (Some(tasks.clone()), Some(entered.clone()), Open::New));
        assert_eq!(
            chat.card_owner(),
            (Target::Task(CARD), revision, Some(CARD), false)
        );
        quiet(
            &mut panel,
            NativeEvent::Tasks(tasks.clone(), TasksInput::Leave),
        );
        assert_eq!(chat.card_owner(), (Target::Kumo, revision + 1, None, false));
        // The pump shows Kumo's slot once the Tasks tab has left.
        drop(panel.pump(&mut core));
        assert_eq!(words(), ("card words".into(), "Kumo words".into(), None));
        press(&mut core, labelled_input(&items, "Tasks"));
        drop(turn(&mut core));
        let returned = next_frame(&mut core);
        assert_ne!(
            labelled_input(&returned, "Start a task"),
            labelled_input(&items, "Message Kumo"),
            "New has a field of its own"
        );
        drop(panel.pump(&mut core));
        assert!(
            matches!(chat.card_route(), (Some(current), Some(visit), Open::New)
            if current != tasks && visit == entered && current.host() == visit.host())
        );
        assert_eq!(chat.card_owner(), (Target::New, revision + 2, None, false));
        assert_eq!(take_words(), (String::new(), String::new(), None));
        assert_eq!(answers(), []);
        assert_eq!(panel.turns(), []);
    }

    #[test]
    fn returning_from_chat_to_an_open_task_keeps_the_box_but_not_the_tasks_visit() {
        let (mut panel, mut core, items, revision) = questioned();
        let chat = panel.shell.chat.clone();
        let tasks = chat.card_route().0.expect("the asking visit");
        let open = pressable(&core, &items, "Open the task");
        press(&mut core, open);
        let first = panel.pump(&mut core);
        let field = labelled_input(&first, "Message task 3");
        drop(panel.pump(&mut core));
        let old = chat.card_route().1.expect("first detail visit");
        assert!(chat.card_route() == (Some(tasks.clone()), Some(old.clone()), Open::Task(CARD)));
        let first_owner = chat.card_owner();
        let edit = EventPayload::Text {
            text: "task words".into(),
            count: 1,
            stamp: core.input_stamp(field),
            splice: None,
        };
        core.input_changed(field, "task words", 1);
        assert!(core.component_event(field, EventKind::ChangeText, &edit));
        let back = pressable(&core, &first, "All tasks");
        press(&mut core, back);
        drop(panel.pump(&mut core));
        drop(panel.pump(&mut core));
        assert!(chat.card_route() == (Some(tasks.clone()), None, Open::Overview));
        assert_eq!(
            words().0,
            "task words",
            "the card shows its task's one draft, as the task's box left it"
        );
        press(&mut core, open);
        let again = panel.pump(&mut core);
        assert_eq!(labelled_input(&again, "Message task 3"), field);
        drop(panel.pump(&mut core));
        let current = chat.card_route().1.expect("second detail visit");
        assert!(current != old);
        assert!(
            chat.card_route() == (Some(tasks.clone()), Some(current.clone()), Open::Task(CARD))
        );
        assert_eq!(words(), (String::new(), "task words".into(), None));
        press(&mut core, labelled_input(&items, "Chat"));
        drop(panel.pump(&mut core));
        // The box enters Kumo's slot at the next frame, once the task's field went read-only.
        drop(panel.pump(&mut core));
        assert!(chat.card_route() == (None, Some(current.clone()), Open::Task(CARD)));
        assert_eq!(words(), (String::new(), "Kumo words".into(), None));
        press(&mut core, labelled_input(&items, "Tasks"));
        drop(panel.pump(&mut core));
        drop(panel.pump(&mut core));
        assert!(
            matches!(chat.card_route(), (Some(entered), Some(visit), Open::Task(CARD))
            if entered != tasks && visit == current && entered.host() == visit.host())
        );
        assert_eq!(take_words(), (String::new(), "task words".into(), None));
        assert_eq!(chat.card_owner().0, Target::Task(CARD));
        assert_eq!(answers(), []);
        assert_eq!(panel.turns(), []);
        assert_eq!(first_owner, (Target::Task(CARD), revision, None, false));
    }

    /// Task 3's focused field, left for Kumo's chat, delivers an edit and an Enter late: the field
    /// stays until its box has left, so the edit reaches task 3's draft, Kumo's words stay Kumo's
    /// and nothing is sent. Kumo's own field takes the focus, then edits and sends as before.
    /// Mutation: mount one field for every address, make it without the old one's focus, make it
    /// again before its box leaves, or make it read-only once its box left.
    #[test]
    fn an_old_fields_change_and_submit_touch_only_its_own_draft() {
        let (mut panel, mut core, items, _) = questioned();
        let open = pressable(&core, &items, "Open the task");
        press(&mut core, open);
        let first = panel.pump(&mut core);
        let old = labelled_input(&first, "Message task 3");
        drop(panel.pump(&mut core));
        core.input_changed(old, "task words", 1);
        let edit = EventPayload::Text {
            text: "task words".into(),
            count: 1,
            stamp: core.input_stamp(old),
            splice: None,
        };
        assert!(core.component_event(old, EventKind::ChangeText, &edit));
        core.set_states(old, nsh_core::tailwind::state::FOCUSED);
        drop(core.commit());
        press(&mut core, labelled_input(&items, "Chat"));
        let late = EventPayload::Text {
            text: "task words, late".into(),
            count: 2,
            stamp: core.input_stamp(old),
            splice: None,
        };
        // Queued behind the press in the same turn: its box left, so the edit is late words for
        // task 3 and the Enter sends nothing.
        core.input_changed(old, "task words, late", 2);
        assert!(core.component_event(old, EventKind::ChangeText, &late));
        assert!(core.component_event(old, EventKind::SubmitEditing, &late));
        // Its box left, so this turn's commit keeps it listening and typable: a native field that
        // went read-only would refuse the keys queued before the next frame makes it again, and
        // those keys are late words for task 3.
        let left = turn(&mut core);
        let editable = (left.iter().rev())
            .find_map(|item| match item {
                MountItem::Input { id, config } if *id == old => Some(config.editable),
                _ => None,
            })
            .unwrap_or(true);
        assert!(editable, "the old field takes keys until it goes");
        let queued = EventPayload::Text {
            text: "task words, late.".into(),
            count: 3,
            stamp: core.input_stamp(old),
            splice: None,
        };
        core.input_changed(old, "task words, late.", 3);
        assert!(core.component_event(old, EventKind::ChangeText, &queued));
        let kumo = panel.pump(&mut core);
        let field = labelled_input(&kumo, "Message Kumo");
        assert_ne!(field, old, "Kumo's field is made again");
        // The task's field had the focus, so the one made for Kumo carries it.
        let made = kumo.iter().find_map(|item| match item {
            MountItem::Input { id, config } if *id == field => Some(config.auto_focus),
            _ => None,
        });
        assert_eq!(made, Some(true), "Kumo's field carries the focus");
        // Kumo's words show once custody's takeover lands.
        let took = panel.pump(&mut core);
        let shows = (kumo.iter().chain(&took))
            .rev()
            .find_map(|item| match item {
                MountItem::InputValue { id, text, .. } if *id == field => Some(text.as_str()),
                _ => None,
            });
        assert_eq!(shows, Some("Kumo words"));
        assert_eq!(words().1, "Kumo words");
        assert_eq!(panel.turns(), []);

        // After the commit, the old field is gone: its late events reach no node.
        core.input_changed(old, "task words, later", 4);
        let later = EventPayload::Text {
            text: "task words, later".into(),
            count: 4,
            stamp: core.input_stamp(old),
            splice: None,
        };
        assert!(!core.component_event(old, EventKind::ChangeText, &later));
        assert!(!core.component_event(old, EventKind::SubmitEditing, &later));
        drop(panel.pump(&mut core));
        assert_eq!(words().1, "Kumo words");
        assert_eq!(panel.turns(), []);
        assert!(!panel.shell.asking());

        type_and_submit(&mut core, field, "for Kumo");
        drop(panel.pump(&mut core));
        assert_eq!(words().1, "for Kumo");
        assert!(
            panel.shell.asking(),
            "Kumo's own field asks about its words"
        );

        press(&mut core, labelled_input(&items, "Tasks"));
        drop(panel.pump(&mut core));
        drop(panel.pump(&mut core));
        assert_eq!(words().1, "task words, late.");
    }
}

/// A card's reply that came back unsent says so under that card only, without opening its field:
/// another card opening leaves the line, and its own card opening takes it. Mutation: tie the
/// notice to the open field.
#[test]
fn an_unsent_reply_says_so_under_its_own_card() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = TasksState::fixture();
    let text = Text::TurnUnsentKept;
    state.told(BoxTold::Unsent {
        thread: ThreadId(2),
        text,
        reason: None,
    });
    let shows = || (notice(state), state.answering.get_untracked());
    assert_eq!(shows(), (Some((ThreadId(2), text, None)), None));
    state.toggle(ThreadId(5));
    assert_eq!(
        shows(),
        (Some((ThreadId(2), text, None)), Some(ThreadId(5)))
    );
    state.toggle(ThreadId(2));
    assert_eq!(shows(), (None, Some(ThreadId(2))));
}

/// A notice goes with its card: a list without the card takes it, so the card coming back says
/// nothing, while a list that keeps the card keeps it. Mutation: keep every notice in
/// `TasksState::show`.
#[test]
fn a_notice_leaves_with_its_card() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = TasksState::fixture();
    let text = Text::TurnUnsentKept;
    state.told(BoxTold::Unsent {
        thread: ThreadId(2),
        text,
        reason: None,
    });
    state.show(shown());
    assert_eq!(notice(state), Some((ThreadId(2), text, None)));
    state.show(ready(Vec::new(), 0));
    state.show(shown());
    assert_eq!(notice(state), None);
}

/// A card that leaves with the pair keeps the notice that pair's loss gave it: the list goes
/// offline, then loads, and the card comes back saying so. Mutation: drop a notice whatever the
/// list's state in `TasksState::show`.
#[test]
fn a_notice_stays_while_the_list_is_not_ready() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = TasksState::fixture();
    let text = Text::TurnDeliveryUnknown;
    state.show(shown());
    state.told(BoxTold::Unsent {
        thread: ThreadId(2),
        text,
        reason: None,
    });
    for list in [List::Offline, List::Loading] {
        state.show(Cards {
            list,
            ..Cards::default()
        });
    }
    state.show(shown());
    assert_eq!(notice(state), Some((ThreadId(2), text, None)));
}
