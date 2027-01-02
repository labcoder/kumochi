use kumochi_shell_core::presence::wanted::{Effect, Event, Surfaces};
use kumochi_shell_core::voice::level::VoiceLevel;
use nsh_core::desktop::{
    DesktopCommand, Display, DisplayId, OpenWindow, WindowEvent as NativeWindowEvent, WindowMode,
    WindowPlacement, WindowRequest,
};
use nsh_core::element::{
    Component, Environment, NoEvent, Root, Runtime, Scope, computed, point, run_on_main_thread,
};
use nsh_core::geometry::Bounds;
use nsh_core::platform::Os;
use nsh_core::storage::Storage;
use nsh_core::{Command, Core, EventKind, EventPayload, MountItem, NodeId, Points};

use super::*;
use crate::platform::shell::Told;

#[path = "tests/visibility.rs"]
mod visibility_receipts;

fn generation() -> Generation {
    ask_generation(&mut Surfaces::default())
}

fn ask_generation(surfaces: &mut Surfaces) -> Generation {
    let [Some(Effect::ShowWindow { generation, .. }), ..] =
        surfaces.step(Instant::now(), Event::OpenWindow(Tab::Tasks))
    else {
        panic!("a window was asked");
    };
    generation
}

fn successor() -> Generation {
    let mut surfaces = Surfaces::default();
    let a = ask_generation(&mut surfaces);
    surfaces.step(Instant::now(), Event::Window(a, WindowReport::Closed));
    ask_generation(&mut surfaces)
}

type Restore = fn(bool) -> Option<bool>;
type SlotAction = Box<dyn FnOnce(&Rc<Popout>)>;
type SlotChannels = (Sender<SlotAction>, async_channel::Receiver<NativeEvent>);

thread_local! {
    static SLOT_CHANNELS: RefCell<Option<SlotChannels>> = const { RefCell::new(None) };
    /// What the system answers a restore, by whether it was asked for before.
    pub(super) static RESTORE: Cell<Option<Restore>> = const { Cell::new(None) };
}

struct MountedPopout;

impl Component for MountedPopout {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (natives, reports) = async_channel::unbounded();
        let (actions, pending) = async_channel::unbounded::<SlotAction>();
        let popout = Popout::new(
            Owner::current(),
            natives,
            ViewState::new(),
            signal(Mood::Ready),
            Settings::new(crate::platform::shortcut_section),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
            Rc::default(),
        );
        popout.ask(show_tasks(generation()));
        SLOT_CHANNELS.replace(Some((actions, reports)));
        spawn(async move {
            while let Ok(action) = pending.recv().await {
                action(&popout);
            }
        });
        view()
    }
}

fn show_tasks(generation: Generation) -> WindowAsk {
    WindowAsk::Show {
        generation,
        landing: Landing::Tab(Tab::Tasks),
    }
}

fn slot_turn(
    core: &mut Core<crate::platform::TextEngine>,
    actions: &Sender<SlotAction>,
    action: impl FnOnce(&Rc<Popout>) + 'static,
) {
    actions.try_send(Box::new(action)).expect("mounted root");
    core.run_component_tasks();
}

fn assert_no_open_or_focus(batch: Option<nsh_core::MountBatch>) {
    for item in batch.into_iter().flat_map(|batch| batch.items) {
        if let MountItem::Command {
            command: Command::Desktop(command),
            ..
        } = item
        {
            assert!(!matches!(
                *command,
                DesktopCommand::OpenWindow(_)
                    | DesktopCommand::Request(WindowRequest::Focus | WindowRequest::Show)
            ));
        }
    }
}

/// Popout A's first batch, mounted on Windows, with the window it opens.
fn opened_popout() -> (
    Core<crate::platform::TextEngine>,
    SlotChannels,
    NodeId,
    nsh_core::MountBatch,
) {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(520.0), px(600.0)),
    );
    core.set_environment(Environment {
        os: Os::Windows,
        ..Environment::default()
    });
    core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
    core.mount_root(&Root::of::<MountedPopout>());
    let batch = core.commit().expect("the imperative open batch");
    let id = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Desktop(command),
            } if matches!(command.as_ref(), DesktopCommand::OpenWindow(open) if open.options.id == "popout") =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("Popout A opened");
    // Windows asks the UI thread for the title bar's material as the window opens: not what
    // these tests read back.
    drop(core.take_main_thread_tasks());
    let channels = SLOT_CHANNELS.take().expect("the mounted Popout");
    (core, channels, id, batch)
}

#[test]
fn the_window_header_names_a_silent_hold_without_relabeling_other_failures() {
    use crate::platform::shell::PeekCopy;
    use kumochi_shell_core::strings::Text;

    let (mut core, (actions, _), _, _) = opened_popout();
    for (failure, expected) in [
        (Text::HoldEmpty, "No speech detected"),
        (Text::HoldFailed, "Something failed"),
    ] {
        slot_turn(&mut core, &actions, move |popout| {
            nsh_core::element::global::<PeekCopy>().set(PeekCopy::refused_for_tests(failure));
            popout.mood.set(Mood::Failed);
        });
        let batch = core.commit().unwrap();
        let status = batch
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == expected => Some(*id),
                _ => None,
            })
            .expect(expected);
        let label = batch
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::AccessibilityLabel { id, label } if *id == status => {
                    Some(label.as_deref())
                }
                MountItem::ViewProps { id, props } if *id == status => {
                    Some(props.accessibility.label.as_deref())
                }
                _ => None,
            })
            .expect("the header sets and clears its spoken label");
        assert_eq!(
            label,
            (failure == Text::HoldEmpty).then_some("No speech detected. Try again.")
        );
    }
}

