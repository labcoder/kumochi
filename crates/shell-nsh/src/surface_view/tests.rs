use crate::platform::TextEngine;
use kumochi_shell_core::presence::navigation::Section;
use kumochi_shell_core::presence::wanted::{Effect, Event, Surfaces};
use nsh_core::element::{Component, NoEvent, Root, Runtime, Scope, create_root, size};
use nsh_core::{Core, EventKind, EventPayload, MountItem};
use std::time::Instant;

use super::*;

#[test]
fn a_settings_section_follows_the_selected_tab_to_each_host() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    let admitted = |navigation| Header {
        navigation: signal(navigation),
        admitted: signal(true),
        targets: None,
    };
    admitted(Navigation::default()).navigate(None, state, |n| {
        n.settings(Some(SettingsTarget::Section(Section::Privacy)))
    });
    let window = state.selected(Tab::Settings);
    assert_eq!(window.tab(), Tab::Settings);
    assert_eq!(window.section(), Section::Privacy);
    admitted(window).navigate(None, state, |n| {
        n.settings(Some(SettingsTarget::Section(Section::Connections)))
    });
    let panel = state.selected(Tab::Settings);
    assert_eq!(panel.tab(), Tab::Settings);
    assert_eq!(panel.section(), Section::Connections);
}

#[test]
fn a_chat_visit_retires_when_the_other_host_takes_the_shared_draft() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let [Some(Effect::ShowWindow { generation, .. }), ..] =
        Surfaces::default().step(Instant::now(), Event::OpenWindow(Tab::Chat))
    else {
        panic!("the window was asked");
    };
    let conversation = Conversation::new(chat::Chat::default());
    let state = ViewState::with_chat(conversation);
    let [panel, window] = [(); 2].map(|()| Header {
        navigation: signal(Navigation::default()),
        admitted: signal(false),
        targets: None,
    });
    let panel_stamp = state.claim();
    let window_stamp = signal(None::<u64>);
    let a = panel.chat_mount(
        conversation,
        state.tasks(),
        move || state.owns(panel_stamp).then_some(chat::Host::Panel(1)),
        natives.clone(),
    );
    let (root, b) = create_root(|| {
        window.chat_mount(
            conversation,
            state.tasks(),
            move || {
                window_stamp
                    .with(|stamp| stamp.is_some_and(|stamp| state.owns(stamp)))
                    .then_some(chat::Host::Window(generation))
            },
            natives,
        )
    });
    assert!(reports.is_empty());
    panel.admitted.set(true);
    let Ok(NativeEvent::Chat(old, chat::Input::Enter)) = reports.try_recv() else {
        panic!("the admitted panel entered Chat");
    };
    assert_eq!(old.host(), chat::Host::Panel(1));
    assert!(a.visit.with(|visit| visit.as_ref() == Some(&old)));

    window_stamp.set(Some(state.claim()));
    window.admitted.set(true);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Chat(visit, chat::Input::Leave)) if visit == old
    ));
    let Ok(NativeEvent::Chat(current, chat::Input::Enter)) = reports.try_recv() else {
        panic!("the admitted window entered Chat");
    };
    assert_eq!(current.host(), chat::Host::Window(generation));
    assert!(a.visit.with(Option::is_none));
    assert!(b.visit.with(|visit| visit.as_ref() == Some(&current)));

    state.tasks().search.set("lisbon".into());
    window.navigate(None, state, |n| n.choose(Tab::Tasks, Intent::Roved));
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Chat(visit, chat::Input::Leave)) if visit == current
    ));
    let Ok(NativeEvent::Tasks(tasks, chat::TasksInput::Enter(words))) = reports.try_recv() else {
        panic!("the window entered Tasks");
    };
    assert_eq!(words, "lisbon", "the visit carries the field's words");
    assert_eq!(tasks.host(), current.host());
    window.navigate(None, state, |n| n.choose(Tab::Chat, Intent::Roved));
    let Ok(NativeEvent::Chat(reopened, chat::Input::Enter)) = reports.try_recv() else {
        panic!("returning to Chat created a new visit");
    };
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Tasks(visit, chat::TasksInput::Leave)) if visit == tasks
    ));
    assert_eq!(reopened.host(), current.host());
    assert!(reopened != current);
    root.dispose();
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Chat(visit, chat::Input::Leave)) if visit == reopened
    ));
    assert!(reports.is_empty());
}

