use super::{
    AssistantName, Completion, DockPosition, ErrorKey, Field, MaxFrameRate, Save, SaveOutcome,
    Settings, SettingsOp, SettingsView, TaskbarChoice, Update, UserError, UserName,
};
use crate::strings::Text;
use kumochi_protocol::message::{KumoRate, ThreadId};

fn view() -> SettingsView {
    SettingsView {
        assistant_name: AssistantName::new("Kumo").expect("valid"),
        user_name: None,
        onboarded: true,
        onboarding_from: kumochi_protocol::message::OnboardingStep::Welcome,
        main_thread: ThreadId(1),
        max_frame_rate: MaxFrameRate::AUTOMATIC,
        default_model: None,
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

#[test]
fn native_taskbar_refusal_keeps_the_saved_choice_and_reports_its_failure() {
    let mut state = Settings::default();
    state.apply_taskbar(|_| panic!("no snapshot to apply"));
    let mut saved = view();
    saved.show_in_taskbar = true;
    state.set_view(saved, Update::Unsolicited);
    let refusal = UserError::from(ErrorKey::SettingsRefused);
    assert_eq!(state.error(refusal.clone()), None);
    state.apply_taskbar(|choice| {
        assert_eq!(choice, TaskbarChoice::Shown);
        false
    });
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Shown));
    assert!(state.view().expect("saved snapshot").show_in_taskbar);
    assert_eq!(
        state.native_taskbar_notice,
        Some(crate::strings::Text::TaskbarAddFailed)
    );
    state.apply_taskbar(|choice| {
        assert_eq!(choice, TaskbarChoice::Shown);
        true
    });
    assert_eq!(state.native_taskbar_notice, None);
    assert_eq!(state.notice(), Some(&refusal));
    assert!(state.view().expect("saved snapshot").show_in_taskbar);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Shown));
}

#[test]
fn taskbar_admits_only_changed_online_choices_after_successful_send() {
    let mut state = Settings::default();
    assert_eq!(state.taskbar_choice(), None);
    assert_eq!(
        state.send_taskbar(TaskbarChoice::Shown, |_| panic!("offline send")),
        Err(Text::SettingsUnavailable)
    );
    state.set_view(view(), Update::Unsolicited);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
    assert_eq!(
        state.send_taskbar(TaskbarChoice::Hidden, |_| panic!("unchanged send")),
        Ok(false)
    );
    assert_eq!(
        state.send_taskbar(TaskbarChoice::Shown, |_| false),
        Err(Text::SettingsUnavailable)
    );
    assert_eq!(state.pending.len(), 0);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
    let mut sent = Vec::new();
    assert_eq!(
        state.send_taskbar(TaskbarChoice::Shown, |op| {
            sent.push(op);
            true
        }),
        Ok(true)
    );
    assert_eq!(
        state.send_taskbar(TaskbarChoice::Shown, |_| panic!("duplicate send")),
        Ok(false)
    );
    assert_eq!(
        state.send_taskbar(TaskbarChoice::Hidden, |op| {
            sent.push(op);
            true
        }),
        Ok(true)
    );
    assert_eq!(
        sent,
        vec![SettingsOp::SetTaskbar(true), SettingsOp::SetTaskbar(false)]
    );
    assert_eq!(state.pending.len(), 2);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
    let mut shown = view();
    shown.show_in_taskbar = true;
    state.set_view(shown, Update::Answer);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
    assert_eq!(state.pending.len(), 1);
    state.set_view(view(), Update::Answer);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
    assert_eq!(state.pending.len(), 0);
}

#[test]
fn reselecting_taskbar_is_not_a_save_failure_even_without_a_link() {
    let mut state = Settings::default();
    state.set_view(view(), Update::Unsolicited);
    assert_eq!(
        state.apply_save(Save::Taskbar(TaskbarChoice::Hidden), None),
        SaveOutcome {
            result: Ok(false),
            notify: false,
            after: None
        },
    );
    assert_eq!(
        state.apply_save(Save::Taskbar(TaskbarChoice::Shown), None),
        SaveOutcome {
            result: Err(Text::SettingsUnavailable),
            notify: false,
            after: None
        },
    );
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
}

#[test]
fn taskbar_answers_share_the_fifo_without_completing_name_saves() {
    let mut state = Settings::default();
    state.set_view(view(), Update::Unsolicited);
    state.send_dock_position(DockPosition::BottomLeft, |_| true);
    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    state.change(Field::User, "Alex");
    assert!(state.save(Field::User, |_| true));
    assert_eq!(state.pending.len(), 3);
    assert_eq!(state.set_view(view(), Update::Answer), None);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Shown));
    assert!(state.field(Field::User).saving);
    assert_eq!(state.set_view(view(), Update::Answer), None);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
    assert!(state.field(Field::User).saving);
    assert_eq!(state.pending.len(), 1);
    let mut saved = view();
    saved.user_name = Some(UserName::new("Alex").expect("valid"));
    assert_eq!(
        state.set_view(saved, Update::Answer),
        Some(Completion {
            failed: false,
            field: Field::User,
        })
    );
    assert!(!state.field(Field::User).saving);
    assert_eq!(state.pending.len(), 0);
}