fn shown_state(
    core: &mut Core<crate::platform::TextEngine>,
    id: NodeId,
    update: impl FnOnce(&mut WindowState),
) {
    let bounds = rect(100.0, 80.0, 920.0, 720.0);
    let mut state = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
    update(&mut state);
    core.component_event(
        id,
        EventKind::Window,
        &EventPayload::Window(Box::new(NativeWindowEvent::State(Box::new(state)))),
    );
    core.run_component_tasks();
}

/// What a batch asks of window `window` that decides the keyboard, in order.
#[derive(Debug, PartialEq)]
enum Asked {
    Activating(bool),
    Show,
    Focus,
    Hide,
}

fn asked(batch: Option<nsh_core::MountBatch>, window: NodeId) -> Vec<Asked> {
    batch
        .into_iter()
        .flat_map(|batch| batch.items)
        .filter_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Desktop(command),
            } if id == window => match *command {
                DesktopCommand::SetAttributes(attributes) => {
                    attributes.activate.map(Asked::Activating)
                }
                DesktopCommand::Request(WindowRequest::Show) => Some(Asked::Show),
                DesktopCommand::Request(WindowRequest::Focus) => Some(Asked::Focus),
                DesktopCommand::Request(WindowRequest::Hide) => Some(Asked::Hide),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The batch that hides `window` once a hide was asked. Where the file window is the platform's
/// own, a sheet on its host, the UI thread is asked to end it first and the hide follows the
/// answer: a host hidden under its sheet can lose the sheet and its answer.
fn hide_batch(
    core: &mut Core<crate::platform::TextEngine>,
    window: NodeId,
) -> Option<nsh_core::MountBatch> {
    let batch = core.commit();
    if !<crate::platform::Os as crate::platform::Panels>::OWN_FILE_WINDOW {
        return batch;
    }
    assert_eq!(asked(batch, window), [], "the file window ends first");
    let [end] = core
        .take_main_thread_tasks()
        .try_into()
        .expect("one ask to end the file window");
    end.run();
    core.run_component_tasks();
    core.commit()
}

/// A pop-out opens without the keyboard and takes it once admitted, activating from then on so
/// its focus takes the keyboard on every backend; a restore from minimized asks for nothing, and
/// it hides non-activating again, on the Mac only once its file window was asked to end.
/// Mutations: declare the window activating, leave it non-activating at admission or activating
/// as it hides, focus it before admission or on a restore, or hide it in the turn that asks the
/// Mac to end its file window.
#[test]
fn a_popout_takes_the_keyboard_only_once_admitted() {
    let (mut core, (actions, reports), id, opened) = opened_popout();
    let mut declared = None;
    for item in &opened.items {
        if let MountItem::Command {
            command: Command::Desktop(command),
            ..
        } = item
        {
            match command.as_ref() {
                DesktopCommand::OpenWindow(open) if open.options.id == "popout" => {
                    declared = Some(open.options.attributes.activate);
                }
                DesktopCommand::Request(WindowRequest::Focus) => panic!("focused before admission"),
                _ => {}
            }
        }
    }
    assert_eq!(
        declared,
        Some(Some(false)),
        "the pop-out shows without activating"
    );
    shown_state(&mut core, id, |_| {});
    assert_eq!(
        asked(core.commit(), id),
        [Asked::Activating(true), Asked::Focus],
        "admission takes the keyboard"
    );
    let a = generation();
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(WindowEvent::Report(g, WindowReport::Shown))) if g == a
    ));
    shown_state(&mut core, id, |state| state.minimized = true);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(WindowEvent::Report(g, WindowReport::Minimized))) if g == a
    ));
    shown_state(&mut core, id, |_| {});
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(WindowEvent::Report(g, WindowReport::Shown))) if g == a
    ));
    assert_eq!(
        asked(core.commit(), id),
        [],
        "a restore keeps its own focus"
    );
    slot_turn(&mut core, &actions, move |popout| {
        popout.ask(WindowAsk::Hide(a));
    });
    assert_eq!(
        asked(hide_batch(&mut core, id), id),
        [Asked::Activating(false), Asked::Hide],
        "a parked window comes back without the keyboard"
    );
}