/// The panel's host reads its opening and draft stamp from cells it sets as it activates, so
/// a visit reads them when admission comes, never as the mount first saw them.
#[test]
fn a_panel_activated_after_its_mount_enters_chat_and_tasks_as_that_opening() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let conversation = Conversation::new(chat::Chat::default());
    let state = ViewState::with_chat(conversation);
    let header = Header {
        navigation: signal(Navigation::default()),
        admitted: signal(false),
        targets: None,
    };
    let opening = std::rc::Rc::new(std::cell::Cell::new(None::<u64>));
    let writer = std::rc::Rc::new(std::cell::Cell::new(0_u64));
    let _mount = header.chat_mount(
        conversation,
        state.tasks(),
        {
            let (opening, writer) = (std::rc::Rc::clone(&opening), std::rc::Rc::clone(&writer));
            move || {
                if !state.owns(writer.get()) {
                    return None;
                }
                opening.get().map(chat::Host::Panel)
            }
        },
        natives,
    );
    for id in [1, 2] {
        opening.set(Some(id));
        writer.set(state.claim());
        header.admitted.set(true);
        let Ok(NativeEvent::Chat(visit, chat::Input::Enter)) = reports.try_recv() else {
            panic!("opening {id} entered Chat once activated");
        };
        assert_eq!(visit.host(), chat::Host::Panel(id));
        header.navigate(None, state, |n| n.choose(Tab::Tasks, Intent::Roved));
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Chat(left, chat::Input::Leave)) if left == visit
        ));
        let Ok(NativeEvent::Tasks(tasks, chat::TasksInput::Enter(_))) = reports.try_recv() else {
            panic!("opening {id} entered Tasks");
        };
        assert_eq!(tasks.host(), chat::Host::Panel(id));
        header.admitted.set(false);
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Tasks(left, chat::TasksInput::Leave)) if left == tasks
        ));
        header.navigation.set(Navigation::default());
        assert!(reports.is_empty());
    }
}

struct TwoMounts;

impl Component for TwoMounts {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = ViewState::new();
        view().children([(), ()].map(|()| {
            typing_view::field(
                element_ref(),
                typing_view::BoxState::fixture(state.draft, signal(true)),
                || false,
                (),
                typing_view::BoxEvents {
                    changed: move |text: &str| state.edit(0, text),
                    focused: || {},
                    dismiss: || {},
                    compose: |_| {},
                },
            )
        }))
    }
}

#[test]
fn each_mounted_composer_observes_the_others_edits_and_clear() {
    let mut core = Core::new(TextEngine::default(), size(px(520.0), px(600.0)));
    core.mount_root(&Root::new::<TwoMounts>(|| ()));
    let [panel, window]: [_; 2] = core
        .commit()
        .expect("both fields mounted")
        .items
        .iter()
        .filter_map(|item| match item {
            MountItem::Input { id, .. } => Some(*id),
            _ => None,
        })
        .collect::<Vec<_>>()
        .try_into()
        .expect("two mounted fields");
    for (source, destination, draft, count) in [
        (panel, window, "dock draft", 1),
        (window, panel, "window draft", 2),
        (panel, window, "", 3),
    ] {
        core.input_changed(source, draft, count);
        assert!(core.component_event(
            source,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: draft.into(),
                count,
            }
        ));
        let batch = core
            .commit()
            .expect("the other host's controlled value changed");
        assert!(
            batch.items.iter().any(|item| matches!(
                item, MountItem::InputValue { id, text, .. } if *id == destination && text == draft
            )),
            "destination did not receive {draft:?}"
        );
    }
}

