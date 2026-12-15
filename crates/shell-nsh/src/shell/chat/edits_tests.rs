//! Renaming and deleting a task through the pump: what goes to the brain, when, and what the
//! Tasks tab shows of each answer.

use async_channel::Receiver;
use kumochi_protocol::message::{
    ControlToBrain, DataToBrain, Deleted, PageOf, TaskState, ThreadId, ThreadOp,
};
use kumochi_shell_core::runs::Target;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::{self, Open, Pending};

use super::tasks::{
    cards_posted, edge, intend, listed, openable, paged, reads, shown_on, target, task, wall_ms,
};
use super::*;
use crate::platform::shell::chat::tasks::{Cards, DELETE_HOLD, Opened, SEARCH_DELAY};
use crate::platform::shell::chat::{Host, TasksInput, Visit};

fn scenes(generation: u64) -> LinkEvent {
    LinkEvent::ScenesV1 {
        generation,
        scenes: Bounded::default(),
    }
}

/// Each delete sent, as its thread and whether it says it's a resend.
fn deletes(heard: &Receiver<ControlToBrain>) -> Vec<(u64, bool)> {
    std::iter::from_fn(|| heard.try_recv().ok())
        .filter_map(|control| match control {
            ControlToBrain::DeleteThread { thread, resend, .. } => Some((thread.0, resend)),
            _ => None,
        })
        .collect()
}

/// Each rename sent, as its thread and title.
fn renames(heard: &Receiver<ControlToBrain>) -> Vec<(u64, String)> {
    std::iter::from_fn(|| heard.try_recv().ok())
        .filter_map(|control| match control {
            ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title }) => {
                Some((thread.0, title.as_str().to_owned()))
            }
            _ => None,
        })
        .collect()
}

fn delete(shell: &mut Shell, visit: &Visit, thread: u64) {
    let input = TasksInput::Delete(ThreadId(thread));
    let _ = shell.native(NativeEvent::Tasks(visit.clone(), input), Instant::now());
}

fn answered(shell: &mut Shell, thread: ThreadId, outcome: Deleted) {
    let _ = shell.apply(LinkEvent::ThreadDeleted {
        generation: 1,
        thread,
        outcome,
        last_run: None,
    });
}

fn shown(shell: &mut Shell) -> Cards {
    cards_posted(shell, Instant::now())
        .pop()
        .expect("the overview changed")
}

fn listed_ids(cards: &Cards) -> Vec<u64> {
    cards
        .groups
        .iter()
        .flat_map(|(_, cards)| cards.iter().map(|card| card.id.0))
        .collect()
}

#[test]
fn a_confirmed_delete_shows_deleting_and_goes_once_per_connection_after_its_scenes() {
    let (mut shell, visit, _sent, heard) = openable();
    let opened = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    assert_eq!(opened.and_then(|open| open.task()), Some(ThreadId(4)));
    delete(&mut shell, &visit, 4);
    let cards = shown(&mut shell);
    assert_eq!(cards.open, Opened::Overview, "the deleted task closes");
    assert_eq!(cards.pending(ThreadId(4)), Pending::Deleting);
    assert_eq!(target(&shell), Target::Kumo);
    assert_eq!(
        deletes(&heard),
        [],
        "nothing goes before the connection's scenes"
    );
    let _ = shell.apply(scenes(1));
    assert_eq!(deletes(&heard), [(4, false)]);
    delete(&mut shell, &visit, 4);
    let _ = shell.apply(scenes(1));
    assert_eq!(
        deletes(&heard),
        [],
        "a held delete is confirmed and sent once"
    );
    let _ = shell.apply(LinkEvent::Connected(session(2)));
    let _ = shell.apply(scenes(2));
    assert_eq!(
        deletes(&heard),
        [(4, true)],
        "an unanswered delete goes again on the next connection"
    );
}

#[test]
fn a_delete_from_a_stale_visit_or_of_an_unlisted_thread_changes_nothing() {
    let (mut shell, visit, _sent, heard) = openable();
    let _ = shell.apply(scenes(1));
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    delete(&mut shell, &Visit::new(Host::Panel(1)), 4);
    delete(&mut shell, &visit, 9);
    assert_eq!(deletes(&heard), []);
    assert_eq!(target(&shell), Target::Task(ThreadId(4)));
    assert_eq!(shell.chat.runs().deleting(), []);
}

