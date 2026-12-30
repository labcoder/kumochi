use kumochi_shell_core::presence::navigation::{Row, Section};
use kumochi_shell_core::presence::wanted::{Effect, Event, Surfaces};
use nsh_core::element::{Runtime, create_root};
use std::time::Instant;

use super::*;
use crate::platform::shell::chat::attach::Seen;

#[test]
fn the_file_picker_reply_needs_retirement_and_logs_a_loss_without_the_choice() {
    use kumochi_shell_core::presenter::fixture::logged_at;

    let paths = ["private-picture.png", "private-chart.png"].map(PathBuf::from);
    let chosen = || Ok(Some(paths.to_vec()));
    assert!(matches!(file_picker_reply(true, chosen()), FilePicked::Files(p) if p == paths));
    assert!(matches!(
        file_picker_reply(true, Ok(None)),
        FilePicked::Cancelled
    ));
    assert!(matches!(
        file_picker_reply(true, Err("private".into())),
        FilePicked::Failed
    ));
    let log = logged_at(tracing::Level::WARN, || {
        assert!(matches!(
            file_picker_reply(false, chosen()),
            FilePicked::Lost
        ));
    });
    assert_eq!(log.lines().count(), 1);
    assert!(log.contains("screenshots disabled until restart"));
    assert!(!log.contains("private"));
}

#[test]
fn a_settings_section_follows_the_selected_tab_to_each_host() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    let admitted = |navigation| Header {
        navigation: signal(navigation),
        admitted: signal(true),
        row: signal(None),
        targets: None,
    };
    admitted(Navigation::default()).navigate(None, state, |n| {
        n.settings(Some(SettingsTarget::Section(Section::Privacy)))
    });
    let window = state.selected(Landing::Tab(Tab::Settings));
    assert_eq!(window.tab(), Tab::Settings);
    assert_eq!(window.section(), Section::Privacy);
    admitted(window).navigate(None, state, |n| {
        n.settings(Some(SettingsTarget::Section(Section::Connections)))
    });
    let panel = state.selected(Landing::Tab(Tab::Settings));
    assert_eq!(panel.tab(), Tab::Settings);
    assert_eq!(panel.section(), Section::Connections);
    let row = state.selected(Landing::Settings(SettingsTarget::Row(Row::ShowScreen)));
    assert_eq!(row.tab(), Tab::Settings);
    assert_eq!(
        row.section(),
        Section::Privacy,
        "the row implies its section"
    );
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
    let state = ViewState::with_chat(conversation, None);
    let [panel, window] = [(); 2].map(|()| Header {
        navigation: signal(Navigation::default()),
        admitted: signal(false),
        row: signal(None),
        targets: None,
    });
    let panel_stamp = state.claim();
    let window_stamp = signal(None::<u64>);
    let a = panel.chat_mount(
        conversation,
        state.tasks(),
        move || state.owns(panel_stamp).then_some(chat::Host::Panel(1)),
        natives.clone(),
        state.presses(),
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
            state.presses(),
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
    // Typing moves only the shared signal: the visit reads it untracked and stays.
    state.tasks().search.set("lisb".into());
    assert!(reports.is_empty(), "a keystroke restarts no visit");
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
    let state = ViewState::with_chat(conversation, None);
    let header = Header {
        navigation: signal(Navigation::default()),
        admitted: signal(false),
        row: signal(None),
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
        state.presses(),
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

#[test]
fn the_conversation_waits_for_the_page_of_what_the_box_addresses() {
    let (kumo, task) = (ThreadId(1), ThreadId(4));
    let open = Opened::Task {
        id: task,
        title: String::new(),
        group: None,
        stopped: None,
        app: None,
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

/// A row target reaches the Settings content as the row it lands on. Mutation: drop it in
/// `Header::navigate`.
#[test]
fn a_row_target_reaches_the_view_state() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    let admitted = |navigation| Header {
        navigation: signal(navigation),
        admitted: signal(true),
        row: signal(None),
        targets: None,
    };
    let header = admitted(Navigation::default());
    header.navigate(None, state, |n| {
        n.settings(Some(SettingsTarget::Row(Row::ShowScreen)))
    });
    assert_eq!(header.row.get(), Some(Row::ShowScreen));
}

/// A landing changes only where the view points: the box keeps the turn it runs.
/// Mutation: rebuild the view's state when it selects a tab.
#[test]
fn a_row_landing_leaves_the_box_alone() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    let working = Composer {
        working: true,
        ..Composer::default()
    };
    state.composer.set(working.clone());
    let _ = state.selected(Landing::Settings(SettingsTarget::Row(Row::ShowScreen)));
    assert_eq!(
        state.composer.get_untracked(),
        working,
        "the turn still runs"
    );
}

#[test]
fn a_task_named_before_browse_lists_it_reads_as_a_new_one() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    let hint = state
        .box_state(signal(true), BoxEditor::new(state.editors()))
        .hint;
    let open = |title: &str| {
        state.tasks.cards.set(Cards {
            open: Opened::Task {
                id: ThreadId(4),
                title: title.into(),
                group: None,
                stopped: None,
                app: None,
            },
            ..Cards::default()
        });
    };
    open("");
    let _ = state.selected(Landing::Tab(Tab::Tasks));
    assert_eq!(hint.get_untracked(), "Start a task");
    open("Clouds deck");
    assert_eq!(hint.get_untracked(), "Message Clouds deck");
    let _ = state.selected(Landing::Tab(Tab::Chat));
    assert_eq!(hint.get_untracked(), "Message Kumo");
}

/// Each move to another address makes the box again (its seat advances); New and the task it
/// was named as, and a pass through the overview, keep it. Custody keeps each address's words.
#[test]
fn each_address_gets_its_own_box_and_a_named_new_task_keeps_its() {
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
        app: None,
    };
    let seat = state
        .box_state(signal(true), BoxEditor::new(state.editors()))
        .seat;
    let seat = move || seat.get_untracked();
    assert_eq!(seat(), 0);
    open(task(4));
    let _ = state.selected(Landing::Tab(Tab::Tasks));
    assert_eq!(seat(), 1);
    let _ = state.selected(Landing::Tab(Tab::Chat));
    assert_eq!(seat(), 2);
    let _ = state.selected(Landing::Tab(Tab::Tasks));
    assert_eq!(seat(), 3);
    open(Opened::Overview);
    assert_eq!(seat(), 3, "the overview shows no field");
    open(task(5));
    assert_eq!(seat(), 4);
    open(Opened::Overview);
    assert_eq!(seat(), 4);
    open(task(5));
    assert_eq!(seat(), 4, "back through the overview to the same task");
    open(Opened::Overview);
    open(Opened::New);
    assert_eq!(seat(), 5);
    open(task(9));
    assert_eq!(seat(), 6, "a task the pump didn't name is another address");
    open(Opened::Overview);
    open(Opened::New);
    assert_eq!(seat(), 7);
    let named = |open| {
        state.tasks.cards.set(Cards {
            open,
            named: true,
            ..Cards::default()
        });
    };
    named(task(9));
    assert_eq!(seat(), 7, "named, the same field");
    named(Opened::New);
    assert_eq!(seat(), 7, "refused back, the same field");
    let _ = state.selected(Landing::Tab(Tab::Chat));
    assert_eq!(seat(), 8);
}

