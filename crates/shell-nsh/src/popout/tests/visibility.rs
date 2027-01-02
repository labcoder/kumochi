use std::time::SystemTime;

use kumochi_shell_core::presence::navigation::{Row, SettingsTarget};
use kumochi_shell_core::presence::wanted::{Live, PanelReport};
use nsh_core::{MountBatch, desktop::WindowCloseCause};

use super::*;

type MountedCore = Core<crate::platform::TextEngine>;

fn park() -> (MountedCore, SlotChannels, NodeId) {
    let (mut core, (actions, reports), id, _readback) = mounted_hiding_popout();
    let a = generation();
    slot_turn(&mut core, &actions, move |popout| {
        popout.finish_hide(a, true);
    });
    let parked = WindowEvent::Report(a, WindowReport::Closed);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(event)) if event == parked
    ));
    (core, (actions, reports), id)
}

/// The marker read in `batch`, and the windows it asked to show without the keyboard (`shown`)
/// and to focus (`focused`), both before that read.
fn sample(batch: Option<MountBatch>, shown: &[NodeId], focused: &[NodeId]) -> (NodeId, u64) {
    let mut asked = (Vec::new(), Vec::new());
    let mut probe = None;
    for item in batch.expect("mounted commands").items {
        match item {
            MountItem::Command {
                id,
                command: Command::Desktop(command),
            } => {
                assert!(!matches!(*command, DesktopCommand::OpenWindow(_)));
                match *command {
                    DesktopCommand::Request(WindowRequest::Show) => asked.0.push(id),
                    DesktopCommand::Request(WindowRequest::Focus) => asked.1.push(id),
                    _ => continue,
                }
                assert!(
                    probe.is_none(),
                    "the window request must precede the marker read"
                );
            }
            MountItem::Command {
                id,
                command: Command::Native { name, args },
            } if name.as_ref() == SAMPLE => {
                assert!(
                    probe
                        .replace((id, args.as_u64().expect("the request serial")))
                        .is_none()
                );
            }
            _ => {}
        }
    }
    assert_eq!((asked.0.as_slice(), asked.1.as_slice()), (shown, focused));
    probe.expect("the mounted Popout marker was asked")
}

fn native_state(core: &mut MountedCore, host: NodeId, update: impl FnOnce(&mut WindowState)) {
    let bounds = rect(100.0, 80.0, 920.0, 720.0);
    let mut state = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
    update(&mut state);
    core.component_event(
        host,
        EventKind::Window,
        &EventPayload::Window(Box::new(NativeWindowEvent::State(Box::new(state)))),
    );
}

fn reply(core: &mut MountedCore, marker: NodeId, data: JsonValue) {
    core.component_event(
        marker,
        EventKind::NativeEvent,
        &EventPayload::Native {
            name: SAMPLE.into(),
            data,
        },
    );
}

fn report(
    reports: &async_channel::Receiver<NativeEvent>,
    generation: Generation,
    body: WindowReport,
) {
    let expected = WindowEvent::Report(generation, body);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(event)) if event == expected
    ));
    assert!(
        reports.is_empty(),
        "each admission or park reports only once"
    );
}

const TRAY_SETTINGS: Landing = Landing::Settings(SettingsTarget::Row(Row::ShowScreen));

fn tray_settings(core: &mut MountedCore, actions: &Sender<SlotAction>, generation: Generation) {
    slot_turn(core, actions, move |popout| {
        popout.settings.screen.update(|screen| {
            screen.assistant = "Kumo".into();
            Arc::make_mut(&mut screen.privacy).show_screen.choice = Some(true);
        });
        popout.ask(WindowAsk::ShowFromMenu {
            generation,
            landing: TRAY_SETTINGS,
        });
    });
}

fn reused(sight: Sight) -> (MountedCore, SlotChannels, NodeId, NodeId, Generation) {
    let (mut core, (actions, reports), host) = park();
    let b = successor();
    slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(b)));
    let (marker, initial) = sample(core.commit(), &[host], &[]);
    reply(&mut core, marker, sight.reply(initial));
    report(&reports, b, WindowReport::Shown);
    assert_eq!(
        asked(core.commit(), host),
        [Asked::Activating(true), Asked::Focus]
    );
    (core, (actions, reports), host, marker, b)
}

