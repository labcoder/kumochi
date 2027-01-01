//! The Tasks tab laid out wide, as the window shows it from 720 points, against the panel's list
//! at 520: the columns under their tiles, Sleeping as a fourth, and the sidebar a task open brings.

use std::cell::{Cell, RefCell};
use std::time::{Duration, SystemTime};

use async_channel::Receiver;

use kumochi_protocol::message::{
    DataToShell, TaskCounts, TaskEdge, TaskResult, TaskTotals, ThreadCursor, ThreadId,
};
use kumochi_shell_core::tasks::{Tally, wide};
use kumochi_shell_core::threads::{Paging, Threads, Turn};
use nsh_core::element::{Component, NoEvent, ReaderScrollEvent, Root, Scope, spawn};
use nsh_core::geometry::point;
use nsh_core::keymap::Modifiers;
use nsh_core::time::Clock;
use nsh_core::{
    Core, EllipsizeMode, EventKind, EventPayload, LiveRegion, MountItem, Points, PressEvent,
    Size as Extent, WheelDelta, WheelEvent,
};

use super::tests::{frame_of, parent_of, pressable, text_with, texts};
use super::*;
use crate::platform::TextEngine;
use crate::platform::shell::chat::tasks::{CardQuestion, Pager};
use crate::ui::theme as palette;

const SHOWN_MS: i64 = 1_800_000_000_000;
const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60;

/// An editor holding words, as a mount opens it.
#[derive(Clone, Copy, Debug)]
enum Editor {
    None,
    Reply,
    Rename,
    Asking,
}

#[derive(Clone, Copy)]
enum Part {
    Overview,
    Sidebar,
    Head,
}

thread_local! {
    static MOUNT: RefCell<Option<(Cards, f32, Part)>> = const { RefCell::new(None) };
    static SENT: RefCell<Vec<TasksInput>> = const { RefCell::new(Vec::new()) };
    static NEXT: RefCell<Option<Receiver<Cards>>> = const { RefCell::new(None) };
    /// The next mount opens an editor holding words a page turn could take away.
    static EDITOR: Cell<Editor> = const { Cell::new(Editor::None) };
}

/// `MOUNT`'s part of the tab, laid out for its width, telling `SENT` what it sends.
struct Tab;

impl Component for Tab {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (cards, width, part) = MOUNT.take().expect("what to mount");
        let state = TasksState::fixture();
        state.cards.set(cards);
        match EDITOR.replace(Editor::None) {
            Editor::None => {}
            Editor::Reply => state.answering.set(Some(ThreadId(2))),
            Editor::Rename => state.renaming.set(Some((ThreadId(2), None))),
            Editor::Asking => state.asking.set(Some(ThreadId(2))),
        }
        if let Some(next) = NEXT.take() {
            spawn(async move {
                while let Ok(cards) = next.recv().await {
                    state.cards.set(cards);
                }
            });
        }
        let laid = move || wide(width);
        let send = |input| SENT.with_borrow_mut(|all| all.push(input));
        match part {
            Part::Overview => content(state, laid, send).into_element(),
            Part::Sidebar => sidebar(state, laid, send).into_element(),
            Part::Head => task_header(state, laid, || false, send).into_element(),
        }
    }
}

fn mounted(cards: Cards, width: f32, part: Part) -> (Core<TextEngine>, Vec<MountItem>) {
    mounted_at(cards, width, 1600.0, part)
}

fn mounted_at(
    cards: Cards,
    width: f32,
    height: f32,
    part: Part,
) -> (Core<TextEngine>, Vec<MountItem>) {
    MOUNT.set(Some((cards, width, part)));
    SENT.take();
    let mut core = Core::new(
        TextEngine::default(),
        Extent::new(Points(width), Points(height)),
    );
    core.set_tokens(palette::tokens().expect("the product theme"));
    core.set_tree_order_tracking(true);
    core.mount_root(&Root::new::<Tab>(|| ()));
    let items = core.commit().expect("the tab mounted").items;
    (core, items)
}

#[test]
fn a_tasks_page_mounts_far_cards_only_when_scrolled_to_them() {
    for width in [520.0, 920.0] {
        assert_far_cards_wait(width, Part::Overview, "tasks:page", board_cards());
    }
}

#[test]
fn a_tasks_sidebar_mounts_far_cards_only_when_scrolled_to_them() {
    assert_far_cards_wait(920.0, Part::Sidebar, "tasks:sidebar", trip_open());
}

fn assert_far_cards_wait(width: f32, part: Part, host: &str, mut cards: Cards) {
    cards.groups = vec![(
        Group::Working,
        (1..=48)
            .map(|id| card(id, &format!("Task {id}"), None, 1))
            .collect(),
    )];
    let (mut core, mut items) = mounted_at(cards, width, 360.0, part);
    for _ in 0..64 {
        if !core.has_paced_mounts() {
            break;
        }
        items.extend(core.commit().into_iter().flat_map(|batch| batch.items));
    }
    assert!(!core.has_paced_mounts(), "{host} at {width} settles");
    let shown = said(&items);
    assert!(
        shown.iter().any(|text| text == "Task 1"),
        "{host} at {width}"
    );
    assert!(
        !shown.iter().any(|text| text == "Task 48"),
        "{host} at {width}"
    );
    let (node, _) = list_reader(&items, host);
    let end = content_height(&items, node) - frame_of(&items, node).size.height;
    core.set_scroll_offset(node, point(Points(0.0), end), 0);
    let at_end = core.commit().expect("the Tasks page scrolls").items;
    assert!(
        said(&at_end).iter().any(|text| text == "Task 48"),
        "{host} at {width}"
    );
}

