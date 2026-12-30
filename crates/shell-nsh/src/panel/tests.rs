use std::future::{pending, ready};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, SystemTime};

use kumochi_protocol::message::{DockEdge, DockPosition, KumoRate, Permille};
use kumochi_shell_core::custody::SlotKey;
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::navigation::{Intent, Row, Section, SettingsTarget};
use kumochi_shell_core::runs::Models;
use kumochi_shell_core::settings::{AppearanceChange, Settings as Prefs, Update};
use nsh_core::desktop::{WindowPlacement, WindowState};
use nsh_core::element::{Component, Environment, JsEvent, NoEvent, Root, Runtime, Scope};
use nsh_core::keymap::{KeyFocus, KeyMatch, Keystroke, Modifiers};
use nsh_core::platform::Os;
use nsh_core::time::Clock;
use nsh_core::{
    AccessibilityRole, Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
    Points, PressEvent, ROOT_ID, Size,
};

use super::*;
use crate::platform::TextEngine;
use crate::platform::erase::Screen;
use crate::platform::settings_view::{
    self, Document, GeneralDisplay, GeneralPress, LoginDisplay, NameDisplay, NameInput, Preference,
    PreferencePress, PrivacyDisplay, PrivacyPress, TaskbarDisplay,
};
use crate::platform::shell::chat::boxed::{BoxInput, BoxTold};
use crate::platform::shell::chat::compose::Told;
use crate::platform::shell::tray::QuitAction;
use crate::ui::control::RING_REACH;
use crate::words::catalog;

#[test]
fn a_queued_shortcut_open_loses_authority_before_it_can_take_focus() {
    use crate::platform::shortcut::{ACTIVE, Lease, REQUESTED};
    use kumochi_protocol::message::Incarnation;
    use kumochi_shell_core::link::Session;
    use std::sync::atomic::Ordering;

    let now = Instant::now();
    let due = now + ANSWER;
    let (stop, _stopped) = async_channel::bounded(1);
    let permit = Lease {
        serial: 7,
        epoch: 41,
    };
    let pair = Session::detached(3, Incarnation(1));
    let arrival = Arrival {
        opening: 1,
        due,
        stop,
        shortcut: Some(PairedLease(permit, pair.clone())),
    };
    REQUESTED.store(7, Ordering::SeqCst);
    ACTIVE.store(41, Ordering::SeqCst);
    let admitted = arrival.live(now);
    pair.alive().store(false, Ordering::Release);
    let late = arrival.live(now);
    ACTIVE.store(0, Ordering::SeqCst);
    REQUESTED.store(0, Ordering::SeqCst);
    assert_eq!((admitted, late), (true, false));
}

/// Mutation: open either ask as one that has no lease.
#[test]
fn an_ask_whose_lease_ended_before_it_arrived_starts_no_opening() {
    use crate::platform::shortcut::Lease;
    use kumochi_protocol::message::Incarnation;
    use kumochi_shell_core::link::Session;
    use kumochi_shell_core::presence::geometry::Position;

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    let ended = || {
        let lease = Lease {
            serial: 7,
            epoch: 0,
        };
        PairedLease(lease, Session::detached(3, Incarnation(1)))
    };
    let position = Position::Center;
    for ask in [
        TypingAsk::OpenShortcut {
            opening: 1,
            position,
            shortcut: ended(),
        },
        TypingAsk::NewTask {
            opening: 1,
            position,
            shortcut: Some(ended()),
        },
    ] {
        panel.ask(ask);
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Typing(TypingEvent::Unstarted(1)))
        ));
        assert_eq!(panel.opening.get(), None);
    }
}

#[test]
fn ending_the_panel_revokes_connections_before_the_window_fades() {
    use crate::platform::shell::connections::Visit;
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let panel = Panel::new(async_channel::unbounded().0, Owner::detached());
    let (_arrival, _stopped) = panel.begin(3, Instant::now());
    let visit = Visit::default();
    panel.connections.set(Some(visit.clone()));
    let close = |opening| TypingAsk::Hide {
        opening,
        restore: false,
    };
    assert!(panel.end_opening(&close(2)).is_none());
    assert!(visit.live());
    assert!(panel.end_opening(&close(3)).is_some());
    assert!(!visit.live());
}

#[test]
fn header_navigation_waits_for_activation_and_drops_older_window_callbacks() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    let now = Instant::now();
    let nav = signal(Navigation::default());
    let retired = Header {
        navigation: nav,
        admitted: signal(false),
        row: signal(None),
        targets: None,
    };
    panel.window_life.set(Some(2));
    panel.header.set(Some(retired));
    let (_arrival, _stopped) = panel.begin(2, now);
    for stage in [Admission::Focusing, Admission::Confirming] {
        panel.admission.set(stage);
        retired.navigate(None, panel.view, |n| {
            n.choose(Tab::Tasks, Intent::Activated)
        });
        assert_eq!(nav.get_untracked().tab(), Tab::Chat, "tab press");
        retired.navigate(None, panel.view, |n| n.settings(None));
        assert_eq!(nav.get_untracked().tab(), Tab::Chat, "Ctrl+,");
        assert!(reports.is_empty());
    }

    panel.finish(2, TypingEvent::Activated(2), now);
    panel.finish(2, TypingEvent::Activated(2), now);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Activated(2)))
    ));
    assert!(reports.is_empty(), "one outcome");

    panel.discard();
    let replacement = Header {
        navigation: signal(Navigation::default()),
        admitted: signal(false),
        row: signal(None),
        targets: None,
    };
    let (_arrival, _stopped) = panel.begin(3, now);
    panel.window_life.set(Some(3));
    panel.header.set(Some(replacement));
    panel.finish(3, TypingEvent::Activated(3), now);

    retired.navigate(None, panel.view, |n| {
        n.choose(Tab::Tasks, Intent::Activated)
    });
    assert_eq!(nav.get_untracked().tab(), Tab::Chat, "discarded window");
    replacement.navigate(None, panel.view, |n| n.settings(None));
    assert_eq!(
        replacement.navigation.get_untracked().tab(),
        Tab::Settings,
        "current window"
    );

    assert!(
        panel
            .end_opening(&TypingAsk::Hide {
                opening: 3,
                restore: false,
            })
            .is_some()
    );
    replacement.navigate(None, panel.view, |n| {
        n.choose(Tab::Tasks, Intent::Activated)
    });
    assert_eq!(
        replacement.navigation.get_untracked().tab(),
        Tab::Settings,
        "closing no longer owns input"
    );
}

#[test]
fn reopening_the_same_window_returns_to_chat_and_requires_fresh_admission() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, _reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    let now = Instant::now();
    let nav = signal(Navigation::default());
    panel.window_life.set(Some(1));
    let header = Header {
        navigation: nav,
        admitted: signal(false),
        row: signal(None),
        targets: None,
    };
    panel.header.set(Some(header));
    let (_first, _stopped) = panel.begin(1, now);
    panel.finish(1, TypingEvent::Activated(1), now);
    header.navigate(None, panel.view, |n| {
        n.settings(Some(SettingsTarget::Section(Section::Privacy)))
    });
    assert_eq!(nav.get_untracked().tab(), Tab::Settings);

    let (_second, _stopped) = panel.begin(2, now);
    header.navigate(None, panel.view, |n| {
        n.choose(Tab::Tasks, Intent::Activated)
    });
    assert_eq!(nav.get_untracked().tab(), Tab::Chat, "reset on reopen");
    assert_eq!(nav.get_untracked().section(), Section::Appearance);
}

const SIX_LINES: &str = "gyp one\ngyp two\ngyp three\ngyp four\ngyp five\ngyp six";

struct MountedPanel<const ACTIVE: bool, const LONG_DRAFT: bool = false>;

impl<const ACTIVE: bool, const LONG_DRAFT: bool> Component for MountedPanel<ACTIVE, LONG_DRAFT> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (send, _reports) = async_channel::unbounded();
        let settings = Settings::new(crate::platform::shortcut_section);
        let panel = Panel::make(
            send,
            Owner::current(),
            None,
            None,
            Some(settings),
            ViewState::new(),
        );
        panel.window_life.set(Some(1));
        let field = element_ref();
        panel.field.set(Some(field));
        if LONG_DRAFT {
            // As the pump would: the box shows Kumo's slot offline, and custody's takeover
            // carries the six lines.
            let view = panel.view;
            let pane = kumochi_shell_core::custody::Custody::default().pane();
            view.composer(crate::platform::shell::chat::compose::Composer {
                slot: Some((kumochi_shell_core::custody::SlotKey::Kumo, pane)),
                ..Default::default()
            });
            nsh_core::element::spawn(async move { view.editors().took_for_tests(SIX_LINES) });
        }
        let now = Instant::now();
        let (_arrival, _stopped) = panel.begin(1, now);
        let bodies = panel.bodies(1, field);
        if ACTIVE {
            panel.finish(1, TypingEvent::Activated(1), now);
        }
        bodies
    }
}

/// An active panel on Tasks with no task yet, beside a field whose edit is the pump opening New.
struct StartingPanel;

impl Component for StartingPanel {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::shell::chat::tasks::{Cards, Opened};
        use nsh_core::element::Accessible as _;
        let (send, _reports) = async_channel::unbounded();
        let state = ViewState::new();
        let none = Cards {
            list: kumochi_shell_core::tasks::List::Ready,
            ..Cards::default()
        };
        state.show_tasks(none.clone());
        let panel = Panel::make(send, Owner::current(), None, None, None, state);
        panel.window_life.set(Some(1));
        let field = element_ref();
        panel.field.set(Some(field));
        let now = Instant::now();
        let (_arrival, _stopped) = panel.begin(1, now);
        let bodies = panel.bodies(1, field);
        panel.finish(1, TypingEvent::Activated(1), now);
        view().size_full().child(bodies).child(
            crate::ui::theme::text_input()
                .label("pump")
                .on_change(move |_: &str| {
                    state.show_tasks(Cards {
                        open: Opened::New,
                        ..none.clone()
                    });
                }),
        )
    }
}

/// A panel that lands on New, which the pump shows by then.
struct LandingPanel;

impl Component for LandingPanel {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::shell::chat::tasks::{Cards, Opened};
        let (send, _reports) = async_channel::unbounded();
        let state = ViewState::new();
        state.show_tasks(Cards {
            list: kumochi_shell_core::tasks::List::Ready,
            open: Opened::New,
            ..Cards::default()
        });
        let panel = Panel::make(send, Owner::current(), None, None, None, state);
        panel.window_life.set(Some(1));
        let field = element_ref();
        panel.field.set(Some(field));
        let now = Instant::now();
        let (_arrival, _stopped) = panel.begin_with_lease(1, now, None, Some(Landing::NewTask));
        let bodies = panel.bodies(1, field);
        panel.finish(1, TypingEvent::Activated(1), now);
        bodies
    }
}

/// Mutation: land as a press on the Tasks tab does, which leaves the keyboard on the tabs.
#[test]
fn a_panel_that_lands_on_a_new_task_gives_its_box_the_focus() {
    let (mut core, mut items) = mount::<LandingPanel>();
    items.extend(turn(&mut core));
    items.extend(next_frame(&mut core));
    let focused: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Focus,
            } => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(focused, [labelled(&items, "Start a task")]);
}

#[test]
fn new_task_hands_the_box_the_focus_once_it_shows() {
    let (mut core, mut items) = mount::<StartingPanel>();
    activate_tab(&mut core, tab_node(&items, "Tasks"));
    items.extend(core.commit().expect("Tasks selected").items);
    let words = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == "New task" => Some(*id),
            _ => None,
        })
        .expect("New task mounted");
    let new_task = path_from_root(&items, words)
        .into_iter()
        .rev()
        .find(|node| {
            items.iter().any(|item| {
                matches!(item, MountItem::ViewProps { id, props }
                    if id == node && props.accessibility.role == AccessibilityRole::Button)
            })
        })
        .expect("New task's button");
    activate_tab(&mut core, new_task);
    let pressed = core.commit().map_or_else(Vec::new, |batch| batch.items);
    let focused = |batch: &[MountItem]| {
        batch
            .iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    id,
                    command: Command::Focus,
                } => Some(*id),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        focused(&pressed),
        Vec::<NodeId>::new(),
        "the box shows only once the pump opens New"
    );
    items.extend(pressed);
    let edit = EventPayload::Text {
        text: "on".into(),
        count: 1,
        stamp: core.input_stamp(labelled(&items, "pump")),
        splice: None,
    };
    core.component_event(labelled(&items, "pump"), EventKind::ChangeText, &edit);
    let mut shown = turn(&mut core);
    let made = next_frame(&mut core);
    assert_eq!(
        focused(&shown),
        Vec::<NodeId>::new(),
        "the box that left takes no focus"
    );
    assert_eq!(focused(&made), [labelled(&made, "Start a task")]);
    shown.extend(made);
    items.extend(shown);
    click_tab(&mut core, &items, "Chat");
    let chat = turn(&mut core);
    let made = next_frame(&mut core);
    assert_eq!(
        focused(&chat),
        Vec::<NodeId>::new(),
        "the box that left takes no focus"
    );
    assert_eq!(focused(&made), [labelled(&made, "Message Kumo")]);
}

#[test]
fn a_new_task_press_that_never_reached_new_does_not_focus_a_later_new() {
    let (mut core, mut items) = mount::<StartingPanel>();
    activate_tab(&mut core, tab_node(&items, "Tasks"));
    items.extend(core.commit().expect("Tasks selected").items);
    let words = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == "New task" => Some(*id),
            _ => None,
        })
        .expect("New task mounted");
    let new_task = path_from_root(&items, words)
        .into_iter()
        .rev()
        .find(|node| {
            items.iter().any(|item| {
                matches!(item, MountItem::ViewProps { id, props }
                    if id == node && props.accessibility.role == AccessibilityRole::Button)
            })
        })
        .expect("New task's button");
    activate_tab(&mut core, new_task);
    items.extend(core.commit().map_or_else(Vec::new, |batch| batch.items));
    for tab in ["Chat", "Tasks"] {
        activate_tab(&mut core, tab_node(&items, tab));
        items.extend(core.commit().map_or_else(Vec::new, |batch| batch.items));
    }
    let edit = EventPayload::Text {
        text: "on".into(),
        count: 1,
        stamp: core.input_stamp(labelled(&items, "pump")),
        splice: None,
    };
    core.component_event(labelled(&items, "pump"), EventKind::ChangeText, &edit);
    let shown = core.commit().expect("New shown").items;
    assert!(
        !shown.iter().any(|item| matches!(
            item,
            MountItem::Command {
                command: Command::Focus,
                ..
            }
        )),
        "Chat showing first spent the press"
    );
}

/// An active panel whose Tasks tab shows task 4 open.
struct TaskOpenPanel;

impl Component for TaskOpenPanel {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::shell::chat::tasks::{Cards, Opened};
        let (send, _reports) = async_channel::unbounded();
        let state = ViewState::new();
        state.show_tasks(Cards {
            list: kumochi_shell_core::tasks::List::Ready,
            open: Opened::Task {
                id: kumochi_protocol::message::ThreadId(4),
                title: "Clouds deck".into(),
                group: None,
                stopped: None,
                app: None,
            },
            ..Cards::default()
        });
        let panel = Panel::make(send, Owner::current(), None, None, None, state);
        panel.window_life.set(Some(1));
        let field = element_ref();
        panel.field.set(Some(field));
        let now = Instant::now();
        let (_arrival, _stopped) = panel.begin(1, now);
        let bodies = panel.bodies(1, field);
        panel.finish(1, TypingEvent::Activated(1), now);
        bodies
    }
}

/// With a task open on Tasks, a click on Chat makes Kumo's field and hands it the focus a commit
/// later, once the task's box left. Mutation: focus the field at once, which names the one the
/// tab change takes down.
#[test]
fn clicking_chat_from_an_open_task_focuses_kumos_box() {
    let (mut core, mut items) = mount::<TaskOpenPanel>();
    activate_tab(&mut core, tab_node(&items, "Tasks"));
    items.extend(core.commit().expect("Tasks selected").items);
    click_tab(&mut core, &items, "Chat");
    let chat = turn(&mut core);
    let made = next_frame(&mut core);
    let focused = |batch: &[MountItem]| {
        batch
            .iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    id,
                    command: Command::Focus,
                } => Some(*id),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        focused(&chat),
        Vec::<NodeId>::new(),
        "the task's box leaves first"
    );
    assert_eq!(focused(&made), [labelled(&made, "Message Kumo")]);
}

#[test]
fn a_confirmed_delete_hands_the_focus_to_the_tasks_tab() {
    let (mut core, mut items) = mount::<TaskOpenPanel>();
    let tasks = tab_node(&items, "Tasks");
    activate_tab(&mut core, tasks);
    items.extend(core.commit().expect("Tasks selected").items);
    let press = |core: &mut Core<TextEngine>, node| {
        assert!(core.component_event(
            node,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default())
        ));
    };
    let button = |items: &[MountItem], label: &str| {
        path_from_root(items, items_text(items, label))
            .into_iter()
            .rev()
            .find(|&node| {
                items.iter().rev().any(|item| {
                    matches!(item, MountItem::ViewProps { id, props }
                        if *id == node && props.accessibility.role == AccessibilityRole::Button)
                })
            })
            .unwrap_or_else(|| panic!("{label} is a button"))
    };
    press(&mut core, button(&items, "Delete\u{2026}"));
    items.extend(core.commit().expect("the question opens").items);
    let _asked = items_text(&items, "Delete this task?");
    press(&mut core, button(&items, "Delete"));
    let mut after = core.commit().map_or_else(Vec::new, |batch| batch.items);
    core.run_component_tasks();
    assert!(core.wants_frame(), "the focus moves on the next frame");
    core.run_frame(nsh_core::time::now());
    core.run_component_tasks();
    after.extend(core.commit().map_or_else(Vec::new, |batch| batch.items));
    let focused: Vec<_> = after
        .iter()
        .filter_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Focus,
            } => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(focused.last(), Some(&tasks));
}

#[test]
fn an_overflowing_task_delete_question_has_a_keyboard_reading_stop() {
    let (mut core, mut items) = mount_desktop_question::<TaskOpenPanel>(2.25, 600.0);
    activate_tab(&mut core, tab_node(&items, "Tasks"));
    items.extend(turn(&mut core));
    let delete = question_button(&items, "Delete…");
    activate_tab(&mut core, delete);
    items.extend(turn(&mut core));
    let text = items_text(
        &items,
        &catalog().delete_body(kumochi_protocol::constants::DEFAULT_ASSISTANT_NAME),
    );
    assert_readable_question(&mut core, &items, text);
}

#[test]
fn clear_chat_adds_a_reading_stop_only_when_the_question_overflows() {
    use kumochi_shell_core::strings::Text;

    let words = catalog().get(Text::ClearChatOutside);
    for (scale, height, overflows) in [(1.0, 600.0, false), (2.25, 360.0, true)] {
        let (mut core, mut items) = mount_desktop_question::<OfferedPrivacy>(scale, height);
        activate_tab(&mut core, labelled(&items, "Clear Kumo’s chat, Clear…"));
        items.extend(turn(&mut core));
        let tail = items_text(&items, &words);
        if overflows {
            assert_readable_question(&mut core, &items, tail);
        } else {
            let (scroll, content) = question_viewport(&items, tail);
            assert_eq!(content.height, frame_of(&items, scroll).size.height);
            assert!(!question_is_focusable(&items, scroll));
        }
    }
}

/// A panel whose question `asks` was just pressed for, before the turn that opens it.
fn ask_question(
    asks: kumochi_shell_core::strings::Text,
    scale: f32,
    outer: Size<Points>,
) -> (Core<TextEngine>, Vec<MountItem>) {
    use kumochi_protocol::constants::DEFAULT_ASSISTANT_NAME;
    use kumochi_shell_core::strings::Text;

    let strings = catalog();
    if asks == Text::DeleteThreadTitle {
        let (mut core, mut items) = mount_question_in::<TaskOpenPanel>(scale, outer);
        activate_tab(&mut core, tab_node(&items, &strings.get(Text::Threads)));
        items.extend(turn(&mut core));
        let delete = question_button(&items, &strings.get(Text::TasksDelete));
        activate_tab(&mut core, delete);
        return (core, items);
    }
    let (mut core, items) = mount_question_in::<OfferedPrivacy>(scale, outer);
    let (row, open) = if asks == Text::ClearChatAsk {
        (Text::ClearChatTitle, Text::ClearChatOpen)
    } else {
        (Text::EraseTitle, Text::EraseOpen)
    };
    let row = strings.with_names(row, DEFAULT_ASSISTANT_NAME);
    let row = strings.row_action(&row, &strings.get(open));
    activate_tab(&mut core, labelled(&items, &row));
    (core, items)
}

/// The dock, a pop-out of another size and the short dock hold a question, never the app's own
/// outer window, which `window()` reads. The platforms size a dialog to the window it is in.
#[test]
fn a_question_fits_the_window_it_is_in() {
    use kumochi_protocol::constants::DEFAULT_ASSISTANT_NAME;
    use kumochi_shell_core::strings::Text;

    let strings = catalog();
    let cancel = strings.get(Text::EraseCancel);
    let outer = size(px(584.0), px(689.0));
    let (mut found, mut scrolled) = (Vec::new(), false);
    for scale in [1.0, 2.25] {
        for (width, height) in [
            (520.0, 600.0),
            (520.0, 512.0),
            (426.0, 600.0),
            (403.0, 184.0),
        ] {
            let host = size(px(width), px(height));
            for (asks, answers) in [
                (Text::DeleteThreadTitle, Text::DeleteThread),
                (Text::ClearChatAsk, Text::ClearChatConfirm),
                (Text::EraseConfirmTitle, Text::EraseTitle),
            ] {
                let named = |text| strings.with_names(text, DEFAULT_ASSISTANT_NAME);
                let (title, answer) = (&*named(asks), &*strings.get(answers));
                // shortcut: its two-line title and two rows of buttons need 236 points, more than
                // the short dock has; let the title scroll too if people meet it there.
                if scale > 1.0 && height < 200.0 && asks == Text::EraseConfirmTitle {
                    continue;
                }
                let (mut core, mut items) = ask_question(asks, scale, outer);
                let asked = turn(&mut core);
                let dialog = asked
                    .iter()
                    .find_map(|item| match item {
                        MountItem::Create {
                            id,
                            kind: nsh_core::ViewKind::Modal,
                        } => Some(*id),
                        _ => None,
                    })
                    .expect("the question is a dialog");
                items.extend(asked.iter().cloned());
                core.set_root_size(dialog, host, nsh_core::element::EdgeInsets::default());
                items.extend(turn(&mut core));
                let at = |id| {
                    let node = core.measure(id).expect("the question is laid out");
                    nsh_core::Bounds::new(node.page, node.frame.size)
                };
                let heading = items_text(&asked, title);
                let mut shown = vec![(title, at(heading))];
                for name in [&*cancel, answer] {
                    shown.push((name, at(question_button(&asked, name))));
                }
                let scroll = asked
                    .iter()
                    .find_map(|item| match item {
                        MountItem::Create {
                            id,
                            kind: nsh_core::ViewKind::Scroll,
                        } => Some(*id),
                        _ => None,
                    })
                    .expect("the question's body scrolls");
                let (_, content) = question_viewport(&items, scroll);
                let body = at(scroll).size.height;
                scrolled |= content.height > body;
                if height > 200.0 && body < px(45.0).min(content.height) {
                    found.push(format!(
                        "{title} {scale}× in {width}x{height}: body {body:?}"
                    ));
                }
                for (name, at) in shown {
                    if at.left() < px(0.0)
                        || at.top() < px(0.0)
                        || at.right() > host.width
                        || at.bottom() > host.height
                    {
                        found.push(format!(
                            "{title} {scale}× in {width}x{height}: {name} {at:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(scrolled, "a body longer than its window scrolls");
    assert!(
        found.is_empty(),
        "{} cut:\n{}",
        found.len(),
        found.join("\n")
    );
}

#[test]
fn a_question_fits_the_window_it_is_in_in_spanish() {
    crate::words::in_spanish(a_question_fits_the_window_it_is_in);
}

/// The checkbox in Delete everything's text comes before Cancel. The focus there, even for a moment,
/// scrolls the text to it, past what the question deletes.
#[test]
fn a_question_with_a_control_in_its_text_opens_with_only_cancel_focused() {
    let (mut core, items) = mount_desktop_question::<OfferedPrivacy>(2.25, 512.0);
    activate_tab(&mut core, labelled(&items, "Delete everything, Delete…"));
    let mut asked = turn(&mut core);
    let of_role = |role| {
        asked.iter().find_map(|item| match item {
            MountItem::ViewProps { id, props } if props.accessibility.role == role => Some(*id),
            _ => None,
        })
    };
    let checkbox = of_role(AccessibilityRole::Checkbox).expect("a control in the text");
    let dialog = of_role(AccessibilityRole::AlertDialog).expect("the question is a dialog");
    let (scroll, content) = question_viewport(&asked, checkbox);
    assert!(content.height > frame_of(&asked, scroll).size.height);
    core.component_event(dialog, EventKind::Show, &EventPayload::None);
    asked.extend(turn(&mut core));
    let focused: Vec<_> = asked
        .iter()
        .filter_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Focus,
            } => Some(*id),
            _ => None,
        })
        .collect();
    let cancel = question_button(&asked, "Cancel");
    assert_eq!(focused, [cancel, cancel], "as it mounts, and once open");
}

fn mount_desktop_question<C: Component<Props = ()>>(
    scale: f32,
    height: f32,
) -> (Core<TextEngine>, Vec<MountItem>) {
    mount_question_in::<C>(scale, size(px(520.0), px(height)))
}

fn mount_question_in<C: Component<Props = ()>>(
    scale: f32,
    extent: Size<Points>,
) -> (Core<TextEngine>, Vec<MountItem>) {
    let mut core = Core::new(TextEngine::default(), extent);
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    core.set_font_scale(scale);
    core.set_environment(Environment {
        font_scale: scale,
        idiom: nsh_core::platform::Idiom::Desktop,
        ..shown_at(Os::Windows, extent, 1.0)
    });
    core.mount_root(&Root::new::<C>(|| ()));
    let items = turn(&mut core);
    (core, items)
}

fn question_button(items: &[MountItem], label: &str) -> NodeId {
    path_from_root(items, items_text(items, label))
        .into_iter()
        .rev()
        .find(|node| {
            items.iter().any(|item| {
                matches!(item,
                    MountItem::ViewProps { id, props }
                        if id == node && props.accessibility.role == AccessibilityRole::Button
                )
            })
        })
        .unwrap_or_else(|| panic!("{label} is a button"))
}

fn question_viewport(items: &[MountItem], text: NodeId) -> (NodeId, Size<Points>) {
    path_from_root(items, text)
        .into_iter()
        .rev()
        .find_map(|node| {
            items.iter().rev().find_map(|item| match item {
                MountItem::ScrollContent { id, size } if *id == node => Some((node, *size)),
                _ => None,
            })
        })
        .expect("the question body has a scroll")
}

fn question_is_focusable(items: &[MountItem], scroll: NodeId) -> bool {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == scroll => Some(props.focus_stop(false)),
            _ => None,
        })
        .expect("the question has native props")
}

fn assert_readable_question(core: &mut Core<TextEngine>, items: &[MountItem], text: NodeId) {
    use nsh_core::{platform::InputModality, tailwind::state::FOCUSED};

    let (scroll, content) = question_viewport(items, text);
    let clip = frame_of(items, scroll);
    let end = content.height - clip.size.height;
    assert!(end > px(0.0) && frame_of(items, text).bottom() > clip.bottom());
    assert!(
        question_is_focusable(items, scroll),
        "overflowing question text needs a keyboard reading stop",
    );
    let cancel = question_button(items, "Cancel");
    assert_eq!(
        items.iter().rev().find_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Focus,
            } => Some(*id),
            _ => None,
        }),
        Some(cancel),
        "the Cancel button still takes initial focus"
    );
    core.set_input_modality(InputModality::Keyboard);
    core.set_states(scroll, FOCUSED);
    let focused = turn(core);
    assert!(focused.iter().any(|item| matches!(item,
        MountItem::ViewStyle { id, style } if *id == scroll && style.outline.is_visible()
    )));
    core.set_scroll_offset(scroll, point(px(0.0), end), 0);
    let paragraph = core.measure(text).expect("the text stays mounted");
    assert!(paragraph.page.y + paragraph.frame.size.height <= clip.bottom() + px(0.5));
    assert_eq!(
        core.measure(cancel).expect("Cancel stays mounted").page.y,
        frame_of(items, cancel).top()
    );
}

/// An active panel on Chat whose one message `ChatGPT` turned down for a lapsed sign-in.
#[cfg(windows)]
struct FailedChatPanel;

