use std::time::Instant;

use kumochi_protocol::message::{
    AccountView, ChoiceRead, ChoiceRev,
    ConnectionKind::{self, AnthropicKey, ChatGpt, ClaudeCode},
    ControlToBrain, ControlToShell, Effort, Incarnation, ModelChoice, ModelInfo, ModelName,
    ModelSlug, PlanState, SavedChoice, ThreadId,
};

use super::{
    AssistantName, DockPosition, ErrorKey, MaxFrameRate, Settings, SettingsOp, SettingsView,
    Update, UserError,
};
use crate::attach::Recipient;
use crate::connections::Connections;
use crate::link::LinkEvent;
use crate::runs::{Runs, ScreenNotice, ScreenTarget};
use crate::strings::Strings;

fn info(slug: &str) -> ModelInfo {
    ModelInfo {
        slug: ModelSlug::new(slug).expect("slug"),
        display_name: ModelName::new(slug).expect("name"),
        supported_efforts: None,
    }
}

fn choice(slug: &str, effort: Effort, connection: ConnectionKind) -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new(slug).expect("slug"),
        effort,
        connection,
    }
}

fn saved(default_model: ModelChoice) -> SettingsView {
    SettingsView {
        assistant_name: AssistantName::new("Kumo").expect("valid"),
        user_name: None,
        onboarded: true,
        onboarding_from: kumochi_protocol::message::OnboardingStep::Welcome,
        main_thread: ThreadId(1),
        max_frame_rate: MaxFrameRate::AUTOMATIC,
        default_model: Some(default_model),
        dock_position: DockPosition::TopCenter,
        show_in_taskbar: false,
        talk_back: false,
        stt_unload: kumochi_protocol::message::SttUnload::Kept,
        hold_to_talk: kumochi_protocol::message::DEFAULT_HOLD_TO_TALK,
        screen_holds: kumochi_protocol::message::DEFAULT_SCREEN_HOLDS,
        show_screen: kumochi_protocol::message::DEFAULT_SHOW_SCREEN,
        shortcut: kumochi_protocol::message::ShortcutView::Default,
        appearance: kumochi_protocol::message::AppearanceSettings::default(),
        microphone: None,
        warn_on_working_quit: true,
        help_instructions: None,
        spoken_language: kumochi_protocol::message::SpokenLanguage::English,
    }
}