#[test]
fn a_full_control_queue_sends_the_held_delete_at_its_wake() {
    let (mut link, sent) = LinkHandle::recording();
    let heard = link.record_controls_bounded();
    let (mut shell, visit, _sent) = shown_on((link, sent));
    listed(
        &mut shell,
        1,
        vec![task(4, TaskState::Done, wall_ms() - 30)],
    );
    let _ = shell.apply(scenes(1));
    let pair = shell.session.clone().expect("connected");
    let filler = || {
        ControlToBrain::ThreadOp(ThreadOp::AcknowledgeDone {
            thread: ThreadId(4),
            run: RunId(1),
        })
    };
    while shell.link.send_control(&pair, filler()) {}
    shell.owed.clear();
    let before = Instant::now();
    delete(&mut shell, &visit, 4);
    let wakes: Vec<Instant> = shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Wake(at)) => Some(at),
            _ => None,
        })
        .collect();
    let [at] = wakes[..] else {
        panic!("{} wakes", wakes.len());
    };
    assert!(at >= before + Duration::from_millis(250), "{at:?}");
    while heard.try_recv().is_ok() {}
    shell.chat_settle(before);
    assert_eq!(deletes(&heard), [], "not before its wake");
    shell.chat_settle(at);
    assert_eq!(deletes(&heard), [(4, false)]);
}

#[test]
fn a_refused_delete_keeps_the_task_says_so_and_gives_nothing_back() {
    let (mut shell, visit, _sent, heard) = openable();
    let _ = shell.apply(scenes(1));
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    delete(&mut shell, &visit, 4);
    drop(shown(&mut shell));
    answered(&mut shell, ThreadId(4), Deleted::NotHidden);
    let cards = shown(&mut shell);
    assert_eq!(cards.pending(ThreadId(4)), Pending::DeleteFailed);
    assert_eq!(listed_ids(&cards), [3, 4]);
    assert_eq!(cards.open, Opened::Overview, "the task doesn't reopen");
    assert_eq!(target(&shell), Target::Kumo, "input stays with Kumo");
    assert_eq!(shell.chat.runs().deleting(), []);
    assert_eq!(deletes(&heard), [(4, false)]);
    delete(&mut shell, &visit, 4);
    assert_eq!(
        deletes(&heard),
        [(4, false)],
        "Try again asks and goes again"
    );
    assert_eq!(shown(&mut shell).pending(ThreadId(4)), Pending::Deleting);
}

#[test]
fn a_removed_task_leaves_the_overview_frees_its_slot_and_is_never_sent_again() {
    let (mut shell, visit, _sent, heard) = openable();
    let _ = shell.apply(scenes(1));
    delete(&mut shell, &visit, 4);
    drop(shown(&mut shell));
    assert_eq!(deletes(&heard), [(4, false)]);
    answered(&mut shell, ThreadId(4), Deleted::Removed);
    let cards = shown(&mut shell);
    assert_eq!(listed_ids(&cards), [3]);
    assert_eq!(shell.chat.listed_for_tests(), [ThreadId(3)]);
    assert_eq!(shell.chat.runs().deleting(), []);
    let _ = shell.apply(LinkEvent::Connected(session(2)));
    let _ = shell.apply(scenes(2));
    assert_eq!(deletes(&heard), [], "the answered delete is settled");
}

/// Each list read sent, as its request.
fn list_reads(sent: &Receiver<DataToBrain>) -> Vec<u32> {
    reads(sent)
        .into_iter()
        .filter_map(|read| match read {
            DataToBrain::PageRequest {
                request,
                page: PageOf::Tasks { .. },
            } => Some(request),
            _ => None,
        })
        .collect()
}