#[cfg(windows)]
impl Component for FailedChatPanel {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::chat_view::{Conversation, tests};
        use kumochi_protocol::message::HistoryFailureCause;
        let (send, _reports) = async_channel::unbounded();
        let chat = tests::stored_chat(&[(
            tests::not_accepted(HistoryFailureCause::ChatGptSignIn),
            "Put that in my notes",
        )]);
        let panel = Panel::make(
            send,
            Owner::current(),
            None,
            None,
            Some(Settings::new(crate::platform::shortcut_section)),
            ViewState::with_chat(Conversation::new(chat), None),
        );
        panel.window_life.set(Some(1));
        let field = element_ref();
        panel.field.set(Some(field));
        let now = Instant::now();
        let (_arrival, _stopped) = panel.begin(1, now);
        let bodies = panel.bodies(1, field);
        panel.finish(1, TypingEvent::Activated(1), now);
        bodies
    }
}

#[cfg(windows)]
#[test]
fn a_failed_messages_fix_opens_settings_at_connections() {
    let (mut core, mut items) = mount::<FailedChatPanel>();
    for _ in 0..24 {
        core.run_component_tasks();
        let batch = core.commit();
        let mut events = Vec::new();
        core.take_events(&mut events);
        if batch.is_none() && events.is_empty() {
            break;
        }
        items.extend(batch.into_iter().flat_map(|b| b.items));
        for event in events {
            match event {
                JsEvent::Event(id, kind, payload) => {
                    core.component_event(id, kind, &payload);
                }
                JsEvent::LayoutListener {
                    host,
                    id,
                    listener,
                    frame,
                } => core.component_layout(host, id, &listener, frame),
                _ => {}
            }
        }
    }
    let fix = path_from_root(&items, items_text(&items, "Sign in again"))
        .into_iter()
        .rev()
        .find(|node| {
            items.iter().any(|item| {
                matches!(item, MountItem::ViewProps { id, props }
                    if id == node && props.accessibility.role == AccessibilityRole::Button)
            })
        })
        .expect("the cause's move is a button");
    let (settings, connections) = (
        tab_node(&items, "Settings"),
        tab_node(&items, "Connections"),
    );
    assert!(core.component_event(
        fix,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default())
    ));
    let next = core.commit().expect("Settings shown").items;
    assert!(
        next.iter().any(|item| matches!(
            item, MountItem::ViewProps { id, props }
                if *id == settings && props.accessibility.state.selected
        )),
        "the Settings tab is selected"
    );
    assert!(
        next.iter().any(|item| matches!(
            item, MountItem::Command { id, command: Command::Focus } if *id == connections
        )),
        "the focus lands on Connections"
    );
}

fn mount_panel<const ACTIVE: bool>() -> (Core<TextEngine>, Vec<MountItem>) {
    mount::<MountedPanel<ACTIVE>>()
}

pub(super) fn mount<C: Component<Props = ()>>() -> (Core<TextEngine>, Vec<MountItem>) {
    mount_on::<C>(Os::Windows)
}

/// Mounts at text size `scale`, right to left when `rtl`, as a platform sets both.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the layout's direction, as the platform gives it"
)]
pub(super) fn mount_scaled<C: Component<Props = ()>>(
    scale: f32,
    rtl: bool,
) -> (Core<TextEngine>, Vec<MountItem>) {
    let extent = size(px(520.0), px(600.0));
    let mut core = Core::new(TextEngine::default(), extent);
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    core.set_font_scale(scale);
    core.set_environment(Environment {
        window: extent,
        font_scale: scale,
        rtl,
        ..Environment::default()
    });
    core.mount_root(&Root::new::<C>(|| ()));
    let items = core.commit().expect("mounted panel").items;
    (core, items)
}

/// Where `id` sits in the root: its frame moved by every parent's origin.
pub(super) fn frame_of(items: &[MountItem], id: NodeId) -> nsh_core::Bounds<Points> {
    let mut frames = path_from_root(items, id).into_iter().filter_map(|node| {
        items.iter().rev().find_map(|item| match item {
            MountItem::Frame { id, frame } if *id == node => Some(*frame),
            _ => None,
        })
    });
    let first = frames.next().expect("laid out");
    frames.fold(first, |outer, mut frame| {
        frame.origin.x.0 += outer.origin.x.0;
        frame.origin.y.0 += outer.origin.y.0;
        frame
    })
}

fn mount_on<C: Component<Props = ()>>(os: Os) -> (Core<TextEngine>, Vec<MountItem>) {
    mount_at::<C>(os, size(px(520.0), px(600.0)), 1.0)
}

/// What a platform says of a window with `extent` of content.
fn shown_at(os: Os, extent: Size<Points>, pixel_ratio: f32) -> Environment {
    let bounds = nsh_core::Bounds::new(point(px(0.0), px(0.0)), extent);
    Environment {
        os,
        pixel_ratio,
        window: extent,
        window_state: Some(WindowState::new(bounds, WindowPlacement::default())),
        ..Environment::default()
    }
}

fn mount_at<C: Component<Props = ()>>(
    os: Os,
    extent: Size<Points>,
    pixel_ratio: f32,
) -> (Core<TextEngine>, Vec<MountItem>) {
    let mut core = Core::new(TextEngine::default(), extent);
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    core.set_environment(shown_at(os, extent, pixel_ratio));
    core.mount_root(&Root::new::<C>(|| ()));
    let items = core.commit().expect("mounted panel").items;
    (core, items)
}

struct GrowingPanel;

thread_local! {
    static ARRIVAL: Cell<Option<Sender<TypingEvent>>> = const { Cell::new(None) };
    static PEEK: Cell<(f32, f32)> = const { Cell::new((0.0, 0.0)) };
}

impl Component for GrowingPanel {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use kumochi_shell_core::presence::geometry::peek::Visibility;

        let rest = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 1600, 900],
            1.0,
            Some(Visibility::Rest),
        )
        .expect("dock");
        let peek = DockGeometry {
            visibility: Some(Visibility::Open),
            ..rest
        };
        let geometry = signal(Some(peek));
        let reveal = Reveal::new(geometry, None);
        effect(move || {
            PEEK.set((reveal.visible(), reveal.words()));
            PANEL_REST.set(reveal.panel_at_rest());
        });
        let panel = Panel::make(
            async_channel::unbounded().0,
            Owner::current(),
            Some(reveal),
            None,
            None,
            ViewState::new(),
        );
        let (send, steps) = async_channel::unbounded();
        ARRIVAL.set(Some(send));
        panel.window_life.set(Some(0));
        let content = panel.content(0);
        spawn(async move {
            let mut _stopped;
            while let Ok(step) = steps.recv().await {
                match step {
                    TypingEvent::Shown(id) => {
                        (_, _stopped) = panel.begin(id, Instant::now());
                        geometry.set(Some(DockGeometry {
                            panel: Some(id),
                            visibility: None,
                            ..rest
                        }));
                    }
                    TypingEvent::Hidden(opening) => {
                        assert!(
                            panel
                                .end_opening(&TypingAsk::Hide {
                                    opening,
                                    restore: false
                                })
                                .is_some()
                        );
                        geometry.set(Some(rest));
                    }
                    TypingEvent::Activated(id) => panel.finish(id, step, Instant::now()),
                    _ => unreachable!(),
                }
            }
        });
        content
    }
}

pub(in crate::platform) fn assert_panel_growth(os: Os) {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let (mut core, items) = mount_on::<GrowingPanel>(os);
    let chat = tab_node(&items, "Chat");
    let send = ARRIVAL.take().expect("mounted");
    let frame = |core: &mut Core<TextEngine>| {
        clock.advance_to(clock.now() + Duration::from_millis(16));
        next_frame(core)
    };
    for opening in [1, 2] {
        send.try_send(TypingEvent::Shown(opening)).expect("place");
        turn(&mut core);
        frame(&mut core);
        frame(&mut core);
        if os == Os::Windows {
            assert!(PEEK.get().1 < 1.0, "placement starts growth");
            return;
        }
        if opening == 1 {
            assert_eq!(PEEK.get(), (1.0, 1.0), "no growth during native setup");
            send.try_send(TypingEvent::Hidden(1)).expect("cancel");
            turn(&mut core);
            send.try_send(TypingEvent::Activated(1))
                .expect("late reply");
            turn(&mut core);
            for _ in 0..12 {
                frame(&mut core);
            }
            assert_eq!(PEEK.get(), (0.0, 0.0));
        }
    }
    assert_eq!(
        PEEK.get(),
        (0.0, 0.0),
        "the second opening starts at the bar"
    );
    send.try_send(TypingEvent::Activated(2)).expect("admit");
    let admission = turn(&mut core);
    assert!(
        admission.iter().any(|item| matches!(item,
            MountItem::ViewProps { id, props } if *id == chat && props.focus_stop(true)
        )),
        "the admission commit enables the Chat tab"
    );
    assert_eq!(PEEK.get(), (0.0, 0.0), "no growth in the admission commit");
    frame(&mut core);
    assert_eq!(PEEK.get(), (0.0, 0.0), "admission consumed no motion");
    frame(&mut core);
    let travel = PEEK.get().0;
    assert!(travel > 0.0 && travel < 1.0, "growth is underway");
    for _ in 0..12 {
        frame(&mut core);
    }
    assert!(PANEL_REST.get(), "the admitted opening finishes");
}

#[test]
fn reducing_motion_during_arrival_finishes_the_picture_without_admission() {
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let (mut core, _) = mount_on::<GrowingPanel>(Os::MacOs);
    let send = ARRIVAL.take().expect("mounted");
    send.try_send(TypingEvent::Shown(1)).expect("place");
    turn(&mut core);
    core.set_environment(Environment {
        reduce_motion: true,
        ..shown_at(Os::MacOs, size(px(520.0), px(600.0)), 1.0)
    });
    turn(&mut core);
    for _ in 0..12 {
        clock.advance_to(clock.now() + Duration::from_millis(16));
        next_frame(&mut core);
    }
    assert!(PANEL_REST.get());
}

struct PanelWindow;

thread_local! {
    static PANEL_REST: Cell<bool> = const { Cell::new(false) };
}

impl Component for PanelWindow {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (send, _reports) = async_channel::unbounded();
        let mut dock =
            DockGeometry::new(Position::TopCenter, [0, 0, 1600, 900], 1.0, None).expect("dock");
        dock.panel = Some(1);
        let geometry = signal(Some(dock));
        let reveal = Reveal::new(geometry, None);
        effect(move || PANEL_REST.set(reveal.panel_at_rest()));
        let panel = Panel::make(
            send,
            Owner::current(),
            Some(reveal),
            None,
            None,
            ViewState::new(),
        );
        let (_, shown) = panel.presentation.expect("presentation");
        shown.set(dock.panel);
        let reopen = nsh_core::element::next_frame();
        spawn(async move {
            reopen.await;
            dock.panel = Some(2);
            shown.set(dock.panel);
            geometry.set(Some(dock));
        });
        panel.content(1)
    }
}

/// The shared Settings content in a bare host whose appearance saves stay pending or fail.
struct BareSettings<
    const OFFLINE: bool = false,
    const GENERAL: bool = false,
    const WARNING: bool = false,
    const CUSTOM_POSITION: bool = false,
    const LOGIN: bool = false,
    const TASKBAR: bool = false,
>;

type PositionUpdate = Box<dyn FnOnce(&mut Prefs)>;

thread_local! {
    /// The appearance changes `BareSettings` was asked to save.
    static CHOSEN: std::cell::Cell<Vec<AppearanceChange>> = const { std::cell::Cell::new(Vec::new()) };
    /// The permission presses `BareSettings` sent, with the settings view each was made on.
    static GRANT_PRESSES: std::cell::RefCell<Vec<(u64, crate::platform::shell::GrantPress)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// General's presses in `BareSettings`, with the settings view each was made on.
    static GENERAL_PRESSES: std::cell::RefCell<Vec<(u64, GeneralPress)>> = const { std::cell::RefCell::new(Vec::new()) };
    static WARNING_REPLIES: std::cell::RefCell<Option<async_channel::Sender<()>>> = const { std::cell::RefCell::new(None) };
    static POSITION_UPDATES: std::cell::Cell<Option<async_channel::Receiver<PositionUpdate>>> = const { std::cell::Cell::new(None) };
    /// Moves `BareSettings` to a section without the sidebar, in the engine's turn.
    static SECTION_MOVES: std::cell::Cell<Option<async_channel::Sender<Section>>> = const { std::cell::Cell::new(None) };
}

fn bare_position_prefs<const CUSTOM_POSITION: bool>() -> Prefs {
    use crate::platform::shell::tests::settings_at;

    let position = if CUSTOM_POSITION {
        DockPosition::Along {
            edge: DockEdge::Top,
            permille: Permille::new(175).expect("within the span"),
        }
    } else {
        DockPosition::TopCenter
    };
    let LinkEvent::Settings { view, .. } = settings_at(1, position) else {
        unreachable!("settings_at makes a settings event")
    };
    let mut prefs = Prefs::default();
    prefs.set_view(view, Update::Unsolicited);
    prefs
}

fn drive_bare_warning(screen: Signal<Screen>) {
    let (send, replies) = async_channel::bounded(1);
    WARNING_REPLIES.replace(Some(send));
    drop(nsh_core::element::spawn(async move {
        while replies.recv().await.is_ok() {
            screen.update(|s| {
                let warning = &mut std::sync::Arc::make_mut(&mut s.general).quit_warning;
                warning.pending = false;
                warning.error = Some(kumochi_protocol::message::ErrorKey::SettingsRefused.into());
            });
        }
    }));
}

fn drive_bare_position(screen: Signal<Screen>, mut prefs: Prefs) {
    if let Some(updates) = POSITION_UPDATES.take() {
        spawn(async move {
            while let Ok(update) = updates.recv().await {
                update(&mut prefs);
                screen.update(|s| {
                    let general = std::sync::Arc::make_mut(&mut s.general);
                    *general = GeneralDisplay {
                        assistant: std::mem::take(&mut general.assistant),
                        user: std::mem::take(&mut general.user),
                        quit_warning: std::mem::take(&mut general.quit_warning),
                        ..GeneralDisplay::new(&prefs, &catalog(), QuitAction::Quit)
                    };
                });
            }
        });
    }
}

fn taskbar_display_fixture<const OFFLINE: bool>() -> TaskbarDisplay {
    TaskbarDisplay {
        choice: (!OFFLINE).then_some(kumochi_shell_core::settings::TaskbarChoice::Hidden),
        saving: false,
        notice: OFFLINE.then_some(kumochi_shell_core::strings::Text::SettingsTaskbarUnavailable),
        save_notice: None,
    }
}

fn bare_general_press<const WARNING: bool>(screen: Signal<Screen>, press: &GeneralPress) {
    match press {
        GeneralPress::WarnOnWorkingQuit(_) if WARNING => screen.update(|s| {
            std::sync::Arc::make_mut(&mut s.general)
                .quit_warning
                .pending = true;
        }),
        GeneralPress::Taskbar(_) => screen.update(|s| {
            let general = std::sync::Arc::make_mut(&mut s.general);
            general.taskbar.as_mut().expect("capable").save_notice =
                Some(settings_view::TaskbarSaveNotice::Unsent(
                    kumochi_shell_core::strings::Text::SettingsUnavailable,
                ));
        }),
        _ => {}
    }
}

impl<
    const OFFLINE: bool,
    const GENERAL: bool,
    const WARNING: bool,
    const CUSTOM_POSITION: bool,
    const LOGIN: bool,
    const TASKBAR: bool,
> Component for BareSettings<OFFLINE, GENERAL, WARNING, CUSTOM_POSITION, LOGIN, TASKBAR>
{
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let prefs = bare_position_prefs::<CUSTOM_POSITION>();
        let screen = signal(Screen {
            opening: Some(1),
            window: 1,
            appearance_generation: (!OFFLINE).then_some(1),
            general: std::sync::Arc::new(GeneralDisplay {
                assistant: NameDisplay {
                    value: "Kumo".to_owned(),
                    ..NameDisplay::default()
                },
                user: NameDisplay {
                    value: String::new(),
                    saving: true,
                    status: Some("Saving…".to_owned()),
                    state: None,
                    saves: 0,
                },
                quit_warning: Preference {
                    choice: if WARNING {
                        Some(OFFLINE)
                    } else {
                        (!OFFLINE).then_some(false)
                    },
                    ..Default::default()
                },
                taskbar: TASKBAR.then(taskbar_display_fixture::<OFFLINE>),
                login: LoginDisplay {
                    offered: LOGIN,
                    ..LoginDisplay::default()
                },
                ..GeneralDisplay::new(&prefs, &catalog(), QuitAction::Quit)
            }),
            ..Screen::default()
        });
        if WARNING {
            drive_bare_warning(screen);
        }
        drive_bare_position(screen, prefs);
        let settings = Settings {
            screen,
            ..Settings::new(crate::platform::shortcut_section)
        };
        if OFFLINE {
            settings
                .appearance
                .saved
                .update(|s| s.kumo_rate = KumoRate::Uncapped);
        }
        let section = signal(if GENERAL {
            Section::General
        } else {
            Section::Appearance
        });
        let (move_to, moves) = async_channel::unbounded();
        SECTION_MOVES.set(Some(move_to));
        drop(nsh_core::element::spawn(async move {
            while let Ok(target) = moves.recv().await {
                section.set(target);
            }
        }));
        let refs = settings_view::section_refs();
        settings_view::content(
            settings,
            move || section.get(),
            signal(None),
            (px(160.0), refs),
            move |target| {
                section.set(target);
                settings_view::focus_section(refs, target);
            },
            move |generation, press| {
                if let PreferencePress::General(press) = &press {
                    GENERAL_PRESSES.with(|all| all.borrow_mut().push((generation, press.clone())));
                    bare_general_press::<WARNING>(screen, press);
                }
                if let PreferencePress::Grant(press) = &press {
                    GRANT_PRESSES.with_borrow_mut(|all| all.push((generation, press.clone())));
                }
                if let PreferencePress::Appearance(change) = press {
                    CHOSEN.with(|chosen| {
                        let mut all = chosen.take();
                        all.push(change);
                        chosen.set(all);
                    });
                    screen.update(|s| {
                        if matches!(change, AppearanceChange::KumoRate(_)) {
                            s.appearance_saving.kumo_rate = true;
                        } else {
                            s.appearance_error.look = true;
                        }
                    });
                }
            },
            |_, _| {},
            (|| true, |_| {}),
        )
    }
}

thread_local! {
    static CONFIRMED: std::cell::RefCell<Vec<(u64, Models)>> = const { std::cell::RefCell::new(Vec::new()) };
    static PRIVACY_PRESSES: std::cell::RefCell<Vec<(u64, PrivacyPress)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The shared Settings content on Privacy, in a build that may send a confirmation, recording
/// what the final button hands on; `OFFLINE` has no connection and no settings view, and `DEBT`
/// is the brain's cleanup readout: 0 none, 1 old copies still on disk, 2 the purge is done.
struct OfferedPrivacy<const OFFLINE: bool = false, const DEBT: u8 = 0>;

impl<const OFFLINE: bool, const DEBT: u8> Component for OfferedPrivacy<OFFLINE, DEBT> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::erase::Screen;
        use crate::platform::settings_view;
        use kumochi_shell_core::runs::EraseStatus;
        let settings = Settings {
            screen: signal(Screen {
                status: EraseStatus::Available,
                link: if OFFLINE {
                    kumochi_shell_core::link::LinkState::Reconnecting
                } else {
                    kumochi_shell_core::link::LinkState::Connected
                },
                offered: true,
                opening: Some(7),
                appearance_generation: (!OFFLINE).then_some(1),
                assistant: "Kumo".to_owned(),
                privacy: std::sync::Arc::new(PrivacyDisplay {
                    show_screen: Preference {
                        choice: Some(true),
                        ..Preference::default()
                    },
                    cleanup_pending: match DEBT {
                        0 => None,
                        1 => Some(true),
                        _ => Some(false),
                    },
                    ..PrivacyDisplay::default()
                }),
                ..Screen::default()
            }),
            ..Settings::new(crate::platform::shortcut_section)
        };
        let row = signal(None);
        settings_view::content(
            settings,
            || Section::Privacy,
            row,
            (px(160.0), settings_view::section_refs()),
            move |target| {
                // A Settings link asks for its row; this fixture asks when Privacy is picked.
                if target == Section::Privacy {
                    row.set(Some(Row::ShowScreen));
                }
            },
            |generation, press| {
                if let settings_view::PreferencePress::Privacy(press) = press {
                    PRIVACY_PRESSES.with(|all| all.borrow_mut().push((generation, press)));
                }
            },
            |opening, models| {
                CONFIRMED.with(|c| c.borrow_mut().push((opening, models)));
            },
            (|| true, |_| {}),
        )
    }
}

pub(super) fn labelled(items: &[MountItem], label: &str) -> NodeId {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some(label)
                    && props.accessibility.role != AccessibilityRole::AlertDialog =>
            {
                Some(*id)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no control labelled {label}"))
}

/// The final press hands on the checkbox as it stood, though the press closes the dialog that
/// showed it.
#[test]
fn the_final_delete_press_hands_on_the_checkbox_as_it_stood() {
    CONFIRMED.with(|c| c.borrow_mut().clear());
    let (mut core, mut items) = mount::<OfferedPrivacy>();
    let press = |core: &mut Core<TextEngine>, node| {
        assert!(core.component_event(
            node,
            EventKind::Press,
            &EventPayload::Press(PressEvent {
                clicks: 1,
                ..PressEvent::default()
            })
        ));
    };
    press(&mut core, labelled(&items, "Delete everything, Delete…"));
    items.extend(core.commit().expect("the dialog opens").items);
    let checkbox = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.role == AccessibilityRole::Checkbox =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("the dialog's one checkbox");
    press(&mut core, checkbox);
    items.extend(core.commit().map_or_default(|batch| batch.items));
    let role = |node| {
        items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == node => Some(props.accessibility.role),
            _ => None,
        })
    };
    let confirm = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == "Delete everything" => Some(*id),
            _ => None,
        })
        .find_map(|text| {
            path_from_root(&items, text)
                .into_iter()
                .rev()
                .find(|&node| role(node) == Some(AccessibilityRole::Button))
        })
        .expect("the dialog's final button");
    press(&mut core, confirm);
    let _closed = core.commit();
    assert_eq!(
        CONFIRMED.with(|c| c.borrow().clone()),
        [(7, Models::Remove)]
    );
}

#[test]
fn the_erase_dialog_separates_groups_more_than_related_lines() {
    let (mut core, mut items) = mount::<OfferedPrivacy>();
    core.set_environment(Environment {
        window: Size::new(Points(520.0), Points(600.0)),
        os: Os::Windows,
        ..Environment::default()
    });
    core.set_tree_order_tracking(true);
    assert!(core.component_event(
        labelled(&items, "Delete everything, Delete…"),
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            clicks: 1,
            ..PressEvent::default()
        })
    ));
    items.extend(core.commit().expect("the dialog opens").items);

    let role = |role| {
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props } if props.accessibility.role == role => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no mounted control with role {role:?}"))
    };
    let dialog = role(AccessibilityRole::AlertDialog);
    let checkbox = role(AccessibilityRole::Checkbox);
    let body = items
        .iter()
        .find_map(|item| match item {
            MountItem::Create {
                id,
                kind: nsh_core::ViewKind::Scroll,
            } if path_from_root(&items, *id).contains(&dialog) => Some(*id),
            _ => None,
        })
        .expect("the alert dialog's scrolling body");
    let order = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::TreeOrder(order) => Some(order),
            _ => None,
        })
        .expect("the mounted tree order");
    let blocks: [NodeId; 8] = order
        .iter()
        .copied()
        .filter(|&node| {
            let path = path_from_root(&items, node);
            path.contains(&body)
                && (node == checkbox
                    || (!path.contains(&checkbox)
                        && items.iter().any(|item| {
                            matches!(item, MountItem::Create { id, kind: nsh_core::ViewKind::Text } if *id == node)
                        })))
        })
        .collect::<Vec<_>>()
        .try_into()
        .expect("four removal lines, what stays, the checkbox, its help, and the warning");
    assert_eq!(
        blocks[5], checkbox,
        "the model choice comes after what stays"
    );

    let lines = blocks.map(|node| {
        let height = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Frame { id, frame } if *id == node => Some(frame.size.height.0),
                _ => None,
            })
            .expect("dialog body block laid out");
        let y = top(&items, node);
        (y, y + height)
    });
    let gaps = std::array::from_fn::<_, 7, _>(|i| Points(lines[i + 1].0 - lines[i].1));
    assert_eq!(gaps, [4.0, 4.0, 4.0, 12.0, 12.0, 8.0, 12.0].map(Points));
}

#[test]
fn a_save_refusal_announces_the_error_without_replacing_the_appearance_control() {
    let (mut core, items) = mount::<BareSettings>();
    let radio = appearance_radio(&items, "Dusk");
    assert!(core.component_event(radio, EventKind::Focus, &EventPayload::None));
    activate_tab(&mut core, radio);
    let updated = core.commit().expect("the save refusal is shown");
    assert!(updated.items.iter().any(|item| matches!(
        item, MountItem::ViewProps { props, .. }
            if props.accessibility.live_region == nsh_core::LiveRegion::Polite
    )));
    assert!(core.listens(radio, EventKind::Press), "same Look control");
}

#[test]
fn each_theme_choice_is_a_card_whose_edge_follows_its_radio() {
    use nsh_core::Checked;
    /// Day's `primary` and `border` (12% of its foreground), the look a fresh core draws.
    const DAY_PRIMARY: u32 = 0x4F48_C9FF;
    const DAY_BORDER: u32 = 0x1B1A_2B1F;
    /// Dusk's and Day's `background`.
    const DUSK_PANEL: u32 = 0x1413_1CFF;
    const DAY_PANEL: u32 = 0xFAF9_FFFF;
    let (_core, items) = mount::<BareSettings>();
    let mut seen = Vec::new();
    for label in ["Match system", "Dusk", "Day"] {
        let radio = appearance_radio(&items, label);
        let checked = items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == radio => props.accessibility.state.checked,
            _ => None,
        });
        let card = appearance_card(&items, radio);
        let hidden = items.iter().rev().any(|item| {
            matches!(item, MountItem::ViewProps { id, props }
                if *id == card && props.accessibility.hidden)
        });
        let edge = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == card => {
                    Some((style.borders.widths.top, style.borders.colors[0].0))
                }
                _ => None,
            })
            .expect("the card's style");
        seen.push((label, checked, hidden, edge));
    }
    assert_eq!(
        seen,
        [
            (
                "Match system",
                Some(Checked::True),
                true,
                (Points(2.0), DAY_PRIMARY)
            ),
            (
                "Dusk",
                Some(Checked::False),
                true,
                (Points(2.0), DAY_BORDER)
            ),
            ("Day", Some(Checked::False), true, (Points(2.0), DAY_BORDER)),
        ]
    );

    // Each picture's panel is its own look's `background`, whatever look shows the cards.
    let panels = |label: &str| {
        let mut under = vec![appearance_radio(&items, label)];
        let mut fills = Vec::new();
        while let Some(node) = under.pop() {
            for item in &items {
                match item {
                    MountItem::Insert { parent, child, .. } if *parent == node => {
                        under.push(*child);
                    }
                    MountItem::ViewStyle { id, style } if *id == node => {
                        let fill = style.background_color.0;
                        if [DUSK_PANEL, DAY_PANEL].contains(&fill) {
                            fills.push(fill);
                        }
                    }
                    _ => {}
                }
            }
        }
        fills.sort_unstable();
        fills
    };
    assert_eq!(panels("Match system"), [DUSK_PANEL, DAY_PANEL]);
    assert_eq!(panels("Dusk"), [DUSK_PANEL]);
    assert_eq!(panels("Day"), [DAY_PANEL]);
}

#[test]
fn an_appearance_card_dims_while_its_choice_cant_be_made() {
    let style = |items: &[MountItem]| {
        let card = appearance_card(items, appearance_radio(items, "Dusk"));
        items.iter().rev().find_map(|item| match item {
            MountItem::ViewStyle { id, style } if *id == card => Some(style.opacity),
            _ => None,
        })
    };
    let (_core, offline) = mount::<BareSettings<true>>();
    let (_core, online) = mount::<BareSettings>();
    assert_eq!((style(&offline), style(&online)), (Some(0.5), Some(1.0)));
}

/// The card of appearance radio `radio`: its first child.
fn appearance_card(items: &[MountItem], radio: NodeId) -> NodeId {
    items
        .iter()
        .find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *parent == radio => Some(*child),
            _ => None,
        })
        .expect("the radio's first child, its card")
}

fn appearance_radio(items: &[MountItem], label: &str) -> NodeId {
    let text = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == label => Some(*id),
            _ => None,
        })
        .expect("radio label");
    path_from_root(items, text)
        .into_iter()
        .rev()
        .find(|node| {
            items.iter().any(|item| {
                matches!(
                    item, MountItem::ViewProps { id, props }
                        if id == node && props.accessibility.role == AccessibilityRole::Radio
                )
            })
        })
        .expect("radio control")
}

