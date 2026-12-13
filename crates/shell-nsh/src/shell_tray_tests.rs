use std::time::{Duration, Instant};

use kumochi_protocol::message::{
    DockPosition, ErrorKey, Phase, RunId, SettingsOp, SettingsView, ThreadId, UserError,
    WorkingTask,
};

use super::capture_tests::connected;
use super::general_tests::active_panel;
use super::tests::settings_at;
use super::tray::{Ask, Decision, Reply, Ticket};
use super::{
    Act, ControlToBrain, LinkEvent, NativeEvent, Next, Owed, Pick, SettingsPress, Shell,
    TypingEvent, Update,
};
use crate::platform::settings_view::GeneralPress;

fn activity(shell: &mut Shell, thread: ThreadId) {
    shell.apply(settings_at(1, DockPosition::Center));
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(9),
        thread,
        phase: Phase::Answering,
        origin: None,
        error: None,
    });
    shell.owed.clear();
}

pub(super) fn working(shell: &mut Shell) {
    let thread = ThreadId(2);
    activity(shell, thread);
    assert_eq!(
        shell.attention.working(),
        Some(WorkingTask {
            thread,
            run: RunId(9)
        })
    );
}

fn asks(shell: &mut Shell) -> Vec<Ask> {
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Tray(ask)) => Some(ask),
            _ => None,
        })
        .collect()
}

fn choose_quit(shell: &mut Shell, now: Instant) {
    let point = [1900, 1030];
    shell.native(NativeEvent::TrayMenu(point), now);
    let ordered = asks(shell);
    let [Ask::Menu(ticket, anchor, None)] = ordered.as_slice() else {
        panic!("one tray callback asks one native menu");
    };
    assert_eq!(*anchor, point);
    shell.native(
        NativeEvent::Tray(Reply::MenuClosed(*ticket, Some(Pick::Quit))),
        now,
    );
}

fn question(shell: &mut Shell, now: Instant) -> Ticket {
    choose_quit(shell, now);
    let ordered = asks(shell);
    let [Ask::Question(ticket)] = ordered.as_slice() else {
        panic!("one Working task asks one quit question");
    };
    *ticket
}

fn answer(shell: &mut Shell, ticket: Ticket, decision: Decision, now: Instant) {
    shell.native(NativeEvent::Tray(Reply::Answer(ticket, decision)), now);
}

fn opted_out() -> SettingsView {
    let LinkEvent::Settings { mut view, .. } = settings_at(1, DockPosition::Center) else {
        unreachable!("settings fixture");
    };
    view.warn_on_working_quit = false;
    view
}

fn saved_choice(shell: &mut Shell, generation: u64, update: Update) {
    shell.apply(LinkEvent::Settings {
        generation,
        view: opted_out(),
        answer: matches!(update, Update::Answer),
    });
}

#[test]
fn idle_and_ordinary_chat_quit_without_the_working_question() {
    let now = Instant::now();
    for ordinary_reply in [false, true] {
        let (mut shell, _) = connected(now);
        if ordinary_reply {
            activity(&mut shell, ThreadId(1));
        }
        choose_quit(&mut shell, now);
        assert!(shell.quit);
        assert!(
            shell
                .owed
                .iter()
                .any(|owed| matches!(owed, Owed::Act(Act::Quit)))
        );
        assert_eq!(asks(&mut shell), []);
    }
}

#[test]
fn a_cancel_cannot_quit_or_reopen_until_that_question_withdraws() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    working(&mut shell);
    let old = question(&mut shell, now);
    answer(&mut shell, old, Decision::Cancel, now);
    assert_eq!(asks(&mut shell), [Ask::Dismiss(old)]);
    answer(&mut shell, old, Decision::Quit { suppress: true }, now);
    shell.native(NativeEvent::Picked(Pick::Quit), now);
    assert_eq!(asks(&mut shell), []);
    assert!(!shell.quit);
    assert!(heard.is_empty(), "Cancel does not save anything");
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(old)), now);
    let current = question(&mut shell, now);
    assert_ne!(current, old);
    answer(&mut shell, old, Decision::Quit { suppress: false }, now);
    assert!(!shell.quit);
    answer(&mut shell, current, Decision::Quit { suppress: false }, now);
    assert!(shell.quit);
    assert!(
        heard.is_empty(),
        "an unchecked Quit leaves the preference unchanged"
    );
}