/// Mutations: install a page while a delete waits; owe no read once it is answered; drop a
/// refused card the next page doesn't hold; keep it in a search.
#[test]
fn a_page_that_lands_while_a_delete_waits_keeps_its_card_and_the_list_is_read_after() {
    let (mut shell, visit, sent, _heard) = openable();
    let _ = shell.apply(scenes(1));
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    let [before] = list_reads(&sent)[..] else {
        panic!("one list read");
    };
    delete(&mut shell, &visit, 4);
    listed(
        &mut shell,
        before,
        vec![task(3, TaskState::NeedsYou, wall_ms())],
    );
    let cards = shown(&mut shell);
    assert_eq!(listed_ids(&cards), [3, 4], "the late page left the card");
    assert_eq!(cards.pending(ThreadId(4)), Pending::Deleting);
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    assert_eq!(
        list_reads(&sent),
        Vec::<u32>::new(),
        "nothing is read meanwhile"
    );
    answered(&mut shell, ThreadId(4), Deleted::NotHidden);
    shell.chat_settle(Instant::now());
    let [after] = list_reads(&sent)[..] else {
        panic!("one list read once it is answered");
    };
    let now = wall_ms();
    listed(
        &mut shell,
        after,
        vec![
            task(3, TaskState::NeedsYou, now - 20),
            task(4, TaskState::Done, now - 30),
        ],
    );
    let cards = shown(&mut shell);
    assert_eq!(listed_ids(&cards), [3, 4]);
    assert_eq!(
        cards.pending(ThreadId(4)),
        Pending::DeleteFailed,
        "Try again stays"
    );
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    let [again] = list_reads(&sent)[..] else {
        panic!("one list read");
    };
    listed(
        &mut shell,
        again,
        vec![task(3, TaskState::NeedsYou, now - 20)],
    );
    let cards = shown(&mut shell);
    assert_eq!(
        (listed_ids(&cards), cards.pending(ThreadId(4))),
        (vec![3, 4], Pending::DeleteFailed),
        "the refusal stays on a page that no longer holds its task"
    );
    let at = Instant::now();
    let typed = TasksInput::Search("porto".into());
    let _ = shell.native(NativeEvent::Tasks(visit, typed), at);
    drop(cards_posted(&mut shell, at + SEARCH_DELAY));
    let [found] = list_reads(&sent)[..] else {
        panic!("one search read");
    };
    listed(
        &mut shell,
        found,
        vec![task(3, TaskState::NeedsYou, now - 20)],
    );
    assert_eq!(
        listed_ids(&shown(&mut shell)),
        [3],
        "a search shows only its hits"
    );
}

/// Mutations: never end the hold; end it at once; end it without a wake; drop a deleting card the
/// page left out; don't hold again on a new connection.
#[test]
fn an_unanswered_delete_holds_the_list_only_for_its_bound_and_keeps_its_card() {
    let (mut shell, visit, sent, heard) = openable();
    let _ = shell.apply(scenes(1));
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    let [before] = list_reads(&sent)[..] else {
        panic!("one list read");
    };
    shell.owed.clear();
    let at = Instant::now();
    let _ = shell.native(
        NativeEvent::Tasks(visit, TasksInput::Delete(ThreadId(4))),
        at,
    );
    assert_eq!(deletes(&heard), [(4, false)]);
    let wakes: Vec<Instant> = shell
        .owed
        .iter()
        .filter_map(|owed| match owed {
            Owed::Next(Next::Wake(at)) => Some(*at),
            _ => None,
        })
        .collect();
    assert_eq!(
        wakes,
        [at + DELETE_HOLD],
        "the pump wakes when the hold ends"
    );
    listed(
        &mut shell,
        before,
        vec![task(3, TaskState::NeedsYou, wall_ms())],
    );
    let end = at + DELETE_HOLD;
    shell.chat_settle(
        end.checked_sub(Duration::from_millis(1))
            .expect("an instant before the hold ends"),
    );
    assert_eq!(list_reads(&sent), Vec::<u32>::new(), "held until its bound");
    shell.chat_settle(end);
    let [after] = list_reads(&sent)[..] else {
        panic!("one list read once the hold ends");
    };
    listed(
        &mut shell,
        after,
        vec![task(3, TaskState::NeedsYou, wall_ms())],
    );
    let cards = cards_posted(&mut shell, end)
        .pop()
        .expect("the overview changed");
    assert_eq!(
        (listed_ids(&cards), cards.pending(ThreadId(4))),
        (vec![3, 4], Pending::Deleting),
        "the unanswered delete keeps its card though the page left it out"
    );
    let _ = shell.apply(LinkEvent::Connected(session(2)));
    let _ = shell.apply(scenes(2));
    assert_eq!(deletes(&heard), [(4, true)]);
    shell.chat_settle(Instant::now());
    for request in list_reads(&sent) {
        let _ = shell.apply(LinkEvent::Data {
            generation: 2,
            message: tasks::task_page_for_tests(request, vec![task(3, TaskState::NeedsYou, 5)]),
            bytes: 10,
        });
    }
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    assert_eq!(
        list_reads(&sent),
        Vec::<u32>::new(),
        "its resend on a new connection holds the list again"
    );
    let _ = shell.apply(LinkEvent::ThreadDeleted {
        generation: 2,
        thread: ThreadId(4),
        outcome: Deleted::Hidden,
        last_run: None,
    });
    assert_eq!(listed_ids(&shown(&mut shell)), [3]);
}

