use std::time::{Duration, Instant};

use kumochi_protocol::message::{
    DockPosition, ErrorKey, Phase, RunId, SettingsOp, SettingsView, ThreadId, UserError,
    WorkingTask,
};

use super::capture_tests::connected;
use super::general_tests::active_panel;
use super::tests::settings_at;
use super::tray::{Ask, Decision, MenuShows, Reply, Ticket};
use super::{
    Act, ControlToBrain, LinkEvent, NativeEvent, Next, Owed, Pick, SettingsPress, Shell,
    TypingEvent, Update,
};
use crate::platform::erase::Page;
use crate::platform::settings_view::GeneralPress;
use crate::words::catalog;
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::presence::wanted::Tab;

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
    let point = crate::platform::test_tray_anchor([1900, 1030]);
    shell.native(NativeEvent::TrayMenu(point), now);
    let ordered = asks(shell);
    let [Ask::Menu(ticket, anchor, shows)] = ordered.as_slice() else {
        panic!("one tray callback asks one native menu");
    };
    assert_eq!((*anchor, *shows), (point, MenuShows::default()));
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
fn scoped_gate_only_the_first_tray_quit_can_name_the_connected_generation() {
    let now = Instant::now();
    let open = |shell: &mut Shell| {
        shell.native(
            NativeEvent::TrayMenu(crate::platform::test_tray_anchor([1900, 1030])),
            now,
        );
        let [Ask::Menu(ticket, _, _)] = &asks(shell)[..] else {
            panic!("the tray menu opened");
        };
        Reply::MenuClosed(*ticket, Some(Pick::Quit))
    };
    let (mut shell, _) = connected(now);
    let pick = open(&mut shell);
    shell.tray_reply_for::<true>(Reply::MenuClosed(Ticket::new(0), Some(Pick::Quit)), now);
    assert!(!shell.quit);
    shell.tray_reply_for::<true>(pick, now);
    assert!(
        shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Act(Act::TrayQuit(1))))
    );
    let backstop = super::Backstop::arm(
        crate::platform::backstop::Limit::Start(now),
        Duration::from_secs(60),
        Duration::from_secs(60),
        |_| {},
    )
    .unwrap();
    let owner = super::Quit::new(backstop, Some(shell.link.clone()));
    assert!(matches!(owner.begin(), Some(super::Begun::Finish(_))));
    let Some(Owed::Act(Act::TrayQuit(1))) = shell.owed.pop() else {
        panic!("the earlier tray post is still queued");
    };
    assert!(owner.begin().is_none(), "the timer already won at the root");
    let (mut shell, _) = connected(now);
    let pick = open(&mut shell);
    assert!(matches!(shell.closed(), Some(Act::Quit)));
    shell.tray_reply_for::<true>(pick, now);
    assert!(
        !shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Act(Act::TrayQuit(_))))
    );
    let (mut shell, _) = connected(now);
    let pick = open(&mut shell);
    shell.native(NativeEvent::Picked(Pick::Quit), now);
    shell.tray_reply_for::<true>(pick, now);
    assert!(matches!(shell.owed.last(), Some(Owed::Act(Act::Quit))));
    let (mut shell, _) = connected(now);
    let pick = open(&mut shell);
    assert!(shell.link.begin_quit());
    shell.tray_reply_for::<true>(pick, now);
    assert!(!shell.quit, "the link already owns Quit");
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

/// About's Restart to update asks its own question every time, also with Quit's warning switched
/// off, and says whether a task works. Restart tells the brain, which then starts the shell that
/// installs, and quits with the act that lets a Mac's shell install once its brain has gone;
/// Later tells no one and quits nothing, and a Quit asked after it is a plain one. Without the
/// telling in `accept_tray_quit` Kumochi would quit and not open again; without the reset in
/// `ask_tray_quit` a later Quit would restart. A Restart that can't tell the brain declines the
/// Quit that joined its question; without that the system waits on it and hears no later Quit.
#[test]
fn restart_to_update_asks_first_then_tells_the_brain_and_quits() {
    use super::erase_tests::sent;

    let now = Instant::now();
    let restart = |shell: &mut Shell| {
        let press = GeneralPress::RestartToUpdate;
        let press = SettingsPress::General {
            generation: 1,
            press,
        };
        shell.native(NativeEvent::Typing(TypingEvent::Settings(1, press)), now);
    };
    let (mut shell, heard) = active_panel(now);
    restart(&mut shell);
    let [Ask::UpdateQuestion(ticket, false)] = asks(&mut shell)[..] else {
        panic!("asked first, with no task to name");
    };
    assert_eq!(sent(&heard), [], "no one is told before the answer");
    answer(&mut shell, ticket, Decision::Quit { suppress: false }, now);
    assert_eq!(sent(&heard), [ControlToBrain::RestartToUpdate]);
    assert!(shell.quit);
    let last = shell.owed.last();
    assert!(matches!(last, Some(Owed::Act(Act::Update))), "{last:?}");

    let (mut shell, heard) = active_panel(now);
    working(&mut shell);
    saved_choice(&mut shell, 1, Update::Answer);
    shell.owed.clear();
    restart(&mut shell);
    let [Ask::UpdateQuestion(later, true)] = asks(&mut shell)[..] else {
        panic!("asked first, naming the task");
    };
    answer(&mut shell, later, Decision::Cancel, now);
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(later)), now);
    assert!(!shell.quit);
    restart(&mut shell);
    let [.., Ask::UpdateQuestion(ticket, true)] = asks(&mut shell)[..] else {
        panic!("asked again");
    };
    assert_eq!(sent(&heard), [], "Later tells no one");
    answer(&mut shell, ticket, Decision::Quit { suppress: false }, now);
    assert_eq!(sent(&heard), [ControlToBrain::RestartToUpdate]);
    assert!(shell.quit);

    let (mut shell, heard) = active_panel(now);
    working(&mut shell);
    restart(&mut shell);
    let [Ask::UpdateQuestion(later, true)] = asks(&mut shell)[..] else {
        panic!("asked first, naming the task");
    };
    answer(&mut shell, later, Decision::Cancel, now);
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(later)), now);
    shell.owed.clear();
    let plain = question(&mut shell, now);
    answer(&mut shell, plain, Decision::Quit { suppress: false }, now);
    assert!(shell.quit);
    assert_eq!(sent(&heard), [], "a Quit after Later is a plain one");
    let acts = |act: fn(&Owed) -> bool| shell.owed.iter().any(act);
    assert!(acts(|owed| matches!(owed, Owed::Act(Act::Quit))));
    assert!(!acts(|owed| matches!(owed, Owed::Act(Act::Update))));

    let (mut shell, heard) = active_panel(now);
    drop(shell.end_session());
    shell.ask_restart_to_update();
    shell.advance_tray(now);
    let [.., Ask::UpdateQuestion(ticket, false)] = asks(&mut shell)[..] else {
        panic!("asked");
    };
    shell.native(NativeEvent::Picked(Pick::Quit), now);
    assert_eq!(asks(&mut shell), [], "a Quit meanwhile joins the question");
    answer(&mut shell, ticket, Decision::Quit { suppress: false }, now);
    assert!(!shell.quit, "no brain to tell, so nothing quits");
    assert_eq!(sent(&heard), []);
    let declined = [Ask::Dismiss(ticket), Ask::Declined];
    assert_eq!(asks(&mut shell), declined, "and the joined Quit hears no");
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(ticket)), now);
    assert_eq!(asks(&mut shell), [], "once");
    shell.native(NativeEvent::Picked(Pick::Quit), now);
    assert!(shell.quit, "a fresh Quit is heard, and is a plain one");
}