/// The frame-rate dropdown's trigger, and what it is disabled and heard as, as last committed.
fn rate_dropdown(items: &[MountItem]) -> (NodeId, bool, Option<String>) {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some("Kumo’s frame rate") =>
            {
                let value = props.accessibility.value.as_ref();
                Some((
                    *id,
                    props.accessibility.state.disabled,
                    value.and_then(|v| v.text.as_deref()).map(str::to_owned),
                ))
            }
            _ => None,
        })
        .expect("the frame-rate dropdown")
}

#[test]
fn the_rate_dropdown_shows_saving_and_keeps_the_confirmed_choice_until_the_reply() {
    let (mut core, mut items) = mount::<BareSettings<false, true>>();
    let (trigger, disabled, value) = rate_dropdown(&items);
    assert_eq!((disabled, value.as_deref()), (false, Some("Balanced")));
    let notes = items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == trigger => {
                props.accessibility.described_by
            }
            _ => None,
        })
        .expect("the rate's notes describe it");
    let described: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Text { id, text, .. }
                if !text.text.is_empty() && path_from_root(&items, *id).contains(&notes) =>
            {
                Some(&*text.text)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        described,
        ["Balanced draws every refresh when Kumo has your attention, about 30 otherwise"]
    );
    assert!(core.component_event(trigger, EventKind::Focus, &EventPayload::None));
    items.extend(core.commit().expect("the trigger takes the focus").items);
    // Typeahead on the focused, closed trigger picks without opening the list.
    let binding = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Keymap(map) => match map.find_typed(
                ROOT_ID,
                "u",
                Modifiers::default(),
                KeyFocus::default(),
                false,
                false,
            ) {
                KeyMatch::Fire(id) => Some(id),
                _ => None,
            },
            _ => None,
        })
        .expect("the focused trigger takes typeahead");
    assert!(core.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Map(vec![
            ("id", PayloadValue::Number(f64::from(binding))),
            ("text", PayloadValue::Str("u".into())),
        ])
    ));
    items.extend(core.commit().expect("render the pending rate save").items);
    assert_eq!(
        CHOSEN.take(),
        [AppearanceChange::KumoRate(KumoRate::Uncapped)]
    );
    let (_, disabled, value) = rate_dropdown(&items);
    assert_eq!((disabled, value.as_deref()), (true, Some("Balanced")));
    assert!(items.iter().any(|item| matches!(
        item, MountItem::Text { text, .. } if text.text == "Saving…"
    )));
}

#[test]
fn the_sidebar_lists_the_sections_in_paper_s_order() {
    let (_, items) = mount::<BareSettings>();
    let tabs: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Text { text, .. } => Some(&*text.text),
            _ => None,
        })
        .take(8)
        .collect();
    assert_eq!(
        tabs,
        [
            "General",
            "Appearance",
            "Connections",
            "Models",
            "Voice",
            "Shortcut",
            "Privacy",
            "About"
        ]
    );
}

#[test]
fn an_offline_rate_row_still_shows_its_saved_choice() {
    let (_, items) = mount::<BareSettings<true, true>>();
    let (_, disabled, value) = rate_dropdown(&items);
    assert_eq!((disabled, value.as_deref()), (true, Some("Uncapped")));
}

#[test]
fn the_panel_window_root_listens_for_an_unfocused_escape() {
    let (core, _) = mount::<PanelWindow>();
    assert!(core.key_interest(ROOT_ID));
}

#[test]
fn the_panel_trail_wakes_on_pointer_entry_and_rests_on_exit() {
    let (mut core, items) = mount::<PanelWindow>();
    let root = items
        .iter()
        .find_map(|item| match item {
            MountItem::Events { id, events } if events.contains(EventKind::MouseEnter) => Some(*id),
            _ => None,
        })
        .expect("panel tracks the pointer");
    assert!(PANEL_REST.get());
    for (event, rest) in [
        (EventKind::MouseEnter, false),
        (EventKind::MouseLeave, true),
        (EventKind::MouseEnter, false),
    ] {
        assert!(core.component_event(
            root,
            event,
            &EventPayload::Mouse(nsh_core::MouseEvent::default())
        ));
        assert_eq!(PANEL_REST.get(), rest);
    }
    next_frame(&mut core);
    assert!(
        PANEL_REST.get(),
        "a missed leave cannot keep the next opening awake"
    );
}

#[test]
fn the_panel_root_only_dismisses_on_plain_unconsumed_escape() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    panel.window_life.set(Some(1));
    panel.opening.set(Some(2));
    panel.admission.set(Admission::Acquiring);
    let mut key = nsh_core::KeyEvent::default();
    key.key = "Escape".into();
    key.modifiers.shift = true;
    panel.control_escape(1, &key);
    assert!(reports.is_empty(), "Shift+Escape belongs to the control");
    key.modifiers.shift = false;
    key.default_prevented = true;
    panel.control_escape(1, &key);
    assert!(reports.is_empty(), "the control already handled Escape");
    key.default_prevented = false;
    panel.control_escape(1, &key);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Escape(2)))
    ));
}

pub(super) fn tab_node(items: &[MountItem], label: &str) -> NodeId {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.role == AccessibilityRole::Tab
                    && props.accessibility.label.as_deref() == Some(label) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("tab mounted")
}

/// A click lands on the tab's label view, which activates the tab.
/// The rest of the engine's turn after an event: its component tasks, then its one commit.
fn turn(core: &mut Core<impl nsh_core::TextEngine>) -> Vec<MountItem> {
    core.run_component_tasks();
    core.commit().map_or_else(Vec::new, |batch| batch.items)
}

/// The engine's next turn, a display frame later.
fn next_frame(core: &mut Core<TextEngine>) -> Vec<MountItem> {
    core.run_frame(nsh_core::time::now());
    turn(core)
}

fn click_tab(core: &mut Core<TextEngine>, items: &[MountItem], name: &str) {
    let tab = tab_node(items, name);
    let label = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. }
                if text.text == name && path_from_root(items, *id).contains(&tab) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("the tab's label");
    let path = path_from_root(items, label);
    let click = PressEvent {
        clicks: 1,
        ..PressEvent::default()
    };
    assert!(core.component_event(
        path[path.len() - 2],
        EventKind::Press,
        &EventPayload::Press(click)
    ));
}

pub(super) fn activate_tab(core: &mut Core<TextEngine>, id: NodeId) {
    assert!(core.component_event(
        id,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default())
    ));
}

#[test]
fn settings_sidebar_reveals_each_section_at_large_text() {
    use nsh_core::{platform::InputModality, tailwind::state::FOCUSED};

    let extent = size(px(520.0), px(480.0));
    let mut core = Core::new(TextEngine::default(), extent);
    core.set_content_culling(true);
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    core.set_font_scale(2.25);
    core.set_environment(Environment {
        font_scale: 2.25,
        ..shown_at(Os::Windows, extent, 1.0)
    });
    core.mount_root(&Root::new::<MountedPanel<true>>(|| ()));
    let mut items = turn(&mut core);
    activate_tab(&mut core, tab_node(&items, "Settings"));
    items.extend(turn(&mut core));
    let scroll = path_from_root(&items, tab_node(&items, "General"))
        .into_iter()
        .find_map(|node| {
            items.iter().rev().find_map(|item| match item {
                MountItem::ScrollContent { id, size } if *id == node => {
                    Some((node, size.height - frame_of(&items, node).size.height))
                }
                _ => None,
            })
        });
    let panel = nsh_core::Bounds::new(point(px(0.0), px(0.0)), extent);
    let ring = px(2.0 * kumochi_shell_core::button::RING);
    for name in [
        "General",
        "Appearance",
        "Connections",
        "Models",
        "Voice",
        "Shortcut",
        "Privacy",
        "About",
    ] {
        let tab = tab_node(&items, name);
        let target = reveal_settings_tab(&mut core, scroll, panel, tab, px(0.0), name, ring);
        assert!(core.component_event(
            tab,
            EventKind::Press,
            &EventPayload::Press(PressEvent {
                page_position: target.center(),
                clicks: 1,
                ..Default::default()
            })
        ));
        items.extend(turn(&mut core));
        let selected = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == tab => Some(props),
                _ => None,
            })
            .expect("the selected tab stays mounted");
        assert!(selected.accessibility.state.selected && selected.focus_stop(true));
        core.set_input_modality(InputModality::Keyboard);
        core.set_states(tab, FOCUSED);
        items.extend(turn(&mut core));
        assert_eq!(
            items.iter().rev().find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == tab =>
                    Some(style.outline.is_visible()),
                _ => None,
            }),
            Some(true),
            "{name} draws the keyboard focus ring"
        );
        for from in [px(0.0), scroll.map_or(px(0.0), |(_, end)| end)] {
            reveal_settings_tab(&mut core, scroll, panel, tab, from, name, ring);
        }
        core.set_states(tab, 0);
        items.extend(next_frame(&mut core));
    }
}

fn reveal_settings_tab(
    core: &mut Core<TextEngine>,
    scroll: Option<(NodeId, Points)>,
    panel: nsh_core::Bounds<Points>,
    tab: NodeId,
    offset: Points,
    name: &str,
    ring: Points,
) -> nsh_core::Bounds<Points> {
    let bounds = |core: &Core<TextEngine>, node| {
        let m = core.measure(node).expect("the mounted tab has a frame");
        nsh_core::Bounds::new(m.page, m.frame.size)
    };
    let mut clip = panel;
    if let Some((id, end)) = scroll {
        clip = bounds(core, id);
        core.set_scroll_offset(id, point(px(0.0), offset), 0);
        let target = bounds(core, tab);
        let delta = nsh_core::scroll::reveal_focus_delta(
            target.top() - clip.top(),
            target.bottom() - clip.top(),
            clip.size.height,
        );
        core.set_scroll_offset(id, point(px(0.0), (offset + delta).clamp(px(0.0), end)), 0);
    }
    let target = bounds(core, tab);
    assert!(
        target.top() - ring >= clip.top() && target.bottom() + ring <= clip.bottom(),
        "{name} and its focus ring must fit the visible clip; tab {target:?}, clip {clip:?}",
    );
    target
}

#[test]
fn the_panel_and_bare_settings_offer_the_shortcut_controls() {
    fn offers_the_shortcut(mut core: Core<TextEngine>, items: &[MountItem]) {
        activate_tab(&mut core, tab_node(items, "Shortcut"));
        let section = core.commit().expect("Shortcut section opened");
        assert!(shortcut_try_label(&section.items).is_some());
    }
    let (mut panel, mut panel_items) = mount_panel::<true>();
    activate_tab(&mut panel, tab_node(&panel_items, "Settings"));
    panel_items.extend(panel.commit().expect("panel Settings opened").items);
    offers_the_shortcut(panel, &panel_items);
    let (core, items) = mount::<BareSettings>();
    offers_the_shortcut(core, &items);
}

fn shortcut_try_label(items: &[MountItem]) -> Option<NodeId> {
    items.iter().find_map(|item| match item {
        MountItem::Text { id, text, .. } if text.text == "Try it here" => Some(*id),
        _ => None,
    })
}

fn mounted_dusk_shortcut() -> Vec<MountItem> {
    let (mut core, items) = mount::<BareSettings>();
    core.set_appearance(crate::ui::theme::appearance(
        kumochi_protocol::message::Look::Dusk,
    ));
    activate_tab(&mut core, tab_node(&items, "Shortcut"));
    core.commit().expect("Dusk Shortcut opened").items
}

#[test]
fn shortcut_editor_status_uses_the_dusk_foreground() {
    use kumochi_shell_core::strings::Text;

    let strings = catalog();
    let status = if crate::platform::shortcut::keys_wired() {
        strings.get(Text::ShortcutUnverified)
    } else {
        strings.with_app(Text::ShortcutUnwired)
    };
    let items = mounted_dusk_shortcut();
    let text = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { text, .. } if text.text == status => Some(text),
            _ => None,
        })
        .expect("shortcut status");
    assert_eq!(text.spans[0].style.color.0, 0xF5F3_FFFF);
}

#[test]
fn shortcut_editor_exposes_the_focusable_pad_as_a_named_group() {
    let items = mounted_dusk_shortcut();
    let pad = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { props, .. }
                if props.accessibility.role == AccessibilityRole::Group
                    && props.accessibility.label.as_deref() == Some("Shortcut") =>
            {
                Some(props)
            }
            _ => None,
        })
        .expect("named shortcut pad before a Settings reply");
    let wired = crate::platform::shortcut::keys_wired();
    assert_eq!(pad.focus_stop(false), wired);
    assert_eq!(
        items.iter().any(|item| matches!(
            item,
            MountItem::Text { text, .. } if text.text == "Other apps can still respond to these keys."
        )),
        wired
    );
}

#[test]
fn shortcut_editor_dims_the_disabled_save_action() {
    let items = mounted_dusk_shortcut();
    let (label, text) = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == "Save shortcut" => Some((*id, text)),
            _ => None,
        })
        .expect("save control label");
    let path = path_from_root(&items, label);
    let fill = items.iter().rev().find_map(|item| match item {
        MountItem::ViewStyle { id, style }
            if path.contains(id) && style.background_color.0 & 0xff != 0 =>
        {
            Some(style.background_color.0)
        }
        _ => None,
    });
    assert_eq!((text.spans[0].style.color.0, fill), (0x7A77_8FFF, None));
}

#[test]
fn leaving_panel_settings_unmounts_the_shortcut_editor() {
    let (mut core, mut items) = mount_panel::<true>();
    let settings = tab_node(&items, "Settings");
    let chat = tab_node(&items, "Chat");
    activate_tab(&mut core, settings);
    items.extend(core.commit().expect("panel Settings opened").items);
    activate_tab(&mut core, tab_node(&items, "Shortcut"));
    let section = core.commit().expect("Shortcut section opened");
    let first = shortcut_try_label(&section.items).expect("shortcut practice control mounted");
    let path = path_from_root(&section.items, first);

    activate_tab(&mut core, chat);
    let left = core.commit().expect("Chat selected");
    assert!(
        left.items
            .iter()
            .any(|item| matches!(item, MountItem::Delete { id } if path.contains(id)))
    );
    assert_eq!(shortcut_try_label(&left.items), None);

    activate_tab(&mut core, settings);
    let returned = core.commit().expect("panel Settings reopened");
    let next = shortcut_try_label(&returned.items).expect("shortcut practice control remounted");
    assert_ne!(next, first);
}

pub(super) fn path_from_root(items: &[MountItem], id: NodeId) -> Vec<NodeId> {
    let mut path = vec![id];
    while let Some(parent) = items.iter().rev().find_map(|item| match item {
        MountItem::Insert { parent, child, .. } if Some(child) == path.last() => Some(*parent),
        _ => None,
    }) {
        path.push(parent);
    }
    path.reverse();
    path
}

#[test]
fn the_header_precedes_the_composer_in_the_mounted_focus_tree() {
    let (_core, items) = mount_panel::<true>();
    let header = path_from_root(&items, tab_node(&items, "Chat"));
    let composer = path_from_root(&items, labelled(&items, "Message Kumo"));
    let common = header
        .iter()
        .zip(&composer)
        .take_while(|(a, b)| a == b)
        .count();
    let parent = header[common - 1];
    let mut children = Vec::new();
    for item in items {
        if let MountItem::Insert {
            parent: owner,
            child,
            before,
        } = item
            && owner == parent
        {
            let at = before
                .and_then(|next| children.iter().position(|id| *id == next))
                .unwrap_or(children.len());
            children.insert(at, child);
        }
    }
    assert_eq!(children.first(), Some(&header[common]));
    assert_eq!(children.get(1), Some(&composer[common]));
}

#[test]
fn only_the_active_body_is_exposed_to_a_screen_reader() {
    let (mut core, items) = mount_panel::<true>();
    let field = path_from_root(&items, labelled(&items, "Message Kumo"));
    let appearance = path_from_root(&items, tab_node(&items, "Appearance"));
    let hidden = |path: &[NodeId], batches: &[MountItem]| {
        path.iter().any(|node| {
            batches.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if id == node => {
                    Some(props.accessibility.hidden)
                }
                _ => None,
            }) == Some(true)
        })
    };
    assert!(!hidden(&field, &items), "Chat starts exposed");
    assert!(
        hidden(&appearance, &items),
        "inactive Settings is not exposed"
    );
    let settings = tab_node(&items, "Settings");
    let mut mounted = items;
    activate_tab(&mut core, settings);
    mounted.extend(core.commit().expect("Settings selected").items);
    assert!(hidden(&field, &mounted), "inactive Chat is not exposed");
    assert!(!hidden(&appearance, &mounted), "active Settings is exposed");
}

/// Picking another section tells the pump, which ends a permission handoff the section began;
/// pressing the shown section's tab again says nothing. Mutation: send nothing on a section change.
#[test]
fn picking_another_section_dismisses_a_permission_handoff() {
    use crate::platform::shell::GrantPress;

    let (mut core, items) = mount::<BareSettings>();
    GRANT_PRESSES.take();
    let press = |core: &mut Core<TextEngine>, label| {
        assert!(core.component_event(
            tab_node(&items, label),
            EventKind::Press,
            &EventPayload::Press(PressEvent {
                clicks: 1,
                ..PressEvent::default()
            })
        ));
        core.commit().expect("the section shown");
        GRANT_PRESSES
            .take()
            .into_iter()
            .filter(|(_, press)| *press == GrantPress::Dismissed)
            .collect::<Vec<_>>()
    };
    assert_eq!(press(&mut core, "Appearance"), [], "already shown");
    assert_eq!(press(&mut core, "Privacy"), [(1, GrantPress::Dismissed)]);
}

/// A section changed from elsewhere, as Chat's Open Connections does without the sidebar, ends a
/// permission handoff the same way. Mutation: send the end only on a sidebar press.
#[test]
fn a_section_opened_from_elsewhere_dismisses_a_permission_handoff() {
    use crate::platform::shell::GrantPress;

    let (mut core, _) = mount::<BareSettings>();
    GRANT_PRESSES.take();
    let moves = SECTION_MOVES.take().expect("the section's mover");
    assert!(moves.try_send(Section::Connections).is_ok());
    core.run_component_tasks();
    core.commit().expect("Connections shown");
    assert_eq!(GRANT_PRESSES.take(), [(1, GrantPress::Dismissed)]);
}

#[test]
fn a_sidebar_press_moves_the_single_focus_stop_off_the_former_section() {
    let (mut panel, mut items) = mount_panel::<true>();
    activate_tab(&mut panel, tab_node(&items, "Settings"));
    items.extend(panel.commit().expect("Settings selected").items);
    moves_the_focus_stop(panel, items);
    let (core, items) = mount::<BareSettings>();
    moves_the_focus_stop(core, items);
}

fn moves_the_focus_stop(mut core: Core<TextEngine>, mut items: Vec<MountItem>) {
    let previous = tab_node(&items, "Appearance");
    let selected = tab_node(&items, "Privacy");
    assert!(core.component_event(previous, EventKind::Focus, &EventPayload::None));
    assert!(core.component_event(
        selected,
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            clicks: 1,
            ..PressEvent::default()
        })
    ));
    let batch = core.commit().expect("Privacy selected").items;
    assert!(batch.iter().any(|item| matches!(
        item, MountItem::Command { id, command: Command::Focus } if *id == selected
    )));
    items.extend(batch);
    let stop = |node| {
        items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == node => Some(props.focus_stop(true)),
            _ => None,
        })
    };
    assert_eq!((stop(previous), stop(selected)), (Some(false), Some(true)));
}

#[test]
fn tabs_are_disabled_and_take_no_focus_during_arrival() {
    let (_core, items) = mount_panel::<false>();
    for label in ["Chat", "Tasks", "Settings"] {
        let tab = tab_node(&items, label);
        let props = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == tab => Some(props),
                _ => None,
            })
            .expect("tab properties");
        assert!(props.accessibility.state.disabled, "{label} is enabled");
        assert!(!props.focus_stop(true), "{label} can take focus");
    }
}

#[test]
fn a_tabs_entire_pointer_target_is_clickable_without_an_extra_tab_stop() {
    let (_core, items) = mount_panel::<true>();
    let tab = tab_node(&items, "Chat");
    let pointer = items
        .iter()
        .find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *parent == tab => Some(*child),
            _ => None,
        })
        .expect("pointer target inside the roving tab");
    let frame = |node| {
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Frame { id, frame } if *id == node => Some(*frame),
                _ => None,
            })
            .expect("target laid out")
    };
    assert_eq!(frame(pointer).origin, nsh_core::Point::default());
    assert_eq!(frame(pointer).size, frame(tab).size, "padding is clickable");
    assert!(items.iter().rev().any(|item| matches!(
        item, MountItem::ViewProps { id, props } if *id == pointer && !props.focus_stop(true)
    )));
}

#[test]
fn ctrl_comma_focuses_the_settings_section_from_every_tab() {
    for start in ["Chat", "Tasks", "Settings"] {
        let (mut core, initial) = mount_panel::<true>();
        let settings = tab_node(&initial, "Settings");
        let appearance = tab_node(&initial, "Appearance");
        let shortcut = Keystroke::parse("ctrl+,", Os::Windows).expect("a Windows shortcut");
        let binding = initial
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Keymap(map) => match map.find(shortcut, start == "Chat", false) {
                    KeyMatch::Fire(id) => Some(id),
                    _ => None,
                },
                _ => None,
            })
            .expect("Ctrl+, is available even while the composer is focused");
        if start != "Chat" {
            activate_tab(&mut core, tab_node(&initial, start));
            core.commit().expect("selected starting tab");
        }
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(f64::from(binding)))
        ));
        let next = core.commit().expect("selected Settings");
        if start != "Settings" {
            assert!(
                next.items.iter().any(|item| matches!(
                    item, MountItem::ViewProps { id, props }
                        if *id == settings && props.accessibility.state.selected
                )),
                "from {start}"
            );
        }
        assert!(
            next.items.iter().any(|item| matches!(
                item, MountItem::Command { id, command: Command::Focus } if *id == appearance
            )),
            "Ctrl+, must focus the current section from {start}"
        );
    }
}

/// Fires what `keys` is bound to now, returning what the page does about it.
fn fire_keys(
    core: &mut Core<TextEngine>,
    items: &mut Vec<MountItem>,
    keys: &str,
) -> Vec<MountItem> {
    let stroke = Keystroke::parse(keys, Os::Windows).expect("a shortcut");
    let binding = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Keymap(map) => Some(map),
            _ => None,
        })
        .and_then(|map| map.find(stroke, false, false).fired())
        .unwrap_or_else(|| panic!("{keys} is bound"));
    assert!(core.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(f64::from(binding)))
    ));
    let next = core.commit().map_or_default(|batch| batch.items);
    items.extend(next.iter().cloned());
    next
}

/// Every section scrolls in one kept page, so one gone to from another's end shows its top, and a
/// change made inside a section leaves the page where it is. Mutations: drop the scroll; scroll at
/// every change the section shows.
#[test]
fn a_settings_section_gone_to_from_anothers_end_opens_at_its_top() {
    let extent = size(px(720.0), px(300.0));
    let (mut core, mut items) = mount_at::<BareSettings<false, true>>(Os::Windows, extent, 1.0);
    let moves = SECTION_MOVES.take().expect("the settings mounted");
    let tab = path_from_root(&items, tab_node(&items, "General"));
    let page = |items: &[MountItem]| {
        (items.iter().rev())
            .find_map(|item| match item {
                MountItem::ScrollContent { id, size } if !tab.contains(id) => {
                    Some((*id, size.height - frame_of(items, *id).size.height))
                }
                _ => None,
            })
            .expect("the section scrolls")
    };
    let to_top = |next: &[MountItem], page: NodeId| {
        next.iter().any(|item| {
            matches!(item, MountItem::Command { id, command: Command::ScrollTo { y, .. } }
                if *id == page && *y == px(0.0))
        })
    };
    for section in [Section::Privacy, Section::Voice, Section::Appearance] {
        let (id, end) = page(&items);
        assert!(end > px(0.0), "the page before {section:?} is long enough");
        core.set_scroll_offset(id, point(px(0.0), end), u32::MAX);
        moves.try_send(section).expect("the settings are mounted");
        let next = turn(&mut core);
        assert!(to_top(&next, id), "{section:?} opens at its top");
        items.extend(next);
    }
    let (id, end) = page(&items);
    core.set_scroll_offset(id, point(px(0.0), end), u32::MAX);
    let day = appearance_radio(&items, "Day");
    activate_tab(&mut core, day);
    let next = turn(&mut core);
    assert_eq!(CHOSEN.take().len(), 1, "the choice was made");
    assert!(!to_top(&next, id), "a choice leaves the page where it is");
}

#[test]
fn ctrl_tab_steps_through_the_settings_sections_and_wraps() {
    let (mut core, mut items) = mount_panel::<true>();
    let focused = |next: &[MountItem]| {
        next.iter().find_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Focus,
            } => Some(*id),
            _ => None,
        })
    };
    assert_eq!(
        focused(&fire_keys(&mut core, &mut items, "ctrl+tab")),
        None,
        "Chat shows"
    );

    activate_tab(&mut core, tab_node(&items, "Settings"));
    items.extend(core.commit().expect("Settings").items);
    for (keys, section) in [
        ("ctrl+tab", "Connections"),
        ("ctrl+shift+tab", "Appearance"),
        ("ctrl+shift+tab", "General"),
        ("ctrl+shift+tab", "About"),
        ("ctrl+tab", "General"),
    ] {
        let next = fire_keys(&mut core, &mut items, keys);
        let tab = tab_node(&items, section);
        assert_eq!(focused(&next), Some(tab), "{keys} to {section}");
        assert!(
            next.iter().any(|item| matches!(
                item,
                MountItem::ViewProps { id, props }
                    if *id == tab && props.accessibility.state.selected
            )),
            "{section} shows"
        );
    }
}

#[test]
fn switching_tabs_keeps_the_edited_field_mounted() {
    let (mut core, initial) = mount_panel::<true>();
    let input = initial
        .iter()
        .find_map(|item| match item {
            MountItem::Input { id, .. } => Some(*id),
            _ => None,
        })
        .expect("a composer");
    let draft = "a draft";
    core.input_changed(input, draft, 1);
    assert!(core.component_event(
        input,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: draft.into(),
            count: 1,
            stamp: core.input_stamp(input),
            splice: None,
        }
    ));
    for tab in ["Tasks", "Settings", "Chat"] {
        let id = tab_node(&initial, tab);
        activate_tab(&mut core, id);
        let next = core.commit().expect("a tab switch");
        assert!(
            next.items.iter().any(|item| matches!(
                item, MountItem::ViewProps { id: changed, props }
                    if *changed == id && props.accessibility.state.selected
            )),
            "{tab} selected"
        );
        assert!(
            !next.items.iter().any(|item| matches!(
                item, MountItem::Remove { id } | MountItem::Delete { id } if *id == input
            )),
            "{tab} detached the edited field"
        );
        assert!(
            !next.items.iter().any(|item| matches!(
                item, MountItem::InputValue { id, text, .. } if *id == input && text != draft
            )),
            "{tab} replaced the draft"
        );
    }
}

#[test]
fn a_window_ref_without_a_show_refuses_once_and_does_not_revive() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    let now = Instant::now();
    let (arrival, stopped) = panel.begin(1, now);
    panel.window_life.set(Some(1));
    // The framework's app-root ref has no platform window and ignores close requests.
    panel
        .window
        .replace(Some(nsh_core::element::desktop::main_window()));
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
        pin!(panel.await_arrival(1, stopped, ready(()))).poll(&mut cx),
        Poll::Ready(())
    );
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Refused(1)))
    ));
    assert!(panel.window.borrow().is_none() && panel.window_life.get().is_none());
    assert!(
        !arrival.live(now),
        "even a native call already queued is fenced"
    );
    let (next, cancelled) = panel.begin(2, now);
    panel.open(1, None);
    panel.finish(1, TypingEvent::Activated(1), now);
    assert!(reports.is_empty() && next.live(now));
    panel.finish(2, TypingEvent::Activated(2), now);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Activated(2)))
    ));
    assert_eq!(
        pin!(panel.await_arrival(2, cancelled, pending())).poll(&mut cx),
        Poll::Ready(())
    );
    assert!(reports.is_empty(), "activation cancelled the timeout");
    let (late, _stopped) = panel.begin(3, now);
    panel.finish(3, TypingEvent::Activated(3), late.due);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Refused(3)))
    ));
}

#[test]
fn hiding_or_refusing_a_reopen_keeps_the_mounted_field_and_fences_late_focus() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    for refused_first in [false, true] {
        let (send, reports) = async_channel::unbounded();
        let panel = Panel::new(send, Owner::detached());
        let now = Instant::now();
        panel.window_life.set(Some(1));
        panel
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));

        let (opening, _stopped) = panel.begin(2, now);
        assert!(opening.live(now));
        if refused_first {
            panel.finish(2, TypingEvent::Refused(2), now);
            assert!(matches!(
                reports.try_recv(),
                Ok(NativeEvent::Typing(TypingEvent::Refused(2)))
            ));
        }
        assert!(
            panel
                .end_opening(&TypingAsk::Hide {
                    opening: 2,
                    restore: false
                })
                .is_some()
        );
        assert!(
            !opening.live(now),
            "the pending native activation is fenced"
        );

        let (reopened, _reopened_stopped) = panel.begin(3, now);
        panel.finish(2, TypingEvent::Activated(2), now);
        assert!(
            reports.is_empty(),
            "the old activation never focuses the field"
        );
        assert!(reopened.live(now));
        assert_eq!(
            panel.window_life.get(),
            Some(1),
            "draft survives; refused_first={refused_first}"
        );
        assert!(panel.window.borrow().is_some());
    }
}