#[test]
fn taskbar_refusal_stays_failed_and_only_a_taskbar_success_clears_its_notice() {
    let mut state = Settings::default();
    state.set_view(view(), Update::Unsolicited);
    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    let error = UserError::from(ErrorKey::SettingsRefused);
    assert_eq!(state.error(error.clone()), None);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
    state.set_view(view(), Update::Unsolicited);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
    assert_eq!(state.pending.len(), 1);
    assert_eq!(state.notice(), Some(&error));
    state.set_view(view(), Update::Answer);
    assert_eq!(state.pending.len(), 0);
    assert_eq!(state.notice(), Some(&error));

    state.send_dock_position(DockPosition::BottomRight, |_| true);
    assert!(state.send_max_frame_rate(MaxFrameRate::cap(30).expect("cap"), |_| true));
    state.change(Field::User, "Alex");
    assert!(state.save(Field::User, |_| true));
    let mut saved = view();
    saved.dock_position = DockPosition::BottomRight;
    state.set_view(saved.clone(), Update::Answer);
    assert_eq!(state.notice(), Some(&error));
    saved.max_frame_rate = MaxFrameRate::cap(30).expect("cap");
    state.set_view(saved.clone(), Update::Answer);
    assert_eq!(state.notice(), Some(&error));
    saved.user_name = Some(UserName::new("Alex").expect("valid"));
    state.set_view(saved.clone(), Update::Answer);
    assert_eq!(state.notice(), Some(&error));

    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    state.set_view(saved.clone(), Update::Unsolicited);
    assert_eq!(state.notice(), Some(&error));
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Shown));
    saved.show_in_taskbar = true;
    state.set_view(saved, Update::Answer);
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Shown));
    assert_eq!(state.notice(), None);
}

#[test]
fn a_refused_taskbar_save_does_not_mark_the_dock_position_as_failed() {
    let mut state = Settings::default();
    state.set_view(view(), Update::Unsolicited);
    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    state.error(UserError::from(ErrorKey::SettingsRefused));
    assert_eq!(state.dock_position_notice(), None);
    assert_eq!(state.dock_notice(), Some(Text::DockError));
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
}

fn connected() -> Settings {
    let mut state = Settings::default();
    assert!(state.receive(Some(7), 7, view(), Update::Unsolicited));
    state
}

fn refuse(state: &mut Settings, key: ErrorKey) {
    state.error(key.into());
    state.set_view(view(), Update::Answer);
}

#[test]
fn a_refused_taskbar_save_keeps_the_global_dock_warning() {
    let mut state = connected();
    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    refuse(&mut state, ErrorKey::SettingsRefused);
    assert_eq!(state.dock_notice(), Some(Text::DockError));
    assert_eq!(state.dock_position_notice(), None);
    state.error(ErrorKey::RenewalUnconfirmed.into());
    assert_eq!(state.dock_notice(), Some(Text::DockError));
    state.clear_notice();
    assert_eq!(state.taskbar_save_notice(), None);
    assert_eq!(state.dock_notice(), None);
    assert!(state.send_dock_position(DockPosition::BottomLeft, |_| true));
    refuse(&mut state, ErrorKey::ConfigUnreadable);
    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    refuse(&mut state, ErrorKey::SettingsRefused);
    assert_eq!(state.dock_position_notice(), Some(Text::DockError));
    assert_eq!(
        state.notice().map(UserError::key),
        Some(ErrorKey::ConfigUnreadable)
    );
}

#[test]
fn a_taskbar_refusal_replaces_an_earlier_renewal_notice_but_not_the_account_reason() {
    use super::Source;
    use kumochi_protocol::message::Action;

    let mut state = connected();
    let renewal =
        UserError::new(ErrorKey::RenewalUnconfirmed, vec![], vec![Action::SignIn]).unwrap();
    state.link_error(&renewal, Source::Account);
    assert_eq!(state.notice(), Some(&renewal));
    assert_eq!(state.dock_notice(), Some(Text::DockBrainError));

    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    let refusal = UserError::from(ErrorKey::SettingsRefused);
    state.link_error(&refusal, Source::Account);
    state.set_view(view(), Update::Answer);
    assert_eq!(state.accounts.error.as_ref(), Some(&renewal));
    assert_eq!(state.taskbar_save_notice(), Some(&refusal));
    assert_eq!(state.dock_position_notice(), None);
    assert_eq!(
        (state.notice(), state.dock_notice()),
        (Some(&refusal), Some(Text::DockError))
    );
    assert!(!state.clear_renewal_notice());

    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    let mut saved = view();
    saved.show_in_taskbar = true;
    state.set_view(saved, Update::Answer);
    assert_eq!(state.taskbar_save_notice(), None);
    assert_eq!(state.notice(), None);
    assert_eq!(state.dock_notice(), None);
    assert_eq!(state.accounts.error.as_ref(), Some(&renewal));
}