/// `NativeShell`'s Windows dialog can have another of Kumochi's windows as its owner, and Windows
/// puts that one in front as the dialog closes: the field would say it has the focus and take no
/// key. So the box's own window comes to the front before its field takes the focus, but only
/// from a window of Kumochi's own: with another app in front the window is asked nothing and the
/// field takes the focus as before. The Mac's sheet sits on its window, and the Mac never says a
/// window of its own is in front. A host that hides between the close and the frame is asked
/// nothing either. Mutations: leave the window where it is, ask for it after the field, ask for
/// it whatever is in front, read what is in front when the file window closes and not in the
/// frame of the request, or bring back a host that went meanwhile.
#[test]
fn the_boxs_window_comes_forward_before_its_field_as_the_file_window_closes() {
    use crate::platform::shell::chat::attach::ImageShown;
    use crate::platform::shell::chat::compose::Composer;
    use kumochi_shell_core::attach::Press;

    let (mut core, (actions, _reports), id, _) = opened_popout();
    shown_state(&mut core, id, |_| {});
    core.commit();
    let shows = |picking| {
        move |popout: &Rc<Popout>| {
            let image = Some(ImageShown {
                chips: Vec::new(),
                stamp: None,
                cut: None,
                picking,
                off: None,
                press: Press::Plain,
            });
            popout.view.composer(Composer {
                image,
                ..Composer::default()
            });
        }
    };
    let front = &crate::platform::attach_view::OURS_IN_FRONT;
    for (ours, expected) in [(true, &["window", "field"][..]), (false, &["field"])] {
        slot_turn(&mut core, &actions, shows(true));
        core.commit();
        front.set(Some(!ours));
        slot_turn(&mut core, &actions, shows(false));
        front.set(Some(ours));
        core.run_frame(time::now());
        core.run_component_tasks();
        let batch = core.commit().expect("the focus batch");
        assert_eq!(order(&batch, id), expected, "ours in front: {ours}");
    }
    slot_turn(&mut core, &actions, shows(true));
    core.commit();
    slot_turn(&mut core, &actions, shows(false));
    front.set(Some(true));
    let a = generation();
    slot_turn(&mut core, &actions, move |popout| {
        popout.ask(WindowAsk::Hide(a));
    });
    core.run_frame(time::now());
    core.run_component_tasks();
    let batch = core.commit().expect("the hide's batch");
    assert_eq!(order(&batch, id), ["field"], "a host that went meanwhile");
    front.set(None);
    if <crate::platform::Os as crate::platform::Panels>::OWN_FILE_WINDOW {
        assert!(!<crate::platform::Os as crate::platform::Panels>::own_window_in_front());
    }
}

/// The focus requests of `batch` in order: `window`'s own, and any field's.
fn order(batch: &nsh_core::MountBatch, id: NodeId) -> Vec<&'static str> {
    (batch.items.iter())
        .filter_map(|item| match item {
            MountItem::Command {
                id: window,
                command: Command::Desktop(command),
            } if *window == id && **command == DesktopCommand::Request(WindowRequest::Focus) => {
                Some("window")
            }
            MountItem::Command {
                command: Command::Focus,
                ..
            } => Some("field"),
            _ => None,
        })
        .collect()
}

fn mounted_hiding_popout() -> (
    Core<crate::platform::TextEngine>,
    SlotChannels,
    NodeId,
    nsh_core::main_thread::MainThreadTask,
) {
    let (mut core, (actions, reports), id, _) = opened_popout();
    shown_state(&mut core, id, |_| {});
    core.commit();
    let a = generation();
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(WindowEvent::Report(g, WindowReport::Shown))) if g == a
    ));
    slot_turn(&mut core, &actions, move |popout| {
        popout.ask(WindowAsk::Hide(a));
    });
    assert!(hide_batch(&mut core, id).expect("the hide batch").items.into_iter().any(
        |item| matches!(item, MountItem::Command { id: target, command: Command::Desktop(command) }
            if target == id && *command == DesktopCommand::Request(WindowRequest::Hide))
    ));
    let [hide_readback] = core
        .take_main_thread_tasks()
        .try_into()
        .expect("one hide readback");
    assert!(reports.is_empty(), "the hide reply is still held");
    (core, (actions, reports), id, hide_readback)
}

#[test]
fn repeat_show_cannot_settle_a_mounted_popout_hide() {
    let (mut core, (actions, reports), _, _hide_readback) = mounted_hiding_popout();
    let a = generation();
    slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(a)));
    assert_no_open_or_focus(core.commit());
    assert!(
        reports.is_empty(),
        "repeat Show(A) must not report Closed(A) before the hide reply; got {:?}",
        reports.try_recv().ok().and_then(|event| match event {
            NativeEvent::Window(event) => Some(event),
            _ => None,
        })
    );
    let b = successor();
    slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(b)));
    assert_no_open_or_focus(core.commit());
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(WindowEvent::Report(g, WindowReport::Closed))) if g == b
    ));
    assert!(reports.is_empty(), "only the unstarted B was refused");
}