fn window_landing(core: &mut MountedCore, actions: &Sender<SlotAction>) -> (Tab, Option<Landing>) {
    let result = Rc::new(Cell::new(None));
    let read = Rc::clone(&result);
    slot_turn(core, actions, move |popout| {
        let mounted = popout.mounted.borrow().clone().expect("the retained mount");
        read.set(Some((
            mounted.header.navigation.get_untracked().tab(),
            popout.focus_landing.get().map(FieldLanding::target),
        )));
    });
    result.get().expect("the slot readback ran")
}

fn labelled(batch: &MountBatch, label: &str) -> NodeId {
    batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some(label) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing mounted control: {label}"))
}

fn press(core: &mut MountedCore, control: NodeId) {
    assert!(core.component_event(
        control,
        EventKind::Press,
        &EventPayload::Press(nsh_core::PressEvent::default()),
    ));
    core.commit();
}

fn row_focus(core: &mut MountedCore, row: NodeId) -> usize {
    core.commit()
        .into_iter()
        .flat_map(|batch| batch.items)
        .filter(
            |item| matches!(item, MountItem::Command { id, command: Command::Focus } if *id == row),
        )
        .count()
}

#[test]
fn a_repeat_focus_receipt_cannot_undo_an_admitted_tab_press() {
    let (mut core, (actions, reports), host, marker, b) = reused(Sight::Visible);
    native_state(&mut core, host, |state| state.focused = true);
    core.commit();

    tray_settings(&mut core, &actions, b);
    assert_eq!(
        window_landing(&mut core, &actions),
        (Tab::Settings, Some(TRAY_SETTINGS)),
    );
    let batch = core.commit().expect("repeat updates the mounted header");
    let tasks = labelled(&batch, "Tasks");
    let settings = labelled(&batch, "Settings");
    let row = labelled(&batch, "Kumo can see what you see");
    let (same, serial) = sample(Some(batch), &[], &[host]);
    assert_eq!(same, marker);
    press(&mut core, tasks);
    assert_eq!(window_landing(&mut core, &actions).0, Tab::Tasks);

    reply(&mut core, marker, Sight::Focused.reply(serial));
    assert_eq!(
        window_landing(&mut core, &actions),
        (Tab::Tasks, None),
        "a focus receipt must not undo newer header navigation"
    );
    assert_eq!(row_focus(&mut core, row), 0);

    tray_settings(&mut core, &actions, b);
    let (_, serial) = sample(core.commit(), &[], &[host]);
    press(&mut core, tasks);
    press(&mut core, settings);
    assert_eq!(
        window_landing(&mut core, &actions),
        (Tab::Settings, None),
        "returning to Settings must not revive the superseded landing"
    );
    reply(&mut core, marker, Sight::Focused.reply(serial));
    reply(&mut core, marker, Sight::Focused.reply(serial));
    native_state(&mut core, host, |_| {});
    native_state(&mut core, host, |state| state.focused = true);
    assert_eq!(row_focus(&mut core, row), 0);
    assert!(reports.is_empty(), "a repeat cannot readmit the Popout");
}

#[test]
fn a_repeat_ignores_old_focus_until_its_ordered_sample() {
    let (mut core, (actions, reports), host, marker, b) = reused(Sight::Visible);
    tray_settings(&mut core, &actions, b);
    let batch = core.commit().expect("repeat selects Settings");
    let row = labelled(&batch, "Kumo can see what you see");
    let (_, serial) = sample(Some(batch), &[], &[host]);
    native_state(&mut core, host, |state| state.focused = true);
    native_state(&mut core, host, |_| {});
    assert_eq!(
        window_landing(&mut core, &actions),
        (Tab::Settings, Some(TRAY_SETTINGS)),
        "pre-request focus must not spend the repeat landing"
    );
    assert_eq!(row_focus(&mut core, row), 0);

    reply(&mut core, marker, Sight::Visible.reply(serial));
    reply(&mut core, marker, Sight::Focused.reply(serial));
    assert_eq!(
        window_landing(&mut core, &actions),
        (Tab::Settings, Some(TRAY_SETTINGS)),
    );
    assert_eq!(row_focus(&mut core, row), 0);
    native_state(&mut core, host, |state| state.focused = true);
    assert_eq!(window_landing(&mut core, &actions), (Tab::Settings, None));
    assert_eq!(row_focus(&mut core, row), 1);
    assert!(reports.is_empty(), "a repeat cannot readmit the Popout");
}

