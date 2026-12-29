use kumochi_protocol::message::{ErrorKey, MaxFrameRate, ThreadId};
use kumochi_protocol::voice::VoicePart::SpeechInput;

use crate::strings::Text;

use super::{
    AssistantName, Completion, Error, Field, NameError, Settings, SettingsOp, SettingsView, Update,
    UserName,
};

pub(super) fn view(assistant: &str, user: Option<&str>) -> SettingsView {
    SettingsView {
        assistant_name: AssistantName::new(assistant).expect("valid assistant name"),
        user_name: user.map(|name| UserName::new(name).expect("valid user name")),
        onboarded: true,
        onboarding_from: kumochi_protocol::message::OnboardingStep::Welcome,
        main_thread: ThreadId(1),
        max_frame_rate: kumochi_protocol::message::MaxFrameRate::AUTOMATIC,
        default_model: None,
        dock_position: kumochi_protocol::message::DockPosition::TopCenter,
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

fn connected() -> Settings {
    let mut settings = Settings::default();
    assert_eq!(
        settings.set_view(view("Kumo", Some("Oscar")), Update::Unsolicited),
        None
    );
    settings
}

#[test]
fn a_kumo_style_pick_stays_confirmed_on_refusal_and_can_be_retried() {
    use super::AppearanceChange;
    use kumochi_protocol::message::KumoStyle;

    let mut state = connected();
    let mut saved = state.view().unwrap().clone();
    let pick = AppearanceChange::KumoStyle(KumoStyle::Cotton);
    let send = |op| op == SettingsOp::SetKumoStyle(KumoStyle::Cotton);
    assert!(state.send_appearance(pick, send));
    assert_eq!(
        state.appearance_saving(),
        super::AppearanceFields {
            kumo_style: true,
            ..Default::default()
        }
    );
    assert_eq!(
        state.view().unwrap().appearance.kumo_style,
        KumoStyle::Current
    );
    assert!(!state.send_appearance(pick, |_| panic!("duplicate send")));

    state.error(ErrorKey::SettingsRefused.into());
    state.set_view(saved.clone(), Update::Answer);
    assert_eq!(
        state.appearance_saving(),
        super::AppearanceFields::default()
    );
    assert_eq!(
        state.appearance_not_saved(),
        super::AppearanceFields {
            kumo_style: true,
            ..Default::default()
        }
    );
    assert_eq!(
        state.view().unwrap().appearance.kumo_style,
        KumoStyle::Current
    );

    assert!(state.send_appearance(pick, send));
    saved.appearance.kumo_style = KumoStyle::Cotton;
    state.set_view(saved, Update::Answer);
    assert_eq!(
        state.appearance_not_saved(),
        super::AppearanceFields::default()
    );
    assert_eq!(
        state.view().unwrap().appearance.kumo_style,
        KumoStyle::Cotton
    );
}

#[test]
fn only_the_shortcut_slots_paired_answer_can_activate_its_write() {
    use crate::input::shortcut::binding::{Action, Listener, Target};
    use kumochi_protocol::message::{ShortcutChord, ShortcutView};

    let chord = ShortcutChord::new(1, Some(6)).unwrap();
    let mut before = view("Kumo", None);
    before.shortcut = ShortcutView::Custom(chord);
    let mut after = before.clone();
    after.shortcut = ShortcutView::Default;
    let mut settings = Settings::default();
    assert!(settings.receive(Some(5), 5, before.clone(), Update::Unsolicited));
    assert_eq!(
        settings.send_taskbar(super::TaskbarChoice::Shown, |_| true),
        Ok(true)
    );
    settings.shortcut.act(1, Action::Restore);
    let serial = settings.shortcut.route().serial;
    settings.check_shortcut(serial, Listener::Ready, |pair, setting| {
        assert_eq!((pair, setting), (5, SettingsOp::SetShortcut(None)));
        true
    });
    assert!(settings.receive(Some(5), 5, after.clone(), Update::Unsolicited));
    assert!(settings.receive(Some(5), 5, before, Update::Answer));
    assert!(!settings.receive(Some(5), 4, after.clone(), Update::Answer));
    assert_eq!(settings.shortcut.route().target, Target::Off);
    assert!(settings.receive(Some(5), 5, after, Update::Answer));
    assert_eq!(settings.shortcut.route().target, Target::Default);
}

#[test]
fn help_saves_its_draft_once_bounded_and_completes_on_its_answer() {
    use kumochi_protocol::message::{HelpInstructions, MAX_HELP_CHARS};

    let mut state = connected();
    let strings = crate::strings::Strings::english();
    let mut ops = Vec::new();
    state.change_help("  Answer in Spanish.  ");
    assert!(state.help_editing());
    assert!(state.save_help(|op| {
        ops.push(op);
        true
    }));
    assert_eq!(
        ops,
        [SettingsOp::SetHelpInstructions(Some(
            HelpInstructions::new("Answer in Spanish.").expect("valid")
        ))]
    );
    assert!(state.help_saving());
    assert!(
        !state.save_help(|op| {
            ops.push(op);
            true
        }),
        "one save at a time"
    );

    // A view arriving before the answer keeps the draft; the answer takes the saved text.
    state.set_view(state.view().unwrap().clone(), Update::Unsolicited);
    assert_eq!(
        state.help_value(),
        "  Answer in Spanish.  ",
        "the draft stays"
    );
    let mut saved = state.view().unwrap().clone();
    saved.help_instructions = Some(HelpInstructions::new("Answer in Spanish.").expect("valid"));
    state.set_view(saved.clone(), Update::Answer);
    assert!(!state.help_saving());
    assert_eq!(state.help_value(), "Answer in Spanish.");

    // An empty draft clears the instructions, and a draft over the bound sends nothing.
    state.change_help("   ");
    assert!(state.save_help(|op| {
        ops.push(op);
        true
    }));
    assert_eq!(ops.last(), Some(&SettingsOp::SetHelpInstructions(None)));
    let mut cleared = saved.clone();
    cleared.help_instructions = None;
    state.set_view(cleared, Update::Answer);
    assert_eq!(state.help_value(), "");
    // Nothing saved and nothing typed sends nothing.
    assert!(!state.save_help(|_| panic!("nothing to save")));
    state.set_view(saved, Update::Unsolicited);

    // A draft of only a forbidden control is refused, never read as an empty box that clears.
    state.change_help("\u{c}");
    assert!(!state.save_help(|_| panic!("nothing to send")));
    assert_eq!(state.help_value(), "\u{c}", "the draft stays");
    assert_eq!(
        state.help_status(&strings).1.as_deref(),
        Some("Use plain text, without control characters.")
    );
    state.cancel_help();

    state.change_help(&"é".repeat(MAX_HELP_CHARS + 1));
    assert!(!state.save_help(|op| {
        ops.push(op);
        true
    }));
    assert_eq!(
        state.help_status(&strings).1.as_deref(),
        Some("Use 2000 characters or fewer.")
    );
    state.cancel_help();
    assert_eq!(state.help_value(), "Answer in Spanish.");
    assert!(!state.help_editing());
}

#[test]
fn a_refused_help_save_keeps_the_draft_for_a_retry_and_esc_restores_it() {
    use kumochi_protocol::message::HelpInstructions;

    let mut state = connected();
    let mut saved = state.view().unwrap().clone();
    saved.help_instructions = Some(HelpInstructions::new("Answer in Spanish.").expect("valid"));
    state.set_view(saved.clone(), Update::Unsolicited);

    state.change_help("Hola");
    let mut ops = Vec::new();
    assert!(state.save_help(|op| {
        ops.push(op);
        true
    }));
    state.error(ErrorKey::SettingsRefused.into());
    state.set_view(saved.clone(), Update::Answer);
    assert!(!state.help_saving());
    assert_eq!(state.help_value(), "Hola", "a refused draft stays to retry");
    assert!(
        state.save_help(|op| {
            ops.push(op);
            true
        }),
        "the same draft is sent again"
    );
    assert_eq!(
        ops,
        [
            SettingsOp::SetHelpInstructions(Some(HelpInstructions::new("Hola").expect("valid"))),
            SettingsOp::SetHelpInstructions(Some(HelpInstructions::new("Hola").expect("valid"))),
        ]
    );
    state.error(ErrorKey::SettingsRefused.into());
    state.set_view(saved, Update::Answer);
    assert_eq!(state.help_value(), "Hola");
    state.cancel_help();
    assert_eq!(
        state.help_value(),
        "Answer in Spanish.",
        "Esc restores the saved text"
    );
    assert!(!state.help_editing());
}

#[test]
fn appearance_saves_follow_their_own_pending_field_and_an_unsolicited_view_is_not_an_answer() {
    use super::AppearanceChange::{Backdrop as ChangeBackdrop, Look as ChangeLook};
    use kumochi_protocol::message::{Backdrop, Look, UserError};

    let mut state = connected();
    let saved = state.view().unwrap().clone();
    let mut ops = Vec::new();
    let mut send = |op| {
        ops.push(op);
        true
    };
    assert!(state.send_appearance(ChangeLook(Look::Day), &mut send));
    assert!(state.send_appearance(ChangeBackdrop(Backdrop::Solid), &mut send));
    assert!(!state.send_appearance(ChangeLook(Look::Day), &mut send));
    assert!(state.send_appearance(ChangeLook(Look::MatchSystem), &mut send));
    assert_eq!(
        ops,
        [
            SettingsOp::SetLook(Look::Day),
            SettingsOp::SetBackdrop(Backdrop::Solid),
            SettingsOp::SetLook(Look::MatchSystem),
        ]
    );
    state.set_view(saved.clone(), Update::SpokenRepliesDefaulted);
    state.error(UserError::new(ErrorKey::SettingsRefused, vec![], vec![]).unwrap());
    state.set_view(saved.clone(), Update::Answer);
    assert_eq!(
        state.appearance_not_saved(),
        super::AppearanceFields {
            look: true,
            ..Default::default()
        }
    );
    let mut after_backdrop = saved;
    after_backdrop.appearance.backdrop = Backdrop::Solid;
    state.set_view(after_backdrop.clone(), Update::Answer);
    assert_eq!(
        state.appearance_not_saved(),
        super::AppearanceFields {
            look: true,
            ..Default::default()
        }
    );
    state.set_view(after_backdrop, Update::Answer);
    assert_eq!(state.view().unwrap().appearance.backdrop, Backdrop::Solid);
    assert_eq!(
        state.appearance_not_saved(),
        super::AppearanceFields::default()
    );
}

#[test]
fn an_appearance_send_refusal_is_visible_and_keeps_the_confirmed_value() {
    use super::AppearanceChange;
    use kumochi_protocol::message::Look;

    let mut state = connected();
    assert!(!state.send_appearance(AppearanceChange::Look(Look::Day), |_| false));
    assert_eq!(
        state.appearance_not_saved(),
        super::AppearanceFields {
            look: true,
            ..Default::default()
        }
    );
    assert_eq!(state.view().unwrap().appearance.look, Look::MatchSystem);
    assert!(state.send_appearance(AppearanceChange::Look(Look::Day), |_| true));
    assert_eq!(
        state.appearance_not_saved(),
        super::AppearanceFields::default()
    );
    let rate = AppearanceChange::KumoRate(kumochi_protocol::message::KumoRate::Uncapped);
    assert!(!state.send_appearance(rate, |_| false));
    assert_eq!(
        state.appearance_not_saved(),
        super::AppearanceFields {
            kumo_rate: true,
            ..Default::default()
        },
        "only the rate's own choice says it wasn't saved"
    );
    let width = AppearanceChange::DockWidth(kumochi_protocol::message::DockWidth::Large);
    let mut sent = Vec::new();
    assert!(state.send_appearance(width, |op| {
        sent.push(op);
        true
    }));
    assert_eq!(
        sent,
        [SettingsOp::SetDockWidth(
            kumochi_protocol::message::DockWidth::Large
        )]
    );
    assert_eq!(
        state.appearance_saving(),
        super::AppearanceFields {
            look: true,
            dock_width: true,
            ..Default::default()
        }
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "all save paths share one FIFO and one disconnect, so the table and replay assertions belong together"
)]
fn controller_saves_keep_their_wire_operations_and_only_the_dock_move_replays_after_drop() {
    use super::{AfterSave, Save, SaveOutcome, TaskbarChoice};
    use crate::link::{LinkHandle, Session};
    use kumochi_protocol::message::{
        ConnectionKind, ControlToBrain, DockPosition, Effort, Incarnation, ModelChoice, ModelSlug,
        PartState, SttUnload,
    };

    let mut link = LinkHandle::detached();
    let controls = link.record_controls();
    let first = Session::detached(7, Incarnation(1));
    let second = Session::detached(8, Incarnation(1));
    let initial = view("Kumo", Some("Oscar"));
    let mut state = Settings::default();
    assert!(state.receive_and_replay_dock(
        Some((&link, &first)),
        7,
        initial.clone(),
        Update::Unsolicited
    ));
    assert!(state.receive_voice(
        Some(7),
        7,
        kumochi_protocol::message::VoiceView {
            speech_input: PartState::Unloaded,
            spoken_replies: PartState::Ready,
            multilingual: None,
            gpu: None,
        }
    ));
    let reload = state
        .voice_setup_intent(SpeechInput)
        .expect("speech can load");
    state.change(Field::User, "Alex");
    let model = ModelChoice {
        connection: ConnectionKind::ChatGpt,
        model: ModelSlug::new("fixture").unwrap(),
        effort: Effort::Low,
    };
    let assistant = AssistantName::new("Cloud").unwrap();
    let rate = MaxFrameRate::cap(144).unwrap();
    for (save, op, after) in [
        (
            Save::Name(Field::User),
            SettingsOp::SetUserName(Some(UserName::new("Alex").unwrap())),
            None,
        ),
        (
            Save::RenameAssistant(assistant.clone()),
            SettingsOp::SetAssistantName(assistant),
            None,
        ),
        (
            Save::DefaultModel(model.connection, model.model.clone()),
            SettingsOp::SetDefaultModel(model),
            None,
        ),
        (
            Save::FrameRate(rate),
            SettingsOp::SetMaxFrameRate(rate),
            None,
        ),
        (
            Save::DockPosition(DockPosition::BottomLeft),
            SettingsOp::SetDockPosition(DockPosition::BottomLeft),
            None,
        ),
        (
            Save::Taskbar(TaskbarChoice::Shown),
            SettingsOp::SetTaskbar(true),
            Some(AfterSave::SyncTaskbar),
        ),
        (
            Save::HoldToTalk(false),
            SettingsOp::SetHoldToTalk(false),
            Some(AfterSave::FollowAndCancelVoice),
        ),
        (Save::TalkBack(true), SettingsOp::SetTalkBack(true), None),
        (
            Save::ShowScreen(false),
            SettingsOp::SetShowScreen(false),
            Some(AfterSave::RefreshScreenOffer { clear_marks: true }),
        ),
        (
            Save::SttUnload(SttUnload::After15Min),
            SettingsOp::SetSttUnload(SttUnload::After15Min),
            None,
        ),
        (
            Save::Voice(reload),
            SettingsOp::LoadSpeechInput,
            Some(AfterSave::CancelVoice),
        ),
    ] {
        assert_eq!(
            state.apply_save(save, Some((&link, &first))),
            SaveOutcome {
                result: Ok(true),
                notify: true,
                after
            }
        );
        assert_eq!(controls.try_recv(), Ok(ControlToBrain::Settings(op)));
    }
    assert!(state.field(Field::User).saving);
    assert!(state.field(Field::Assistant).saving);
    assert_eq!(state.max_frame_rate_choice(), Some(rate));
    assert!(state.model_saving() && state.hold_to_talk_pending() && state.talk_back_pending());
    assert!(
        state.show_screen_pending()
            && state.stt_unload_pending()
            && state.voice_setup_pending(SpeechInput)
    );

    state.disconnected();
    assert!(!state.receive_and_replay_dock(
        Some((&link, &second)),
        7,
        initial.clone(),
        Update::Answer
    ));
    assert!(controls.is_empty());
    assert_eq!(state.view(), None);
    assert!(state.receive_and_replay_dock(
        Some((&link, &second)),
        8,
        initial.clone(),
        Update::Unsolicited
    ));
    assert_eq!(
        controls.try_recv(),
        Ok(ControlToBrain::Settings(SettingsOp::SetDockPosition(
            DockPosition::BottomLeft
        )))
    );
    assert!(controls.is_empty(), "only the dock preference can replay");
    assert!(!state.field(Field::User).saving && !state.field(Field::Assistant).saving);
    assert_eq!(
        state.value(Field::User),
        "Alex",
        "the user's draft survives"
    );
    assert_eq!(state.max_frame_rate_choice(), Some(initial.max_frame_rate));
    assert_eq!(state.default_model_choice(), None);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
    assert_eq!(state.hold_to_talk_choice(), Some(true));
    assert_eq!(state.talk_back_choice(), Some(false));
    assert_eq!(state.show_screen_choice(), Some(true));
    assert_eq!(state.stt_unload_choice(), Some(SttUnload::Kept));
    assert_eq!(state.voice_setup_intent(SpeechInput), None);
}

#[expect(
    clippy::too_many_lines,
    reason = "one save's lifecycle: refusal, disconnect, rejection and retry"
)]
#[test]
fn a_failed_privacy_save_still_retires_the_screen_offer_and_marks() {
    use super::{AfterSave, BeforeSave, Save, SaveOutcome};
    use crate::link::{LinkHandle, Session};
    use kumochi_protocol::message::{ControlToBrain, Incarnation, UserError};

    let mut link = LinkHandle::detached();
    let controls = link.record_controls();
    let pair = Session::detached(7, Incarnation(1));
    let mut state = Settings::default();
    assert!(state.receive(Some(7), 7, view("Kumo", Some("Oscar")), Update::Unsolicited));
    let saved = state.view().expect("a view").clone();
    assert!(saved.show_screen);

    // Pressing the choice already saved attempts nothing, so it claims no failure.
    assert_eq!(
        state.apply_save(Save::ShowScreen(true), None).result,
        Ok(false)
    );
    assert_eq!(state.show_screen_send_error(), None);

    // A refused send is an actual failed attempt: the offer and marks still retire, the
    // failure shows, and the saved choice stays.
    let nope = Save::ShowScreen(false);
    assert_eq!(nope.before(), Some(BeforeSave::RevokeScreenOffer));
    assert_eq!(
        state.apply_save(nope, None),
        SaveOutcome {
            result: Ok(false),
            notify: true,
            after: Some(AfterSave::RefreshScreenOffer { clear_marks: true }),
        }
    );
    assert_eq!(
        state.show_screen_choice(),
        Some(true),
        "the save didn't land"
    );
    assert_eq!(
        state.show_screen_send_error(),
        Some(Text::SettingsUnavailable)
    );
    assert!(!state.show_screen_pending());

    // A retry goes; the brain's refusal settles it back to the saved choice with the reason.
    assert_eq!(
        state.apply_save(Save::ShowScreen(false), Some((&link, &pair))),
        SaveOutcome {
            result: Ok(true),
            notify: true,
            after: Some(AfterSave::RefreshScreenOffer { clear_marks: true }),
        }
    );
    assert_eq!(
        controls.try_recv(),
        Ok(ControlToBrain::Settings(SettingsOp::SetShowScreen(false)))
    );
    assert_eq!(state.show_screen_choice(), Some(false), "in flight");
    assert_eq!(state.show_screen_send_error(), None);
    state.error(ErrorKey::SettingsRefused.into());
    state.set_view(saved.clone(), Update::Answer);
    assert!(!state.show_screen_pending());
    assert_eq!(
        state.show_screen_choice(),
        Some(true),
        "back to the saved choice"
    );
    assert_eq!(
        state.show_screen_error().map(UserError::key),
        Some(ErrorKey::SettingsRefused)
    );

    // A newer attempt replaces the old refusal, and a disconnect forgets both and the save.
    assert_eq!(
        state.apply_save(Save::ShowScreen(false), None).result,
        Ok(false)
    );
    assert_eq!(
        state.show_screen_error(),
        None,
        "the newer attempt replaced it"
    );
    assert_eq!(
        state.show_screen_send_error(),
        Some(Text::SettingsUnavailable)
    );
    assert_eq!(
        state
            .apply_save(Save::ShowScreen(false), Some((&link, &pair)))
            .result,
        Ok(true)
    );
    state.error(ErrorKey::SettingsRefused.into());
    assert_eq!(
        state.show_screen_error().map(UserError::key),
        Some(ErrorKey::SettingsRefused)
    );
    state.disconnected();
    assert_eq!(state.show_screen_error(), None);
    assert_eq!(state.show_screen_send_error(), None);
    assert_eq!(state.show_screen_choice(), None);
    assert!(!state.show_screen_pending());

    // The next connection's successful retry saves Off and shows no failure.
    let second = Session::detached(8, Incarnation(1));
    assert!(state.receive(Some(8), 8, saved.clone(), Update::Unsolicited));
    assert_eq!(
        state
            .apply_save(Save::ShowScreen(false), Some((&link, &second)))
            .result,
        Ok(true)
    );
    let mut off = saved;
    off.show_screen = false;
    state.set_view(off, Update::Answer);
    assert_eq!(state.show_screen_choice(), Some(false));
    assert_eq!(state.show_screen_error(), None);
    assert_eq!(state.show_screen_send_error(), None);
}