#[test]
fn a_failed_mounted_popout_hide_is_not_native_removal() {
    let (mut core, (actions, reports), id, _hide_readback) = mounted_hiding_popout();
    let a = generation();
    slot_turn(&mut core, &actions, move |popout| {
        popout.finish_hide(a, false);
    });
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(WindowEvent::HideUnconfirmed(g))) if g == a
    ));
    assert!(
        reports.is_empty(),
        "no Closed(A) before committing A's removal"
    );
    let removed = core.commit().expect("the Core removal batch");
    assert!(
        removed
            .items
            .iter()
            .any(|item| matches!(item, MountItem::Delete { id: removed } if *removed == id))
    );
    assert_no_open_or_focus(Some(removed));
    assert!(reports.is_empty(), "Core deletion is not native teardown");
    let ran = Arc::new(AtomicBool::new(false));
    let task = Arc::clone(&ran);
    slot_turn(&mut core, &actions, |_| {
        spawn(async move {
            run_on_main_thread(move || task.store(true, Ordering::Release))
                .await
                .expect("the ordered task ran");
        });
    });
    let [barrier] = core
        .take_main_thread_tasks()
        .try_into()
        .expect("one ordered task");
    barrier.run();
    core.run_component_tasks();
    assert!(ran.load(Ordering::Acquire));
    assert!(reports.is_empty(), "an ordered task is not native teardown");
    let b = successor();
    slot_turn(&mut core, &actions, move |popout| {
        popout.finish_hide(a, true);
        popout.ask(show_tasks(a));
        popout.ask(show_tasks(b));
    });
    assert_no_open_or_focus(core.commit());
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(WindowEvent::Report(g, WindowReport::Closed))) if g == b
    ));
    assert!(reports.is_empty(), "A still owns the slot");
    assert!(
        core.take_main_thread_tasks().is_empty(),
        "an ordinary refusal cannot return any menu's foreground"
    );
}

#[test]
fn a_retiring_popout_returns_the_refused_standalone_tray_handoff_immediately() {
    let (mut core, (actions, reports), _, _hide_readback) = mounted_hiding_popout();
    let a = generation();
    slot_turn(&mut core, &actions, move |popout| {
        popout.finish_hide(a, false);
    });
    let Ok(NativeEvent::Window(finish @ WindowEvent::HideUnconfirmed(g))) = reports.try_recv()
    else {
        panic!("A ended its intent without release");
    };
    assert_eq!(g, a);
    core.commit().expect("A's Core removal");

    let tray = crate::platform::shell::tray_tests::standalone_popout_pick(finish);
    slot_turn(&mut core, &actions, move |popout| popout.ask(tray));
    assert_no_open_or_focus(core.commit());
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(WindowEvent::Report(g, WindowReport::Closed))) if g == successor()
    ));
    assert!(reports.is_empty(), "B's refusal did not release A");
    assert_eq!(
        core.take_main_thread_tasks().len(),
        1,
        "return the originating tray handoff during refusal, before the pump handles Closed(B)"
    );
}

#[test]
fn a_confirmed_hide_parks_the_same_popout_for_a_fresh_generation() {
    let (mut core, (actions, reports), id, _hide_readback) = mounted_hiding_popout();
    let bounds = rect(100.0, 80.0, 920.0, 720.0);
    let mut hidden = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
    hidden.visible = false;
    core.component_event(
        id,
        EventKind::Window,
        &EventPayload::Window(Box::new(NativeWindowEvent::State(Box::new(hidden)))),
    );
    let a = generation();
    slot_turn(&mut core, &actions, move |popout| {
        popout.finish_hide(a, true);
    });
    let parked = WindowEvent::Report(a, WindowReport::Closed);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(event)) if event == parked
    ));
    slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(a)));
    assert_no_open_or_focus(core.commit());
    assert!(reports.is_empty(), "parked A does not replay an old intent");

    let tray = crate::platform::shell::tray_tests::standalone_popout_pick(parked);
    slot_turn(&mut core, &actions, move |popout| popout.ask(tray));
    let mut shown = Vec::new();
    for item in core.commit().expect("the reuse batch").items {
        if let MountItem::Command {
            id,
            command: Command::Desktop(command),
        } = item
        {
            assert!(!matches!(*command, DesktopCommand::OpenWindow(_)));
            assert_ne!(
                *command,
                DesktopCommand::Request(WindowRequest::Focus),
                "a reused host takes the keyboard only once admitted"
            );
            if *command == DesktopCommand::Request(WindowRequest::Show) {
                shown.push(id);
            }
        }
    }
    assert_eq!(shown, [id], "the same mounted host shows for B");
    assert!(
        core.take_main_thread_tasks().is_empty(),
        "the accepted menu ask keeps its handoff"
    );
    assert!(reports.is_empty(), "B has not been reported visible yet");
}

#[test]
fn a_reused_popout_is_not_shown_from_a_parked_hosts_old_visible_state() {
    let (mut core, (actions, reports), id, _hide_readback) = mounted_hiding_popout();
    let a = generation();
    slot_turn(&mut core, &actions, move |popout| {
        popout.finish_hide(a, true);
    });
    let parked = WindowEvent::Report(a, WindowReport::Closed);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Window(event)) if event == parked
    ));

    let b = successor();
    slot_turn(&mut core, &actions, move |popout| popout.ask(show_tasks(b)));
    let mut shown = Vec::new();
    for item in core.commit().expect("the reuse batch").items {
        if let MountItem::Command {
            id,
            command: Command::Desktop(command),
        } = item
        {
            assert!(!matches!(*command, DesktopCommand::OpenWindow(_)));
            assert_ne!(
                *command,
                DesktopCommand::Request(WindowRequest::Focus),
                "a reused host takes the keyboard only once admitted"
            );
            if *command == DesktopCommand::Request(WindowRequest::Show) {
                shown.push(id);
            }
        }
    }
    assert_eq!(shown, [id], "the same mounted host shows for B");
    assert_eq!(
        reports.try_recv().ok().and_then(|event| match event {
            NativeEvent::Window(event) => Some(event),
            _ => None,
        }),
        None,
        "the hide receipt and B's show request are not a new native visibility report"
    );
}