#[test]
fn a_queued_minimize_cannot_discard_a_newer_repeat_landing() {
    for proof_before_restore in [false, true] {
        let (mut core, (actions, reports), host, marker, b) = reused(Sight::Visible);
        tray_settings(&mut core, &actions, b);
        let batch = core.commit().expect("repeat selects Settings");
        let row = labelled(&batch, "Kumo can see what you see");
        let (_, serial) = sample(Some(batch), &[], &[host]);

        native_state(&mut core, host, |state| {
            state.minimized = true;
            state.visible = false;
        });
        report(&reports, b, WindowReport::Minimized);
        if proof_before_restore {
            reply(&mut core, marker, Sight::Focused.reply(serial));
            assert_eq!(row_focus(&mut core, row), 0, "the header is not admitted");
            assert!(reports.is_empty(), "the repeat's proof cannot readmit");
        }
        native_state(&mut core, host, |state| state.focused = true);
        report(&reports, b, WindowReport::Shown);
        if !proof_before_restore {
            assert_eq!(
                row_focus(&mut core, row),
                0,
                "State cannot land before proof"
            );
            reply(&mut core, marker, Sight::Focused.reply(serial));
        }

        assert_eq!(
            row_focus(&mut core, row),
            1,
            "the repeat's matching focus proof must still land its requested field"
        );
        assert!(reports.is_empty(), "the repeat's proof cannot readmit");
    }
}

#[test]
fn only_the_latest_repeat_receipt_can_focus_the_mounted_row() {
    let (mut core, (actions, reports), host, marker, b) = reused(Sight::Focused);

    slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(b)));
    let (_, first) = sample(core.commit(), &[], &[host]);
    tray_settings(&mut core, &actions, b);
    let batch = core.commit().expect("the latest repeat selects Settings");
    let row = labelled(&batch, "Kumo can see what you see");
    let (_, latest) = sample(Some(batch), &[], &[host]);
    reply(&mut core, marker, Sight::Focused.reply(first));
    native_state(&mut core, host, |state| state.focused = true);
    assert_eq!(
        window_landing(&mut core, &actions),
        (Tab::Settings, Some(TRAY_SETTINGS)),
    );
    assert_eq!(row_focus(&mut core, row), 0);

    reply(&mut core, marker, Sight::Focused.reply(latest));
    assert_eq!(window_landing(&mut core, &actions), (Tab::Settings, None));
    assert_eq!(row_focus(&mut core, row), 1);
    reply(&mut core, marker, Sight::Focused.reply(latest));
    assert_eq!(row_focus(&mut core, row), 0);
    assert!(reports.is_empty(), "a repeat cannot readmit the Popout");
}

#[test]
fn a_repeat_landing_waits_only_until_its_proof_deadline() {
    let epsilon = Duration::from_millis(1);
    let before_due = APP_SHOWN_BY
        .checked_sub(epsilon)
        .expect("the deadline exceeds a millisecond");
    for (case, at, proof, focuses) in [
        ("before deadline", before_due, Some(Sight::Focused), 1),
        ("at deadline", APP_SHOWN_BY, Some(Sight::Focused), 0),
        ("late", APP_SHOWN_BY + epsilon, Some(Sight::Visible), 0),
        ("silent", APP_SHOWN_BY, None, 0),
        ("hidden", before_due, Some(Sight::Hidden), 0),
        ("minimized", before_due, Some(Sight::Minimized), 0),
    ] {
        let clock = time::Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let (mut core, (actions, reports), host, marker, b) = reused(Sight::Visible);

        let started = clock.now();
        tray_settings(&mut core, &actions, b);
        let batch = core.commit().expect("repeat selects Settings");
        let row = labelled(&batch, "Kumo can see what you see");
        let (_, serial) = sample(Some(batch), &[], &[host]);
        core.run_component_tasks();
        clock.advance_to(started + at);
        if let Some(sight) = proof {
            reply(&mut core, marker, sight.reply(serial));
        } else {
            native_state(&mut core, host, |state| state.focused = true);
        }
        core.run_component_tasks();
        assert_eq!(
            window_landing(&mut core, &actions),
            (Tab::Settings, None),
            "{case}"
        );
        assert_eq!(row_focus(&mut core, row), focuses, "{case}");

        reply(&mut core, marker, Sight::Focused.reply(serial));
        native_state(&mut core, host, |_| {});
        native_state(&mut core, host, |state| state.focused = true);
        assert_eq!(row_focus(&mut core, row), 0);
        assert!(
            reports.is_empty(),
            "proof expiry does not withdraw a window"
        );
    }
}