#[test]
fn checked_quit_needs_the_confirmed_setting_and_a_new_connection_uses_it() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    working(&mut shell);
    shell.native(
        NativeEvent::Picked(Pick::Position(DockPosition::BottomLeft)),
        now,
    );
    assert_eq!(
        heard.try_recv(),
        Ok(ControlToBrain::Settings(SettingsOp::SetDockPosition(
            DockPosition::BottomLeft
        )))
    );
    let ticket = question(&mut shell, now);
    answer(&mut shell, ticket, Decision::Quit { suppress: true }, now);
    assert_eq!(asks(&mut shell), [Ask::Saving(ticket)]);
    assert_eq!(
        heard.try_recv(),
        Ok(ControlToBrain::Settings(SettingsOp::SetWarnOnWorkingQuit(
            false
        )))
    );
    saved_choice(&mut shell, 2, Update::Answer);
    assert!(!shell.quit, "the wrong connection cannot confirm a save");
    saved_choice(&mut shell, 1, Update::Unsolicited);
    assert!(!shell.quit, "an unsolicited snapshot is not an answer");
    saved_choice(&mut shell, 1, Update::Answer);
    assert!(!shell.quit, "the earlier dock write owns this answer");
    saved_choice(&mut shell, 1, Update::Answer);
    assert!(shell.quit);

    let (mut relaunched, _) = connected(now);
    working(&mut relaunched);
    saved_choice(&mut relaunched, 1, Update::Unsolicited);
    choose_quit(&mut relaunched, now);
    assert!(relaunched.quit);
    assert_eq!(asks(&mut relaunched), []);
}

#[test]
fn general_restores_the_working_quit_question_only_after_the_setting_is_saved() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    working(&mut shell);
    saved_choice(&mut shell, 1, Update::Unsolicited);
    shell.erase_screen();
    assert_eq!(shell.screen.general.quit_warning.choice, Some(false));

    let enable = |shell: &mut Shell, generation| {
        shell.native(
            NativeEvent::Typing(TypingEvent::Settings(
                1,
                SettingsPress::General {
                    generation,
                    press: GeneralPress::WarnOnWorkingQuit(true),
                },
            )),
            now,
        );
        shell.erase_screen();
    };
    let enable_op = ControlToBrain::Settings(SettingsOp::SetWarnOnWorkingQuit(true));
    enable(&mut shell, 2);
    assert!(heard.is_empty(), "a stale settings callback cannot save");
    enable(&mut shell, 1);
    assert_eq!(heard.try_recv(), Ok(enable_op.clone()));
    enable(&mut shell, 1);
    assert!(heard.is_empty(), "only one warning write may be pending");
    assert_eq!(shell.screen.general.quit_warning.choice, Some(false));
    assert!(shell.screen.general.quit_warning.pending);
    saved_choice(&mut shell, 1, Update::Unsolicited);
    shell.erase_screen();
    assert!(shell.screen.general.quit_warning.pending);

    shell.apply(LinkEvent::Error {
        generation: 1,
        error: ErrorKey::SettingsRefused.into(),
    });
    saved_choice(&mut shell, 1, Update::Answer);
    shell.erase_screen();
    let refused = &shell.screen.general.quit_warning;
    assert_eq!(refused.choice, Some(false));
    assert!(!refused.pending);
    assert_eq!(
        refused.error.as_ref().map(UserError::key),
        Some(ErrorKey::SettingsRefused)
    );

    enable(&mut shell, 1);
    assert_eq!(heard.try_recv(), Ok(enable_op));
    let mut view = opted_out();
    view.warn_on_working_quit = true;
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view,
        answer: true,
    });
    shell.erase_screen();
    let confirmed = &shell.screen.general.quit_warning;
    assert_eq!(confirmed.choice, Some(true));
    assert!(!confirmed.pending);
    assert_eq!(confirmed.error, None);
    assert!(!shell.quit, "saving the setting does not quit the app");
    question(&mut shell, now);
}