/// The tray's menu offers Restart to update while a newer version can be installed, and a pick
/// asks the same question About's button does. After a second failed install neither offers
/// it, and a pick from a menu that was still open then does nothing. Without the test in
/// `picked` such a pick would restart Kumochi for an install that no longer starts.
#[test]
fn the_tray_offers_restart_to_update_while_a_newer_version_can_be_installed() {
    use kumochi_protocol::message::{UpdateCheck, UpdateDownload, UpdateView};

    let now = Instant::now();
    let (mut shell, _heard) = active_panel(now);
    let tried = |shell: &mut Shell, tried| {
        shell.apply(LinkEvent::Update {
            generation: 1,
            view: UpdateView {
                automatic: true,
                checked: None,
                newer: Some("9.0.0".to_owned()),
                check: UpdateCheck::Idle,
                download: UpdateDownload::Ready,
                page: "https://example.test/get".to_owned(),
                tried,
            },
        });
        shell.owed.clear();
    };
    let pick = |shell: &mut Shell| {
        let point = crate::platform::test_tray_anchor([1900, 1030]);
        shell.native(NativeEvent::TrayMenu(point), now);
        let [Ask::Menu(ticket, _, shows)] = asks(shell)[..] else {
            panic!("the menu");
        };
        let closed = Reply::MenuClosed(ticket, Some(Pick::Update));
        shell.native(NativeEvent::Tray(closed), now);
        (shows.update, asks(shell))
    };
    assert_eq!(pick(&mut shell), (false, vec![]), "nothing newer is here");
    tried(&mut shell, 1);
    let (offered, asked) = pick(&mut shell);
    let [Ask::UpdateQuestion(ticket, false)] = asked[..] else {
        panic!("the pick asks: {asked:?}");
    };
    assert!(offered);
    answer(&mut shell, ticket, Decision::Cancel, now);
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(ticket)), now);
    tried(&mut shell, 2);
    assert_eq!(pick(&mut shell), (false, vec![]), "it waits for the next");
}

#[test]
fn reopening_during_either_quit_question_does_not_open_chat_even_after_cancel() {
    let now = Instant::now();
    for update in [false, true] {
        let (mut shell, _heard) = connected(now);
        working(&mut shell);
        let ticket = if update {
            shell.ask_restart_to_update();
            shell.native(NativeEvent::Due, now);
            let [Ask::UpdateQuestion(ticket, true)] = asks(&mut shell)[..] else {
                panic!("restart question");
            };
            ticket
        } else {
            question(&mut shell, now)
        };
        shell.native(NativeEvent::ReopenApp, now);
        answer(&mut shell, ticket, Decision::Cancel, now);
        shell.native(NativeEvent::ReopenApp, now);
        shell.native(NativeEvent::Tray(Reply::QuestionClosed(ticket)), now);
        assert!(
            !shell
                .owed
                .iter()
                .any(|o| matches!(o, Owed::Next(Next::Typing(_) | Next::TypingPlaced(..))))
        );
    }
}

