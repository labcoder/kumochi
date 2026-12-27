use std::cell::RefCell;

use kumochi_protocol::local_tier::LocalTier::{Balanced, Light, Strong};
use kumochi_protocol::local_tier::Memory::{self, Graphics, Unified, Unknown};
use kumochi_protocol::message::ErrorKey;

use super::*;
use crate::settings::tests::view;
use crate::settings::{Settings, Update};

const AT: &str = "127.0.0.1:11434";

fn address(text: &str) -> LoopbackAddress {
    LoopbackAddress::new(text).expect("an address")
}

fn id(model: &str) -> LocalModelId {
    LocalModelId::new(model).expect("an id")
}

fn listed(model: &str) -> LocalModelRow {
    LocalModelRow {
        model: id(model),
        name: id(model).shown(),
        text_only: model == "words",
        remote: model == "far:cloud",
        tier: None,
    }
}

fn list(models: &[&str]) -> LocalModelList {
    LocalModelList {
        rows: models.iter().map(|model| listed(model)).collect(),
        more: false,
        memory: Memory::Unknown,
    }
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the one field the tests vary"
)]
fn server(model: &str, pictures: bool) -> LocalServer {
    LocalServer {
        address: address(AT),
        model: id(model),
        pictures,
    }
}

/// The settings of a brain that answers, and every change sent to it.
struct Host {
    settings: Settings,
    sent: RefCell<Vec<SettingsOp>>,
}

impl Host {
    fn new() -> Self {
        let mut settings = Settings::default();
        assert!(settings.receive(Some(1), 1, view("Kumo", None), Update::Unsolicited));
        Self {
            settings,
            sent: RefCell::default(),
        }
    }

    /// Presses, and gives what was sent for it.
    fn press(&mut self, press: LocalPress) -> Vec<SettingsOp> {
        let sent = &self.sent;
        self.settings.press_local(
            press,
            |op| {
                sent.borrow_mut().push(op);
                true
            },
            |_| panic!("unexpected download"),
        );
        self.sent.take()
    }

    fn request(&mut self, press: LocalPress) -> Option<OllamaRequest> {
        let message = std::cell::Cell::new(None);
        self.settings.press_local(
            press,
            |_| panic!("unexpected save"),
            |sent| {
                message.set(Some(sent));
                true
            },
        );
        message.get()
    }

    fn answer(&mut self, reply: OllamaReply) -> Vec<SettingsOp> {
        self.settings.ollama_reply(reply, |op| {
            self.sent.borrow_mut().push(op);
            true
        });
        self.sent.take()
    }

    fn typed(&mut self, text: &str) {
        assert_eq!(self.press(LocalPress::Address(text.to_owned())), []);
    }

    fn answered(&mut self) {
        assert!(
            self.settings
                .receive(Some(1), 1, view("Kumo", None), Update::Answer)
        );
    }

    fn told(&mut self, server: LocalServer, state: LocalServerState) {
        let saved = LocalServerView { server, state };
        self.settings.set_local_server(Some(saved));
    }

    fn section(&self) -> LocalSection {
        self.settings.local_section()
    }

    /// The saved yes to screenshots, and whether the switch is visible.
    fn pictures(&self) -> (bool, bool) {
        let section = self.section();
        let saved = section.saved.expect("saved");
        (saved.pictures, section.pictures)
    }

    fn status(&self) -> Option<LocalStatus> {
        self.section().status
    }

    fn rows(&self) -> Vec<(String, bool)> {
        let rows = self.section().rows;
        rows.into_iter()
            .map(|row| (row.name.as_str().to_owned(), row.chosen))
            .collect()
    }
}

const fn says(text: Text) -> LocalStatus {
    LocalStatus::Text(text)
}

#[test]
fn ollama_discovery_happens_once_and_never_replaces_an_edit_or_saved_server() {
    let mut host = Host::new();
    assert_eq!(
        host.press(LocalPress::Discover),
        [SettingsOp::ListLocalModels(address(AT))]
    );
    assert_eq!(host.status(), Some(says(Text::OllamaLooking)));
    host.typed(AT);
    assert_eq!(host.status(), Some(says(Text::OllamaLooking)));
    host.answered();
    host.settings
        .set_local_models(address(AT), Err(ErrorKey::LocalNotAnswering.into()));
    assert_eq!(host.status(), Some(says(Text::OllamaInstall)));
    assert_eq!(host.press(LocalPress::Discover), []);
    host.typed("");
    assert_eq!(host.press(LocalPress::Discover), []);
    assert_eq!(host.section().typed, "");
    let mut saved = Host::new();
    saved.told(server("mine", true), LocalServerState::Checking);
    assert_eq!(saved.press(LocalPress::Discover), []);
}