#[test]
fn a_queued_window_restore_loses_authority_when_the_session_retires() {
    use crate::platform::shortcut::{ACTIVE, Lease, REQUESTED};
    use kumochi_protocol::message::Incarnation;
    use kumochi_shell_core::link::Session;

    let session = Session::detached(3, Incarnation(1));
    let request = ShortcutRestore {
        lease: PairedLease(
            Lease {
                serial: 7,
                epoch: 41,
            },
            session.clone(),
        ),
        retired: Arc::default(),
        landing: Landing::Tab(Tab::Chat),
    };
    REQUESTED.store(7, Ordering::SeqCst);
    ACTIVE.store(41, Ordering::SeqCst);
    let admitted = request.current();
    session.close();
    let retired = request.current();
    ACTIVE.store(0, Ordering::SeqCst);
    REQUESTED.store(0, Ordering::SeqCst);
    assert_eq!((admitted, retired), (true, false));
}

struct BackgroundRestore<const REFUSED_SHORTCUT: bool>;

impl<const REFUSED_SHORTCUT: bool> Component for BackgroundRestore<REFUSED_SHORTCUT> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (natives, reports) = async_channel::unbounded();
        let view = ViewState::new();
        let popout = Popout::new(
            Owner::detached(),
            natives,
            view,
            signal(Mood::Ready),
            Settings::new(crate::platform::shortcut_section),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
            Rc::default(),
        );
        let generation = generation();
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Minimized,
        }));
        let header = Header::mounted(
            view.selected(Landing::Tab(Tab::Tasks)),
            Some(popout.focus_landing),
        );
        popout.mounted.replace(Some(Rc::new(Mounted {
            header,
            field: element_ref(),
            editor: BoxEditor::new(view.editors()),
            marker: element_ref(),
            reused: Cell::default(),
            writer: Cell::default(),
        })));
        if REFUSED_SHORTCUT {
            refuse_shortcut(&popout);
        }
        let bounds = rect(100.0, 80.0, 920.0, 720.0);
        let restored = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        popout.report_state(Some(restored));
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Window(WindowEvent::Report(current, WindowReport::Shown))) if current == generation
        ));
        assert!(header.admitted.get_untracked());
        assert_eq!(header.navigation.get_untracked().tab(), Tab::Tasks);
        let mut focused = restored;
        focused.focused = true;
        popout.report_state(Some(focused));
        assert_eq!(header.navigation.get_untracked().tab(), Tab::Tasks);
        assert!(
            reports.is_empty(),
            "focus alone did not report a second restore"
        );
        nsh_core::element::text("restored")
    }
}

fn refuse_shortcut(popout: &Popout) {
    use crate::platform::shortcut::{ACTIVE, Lease, REQUESTED};
    use kumochi_protocol::message::Incarnation;
    use kumochi_shell_core::link::Session;

    let request = ShortcutRestore {
        lease: PairedLease(
            Lease {
                serial: u64::MAX,
                epoch: 41,
            },
            Session::detached(3, Incarnation(1)),
        ),
        retired: Arc::default(),
        landing: Landing::Tab(Tab::Chat),
    };
    let serial = REQUESTED.swap(u64::MAX, Ordering::SeqCst);
    let active = ACTIVE.swap(41, Ordering::SeqCst);
    let live = request.current();
    popout.shortcut.replace(Some(request.clone()));
    popout.finish_shortcut(&request, Some(false));
    ACTIVE.store(active, Ordering::SeqCst);
    REQUESTED.store(serial, Ordering::SeqCst);
    assert!(live, "only the native failure can retire this attempt");
    assert!(popout.shortcut.borrow().is_none());
}

#[test]
fn a_minimized_window_restores_in_the_background_without_selecting_a_tab() {
    mount_restore::<false>();
}

#[test]
fn a_failed_shortcut_cannot_select_a_tab_on_later_manual_focus() {
    mount_restore::<true>();
}

fn mount_restore<const REFUSED_SHORTCUT: bool>() {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(520.0), px(600.0)),
    );
    core.mount_root(&Root::new::<BackgroundRestore<REFUSED_SHORTCUT>>(|| ()));
    let batch = core.commit().expect("the restored window fixture mounted");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "restored"
    )));
}