#[test]
fn a_cancel_cannot_quit_or_reopen_until_that_question_withdraws() {
    let now = Instant::now();
    let (mut shell, heard) = connected(now);
    working(&mut shell);
    let old = question(&mut shell, now);
    answer(&mut shell, old, Decision::Cancel, now);
    assert_eq!(asks(&mut shell), [Ask::Dismiss(old), Ask::Declined]);
    answer(&mut shell, old, Decision::Quit { suppress: true }, now);
    shell.native(NativeEvent::Picked(Pick::Quit), now);
    assert_eq!(
        asks(&mut shell),
        [Ask::Declined],
        "a quit asked for while Cancel closes the question is declined with it"
    );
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

/// A quit `NativeShell` hears (the app menu's, Command-Q, the Dock's, a logout) is the pump's Quit:
/// `hear_quits` sends this event.
#[test]
fn a_heard_quit_asks_during_work_and_only_confirmation_ends_the_shell() {
    let now = Instant::now();
    let (mut shell, _) = connected(now);
    working(&mut shell);
    let heard = || NativeEvent::Picked(Pick::Quit);
    let ask = |shell: &mut Shell| {
        shell.native(heard(), now);
        let [Ask::Question(ticket)] = asks(shell)[..] else {
            panic!("the working task needs confirmation");
        };
        assert!(!shell.quit);
        ticket
    };
    let first = ask(&mut shell);
    answer(&mut shell, first, Decision::Cancel, now);
    assert_eq!(asks(&mut shell), [Ask::Dismiss(first), Ask::Declined]);
    shell.native(NativeEvent::Tray(Reply::QuestionUnproved(first)), now);
    assert!(!shell.quit);
    assert!(shell.tray.blocks_capture());
    let second = ask(&mut shell);
    assert_ne!(first, second);
    answer(&mut shell, second, Decision::Quit { suppress: false }, now);
    shell.native(heard(), now);
    assert!(shell.quit);
    assert_eq!(
        shell
            .owed
            .iter()
            .filter(|owed| matches!(owed, Owed::Act(Act::Quit)))
            .count(),
        1
    );
}

#[test]
fn quit_waits_for_the_matching_menu_close_and_is_not_replayed_twice() {
    let now = Instant::now();
    let (mut shell, _heard) = connected(now);
    working(&mut shell);
    let at = crate::platform::test_tray_anchor([1900, 1030]);
    let open = |shell: &mut Shell| {
        shell.native(NativeEvent::TrayMenu(at), now);
        let [Ask::Menu(ticket, _, _)] = asks(shell)[..] else {
            panic!("a menu was admitted");
        };
        ticket
    };
    let close = |ticket| NativeEvent::Tray(Reply::MenuClosed(ticket, None));
    let old = open(&mut shell);
    shell.native(close(old), now);
    let current = open(&mut shell);
    let quit = || NativeEvent::Picked(Pick::Quit);
    shell.native(quit(), now);
    shell.native(quit(), now);
    shell.native(close(old), now);
    assert_eq!(asks(&mut shell), []);
    shell.native(close(current), now);
    let [Ask::Question(ticket)] = asks(&mut shell)[..] else {
        panic!("the matching close must release exactly one quit request");
    };
    shell.native(close(current), now);
    shell.native(quit(), now);
    assert_eq!(asks(&mut shell), []);
    answer(&mut shell, ticket, Decision::Quit { suppress: true }, now);
    shell.native(quit(), now);
    assert_eq!(asks(&mut shell), [Ask::Saving(ticket)]);
    assert!(!shell.quit);
    assert!(shell.link.begin_quit());
    saved_choice(&mut shell, 1, Update::Answer);
    assert!(!shell.quit, "the late save cannot begin another quit");

    let (mut ending, _heard) = connected(now);
    working(&mut ending);
    let menu = open(&mut ending);
    ending.native(quit(), now);
    assert!(ending.link.begin_quit());
    ending.native(close(menu), now);
    ending.native(quit(), now);
    assert!(!ending.owed.iter().any(|owed| matches!(
        owed,
        Owed::Next(Next::Tray(Ask::Question(_))) | Owed::Act(Act::Quit)
    )));
    assert!(!ending.tray.blocks_capture(), "the menu ticket retired");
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
fn a_pending_quit_question_still_allows_general_from_the_confirmed_peek() {
    use super::{DockGeometry, PeekEvent, Position, TypingAsk, Visibility};

    let now = Instant::now();
    let (mut shell, heard) = super::erase_tests::placed_with_a_profile(now);
    working(&mut shell);
    let ticket = question(&mut shell, now);
    shell.native(NativeEvent::Pointer(PeekEvent::HoverEntered), now);
    assert!(shell.owed.iter().any(|owed| matches!(
        owed,
        Owed::Next(Next::Present(want)) if want.peek == Some(Visibility::Open)
    )));
    shell.native(NativeEvent::PeekClicked, now);
    assert!(
        shell.panel().is_none(),
        "the requested mask isn't confirmed"
    );
    assert!(
        !shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Typing(_))))
    );
    let open = DockGeometry::new(
        Position::Center,
        [0, 0, 1440, 900],
        1.0,
        Some(Visibility::Open),
    );
    shell.native(NativeEvent::DockPlaced(open), now);
    shell.native(NativeEvent::PeekClicked, now);
    assert!(shell.owed.iter().any(|owed| matches!(
        owed,
        Owed::Next(Next::Typing(TypingAsk::Open {
            opening: 1,
            position: Position::Center
        }))
    )));
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    let change = |shell: &mut Shell| {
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
    };
    change(&mut shell);
    assert!(heard.is_empty(), "shown alone does not admit General");
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    change(&mut shell);
    assert_eq!(
        heard.try_recv(),
        Ok(ControlToBrain::Settings(SettingsOp::SetWarnOnWorkingQuit(
            false
        )))
    );
    saved_choice(&mut shell, 1, Update::Answer);
    assert_eq!(asks(&mut shell), []);
    assert!(!shell.quit);
    answer(&mut shell, ticket, Decision::Cancel, now);
    assert_eq!(asks(&mut shell), [Ask::Dismiss(ticket), Ask::Declined]);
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
    assert_eq!(asks(&mut shell), [Ask::Dismiss(ticket), Ask::Declined]);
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
    assert_eq!(asks(&mut shell), [Ask::Dismiss(ticket), Ask::Declined]);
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
    assert_eq!(asks(&mut shell), [Ask::Dismiss(old), Ask::Declined]);
    shell.native(NativeEvent::Tray(Reply::QuestionUnproved(old)), now);
    assert!(shell.tray.blocks_capture());
    let current = question(&mut shell, now);
    assert_ne!(current, old);
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(old)), now);
    assert!(shell.tray.blocks_capture());
    answer(&mut shell, current, Decision::Quit { suppress: false }, now);
    assert!(shell.quit);
}