/// An accepted send's clear takes the last refusal notice with it, as an accepted send always
/// did; only a tell that says nothing leaves it. Mutation: leave the notice to the next edit.
#[test]
fn a_sent_press_clears_the_last_refusal() {
    use kumochi_shell_core::custody::{
        Custody, Facts, Field, Host, Kind, Pressed, Reader, SlotKey,
    };
    use kumochi_shell_core::presence::typing::Admission;

    use crate::platform::shell::chat::boxed::BoxTold;

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    let mut custody = Custody::default();
    let posted = Rc::new(std::cell::RefCell::new(Vec::new()));
    let field = BoxEditor::new(state.editors());
    field.connect({
        let posted = Rc::clone(&posted);
        move |input| {
            if let compose::Input::Box(input) = input {
                posted.borrow_mut().push(input);
            }
        }
    });
    let take = || posted.borrow_mut().pop().expect("the box posted");
    field.follow(Some((SlotKey::Kumo, custody.pane())));
    let BoxInput::Enter { editor, slot, pane } = take() else {
        panic!("the box enters");
    };
    let entered = custody.enter(editor, Host(0), Field::Box, slot, pane);
    state.told(Told::Box(BoxTold::Entered { editor, entered }));
    let BoxInput::Answered { id, answer } = take() else {
        panic!("the box answers its takeover");
    };
    assert_eq!(custody.answered(id, answer), None);
    assert!(field.edited("hello"));
    state.told(Told::Box(BoxTold::Kept {
        slot: Some(slot),
        text: Text::TurnBusy,
    }));
    assert_eq!(state.refusals.get_untracked(), [(slot, Text::TurnBusy)]);
    let other = (SlotKey::Task(ThreadId(4)), Text::TurnBusy);
    state.refuse(other.0, Some(other.1));
    field.press(Seen::default());
    let BoxInput::Press { source, .. } = take() else {
        panic!("the box pressed");
    };
    let facts = Facts {
        pair: Some(1),
        admission: Admission::Proceed,
        main: Some(ThreadId(1)),
        turn: 1,
        working: None,
        needs_you: &[],
        to: Reader::Unknown { local: false },
        connected: kumochi_shell_core::threads::chat::Connected::Something,
    };
    let Pressed::Send(permit) = custody.press(source, Kind::Plain, &facts) else {
        panic!("the press sends");
    };
    let write = (custody.sent(permit, 1, "hello".into()).clear).expect("the field is cleared");
    state.told(Told::Box(BoxTold::Clear {
        write,
        sent: "hello".into(),
    }));
    assert_eq!(state.refusals.get_untracked(), [other], "only its own");
    assert_eq!(field.draft.get_untracked(), "");
}

/// Why a press sent nothing shows with the draft it was about, whatever is refused or edited on
/// another, and goes everywhere once it is over. Mutations: keep one refusal; show
/// the last on any box; clear another draft's; keep a card's.
#[test]
fn a_refusal_stays_with_its_draft_until_it_is_over() {
    use kumochi_shell_core::custody::Custody;

    use crate::platform::shell::chat::boxed::BoxTold;

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let state = ViewState::new();
    let pane = Custody::default().pane();
    let on = |slot| {
        state.composer(Composer {
            slot: Some((slot, pane)),
            ..Composer::default()
        });
    };
    let refuse = |slot, text| {
        state.told(Told::Box(BoxTold::Kept {
            slot: Some(slot),
            text,
        }));
    };
    let (card, other) = (ThreadId(4), ThreadId(5));
    let (kumo, task) = (SlotKey::Kumo, SlotKey::Task(card));
    let shown = state
        .box_state(signal(true), BoxEditor::new(state.editors()))
        .refusal;
    on(kumo);
    refuse(kumo, Text::TurnOffline);
    for thread in [card, other] {
        state.told(Told::Box(BoxTold::Unsent {
            thread,
            text: Text::TurnOffline,
            reason: None,
        }));
    }
    assert_eq!(shown.get(), Some(Text::TurnOffline));
    on(task);
    assert_eq!(shown.get(), None, "the task's draft was never refused");
    refuse(task, Text::TurnBusy);
    assert_eq!(shown.get(), Some(Text::TurnBusy));
    state.edited();
    assert_eq!(shown.get(), None, "an edit takes its own");
    refuse(task, Text::TurnOffline);
    on(kumo);
    assert_eq!(shown.get(), Some(Text::TurnOffline), "back with its draft");
    assert_eq!(state.tasks.notices.with(Vec::len), 2, "each card's own");
    state.told(Told::Box(BoxTold::Over(Text::TurnOffline)));
    for slot in [kumo, task] {
        on(slot);
        assert_eq!(shown.get(), None, "{slot:?}");
    }
    assert_eq!(state.tasks.notices.get(), [], "the cards' go too");
}

/// What a box with the screen ticked shows, as its press carries it.
fn ticked() -> Seen {
    use kumochi_protocol::message::NoticeRevision;
    use kumochi_shell_core::presence::typing::ScreenCheck;

    use crate::platform::shell::chat::screen_send::ScreenShown;

    let check = ScreenCheck {
        target: 1,
        clears: 2,
        pair: 3,
        choice: 4,
        notice: NoticeRevision::FIRST,
    };
    let shown = ScreenShown {
        offer: Ok(check),
        included: Some(check),
        gone: None,
        refused: false,
    };
    Composer {
        screen: Some(shown),
        ..Composer::default()
    }
    .seen()
}

/// A press that would go to a cloud model on an open pair.
fn to_the_cloud() -> kumochi_shell_core::custody::Facts<'static> {
    use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient};
    use kumochi_shell_core::custody::{Facts, Reader};
    use kumochi_shell_core::presence::typing::Admission;

    Facts {
        pair: Some(1),
        admission: Admission::Proceed,
        main: Some(ThreadId(1)),
        turn: 1,
        working: None,
        connected: kumochi_shell_core::threads::chat::Connected::Something,
        needs_you: &[],
        to: Reader::Cloud(ScreenRecipient {
            connection: ConnectionKind::ChatGpt,
            slug: ModelSlug::new("luna").expect("a slug"),
        }),
    }
}