/// The dock's confirmed geometry for `opening` on a work area at `scale`.
fn panel_at(
    opening: u64,
    area: impl Into<kumochi_shell_core::presence::geometry::peek::DockArea>,
    scale: f32,
) -> DockGeometry {
    DockGeometry {
        panel: Some(opening),
        ..DockGeometry::new(Position::TopCenter, area, scale, None).expect("the area fits a dock")
    }
}

struct PanelWithoutModel<const LOCAL_DRAFT: bool, const REDOCK: bool>;

#[derive(Clone, PartialEq, nsh_core::element::Props)]
struct PanelWithoutModelProps {
    task: Option<String>,
    card: bool,
    stopped: bool,
}

thread_local! {
    static RECOVERY_BOX: std::cell::Cell<Option<(Sender<Told>, async_channel::Receiver<NativeEvent>)>> = const { std::cell::Cell::new(None) };
    static REDOCK: std::cell::Cell<Option<Sender<Redock>>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone, Copy)]
enum Redock {
    Arrive(Option<Tab>),
    Admit,
    ShowRecovery,
    /// The plan's limit failed the newest message.
    PlanUsedUp,
    /// The Tasks tab is on a new task.
    New,
    ReadOlder,
    /// Kumo is writing these words.
    Write(&'static str),
    /// The message came back over an image that can't go any more.
    KeepMessage,
    /// The message came back, as no model on this computer is set up.
    NotSent,
    Offline,
    DeliveryUnknown,
    /// Enter was pressed over that image.
    RefuseSend,
    /// Enter was pressed with nothing connected that could answer.
    NeedModel,
    /// The box's task will be linked to an app.
    LinkApp,
    /// Enter was pressed on an empty name.
    RefuseName,
    /// Sending would stop a working task.
    Ask,
    /// The Tasks tab lists these tasks.
    List(fn() -> crate::platform::shell::chat::tasks::Cards),
}

impl<const LOCAL_DRAFT: bool, const REDOCK: bool> Component
    for PanelWithoutModel<LOCAL_DRAFT, REDOCK>
{
    type Props = PanelWithoutModelProps;
    type Event = NoEvent;

    fn view(
        PanelWithoutModelProps {
            task,
            card,
            stopped,
        }: Self::Props,
        _: Scope<NoEvent>,
    ) -> impl IntoElement {
        use crate::platform::shell::chat::tasks::{Cards, Opened, Stopped, StoppedBy};
        use crate::platform::shell::chat::{Chat, Input};
        use kumochi_protocol::message::{RunId, ThreadId};
        use kumochi_shell_core::tasks::Group;

        let thread = if task.is_some() {
            ThreadId(4)
        } else {
            ThreadId(1)
        };
        let chat = Chat::default();
        chat.fixture_update(|threads, runs| {
            runs.settings(ThreadId(1));
            threads.connected();
            threads.show_for(Some(thread));
        });
        chat.fixture_input(&Input::Enter);
        let starts_with_card = !REDOCK || task.is_some();
        if starts_with_card && card {
            chat.set_connected(kumochi_shell_core::threads::chat::Connected::Nothing);
        }
        let conversation = crate::platform::chat_view::Conversation::new(chat.clone());
        let state = ViewState::with_chat(conversation, None);
        let slot = LOCAL_DRAFT.then(|| {
            let slot = task
                .as_ref()
                .map_or(SlotKey::Kumo, |_| SlotKey::Task(thread));
            (slot, custody_showing(slot).pane())
        });
        state.composer(crate::platform::shell::chat::compose::Composer {
            online: true,
            slot,
            ..Default::default()
        });
        if let Some(title) = task {
            state.show_tasks(Cards {
                open: Opened::Task {
                    id: thread,
                    title,
                    group: Some(Group::Earlier),
                    stopped: stopped.then_some(Stopped {
                        run: RunId(5),
                        by: StoppedBy::Unknown,
                        refused: None,
                    }),
                    app: None,
                },
                ..Cards::default()
            });
        }
        let (natives, reports) = async_channel::unbounded();
        let panel = Panel::make(
            natives,
            Owner::current(),
            None,
            None,
            Some(Settings::new(crate::platform::shortcut_section)),
            state,
        );
        panel.window_life.set(Some(1));
        let field = element_ref();
        panel.field.set(Some(field));
        let now = Instant::now();
        let (_, stopped) = panel.begin(1, now);
        let bodies = panel.bodies(1, field);
        if starts_with_card {
            panel.finish(1, TypingEvent::Activated(1), now);
        }
        if LOCAL_DRAFT {
            let (tell, receipts) = async_channel::unbounded();
            drop(spawn(async move {
                while let Ok(receipt) = receipts.recv().await {
                    state.told(receipt);
                }
            }));
            RECOVERY_BOX.set(Some((tell, reports)));
        }
        if REDOCK {
            self::REDOCK.set(Some(redock_steps(
                panel,
                stopped,
                chat,
                (conversation, state),
                slot,
            )));
        }
        bodies
    }
}

/// Answers the page the chat asked for with one message of `kind`.
fn answer_page(
    chat: &crate::platform::shell::chat::Chat,
    kind: &kumochi_protocol::message::PageEventKind,
) {
    use kumochi_protocol::message::{DataToBrain, DataToShell, EventId, PageEvent, PageOf};

    chat.fixture_update(|threads, _| {
        for asked in threads.requests() {
            if let DataToBrain::PageRequest {
                request,
                page: PageOf::Events { thread, .. },
            } = asked
            {
                let page = DataToShell::Page {
                    request,
                    thread,
                    events: vec![PageEvent {
                        id: EventId(1),
                        created_ms: 0,
                        run: None,
                        kind: kind.clone(),
                        text: "Where does the river go?".into(),
                        cut: false,
                        written: false,
                    }],
                    next: None,
                };
                threads.receive(page, 1);
            }
        }
    });
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm for each thing a test does to the mounted dock"
)]
fn redock_steps(
    panel: Rc<Panel>,
    stopped: async_channel::Receiver<()>,
    chat: crate::platform::shell::chat::Chat,
    (conversation, state): (crate::platform::chat_view::Conversation, ViewState),
    slot: Option<(SlotKey, kumochi_shell_core::custody::Pane)>,
) -> Sender<Redock> {
    let (tell, steps) = async_channel::unbounded();
    drop(spawn(async move {
        let mut opening = 1;
        let mut _stopped = stopped;
        while let Ok(step) = steps.recv().await {
            let now = Instant::now();
            match step {
                Redock::Arrive(tab) => {
                    assert!(
                        panel
                            .end_opening(&TypingAsk::Hide {
                                opening,
                                restore: false,
                            })
                            .is_some()
                    );
                    opening += 1;
                    (_, _stopped) =
                        panel.begin_with_lease(opening, now, None, tab.map(Landing::Tab));
                }
                Redock::Admit => panel.finish(opening, TypingEvent::Activated(opening), now),
                Redock::ReadOlder => conversation.fixture_reads_older(),
                Redock::Write(words) => {
                    use kumochi_protocol::message::{
                        DataToShell, PageEventKind, Phase, RunId, ThreadId,
                    };
                    let (thread, run) = (ThreadId(4), RunId(9));
                    answer_page(&chat, &PageEventKind::User);
                    chat.fixture_update(|_, runs| {
                        runs.apply_state(run, thread, Phase::Answering, None);
                        let delta = words.into();
                        runs.apply_data(DataToShell::AssistantText { run, delta }, 1);
                    });
                    conversation.changed();
                }
                step @ (Redock::KeepMessage | Redock::LinkApp) => {
                    state.composer(crate::platform::shell::chat::compose::Composer {
                        online: true,
                        held: Some(kumochi_shell_core::custody::Why::NotSent),
                        held_for: Some(kumochi_protocol::message::ErrorKey::ImageUnavailable),
                        image: Some(crate::platform::attach_view::tests::refused_image()),
                        app: matches!(step, Redock::LinkApp).then(|| {
                            kumochi_protocol::message::AppName::new("Notes").expect("a name")
                        }),
                        ..Default::default()
                    });
                }
                Redock::Ask => {
                    state.composer(crate::platform::shell::chat::compose::Composer {
                        online: true,
                        slot,
                        asking: Some(crate::platform::shell::chat::compose::Asking {
                            task: Some("Pricing notes".into()),
                            offer: None,
                        }),
                        ..Default::default()
                    });
                }
                Redock::List(cards) => state.show_tasks(cards()),
                Redock::Offline => {
                    state.composer(crate::platform::shell::chat::compose::Composer {
                        online: false,
                        slot,
                        ..Default::default()
                    });
                }
                Redock::DeliveryUnknown => {
                    answer_page(&chat, &kumochi_protocol::message::PageEventKind::User);
                    conversation.changed();
                    state.composer(crate::platform::shell::chat::compose::Composer {
                        online: true,
                        slot,
                        held: Some(kumochi_shell_core::custody::Why::DeliveryUnknown),
                        ..Default::default()
                    });
                }
                Redock::NotSent => {
                    state.composer(crate::platform::shell::chat::compose::Composer {
                        online: true,
                        slot,
                        held: Some(kumochi_shell_core::custody::Why::NotSent),
                        held_for: Some(kumochi_protocol::message::ErrorKey::LocalOff),
                        ..Default::default()
                    });
                }
                Redock::RefuseName => state.renamed(
                    kumochi_protocol::message::ThreadId(4),
                    Some(kumochi_shell_core::strings::Text::RenameEmpty),
                ),
                Redock::RefuseSend => {
                    state.fixture_refuses(kumochi_shell_core::strings::Text::AttachChoose);
                }
                Redock::NeedModel => {
                    state.fixture_refuses(kumochi_shell_core::strings::Text::ChatNoModelTitle);
                }
                Redock::ShowRecovery => {
                    chat.set_connected(kumochi_shell_core::threads::chat::Connected::Nothing);
                    conversation.changed();
                }
                Redock::PlanUsedUp => {
                    use kumochi_protocol::message::{
                        DeliveryProof, HistoryFailure, HistoryFailureCause, PageEventKind,
                    };
                    let connections = panel.settings.expect("the panel's settings").connections;
                    connections.update(|shown| shown.can_manage_usage = true);
                    let failure = HistoryFailure {
                        cause: HistoryFailureCause::ChatGptUsageLimit,
                        delivery: DeliveryProof::NotAccepted,
                    };
                    answer_page(
                        &chat,
                        &PageEventKind::ConnectionFailed {
                            failure,
                            screen: None,
                        },
                    );
                    conversation.changed();
                }
                Redock::New => {
                    use crate::platform::shell::chat::tasks::{Cards, Opened};
                    state.show_tasks(Cards {
                        open: Opened::New,
                        ..Cards::default()
                    });
                }
            }
        }
    }));
    tell
}

#[test]
fn recovery_and_composer_share_the_short_viewport_without_replacing_the_editor() {
    let ratio = 3.0;
    let placement = Placement::from(panel_at(1, [0, 0, 1280, 696], ratio));
    let [_, _, width, height] = placement.points();
    let short = size(px(width), px(height));
    let near = size(px(width), px(440.0));
    let tall = size(px(683.0), px(672.0));
    recovery_panel_cases(
        Os::Windows,
        ratio,
        &[
            (short, 2.25, true),
            (near, 1.0, false),
            (near, 2.25, true),
            (tall, 2.25, false),
            (short, 2.25, true),
        ],
        Some("first\nsecond\nthird\nfourth\nfifth"),
        None,
    );
}

#[test]
fn mac_short_dock_keeps_recovery_reachable_at_default_text_size() {
    let ratio = 2.0;
    let placement = Placement::from(panel_at(1, [0, 0, 854, 464], ratio));
    let [_, _, width, height] = placement.points();
    let short = size(px(width), px(height));
    assert_eq!(short, size(px(403.0), px(184.0)));
    recovery_panel_cases(Os::MacOs, ratio, &[(short, 1.0, true)], None, None);
}

#[test]
fn task_detail_recovery_shares_the_short_viewport_at_large_text() {
    let ratio = 1.0;
    let placement = Placement::from(panel_at(1, [0, 0, 1920, 470], ratio));
    let [_, _, width, height] = placement.points();
    let short = size(px(width), px(height));
    recovery_panel_cases(
        Os::Windows,
        ratio,
        &[
            (short, 2.25, true),
            (size(px(width), px(960.0)), 2.25, false),
            (short, 2.25, true),
        ],
        None,
        Some("Focus check task"),
    );
}

#[test]
fn back_to_short_chat_reveals_its_focused_composer() {
    assert_focused_redock(None, OpeningPath::Back(Tab::Chat), &short_chat(1.0));
}

#[test]
fn back_to_short_task_detail_reveals_its_focused_composer() {
    let [_, _, width, height] = Placement::from(panel_at(1, [0, 0, 1920, 470], 1.0)).points();
    assert_focused_redock(
        Some("Focus check task"),
        OpeningPath::Back(Tab::Tasks),
        &Environment {
            font_scale: 2.25,
            ..shown_at(Os::Windows, size(px(width), px(height)), 1.0)
        },
    );
}

#[test]
fn reopening_short_chat_reveals_its_focused_composer() {
    assert_focused_redock(None, OpeningPath::Reopen, &short_chat(2.25));
}

#[test]
fn first_open_of_short_chat_reveals_its_focused_composer() {
    assert_focused_redock(None, OpeningPath::First, &short_chat(1.0));
}

fn short_chat(font_scale: f32) -> Environment {
    Environment {
        font_scale,
        ..shown_at(Os::MacOs, size(px(403.0), px(184.0)), 2.0)
    }
}

#[test]
fn typing_in_the_short_dock_returns_to_the_scrolled_away_composer() {
    let environment = shown_at(Os::MacOs, size(px(403.0), px(184.0)), 2.0);
    let (mut core, mut items) = mount_recovery_panel::<true, false>(&environment, None);
    let (receipt, reports) = RECOVERY_BOX.take().expect("the dock is mounted");
    enter_recovery_draft(
        &mut core,
        &mut items,
        &|told| receipt.try_send(Told::Box(told)).expect("draft receipt"),
        &|| recovery_box_input(&reports),
    );
    let input = labelled(&items, "Message Kumo");
    let (_, _, chain) = recovery_action(&items);
    let &[(footer, end)] = chain.as_slice() else {
        panic!("the card shares the short footer");
    };
    let path = path_from_root(&items, input);
    let composer = path[path.len() - 2];
    core.set_states(input, nsh_core::tailwind::state::FOCUSED);
    assert_composer_reveal(&mut core, (footer, end), input, composer);
    core.set_scroll_offset(footer, point(px(0.0), px(0.0)), 0);
    let reading = settle_recovery_panel(&mut core);
    assert!(!reading.iter().any(
        |item| matches!(item, MountItem::Command { id, command: Command::ScrollTo { .. } } if *id == footer)
    ), "manual scrolling does not take the reader back to the focused box");
    assert!(visible_frame(&core, composer).bottom() > visible_frame(&core, footer).bottom());

    let text = format!("{RECOVERY_DRAFT}!");
    core.input_changed(input, &text, 1);
    assert!(core.component_event(
        input,
        EventKind::ChangeText,
        &EventPayload::Text {
            text,
            count: 1,
            stamp: core.input_stamp(input),
            splice: None,
        }
    ));
    let edited = settle_recovery_panel(&mut core);
    assert!(
        edited.iter().any(|item| matches!(item,
            MountItem::Command { id, command: Command::ScrollTo { y, animated: false, .. } }
                if *id == footer && (*y - end).abs() < px(0.5)
        )),
        "a real edit returns to the same native composer"
    );
}

#[derive(Clone, Copy)]
enum OpeningPath {
    First,
    Reopen,
    Back(Tab),
}

fn assert_focused_redock(
    task: Option<&'static str>,
    opening: OpeningPath,
    environment: &Environment,
) {
    let (mut core, mut items) = mount_recovery_panel::<false, true>(environment, task);
    let redock = REDOCK.take().expect("mounted dock");
    let label = task.map_or_else(|| "Message Kumo".into(), |title| format!("Message {title}"));
    let input = labelled(&items, &label);
    let path = path_from_root(&items, input);
    let composer = path[path.len() - 2];
    if !matches!(opening, OpeningPath::First) {
        if task.is_none() {
            redock.try_send(Redock::Admit).expect("open Chat");
            redock
                .try_send(Redock::ShowRecovery)
                .expect("publish the no-model card");
            items.extend(settle_recovery_panel(&mut core));
            items.extend(next_frame(&mut core));
        }
        let back = match opening {
            OpeningPath::Back(tab) => Some(tab),
            _ => None,
        };
        redock
            .try_send(Redock::Arrive(back))
            .expect("start the arrival");
        items.extend(settle_recovery_panel(&mut core));
    }
    if task.is_none() {
        core.set_states(input, nsh_core::tailwind::state::FOCUSED);
        items.extend(settle_recovery_panel(&mut core));
    }
    redock.try_send(Redock::Admit).expect("admit the dock");
    let mut first_admitted = items.len();
    items.extend(settle_recovery_panel(&mut core));
    if matches!(opening, OpeningPath::First) {
        assert!(matches!(recovery_scroll_chain(&items, &path)[..], [(_, end)] if end == px(0.0)));
        redock
            .try_send(Redock::ShowRecovery)
            .expect("publish the no-model card after admission");
        first_admitted = items.len();
        items.extend(settle_recovery_panel(&mut core));
    }
    items.extend(next_frame(&mut core));
    items.extend(settle_recovery_panel(&mut core));
    if task.is_some() {
        let task_tab = tab_node(&items, "Tasks");
        assert!(
            items[first_admitted..].iter().any(|item| matches!(
                item,
                MountItem::Command { id, command: Command::Focus } if *id == task_tab
            )),
            "Tasks takes the header focus on admission"
        );
        core.set_states(task_tab, nsh_core::tailwind::state::FOCUSED);
        items.extend(settle_recovery_panel(&mut core));
        assert_eq!(labelled(&items, &label), input, "the same task editor");
        assert!(
            core.measure(input).is_some(),
            "the task editor is visible to layout"
        );
        core.set_states(input, nsh_core::tailwind::state::FOCUSED);
        items.extend(settle_recovery_panel(&mut core));
    }
    let admitted = &items[first_admitted..];
    let [(footer, end)] = recovery_scroll_chain(&items, &path)[..] else {
        panic!("the input is in the shared footer");
    };
    assert!(
        !admitted.iter().any(|item| matches!(item,
            MountItem::Remove { id } | MountItem::Delete { id } if *id == input
        )),
        "the native composer stays mounted"
    );
    let commands: Vec<_> = admitted
        .iter()
        .filter_map(|item| match item {
            MountItem::Command { id, command } if *id == footer || *id == input => {
                Some((*id, command))
            }
            _ => None,
        })
        .collect();
    assert!(
        end > px(0.0),
        "footer {footer}, input {input}, end {end:?}, commands {commands:?}"
    );
    assert!(
        admitted.iter().any(|item| matches!(item,
                MountItem::Command { id, command: Command::ScrollTo { y, animated: false, .. } }
                if *id == footer && (*y - end).abs() < px(0.5))),
        "admitting the dock must reveal the same focused editor when the card appears: {end:?}, {commands:?}"
    );
    core.set_scroll_offset(footer, point(px(0.0), end), 0);
    let clip = visible_frame(&core, footer);
    let box_frame = visible_frame(&core, composer);
    assert!(
        box_frame.top() >= clip.top() && box_frame.bottom() <= clip.bottom(),
        "the revealed composer {box_frame:?} must fit the viewport {clip:?}"
    );
}

#[test]
fn a_footer_hidden_with_its_page_is_not_scrolled() {
    // A dock with a model set up doesn't show the no-model card.
    let cases = [1.0, 1.5, 2.25].map(|scale| [(scale, true), (scale, false)]);
    for (scale, card) in cases.into_iter().flatten() {
        let environment = Environment {
            font_scale: scale,
            ..shown_at(Os::Windows, size(px(520.0), px(900.0)), 1.0)
        };
        let (mut core, mut items) = mount_recovery_panel::<false, true>(&environment, None);
        let redock = REDOCK.take().expect("mounted dock");
        redock.try_send(Redock::Admit).expect("admit the dock");
        if card {
            redock
                .try_send(Redock::ShowRecovery)
                .expect("publish the no-model card");
        }
        items.extend(settle_recovery_panel(&mut core));
        items.extend(next_frame(&mut core));
        items.extend(settle_recovery_panel(&mut core));
        let input = labelled(&items, "Message Kumo");
        let path = path_from_root(&items, input);
        let [(footer, end)] = recovery_scroll_chain(&items, &path)[..] else {
            panic!("the composer has one footer");
        };
        assert_eq!(end, px(0.0));
        core.set_states(input, nsh_core::tailwind::state::FOCUSED);
        items.extend(settle_recovery_panel(&mut core));
        let hidden = items.len();
        activate_tab(&mut core, tab_node(&items, "Tasks"));
        items.extend(settle_recovery_panel(&mut core));
        items.extend(next_frame(&mut core));
        items.extend(settle_recovery_panel(&mut core));
        assert_eq!(frame_of(&items, footer).size.height, px(0.0));
        assert!(
            !items[hidden..].iter().any(|item| matches!(item,
            MountItem::Command { id, command: Command::ScrollTo { .. } } if *id == footer)),
            "a hidden footer has nowhere to scroll: text x{scale}, card {card}"
        );
    }
}

/// Moves each viewport where its last command put it, and no further than its end, as the platform
/// does, until none is asked.
fn follow_scrolls(core: &mut Core<TextEngine>, items: &mut Vec<MountItem>, from: usize) {
    let mut seen = from;
    while seen < items.len() {
        let asked: Vec<_> = items[seen..]
            .iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    id,
                    command: Command::ScrollTo { y, .. },
                } => Some((*id, *y)),
                _ => None,
            })
            .collect();
        seen = items.len();
        for (id, y) in asked {
            let end = recovery_scroll_chain(items, &[id])
                .first()
                .map_or(y, |&(_, end)| end);
            // Reported as applied, as a window does, or the core still counts the scroll as on its way.
            core.set_scroll_offset(id, point(px(0.0), y.min(end)), u32::MAX);
        }
        items.extend(settle_recovery_panel(core));
    }
}

/// The parts of a mounted panel that share its height.
struct Shared {
    list: NodeId,
    page: (NodeId, Points),
    composer: NodeId,
    footer: NodeId,
}

fn shared_parts(items: &[MountItem], title: &str) -> Shared {
    let input = labelled(items, &format!("Message {title}"));
    let path = path_from_root(items, input);
    let [(footer, _)] = recovery_scroll_chain(items, &path)[..] else {
        panic!("the box has one footer");
    };
    let list = labelled(items, "Conversation with Kumo");
    let page = *recovery_scroll_chain(items, &path_from_root(items, list))
        .last()
        .expect("the conversation has a page");
    Shared {
        list,
        page,
        composer: path[path.len() - 2],
        footer,
    }
}

/// At large text a task's heading and the no-model card left its conversation no height, and in
/// a short dock its message box went too.
#[test]
fn an_open_task_keeps_its_conversation_and_box_at_every_dock_height() {
    let panels = [
        (520.0, 600.0),
        (520.0, 444.0),
        (520.0, 336.0),
        (520.0, 264.0),
        (403.0, 184.0),
    ];
    for title in ["Focus check task", "Plan the trip to Lisbon in March"] {
        for (width, height) in panels {
            for scale in [1.0, 1.5, 2.25] {
                for card in [false, true] {
                    let extent = size(px(width), px(height));
                    assert_task_shares_its_dock((title, card), extent, scale);
                    assert_carry_on_scrolls_back((title, card), extent, scale);
                }
            }
        }
    }
}

/// The header's rows, stated by its rule and checked against where the host's icon stands: two
/// only in a dock tall enough for them, where the tabs leave the icon no room beside them. The
/// switch's edge is 3, the gaps before the word and the icon 12 each, the icon 28, the side 20.
fn header_rows(items: &[MountItem], extent: Size<Points>, scale: f32) -> usize {
    let at = format!("{extent:?}, text x{scale}");
    let tall = extent.height >= px(240.0 * scale);
    // A short dock with no room for the icon mounts none.
    let icon = items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props }
            if props.accessibility.label.as_deref() == Some("Open as window") =>
        {
            Some(frame_of(items, *id))
        }
        _ => None,
    });
    assert!(icon.is_some() || !tall, "{at}: a tall dock has its icon");
    let laid = 1 + usize::from(icon.is_some_and(|icon| icon.top() >= px(60.0)));
    let tabs = frame_of(items, tab_node(items, "Settings")).right();
    let over = tabs.0 + 3.0 + 12.0 + 12.0 + 28.0 + 20.0 - extent.width.0;
    // Within a point of the edge the text engines round apart.
    if !tall || over.abs() >= 1.0 {
        let rows = 1 + usize::from(tall && over > 0.0);
        assert_eq!(laid, rows, "{at}: the tabs end {over} past the icon's room");
    }
    // With the Mac's text a 520-point dock keeps one row up to 200% and takes two at 225%.
    if cfg!(target_os = "macos") && tall && extent.width == px(520.0) {
        assert_eq!(laid, 1 + usize::from(scale > 2.0), "{at}");
    }
    laid
}