/// The shortcut on a minimized window. Mutations: show its tab, or say the window is shown, before the
/// system confirms it; ask for the window again on a later look; wait past the limit, or read or land
/// what comes as it ends; land the tab on a focus that comes after it.
#[test]
fn a_shortcut_lands_only_once_the_system_has_the_window_in_front() {
    use crate::platform::shortcut::{ACTIVE, Lease, REQUESTED};
    use kumochi_protocol::message::Incarnation;
    use kumochi_shell_core::link::Session;

    thread_local! {
        static FRONT: Cell<Option<bool>> = const { Cell::new(None) };
        static ASKS: Cell<[u32; 2]> = const { Cell::new([0; 2]) };
    }
    let look = |core: &mut MountedCore| {
        for task in core.take_main_thread_tasks() {
            task.run();
        }
        core.run_component_tasks();
    };
    let last = ANSWER.checked_sub(Duration::from_millis(1)).expect("later");
    // What the system says from the fourth look on, when that look comes and when its answer is heard.
    for (case, answer, looked, heard, lands) in [
        ("just in time", Some(true), last, last, true),
        ("refused", Some(false), last, last, false),
        ("never", None, ANSWER, ANSWER, false),
        ("in front as time is up", Some(true), ANSWER, ANSWER, false),
        ("heard as time is up", Some(true), last, ANSWER, false),
    ] {
        let clock = time::Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let (mut core, (actions, reports), host, _, b) = reused(Sight::Focused);
        native_state(&mut core, host, |state| state.minimized = true);
        report(&reports, b, WindowReport::Minimized);
        FRONT.set(None);
        ASKS.set([0; 2]);
        RESTORE.set(Some(|asked| {
            let [first, again] = ASKS.get();
            ASKS.set(if asked {
                [first, again + 1]
            } else {
                [first + 1, again]
            });
            FRONT.get()
        }));
        let lease = Lease {
            serial: 7,
            epoch: 41,
        };
        REQUESTED.store(lease.serial, Ordering::SeqCst);
        ACTIVE.store(lease.epoch, Ordering::SeqCst);
        let started = clock.now();
        slot_turn(&mut core, &actions, move |popout| {
            let lease = PairedLease(lease, Session::detached(3, Incarnation(1)));
            popout.restore_shortcut(b, Landing::Tab(Tab::Chat), lease);
        });
        for _ in 0..3 {
            look(&mut core);
        }
        assert_eq!(ASKS.get(), [1, 2], "{case}: asked for once, then read");
        assert_eq!(window_landing(&mut core, &actions).0, Tab::Tasks, "{case}");
        assert!(reports.is_empty(), "{case}: still minimized");

        FRONT.set(answer);
        clock.advance_to(started + looked);
        for task in core.take_main_thread_tasks() {
            task.run();
        }
        clock.advance_to(started + heard);
        core.run_component_tasks();
        look(&mut core);
        let looks = if looked < ANSWER { 3 } else { 2 };
        assert_eq!(ASKS.get(), [1, looks], "{case}: read only in time");
        let tab = if lands { Tab::Chat } else { Tab::Tasks };
        assert_eq!(window_landing(&mut core, &actions).0, tab, "{case}");
        if lands {
            report(&reports, b, WindowReport::Shown);
        } else {
            assert!(reports.is_empty(), "{case}: still minimized");
            FRONT.set(Some(true));
            look(&mut core);
            native_state(&mut core, host, |state| state.focused = true);
            report(&reports, b, WindowReport::Shown);
            assert_eq!(window_landing(&mut core, &actions).0, Tab::Tasks, "{case}");
        }
    }
}