/// A press with the screen ticked leaves the mount stamped and aimed, by the counter and the
/// pointer read the mount was given, whether it is the first press or the one under the line
/// that says whose the words were. Mutations: route a press as the box posted it; aim only a
/// first press.
#[test]
fn the_mount_aims_a_ticked_press_and_a_ticked_press_under_the_line() {
    use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, ReleasePointer};
    use kumochi_shell_core::custody::{Custody, Field, Host, Kind, Pressed, Reader, SlotKey};

    use crate::platform::shell::chat::boxed::BoxTold;

    const AT: PhysicalPoint = PhysicalPoint([7, 9]);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let state = ViewState::with_chat(Conversation::new(chat::Chat::default()), None);
    let header = Header {
        navigation: signal(Navigation::default()),
        admitted: signal(true),
        row: signal(None),
        targets: None,
    };
    let stamp = state.claim();
    let (_content, editor) = create_root(|| {
        let mount = header.chat_mount(
            state.chat.expect("a chat"),
            state.tasks(),
            move || state.owns(stamp).then_some(chat::Host::Panel(1)),
            natives,
            state.presses(),
        );
        let editor = BoxEditor::new(state.editors());
        editor.connect(ChatMount::composing(
            Some(&mount),
            state.editors(),
            Some(|| 41),
            || Some((ReleasePointer(AT), DisplayId::new(3))),
        ));
        editor
    });
    // Words that were for the model on this computer, so the first press shows the line.
    let mut custody = Custody::default();
    let parked = custody.spoken_home(SlotKey::Kumo, "mine".into(), &Reader::Local);
    assert_eq!(parked, None);
    editor.follow(Some((SlotKey::Kumo, custody.pane())));
    let mut pressed = Vec::new();
    let settle = |custody: &mut Custody, pressed: &mut Vec<BoxInput>| {
        while let Ok(event) = reports.try_recv() {
            let NativeEvent::Compose(_, compose::Input::Box(input)) = event else {
                continue;
            };
            let write = match input {
                BoxInput::Enter { editor, slot, pane } => {
                    let entered = custody.enter(editor, Host(0), Field::Box, slot, pane);
                    let told = BoxTold::Entered { editor, entered };
                    assert_eq!(state.editors().told(told), None);
                    None
                }
                BoxInput::Answered { id, answer } => custody.answered(id, answer),
                input => {
                    pressed.push(input);
                    None
                }
            };
            if let Some(write) = write {
                assert_eq!(state.editors().told(BoxTold::Write(write)), None);
            }
        }
    };
    settle(&mut custody, &mut pressed);
    assert_eq!(editor.draft.get_untracked(), "mine");

    let ticked = ticked();
    let aimed = Some((41, ReleasePointer(AT), DisplayId::new(3)));
    assert_eq!(ticked.aim_for_tests(), None, "the box reads nothing itself");
    editor.press(ticked);
    settle(&mut custody, &mut pressed);
    let Some(BoxInput::Press { source, seen, .. }) = pressed.pop() else {
        panic!("the box pressed");
    };
    assert_eq!(seen.aim_for_tests(), aimed, "a first press");
    let Pressed::Reminded(line) = custody.press(source, Kind::Plain, &to_the_cloud()) else {
        panic!("local words wait under the line");
    };
    let told = BoxTold::Remind {
        editor: source.editor,
        line,
        model: "Luna".into(),
    };
    assert_eq!(state.editors().told(told), None);
    editor.press(ticked);
    settle(&mut custody, &mut pressed);
    let Some(BoxInput::PressAgain { seen, .. }) = pressed.pop() else {
        panic!("the box pressed under the line");
    };
    assert_eq!(seen.aim_for_tests(), aimed, "a press under the line");
}

/// The box's route outlives the host content it was made under: an entry made while no visit
/// shows is answered as stale, the box enters again once the visit begins, and its leave and late
/// words after the content went still reach the pump with that visit. Mutation: keep the last
/// visit in the content's own state, drop an entry with no visit unanswered, or route late words
/// only while a visit shows.
#[test]
fn the_boxs_route_answers_every_entry_and_outlives_its_content() {
    use kumochi_shell_core::custody::{Custody, Entered, Field, Host, SlotKey};

    use crate::platform::box_editor::Phase;

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let state = ViewState::with_chat(Conversation::new(chat::Chat::default()), None);
    let header = Header {
        navigation: signal(Navigation::default()),
        admitted: signal(false),
        row: signal(None),
        targets: None,
    };
    let stamp = state.claim();
    let (content, editor) = create_root(|| {
        let mount = header.chat_mount(
            state.chat.expect("a chat"),
            state.tasks(),
            move || state.owns(stamp).then_some(chat::Host::Panel(1)),
            natives,
            state.presses(),
        );
        let editor = BoxEditor::new(state.editors());
        editor.connect(ChatMount::composing(
            Some(&mount),
            state.editors(),
            None,
            || None,
        ));
        editor
    });
    let pane = Custody::default().pane();
    editor.follow(Some((SlotKey::Kumo, pane)));
    assert!(reports.is_empty(), "no visit, nothing posted");
    assert_eq!(
        editor.phase.get_untracked(),
        Phase::Gone,
        "the entry was answered"
    );
    header.admitted.set(true);
    let Ok(NativeEvent::Chat(visit, chat::Input::Enter)) = reports.try_recv() else {
        panic!("the admitted host entered Chat");
    };
    editor.follow(Some((SlotKey::Kumo, pane)));
    let Ok(NativeEvent::Compose(asked, compose::Input::Box(BoxInput::Enter { editor: id, .. }))) =
        reports.try_recv()
    else {
        panic!("the box asked again");
    };
    assert!(asked == visit, "the entry goes with the visit");
    let mut custody = Custody::default();
    let entered = custody.enter(id, Host(0), Field::Box, SlotKey::Kumo, pane);
    assert!(matches!(entered, Entered::Took { .. }));
    assert_eq!(
        state.editors().told(chat::boxed::BoxTold::Entered {
            editor: id,
            entered
        }),
        None
    );
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Compose(
            _,
            compose::Input::Box(BoxInput::Answered { .. })
        ))
    ));
    content.dispose();
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Chat(left, chat::Input::Leave)) if left == visit
    ));
    editor.leave();
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Compose(left, compose::Input::Box(BoxInput::Leave { .. }))) if left == visit
    ));
    assert!(!editor.edited("late"));
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Compose(late, compose::Input::Box(BoxInput::Late { .. }))) if late == visit
    ));
    editor.unmount();
    assert!(reports.is_empty(), "a box that left leaves once");
}