#[test]
fn an_empty_ollama_has_only_the_download_note_not_an_error() {
    for catalog in [
        OllamaCatalog::Old,
        OllamaCatalog::Ready([OllamaFile::Missing; 2]),
    ] {
        let mut host = Host::new();
        host.press(LocalPress::Discover);
        host.answered();
        host.answer(OllamaReply::List(list(&[]), catalog));
        assert_eq!(host.status(), None);
        assert_eq!(host.section().ollama, Some(catalog));
    }
}

#[test]
fn an_older_ollama_still_offers_its_models_for_chat() {
    let mut host = Host::new();
    host.press(LocalPress::Discover);
    host.answered();
    host.answer(OllamaReply::List(list(&["mine"]), OllamaCatalog::Old));
    assert_eq!(host.status(), Some(says(Text::LocalPick)));
    let saved = server("mine", false);
    assert_eq!(
        host.press(LocalPress::Pick(address(AT), id("mine"))),
        [SettingsOp::SetLocalServer(Some(saved.clone()))]
    );
    host.answered();
    host.told(saved, LocalServerState::Ready { pictures: false });
    assert_eq!(host.status(), Some(says(Text::LocalReady)));
}

#[test]
fn a_disconnected_ollama_job_cannot_relist_or_continue_on_a_new_link() {
    let mut host = Host::new();
    host.press(LocalPress::Discover);
    host.answered();
    host.answer(OllamaReply::List(
        list(&[]),
        OllamaCatalog::Ready([OllamaFile::Missing; 2]),
    ));
    host.request(LocalPress::Download(OllamaModel::Light));
    let job = host.section().download.unwrap().job;
    host.settings.local_disconnected();
    assert_eq!(host.status(), Some(says(Text::OllamaLost)));
    assert_eq!(
        host.answer(OllamaReply::Progress(job, PullState::Finished)),
        []
    );
    assert_eq!(host.request(LocalPress::Download(OllamaModel::Light)), None);
    assert_eq!(host.press(LocalPress::Discover), []);
    assert_eq!(
        host.press(LocalPress::Find),
        [SettingsOp::ListLocalModels(address(AT))]
    );
}

#[test]
fn ollama_retries_have_new_jobs_and_only_a_relisted_local_file_can_be_used_for_chat() {
    use OllamaFile::{Missing, Untried};
    use kumochi_protocol::message::{ConnectionKind, Effort, ModelChoice, ModelInfo, ModelSlug};

    let mut host = Host::new();
    let file = OllamaModel::Light;
    let pull = LocalPress::Download(file);
    let read = SettingsOp::ListLocalModels(address(AT));
    assert_eq!(
        host.press(LocalPress::Discover),
        std::slice::from_ref(&read)
    );
    assert_eq!(host.request(pull.clone()), None);
    host.answered();
    let empty = OllamaReply::List(list(&[]), OllamaCatalog::Ready([Missing; 2]));
    assert_eq!(host.answer(empty), []);
    assert_eq!(
        host.request(LocalPress::Download(OllamaModel::Balanced)),
        None
    );
    assert_eq!(
        host.request(pull.clone()),
        Some(OllamaRequest::Pull(1, file))
    );
    assert_eq!(host.request(pull.clone()), None);
    assert_eq!(host.press(LocalPress::Find), []);
    assert_eq!(host.request(LocalPress::Cancel(2)), None);
    assert_eq!(
        host.request(LocalPress::Cancel(1)),
        Some(OllamaRequest::Cancel(1))
    );
    assert_eq!(
        host.answer(OllamaReply::Progress(1, PullState::Cancelled)),
        []
    );
    assert_eq!(host.request(pull), Some(OllamaRequest::Pull(2, file)));
    assert_eq!(
        host.answer(OllamaReply::Progress(1, PullState::Finished)),
        []
    );
    assert!(host.section().downloading());
    assert_eq!(
        host.answer(OllamaReply::Progress(2, PullState::Finished)),
        [read]
    );
    let use_it = LocalPress::UseForChat(file);
    assert_eq!(host.press(use_it.clone()), []);
    host.answered();
    let mut models = list(&[file.tag()]);
    models.rows[0].tier = Some(Light);
    let files = OllamaCatalog::Ready([Untried, Missing]);
    models.rows[0].remote = true;
    host.answer(OllamaReply::List(models.clone(), files));
    assert_eq!(host.press(use_it.clone()), []);
    host.press(LocalPress::Find);
    host.answered();
    models.rows[0].remote = false;
    host.answer(OllamaReply::List(models, files));
    assert!(
        host.section().suggested[0]
            .notes()
            .any(|t| t == Text::OllamaUntried)
    );
    let model = ModelInfo {
        slug: ModelSlug::new("local").unwrap(),
        display_name: id(file.tag()).shown(),
        supported_efforts: None,
    };
    host.settings
        .set_models(ConnectionKind::ChatGpt, vec![model.clone()]);
    assert_eq!(host.press(use_it.clone()), []);
    host.settings.set_models(ConnectionKind::ChatGpt, vec![]);
    let saved = server(file.tag(), false);
    assert_eq!(
        host.press(use_it),
        [SettingsOp::SetLocalServer(Some(saved.clone()))]
    );
    host.answered();
    retry_the_saved_model(&mut host, &saved, file);
    host.told(saved, LocalServerState::Ready { pictures: true });
    let mut view = view("Kumo", None);
    view.default_model = Some(ModelChoice {
        model: model.slug.clone(),
        connection: ConnectionKind::LocalChat,
        effort: Effort::Low,
    });
    host.settings.receive(Some(1), 1, view, Update::Unsolicited);
    assert_eq!(host.section().chat_ready, None);
    host.settings
        .set_models(ConnectionKind::LocalChat, vec![model]);
    assert_eq!(host.section().chat_ready, Some(file));
    host.told(server(file.tag(), false), LocalServerState::Checking);
    assert_eq!(host.section().use_for_chat, None);
}

