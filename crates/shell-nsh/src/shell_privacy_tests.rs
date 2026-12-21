//! Settings → Privacy's presses, from the active panel, and what a Clear of Kumo's chat came to.

use std::time::Instant;

use kumochi_protocol::message::Incarnation;
use kumochi_protocol::message::{
    ClearChatOutcome, ControlToBrain, DockPosition, EraseState, ErrorKey, GestureId, RunId,
    SettingsOp, ThreadId, UserError,
};
use kumochi_shell_core::link::{LinkEvent, LinkState, Session};
use kumochi_shell_core::runs::Models;
use kumochi_shell_core::strings::Text;

use super::erase_tests::sent;
use super::general_tests::active_panel;
use super::hold::tests::{ready_on, thinking_in_chat};
use super::tests::settings_at;
use super::{NativeEvent, Next, Owed, SettingsPress, Shell, TypingEvent};
use crate::platform::settings_view::PrivacyPress;

fn press(shell: &mut Shell, generation: u64, press: PrivacyPress, now: Instant) {
    let press = SettingsPress::Privacy { generation, press };
    shell.native(NativeEvent::Typing(TypingEvent::Settings(1, press)), now);
    shell.erase_screen();
}

fn cleared(shell: &mut Shell, generation: u64, request: u32, outcome: ClearChatOutcome) {
    shell.apply(LinkEvent::MainChatCleared {
        generation,
        request,
        thread: ThreadId(1),
        outcome,
    });
    shell.erase_screen();
}

fn clear(request: u32) -> ControlToBrain {
    ControlToBrain::ClearMainChat {
        request,
        after_turns: 0,
    }
}

#[test]
fn clear_and_erase_leave_no_held_words_to_recover_on_loss() {
    for erase in [false, true] {
        let now = Instant::now();
        let (mut shell, heard) = ready_on(active_panel(now), settings_at(1, DockPosition::Center));
        thinking_in_chat(&mut shell);
        shell.hold.state.words(1, GestureId(1), "held words".into());
        sent(&heard);
        let opening = shell.opening.expect("the visit's opening");
        if erase {
            shell.native(
                NativeEvent::Typing(TypingEvent::Settings(
                    1,
                    SettingsPress::ConfirmErase {
                        opening,
                        models: Models::Keep,
                    },
                )),
                now,
            );
            assert!(matches!(
                sent(&heard).as_slice(),
                [ControlToBrain::EraseProfile { request: 1, .. }]
            ));
            shell.apply(LinkEvent::ProfileErase {
                generation: 1,
                request: Some(1),
                state: EraseState::Restarting,
                maintenance: false,
            });
        } else {
            press(&mut shell, 1, PrivacyPress::ClearChat { opening }, now);
            assert_eq!(sent(&heard), [clear(1)]);
            cleared(
                &mut shell,
                1,
                1,
                ClearChatOutcome::CleanupPending {
                    last_run: Some(RunId(5)),
                },
            );
        }
        shell.apply(LinkEvent::State(LinkState::Reconnecting));
        assert_eq!(shell.hold.state.lost, None, "erase={erase}");
    }
}