#[test]
fn minimized_state_is_not_a_hide_receipt_and_a_late_receipt_cannot_close_a_reopen() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let popout = Popout::new(
        Owner::detached(),
        natives,
        ViewState::new(),
        signal(Mood::Ready),
        Settings::new(crate::platform::shortcut_section),
        HeaderKumo {
            facts: computed(|| Told::UNLINKED),
            spoken: VoiceLevel::default(),
        },
        Rc::default(),
    );
    let generation = generation();
    popout.life.set(Some(Life {
        generation,
        stage: Stage::Hiding,
    }));
    let mut minimized = WindowState::default();
    minimized.minimized = true;
    popout.report_state(Some(minimized));
    assert!(
        reports.is_empty(),
        "the minimized taskbar entry can still be visible"
    );
    popout.finish_hide(generation, false);
    assert!(
        matches!(reports.try_recv(), Ok(NativeEvent::Window(WindowEvent::HideUnconfirmed(current))) if current == generation)
    );
    popout.life.set(Some(Life {
        generation,
        stage: Stage::Opening,
    }));
    popout.finish_hide(generation, true);
    assert!(reports.is_empty(), "a late hide cannot close an arrival");
}

#[test]
fn an_unconfirmed_hide_closes_the_window_and_a_confirmed_one_keeps_it() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let popout = Popout::new(
        Owner::detached(),
        natives,
        ViewState::new(),
        signal(Mood::Ready),
        Settings::new(crate::platform::shortcut_section),
        HeaderKumo {
            facts: computed(|| Told::UNLINKED),
            spoken: VoiceLevel::default(),
        },
        Rc::default(),
    );
    let generation = generation();
    for (hidden, expected) in [
        (true, WindowEvent::Report(generation, WindowReport::Closed)),
        (false, WindowEvent::HideUnconfirmed(generation)),
    ] {
        // The framework's app-root ref has no platform window and ignores close requests.
        popout
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Hiding,
        }));
        popout.finish_hide(generation, hidden);
        assert_eq!(popout.window.borrow().is_some(), hidden, "hidden: {hidden}");
        assert!(matches!(reports.try_recv(), Ok(NativeEvent::Window(event)) if event == expected));
    }
}

#[test]
fn minimizing_a_window_before_its_first_focus_refuses_the_arrival() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let popout = Popout::new(
        Owner::detached(),
        natives,
        ViewState::new(),
        signal(Mood::Ready),
        Settings::new(crate::platform::shortcut_section),
        HeaderKumo {
            facts: computed(|| Told::UNLINKED),
            spoken: VoiceLevel::default(),
        },
        Rc::default(),
    );
    let generation = generation();
    popout.life.set(Some(Life {
        generation,
        stage: Stage::Opening,
    }));
    let mut minimized = WindowState::default();
    minimized.minimized = true;
    popout.report_state(Some(minimized));
    assert!(
        matches!(reports.try_recv(), Ok(NativeEvent::Window(WindowEvent::HideUnconfirmed(current))) if current == generation)
    );
    assert!(
        matches!(popout.life.get_untracked(), Some(Life { generation: current, stage: Stage::Retiring }) if current == generation)
    );
}

struct Remembered<const X: i32>;

impl<const X: i32> Component for Remembered<X> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        if X != 0 {
            Storage::set_item(
                "nsh.window:popout",
                format!(r#"{{"bounds":{{"origin":{{"x":{X},"y":150}},"size":{{"width":805,"height":610}}}}}}"#),
            ).expect("the saved placement");
        }
        view().child(declaration().content(view))
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Points> {
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

fn opens<const X: i32>() -> OpenWindow {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(1.0), px(1.0)),
    );
    core.set_environment(Environment {
        os: Os::Windows,
        ..Environment::default()
    });
    let mut primary = Display::default();
    primary.id = DisplayId::from_name(b"primary");
    primary.primary = true;
    primary.bounds = rect(0.0, 0.0, 1600.0, 1000.0);
    primary.visible_bounds = rect(0.0, 0.0, 1600.0, 970.0);
    core.set_displays(vec![primary].into());
    core.mount_root(&Root::new::<Remembered<X>>(|| ()));
    core.commit()
        .expect("the window mounted")
        .items
        .into_iter()
        .find_map(|item| {
            if let MountItem::Command {
                command: Command::Desktop(command),
                ..
            } = item
                && let DesktopCommand::OpenWindow(open) = *command
            {
                Some(*open)
            } else {
                None
            }
        })
        .expect("the platform's open-window request")
}

#[test]
fn first_open_centers_on_primary_and_kept_bounds_must_be_reachable() {
    let fresh = opens::<0>();
    assert_eq!(fresh.options.kind, WindowKind::Normal);
    assert_eq!(fresh.options.default_position, Some(WindowPosition::Center));
    assert_eq!(
        fresh.options.display,
        Some(DisplayId::from_name(b"primary"))
    );
    assert_eq!(fresh.options.default_size, Some(size(px(920.0), px(720.0))));
    assert_eq!(
        fresh.options.attributes.min_size,
        Some(Some(size(px(520.0), px(480.0))))
    );
    assert_eq!(fresh.options.attributes.taskbar, Some(true));
    assert_eq!(fresh.placement, None);
    assert_eq!(
        opens::<120>().placement.map(|p| p.bounds),
        Some(rect(120.0, 150.0, 805.0, 610.0))
    );
    assert_eq!(
        opens::<1700>().placement.map(|p| p.bounds),
        Some(rect(397.5, 180.0, 805.0, 610.0))
    );
}