fn retry_the_saved_model(host: &mut Host, saved: &LocalServer, file: OllamaModel) {
    host.told(saved.clone(), LocalServerState::Checking);
    assert_eq!(host.section().use_for_chat, Some(file));
    assert_eq!(host.press(LocalPress::UseForChat(file)), []);
    let error: UserError = ErrorKey::LocalNotAnswering.into();
    host.told(saved.clone(), LocalServerState::Unavailable(error.clone()));
    assert_eq!(host.status(), Some(LocalStatus::Error(error)));
    assert_eq!(
        host.press(LocalPress::UseForChat(file)),
        [SettingsOp::CheckLocalServer]
    );
    host.answered();
}

/// Typing an address, finding its models and picking one saves that address and model, with no yes
/// to screenshots. Nothing is saved before the pick.
#[test]
fn a_server_is_found_and_saved_by_picking_its_model() {
    let mut host = Host::new();
    assert_eq!(host.section(), LocalSection::default());
    for wrong in ["", "localhost:11434", "192.168.1.2:11434", "127.0.0.1"] {
        host.typed(wrong);
        assert_eq!(host.press(LocalPress::Find), [], "{wrong}");
        assert_eq!(
            host.status(),
            Some(says(Text::LocalAddressWrong)),
            "{wrong}"
        );
    }
    host.typed(" 127.0.0.1:11434 ");
    assert_eq!(host.status(), None);
    let read = SettingsOp::ListLocalModels(address(AT));
    assert_eq!(host.press(LocalPress::Find), [read]);
    assert_eq!(host.status(), Some(says(Text::LocalFinding)));
    assert!(host.section().busy);
    assert_eq!(host.press(LocalPress::Find), [], "one read at a time");
    host.answered();
    let models = list(&["gemma4:12b", "far:cloud"]);
    host.settings.set_local_models(address(AT), Ok(models));
    assert_eq!(host.status(), Some(says(Text::LocalPick)));
    assert_eq!(
        host.rows(),
        [("gemma4:12b".into(), false), ("far:cloud".into(), false)]
    );
    assert_eq!(
        host.press(LocalPress::Pick(address(AT), id("far:cloud"))),
        []
    );
    let save = SettingsOp::SetLocalServer(Some(server("gemma4:12b", false)));
    assert_eq!(
        host.press(LocalPress::Pick(address(AT), id("gemma4:12b"))),
        [save]
    );
    assert_eq!(host.status(), Some(says(Text::SettingsSaving)));
    assert_eq!(
        host.press(LocalPress::Pick(address(AT), id("gemma4:12b"))),
        []
    );
    host.typed("127.0.0.1:8080");
    assert_eq!(host.press(LocalPress::Find), [], "its list stays");
    host.typed(AT);
    host.answered();
    let ready = LocalServerState::Ready { pictures: false };
    host.told(server("gemma4:12b", false), LocalServerState::Checking);
    assert_eq!(host.status(), Some(says(Text::LocalChecking)));
    host.told(server("gemma4:12b", false), ready);
    let section = host.section();
    assert_eq!(section.status, Some(says(Text::LocalReady)));
    assert_eq!(section.saved, Some(server("gemma4:12b", false)));
    assert_ne!(section.picture_note, Some(Text::LocalPicturesTextOnly));
    assert!(section.rows[0].chosen && !section.rows[1].chosen);
}