fn content_height(items: &[MountItem], node: nsh_core::NodeId) -> Points {
    items
        .iter()
        .find_map(|item| match item {
            MountItem::ScrollContent { id, size } if *id == node => Some(size.height),
            _ => None,
        })
        .expect("the Tasks viewport has a scroll range")
}

fn said(items: &[MountItem]) -> Vec<String> {
    texts(items)
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect()
}

fn press(core: &mut Core<TextEngine>, items: &[MountItem], label: &str) -> Vec<TasksInput> {
    let node = pressable(core, items, label);
    assert!(core.component_event(
        node,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default())
    ));
    SENT.take()
}

fn card(id: u64, title: &str, line: Option<&str>, minutes: i64) -> Card {
    Card {
        id: ThreadId(id),
        title: title.into(),
        line: line.map(|words| CardLine::Said(words.into())),
        moved_ms: SHOWN_MS - minutes * MINUTE,
        pending: Pending::None,
    }
}

/// The board's tasks: two that need you, one working, one done, one earlier and two asleep.
fn board_cards() -> Cards {
    Cards {
        groups: vec![
            (
                Group::NeedsYou,
                vec![
                    card(2, "Trip to Lisbon", Some("Which dates work?"), 5),
                    card(6, "Fix login bug", Some("Try again?"), 60),
                ],
            ),
            (
                Group::Working,
                vec![Card {
                    line: Some(CardLine::Phase(Phase::Answering)),
                    ..card(3, "Pricing notes", None, 12)
                }],
            ),
            (
                Group::Done,
                vec![card(4, "Clouds deck", Some("Here are your slides"), 20)],
            ),
            (
                Group::Earlier,
                vec![card(5, "Blog outline", Some("Here's the outline"), DAY)],
            ),
        ],
        counts: Some(TaskCounts {
            needs_you: 2,
            sleeping: 2,
        }),
        list: List::Ready,
        hidden: 2,
        tally: Tally {
            needs_you: 2,
            working: 1,
            done: 1,
            earlier: 1,
            sleeping: 2,
        },
        shown_ms: SHOWN_MS,
        ..Cards::default()
    }
}

/// The board with Sleeping shown: its two tasks join as the last group.
fn sleeping_shown() -> Cards {
    let mut cards = board_cards();
    cards.groups.push((
        Group::Sleeping,
        vec![
            card(7, "Old budget sheet", Some("Here's the sheet"), 12 * DAY),
            card(8, "Gift ideas", None, 21 * DAY),
        ],
    ));
    Cards {
        sleeping: Sleeping::Shown,
        hidden: 0,
        ..cards
    }
}

#[test]
fn at_920_the_overview_is_three_columns_under_their_tiles_and_at_520_the_panels_list() {
    let (_, items) = mounted(board_cards(), 920.0, Part::Overview);
    assert_eq!(
        said(&items),
        [
            "Tasks",
            "New task",
            "2",
            "Needs you",
            "1",
            "Working",
            "\u{2713}",
            "2",
            "Done",
            "Needs you",
            "2",
            "Trip to Lisbon",
            "Which dates work?",
            "5 min",
            "Open",
            "Fix login bug",
            "Try again?",
            "1 h",
            "Open",
            "Working",
            "1",
            "Pricing notes",
            "Answering",
            "Open",
            "One task works at a time.",
            "\u{2713}",
            "Done",
            "1",
            "Clouds deck",
            "Here are your slides",
            "20 min",
            "Open",
            "Earlier",
            "1",
            "Blog outline",
            "Here's the outline",
            "Yesterday",
            "Open",
            "Show sleeping · 2",
        ]
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(item, MountItem::ViewProps { props, .. }
            if props.accessibility.label.as_deref() == Some("2, Needs you"))),
        "a tile is one element, its count then its state"
    );
    let (_, items) = mounted(board_cards(), 520.0, Part::Overview);
    assert_eq!(
        said(&items),
        [
            "New task",
            "Needs you",
            "2",
            "Trip to Lisbon",
            "5 min",
            "Which dates work?",
            "Fix login bug",
            "1 h",
            "Try again?",
            "Working",
            "1",
            "Pricing notes",
            "Answering",
            "One task works at a time.",
            "\u{2713}",
            "Done",
            "1",
            "\u{2713}",
            "Clouds deck",
            "20 min",
            "Here are your slides",
            "Earlier",
            "1",
            "Blog outline",
            "Yesterday",
            "Show sleeping · 2",
        ]
    );
}