/// Every connection's catalog is offered and an empty one takes it off offer; a pick keeps its
/// connection's effort, starts another at Low, and a refused one returns to the saved default.
#[test]
fn the_picker_offers_served_catalogs_and_a_refusal_returns_the_saved_default() {
    let luna = choice("m-0", Effort::High, ConnectionKind::ChatGpt);
    let mut state = Settings::default();
    state.set_view(saved(luna.clone()), Update::Unsolicited);
    state.set_models(ConnectionKind::ChatGpt, vec![info("m-0"), info("m-1")]);
    state.set_models(ConnectionKind::AnthropicKey, vec![info("k-0")]);
    state.set_models(ConnectionKind::ClaudeCode, vec![info("c-0")]);
    let offered: Vec<_> = state
        .model_choices()
        .map(|(connection, model)| (connection, model.slug.as_str().to_owned()))
        .collect();
    assert_eq!(
        offered,
        [
            (ConnectionKind::ChatGpt, "m-0".to_owned()),
            (ConnectionKind::ChatGpt, "m-1".to_owned()),
            (ConnectionKind::AnthropicKey, "k-0".to_owned()),
            (ConnectionKind::ClaudeCode, "c-0".to_owned()),
        ]
    );
    state.set_models(ConnectionKind::AnthropicKey, Vec::new());
    assert!(
        state
            .model_choices()
            .all(|(connection, _)| connection != ConnectionKind::AnthropicKey),
        "an empty report takes the key's catalog off offer"
    );

    let model = |slug: &str| ModelSlug::new(slug).expect("slug");
    assert!(
        !state.send_default_model(ConnectionKind::ChatGpt, model("m-0"), |_| {
            panic!("the saved default isn't sent again")
        })
    );
    let mut sent = Vec::new();
    assert!(
        state.send_default_model(ConnectionKind::ChatGpt, model("m-1"), |op| {
            sent.push(op);
            true
        })
    );
    let sol = choice("m-1", Effort::High, ConnectionKind::ChatGpt);
    assert_eq!(sent, [SettingsOp::SetDefaultModel(sol.clone())]);
    assert_eq!(state.default_model_choice(), Some(&sol));
    assert!(state.model_saving());

    state.error(UserError::from(ErrorKey::SettingsRefused));
    state.set_view(saved(luna.clone()), Update::Answer);
    assert_eq!(state.default_model_choice(), Some(&luna));
    assert!(!state.model_saving());

    let mut sent = Vec::new();
    assert!(
        state.send_default_model(ConnectionKind::ClaudeCode, model("c-0"), |op| {
            sent.push(op);
            true
        })
    );
    assert_eq!(
        sent,
        [SettingsOp::SetDefaultModel(choice(
            "c-0",
            Effort::Low,
            ConnectionKind::ClaudeCode
        ))]
    );

    state.set_models(ConnectionKind::ChatGpt, Vec::new());
    assert_eq!(
        state
            .model_choices()
            .map(|(connection, _)| connection)
            .collect::<Vec<_>>(),
        [ConnectionKind::ClaudeCode]
    );
    let answer = choice("c-0", Effort::Low, ConnectionKind::ClaudeCode);
    state.set_view(saved(answer.clone()), Update::Answer);
    assert_eq!(state.default_model_choice(), Some(&answer));
    assert!(!state.model_saving());
}

#[test]
fn quick_picks_keep_their_connection_until_refusal_or_disconnect() {
    let strings = Strings::english();
    let selected = |state: &Settings| {
        let (rows, checked) = state.default_model_options(&strings);
        checked.map(|index| (rows[index].0, rows[index].1.clone()))
    };
    let mut state = Settings::default();
    let gpt = choice("shared", Effort::Low, ChatGpt);
    let claude = choice("shared", Effort::Low, ClaudeCode);
    let key = choice("key", Effort::Low, AnthropicKey);
    state.set_view(saved(gpt.clone()), Update::Unsolicited);
    state.set_models(ChatGpt, vec![info("shared")]);
    state.set_models(ClaudeCode, vec![info("shared")]);
    state.set_models(AnthropicKey, vec![info("key")]);

    for picked in [&claude, &gpt] {
        let mut offered = None;
        assert!(
            state.send_default_model(picked.connection, picked.model.clone(), |op| {
                offered = Some(op);
                true
            })
        );
        assert_eq!(offered, Some(SettingsOp::SetDefaultModel(picked.clone())));
        assert_eq!(
            selected(&state),
            Some((picked.connection, picked.model.clone()))
        );
    }
    state.set_models(ChatGpt, vec![info("another"), info("shared")]);
    state.set_view(saved(claude.clone()), Update::Unsolicited);
    assert_eq!(selected(&state), Some((ChatGpt, gpt.model.clone())));

    let mut refused = None;
    assert!(
        !state.send_default_model(key.connection, key.model.clone(), |op| {
            refused = Some(op);
            false
        })
    );
    assert_eq!(refused, Some(SettingsOp::SetDefaultModel(key)));
    assert_eq!(selected(&state), Some((ChatGpt, gpt.model.clone())));

    state.set_view(saved(claude.clone()), Update::Answer);
    assert_eq!(selected(&state), Some((ChatGpt, gpt.model.clone())));
    assert!(state.model_saving());
    state.error(UserError::from(ErrorKey::SettingsRefused));
    state.set_view(saved(claude.clone()), Update::Answer);
    assert_eq!(selected(&state), Some((ClaudeCode, claude.model.clone())));
    assert!(!state.model_saving());

    assert!(state.send_default_model(ChatGpt, gpt.model.clone(), |_| true));
    state.disconnected();
    assert_eq!(state.default_model_options(&strings), (Vec::new(), None));
    assert!(!state.model_saving());
    assert!(!state.receive(Some(8), 7, saved(gpt.clone()), Update::Answer));
    state.set_models(ClaudeCode, vec![info("shared")]);
    assert!(state.receive(Some(8), 8, saved(claude.clone()), Update::Unsolicited));
    assert_eq!(selected(&state), Some((ClaudeCode, claude.model)));
    assert!(!state.model_saving());

    state.set_models(ChatGpt, vec![info("shared")]);
    assert!(state.send_default_model(ChatGpt, gpt.model.clone(), |_| true));
    assert!(state.receive(Some(8), 8, saved(gpt.clone()), Update::Answer));
    assert_eq!(selected(&state), Some((ChatGpt, gpt.model)));
    assert!(!state.model_saving());
}