#[test]
fn unchanged_normalized_names_never_save_even_with_an_error() {
    let mut settings = connected();
    for field in [Field::Assistant, Field::User] {
        assert!(
            !settings.save(field, |_| panic!("an unchanged field was sent")),
            "focus and blur do not write settings"
        );
        assert!(!settings.field(field).saving, "no save is pending");
        assert_eq!(settings.field(field).error, None);
    }
    for (field, value) in [(Field::Assistant, " Kumo "), (Field::User, " Oscar ")] {
        settings.change(field, value);
        assert!(
            !settings.save(field, |_| panic!("a normalized unchanged name was sent")),
            "whitespace does not make a name change"
        );
        assert!(
            !settings.field(field).saving,
            "no normalized save is pending"
        );
        assert_eq!(settings.field(field).error, None);
        assert!(
            !settings.editing(field),
            "a no-op save settles the draft, so later views and renames reach it"
        );
    }
    assert!(
        !settings.send_assistant(AssistantName::new(" Kumo ").expect("valid"), |_| panic!(
            "an unchanged inline rename was sent"
        )),
        "an inline rename also skips the saved name"
    );
    assert_eq!(settings.error(ErrorKey::SettingsRefused.into()), None);
    settings.change(Field::User, "Alex");
    assert!(settings.save(Field::User, |_| true), "the edit is sent");
    assert_eq!(
        settings.error(ErrorKey::SettingsRefused.into()),
        Some(Field::User)
    );
    assert_eq!(
        settings.set_view(view("Kumo", Some("Oscar")), Update::Answer),
        Some(Completion {
            failed: true,
            field: Field::User
        })
    );
    assert_eq!(settings.value(Field::User), "Oscar");
    assert!(
        !settings.editing(Field::User),
        "refusal restored a clean draft"
    );
    assert!(
        !settings.save(Field::User, |_| panic!("an error-present no-op was sent")),
        "an error does not turn an unchanged name into a change"
    );
    assert!(
        !settings.field(Field::User).saving,
        "the no-op stays unsent"
    );
    assert_eq!(
        settings.field(Field::User).error,
        Some(Error::Brain(ErrorKey::SettingsRefused.into()))
    );
}