#[test]
fn a_cancelled_dialogs_saved_opt_out_clears_only_the_quit_warning_refusal() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    working(&mut shell);
    let LinkEvent::Settings { view, .. } = settings_at(1, DockPosition::Center) else {
        unreachable!("settings fixture");
    };
    let refuse = |shell: &mut Shell, error: ErrorKey| {
        shell.apply(LinkEvent::Error {
            generation: 1,
            error: error.into(),
        });
        shell.apply(LinkEvent::Settings {
            generation: 1,
            view: view.clone(),
            answer: true,
        });
    };
    shell.native(
        NativeEvent::Typing(TypingEvent::Settings(
            1,
            SettingsPress::General {
                generation: 1,
                press: GeneralPress::WarnOnWorkingQuit(false),
            },
        )),
        now,
    );
    let opt_out = ControlToBrain::Settings(SettingsOp::SetWarnOnWorkingQuit(false));
    assert_eq!(heard.try_recv(), Ok(opt_out.clone()));
    refuse(&mut shell, ErrorKey::SettingsRefused);
    let refusal = Some(ErrorKey::SettingsRefused);
    assert_eq!(
        shell.prefs.quit_warning_error().map(UserError::key),
        refusal
    );

    shell.native(
        NativeEvent::Picked(Pick::Position(DockPosition::BottomLeft)),
        now,
    );
    assert_eq!(
        heard.try_recv(),
        Ok(ControlToBrain::Settings(SettingsOp::SetDockPosition(
            DockPosition::BottomLeft
        )))
    );
    let ticket = question(&mut shell, now);
    answer(&mut shell, ticket, Decision::Quit { suppress: true }, now);
    assert_eq!(asks(&mut shell), [Ask::Saving(ticket)]);
    assert_eq!(heard.try_recv(), Ok(opt_out));
    answer(&mut shell, ticket, Decision::Cancel, now);
    assert_eq!(asks(&mut shell), [Ask::Dismiss(ticket)]);
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(ticket)), now);
    refuse(&mut shell, ErrorKey::ConfigUnreadable);
    saved_choice(&mut shell, 1, Update::Unsolicited);
    assert_eq!(
        shell.prefs.quit_warning_error().map(UserError::key),
        refusal
    );
    assert!(shell.prefs.quit_warning_pending());

    saved_choice(&mut shell, 1, Update::Answer);
    shell.erase_screen();
    let warning = &shell.screen.general.quit_warning;
    assert_eq!(warning.choice, Some(false));
    assert!(!warning.pending);
    assert_eq!(
        warning.error, None,
        "the accepted opt-out retires the refusal"
    );
    assert_eq!(
        shell.prefs.notice().map(UserError::key),
        Some(ErrorKey::ConfigUnreadable)
    );
    assert!(!shell.quit, "a save receipt cannot undo Cancel");
}

#[test]
fn an_answer_at_the_save_deadline_cannot_quit_even_before_the_tick() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    working(&mut shell);
    let ticket = question(&mut shell, now);
    answer(&mut shell, ticket, Decision::Quit { suppress: true }, now);
    assert_eq!(asks(&mut shell), [Ask::Saving(ticket)]);
    assert_eq!(
        heard.try_recv(),
        Ok(ControlToBrain::Settings(SettingsOp::SetWarnOnWorkingQuit(
            false
        )))
    );
    let deadline = now + Duration::from_secs(2);
    assert!(shell.prefs.receive(Some(1), 1, opted_out(), Update::Answer));
    let confirmed = shell
        .prefs
        .take_quit_warning_answer()
        .expect("the ordered opt-out answer");
    shell.quit_warning_answered(1, confirmed, deadline);
    assert!(!shell.quit);
    shell.native(NativeEvent::Tick, deadline);
    assert_eq!(asks(&mut shell), [Ask::SaveFailed(ticket)]);
    shell.quit_warning_answered(1, confirmed, deadline + Duration::from_millis(1));
    assert!(
        !shell.quit,
        "a later answer cannot revive a failed quit attempt"
    );
    answer(
        &mut shell,
        ticket,
        Decision::Quit { suppress: true },
        deadline,
    );
    assert_eq!(
        asks(&mut shell),
        [],
        "a stale checked response cannot retry a save"
    );
    answer(&mut shell, ticket, Decision::Cancel, deadline);
    assert_eq!(asks(&mut shell), [Ask::Dismiss(ticket)]);
}

#[test]
fn a_refused_save_keeps_the_question_open_even_if_the_warning_is_already_off() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    working(&mut shell);
    let ticket = question(&mut shell, now);
    answer(&mut shell, ticket, Decision::Quit { suppress: true }, now);
    assert_eq!(asks(&mut shell), [Ask::Saving(ticket)]);
    assert_eq!(
        heard.try_recv(),
        Ok(ControlToBrain::Settings(SettingsOp::SetWarnOnWorkingQuit(
            false
        )))
    );
    shell.apply(LinkEvent::Error {
        generation: 1,
        error: ErrorKey::SettingsRefused.into(),
    });
    saved_choice(&mut shell, 1, Update::Answer);
    assert!(!shell.quit);
    assert_eq!(asks(&mut shell), [Ask::SaveFailed(ticket)]);
    answer(&mut shell, ticket, Decision::Quit { suppress: false }, now);
    assert!(shell.quit, "the user can quit without saving");
}

#[test]
fn an_unproved_withdrawal_keeps_capture_fenced_without_disabling_tray_quit() {
    let now = Instant::now();
    let (mut shell, _) = connected(now);
    working(&mut shell);
    let old = question(&mut shell, now);
    answer(&mut shell, old, Decision::Cancel, now);
    assert_eq!(asks(&mut shell), [Ask::Dismiss(old)]);
    shell.native(NativeEvent::Tray(Reply::QuestionUnproved(old)), now);
    assert!(shell.tray.blocks_capture());
    let current = question(&mut shell, now);
    assert_ne!(current, old);
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(old)), now);
    assert!(shell.tray.blocks_capture());
    answer(&mut shell, current, Decision::Quit { suppress: false }, now);
    assert!(shell.quit);
}
