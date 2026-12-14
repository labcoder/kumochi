//! Settings → General's presses, from the active panel.

use std::time::Instant;

use kumochi_protocol::message::{
    AssistantName, ControlToBrain, DockPosition, ErrorKey, SettingsOp, UserError,
};
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::settings::Field;

use super::erase_tests::{placed_with_a_profile, sent};
use super::tests::settings_at;
use super::{NativeEvent, Next, Op, Owed, SettingsPress, Shell, TypingEvent};
use crate::platform::LoginState;
use crate::platform::settings_view::{GeneralPress, LoginBusy, LoginDisplay, NameInput};

fn panel_press(shell: &mut Shell, generation: u64, press: GeneralPress, now: Instant) -> bool {
    let event = TypingEvent::Settings(1, SettingsPress::General { generation, press });
    let place = shell.native(NativeEvent::Typing(event), now);
    shell.erase_screen();
    place.is_some_and(|post| matches!(post.request.op, Op::Place(_)))
}

fn rename(shell: &mut Shell, generation: u64, name: &str, now: Instant) {
    let change = NameInput::Change(name.to_owned());
    panel_press(
        shell,
        generation,
        GeneralPress::Name(Field::Assistant, change),
        now,
    );
    panel_press(
        shell,
        generation,
        GeneralPress::Name(Field::Assistant, NameInput::Save),
        now,
    );
}

pub(super) fn active_panel(now: Instant) -> (Shell, async_channel::Receiver<ControlToBrain>) {
    let (mut shell, heard) = placed_with_a_profile(now);
    for event in [
        NativeEvent::OpenTyping,
        NativeEvent::Typing(TypingEvent::Shown(1)),
        NativeEvent::Typing(TypingEvent::Activated(1)),
    ] {
        shell.native(event, now);
    }
    shell.erase_screen();
    shell.owed.clear();
    sent(&heard);
    (shell, heard)
}

/// A name saves when it's committed, only from the settings view it was typed on, and a refusal
/// returns the field to the saved name with the reason.
#[test]
fn general_saves_kumo_s_name_and_a_refusal_returns_to_the_saved_one() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);

    rename(&mut shell, 2, "Momo", now);
    assert_eq!(sent(&heard), [], "an older or newer settings view");
    assert_eq!(shell.screen.general.assistant.value, "Kumo");

    rename(&mut shell, 1, "Momo", now);
    let momo = AssistantName::new("Momo").expect("fixture name");
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetAssistantName(momo))]
    );
    assert_eq!(shell.screen.general.assistant.value, "Momo");
    assert_eq!(
        shell.screen.general.assistant.status.as_deref(),
        Some("Saving…")
    );

    shell.apply(LinkEvent::Error {
        generation: 1,
        error: UserError::from(ErrorKey::SettingsRefused),
    });
    let LinkEvent::Settings { view, .. } = settings_at(1, DockPosition::Center) else {
        unreachable!("settings_at makes a settings event")
    };
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view,
        answer: true,
    });
    shell.erase_screen();
    let shown = &shell.screen.general.assistant;
    assert_eq!(shown.value, "Kumo", "back to the saved name");
    assert_eq!(
        shown.status.as_deref(),
        Some("Couldn't save that setting. Try again."),
        "with the reason"
    );
}

/// One Esc in an edited name cancels the edit and keeps the panel; the next follows Esc's shared
/// order and dismisses it.
#[test]
fn one_esc_cancels_a_name_edit_and_the_next_dismisses_the_panel() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let change = NameInput::Change("Momo".to_owned());
    panel_press(
        &mut shell,
        1,
        GeneralPress::Name(Field::Assistant, change),
        now,
    );
    assert_eq!(shell.screen.general.assistant.value, "Momo");

    shell.native(NativeEvent::Typing(TypingEvent::Escape(1)), now);
    shell.erase_screen();
    assert_eq!(shell.screen.general.assistant.value, "Kumo");
    assert!(!shell.panel_hiding(), "the first Esc only cancels the edit");
    panel_press(
        &mut shell,
        1,
        GeneralPress::Name(Field::Assistant, NameInput::Save),
        now,
    );
    assert_eq!(
        sent(&heard),
        [],
        "leaving the field after Esc saves nothing"
    );

    shell.native(NativeEvent::Typing(TypingEvent::Escape(1)), now);
    assert!(shell.panel_hiding(), "the next Esc dismisses the panel");
}

/// Choosing the bar's position saves it and moves the dock there, as the tray's choice does.
#[test]
fn general_s_bar_position_saves_and_moves_the_dock() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    assert_eq!(
        shell.screen.general.position,
        Some(4),
        "Center, fifth in Paper's order"
    );

    assert!(!panel_press(
        &mut shell,
        2,
        GeneralPress::Position(DockPosition::TopLeft),
        now
    ));
    assert_eq!(sent(&heard), []);

    assert!(
        panel_press(
            &mut shell,
            1,
            GeneralPress::Position(DockPosition::TopLeft),
            now
        ),
        "the dock is placed at the new position"
    );
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetDockPosition(
            DockPosition::TopLeft
        ))]
    );
    assert_eq!(shell.screen.general.position, Some(0));
}