#[test]
fn save_uses_shared_validation_and_settles_the_trimmed_name() {
    let mut settings = connected();
    settings.change(Field::Assistant, "   ");
    assert!(
        !settings.save(Field::Assistant, |_| panic!("invalid name sent")),
        "an invalid name stays local"
    );
    assert_eq!(
        settings.field(Field::Assistant).error,
        Some(Error::Validation(NameError::Empty))
    );
    settings.change(Field::Assistant, "  Cloud  ");
    assert_eq!(settings.field(Field::Assistant).error, None);
    assert!(settings.editing(Field::Assistant), "the draft is dirty");
    assert!(
        settings.save(Field::Assistant, |op| {
            assert_eq!(
                op,
                SettingsOp::SetAssistantName(AssistantName::new("Cloud").expect("valid"))
            );
            true
        }),
        "a valid name is sent"
    );
    assert!(
        settings.field(Field::Assistant).saving,
        "the save is pending"
    );
    assert_eq!(settings.value(Field::Assistant), "  Cloud  ");
    assert!(
        !settings.save(Field::Assistant, |_| panic!("duplicate save")),
        "one field cannot have two saves in flight"
    );
    assert_eq!(
        settings.set_view(view("Cloud", Some("Oscar")), Update::Answer),
        Some(Completion {
            failed: false,
            field: Field::Assistant
        })
    );
    assert_eq!(settings.value(Field::Assistant), "Cloud");
    assert!(
        !settings.field(Field::Assistant).saving,
        "the answer settles it"
    );
    assert!(
        !settings.editing(Field::Assistant),
        "the saved name is clean"
    );
    assert_eq!(settings.view(), Some(&view("Cloud", Some("Oscar"))));
}