thread_local! {
    static GENERAL_PRESSES: std::cell::RefCell<Vec<SettingsPress>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What General's fields and tabs, as [`mounted_general`] mounted them, sent since the last look.
pub(super) fn general_presses() -> Vec<SettingsPress> {
    GENERAL_PRESSES.take()
}

pub(super) fn mounted_general(
    shell: &mut Shell,
) -> (
    nsh_core::Core<nsh_core::ApproxTextEngine>,
    async_channel::Sender<super::Screen>,
) {
    use crate::platform::erase::Screen;
    use crate::platform::settings_view::Settings;
    use crate::platform::surface_view::{Header, Mount, ViewPress, ViewState};
    use kumochi_shell_core::presence::navigation::{Navigation, Section, SettingsTarget};
    use nsh_core::element::{
        Component, Environment, IntoElement, NoEvent, Root, Scope, element_ref, spawn,
    };
    use nsh_core::{ApproxTextEngine, Core, Points, Size};

    type Initial = (Screen, async_channel::Receiver<Screen>, bool);
    thread_local! {
        static SCREEN: std::cell::Cell<Option<Initial>> = const { std::cell::Cell::new(None) };
    }
    struct General;
    impl Component for General {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let settings = Settings::new(crate::platform::shortcut_section);
            let (first, screens, window) = SCREEN.take().expect("the pump's screen");
            settings.screen.set(first);
            spawn(async move {
                while let Ok(screen) = screens.recv().await {
                    settings.screen.set(screen);
                }
            });
            let mut navigation = Navigation::default();
            navigation.settings(Some(SettingsTarget::Section(Section::General)));
            let header = Header::mounted(navigation, None);
            header.admitted.set(true);
            let state = ViewState::new();
            Mount {
                header,
                field: element_ref(),
                editor: crate::platform::box_editor::BoxEditor::new(state.editors()),
                state,
                mood: None,
                settings: Some(settings),
                window: window.then(nsh_core::element::desktop::current_window),
                dismiss_one: None,
                kumo: None,
                chat: None,
            }
            .bodies(
                |press| {
                    // General's read of the sign-in entry has its own tests.
                    if let ViewPress::Settings(press) = press
                        && !matches!(
                            press,
                            SettingsPress::General {
                                press: crate::platform::settings_view::GeneralPress::ReadLogin,
                                ..
                            }
                        )
                    {
                        GENERAL_PRESSES.with_borrow_mut(|all| all.push(press));
                    }
                },
                || {},
                || {},
            )
        }
    }
    let window = shell
        .popout()
        .is_some_and(|w| shell.window_admitted(w.generation));
    assert!(window || shell.panel().is_some_and(|p| p.activated));
    shell.erase_screen();
    let (send, screens) = async_channel::unbounded();
    SCREEN.set(Some((shell.screen.clone(), screens, window)));
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(520.0), Points(600.0)));
    core.set_content_culling(false);
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    core.set_environment(Environment {
        os: nsh_core::platform::Os::MacOs,
        ..Environment::default()
    });
    core.mount_root(&Root::of::<General>());
    (core, send)
}

fn general_button(items: &[nsh_core::MountItem], label: &str) -> Option<nsh_core::NodeId> {
    use nsh_core::{AccessibilityRole, MountItem};
    let mut node = items.iter().rev().find_map(|item| match item {
        MountItem::Text { id, text, .. } if text.text == label => Some(*id),
        _ => None,
    })?;
    loop {
        if let Some(access) = items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == node => Some(&props.accessibility),
            _ => None,
        }) && access.role == AccessibilityRole::Button
        {
            return (!access.state.disabled).then_some(node);
        }
        node = items.iter().rev().find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == node => Some(*parent),
            _ => None,
        })?;
    }
}

fn press_general_button(
    core: &mut nsh_core::Core<nsh_core::ApproxTextEngine>,
    items: &[nsh_core::MountItem],
    label: &str,
) -> (nsh_core::NodeId, SettingsPress) {
    use nsh_core::{EventKind, EventPayload, PressEvent};

    let node = general_button(items, label).unwrap_or_else(|| panic!("General is missing {label}"));
    assert!(core.component_event(
        node,
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            clicks: 1,
            ..PressEvent::default()
        })
    ));
    let [press]: [SettingsPress; 1] = GENERAL_PRESSES
        .take()
        .try_into()
        .expect("one Settings press");
    (node, press)
}

fn mounted_general_button(shell: &mut Shell, label: &str) -> SettingsPress {
    assert!(
        shell
            .panel()
            .is_some_and(|p| p.activated && p.opening.id() == 1)
    );
    let (mut core, _screens) = mounted_general(shell);
    let items = core.commit().expect("mounted General").items;
    press_general_button(&mut core, &items, label).1
}

fn taskbar_switch(items: &[nsh_core::MountItem]) -> (nsh_core::NodeId, nsh_core::Checked) {
    use nsh_core::{AccessibilityRole, MountItem};

    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.role == AccessibilityRole::Switch
                    && props.accessibility.label.as_deref() == Some("Show in the taskbar")
                    && !props.accessibility.state.disabled =>
            {
                Some((
                    *id,
                    props.accessibility.state.checked.expect("checked state"),
                ))
            }
            _ => None,
        })
        .expect("enabled taskbar switch")
}