#[test]
fn a_ready_pair_replays_only_the_words_the_box_still_holds() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    state.draft.set("bye".into());
    state.told(Told::Ready("hello".into()));
    assert_eq!(
        state.replay.get_untracked(),
        None,
        "an edit cancels the held send"
    );
    state.draft.set("hello".into());
    state.told(Told::Ready("hello".into()));
    assert_eq!(state.replay.get_untracked(), Some("hello".into()));
}
/// Words edited and put back before the quiet are the words the box holds when the pair is
/// ready, so they replay once; any other words, even by a space or a letter's case, replay
/// nothing. Mutation: replay whatever the box holds.
#[test]
fn words_edited_and_put_back_before_the_quiet_replay_once_and_changed_words_replay_nothing() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    state.draft.set("over speech".into());
    for edited in ["over speech now", "", "Over speech", "over speech "] {
        state.draft.set(edited.into());
        state.told(Told::Ready("over speech".into()));
        assert_eq!(
            state.replay.get_untracked(),
            None,
            "{edited:?} isn't the sent words"
        );
    }
    state.draft.set("over speech".into());
    state.told(Told::Ready("over speech".into()));
    assert_eq!(
        state.replay.get_untracked(),
        Some("over speech".into()),
        "put back, it is the sent words again"
    );
}

#[test]
fn the_conversation_waits_for_the_page_of_what_the_box_addresses() {
    let (kumo, task) = (ThreadId(1), ThreadId(4));
    let open = Opened::Task {
        id: task,
        title: String::new(),
        group: None,
        stopped: None,
    };
    let on_task = Some(Target::Task(task));
    assert!(caught_up(on_task, &open, Some(task)));
    assert!(!caught_up(on_task, &open, Some(kumo)), "Kumo's rows");
    assert!(caught_up(Some(Target::Kumo), &open, Some(kumo)));
    assert!(
        !caught_up(Some(Target::Kumo), &open, Some(task)),
        "the task's rows"
    );
    assert!(!caught_up(Some(Target::New), &Opened::New, Some(kumo)));
    assert!(caught_up(Some(Target::New), &Opened::New, None));
    assert!(caught_up(on_task, &open, None), "offline, nothing comes");
}

#[test]
fn a_task_named_before_browse_lists_it_reads_as_a_new_one() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    let hint = state.box_state(signal(true)).hint;
    let open = |title: &str| {
        state.tasks.cards.set(Cards {
            open: Opened::Task {
                id: ThreadId(4),
                title: title.into(),
                group: None,
                stopped: None,
            },
            ..Cards::default()
        });
    };
    open("");
    let _ = state.selected(Tab::Tasks);
    assert_eq!(hint.get_untracked(), "Start a task");
    open("Clouds deck");
    assert_eq!(hint.get_untracked(), "Message Clouds deck");
    let _ = state.selected(Tab::Chat);
    assert_eq!(hint.get_untracked(), "Message Kumo");
}

#[test]
fn a_late_answer_settles_the_words_of_the_target_it_was_sent_from() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    state.tasks.cards.set(Cards {
        open: Opened::Task {
            id: ThreadId(4),
            title: "task 4".into(),
            group: None,
            stopped: None,
        },
        ..Cards::default()
    });
    state.draft.set("same words".into());
    let _ = state.selected(Tab::Tasks);
    state.draft.set("same words".into());
    state.told(Told::Answered {
        sent: "same words".into(),
        submission: typing::Submission::Sent,
        to: Target::Kumo,
    });
    assert_eq!(
        state.draft.get_untracked(),
        "same words",
        "the task's words stay"
    );
    let _ = state.selected(Tab::Chat);
    assert_eq!(
        state.draft.get_untracked(),
        "",
        "Kumo's sent words don't come back"
    );
}

