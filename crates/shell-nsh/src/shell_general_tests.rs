//! Settings → General's presses, from the active panel.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{
    AssistantName, ControlToBrain, DockPosition, EraseState, ErrorKey, HelpInstructions,
    Incarnation, MaxFrameRate, RunId, SettingsOp, ThreadId, ThreadOp, UserError,
};
use kumochi_shell_core::link::{LinkEvent, LinkState, Session};
use kumochi_shell_core::presence::surface::{Failure, Outcome};
use kumochi_shell_core::presence::wanted::{Front, Generation, Tab, WindowReport};
use kumochi_shell_core::runs::{EraseStatus, Models};
use kumochi_shell_core::settings::{Field, Save, TaskbarApplication, TaskbarChoice, Update};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_core::keymap::Keystroke;
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId,
    PayloadValue, PressEvent, ROOT_ID,
};

use super::erase_tests::{placed_with_a_profile, sent};
use super::tests::settings_at;
use super::tray_tests::{general_presses, mounted_general};
use super::{
    NativeEvent, Next, Op, Owed, SettingsPress, Shell, TaskbarAttempt, TaskbarRefresh, TypingEvent,
    WindowEvent,
};
use crate::platform::settings_view::{
    GeneralPress, HelpInput, LoginBusy, LoginDisplay, NameInput, TextField,
};
use crate::platform::{LoginChange, LoginState};

fn panel_press(shell: &mut Shell, generation: u64, press: GeneralPress, now: Instant) -> bool {
    let event = TypingEvent::Settings(1, SettingsPress::General { generation, press });
    let place = shell.native(NativeEvent::Typing(event), now);
    shell.erase_screen();
    place.is_some_and(|post| matches!(post.request.op, Op::Place(_)))
}

fn rename(shell: &mut Shell, generation: u64, name: &str, now: Instant) {
    let change = NameInput::Change(name.to_owned());
    panel_press(
        shell,
        generation,
        GeneralPress::Name(Field::Assistant, change),
        now,
    );
    panel_press(
        shell,
        generation,
        GeneralPress::Name(Field::Assistant, NameInput::Save),
        now,
    );
}

/// Esc in the panel's `field`, which reports it.
fn panel_escape(shell: &mut Shell, field: TextField, now: Instant) {
    let press = SettingsPress::Escape(field);
    shell.native(NativeEvent::Typing(TypingEvent::Settings(1, press)), now);
    shell.erase_screen();
}

pub(super) fn active_panel(now: Instant) -> (Shell, async_channel::Receiver<ControlToBrain>) {
    let (mut shell, heard) = placed_with_a_profile(now);
    for event in [
        NativeEvent::OpenTyping,
        NativeEvent::Typing(TypingEvent::Shown(1)),
        NativeEvent::Typing(TypingEvent::Activated(1)),
    ] {
        shell.native(event, now);
    }
    shell.erase_screen();
    shell.owed.clear();
    sent(&heard);
    (shell, heard)
}

/// A name saves when it's committed, only from the settings view it was typed on, and a refusal
/// returns the field to the saved name with the reason.
#[test]
fn general_saves_kumo_s_name_and_a_refusal_returns_to_the_saved_one() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);

    rename(&mut shell, 2, "Momo", now);
    assert_eq!(sent(&heard), [], "an older or newer settings view");
    assert_eq!(shell.screen.general.assistant.value, "Kumo");

    rename(&mut shell, 1, "Momo", now);
    let momo = AssistantName::new("Momo").expect("fixture name");
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetAssistantName(momo))]
    );
    assert_eq!(shell.screen.general.assistant.value, "Momo");
    assert_eq!(
        shell.screen.general.assistant.status.as_deref(),
        Some("Saving…")
    );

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
    let shown = &shell.screen.general.assistant;
    assert_eq!(shown.value, "Kumo", "back to the saved name");
    assert_eq!(
        shown.status.as_deref(),
        Some("Couldn't save that setting. Try again."),
        "with the reason"
    );
}

/// About's switch and Check for updates reach the brain only once it has said this copy updates
/// itself: the switch only to change it, a check only while the switch is on and none is asking,
/// and one of them at a time. A lost connection forgets what the brain said. Without the test in
/// `send_update`, a copy that doesn't update itself could send them.
#[test]
fn about_sends_the_update_switch_and_a_check_only_where_the_copy_updates_itself() {
    use kumochi_protocol::message::{UpdateCheck, UpdateView};

    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let press = |shell: &mut Shell, press| {
        panel_press(shell, 1, press, now);
        sent(&heard)
    };
    let told = |shell: &mut Shell, automatic, check| {
        shell.apply(LinkEvent::Update {
            generation: 1,
            view: UpdateView {
                automatic,
                checked: None,
                newer: None,
                check,
                download: kumochi_protocol::message::UpdateDownload::None,
                page: "https://example.test/get".to_owned(),
                tried: 0,
            },
        });
        shell.erase_screen();
    };
    let answered = |shell: &mut Shell| {
        let LinkEvent::Settings { view, .. } = settings_at(1, DockPosition::Center) else {
            unreachable!("settings_at makes a settings event")
        };
        shell.apply(LinkEvent::Settings {
            generation: 1,
            view,
            answer: true,
        });
    };
    let check = [ControlToBrain::Settings(SettingsOp::CheckForUpdates)];
    let off = [ControlToBrain::Settings(SettingsOp::SetAutoUpdate(false))];

    assert_eq!(shell.screen.update, None);
    for update in [
        GeneralPress::AutoUpdate(false),
        GeneralPress::CheckForUpdates,
    ] {
        assert_eq!(press(&mut shell, update), [], "nothing to switch or check");
    }

    told(&mut shell, true, UpdateCheck::Idle);
    assert_eq!(
        shell.screen.update.as_ref().map(|update| update.automatic),
        Some(true)
    );
    assert_eq!(
        press(&mut shell, GeneralPress::AutoUpdate(true)),
        [],
        "already on"
    );
    assert_eq!(press(&mut shell, GeneralPress::CheckForUpdates), check);
    assert_eq!(
        press(&mut shell, GeneralPress::AutoUpdate(false)),
        [],
        "one at a time"
    );
    answered(&mut shell);
    told(&mut shell, true, UpdateCheck::Running);
    assert_eq!(
        press(&mut shell, GeneralPress::CheckForUpdates),
        check,
        "the brain joins it to the one asking"
    );
    answered(&mut shell);
    told(&mut shell, true, UpdateCheck::Failed);
    assert_eq!(
        press(&mut shell, GeneralPress::CheckForUpdates),
        check,
        "Try again"
    );
    answered(&mut shell);

    assert_eq!(press(&mut shell, GeneralPress::AutoUpdate(false)), off);
    answered(&mut shell);
    told(&mut shell, false, UpdateCheck::Idle);
    assert_eq!(
        press(&mut shell, GeneralPress::CheckForUpdates),
        [],
        "the switch is off"
    );

    shell.prefs.disconnected();
    shell.erase_screen();
    assert_eq!(shell.screen.update, None, "a new brain says it again");
}