/// The lines a text mounted as `words` may take, and how a cut one ends.
fn lines_of(items: &[MountItem], words: &str) -> (u32, EllipsizeMode) {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Text { text, .. } if text.text == words => {
                Some((text.max_lines, text.ellipsize))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no text reads {words:?}"))
}

/// Mutations: leave the Done summary on the title's row, or let it wrap.
#[test]
fn at_520_a_done_summary_sits_under_its_title_cut_to_one_line() {
    let long =
        "Here are your slides, with the notes, the speaker script and a last pass over the numbers";
    let cards = Cards {
        groups: vec![(Group::Done, vec![card(4, "Clouds deck", Some(long), 20)])],
        ..board_cards()
    };
    let (_, items) = mounted(cards, 520.0, Part::Overview);
    assert_eq!(
        said(&items),
        [
            "New task",
            "\u{2713}",
            "Done",
            "1",
            "\u{2713}",
            "Clouds deck",
            "20 min",
            long,
            "Show sleeping · 2",
        ],
        "its time stays on the title's row and the summary follows under it"
    );
    assert_eq!(lines_of(&items, long), (1, EllipsizeMode::Tail));
    let (_, items) = mounted(board_cards(), 520.0, Part::Overview);
    assert_eq!(
        lines_of(&items, "Which dates work?").0,
        0,
        "a question that needs you still wraps"
    );
}

#[test]
fn an_empty_column_keeps_its_header_with_0_and_its_tile() {
    let done = Cards {
        groups: vec![(
            Group::Done,
            vec![card(4, "Clouds deck", Some("Here are your slides"), 20)],
        )],
        hidden: 0,
        tally: Tally {
            done: 1,
            ..Tally::default()
        },
        ..board_cards()
    };
    let (_, items) = mounted(done, 920.0, Part::Overview);
    assert_eq!(
        said(&items),
        [
            "Tasks",
            "New task",
            "0",
            "Needs you",
            "0",
            "Working",
            "\u{2713}",
            "1",
            "Done",
            "Needs you",
            "0",
            "Working",
            "0",
            "\u{2713}",
            "Done",
            "1",
            "Clouds deck",
            "Here are your slides",
            "20 min",
            "Open",
        ],
        "no Earlier group under Done while it holds nothing, and no one-at-a-time line"
    );
}

#[test]
fn sleeping_shown_is_a_fourth_column_with_hide_and_the_foot_hides_it_too() {
    let (mut core, items) = mounted(sleeping_shown(), 920.0, Part::Overview);
    let all = said(&items);
    assert_eq!(
        all[2..12],
        [
            "2",
            "Needs you",
            "1",
            "Working",
            "\u{2713}",
            "2",
            "Done",
            "\u{263E}",
            "2",
            "Sleeping"
        ],
        "Sleeping's tile comes last"
    );
    assert!(
        all.ends_with(&[
            "\u{263E}".to_owned(),
            "Sleeping".into(),
            "2".into(),
            "Hide".into(),
            "Old budget sheet".into(),
            "Here's the sheet".into(),
            "1 week".into(),
            "Open".into(),
            "Gift ideas".into(),
            "3 weeks".into(),
            "Open".into(),
            "Hide sleeping".into(),
        ]),
        "{all:?}"
    );
    assert_eq!(
        press(&mut core, &items, "Hide sleeping"),
        [TasksInput::Sleeping(Sleeping::Hidden)]
    );
    let (_, items) = mounted(sleeping_shown(), 520.0, Part::Overview);
    let all = said(&items);
    assert!(
        all.contains(&"Hide".to_owned()) && !all.contains(&"Hide sleeping".to_owned()),
        "the panel's Sleeping group carries Hide alone: {all:?}"
    );
}

#[test]
fn a_column_card_opens_its_task_even_one_that_needs_you() {
    let (mut core, items) = mounted(board_cards(), 920.0, Part::Overview);
    assert_eq!(
        press(
            &mut core,
            &items,
            "Trip to Lisbon, Needs you, Which dates work?"
        ),
        [TasksInput::Open(Open::Task(ThreadId(2)))]
    );
    assert_eq!(
        press(&mut core, &items, "Pricing notes, Working, Answering"),
        [TasksInput::Open(Open::Task(ThreadId(3)))]
    );
}

fn trip_open() -> Cards {
    Cards {
        open: Opened::Task {
            id: ThreadId(2),
            title: "Trip to Lisbon".into(),
            group: Some(Group::NeedsYou),
            stopped: None,
            app: None,
        },
        ..board_cards()
    }
}

#[test]
fn the_sidebar_at_920_lists_each_group_under_overview_and_opens_what_is_pressed() {
    let (mut core, items) = mounted(trip_open(), 920.0, Part::Sidebar);
    assert_eq!(
        said(&items),
        [
            "\u{2039}",
            "Overview",
            "Needs you",
            "Trip to Lisbon",
            "5 min",
            "Fix login bug",
            "1 h",
            "Working",
            "Pricing notes",
            "Answering",
            "Done",
            "\u{2713}",
            "Clouds deck",
            "20 min",
            "Earlier",
            "Blog outline",
            "Yesterday",
        ]
    );
    let selected: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::ViewProps { props, .. } if props.accessibility.state.selected => {
                props.accessibility.label.as_deref().map(str::to_owned)
            }
            _ => None,
        })
        .collect();
    assert_eq!(selected, ["Trip to Lisbon, Needs you, 5 min"]);
    assert_eq!(
        press(&mut core, &items, "Fix login bug, Needs you, 1 h"),
        [TasksInput::Open(Open::Task(ThreadId(6)))]
    );
    assert_eq!(
        press(&mut core, &items, "Overview"),
        [TasksInput::Open(Open::Overview)]
    );
    let (_, items) = mounted(trip_open(), 520.0, Part::Sidebar);
    assert_eq!(said(&items), Vec::<String>::new(), "no sidebar at 520");
}