/// A list counts only for the address shown, and a late one for an address typed over isn't shown.
#[test]
fn a_list_of_another_address_is_not_shown() {
    let mut host = Host::new();
    let other = address("127.0.0.1:8080");
    host.typed("127.0.0.1:8080");
    host.press(LocalPress::Find);
    host.typed(AT);
    assert!(!host.section().busy);
    host.answered();
    host.settings.set_local_models(other, Ok(list(&["old"])));
    assert_eq!((host.status(), host.rows()), (None, vec![]));
    assert_eq!(host.press(LocalPress::Pick(address(AT), id("old"))), []);
    host.press(LocalPress::Find);
    assert_eq!(host.press(LocalPress::Pick(address(AT), id("old"))), []);
    host.answered();
    host.settings.set_local_models(other, Ok(list(&["late"])));
    assert_eq!(host.status(), Some(says(Text::LocalFinding)));
    (host.settings).set_local_models(address(AT), Ok(list(&["both"])));
    let elsewhere = LocalPress::Pick(other, id("both"));
    assert_eq!(host.press(elsewhere), [], "a row of the address before");
    host.press(LocalPress::Find);
    host.answered();
    host.settings.set_local_models(address(AT), Ok(list(&[])));
    assert_eq!(host.status(), Some(says(Text::LocalNoModels)));
    host.press(LocalPress::Find);
    host.answered();
    let error = UserError::from(ErrorKey::LocalNotAnswering);
    (host.settings).set_local_models(address(AT), Err(error.clone()));
    assert_eq!(host.status(), Some(LocalStatus::Error(error)));
}

/// The saved server's list is read once when the section shows, and again only on Check again. Its
/// model shows even when no list has it.
#[test]
fn a_saved_server_shows_its_model_and_reads_its_list_once() {
    let mut host = Host::new();
    let read = SettingsOp::ListLocalModels(address(AT));
    assert_eq!(host.press(LocalPress::Shown), []);
    let gone = LocalServerState::Unavailable(ErrorKey::LocalModelGone.into());
    host.told(server("/home/zoe/mine.gguf", false), gone);
    assert_eq!(host.rows(), [("mine.gguf".into(), true)]);
    assert_eq!(host.status(), Some(says(Text::LocalGone)));
    assert_eq!(host.press(LocalPress::Shown), std::slice::from_ref(&read));
    assert_eq!(host.press(LocalPress::Shown), []);
    host.answered();
    (host.settings).set_local_models(address(AT), Ok(list(&["gemma4:12b"])));
    assert_eq!(host.press(LocalPress::Shown), []);
    assert_eq!(
        host.rows(),
        [("mine.gguf".into(), true), ("gemma4:12b".into(), false)]
    );
    assert_eq!(
        host.press(LocalPress::Check),
        [SettingsOp::CheckLocalServer, read]
    );
}

#[test]
fn only_the_confirmed_pair_keeps_its_switch_during_a_recheck() {
    let mut host = Host::new();
    let off = server("eyes", false);
    let mut elsewhere = off.clone();
    elsewhere.address = address("127.0.0.1:8080");
    for next in [server("other", false), elsewhere] {
        host.told(off.clone(), LocalServerState::Ready { pictures: true });
        for _ in 0..2 {
            host.told(off.clone(), LocalServerState::Checking);
            assert_eq!(host.section().pictures, crate::platform::CAPTURES_DISPLAYS);
            assert_eq!(host.press(LocalPress::Pictures(server("eyes", true))), []);
        }
        host.told(next, LocalServerState::Checking);
        assert!(!host.section().pictures);
    }
}

#[test]
fn a_pending_list_never_flashes_the_unknown_screenshot_note() {
    let mut host = Host::new();
    host.told(server("words", false), LocalServerState::Checking);
    host.press(LocalPress::Shown);
    host.answered();
    host.told(
        server("words", false),
        LocalServerState::Ready { pictures: false },
    );
    assert_eq!(host.section().picture_note, None);
    host.settings
        .set_local_models(address(AT), Ok(list(&["words"])));
    assert_eq!(
        host.section().picture_note,
        Some(Text::LocalPicturesTextOnly)
    );
}