/// The screen switch saves only from the settings view it was pressed on, takes no second press
/// while its save is in flight, and a refusal returns it to the saved choice with the reason. A
/// send the link can't take says so and keeps the saved choice; a disconnect forgets the attempt
/// and the choice, and a retry after reconnecting saves Off.
#[test]
fn privacy_s_screen_switch_saves_once_and_a_refusal_returns_it() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let switch = |shell: &mut Shell, generation, on| {
        press(shell, generation, PrivacyPress::ShowScreen(on), now);
    };
    assert_eq!(shell.screen.privacy.show_screen.choice, Some(true));

    switch(&mut shell, 2, false);
    assert_eq!(sent(&heard), [], "an older or newer settings view");
    assert_eq!(shell.screen.privacy.show_screen.choice, Some(true));

    // The link can't take the save: an actual failed attempt, so the row says so, and the
    // switch stays on the saved choice rather than the one pressed.
    shell.session.as_ref().expect("connected").close();
    switch(&mut shell, 1, false);
    assert_eq!(sent(&heard), []);
    let shown = &shell.screen.privacy.show_screen;
    assert_eq!((shown.choice, shown.pending), (Some(true), false));
    assert_eq!(shown.send_error, Some(Text::SettingsUnavailable));

    // A disconnect drops the failed attempt and the saved choice with the view.
    shell.apply(LinkEvent::State(LinkState::Connecting));
    shell.erase_screen();
    let shown = &shell.screen.privacy.show_screen;
    assert_eq!((shown.choice, shown.send_error), (None, None));

    // Reconnected: the save goes, and only one at a time.
    shell.session = Some(Session::detached(1, Incarnation(1)));
    shell.apply(settings_at(1, DockPosition::Center));
    switch(&mut shell, 1, false);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetShowScreen(false))]
    );
    let shown = &shell.screen.privacy.show_screen;
    assert_eq!((shown.choice, shown.pending), (Some(false), true));

    switch(&mut shell, 1, true);
    assert_eq!(sent(&heard), [], "one save at a time");

    shell.apply(LinkEvent::Error {
        generation: 1,
        error: UserError::from(ErrorKey::SettingsRefused),
    });
    let LinkEvent::Settings { view, .. } = settings_at(1, DockPosition::Center) else {
        unreachable!("settings_at makes a settings event")
    };
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view,
        answer: true,
    });
    shell.erase_screen();
    let shown = &shell.screen.privacy.show_screen;
    assert_eq!(
        (shown.choice, shown.pending),
        (Some(true), false),
        "back to the saved choice"
    );
    assert_eq!(
        shown.error,
        Some(UserError::from(ErrorKey::SettingsRefused)),
        "with the reason"
    );

    // A retry the brain saves clears the reason and shows Off.
    switch(&mut shell, 1, false);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetShowScreen(false))]
    );
    let LinkEvent::Settings { mut view, .. } = settings_at(1, DockPosition::Center) else {
        unreachable!("settings_at makes a settings event")
    };
    view.show_screen = false;
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view,
        answer: true,
    });
    shell.erase_screen();
    let shown = &shell.screen.privacy.show_screen;
    assert_eq!(
        (shown.choice, shown.pending, shown.send_error),
        (Some(false), false, None)
    );
    assert_eq!(shown.error, None);
}

/// Clear sends once, only under the opening its question was asked in, and reads Clearing… until
/// the brain answers. A committed Clear says so; an answer for another request or connection
/// changes nothing, and the next Settings visit drops the line.
#[test]
fn clear_sends_under_its_opening_and_says_what_it_came_to() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let opening = shell.opening.expect("the visit's opening");

    press(
        &mut shell,
        1,
        PrivacyPress::ClearChat {
            opening: opening - 1,
        },
        now,
    );
    press(&mut shell, 2, PrivacyPress::ClearChat { opening }, now);
    assert_eq!(
        sent(&heard),
        [],
        "an older opening, or another settings view"
    );
    assert!(!shell.screen.privacy.clearing);

    press(&mut shell, 1, PrivacyPress::ClearChat { opening }, now);
    assert_eq!(sent(&heard), [clear(1)]);
    assert_eq!(
        (
            shell.screen.privacy.clearing,
            shell.screen.privacy.clear_said
        ),
        (true, None)
    );
    press(&mut shell, 1, PrivacyPress::ClearChat { opening }, now);
    assert_eq!(sent(&heard), [], "its opening is spent");

    cleared(&mut shell, 2, 1, ClearChatOutcome::Failed);
    cleared(&mut shell, 1, 2, ClearChatOutcome::Failed);
    assert!(shell.screen.privacy.clearing, "not this Clear's answer");

    let last_run = Some(RunId(1));
    cleared(
        &mut shell,
        1,
        1,
        ClearChatOutcome::CleanupPending { last_run },
    );
    assert_eq!(
        (
            shell.screen.privacy.clearing,
            shell.screen.privacy.clear_said
        ),
        (false, Some(Text::ClearChatDone))
    );
    cleared(&mut shell, 1, 1, ClearChatOutcome::Complete);
    assert_eq!(shell.screen.privacy.clear_said, Some(Text::ClearChatDone));
    press(&mut shell, 1, PrivacyPress::ClearChat { opening }, now);
    assert_eq!(sent(&heard), [], "its opening stays spent once answered");

    shell.issue_opening();
    shell.erase_screen();
    assert_eq!(shell.screen.privacy.clear_said, None, "a new visit");
}