/// The help box saves its whole text like a name, and a refusal keeps the draft, with the reason,
/// so it can be retried; Esc restores the saved text.
#[test]
fn general_saves_the_help_box_and_a_refusal_keeps_the_draft_to_retry() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);

    let change = HelpInput::Change("Answer in Spanish.".to_owned());
    panel_press(&mut shell, 1, GeneralPress::Help(change), now);
    assert_eq!(shell.screen.general.help.value, "Answer in Spanish.");
    panel_press(&mut shell, 1, GeneralPress::Help(HelpInput::Save), now);
    let help = HelpInstructions::new("Answer in Spanish.").expect("valid help");
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetHelpInstructions(
            Some(help.clone())
        ))]
    );
    assert_eq!(shell.screen.general.help.status.as_deref(), Some("Saving…"));

    let LinkEvent::Settings { view, .. } = settings_at(1, DockPosition::Center) else {
        unreachable!("settings_at makes a settings event")
    };
    let mut saved = view;
    saved.help_instructions = Some(help);
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view: saved.clone(),
        answer: true,
    });
    shell.erase_screen();
    assert_eq!(shell.screen.general.help.status, None);
    assert_eq!(shell.screen.general.help.value, "Answer in Spanish.");

    panel_press(
        &mut shell,
        1,
        GeneralPress::Help(HelpInput::Change("Hola".to_owned())),
        now,
    );
    panel_press(&mut shell, 1, GeneralPress::Help(HelpInput::Save), now);
    shell.apply(LinkEvent::Error {
        generation: 1,
        error: UserError::from(ErrorKey::SettingsRefused),
    });
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view: saved.clone(),
        answer: true,
    });
    shell.erase_screen();
    let shown = &shell.screen.general.help;
    assert_eq!(shown.value, "Hola", "the refused draft stays to retry");
    assert_eq!(
        shown.status.as_deref(),
        Some("Couldn't save that setting. Try again."),
        "with the reason"
    );

    let hola = || {
        ControlToBrain::Settings(SettingsOp::SetHelpInstructions(Some(
            HelpInstructions::new("Hola").expect("valid help"),
        )))
    };
    assert_eq!(sent(&heard), [hola()], "the refused attempt went out");
    panel_press(&mut shell, 1, GeneralPress::Help(HelpInput::Save), now);
    assert_eq!(sent(&heard), [hola()], "the same draft is sent again");
    shell.apply(LinkEvent::Error {
        generation: 1,
        error: UserError::from(ErrorKey::SettingsRefused),
    });
    shell.apply(LinkEvent::Settings {
        generation: 1,
        view: saved,
        answer: true,
    });
    shell.erase_screen();
    assert_eq!(shell.screen.general.help.value, "Hola");

    panel_escape(&mut shell, TextField::Help, now);
    assert_eq!(
        shell.screen.general.help.value, "Answer in Spanish.",
        "Esc restores the saved text"
    );
}

/// One Esc in an edited name cancels the edit and keeps the panel; the next follows Esc's shared
/// order and dismisses it.
#[test]
fn one_esc_cancels_a_name_edit_and_the_next_dismisses_the_panel() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let change = NameInput::Change("Momo".to_owned());
    panel_press(
        &mut shell,
        1,
        GeneralPress::Name(Field::Assistant, change),
        now,
    );
    assert_eq!(shell.screen.general.assistant.value, "Momo");

    panel_escape(&mut shell, TextField::Name(Field::Assistant), now);
    assert_eq!(shell.screen.general.assistant.value, "Kumo");
    assert!(!shell.panel_hiding(), "the first Esc only cancels the edit");
    panel_press(
        &mut shell,
        1,
        GeneralPress::Name(Field::Assistant, NameInput::Save),
        now,
    );
    assert_eq!(
        sent(&heard),
        [],
        "leaving the field after Esc saves nothing"
    );

    shell.native(NativeEvent::Typing(TypingEvent::Escape(1)), now);
    assert!(shell.panel_hiding(), "the next Esc dismisses the panel");
}

/// Choosing the bar's position saves it and moves the dock there, as the tray's choice does.
#[test]
fn general_s_bar_position_saves_and_moves_the_dock() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    assert_eq!(
        shell.screen.general.position,
        Some(4),
        "Center, fifth in Paper's order"
    );

    assert!(!panel_press(
        &mut shell,
        2,
        GeneralPress::Position(DockPosition::TopLeft),
        now
    ));
    assert_eq!(sent(&heard), []);

    assert!(
        panel_press(
            &mut shell,
            1,
            GeneralPress::Position(DockPosition::TopLeft),
            now
        ),
        "the dock is placed at the new position"
    );
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetDockPosition(
            DockPosition::TopLeft
        ))]
    );
    assert_eq!(shell.screen.general.position, Some(0));
}

/// Quit Kumochi quits as the tray's Quit does: with no task under way, it asks nothing first.
#[test]
fn general_saves_the_max_frame_rate_and_tells_a_refusal() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let cap = MaxFrameRate::cap(60).expect("a cap");

    panel_press(&mut shell, 2, GeneralPress::FrameRate(cap), now);
    assert_eq!(sent(&heard), [], "another settings view");
    panel_press(&mut shell, 1, GeneralPress::FrameRate(cap), now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetMaxFrameRate(cap))]
    );
    let row = &shell.screen.general.frame_rate;
    assert_eq!(
        (row.choice, row.cap, row.saving),
        (Some(2), MaxFrameRate::AUTOMATIC, true),
        "drawings keep the saved cap until the answer"
    );

    let refused = UserError::from(ErrorKey::SettingsRefused);
    shell.apply(LinkEvent::Error {
        generation: 1,
        error: refused.clone(),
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
    let row = &shell.screen.general.frame_rate;
    assert_eq!(
        (row.choice, row.saving, row.error.as_ref()),
        (Some(0), false, Some(&refused))
    );
}

#[test]
fn general_tells_that_the_dock_didn_t_move() {
    let now = Instant::now();
    let (mut shell, _heard) = active_panel(now);
    let press = SettingsPress::General {
        generation: 1,
        press: GeneralPress::Position(DockPosition::TopLeft),
    };
    let event = TypingEvent::Settings(1, press);
    let place = shell
        .native(NativeEvent::Typing(event), now)
        .expect("moved");
    shell.erase_screen();
    assert!(!shell.screen.general.position_failed, "still moving");

    let failed = place.request.answer(Outcome::Failed(Failure::Os));
    shell.native(NativeEvent::Receipt(failed), now);
    shell.erase_screen();
    assert!(shell.screen.general.position_failed);
}

#[test]
fn general_s_quit_quits_like_the_tray() {
    let now = Instant::now();
    let (mut shell, _heard) = active_panel(now);
    panel_press(&mut shell, 2, GeneralPress::Quit, now);
    assert!(!shell.owed.iter().any(|owed| matches!(owed, Owed::Act(_))));
    panel_press(&mut shell, 1, GeneralPress::Quit, now);
    assert!(
        shell.owed.iter().any(|owed| matches!(owed, Owed::Act(_))),
        "the quit starts"
    );
}

#[test]
fn a_taskbar_save_refusal_does_not_appear_on_general_s_bar_position_row() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    let pair = shell.session.as_ref().map(|session| (&shell.link, session));
    let save = Save::Taskbar(TaskbarChoice::Shown);
    assert_eq!(shell.prefs.apply_save(save, pair).result, Ok(true));
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetTaskbar(true))]
    );
    shell.apply(LinkEvent::Error {
        generation: 1,
        error: UserError::from(ErrorKey::SettingsRefused),
    });
    shell.erase_screen();
    assert_eq!(shell.screen.general.position_save.error, None);
    assert_eq!(shell.prefs.taskbar_choice(), Some(TaskbarChoice::Hidden));
    assert_eq!(
        sent(&heard),
        [],
        "refusal must not send a compensating save"
    );
}

fn taskbar_view(shell: &mut Shell, generation: u64, choice: TaskbarChoice, update: Update) {
    let LinkEvent::Settings { mut view, .. } = settings_at(generation, DockPosition::Center) else {
        unreachable!("settings_at makes a settings event");
    };
    view.show_in_taskbar = choice == TaskbarChoice::Shown;
    shell.apply(LinkEvent::Settings {
        generation,
        view,
        answer: update == Update::Answer,
    });
    shell.erase_screen();
}

fn taskbar_asks(shell: &mut Shell) -> Vec<TaskbarAttempt> {
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Taskbar(attempt, _)) => Some(attempt),
            _ => None,
        })
        .collect()
}

fn taskbar_notice(shell: &Shell) -> Option<String> {
    shell
        .taskbar_display()
        .expect("available")
        .message(&Strings::english())
}