fn assert_task_shares_its_dock(
    (title, card): (&'static str, bool),
    extent: Size<Points>,
    scale: f32,
) {
    let case = format!("{title:?}, {extent:?}, text x{scale}, card {card}");
    let environment = Environment {
        font_scale: scale,
        ..shown_at(Os::Windows, extent, 1.0)
    };
    let (mut core, mut items) =
        mount_panel_without_model::<false, false>(&environment, (Some(title), card));
    follow_scrolls(&mut core, &mut items, 0);
    let Shared {
        list,
        page: (page, end),
        composer,
        footer,
    } = shared_parts(&items, title);

    let (words, view) = (visible_frame(&core, list), visible_frame(&core, page));
    let seen = words.bottom().min(view.bottom()) - words.top().max(view.top());
    // Three lines, and the gap, Copy and the list's end under the newest message.
    let lines = px(3.0 * 20.0 * scale + 6.0 + 28.0 + 8.0);
    let least = if extent.height >= px(444.0) {
        lines
    } else {
        lines.min(view.size.height)
    };
    assert!(
        seen > px(0.0) && seen >= least - px(0.5),
        "{case}: the conversation shows {seen:?} of {least:?}"
    );
    let (box_frame, clip) = (visible_frame(&core, composer), visible_frame(&core, footer));
    assert!(
        box_frame.top() >= clip.top()
            && box_frame.bottom() + px(4.0) <= clip.bottom().min(extent.height),
        "{case}: the box {box_frame:?} is cut by {clip:?}"
    );
    // The whole card comes before the heading.
    if extent.height >= px(600.0) && scale < if card { 1.5 } else { 2.0 } {
        assert_eq!(end, px(0.0), "{case}: the heading stays put");
    }
    if extent.height >= px(600.0) && scale < 1.5 {
        let kept = px(60.0 + 28.0);
        assert_eq!(view.top(), kept, "{case}: Dismiss one… keeps its place");
    }
    if extent.height >= px(240.0) {
        let two_rows = header_rows(&items, extent, scale) == 2;
        if end > px(0.0) {
            let header = px(if two_rows { 104.0 } else { 60.0 });
            assert_eq!(view.top(), header, "{case}: the page follows the tabs");
        }
    }
    if card {
        let title = items_text(&items, "I need a model to think with");
        let path = path_from_root(&items, title);
        let (top, bottom) = recovery_scroll_chain(&items, &path).iter().fold(
            (px(0.0), extent.height),
            |(top, bottom), &(id, _)| {
                let frame = visible_frame(&core, id);
                (top.max(frame.top()), bottom.min(frame.bottom()))
            },
        );
        let (title, card) = (
            visible_frame(&core, title),
            visible_frame(&core, path[path.len() - 2]),
        );
        assert!(
            (title.top() >= top && title.top() + px(20.0 * scale) <= bottom)
                || card.bottom() <= top
                || card.top() >= bottom,
            "{case}: {card:?} with its title {title:?} is cut by {top:?} to {bottom:?}"
        );
    }

    let scrolled = items.len();
    core.set_scroll_offset(page, point(px(0.0), px(0.0)), 0);
    items.extend(settle_recovery_panel(&mut core));
    assert!(
        !items[scrolled..].iter().any(|item| matches!(
            item,
            MountItem::Command {
                command: Command::ScrollTo { .. },
                ..
            }
        )),
        "{case}: reading the heading moves nothing else"
    );
    assert_eq!(visible_frame(&core, composer), box_frame, "{case}");
    if end > px(0.0) {
        let back = visible_frame(&core, items_text(&items, "All tasks"));
        assert!(
            back.top() >= view.top(),
            "{case}: the way back {back:?} is above {view:?}"
        );
        core.set_scroll_offset(page, point(px(0.0), end), 0);
        items.extend(settle_recovery_panel(&mut core));
        let pressed = items.len();
        activate_tab(&mut core, tab_node(&items, "Tasks"));
        items.extend(settle_recovery_panel(&mut core));
        assert!(
            items[pressed..].iter().any(|item| matches!(item,
                MountItem::Command { id, command: Command::ScrollTo { y, .. } }
                if *id == page && *y == px(0.0))),
            "{case}: the Tasks tab brings the heading back"
        );
    }
}

/// A stopped task's Carry on scrolls away with the heading, and stays a Tab stop the page can show.
fn assert_carry_on_scrolls_back(
    (title, card): (&'static str, bool),
    extent: Size<Points>,
    scale: f32,
) {
    let case = format!("{title:?}, {extent:?}, text x{scale}, card {card}");
    let environment = Environment {
        font_scale: scale,
        ..shown_at(Os::Windows, extent, 1.0)
    };
    let (mut core, mut items) =
        mount_task_panel::<false, false>(&environment, (Some(title), card, true));
    follow_scrolls(&mut core, &mut items, 0);
    let (page, end) = shared_parts(&items, title).page;
    let button = pressable(&items, "Carry on");
    let order = items.iter().rev().find_map(|item| match item {
        MountItem::TreeOrder(order) => Some(order),
        _ => None,
    });
    assert!(
        order.is_some_and(|order| order.contains(&button)),
        "{case}: Tab reaches Carry on"
    );
    let view = visible_frame(&core, page);
    let below = visible_frame(&core, button).top() - view.top();
    let at = (end + below).max(px(0.0)).min(end);
    core.set_scroll_offset(page, point(px(0.0), at), 0);
    let shown = visible_frame(&core, button);
    assert!(
        shown.top() >= view.top() && shown.top() < view.bottom(),
        "{case}: Carry on {shown:?} can't be scrolled into {view:?}"
    );
}

/// The control that holds `label`.
fn pressable(items: &[MountItem], label: &str) -> NodeId {
    let path = path_from_root(items, items_text(items, label));
    path[path.len() - 2]
}

/// Mutation: let the page follow its end while the name is edited, or reveal the field alone.
#[test]
fn renaming_a_task_keeps_its_editor_in_view_in_a_short_dock() {
    let title = "Focus check task";
    for (height, card, scrolled) in [
        (600.0, true, false),
        (444.0, false, true),
        (444.0, true, true),
        (444.0, true, false),
    ] {
        let environment = Environment {
            font_scale: 2.25,
            ..shown_at(Os::Windows, size(px(520.0), px(height)), 1.0)
        };
        let (mut core, mut items) =
            mount_panel_without_model::<false, true>(&environment, (Some(title), card));
        let redock = REDOCK.take().expect("mounted dock");
        follow_scrolls(&mut core, &mut items, 0);
        let page = shared_parts(&items, title).page.0;
        let rename = pressable(&items, "Rename");
        let hidden = visible_frame(&core, page).top() - visible_frame(&core, rename).top();
        if scrolled {
            let end = shared_parts(&items, title).page.1;
            core.set_scroll_offset(page, point(px(0.0), end - hidden), u32::MAX);
            items.extend(settle_recovery_panel(&mut core));
        }
        let pressed = items.len();
        activate_tab(&mut core, rename);
        for _ in 0..3 {
            items.extend(settle_recovery_panel(&mut core));
            items.extend(next_frame(&mut core));
        }
        follow_scrolls(&mut core, &mut items, pressed);
        let field = labelled(&items, "Rename");
        let asked: Vec<_> = items[pressed..]
            .iter()
            .filter_map(|item| match item {
                MountItem::Command { id, command } if *id == field => Some(command),
                _ => None,
            })
            .collect();
        assert!(
            matches!(asked[..], [Command::Focus, Command::SelectAll]),
            "{height}, card {card}: {asked:?}"
        );
        let in_view = |core: &Core<TextEngine>| {
            let (editor, view) = (visible_frame(core, field), visible_frame(core, page));
            let ring = px(RING_REACH);
            assert!(
                editor.top() - ring >= view.top() && editor.bottom() + ring <= view.bottom(),
                "{height}, card {card}: {editor:?} and its ring are out of {view:?}"
            );
        };
        in_view(&core);
        let refused = items.len();
        redock
            .try_send(Redock::RefuseName)
            .expect("refuse the name");
        items.extend(settle_recovery_panel(&mut core));
        items.extend(next_frame(&mut core));
        follow_scrolls(&mut core, &mut items, refused);
        in_view(&core);
    }
}

/// Mutations: give Latest a slot of its own in a tight page as it comes; clip it at every size.
#[test]
fn latest_comes_without_moving_the_words_in_a_short_dock() {
    let title = "Focus check task";
    for (height, scale) in [
        (600.0, 1.0),
        (600.0, 2.25),
        (444.0, 2.25),
        (336.0, 2.25),
        (264.0, 1.5),
        (264.0, 2.25),
        (184.0, 2.25),
    ] {
        for card in [false, true] {
            let case = format!("{height}, text x{scale}, card {card}");
            let environment = Environment {
                font_scale: scale,
                ..shown_at(Os::Windows, size(px(520.0), px(height)), 1.0)
            };
            let (mut core, mut items) =
                mount_panel_without_model::<false, true>(&environment, (Some(title), card));
            let redock = REDOCK.take().expect("mounted dock");
            follow_scrolls(&mut core, &mut items, 0);
            items.extend(settle_recovery_panel(&mut core));
            let Shared { list, page, .. } = shared_parts(&items, title);
            let words = visible_frame(&core, list);
            let from = items.len();
            redock.try_send(Redock::ReadOlder).expect("leave the end");
            items.extend(settle_recovery_panel(&mut core));
            items.extend(next_frame(&mut core));
            follow_scrolls(&mut core, &mut items, from);
            assert_eq!(visible_frame(&core, list), words, "{case}: the words stay");
            let pill = pressable(&items, "Latest ↓");
            let clips = items.iter().rev().find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == pill => Some(style.overflow_hidden),
                _ => None,
            });
            // Whole, it isn't clipped, which would cut its shadow.
            let cut = (height, scale) == (184.0, 2.25);
            assert_eq!(clips, Some(cut), "{case}: whether Latest is clipped");
            let latest = visible_frame(&core, pill);
            let view = visible_frame(&core, page.0);
            if !card || height < 600.0 {
                assert!(
                    latest.top() >= view.top() && latest.bottom() <= view.bottom(),
                    "{case}: Latest {latest:?} is out of {view:?}"
                );
            }
        }
    }
}

/// Where the list's rows show at full strength, from its top.
fn opaque(items: &[MountItem]) -> [Points; 2] {
    let stops = items.iter().rev().find_map(|item| match item {
        MountItem::ViewStyle { style, .. } => {
            Some(&style.effects.as_ref()?.mask_images.first()?.stops)
        }
        _ => None,
    });
    let full = stops.expect("the list's mask").iter();
    let full = full.filter(|stop| stop.color == nsh_core::color::black().into());
    let places: Vec<_> = full
        .map(|stop| {
            let at = stop.position.expect("a place");
            at.to_points(px(0.0).into(), px(16.0))
        })
        .collect();
    places.try_into().expect("where it starts and ends")
}

/// Three lines of an answer still being written show at full strength above Latest, whose label
/// and the strip under it cover none of them, at the end and a little further up.
/// Mutations: fade the top of a list at its least height; end the rows lower than the strip's top;
/// end the list right after the words.
#[test]
fn three_opaque_lines_stay_clear_of_latest_in_a_short_dock() {
    let title = "Focus check task";
    let words =
        "The river bends twice before the old mill, then runs straight to the harbour. ".repeat(8);
    let words: &'static str = words.leak();
    for (height, scale, card) in [
        (444.0, 2.25, false),
        (444.0, 2.25, true),
        (336.0, 1.5, false),
        (336.0, 1.5, true),
        (300.0, 1.0, false),
        (300.0, 1.0, true),
    ] {
        let case = format!("{height}, text x{scale}, card {card}");
        let environment = Environment {
            font_scale: scale,
            ..shown_at(Os::Windows, size(px(520.0), px(height)), 1.0)
        };
        let (mut core, mut items) =
            mount_panel_without_model::<false, true>(&environment, (Some(title), card));
        let redock = REDOCK.take().expect("mounted dock");
        redock
            .try_send(Redock::Write(words))
            .expect("a live answer");
        items.extend(settle_recovery_panel(&mut core));
        items.extend(next_frame(&mut core));
        follow_scrolls(&mut core, &mut items, 0);
        let list = shared_parts(&items, title).list;
        let host = items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == list => props.native_id.clone(),
            _ => None,
        });
        let host = host.expect("the list's mark");
        let scope = items.iter().rev().find_map(|item| match item {
            MountItem::ScrollBehavior { id, behavior } if *id == list => behavior.reader_scope,
            _ => None,
        });
        for back in [12.0, 30.0] {
            let end = recovery_scroll_chain(&items, &[list])[0].1;
            let moves = items.iter().filter(|item| {
                matches!(item, MountItem::ScrollBy { id, .. } | MountItem::Command {
                        id, command: Command::ScrollTo { .. },
                    } if *id == list)
            });
            let applied = u32::try_from(moves.count()).expect("few moves");
            let view = visible_frame(&core, list).size;
            let older = nsh_core::element::ReaderScrollEvent {
                scope: scope.expect("the list's reader"),
                offset_installed: true,
                geometry_available: true,
                host: host.to_string(),
                row: None,
                inset: px(0.0),
                row_size: Size::default(),
                size: view,
                content_size: size(view.width, view.height + end),
                offset: point(px(0.0), end - px(back)),
                delta: point(px(0.0), px(-12.0)),
            };
            assert!(core.reader_scrolled(list, applied, older));
            items.extend(settle_recovery_panel(&mut core));
            items.extend(next_frame(&mut core));

            let label = items_text(&items, "Kumo is answering ↓");
            let path = path_from_root(&items, label);
            let [slot, button] = [path[path.len() - 3], path[path.len() - 2]];
            let strip = items.iter().find_map(|item| match item {
                MountItem::Insert { parent, child, .. } if *parent == slot && *child != button => {
                    Some(*child)
                }
                _ => None,
            });
            let strip = strip.unwrap_or_else(|| panic!("{case}: no strip under Latest"));
            let line = items_text(&items, &format!("{words}\u{fffc}"));
            let [line, label, button, strip, view] =
                [line, label, button, strip, list].map(|part| visible_frame(&core, part));
            let [from, to] = opaque(&items).map(|at| view.top() + at);
            let clear = line.bottom().min(to) - line.top().max(from);
            assert!(
                clear >= px(3.0 * 20.0 * scale),
                "{case}: {clear:?} of the words show at {back} back"
            );
            let covers = strip.top().min(label.top()).min(button.top());
            assert!(to <= covers, "{case}: rows end at {to:?}, under {covers:?}");
        }
    }
}

/// A message that came back, an image that can't go, Enter's refusal and a linked app, all at the
/// box. While the page has any room, nothing at the box scrolls, so no scroll position can cut it.
/// Without any, the box scrolls under what is said.
/// Mutations: leave the box's rows, or only the linked app's, out of what the page may take.
#[test]
fn a_refused_image_keeps_a_tasks_box_whole_at_large_text() {
    let title = "Focus check task";
    for height in [600.0, 444.0] {
        for scale in [1.0, 1.5, 2.25] {
            for card in [false, true] {
                let environment = Environment {
                    font_scale: scale,
                    ..shown_at(Os::Windows, size(px(520.0), px(height)), 1.0)
                };
                let (mut core, mut items) =
                    mount_panel_without_model::<false, true>(&environment, (Some(title), card));
                let redock = REDOCK.take().expect("mounted dock");
                for step in [Redock::KeepMessage, Redock::RefuseSend, Redock::LinkApp] {
                    redock.try_send(step).expect("the box's state");
                    items.extend(settle_recovery_panel(&mut core));
                    items.extend(next_frame(&mut core));
                    items.extend(settle_recovery_panel(&mut core));
                    follow_scrolls(&mut core, &mut items, 0);
                    let case = format!("{height}, text x{scale}, card {card}");
                    let parts = shared_parts(&items, title);
                    let page = visible_frame(&core, parts.page.0).size.height;
                    if page > px(0.5) {
                        assert_box_is_whole(&core, &items, title, &case);
                    } else {
                        let restore = visible_frame(&core, pressable(&items, "Restore"));
                        let clip = visible_frame(&core, parts.footer);
                        assert!(
                            restore.top() >= clip.top() && restore.bottom() <= clip.bottom(),
                            "{case}: without room for both, what is said comes first"
                        );
                    }
                    let end = recovery_scroll_chain(&items, &[parts.footer])[0].1;
                    assert!(
                        card || end <= px(0.5)
                            || visible_frame(&core, parts.page.0).size.height <= px(0.5),
                        "{case}: {end:?} of the box's part is past the dock"
                    );
                }
            }
        }
    }
}

/// The whole box is in view, or as much of its end as the dock has room for.
fn assert_box_is_whole(core: &Core<TextEngine>, items: &[MountItem], title: &str, case: &str) {
    let parts = shared_parts(items, title);
    let (shown, clip) = (
        visible_frame(core, parts.composer),
        visible_frame(core, parts.footer),
    );
    let page = visible_frame(core, parts.page.0).size.height;
    assert!(
        shown.bottom() + px(4.0) <= clip.bottom() + px(0.5)
            && (shown.top() >= clip.top() || page <= px(0.5)),
        "{case}: the box {shown:?} is cut by {clip:?}, with {page:?} for the page"
    );
}

/// The dock on a display of `pixels` at `ratio`, over a 48-point taskbar.
fn docked_on([width, height]: [i32; 2], ratio: u8, text: f32) -> Environment {
    use kumochi_shell_core::presence::geometry::peek::{DockArea, TextSize};

    let area = DockArea {
        text: TextSize::new(text),
        ..[0, 0, width, height - 48 * i32::from(ratio)].into()
    };
    let ratio = f32::from(ratio);
    let [_, _, width, height] = Placement::from(panel_at(1, area, ratio)).points();
    Environment {
        font_scale: text,
        ..shown_at(Os::Windows, size(px(width), px(height)), ratio)
    }
}