#[test]
fn refusal_rolls_back_and_keeps_the_error_until_an_actual_change() {
    let mut settings = connected();
    settings.change(Field::Assistant, "Cloud");
    assert!(
        settings.save(Field::Assistant, |_| true),
        "the save is sent"
    );
    assert_eq!(
        settings.error(ErrorKey::SettingsRefused.into()),
        Some(Field::Assistant)
    );
    assert_eq!(
        settings.set_view(view("Kumo", Some("Oscar")), Update::Answer),
        Some(Completion {
            failed: true,
            field: Field::Assistant
        })
    );
    assert_eq!(settings.value(Field::Assistant), "Kumo");
    assert!(
        !settings.editing(Field::Assistant),
        "refusal restores the saved name"
    );
    let error = Some(Error::Brain(ErrorKey::SettingsRefused.into()));
    assert_eq!(settings.field(Field::Assistant).error, error);
    settings.change(Field::Assistant, "Kumo");
    settings.cancel(Field::Assistant);
    assert_eq!(settings.field(Field::Assistant).error, error);
    assert_eq!(
        settings.set_view(view("Kumo", Some("Oscar")), Update::Unsolicited),
        None
    );
    assert_eq!(settings.field(Field::Assistant).error, error);
    settings.change(Field::Assistant, "Cloud");
    assert_eq!(settings.field(Field::Assistant).error, None);
    settings.cancel(Field::Assistant);
    assert_eq!(settings.value(Field::Assistant), "Kumo");
    assert!(
        !settings.editing(Field::Assistant),
        "cancel restores the saved name"
    );
}

