//! What gives way in a dock too short for everything, on the displays that make one.

use kumochi_shell_core::tasks::{Group, List, Pending};

use super::*;
use crate::platform::shell::chat::tasks::{Card, CardLine, Cards, Opened};

const FIVE: &str = "one\ntwo\nthree\nfour\nfive";
const NO_MODEL: &str = "I need a model to think with";
const TEXTS: [f32; 3] = [1.0, 1.5, 2.25];

/// A dock with Kumo's chat, and what a person and the pump do to it.
struct Dock {
    core: Core<TextEngine>,
    items: Vec<MountItem>,
    environment: Environment,
    steps: Sender<Redock>,
    receipt: Sender<Told>,
    custody: kumochi_shell_core::custody::Custody,
    reports: async_channel::Receiver<NativeEvent>,
    typed: u32,
    title: &'static str,
}

impl Dock {
    /// Kumo's chat, or `task`'s page with or without the no-model card.
    fn open(display: [i32; 2], ratio: u8, text: f32, task: Option<(&'static str, bool)>) -> Self {
        let environment = docked_on(display, ratio, text);
        let (task, card) = task.map_or((None, true), |(title, card)| (Some(title), card));
        let (mut core, mut items) =
            mount_panel_without_model::<true, true>(&environment, (task, card));
        let steps = REDOCK.take().expect("mounted dock");
        let (receipt, reports) = RECOVERY_BOX.take().expect("mounted dock");
        if task.is_none() {
            steps.try_send(Redock::Admit).expect("admit the dock");
        }
        // A task's page takes the box over from Kumo's chat, so its field is made at the next frame.
        for _ in 0..2 {
            items.extend(settle_recovery_panel(&mut core));
            items.extend(next_frame(&mut core));
        }
        let tell = |told| receipt.try_send(Told::Box(told)).expect("a receipt");
        let newest = || {
            std::iter::from_fn(|| recovery_box_input(&reports))
                .filter(|input| matches!(input, BoxInput::Enter { .. } | BoxInput::Answered { .. }))
                .last()
        };
        let (custody, _) = enter_recovery_draft(&mut core, &mut items, &tell, &newest);
        let mut dock = Self {
            core,
            items,
            environment,
            steps,
            receipt,
            custody,
            reports,
            typed: 0,
            title: task.unwrap_or("Kumo"),
        };
        dock.type_in("");
        dock
    }

    fn settle(&mut self) {
        for _ in 0..2 {
            self.items.extend(settle_recovery_panel(&mut self.core));
            self.items.extend(next_frame(&mut self.core));
        }
        follow_scrolls(&mut self.core, &mut self.items, 0);
    }

    fn step(&mut self, step: Redock) {
        self.steps.try_send(step).expect("a mounted dock");
        self.settle();
    }

    fn field(&self) -> NodeId {
        labelled(&self.items, &format!("Message {}", self.title))
    }

    fn change(&mut self, words: &str) -> EventPayload {
        self.typed += 1;
        let field = self.field();
        self.core.input_changed(field, words, self.typed);
        EventPayload::Text {
            text: words.into(),
            count: self.typed,
            stamp: self.core.input_stamp(field),
            splice: None,
        }
    }

    fn type_in(&mut self, words: &str) {
        let (field, change) = (self.field(), self.change(words));
        assert!(
            self.core
                .component_event(field, EventKind::ChangeText, &change)
        );
        self.settle();
    }

    /// Enter, and the pump clears the field it sent from.
    fn send(&mut self, words: &str) {
        use kumochi_protocol::message::ThreadId;
        use kumochi_shell_core::custody::{Facts, Kind, Pressed, Reader};

        while recovery_box_input(&self.reports).is_some() {}
        let (field, change) = (self.field(), self.change(words));
        assert!(
            self.core
                .component_event(field, EventKind::SubmitEditing, &change)
        );
        let Some(BoxInput::Press { source, .. }) = recovery_box_input(&self.reports) else {
            panic!("Enter asks the pump to send");
        };
        let facts = Facts {
            pair: Some(1),
            admission: kumochi_shell_core::presence::typing::Admission::Proceed,
            main: Some(ThreadId(1)),
            turn: 1,
            working: None,
            needs_you: &[],
            to: Reader::Local,
        };
        let Pressed::Send(permit) = self.custody.press(source, Kind::Plain, &facts) else {
            panic!("the press sends");
        };
        let clear = self.custody.sent(permit, 1, words.to_owned().into()).clear;
        let told = BoxTold::Clear {
            write: clear.expect("the field is cleared"),
            sent: words.into(),
        };
        self.receipt.try_send(Told::Box(told)).expect("a receipt");
        self.settle();
        // The field shows the empty words, and says so.
        let (stamp, stage) = (self.items.iter().rev())
            .find_map(|item| match item {
                MountItem::InputValue {
                    id, stamp, stage, ..
                } if *id == field => Some((*stamp, stage.clone()?)),
                _ => None,
            })
            .expect("the clear reaches the field");
        assert!(stage.claim());
        self.core.input_changed(field, "", self.typed);
        let shown = nsh_core::InputWrite { stamp, shown: true };
        assert!(
            self.core
                .component_event(field, EventKind::InputWrite, &shown.payload())
        );
        self.settle();
    }

    fn frame(&self, node: NodeId) -> nsh_core::Bounds<Points> {
        visible_frame(&self.core, node)
    }

    fn parts(&self) -> Shared {
        shared_parts(&self.items, self.title)
    }

    /// Whether the whole of `node` is inside `viewport`.
    fn whole(&self, node: NodeId, viewport: NodeId) -> bool {
        let (shown, clip) = (self.frame(node), self.frame(viewport));
        shown.top() >= clip.top() - px(0.5) && shown.bottom() <= clip.bottom() + px(0.5)
    }

    /// The no-model card, which is whole or shows nothing of itself.
    fn card_shows(&self, case: &str) -> bool {
        let title = items_text(&self.items, NO_MODEL);
        let path = path_from_root(&self.items, title);
        let (card, footer) = (path[path.len() - 2], self.parts().footer);
        let whole = self.whole(card, footer);
        let (shown, clip) = (self.frame(card), self.frame(footer));
        assert!(
            whole || shown.bottom() <= clip.top() + px(0.5),
            "{case}: {shown:?} is cut by {clip:?}"
        );
        whole
    }
}

/// Three lines of the conversation, and what is under the newest message.
fn three_lines(text: f32) -> Points {
    px(3.0 * 20.0 * text + 6.0 + 28.0 + 8.0)
}

/// Mutations: let the card keep its room beside a draft; bring it back as the draft shrinks; keep
/// it out once the draft went.
#[test]
fn a_draft_takes_the_cards_room_until_it_is_sent_or_cleared() {
    for (display, ratio, text) in [([1920, 1080], 2, 1.0), ([1366, 768], 1, 2.25)] {
        for sent in [false, true] {
            let case = format!("{display:?} at {ratio}, text x{text}, sent {sent}");
            let mut dock = Dock::open(display, ratio, text, None);
            dock.step(Redock::ShowRecovery);
            assert!(dock.card_shows(&case), "{case}: the card has room at first");
            let one = dock.frame(dock.field()).size.height;

            dock.type_in(FIVE);
            assert!(!dock.card_shows(&case), "{case}: the draft comes first");
            let parts = dock.parts();
            assert!(dock.whole(parts.composer, parts.footer), "{case}");
            let field = dock.frame(dock.field()).size.height;
            assert!(
                field >= one + px(2.0 * 20.0 * text).min(px(80.0)) - px(15.5),
                "{case}: {field:?} for five lines, {one:?} for one"
            );
            let page = dock.frame(parts.page.0).size.height;
            assert!(page >= three_lines(text), "{case}: {page:?} to read in");

            dock.type_in("one");
            assert!(!dock.card_shows(&case), "{case}: it stays out as they type");

            if sent {
                dock.send("one");
            } else {
                dock.type_in("");
            }
            assert!(dock.card_shows(&case), "{case}: it comes back");
        }
    }
}

/// Mutation: keep the heading's room beside a draft.
#[test]
fn a_tasks_heading_scrolls_away_for_a_draft_in_a_short_dock() {
    for card in [false, true] {
        let case = format!("card {card}");
        let mut dock = Dock::open([1920, 1080], 2, 1.0, Some(("Focus check task", card)));
        dock.type_in(FIVE);
        let parts = dock.parts();
        assert!(dock.whole(parts.composer, parts.footer), "{case}");
        let (field, page) = (dock.frame(dock.field()), dock.frame(parts.page.0));
        assert_eq!(
            field.size.height,
            px(5.0 * 20.0 + 24.0),
            "{case}: the draft"
        );
        assert!(page.size.height >= three_lines(1.0), "{case}: {page:?}");
        assert!(parts.page.1 > px(0.0), "{case}: the heading scrolls");
    }
}

/// Mutations: rest the footer at its end under a notice or a question; keep a wrapped header in a
/// short dock.
#[test]
fn what_is_said_over_the_box_is_whole_in_a_short_dock() {
    for (display, ratio) in [([1280, 720], 2), ([1920, 1080], 2), ([1366, 768], 1)] {
        for text in TEXTS {
            for card in [false, true] {
                for (step, button) in [
                    (Redock::NotSent, "Restore"),
                    (Redock::Ask, "Send and stop it"),
                ] {
                    let case =
                        format!("{display:?} at {ratio}, text x{text}, card {card}, {button}");
                    let mut dock = Dock::open(display, ratio, text, None);
                    if card {
                        dock.step(Redock::ShowRecovery);
                    }
                    dock.step(step);
                    let parts = dock.parts();
                    let button = pressable(&dock.items, button);
                    let path = path_from_root(&dock.items, button);
                    // The row the footer holds: what is said, with its buttons.
                    let at = path.iter().position(|&id| id == parts.footer);
                    let rows = path[at.expect("it is over the box") + 2];
                    let (said, clip) = (dock.frame(rows), dock.frame(parts.footer));
                    assert!(
                        dock.whole(rows, parts.footer)
                            || said.size.height > clip.size.height && said.top() == clip.top(),
                        "{case}: {said:?} is cut by {clip:?}"
                    );
                    assert!(
                        dock.whole(button, parts.footer),
                        "{case}: its button is cut"
                    );
                    assert!(
                        clip.bottom() <= dock.environment.window.height + px(0.5),
                        "{case}: {clip:?} is past the dock"
                    );
                    let page = dock.frame(parts.page.0).size.height;
                    assert!(
                        page <= px(0.5) || dock.whole(parts.composer, parts.footer),
                        "{case}: the box is cut beside {page:?} of the conversation"
                    );
                    dock.type_in("one");
                    let (shown, clip) = (dock.frame(parts.composer), dock.frame(parts.footer));
                    assert!(
                        shown.bottom() <= clip.bottom() + px(0.5),
                        "{case}: typing brings the box {shown:?} into {clip:?}"
                    );
                }
            }
        }
    }
}

const LONG: &str = "Two sites are free. Which one do you want, by the river or by the trees?";

fn cards() -> Cards {
    let card = |id, title: &str, said: Option<&str>| Card {
        id: kumochi_protocol::message::ThreadId(id),
        title: title.into(),
        line: said.map(|said| CardLine::Said(said.into())),
        moved_ms: 0,
        pending: Pending::None,
    };
    Cards {
        groups: vec![
            (
                Group::NeedsYou,
                vec![
                    card(3, "Book the campsite", Some(LONG)),
                    card(
                        5,
                        "Choose a cover",
                        Some(
                            "I made three, in blue, green and red. Which one goes on the front page?",
                        ),
                    ),
                ],
            ),
            (
                Group::Done,
                vec![card(6, "Clouds deck", Some("Ready to read."))],
            ),
            (
                Group::Earlier,
                vec![card(8, "Garden notes", None), card(9, "Reading list", None)],
            ),
        ],
        list: List::Ready,
        open: Opened::Overview,
        ..Cards::default()
    }
}

fn task_list(display: [i32; 2], ratio: u8, text: f32) -> Dock {
    let mut dock = Dock::open(display, ratio, text, None);
    dock.step(Redock::List(cards));
    activate_tab(&mut dock.core, tab_node(&dock.items, "Tasks"));
    dock.settle();
    dock
}

/// The card's button that says `title`, once it is mounted.
fn card_button(dock: &Dock, title: &str) -> Option<NodeId> {
    let label = dock.items.iter().rev().find_map(|item| match item {
        MountItem::Text { id, text, .. } if text.text == title => Some(*id),
        _ => None,
    })?;
    dock.core.measure(label)?;
    (path_from_root(&dock.items, label).into_iter().rev())
        .find(|&id| dock.core.listens(id, EventKind::Press))
}

/// The list scrolls as the platform shows each stop, and only the cards near it are mounted.
/// Mutations: keep Search over a short dock's list; keep a wrapped header there.
#[test]
fn tab_reaches_every_card_in_a_short_dock() {
    for (display, ratio) in [([1280, 720], 2), ([1920, 1080], 2)] {
        for text in TEXTS {
            let case = format!("{display:?} at {ratio}, text x{text}");
            let mut dock = task_list(display, ratio, text);
            let mut held = labelled(&dock.items, "Search tasks");
            for title in [
                "Book the campsite",
                "Choose a cover",
                "Clouds deck",
                "Garden notes",
                "Reading list",
            ] {
                let button = card_button(&dock, title)
                    .unwrap_or_else(|| panic!("{case}: Tab finds no {title} after {held}"));
                let order = dock.items.iter().rev().find_map(|item| match item {
                    MountItem::TreeOrder(order) => Some(order),
                    _ => None,
                });
                let at = |id| order.and_then(|order| order.iter().position(|&of| of == id));
                assert!(
                    at(button) > at(held),
                    "{case}: {title} follows in Tab order"
                );
                dock.core.set_states(held, 0);
                dock.core
                    .set_states(button, nsh_core::tailwind::state::FOCUSED);
                held = button;
                let path = path_from_root(&dock.items, button);
                let (list, end) = recovery_scroll_chain(&dock.items, &path)[0];
                let (shown, clip) = (dock.frame(button), dock.frame(list));
                let content = dock.frame(path[path.iter().position(|&id| id == list).unwrap() + 1]);
                let delta = nsh_core::scroll::reveal_focus_delta(
                    shown.top() - clip.top(),
                    shown.bottom() - clip.top(),
                    clip.size.height,
                );
                let offset = (clip.top() - content.top() + delta).clamp(px(0.0), end);
                dock.core
                    .set_scroll_offset(list, point(px(0.0), offset), u32::MAX);
                dock.settle();
            }
        }
    }
}

/// How many lines the first card's last message may take, 0 for all of them.
fn line_limit(dock: &Dock) -> Option<u32> {
    let line = items_text(&dock.items, LONG);
    dock.items.iter().rev().find_map(|item| match item {
        MountItem::Text { id, text, .. } if *id == line => Some(text.max_lines),
        _ => None,
    })
}

/// Mutations: show a closed card's every line in a short dock; keep an open one cut.
#[test]
fn a_waiting_card_shows_two_lines_in_a_short_dock_until_it_is_pressed() {
    let mut dock = task_list([1280, 720], 2, 1.5);
    assert_eq!(line_limit(&dock), Some(2), "closed");
    let card = card_button(&dock, "Book the campsite").expect("the first card");
    activate_tab(&mut dock.core, card);
    dock.settle();
    assert_eq!(line_limit(&dock), Some(0), "open");
}

/// Default text at 1366 by 768 or more has room for everything. Mutation: raise the height under
/// which the header folds, a card is cut, Search scrolls or a draft comes first past that dock's.
#[test]
fn nothing_gives_way_at_default_text_from_1366_by_768() {
    for display in [[1366, 768], [1920, 1080], [2560, 1440]] {
        let case = format!("{display:?}");
        let mut dock = Dock::open(display, 1, 1.0, None);
        dock.step(Redock::ShowRecovery);
        dock.step(Redock::NotSent);
        items_text(&dock.items, "Open as window");
        dock.type_in(FIVE);
        let parts = dock.parts();
        assert!(dock.card_shows(&case), "{case}: the card stays by a draft");
        assert!(dock.whole(parts.composer, parts.footer), "{case}");
        assert_eq!(
            dock.frame(dock.field()).size.height,
            px(5.0 * 20.0 + 24.0),
            "{case}: the whole draft shows"
        );

        let dock = task_list(display, 1, 1.0);
        let card = items_text(&dock.items, "Book the campsite");
        let (list, _) = recovery_scroll_chain(&dock.items, &path_from_root(&dock.items, card))[0];
        let search = labelled(&dock.items, "Search tasks");
        assert!(
            !path_from_root(&dock.items, search).contains(&list),
            "{case}: Search stays over the list"
        );
        assert_eq!(
            line_limit(&dock),
            Some(0),
            "{case}: a waiting card shows its every word"
        );
    }
}

/// The dock is as tall as its text asks on a display with the room, at 107% text by a rounding.
/// Mutation: count a dock short by any fraction of a point.
#[test]
fn a_tasks_heading_and_card_stay_by_a_draft_in_a_dock_of_full_height() {
    for (display, text) in [
        ([1366, 768], 1.0),
        ([1920, 1080], 1.0),
        ([1920, 1080], 1.07),
    ] {
        let case = format!("{display:?}, text x{text}");
        let mut dock = Dock::open(display, 1, text, Some(("Focus check task", true)));
        dock.type_in(FIVE);
        assert!(dock.card_shows(&case), "{case}: the card stays");
        assert_eq!(dock.parts().page.1, px(0.0), "{case}: the heading stays");
    }
}