/// A card's reply field routes as the box does, over the Tasks visit: an entry made while no
/// visit shows is answered as stale, the field enters again with the visit, and its write answer
/// and its leave after the host's content went still reach the pump with that visit. Mutation:
/// route a card's events with the overview's other asks.
#[test]
fn a_cards_route_answers_every_entry_and_outlives_its_content() {
    use kumochi_protocol::message::ThreadId;
    use kumochi_shell_core::custody::{Custody, Entered, Field, Host, Shown, SlotKey};

    use crate::platform::box_editor::Phase;

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let state = ViewState::with_chat(Conversation::new(chat::Chat::default()), None);
    let header = Header {
        navigation: signal(state.selected(Landing::Tab(Tab::Tasks))),
        admitted: signal(false),
        row: signal(None),
        targets: None,
    };
    let stamp = state.claim();
    let (content, editor) = create_root(|| {
        let mount = header.chat_mount(
            state.chat.expect("a chat"),
            state.tasks(),
            move || state.owns(stamp).then_some(chat::Host::Panel(1)),
            natives,
            state.presses(),
        );
        let editor = BoxEditor::card(state.editors());
        let reply = ChatMount::replying(Some(&mount), state.editors());
        editor.connect(move |input| {
            if let compose::Input::Box(input) = input {
                reply((ThreadId(3), input));
            }
        });
        editor
    });
    let mut custody = Custody::default();
    let _ = custody.intent(Shown::Overview);
    let (slot, pane) = (SlotKey::Task(ThreadId(3)), custody.pane());
    editor.follow(Some((slot, pane)));
    assert!(reports.is_empty(), "no visit, nothing posted");
    assert_eq!(
        editor.phase.get_untracked(),
        Phase::Gone,
        "the entry was answered"
    );
    header.admitted.set(true);
    let Ok(NativeEvent::Tasks(visit, chat::TasksInput::Enter(_))) = reports.try_recv() else {
        panic!("the admitted host entered Tasks");
    };
    editor.follow(Some((slot, pane)));
    let Ok(NativeEvent::Tasks(
        asked,
        chat::TasksInput::Card(ThreadId(3), BoxInput::Enter { editor: id, .. }),
    )) = reports.try_recv()
    else {
        panic!("the card asked again");
    };
    assert!(asked == visit, "the entry goes with the visit");
    let entered = custody.enter(id, Host(0), Field::Card, slot, pane);
    assert!(matches!(entered, Entered::Took { .. }));
    assert_eq!(
        state.editors().told(chat::boxed::BoxTold::Entered {
            editor: id,
            entered
        }),
        None
    );
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Tasks(
            _,
            chat::TasksInput::Card(ThreadId(3), BoxInput::Answered { .. })
        ))
    ));
    content.dispose();
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Tasks(left, chat::TasksInput::Leave)) if left == visit
    ));
    editor.unmount();
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Tasks(left, chat::TasksInput::Card(ThreadId(3), BoxInput::Leave { .. })))
            if left == visit
    ));
}

/// A reused panel can take focus before its host is admitted: the button's look has no visit to
/// go with and is dropped, and the visit that follows mounts nothing and moves no focus. So the
/// pump reads Screen Recording as that visit starts to show the button, once, without asking.
/// Mutation: read only when the button asks for a look.
#[test]
fn a_visit_that_starts_after_its_panel_took_focus_reads_screen_recording_once() {
    use kumochi_shell_core::grants::{self, Grant};

    use crate::platform::shell::Shell;

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let (mut shell, _kept) = Shell::screen_unvisited();
    let state = ViewState::with_chat(Conversation::new(chat::Chat::default()), None);
    let header = Header {
        navigation: signal(Navigation::default()),
        admitted: signal(false),
        row: signal(None),
        targets: None,
    };
    let stamp = state.claim();
    let (_content, mount) = create_root(|| {
        header.chat_mount(
            state.chat.expect("a chat"),
            state.tasks(),
            move || state.owns(stamp).then_some(chat::Host::Panel(1)),
            natives,
            state.presses(),
        )
    });
    let post = ChatMount::composing(Some(&mount), state.editors(), None, || None);
    post(compose::Input::Looked);
    assert!(reports.is_empty(), "no visit, so the look goes nowhere");

    header.admitted.set(true);
    let entered = reports.try_recv().expect("the admitted host entered Chat");
    assert!(matches!(entered, NativeEvent::Chat(_, chat::Input::Enter)));
    assert!(reports.is_empty(), "the visit asks for no look of its own");
    assert!(shell.native(entered, Instant::now()).is_none());
    assert!(matches!(
        shell.settled_grant_asks()[..],
        [grants::Effect::Read(Grant::Screen, _)]
    ));
}

/// H1: the box's Stop resolves its route first. With no visit to go with it does nothing: its
/// hold keeps its input and nothing is posted. Control: once a visit shows, the same press revokes
/// the hold's input and is posted with that visit. Mutation: revoke before the route is resolved.
#[test]
fn a_stop_with_no_visit_revokes_nothing_and_posts_nothing() {
    use kumochi_protocol::message::GestureId;
    use kumochi_shell_core::link::LinkHandle;

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let (link, _data) = LinkHandle::recording();
    let held = GestureId(1);
    assert!(link.microphone_gate().arm(held).is_ok(), "recognized");
    link.track_input(held);
    let chat = Conversation::new(chat::Chat::default());
    let state = ViewState::with_chat(chat, Some(link.input_fence()));
    let header = Header {
        navigation: signal(Navigation::default()),
        admitted: signal(false),
        row: signal(None),
        targets: None,
    };
    let stamp = state.claim();
    let (_content, mount) = create_root(|| {
        header.chat_mount(
            state.chat.expect("a chat"),
            state.tasks(),
            move || state.owns(stamp).then_some(chat::Host::Panel(1)),
            natives,
            state.presses(),
        )
    });
    let post = ChatMount::composing(Some(&mount), state.editors(), None, || None);
    let stop = compose::StopFor {
        pair: 1,
        hold: Some(held),
        run: None,
        newest: 0,
        waiting: None,
        drain: None,
        cover: None,
        drawing: None,
        spares: None,
    };
    post(compose::Input::Stop(stop));
    assert!(link.input_is(held), "the hold keeps its input");
    assert!(reports.is_empty(), "nothing is posted");

    header.admitted.set(true);
    let Ok(NativeEvent::Chat(visit, chat::Input::Enter)) = reports.try_recv() else {
        panic!("the admitted host entered Chat");
    };
    post(compose::Input::Stop(stop));
    assert!(!link.input_is(held), "the press revokes its hold's input");
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Compose(asked, compose::Input::Stop(posted))) if asked == visit && posted == stop
    ));
}

/// The header with a status, in the pop-out when `WINDOW`, else in the panel.
struct Worded<const WINDOW: bool, const FAILED: bool = false>;

const STATUS: &str = "Waiting for your answer";