fn ask_erase(shell: &mut Shell, heard: &async_channel::Receiver<ControlToBrain>) {
    shell.delete_everything = true;
    shell.confirm_erase(shell.opening.expect("profile opening"), Models::Keep);
    assert_eq!(
        sent(heard),
        [ControlToBrain::EraseProfile {
            request: 1,
            remove_models: false,
        }]
    );
    assert_eq!(shell.erase_status(), EraseStatus::Requesting);
}

fn erase_reply(shell: &mut Shell, request: u32, state: EraseState) {
    shell.apply(LinkEvent::ProfileErase {
        generation: 1,
        request: Some(request),
        state,
        maintenance: false,
    });
}

#[test]
fn an_erase_refusal_resumes_the_confirmed_taskbar_choice_once() {
    use TaskbarChoice::Shown;
    for refusal in [EraseState::Busy, EraseState::Failed] {
        let now = Instant::now();
        let (mut shell, heard) = active_panel(now);
        shell.taskbar.available = true;
        panel_press(&mut shell, 1, GeneralPress::Taskbar(Shown), now);
        assert_eq!(
            sent(&heard),
            [ControlToBrain::Settings(SettingsOp::SetTaskbar(true))]
        );
        ask_erase(&mut shell, &heard);
        taskbar_view(&mut shell, 1, Shown, Update::Answer);
        assert_eq!(taskbar_asks(&mut shell), []);
        erase_reply(&mut shell, 2, refusal);
        assert_eq!(shell.erase_status(), EraseStatus::Requesting);
        assert_eq!(taskbar_asks(&mut shell), []);
        erase_reply(&mut shell, 1, refusal);
        let asks = taskbar_asks(&mut shell);
        assert_eq!(asks.len(), 1, "the matching refusal resumes native work");
        assert_eq!(asks[0].choice, Shown);
        erase_reply(&mut shell, 1, refusal);
        assert_eq!(taskbar_asks(&mut shell), []);
        assert_eq!(sent(&heard), []);
    }
}

#[test]
fn a_taskbar_outcome_received_during_erase_survives_its_refusal() {
    use TaskbarChoice::Shown;
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    shell.taskbar.available = true;
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    let asks = taskbar_asks(&mut shell);
    let [show] = asks.as_slice() else {
        panic!("one native apply");
    };
    ask_erase(&mut shell, &heard);
    shell.native(
        NativeEvent::Taskbar(*show, TaskbarApplication::Refused),
        now,
    );
    assert_eq!(taskbar_asks(&mut shell), []);
    erase_reply(&mut shell, 1, EraseState::Busy);
    assert_eq!(
        taskbar_notice(&shell).as_deref(),
        Some("Couldn't add to the taskbar.")
    );
    assert_eq!(shell.prefs.saved_taskbar_choice(), Some(Shown));
    assert_eq!(taskbar_asks(&mut shell), []);
    assert_eq!(sent(&heard), []);
}

#[test]
fn a_superseded_show_during_erase_does_not_settle_the_resumed_choice() {
    use TaskbarChoice::{Hidden, Shown};
    for final_choice in [Shown, Hidden] {
        let now = Instant::now();
        let (mut shell, heard) = active_panel(now);
        shell.taskbar.available = true;
        taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
        let asks = taskbar_asks(&mut shell);
        let [old_show] = asks.as_slice() else {
            panic!("one initial show");
        };
        assert_eq!(old_show.choice, Shown);

        panel_press(&mut shell, 1, GeneralPress::Taskbar(Hidden), now);
        let mut expected = vec![ControlToBrain::Settings(SettingsOp::SetTaskbar(false))];
        if final_choice == Shown {
            panel_press(&mut shell, 1, GeneralPress::Taskbar(Shown), now);
            expected.push(ControlToBrain::Settings(SettingsOp::SetTaskbar(true)));
        }
        assert_eq!(sent(&heard), expected);
        ask_erase(&mut shell, &heard);

        taskbar_view(&mut shell, 1, Hidden, Update::Answer);
        let outcome = if final_choice == Shown {
            TaskbarApplication::Refused
        } else {
            TaskbarApplication::Applied
        };
        shell.native(NativeEvent::Taskbar(*old_show, outcome), now);
        if final_choice == Shown {
            taskbar_view(&mut shell, 1, Shown, Update::Answer);
        }
        assert_eq!(shell.prefs.saved_taskbar_choice(), Some(final_choice));
        assert_eq!(taskbar_asks(&mut shell), []);

        erase_reply(&mut shell, 1, EraseState::Busy);
        let asks = taskbar_asks(&mut shell);
        let [resumed] = asks.as_slice() else {
            panic!("one current apply once erase is refused");
        };
        assert_eq!(resumed.choice, final_choice);
        assert_ne!(resumed, old_show);
        assert_eq!(taskbar_notice(&shell), None);
        erase_reply(&mut shell, 1, EraseState::Busy);
        assert_eq!(taskbar_asks(&mut shell), []);
        shell.native(
            NativeEvent::Taskbar(*resumed, TaskbarApplication::Refused),
            now,
        );
        taskbar_view(&mut shell, 1, final_choice, Update::Unsolicited);
        assert_eq!(
            taskbar_asks(&mut shell),
            [],
            "no retry of a current refusal"
        );
        assert_eq!(sent(&heard), []);
    }
}

#[test]
fn a_superseded_refresh_during_erase_reapplies_the_returning_choice() {
    use TaskbarChoice::{Hidden, Shown};

    for settled in [true, false] {
        let now = Instant::now();
        let (mut shell, heard) = active_panel(now);
        shell.taskbar.available = true;
        taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
        let [old] = taskbar_asks(&mut shell)[..] else {
            panic!("one initial show");
        };
        if settled {
            shell.native(NativeEvent::Taskbar(old, TaskbarApplication::Applied), now);
        }
        panel_press(&mut shell, 1, GeneralPress::Taskbar(Hidden), now);
        panel_press(&mut shell, 1, GeneralPress::Taskbar(Shown), now);
        assert_eq!(
            sent(&heard),
            [
                ControlToBrain::Settings(SettingsOp::SetTaskbar(false)),
                ControlToBrain::Settings(SettingsOp::SetTaskbar(true)),
            ]
        );
        ask_erase(&mut shell, &heard);
        taskbar_view(&mut shell, 1, Hidden, Update::Answer);
        shell.native(
            NativeEvent::TaskbarRefreshed(old, TaskbarRefresh::Refused),
            now,
        );
        taskbar_view(&mut shell, 1, Shown, Update::Answer);
        assert_eq!(shell.prefs.saved_taskbar_choice(), Some(Shown));
        assert_eq!(taskbar_asks(&mut shell), []);
        erase_reply(&mut shell, 1, EraseState::Busy);
        let [current] = taskbar_asks(&mut shell)[..] else {
            panic!("one fresh show after erase refusal");
        };
        assert_eq!(current.choice, Shown);
        assert_ne!(current, old);
        shell.native(
            NativeEvent::TaskbarRefreshed(old, TaskbarRefresh::Refused),
            now,
        );
        assert_eq!(taskbar_notice(&shell), None);
        shell.native(
            NativeEvent::Taskbar(current, TaskbarApplication::Refused),
            now,
        );
        assert_eq!(
            taskbar_notice(&shell).as_deref(),
            Some("Couldn't add to the taskbar.")
        );
        assert_eq!(taskbar_asks(&mut shell), []);
        assert_eq!(sent(&heard), []);
    }
}