/// With no stopped line under it the head's block still leaves room under its state line, so the
/// fade along the conversation's top doesn't meet it. Mutation: drop the block's bottom padding.
#[test]
fn a_task_head_leaves_room_under_its_state_line() {
    let (_, items) = mounted(trip_open(), 920.0, Part::Head);
    let state = parent_of(&items, text_with(&items, "Needs you"));
    let block = frame_of(&items, parent_of(&items, state));
    let state = frame_of(&items, state);
    assert_eq!(
        block.size.height.0 - (state.origin.y.0 + state.size.height.0),
        8.0
    );
}

/// Mutations: say a narrowed search's line only in the status line, out of the live region; show
/// it only under the overview, so the open task's sidebar goes blank.
#[test]
fn a_narrowed_search_is_shown_and_announced_under_the_overview_and_beside_an_open_task() {
    let line = "Too many matches. Add words to narrow the search.";
    let narrow = |open| Cards {
        groups: Vec::new(),
        tally: Tally::default(),
        list: kumochi_shell_core::tasks::List::Narrow,
        searched: Some("the".into()),
        open,
        ..board_cards()
    };
    for (width, part, open) in [
        (520.0, Part::Overview, Opened::Overview),
        (920.0, Part::Overview, Opened::Overview),
        (920.0, Part::Sidebar, trip_open().open),
    ] {
        let (_, items) = mounted(narrow(open), width, part);
        let lines: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == line => Some(*id),
                _ => None,
            })
            .collect();
        let [shown] = lines[..] else {
            panic!("one line at {width}: {:?}", said(&items));
        };
        let region = parent_of(&items, shown);
        assert!(items.iter().any(|item| matches!(
            item, MountItem::ViewProps { id, props }
                if *id == region && props.accessibility.live_region == LiveRegion::Polite
        )));
        assert!(
            frame_of(&items, region).size.height.0 > 0.0,
            "it shows at {width}"
        );
    }
}

#[test]
fn a_task_open_at_920_leaves_all_tasks_and_next_to_the_sidebar() {
    let head = |width| said(&mounted(trip_open(), width, Part::Head).1);
    let narrow = head(520.0);
    assert!(
        narrow.contains(&"All tasks".to_owned())
            && narrow.contains(&"Next: Fix login bug \u{203a}".to_owned()),
        "{narrow:?}"
    );
    let wide = head(920.0);
    assert!(
        !wide.contains(&"All tasks".to_owned()) && wide.contains(&"Trip to Lisbon".to_owned()),
        "{wide:?}"
    );
    assert!(
        !wide.iter().any(|text| text.starts_with("Next")),
        "{wide:?}"
    );
}

/// Mutation: count each tile or header from the cards on this page.
#[test]
fn the_tiles_and_headers_count_the_whole_list_not_this_page() {
    let cards = Cards {
        tally: Tally {
            needs_you: 120,
            working: 1,
            done: 30,
            earlier: 7,
            sleeping: 2,
        },
        ..board_cards()
    };
    let (_, items) = mounted(cards, 920.0, Part::Overview);
    let all = said(&items);
    assert_eq!(
        all[2..9],
        ["120", "Needs you", "1", "Working", "\u{2713}", "37", "Done"],
        "the tiles add Earlier's under Done's"
    );
    assert_eq!(
        all[9..11],
        ["Needs you", "120"],
        "the column's header counts every task it holds"
    );
}

fn edge(id: u64) -> TaskEdge {
    TaskEdge {
        key: ThreadCursor {
            updated_ms: 5,
            id: ThreadId(id),
            rank_bits: 0,
        },
        revision: 9,
    }
}

fn browsing() -> Threads {
    let (mut browse, _) = Threads::task_pair();
    browse.connected();
    browse.show();
    browse
}

/// Lands a page with these edges on a real Browse: the turns it then offers.
fn land(
    browse: &mut Threads,
    request: u32,
    previous: Option<TaskEdge>,
    next: Option<TaskEdge>,
) -> Paging {
    let _ = browse.requests();
    let _ = browse.receive(
        DataToShell::TaskPage {
            request,
            result: TaskResult::Window {
                tasks: Vec::new(),
                previous,
                next,
                totals: TaskTotals::default(),
            },
        },
        0,
    );
    browse.task_paging().expect("a turn")
}