struct OpeningWithoutFocus;

impl Component for OpeningWithoutFocus {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (natives, reports) = async_channel::unbounded();
        let view = ViewState::new();
        let popout = Popout::new(
            Owner::detached(),
            natives,
            view,
            signal(Mood::Ready),
            Settings::new(crate::platform::shortcut_section),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
            Rc::default(),
        );
        let generation = generation();
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Opening,
        }));
        popout
            .focus_landing
            .replace(Some(FieldLanding::OnFocus(Landing::Tab(Tab::Settings))));
        let header = Header::mounted(
            view.selected(Landing::Tab(Tab::Settings)),
            Some(popout.focus_landing),
        );
        popout.mounted.replace(Some(Rc::new(Mounted {
            header,
            field: element_ref(),
            editor: BoxEditor::new(view.editors()),
            marker: element_ref(),
            reused: Cell::default(),
            writer: Cell::default(),
        })));
        let bounds = rect(100.0, 80.0, 520.0, 760.0);
        let shown = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        assert!(shown.visible && !shown.focused);
        popout.report_state(Some(shown));
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Window(WindowEvent::Report(current, WindowReport::Shown))) if current == generation
        ));
        assert!(
            header.admitted.get_untracked(),
            "visible contents show without focus"
        );
        assert!(matches!(
            popout.life.get_untracked(),
            Some(Life { generation: current, stage: Stage::Shown }) if current == generation
        ));
        assert_eq!(
            popout.focus_landing.get().map(FieldLanding::target),
            Some(Landing::Tab(Tab::Settings)),
            "the tab still waits for focus"
        );
        let mut focused = shown;
        focused.focused = true;
        popout.report_state(Some(focused));
        assert!(
            reports.is_empty(),
            "focus after admission reports nothing more"
        );
        assert_eq!(popout.focus_landing.get(), None);
        nsh_core::element::text("shown")
    }
}

#[test]
fn an_opening_window_shows_its_contents_when_visible_though_focus_never_comes() {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(520.0), px(600.0)),
    );
    core.mount_root(&Root::new::<OpeningWithoutFocus>(|| ()));
    let batch = core.commit().expect("the opening window fixture mounted");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "shown"
    )));
}

struct ReusedWithoutFocus;

impl Component for ReusedWithoutFocus {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (natives, reports) = async_channel::unbounded();
        let view = ViewState::new();
        let popout = Popout::new(
            Owner::detached(),
            natives,
            view,
            signal(Mood::Ready),
            Settings::new(crate::platform::shortcut_section),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
            Rc::default(),
        );
        let generation = generation();
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Shown,
        }));
        popout
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        let header = Header::mounted(
            view.selected(Landing::Tab(Tab::Tasks)),
            Some(popout.focus_landing),
        );
        header.admitted.set(true);
        popout.mounted.replace(Some(Rc::new(Mounted {
            header,
            field: element_ref(),
            editor: BoxEditor::new(view.editors()),
            marker: element_ref(),
            reused: Cell::default(),
            writer: Cell::default(),
        })));
        popout.show(generation, Landing::Tab(Tab::Settings));
        assert_eq!(header.navigation.get_untracked().tab(), Tab::Settings);
        assert!(header.admitted.get_untracked(), "the contents stay shown");
        assert_eq!(
            popout.focus_landing.get().map(FieldLanding::target),
            Some(Landing::Tab(Tab::Settings)),
            "the field still waits for focus"
        );
        assert!(reports.is_empty(), "a reuse reports nothing new");
        nsh_core::element::text("reused")
    }
}

struct RefusedLandingThenRestore;

impl Component for RefusedLandingThenRestore {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::shortcut::{ACTIVE, Lease, REQUESTED};
        use kumochi_protocol::message::Incarnation;
        use kumochi_shell_core::link::Session;
        use kumochi_shell_core::presence::navigation::{Row, SettingsTarget};