#[test]
fn an_older_taskbar_save_answer_keeps_the_newer_unsent_warning() {
    use TaskbarChoice::{Hidden, Shown};
    let now = Instant::now();
    let (mut shell, _) = active_panel(now);
    shell.taskbar.available = true;
    let heard = shell.link.record_controls_bounded();
    let pair = shell.session.clone().expect("connected");
    let capacity = heard.capacity().expect("bounded control queue");
    assert_eq!(shell.prefs.saved_taskbar_choice(), Some(Hidden));
    panel_press(&mut shell, 1, GeneralPress::Taskbar(Shown), now);
    let filler = ControlToBrain::ThreadOp(ThreadOp::AcknowledgeDone {
        thread: ThreadId(1),
        run: RunId(1),
    });
    for _ in 1..capacity {
        assert!(shell.link.send_control(&pair, filler.clone()));
    }
    assert!(heard.is_full());

    panel_press(&mut shell, 1, GeneralPress::Taskbar(Hidden), now);
    let warning = Some("Couldn't send that change. Try again in a moment.");
    assert_eq!(taskbar_notice(&shell).as_deref(), warning);
    assert_eq!(shell.prefs.taskbar_choice(), Some(Shown));
    assert_eq!(shell.prefs.saved_taskbar_choice(), Some(Hidden));
    let mut expected = vec![ControlToBrain::Settings(SettingsOp::SetTaskbar(true))];
    expected.resize(capacity, filler);
    assert_eq!(sent(&heard), expected);

    taskbar_view(&mut shell, 1, Shown, Update::Answer);
    assert_eq!(
        shell.taskbar_display().expect("available").choice,
        Some(Shown)
    );
    assert_eq!(shell.prefs.saved_taskbar_choice(), Some(Shown));
    assert_eq!(taskbar_notice(&shell).as_deref(), warning);
    assert_eq!(sent(&heard), []);
    panel_press(&mut shell, 1, GeneralPress::Taskbar(Hidden), now);
    assert_eq!(taskbar_notice(&shell).as_deref(), Some("Saving…"));
    assert_eq!(shell.prefs.saved_taskbar_choice(), Some(Shown));
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetTaskbar(false))]
    );
}

fn refuse_taskbar_hide(shell: &mut Shell, now: Instant) {
    use TaskbarChoice::{Hidden, Shown};
    panel_press(shell, 1, GeneralPress::Taskbar(Hidden), now);
    shell.apply(LinkEvent::Error {
        generation: 1,
        error: UserError::from(ErrorKey::SettingsRefused),
    });
    taskbar_view(shell, 1, Shown, Update::Answer);
}

#[test]
fn taskbar_reports_both_relevant_failures_and_retires_the_old_choice_notice() {
    use TaskbarChoice::{Hidden, Shown};
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    shell.taskbar.available = true;
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    let asks = taskbar_asks(&mut shell);
    let [show] = asks.as_slice() else {
        panic!("one native apply");
    };
    refuse_taskbar_hide(&mut shell, now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetTaskbar(false))]
    );
    shell.native(
        NativeEvent::Taskbar(*show, TaskbarApplication::Refused),
        now,
    );
    assert_eq!(
        taskbar_notice(&shell).as_deref(),
        Some("Couldn't add to the taskbar.\nCouldn't save that setting. Try again.")
    );
    assert_eq!(shell.prefs.saved_taskbar_choice(), Some(Shown));
    taskbar_view(&mut shell, 1, Hidden, Update::Unsolicited);
    assert_eq!(taskbar_notice(&shell), None, "a different confirmed choice");
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    assert_eq!(
        taskbar_notice(&shell),
        None,
        "the retired notice stays gone"
    );
    assert_eq!(shell.screen.general.position_save.error, None);
    assert_eq!(sent(&heard), []);
}

#[test]
fn a_previous_pair_s_save_refusal_cannot_mask_the_current_taskbar_failure() {
    use TaskbarChoice::Shown;
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    shell.taskbar.available = true;
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    let asks = taskbar_asks(&mut shell);
    let [show] = asks.as_slice() else {
        panic!("one native apply on the first pair");
    };
    shell.native(
        NativeEvent::Taskbar(*show, TaskbarApplication::Applied),
        now,
    );
    refuse_taskbar_hide(&mut shell, now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetTaskbar(false))]
    );
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
    taskbar_view(&mut shell, 2, Shown, Update::Unsolicited);
    let asks = taskbar_asks(&mut shell);
    let [current] = asks.as_slice() else {
        panic!("one native apply on the new pair");
    };
    shell.native(
        NativeEvent::Taskbar(*current, TaskbarApplication::Refused),
        now,
    );
    assert_eq!(
        taskbar_notice(&shell).as_deref(),
        Some("Couldn't add to the taskbar.")
    );
    assert_eq!(shell.prefs.saved_taskbar_choice(), Some(Shown));
    shell.erase_screen();
    assert_eq!(shell.screen.general.position_save.error, None);
    assert_eq!(sent(&heard), []);
}

#[test]
fn taskbar_press_is_admitted_and_native_work_waits_for_the_saved_answer() {
    use TaskbarChoice::{Hidden, Shown};
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    shell.taskbar.available = false;
    panel_press(&mut shell, 1, GeneralPress::Taskbar(Shown), now);
    assert_eq!(sent(&heard), []);
    assert_eq!(taskbar_asks(&mut shell), []);

    shell.taskbar.available = true;
    panel_press(&mut shell, 2, GeneralPress::Taskbar(Shown), now);
    assert_eq!(sent(&heard), []);
    panel_press(&mut shell, 1, GeneralPress::Taskbar(Shown), now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetTaskbar(true))]
    );
    assert_eq!(
        shell.taskbar_display().expect("available").choice,
        Some(Shown)
    );
    assert_eq!(
        taskbar_asks(&mut shell),
        [],
        "the queued save is not durable"
    );
    taskbar_view(&mut shell, 1, Hidden, Update::Unsolicited);
    assert_eq!(taskbar_asks(&mut shell), []);

    shell.apply(LinkEvent::Error {
        generation: 1,
        error: UserError::from(ErrorKey::SettingsRefused),
    });
    taskbar_view(&mut shell, 1, Hidden, Update::Answer);
    let displayed = shell.taskbar_display().expect("available");
    assert_eq!(displayed.choice, Some(Hidden));
    assert_eq!(
        taskbar_notice(&shell).as_deref(),
        Some("Couldn't save that setting. Try again.")
    );
    assert_eq!(sent(&heard), []);
    assert_eq!(taskbar_asks(&mut shell), []);

    panel_press(&mut shell, 1, GeneralPress::Taskbar(Shown), now);
    assert_eq!(
        sent(&heard),
        [ControlToBrain::Settings(SettingsOp::SetTaskbar(true))]
    );
    taskbar_view(&mut shell, 1, Shown, Update::Answer);
    let asks = taskbar_asks(&mut shell);
    let [show] = asks.as_slice() else {
        panic!("one native apply for a committed choice");
    };
    assert_eq!(show.choice, Shown);
}

#[test]
fn a_native_taskbar_refusal_keeps_the_saved_choice_and_does_not_retry_on_snapshots() {
    use TaskbarChoice::Shown;
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    shell.taskbar.available = true;
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    let asks = taskbar_asks(&mut shell);
    let [show] = asks.as_slice() else {
        panic!("the initial saved choice is applied");
    };
    assert_eq!(show.choice, Shown);
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    assert_eq!(taskbar_asks(&mut shell), []);
    shell.native(
        NativeEvent::Taskbar(*show, TaskbarApplication::Refused),
        now,
    );
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    let displayed = shell.taskbar_display().expect("available");
    assert_eq!(displayed.choice, Some(Shown));
    assert_eq!(
        taskbar_notice(&shell).as_deref(),
        Some("Couldn't add to the taskbar.")
    );
    assert_eq!(shell.prefs.saved_taskbar_choice(), Some(Shown));
    assert_eq!(sent(&heard), []);
    assert_eq!(taskbar_asks(&mut shell), []);
}