#[test]
fn only_a_current_settings_view_supplies_the_picker_generation() {
    let mut state = Settings::default();
    let view = saved(choice("m-0", Effort::Low, ChatGpt));
    assert_eq!(state.view_generation(), None);
    assert!(state.receive(Some(7), 7, view.clone(), Update::Unsolicited));
    assert!(!state.receive(Some(7), 6, view.clone(), Update::Unsolicited));
    assert_eq!(state.view_generation(), Some(7));
    state.disconnected();
    assert_eq!(state.view_generation(), None);
    assert!(!state.receive(Some(8), 7, view.clone(), Update::Answer));
    assert_eq!(state.view_generation(), None);
    assert!(state.receive(Some(8), 8, view, Update::Unsolicited));
    assert_eq!(state.view_generation(), Some(8));
}

/// The name a notice shows is the newest default's, queued before saved, and a thread's own
/// model is any other model or connection; the effort never makes one.
#[test]
fn the_newest_default_gives_the_notice_its_name_and_marks_a_threads_own_model() {
    let saved_default = choice("m-0", Effort::High, ConnectionKind::ChatGpt);
    let mut state = Settings::default();
    assert_eq!(state.default_model_name(), None);
    assert!(!state.own_model(None));
    // With no default known, a stored choice can't be shown to be the default.
    assert!(state.own_model(Some(&saved_default)));

    state.set_view(saved(saved_default.clone()), Update::Unsolicited);
    // No catalog lists the default yet.
    assert_eq!(state.default_model_name(), None);
    state.set_models(
        ConnectionKind::ChatGpt,
        vec![
            ModelInfo {
                slug: ModelSlug::new("m-0").expect("slug"),
                display_name: ModelName::new("Model Zero").expect("name"),
                supported_efforts: None,
            },
            ModelInfo {
                slug: ModelSlug::new("m-1").expect("slug"),
                display_name: ModelName::new("Model One").expect("name"),
                supported_efforts: None,
            },
        ],
    );
    assert_eq!(
        state.default_model_name().map(ModelName::as_str),
        Some("Model Zero")
    );
    for (stored, own) in [
        (None, false),
        (Some(saved_default.clone()), false),
        (
            Some(choice("m-0", Effort::Low, ConnectionKind::ChatGpt)),
            false,
        ),
        (
            Some(choice("m-1", Effort::High, ConnectionKind::ChatGpt)),
            true,
        ),
        (
            Some(choice("m-0", Effort::High, ConnectionKind::ClaudeCode)),
            true,
        ),
    ] {
        assert_eq!(state.own_model(stored.as_ref()), own, "{stored:?}");
    }

    // A pick the brain hasn't answered is already the newest default.
    assert!(state.send_default_model(
        ConnectionKind::ChatGpt,
        ModelSlug::new("m-1").expect("slug"),
        |_| true
    ));
    assert_eq!(
        state.default_model_name().map(ModelName::as_str),
        Some("Model One")
    );
    assert!(state.own_model(Some(&saved_default)));
    assert!(!state.own_model(Some(&choice("m-1", Effort::Low, ConnectionKind::ChatGpt))));
}