#[test]
fn empty_or_whitespace_user_names_clear_the_setting() {
    for value in ["", " \t\n "] {
        let mut settings = connected();
        settings.change(Field::User, value);
        assert!(
            settings.save(Field::User, |op| {
                assert_eq!(op, SettingsOp::SetUserName(None));
                true
            }),
            "an empty user name sends a clear"
        );
        assert_eq!(
            settings.set_view(view("Kumo", None), Update::Answer),
            Some(Completion {
                failed: false,
                field: Field::User
            })
        );
        assert_eq!(settings.value(Field::User), "");
        assert!(!settings.editing(Field::User), "the cleared name is clean");
        assert_eq!(settings.field(Field::User).error, None);
    }
}

#[test]
fn unsolicited_views_do_not_complete_saves_or_replace_drafts() {
    let mut settings = connected();
    settings.change(Field::Assistant, "Cloud");
    assert!(
        settings.save(Field::Assistant, |_| true),
        "the save is sent"
    );
    assert_eq!(
        settings.set_view(view("Other", Some("Alex")), Update::Unsolicited),
        None
    );
    assert!(
        settings.field(Field::Assistant).saving,
        "an unsolicited view is not an answer"
    );
    assert_eq!(settings.value(Field::Assistant), "Cloud");
    assert_eq!(settings.value(Field::User), "Alex");
    assert_eq!(
        settings.set_view(view("Cloud", Some("Alex")), Update::Answer),
        Some(Completion {
            failed: false,
            field: Field::Assistant
        })
    );
    assert!(
        !settings.field(Field::Assistant).saving,
        "the answer settles the save"
    );
}

#[test]
fn later_typing_survives_success_and_refusal() {
    for failed in [false, true] {
        let mut settings = connected();
        settings.change(Field::Assistant, "Cloud");
        assert!(
            settings.save(Field::Assistant, |_| true),
            "the save is sent"
        );
        if failed {
            assert_eq!(
                settings.error(ErrorKey::SettingsRefused.into()),
                Some(Field::Assistant)
            );
        }
        settings.change(Field::Assistant, "Later");
        let saved = if failed { "Kumo" } else { "Cloud" };
        assert_eq!(
            settings.set_view(view(saved, Some("Oscar")), Update::Answer),
            Some(Completion {
                failed,
                field: Field::Assistant
            })
        );
        assert_eq!(settings.value(Field::Assistant), "Later");
        assert!(
            settings.editing(Field::Assistant),
            "later typing remains dirty"
        );
        assert_eq!(settings.field(Field::Assistant).error, None);
        settings.cancel(Field::Assistant);
        assert_eq!(settings.value(Field::Assistant), saved);
    }
}