        let (natives, _reports) = async_channel::unbounded();
        let view = ViewState::new();
        let popout = Popout::new(
            Owner::detached(),
            natives,
            view,
            signal(Mood::Ready),
            Settings::new(crate::platform::shortcut_section),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
            Rc::default(),
        );
        let generation = generation();
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Shown,
        }));
        popout
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        let header = Header::mounted(
            view.selected(Landing::Tab(Tab::Chat)),
            Some(popout.focus_landing),
        );
        header.admitted.set(true);
        popout.mounted.replace(Some(Rc::new(Mounted {
            header,
            field: element_ref(),
            editor: BoxEditor::new(view.editors()),
            marker: element_ref(),
            reused: Cell::default(),
            writer: Cell::default(),
        })));
        // The tray asks for a Settings row, but the window never gets focus.
        let landing = Landing::Settings(SettingsTarget::Row(Row::ShowScreen));
        popout.show(generation, landing);
        let bounds = rect(100.0, 80.0, 920.0, 720.0);
        let state = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        popout.report_state(Some(state));
        assert_eq!(
            popout.focus_landing.get().map(FieldLanding::target),
            Some(landing),
            "a refused focus keeps the landing"
        );
        // The window shortcut then owns the next focus.
        let request = ShortcutRestore {
            lease: PairedLease(
                Lease {
                    serial: 7,
                    epoch: 41,
                },
                Session::detached(3, Incarnation(1)),
            ),
            retired: Arc::default(),
            landing: Landing::Tab(Tab::Chat),
        };
        REQUESTED.store(7, Ordering::SeqCst);
        ACTIVE.store(41, Ordering::SeqCst);
        popout.restore_shortcut(generation, Landing::Tab(Tab::Chat), request.lease);
        assert_eq!(
            popout.focus_landing.get(),
            None,
            "the restore takes the landing"
        );
        let pending = popout.shortcut.borrow().clone().expect("the restore waits");
        popout.finish_shortcut(&pending, Some(true));
        let mut focused = state;
        focused.focused = true;
        popout.report_state(Some(focused));
        ACTIVE.store(0, Ordering::SeqCst);
        REQUESTED.store(0, Ordering::SeqCst);
        assert_eq!(
            header.navigation.get_untracked().tab(),
            Tab::Chat,
            "the shortcut's tab lands, not the refused row"
        );
        nsh_core::element::text("landed")
    }
}

struct SettingsLandingBecomesRow;

impl Component for SettingsLandingBecomesRow {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::shortcut::{ACTIVE, Lease, REQUESTED};
        use kumochi_protocol::message::Incarnation;
        use kumochi_shell_core::link::Session;
        use kumochi_shell_core::presence::navigation::{Row, SettingsTarget};

        let (natives, _reports) = async_channel::unbounded();
        let view = ViewState::new();
        let popout = Popout::new(
            Owner::detached(),
            natives,
            view,
            signal(Mood::Ready),
            Settings::new(crate::platform::shortcut_section),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
            Rc::default(),
        );
        let generation = generation();
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Shown,
        }));
        popout
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        let header = Header::mounted(
            view.selected(Landing::Tab(Tab::Chat)),
            Some(popout.focus_landing),
        );
        header.admitted.set(true);
        popout.mounted.replace(Some(Rc::new(Mounted {
            header,
            field: element_ref(),
            editor: BoxEditor::new(view.editors()),
            marker: element_ref(),
            reused: Cell::default(),
            writer: Cell::default(),
        })));
        let landing = Landing::Settings(SettingsTarget::Row(Row::ShowScreen));
        popout.show(generation, landing);
        let bounds = rect(100.0, 80.0, 920.0, 720.0);
        let mut focused =
            WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        focused.focused = true;
        popout.report_state(Some(focused));
        assert_eq!(
            header.row.get(),
            Some(Row::ShowScreen),
            "a shown landing becomes the row focus"
        );
        header.row.set(None);
        let request = ShortcutRestore {
            lease: PairedLease(
                Lease {
                    serial: 7,
                    epoch: 41,
                },
                Session::detached(3, Incarnation(1)),
            ),
            retired: Arc::default(),
            landing,
        };
        REQUESTED.store(7, Ordering::SeqCst);
        ACTIVE.store(41, Ordering::SeqCst);
        popout.restore_shortcut(generation, landing, request.lease);
        let pending = popout.shortcut.borrow().clone().expect("the restore waits");
        popout.finish_shortcut(&pending, Some(true));
        ACTIVE.store(0, Ordering::SeqCst);
        REQUESTED.store(0, Ordering::SeqCst);
        assert_eq!(
            header.row.get(),
            Some(Row::ShowScreen),
            "a restored shortcut lands its row"
        );
        nsh_core::element::text("rowed")
    }
}

/// A Settings landing becomes the row focus, both from a shown window and from a restored
/// shortcut. Mutation: either `n.settings(Some(target))` becomes `n.settings(None)`.
#[test]
fn a_settings_landing_becomes_the_row_focus() {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(520.0), px(600.0)),
    );
    core.mount_root(&Root::new::<SettingsLandingBecomesRow>(|| ()));
    let batch = core.commit().expect("the row landing fixture mounted");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "rowed"
    )));
}

/// A refused landing is dropped when the window shortcut restores: the shortcut's tab lands,
/// not the old row. Mutation: clear the tab alone, leaving the row pending.
#[test]
fn a_restored_shortcut_drops_a_refused_landing() {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(520.0), px(600.0)),
    );
    core.mount_root(&Root::new::<RefusedLandingThenRestore>(|| ()));
    let batch = core.commit().expect("the restored landing fixture mounted");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "landed"
    )));
}

/// A tray open that reuses a shown pop-out for another tab shows that tab at once, though focus
/// is refused; only the tab's field waits for focus. Mutation: select the tab only on a fresh
/// generation.
#[test]
fn a_reused_window_shows_the_requested_tab_though_focus_never_comes() {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(520.0), px(600.0)),
    );
    core.mount_root(&Root::new::<ReusedWithoutFocus>(|| ()));
    let batch = core.commit().expect("the reused window fixture mounted");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "reused"
    )));
}