fn answered(result: Option<ChoiceRead>) -> Runs {
    let now = Instant::now();
    let mut runs = Runs::default();
    runs.met(Incarnation(1));
    runs.connected(1);
    runs.settings(ThreadId(1));
    assert!(runs.select_thread(Some(ThreadId(9))));
    let Some(ControlToBrain::ReadModel { request, thread }) = runs.model_read(now) else {
        panic!("the task's read");
    };
    if let Some(result) = result {
        let reply = ControlToShell::ThreadModelRead {
            request,
            thread,
            result,
        };
        runs.apply_model(&reply, now);
    }
    runs
}

fn own_task() -> (Runs, Settings) {
    let mut settings = Settings::default();
    settings.set_view(
        saved(choice("m-0", Effort::Low, ChatGpt)),
        Update::Unsolicited,
    );
    settings.set_models(ChatGpt, vec![info("m-0")]);
    settings.set_models(AnthropicKey, vec![info("m-0")]);
    let runs = answered(Some(ChoiceRead::Found {
        choice: SavedChoice::Chosen(choice("m-0", Effort::Low, AnthropicKey)),
        revision: ChoiceRev(1),
    }));
    (runs, settings)
}

#[test]
fn a_listed_own_model_keeps_the_standing_notice_and_a_voice_only_hold() {
    use kumochi_protocol::message::{GestureId, NoticeRevision, ScreenHolds};

    let (mut runs, settings) = own_task();
    runs.set_screen_holds(ScreenHolds::On {
        connection: ChatGpt,
        slug: ModelSlug::new("m-0").unwrap(),
        model: ModelName::new("Default").unwrap(),
        revision: NoticeRevision::FIRST,
    });
    let target = runs.screen_target(&settings);
    assert_eq!(
        runs.begin_screen_hold(GestureId(1), 9, target, Some(NoticeRevision::FIRST)),
        Ok(ControlToBrain::VoiceHoldRecognized {
            gesture: GestureId(1),
            thread: Some(ThreadId(9)),
            selection: 2,
        })
    );
    assert_eq!(runs.screen_notice(target), ScreenNotice::OwnModel);
    assert_eq!(target, ScreenTarget::OwnModel);
}

#[test]
fn the_first_own_ask_needs_its_route_and_a_restored_catalog_needs_a_new_answer() {
    use kumochi_protocol::message::{NoticeRevision, ScreenHolds, ScreenRecipient};

    let (mut runs, mut settings) = own_task();
    let now = Instant::now();
    let ask = |runs: &mut Runs, settings: &Settings| {
        let mut sent = None;
        runs.screen_ask(runs.screen_request_target(settings), now, |message| {
            sent = Some(message);
            true
        });
        sent
    };
    let expected = Some(ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
        connection: AnthropicKey,
        slug: ModelSlug::new("m-0").unwrap(),
    })));
    settings.set_models(AnthropicKey, vec![]);
    assert_eq!(ask(&mut runs, &settings), None);
    settings.set_models(AnthropicKey, vec![info("m-0")]);
    assert_eq!(ask(&mut runs, &settings), expected);

    settings.set_models(AnthropicKey, vec![]);
    runs.observe_screen_target(runs.screen_request_target(&settings));
    settings.set_models(AnthropicKey, vec![info("m-0")]);
    assert_eq!(ask(&mut runs, &settings), None);
    let restored = runs.screen_request_target(&settings);
    let name = ModelName::new("Recipient").unwrap();
    let on = ScreenHolds::On {
        connection: AnthropicKey,
        slug: ModelSlug::new("m-0").unwrap(),
        model: name.clone(),
        revision: NoticeRevision::FIRST,
    };
    runs.screen_answered(1, restored, on.clone(), now);
    assert_eq!(runs.screen_notice(restored), ScreenNotice::NotReady);
    assert_eq!(ask(&mut runs, &settings), expected);
    runs.screen_answered(1, restored, on, now);
    let hold = runs.screen_target(&settings);
    assert_eq!(runs.screen_notice(hold), ScreenNotice::On(&name));
    assert_eq!(ask(&mut runs, &settings), None);
}

