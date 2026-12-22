//! Settings › Models: the Chat row's chip opens its own picker, a pick writes Kumo's default, and
//! the picker closes with the Settings host it was opened in.

use std::time::Instant;

use kumochi_protocol::message::{
    ChoiceRead, ChoiceRev, ConnectionKind::ChatGpt, ControlToBrain, DataToShell, Effort::Low,
    EffortSet, ModelChoice, ModelInfo, ModelName, ModelSlug, SavedChoice, SettingsOp,
};
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::picker::Click;
use kumochi_shell_core::presence::wanted::Front;

use super::erase_tests::sent;
use super::general_tests::active_panel;
use super::{NativeEvent, SettingsPress, Shell, TypingEvent};
use crate::platform::shell::chat::pick::{ModelRow, ModelShown, PickAt, PickInput};

fn press(shell: &mut Shell, generation: u64, input: PickInput, now: Instant) {
    let press = SettingsPress::Pick { generation, input };
    shell.native(NativeEvent::Typing(TypingEvent::Settings(1, press)), now);
    shell.erase_screen();
}

fn catalog(images: Option<Vec<ModelSlug>>) -> LinkEvent {
    LinkEvent::Data {
        generation: 1,
        message: DataToShell::Models {
            connection: ChatGpt,
            models: vec![ModelInfo {
                slug: ModelSlug::new("gpt-a").expect("slug"),
                display_name: ModelName::new("Luna").expect("name"),
                supported_efforts: EffortSet::new([Low]),
            }],
            images,
        },
        bytes: 20,
    }
}

fn offered(now: Instant) -> (Shell, async_channel::Receiver<ControlToBrain>) {
    let (mut shell, heard) = active_panel(now);
    shell.apply(catalog(None));
    shell.erase_screen();
    (shell, heard)
}

#[test]
fn the_chat_row_opens_its_own_picker_and_a_pick_writes_the_default() {
    let now = Instant::now();
    let (mut shell, heard) = offered(now);
    assert_eq!(shell.screen.models.model, ModelShown::Unknown);
    assert_eq!(shell.screen.models.picker, None);

    press(&mut shell, 2, PickInput::Open, now);
    assert_eq!(shell.screen.models.picker, None, "another settings view");

    press(&mut shell, 1, PickInput::Open, now);
    let picker = shell.screen.models.picker.clone().expect("open");
    press(&mut shell, 2, PickInput::Close, now);
    assert_eq!(
        shell.screen.models.picker.as_ref(),
        Some(&picker),
        "another settings view can't close it"
    );
    assert_eq!(
        picker.groups,
        [(
            ChatGpt,
            vec![ModelRow {
                place: 0,
                name: "Luna".into(),
                picked: false,
            }]
        )]
    );

    press(&mut shell, 1, PickInput::Model(0, Click::Double), now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetDefaultModel(
            ModelChoice {
                model: ModelSlug::new("gpt-a").expect("slug"),
                effort: Low,
                connection: ChatGpt,
            }
        ))]
    );
    assert_eq!(shell.screen.models.picker, None, "a double-click closes");
}

/// A catalog sent again for its image answer leaves an open picker, its keys and its pick alone.
/// Mutation: close the picker on every catalog.
#[test]
fn a_catalog_resent_for_its_image_answer_keeps_an_open_picker() {
    let now = Instant::now();
    let (mut shell, heard) = offered(now);
    press(&mut shell, 1, PickInput::Open, now);
    press(&mut shell, 1, PickInput::Search("lu".into()), now);
    let picker = shell.screen.models.picker.clone().expect("open");
    while heard.try_recv().is_ok() {}

    shell.apply(catalog(Some(Vec::new())));
    shell.erase_screen();
    assert_eq!(shell.screen.models.picker.as_ref(), Some(&picker));
    assert!(heard.try_recv().is_err());
}

#[test]
fn the_picker_closes_with_the_settings_host_it_was_opened_in() {
    let now = Instant::now();
    let (mut shell, _heard) = offered(now);
    press(&mut shell, 1, PickInput::Open, now);
    assert!(shell.screen.models.picker.is_some());

    shell.native(
        NativeEvent::Typing(TypingEvent::Deactivated(1, Front::Other)),
        now,
    );
    shell.native(NativeEvent::Typing(TypingEvent::Hidden(1)), now);
    assert!(shell.panel().is_none(), "the departure closed the panel");
    shell.erase_screen();
    assert!(shell.settings_picker.is_none());

    for event in [
        NativeEvent::OpenTyping,
        NativeEvent::Typing(TypingEvent::Shown(2)),
        NativeEvent::Typing(TypingEvent::Activated(2)),
    ] {
        shell.native(event, now);
    }
    shell.erase_screen();
    assert_eq!(
        shell.screen.models.picker, None,
        "the next panel opens closed"
    );
}

#[test]
fn opening_the_chat_picker_closes_the_settings_one() {
    let now = Instant::now();
    let (mut shell, _heard) = offered(now);
    press(&mut shell, 1, PickInput::Open, now);
    assert!(shell.screen.models.picker.is_some());

    shell.read_answered(
        1,
        ChoiceRead::Found {
            choice: SavedChoice::Inherit,
            revision: ChoiceRev(0),
        },
    );
    shell.pick(PickAt::Chat, PickInput::Open);
    shell.erase_screen();
    assert_eq!(shell.screen.models.picker, None);
}