impl<const WINDOW: bool, const FAILED: bool> nsh_core::element::Component
    for Worded<WINDOW, FAILED>
{
    type Props = ();
    type Event = nsh_core::element::NoEvent;

    fn view((): (), _: nsh_core::element::Scope<Self::Event>) -> impl IntoElement {
        let host = if WINDOW {
            HostKind::Window
        } else {
            HostKind::Panel
        };
        let header = Header {
            navigation: signal(Navigation::default()),
            admitted: signal(true),
            row: signal(None),
            targets: None,
        };
        let end = HeaderEnd::mounted();
        let end = if WINDOW { end.in_words() } else { end };
        typing_view::header(
            header.navigation,
            header.admitted,
            std::array::from_fn(|_| nsh_core::element::element_ref()),
            || {
                let label = if FAILED {
                    catalog().get(Mood::Failed.word())
                } else {
                    STATUS.into()
                };
                Some((label, None))
            },
            (|| false, || 0),
            |_, _| {},
            host_controls(host, header, ViewState::new(), |_| {}, None, (None, end)),
        )
    }
}

#[test]
fn a_failure_fits_a_full_height_dock() {
    use nsh_core::{Core, MountItem, Points, Size as Extent, TextEngine as _};
    let engine = crate::platform::TextEngine::default();
    for (width, scale) in [(520.0, 1.75), (606.0, 1.75), (520.0, 2.0), (683.0, 2.25)] {
        let extent = Extent::new(Points(width), Points(600.0 * scale));
        let mut core = Core::new(crate::platform::TextEngine::default(), extent);
        core.set_tokens(crate::ui::theme::tokens().unwrap());
        core.set_font_scale(scale);
        core.set_environment(nsh_core::element::Environment {
            window: extent,
            font_scale: scale,
            window_state: Some(nsh_core::desktop::WindowState::new(
                nsh_core::Bounds::new(nsh_core::Point::default(), extent),
                nsh_core::desktop::WindowPlacement::default(),
            )),
            ..Default::default()
        });
        core.mount_root(&nsh_core::element::Root::new::<Worded<false, true>>(|| ()));
        let items = core.commit().unwrap().items;
        let (id, text) = items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == "Something failed" => {
                    Some((*id, text))
                }
                _ => None,
            })
            .unwrap();
        let need = engine.measure(&engine.prepare(text), None).width.0;
        let have = core.measure(id).unwrap().frame.size.width.0;
        assert!(have + 0.5 >= need, "{width} at {scale}×: {have} of {need}");
    }
}

/// [`Worded`] with the Tasks count showing, laid out right to left when `RTL`.
struct Sized<const WINDOW: bool, const RTL: bool>;

impl<const WINDOW: bool, const RTL: bool> nsh_core::element::Component for Sized<WINDOW, RTL> {
    type Props = ();
    type Event = nsh_core::element::NoEvent;

    fn view((): (), _: nsh_core::element::Scope<Self::Event>) -> impl IntoElement {
        use nsh_core::element::{LayoutDirection, Styled};
        let host = if WINDOW {
            HostKind::Window
        } else {
            HostKind::Panel
        };
        let header = Header {
            navigation: signal(Navigation::default()),
            admitted: signal(true),
            row: signal(None),
            targets: None,
        };
        let end = HeaderEnd::mounted();
        let end = if WINDOW { end.in_words() } else { end };
        view()
            .size_full()
            .flex_col()
            .direction(if RTL {
                LayoutDirection::Rtl
            } else {
                LayoutDirection::Ltr
            })
            .child(typing_view::header(
                header.navigation,
                header.admitted,
                std::array::from_fn(|_| nsh_core::element::element_ref()),
                || Some((STATUS.into(), None)),
                (|| true, || 12),
                |_, _| {},
                host_controls(host, header, ViewState::new(), |_| {}, None, (None, end)),
            ))
    }
}

fn parent(items: &[nsh_core::MountItem], node: nsh_core::NodeId) -> Option<nsh_core::NodeId> {
    items.iter().find_map(|item| match item {
        nsh_core::MountItem::Insert { parent, child, .. } if *child == node => Some(*parent),
        _ => None,
    })
}

/// Where `node` sits in the root, left and right: its frame moved by every parent's origin. Only
/// the root, which has no parent, may be without a frame.
fn placed(items: &[nsh_core::MountItem], node: nsh_core::NodeId) -> (f32, f32) {
    let frame = |id| {
        items.iter().rev().find_map(|item| match item {
            nsh_core::MountItem::Frame { id: laid, frame } if *laid == id => Some(*frame),
            _ => None,
        })
    };
    let own = frame(node).unwrap_or_else(|| panic!("{node:?} was laid out"));
    let (mut left, mut id) = (own.origin.x.0, node);
    while let Some(outer) = parent(items, id) {
        match frame(outer) {
            Some(laid) => left += laid.origin.x.0,
            None => assert!(
                parent(items, outer).is_none(),
                "{outer:?}, a parent of {node:?}, was laid out"
            ),
        }
        id = outer;
    }
    (left, left + own.size.width.0)
}

/// The host's button: the icon a screen reader calls `name`, or the button with those words on it.
fn host_button(items: &[nsh_core::MountItem], name: &str) -> nsh_core::NodeId {
    use nsh_core::MountItem;
    let icon = items.iter().find_map(|item| match item {
        MountItem::ViewProps { id, props }
            if props.accessibility.label.as_deref() == Some(name) =>
        {
            Some(*id)
        }
        _ => None,
    });
    let worded = || {
        let label = items.iter().find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == name => Some(*id),
            _ => None,
        });
        parent(items, label?)
    };
    icon.or_else(worded)
        .unwrap_or_else(|| panic!("no button is {name:?}"))
}