/// The card is whole wherever the box, what stands over it and three lines leave it the room, and
/// otherwise out of view, where one scroll brings its whole button. Mutations: count only the card's
/// title; count the heading before the card.
#[test]
fn a_tasks_model_card_is_whole_or_out_of_view_beside_a_message_not_sent() {
    let title = "Focus check task";
    let mut wrong = Vec::new();
    for (display, ratio) in [
        ([1280, 720], 3),
        ([1280, 720], 2),
        ([1920, 1080], 2),
        ([1366, 768], 1),
        ([1920, 1080], 1),
    ] {
        for text in [1.0, 1.5, 2.25] {
            for not_sent in [false, true] {
                let environment = docked_on(display, ratio, text);
                let (mut core, mut items) =
                    mount_panel_without_model::<false, true>(&environment, (Some(title), true));
                let redock = REDOCK.take().expect("mounted dock");
                if not_sent {
                    redock.try_send(Redock::NotSent).expect("the box's state");
                    items.extend(settle_recovery_panel(&mut core));
                    items.extend(next_frame(&mut core));
                    items.extend(settle_recovery_panel(&mut core));
                }
                follow_scrolls(&mut core, &mut items, 0);
                let case = format!(
                    "{:?}, text x{text}, not sent {not_sent}",
                    environment.window
                );
                let (button, label, chain) = recovery_action(&items);
                let (top, bottom) = chain.iter().fold(
                    (px(0.0), environment.window.height),
                    |(top, bottom), &(id, _)| {
                        let clip = visible_frame(&core, id);
                        (top.max(clip.top()), bottom.min(clip.bottom()))
                    },
                );
                let shown = visible_frame(&core, button);
                let path =
                    path_from_root(&items, items_text(&items, "I need a model to think with"));
                let card = visible_frame(&core, path[path.len() - 2]);
                let whole = card.top() >= top && card.bottom() <= bottom;
                let out = card.bottom() <= top || card.top() >= bottom;
                let page = visible_frame(&core, shared_parts(&items, title).page.0);
                // The card, its margin and Latest's slot, then three lines and what is under them.
                let room = page.size.height
                    - (card.size.height + px(12.0) + shown.size.height)
                    - px(3.0 * 20.0 * text + 6.0 + 28.0 + 8.0);
                if !(whole || out && room < px(0.0)) {
                    wrong.push(format!(
                        "{case}: {card:?}, its button {shown:?}, in {top:?} to {bottom:?}"
                    ));
                }
                assert_recovery_reveal(&mut core, &chain, button, label);
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Kumo's chat on `Tab::Chat`, or a new task's page, in `environment` once `card` shows and five lines are typed.
fn with_five_lines(
    environment: &Environment,
    card: Option<Redock>,
    tab: Tab,
) -> (Core<TextEngine>, Vec<MountItem>, NodeId) {
    let (mut core, mut items) = mount_panel_without_model::<false, true>(environment, (None, true));
    let redock = REDOCK.take().expect("mounted dock");
    let settle = |core: &mut Core<TextEngine>, items: &mut Vec<MountItem>| {
        items.extend(settle_recovery_panel(core));
        items.extend(next_frame(core));
        items.extend(settle_recovery_panel(core));
        follow_scrolls(core, items, 0);
    };
    redock.try_send(Redock::Admit).expect("admit the dock");
    if let Some(card) = card {
        redock.try_send(card).expect("publish the card");
    }
    settle(&mut core, &mut items);
    let new = tab == Tab::Tasks;
    if new {
        redock.try_send(Redock::New).expect("open a new task");
        activate_tab(&mut core, tab_node(&items, "Tasks"));
        settle(&mut core, &mut items);
    }
    let input = labelled(&items, if new { "Start a task" } else { "Message Kumo" });
    core.input_changed(input, "one\ntwo\nthree\nfour\nfive", 1);
    settle(&mut core, &mut items);
    (core, items, input)
}

/// Mutations: give the conversation all the room a waiting card leaves; let the draft take the
/// three lines; count a card that a new task's page doesn't mount.
#[test]
fn a_draft_grows_its_box_while_the_card_over_it_waits_out_of_view() {
    let mut wrong = Vec::new();
    for (display, ratio) in [([1280, 720], 2), ([1920, 1080], 2), ([1366, 768], 1)] {
        for text in [1.0, 1.5, 2.25] {
            let environment = docked_on(display, ratio, text);
            let field = |card, tab| {
                let (core, _, input) = with_five_lines(&environment, card, tab);
                visible_frame(&core, input).size.height
            };
            let case = format!("{:?}, text x{text}", environment.window);
            let new = field(None, Tab::Tasks);
            let over = field(Some(Redock::ShowRecovery), Tab::Tasks);
            if new != over {
                wrong.push(format!(
                    "{case}: a new task's field is {over:?}, not {new:?}"
                ));
            }
            let plain = field(None, Tab::Chat);
            for (card, title) in [
                (Redock::ShowRecovery, "I need a model to think with"),
                (Redock::PlanUsedUp, "Your ChatGPT plan is used up for now"),
            ] {
                let (core, items, input) = with_five_lines(&environment, Some(card), Tab::Chat);
                let case = format!("{case}, {title:?}");
                assert_box_is_whole(&core, &items, "Kumo", &case);
                let parts = shared_parts(&items, "Kumo");
                let path = path_from_root(&items, items_text(&items, title));
                let card = visible_frame(&core, path[path.len() - 2]);
                let clip = visible_frame(&core, parts.footer);
                let page = visible_frame(&core, parts.page.0).size.height;
                let grown = visible_frame(&core, input).size.height;
                let lines = px(3.0 * 20.0 * text + 6.0 + 28.0 + 8.0);
                if grown > px(20.0 * text + 24.0) && page < lines - px(0.5) {
                    wrong.push(format!(
                        "{case}: {grown:?} of draft leaves {page:?} of page"
                    ));
                }
                let (whole, out) = (card.top() >= clip.top(), card.bottom() <= clip.top());
                if !(whole || out && grown >= plain) {
                    wrong.push(format!(
                        "{case}: the field is {grown:?}, {plain:?} with no card; {card:?} in {clip:?}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The engine draws once a turn, so the turn that mounts a card with no room also scrolls past it to
/// the box. Mutation: scroll to the box a frame later.
#[test]
fn a_card_without_room_is_never_drawn_over_the_box() {
    let cards = [
        (Redock::ShowRecovery, "I need a model to think with"),
        (Redock::PlanUsedUp, "Your ChatGPT plan is used up for now"),
    ];
    for (display, text) in [
        ([1280, 720], 1.0),
        ([1280, 720], 2.25),
        ([1920, 1080], 1.5),
        ([1920, 1080], 2.25),
    ] {
        for (card, title) in cards {
            let environment = docked_on(display, 2, text);
            let (mut core, mut items) =
                mount_panel_without_model::<false, true>(&environment, (None, true));
            let redock = REDOCK.take().expect("mounted dock");
            redock.try_send(Redock::Admit).expect("admit the dock");
            items.extend(settle_recovery_panel(&mut core));
            items.extend(next_frame(&mut core));
            items.extend(settle_recovery_panel(&mut core));
            follow_scrolls(&mut core, &mut items, 0);

            redock.try_send(card).expect("publish the card");
            let mut drawn = 0;
            for turn in 0..4 {
                core.run_frame(nsh_core::time::now());
                let from = items.len();
                items.extend(settle_recovery_panel(&mut core));
                for item in &items[from..] {
                    if let MountItem::Command {
                        id,
                        command: Command::ScrollTo { y, .. },
                    } = item
                    {
                        core.set_scroll_offset(*id, point(px(0.0), *y), u32::MAX);
                    }
                }
                let case = format!(
                    "{:?}, text x{text}, {title:?}, turn {turn}",
                    environment.window
                );
                assert_box_is_whole(&core, &items, "Kumo", &case);
                let shown = items.iter().find_map(|item| match item {
                    MountItem::Text { id, text, .. } if text.text == title => Some(*id),
                    _ => None,
                });
                if let Some(shown) = shown {
                    let path = path_from_root(&items, shown);
                    let card = visible_frame(&core, path[path.len() - 2]);
                    let clip = visible_frame(&core, shared_parts(&items, "Kumo").footer);
                    assert!(card.bottom() <= clip.top(), "{case}: {card:?} in {clip:?}");
                    drawn += 1;
                }
            }
            assert!(drawn > 1, "the card mounts, and stays, within these turns");
        }
    }
}

/// The message under **Manage usage** makes the card taller, and a card that no longer fits waits
/// out of view. Mutation: don't reveal the message.
#[test]
fn a_failed_manage_usage_says_so_in_view() {
    let mut wrong = Vec::new();
    for height in [360.0, 396.0, 408.0, 420.0, 432.0, 480.0] {
        let environment = shown_at(Os::Windows, size(px(520.0), px(height)), 1.0);
        let (mut core, mut items) =
            mount_panel_without_model::<false, true>(&environment, (None, true));
        let redock = REDOCK.take().expect("mounted dock");
        redock.try_send(Redock::Admit).expect("admit the dock");
        redock.try_send(Redock::PlanUsedUp).expect("the card");
        items.extend(settle_recovery_panel(&mut core));
        items.extend(next_frame(&mut core));
        items.extend(settle_recovery_panel(&mut core));
        follow_scrolls(&mut core, &mut items, 0);

        let button = pressable(&items, "Manage usage");
        let footer = shared_parts(&items, "Kumo").footer;
        if visible_frame(&core, button).top() < visible_frame(&core, footer).top() {
            core.set_scroll_offset(footer, point(px(0.0), px(0.0)), 0);
            items.extend(settle_recovery_panel(&mut core));
        }
        let from = items.len();
        activate_tab(&mut core, button);
        items.extend(settle_recovery_panel(&mut core));
        let mut opens = Vec::new();
        core.take_url_opens(&mut opens);
        core.answer_open_url(opens[0].0, false);
        items.extend(settle_recovery_panel(&mut core));
        items.extend(next_frame(&mut core));
        follow_scrolls(&mut core, &mut items, from);
        let said = visible_frame(&core, items_text(&items, "Couldn't open the link."));
        let view = visible_frame(&core, footer);
        if said.top() < view.top() || said.bottom() > view.bottom() {
            wrong.push(format!("{height}: {said:?} in {view:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Mutation: split the scrolling before the rows over the box are counted.
#[test]
fn a_reminder_over_the_box_takes_the_cards_room_before_the_conversations() {
    let environment = shown_at(Os::Windows, size(px(403.0), px(440.0)), 1.0);
    let (mut core, mut items) = mount_recovery_panel::<true, false>(&environment, None);
    let (receipt, reports) = RECOVERY_BOX.take().expect("the dock is mounted");
    let input = labelled(&items, "Message Kumo");
    let lines = px(3.0 * 20.0 + 6.0 + 28.0 + 8.0);
    let read = |core: &Core<TextEngine>, items: &[MountItem]| {
        let list = labelled(items, "Conversation with Kumo");
        let page = *recovery_scroll_chain(items, &path_from_root(items, list))
            .last()
            .expect("the conversation has a page");
        visible_frame(core, page.0).size.height
    };
    assert!(read(&core, &items) >= lines);
    assert_eq!(
        recovery_action(&items).2[0].1,
        px(0.0),
        "the card has its room"
    );
    show_local_reminder(&mut core, &mut items, input, &receipt, || {
        recovery_box_input(&reports)
    });
    assert!(
        read(&core, &items) >= lines,
        "the reminder leaves the conversation {:?}",
        read(&core, &items)
    );
    for scale in [1.5, 2.25] {
        let environment = Environment {
            font_scale: scale,
            ..shown_at(Os::Windows, size(px(520.0), px(600.0)), 1.0)
        };
        let (mut core, mut items) = mount_recovery_panel::<true, false>(&environment, None);
        let (receipt, reports) = RECOVERY_BOX.take().expect("the dock is mounted");
        let input = labelled(&items, "Message Kumo");
        // The dock opens with the box in view, past a card it has no room for.
        follow_scrolls(&mut core, &mut items, 0);
        let from = items.len();
        show_local_reminder(&mut core, &mut items, input, &receipt, || {
            recovery_box_input(&reports)
        });
        follow_scrolls(&mut core, &mut items, from);
        assert_box_is_whole(&core, &items, "Kumo", &format!("reminder x{scale}"));
    }
}

/// Mutation: count a whole line back for a cut name, though its buttons hold most of it.
#[test]
fn a_task_name_keeps_two_lines_when_they_just_fit() {
    let title = "Plan the long trip to Lisbon and Porto in March";
    // 340 points leave the host's icon no room beside the tabs, so the header has two rows.
    let environment = shown_at(Os::Windows, size(px(340.0), px(428.0 + 44.0)), 1.0);
    let (core, items) =
        mount_panel_without_model::<false, false>(&environment, (Some(title), false));
    let name = visible_frame(&core, items_text(&items, title)).size.height;
    assert_eq!(name, px(2.0 * 22.0));
    assert_eq!(shared_parts(&items, title).page.1, px(0.0));
}

#[test]
fn a_task_name_is_cut_to_one_line_before_its_heading_scrolls() {
    let title = "Plan the long trip to Lisbon and Porto in March";
    for (height, scale, lines) in [(600.0, 1.5, 2.0), (444.0, 1.5, 1.0), (444.0, 2.25, 1.0)] {
        let environment = Environment {
            font_scale: scale,
            ..shown_at(Os::Windows, size(px(520.0), px(height)), 1.0)
        };
        let (core, items) =
            mount_panel_without_model::<false, false>(&environment, (Some(title), false));
        let name = visible_frame(&core, items_text(&items, title)).size.height;
        let line = 22.0 * scale;
        assert_eq!(
            (name.0 / line).round(),
            lines,
            "{height} at x{scale}: {name:?}"
        );
    }
}

#[test]
fn local_draft_answer_and_recovery_stay_reachable_in_the_short_dock() {
    for answer in [LocalAnswer::Enter, LocalAnswer::Send] {
        answer_local_draft_in_the_short_dock(answer);
    }
}

#[test]
fn the_local_draft_warning_starts_in_view_even_with_separate_scrolling() {
    let environment = Environment {
        font_scale: 2.25,
        ..shown_at(Os::Windows, size(px(340.0), px(1040.0)), 2.5)
    };
    let (mut core, mut items) = mount_recovery_panel::<true, false>(&environment, None);
    let (receipt, reports) = RECOVERY_BOX.take().expect("the dock is mounted");
    let input = labelled(&items, "Message Kumo");
    let (_, _, chain) = recovery_action(&items);
    let &[(footer, footer_end)] = chain.as_slice() else {
        panic!("recovery and the composer have one footer");
    };
    assert_eq!(footer_end, px(0.0));
    core.set_states(input, nsh_core::tailwind::state::FOCUSED);
    items.extend(settle_recovery_panel(&mut core));

    let before_warning = items.len();
    show_local_reminder(&mut core, &mut items, input, &receipt, || {
        recovery_box_input(&reports)
    });
    let reminder = items_text(&items, LOCAL_DRAFT_WARNING);
    assert!(matches!(recovery_action(&items).2.as_slice(),
        [(footer_id, footer_end)] if *footer_id == footer && *footer_end > px(0.0)
    ));
    assert_visible_warning_start(&mut core, &items[before_warning..], footer, reminder);

    let narrow = Environment {
        font_scale: environment.font_scale,
        ..shown_at(Os::Windows, size(px(403.0), px(184.0)), 2.5)
    };
    let before_resize = items.len();
    resize_recovery_panel(&mut core, &narrow);
    items.extend(settle_recovery_panel(&mut core));
    assert!(matches!(recovery_action(&items).2.as_slice(),
        [(footer_id, footer_end)] if *footer_id == footer && *footer_end > px(0.0)
    ));
    assert_visible_warning_start(&mut core, &items[before_resize..], footer, reminder);
}

#[derive(Clone, Copy)]
enum LocalAnswer {
    Enter,
    Send,
}

const RECOVERY_DRAFT: &str = "a draft for the local model";
const LOCAL_DRAFT_WARNING: &str =
    "You wrote this for the model on this computer. Press Send again to send it to Luna.";

fn answer_local_draft_in_the_short_dock(answer: LocalAnswer) {
    let environment = Environment {
        font_scale: 2.25,
        ..shown_at(Os::Windows, size(px(403.0), px(184.0)), 2.0)
    };
    let (mut core, mut items) = mount_recovery_panel::<true, false>(&environment, None);
    let (receipt, reports) = RECOVERY_BOX.take().expect("the dock is mounted");
    let take_box = || recovery_box_input(&reports);
    let input = labelled(&items, "Message Kumo");
    let (_, _, chain) = recovery_action(&items);
    let &[(footer, _)] = chain.as_slice() else {
        panic!("the short panel has a shared footer");
    };
    core.set_states(input, nsh_core::tailwind::state::FOCUSED);
    items.extend(settle_recovery_panel(&mut core));
    core.set_scroll_offset(footer, point(px(0.0), px(0.0)), u32::MAX);
    items.extend(settle_recovery_panel(&mut core));
    let before_warning = items.len();
    let (source, line) = show_local_reminder(&mut core, &mut items, input, &receipt, take_box);
    let stamp = core.input_stamp(input);
    let submit = EventPayload::Text {
        text: RECOVERY_DRAFT.into(),
        count: 0,
        stamp,
        splice: None,
    };
    let reminder = items_text(&items, LOCAL_DRAFT_WARNING);
    assert_visible_warning_start(&mut core, &items[before_warning..], footer, reminder);
    let send = labelled(&items, "Send");
    let (action, label, chain) = recovery_action(&items);
    let &[(footer, end)] = chain.as_slice() else {
        panic!("recovery and composer keep their footer");
    };
    let path = path_from_root(&items, input);
    let composer = path[path.len() - 2];
    assert!(path.contains(&footer) && path_from_root(&items, reminder).contains(&footer));
    assert!(path_from_root(&items, send).contains(&composer));
    let reading_stop = items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props } if *id == reminder => Some(props.focus_stop(false)),
        _ => None,
    });
    assert_eq!(
        reading_stop,
        Some(true),
        "the short footer has a reminder reading stop"
    );
    assert_recovery_order(&items, [action, reminder, input]);
    assert_recovery_order(&items, [reminder, input, send]);
    assert_recovery_reveal(&mut core, &chain, action, label);
    assert_recovery_reveal(&mut core, &[(footer, end)], send, send);
    assert_reminder_reveal(&mut core, footer, end, reminder);
    core.set_states(input, nsh_core::tailwind::state::FOCUSED);
    assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
    items.extend(settle_recovery_panel(&mut core));
    core.set_scroll_offset(footer, point(px(0.0), end), 0);
    assert_eq!(
        core.input_stamp(input),
        stamp,
        "the same native draft is still mounted"
    );
    assert!(core.component_event(input, EventKind::SubmitEditing, &submit));
    assert!(take_box().is_none(), "held Enter cannot answer the line");
    if matches!(answer, LocalAnswer::Enter) {
        let map = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Keymap(map) => Some(map),
                _ => None,
            })
            .expect("the dock keymap");
        let enter = Keystroke::parse("enter", Os::Windows).expect("a key");
        assert_eq!(map.find(enter, true, true), KeyMatch::Held);
        let KeyMatch::Fire(id) = map.find(enter, true, false) else {
            panic!("a fresh Enter answers the line");
        };
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(f64::from(id)))
        ));
    } else {
        assert!(core.component_event(
            send,
            EventKind::Press,
            &EventPayload::Press(PressEvent {
                clicks: 1,
                ..Default::default()
            })
        ));
    }
    assert!(
        matches!(take_box(), Some(BoxInput::PressAgain { source: again, words, line: under, .. })
            if again == source && words == RECOVERY_DRAFT && under == line),
        "the answer carries the same draft, source and line"
    );
}

fn assert_visible_warning_start(
    core: &mut Core<TextEngine>,
    shown: &[MountItem],
    footer: NodeId,
    reminder: NodeId,
) {
    let position = shown.iter().rev().find_map(|item| match item {
        MountItem::Command {
            id,
            command: Command::ScrollTo { y, .. },
        } if *id == footer => Some(*y),
        _ => None,
    });
    // Without a command the core's own offset stands, which follows words that wrap again above it.
    if let Some(position) = position {
        core.set_scroll_offset(footer, point(px(0.0), position), u32::MAX);
    }
    let viewport = visible_frame(core, footer);
    let start = visible_frame(core, reminder).top();
    assert!(
        start >= viewport.top() && start < viewport.bottom(),
        "the warning must start in view after the first press; warning {start:?}, viewport {viewport:?}"
    );
}

fn assert_reminder_reveal(
    core: &mut Core<TextEngine>,
    footer: NodeId,
    end: Points,
    reminder: NodeId,
) {
    let clip = visible_frame(core, footer);
    core.set_scroll_offset(footer, point(px(0.0), end), 0);
    let frame = visible_frame(core, reminder);
    let mut offset = (end
        + nsh_core::scroll::reveal_focus_delta(
            frame.top() - clip.top(),
            frame.bottom() - clip.top(),
            clip.size.height,
        ))
    .clamp(px(0.0), end);
    core.set_scroll_offset(footer, point(px(0.0), offset), 0);
    drop(settle_recovery_panel(core));
    for (arrow, up) in [("ArrowUp", true), ("ArrowDown", false)] {
        let stroke =
            Keystroke::parse(if up { "up" } else { "down" }, Os::Windows).expect("an arrow");
        assert!(core.key_captured(reminder, Some(&stroke)));
        let mut key = nsh_core::KeyEvent::default();
        key.key = arrow.into();
        key.default_prevented = true;
        let event = EventPayload::Key(key);
        loop {
            assert!(core.component_event(reminder, EventKind::KeyDown, &event));
            let next = settle_recovery_panel(core)
                .iter()
                .find_map(|item| match item {
                    MountItem::Command {
                        id,
                        command: Command::ScrollTo { y, .. },
                    } if *id == footer => Some(*y),
                    _ => None,
                })
                .expect("the arrow scrolls the footer")
                .clamp(px(0.0), end);
            let step = if up { offset - next } else { next - offset };
            assert!(
                step > px(0.0) && step <= clip.size.height,
                "the key must reveal the next part without skipping any"
            );
            offset = next;
            core.set_scroll_offset(footer, point(px(0.0), offset), 0);
            drop(settle_recovery_panel(core));
            let frame = visible_frame(core, reminder);
            if (up && frame.top() >= clip.top()) || (!up && frame.bottom() <= clip.bottom()) {
                break;
            }
        }
    }
}

fn recovery_box_input(reports: &async_channel::Receiver<NativeEvent>) -> Option<BoxInput> {
    use crate::platform::shell::chat::compose::Input;

    std::iter::from_fn(|| reports.try_recv().ok()).find_map(|event| match event {
        NativeEvent::Compose(_, Input::Box(input)) => Some(input),
        _ => None,
    })
}

/// Custody while the panel shows `slot`'s conversation.
fn custody_showing(slot: SlotKey) -> kumochi_shell_core::custody::Custody {
    use kumochi_shell_core::custody::{Custody, Shown};

    let mut custody = Custody::default();
    if slot != SlotKey::Kumo {
        drop(custody.intent(Shown::Detail(slot)));
    }
    custody
}

fn enter_recovery_draft(
    core: &mut Core<TextEngine>,
    items: &mut Vec<MountItem>,
    tell: &impl Fn(BoxTold),
    take_box: &impl Fn() -> Option<BoxInput>,
) -> (
    kumochi_shell_core::custody::Custody,
    kumochi_shell_core::custody::EditorId,
) {
    use kumochi_shell_core::custody::{Field, Host, Reader};

    let Some(BoxInput::Enter { editor, slot, pane }) = take_box() else {
        panic!("the dock asks for its slot");
    };
    let mut custody = custody_showing(slot);
    assert_eq!(
        custody.spoken_home(slot, RECOVERY_DRAFT.into(), &Reader::Local),
        None
    );
    let entered = custody.enter(editor, Host(0), Field::Box, slot, pane);
    tell(BoxTold::Entered { editor, entered });
    items.extend(settle_recovery_panel(core));
    let Some(BoxInput::Answered { id, answer }) = take_box() else {
        panic!("the editor took the draft");
    };
    assert_eq!(custody.answered(id, answer), None);
    (custody, editor)
}

fn show_local_reminder(
    core: &mut Core<TextEngine>,
    items: &mut Vec<MountItem>,
    input: NodeId,
    receipt: &Sender<Told>,
    take_box: impl Fn() -> Option<BoxInput>,
) -> (
    kumochi_shell_core::custody::Source,
    kumochi_shell_core::custody::Reminder,
) {
    use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient, ThreadId};
    use kumochi_shell_core::custody::{Facts, Kind, Pressed, Reader};

    let tell = |told| {
        receipt
            .try_send(Told::Box(told))
            .expect("the mounted panel takes the receipt");
    };
    let (mut custody, editor) = enter_recovery_draft(core, items, &tell, &take_box);
    let submit = EventPayload::Text {
        text: RECOVERY_DRAFT.into(),
        count: 0,
        stamp: core.input_stamp(input),
        splice: None,
    };
    assert!(core.component_event(input, EventKind::SubmitEditing, &submit));
    let Some(BoxInput::Press { source, words, .. }) = take_box() else {
        panic!("the first Enter asks the pump to send");
    };
    assert_eq!(words, RECOVERY_DRAFT);
    let facts = Facts {
        pair: Some(1),
        admission: kumochi_shell_core::presence::typing::Admission::Proceed,
        main: Some(ThreadId(1)),
        turn: 1,
        working: None,
        connected: kumochi_shell_core::threads::chat::Connected::Something,
        needs_you: &[],
        to: Reader::Cloud(ScreenRecipient {
            connection: ConnectionKind::ChatGpt,
            slug: ModelSlug::new("luna").expect("a slug"),
        }),
    };
    let Pressed::Reminded(line) = custody.press(source, Kind::Plain, &facts) else {
        panic!("the first press must not send local words to the cloud");
    };
    tell(BoxTold::Remind {
        editor,
        line,
        model: "Luna".into(),
    });
    items.extend(settle_recovery_panel(core));
    (source, line)
}

fn mount_recovery_panel<const LOCAL_DRAFT: bool, const REDOCK: bool>(
    environment: &Environment,
    task: Option<&'static str>,
) -> (Core<TextEngine>, Vec<MountItem>) {
    mount_panel_without_model::<LOCAL_DRAFT, REDOCK>(environment, (task, true))
}

fn mount_panel_without_model<const LOCAL_DRAFT: bool, const REDOCK: bool>(
    environment: &Environment,
    (task, card): (Option<&'static str>, bool),
) -> (Core<TextEngine>, Vec<MountItem>) {
    mount_task_panel::<LOCAL_DRAFT, REDOCK>(environment, (task, card, false))
}

fn mount_task_panel<const LOCAL_DRAFT: bool, const REDOCK: bool>(
    environment: &Environment,
    (task, card, stopped): (Option<&'static str>, bool, bool),
) -> (Core<TextEngine>, Vec<MountItem>) {
    let mut core = Core::new(TextEngine::default(), environment.window);
    core.set_content_culling(true);
    core.set_tree_order_tracking(true);
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    resize_recovery_panel(&mut core, environment);
    core.mount_root(&Root::new::<PanelWithoutModel<LOCAL_DRAFT, REDOCK>>(
        move || PanelWithoutModelProps {
            task: task.map(str::to_owned),
            card,
            stopped,
        },
    ));
    let mut items = settle_recovery_panel(&mut core);
    if task.is_some() {
        activate_tab(&mut core, tab_node(&items, "Tasks"));
        items.extend(settle_recovery_panel(&mut core));
        items.extend(next_frame(&mut core));
        items.extend(settle_recovery_panel(&mut core));
    }
    (core, items)
}

fn recovery_panel_cases(
    os: Os,
    ratio: f32,
    cases: &[(Size<Points>, f32, bool)],
    draft: Option<&str>,
    task: Option<&'static str>,
) {
    let (extent, scale, _) = cases[0];
    let environment = |extent, font_scale| Environment {
        font_scale,
        ..shown_at(os, extent, ratio)
    };
    let (mut core, mut items) =
        mount_recovery_panel::<false, false>(&environment(extent, scale), task);
    let (button, label, _) = recovery_action(&items);
    let button_path = path_from_root(&items, label);
    let hint = task.map_or_else(|| "Message Kumo".into(), |title| format!("Message {title}"));
    let input = labelled(&items, &hint);
    let input_path = path_from_root(&items, input);
    let composer = input_path[input_path.len() - 2];
    let header = tab_node(&items, "Settings");
    let task_heading = task.map(|title| items_text(&items, title));
    if let Some(draft) = draft {
        core.input_changed(input, draft, 1);
        assert!(core.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: draft.into(),
                count: 1,
                stamp: core.input_stamp(input),
                splice: None,
            }
        ));
        items.extend(settle_recovery_panel(&mut core));
    }
    for (index, &(extent, scale, sharing)) in cases.iter().enumerate() {
        resize_recovery_panel(&mut core, &environment(extent, scale));
        let resized = settle_recovery_panel(&mut core);
        assert!(!resized.iter().any(|item| matches!(item,
            MountItem::Remove { id } | MountItem::Delete { id } | MountItem::InputValue { id, .. }
            | MountItem::Command { id, command: Command::Focus | Command::Blur | Command::SetSelection { .. } }
            if *id == input
        )), "resizing must not reset the native editor");
        let resize_items = items.len();
        items.extend(resized);
        let chain = recovery_scroll_chain(&items, &button_path);
        assert!(
            frame_of(&items, button).bottom() <= frame_of(&items, composer).top(),
            "the recovery action must not paint over or past the composer",
        );
        let [(footer, footer_end)] = chain.as_slice() else {
            panic!("the recovery card and editor share one bounded viewport");
        };
        if index > 0 && sharing && !cases[index - 1].2 {
            assert!(
                items[resize_items..].iter().any(|item| matches!(item,
                    MountItem::Command { id, command: Command::ScrollTo { y, animated: false, .. } }
                    if id == footer && (*y - *footer_end).abs() < px(0.5)
                )),
                "shortening the dock with the editor focused reveals it without asking for focus"
            );
        }
        assert!(input_path.contains(footer));
        assert_eq!(
            *footer_end > px(0.5),
            sharing,
            "{os:?}, {extent:?}, {scale}"
        );
        let button_height = frame_of(&items, button).size.height;
        if scale > 2.0 {
            assert!(button_height >= px(38.0), "the enlarged label fits");
        } else {
            assert_eq!(
                button_height,
                px(28.0),
                "the card keeps its compact action when the label fits"
            );
        }
        assert_recovery_order(&items, [header, button, input]);
        let anchored_header = visible_frame(&core, header);
        let anchored_task = task_heading.map(|node| visible_frame(&core, node));
        assert_recovery_reveal(&mut core, &chain, button, label);
        core.set_states(input, nsh_core::tailwind::state::FOCUSED);
        assert_composer_reveal(&mut core, (*footer, *footer_end), input, composer);
        assert_eq!(visible_frame(&core, header), anchored_header);
        assert_eq!(
            task_heading.map(|node| visible_frame(&core, node)),
            anchored_task
        );
        if index + 1 == cases.len() {
            press_recovery(&mut core, &items, (*footer, *footer_end), button, header);
        }
    }
}

fn recovery_action(items: &[MountItem]) -> (NodeId, NodeId, Vec<(NodeId, Points)>) {
    let label = items_text(items, "Open Connections");
    let path = path_from_root(items, label);
    let button = path
        .iter()
        .rev()
        .copied()
        .find(|node| {
            items.iter().any(|item| {
                matches!(item, MountItem::ViewProps { id, props }
                if id == node && props.accessibility.role == AccessibilityRole::Button && props.focus_stop(true))
            })
        })
        .expect("Open Connections button");
    (button, label, recovery_scroll_chain(items, &path))
}

fn recovery_scroll_chain(items: &[MountItem], button_path: &[NodeId]) -> Vec<(NodeId, Points)> {
    button_path
        .iter()
        .rev()
        .filter_map(|node| {
            items.iter().rev().find_map(|item| match item {
                MountItem::ScrollContent { id, size } if id == node => Some((
                    *id,
                    (size.height - frame_of(items, *id).size.height).max(px(0.0)),
                )),
                _ => None,
            })
        })
        .collect()
}

fn resize_recovery_panel(core: &mut Core<TextEngine>, environment: &Environment) {
    core.set_viewport(environment.window);
    core.set_font_scale(environment.font_scale);
    core.set_environment(*environment);
}

fn visible_frame(core: &Core<TextEngine>, node: NodeId) -> nsh_core::Bounds<Points> {
    let m = core
        .measure(node)
        .unwrap_or_else(|| panic!("node {node} lost its geometry"));
    nsh_core::Bounds::new(m.page, m.frame.size)
}

fn assert_recovery_order(items: &[MountItem], stops: [NodeId; 3]) {
    let order = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::TreeOrder(order) => Some(order),
            _ => None,
        })
        .expect("mounted keyboard order");
    let [before, action, after] = stops.map(|node| {
        order
            .iter()
            .position(|&id| id == node)
            .expect("mounted stop")
    });
    assert!(before < action && action < after);
}

#[track_caller]
fn assert_recovery_reveal(
    core: &mut Core<TextEngine>,
    chain: &[(NodeId, Points)],
    button: NodeId,
    label: NodeId,
) {
    let ring = px(2.0 * kumochi_shell_core::button::RING);
    for from_end in [false, true] {
        for &(id, end) in chain {
            core.set_scroll_offset(id, point(px(0.0), if from_end { end } else { px(0.0) }), 0);
        }
        for &(id, end) in chain {
            let view = visible_frame(core, id);
            let focus = visible_frame(core, button);
            let delta = nsh_core::scroll::reveal_focus_delta(
                focus.top() - view.top(),
                focus.bottom() - view.top(),
                view.size.height,
            );
            let before = if from_end { end } else { px(0.0) };
            core.set_scroll_offset(id, point(px(0.0), (before + delta).clamp(px(0.0), end)), 0);
        }
        let target = visible_frame(core, button);
        let label = visible_frame(core, label);
        for &(id, _) in chain {
            let clip = visible_frame(core, id);
            assert!(clip.top() <= (target.top() - ring).min(label.top()) + px(0.5));
            assert!(clip.bottom() >= (target.bottom() + ring).max(label.bottom()) - px(0.5));
        }
    }
}

fn assert_composer_reveal(
    core: &mut Core<TextEngine>,
    (footer, end): (NodeId, Points),
    input: NodeId,
    composer: NodeId,
) {
    assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
    let focused = settle_recovery_panel(core);
    if end > px(0.5) {
        assert!(
            focused.iter().any(|item| matches!(item,
                MountItem::Command { id, command: Command::ScrollTo { y, animated: false, .. } }
                if *id == footer && (*y - end).abs() < px(0.5)
            )),
            "focusing the editor returns to the end of the footer"
        );
    }
    core.set_scroll_offset(footer, point(px(0.0), end), 0);
    let view = visible_frame(core, footer);
    let box_frame = visible_frame(core, composer);
    assert!(view.top() <= box_frame.top() && box_frame.bottom() <= view.bottom());
}

fn press_recovery(
    core: &mut Core<TextEngine>,
    items: &[MountItem],
    (footer, end): (NodeId, Points),
    button: NodeId,
    settings: NodeId,
) {
    let view = visible_frame(core, footer);
    let ring = px(2.0 * kumochi_shell_core::button::RING);
    let offset = (frame_of(items, button).top() - view.top() - px(16.0)).clamp(px(0.0), end);
    core.set_scroll_offset(footer, point(px(0.0), offset), 0);
    let target = visible_frame(core, button);
    assert!(view.top() <= target.top() - ring && view.bottom() >= target.bottom() + ring);
    assert!(core.component_event(
        button,
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            page_position: target.center(),
            clicks: 1,
            ..Default::default()
        })
    ));
    let selected = settle_recovery_panel(core);
    assert!(
        selected
            .iter()
            .any(|item| matches!(item, MountItem::ViewProps { id, props }
                if *id == settings && props.accessibility.state.selected
            )),
        "Open Connections takes the user to Settings"
    );
}

fn settle_recovery_panel(core: &mut Core<TextEngine>) -> Vec<MountItem> {
    let mut items = Vec::new();
    for _ in 0..12 {
        core.run_component_tasks();
        let batch = core.commit();
        let mut events = Vec::new();
        core.take_events(&mut events);
        if batch.is_none() && events.is_empty() {
            return items;
        }
        items.extend(batch.into_iter().flat_map(|batch| batch.items));
        for event in events {
            match event {
                JsEvent::Event(id, kind, payload) => {
                    core.component_event(id, kind, &payload);
                }
                JsEvent::LayoutListener {
                    host,
                    id,
                    listener,
                    frame,
                } => {
                    core.component_layout(host, id, &listener, frame);
                }
                _ => {}
            }
        }
    }
    panic!("the recovery layout did not settle");
}

#[test]
fn a_short_docked_panel_contains_the_offline_drafts_editing_viewport() {
    let scale = 3.0;
    let placement = Placement::from(panel_at(1, [0, 0, 1280, 696], scale));
    let [_, _, width, height] = placement.points();
    let short = size(px(width), px(height));
    let (mut core, mut items) = mount_at::<MountedPanel<true, true>>(Os::Windows, short, scale);
    core.run_component_tasks();
    items.extend(core.commit().expect("the draft shows").items);
    let notice = items_text(
        &items,
        "Not connected to the background process. Your message stays here.",
    );
    let input = labelled(&items, "Message Kumo");
    let send = labelled(
        &items,
        "Send, unavailable while the background process isn't connected",
    );
    core.set_states(input, nsh_core::tailwind::state::FOCUSED);
    items.extend(core.commit().expect("focus ring").items);
    let path = path_from_root(&items, input);
    let card = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewStyle { id, style }
                if path.contains(id) && style.outline.is_visible() =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("the focused card");
    assert!(path_from_root(&items, send).contains(&card));
    assert_eq!(px(height), px(184.0), "the placed panel's settled clip");

    for extent in [
        short,
        size(px(520.0), px(480.0)),
        size(px(520.0), px(600.0)),
    ] {
        if extent != short {
            core.set_viewport(extent);
            core.set_environment(shown_at(Os::Windows, extent, scale));
            items.extend(core.commit().expect("the panel grew").items);
        }
        let content = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::InputContent { id, content } if *id == input => Some(*content),
                _ => None,
            })
            .expect("the editor's client rectangle");
        let editor = core.measure(input).expect("the same editor");
        let top = editor.page.y + content.origin.y;
        let bottom = top + content.size.height;
        let left = editor.page.x + content.origin.x;
        assert!(
            bottom <= extent.height,
            "the editing client ends at {bottom:?}, below the panel's {:?} clip",
            extent.height
        );
        assert!(content.size.height >= px(20.0));
        assert!(
            left >= px(0.0)
                && content.size.width > px(0.0)
                && left + content.size.width <= extent.width
        );
        assert_offline_editor(&items, input, send);
        let message = core.measure(notice).expect("the offline notice");
        let frame = core.measure(card).expect("the card");
        let button = core.measure(send).expect("the Send button");
        assert!(message.page.y >= px(60.0) && message.frame.size.height >= px(20.0));
        assert!(message.page.y + message.frame.size.height + px(4.0) <= frame.page.y);
        assert!(frame.page.y <= top && bottom <= button.page.y);
        assert_eq!(button.frame.size.height, px(28.0));
        assert!(button.page.y + button.frame.size.height <= frame.page.y + frame.frame.size.height);
        assert!(frame.page.y + frame.frame.size.height + px(4.0) <= extent.height);
        assert!(
            button.frame.size.width > px(0.0)
                && button.page.x >= px(0.0)
                && button.page.x + button.frame.size.width <= extent.width
        );
        if extent != short {
            assert_eq!(content.size.height, px(120.0));
            assert_eq!(editor.frame.size.height, px(144.0));
            assert_eq!(button.page.y + px(28.0 + 8.0 + 1.0 + 20.0), extent.height);
        }
    }
}

fn assert_offline_editor(items: &[MountItem], input: NodeId, send: NodeId) {
    assert_eq!(
        items.iter().rev().find_map(|item| match item {
            MountItem::InputValue { id, text, .. } if *id == input => Some(text.as_str()),
            _ => None,
        }),
        Some(SIX_LINES)
    );
    assert_eq!(
        items.iter().rev().find_map(|item| match item {
            MountItem::Input { id, config } if *id == input =>
                Some((config.multiline, config.editable)),
            _ => None,
        }),
        Some((true, true))
    );
    assert_eq!(
        items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == send =>
                Some(props.accessibility.state.disabled),
            _ => None,
        }),
        Some(true)
    );
}

#[test]
fn a_display_change_keeps_an_unfinished_arrival_until_its_placement_is_lost() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    for (stage, name) in [
        (Admission::Placing, "placing"),
        (Admission::Shaping, "shaping"),
        (Admission::Acquiring, "acquiring"),
    ] {
        let (send, reports) = async_channel::unbounded();
        let panel = Panel::new(send, Owner::detached());
        let now = Instant::now();
        let (arrival, _stopped) = panel.begin(1, now);
        panel.window_life.set(Some(1));
        panel
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        let first = panel_at(1, [0, 0, 1920, 1040], 1.0);
        panel.fit(|f| f.open(first.into()));
        panel.admission.set(stage);

        let moved = panel_at(1, [0, 0, 2560, 1400], 1.5);
        panel.placed(Some(moved));
        assert!(
            reports.is_empty(),
            "a valid replacement is not a refusal while {name}"
        );
        assert!(
            panel
                .arriving
                .borrow()
                .as_ref()
                .is_some_and(|a| a.opening == 1 && a.due == arrival.due && a.live(now)),
            "the same opening keeps its deadline"
        );
        assert!(panel.fit.get().wanted() == Some(moved.into()));
        assert!(panel.admission.get() == stage, "no step is repeated");

        panel.placed(None);
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Typing(TypingEvent::Refused(1)))
        ));
        assert!(panel.arriving.borrow().is_none() && !arrival.live(now));
        panel.placed(Some(first));
        assert!(reports.is_empty(), "a refusal stays refused");
        assert!(panel.fit.get().wanted() == Some(moved.into()));
    }
}

#[test]
fn a_reused_fields_late_callbacks_are_not_reported_for_the_next_opening() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    let now = Instant::now();
    panel.window_life.set(Some(1));
    panel
        .window
        .replace(Some(nsh_core::element::desktop::main_window()));
    let (_first, _stopped) = panel.begin(1, now);
    panel.finish(1, TypingEvent::Activated(1), now);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Activated(1)))
    ));
    panel.admission.set(Admission::Confirming);
    assert!(
        panel
            .end_opening(&TypingAsk::Hide {
                opening: 1,
                restore: false
            })
            .is_some()
    );

    for stage in [Admission::Placing, Admission::Shaping] {
        let (_second, _stopped) = panel.begin(2, now);
        panel.admission.set(stage);
        panel.escape(1);
        panel.field_focused(1);
        assert!(
            reports.is_empty(),
            "Escape and focus sent before the reopen was shown belong to the first opening"
        );
        assert!(panel.admission.get() == stage);
    }
    panel.admission.set(Admission::Acquiring);
    panel.escape(1);
    assert!(
        matches!(
            reports.try_recv(),
            Ok(NativeEvent::Typing(TypingEvent::Escape(2)))
        ),
        "the shown panel's own Escape closes it"
    );
    for stage in [Admission::Focusing, Admission::Confirming] {
        panel.admission.set(stage);
        panel.escape(1);
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Typing(TypingEvent::Escape(2)))
        ));
    }
    panel.admission.set(Admission::Acquiring);
    panel.field_focused(1);
    assert!(
        reports.is_empty() && panel.admission.get() == Admission::Acquiring,
        "a focus before the foreground is taken confirms nothing"
    );

    panel.finish(2, TypingEvent::Refused(2), now);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Refused(2)))
    ));
    panel.escape(1);
    panel.field_focused(1);
    assert!(reports.is_empty(), "a refused opening reports nothing more");

    let (_third, _stopped) = panel.begin(3, now);
    panel.admission.set(Admission::Acquiring);
    panel.window_life.set(Some(3));
    panel.escape(1);
    assert!(
        reports.is_empty(),
        "a discarded field's Escape reports nothing"
    );
}