fn press_taskbar_switch(
    shell: &mut Shell,
    core: &mut nsh_core::Core<nsh_core::ApproxTextEngine>,
    switch: nsh_core::NodeId,
    now: Instant,
) {
    use nsh_core::{EventKind, EventPayload, PressEvent};

    assert!(core.component_event(
        switch,
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            clicks: 1,
            ..PressEvent::default()
        })
    ));
    let [press]: [SettingsPress; 1] = GENERAL_PRESSES.take().try_into().expect("one switch press");
    shell.native(NativeEvent::Typing(TypingEvent::Settings(1, press)), now);
}

#[test]
fn a_restarted_general_mount_uses_the_saved_taskbar_choice() {
    use super::DockGeometry;
    use super::erase_tests::sent;
    use kumochi_shell_core::presence::geometry::{Position, peek::Visibility};
    use kumochi_shell_core::settings::TaskbarChoice;
    use nsh_core::Checked;

    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    shell.taskbar.available = true;
    let (mut core, _screens) = mounted_general(&mut shell);
    let initial = core.commit().expect("mounted General");
    let (switch, checked) = taskbar_switch(&initial.items);
    assert_eq!(checked, Checked::False);
    press_taskbar_switch(&mut shell, &mut core, switch, now);
    assert!(
        !shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Taskbar(..))))
    );

    let [ControlToBrain::Settings(SettingsOp::SetTaskbar(shown))] = sent(&heard)[..] else {
        panic!("the mounted switch sends one save for Shown");
    };
    assert!(shown);
    let LinkEvent::Settings { mut view, .. } = settings_at(1, DockPosition::Center) else {
        unreachable!("settings view");
    };
    view.show_in_taskbar = shown;
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view,
        answer: true,
    });
    assert_eq!(
        shell.prefs.saved_taskbar_choice(),
        Some(TaskbarChoice::Shown)
    );
    let saved = shell.prefs.view().expect("accepted settings").clone();
    drop(core);
    drop(shell);

    let (mut restarted, heard) = connected(now);
    restarted.taskbar.available = true;
    restarted.apply(LinkEvent::Settings {
        generation: 1,
        view: saved,
        answer: false,
    });
    assert_eq!(
        restarted
            .owed
            .iter()
            .filter_map(|owed| match owed {
                Owed::Next(Next::Taskbar(attempt, _)) => Some(attempt.choice),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [TaskbarChoice::Shown]
    );
    let geometry = DockGeometry::new(
        Position::Center,
        [0, 0, 1440, 900],
        1.0,
        Some(Visibility::Rest),
    )
    .expect("desktop fits");
    for event in [
        NativeEvent::DockPlaced(Some(geometry)),
        NativeEvent::OpenTyping,
        NativeEvent::Typing(TypingEvent::Shown(1)),
        NativeEvent::Typing(TypingEvent::Activated(1)),
    ] {
        restarted.native(event, now);
    }
    let (mut core, _screens) = mounted_general(&mut restarted);
    let initial = core.commit().expect("General remounts after restart");
    assert_eq!(taskbar_switch(&initial.items).1, Checked::True);
    assert_eq!(
        sent(&heard)
            .into_iter()
            .filter(|message| matches!(
                message,
                ControlToBrain::Settings(SettingsOp::SetTaskbar(_))
            ))
            .collect::<Vec<_>>(),
        [],
        "restarting does not save the choice again"
    );
}

#[test]
fn a_refused_taskbar_save_rolls_back_the_mounted_switch_and_shows_why() {
    use super::erase_tests::sent;
    use nsh_core::{Checked, MountItem};

    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    shell.taskbar.available = true;
    let (mut core, screens) = mounted_general(&mut shell);
    let mut items = core.commit().expect("mounted General").items;
    let (switch, checked) = taskbar_switch(&items);
    assert_eq!(checked, Checked::False);
    press_taskbar_switch(&mut shell, &mut core, switch, now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetTaskbar(true))]
    );
    let refresh = |shell: &mut Shell, core: &mut nsh_core::Core<nsh_core::ApproxTextEngine>| {
        super::settle(shell, &mut |_| {}, &mut |next| match next {
            Next::Screen(screen) => screens.try_send(*screen).expect("General is still mounted"),
            Next::Taskbar(..) => panic!("the unconfirmed save may not change the taskbar"),
            _ => {}
        });
        core.run_component_tasks();
        core.commit().expect("mounted switch changed").items
    };
    items.extend(refresh(&mut shell, &mut core));
    assert_eq!(taskbar_switch(&items), (switch, Checked::True));
    assert_eq!(
        sent(&heard),
        [ControlToBrain::ReadModel {
            request: 1,
            thread: ThreadId(1),
        }]
    );

    shell.apply(LinkEvent::Error {
        generation: 1,
        error: UserError::from(ErrorKey::SettingsRefused),
    });
    let LinkEvent::Settings { view, .. } = settings_at(1, DockPosition::Center) else {
        unreachable!("settings view");
    };
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view,
        answer: true,
    });
    let refused = refresh(&mut shell, &mut core);
    assert!(refused.iter().any(|item| matches!(
        item, MountItem::Text { text, .. } if text.text == "Couldn't save that setting. Try again."
    )));
    items.extend(refused);
    assert_eq!(taskbar_switch(&items), (switch, Checked::False));
    assert_eq!(sent(&heard), [], "rollback must not send another save");
}

