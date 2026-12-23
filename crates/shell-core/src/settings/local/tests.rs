use std::cell::RefCell;

use kumochi_protocol::local_tier::Memory;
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
        self.settings.press_local(press, |op| {
            sent.borrow_mut().push(op);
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

    /// The saved yes to screenshots, and whether one can be given.
    fn pictures(&self) -> (bool, bool) {
        let section = self.section();
        let saved = section.saved.expect("saved");
        (saved.pictures, !section.text_only)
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
    host.answered();
    let ready = LocalServerState::Ready { pictures: false };
    host.told(server("gemma4:12b", false), LocalServerState::Checking);
    assert_eq!(host.status(), Some(says(Text::LocalChecking)));
    host.told(server("gemma4:12b", false), ready);
    let section = host.section();
    assert_eq!(section.status, Some(says(Text::LocalReady)));
    assert_eq!(section.saved, Some(server("gemma4:12b", false)));
    assert!(!section.text_only);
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

/// The yes to screenshots is its own save, belongs to one model, and isn't offered where the list
/// says the model reads text alone.
#[test]
fn screenshots_are_a_separate_yes_that_another_model_does_not_inherit() {
    let mut host = Host::new();
    let ready = |pictures| LocalServerState::Ready { pictures };
    host.told(server("eyes", false), ready(false));
    host.press(LocalPress::Shown);
    host.answered();
    (host.settings).set_local_models(address(AT), Ok(list(&["eyes", "words"])));
    let yes = |model| LocalPress::Pictures(server(model, true));
    let save = SettingsOp::SetLocalServer(Some(server("eyes", true)));
    assert_eq!(host.press(yes("words")), [], "not the model saved");
    assert_eq!(host.press(yes("eyes")), [save]);
    host.answered();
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
    let no = SettingsOp::SetLocalServer(Some(server("words", false)));
    let off = LocalPress::Pictures(server("words", false));
    assert_eq!(host.press(off), [no], "a no is never refused");
    host.settings.disconnected();
    host.settings
        .receive(Some(2), 2, view("Kumo", None), Update::Unsolicited);
    host.told(server("words", true), ready(false));
    assert_eq!(host.pictures(), (true, false), "its check found text alone");
    host.told(server("words", false), ready(false));
    assert_eq!(host.pictures(), (false, true), "nothing says so yet");
}

/// A saved name can since have been given to a model on Ollama's servers, which no turn is sent to.
#[test]
fn a_saved_model_that_runs_elsewhere_is_not_ready() {
    let mut host = Host::new();
    let ready = LocalServerState::Ready { pictures: false };
    host.told(server("far:cloud", false), ready);
    assert_eq!(host.status(), Some(says(Text::LocalReady)));
    host.press(LocalPress::Shown);
    host.answered();
    (host.settings).set_local_models(address(AT), Ok(list(&["far:cloud"])));
    assert_eq!(host.status(), Some(says(Text::LocalRemote)));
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
        server("eyes", false),
        LocalServerState::Ready { pictures: false },
    );
    for key in [ErrorKey::LocalOff, ErrorKey::SettingsRefused] {
        host.press(LocalPress::Pictures(server("eyes", true)));
        let refused = UserError::from(key);
        host.settings.error(refused.clone());
        host.answered();
        assert_eq!(host.status(), Some(LocalStatus::Error(refused)));
        assert!(!host.section().busy, "nothing more is told");
    }
    assert_eq!(host.pictures(), (false, true));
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