#[test]
fn foreground_transaction_keeps_the_acquired_window_until_field_rollback() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    for (stage, late) in [
        (Admission::Acquiring, false),
        (Admission::Focusing, false),
        (Admission::Confirming, true),
    ] {
        let (send, reports) = async_channel::unbounded();
        let panel = Panel::new(send, Owner::detached());
        let now = Instant::now();
        let (arrival, _stopped) = panel.begin(7, now);
        panel.window_life.set(Some(7));
        panel
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        panel.admission.set(stage);
        if late {
            panel.finish(7, TypingEvent::Activated(7), arrival.due);
        } else {
            panel.finish(7, TypingEvent::Refused(7), now);
        }
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Typing(TypingEvent::Refused(7)))
        ));
        assert_eq!(
            panel.window_life.get(),
            Some(7),
            "the acquired HWND must survive until rollback"
        );
        panel.finish(7, TypingEvent::Activated(7), now);
        assert!(
            reports.is_empty(),
            "a late callback cannot complete a refused opening"
        );
        assert_eq!(
            panel.end_opening(&TypingAsk::Hide {
                opening: 7,
                restore: false
            }),
            Some(TypingAsk::Hide {
                opening: 7,
                restore: true
            })
        );
        assert_eq!(
            panel.end_opening(&TypingAsk::Hide {
                opening: 7,
                restore: true
            }),
            None,
            "the failed opening retires only once"
        );
        assert_eq!(
            panel.window_life.get(),
            Some(7),
            "hide must not discard before its native restore turn"
        );
    }
}

#[test]
fn foreground_transaction_confirmed_and_cancelled_openings_respect_the_dismissal_origin() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    for (restore, confirmed, expected_restore) in [
        (false, true, false),
        (true, true, true),
        (false, false, true),
    ] {
        let (send, reports) = async_channel::unbounded();
        let panel = Panel::new(send, Owner::detached());
        let now = Instant::now();
        let (_arrival, _stopped) = panel.begin(2, now);
        panel.admission.set(Admission::Confirming);
        if confirmed {
            panel.finish(2, TypingEvent::Activated(2), now);
            assert!(matches!(
                reports.try_recv(),
                Ok(NativeEvent::Typing(TypingEvent::Activated(2)))
            ));
        }
        assert_eq!(
            panel.end_opening(&TypingAsk::Hide {
                opening: 1,
                restore: !restore
            }),
            None,
            "a stale close does not change ownership"
        );
        assert_eq!(
            panel.end_opening(&TypingAsk::Hide {
                opening: 2,
                restore
            }),
            Some(TypingAsk::Hide {
                opening: 2,
                restore: expected_restore
            })
        );
        panel.finish(2, TypingEvent::Activated(2), now);
        assert!(reports.is_empty(), "a late receipt cannot reactivate");
    }
}

/// An opening with no frame to open at is refused exactly once.
#[test]
fn an_opening_without_a_frame_is_refused_once() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    let (arrival, _stopped) = panel.begin(1, Instant::now());
    panel.open(1, None);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Refused(1)))
    ));
    assert!(
        !arrival.live(Instant::now()),
        "the refusal ends the arrival"
    );
    panel.finish(1, TypingEvent::Activated(1), Instant::now());
    assert!(reports.is_empty(), "a refused opening reports nothing more");
}

/// Settings in the asking shell's last frame, as the brain's `Restarting` ends it.
struct DeletingSettings;

impl Component for DeletingSettings {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::erase::Screen;
        use crate::platform::settings_view;
        use kumochi_shell_core::runs::EraseStatus;
        let settings = Settings {
            screen: signal(Screen {
                status: EraseStatus::Requesting,
                link: kumochi_shell_core::link::LinkState::Restarting,
                ..Screen::default()
            }),
            ..Settings::new(crate::platform::shortcut_section)
        };
        settings_view::content(
            settings,
            || Section::Privacy,
            signal(None),
            (px(160.0), settings_view::section_refs()),
            |_| {},
            |_, _| {},
            |_, _| {},
            (|| true, |_| {}),
        )
    }
}

/// The fresh shell's window while a retry erases (`true`), or after an attempt left something.
struct MaintenanceWindow<const ERASING: bool>;

impl<const ERASING: bool> Component for MaintenanceWindow<ERASING> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::erase::{Page, Screen};
        use kumochi_protocol::message::{Category, Remaining};
        use kumochi_shell_core::runs::{EraseStatus, Maintenance};
        let mut remaining = Remaining::default();
        remaining.add(Category::ClaudeSignIn);
        let settings = Settings {
            screen: signal(Screen {
                window: 1,
                page: Page::Maintenance,
                status: EraseStatus::Maintenance(if ERASING {
                    Maintenance::Erasing
                } else {
                    Maintenance::Incomplete {
                        remaining,
                        retry: Some(2),
                    }
                }),
                link: kumochi_shell_core::link::LinkState::Connected,
                ..Screen::default()
            }),
            ..Settings::new(crate::platform::shortcut_section)
        };
        crate::platform::erase::content(1, settings, |_| {}, |_, _, _, _| {}, |_| {})
    }
}

#[test]
fn the_deleting_row_reads_the_same_on_both_sides_of_the_restart() {
    let texts = |items: &[MountItem]| -> Vec<String> {
        items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { text, .. } => Some(text.text.clone()),
                _ => None,
            })
            .collect()
    };
    let disabled = |items: &[MountItem], label: &str| {
        let node = labelled(items, label);
        items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == node => {
                Some(props.accessibility.state.disabled)
            }
            _ => None,
        })
    };
    let row = |items: &[MountItem], line: &str| {
        let texts = texts(items);
        ["Your data", "Delete everything", line].map(|text| texts.iter().any(|t| t == text))
    };
    let (_settings, settings) = mount::<DeletingSettings>();
    let (_window, window) = mount::<MaintenanceWindow<true>>();
    for (side, items) in [
        ("the asking shell", &settings),
        ("the window during a retry", &window),
    ] {
        assert_eq!(row(items, "Deleting…"), [true; 3], "{side}");
        assert_eq!(
            disabled(items, "Delete everything, Delete…"),
            Some(true),
            "{side}"
        );
    }
    let (_window, incomplete) = mount::<MaintenanceWindow<false>>();
    assert_eq!(
        row(&incomplete, "Couldn’t finish deleting this profile."),
        [true; 3]
    );
    let try_again = items_text(&incomplete, "Try again");
    let button = path_from_root(&incomplete, try_again)
        .into_iter()
        .rev()
        .find_map(|node| {
            incomplete.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if *id == node && props.accessibility.role == AccessibilityRole::Button =>
                {
                    Some(props.accessibility.state.disabled)
                }
                _ => None,
            })
        });
    assert_eq!(button, Some(false), "Try again, in Delete…'s place");
    assert!(
        !incomplete.iter().any(|item| matches!(
            item,
            MountItem::ViewProps { props, .. }
                if props.accessibility.label.as_deref() == Some("Delete everything, Delete…")
        )),
        "no Delete… beside Try again"
    );
}

fn items_text(items: &[MountItem], text: &str) -> NodeId {
    items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text: t, .. } if t.text == text => Some(*id),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no text {text}"))
}

/// Dusk's card in Appearance: its picture's tint and the radio's own fill, at rest, under the
/// pointer and pressed, each as RGBA, with the tint's frame against the card's.
fn dusk_card_tint<C: Component<Props = ()>>() -> ([[u32; 2]; 3], bool) {
    use nsh_core::tailwind::state;
    fn fill(items: &[MountItem], of: NodeId) -> u32 {
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == of => Some(style.background_color.0),
                _ => None,
            })
            .unwrap_or(0)
    }
    let frame = |items: &[MountItem], of: NodeId| {
        items.iter().rev().find_map(|item| match item {
            MountItem::Frame { id, frame } if *id == of => Some(frame.size),
            _ => None,
        })
    };
    let (mut core, items) = mount::<C>();
    let radio = appearance_radio(&items, "Dusk");
    let card = appearance_card(&items, radio);
    let tint = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *parent == card => Some(*child),
            _ => None,
        })
        .expect("the card's last child, its tint");
    let card_size = frame(&items, card).expect("the card's frame");
    let inside = frame(&items, tint)
        == Some(Size::new(
            card_size.width - Points(4.0),
            card_size.height - Points(4.0),
        ));
    let mut seen = items;
    let mut fills = [[0; 2]; 3];
    for (i, states) in [0, state::HOVERED, state::HOVERED | state::PRESSED]
        .into_iter()
        .enumerate()
    {
        core.set_states(radio, states);
        seen.extend(core.commit().map_or_default(|batch| batch.items));
        fills[i] = [fill(&seen, tint), fill(&seen, radio)];
    }
    (fills, inside)
}

#[test]
fn an_appearance_card_s_pointer_tint_stays_inside_its_picture() {
    /// Day's foreground (`1B1A2B`) at 6% under the pointer and 12% pressed, over a clear rest.
    const HOVER: u32 = 0x1B1A_2B0F;
    const PRESS: u32 = 0x1B1A_2B1F;
    let (fills, inside) = dusk_card_tint::<BareSettings>();
    assert!(
        inside,
        "the tint covers the picture inside the card's 2 pt edge"
    );
    assert_eq!(
        fills.map(|[tint, radio]| [tint & 0xff, radio & 0xff]),
        [[0, 0], [0x0f, 0], [0x1f, 0]],
        "only the picture is tinted"
    );
    assert_eq!(fills.map(|[tint, _]| tint), [fills[0][0], HOVER, PRESS]);
}

#[test]
fn an_appearance_card_takes_no_tint_while_its_choice_cant_be_made() {
    let (fills, _) = dusk_card_tint::<BareSettings<true>>();
    assert_eq!(
        fills.map(|[tint, radio]| [tint & 0xff, radio & 0xff]),
        [[0, 0]; 3]
    );
}

#[test]
fn the_theme_says_match_system_follows_your_system() {
    use kumochi_shell_core::strings::Text;
    let (_core, items) = mount::<BareSettings>();
    let parent = |of: NodeId| {
        items.iter().find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == of => Some(*parent),
            _ => None,
        })
    };
    let help = items_text(
        &items,
        "Match system follows your system’s light or dark setting",
    );
    let theme = items_text(&items, &catalog().get(Text::AppearanceLook));
    assert_eq!(
        parent(help),
        parent(theme).and_then(parent),
        "the help sits in Theme's group, under its label"
    );
}

/// An active panel on Settings › Voice, with both voice models installed or neither.
struct VoicePanel<const INSTALLED: bool>;

impl<const INSTALLED: bool> Component for VoicePanel<INSTALLED> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        const BYTES: [u64; 2] = [670_478_772, 65_051_089];
        use crate::platform::erase::Screen;
        use crate::platform::settings_view::VoiceDisplay;
        let (send, _reports) = async_channel::unbounded();
        let settings = Settings {
            screen: signal(Screen {
                appearance_generation: Some(1),
                voice: Some(std::sync::Arc::new(if INSTALLED {
                    VoiceDisplay::installed(BYTES)
                } else {
                    VoiceDisplay::not_installed(BYTES)
                })),
                ..Screen::default()
            }),
            ..Settings::new(crate::platform::shortcut_section)
        };
        let panel = Panel::make(
            send,
            Owner::current(),
            None,
            None,
            Some(settings),
            ViewState::new(),
        );
        panel.window_life.set(Some(1));
        let field = element_ref();
        panel.field.set(Some(field));
        let now = Instant::now();
        let (_arrival, _stopped) = panel.begin(1, now);
        let bodies = panel.bodies(1, field);
        panel.finish(1, TypingEvent::Activated(1), now);
        let header = panel.header.get().expect("the mounted header");
        header.navigate(None, panel.view, |n| {
            n.settings(Some(SettingsTarget::Section(Section::Voice)))
        });
        bodies
    }
}

/// The Voice page's one scroll view, found from a label inside it, and its viewport and content
/// heights.
fn voice_page(items: &[MountItem]) -> (NodeId, Points, Points) {
    use kumochi_shell_core::strings::Text;
    let label = items_text(items, &catalog().get(Text::VoiceHearingYou));
    let scrolls: Vec<NodeId> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Create {
                id,
                kind: nsh_core::ViewKind::Scroll,
            } => Some(*id),
            _ => None,
        })
        .collect();
    let parent = |of: NodeId| {
        items.iter().find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == of => Some(*parent),
            _ => None,
        })
    };
    let page = std::iter::successors(Some(label), |&id| parent(id))
        .find(|id| scrolls.contains(id))
        .expect("the Voice page scrolls inside the panel");
    let viewport = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Frame { id, frame } if *id == page => Some(frame.size.height),
            _ => None,
        })
        .expect("the page's scroll view has a frame");
    let content = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ScrollContent { id, size } if *id == page => Some(size.height),
            _ => None,
        })
        .expect("the page's content has a size");
    (page, viewport, content)
}

/// Every voice setting mounts inside the page's one scroll view, whichever models are installed:
/// layout the text engine doesn't decide.
#[test]
fn the_voice_page_holds_every_setting_in_one_scroll() {
    use kumochi_shell_core::strings::Text;
    let strings = catalog();
    for (models, items) in [
        ("both models installed", mount::<VoicePanel<true>>().1),
        ("neither model installed", mount::<VoicePanel<false>>().1),
    ] {
        let (page, viewport, content) = voice_page(&items);
        assert!(viewport > Points(0.0), "a {viewport:?} view with {models}");
        assert!(content > Points(0.0), "content with {models}");
        for row in [
            Text::VoiceUse,
            Text::VoiceHearingYou,
            Text::VoiceMicrophone,
            Text::SpeakAnswersAloud,
            Text::VoiceTalkingBack,
        ] {
            let label = items_text(&items, &strings.get(row));
            assert!(
                path_from_root(&items, label).contains(&page),
                "{row:?} sits in the page with {models}"
            );
        }
    }
}

/// The real panel height holds the Voice page with both models installed and with neither, as
/// the native text engines measure it. Elsewhere the approximation overstates text, so only the
/// page's content is checked there.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn the_voice_page_fits_the_panel_without_scrolling() {
    for (models, items) in [
        ("both models installed", mount::<VoicePanel<true>>().1),
        ("neither model installed", mount::<VoicePanel<false>>().1),
    ] {
        let (_, viewport, content) = voice_page(&items);
        assert!(
            content <= viewport,
            "with {models}, the Voice page is {content:?} tall in a {viewport:?} view"
        );
    }
}

/// A node's distance from the top of the window, from the frames along its path.
fn top(items: &[MountItem], id: NodeId) -> f32 {
    path_from_root(items, id)
        .into_iter()
        .filter_map(|node| {
            items.iter().rev().find_map(|item| match item {
                MountItem::Frame { id, frame } if *id == node => Some(frame.origin.y.0),
                _ => None,
            })
        })
        .sum()
}

/// General's two name fields, Kumo's first, apart from the multiline help box.
fn name_fields(items: &[MountItem]) -> [NodeId; 2] {
    let mut inputs: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Input { id, config } if !config.multiline => Some(*id),
            _ => None,
        })
        .collect();
    inputs.sort_by(|a, b| top(items, *a).total_cmp(&top(items, *b)));
    inputs.try_into().expect("two name fields")
}

/// General as Paper lays it out: both names as fields, then Language, Bar position, the frame
/// rate and Quit.
#[test]
fn general_shows_paper_s_rows_with_both_names_as_fields() {
    use kumochi_shell_core::strings::Text;
    let (core, items) = mount::<BareSettings<false, true>>();
    let quit = catalog().with_app(Text::QuitApp);
    let rows = [
        "Kumo’s name",
        "Your name",
        "Language",
        "Bar position",
        "Kumo’s frame rate",
        quit.as_str(),
    ];
    let mut shown: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Text { id, text, .. } if rows.contains(&&*text.text) => {
                Some((top(&items, *id), &*text.text))
            }
            _ => None,
        })
        .collect();
    shown.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(
        shown.into_iter().map(|(_, text)| text).collect::<Vec<_>>(),
        rows
    );
    let [kumo, user] = name_fields(&items);
    let value = |input| {
        items.iter().rev().find_map(|item| match item {
            MountItem::InputValue { id, text, .. } if *id == input => Some(text.clone()),
            _ => None,
        })
    };
    assert_eq!((value(kumo).as_deref(), value(user)), (Some("Kumo"), None));
    assert!(
        [kumo, user].into_iter().all(|input| {
            !core.listens(input, EventKind::KeyPress) && !core.listens(input, EventKind::KeyDown)
        }),
        "a name field keeps no Esc of its own: the panel's Esc goes to Esc's shared order"
    );
    let editable = |input| {
        items.iter().rev().find_map(|item| match item {
            MountItem::Input { id, config } if *id == input => Some(config.editable),
            _ => None,
        })
    };
    assert_eq!(
        (editable(kumo), editable(user)),
        (Some(true), Some(false)),
        "a name takes no typing while its save is in flight"
    );
    let (help, config) = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Input { id, config } if config.multiline => Some((*id, &**config)),
            _ => None,
        })
        .expect("the help box is the one multiline field");
    assert_eq!(config.max_length, Some(2000), "bounded at the field");
    assert_eq!(value(help), None, "empty until the person writes");
    let notes = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == user => props.accessibility.described_by,
            _ => None,
        })
        .expect("Your name's notes describe its field");
    let described: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Text { id, text, .. } if path_from_root(&items, *id).contains(&notes) => {
                Some(&*text.text)
            }
            _ => None,
        })
        .collect();
    assert_eq!(described, ["Leave it blank if you like", "Saving…"]);
    let position = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { props, .. }
                if props.accessibility.label.as_deref() == Some("Bar position") =>
            {
                props.accessibility.value.as_ref()?.text.clone()
            }
            _ => None,
        })
        .expect("the bar position dropdown");
    assert_eq!(&*position, "Top center");
}

/// General's help box keeps its title and hint readable: Small's 520-point panel stacks the box
/// under them, a wide window keeps it beside them and inside the row's right edge.
#[test]
fn general_stacks_the_help_box_only_in_the_compact_panel() {
    let frame = |items: &[MountItem], node| {
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Frame { id, frame } if *id == node => Some(*frame),
                _ => None,
            })
            .expect("laid out")
    };
    let parent = |items: &[MountItem], node| {
        items.iter().rev().find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == node => Some(*parent),
            _ => None,
        })
    };
    for (extent, stacked) in [
        (size(px(520.0), px(600.0)), true),
        (size(px(920.0), px(720.0)), false),
    ] {
        let (mut core, mut items) = mount_at::<MountedPanel<true>>(Os::Windows, extent, 1.0);
        activate_tab(&mut core, tab_node(&items, "Settings"));
        items.extend(core.commit().expect("Settings opened").items);
        activate_tab(&mut core, tab_node(&items, "General"));
        items.extend(core.commit().expect("General opened").items);
        let text = |prefix: &str, end: &str| {
            items
                .iter()
                .find_map(|item| match item {
                    MountItem::Text { id, text, .. }
                        if text.text.starts_with(prefix) && text.text.ends_with(end) =>
                    {
                        Some(*id)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no text starting {prefix:?}"))
        };
        let help = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Input { id, config } if config.multiline => Some(*id),
                _ => None,
            })
            .expect("the help box");
        let (label_id, hint_id) = (text("How ", " should help"), text("Anything you want ", ""));
        let (label, hint, field) = (
            frame(&items, label_id),
            frame(&items, hint_id),
            frame(&items, help),
        );
        assert!(
            label.size.width >= Points(200.0) && hint.size.width >= Points(200.0),
            "the title {label:?} and hint {hint:?} are squeezed in {extent:?}"
        );
        let (label_top, hint_top, field_top) = (
            top(&items, label_id),
            top(&items, hint_id),
            top(&items, help),
        );
        if stacked {
            assert!(
                field_top >= hint_top + hint.size.height.0,
                "the help box {field:?} should sit under the hint in {extent:?}"
            );
        } else {
            assert!(
                field_top < label_top + label.size.height.0
                    && label_top < field_top + field.size.height.0,
                "the help box {field:?} should share the title's line in {extent:?}"
            );
            let wrapper = parent(&items, help).expect("the help box's lane");
            let row = parent(&items, wrapper).expect("the help box's row");
            let right = frame(&items, wrapper).origin.x.0 + field.origin.x.0 + field.size.width.0;
            assert!(
                right <= frame(&items, row).size.width.0,
                "the help box ends at {right} outside its row in {extent:?}"
            );
        }
    }
}

#[test]
fn a_custom_bar_position_can_be_replaced_by_its_nearest_named_anchor() {
    for custom in [true, false] {
        GENERAL_PRESSES.with(|all| all.borrow_mut().clear());
        let (mut core, mut items) = if custom {
            mount::<BareSettings<false, true, false, true>>()
        } else {
            mount::<BareSettings<false, true>>()
        };
        let trigger = labelled(&items, "Bar position");
        let access = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == trigger => Some(&props.accessibility),
                _ => None,
            })
            .expect("the position dropdown has accessibility properties");
        let value = access.value.as_ref().and_then(|value| value.text.clone());
        let notes = access
            .described_by
            .expect("the position dropdown has notes");
        let has_hint = items.iter().any(|item| {
            matches!(item, MountItem::Text { id, text, .. }
                if text.text == "Nearest: Top left" && path_from_root(&items, *id).contains(&notes))
        });

        choose_bar_position(
            &mut core,
            &mut items,
            trigger,
            Os::Windows,
            &["down", "enter"],
        );
        let presses = GENERAL_PRESSES.take();
        if custom {
            assert_eq!(
                (value.as_deref(), has_hint, presses),
                (
                    Some("Custom position"),
                    true,
                    vec![(1, GeneralPress::Position(DockPosition::TopLeft))]
                )
            );
        } else {
            assert_eq!(
                (value.as_deref(), has_hint, presses),
                (Some("Top center"), false, vec![])
            );
        }
    }
}

pub(super) fn choose_bar_position(
    core: &mut Core<TextEngine>,
    items: &mut Vec<MountItem>,
    trigger: NodeId,
    os: Os,
    keys: &[&str],
) {
    assert!(core.component_event(trigger, EventKind::Focus, &EventPayload::None));
    for key in keys {
        let stroke = Keystroke::parse(key, os).expect("a picker key");
        items.extend(core.commit().map_or_default(|batch| batch.items));
        let binding = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Keymap(map) => Some(map),
                _ => None,
            })
            .and_then(|map| map.find_at(ROOT_ID, stroke, false, true, false).fired())
            .unwrap_or_else(|| panic!("the position dropdown handles {key}"));
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(f64::from(binding)))
        ));
    }
}

/// Whether screen readers pass over `id`, by its latest style and properties.
fn unread(items: &[MountItem], id: NodeId) -> bool {
    let hidden = |of: fn(&MountItem) -> Option<(NodeId, bool)>| {
        let mut latest = items.iter().rev().filter_map(of);
        latest
            .find(|(node, _)| *node == id)
            .is_some_and(|(_, hidden)| hidden)
    };
    hidden(|item| match item {
        MountItem::ViewStyle { id, style } => Some((*id, style.hidden)),
        _ => None,
    }) || hidden(|item| match item {
        MountItem::ViewProps { id, props } => Some((*id, props.accessibility.hidden)),
        _ => None,
    })
}

fn assert_bar_position(items: &[MountItem], trigger: NodeId, value: &str, notes: &[&str]) {
    let order = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::TreeOrder(order) => Some(order),
            _ => None,
        })
        .expect("the mounted tree order");
    assert!(
        order.contains(&trigger),
        "the original picker is still mounted"
    );
    assert!(
        !items.iter().any(|item| matches!(
            item, MountItem::Remove { id } | MountItem::Delete { id } if *id == trigger
        )),
        "the original picker was never detached"
    );
    let access = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == trigger => Some(&props.accessibility),
            _ => None,
        })
        .expect("the position dropdown has accessibility properties");
    assert_eq!(
        access.value.as_ref().and_then(|v| v.text.as_deref()),
        Some(value),
        "the same picker announces its current value"
    );
    let described_by = access.described_by.expect("the picker has notes");
    let described: Vec<_> = order
        .iter()
        .filter(|&&id| {
            let path = path_from_root(items, id);
            path.contains(&described_by) && !path.iter().any(|&around| unread(items, around))
        })
        .filter_map(|node| {
            items.iter().rev().find_map(|item| match item {
                MountItem::Text { id, text, .. } if id == node => Some(&*text.text),
                _ => None,
            })
        })
        .filter(|text| !text.is_empty())
        .collect();
    assert_eq!(
        described.as_slice(),
        notes,
        "the same picker has current notes"
    );
}

#[test]
fn a_mounted_bar_position_updates_and_restores_its_nearest_hint() {
    use crate::platform::shell::tests::settings_at;
    use kumochi_protocol::message::{ErrorKey, SettingsOp};

    const HELP: &str = "Or drag it along any edge";
    const CUSTOM: &str = "Custom position";
    const NEAREST: &str = "Nearest: Top center";

    GENERAL_PRESSES.with_borrow_mut(Vec::clear);
    let (send, receive) = async_channel::bounded(1);
    POSITION_UPDATES.set(Some(receive));
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let (mut core, mut items) = mount_on::<BareSettings<false, true, false, true>>(Os::MacOs);
    let trigger = labelled(&items, "Bar position");
    core.set_tree_order_tracking(true);
    items.extend(core.commit().expect("initial tree order").items);
    assert_bar_position(&items, trigger, CUSTOM, &["Nearest: Top left"]);

    let update =
        |core: &mut Core<TextEngine>, items: &mut Vec<MountItem>, change: PositionUpdate| {
            send.try_send(change)
                .expect("send a fixture position update");
            core.run_component_tasks();
            items.extend(core.commit().expect("the mounted position updates").items);
        };
    let LinkEvent::Settings { view, .. } = settings_at(
        1,
        DockPosition::Along {
            edge: DockEdge::Top,
            permille: Permille::new(450).expect("within the span"),
        },
    ) else {
        unreachable!("settings_at makes a settings event")
    };
    let saved = view.clone();
    update(
        &mut core,
        &mut items,
        Box::new(move |prefs| {
            prefs.set_view(view, Update::Unsolicited);
        }),
    );
    assert_bar_position(&items, trigger, CUSTOM, &[NEAREST]);
    assert!(
        GENERAL_PRESSES.take().is_empty(),
        "a new hint isn't a selection"
    );

    choose_bar_position(
        &mut core,
        &mut items,
        trigger,
        Os::MacOs,
        &["down", "down", "enter"],
    );
    let presses = GENERAL_PRESSES.take();
    let [(1, GeneralPress::Position(position))] = presses.as_slice() else {
        panic!("expected one position press under view 1, got {presses:?}");
    };
    let position = *position;
    assert_eq!(
        position,
        DockPosition::TopCenter,
        "the non-first nearest preset"
    );
    update(
        &mut core,
        &mut items,
        Box::new(move |prefs| {
            assert!(
                prefs.send_dock_position(position, |op| {
                    assert_eq!(op, SettingsOp::SetDockPosition(DockPosition::TopCenter));
                    true
                }),
                "the explicit named selection starts a save"
            );
        }),
    );
    assert_bar_position(&items, trigger, "Top center", &[HELP]);
    clock.advance_to(clock.now() + Duration::from_millis(200));
    core.run_component_tasks();
    items.extend(core.commit().expect("the save shows").items);
    assert_bar_position(&items, trigger, "Top center", &["Saving…"]);

    update(
        &mut core,
        &mut items,
        Box::new(move |prefs| {
            prefs.error(ErrorKey::SettingsRefused.into());
            prefs.set_view(saved, Update::Answer);
        }),
    );
    assert_bar_position(
        &items,
        trigger,
        CUSTOM,
        &["Couldn't save that setting. Try again."],
    );
    assert!(
        GENERAL_PRESSES.take().is_empty(),
        "a refusal isn't a selection"
    );
}