/// S1. A committed choice different from the default needs its own catalog row by route and
/// slug. The default at another effort still inherits the standing offer.
#[test]
fn a_screen_target_comes_from_the_committed_answer_by_route_and_slug() {
    let luna = choice("m-0", Effort::High, ChatGpt);
    let mut settings = Settings::default();
    settings.set_view(saved(luna.clone()), Update::Unsolicited);
    settings.set_models(ChatGpt, vec![info("m-0"), info("m-1")]);
    let keyed = ModelInfo {
        display_name: ModelName::new("Key model").unwrap(),
        ..info("m-0")
    };
    settings.set_models(AnthropicKey, vec![keyed.clone()]);
    let name = ModelName::new("m-0").expect("name");
    let other = info("m-1");
    let default = ScreenTarget::Model {
        connection: ChatGpt,
        slug: &luna.model,
        name: Some(&name),
        own: false,
    };
    let found = |choice| {
        Some(ChoiceRead::Found {
            choice,
            revision: ChoiceRev(1),
        })
    };
    let chosen = |slug, route| found(SavedChoice::Chosen(choice(slug, Effort::Low, route)));
    for (answer, target) in [
        (found(SavedChoice::Inherit), default),
        (chosen("m-0", ChatGpt), default),
        (
            chosen("m-1", ChatGpt),
            ScreenTarget::Model {
                connection: ChatGpt,
                slug: &other.slug,
                name: Some(&other.display_name),
                own: true,
            },
        ),
        (
            chosen("m-0", AnthropicKey),
            ScreenTarget::Model {
                connection: AnthropicKey,
                slug: &keyed.slug,
                name: Some(&keyed.display_name),
                own: true,
            },
        ),
        (chosen("m-1", AnthropicKey), ScreenTarget::OwnModel),
        (chosen("gone", ChatGpt), ScreenTarget::OwnModel),
        (found(SavedChoice::Unavailable), ScreenTarget::OwnModel),
        (None, ScreenTarget::Unsettled),
        (Some(ChoiceRead::Missing), ScreenTarget::Unsettled),
        (Some(ChoiceRead::Failed), ScreenTarget::Unsettled),
    ] {
        let runs = answered(answer.clone());
        assert_eq!(runs.screen_request_target(&settings), target, "{answer:?}");
    }
    let mut new = answered(None);
    assert!(new.select_thread(None));
    assert_eq!(
        new.screen_request_target(&settings),
        default,
        "a New chat inherits"
    );
    let inherits = answered(found(SavedChoice::Inherit));
    assert_eq!(
        inherits.screen_request_target(&Settings::default()),
        ScreenTarget::Unsettled,
        "no default yet"
    );
}