#[test]
fn an_unconfirmed_taskbar_change_retries_on_the_next_settings_snapshot() {
    use TaskbarChoice::Shown;
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    shell.taskbar.available = true;
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    let [first] = taskbar_asks(&mut shell).try_into().expect("one apply");
    shell.native(
        NativeEvent::Taskbar(first, TaskbarApplication::Unconfirmed),
        now,
    );
    assert_eq!(
        taskbar_notice(&shell).as_deref(),
        Some("Couldn't confirm the taskbar change.")
    );
    assert_eq!(taskbar_asks(&mut shell), []);

    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    let [retry] = taskbar_asks(&mut shell).try_into().expect("one retry");
    assert_ne!(retry, first);
    assert_eq!(retry.choice, Shown);
    shell.native(
        NativeEvent::Taskbar(first, TaskbarApplication::Refused),
        now,
    );
    shell.native(
        NativeEvent::Taskbar(retry, TaskbarApplication::Applied),
        now,
    );
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    assert_eq!(taskbar_asks(&mut shell), []);
    assert_eq!(taskbar_notice(&shell), None);
    assert_eq!(sent(&heard), []);
}

#[test]
fn taskbar_coalesces_a_new_pair_and_ignores_late_receipts_and_quit() {
    use TaskbarChoice::{Hidden, Shown};
    let now = Instant::now();
    let (mut shell, _) = active_panel(now);
    shell.taskbar.available = true;
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    let asks = taskbar_asks(&mut shell);
    let [old] = asks.as_slice() else {
        panic!("the old pair's one apply");
    };
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    assert_eq!(shell.taskbar_display().expect("available").choice, None);
    shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    assert_eq!(shell.taskbar_display().expect("available").choice, None);
    taskbar_view(&mut shell, 2, Hidden, Update::Unsolicited);
    assert_eq!(
        taskbar_asks(&mut shell),
        [],
        "one outstanding native request"
    );
    shell.native(NativeEvent::Taskbar(*old, TaskbarApplication::Refused), now);
    let asks = taskbar_asks(&mut shell);
    let [new] = asks.as_slice() else {
        panic!("coalesce to the current pair's confirmed choice");
    };
    assert_eq!(new.choice, Hidden);
    assert_eq!(taskbar_notice(&shell), None);
    shell.native(
        NativeEvent::Taskbar(*new, TaskbarApplication::Unconfirmed),
        now,
    );
    shell.native(NativeEvent::Taskbar(*old, TaskbarApplication::Applied), now);
    assert_eq!(
        taskbar_notice(&shell).as_deref(),
        Some("Couldn't confirm the taskbar change.")
    );
    assert!(shell.closed().is_some());
    taskbar_view(&mut shell, 2, Shown, Update::Unsolicited);
    assert_eq!(taskbar_asks(&mut shell), []);
}

#[test]
fn taskbar_refresh_reports_loss_and_recovery_only_for_the_current_show() {
    use TaskbarChoice::Shown;
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    shell.taskbar.available = true;
    taskbar_view(&mut shell, 1, Shown, Update::Unsolicited);
    let asks = taskbar_asks(&mut shell);
    let [show] = asks.as_slice() else {
        panic!("one native show");
    };
    shell.native(
        NativeEvent::TaskbarRefreshed(*show, TaskbarRefresh::Refused),
        now,
    );
    shell.native(
        NativeEvent::Taskbar(*show, TaskbarApplication::Applied),
        now,
    );
    assert_eq!(
        taskbar_notice(&shell).as_deref(),
        Some("Couldn't add to the taskbar."),
        "a delayed initial receipt cannot erase a later native outcome"
    );
    assert_eq!(taskbar_asks(&mut shell), []);
    shell.native(
        NativeEvent::TaskbarRefreshed(*show, TaskbarRefresh::Restored),
        now,
    );
    assert_eq!(taskbar_notice(&shell), None, "the live show recovered");

    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
    taskbar_view(&mut shell, 2, Shown, Update::Unsolicited);
    let asks = taskbar_asks(&mut shell);
    let [current] = asks.as_slice() else {
        panic!("one native show on the new pair");
    };
    shell.native(
        NativeEvent::Taskbar(*current, TaskbarApplication::Refused),
        now,
    );
    shell.native(
        NativeEvent::TaskbarRefreshed(*show, TaskbarRefresh::Restored),
        now,
    );
    assert_eq!(
        taskbar_notice(&shell).as_deref(),
        Some("Couldn't add to the taskbar."),
        "a retired show's refresh cannot clear the current failure"
    );
    assert_eq!(shell.prefs.saved_taskbar_choice(), Some(Shown));
    assert_eq!(taskbar_asks(&mut shell), []);
    assert_eq!(sent(&heard), []);
}

/// The event that carries a typed name prints its length, never the name.
#[test]
fn a_typed_name_never_shows_in_the_event_s_debug() {
    const MARK: &str = "Zebra-7731";
    let event = NativeEvent::Typing(TypingEvent::Settings(
        1,
        SettingsPress::General {
            generation: 1,
            press: GeneralPress::Name(Field::User, NameInput::Change(MARK.to_owned())),
        },
    ));
    let text = format!("{event:?}");
    assert!(!text.contains(MARK), "{text}");
    assert!(
        !text
            .as_bytes()
            .windows(MARK.len())
            .any(|window| window == MARK.as_bytes()),
        "{text}"
    );
}