/// A host without a purge commits the clear, then says the old copies can't be removed. A
/// later completion has nothing left to claim.
#[test]
fn an_unsupported_cleanup_says_the_old_copies_stay() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let opening = shell.opening.expect("the visit's opening");
    press(&mut shell, 1, PrivacyPress::ClearChat { opening }, now);
    assert_eq!(sent(&heard), [clear(1)]);
    cleared(
        &mut shell,
        1,
        1,
        ClearChatOutcome::CleanupPending {
            last_run: Some(RunId(1)),
        },
    );
    assert_eq!(shell.screen.privacy.clear_said, Some(Text::ClearChatDone));
    cleared(&mut shell, 1, 1, ClearChatOutcome::CleanupUnsupported);
    assert_eq!(
        shell.screen.privacy.clear_said,
        Some(Text::ClearChatRemnantsStay)
    );
    cleared(&mut shell, 1, 1, ClearChatOutcome::Complete);
    assert_eq!(
        shell.screen.privacy.clear_said,
        Some(Text::ClearChatRemnantsStay),
        "a late completion doesn't undo the answer that cleanup couldn't run"
    );
}

/// A clear that committed but still owed cleanup doesn't overwrite a newer refusal's line when
/// its disk answer arrives late.
#[test]
fn an_old_cleanup_answer_doesnt_overwrite_a_newer_refusal() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let opening = shell.opening.expect("the visit's opening");
    press(&mut shell, 1, PrivacyPress::ClearChat { opening }, now);
    assert_eq!(sent(&heard), [clear(1)]);
    cleared(
        &mut shell,
        1,
        1,
        ClearChatOutcome::CleanupPending { last_run: None },
    );
    assert_eq!(shell.screen.privacy.clear_said, Some(Text::ClearChatDone));

    shell.issue_opening();
    let opening = shell.opening.expect("a new opening");
    press(&mut shell, 1, PrivacyPress::ClearChat { opening }, now);
    assert_eq!(sent(&heard), [clear(2)]);
    cleared(&mut shell, 1, 2, ClearChatOutcome::Busy);
    assert_eq!(shell.screen.privacy.clear_said, Some(Text::ClearChatBusy));
    cleared(&mut shell, 1, 1, ClearChatOutcome::CleanupUnsupported);
    assert_eq!(
        shell.screen.privacy.clear_said,
        Some(Text::ClearChatBusy),
        "the older cleanup doesn't overwrite the newer refusal"
    );
}

/// The brain's purge debt shows on Privacy, follows its updates, and another connection's
/// readout is refused.
#[test]
fn history_cleanup_debt_is_shown_until_cleanup_runs() {
    let now = Instant::now();
    let (mut shell, _) = active_panel(now);
    let heard = |shell: &mut Shell, generation, pending| {
        shell.apply(LinkEvent::HistoryCleanupPending {
            generation,
            pending,
        });
        shell.erase_screen();
        shell.screen.privacy.cleanup_pending
    };
    assert_eq!(
        shell.screen.privacy.cleanup_pending, None,
        "before any report"
    );
    assert_eq!(heard(&mut shell, 1, true), Some(true));
    assert_eq!(heard(&mut shell, 1, false), Some(false));
    assert_eq!(
        heard(&mut shell, 2, true),
        Some(false),
        "another connection's readout"
    );
}