/// A default ask reads the saved choice, not the queued pick. Drain the old answer without
/// naming the pick, and don't ask again until its save succeeds or is refused.
#[test]
fn a_correlated_default_waits_for_its_save_before_asking_again() {
    use kumochi_protocol::message::{NoticeRevision, ScreenHolds, ScreenOff, ScreenRecipient};

    let now = Instant::now();
    let a = choice("m-0", Effort::Low, ChatGpt);
    let b = choice("m-1", Effort::Low, ChatGpt);
    let on = |model: &ModelChoice| ScreenHolds::On {
        connection: model.connection,
        slug: model.model.clone(),
        model: ModelName::new(model.model.as_str()).unwrap(),
        revision: NoticeRevision::FIRST,
    };
    let ask = |runs: &mut Runs, target: ScreenTarget<'_>| {
        let mut sent = None;
        runs.screen_ask(target, now, |message| {
            sent = Some(message);
            true
        });
        sent
    };
    let restore = Some(ControlToBrain::ScreenOfferFor(None));
    for (stale, saved_choice) in [
        (ScreenHolds::Off(ScreenOff::ModelCantSee), &b),
        (on(&a), &a),
    ] {
        let mut settings = Settings::default();
        settings.set_view(saved(a.clone()), Update::Unsolicited);
        settings.set_models(ChatGpt, vec![info("m-0"), info("m-1")]);
        let mut runs = Runs::default();
        runs.met(Incarnation(1));
        runs.connected(1);
        runs.settings(ThreadId(1));
        assert!(runs.select_thread(None));
        let own = ScreenTarget::Model {
            connection: ChatGpt,
            slug: &b.model,
            name: None,
            own: true,
        };
        assert_eq!(
            ask(&mut runs, own),
            Some(ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
                connection: ChatGpt,
                slug: b.model.clone(),
            })))
        );
        runs.screen_answered(1, own, on(&b), now);
        let default = runs.screen_request_target(&settings);
        assert_eq!(ask(&mut runs, default), restore);
        assert!(settings.send_model_choice(b.clone(), |_| true));
        let waiting = runs.screen_request_target(&settings);
        runs.screen_answered(1, waiting, stale, now);
        assert_eq!(runs.screen_notice(waiting), ScreenNotice::NotReady);
        assert_eq!(ask(&mut runs, waiting), None, "no ask while saving");
        assert_eq!(waiting, ScreenTarget::Unsettled);
        assert_eq!(runs.screen_ask_due(), None);
        if saved_choice == &a {
            settings.error(UserError::from(ErrorKey::SettingsRefused));
        }
        settings.set_view(saved(saved_choice.clone()), Update::Answer);
        let settled = runs.screen_request_target(&settings);
        assert_eq!(ask(&mut runs, settled), restore);
        runs.screen_answered(1, settled, on(saved_choice), now);
        let name = ModelName::new(saved_choice.model.as_str()).unwrap();
        assert_eq!(runs.screen_notice(settled), ScreenNotice::On(&name));
        assert_eq!(ask(&mut runs, settled), None);
    }
}