/// A name already saving is no edit Esc can cancel, so Esc follows the order and dismisses.
#[test]
fn esc_while_a_name_saves_dismisses_the_panel() {
    let now = Instant::now();
    let (mut shell, heard) = active_panel(now);
    rename(&mut shell, 1, "Momo", now);
    assert_eq!(sent(&heard).len(), 1, "the save is in flight");
    shell.native(NativeEvent::Typing(TypingEvent::Escape(1)), now);
    assert!(shell.panel_hiding());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Host {
    Dock,
    Window,
}

/// General mounted on the host that is up, whose presses reach the pump as that host's, as an Esc
/// there does.
struct Mounted {
    core: Core<ApproxTextEngine>,
    items: Vec<MountItem>,
    screens: async_channel::Sender<super::Screen>,
    /// What the brain heard.
    heard: async_channel::Receiver<ControlToBrain>,
    window: Option<Generation>,
    /// The text field with the focus, which alone hears its keys.
    within: Option<NodeId>,
}

const LONG_NAME: &str = "A name of more than 24 characters";
const HELP: &str = "How Kumo should help";

impl Mounted {
    /// The dock's panel, or the window it was opened as.
    fn on(host: Host, now: Instant) -> (Self, Shell) {
        let (mut shell, heard) = active_panel(now);
        let window = (host == Host::Window).then(|| {
            shell.window_event(WindowEvent::Open(1, Tab::Settings), now);
            let opened = shell.popout().expect("the window was asked").generation;
            shell.window_event(WindowEvent::Report(opened, WindowReport::Shown), now);
            assert!(shell.window_admitted(opened));
            opened
        });
        let (mut core, screens) = mounted_general(&mut shell);
        let items = core.commit().expect("mounted General").items;
        drop(general_presses());
        let mounted = Self {
            core,
            items,
            screens,
            heard,
            window,
            within: None,
        };
        (mounted, shell)
    }

    fn node(&self, name: &str, role: fn(AccessibilityRole) -> bool) -> NodeId {
        let named = |props: &nsh_core::ViewProps| {
            let access = &props.accessibility;
            access.label.as_deref() == Some(name) && role(access.role)
        };
        let found = self.items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if named(props) => Some(*id),
            _ => None,
        });
        found.unwrap_or_else(|| panic!("nothing is named {name}"))
    }

    /// The pump hears what the view sent for these events, all of them queued before it looks, and
    /// the view draws its answer.
    fn happens(&mut self, shell: &mut Shell, node: NodeId, events: &[(EventKind, EventPayload)]) {
        for (event, with) in events {
            self.core.component_event(node, *event, with);
        }
        self.core.run_component_tasks();
        for press in general_presses() {
            let event = match self.window {
                Some(window) => NativeEvent::Window(WindowEvent::Settings(window, press)),
                None => NativeEvent::Typing(TypingEvent::Settings(1, press)),
            };
            shell.native(event, Instant::now());
        }
        shell.erase_screen();
        let heard = self.screens.try_send(shell.screen.clone());
        heard.expect("General is mounted");
        self.core.run_component_tasks();
        let batch = self.core.commit().map_or_else(Vec::new, |b| b.items);
        self.items.extend(batch);
    }

    fn focus(&mut self, shell: &mut Shell, field: &str) {
        let field = self.node(field, |role| role != AccessibilityRole::Tab);
        if let Some(left) = self.within.replace(field).filter(|left| *left != field) {
            self.happens(shell, left, &[(EventKind::Blur, EventPayload::None)]);
        }
        self.happens(shell, field, &[(EventKind::Focus, EventPayload::None)]);
    }

    fn types(&mut self, shell: &mut Shell, field: &str, text: &str) {
        self.focus(shell, field);
        let field = self.node(field, |role| role != AccessibilityRole::Tab);
        self.core.input_changed(field, text, 1);
        let typed = EventPayload::Text {
            text: text.into(),
            count: 1,
            stamp: self.core.input_stamp(field),
            splice: None,
        };
        self.happens(shell, field, &[(EventKind::ChangeText, typed)]);
    }

    /// The focus goes from the field to something that isn't one.
    fn leaves(&mut self, shell: &mut Shell, field: &str) {
        let field = self.node(field, |role| role != AccessibilityRole::Tab);
        self.within = None;
        self.happens(shell, field, &[(EventKind::Blur, EventPayload::None)]);
    }

    /// Goes to a tab of the header or a section of the sidebar.
    fn goes_to(&mut self, shell: &mut Shell, tab: &str) {
        let tab = self.node(tab, |role| role == AccessibilityRole::Tab);
        let press = PressEvent::default();
        self.happens(
            shell,
            tab,
            &[(EventKind::Press, EventPayload::Press(press))],
        );
        // A field elsewhere hands its Esc to the host.
        self.within = None;
    }

    /// The host Esc was pressed in is on its way out. The panel hides as its window opens, so only
    /// the window tells for itself.
    fn dismissed(&self, shell: &Shell) -> bool {
        match self.window {
            Some(window) => !shell.window_admitted(window),
            None => shell.panel_hiding(),
        }
    }

    fn close_host(&self, shell: &mut Shell, now: Instant) {
        let close = match self.window {
            Some(window) => NativeEvent::Window(WindowEvent::Report(window, WindowReport::Closed)),
            None => NativeEvent::Typing(TypingEvent::Deactivated(1, Front::Other)),
        };
        shell.native(close, now);
        assert!(self.dismissed(shell));
    }

    /// Presses `keys` where the focus is, when a binding of the window takes them.
    fn bound(&mut self, shell: &mut Shell, keys: &str) -> bool {
        let map = self.items.iter().rev().find_map(|item| match item {
            MountItem::Keymap(map) => Some(map),
            _ => None,
        });
        let stroke = Keystroke::parse(keys, nsh_core::platform::Os::Windows).expect("a key");
        let editing = self.within.is_some();
        let Some(id) = map.and_then(|map| {
            let found = map.find_at(ROOT_ID, stroke, editing, !editing, false);
            found.fired()
        }) else {
            return false;
        };
        let id = EventPayload::Value(PayloadValue::Number(f64::from(id)));
        self.happens(shell, ROOT_ID, &[(EventKind::KeyCommand, id)]);
        true
    }

    /// Esc where the focus is, as the engine routes it: a binding that takes it comes first. Without
    /// one a field alone hears it and loses the focus, before the pump hears either; anywhere else
    /// the host hears it.
    fn esc(&mut self, shell: &mut Shell) {
        if self.bound(shell, "escape") {
            return;
        }
        if let Some(field) = self.within.take() {
            let key = EventPayload::Map(vec![("key", PayloadValue::Str("Escape".into()))]);
            let blur = (EventKind::Blur, EventPayload::None);
            self.happens(shell, field, &[(EventKind::KeyPress, key), blur]);
            return;
        }
        let event = match self.window {
            Some(window) => NativeEvent::Window(WindowEvent::Escape(window)),
            None => NativeEvent::Typing(TypingEvent::Escape(1)),
        };
        shell.native(event, Instant::now());
        shell.erase_screen();
    }
}

/// Kumo's name, the user's and the help text as General shows them.
fn shown(shell: &Shell) -> [&str; 3] {
    let general = &shell.screen.general;
    [&general.assistant, &general.user, &general.help].map(|field| field.value.as_str())
}

#[test]
fn closing_either_host_saves_instructions_before_a_late_blur() {
    let now = Instant::now();
    for host in [Host::Dock, Host::Window] {
        let (mut general, mut shell) = Mounted::on(host, now);
        general.types(&mut shell, HELP, "Answer in Spanish.");
        sent(&general.heard);
        general.close_host(&mut shell, now);
        let help = HelpInstructions::new("Answer in Spanish.").expect("valid instructions");
        assert_eq!(
            sent(&general.heard),
            [ControlToBrain::Settings(SettingsOp::SetHelpInstructions(
                Some(help)
            ))]
        );
        general.leaves(&mut shell, HELP);
        assert_eq!(sent(&general.heard), []);
    }
}

#[test]
fn invalid_or_disconnected_instructions_warn_and_only_unsent_words_retry() {
    let now = Instant::now();
    let valid = "Answer in Spanish.";
    let help = HelpInstructions::new(valid).expect("valid instructions");
    let retry = ControlToBrain::Settings(SettingsOp::SetHelpInstructions(Some(help)));
    for (instructions, expected) in [("two\u{c}lines", None), (valid, Some(retry))] {
        let (mut general, mut shell) = Mounted::on(Host::Dock, now);
        general.types(&mut shell, HELP, instructions);
        shell.apply(LinkEvent::State(LinkState::Reconnecting));
        general.close_host(&mut shell, now);
        let (_, open) = super::tests::peek_at(1.0);
        shell.native(NativeEvent::DockPlaced(Some(open)), now);
        assert!(shell.owed.iter().any(|owed| matches!(owed, Owed::Next(Next::PeekCopy(copy)) if copy.second == "Settings not saved")));
        shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
        sent(&general.heard);
        shell.apply(settings_at(2, DockPosition::Center));
        shell.apply(settings_at(2, DockPosition::Center));
        assert_eq!(sent(&general.heard), expected.as_slice());
    }
}

#[test]
fn closing_the_host_saves_or_warns_before_the_name_loses_focus() {
    let now = Instant::now();
    for host in [Host::Dock, Host::Window] {
        for name in ["Momo", LONG_NAME] {
            let (mut general, mut shell) = Mounted::on(host, now);
            general.types(&mut shell, "Kumo’s name", name);
            sent(&general.heard);
            general.close_host(&mut shell, now);
            if name == LONG_NAME {
                assert_eq!(shell.prefs.dock_notice(), Some(Text::SettingsNotSaved));
                assert_eq!(sent(&general.heard), []);
            } else {
                let name = AssistantName::new(name).expect("valid name");
                assert_eq!(
                    sent(&general.heard),
                    [ControlToBrain::Settings(SettingsOp::SetAssistantName(name))]
                );
            }
            general.leaves(&mut shell, "Kumo’s name");
            assert_eq!(sent(&general.heard), [], "the late blur");
        }
    }
}

#[test]
fn leaving_a_name_offline_warns_until_a_current_view_can_send_it_once() {
    let now = Instant::now();
    let (mut general, mut shell) = Mounted::on(Host::Dock, now);
    general.types(&mut shell, "Your name", "Marlow");
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    general.leaves(&mut shell, "Your name");
    assert_eq!(shell.prefs.dock_notice(), Some(Text::SettingsNotSaved));
    general.esc(&mut shell);
    assert!(general.dismissed(&shell));
    let (_, open) = super::tests::peek_at(1.0);
    shell.native(NativeEvent::DockPlaced(Some(open)), now);
    assert!(shell.owed.iter().any(|owed| matches!(owed, Owed::Next(Next::PeekCopy(copy)) if copy.second == "Settings not saved")));
    shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
    sent(&general.heard);
    shell.apply(settings_at(1, DockPosition::Center));
    assert_eq!(sent(&general.heard), []);
    assert_eq!(shell.prefs.dock_notice(), Some(Text::SettingsNotSaved));
    shell.apply(settings_at(2, DockPosition::Center));
    shell.apply(settings_at(2, DockPosition::Center));
    let name = kumochi_protocol::message::UserName::new("Marlow").expect("valid name");
    assert_eq!(
        sent(&general.heard),
        [ControlToBrain::Settings(SettingsOp::SetUserName(Some(
            name
        )))]
    );
    assert_eq!(shell.prefs.dock_notice(), None);
}

