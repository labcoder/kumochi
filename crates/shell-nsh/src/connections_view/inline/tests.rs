use std::cell::Cell;

use nsh_core::element::{Component, NoEvent, Root, Scope};
use nsh_core::sensitive::Refused;
use nsh_core::{Core, EventKind, EventPayload, MountItem, Points, Size};

use super::*;

const SHOWN: SensitiveState = SensitiveState {
    visit: 1,
    epoch: 11,
    filled: true,
    shown: true,
};

thread_local! {
    static EXERCISE: Cell<Option<fn(Editor)>> = const { Cell::new(None) };
    static CONTROLS: Cell<Option<[nsh_core::NodeId; 2]>> = const { Cell::new(None) };
}

struct BoundRow;

impl Component for BoundRow {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let editor = Editor::new(computed(|| false));
        let owner = Arc::new(());
        editor.binding.replace(Some(KeyBinding::detached(&owner)));
        editor.ready.set(true);
        editor.observe(SHOWN);
        view()
            .on_press(move |(): &()| {
                assert_eq!(Arc::strong_count(&owner), 1);
                CONTROLS.set(Some([
                    editor.eye.node().unwrap(),
                    editor.button.node().unwrap(),
                ]));
                EXERCISE.get().unwrap()(editor);
                EXERCISE.set(None);
            })
            .child(controls(editor, computed(|| false), || true))
    }
}

fn exercise(f: fn(Editor)) -> Vec<MountItem> {
    mounted(f).0.commit().map_or_default(|b| b.items)
}

fn mounted(f: fn(Editor)) -> (Core<crate::platform::TextEngine>, [nsh_core::NodeId; 2]) {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        Size::new(Points(332.), Points(900.)),
    );
    core.set_tokens(crate::ui::theme::tokens().unwrap());
    core.mount_root(&Root::new::<BoundRow>(|| ()));
    let items = core.commit().unwrap().items;
    let trigger = items
        .iter()
        .find_map(|item| match item {
            MountItem::Create { id, .. } if core.listens(*id, EventKind::Press) => Some(*id),
            _ => None,
        })
        .unwrap();
    EXERCISE.set(Some(f));
    assert!(core.component_event(
        trigger,
        EventKind::Press,
        &EventPayload::Press(nsh_core::PressEvent::default())
    ));
    assert!(EXERCISE.take().is_none());
    let [eye, submit] = CONTROLS.take().unwrap();
    assert_ne!(eye, submit);
    for button in [eye, submit] {
        assert!(core.listens(button, EventKind::Press));
        assert!(items.iter().any(|item| matches!(item,
            MountItem::ViewProps { id, props } if *id == button
                && props.focus_stop(true)
                && props.accessibility.state.pressed.is_some() == (button == eye)
        )));
    }
    (core, [eye, submit])
}