/// The turns a real Browse offers on a page with these edges, and on that page once a turn failed.
fn offered(previous: Option<TaskEdge>, next: Option<TaskEdge>) -> (Paging, Paging) {
    let mut browse = browsing();
    let paging = land(&mut browse, 1, previous, next);
    assert!(browse.turn_tasks(paging, Turn::More).is_some());
    let _ = browse.requests();
    let _ = browse.receive(DataToShell::PageFailed { request: 2 }, 0);
    (paging, browse.task_paging().expect("Retry"))
}

/// The turns a real Browse offers on a page between two others, and on the one that replaces it.
fn two_pages() -> (Paging, Paging) {
    let mut browse = browsing();
    let left = land(&mut browse, 1, Some(edge(9)), Some(edge(4)));
    assert!(browse.turn_tasks(left, Turn::More).is_some());
    (left, land(&mut browse, 2, Some(edge(9)), Some(edge(4))))
}

fn paged(open: Open, paging: Paging) -> Cards {
    let cards = if open == Open::Overview {
        board_cards()
    } else {
        trip_open()
    };
    Cards {
        pager: Some(Box::new(Pager {
            open,
            paging,
            loading: false,
            reveal: None,
        })),
        ..cards
    }
}

/// Each turn and the placement and page it was offered on.
fn turned(sent: Vec<TasksInput>) -> Vec<(Open, Paging, Turn)> {
    sent.into_iter()
        .map(|input| match input {
            TasksInput::Page(pager, turn) => (pager.open, pager.paging, turn),
            other => panic!("not a page turn: {other:?}"),
        })
        .collect()
}

/// Mutations: offer the turns in both places; leave a turn pressable while its read is out.
#[test]
fn the_page_turns_show_where_the_tab_is_and_send_the_turn_pressed() {
    let (both, retry) = offered(Some(edge(9)), Some(edge(4)));
    for width in [920.0, 520.0] {
        let (mut core, items) = mounted(paged(Open::Overview, both), width, Part::Overview);
        let all = said(&items);
        assert_eq!(
            all[all.len() - 2..],
            ["Previous tasks", "More tasks"],
            "at {width}, under the overview"
        );
        assert_eq!(
            turned(press(&mut core, &items, "More tasks")),
            [(Open::Overview, both, Turn::More)]
        );
    }
    let (_, items) = mounted(paged(Open::Overview, both), 920.0, Part::Sidebar);
    assert!(!said(&items).contains(&"More tasks".to_owned()));
    let open = Open::Task(ThreadId(2));
    let (mut core, items) = mounted(paged(open, both), 920.0, Part::Sidebar);
    assert_eq!(
        turned(press(&mut core, &items, "Previous tasks")),
        [(open, both, Turn::Previous)],
        "with a task open, the sidebar turns the page"
    );
    let (_, items) = mounted(paged(open, both), 920.0, Part::Overview);
    assert!(!said(&items).contains(&"More tasks".to_owned()));
    let (mut core, items) = mounted(paged(Open::Overview, retry), 920.0, Part::Overview);
    let all = said(&items);
    assert_eq!(
        all[all.len() - 4..],
        [
            "Couldn't load that page.",
            "Previous tasks",
            "More tasks",
            "Retry"
        ]
    );
    assert_eq!(
        turned(press(&mut core, &items, "Retry")),
        [(Open::Overview, retry, Turn::Retry)]
    );
    let mut loading = paged(Open::Overview, both);
    if let Some(pager) = &mut loading.pager {
        pager.loading = true;
    }
    let (_, items) = mounted(loading, 920.0, Part::Overview);
    let more = super::edits_tests::pressable(&items, "More tasks");
    assert_eq!(
        super::edits_tests::disabled(&items, more),
        Some(true),
        "a turn waits while its read is out"
    );
}

/// A single page's Retry alone, after a refresh of it failed.
fn retry_only() -> Paging {
    let (mut browse, _) = Threads::task_pair();
    browse.connected();
    browse.show();
    let _ = browse.requests();
    let _ = browse.receive(
        kumochi_shell_core::tasks::task_page_for_tests(1, Vec::new()),
        0,
    );
    assert_eq!(browse.task_paging(), None, "a single page offers no turn");
    browse.changed();
    let _ = browse.requests();
    let _ = browse.receive(DataToShell::PageFailed { request: 2 }, 0);
    browse.task_paging().expect("Retry")
}

/// Mutations: mount the failure line only once a read failed, or only while a turn is offered;
/// either way some readers don't announce it.
#[test]
fn a_failed_read_changes_the_text_already_in_its_live_region_with_or_without_turns() {
    let (both, retry) = offered(Some(edge(9)), Some(edge(4)));
    let unturned = Cards {
        pager: None,
        ..board_cards()
    };
    for (before, after) in [
        (paged(Open::Overview, both), retry),
        (unturned, retry_only()),
    ] {
        failure_changes_its_line(before, paged(Open::Overview, after));
    }
}