#[test]
fn only_a_confirmed_model_on_a_capture_host_can_gain_screenshot_access() {
    let mut host = Host::new();
    let yes = LocalPress::Pictures(server("m", true));
    for state in [
        LocalServerState::Checking,
        LocalServerState::Ready { pictures: false },
    ] {
        host.told(server("m", false), state.clone());
        assert!(!host.section().pictures);
        assert_eq!(host.press(yes.clone()), [], "stale press");
        host.told(server("m", true), state);
        assert!(host.section().pictures);
        if !crate::platform::CAPTURES_DISPLAYS {
            assert_eq!(host.section().picture_note, Some(Text::ScreenNoteCant));
        }
        let off = server("m", false);
        assert_eq!(
            host.press(LocalPress::Pictures(off.clone())),
            [SettingsOp::SetLocalServer(Some(off))]
        );
        host.answered();
    }
    host.told(
        server("m", false),
        LocalServerState::Ready { pictures: true },
    );
    let capture = crate::platform::CAPTURES_DISPLAYS;
    assert_eq!(host.section().pictures, capture);
    assert_eq!(!host.press(yes).is_empty(), capture);
}

/// The yes to screenshots is its own save, belongs to one model, and isn't offered where the list
/// says the model reads text alone.
#[test]
fn screenshots_are_a_separate_yes_that_another_model_does_not_inherit() {
    let mut host = Host::new();
    let ready = |pictures| LocalServerState::Ready { pictures };
    host.told(server("eyes", false), ready(true));
    host.press(LocalPress::Shown);
    host.answered();
    (host.settings).set_local_models(address(AT), Ok(list(&["eyes", "words"])));
    let yes = |model| LocalPress::Pictures(server(model, true));
    let save = SettingsOp::SetLocalServer(Some(server("eyes", true)));
    assert_eq!(host.press(yes("words")), [], "not the model saved");
    if crate::platform::CAPTURES_DISPLAYS {
        assert_eq!(host.press(yes("eyes")), [save]);
        host.answered();
    } else {
        assert_eq!(host.press(yes("eyes")), []);
    }
    host.told(server("eyes", true), ready(true));
    assert_eq!(host.pictures(), (true, true));
    let other = SettingsOp::SetLocalServer(Some(server("words", false)));
    assert_eq!(
        host.press(LocalPress::Pick(address(AT), id("words"))),
        [other]
    );
    host.answered();
    host.told(server("words", false), ready(false));
    assert_eq!(host.pictures(), (false, false), "its list says so");
    assert_eq!(host.press(yes("words")), []);
    assert_eq!(host.press(yes("eyes")), [], "a yes to the model before it");
    host.told(server("words", true), ready(false));
    assert_eq!(
        host.section().picture_note,
        Some(Text::LocalPicturesTextOnly)
    );
    let no = SettingsOp::SetLocalServer(Some(server("words", false)));
    let off = LocalPress::Pictures(server("words", false));
    assert_eq!(host.press(off), [no], "a no is never refused");
    host.settings.disconnected();
    host.settings
        .receive(Some(2), 2, view("Kumo", None), Update::Unsolicited);
    host.told(server("words", true), ready(false));
    assert_eq!(host.pictures(), (true, true), "a no stays available");
    host.told(server("words", false), ready(false));
    assert_eq!(host.pictures(), (false, false), "no confirmation");
    assert_eq!(
        host.section().picture_note,
        crate::platform::CAPTURES_DISPLAYS.then_some(Text::LocalPicturesUnknown)
    );
}

/// A saved name can since have been given to a model on Ollama's servers, which no turn is sent to.
#[test]
fn a_saved_model_that_runs_elsewhere_is_not_ready() {
    let mut host = Host::new();
    let ready = LocalServerState::Ready { pictures: true };
    host.told(server("far:cloud", false), ready);
    assert_eq!(host.status(), Some(says(Text::LocalReady)));
    host.press(LocalPress::Shown);
    host.answered();
    (host.settings).set_local_models(address(AT), Ok(list(&["far:cloud"])));
    assert_eq!(host.status(), Some(says(Text::LocalRemote)));
    assert!(!host.section().pictures);
    assert_eq!(
        host.press(LocalPress::Pictures(server("far:cloud", true))),
        []
    );
}

/// The answer to a save comes before the server it left, and nothing is saved over it in between.
#[test]
fn a_save_lasts_until_its_server_is_told() {
    let mut host = Host::new();
    let ready = LocalServerState::Ready { pictures: false };
    host.told(server("eyes", false), ready.clone());
    let yes = LocalPress::Pictures(server("eyes", true));
    host.press(LocalPress::Remove);
    host.told(server("eyes", false), ready);
    assert_eq!(host.press(yes.clone()), []);
    host.answered();
    assert!(host.section().busy);
    assert_eq!(host.press(yes), [], "it would put the server back");
    host.settings.set_local_server(None);
    assert_eq!(host.section(), LocalSection::default());
    host.told(server("eyes", false), LocalServerState::Checking);
    host.press(LocalPress::Remove);
    host.answered();
    host.settings.disconnected();
    assert!(!host.section().busy, "a lost link tells nothing more");
}