/// A Clear the brain turns down, or one with no connection to go to, deletes nothing and says why;
/// the next Clear can still go.
#[test]
fn a_refused_clear_says_why_and_the_next_one_can_go() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let current = |shell: &Shell| shell.opening.expect("the visit's opening");

    let opening = current(&shell);
    press(&mut shell, 1, PrivacyPress::ClearChat { opening }, now);
    assert_eq!(sent(&heard), [clear(1)]);
    cleared(&mut shell, 1, 1, ClearChatOutcome::Busy);
    assert_eq!(
        (
            shell.screen.privacy.clearing,
            shell.screen.privacy.clear_said
        ),
        (false, Some(Text::ClearChatBusy))
    );

    let opening = current(&shell);
    press(&mut shell, 1, PrivacyPress::ClearChat { opening }, now);
    assert_eq!(sent(&heard), [clear(2)]);
    cleared(&mut shell, 1, 2, ClearChatOutcome::Failed);
    assert_eq!(shell.screen.privacy.clear_said, Some(Text::ClearChatFailed));
}

/// A Clear still waiting when its connection goes reads as never answered: the next connection
/// shows no Clearing…, and a late reply from the old one changes nothing and grants nothing.
#[test]
fn a_reconnect_drops_a_waiting_clear_and_its_late_reply() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let opening = shell.opening.expect("the visit's opening");
    press(&mut shell, 1, PrivacyPress::ClearChat { opening }, now);
    assert_eq!(sent(&heard), [clear(1)]);
    let pair = Session::detached(2, Incarnation(1));
    shell.apply(LinkEvent::Connected(pair.clone()));
    shell.apply(settings_at(2, DockPosition::Center));
    shell.erase_screen();
    assert!(!shell.screen.privacy.clearing);

    let last_run = Some(RunId(1));
    cleared(
        &mut shell,
        1,
        1,
        ClearChatOutcome::CleanupPending { last_run },
    );
    assert_eq!(
        (
            shell.screen.privacy.clearing,
            shell.screen.privacy.clear_said
        ),
        (false, None)
    );
    assert_eq!(pair.granted(), 0);
}

/// While Delete everything is asked, Clear sends nothing.
#[test]
fn clear_sends_nothing_while_an_erase_is_asked() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let opening = shell.opening.expect("the visit's opening");
    let erase = SettingsPress::ConfirmErase {
        opening,
        models: Models::Keep,
    };
    shell.native(NativeEvent::Typing(TypingEvent::Settings(1, erase)), now);
    assert!(matches!(
        sent(&heard).as_slice(),
        [ControlToBrain::EraseProfile { .. }]
    ));
    let opening = shell.opening.expect("a new opening");
    press(&mut shell, 1, PrivacyPress::ClearChat { opening }, now);
    assert_eq!(sent(&heard), []);
    assert!(!shell.screen.privacy.clearing);
}

/// Open folder asks the root to open the profile's folder, only from the settings view it was
/// pressed on; a failure shows until the next press or Settings visit. Mutations: skip the
/// admission; keep the failure through a new press.
#[test]
fn open_folder_asks_once_and_a_failure_shows_until_the_next_try() {
    let now = Instant::now();
    let (mut shell, _heard) = active_panel(now);
    let opens = |shell: &mut Shell, generation| {
        shell.owed.clear();
        press(shell, generation, PrivacyPress::OpenFolder, now);
        let asked = shell.owed.iter();
        asked
            .filter(|owed| matches!(owed, Owed::Next(Next::ProfileFolder)))
            .count()
    };
    assert_eq!(opens(&mut shell, 2), 0, "another settings view");
    assert_eq!(opens(&mut shell, 1), 1);

    shell.native(NativeEvent::ProfileFolderFailed, now);
    shell.erase_screen();
    assert!(shell.screen.privacy.folder_failed);
    assert_eq!(opens(&mut shell, 1), 1);
    assert!(!shell.screen.privacy.folder_failed, "a new try");

    shell.native(NativeEvent::ProfileFolderFailed, now);
    shell.issue_opening();
    shell.erase_screen();
    assert!(!shell.screen.privacy.folder_failed, "a new visit");
}