#[test]
fn minimize_or_hide_discards_a_repeat_waiting_for_focus() {
    for minimize in [true, false] {
        let (mut core, (actions, reports), host, marker, b) = reused(Sight::Visible);
        tray_settings(&mut core, &actions, b);
        let batch = core.commit().expect("repeat selects Settings");
        let row = labelled(&batch, "Kumo can see what you see");
        let (_, serial) = sample(Some(batch), &[], &[host]);
        reply(&mut core, marker, Sight::Visible.reply(serial));
        if minimize {
            native_state(&mut core, host, |state| state.minimized = true);
            report(&reports, b, WindowReport::Minimized);
        } else {
            slot_turn(&mut core, &actions, move |popout| {
                popout.ask(WindowAsk::Hide(b));
                popout.finish_hide(b, true);
            });
            report(&reports, b, WindowReport::Closed);
        }
        reply(&mut core, marker, Sight::Focused.reply(serial));
        native_state(&mut core, host, |state| state.focused = true);
        if minimize {
            report(&reports, b, WindowReport::Shown);
        }
        assert_eq!(window_landing(&mut core, &actions), (Tab::Settings, None));
        assert_eq!(row_focus(&mut core, row), 0);
        assert!(reports.is_empty());
    }
}

#[test]
fn an_equal_native_state_cannot_admit_but_its_ordered_marker_can() {
    let (mut core, (actions, reports), host) = park();
    let mut surfaces = Surfaces::default();
    let a = ask_generation(&mut surfaces);
    let now = time::now();
    surfaces.step(now, Event::Window(a, WindowReport::Closed));
    let [Some(Effect::AskPanel { opening, .. }), ..] = surfaces.step(now, Event::DoubleTap) else {
        panic!("open the panel");
    };
    surfaces.step(now, Event::Panel(opening, PanelReport::Shown));
    surfaces.step(now, Event::Panel(opening, PanelReport::Activated));
    let b = ask_generation(&mut surfaces);
    slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(b)));
    let (marker, serial) = sample(core.commit(), &[host], &[]);
    native_state(&mut core, host, |_| {});
    reply(&mut core, host, Sight::Focused.reply(serial));
    reply(&mut core, marker, Sight::Focused.reply(serial + 1));
    reply(&mut core, marker, JsonValue::from(serial));
    assert!(reports.is_empty());
    assert_eq!(surfaces.wanted().live, Live::Dock);
    assert_eq!(
        surfaces
            .panel()
            .map(|panel| (panel.opening, panel.activated)),
        Some((opening, true))
    );
    slot_turn(&mut core, &actions, |popout| {
        let mounted = popout.mounted.borrow().clone().expect("the retained mount");
        assert!(!mounted.header.admitted.get_untracked());
        assert_eq!(mounted.writer.get(), Some(1));
        assert!(popout.switchable().is_none());
    });
    reply(&mut core, marker, Sight::Visible.reply(serial));
    reply(&mut core, marker, Sight::Focused.reply(serial));
    report(&reports, b, WindowReport::Shown);
    assert_eq!(
        asked(core.commit(), host),
        [Asked::Activating(true), Asked::Focus]
    );
    let [Some(Effect::HidePanel { opening: from, .. }), None, None] =
        surfaces.step(now, Event::Window(b, WindowReport::Shown))
    else {
        panic!("only the matching shown report hands over");
    };
    assert_eq!(from, opening);
    assert!(surfaces.panel().is_none());
    assert_eq!(surfaces.wanted().live, Live::Window);
    slot_turn(&mut core, &actions, |popout| {
        let mounted = popout.mounted.borrow().clone().expect("the retained mount");
        assert!(mounted.header.admitted.get_untracked());
        assert_eq!(mounted.writer.get(), Some(2));
        assert_eq!(mounted.header.navigation.get_untracked().tab(), Tab::Tasks);
        assert_eq!(
            popout.focus_landing.get().map(FieldLanding::target),
            Some(Landing::Tab(Tab::Tasks))
        );
    });
    native_state(&mut core, host, |state| state.focused = true);
    slot_turn(&mut core, &actions, |popout| {
        assert_eq!(popout.focus_landing.get(), None);
    });
    assert!(reports.is_empty());

    let landing = Landing::Tab(Tab::Chat);
    slot_turn(&mut core, &actions, move |popout| {
        popout.ask(WindowAsk::Show {
            generation: b,
            landing,
        });
        let mounted = popout.mounted.borrow().clone().expect("the retained mount");
        assert_eq!(mounted.header.navigation.get_untracked().tab(), Tab::Chat);
        assert_eq!(
            popout.focus_landing.get().map(FieldLanding::target),
            Some(landing),
            "old focus is not proof"
        );
    });
    let (_, repeated) = sample(core.commit(), &[], &[host]);
    reply(&mut core, marker, Sight::Focused.reply(repeated));
    slot_turn(&mut core, &actions, |popout| {
        assert_eq!(popout.focus_landing.get(), None);
    });
    assert!(reports.is_empty(), "already shown repeats cannot readmit");
}