fn failure_changes_its_line(before: Cards, after: Cards) {
    let (next, cards) = async_channel::unbounded();
    NEXT.set(Some(cards));
    let (mut core, idle) = mounted(before, 920.0, Part::Overview);
    next.try_send(after).expect("the mounted tab listens");
    core.run_component_tasks();
    let failed = core.commit().expect("the failure shows").items;
    let line = failed
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == "Couldn't load that page." => {
                Some(*id)
            }
            _ => None,
        })
        .expect("the failure line");
    assert!(
        idle.iter().any(|item| matches!(
            item, MountItem::Text { id, text, .. } if *id == line && text.text.is_empty()
        )),
        "the failure changes a line the reader already knows"
    );
    let region = parent_of(&idle, line);
    assert!(idle.iter().any(|item| matches!(
        item, MountItem::ViewProps { id, props }
            if *id == region && props.accessibility.live_region == LiveRegion::Polite
    )));
    assert_eq!(
        (
            frame_of(&idle, region).size.height,
            frame_of(&failed, region).size.height.0 > 0.0
        ),
        (Points(0.0), true),
        "the empty line takes no room"
    );
}

/// Mutation: call a page the deletes emptied "No tasks yet", which hides its turns.
#[test]
fn an_emptied_page_keeps_its_turns_and_never_says_there_are_no_tasks() {
    let (_, retry) = offered(Some(edge(9)), Some(edge(4)));
    let emptied = Cards {
        groups: Vec::new(),
        hidden: 0,
        tally: Tally {
            done: 3,
            ..Tally::default()
        },
        ..paged(Open::Overview, retry)
    };
    for width in [920.0, 520.0] {
        let all = said(&mounted(emptied.clone(), width, Part::Overview).1);
        assert_eq!(
            all[all.len() - 4..],
            [
                "Couldn't load that page.",
                "Previous tasks",
                "More tasks",
                "Retry"
            ],
            "at {width}"
        );
        assert!(
            !all.contains(&"No tasks yet".to_owned()),
            "at {width}: {all:?}"
        );
    }
}

/// The mounted list's scroll, named `host` for native code: its node and its reader scope.
fn list_reader(items: &[MountItem], host: &str) -> (nsh_core::NodeId, u64) {
    let node = items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props } if props.native_id.as_deref() == Some(host) => {
                Some(*id)
            }
            _ => None,
        })
        .expect("the list's scroll");
    let scope = items
        .iter()
        .find_map(|item| match item {
            MountItem::ScrollBehavior { id, behavior } if *id == node => behavior.reader_scope,
            _ => None,
        })
        .expect("the list's reader scope");
    (node, scope)
}

/// A committed reader sample over a viewport `size` high holding `content`, at `offset`,
/// moving `delta`.
fn reader_sample(
    host: &str,
    scope: u64,
    offset: f32,
    delta: f32,
    content: f32,
    size: f32,
) -> ReaderScrollEvent {
    ReaderScrollEvent {
        scope,
        offset_installed: true,
        geometry_available: true,
        host: host.to_owned(),
        row: None,
        size: Extent::new(Points(0.0), Points(size)),
        content_size: Extent::new(Points(0.0), Points(content)),
        offset: point(Points(0.0), Points(offset)),
        delta: point(Points(0.0), Points(delta)),
    }
}

/// Delivers one reader sample of the mounted list, 1200 points of content in 600 of viewport
/// unless given others, and says whether the core took it.
fn reader_scroll(
    core: &mut Core<TextEngine>,
    items: &[MountItem],
    host: &str,
    offset: f32,
    delta: f32,
    content: f32,
    size: f32,
) -> bool {
    let (node, scope) = list_reader(items, host);
    core.reader_scrolled(
        node,
        0,
        reader_sample(host, scope, offset, delta, content, size),
    )
}

/// One wheel or touchpad event over the list, which every backend sends whether or not it moves.
fn wheel(core: &mut Core<TextEngine>, node: nsh_core::NodeId, delta: WheelDelta) {
    let at = point(Points(10.0), Points(10.0));
    let event = WheelEvent::new(at, at, delta, Modifiers::default());
    let _ = core.component_event(node, EventKind::Wheel, &EventPayload::Wheel(event));
}

/// Mutation: turn on any reader movement, not only a signed one into the real end; or turn
/// again while the turn's read is out.
#[test]
fn a_reader_at_the_lists_end_turns_to_the_page_after_it_once() {
    let (paging, _) = offered(Some(edge(9)), Some(edge(4)));
    let (next, cards) = async_channel::unbounded();
    NEXT.set(Some(cards));
    let (mut core, items) = mounted(paged(Open::Overview, paging), 920.0, Part::Overview);
    assert!(
        reader_scroll(&mut core, &items, "tasks:page", 600.0, 40.0, 1200.0, 600.0),
        "the sample reaches the list"
    );
    assert_eq!(turned(SENT.take()), [(Open::Overview, paging, Turn::More)]);
    let mut cards = paged(Open::Overview, paging);
    cards.pager.as_mut().expect("a pager").loading = true;
    next.try_send(cards).expect("the mounted tab listens");
    core.run_component_tasks();
    let _ = reader_scroll(&mut core, &items, "tasks:page", 600.0, 40.0, 1200.0, 600.0);
    assert_eq!(
        SENT.take(),
        Vec::<TasksInput>::new(),
        "one edge sample turns one page"
    );
}