/// Once the user presses "Use the default", no picture has a model to go to until the brain says what
/// the chat now holds, so none can go to the model it had: not when the change's answer is late, nor
/// after leaving the chat and coming back. Mutation: name the last answer while a change is out.
#[test]
fn no_picture_goes_while_a_model_change_is_unanswered() {
    let now = Instant::now();
    let mut settings = Settings::default();
    settings.set_view(
        saved(choice("m-0", Effort::Low, ChatGpt)),
        Update::Unsolicited,
    );
    settings.set_models(ChatGpt, vec![info("m-0"), info("m-1")]);
    let both = ["m-0", "m-1"].map(|slug| ModelSlug::new(slug).expect("slug"));
    settings.set_image_models(ChatGpt, Some(both.to_vec()));
    let mut accounts = Connections::default();
    accounts.set_session(Some(1));
    let signed_in = LinkEvent::Account {
        generation: 1,
        view: AccountView::SignedIn {
            email: None,
            plan: PlanState::Enabled,
            recovery: None,
        },
    };
    let _ = accounts.receive(&signed_in, now, |_| true);
    let known = |slug| {
        Recipient::Known(kumochi_protocol::message::ScreenRecipient {
            connection: ChatGpt,
            slug: ModelSlug::new(slug).expect("slug"),
        })
    };
    let nobody = |runs: &Runs| {
        assert_eq!(
            Recipient::of(runs, &settings, &accounts),
            Recipient::Unknown
        );
        assert_eq!(
            runs.screen_request_target(&settings),
            ScreenTarget::Unsettled
        );
        assert_eq!(runs.screen_target(&settings), ScreenTarget::Unsettled);
    };
    for leaves in [false, true] {
        let mut runs = answered(Some(ChoiceRead::Found {
            choice: SavedChoice::Chosen(choice("m-1", Effort::Low, ChatGpt)),
            revision: ChoiceRev(1),
        }));
        assert_eq!(Recipient::of(&runs, &settings, &accounts), known("m-1"));
        runs.set_model(None, now).expect("a write");
        nobody(&runs);
        if leaves {
            assert!(runs.select_thread(None));
            assert!(runs.select_thread(Some(ThreadId(9))));
            nobody(&runs);
        }
        let late = now + crate::runs::MODEL_WRITE_TIME;
        let Some(ControlToBrain::ReadModel { request, thread }) = runs.model_read(late) else {
            panic!("a read after the change");
        };
        nobody(&runs);
        let reply = ControlToShell::ThreadModelRead {
            request,
            thread,
            result: ChoiceRead::Found {
                choice: SavedChoice::Inherit,
                revision: ChoiceRev(2),
            },
        };
        runs.apply_model(&reply, late);
        assert_eq!(Recipient::of(&runs, &settings, &accounts), known("m-0"));
    }
}

/// Who an attached image would go to, by the brain's committed answers alone. Mutations: name the
/// queued default; take an unlisted model as known; ignore the account's change; read an unsaid
/// answer on images as yes, or as no.
#[test]
fn an_attached_images_recipient_is_known_only_from_committed_answers() {
    let known = |slug| {
        Recipient::Known(kumochi_protocol::message::ScreenRecipient {
            connection: ChatGpt,
            slug: ModelSlug::new(slug).expect("slug"),
        })
    };
    let found = |choice| {
        Some(ChoiceRead::Found {
            choice,
            revision: ChoiceRev(1),
        })
    };
    let own = |slug, effort| found(SavedChoice::Chosen(choice(slug, effort, ChatGpt)));
    let mut settings = Settings::default();
    let mut accounts = Connections::default();
    accounts.set_session(Some(1));
    let account = |accounts: &mut Connections, view| {
        let heard = LinkEvent::Account {
            generation: 1,
            view,
        };
        let _ = accounts.receive(&heard, Instant::now(), |_| true);
    };
    let signed_in = AccountView::SignedIn {
        email: None,
        plan: PlanState::Enabled,
        recovery: None,
    };
    account(&mut accounts, signed_in.clone());
    let inherits = answered(found(SavedChoice::Inherit));
    assert_eq!(
        Recipient::of(&inherits, &settings, &accounts),
        Recipient::Unknown
    );
    settings.set_view(
        saved(choice("m-0", Effort::Low, ChatGpt)),
        Update::Unsolicited,
    );
    assert_eq!(
        Recipient::of(&inherits, &settings, &accounts),
        Recipient::Unknown,
        "no catalog lists it yet"
    );
    settings.set_models(ChatGpt, vec![info("m-0"), info("m-1")]);
    account(&mut accounts, AccountView::SigningIn);
    assert_eq!(
        Recipient::of(&inherits, &settings, &accounts),
        Recipient::Unknown,
        "the list may be the account before's"
    );
    account(&mut accounts, signed_in);
    assert_eq!(
        Recipient::of(&inherits, &settings, &accounts),
        Recipient::Unknown,
        "the brain hasn't said which take an image"
    );
    settings.set_image_models(ChatGpt, Some(vec![ModelSlug::new("m-1").expect("slug")]));
    assert_eq!(
        Recipient::of(&inherits, &settings, &accounts),
        Recipient::TextOnly
    );
    let both = ["m-0", "m-1"].map(|slug| ModelSlug::new(slug).expect("slug"));
    settings.set_image_models(ChatGpt, Some(both.to_vec()));
    for (answer, to) in [
        (found(SavedChoice::Inherit), known("m-0")),
        (own("m-1", Effort::Low), known("m-1")),
        (own("m-1", Effort::High), known("m-1")),
        (own("gone", Effort::Low), Recipient::Withdrawn),
        (found(SavedChoice::Unavailable), Recipient::Missing),
        (Some(ChoiceRead::Missing), Recipient::Missing),
        (Some(ChoiceRead::Failed), Recipient::Unknown),
        (None, Recipient::Unknown),
    ] {
        let runs = answered(answer.clone());
        assert_eq!(Recipient::of(&runs, &settings, &accounts), to, "{answer:?}");
    }

    // A default write leaves chats that follow it unknown, and one on its own model as it was.
    let louder = choice("m-0", Effort::High, ChatGpt);
    assert!(settings.send_model_choice(louder.clone(), |_| true));
    assert_eq!(
        Recipient::of(&inherits, &settings, &accounts),
        Recipient::Unknown
    );
    let chosen = answered(own("m-1", Effort::Low));
    assert_eq!(Recipient::of(&chosen, &settings, &accounts), known("m-1"));
    settings.set_view(saved(louder), Update::Answer);
    assert_eq!(Recipient::of(&inherits, &settings, &accounts), known("m-0"));
    let none = SettingsView {
        default_model: None,
        ..saved(choice("m-0", Effort::Low, ChatGpt))
    };
    settings.set_view(none, Update::Unsolicited);
    assert_eq!(
        Recipient::of(&inherits, &settings, &accounts),
        Recipient::Missing
    );
}