#[test]
fn a_repeat_supersedes_the_receipt_and_ignores_delayed_native_state() {
    let clock = time::Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let (mut core, (actions, reports), host) = park();
    let b = successor();
    slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(b)));
    let (marker, first) = sample(core.commit(), &[host], &[]);
    reply(&mut core, marker, Sight::Hidden.reply(first));
    core.run_component_tasks();
    let first_retry = clock.now() + RECHECK;
    assert_eq!(core.next_task_timer(), Some(first_retry));
    let landing = Landing::Tab(Tab::Settings);
    slot_turn(&mut core, &actions, move |popout| {
        popout.ask(WindowAsk::Show {
            generation: b,
            landing,
        });
    });
    let (same, repeated) = sample(core.commit(), &[host], &[]);
    assert_eq!(same, marker);
    native_state(&mut core, host, |state| state.focused = true);
    native_state(&mut core, host, |state| {
        state.minimized = true;
    });
    reply(&mut core, marker, Sight::Focused.reply(first));
    clock.advance_to(first_retry);
    core.run_component_tasks();
    assert!(reports.is_empty());
    slot_turn(&mut core, &actions, move |popout| {
        assert_eq!(
            popout.focus_landing.get().map(FieldLanding::target),
            Some(landing)
        );
    });
    assert!(
        core.commit()
            .into_iter()
            .flat_map(|batch| batch.items)
            .all(|item| {
                !matches!(item, MountItem::Command { command: Command::Native { name, .. }, .. }
            if name.as_ref() == SAMPLE)
            }),
        "the superseded recheck cannot read again"
    );
    native_state(&mut core, host, |state| state.visible = false);
    reply(&mut core, marker, Sight::Focused.reply(repeated));
    report(&reports, b, WindowReport::Shown);
    slot_turn(&mut core, &actions, |popout| {
        let mounted = popout.mounted.borrow().clone().expect("the retained mount");
        assert!(mounted.header.admitted.get_untracked());
        assert_eq!(
            mounted.header.navigation.get_untracked().tab(),
            Tab::Settings
        );
        assert_eq!(popout.focus_landing.get(), None);
    });
    assert!(reports.is_empty());
}

#[test]
fn canceling_b_cannot_let_its_marker_reply_admit_c() {
    let (mut core, (actions, reports), host) = park();
    let mut surfaces = Surfaces::default();
    let now = time::now();
    let a = ask_generation(&mut surfaces);
    surfaces.step(now, Event::Window(a, WindowReport::Closed));
    let b = ask_generation(&mut surfaces);
    slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(b)));
    let (marker, old) = sample(core.commit(), &[host], &[]);
    slot_turn(&mut core, &actions, move |popout| {
        popout.ask(WindowAsk::Hide(b));
    });
    core.commit();
    slot_turn(&mut core, &actions, move |popout| {
        popout.finish_hide(b, true);
    });
    report(&reports, b, WindowReport::Closed);
    surfaces.step(now, Event::Window(b, WindowReport::Closed));
    let c = ask_generation(&mut surfaces);
    slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(c)));
    let (same, current) = sample(core.commit(), &[host], &[]);
    assert_eq!(same, marker);
    reply(&mut core, marker, Sight::Focused.reply(old));
    assert!(reports.is_empty());
    reply(&mut core, marker, Sight::Focused.reply(current));
    report(&reports, c, WindowReport::Shown);
}