/// Quit Kumochi quits as the tray's Quit does: with no task under way, it asks nothing first.
#[test]
fn general_s_quit_quits_like_the_tray() {
    let now = Instant::now();
    let (mut shell, _heard) = active_panel(now);
    panel_press(&mut shell, 2, GeneralPress::Quit, now);
    assert!(!shell.owed.iter().any(|owed| matches!(owed, Owed::Act(_))));
    panel_press(&mut shell, 1, GeneralPress::Quit, now);
    assert!(
        shell.owed.iter().any(|owed| matches!(owed, Owed::Act(_))),
        "the quit starts"
    );
}

/// The event that carries a typed name prints its length, never the name.
#[test]
fn a_typed_name_never_shows_in_the_event_s_debug() {
    const MARK: &str = "Zebra-7731";
    let event = NativeEvent::Typing(TypingEvent::Settings(
        1,
        SettingsPress::General {
            generation: 1,
            press: GeneralPress::Name(Field::User, NameInput::Change(MARK.to_owned())),
        },
    ));
    let text = format!("{event:?}");
    assert!(!text.contains(MARK), "{text}");
    assert!(
        !text
            .as_bytes()
            .windows(MARK.len())
            .any(|window| window == MARK.as_bytes()),
        "{text}"
    );
}

/// A name already saving is no edit Esc can cancel, so Esc follows the order and dismisses.
#[test]
fn esc_while_a_name_saves_dismisses_the_panel() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    rename(&mut shell, 1, "Momo", now);
    assert_eq!(sent(&heard).len(), 1, "the save is in flight");
    shell.native(NativeEvent::Typing(TypingEvent::Escape(1)), now);
    assert!(shell.panel_hiding());
}

/// What General's sign-in row asked of the root since the last look: `None` reads the entry.
fn login_asks(shell: &mut Shell) -> Vec<Option<LoginState>> {
    let asks = shell.owed.drain(..).filter_map(|owed| match owed {
        Owed::Next(Next::Login(change)) => Some(change),
        _ => None,
    });
    asks.collect()
}

/// Open when Windows starts reads the system's entry on each Settings visit and changes it only
/// once it's read, from the settings view it was pressed on, one system call at a time. The entry
/// read back is the row's state: a refusal returns it with the reason, and a Startup apps choice
/// can't be switched either way. A system that keeps no entry asks nothing. Mutations: ask while
/// busy; skip the admission; change from a Startup apps choice; keep the refusal through a new
/// change; skip the visit's read.
#[test]
fn open_at_login_follows_the_system_s_entry() {
    let now = Instant::now();
    let (mut shell, _heard) = active_panel(now);
    let visit = |shell: &mut Shell| {
        shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
        login_asks(shell)
    };
    let press = |shell: &mut Shell, generation, on| {
        panel_press(shell, generation, GeneralPress::OpenAtLogin(on), now);
        login_asks(shell)
    };
    let read_back = |shell: &mut Shell, state, refused| {
        shell.native(NativeEvent::Login(Some(state), refused), now);
        shell.erase_screen();
        shell.screen.general.login
    };
    shell.login.offered = false;
    assert_eq!(visit(&mut shell), [], "no entry here");
    read_back(&mut shell, LoginState::Off, false);
    assert_eq!(press(&mut shell, 1, true), [], "no entry here");

    shell.login = LoginDisplay {
        offered: true,
        ..LoginDisplay::default()
    };
    assert_eq!(press(&mut shell, 1, true), [], "not read yet");
    assert_eq!(visit(&mut shell), [None]);
    assert_eq!(visit(&mut shell), [], "one system call at a time");
    assert_eq!(press(&mut shell, 1, true), [], "still reading");
    assert_eq!(shell.screen.general.login.busy, Some(LoginBusy::Reading));
    let shown = read_back(&mut shell, LoginState::Off, false);
    assert_eq!((shown.state, shown.busy), (Some(LoginState::Off), None));

    assert_eq!(press(&mut shell, 2, true), [], "another settings view");
    assert_eq!(press(&mut shell, 1, false), [], "already off");
    assert_eq!(press(&mut shell, 1, true), [Some(LoginState::On)]);
    assert_eq!(shell.screen.general.login.busy, Some(LoginBusy::Changing));
    assert_eq!(press(&mut shell, 1, true), [], "one change at a time");
    assert_eq!(visit(&mut shell), [], "nor a read during one");
    let shown = read_back(&mut shell, LoginState::Off, true);
    assert_eq!(
        (shown.state, shown.busy, shown.refused),
        (Some(LoginState::Off), None, true),
        "back to the entry, with the reason"
    );
    assert_eq!(press(&mut shell, 1, true), [Some(LoginState::On)]);
    assert!(!shell.screen.general.login.refused, "a new try");
    let shown = read_back(&mut shell, LoginState::On, false);
    assert_eq!((shown.state, shown.refused), (Some(LoginState::On), false));

    assert_eq!(
        visit(&mut shell),
        [None],
        "Startup apps may have changed it"
    );
    read_back(&mut shell, LoginState::OffInStartupApps, false);
    assert_eq!(
        press(&mut shell, 1, true),
        [],
        "only the user turns it back on there"
    );
    assert_eq!(press(&mut shell, 1, false), [], "nor off: it is off");
}