/// A list read before the server was removed doesn't stand in for the one asked for since, even at
/// the same address.
#[test]
fn an_older_list_of_the_same_address_is_not_shown() {
    let mut host = Host::new();
    host.told(server("eyes", false), LocalServerState::Checking);
    host.press(LocalPress::Check);
    assert_eq!(host.press(LocalPress::Check), [], "one read at a time");
    host.answered();
    host.answered();
    host.press(LocalPress::Remove);
    host.answered();
    host.settings.set_local_server(None);
    host.typed(AT);
    host.press(LocalPress::Find);
    (host.settings).set_local_models(address(AT), Ok(list(&["old"])));
    assert_eq!(host.status(), Some(says(Text::LocalFinding)));
    host.answered();
    (host.settings).set_local_models(address(AT), Ok(list(&["new"])));
    assert_eq!(host.rows(), [("new".into(), false)]);
}

/// A refused save says why until the next press, and a removed server takes its address and list.
#[test]
fn a_refused_save_is_said_and_a_removed_server_leaves_nothing() {
    let mut host = Host::new();
    host.typed(AT);
    host.press(LocalPress::Find);
    host.answered();
    (host.settings).set_local_models(address(AT), Ok(list(&["eyes"])));
    host.told(
        server("eyes", true),
        LocalServerState::Ready { pictures: false },
    );
    for key in [ErrorKey::LocalOff, ErrorKey::SettingsRefused] {
        host.press(LocalPress::Pictures(server("eyes", false)));
        let refused = UserError::from(key);
        host.settings.error(refused.clone());
        host.answered();
        assert_eq!(host.status(), Some(LocalStatus::Error(refused)));
        assert!(!host.section().busy, "nothing more is told");
        for state in [
            LocalServerState::Checking,
            LocalServerState::Ready { pictures: true },
        ] {
            host.told(server("eyes", true), state);
            assert_eq!(host.status(), Some(LocalStatus::Error(key.into())));
            assert_eq!(host.pictures(), (true, true));
        }
    }
    assert_eq!(host.pictures(), (true, true));
    assert_eq!(
        host.press(LocalPress::Remove),
        [SettingsOp::SetLocalServer(None)]
    );
    assert_eq!(host.status(), Some(says(Text::SettingsSaving)));
    host.answered();
    host.settings.set_local_server(None);
    assert_eq!(host.section(), LocalSection::default());
}

/// A list the brain refuses to read, or a link that goes, ends the wait for it.
#[test]
fn a_list_that_will_not_come_is_not_waited_for() {
    let mut host = Host::new();
    host.typed(AT);
    host.press(LocalPress::Find);
    let off = UserError::from(ErrorKey::LocalOff);
    host.settings.error(off.clone());
    host.answered();
    assert_eq!(host.status(), Some(LocalStatus::Error(off)));
    assert!(!host.section().busy);
    assert!(host.settings.notice().is_none());
    host.press(LocalPress::Find);
    host.settings.disconnected();
    assert_eq!((host.status(), host.section().busy), (None, false));
    assert_eq!(host.section().typed, AT);
    assert_eq!(host.press(LocalPress::Find), [], "nothing is sent offline");
}

#[test]
fn a_press_and_the_section_print_no_address_or_model() {
    let mut host = Host::new();
    host.typed("Zebra-7731");
    host.told(server("Zebra-7731", false), LocalServerState::Checking);
    let press = LocalPress::Address("Zebra-7731".to_owned());
    let pick = LocalPress::Pick(address(AT), id("Zebra-7731"));
    let yes = LocalPress::Pictures(server("Zebra-7731", true));
    let text = format!("{press:?}{pick:?}{yes:?}{:?}", host.section());
    assert!(!text.contains("Zebra"), "{text}");
}

const GIB: u64 = 1 << 30;
const LIGHT: &str = "lfm3-vl:2b";
const BALANCED: &str = "gemma4:12b";
const STRONG: &str = "Inkling-2-Mini-UD-Q2_K_XL.gguf";

/// A suggestion: its tier, whether it's the best, the model it picks and whether that's in use.
type Suggested = (LocalTier, bool, Option<(String, bool)>);

impl Host {
    /// Connected to a server that lists `models`, on a computer with `memory`.
    fn listing(models: &[&str], memory: Memory) -> Self {
        let mut host = Self::new();
        host.typed(AT);
        host.list_again(models, memory);
        host
    }

    fn list_again(&mut self, models: &[&str], memory: Memory) {
        let mut list = LocalModelList {
            memory,
            ..list(models)
        };
        for row in &mut list.rows {
            row.tier = LocalTier::named(row.model.own_name());
        }
        self.reads(list);
    }

