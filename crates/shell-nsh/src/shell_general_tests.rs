//! Settings → General's and Privacy's presses, from the active panel.

use std::time::Instant;

use kumochi_protocol::message::{
    AssistantName, ControlToBrain, DockPosition, ErrorKey, SettingsOp, UserError,
};
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::settings::Field;

use super::erase_tests::{placed_with_a_profile, sent};
use super::tests::settings_at;
use super::{NativeEvent, Op, Owed, SettingsPress, Shell, TypingEvent};
use crate::platform::settings_view::{GeneralPress, NameInput, PrivacyPress};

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

/// The screen switch saves only from the settings view it was pressed on, takes no second press
/// while its save is in flight, and a refusal returns it to the saved choice with the reason.
#[test]
fn privacy_s_screen_switch_saves_once_and_a_refusal_returns_it() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let switch = |shell: &mut Shell, generation, on| {
        let press = SettingsPress::Privacy {
            generation,
            press: PrivacyPress::ShowScreen(on),
        };
        shell.native(NativeEvent::Typing(TypingEvent::Settings(1, press)), now);
        shell.erase_screen();
    };
    assert_eq!(shell.screen.privacy.show_screen.choice, Some(true));

    switch(&mut shell, 2, false);
    assert_eq!(sent(&heard), [], "an older or newer settings view");
    assert_eq!(shell.screen.privacy.show_screen.choice, Some(true));

    switch(&mut shell, 1, false);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetShowScreen(false))]
    );
    let shown = &shell.screen.privacy.show_screen;
    assert_eq!((shown.choice, shown.pending), (Some(false), true));

    switch(&mut shell, 1, true);
    assert_eq!(sent(&heard), [], "one save at a time");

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
    let shown = &shell.screen.privacy.show_screen;
    assert_eq!(
        (shown.choice, shown.pending),
        (Some(true), false),
        "back to the saved choice"
    );
    assert_eq!(
        shown.error,
        Some(UserError::from(ErrorKey::SettingsRefused)),
        "with the reason"
    );
}