/// Mutation: end the hold without reading the shown page.
#[test]
fn an_idle_page_s_delete_hold_ends_with_one_read_and_its_turn_offered_again() {
    let (mut link, sent) = LinkHandle::recording();
    let heard = link.record_controls();
    let (mut shell, visit, sent) = shown_on((link, sent));
    paged(&mut shell, 1, 4, (None, Some(edge(4))));
    let _ = shell.apply(scenes(1));
    drop(cards_posted(&mut shell, Instant::now()));
    let at = Instant::now();
    let _ = shell.native(
        NativeEvent::Tasks(visit, TasksInput::Delete(ThreadId(4))),
        at,
    );
    assert_eq!(deletes(&heard), [(4, false)]);
    let held = cards_posted(&mut shell, at)
        .pop()
        .expect("the delete shows");
    assert_eq!(
        held.pager.map(|pager| (pager.paging.next, pager.loading)),
        Some((true, true)),
        "More waits while the delete holds the list"
    );
    let end = at + DELETE_HOLD;
    shell.chat_settle(end);
    let [repair] = list_reads(&sent)[..] else {
        panic!("one read of the shown page once the hold ends");
    };
    paged(&mut shell, repair, 4, (None, Some(edge(4))));
    let cards = cards_posted(&mut shell, end)
        .pop()
        .expect("the page landed");
    assert_eq!(
        (
            cards.pending(ThreadId(4)),
            cards.pager.map(|pager| (pager.paging.next, pager.loading))
        ),
        (Pending::Deleting, Some((true, false))),
        "More is offered again and the unanswered delete still shows"
    );
    assert_eq!(list_reads(&sent), Vec::<u32>::new(), "read once");
}

#[test]
fn a_rename_is_checked_by_the_titles_rule_then_sent_and_the_list_read_again() {
    let (mut shell, visit, sent, heard) = openable();
    let _ = intend(
        &mut shell,
        &visit,
        TasksInput::Open(Open::Task(ThreadId(4))),
    );
    drop(reads(&sent));
    shell.owed.clear();
    let mut rename = |visit: &Visit, thread: u64, title: &str| {
        let input = TasksInput::Rename {
            thread: ThreadId(thread),
            title: title.into(),
        };
        let _ = shell.native(NativeEvent::Tasks(visit.clone(), input), Instant::now());
        shell
            .owed
            .drain(..)
            .filter_map(|owed| match owed {
                Owed::Next(Next::Renamed(thread, notice)) => Some((thread.0, notice)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(rename(&visit, 4, "   "), [(4, Some(Text::RenameEmpty))]);
    assert_eq!(
        rename(&visit, 4, &"x".repeat(81)),
        [(4, Some(Text::RenameTooLong))]
    );
    assert_eq!(
        rename(&visit, 4, "Trip\nLisbon"),
        [(4, Some(Text::RenameOneLine))]
    );
    assert_eq!(
        rename(&visit, 4, " task 4 "),
        [(4, None)],
        "unchanged closes"
    );
    assert_eq!(rename(&Visit::new(Host::Panel(1)), 4, "Trip"), []);
    assert_eq!(rename(&visit, 3, "Trip"), [], "only the open task renames");
    assert_eq!(renames(&heard), [], "nothing refused or unchanged was sent");
    assert_eq!(rename(&visit, 4, &"x".repeat(80)), [(4, None)]);
    assert_eq!(renames(&heard), [(4, "x".repeat(80))]);
    shell.chat_settle(Instant::now());
    assert!(
        reads(&sent).iter().any(|read| matches!(
            read,
            DataToBrain::PageRequest {
                page: PageOf::Tasks { .. },
                ..
            }
        )),
        "the list is read until it shows the new name"
    );
}

#[test]
fn a_rename_and_the_delete_note_carry_no_words_into_debug() {
    const MARK: &str = "private-rename-sentinel";
    let rename = TasksInput::Rename {
        thread: ThreadId(4),
        title: MARK.into(),
    };
    let shown = [
        format!("{rename:?}"),
        format!(
            "{:?}",
            NativeEvent::Tasks(Visit::new(Host::Panel(1)), rename)
        ),
        format!(
            "{:?}",
            Next::Tasks(Cards {
                assistant: MARK.into(),
                ..Cards::default()
            })
        ),
    ];
    for shown in shown {
        assert!(!shown.contains(MARK), "{shown}");
        assert!(
            !shown
                .as_bytes()
                .windows(MARK.len())
                .any(|window| window == MARK.as_bytes()),
            "{shown}"
        );
    }
}