#[test]
fn a_refused_preset_save_restores_the_custom_projection() {
    use crate::platform::shell::tests::settings_at;
    use kumochi_protocol::message::{ErrorKey, SettingsOp};

    let custom = DockPosition::Along {
        edge: DockEdge::Top,
        permille: Permille::new(175).expect("within the span"),
    };
    let LinkEvent::Settings { view, .. } = settings_at(1, custom) else {
        unreachable!("settings_at makes a settings event")
    };
    let mut prefs = Prefs::default();
    prefs.set_view(view.clone(), Update::Unsolicited);
    assert!(prefs.send_dock_position(DockPosition::TopLeft, |op| {
        assert_eq!(op, SettingsOp::SetDockPosition(DockPosition::TopLeft));
        true
    }));
    assert_eq!(
        GeneralDisplay::new(&prefs, &catalog(), QuitAction::Quit).position,
        Some(0)
    );
    prefs.error(ErrorKey::SettingsRefused.into());
    prefs.set_view(view, Update::Answer);

    let restored = GeneralDisplay::new(&prefs, &catalog(), QuitAction::Quit);
    assert_eq!(prefs.dock_position_choice(), Some(custom));
    assert_eq!(
        restored.position_save.error,
        Some(ErrorKey::SettingsRefused.into())
    );
    assert_eq!(restored.position, None);
}

#[test]
fn supported_general_has_a_named_taskbar_switch_between_position_and_rate() {
    let (mut core, items) = mount::<BareSettings<false, true, false, false, false, true>>();
    let (switch, described_by, disabled) = taskbar_switch(&items).expect("supported taskbar");
    let described_by = described_by.expect("the switch is described by its notes");
    assert!(!disabled, "a resolved choice is editable");
    let label = items_text(&items, "Show in the taskbar");
    let hint = items_text(&items, "This setting doesn’t change the tray icon");
    assert!(path_from_root(&items, hint).contains(&described_by));
    assert!(top(&items, items_text(&items, "Bar position")) < top(&items, label));
    assert!(top(&items, label) < top(&items, items_text(&items, "Kumo’s frame rate")));
    GENERAL_PRESSES.with(|all| all.borrow_mut().clear());
    assert!(core.component_event(
        switch,
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            clicks: 1,
            ..PressEvent::default()
        })
    ));
    assert_eq!(
        GENERAL_PRESSES.take(),
        [(
            1,
            GeneralPress::Taskbar(kumochi_shell_core::settings::TaskbarChoice::Shown)
        )]
    );
}

fn taskbar_switch(items: &[MountItem]) -> Option<(NodeId, Option<NodeId>, bool)> {
    items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props }
            if props.accessibility.role == AccessibilityRole::Switch
                && props.accessibility.label.as_deref() == Some("Show in the taskbar") =>
        {
            Some((
                *id,
                props.accessibility.described_by,
                props.accessibility.state.disabled,
            ))
        }
        _ => None,
    })
}

#[test]
fn the_first_taskbar_refusal_updates_its_described_live_text_without_moving_focus() {
    use nsh_core::tailwind::state::FOCUSED;

    let (mut core, mut idle) = mount::<BareSettings<false, true, false, false, false, true>>();
    let (switch, notes, disabled) = taskbar_switch(&idle).expect("taskbar switch");
    let notes = notes.expect("described switch");
    assert!(!disabled);
    core.set_states(switch, FOCUSED);
    GENERAL_PRESSES.take();
    activate_tab(&mut core, switch);
    let refused = core.commit().expect("first refusal").items;
    let path = first_live_status_path(
        &idle,
        &refused,
        "Couldn't send that change. Try again in a moment.",
    );
    assert!(path.contains(&notes));
    assert!(!refused.iter().any(|item| match item {
        MountItem::Remove { id } | MountItem::Delete { id } => *id == switch || path.contains(id),
        MountItem::Command {
            command: Command::Focus,
            ..
        } => true,
        _ => false,
    }));
    idle.extend(refused);
    assert_eq!(taskbar_switch(&idle), Some((switch, Some(notes), false)));
    assert_eq!(
        idle.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == switch => Some(props.focus_stop(true)),
            _ => None,
        }),
        Some(true)
    );
    activate_tab(&mut core, switch);
    let show = GeneralPress::Taskbar(kumochi_shell_core::settings::TaskbarChoice::Shown);
    assert_eq!(GENERAL_PRESSES.take(), [(1, show.clone()), (1, show)]);
}

#[test]
fn general_omits_unsupported_taskbar_and_disables_unresolved_choice() {
    let (_, unsupported) = mount::<BareSettings<false, true>>();
    assert_eq!(taskbar_switch(&unsupported), None);
    let (_, offline) = mount::<BareSettings<true, true, false, false, false, true>>();
    let (_, notes, disabled) = taskbar_switch(&offline).expect("offline capable switch");
    assert!(disabled, "an unresolved choice cannot be changed");
    let reason = items_text(&offline, "This setting is unavailable right now.");
    assert!(
        path_from_root(&offline, reason)
            .contains(&notes.expect("the disabled reason is described"))
    );
}

/// Typing in a name and pressing Quit each send their press under the settings view it was made
/// on.
#[test]
fn general_sends_its_presses_under_their_settings_view() {
    use kumochi_shell_core::settings::Field;
    use kumochi_shell_core::strings::Text;
    GENERAL_PRESSES.with(|all| all.borrow_mut().clear());
    let (mut core, items) = mount::<BareSettings<false, true>>();
    let [kumo, _] = name_fields(&items);
    core.input_changed(kumo, "Momo", 1);
    assert!(core.component_event(
        kumo,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "Momo".into(),
            count: 1,
            stamp: core.input_stamp(kumo),
            splice: None,
        }
    ));
    let quit = catalog().with_app(Text::QuitApp);
    let quit_button = path_from_root(&items, items_text(&items, &quit))
        .into_iter()
        .rev()
        .find(|node| {
            items.iter().any(|item| {
                matches!(item, MountItem::ViewProps { id, props }
                    if id == node && props.accessibility.role == AccessibilityRole::Button)
            })
        })
        .expect("Quit is a button");
    assert!(core.component_event(
        quit_button,
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            clicks: 1,
            ..PressEvent::default()
        })
    ));
    assert_eq!(
        GENERAL_PRESSES.take(),
        [
            (
                1,
                GeneralPress::Name(Field::Assistant, NameInput::Change("Momo".to_owned()))
            ),
            (1, GeneralPress::Quit),
        ]
    );
}

#[test]
fn general_offers_an_accessible_switch_to_restore_the_working_quit_warning() {
    use nsh_core::Checked;

    GENERAL_PRESSES.with(|all| all.borrow_mut().clear());
    let (mut core, items) = mount::<BareSettings<false, true>>();
    let switch = labelled(&items, "Ask before quitting during a task");
    let props = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == switch => Some(&props.accessibility),
            _ => None,
        })
        .expect("the quit warning switch has accessibility props");
    assert_eq!(props.role, AccessibilityRole::Switch);
    assert_eq!(props.state.checked, Some(Checked::False));
    assert!(!props.state.disabled, "the saved opt-out can be reversed");
    let notes = props.described_by.expect("the switch names its notes");
    let help = items_text(&items, "Quitting interrupts the task.");
    assert!(path_from_root(&items, help).contains(&notes));
    assert!(core.component_event(
        switch,
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            clicks: 1,
            ..PressEvent::default()
        })
    ));
    assert_eq!(
        GENERAL_PRESSES.take(),
        [(1, GeneralPress::WarnOnWorkingQuit(true))]
    );
}

/// General showing reads the system's sign-in entry again, once per settings view, and only
/// where the system keeps one. Mutations: drop the read; read where no entry is kept.
#[test]
fn general_reads_the_sign_in_entry_only_where_one_is_kept() {
    GENERAL_PRESSES.with(|all| all.borrow_mut().clear());
    drop(mount::<BareSettings<false, true, false, false, true>>());
    assert_eq!(GENERAL_PRESSES.take(), [(1, GeneralPress::ReadLogin)]);
    drop(mount::<BareSettings<false, true>>());
    assert_eq!(GENERAL_PRESSES.take(), []);
}

#[test]
fn a_pending_quit_warning_keeps_its_focus_stop_and_announces_refusal() {
    use nsh_core::{Checked, LiveRegion, tailwind::state::FOCUSED};

    GENERAL_PRESSES.with(|all| all.borrow_mut().clear());
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let (mut core, mut items) = mount::<BareSettings<false, true, true>>();
    let switch = labelled(&items, "Ask before quitting during a task");
    let state = |items: &[MountItem]| {
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == switch => Some((
                    props.focus_stop(true),
                    props.accessibility.state.checked,
                    props.accessibility.described_by,
                )),
                _ => None,
            })
            .expect("the same switch stays mounted")
    };
    core.set_states(switch, FOCUSED);
    activate_tab(&mut core, switch);
    core.run_component_tasks();
    clock.advance_to(clock.now() + Duration::from_millis(200));
    core.run_component_tasks();
    items.extend(core.commit().expect("the warning is saving").items);
    let (focusable, checked, notes) = state(&items);
    assert!(focusable, "saving must not remove the focused switch");
    assert_eq!(checked, Some(Checked::False), "not yet confirmed");
    assert_eq!(
        GENERAL_PRESSES.take(),
        [(1, GeneralPress::WarnOnWorkingQuit(true))]
    );
    activate_tab(&mut core, switch);
    assert_eq!(GENERAL_PRESSES.take(), [], "a pending press sends nothing");

    let say_refused = |core: &mut Core<TextEngine>| {
        WARNING_REPLIES.with_borrow(|reply| {
            reply
                .as_ref()
                .expect("save reply")
                .try_send(())
                .expect("refuse once");
        });
        core.run_component_tasks();
        core.commit().map_or_else(Vec::new, |batch| batch.items)
    };
    let refused = say_refused(&mut core);
    assert!(
        !refused.iter().any(|item| matches!(
            item,
            MountItem::Command {
                command: Command::Focus,
                ..
            }
        )),
        "the refusal does not move focus"
    );
    items.extend(refused);
    assert_eq!(state(&items), (true, Some(Checked::False), notes));
    let error = items_text(&items, "Couldn't save that setting. Try again.");
    let parents = path_from_root(&items, error);
    assert!(parents.contains(&notes.expect("described switch")));
    assert!(
        items.iter().any(|item| matches!(
            item, MountItem::ViewProps { id, props }
                if parents.contains(id) && props.accessibility.live_region == LiveRegion::Polite
        )),
        "the refusal is in the switch's polite live region"
    );
    activate_tab(&mut core, switch);
    assert_eq!(
        GENERAL_PRESSES.take(),
        [(1, GeneralPress::WarnOnWorkingQuit(true))]
    );
    activate_tab(&mut core, tab_node(&items, "Appearance"));
    core.commit().expect("left General");
    let late = say_refused(&mut core);
    assert!(
        !late.iter().any(|item| matches!(
            item,
            MountItem::Command {
                command: Command::Focus,
                ..
            }
        )),
        "a late refusal cannot take focus back from another section"
    );
    drop(WARNING_REPLIES.take());
}

#[test]
fn the_first_quit_warning_refusal_updates_the_text_already_in_its_live_region() {
    GENERAL_PRESSES.with(|all| all.borrow_mut().clear());
    let (mut core, idle) = mount::<BareSettings<false, true, true>>();
    let switch = labelled(&idle, "Ask before quitting during a task");
    activate_tab(&mut core, switch);
    assert_eq!(
        GENERAL_PRESSES.take(),
        [(1, GeneralPress::WarnOnWorkingQuit(true))]
    );
    WARNING_REPLIES.with_borrow(|reply| {
        reply
            .as_ref()
            .expect("save reply")
            .try_send(())
            .expect("refuse the first send");
    });
    core.run_component_tasks();
    let refused = core.commit().expect("the first visible status").items;
    first_live_status_path(&idle, &refused, "Couldn't save that setting. Try again.");
    drop(WARNING_REPLIES.take());
}

fn first_live_status_path(idle: &[MountItem], refused: &[MountItem], message: &str) -> Vec<NodeId> {
    let status = items_text(refused, message);
    assert!(
        idle.iter().any(|item| matches!(
            item, MountItem::Text { id, text, .. } if *id == status && text.text.is_empty()
        )),
        "the first refusal changes a text the host already knows"
    );
    let path = path_from_root(idle, status);
    let region = idle
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if path.contains(id)
                    && !props.accessibility.hidden
                    && props.accessibility.live_region == nsh_core::LiveRegion::Polite =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("the status was already in a polite region");
    assert!(
        idle.iter().any(|item| matches!(
            item, MountItem::Frame { id, frame }
                if *id == region && frame.size.height == Points(0.0)
        )),
        "idle status does not add an empty line"
    );
    assert!(
        refused.iter().any(|item| matches!(
            item, MountItem::Frame { id, frame }
                if *id == region && frame.size.height.0 > 0.0
        )),
        "the refusal makes that same region visible"
    );
    path
}

#[test]
fn an_unadmitted_quit_warning_shows_the_saved_value_without_dispatching() {
    use nsh_core::Checked;

    GENERAL_PRESSES.with(|all| all.borrow_mut().clear());
    let (mut core, items) = mount::<BareSettings<true, true, true>>();
    let switch = labelled(&items, "Ask before quitting during a task");
    let state = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == switch => Some(props.accessibility.state),
            _ => None,
        })
        .expect("the warning switch");
    assert_eq!(state.checked, Some(Checked::True));
    assert!(state.disabled, "a known value is not authority to save");
    core.component_event(
        switch,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default()),
    );
    assert_eq!(GENERAL_PRESSES.take(), []);
    drop(WARNING_REPLIES.take());
}

#[test]
fn privacy_describes_what_the_screen_switch_can_do_on_this_host() {
    use kumochi_shell_core::strings::Text;

    let (_core, items) = mount::<OfferedPrivacy>();
    let switch = labelled(&items, "Kumo can see what you see");
    let notes = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == switch => props.accessibility.described_by,
            _ => None,
        })
        .expect("the switch names its notes");
    let described: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MountItem::Text { id, text, .. }
                if !text.text.is_empty() && path_from_root(&items, *id).contains(&notes) =>
            {
                Some(text.text.as_str())
            }
            _ => None,
        })
        .collect();
    let strings = catalog();
    let expected = "The shortcut can’t take or send screenshots in this session. The setting saves your choice, which may apply after a restart.";
    assert_eq!(described, [expected]);
    items_text(&items, &strings.with_app(Text::PrivacyLeavesHelp));
    items_text(&items, &strings.with_app(Text::PrivacyStaysHelp));
}

/// Privacy reads as Paper lays it out: the screen switch, what stays, what leaves and no tracking,
/// then Your data. The switch sends its press under the settings view it was made on.
#[test]
fn privacy_shows_paper_s_rows_and_its_switch_sends_under_its_settings_view() {
    use nsh_core::Checked;
    PRIVACY_PRESSES.with(|all| all.borrow_mut().clear());
    let (mut core, items) = mount::<OfferedPrivacy>();
    let switch = labelled(&items, "Kumo can see what you see");
    let checked = items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props } if *id == switch => props.accessibility.state.checked,
        _ => None,
    });
    assert_eq!(checked, Some(Checked::True));
    let tops: Vec<f32> = [
        "It all stays here",
        "What leaves",
        "No tracking",
        "Your data",
    ]
    .into_iter()
    .map(|text| top(&items, items_text(&items, text)))
    .collect();
    assert!(top(&items, switch) < tops[0], "the switch comes first");
    assert!(
        tops.is_sorted_by(|a, b| a < b),
        "in Paper's order: {tops:?}"
    );

    assert!(core.component_event(
        switch,
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            clicks: 1,
            ..PressEvent::default()
        })
    ));
    assert_eq!(
        PRIVACY_PRESSES.take(),
        [(1, PrivacyPress::ShowScreen(false))]
    );
}

/// A row target focuses the row's control. The reveal it also asks for is nsh's to project onto
/// the scroll view, which moves nothing while the row shows. Mutation: leave the focus out of
/// the landing effect.
#[test]
fn a_row_target_focuses_its_control() {
    let (mut core, items) = mount::<OfferedPrivacy>();
    let switch = labelled(&items, "Kumo can see what you see");
    assert!(
        !items.iter().any(|item| matches!(
            item, MountItem::Command { id, command: Command::Focus } if *id == switch
        )),
        "nothing focuses the switch before the landing"
    );
    activate_tab(&mut core, labelled(&items, "Privacy"));
    core.commit().expect("the first landing");
    activate_tab(&mut core, labelled(&items, "Privacy"));
    let items = core.commit().expect("the landing").items;
    assert!(
        items.iter().any(|item| matches!(
            item, MountItem::Command { id, command: Command::Focus } if *id == switch
        )),
        "the switch takes the focus"
    );
}

/// Clear asks first: its question takes the focus on Cancel, and only its own final button sends
/// the press, under the opening the question was asked in.
#[test]
fn clear_asks_first_with_cancel_focused_and_sends_its_opening() {
    PRIVACY_PRESSES.with(|all| all.borrow_mut().clear());
    let (mut core, mut items) = mount::<OfferedPrivacy>();
    let press = |core: &mut Core<TextEngine>, node| {
        assert!(core.component_event(
            node,
            EventKind::Press,
            &EventPayload::Press(PressEvent {
                clicks: 1,
                ..PressEvent::default()
            })
        ));
    };
    press(&mut core, labelled(&items, "Clear Kumo’s chat, Clear…"));
    let opened = core.commit().expect("the question opens").items;
    items.extend(opened.iter().cloned());
    assert_eq!(PRIVACY_PRESSES.take(), [], "nothing is sent by asking");
    let button = |items: &[MountItem], label: &str| {
        let role = |node| {
            items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == node => Some(props.accessibility.role),
                _ => None,
            })
        };
        path_from_root(items, items_text(items, label))
            .into_iter()
            .rev()
            .find(|&node| role(node) == Some(AccessibilityRole::Button))
            .unwrap_or_else(|| panic!("{label} is a button"))
    };
    let cancel = button(&items, "Cancel");
    assert!(
        opened.iter().any(|item| matches!(
            item,
            MountItem::Command { id, command: Command::Focus } if *id == cancel
        )),
        "Cancel takes the focus"
    );
    press(&mut core, button(&items, "Clear chat"));
    let _closed = core.commit();
    assert_eq!(
        PRIVACY_PRESSES.take(),
        [(1, PrivacyPress::ClearChat { opening: 7 })]
    );
}

/// Without a connection Clear… waits and the row says why, so its question can't close unanswered.
#[test]
fn an_offline_clear_waits_and_says_to_connect() {
    let (_core, items) = mount::<OfferedPrivacy<true>>();
    let clear = labelled(&items, "Clear Kumo’s chat, Clear…");
    let disabled = items.iter().rev().find_map(|item| match item {
        MountItem::ViewProps { id, props } if *id == clear => {
            Some(props.accessibility.state.disabled)
        }
        _ => None,
    });
    assert_eq!(disabled, Some(true));
    items_text(
        &items,
        "Connect to the background process to clear the chat.",
    );
}

/// The cleanup debt is drawn under Your data while the brain reports old copies on disk, and
/// nothing is said before it reports or once the purge is done.
#[test]
fn the_cleanup_debt_is_drawn_on_privacy() {
    let debt = catalog().get(kumochi_shell_core::strings::Text::HistoryCleanupPending);
    let drawn = |items: &[MountItem]| {
        items
            .iter()
            .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == debt))
    };
    let (_core, items) = mount::<OfferedPrivacy<false, 1>>();
    items_text(&items, &debt);
    let (_core, items) = mount::<OfferedPrivacy<false, 2>>();
    assert!(!drawn(&items), "no debt line once the purge is done");
    let (_core, items) = mount::<OfferedPrivacy>();
    assert!(!drawn(&items), "no debt line before any report");
}

thread_local! {
    static OPENED: std::cell::RefCell<Vec<(u64, Document)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The shared Settings content on About, where the platform found the license but not the
/// notices.
struct AboutPage;

impl Component for AboutPage {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::erase::Screen;
        use crate::platform::settings_view::{self, AboutDisplay, PreferencePress};
        let settings = Settings {
            screen: signal(Screen {
                appearance_generation: Some(3),
                about: AboutDisplay {
                    shipped: [true, false, false, false, true, false],
                    failed: false,
                },
                ..Screen::default()
            }),
            ..Settings::new(crate::platform::shortcut_section)
        };
        settings_view::content(
            settings,
            || Section::About,
            signal(None),
            (px(160.0), settings_view::section_refs()),
            |_| {},
            |generation, press| {
                if let PreferencePress::Open(document) = press {
                    OPENED.with(|all| all.borrow_mut().push((generation, document)));
                }
            },
            |_, _| {},
            (|| true, |_| {}),
        )
    }
}

/// About names the app and this build's version and links Help and the source. The licenses stay
/// closed until asked for, then offer only the documents the platform found, and pressing one asks
/// for it under the settings view shown.
#[test]
fn about_opens_to_the_documents_found_and_asks_for_them_by_name() {
    fn says(items: &[MountItem], words: &str) -> bool {
        let said =
            |item: &MountItem| matches!(item, MountItem::Text { text, .. } if text.text == words);
        items.iter().any(said)
    }
    fn button(items: &[MountItem], words: &str) -> (NodeId, Option<bool>) {
        let path = path_from_root(items, items_text(items, words));
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if path.contains(id)
                        && props.accessibility.role == AccessibilityRole::Button =>
                {
                    Some((*id, props.accessibility.state.expanded))
                }
                _ => None,
            })
            .expect("a button")
    }
    OPENED.with(|all| all.borrow_mut().clear());
    let (mut core, mut items) = mount::<AboutPage>();
    for text in [
        "Kumochi",
        &format!("Version {}", env!("CARGO_PKG_VERSION")),
        "Help",
        "Source code",
    ] {
        items_text(&items, text);
    }
    let mut press = |items: &mut Vec<MountItem>, id| {
        assert!(core.component_event(
            id,
            EventKind::Press,
            &EventPayload::Press(PressEvent {
                clicks: 1,
                ..PressEvent::default()
            })
        ));
        items.extend(core.commit().map_or_default(|batch| batch.items));
    };
    let supertonic = "Supertonic voice";
    let (line, expanded) = button(&items, "Licenses and notices");
    assert_eq!(expanded, Some(false));
    assert!(!says(&items, supertonic), "closed until asked for");

    press(&mut items, line);
    assert_eq!(button(&items, "Licenses and notices"), (line, Some(true)));
    for missing in ["Third-party notices", "Parakeet speech input"] {
        assert!(!says(&items, missing), "{missing} wasn't found");
    }
    let (document, _) = button(&items, supertonic);
    press(&mut items, document);
    assert_eq!(OPENED.take(), [(3, Document::Supertonic)]);

    press(&mut items, line);
    assert_eq!(button(&items, "Licenses and notices"), (line, Some(false)));
}

/// Every place the Delete everything help shows: the Settings row's refusal, the app window's
/// refused page and the maintenance window's remaining sign-ins, then two that don't.
struct EraseHelp<const WHERE: u8>;

impl<const WHERE: u8> Component for EraseHelp<WHERE> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::erase::{Page, Screen};
        use crate::platform::settings_view;
        use kumochi_protocol::message::{Category, Remaining};
        use kumochi_shell_core::runs::{EraseStatus, Maintenance, Refusal};
        let mut remaining = Remaining::default();
        remaining.add(if WHERE == 4 {
            Category::Logs
        } else {
            Category::Connections
        });
        let (page, status) = match WHERE {
            1 => (Page::Refused, EraseStatus::Refused(Refusal::TooOld)),
            2 | 4 => (
                Page::Maintenance,
                EraseStatus::Maintenance(Maintenance::Incomplete {
                    remaining,
                    retry: Some(2),
                }),
            ),
            3 => (Page::Hidden, EraseStatus::Refused(Refusal::Busy)),
            _ => (Page::Hidden, EraseStatus::Refused(Refusal::TooOld)),
        };
        let settings = Settings {
            screen: signal(Screen {
                window: 1,
                page,
                status,
                link: kumochi_shell_core::link::LinkState::Connected,
                ..Screen::default()
            }),
            ..Settings::new(crate::platform::shortcut_section)
        };
        if page == Page::Hidden {
            settings_view::content(
                settings,
                || Section::Privacy,
                signal(None),
                (px(160.0), settings_view::section_refs()),
                |_| {},
                |_, _| {},
                |_, _| {},
                (|| true, |_| {}),
            )
            .into_element()
        } else {
            crate::platform::erase::content(1, settings, |_| {}, |_, _, _, _| {}, |_| {})
                .into_element()
        }
    }
}

const OLD_GUIDE: &str = "How to start a fresh profile (opens in browser)";
const CONNECTIONS_GUIDE: &str = "What to do about remaining sign-ins (opens in browser)";

fn mount_with_links<C: Component<Props = ()>>() -> (Core<TextEngine>, Vec<MountItem>) {
    let mut core = Core::new(
        TextEngine::default(),
        Size::new(Points(520.0), Points(600.0)),
    );
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    core.set_environment(Environment {
        os: Os::Windows,
        ..Environment::default()
    });
    core.set_access(std::sync::Arc::new(nsh_core::access::Access {
        declared: crate::platform::app::app_capabilities(),
        granted: None,
    }));
    core.mount_root(&Root::new::<C>(|| ()));
    let items = core.commit().expect("mounted").items;
    (core, items)
}

fn has_text(items: &[MountItem], words: &str) -> bool {
    items
        .iter()
        .any(|item| matches!(item, MountItem::Text { text, .. } if &*text.text == words))
}

/// Each help paragraph has its guide link under it, named by its words, and pressing
/// it asks the browser for that guide's address and nothing else.
#[test]
fn each_erase_help_paragraph_links_its_guide_and_a_press_opens_it() {
    use kumochi_protocol::constants::{ERASE_CONNECTIONS_GUIDE_URL, ERASE_OLD_GUIDE_URL};
    let press_guide =
        |place: &str, (mut core, items): (Core<TextEngine>, Vec<MountItem>), label, url| {
            let mut opened = Vec::new();
            core.take_url_opens(&mut opened);
            assert_eq!(opened, [], "{place}: mounting opens nothing");
            let link = path_from_root(&items, items_text(&items, label))
                .into_iter()
                .rev()
                .find(|node| {
                    items.iter().any(|item| {
                        matches!(item, MountItem::ViewProps { id, props }
                        if id == node && props.accessibility.role == AccessibilityRole::Link)
                    })
                })
                .unwrap_or_else(|| panic!("{place}: the guide has the link role"));
            assert!(core.component_event(
                link,
                EventKind::Press,
                &EventPayload::Press(PressEvent {
                    clicks: 1,
                    ..PressEvent::default()
                })
            ));
            core.take_url_opens(&mut opened);
            let opened: Vec<String> = opened.into_iter().map(|(_, address)| address).collect();
            assert_eq!(opened, [url], "{place}");
        };
    press_guide(
        "Settings' too-old refusal",
        mount_with_links::<EraseHelp<0>>(),
        OLD_GUIDE,
        ERASE_OLD_GUIDE_URL,
    );
    press_guide(
        "the refused page",
        mount_with_links::<EraseHelp<1>>(),
        OLD_GUIDE,
        ERASE_OLD_GUIDE_URL,
    );
    press_guide(
        "the remaining sign-ins",
        mount_with_links::<EraseHelp<2>>(),
        CONNECTIONS_GUIDE,
        ERASE_CONNECTIONS_GUIDE_URL,
    );
}

/// Only the help that points at a guide has a link: a busy refusal and a remaining list without
/// saved sign-ins carry none.
#[test]
fn the_erase_guides_show_only_under_the_help_that_names_them() {
    let (_core, busy) = mount_with_links::<EraseHelp<3>>();
    let (_core, logs) = mount_with_links::<EraseHelp<4>>();
    for (place, items) in [("a busy refusal", &busy), ("logs alone remaining", &logs)] {
        for label in [OLD_GUIDE, CONNECTIONS_GUIDE] {
            assert!(!has_text(items, label), "{place} has no {label}");
        }
    }
    let (_core, items) = mount_with_links::<EraseHelp<0>>();
    assert!(!has_text(&items, CONNECTIONS_GUIDE), "the old-profile page");
    let (_core, items) = mount_with_links::<EraseHelp<2>>();
    assert!(!has_text(&items, OLD_GUIDE), "the remaining list");
}

/// What is wrong with the ring `id` shows for a keyboard focus: none drawn, or drawn over the
/// control, where a fill of its own colour hides it. Focuses `id` as Tab does.
pub(in crate::platform) fn ring_fault(
    core: &mut Core<impl nsh_core::TextEngine>,
    id: NodeId,
) -> Option<String> {
    use kumochi_shell_core::button::RING;
    use nsh_core::{platform::InputModality, tailwind::state};

    core.set_input_modality(InputModality::Keyboard);
    core.set_states(id, state::FOCUSED);
    core.component_event(id, EventKind::Focus, &EventPayload::None);
    let ring = turn(core).iter().rev().find_map(|item| match item {
        MountItem::ViewStyle { id: styled, style } if *styled == id => Some(style.outline),
        _ => None,
    });
    core.set_states(id, 0);
    core.component_event(id, EventKind::Blur, &EventPayload::None);
    turn(core);
    match ring {
        Some(ring) if ring.is_visible() && ring.offset == px(RING) => None,
        ring => Some(format!("{ring:?}")),
    }
}

#[path = "short_dock_tests.rs"]
mod short_dock;