#[test]
fn a_hidden_sample_allows_one_recheck_without_an_edge_or_another_focus() {
    for second in [Sight::Visible, Sight::Hidden] {
        let clock = time::Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let (mut core, (actions, reports), host) = park();
        let b = successor();
        let started = clock.now();
        slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(b)));
        let (marker, serial) = sample(core.commit(), &[host], &[]);
        reply(&mut core, marker, Sight::Hidden.reply(serial));
        core.run_component_tasks();
        assert!(reports.is_empty());
        assert_no_open_or_focus(core.commit());
        clock.advance_to(started + RECHECK);
        core.run_component_tasks();
        let (same, again) = sample(core.commit(), &[], &[]);
        assert_eq!(marker, same);
        reply(&mut core, marker, Sight::Focused.reply(serial));
        assert!(reports.is_empty());
        reply(&mut core, marker, second.reply(again));
        if second == Sight::Visible {
            report(&reports, b, WindowReport::Shown);
        } else {
            core.run_component_tasks();
            clock.advance_to(started + RECHECK * 3);
            core.run_component_tasks();
            assert!(reports.is_empty());
            assert_eq!(core.next_task_timer(), Some(started + APP_SHOWN_BY));
        }
    }
}

#[test]
fn silence_minimize_and_expiry_withdraw_once_without_shown() {
    let epsilon = Duration::from_millis(1);
    let before_due = APP_SHOWN_BY
        .checked_sub(epsilon)
        .expect("the full deadline");
    for (case, offset, observed, withdraw, hide_confirmed) in [
        ("before due", before_due, Some(Sight::Visible), false, true),
        ("minimized", before_due, Some(Sight::Minimized), true, true),
        ("at due", APP_SHOWN_BY, Some(Sight::Visible), true, true),
        (
            "overdue",
            APP_SHOWN_BY + epsilon,
            Some(Sight::Visible),
            true,
            false,
        ),
        ("silent", APP_SHOWN_BY, None, true, true),
    ] {
        let clock = time::Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let (mut core, (actions, reports), host) = park();
        let b = successor();
        let started = clock.now();
        slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(b)));
        let (_, first) = sample(core.commit(), &[host], &[]);
        clock.advance_to(started + RECHECK);
        slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(b)));
        let (marker, repeated) = sample(core.commit(), &[host], &[]);
        clock.advance_to(started + offset);
        if let Some(sight) = observed {
            reply(&mut core, marker, sight.reply(repeated));
        }
        core.run_component_tasks();
        if !withdraw {
            report(&reports, b, WindowReport::Shown);
            continue;
        }
        let batch = core.commit().expect("the withdrawal is committed");
        let hides: Vec<_> = batch
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    id,
                    command: Command::Desktop(command),
                } if **command == DesktopCommand::Request(WindowRequest::Hide) => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(hides, [host], "{case}");
        assert!(reports.is_empty());
        reply(&mut core, marker, Sight::Focused.reply(first));
        reply(&mut core, marker, Sight::Focused.reply(repeated));
        assert!(reports.is_empty());
        let readbacks = core.take_main_thread_tasks();
        assert_eq!(readbacks.len(), 1);
        slot_turn(&mut core, &actions, move |popout| {
            popout.finish_hide(b, hide_confirmed);
        });
        if hide_confirmed {
            report(&reports, b, WindowReport::Closed);
        } else {
            assert!(matches!(
                reports.try_recv(),
                Ok(NativeEvent::Window(WindowEvent::HideUnconfirmed(g))) if g == b
            ));
            assert!(reports.is_empty());
        }
    }
}

#[test]
fn a_receipt_cannot_cross_quit_or_a_removed_mount() {
    for quitting in [true, false] {
        let (mut core, (actions, reports), host) = park();
        let b = successor();
        slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(b)));
        let (marker, serial) = sample(core.commit(), &[host], &[]);
        if quitting {
            slot_turn(&mut core, &actions, |popout| popout.quitting.set(true));
        } else {
            core.component_event(
                host,
                EventKind::Window,
                &EventPayload::Window(Box::new(NativeWindowEvent::Closed {
                    cause: WindowCloseCause::ClosePress,
                })),
            );
            core.commit();
        }
        reply(&mut core, marker, Sight::Focused.reply(serial));
        assert!(reports.is_empty());
    }
}