#[test]
fn reconnect_drops_old_fifo_and_preserves_errors() {
    let mut settings = connected();
    settings.change(Field::User, "Alex");
    assert!(
        settings.save(Field::User, |_| true),
        "the old connection accepted a save"
    );
    assert_eq!(
        settings.error(ErrorKey::ConfigUnreadable.into()),
        Some(Field::User)
    );
    settings.disconnected();
    assert_eq!(settings.view(), None);
    assert!(
        !settings.field(Field::User).saving,
        "disconnect drops the pending save"
    );
    assert_eq!(
        settings.field(Field::User).error,
        Some(Error::Brain(ErrorKey::ConfigUnreadable.into()))
    );
    settings.change(Field::Assistant, "OfflineDraft");
    assert!(
        !settings.save(Field::Assistant, |_| panic!("offline send")),
        "saving is disabled until settings arrive"
    );
    assert_eq!(settings.field(Field::Assistant).error, Some(Error::Offline));
    assert_eq!(
        settings.set_view(view("Kumo", Some("Oscar")), Update::Unsolicited),
        None
    );
    settings.change(Field::Assistant, "Cloud");
    assert!(
        settings.save(Field::Assistant, |_| true),
        "the new connection accepts a save"
    );
    assert_eq!(
        settings.set_view(view("Cloud", Some("Oscar")), Update::Answer),
        Some(Completion {
            failed: false,
            field: Field::Assistant
        })
    );
    assert_eq!(settings.value(Field::User), "Alex");
    assert_eq!(
        settings.field(Field::User).error,
        Some(Error::Brain(ErrorKey::ConfigUnreadable.into()))
    );
}

/// Only an edit of the field that the brain saved counts. Mutations: count a refused save; count an
/// inline rename.
#[test]
fn a_field_counts_only_its_own_saved_edits() {
    let mut settings = connected();
    let saves = |settings: &Settings| settings.field(Field::Assistant).saves;
    let cloud = || AssistantName::new("Cloud").expect("valid");

    settings.change(Field::Assistant, "Cloud");
    assert!(settings.save(Field::Assistant, |_| true));
    settings.error(ErrorKey::SettingsRefused.into());
    settings.set_view(view("Cloud", Some("Oscar")), Update::Answer);
    assert_eq!(saves(&settings), 0, "refused, though the text was kept");

    settings.change(Field::Assistant, "  Kumo  ");
    assert!(settings.save(Field::Assistant, |_| true));
    assert_eq!(saves(&settings), 0, "not answered yet");
    settings.set_view(view("Kumo", Some("Oscar")), Update::Answer);
    assert_eq!(saves(&settings), 1, "saved");

    assert!(settings.send_assistant(cloud(), |_| true));
    settings.set_view(view("Cloud", Some("Oscar")), Update::Answer);
    settings.set_view(view("Kumo", Some("Oscar")), Update::Unsolicited);
    assert_eq!(saves(&settings), 1, "renamed elsewhere");
}

#[test]
fn successful_retry_clears_only_its_brain_error() {
    let mut settings = connected();
    assert!(
        settings.send_assistant(AssistantName::new("Cloud").expect("valid"), |_| true),
        "the first rename is sent"
    );
    assert_eq!(
        settings.error(ErrorKey::SettingsRefused.into()),
        Some(Field::Assistant)
    );
    assert_eq!(
        settings.set_view(view("Kumo", Some("Oscar")), Update::Answer),
        Some(Completion {
            failed: true,
            field: Field::Assistant
        })
    );
    assert_eq!(settings.value(Field::Assistant), "Kumo");
    assert!(
        !settings.send_assistant(AssistantName::new("Kumo").expect("valid"), |_| panic!(
            "an error-present inline no-op was sent"
        )),
        "the error does not make the saved assistant name a change"
    );
    settings.change(Field::User, "Alex");
    assert!(
        !settings.save(Field::User, |_| false),
        "a rejected send is not queued"
    );
    assert!(
        settings.send_assistant(AssistantName::new("Cloud").expect("valid"), |_| true),
        "the failed different name is retried without editing the settings draft"
    );
    assert_eq!(settings.value(Field::Assistant), "Kumo");
    assert_eq!(
        settings.field(Field::Assistant).error,
        Some(Error::Brain(ErrorKey::SettingsRefused.into()))
    );
    assert_eq!(
        settings.set_view(view("Cloud", Some("Oscar")), Update::Answer),
        Some(Completion {
            failed: false,
            field: Field::Assistant
        })
    );
    assert_eq!(settings.field(Field::Assistant).error, None);
    assert_eq!(settings.field(Field::User).error, Some(Error::Offline));
    assert!(
        !settings.field(Field::User).saving,
        "a rejected send is never pending"
    );
}

#[test]
fn successful_retry_of_the_same_draft_clears_its_offline_error() {
    let mut settings = connected();
    settings.change(Field::Assistant, "Cloud");
    let save = SettingsOp::SetAssistantName(AssistantName::new("Cloud").expect("valid"));
    assert!(!settings.save(Field::Assistant, |op| {
        assert_eq!(op, save);
        false
    }));
    assert_eq!(settings.field(Field::Assistant).error, Some(Error::Offline));
    assert!(!settings.field(Field::Assistant).saving);

    settings.disconnected();
    assert!(settings.receive(Some(8), 8, view("Kumo", Some("Oscar")), Update::Unsolicited));
    assert_eq!(settings.value(Field::Assistant), "Cloud");
    assert_eq!(settings.field(Field::Assistant).error, None);
    assert!(settings.save(Field::Assistant, |op| {
        assert_eq!(op, save);
        true
    }));
    assert!(settings.field(Field::Assistant).saving);
    assert!(settings.receive(Some(8), 8, view("Cloud", Some("Oscar")), Update::Answer));
    assert_eq!(settings.value(Field::Assistant), "Cloud");
    assert_eq!(settings.field(Field::Assistant).error, None);
    assert!(!settings.field(Field::Assistant).saving);
    assert!(!settings.editing(Field::Assistant));
}

#[test]
fn successful_inline_rename_preserves_the_settings_draft() {
    for (draft, error) in [
        ("", Some(Error::Validation(NameError::Empty))),
        ("Draft", None),
    ] {
        let mut settings = connected();
        settings.change(Field::Assistant, draft);
        if draft.is_empty() {
            assert!(!settings.save(Field::Assistant, |_| panic!("invalid draft sent")));
        }
        assert!(
            settings.send_assistant(AssistantName::new("Cloud").expect("valid"), |_| true),
            "the independent inline rename is sent"
        );
        assert_eq!(
            settings.set_view(view("Cloud", Some("Oscar")), Update::Answer),
            Some(Completion {
                failed: false,
                field: Field::Assistant
            })
        );
        assert_eq!(settings.value(Field::Assistant), draft);
        assert_eq!(settings.field(Field::Assistant).error, error);
        assert!(
            settings.editing(Field::Assistant),
            "the local draft remains dirty"
        );
        assert!(
            !settings.field(Field::Assistant).saving,
            "the inline rename settled"
        );
        settings.cancel(Field::Assistant);
        assert_eq!(settings.value(Field::Assistant), "Cloud");
        assert_eq!(settings.field(Field::Assistant).error, None);
    }
}

