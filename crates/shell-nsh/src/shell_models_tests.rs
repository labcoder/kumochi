//! Settings › Models: the Chat row's chip opens its own picker, a pick writes Kumo's default, and
//! the picker closes with the Settings host it was opened in.

use std::time::Instant;

use kumochi_protocol::local_tier::Memory;
use kumochi_protocol::message::{
    ChoiceRead, ChoiceRev, ConnectionKind::ChatGpt, ControlToBrain, DataToShell, DockPosition,
    Effort::Low, EffortSet, LocalModelId, LocalModelList, LocalModelRow, LocalServer,
    LocalServerState, LocalServerView, LoopbackAddress, ModelChoice, ModelInfo, ModelName,
    ModelSlug, SavedChoice, SettingsOp,
};
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::picker::Click;
use kumochi_shell_core::presence::wanted::Front;
use kumochi_shell_core::settings::{LocalPress, LocalSection};

use super::erase_tests::sent;
use super::general_tests::active_panel;
use super::tests::settings_at;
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

fn local(shell: &mut Shell, generation: u64, press: LocalPress, now: Instant) -> LocalSection {
    let press = SettingsPress::Local { generation, press };
    shell.native(NativeEvent::Typing(TypingEvent::Settings(1, press)), now);
    shell.erase_screen();
    shell.screen.local.as_deref().cloned().unwrap_or_default()
}

#[test]
fn only_the_connected_ollama_job_can_request_a_relist_and_offer_use_for_chat() {
    use kumochi_protocol::message::{
        OllamaCatalog, OllamaFile, OllamaModel, OllamaReply, OllamaRequest, PullState,
    };

    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    shell.local_chat = true;
    let file = OllamaModel::Light;
    let list = ControlToBrain::Settings(SettingsOp::ListLocalModels(LoopbackAddress::OLLAMA));
    local(&mut shell, 1, LocalPress::Discover, now);
    assert_eq!(sent(&heard), std::slice::from_ref(&list));
    let listed = |shell: &mut Shell, rows, status| {
        let mut answer = settings_at(1, DockPosition::TopLeft);
        if let LinkEvent::Settings { answer, view, .. } = &mut answer {
            *answer = true;
            view.default_model = None;
        }
        shell.apply(answer);
        shell.apply(LinkEvent::Ollama {
            generation: 1,
            reply: OllamaReply::List(
                LocalModelList {
                    rows,
                    more: false,
                    memory: Memory::Unknown,
                },
                OllamaCatalog::Ready([status, OllamaFile::Missing]),
            ),
        });
    };
    listed(&mut shell, vec![], OllamaFile::Missing);
    let shown = local(&mut shell, 1, LocalPress::Download(file), now);
    let job = shown.download.unwrap().job;
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Ollama(OllamaRequest::Pull(job, file))]
    );
    let finish = |generation| LinkEvent::Ollama {
        generation,
        reply: OllamaReply::Progress(job, PullState::Finished),
    };
    shell.apply(finish(2));
    assert_eq!(sent(&heard), []);
    shell.apply(finish(1));
    assert_eq!(sent(&heard), [list]);
    let model = LocalModelId::new(file.tag()).unwrap();
    let row = LocalModelRow {
        name: model.shown(),
        model: model.clone(),
        text_only: false,
        remote: false,
        tier: Some(file.tier()),
    };
    listed(&mut shell, vec![row], OllamaFile::Known);
    local(&mut shell, 1, LocalPress::UseForChat(file), now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetLocalServer(Some(
            LocalServer {
                address: LoopbackAddress::OLLAMA,
                model,
                pictures: false
            }
        )))]
    );
}

/// The server's section finds, picks and shows over the connection it was opened on, and another
/// connection's list or server says nothing. A build without local models shows and sends nothing.
#[test]
fn a_local_server_is_found_and_saved_only_where_the_build_has_one() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let address = LoopbackAddress::new("127.0.0.1:11434").expect("an address");
    let model = LocalModelId::new("gemma4:12b").expect("an id");
    let typed = || LocalPress::Address("127.0.0.1:11434".to_owned());
    shell.local_chat = false;
    local(&mut shell, 1, typed(), now);
    local(&mut shell, 1, LocalPress::Find, now);
    assert_eq!((shell.screen.local.clone(), sent(&heard)), (None, vec![]));

    shell.local_chat = true;
    assert_eq!(local(&mut shell, 2, typed(), now), LocalSection::default());
    assert_eq!(local(&mut shell, 1, typed(), now).typed, "127.0.0.1:11434");
    assert!(local(&mut shell, 1, LocalPress::Find, now).busy);
    let list = SettingsOp::ListLocalModels(address);
    assert_eq!(sent(&heard), [ControlToBrain::Settings(list)]);
    let mut answered = settings_at(1, DockPosition::TopLeft);
    if let LinkEvent::Settings { answer, .. } = &mut answered {
        *answer = true;
    }
    shell.apply(answered);
    let listed = |generation| LinkEvent::LocalModels {
        generation,
        address,
        result: Ok(LocalModelList {
            rows: vec![LocalModelRow {
                model: model.clone(),
                name: model.shown(),
                text_only: false,
                remote: false,
                tier: None,
            }],
            more: false,
            memory: Memory::Unknown,
        }),
    };
    for (generation, rows) in [(2, 0), (1, 1)] {
        shell.apply(listed(generation));
        shell.erase_screen();
        let shown = shell.screen.local.as_ref().expect("offered");
        assert_eq!(shown.rows.len(), rows, "connection {generation}");
        assert!(!shown.pictures, "no saved model yet");
    }

    let server = LocalServer {
        address,
        model: model.clone(),
        pictures: false,
    };
    local(&mut shell, 1, LocalPress::Pick(address, model.clone()), now);
    let save = SettingsOp::SetLocalServer(Some(server.clone()));
    assert_eq!(sent(&heard), [ControlToBrain::Settings(save)]);
    for (generation, saved) in [(2, None), (1, Some(&server))] {
        shell.apply(LinkEvent::LocalServer {
            generation,
            saved: Some(LocalServerView {
                server: server.clone(),
                state: LocalServerState::Checking,
            }),
        });
        shell.erase_screen();
        let shown = shell.screen.local.as_ref().expect("offered");
        assert_eq!(shown.saved.as_ref(), saved, "connection {generation}");
    }
}
