//! The Tasks tab's reads through the pump: Browse lists tasks only while a tab shows them.

use kumochi_protocol::message::{DataToBrain, DockPosition, PageOf, ThreadKind, ThreadRow};

use super::*;
use crate::platform::shell::chat::{Host, TasksInput, Visit};

fn reads(sent: &Receiver<DataToBrain>) -> Vec<DataToBrain> {
    std::iter::from_fn(|| sent.try_recv().ok()).collect()
}

fn list(request: u32) -> DataToBrain {
    DataToBrain::PageRequest {
        request,
        page: PageOf::Threads {
            search: None,
            after: None,
        },
    }
}

#[test]
fn the_tasks_tab_reads_the_list_while_shown_and_its_replies_are_credited() {
    let (link, sent) = LinkHandle::recording();
    let (mut shell, _) = placed(link, Instant::now());
    let pair = session(1);
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    shell.chat_settle(Instant::now());
    assert_eq!(
        reads(&sent),
        [],
        "nothing reads the list before the tab shows"
    );

    let visit = Visit::new(Host::Panel(1));
    let tasks = |input| NativeEvent::Tasks(visit.clone(), input);
    assert!(
        shell
            .native(tasks(TasksInput::Enter), Instant::now())
            .is_none()
    );
    shell.chat_settle(Instant::now());
    assert_eq!(reads(&sent), [list(1)]);
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::ThreadList {
            request: 1,
            threads: vec![ThreadRow {
                id: ThreadId(2),
                title: "A task".into(),
                updated_ms: 5,
                kind: ThreadKind::Thread,
                choice: None,
                task: None,
                last_line: String::new(),
            }],
            next: None,
        },
        bytes: 30,
    });
    assert_eq!(pair.granted(), 30);
    assert_eq!(
        shell.chat.listed_for_tests(),
        [ThreadId(2)],
        "Browse holds the reply"
    );

    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    assert_eq!(
        reads(&sent),
        [list(2)],
        "a committed change reads the list again"
    );

    assert!(
        shell
            .native(tasks(TasksInput::Leave), Instant::now())
            .is_none()
    );
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::ThreadList {
            request: 2,
            threads: Vec::new(),
            next: None,
        },
        bytes: 40,
    });
    assert_eq!(
        pair.granted(),
        70,
        "a reply after leaving is still credited"
    );
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    assert_eq!(reads(&sent), [], "a hidden list reads nothing");
}

#[test]
fn a_reconnect_reads_the_shown_list_again_and_a_stale_leave_keeps_it_shown() {
    let (link, sent) = LinkHandle::recording();
    let (mut shell, _) = placed(link, Instant::now());
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    let tasks = |visit: &Visit, input| NativeEvent::Tasks(visit.clone(), input);
    let shown = Visit::new(Host::Panel(1));
    assert!(
        shell
            .native(tasks(&shown, TasksInput::Enter), Instant::now())
            .is_none()
    );
    shell.chat_settle(Instant::now());
    assert_eq!(reads(&sent), [list(1)]);

    let pair = session(2);
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    shell.chat_settle(Instant::now());
    assert_eq!(
        reads(&sent),
        [list(2)],
        "the new pair reads the list from the start"
    );

    let stale = Visit::new(Host::Panel(1));
    assert!(
        shell
            .native(tasks(&stale, TasksInput::Leave), Instant::now())
            .is_none()
    );
    let _ = shell.apply(LinkEvent::Data {
        generation: 2,
        message: DataToShell::ThreadList {
            request: 2,
            threads: Vec::new(),
            next: None,
        },
        bytes: 25,
    });
    assert_eq!(pair.granted(), 25);
    let _ = shell.apply(LinkEvent::ThreadsChanged);
    shell.chat_settle(Instant::now());
    assert_eq!(
        reads(&sent),
        [list(3)],
        "another visit's Leave kept the list shown"
    );
}