    fn reads(&mut self, list: LocalModelList) {
        self.press(LocalPress::Find);
        self.answered();
        self.settings.set_local_models(address(AT), Ok(list));
    }

    fn suggested(&self) -> Vec<Suggested> {
        let suggested = self.section().suggested.into_iter();
        suggested
            .map(|it| {
                let row = it
                    .row
                    .map(|row| (row.model.as_str().to_owned(), row.chosen));
                (it.tier, it.best, row)
            })
            .collect()
    }

    fn pick(&mut self, model: &str) -> Vec<SettingsOp> {
        self.press(LocalPress::Pick(address(AT), id(model)))
    }
}

/// The strongest model the memory holds comes first as the best, then each lighter one. One above is
/// neither suggested nor picked, and every other model of the server stays.
#[test]
fn only_the_models_the_memory_holds_are_suggested_and_picked() {
    for (memory, tiers) in [
        (Graphics(0), &[Light][..]),
        (Graphics(11 * GIB), &[Balanced, Light]),
        (Graphics(24 * GIB), &[Strong, Balanced, Light]),
        (Unified(24 * GIB), &[Balanced, Light]),
    ] {
        let models = [LIGHT, "other:1b", BALANCED, STRONG];
        let host = Host::listing(&models, memory);
        let suggested = host.suggested();
        let shown: Vec<_> = suggested.iter().map(|it| it.0).collect();
        assert_eq!(shown, tiers, "{memory:?}");
        let best: Vec<_> = suggested.iter().map(|it| it.1).collect();
        assert_eq!(best.iter().position(|best| *best), Some(0), "{memory:?}");
        assert_eq!(best.iter().filter(|best| **best).count(), 1, "{memory:?}");
        for (tier, model) in [(Light, LIGHT), (Balanced, BALANCED), (Strong, STRONG)] {
            let fits = tiers.contains(&tier);
            let mut host = Host::listing(&models, memory);
            let save = SettingsOp::SetLocalServer(Some(server(model, false)));
            let sent = if fits { vec![save] } else { vec![] };
            assert_eq!(host.pick(model), sent, "{memory:?} {tier:?}");
            let rows = host.section().rows;
            let row = rows.iter().find(|row| row.model == id(model));
            assert_eq!(row.is_none(), fits, "{memory:?} {tier:?}");
            if let Some(row) = row {
                assert_eq!(
                    (row.blocked, &row.notes[..]),
                    (true, &[Text::LocalTooBig][..])
                );
            }
        }
        let rows = host.section().rows;
        let other = rows.iter().find(|row| row.model == id("other:1b"));
        assert!(other.is_some_and(|row| !row.blocked && row.notes.is_empty()));
    }
}

/// Memory that couldn't be read suggests the lightest alone, but doesn't call another too big.
#[test]
fn unread_memory_suggests_the_lightest_and_rules_nothing_out() {
    let mut host = Host::listing(&[BALANCED], Unknown);
    assert_eq!(host.suggested(), [(Light, true, None)]);
    assert!(host.section().memory_unknown());
    let notes: Vec<_> = host.section().suggested[0].notes().collect();
    assert_eq!(notes, [Text::LocalLightUsed, Text::LocalNotListed]);
    assert_eq!(host.rows(), [(BALANCED.into(), false)]);
    assert_eq!(host.pick(BALANCED).len(), 1);
    assert!(
        !Host::listing(&[BALANCED], Graphics(0))
            .section()
            .memory_unknown()
    );
}

/// A saved model the memory no longer holds stays in use and says so. Once another is in use it
/// can't be picked again.
#[test]
fn a_saved_model_that_is_too_big_stays_until_another_is_picked() {
    let mut host = Host::listing(&[STRONG, LIGHT], Graphics(8 * GIB));
    let ready = LocalServerState::Ready { pictures: false };
    host.told(server(STRONG, false), ready.clone());
    let row = |host: &Host| {
        let row = host.section().rows.remove(0);
        (row.model, row.chosen, row.blocked, row.notes)
    };
    let kept = vec![Text::LocalTooBigSaved];
    assert_eq!(row(&host), (id(STRONG), true, false, kept));
    assert_eq!(host.status(), Some(says(Text::LocalReady)));
    host.list_again(&[LIGHT], Graphics(8 * GIB));
    let kept = vec![Text::LocalTooBigSaved, Text::LocalNotListed];
    assert_eq!(row(&host), (id(STRONG), true, false, kept));
    host.list_again(&[STRONG, LIGHT], Graphics(8 * GIB));
    assert_eq!(host.pick(LIGHT).len(), 1);
    host.answered();
    host.told(server(LIGHT, false), ready);
    let barred = vec![Text::LocalTooBig];
    assert_eq!(row(&host), (id(STRONG), false, true, barred));
    assert_eq!(host.pick(STRONG), []);
}