#[test]
fn the_standing_default_still_tracks_a_queued_pick_without_an_ask() {
    let mut settings = Settings::default();
    settings.set_view(
        saved(choice("m-0", Effort::Low, ChatGpt)),
        Update::Unsolicited,
    );
    let queued = choice("m-1", Effort::Low, ChatGpt);
    assert!(settings.send_model_choice(queued.clone(), |_| true));
    let mut runs = Runs::default();
    assert!(runs.select_thread(None));
    assert_eq!(
        runs.screen_target(&settings),
        ScreenTarget::Model {
            connection: ChatGpt,
            slug: &queued.model,
            name: None,
            own: false,
        }
    );
}

/// Which models take an image is unknown until a connection's catalog says, then each model's
/// answer; `None` makes them unknown again, and so do a catalog that doesn't say and a disconnect.
/// Mutations: read a missing list as "no", keep a list past `None`, a new catalog or a disconnect.
#[test]
fn image_models_are_unknown_until_the_brain_says_and_again_once_it_cant() {
    let mut state = Settings::default();
    let a = choice("a", Effort::Low, ChatGpt);
    let b = choice("b", Effort::Low, ChatGpt);
    let other = choice("a", Effort::Low, AnthropicKey);
    assert_eq!(state.takes_images(&a), None);
    state.set_image_models(ChatGpt, Some(vec![ModelSlug::new("a").expect("slug")]));
    state.set_image_models(AnthropicKey, Some(Vec::new()));
    assert_eq!(
        [&a, &b, &other].map(|choice| state.takes_images(choice)),
        [Some(true), Some(false), Some(false)]
    );
    assert_eq!(
        state.takes_images(&choice("a", Effort::Low, ClaudeCode)),
        None
    );
    state.set_image_models(ChatGpt, None);
    assert_eq!(state.takes_images(&a), None);
    assert_eq!(state.takes_images(&other), Some(false));
    state.set_models(AnthropicKey, vec![info("a")]);
    assert_eq!(state.takes_images(&other), None);
    state.set_image_models(AnthropicKey, Some(Vec::new()));
    state.disconnected();
    assert_eq!(state.takes_images(&other), None);
}
