use kumochi_protocol::message::{
    AssistantName, DockPosition, ErrorKey, MaxFrameRate, OnboardingStep, SettingsView, SttUnload,
    ThreadId, UserName,
};

use super::{Exit, Landing, Leave, NameAdvance, ThisRun, Welcome, WelcomePages};
use crate::settings::{Error, Field, Settings, Update};

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "a fixture's onboarded flag reads plainest as a bool"
)]
fn view(assistant: &str, user: Option<&str>, onboarded: bool) -> SettingsView {
    SettingsView {
        assistant_name: AssistantName::new(assistant).expect("valid assistant name"),
        user_name: user.map(|name| UserName::new(name).expect("valid user name")),
        onboarded,
        onboarding_from: kumochi_protocol::message::OnboardingStep::Welcome,
        main_thread: ThreadId(1),
        max_frame_rate: MaxFrameRate::AUTOMATIC,
        default_model: None,
        dock_position: DockPosition::TopCenter,
        show_in_taskbar: false,
        talk_back: false,
        stt_unload: SttUnload::Kept,
        hold_to_talk: true,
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
fn welcome_uses_the_available_pages_in_both_directions_and_when_resuming() {
    let mut view = view("Kumo", None, false);
    for (pages, next, previous, progress) in [
        (
            WelcomePages::WithoutPermissions,
            Welcome::Voice,
            Welcome::Connect,
            (5, 7),
        ),
        (
            WelcomePages::WithPermissions,
            Welcome::Permissions,
            Welcome::Permissions,
            (6, 8),
        ),
    ] {
        assert_eq!(pages.next(Welcome::Connect), Some(next));
        assert_eq!(pages.previous(Welcome::Voice), Some(previous));
        assert_eq!(pages.next(Welcome::Ready), None);
        assert_eq!(pages.previous(Welcome::Language), None);
        assert_eq!(pages.progress(Welcome::Voice), Some(progress));
        if pages == WelcomePages::WithPermissions {
            assert_eq!(pages.progress(Welcome::Permissions), Some((5, 8)));
            assert_eq!(pages.previous(Welcome::Permissions), Some(Welcome::Connect));
            assert_eq!(pages.next(Welcome::Permissions), Some(Welcome::Voice));
        } else {
            assert_eq!(pages.progress(Welcome::Permissions), None);
        }
        for (saved, expected) in [
            (OnboardingStep::Welcome, Welcome::Language),
            (OnboardingStep::Accounts, Welcome::Connect),
            (OnboardingStep::Permissions, next),
            (OnboardingStep::Voice, Welcome::Voice),
            (OnboardingStep::Shortcut, Welcome::Shortcut),
            (OnboardingStep::Ready, Welcome::Ready),
        ] {
            view.onboarding_from = saved;
            assert_eq!(pages.begin(&view, ThisRun::Owed), Some(expected));
            assert_eq!(pages.begin(&view, ThisRun::PutOff), None);
        }
    }
}

/// Mutation: hold Continue back on the brain's error too, and the page can't be left without
/// editing the name again.
#[test]
fn a_refusal_stays_with_the_saved_name_and_continue_then_goes_on_without_sending() {
    let mut settings = Settings::default();
    let mut advance = NameAdvance::default();
    settings.set_view(view("Kumo", None, false), Update::Unsolicited);
    settings.change(Field::Assistant, "Mochi");
    assert!(settings.save(Field::Assistant, |_| true));
    assert!(!advance.requested(Some(Field::Assistant), &settings));
    settings.error(ErrorKey::SettingsRefused.into());
    settings.set_view(view("Kumo", None, false), Update::Answer);
    assert!(!advance.settled(&settings));
    assert_eq!(settings.value(Field::Assistant), "Kumo");
    assert_eq!(
        settings.field(Field::Assistant).error,
        Some(Error::Brain(ErrorKey::SettingsRefused.into()))
    );
    assert!(!settings.save(Field::Assistant, |_| panic!("nothing changed")));
    assert!(advance.requested(Some(Field::Assistant), &settings));
}

#[test]
fn the_window_goes_in_the_order_the_shell_runs() {
    let mut settings = Settings::default();
    settings.set_view(view("Kumo", None, false), Update::Unsolicited);
    assert_eq!(
        Welcome::Greeting.leave(Exit::Dismiss, &settings),
        [Leave::CancelSignIns, Leave::PutOff, Leave::Close]
    );
    settings.change(Field::Assistant, "Mochi");
    assert_eq!(
        Welcome::Greeting.leave(Exit::Dismiss, &settings),
        [
            Leave::Save(Field::Assistant),
            Leave::CancelEdit,
            Leave::CancelSignIns,
            Leave::PutOff,
            Leave::Close
        ]
    );
    assert_eq!(
        Welcome::Greeting.leave(Exit::Close(Landing::Quiet), &settings),
        [
            Leave::CancelEdit,
            Leave::HandOverSignIns,
            Leave::Close,
            Leave::Land(Landing::Quiet)
        ]
    );
    assert_eq!(
        Welcome::Connect.leave(Exit::Dismiss, &settings),
        [Leave::CancelSignIns, Leave::PutOff, Leave::Close]
    );
    assert_eq!(
        Welcome::Connect.leave(Exit::Close(Landing::Peek), &settings),
        [
            Leave::HandOverSignIns,
            Leave::Close,
            Leave::Land(Landing::Peek)
        ]
    );
}