#[test]
fn general_cancels_only_the_quit_ticket_its_current_host_showed() {
    use kumochi_shell_core::strings::Text;

    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    working(&mut shell);
    let send = |shell: &mut Shell, opening, press| {
        shell.native(
            NativeEvent::Typing(TypingEvent::Settings(opening, press)),
            now,
        );
    };
    let quit = mounted_general_button(&mut shell, &catalog().with_app(Text::QuitApp));
    send(&mut shell, 1, quit);
    let [Ask::Question(old)] = asks(&mut shell)[..] else {
        panic!("General asks the question");
    };
    let stale = mounted_general_button(&mut shell, "Cancel Quit");
    answer(&mut shell, old, Decision::Cancel, now);
    assert_eq!(asks(&mut shell), [Ask::Dismiss(old), Ask::Declined]);
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(old)), now);
    let current = question(&mut shell, now);
    assert_ne!(current, old);
    answer(&mut shell, current, Decision::Quit { suppress: true }, now);
    assert_eq!(asks(&mut shell), [Ask::Saving(current)]);
    assert_eq!(
        heard.try_recv(),
        Ok(ControlToBrain::Settings(SettingsOp::SetWarnOnWorkingQuit(
            false
        )))
    );

    let cancel = mounted_general_button(&mut shell, "Cancel Quit");
    let SettingsPress::General {
        generation: 1,
        press,
    } = cancel.clone()
    else {
        panic!("the displayed Settings generation");
    };
    send(&mut shell, 1, stale);
    send(&mut shell, 2, cancel.clone());
    send(
        &mut shell,
        1,
        SettingsPress::General {
            generation: 2,
            press,
        },
    );
    assert_eq!(
        asks(&mut shell),
        [],
        "stale ticket, opening or settings view"
    );
    send(&mut shell, 1, cancel.clone());
    assert_eq!(asks(&mut shell), [Ask::Dismiss(current), Ask::Declined]);
    send(&mut shell, 1, cancel.clone());
    assert_eq!(asks(&mut shell), [], "no duplicate dismissal");
    saved_choice(&mut shell, 1, Update::Answer);
    assert!(shell.tray.blocks_capture());
    assert_eq!(
        shell.prefs.view().map(|v| v.warn_on_working_quit),
        Some(false)
    );
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(current)), now);
    send(&mut shell, 1, cancel);
    assert_eq!(asks(&mut shell), []);
    assert!(!shell.tray.blocks_capture());
    assert!(!shell.quit);
    assert!(heard.is_empty());
}

#[test]
fn a_general_cancel_delivered_after_the_save_won_cannot_undo_quit() {
    let now = Instant::now();
    let (mut shell, _heard) = active_panel(now);
    working(&mut shell);
    let current = question(&mut shell, now);
    let cancel = mounted_general_button(&mut shell, "Cancel Quit");
    answer(
        &mut shell,
        current,
        Decision::Quit { suppress: true },
        Instant::now(),
    );
    assert_eq!(asks(&mut shell), [Ask::Saving(current)]);
    saved_choice(&mut shell, 1, Update::Answer);
    assert!(shell.quit);
    assert_eq!(asks(&mut shell), [Ask::Dismiss(current)]);
    shell.native(
        NativeEvent::Typing(TypingEvent::Settings(1, cancel)),
        Instant::now(),
    );
    assert!(shell.quit);
    assert_eq!(asks(&mut shell), []);
}

#[test]
fn mounted_general_offers_cancel_only_until_the_question_starts_closing() {
    use kumochi_shell_core::strings::Text;
    use nsh_core::{EventKind, MountItem};

    let now = Instant::now();
    let (mut shell, _heard) = active_panel(now);
    working(&mut shell);
    super::settle(&mut shell, &mut |_| {}, &mut |_| {});
    let (mut core, screens) = mounted_general(&mut shell);
    let mut items = core.commit().expect("mounted General").items;
    let cancel_label = |item: &MountItem| {
        matches!(item,
        MountItem::Text { text, .. } if text.text == "Cancel Quit")
    };
    assert!(!items.iter().any(cancel_label));
    let deliver = |shell: &mut Shell, press| {
        shell.native(NativeEvent::Typing(TypingEvent::Settings(1, press)), now);
        let mut requests = Vec::new();
        let mut updated = false;
        super::settle(
            shell,
            &mut |act| assert!(!matches!(act, Act::Quit)),
            &mut |next| match next {
                Next::Screen(screen) => {
                    screens.try_send(*screen).expect("General is still mounted");
                    updated = true;
                }
                Next::Tray(ask) => requests.push(ask),
                _ => {}
            },
        );
        assert!(updated, "the pump must publish the changed General screen");
        requests
    };
    let quit = catalog().with_app(Text::QuitApp);
    let (_, press) = press_general_button(&mut core, &items, &quit);
    let [Ask::Question(ticket)] = deliver(&mut shell, press)[..] else {
        panic!("General opens one question");
    };
    core.run_component_tasks();
    items.extend(core.commit().expect("General updates on Open").items);
    let (button, cancel) = press_general_button(&mut core, &items, "Cancel Quit");
    assert_eq!(
        deliver(&mut shell, cancel),
        [Ask::Dismiss(ticket), Ask::Declined]
    );
    core.run_component_tasks();
    items.extend(core.commit().expect("General updates on Closing").items);
    assert!(
        general_button(&items, "Cancel Quit")
            .is_none_or(|id| id == button && !core.listens(id, EventKind::Press)),
        "Closing must remove or disable Cancel"
    );
    assert!(shell.tray.blocks_capture());
    assert!(!shell.quit);
}