/// OSC-1775: a long status gives way, cut to one line but still showing, and never pushes the
/// host's button past the panel's edge, in the panel and in the pop-out at the panel's width.
/// Mutations: let the status keep its width, wrap or vanish, or let the host's controls shrink
/// below the button.
#[test]
fn a_long_status_is_cut_to_one_line_and_the_host_button_stays_inside() {
    use nsh_core::{Core, MountItem, Points, Size as Extent};
    let tokens = crate::ui::theme::tokens().expect("the product theme");
    let width = tokens
        .number(crate::ui::theme::Size::PanelWidth.token())
        .expect("the panel's width");
    for (window, label) in [(false, "Open as window"), (true, "Back to the dock")] {
        let mut core = Core::new(
            crate::platform::TextEngine::default(),
            Extent::new(Points(width), Points(60.0)),
        );
        core.set_tokens(tokens.clone());
        core.mount_root(&if window {
            nsh_core::element::Root::new::<Worded<true>>(|| ())
        } else {
            nsh_core::element::Root::new::<Worded<false>>(|| ())
        });
        let items = core.commit().expect("the header").items;
        let text_of = |words: &str| {
            items
                .iter()
                .find_map(|item| match item {
                    MountItem::Text { id, text, .. } if text.text == words => {
                        Some((*id, text.max_lines, text.ellipsize))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no text reads {words:?}"))
        };
        let (status, lines, cut) = text_of(STATUS);
        let (status_left, status_right) = placed(&items, status);
        let (button_left, button_right) = placed(&items, host_button(&items, label));
        assert!(
            button_right <= width,
            "{label}: the button ends at {button_right} of {width}"
        );
        assert!(
            status_right <= button_left,
            "{label}: the status ends at {status_right}, the button starts at {button_left}"
        );
        assert!(
            status_right - status_left >= 20.0,
            "{label}: the status keeps {} points",
            status_right - status_left
        );
        assert_eq!((lines, cut), (1, nsh_core::EllipsizeMode::Tail), "{label}");
    }
}

/// Sets the text size as a platform does: for measuring, and for what the views read.
fn at_text_size(core: &mut nsh_core::Core<crate::platform::TextEngine>, width: f32, scale: f32) {
    use nsh_core::{Points, Size as Extent};
    core.set_font_scale(scale);
    core.set_environment(nsh_core::element::Environment {
        window: Extent::new(Points(width), Points(600.0)),
        font_scale: scale,
        ..Default::default()
    });
}

/// The header's frame and those of everything in it: Kumo's place, the three tabs, the status and
/// the host's button, as laid out at text size `scale`.
fn header_frames(
    (window, rtl): (bool, bool),
    scale: f32,
) -> (
    nsh_core::Bounds<nsh_core::Points>,
    Vec<(String, nsh_core::Bounds<nsh_core::Points>)>,
) {
    use nsh_core::{Core, MountItem, Points, Size as Extent};
    let tokens = crate::ui::theme::tokens().expect("the product theme");
    let width = tokens
        .number(crate::ui::theme::Size::PanelWidth.token())
        .expect("the panel's width");
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        Extent::new(Points(width), Points(600.0)),
    );
    core.set_tokens(tokens);
    at_text_size(&mut core, width, scale);
    if window {
        // The pop-out at its smallest, which keeps its button's words.
        let extent = Extent::new(Points(width), Points(480.0));
        let bounds = nsh_core::Bounds::new(nsh_core::Point::default(), extent);
        core.set_environment(nsh_core::element::Environment {
            window: extent,
            font_scale: scale,
            window_state: Some(nsh_core::desktop::WindowState::new(
                bounds,
                nsh_core::desktop::WindowPlacement::default(),
            )),
            ..Default::default()
        });
    }
    core.mount_root(&match (window, rtl) {
        (false, false) => nsh_core::element::Root::new::<Sized<false, false>>(|| ()),
        (false, true) => nsh_core::element::Root::new::<Sized<false, true>>(|| ()),
        (true, false) => nsh_core::element::Root::new::<Sized<true, false>>(|| ()),
        (true, true) => nsh_core::element::Root::new::<Sized<true, true>>(|| ()),
    });
    let items = core.commit().expect("the header").items;
    let frame = |node| {
        let (left, right) = placed(&items, node);
        let (mut top, mut id, mut height) = (0.0, Some(node), None);
        while let Some(at) = id {
            if let Some(laid) = items.iter().rev().find_map(|item| match item {
                MountItem::Frame { id, frame } if *id == at => Some(*frame),
                _ => None,
            }) {
                top += laid.origin.y.0;
                height.get_or_insert(laid.size.height);
            }
            id = parent(&items, at);
        }
        nsh_core::Bounds::new(
            nsh_core::Point::new(Points(left), Points(top)),
            Extent::new(Points(right - left), height.expect("laid out")),
        )
    };
    let text_node = |words: &str| {
        items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == words => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no text reads {words:?}"))
    };
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let strings = crate::words::catalog();
    let label = strings.get(if window {
        Text::BackToDock
    } else {
        Text::OpenAsWindow
    });
    let button = host_button(&items, &label);
    // The label's row, then the tab around it.
    let tab = |word| {
        let row = parent(&items, text_node(&strings.get(word))).expect("the tab's row");
        parent(&items, row).expect("the tab")
    };
    let list = parent(&items, tab(Text::PanelChat)).expect("the tab list");
    let lead = parent(&items, list).expect("Kumo's place and the tabs");
    let header = parent(&items, lead).expect("the header");
    let mut parts = vec![(String::from(&*label), frame(button))];
    for word in [Text::PanelChat, Text::Threads, Text::Settings] {
        parts.push((String::from(&*strings.get(word)), frame(tab(word))));
    }
    parts.push((STATUS.into(), frame(text_node(STATUS))));
    (frame(header), parts)
}

/// OSC-593: at every text size the header keeps its tabs, status and host button inside the panel
/// and clear of each other; the status gives way before anything wraps, and never a button.
#[test]
fn the_header_keeps_every_control_inside_at_every_text_size() {
    let mut wrong = Vec::new();
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25] {
        for (window, rtl) in [(false, false), (false, true), (true, false), (true, true)] {
            let (header, parts) = header_frames((window, rtl), scale);
            let at = format!("{scale}× window={window} rtl={rtl}");
            for (i, (name, part)) in parts.iter().enumerate() {
                // Only the status may be cut away.
                if (part.size.width.0 < 20.0 && name != STATUS)
                    || part.left() < header.left()
                    || part.right() > header.right()
                    || part.top() < header.top()
                    || part.bottom() > header.bottom()
                {
                    wrong.push(format!("{at}: {name} {part:?} outside {header:?}"));
                }
                for (other, next) in &parts[i + 1..] {
                    if part.left() < next.right()
                        && next.left() < part.right()
                        && part.top() < next.bottom()
                        && next.top() < part.bottom()
                    {
                        wrong.push(format!("{at}: {name} overlaps {other}"));
                    }
                }
            }
            if scale < 1.25 && (header.size.height.0 - 60.0).abs() > 0.5 {
                wrong.push(format!("{at}: one row became {header:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_header_keeps_every_control_inside_at_every_text_size_in_spanish() {
    crate::words::in_spanish(the_header_keeps_every_control_inside_at_every_text_size);
}

thread_local! {
    /// The task counts the next [`Counted`] header is sent.
    static COUNTS: std::cell::RefCell<Option<async_channel::Receiver<u32>>> =
        const { std::cell::RefCell::new(None) };
}

/// A host's header, the pop-out's when `WINDOW`, with a task count a test can change while it
/// stays mounted.
struct Counted<const WINDOW: bool>;

impl<const WINDOW: bool> nsh_core::element::Component for Counted<WINDOW> {
    type Props = ();
    type Event = nsh_core::element::NoEvent;

    fn view((): (), _: nsh_core::element::Scope<Self::Event>) -> impl IntoElement {
        let count = signal(0);
        let counts = COUNTS.take().expect("the test's counts");
        nsh_core::element::spawn(async move {
            while let Ok(next) = counts.recv().await {
                count.set(next);
            }
        });
        let header = Header {
            navigation: signal(Navigation::default()),
            admitted: signal(true),
            row: signal(None),
            targets: None,
        };
        let end = HeaderEnd::mounted();
        let end = if WINDOW { end.in_words() } else { end };
        view().size_full().flex_col().child(typing_view::header(
            header.navigation,
            header.admitted,
            std::array::from_fn(|_| nsh_core::element::element_ref()),
            || Some((STATUS.into(), None)),
            (|| false, move || count.get()),
            |_, _| {},
            host_controls(
                if WINDOW {
                    HostKind::Window
                } else {
                    HostKind::Panel
                },
                header,
                ViewState::new(),
                |_| {},
                None,
                (None, end),
            ),
        ))
    }
}

/// A task that starts or stops needing you never moves the host's button or resizes the header,
/// at any width around where the button wraps. Mutation: give the count its place only while it
/// shows.
#[test]
fn the_task_count_never_moves_the_host_button_to_another_row() {
    use nsh_core::{Core, MountItem, Points, Size as Extent};
    for scale in [1.0, 1.25, 1.5, 2.25] {
        let (mut one_row, mut two_rows) = (false, false);
        // Large text also sweeps below the pop-out's smallest width, to reach the wrap point with
        // either text engine.
        let narrowest = if scale > 1.0 { 360_u16 } else { 520 };
        for width in (narrowest..=920).step_by(2) {
            let (send, counts) = async_channel::unbounded();
            COUNTS.set(Some(counts));
            let mut core = Core::new(
                crate::platform::TextEngine::default(),
                Extent::new(Points(f32::from(width)), Points(600.0)),
            );
            core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
            at_text_size(&mut core, f32::from(width), scale);
            core.mount_root(&nsh_core::element::Root::new::<Counted<true>>(|| ()));
            let mut items = core.commit().expect("the header").items;
            let label = items
                .iter()
                .find_map(|item| match item {
                    MountItem::Text { id, text, .. } if text.text == "Back to the dock" => {
                        Some(*id)
                    }
                    _ => None,
                })
                .expect("the host's label");
            let button = parent(&items, label).expect("the label's button");
            // The button, then the wrapper, the word's and button's item and the header.
            let lane = parent(&items, parent(&items, button).expect("the wrapper"))
                .expect("the button's item");
            let header = parent(&items, lane).expect("the header");
            let mut seen = Vec::new();
            for count in [0, 1, 12, 100, 0] {
                send.try_send(count).expect("the header listens");
                core.run_component_tasks();
                // A count that changes nothing has nothing to commit.
                items.extend(core.commit().into_iter().flat_map(|mounted| mounted.items));
                if count > 0 {
                    let digits = if count < 100 {
                        count.to_string()
                    } else {
                        "99+".into()
                    };
                    assert!(
                        items.iter().any(|item| matches!(
                            item,
                            MountItem::Text { text, .. } if text.text == digits
                        )),
                        "the count {digits} shows"
                    );
                }
                let frame = |node| {
                    items
                        .iter()
                        .rev()
                        .find_map(|item| match item {
                            MountItem::Frame { id, frame } if *id == node => Some(*frame),
                            _ => None,
                        })
                        .expect("laid out")
                };
                seen.push((
                    frame(header).size.height,
                    frame(lane).origin.y,
                    placed(&items, button),
                ));
            }
            assert!(
                seen.windows(2).all(|pair| pair[0] == pair[1]),
                "{scale}× at {width}: {seen:?}"
            );
            let height = seen[0].0.0;
            one_row |= (height - 60.0).abs() < 0.5;
            two_rows |= height > 60.5;
            if scale < 1.25 {
                assert!((height - 60.0).abs() < 0.5, "{width}: {height}");
            }
        }
        assert!(one_row, "{scale}×: the widths reach one row");
        assert_eq!(
            two_rows,
            scale > 1.0,
            "{scale}×: the widths cross the wrap point"
        );
    }
}

/// The rows of a docked header at `width` and text size `scale`, after each of `counts`: how many
/// rows its two items make, its height, and the host button's left and right.
fn docked_rows(width: f32, scale: f32, counts: &[u32]) -> Vec<(usize, f32, (f32, f32))> {
    use nsh_core::{Core, MountItem, Points, Size as Extent};
    let (send, counts_in) = async_channel::unbounded();
    COUNTS.set(Some(counts_in));
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        Extent::new(Points(width), Points(600.0)),
    );
    core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
    at_text_size(&mut core, width, scale);
    core.mount_root(&nsh_core::element::Root::new::<Counted<false>>(|| ()));
    let mut items = core.commit().expect("the header").items;
    let button = host_button(&items, "Open as window");
    // The icon's place, then the wrapper, the word's and button's item and the header.
    let [_, _, end, header] = {
        let mut up = button;
        std::array::from_fn(|_| {
            up = parent(&items, up).expect("the button is in the header");
            up
        })
    };
    let lead = items
        .iter()
        .find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *parent == header && *child != end => {
                Some(*child)
            }
            _ => None,
        })
        .expect("Kumo's place and the tabs");
    counts
        .iter()
        .map(|&count| {
            send.try_send(count).expect("the header listens");
            core.run_component_tasks();
            items.extend(core.commit().into_iter().flat_map(|mounted| mounted.items));
            let frame = |node| {
                items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::Frame { id, frame } if *id == node => Some(*frame),
                        _ => None,
                    })
                    .expect("laid out")
            };
            let below = frame(end).origin.y >= frame(lead).origin.y + frame(lead).size.height;
            (
                1 + usize::from(below),
                frame(header).size.height.0,
                placed(&items, button),
            )
        })
        .collect()
}

/// Above default text a count that comes or goes moves no tab, and without one the word sits in the
/// middle of its tab, as at default text. Mutations: keep the count's empty place after the word;
/// give it none.
#[test]
fn a_tab_s_word_sits_in_its_middle_and_a_count_moves_no_tab() {
    use nsh_core::{Core, MountItem, Points, Size as Extent};
    for scale in [1.0, 1.25, 1.5, 2.25] {
        let (send, counts) = async_channel::unbounded();
        COUNTS.set(Some(counts));
        let mut core = Core::new(
            crate::platform::TextEngine::default(),
            Extent::new(Points(1000.0), Points(600.0)),
        );
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        at_text_size(&mut core, 1000.0, scale);
        core.mount_root(&nsh_core::element::Root::new::<Counted<false>>(|| ()));
        let mut items = core.commit().expect("the header").items;
        let mut seen = Vec::new();
        for count in [0, 1, 100, 0] {
            send.try_send(count).expect("the header listens");
            core.run_component_tasks();
            items.extend(core.commit().into_iter().flat_map(|mounted| mounted.items));
            let tabs = ["Chat", "Tasks", "Settings"].map(|word| {
                let word = items.iter().find_map(|item| match item {
                    MountItem::Text { id, text, .. } if text.text == word => Some(*id),
                    _ => None,
                });
                let word = word.expect("the tab's word");
                let face = parent(&items, word).expect("its face");
                let [(left, right), (from, to)] = [word, face].map(|id| placed(&items, id));
                if count == 0 {
                    let off = (left - from) - (to - right);
                    assert!(off.abs() <= 1.0, "{scale}×: {off} off the middle");
                }
                (from, to)
            });
            seen.push(tabs);
        }
        if scale > 1.0 {
            let moved = seen.iter().flatten().zip(seen.iter().skip(1).flatten());
            for ((from, to), (next_from, next_to)) in moved {
                let by = (from - next_from).abs().max((to - next_to).abs());
                assert!(by <= 0.5, "{scale}×: a tab moved by {by}");
            }
        }
    }
}

/// The count's circle grows with its digits, so they have the room around them they have at default
/// text: one digit in a circle, the widest count inside the place kept for it, and no taller tab.
/// Mutations: keep the circle's height, least width or radius as at default text; or the sides of
/// the widest count, which then takes two lines.
#[test]
fn a_count_s_circle_grows_with_its_digits_inside_its_tab() {
    use nsh_core::{Core, MountItem, Points, Size as Extent};
    for scale in [2.25, 2.0, 1.5, 1.25, 1.0] {
        let (send, counts) = async_channel::unbounded();
        COUNTS.set(Some(counts));
        let mut core = Core::new(
            crate::platform::TextEngine::default(),
            Extent::new(Points(1000.0), Points(600.0)),
        );
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        at_text_size(&mut core, 1000.0, scale);
        core.mount_root(&nsh_core::element::Root::new::<Counted<false>>(|| ()));
        let mut items = core.commit().expect("the header").items;
        let mut tab_height = None;
        for (count, shown) in [(0, None), (1, Some("1")), (100, Some("99+"))] {
            send.try_send(count).expect("the header listens");
            core.run_component_tasks();
            items.extend(core.commit().into_iter().flat_map(|mounted| mounted.items));
            let words = |said: &str| {
                items.iter().rev().find_map(|item| match item {
                    MountItem::Text { id, text, .. } if text.text == said => Some(*id),
                    _ => None,
                })
            };
            let size = |id| core.measure(id).expect("laid out").frame.size;
            let tab = parent(&items, words("Tasks").expect("the tab's word")).expect("its face");
            let height = size(tab).height.0;
            assert_eq!(
                *tab_height.get_or_insert(height),
                height,
                "{scale}×, {count}"
            );
            let Some(shown) = shown else { continue };
            let digits = words(shown).expect("the count");
            let circle = parent(&items, digits).expect("its circle");
            let place = parent(&items, circle).expect("its place");
            let [digits, place] = [digits, place].map(size);
            let [width, tall] = [size(circle).width.0, size(circle).height.0];
            assert!((tall - 18.0 * scale).abs() <= 0.5, "{scale}×: {tall} tall");
            assert!(digits.height.0 < tall, "{scale}×: {digits:?} in {tall}");
            let sides = if count > 1 && scale > 1.0 { 6.0 } else { 10.0 };
            assert!(
                digits.width.0 + sides <= width + 1.0,
                "{scale}×: {digits:?} in {width}"
            );
            assert!(
                width <= place.width.0 + 0.5,
                "{scale}×: {width} in {place:?}"
            );
            if count == 1 {
                assert!((width - tall).abs() <= 0.5, "{scale}×: {width} by {tall}");
            }
            let radius = items.iter().rev().find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == circle => Some(style.border_radius),
                _ => None,
            });
            let radius = radius.expect("the circle's style").0;
            assert!(
                (radius - 9.0 * scale).abs() <= 0.01,
                "{scale}×: {radius} round"
            );
        }
    }
}