#[test]
fn debug_never_contains_names_or_drafts() {
    let mut settings = Settings::default();
    assert_eq!(
        settings.set_view(
            view("AssistantSentinel", Some("UserSentinel")),
            Update::Unsolicited
        ),
        None
    );
    settings.change(Field::Assistant, "DraftSentinel");
    assert!(
        settings.save(Field::Assistant, |_| true),
        "the draft is also queued"
    );
    let debug = format!("{settings:?} {:?}", settings.field(Field::Assistant));
    for marker in ["AssistantSentinel", "UserSentinel", "DraftSentinel"] {
        assert!(!debug.contains(marker), "names and drafts must be redacted");
        let bytes = format!("{:?}", marker.as_bytes());
        assert!(!debug.contains(bytes.trim_matches(['[', ']'])));
    }
}

#[test]
fn a_frame_rate_answer_completes_no_field() {
    let mut settings = connected();
    let rate = MaxFrameRate::cap(144).expect("a cap");
    assert!(
        !settings.send_max_frame_rate(MaxFrameRate::AUTOMATIC, |_| panic!(
            "the current cap was sent"
        )),
        "the current cap isn't sent"
    );
    assert!(
        !settings.send_max_frame_rate(rate, |_| false),
        "an unsent cap queues nothing"
    );
    let mut sent = None;
    assert!(settings.send_max_frame_rate(rate, |op| {
        sent = Some(op);
        true
    }));
    assert_eq!(sent, Some(SettingsOp::SetMaxFrameRate(rate)));
    settings.change(Field::User, "Alex");
    assert!(settings.save(Field::User, |_| true));
    let mut answer = view("Kumo", Some("Oscar"));
    answer.max_frame_rate = rate;
    assert_eq!(settings.set_view(answer.clone(), Update::Answer), None);
    assert!(
        settings.field(Field::User).saving,
        "the frame rate's answer isn't the name's"
    );
    assert_eq!(settings.view().map(|view| view.max_frame_rate), Some(rate));
    assert_eq!(
        settings.set_view(answer, Update::Answer),
        Some(Completion {
            failed: false,
            field: Field::User
        })
    );
    settings.disconnected();
    assert!(!settings.send_max_frame_rate(MaxFrameRate::AUTOMATIC, |_| panic!("sent offline")));
}

#[test]
fn a_refused_frame_rate_cap_is_told_until_one_is_kept() {
    use kumochi_protocol::message::UserError;

    let mut settings = connected();
    let rate = MaxFrameRate::cap(60).expect("a cap");
    assert!(!settings.frame_rate_saving());
    assert!(settings.send_max_frame_rate(rate, |_| true));
    assert!(settings.frame_rate_saving());
    let refused = UserError::from(ErrorKey::SettingsRefused);
    assert_eq!(settings.error(refused.clone()), None);
    assert_eq!(settings.frame_rate_error(), Some(&refused));
    let answer = view("Kumo", Some("Oscar"));
    assert_eq!(settings.set_view(answer.clone(), Update::Answer), None);
    assert!(!settings.frame_rate_saving());
    assert_eq!(settings.frame_rate_error(), Some(&refused), "still unsaved");
    assert!(settings.send_max_frame_rate(rate, |_| true));
    let mut kept = answer;
    kept.max_frame_rate = rate;
    assert_eq!(settings.set_view(kept, Update::Answer), None);
    assert_eq!(settings.frame_rate_error(), None);

    assert!(!settings.send_max_frame_rate(MaxFrameRate::AUTOMATIC, |_| false));
    assert_eq!(settings.frame_rate_error(), Some(&refused), "never sent");
}

#[test]
fn a_second_frame_rate_choice_before_the_answer_is_sent() {
    let mut settings = connected();
    let rate = MaxFrameRate::cap(144).expect("a cap");
    let mut sent = Vec::new();
    for choice in [rate, MaxFrameRate::AUTOMATIC] {
        assert!(settings.send_max_frame_rate(choice, |op| {
            sent.push(op);
            true
        }));
        assert_eq!(settings.max_frame_rate_choice(), Some(choice));
    }
    assert!(
        !settings.send_max_frame_rate(MaxFrameRate::AUTOMATIC, |_| panic!(
            "the queued cap was sent"
        )),
        "the newest queued choice counts as current"
    );
    assert_eq!(
        sent,
        [
            SettingsOp::SetMaxFrameRate(rate),
            SettingsOp::SetMaxFrameRate(MaxFrameRate::AUTOMATIC)
        ]
    );
    let mut old_answer = view("Kumo", Some("Oscar"));
    old_answer.max_frame_rate = rate;
    assert_eq!(settings.set_view(old_answer, Update::Answer), None);
    assert_eq!(
        settings.view().map(|saved| saved.max_frame_rate),
        Some(rate)
    );
    assert_eq!(
        settings.max_frame_rate_choice(),
        Some(MaxFrameRate::AUTOMATIC)
    );
    assert_eq!(
        settings.set_view(view("Kumo", Some("Oscar")), Update::Answer),
        None
    );
    assert_eq!(
        settings.view().map(|saved| saved.max_frame_rate),
        Some(MaxFrameRate::AUTOMATIC)
    );
}