/// A tray Settings pick that reuses the parked window admits it on a visible sample, takes the
/// keyboard then, and lands its row on the window's later focus. Mutation: land on admission, or
/// drop the landing a visible sample leaves waiting.
#[test]
fn a_reused_settings_pick_admitted_unfocused_lands_on_the_later_focus() {
    let (mut core, (actions, reports), host) = park();
    let b = successor();
    tray_settings(&mut core, &actions, b);
    let batch = core.commit().expect("the reuse batch selects Settings");
    let row = labelled(&batch, "Kumo can see what you see");
    let (marker, serial) = sample(Some(batch), &[host], &[]);
    reply(&mut core, marker, Sight::Visible.reply(serial));
    report(&reports, b, WindowReport::Shown);
    let admitting = core.commit().expect("the admitting batch");
    assert!(!admitting.items.iter().any(
        |item| matches!(item, MountItem::Command { id, command: Command::Focus } if *id == row)
    ));
    assert_eq!(
        asked(Some(admitting), host),
        [Asked::Activating(true), Asked::Focus]
    );
    assert_eq!(
        window_landing(&mut core, &actions),
        (Tab::Settings, Some(TRAY_SETTINGS)),
    );
    native_state(&mut core, host, |state| state.focused = true);
    assert_eq!(window_landing(&mut core, &actions), (Tab::Settings, None));
    assert_eq!(row_focus(&mut core, row), 1);
    assert!(reports.is_empty());
}

/// A window that lands on Chat focuses its message box in the turn its focus is reported: left to
/// `focus_box`'s frame, a key typed meanwhile reached a window with no field to hear it
/// (OSC-2175). Not as it is admitted, while the dock's box still hears a key on its way, and not
/// while its own field is about to be made again. Mutations: wait for the frame, focus the box in
/// the admitting batch, or focus a held box.
#[test]
fn a_chat_landing_focuses_its_box_in_the_turn_the_window_reports_focus() {
    for held in [false, true] {
        let (mut core, (actions, reports), host) = park();
        let b = successor();
        let field = Rc::new(Cell::new(None));
        let read = Rc::clone(&field);
        slot_turn(&mut core, &actions, move |popout| {
            popout.ask(WindowAsk::Show {
                generation: b,
                landing: Landing::Tab(Tab::Chat),
            });
            let mounted = popout.mounted.borrow().clone().expect("the retained mount");
            if held {
                mounted.editor.hold();
            }
            read.set(mounted.field.node());
        });
        let field = field.get().expect("the parked window keeps its box");
        let (marker, serial) = sample(core.commit(), &[host], &[]);
        reply(&mut core, marker, Sight::Visible.reply(serial));
        report(&reports, b, WindowReport::Shown);
        assert_eq!(row_focus(&mut core, field), 0, "admission leaves the box");
        native_state(&mut core, host, |state| state.focused = true);
        assert_eq!(row_focus(&mut core, field), usize::from(!held));
    }
}

/// A parked window's box hears a key before the window comes back, then one after. The first goes
/// in front of the dock's keys, the second behind them. Mutation: bring the window back without
/// telling its box.
#[test]
fn a_reused_windows_keys_follow_the_docks() {
    use kumochi_shell_core::custody::{Custody, SlotKey, Typed};

    use crate::platform::shell::chat::boxed::BoxInput;
    use crate::platform::shell::chat::compose;

    let (mut core, (actions, _reports), _host) = park();
    let b = successor();
    let typed = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&typed);
    slot_turn(&mut core, &actions, move |popout| {
        let mounted = popout.mounted.borrow().clone().expect("the retained mount");
        let editor = mounted.editor;
        editor.connect(move |input| {
            if let compose::Input::Box(BoxInput::Late { typed, .. }) = input {
                heard.borrow_mut().push(typed);
            }
        });
        editor.follow(Some((SlotKey::Kumo, Custody::default().pane())));
        popout.view.editors().took_for_tests("a");
        editor.leave();
        assert!(!editor.edited("ab"));
        popout.ask(WindowAsk::Show {
            generation: b,
            landing: Landing::Tab(Tab::Chat),
        });
        assert!(!editor.edited("abc"));
    });
    assert_eq!(*typed.borrow(), [Typed::Before, Typed::After]);
}