/// Words typed to Kumo stay Kumo's: each target's box keeps its own, and a new task named
/// keeps the words its box held.
#[test]
fn each_target_keeps_its_own_words_and_a_named_new_task_keeps_its() {
    use crate::platform::shell::chat::tasks::{Cards, Opened};
    use kumochi_protocol::message::ThreadId;
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    let open = |open: Opened| {
        state.tasks.cards.set(Cards {
            open,
            ..Cards::default()
        });
    };
    let task = |id| Opened::Task {
        id: ThreadId(id),
        title: format!("task {id}"),
        group: None,
        stopped: None,
    };
    // Each move to another address makes the field again (its seat advances); New and the
    // task it was named as, and a pass through the overview, keep it.
    let seat = state.box_state(signal(true)).seat;
    let seat = move || seat.get_untracked();
    state.draft.set("for kumo".into());
    assert_eq!(seat(), 0);
    open(task(4));
    let _ = state.selected(Tab::Tasks);
    assert_eq!(state.draft.get_untracked(), "", "a task's box starts empty");
    assert_eq!(seat(), 1);
    state.draft.set("for the task".into());
    let _ = state.selected(Tab::Chat);
    assert_eq!(state.draft.get_untracked(), "for kumo");
    assert_eq!(seat(), 2);
    let _ = state.selected(Tab::Tasks);
    assert_eq!(state.draft.get_untracked(), "for the task");
    assert_eq!(seat(), 3);
    open(Opened::Overview);
    assert_eq!(seat(), 3, "the overview shows no field");
    open(task(5));
    assert_eq!(
        state.draft.get_untracked(),
        "",
        "another task's box is its own"
    );
    assert_eq!(seat(), 4);
    open(Opened::Overview);
    assert_eq!(seat(), 4);
    open(task(5));
    assert_eq!(seat(), 4, "back through the overview to the same task");
    open(Opened::Overview);
    open(Opened::New);
    assert_eq!(state.draft.get_untracked(), "");
    assert_eq!(seat(), 5);
    state.draft.set("more about it".into());
    open(task(9));
    assert_eq!(
        state.draft.get_untracked(),
        "",
        "a task the pump didn't name is another target"
    );
    assert_eq!(seat(), 6);
    open(Opened::Overview);
    open(Opened::New);
    assert_eq!(state.draft.get_untracked(), "more about it");
    assert_eq!(seat(), 7);
    let named = |open| {
        state.tasks.cards.set(Cards {
            open,
            named: true,
            ..Cards::default()
        });
    };
    named(task(9));
    assert_eq!(
        state.draft.get_untracked(),
        "more about it",
        "named, the same task"
    );
    assert_eq!(seat(), 7, "named, the same field");
    named(Opened::New);
    assert_eq!(
        state.draft.get_untracked(),
        "more about it",
        "refused back to New"
    );
    assert_eq!(seat(), 7, "refused back, the same field");
    let _ = state.selected(Tab::Chat);
    assert_eq!(state.draft.get_untracked(), "for kumo");
    assert_eq!(seat(), 8);
}

/// Words a refusal gives back go to the box they were typed in, even while another shows.
#[test]
fn given_back_words_wait_for_their_own_target_while_another_shows() {
    use crate::platform::shell::chat::tasks::{Cards, Opened};
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    state.tasks.cards.set(Cards {
        open: Opened::New,
        ..Cards::default()
    });
    let _ = state.selected(Tab::Tasks);
    let _ = state.selected(Tab::Chat);
    state.told(Told::Restore {
        words: "for the new task".into(),
        to: Target::New,
    });
    assert_eq!(state.draft.get_untracked(), "", "Kumo's box stays empty");
    let _ = state.selected(Tab::Tasks);
    assert_eq!(state.draft.get_untracked(), "for the new task");
    state.draft.set("typed since".into());
    let _ = state.selected(Tab::Chat);
    state.told(Told::Restore {
        words: "older words".into(),
        to: Target::New,
    });
    let _ = state.selected(Tab::Tasks);
    assert_eq!(
        state.draft.get_untracked(),
        "typed since",
        "only an empty box takes words back"
    );
}

/// A new task refused back to New gives its words to the box that shows its named task.
#[test]
fn given_back_words_for_new_fill_the_task_it_named() {
    use crate::platform::shell::chat::tasks::{Cards, Opened};
    use kumochi_protocol::message::ThreadId;
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    let named = |open| {
        state.tasks.cards.set(Cards {
            open,
            named: true,
            ..Cards::default()
        });
    };
    named(Opened::Task {
        id: ThreadId(4),
        title: String::new(),
        group: None,
        stopped: None,
    });
    let _ = state.selected(Tab::Tasks);
    state.told(Told::Restore {
        words: "start it".into(),
        to: Target::New,
    });
    assert_eq!(state.draft.get_untracked(), "start it");
    named(Opened::New);
    assert_eq!(state.draft.get_untracked(), "start it");
}