#[test]
fn general_quit_actions_hand_keyboard_focus_to_the_selected_section_only_on_activation() {
    use kumochi_shell_core::strings::Text;
    use nsh_core::desktop::WindowState;
    use nsh_core::element::Environment;
    use nsh_core::platform::{InputModality, Os};
    use nsh_core::tailwind::state::FOCUSED;
    use nsh_core::{AccessibilityRole, Command, EventKind, EventPayload, MountItem};

    #[derive(Debug)]
    enum Focus {
        SameTurn,
        Committed,
        Elsewhere,
        Blurred,
    }

    let now = Instant::now();
    let quit = catalog().with_app(Text::QuitApp);
    for (window_focused, order, handoff) in [
        (true, Focus::SameTurn, true),
        (true, Focus::Committed, true),
        (false, Focus::Committed, false),
        (true, Focus::Elsewhere, false),
        (true, Focus::Blurred, false),
    ] {
        let (mut shell, _heard) = active_panel(now);
        working(&mut shell);
        let (mut core, screens) = mounted_general(&mut shell);
        let mut window = WindowState::default();
        window.visible = true;
        window.focused = window_focused;
        core.set_environment(Environment {
            os: Os::MacOs,
            window_state: Some(window),
            ..Environment::default()
        });
        let mut items = core.commit().expect("mounted General").items;
        let tab = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.role == AccessibilityRole::Tab
                        && props.accessibility.label.as_deref() == Some("General")
                        && props.accessibility.state.selected
                        && props.focus_stop(true) =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .expect("the selected General tab takes focus");
        let focus = |items: &[MountItem]| {
            items
                .iter()
                .filter_map(|item| match item {
                    MountItem::Command {
                        id,
                        command: Command::Focus,
                    } => Some(*id),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for label in [quit.as_str(), "Cancel Quit"] {
            let button = general_button(&items, label).expect("enabled action");
            core.set_input_modality(InputModality::Keyboard);
            let target = match order {
                Focus::Elsewhere => tab,
                _ => button,
            };
            core.set_states(target, FOCUSED);
            core.component_event(target, EventKind::Focus, &EventPayload::None);
            if !matches!(order, Focus::SameTurn) {
                drop(core.commit());
            }
            if matches!(order, Focus::Blurred) {
                core.set_states(button, 0);
                core.component_event(button, EventKind::Blur, &EventPayload::None);
            }
            assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
            let immediate = core.commit().map_or_else(Vec::new, |batch| batch.items);
            let expected = handoff.then_some(tab);
            assert_eq!(focus(&immediate), expected.as_slice(), "{label}: {order:?}");
            let [press]: [SettingsPress; 1] = GENERAL_PRESSES.take().try_into().expect("one press");
            shell.native(NativeEvent::Typing(TypingEvent::Settings(1, press)), now);
            shell.erase_screen();
            screens.try_send(shell.screen.clone()).expect("live host");
            core.run_component_tasks();
            let mut update = core.commit().expect("the action changes").items;
            core.run_frame(nsh_core::time::now());
            core.run_component_tasks();
            update.extend(core.commit().map_or_else(Vec::new, |batch| batch.items));
            assert!(focus(&update).is_empty(), "no handoff on a screen update");
            assert!(!core.listens(button, EventKind::Press));
            items.extend(update);
        }
    }
}

#[test]
fn only_the_live_popout_and_current_settings_can_cancel_the_same_question() {
    use super::{LinkState, Session, Tab, WindowEvent, WindowReport};
    use kumochi_protocol::message::Incarnation;

    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    working(&mut shell);
    let ticket = question(&mut shell, now);
    let from_panel = mounted_general_button(&mut shell, "Cancel Quit");
    let window = |shell: &mut Shell, event| {
        shell.native(NativeEvent::Window(event), now);
    };
    let rendered = |shell: &mut Shell| {
        let (mut core, _screens) = mounted_general(shell);
        let items = core.commit().expect("mounted pop-out General").items;
        press_general_button(&mut core, &items, "Cancel Quit").1
    };
    window(&mut shell, WindowEvent::Open(1, Tab::Settings));
    let first = shell.popout().expect("opening pop-out").generation;
    window(&mut shell, WindowEvent::Settings(first, from_panel.clone()));
    assert_eq!(asks(&mut shell), [], "not shown yet");
    window(&mut shell, WindowEvent::Report(first, WindowReport::Shown));
    assert!(shell.window_admitted(first));
    shell.native(NativeEvent::Typing(TypingEvent::Hidden(1)), now);
    let retired = rendered(&mut shell);

    window(&mut shell, WindowEvent::Back(first, Tab::Settings));
    let next = shell.panel().expect("Back asked for a panel").opening.id();
    assert_ne!(next, 1);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(next)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(next)), now);
    window(&mut shell, WindowEvent::Report(first, WindowReport::Closed));
    assert!(
        shell
            .panel()
            .is_some_and(|p| p.activated && p.opening.id() == next)
    );
    shell.native(
        NativeEvent::Typing(TypingEvent::Settings(1, from_panel)),
        now,
    );
    assert_eq!(asks(&mut shell), [], "the first panel has retired");
    window(&mut shell, WindowEvent::Open(next, Tab::Settings));
    let current = shell.popout().expect("new pop-out").generation;
    assert_ne!(first, current);
    window(
        &mut shell,
        WindowEvent::Report(current, WindowReport::Shown),
    );
    assert!(shell.window_admitted(current));
    window(&mut shell, WindowEvent::Settings(first, retired));
    assert_eq!(asks(&mut shell), [], "the first pop-out has retired");

    let old_view = rendered(&mut shell);
    assert!(matches!(
        old_view,
        SettingsPress::General { generation: 1, .. }
    ));
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
    shell.apply(settings_at(2, DockPosition::Center));
    assert!(shell.window_admitted(current));
    window(&mut shell, WindowEvent::Settings(current, old_view));
    assert_eq!(asks(&mut shell), [], "the first settings view has retired");
    let fresh = rendered(&mut shell);
    assert!(matches!(
        fresh,
        SettingsPress::General { generation: 2, .. }
    ));
    window(&mut shell, WindowEvent::Settings(current, fresh));
    assert_eq!(asks(&mut shell), [Ask::Dismiss(ticket), Ask::Declined]);
    assert!(!shell.quit);
    assert!(heard.is_empty());
}

/// The Windows tray menu keeps the foreground for a pick that may open a window; the pump gives
/// it back for every pick that opens none, such as Settings during Welcome or a Quit with no
/// question. Mutation: never give it back, and Welcome's Settings leaves the keyboard nowhere.
#[test]
fn a_tray_pick_gives_the_foreground_back_unless_it_opens_a_window() {
    let now = Instant::now();
    let pick = |shell: &mut Shell, pick: Option<Pick>| {
        shell.owed.clear();
        shell.native(
            NativeEvent::TrayMenu(crate::platform::test_tray_anchor([1900, 1030])),
            now,
        );
        let [Ask::Menu(ticket, _, _)] = asks(shell)[..] else {
            panic!("the tray menu opened");
        };
        shell.native(NativeEvent::Tray(Reply::MenuClosed(ticket, pick)), now);
        let given_back = |owed: &Owed| matches!(owed, Owed::Next(Next::TrayGiveBack));
        let window = |owed: &Owed| matches!(owed, Owed::Next(Next::Window(_)));
        (
            shell.owed.iter().any(given_back),
            shell.owed.iter().any(window),
        )
    };
    let settings = Some(Pick::Window(Tab::Settings));
    let (mut ready, _) = connected(now);
    assert!(ready.apply(settings_at(1, DockPosition::Center)).is_none());
    assert_eq!(
        pick(&mut ready, settings),
        (false, true),
        "ready: Settings opens"
    );
    let (mut welcome, _) = connected(now);
    welcome.show(Page::Welcome(Welcome::Shortcut));
    assert_eq!(
        pick(&mut welcome, settings),
        (true, false),
        "Welcome refuses it"
    );
    for other in [
        None,
        Some(Pick::Position(DockPosition::Center)),
        Some(Pick::Quit),
    ] {
        let (mut shell, _) = connected(now);
        assert_eq!(pick(&mut shell, other), (true, false), "{other:?}");
    }
    let (mut busy, _) = connected(now);
    working(&mut busy);
    assert_eq!(
        pick(&mut busy, Some(Pick::Quit)),
        (false, false),
        "Quit asks first"
    );
}

pub(in crate::platform) fn standalone_popout_pick(finish: super::WindowEvent) -> super::WindowAsk {
    use kumochi_shell_core::presence::wanted::WindowReport;

    let unconfirmed = matches!(finish, super::WindowEvent::HideUnconfirmed(_));
    let now = Instant::now();
    let (mut shell, _) = connected(now);
    assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
    shell.native(NativeEvent::Picked(Pick::Window(Tab::Chat)), now);
    let a = shell.popout().expect("A was requested").generation;
    shell.window_event(super::WindowEvent::Report(a, WindowReport::Shown), now);
    shell.window_event(super::WindowEvent::Close(a), now);
    shell.window_event(finish, now);
    assert_eq!(shell.popout(), None, "the old intent ended");
    assert_eq!(shell.window_hiding(), unconfirmed);
    shell.owed.clear();

    shell.native(
        NativeEvent::TrayMenu(crate::platform::test_tray_anchor([1900, 1030])),
        now,
    );
    let [Ask::Menu(ticket, _, _)] = asks(&mut shell)[..] else {
        panic!("the standalone tray menu opened");
    };
    let reply = Reply::MenuClosed(ticket, Some(Pick::Window(Tab::Chat)));
    shell.native(NativeEvent::Tray(reply), now);
    let windows: Vec<_> = shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Window(ask)) => Some(ask),
            Owed::Next(Next::TrayGiveBack) => panic!("the candidate takes the handoff to dispatch"),
            _ => None,
        })
        .collect();
    let [ask] = windows.try_into().expect("one candidate");
    shell.native(NativeEvent::Tray(reply), now);
    assert!(shell.owed.is_empty(), "a replayed menu ticket owes no work");
    ask
}

#[test]
fn a_question_closed_before_its_answer_declines_the_quit_once() {
    let now = Instant::now();
    let (mut shell, _heard) = connected(now);
    working(&mut shell);
    let ticket = question(&mut shell, now);
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(ticket)), now);
    assert_eq!(asks(&mut shell), [Ask::Declined]);
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(ticket)), now);
    assert_eq!(asks(&mut shell), []);
    assert!(!shell.quit);
    let unproved = question(&mut shell, now);
    shell.native(NativeEvent::Tray(Reply::QuestionUnproved(unproved)), now);
    assert_eq!(asks(&mut shell), [Ask::Declined]);
}

#[test]
fn a_cancel_after_quit_won_declines_nothing() {
    let now = Instant::now();
    let (mut shell, _heard) = connected(now);
    working(&mut shell);
    let ticket = question(&mut shell, now);
    answer(&mut shell, ticket, Decision::Quit { suppress: false }, now);
    assert!(shell.quit);
    assert_eq!(asks(&mut shell), [Ask::Dismiss(ticket)]);
    answer(&mut shell, ticket, Decision::Cancel, now);
    shell.native(NativeEvent::Tray(Reply::QuestionClosed(ticket)), now);
    assert_eq!(asks(&mut shell), []);
}