/// A portrait dock at default text: a first waiting task never adds a row. Mutation: wrap at
/// every text size.
#[test]
fn a_narrow_dock_keeps_one_row_at_default_text() {
    for (rows, height, _) in docked_rows(476.0, 1.0, &[0, 1, 0]) {
        assert_eq!(rows, 1);
        assert!((height - 60.0).abs() < 0.5, "{height}");
    }
}

/// A tall dock too narrow for the icon beside the tabs gives it the second row at default text,
/// whole, whether or not a task waits. Mutation: keep one row at default text.
#[test]
fn a_tall_dock_too_narrow_for_the_icon_gives_it_the_second_row() {
    for (rows, height, (left, right)) in docked_rows(336.0, 1.0, &[0, 1, 100, 0]) {
        assert_eq!(rows, 2, "{height}");
        assert!(height <= 120.0, "{height}");
        assert!(
            left >= 20.0 - 0.5 && right <= 316.0 + 0.5 && (right - left - 28.0).abs() < 0.5,
            "{left}..{right}"
        );
    }
}

/// The narrowest docks at the largest text: the word and the button share the second row, never a
/// third. Mutation: let the word and the button wrap apart.
#[test]
fn a_narrow_dock_at_the_largest_text_takes_two_rows_and_keeps_the_button_inside() {
    for (rows, height, (left, right)) in docked_rows(340.0, 2.25, &[0, 1, 0]) {
        assert_eq!(rows, 2, "{height}");
        assert!(height <= 120.0, "{height}");
        assert!(left >= 0.0 && right <= 340.0, "{left}..{right}");
    }
}