#[test]
fn a_reader_can_reach_the_next_edge_on_the_page_that_just_landed() {
    let (paging, _) = offered(Some(edge(9)), Some(edge(4)));
    for turn in [Turn::More, Turn::Previous] {
        let mut cards = paged(Open::Overview, paging);
        cards.pager.as_mut().expect("a pager").reveal = Some(turn);
        let (mut core, mut items) = mounted_at(cards, 520.0, 360.0, Part::Overview);
        let (node, scope) = list_reader(&items, "tasks:page");
        let height = frame_of(&items, node).size.height;
        let content = content_height(&items, node);
        let end = content - height;
        assert!(end.0 > 0.0);
        let (from, to) = if turn == Turn::More {
            (Points(0.0), end)
        } else {
            (end, Points(0.0))
        };
        let glide = reader_sample("tasks:page", scope, end.0, 1.0, content.0, height.0);
        assert!(core.reader_scrolled(node, 0, glide));
        assert!(SENT.take().is_empty(), "a glide can't skip the new page");
        let frame = super::edits_tests::settled(&mut core, &mut items);
        assert!(frame.iter().any(|item| matches!(item,
            MountItem::Command { id, command: nsh_core::Command::ScrollTo { y, .. } }
                if *id == node && *y == from
        )));
        assert!(SENT.take().is_empty(), "revealing the page isn't a turn");
        let sample = reader_sample(
            "tasks:page",
            scope,
            to.0,
            (to - from).0,
            content.0,
            height.0,
        );
        assert!(core.reader_scrolled(node, 1, sample));
        assert_eq!(turned(SENT.take()), [(Open::Overview, paging, turn)]);
    }
}

/// A page lands exactly at an edge, where pushing further moves nothing and only the wheel is
/// heard. The list reports its new place a moment later, or never if the page before was left at
/// that same place. Mutations: turn for a scroll that began on the page before, or from the place
/// that page was left at; or wait for a report before any turn.
#[test]
fn a_new_scroll_against_the_edge_a_page_landed_at_turns_it() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let (left, landed) = two_pages();
    let lines = |by| WheelDelta::Lines(point(0.0, by));
    let points = |by| WheelDelta::Points(point(Points(0.0), Points(by)));
    for (came, back, by) in [
        (Turn::More, Turn::Previous, -1.0),
        (Turn::Previous, Turn::More, 1.0),
    ] {
        for (against, onward) in [(lines(by), lines(-by)), (points(by), points(-by))] {
            for moves in [true, false] {
                let (next, cards) = async_channel::unbounded();
                NEXT.set(Some(cards));
                let (mut core, mut items) =
                    mounted_at(paged(Open::Overview, left), 520.0, 360.0, Part::Overview);
                let (node, scope) = list_reader(&items, "tasks:page");
                let height = frame_of(&items, node).size.height;
                let content = content_height(&items, node);
                let (start, end) = (Points(0.0), content - height);
                let (far, to) = if came == Turn::More {
                    (end, start)
                } else {
                    (start, end)
                };
                let rests = |core: &mut Core<TextEngine>, applied, at: Points| {
                    let rest = reader_sample("tasks:page", scope, at.0, 0.0, content.0, height.0);
                    assert!(core.reader_scrolled(node, applied, rest));
                    let _ = core.commit();
                };
                rests(&mut core, 0, if moves { far } else { to });
                wheel(&mut core, node, against);
                let mut cards = paged(Open::Overview, landed);
                cards.pager.as_mut().expect("a pager").reveal = Some(came);
                next.try_send(cards).expect("the mounted tab listens");
                super::edits_tests::settled(&mut core, &mut items);
                SENT.take();

                clock.advance_to(clock.now() + Duration::from_millis(100));
                wheel(&mut core, node, against);
                assert!(
                    SENT.take().is_empty(),
                    "a scroll still running from the last page turns nothing"
                );
                clock.advance_to(clock.now() + Duration::from_secs(1));
                wheel(&mut core, node, onward);
                assert!(
                    SENT.take().is_empty(),
                    "the page before was left at that edge, not this one"
                );
                if moves {
                    rests(&mut core, 1, to);
                }
                wheel(&mut core, node, against);
                assert_eq!(turned(SENT.take()), [(Open::Overview, landed, back)]);
            }
        }
    }
}

/// Mutation: turn while a read is out.
#[test]
fn a_reader_turns_nothing_while_a_read_is_out() {
    let (paging, _) = offered(Some(edge(9)), Some(edge(4)));
    let mut loading = paged(Open::Overview, paging);
    if let Some(pager) = &mut loading.pager {
        pager.loading = true;
    }
    let (mut core, items) = mounted(loading, 920.0, Part::Overview);
    let _ = reader_scroll(&mut core, &items, "tasks:page", 600.0, 40.0, 1200.0, 600.0);
    assert_eq!(SENT.take(), Vec::<TasksInput>::new());
}