#[test]
fn a_failed_name_retry_keeps_the_warning_and_never_sends_a_newer_edit() {
    let now = Instant::now();
    let (mut general, mut shell) = Mounted::on(Host::Dock, now);
    general.types(&mut shell, "Kumo’s name", "Momo");
    assert!(!shell.prefs.save(Field::Assistant, |_| false));
    general.heard.close();
    shell.apply(settings_at(1, DockPosition::Center));
    assert_eq!(shell.prefs.dock_notice(), Some(Text::SettingsNotSaved));
    shell.prefs.change(Field::Assistant, "New");
    let heard = shell.link.record_controls();
    shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
    sent(&heard);
    shell.apply(settings_at(2, DockPosition::Center));
    assert_eq!(shell.prefs.dock_notice(), None);
    assert_eq!(sent(&heard), []);
}

#[test]
fn the_peek_shows_and_says_an_unsaved_name_once_after_settings_closes() {
    let now = Instant::now();
    let (mut general, mut shell) = Mounted::on(Host::Dock, now);
    general.types(&mut shell, "Kumo’s name", LONG_NAME);
    general.leaves(&mut shell, "Kumo’s name");
    general.esc(&mut shell);
    assert!(general.dismissed(&shell));
    let (_, open) = super::tests::peek_at(1.0);
    for _ in 0..2 {
        shell.native(NativeEvent::DockPlaced(Some(open)), now);
    }
    let copy = shell.owed.iter().rev().find_map(|owed| match owed {
        Owed::Next(Next::PeekCopy(copy)) => Some(copy),
        _ => None,
    });
    assert_eq!(copy.map(|c| c.second.as_str()), Some("Settings not saved"));
    let spoken: Vec<_> = shell
        .owed
        .iter()
        .filter_map(|owed| match owed {
            Owed::Next(Next::Announce(said)) => Some(said.text()),
            _ => None,
        })
        .collect();
    assert_eq!(spoken, ["Ready · Settings not saved"]);
}

/// Text General couldn't save waits there, whatever Esc does elsewhere: on another tab or another
/// section Esc dismisses the dock's panel, and leaves the window, as if there were no draft.
/// Mutation: ask only whether a draft is unsaved.
#[test]
fn esc_elsewhere_leaves_settings_drafts_as_they_were() {
    let now = Instant::now();
    for (host, place) in [Host::Dock, Host::Window]
        .into_iter()
        .flat_map(|host| ["Chat", "Tasks", "Appearance"].map(|place| (host, place)))
    {
        let (mut general, mut shell) = Mounted::on(host, now);
        general.types(&mut shell, "Kumo’s name", LONG_NAME);
        general.leaves(&mut shell, "Kumo’s name");
        general.types(&mut shell, HELP, "Hola");
        general.leaves(&mut shell, HELP);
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
        general.goes_to(&mut shell, place);
        general.esc(&mut shell);
        assert_eq!(general.dismissed(&shell), host == Host::Dock, "{place}");
        assert_eq!(shown(&shell), [LONG_NAME, "", "Hola"], "{host:?} {place}");
    }
}

/// Esc cancels the text of the field the person is in, and the next press follows the order. A draft
/// they left, for a button as for another field, stays until they're back in it. Mutations: cancel
/// every draft; let an Esc no field reports cancel one.
#[test]
fn esc_cancels_only_the_field_the_person_is_in() {
    let now = Instant::now();
    for host in [Host::Dock, Host::Window] {
        let (mut general, mut shell) = Mounted::on(host, now);
        general.types(&mut shell, "Kumo’s name", LONG_NAME);
        general.leaves(&mut shell, "Kumo’s name");
        general.esc(&mut shell);
        assert_eq!(shown(&shell), [LONG_NAME, "", ""], "{host:?}, on a button");
        assert_eq!(general.dismissed(&shell), host == Host::Dock);

        let (mut general, mut shell) = Mounted::on(host, now);
        general.types(&mut shell, "Kumo’s name", LONG_NAME);
        general.leaves(&mut shell, "Kumo’s name");
        general.types(&mut shell, "Your name", "Marlow");
        general.esc(&mut shell);
        assert_eq!(shown(&shell), [LONG_NAME, "", ""], "{host:?}");
        assert!(!general.dismissed(&shell), "the first Esc only cancels");
        general.focus(&mut shell, "Kumo’s name");
        general.esc(&mut shell);
        assert_eq!(shown(&shell), ["Kumo", "", ""], "{host:?}");
        assert!(!general.dismissed(&shell), "back in the field, Esc cancels");
        general.esc(&mut shell);
        assert_eq!(general.dismissed(&shell), host == Host::Dock);
    }
}

/// A window minimized over General's draft and brought back on another tab keeps the draft at Esc,
/// even before the field it was typed in is heard to blur. Mutations: let the host's Esc cancel a
/// draft; keep the field's Esc while General is out of view.
#[test]
fn esc_in_a_window_back_from_minimized_leaves_generals_draft() {
    let now = Instant::now();
    let (mut general, mut shell) = Mounted::on(Host::Window, now);
    general.types(&mut shell, "Kumo’s name", LONG_NAME);
    let field = general.within;
    let window = general.window.expect("General is in the window");
    shell.window_event(WindowEvent::Report(window, WindowReport::Minimized), now);
    general.goes_to(&mut shell, "Chat");
    shell.window_event(WindowEvent::Report(window, WindowReport::Shown), now);
    assert!(shell.window_admitted(window));
    general.within = field;
    for _ in 0..2 {
        general.esc(&mut shell);
        assert_eq!(shown(&shell), [LONG_NAME, "", ""]);
    }
}

/// Only plain Esc cancels: Windows reports Shift+Esc to a field as Esc, and leaves it the focus.
/// Mutation: take the field's own report of the key.
#[test]
fn shift_esc_cancels_no_edit() {
    let now = Instant::now();
    let (mut general, mut shell) = Mounted::on(Host::Window, now);
    general.types(&mut shell, "Your name", "Marlow");
    assert!(!general.bound(&mut shell, "shift+escape"));
    let field = general.within.expect("the field has the focus");
    let key = EventPayload::Map(vec![("key", PayloadValue::Str("Escape".into()))]);
    general.happens(&mut shell, field, &[(EventKind::KeyPress, key)]);
    assert_eq!(shown(&shell), ["Kumo", "Marlow", ""]);
}

/// An input method's composition ends at its own Esc, and the next is the edit's. Mutation: take Esc
/// whatever is composed.
#[test]
fn a_composition_keeps_its_esc() {
    let now = Instant::now();
    let (mut general, mut shell) = Mounted::on(Host::Window, now);
    general.types(&mut shell, "Your name", "Marlow");
    let field = general.within.expect("the field has the focus");
    for composing in [true, false] {
        let event = EventPayload::Map(vec![
            ("composing", PayloadValue::Bool(composing)),
            ("text", PayloadValue::Str(String::new())),
        ]);
        general.happens(&mut shell, field, &[(EventKind::CompositionChange, event)]);
        assert_eq!(general.bound(&mut shell, "escape"), !composing);
    }
    assert_eq!(shown(&shell), ["Kumo", "", ""]);
}