#[test]
fn a_rate_refusal_and_retry_leave_the_taskbar_reason_intact() {
    let mut state = connected();
    let rate = super::AppearanceChange::KumoRate(KumoRate::Uncapped);
    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    assert!(state.send_appearance(rate, |_| true));
    refuse(&mut state, ErrorKey::ConfigUnreadable);
    refuse(&mut state, ErrorKey::SettingsRefused);
    let reason = UserError::from(ErrorKey::ConfigUnreadable);
    assert_eq!(state.taskbar_save_notice(), Some(&reason));
    assert!(state.appearance_not_saved().kumo_rate);
    assert_eq!(state.dock_position_notice(), None);
    assert!(state.send_appearance(rate, |_| true));
    let mut saved = view();
    saved.appearance.kumo_rate = KumoRate::Uncapped;
    state.set_view(saved, Update::Answer);
    assert!(!state.appearance_not_saved().kumo_rate);
    assert_eq!(state.taskbar_save_notice(), Some(&reason));
    assert_eq!(state.dock_notice(), Some(Text::DockError));
}

#[test]
fn a_taskbar_refusal_and_retry_leave_the_rate_warning_intact() {
    let mut state = connected();
    let rate = super::AppearanceChange::KumoRate(KumoRate::Uncapped);
    assert!(state.send_appearance(rate, |_| true));
    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    refuse(&mut state, ErrorKey::SettingsRefused);
    refuse(&mut state, ErrorKey::ConfigUnreadable);
    assert!(state.appearance_not_saved().kumo_rate);
    assert_eq!(
        state.taskbar_save_notice().map(UserError::key),
        Some(ErrorKey::ConfigUnreadable)
    );
    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    let mut saved = view();
    saved.show_in_taskbar = true;
    state.set_view(saved, Update::Answer);
    assert_eq!(state.taskbar_save_notice(), None);
    assert!(state.appearance_not_saved().kumo_rate);
}

#[test]
fn a_refused_taskbar_save_keeps_the_show_screen_explanation() {
    let mut state = connected();
    assert!(state.send_show_screen(false, |_| true));
    refuse(&mut state, ErrorKey::ConfigUnreadable);
    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    refuse(&mut state, ErrorKey::SettingsRefused);
    assert_eq!(
        state.show_screen_error().map(UserError::key),
        Some(ErrorKey::ConfigUnreadable)
    );
    assert!(state.send_show_screen(false, |_| true));
    assert_eq!(state.show_screen_error(), None);
    assert_eq!(
        state.taskbar_save_notice().map(UserError::key),
        Some(ErrorKey::SettingsRefused)
    );
}

#[test]
fn taskbar_success_preserves_dock_frame_rate_and_name_refusals() {
    for setting in [
        SettingsOp::SetDockPosition(DockPosition::BottomLeft),
        SettingsOp::SetMaxFrameRate(MaxFrameRate::cap(30).expect("cap")),
        SettingsOp::SetUserName(Some(UserName::new("Alex").expect("valid"))),
    ] {
        let mut state = Settings::default();
        state.set_view(view(), Update::Unsolicited);
        match setting {
            SettingsOp::SetDockPosition(position) => {
                assert!(state.send_dock_position(position, |_| true));
            }
            SettingsOp::SetMaxFrameRate(rate) => {
                assert!(state.send_max_frame_rate(rate, |_| true));
            }
            SettingsOp::SetUserName(_) => {
                state.change(Field::User, "Alex");
                assert!(state.save(Field::User, |_| true));
            }
            _ => panic!("unexpected fixture"),
        }
        let error = UserError::from(ErrorKey::SettingsRefused);
        state.error(error.clone());
        state.set_view(view(), Update::Answer);
        assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
        let mut saved = view();
        saved.show_in_taskbar = true;
        state.set_view(saved, Update::Answer);
        assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Shown));
        assert_eq!(state.notice(), Some(&error));
    }
}

#[test]
fn taskbar_disconnect_discards_intent_and_generation_fences_answers() {
    let mut state = Settings::default();
    assert!(state.receive(Some(7), 7, view(), Update::Unsolicited));
    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    for (current, generation) in [(Some(7), 6), (None, 7)] {
        assert!(!state.receive(current, generation, view(), Update::Answer));
        assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Shown));
        assert_eq!(state.pending.len(), 1);
    }
    state.disconnected();
    assert_eq!(state.taskbar_choice(), None);
    assert_eq!(state.view(), None);
    assert_eq!(state.pending.len(), 0);
    assert_eq!(
        state.send_taskbar(TaskbarChoice::Shown, |_| panic!("offline replay")),
        Err(Text::SettingsUnavailable)
    );
    let mut shown = view();
    shown.show_in_taskbar = true;
    assert!(!state.receive(Some(8), 7, shown, Update::Answer));
    assert_eq!(state.taskbar_choice(), None);
    assert!(state.receive(Some(8), 8, view(), Update::Unsolicited));
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Hidden));
    assert_eq!(state.pending.len(), 0);
    assert_eq!(state.send_taskbar(TaskbarChoice::Shown, |_| true), Ok(true));
    assert_eq!(state.taskbar_choice(), Some(TaskbarChoice::Shown));
}