/// Mutation: turn from a page whose read failed, instead of waiting for Retry.
#[test]
fn a_reader_on_a_failed_page_waits_for_retry() {
    let (_, retry) = offered(Some(edge(9)), Some(edge(4)));
    assert!(retry.retry, "the page offers Retry");
    let (mut core, items) = mounted(paged(Open::Overview, retry), 920.0, Part::Overview);
    let _ = reader_scroll(&mut core, &items, "tasks:page", 600.0, 40.0, 1200.0, 600.0);
    assert_eq!(SENT.take(), Vec::<TasksInput>::new());
}

/// Mutation: turn the page from a list the shown target doesn't own.
#[test]
fn a_reader_turns_only_the_list_its_target_owns() {
    let (paging, _) = offered(Some(edge(9)), Some(edge(4)));
    let open = Open::Task(ThreadId(2));
    let (mut core, items) = mounted(paged(open, paging), 920.0, Part::Overview);
    let _ = reader_scroll(&mut core, &items, "tasks:page", 600.0, 40.0, 1200.0, 600.0);
    assert_eq!(
        SENT.take(),
        Vec::<TasksInput>::new(),
        "with a task open, the sidebar owns the turns"
    );
}

/// Mutation: read the start as the end, or offer the turn the page doesn't have.
#[test]
fn a_reader_at_the_lists_start_turns_back_to_the_page_before_it() {
    let (paging, _) = offered(Some(edge(9)), Some(edge(4)));
    let (mut core, items) = mounted(paged(Open::Overview, paging), 920.0, Part::Overview);
    assert!(reader_scroll(
        &mut core,
        &items,
        "tasks:page",
        0.0,
        -40.0,
        1200.0,
        600.0
    ));
    assert_eq!(
        turned(SENT.take()),
        [(Open::Overview, paging, Turn::Previous)]
    );
}

#[test]
fn a_reader_moving_inside_the_list_or_in_a_list_that_fits_turns_nothing() {
    let (paging, _) = offered(Some(edge(9)), Some(edge(4)));
    let (mut core, items) = mounted(paged(Open::Overview, paging), 920.0, Part::Overview);
    for (offset, delta, content, size) in [
        (300.0, 40.0, 1200.0, 600.0),
        (300.0, -40.0, 1200.0, 600.0),
        (600.0, 40.0, 600.0, 600.0),
        (600.0, 0.0, 1200.0, 600.0),
        (600.0, -40.0, 1200.0, 600.0),
        (0.0, 40.0, 1200.0, 600.0),
    ] {
        let _ = reader_scroll(
            &mut core,
            &items,
            "tasks:page",
            offset,
            delta,
            content,
            size,
        );
    }
    assert_eq!(SENT.take(), Vec::<TasksInput>::new());
}

/// Mutation: trust an offset the core didn't install.
#[test]
fn a_reader_sample_without_its_geometry_turns_nothing() {
    let (paging, _) = offered(Some(edge(9)), Some(edge(4)));
    let (mut core, items) = mounted(paged(Open::Overview, paging), 920.0, Part::Overview);
    let (node, scope) = list_reader(&items, "tasks:page");
    let mut sample = reader_sample("tasks:page", scope, 600.0, 40.0, 1200.0, 600.0);
    sample.geometry_available = false;
    let _ = core.reader_scrolled(node, 0, sample);
    let mut elsewhere = reader_sample("another:view", scope, 600.0, 40.0, 1200.0, 600.0);
    elsewhere.offset_installed = false;
    let _ = core.reader_scrolled(node, 0, elsewhere);
    assert_eq!(SENT.take(), Vec::<TasksInput>::new());
}

/// Mutation: page a list out from under an editor holding words.
#[test]
fn an_editor_keeps_the_view_instead_of_turning_it() {
    let (paging, _) = offered(Some(edge(9)), Some(edge(4)));
    for editor in [Editor::Reply, Editor::Rename, Editor::Asking] {
        EDITOR.set(editor);
        let (mut core, items) = mounted(paged(Open::Overview, paging), 920.0, Part::Overview);
        let _ = reader_scroll(&mut core, &items, "tasks:page", 600.0, 40.0, 1200.0, 600.0);
        assert_eq!(
            SENT.take(),
            Vec::<TasksInput>::new(),
            "{editor:?} holds words"
        );
    }
    let asking = Cards {
        asking: Some(CardQuestion {
            thread: ThreadId(2),
            working: Some("trip".into()),
        }),
        ..paged(Open::Overview, paging)
    };
    let (mut core, items) = mounted(asking, 920.0, Part::Overview);
    let _ = reader_scroll(&mut core, &items, "tasks:page", 600.0, 40.0, 1200.0, 600.0);
    assert_eq!(
        SENT.take(),
        Vec::<TasksInput>::new(),
        "a card's one-task question holds words"
    );
}

#[test]
fn the_sidebars_reader_turns_the_page_with_a_task_open() {
    let (paging, _) = offered(Some(edge(9)), Some(edge(4)));
    let (mut core, items) = mounted(paged(Open::Task(ThreadId(2)), paging), 920.0, Part::Sidebar);
    assert!(reader_scroll(
        &mut core,
        &items,
        "tasks:sidebar",
        600.0,
        40.0,
        1200.0,
        600.0
    ));
    assert_eq!(
        turned(SENT.take()),
        [(Open::Task(ThreadId(2)), paging, Turn::More)]
    );
}
