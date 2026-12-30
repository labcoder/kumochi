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
    /// The mounted items whose scrolls were followed.
    followed: usize,
    offsets: std::collections::BTreeMap<NodeId, Points>,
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
            followed: 0,
            offsets: std::collections::BTreeMap::new(),
        };
        dock.type_in("");
        dock
    }

    fn settle(&mut self) {
        for _ in 0..2 {
            self.items.extend(settle_recovery_panel(&mut self.core));
            self.items.extend(next_frame(&mut self.core));
        }
        self.follow();
    }

    /// Scrolls as the platform would for each command since the last time, in their order.
    fn follow(&mut self) {
        while self.followed < self.items.len() {
            let asked: Vec<_> = self.items[self.followed..]
                .iter()
                .filter_map(|item| match item {
                    MountItem::Command { id, command } => Some((*id, command.clone())),
                    _ => None,
                })
                .collect();
            self.followed = self.items.len();
            for (id, command) in asked {
                match command {
                    Command::ScrollTo { y, .. } => {
                        let end = recovery_scroll_chain(&self.items, &[id]);
                        let y = end.first().map_or(y, |&(_, end)| y.min(end));
                        self.scroll_to(id, y);
                    }
                    Command::Reveal(_) => self.bring(id, nsh_core::scroll::reveal_delta),
                    _ => {}
                }
            }
            // A view whose content now ends sooner goes back to that end.
            for (id, y) in self.offsets.clone() {
                let end = recovery_scroll_chain(&self.items, &[id]);
                if let Some(&(_, end)) = end.first()
                    && y > end
                {
                    self.scroll_to(id, end);
                }
            }
            self.items.extend(settle_recovery_panel(&mut self.core));
        }
    }

    fn scroll_to(&mut self, view: NodeId, y: Points) {
        // Reported as applied, as a window does, or the core still counts the scroll as on its way.
        self.core
            .set_scroll_offset(view, point(px(0.0), y), u32::MAX);
        self.offsets.insert(view, y);
    }

    /// Moves the scroll view around `node` by what `delta` says of its start, end and viewport.
    fn bring(&mut self, node: NodeId, delta: fn(Points, Points, Points) -> Points) {
        let path = path_from_root(&self.items, node);
        let Some(&(view, end)) = recovery_scroll_chain(&self.items, &path)
            .iter()
            .find(|(view, _)| *view != node)
        else {
            return;
        };
        let (shown, clip) = (self.frame(node), self.frame(view));
        let at = self.offsets.get(&view).copied().unwrap_or_default();
        let by = delta(
            shown.top() - clip.top(),
            shown.bottom() - clip.top(),
            clip.size.height,
        );
        self.scroll_to(view, (at + by).clamp(px(0.0), end));
    }

    /// The keyboard focus moves to `node` from `held`, and the platform shows it.
    fn focus(&mut self, held: Option<NodeId>, node: NodeId) {
        use nsh_core::tailwind::state::FOCUSED;
        if let Some(held) = held {
            self.core.set_states(held, 0);
            self.core
                .component_event(held, EventKind::Blur, &EventPayload::None);
        }
        self.core.set_states(node, FOCUSED);
        self.core
            .component_event(node, EventKind::Focus, &EventPayload::None);
        self.bring(node, nsh_core::scroll::reveal_focus_delta);
        self.settle();
    }

    fn resize(&mut self, width: f32, height: f32) {
        self.environment = Environment {
            font_scale: self.environment.font_scale,
            ..shown_at(Os::Windows, size(px(width), px(height)), 1.0)
        };
        resize_recovery_panel(&mut self.core, &self.environment);
        self.settle();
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
            connected: kumochi_shell_core::threads::chat::Connected::Something,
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

#[test]
fn check_history_leaves_history_to_check_while_a_draft_fills_the_box() {
    let mut dock = Dock::open([1280, 720], 2, 2.25, None);
    let field = dock.field();
    dock.focus(None, field);
    dock.type_in(FIVE);
    let stamp = dock.core.input_stamp(field);
    dock.step(Redock::Offline);
    dock.step(Redock::DeliveryUnknown);
    let parts = dock.parts();
    let notice = items_text(&dock.items, "Delivery unknown; check history.");
    let restore = pressable(&dock.items, "Restore");
    let page = dock.frame(parts.page.0);
    assert!(dock.whole(notice, parts.footer));
    assert!(dock.whole(restore, parts.footer));
    assert!(dock.whole(parts.list, parts.page.0));
    assert!(dock.frame(parts.list).size.height >= px(2.0 * 20.0 * 2.25));
    let line = items_text(&dock.items, "Where does the river go?");
    dock.step(Redock::ReadOlder);
    dock.scroll_to(parts.list, px(0.0));
    dock.settle();
    let start = dock.frame(line).top() - dock.frame(parts.list).top();
    dock.scroll_to(parts.list, start);
    dock.settle();
    assert!(dock.whole(line, parts.list));
    let latest = pressable(&dock.items, "Latest ↓");
    assert!(dock.frame(line).bottom() <= dock.frame(latest).top());
    dock.bring(field, nsh_core::scroll::reveal_delta);
    dock.settle();
    assert!(dock.whole(field, parts.footer));
    dock.focus(Some(field), restore);
    assert!(dock.whole(restore, parts.footer));
    dock.focus(Some(restore), field);
    assert!(dock.whole(field, parts.footer));
    assert_eq!(dock.frame(parts.page.0), page);
    assert_eq!(dock.field(), field);
    assert_eq!(dock.core.input_stamp(field), stamp);
    for edit in ["one\ntwo\nthree\nfour\nfive!", "one", FIVE] {
        dock.type_in(edit);
        assert!(
            dock.whole(parts.composer, parts.footer),
            "{:?} in {:?}",
            dock.frame(parts.composer),
            dock.frame(parts.footer)
        );
    }
}

#[test]
fn check_history_takes_no_extra_room_when_three_lines_fit() {
    let mut dock = Dock::open([1280, 720], 2, 2.25, None);
    dock.resize(520.0, 476.0);
    dock.type_in(FIVE);
    dock.step(Redock::DeliveryUnknown);
    let parts = dock.parts();
    let page = dock.frame(parts.page.0);
    let plate = dock.frame(parts.composer);
    assert!(page.size.height >= three_lines(2.25));
    assert!(dock.whole(parts.composer, parts.footer));
    dock.type_in("one\ntwo\nthree\nfour\nfive!");
    assert_eq!(dock.frame(parts.page.0), page);
    assert_eq!(dock.frame(parts.composer), plate);
}

/// Mutation: rest the footer at its end under a notice or a question.
#[test]
fn what_is_said_over_the_box_is_whole_in_a_short_dock() {
    for (display, ratio) in [([1280, 720], 2), ([1920, 1080], 2), ([1366, 768], 1)] {
        for text in TEXTS {
            for card in [false, true] {
                for (step, button) in [
                    (Redock::NotSent, "Restore"),
                    (Redock::DeliveryUnknown, "Restore"),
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
                    if matches!(step, Redock::DeliveryUnknown) {
                        assert!(page >= px(2.0 * 20.0 * text), "{case}: {page:?}");
                    } else {
                        assert!(
                            page <= px(0.5) || dock.whole(parts.composer, parts.footer),
                            "{case}: the box is cut beside {page:?} of the conversation"
                        );
                    }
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

/// Titles as long as one may be, over messages as long as the overview gets.
fn long_cards() -> Cards {
    let mut cards = cards();
    for card in cards.groups.iter_mut().flat_map(|(_, cards)| cards) {
        card.title = format!("{}{}", card.id.0, "界".repeat(79));
        if card.line.is_some() {
            card.line = Some(CardLine::Said("word ".repeat(40)));
        }
    }
    cards
}

/// The same messages under short titles.
fn long_messages() -> Cards {
    let mut cards = cards();
    for card in cards.groups.iter_mut().flat_map(|(_, cards)| cards) {
        if card.line.is_some() {
            card.line = Some(CardLine::Said("word ".repeat(40)));
        }
    }
    cards
}

fn task_list(display: [i32; 2], ratio: u8, text: f32, cards: fn() -> Cards) -> Dock {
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
/// Mutations: keep Search over a short dock's list; keep a wrapped header there; let a closed
/// card's title or message take every line it asks for.
#[test]
fn tab_reaches_every_card_either_way_in_a_short_dock() {
    let mut wrong = Vec::new();
    let lists: [(_, fn() -> Cards); 3] = [
        ("short", cards),
        ("long messages", long_messages),
        ("long", long_cards),
    ];
    for (display, ratio) in [([1280, 720], 2), ([1920, 1080], 2), ([1366, 768], 1)] {
        for text in TEXTS {
            for (what, cards) in lists {
                let case = format!("{display:?} at {ratio}, text x{text}, {what}");
                let mut dock = task_list(display, ratio, text, cards);
                let titles: Vec<_> = (cards().groups.into_iter())
                    .flat_map(|(_, cards)| cards.into_iter().map(|card| card.title))
                    .collect();
                let mut held = pressable(&dock.items, "New task");
                let there = titles.iter().map(|title| (title, false));
                let back = titles.iter().rev().skip(1).map(|title| (title, true));
                for (title, back) in there.chain(back) {
                    let Some(button) = card_button(&dock, title) else {
                        wrong.push(format!("{case}, back {back}: Tab finds no {title}"));
                        break;
                    };
                    let order = dock.items.iter().rev().find_map(|item| match item {
                        MountItem::TreeOrder(order) => Some(order),
                        _ => None,
                    });
                    let order = order.expect("mounted Tab order");
                    let at = |id| {
                        order
                            .iter()
                            .position(|&of| of == id)
                            .expect("mounted Tab stop")
                    };
                    assert_eq!(
                        at(button) < at(held),
                        back,
                        "{case}: {title} follows in Tab order"
                    );
                    dock.focus(Some(held), button);
                    held = button;
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A cut card says every word to a screen reader. Mutations: give a closed card two lines at every
/// height; name a card by what it shows.
#[test]
fn a_closed_card_fits_its_list_and_keeps_its_whole_name() {
    let mut dock = task_list([1280, 720], 2, 2.25, long_cards);
    let title = format!("3{}", "界".repeat(79));
    for (height, message) in [(264.0, true), (216.0, true), (184.0, false)] {
        dock.resize(520.0, height);
        let button = card_button(&dock, &title).expect("the first card");
        let (list, _) = recovery_scroll_chain(&dock.items, &path_from_root(&dock.items, button))[0];
        let (card, view) = (dock.frame(button).size.height, dock.frame(list).size.height);
        assert!(card <= view, "at {height}: {card:?} in {view:?}");
        assert_eq!(card > px(2.0 * 45.0), message, "at {height}: {card:?}");
        let named = dock.items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == button => {
                props.accessibility.label.clone()
            }
            _ => None,
        });
        let named = named.expect("the card has a name");
        assert!(named.contains(&title), "at {height}: {named}");
        assert!(named.contains(&"word ".repeat(40)), "at {height}: {named}");
    }
}

/// Enter with no model shows the card a draft had put out of view, since that has the way out, and
/// typing on goes back to the box. Mutation: start what the press says at the box, as a refusal
/// over the card does.
#[test]
fn enter_with_no_model_shows_the_card_again_until_the_draft_is_typed_on() {
    let case = "five lines";
    let mut dock = Dock::open([1366, 768], 1, 2.25, None);
    dock.step(Redock::ShowRecovery);
    let field = dock.field();
    dock.focus(None, field);
    dock.type_in(FIVE);
    assert!(!dock.card_shows(case), "the draft comes first");
    dock.step(Redock::NeedModel);
    assert!(dock.card_shows(case), "the press shows the card");
    dock.type_in("one\ntwo\nthree\nfour\nfive\nsix");
    let parts = dock.parts();
    let (shown, clip) = (dock.frame(parts.composer), dock.frame(parts.footer));
    assert!(
        shown.bottom() <= clip.bottom() + px(0.5),
        "the box {shown:?} is past {clip:?}"
    );
}

/// Mutation: let the footer scroll to the box under a focused card.
#[test]
fn a_focused_card_button_stays_in_view_as_its_host_gets_shorter() {
    for draft in ["", "one\ntwo\nthree\nfour\nfive\nsix"] {
        for height in [480.0, 360.0, 264.0] {
            let case = format!("{} lines, to {height}", draft.lines().count());
            let mut dock = Dock::open([1366, 768], 1, 1.0, None);
            dock.step(Redock::ShowRecovery);
            dock.resize(520.0, 700.0);
            dock.type_in(draft);
            let (button, ..) = recovery_action(&dock.items);
            dock.focus(None, button);
            assert!(dock.card_shows(&case), "{case}: it has room at first");
            dock.resize(520.0, height);
            let footer = dock.parts().footer;
            assert!(
                dock.whole(button, footer),
                "{case}: {:?} is out of {:?}",
                dock.frame(button),
                dock.frame(footer)
            );
            let field = dock.field();
            dock.focus(Some(button), field);
            let parts = dock.parts();
            assert!(
                dock.whole(parts.composer, parts.footer),
                "{case}: the box comes back with the focus"
            );
        }
    }
}

/// An edit takes the refusal away while the older notice stays. Mutation: read a notice that goes
/// as a new one.
#[test]
fn typing_after_a_second_refusal_shows_the_box() {
    let mut dock = Dock::open([1280, 720], 2, 2.25, None);
    let field = dock.field();
    dock.focus(None, field);
    dock.step(Redock::NotSent);
    dock.step(Redock::RefuseSend);
    dock.type_in("one");
    let parts = dock.parts();
    let (shown, clip) = (dock.frame(parts.composer), dock.frame(parts.footer));
    assert!(
        shown.bottom() <= clip.bottom() + px(0.5),
        "the box {shown:?} is past {clip:?}"
    );
    dock.type_in("one two");
    let (shown, clip) = (dock.frame(parts.composer), dock.frame(parts.footer));
    assert!(
        shown.bottom() <= clip.bottom() + px(0.5),
        "then the box {shown:?} is past {clip:?}"
    );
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
    let mut dock = task_list([1280, 720], 2, 1.5, cards);
    assert_eq!(line_limit(&dock), Some(2), "closed");
    let card = card_button(&dock, "Book the campsite").expect("the first card");
    activate_tab(&mut dock.core, card);
    dock.settle();
    assert_eq!(line_limit(&dock), Some(0), "open");
}

/// A dock with room for default text keeps the layout it had before short docks had rules. Mutation:
/// raise the height under which a card is cut, Search scrolls or a draft comes first past that
/// dock's. The header's fold shows only with a drawing up (`dismiss`'s tests): the panel's own
/// button is an icon at every height.
#[test]
fn nothing_gives_way_at_default_text_from_1366_by_768() {
    for display in [[1366, 768], [1920, 1080], [2560, 1440]] {
        let case = format!("{display:?}");
        let mut dock = Dock::open(display, 1, 1.0, None);
        dock.step(Redock::ShowRecovery);
        dock.step(Redock::NotSent);
        let host = labelled(&dock.items, "Open as window");
        assert!(
            dock.items
                .iter()
                .any(|item| matches!(item, MountItem::ViewProps { id, props }
                if *id == host && props.accessibility.role == AccessibilityRole::Button)),
            "{case}: the panel's own button is there"
        );
        dock.type_in(FIVE);
        let parts = dock.parts();
        assert!(dock.card_shows(&case), "{case}: the card stays by a draft");
        assert!(dock.whole(parts.composer, parts.footer), "{case}");
        // What is over the box is taller in Windows' font, so the draft always scrolled there.
        let draft = if cfg!(windows) { 109.0 } else { 124.0 };
        assert_eq!(
            dock.frame(dock.field()).size.height,
            px(draft),
            "{case}: as much of the draft shows"
        );

        let dock = task_list(display, 1, 1.0, cards);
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
        // Rounded lines always left one point to scroll at 107% on Windows.
        let rounded = if cfg!(windows) && text > 1.0 {
            1.0
        } else {
            0.0
        };
        assert_eq!(
            dock.parts().page.1,
            px(rounded),
            "{case}: the heading stays"
        );
    }
}