#[test]
fn a_frame_rate_refusal_marks_no_field_and_clears_on_its_retry() {
    for retry in [30, 60].map(|cap| MaxFrameRate::cap(cap).expect("a cap")) {
        let mut settings = connected();
        let rate = MaxFrameRate::cap(30).expect("a cap");
        assert!(settings.send_max_frame_rate(rate, |_| true));
        settings.change(Field::User, "Alex");
        assert!(settings.save(Field::User, |_| true));
        assert_eq!(settings.error(ErrorKey::SettingsRefused.into()), None);
        assert_eq!(settings.field(Field::User).error, None);
        assert_eq!(settings.dock_notice(), Some(Text::DockError));
        assert_eq!(
            settings.set_view(view("Kumo", Some("Oscar")), Update::Answer),
            None
        );
        assert_eq!(
            settings.set_view(view("Kumo", Some("Alex")), Update::Answer),
            Some(Completion {
                failed: false,
                field: Field::User
            })
        );
        assert_eq!(
            settings.dock_notice(),
            Some(Text::DockError),
            "a name's answer isn't the retry"
        );
        assert!(settings.send_max_frame_rate(retry, |op| op == SettingsOp::SetMaxFrameRate(retry)));
        let mut answer = view("Kumo", Some("Alex"));
        answer.max_frame_rate = retry;
        assert_eq!(settings.set_view(answer, Update::Answer), None);
        assert_eq!(
            settings.dock_notice(),
            None,
            "the frame rate's own retry clears it"
        );
    }
}

#[test]
fn a_name_refusal_ahead_of_a_frame_rate_stays_on_the_name() {
    let mut settings = connected();
    settings.change(Field::User, "Alex");
    assert!(settings.save(Field::User, |_| true));
    assert!(settings.send_max_frame_rate(MaxFrameRate::cap(60).expect("a cap"), |_| true));
    assert_eq!(
        settings.error(ErrorKey::SettingsRefused.into()),
        Some(Field::User)
    );
    assert_eq!(
        settings.set_view(view("Kumo", Some("Oscar")), Update::Answer),
        Some(Completion {
            failed: true,
            field: Field::User
        })
    );
    assert_eq!(
        settings.set_view(view("Kumo", Some("Oscar")), Update::Answer),
        None
    );
    assert_eq!(
        settings.field(Field::User).error,
        Some(Error::Brain(ErrorKey::SettingsRefused.into()))
    );
    assert_eq!(
        settings.dock_notice(),
        Some(Text::DockError),
        "the frame rate's answer keeps the name's notice"
    );
}

#[test]
fn a_late_renewal_cannot_take_a_refused_settings_save_off_its_row() {
    use super::{AppearanceChange, Source};
    use kumochi_protocol::message::{Action, Look, UserError};

    let mut settings = connected();
    let mut saved = settings.view().unwrap().clone();
    let choice = AppearanceChange::Look(Look::Day);
    assert!(settings.send_appearance(choice, |_| true));
    settings.link_error(&ErrorKey::SettingsRefused.into(), Source::Account);
    settings.set_view(saved.clone(), Update::Answer);
    assert!(settings.appearance_not_saved().look);

    let renewal =
        UserError::new(ErrorKey::RenewalUnconfirmed, vec![], vec![Action::SignIn]).unwrap();
    settings.link_error(&renewal, Source::Account);
    assert_eq!(settings.accounts.error.as_ref(), Some(&renewal));
    assert!(settings.appearance_not_saved().look);
    assert_eq!(settings.dock_notice(), Some(Text::DockError));
    assert!(!settings.clear_renewal_notice());

    assert!(settings.send_appearance(choice, |_| true));
    saved.appearance.look = Look::Day;
    settings.set_view(saved, Update::Answer);
    assert!(!settings.appearance_not_saved().look);
    assert_eq!(settings.dock_notice(), None);
}

#[test]
fn only_an_unconfirmed_renewal_notice_goes_when_the_account_recovers() {
    let mut settings = Settings::default();
    settings.error(ErrorKey::AccountRefused.into());
    assert!(!settings.clear_renewal_notice());
    assert_eq!(
        settings
            .notice()
            .map(kumochi_protocol::message::UserError::key),
        Some(ErrorKey::AccountRefused)
    );
    settings.error(ErrorKey::RenewalUnconfirmed.into());
    assert!(settings.clear_renewal_notice());
    assert_eq!(settings.notice(), None);
    assert!(!settings.clear_renewal_notice(), "already gone");
}

/// The microphone and Kumo's frame rate each keep why their own save was refused, whatever another
/// setting's save does, until one of their own is kept.
#[test]
fn a_refused_microphone_or_frame_rate_keeps_its_own_reason_until_it_saves() {
    use super::AppearanceChange;
    use kumochi_protocol::message::{KumoRate, Look, MicrophoneId, UserError};

    let mut settings = connected();
    let mut saved = settings.view().unwrap().clone();
    let id = MicrophoneId::new("usb").unwrap();
    let rate = AppearanceChange::KumoRate(KumoRate::Uncapped);
    let unreadable = UserError::from(ErrorKey::ConfigUnreadable);
    let refused = UserError::from(ErrorKey::SettingsRefused);
    let answers = |settings: &mut Settings, error: &UserError| {
        settings.error(error.clone());
        let kept = settings.view().unwrap().clone();
        settings.set_view(kept, Update::Answer);
    };
    assert!(settings.send_microphone(Some(id.clone()), |_| true));
    answers(&mut settings, &unreadable);
    assert!(settings.send_appearance(rate, |_| true));
    answers(&mut settings, &unreadable);
    assert!(settings.send_appearance(AppearanceChange::Look(Look::Day), |_| true));
    answers(&mut settings, &refused);
    let reasons = |settings: &Settings| {
        [settings.microphone_error(), settings.kumo_rate_error()]
            .map(|error| error.map(UserError::key))
    };
    let kept = Some(ErrorKey::ConfigUnreadable);
    assert_eq!(reasons(&settings), [kept, kept]);

    assert!(settings.send_microphone(Some(id.clone()), |_| true));
    saved.microphone = Some(id);
    settings.set_view(saved.clone(), Update::Answer);
    assert_eq!(reasons(&settings), [None, kept]);
    assert!(settings.send_appearance(rate, |_| true));
    answers(&mut settings, &refused);
    assert_eq!(reasons(&settings), [None, Some(ErrorKey::SettingsRefused)]);
    assert!(settings.send_appearance(rate, |_| true));
    saved.appearance.kumo_rate = KumoRate::Uncapped;
    settings.set_view(saved, Update::Answer);
    assert_eq!(reasons(&settings), [None, None]);
}