#[derive(Default)]
struct EditorCalls(RefCell<Vec<(&'static str, Ticket)>>);

impl sensitive::Editors for EditorCalls {
    fn take(&self, _: Ticket) -> Result<(SensitiveText, SensitiveState), Refused> {
        Err(Refused::Unsupported)
    }

    fn fill(&self, _: Ticket, _: &SensitiveText) -> Result<SensitiveState, Refused> {
        Err(Refused::Unsupported)
    }

    fn clear(&self, _: Ticket) -> Result<SensitiveState, Refused> {
        Err(Refused::Unsupported)
    }

    fn show(&self, _: Ticket, _: bool) -> Result<SensitiveState, Refused> {
        Err(Refused::Unsupported)
    }

    fn take_if(
        &self,
        ticket: Ticket,
        live: &dyn Fn() -> bool,
    ) -> Result<(SensitiveText, SensitiveState), Refused> {
        if !live() {
            return Err(Refused::Stale);
        }
        self.0.borrow_mut().push(("take", ticket));
        Ok((
            SensitiveText::new("sample".into()),
            SensitiveState {
                epoch: ticket.epoch + 1,
                ..Default::default()
            },
        ))
    }

    fn show_if(
        &self,
        ticket: Ticket,
        _: bool,
        live: &dyn Fn() -> bool,
    ) -> Result<SensitiveState, Refused> {
        if live() {
            self.0.borrow_mut().push(("show", ticket));
        }
        Err(Refused::Stale)
    }
}

#[test]
fn accepted_submit_supersedes_show_before_either_queue_can_reveal() {
    thread_local! {
        static GESTURES: Cell<Option<(Ticket, Gestures<()>)>> = const { Cell::new(None) };
    }
    let calls = Rc::new(EditorCalls::default());
    sensitive::install(Rc::<EditorCalls>::clone(&calls));
    for main_first in [false, true] {
        let (mut core, [eye, submit]) = mounted(|editor| {
            let masked = SensitiveState {
                epoch: 12,
                shown: false,
                ..SHOWN
            };
            editor.observe(masked);
            let (press, intent) = async_channel::bounded(1);
            let (submit, submissions) = async_channel::bounded(1);
            editor.intent.replace(Some(intent));
            editor.submissions.replace(Some(submissions));
            let gestures = Gestures {
                authority: editor.binding.get().unwrap(),
                paste: async_channel::bounded(1).0,
                intent: press,
                shows: RefCell::default(),
                submit,
                pending: RefCell::default(),
            };
            let ticket = Ticket {
                node: editor.field.node().unwrap(),
                epoch: masked.epoch,
            };
            assert!(gestures.eye(masked));
            GESTURES.set(Some((ticket, gestures)));
        });
        let (ticket, gestures) = GESTURES.take().unwrap();
        let press = EventPayload::Press(nsh_core::PressEvent::default());
        assert!(core.component_event(eye, EventKind::Press, &press));
        core.run_component_tasks();
        assert!(gestures.submit(ticket));
        assert!(!gestures.eye(SensitiveState {
            epoch: ticket.epoch,
            shown: false,
            ..SHOWN
        }));
        if main_first {
            for task in core.take_main_thread_tasks() {
                task.run();
            }
        }
        assert!(core.component_event(submit, EventKind::Press, &press));
        assert!(core.component_event(submit, EventKind::Press, &press));
        core.run_component_tasks();
        for task in core.take_main_thread_tasks() {
            task.run();
        }
        assert_eq!(calls.0.take(), [("take", ticket)]);
        core.run_component_tasks();
        assert!(gestures.available());
    }
}

#[test]
fn a_lost_binding_cannot_revive_a_queued_show_or_complete_a_take() {
    exercise(|editor| {
        let owner = Arc::new(());
        let authority = KeyBinding::detached(&owner);
        editor.binding.replace(Some(authority.clone()));
        let (submit, submissions) = async_channel::bounded(1);
        editor.submissions.replace(Some(submissions));
        let (press, intents) = async_channel::bounded(1);
        let gestures = Gestures::<()> {
            authority,
            paste: async_channel::bounded(1).0,
            intent: press,
            shows: RefCell::default(),
            submit,
            pending: RefCell::default(),
        };
        let masked = SensitiveState {
            epoch: 12,
            shown: false,
            ..SHOWN
        };
        editor.observe(masked);
        let ticket = Ticket {
            node: editor.field.node().unwrap(),
            epoch: masked.epoch,
        };
        assert!(gestures.eye(masked));
        assert!(gestures.submit(ticket));
        let request = editor.accept_submit().unwrap();
        assert_eq!(request.ticket, ticket);
        editor.reveal(intents.try_recv().unwrap());
        assert!(request.live());
        drop(owner);
        assert!(!request.live());
        assert!(!editor.finish(&request, None));
        assert!(!gestures.submit(ticket));
        assert!(!gestures.eye(masked));
        assert!(editor.accept_submit().is_none());
    });
}

#[test]
fn losing_the_binding_during_capture_never_publishes_either_receipt() {
    let owner = Arc::new(());
    let (paste, reads) = async_channel::bounded(1);
    let (submit, submissions) = async_channel::bounded(1);
    let gestures = Gestures {
        authority: KeyBinding::detached(&owner),
        paste,
        intent: async_channel::bounded(1).0,
        shows: RefCell::default(),
        submit,
        pending: RefCell::default(),
    };
    let selection = Arc::new(());
    let ticket = Ticket { node: 7, epoch: 12 };
    let captured = gestures.capture(ticket.epoch, Arc::downgrade(&selection), || {
        assert!(!gestures.submit(ticket));
        drop(owner);
        Some(())
    });
    assert!(captured.is_none());
    assert!(!gestures.available());
    assert!(reads.is_empty() && submissions.is_empty());
}

#[test]
fn initialization_retries_only_a_stale_bind_at_a_newer_epoch() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let observed = signal(None);
    let attempts = stored(Vec::new());
    initialize(observed, move |after| {
        attempts.with(|v| v.push((observed.get_untracked().unwrap().epoch, after)));
    });
    let publish = |epoch| {
        observed.set(Some(SensitiveState {
            epoch,
            ..SensitiveState::default()
        }));
    };
    let issued = || attempts.with(|v| v.iter().map(|a| a.0).collect::<Vec<_>>());
    publish(1);
    publish(2);
    assert_eq!(issued(), [1]);
    let after = attempts.with(|v| v[0].1);
    after.set(Some(1));
    assert_eq!(issued(), [1, 2]);
    after.set(Some(2));
    assert_eq!(issued(), [1, 2]);
    publish(3);
    publish(4);
    assert_eq!(issued(), [1, 2, 3]);
}

#[test]
fn escape_or_a_different_empty_epoch_supersedes_the_queued_take() {
    exercise(|editor| {
        let request = editor.begin(None).unwrap();
        let empty = SensitiveState {
            epoch: 12,
            ..SensitiveState::default()
        };
        editor.observe(empty);
        assert!(!editor.refused(&request, None));
        assert_eq!(editor.error.get_untracked(), None);
        editor.observe(SensitiveState { epoch: 13, ..SHOWN });
        let next = editor.begin(None).unwrap();
        editor.observe(SensitiveState { epoch: 15, ..empty });
        assert!(!editor.refused(&next, Some(SensitiveState { epoch: 14, ..empty })));
        assert_eq!(editor.error.get_untracked(), None);
        assert_eq!(editor.observed.get_untracked().unwrap().epoch, 15);
    });
}

#[test]
fn only_show_is_unavailable_from_paste_acceptance_through_completion() {
    exercise(|editor| {
        let masked = SensitiveState {
            epoch: 12,
            shown: false,
            ..SHOWN
        };
        editor.observe(masked);
        let lease = Arc::new(());
        let (tx, rx) = async_channel::bounded(1);
        let (press, intent) = async_channel::bounded(1);
        let gestures = Gestures {
            authority: editor.binding.get().unwrap(),
            paste: tx,
            intent: press,
            shows: RefCell::default(),
            submit: async_channel::bounded(1).0,
            pending: RefCell::default(),
        };
        let pending = gestures
            .capture(12, Arc::downgrade(&lease), || Some(()))
            .unwrap();
        assert!(!gestures.eye(masked));
        let (request, ()) = rx.try_recv().unwrap().start(editor).unwrap();
        assert!(!gestures.eye(masked));
        assert!(gestures.eye(SHOWN));
        assert_eq!(intent.try_recv().unwrap().state, SHOWN);
        assert!(editor.finish(&request, None));
        assert_eq!(pending.strong_count(), 0);
        assert!(gestures.eye(masked));
        assert_eq!(intent.try_recv().unwrap().state, masked);
    });
}

#[test]
fn masked_draft_offers_no_enabled_show_during_a_read() {
    let items = exercise(|editor| {
        let lease = Arc::new(());
        editor.observe(SensitiveState {
            epoch: 12,
            shown: false,
            ..SHOWN
        });
        Paste::capture(12, Arc::downgrade(&lease), Instant::now(), || Some(()))
            .unwrap()
            .start(editor)
            .unwrap();
    });
    let eye = items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.state.pressed == Some(nsh_core::Checked::False)
                    && props.accessibility.state.disabled =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("disabled Show toggle");
    let opacity = items.iter().find_map(|item| match item {
        MountItem::ViewStyle { id, style } if *id == eye => Some(style.opacity),
        _ => None,
    });
    assert_eq!(opacity, Some(0.5));
}

#[test]
fn queued_paste_keeps_the_gesture_stamp_deadline_and_selection() {
    exercise(|editor| {
        let board = Cell::new(7);
        let selection = Arc::new(());
        let expired = Instant::now().checked_sub(TIMEOUT).unwrap();
        assert!(
            Paste::<u32>::capture(11, Arc::downgrade(&selection), expired, || {
                panic!("expired read")
            })
            .is_none()
        );
        let stale =
            Paste::capture(10, Arc::downgrade(&selection), Instant::now(), || Some(7)).unwrap();
        assert!(stale.start(editor).is_none());
        let accepted = Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
        let receipt = Paste::capture(11, Arc::downgrade(&selection), accepted, || {
            Some(board.get())
        })
        .unwrap();
        let pending = Arc::downgrade(&receipt.pending);
        board.set(8);
        let (request, expected) = receipt.start(editor).unwrap();
        assert_eq!(expected, 7);
        assert_ne!(board.get(), expected);
        assert_eq!(request.deadline, accepted + TIMEOUT);
        assert!(request.live());
        assert!(pending.ptr_eq(&request.current));
        drop(selection);
        assert!(!request.live());
        let reentrant = Arc::new(());
        assert!(
            Paste::capture(11, Arc::downgrade(&reentrant), Instant::now(), || {
                drop(reentrant);
                Some(8)
            })
            .is_none()
        );
        assert!(
            Paste::<u32>::capture(11, Weak::new(), Instant::now(), || panic!("stale read"))
                .is_none()
        );
    });
}

#[test]
fn a_bare_submit_after_a_queued_paste_loses_focus_cannot_take_the_old_draft() {
    exercise(|editor| {
        let selection = Arc::new(());
        let receipt =
            Paste::capture(11, Arc::downgrade(&selection), Instant::now(), || Some(())).unwrap();
        drop(selection);
        assert!(receipt.start(editor).is_none());
        editor.observe(SensitiveState {
            epoch: 12,
            shown: false,
            ..SHOWN
        });
        editor.submit();
        assert!(editor.pending.with(|p| p.is_none()));
    });
}

#[test]
fn submit_spends_one_bound_ticket_and_cannot_cross_paste_or_a_successor_draft() {
    exercise(|editor| {
        let (paste, receipts) = async_channel::bounded(1);
        let (submit, submissions) = async_channel::bounded(1);
        editor.submissions.replace(Some(submissions));
        let gestures = Gestures {
            authority: editor.binding.get().unwrap(),
            paste,
            submit,
            intent: async_channel::bounded(1).0,
            shows: RefCell::default(),
            pending: RefCell::default(),
        };
        let a = Ticket {
            node: editor.field.node().unwrap(),
            epoch: SHOWN.epoch,
        };
        let selection = Arc::new(());
        gestures
            .capture(a.epoch, Arc::downgrade(&selection), || {
                assert!(!gestures.available());
                assert!(!gestures.submit(a));
                Some(())
            })
            .unwrap();
        drop(selection);
        assert!(!gestures.submit(a));
        assert!(receipts.try_recv().unwrap().start(editor).is_none());
        assert!(editor.accept_submit().is_none());
        assert!(gestures.submit(a));
        assert!(!gestures.submit(a));
        let b = Ticket {
            epoch: a.epoch + 1,
            ..a
        };
        editor.observe(SensitiveState {
            epoch: b.epoch,
            ..SHOWN
        });
        assert!(editor.accept_submit().is_none());
        assert!(gestures.submit(Ticket {
            node: b.node + 1,
            ..b
        }));
        assert!(editor.accept_submit().is_none());
        assert!(gestures.submit(b));
        let request = editor.accept_submit().unwrap();
        assert_eq!(request.ticket, b);
        assert!(editor.accept_submit().is_none());
        assert!(!gestures.submit(b));
        assert!(editor.finish(&request, None));
        assert!(gestures.available());
    });
}

#[test]
fn pending_paste_disables_submit_and_enter_never_replays() {
    let items = exercise(|editor| {
        let lease = Arc::new(());
        let (request, ()) = Paste::capture(11, Arc::downgrade(&lease), Instant::now(), || Some(()))
            .unwrap()
            .start(editor)
            .unwrap();
        editor.submit();
        assert!(request.live());
        assert!(editor.reading.get_untracked());
    });
    let disabled = items
        .iter()
        .filter_map(|item| match item {
            MountItem::ViewProps { props, .. } if props.accessibility.state.disabled => {
                Some(props.accessibility.state.pressed)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(disabled, [None]);
}

#[test]
fn hide_cancels_the_held_read_and_its_late_completion() {
    exercise(|editor| {
        let lease = Arc::new(());
        let (request, ()) = Paste::capture(11, Arc::downgrade(&lease), Instant::now(), || Some(()))
            .unwrap()
            .start(editor)
            .unwrap();
        editor.reveal(Eye {
            state: SHOWN,
            show: None,
        });
        assert!(!request.live());
        assert!(!editor.reading.get_untracked());
        assert!(!editor.finish(&request, Some(SensitiveState { epoch: 12, ..SHOWN })));
        assert_eq!(editor.observed.get_untracked(), Some(SHOWN));
        assert!(editor.pending.with(|p| p.is_some()));
    });
}

#[test]
fn a_refusal_timeout_or_late_empty_take_reports_only_on_the_original_draft() {
    exercise(|editor| {
        let request = editor.begin(None).unwrap();
        assert!(editor.refused(&request, None));
        assert_eq!(editor.error.get_untracked(), Some(11));
        editor.observe(SensitiveState { epoch: 12, ..SHOWN });
        let mut request = editor.begin(None).unwrap();
        request.deadline = Instant::now();
        assert!(!request.live());
        assert!(editor.refused(&request, None));
        assert_eq!(editor.error.get_untracked(), Some(12));
        editor.observe(SensitiveState { epoch: 13, ..SHOWN });
        let mut request = editor.begin(None).unwrap();
        request.deadline = Instant::now();
        let empty = SensitiveState {
            epoch: 14,
            ..SensitiveState::default()
        };
        editor.observe(empty);
        assert!(editor.refused(&request, Some(empty)));
        assert_eq!(editor.error.get_untracked(), Some(13));
        editor.observe(SensitiveState { epoch: 15, ..SHOWN });
        let old = editor.begin(None).unwrap();
        editor.observe(SensitiveState { epoch: 16, ..SHOWN });
        assert!(!editor.refused(&old, None));
        assert_eq!(editor.error.get_untracked(), None);
    });
}