/// A server can list one model under two names. The suggestion keeps the same one whichever is in
/// use and in whatever order they come, and takes a saved one that isn't listed only when it's alone.
#[test]
fn a_pick_moves_no_suggestion() {
    let file = "gemma-4-12b-it-Q4_K_M.gguf";
    let mut host = Host::listing(&[BALANCED, file], Graphics(11 * GIB));
    for (chosen, order) in [(BALANCED, [BALANCED, file]), (file, [file, BALANCED])] {
        host.told(server(chosen, false), LocalServerState::Checking);
        for order in [[BALANCED, file], order] {
            host.list_again(&order, Graphics(11 * GIB));
            let row = Some((file.to_owned(), chosen == file));
            assert_eq!(host.suggested()[0], (Balanced, true, row), "{chosen}");
            assert_eq!(host.rows(), [(BALANCED.into(), chosen == BALANCED)]);
        }
    }
    host.list_again(&[BALANCED], Graphics(11 * GIB));
    let listed = Some((BALANCED.to_owned(), false));
    assert_eq!(host.suggested()[0], (Balanced, true, listed));
    host.list_again(&[], Graphics(11 * GIB));
    let alone = Some((file.to_owned(), true));
    assert_eq!(host.suggested()[0], (Balanced, true, alone));
    let notes: Vec<_> = host.section().suggested[0].notes().collect();
    assert_eq!(
        notes,
        [
            Text::LocalBalancedUsed,
            Text::LocalUntriedCard,
            Text::LocalNotListed
        ]
    );
}

/// A listed model keeps its place even when it can't be picked: a saved one that isn't listed takes
/// no suggestion from it, and leaves nothing to fill when another is picked. Of two that are listed,
/// the one that runs here is suggested.
#[test]
fn a_pick_moves_no_model_that_runs_elsewhere() {
    let mut host = Host::new();
    let ready = LocalServerState::Ready { pictures: false };
    host.told(server("gemma-4-12b-it-Q4_K_M.gguf", false), ready.clone());
    let mut far = list(&[BALANCED, LIGHT]);
    far.memory = Graphics(11 * GIB);
    (far.rows[0].tier, far.rows[0].remote) = (Some(Balanced), true);
    far.rows[1].tier = Some(Light);
    host.reads(far.clone());
    let remote = Some((BALANCED.to_owned(), false));
    let light = |chosen| (Light, false, Some((LIGHT.to_owned(), chosen)));
    assert_eq!(
        host.suggested(),
        [(Balanced, true, remote.clone()), light(false)]
    );
    let kept = [("gemma-4-12b-it-Q4_K_M.gguf".to_owned(), true)];
    assert_eq!(host.rows(), kept);
    assert_eq!(host.pick(LIGHT).len(), 1);
    host.answered();
    host.told(server(LIGHT, false), ready);
    assert_eq!(host.suggested(), [(Balanced, true, remote), light(true)]);
    assert_eq!(host.rows(), []);

    let here = "unsloth/gemma-4-12b-it-GGUF:Q4_K_M";
    far.rows.push(LocalModelRow {
        tier: Some(Balanced),
        ..listed(here)
    });
    host.reads(far);
    let here = (Balanced, true, Some((here.to_owned(), false)));
    assert_eq!(host.suggested()[0], here, "one that can be picked");
}

/// A suggestion says when its model never ran on a computer like this one.
#[test]
fn a_suggestion_says_what_was_never_tried() {
    for (memory, untried) in [
        (Graphics(24 * GIB), [None; 3]),
        (
            Graphics(16 * GIB),
            [
                Some(Text::LocalUntriedCard),
                Some(Text::LocalUntriedCard),
                None,
            ],
        ),
        (Unified(64 * GIB), [Some(Text::LocalUntriedMac); 3]),
    ] {
        let host = Host::listing(&[LIGHT, BALANCED, STRONG], memory);
        let said: Vec<Vec<_>> = host
            .section()
            .suggested
            .iter()
            .map(|it| it.notes().collect())
            .collect();
        let used = [
            Text::LocalStrongUsed,
            Text::LocalBalancedUsed,
            Text::LocalLightUsed,
        ];
        let expected: Vec<Vec<_>> = used
            .into_iter()
            .zip(untried)
            .map(|(used, untried)| [Some(used), untried].into_iter().flatten().collect())
            .collect();
        assert_eq!(said, expected, "{memory:?}");
    }
}