/// B2: a click on the host's button (Open as window, Back to the dock) leaves the keyboard where it
/// is, so letters typed as the box moves hosts stay in the box; a press in a `focusable(false)` view
/// keeps the focus, while the button itself stays a Tab stop. Mutation: drop the wrapper.
#[test]
fn a_click_on_the_host_button_leaves_the_keyboard_in_the_box() {
    use nsh_core::{Core, MountItem, Points, Size as Extent};
    for (window, label) in [(false, "Open as window"), (true, "Back to the dock")] {
        let mut core = Core::new(
            crate::platform::TextEngine::default(),
            Extent::new(Points(400.0), Points(60.0)),
        );
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.mount_root(&if window {
            nsh_core::element::Root::new::<Worded<true>>(|| ())
        } else {
            nsh_core::element::Root::new::<Worded<false>>(|| ())
        });
        let items = core.commit().expect("the header").items;
        let button = host_button(&items, label);
        let focusable = |node| {
            items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == node => Some(props.focusable),
                _ => None,
            })
        };
        // The panel's icon has its place between it and the wrapper.
        let wrapped = std::iter::successors(parent(&items, button), |&up| parent(&items, up))
            .take(2)
            .any(|up| focusable(up) == Some(Some(false)));
        assert!(wrapped, "{label}: a press keeps the focus");
        assert_ne!(
            focusable(button),
            Some(Some(false)),
            "{label}: still a Tab stop"
        );
    }
}

#[test]
fn pick_another_model_waits_for_a_chip_that_takes_a_press() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (root, ()) = create_root(|| {
        let composer = signal(Composer::default());
        let picks = picks(composer);
        assert!(picks.get());
        let mut read_only = Composer::default();
        read_only.chip.read_only = true;
        composer.set(read_only);
        assert!(!picks.get());
    });
    root.dispose();
}