/// A field left in the middle of a composition, whose end nobody reported, doesn't keep the next
/// field's Esc from cancelling its edit. Mutation: clear the composition only when its end is told.
#[test]
fn a_composition_cut_by_leaving_its_field_keeps_no_esc() {
    let now = Instant::now();
    for (left, next) in [
        ("Kumo’s name", "Your name"),
        ("Your name", HELP),
        (HELP, "Kumo’s name"),
    ] {
        let (mut general, mut shell) = Mounted::on(Host::Window, now);
        general.focus(&mut shell, left);
        let field = general.within.expect("the field has the focus");
        let event = EventPayload::Map(vec![
            ("composing", PayloadValue::Bool(true)),
            ("text", PayloadValue::Str("に".into())),
        ]);
        general.happens(&mut shell, field, &[(EventKind::CompositionChange, event)]);
        general.types(&mut shell, next, "Marlow");
        general.esc(&mut shell);
        assert_eq!(shown(&shell), ["Kumo", "", ""], "{next}");
    }
}

/// Words Esc cancelled aren't saved by the Ctrl+Tab behind it, which leaves the field. Mutation:
/// leave General's Esc to the engine, whose blur saves them.
#[test]
fn ctrl_tab_after_esc_saves_no_cancelled_words() {
    let now = Instant::now();
    for host in [Host::Dock, Host::Window] {
        let (mut general, mut shell) = Mounted::on(host, now);
        general.types(&mut shell, "Your name", "Marlow");
        general.esc(&mut shell);
        assert!(general.bound(&mut shell, "ctrl+tab"), "{host:?}");
        assert_eq!(sent(&general.heard), [], "{host:?}");
        assert_eq!(shown(&shell), ["Kumo", "", ""], "{host:?}");
    }
}

/// An Esc in another app that Kumochi took for a spoken answer, and heard only once that had ended,
/// has nothing to stop and leaves the window's edit alone. Mutation: let an Esc no field reports
/// cancel a draft.
#[test]
fn an_esc_from_another_app_never_cancels_an_edit() {
    use super::tests::escape::{speak, speaker_stops};
    use kumochi_shell_core::escape::SpeechEscapeOwner;

    let now = Instant::now();
    let (mut general, mut shell) = Mounted::on(Host::Window, now);
    general.types(&mut shell, "Kumo’s name", LONG_NAME);
    general.leaves(&mut shell, "Kumo’s name");
    let ends = Instant::now() + Duration::from_secs(5);
    speak(&shell, Some((5, ends)));
    shell.native(NativeEvent::Tick, Instant::now());
    speak(&shell, None);
    shell.key_escape(SpeechEscapeOwner::Outside, ends + Duration::from_millis(1));
    shell.erase_screen();
    assert_eq!(speaker_stops(&shell), []);
    assert_eq!(shown(&shell), [LONG_NAME, "", ""]);
}

/// An answer still being read aloud after its run ended stops first, and the edit stays for the
/// next Esc, with the focus. Mutations: let an edit take the press before the host says what moves;
/// leave General's Esc to the engine.
#[test]
fn esc_stops_a_spoken_tail_before_it_cancels_a_settings_edit() {
    use super::tests::escape::{speak, speaker_stops};

    let now = Instant::now();
    for host in [Host::Dock, Host::Window] {
        let (mut general, mut shell) = Mounted::on(host, now);
        general.types(&mut shell, HELP, "Hola");
        speak(&shell, Some((5, Instant::now() + Duration::from_secs(5))));
        shell.native(NativeEvent::Tick, Instant::now());
        general.esc(&mut shell);
        assert_eq!(speaker_stops(&shell), [(RunId(5), true)], "{host:?}");
        assert_eq!(shown(&shell), ["Kumo", "", "Hola"], "{host:?}");
        speak(&shell, None);
        shell.native(NativeEvent::Tick, Instant::now());
        general.esc(&mut shell);
        assert_eq!(shown(&shell), ["Kumo", "", ""], "{host:?}");
        assert!(!general.dismissed(&shell), "{host:?}");
    }
}

/// What General's sign-in row asked of the root since the last look: `None` reads the entry.
fn login_asks(shell: &mut Shell) -> Vec<Option<LoginChange>> {
    let asks = shell.owed.drain(..).filter_map(|owed| match owed {
        Owed::Next(Next::Login(change)) => Some(change),
        _ => None,
    });
    asks.collect()
}

/// Open when Windows starts reads the system's entry when General shows and changes it only once
/// it's read, from the settings view it was pressed on, one system call at a time. The entry read
/// back is the row's state: a refusal returns it with the reason, a failed read says so, and a
/// Startup apps choice can't be switched either way. A system that keeps no entry asks nothing.
/// Mutations: ask while busy; skip the admission; change from a Startup apps choice; keep the
/// refusal through a new change; keep a failed read through a good one.
#[test]
fn open_at_login_follows_the_system_s_entry() {
    let now = Instant::now();
    let (mut shell, _heard) = active_panel(now);
    let press = |shell: &mut Shell, generation, press| {
        panel_press(shell, generation, press, now);
        login_asks(shell)
    };
    let read = GeneralPress::ReadLogin;
    let on = GeneralPress::OpenAtLogin(true);
    let off = GeneralPress::OpenAtLogin(false);
    let read_back = |shell: &mut Shell, state, refused| {
        shell.native(NativeEvent::Login(state, refused), now);
        shell.erase_screen();
        shell.screen.general.login
    };
    shell.login.offered = false;
    assert_eq!(press(&mut shell, 1, read.clone()), [], "no entry here");
    read_back(&mut shell, Some(LoginState::Off), false);
    assert_eq!(press(&mut shell, 1, on.clone()), [], "no entry here");

    shell.login = LoginDisplay {
        offered: true,
        ..LoginDisplay::default()
    };
    assert_eq!(press(&mut shell, 1, on.clone()), [], "not read yet");
    assert_eq!(press(&mut shell, 1, read.clone()), [None]);
    assert_eq!(press(&mut shell, 1, read.clone()), [], "one read at a time");
    let shown = read_back(&mut shell, None, false);
    assert_eq!((shown.state, shown.busy, shown.unread), (None, None, true));
    assert_eq!(press(&mut shell, 1, read.clone()), [None], "read again");
    let shown = read_back(&mut shell, Some(LoginState::Off), false);
    assert_eq!(
        (shown.state, shown.busy, shown.unread),
        (Some(LoginState::Off), None, false)
    );

    assert_eq!(press(&mut shell, 1, read.clone()), [None]);
    assert_eq!(press(&mut shell, 1, on.clone()), [], "still reading");
    assert_eq!(shell.screen.general.login.busy, Some(LoginBusy::Reading));
    read_back(&mut shell, Some(LoginState::Off), false);

    assert_eq!(
        press(&mut shell, 2, on.clone()),
        [],
        "another settings view"
    );
    assert_eq!(press(&mut shell, 1, off.clone()), [], "already off");
    assert_eq!(press(&mut shell, 1, on.clone()), [Some(LoginChange::On)]);
    assert_eq!(shell.screen.general.login.busy, Some(LoginBusy::Changing));
    assert_eq!(press(&mut shell, 1, on.clone()), [], "one change at a time");
    assert_eq!(
        press(&mut shell, 1, read.clone()),
        [],
        "nor a read during one"
    );
    let shown = read_back(&mut shell, Some(LoginState::Off), true);
    assert_eq!(
        (shown.state, shown.busy, shown.refused),
        (Some(LoginState::Off), None, true),
        "back to the entry, with the reason"
    );
    assert_eq!(press(&mut shell, 1, on.clone()), [Some(LoginChange::On)]);
    assert!(!shell.screen.general.login.refused, "a new try");
    let shown = read_back(&mut shell, Some(LoginState::On), false);
    assert_eq!((shown.state, shown.refused), (Some(LoginState::On), false));

    assert_eq!(
        press(&mut shell, 1, read),
        [None],
        "Startup apps may have changed it"
    );
    read_back(&mut shell, Some(LoginState::OffInStartupApps), false);
    assert_eq!(
        press(&mut shell, 1, on),
        [],
        "only the user turns it back on there"
    );
    assert_eq!(press(&mut shell, 1, off), [], "nor off: it is off");
}
