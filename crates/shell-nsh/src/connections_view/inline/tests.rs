use std::cell::Cell;

use nsh_core::element::{Component, NoEvent, Root, Scope};
use nsh_core::sensitive::Refused;
use nsh_core::{Core, EventKind, EventPayload, MountItem, Points, Size};

use super::*;
use crate::platform::shell::connections::tests::bound_key;

const SHOWN: SensitiveState = SensitiveState {
    visit: 1,
    epoch: 11,
    filled: true,
    shown: true,
};

#[test]
fn a_lent_draft_exposes_only_the_key_region_and_never_prints_it() {
    let owner = Arc::new(());
    let (binding, send, _controls) = bound_key(&owner);
    let (tx, rx) = async_channel::bounded(1);
    send(Input::LendKey(binding, tx));
    let mut draft = rx.try_recv().unwrap().frame;
    let marker = b"not-a-real-key";
    draft.as_mut()[..marker.len()].copy_from_slice(marker);
    assert_eq!(draft.as_mut().len(), MAX_KEY_CLIPBOARD_BYTES);
    assert_eq!(format!("{draft:?}"), "Lent(***)");
    assert_eq!(
        format!("{:?}", Taken::Draft(draft, marker.len())),
        "Taken(***)"
    );
}

#[test]
fn local_refusal_keeps_the_saved_placeholder_but_an_unknown_save_hides_it() {
    let key = Inline {
        access: KeyAccess::Unavailable,
        removal: Removal::None,
        failure: None,
        view: KeyView::Ready,
        revision: Some(4),
        attempt: None,
    };
    let denied = indication(key);
    assert!(denied.disabled && denied.dots && !denied.verified);
    assert_eq!(denied.note, Some(Text::AnthropicEntryUnavailable));
    let unresolved = indication(Inline {
        access: KeyAccess::Locked,
        failure: Some(PasteFailure::Unconfirmed),
        ..key
    });
    assert!(unresolved.disabled && !unresolved.dots && !unresolved.verified);
    assert_eq!(unresolved.note, Some(Text::AnthropicUnconfirmed));
}

#[test]
fn neither_a_receipt_nor_an_unsettled_save_can_claim_a_verified_key() {
    use KeyCheckOutcome::{Checked, Committed, Failed, PairUnsupported, ReadyToSubmit};
    let key = Inline {
        access: crate::platform::shell::connections::KeyAccess::Editable,
        removal: Removal::None,
        failure: None,
        view: KeyView::Ready,
        revision: Some(4),
        attempt: None,
    };
    let check = |outcome| {
        indication(Inline {
            attempt: Some((1, outcome)),
            ..key
        })
    };
    for outcome in [
        ReadyToSubmit,
        Checked,
        Committed(5),
        Failed(KeyCheckFailure::Unknown),
    ] {
        let status = check(outcome);
        assert!(!status.verified && !status.dots && status.disabled);
    }
    assert_eq!(check(Checked).note, Some(Text::AnthropicChecking));
    assert_eq!(check(Committed(5)).note, Some(Text::AnthropicCheckingSaved));
    assert!(check(Committed(4)).verified);
    let unsupported = check(PairUnsupported);
    assert!(unsupported.dots && !unsupported.verified && unsupported.disabled);
    assert_eq!(unsupported.note, Some(Text::AnthropicEntryUnavailable));
    for removal in [Removal::Waiting, Removal::Retry] {
        let status = indication(Inline { removal, ..key });
        assert!(status.disabled && !status.dots && !status.verified);
    }
}

#[test]
fn only_the_current_attempt_can_fail_and_edits_retire_its_error() {
    use KeyCheckOutcome::{Checked, Failed, ReadyToSubmit, Rejected, Unverified};
    exercise(|editor| {
        let empty = SensitiveState {
            visit: 1,
            epoch: 12,
            ..Default::default()
        };
        editor.observe(empty);
        let send = |id, state| editor.feedback.outcome(Some((id, state)));
        send(1, Checked);
        send(2, ReadyToSubmit);
        send(1, Rejected(KeyRejection::Refused));
        assert_eq!(editor.feedback.error.get_untracked(), None);
        editor.observe(SensitiveState { epoch: 13, ..empty });
        send(2, Rejected(KeyRejection::AdminKey));
        assert_eq!(
            editor.feedback.error.get_untracked(),
            Some(Text::AnthropicAdminKeyReason)
        );
        editor.observe(SensitiveState { epoch: 14, ..SHOWN });
        assert_eq!(editor.feedback.error.get_untracked(), None);
        send(2, Rejected(KeyRejection::AdminKey));
        assert_eq!(editor.feedback.error.get_untracked(), None);
        editor.observe(SensitiveState { epoch: 15, ..empty });
        send(3, Checked);
        send(3, Failed(KeyCheckFailure::Unavailable));
        assert_eq!(
            editor.feedback.error.get_untracked(),
            Some(Text::AnthropicTryAgain)
        );
        send(4, ReadyToSubmit);
        editor.observe(SensitiveState {
            visit: 2,
            epoch: 16,
            ..empty
        });
        send(4, Unverified);
        assert_eq!(editor.feedback.error.get_untracked(), None);
        for reason in [KeyRejection::Credit, KeyRejection::RateLimited] {
            send(5, ReadyToSubmit);
            send(5, Rejected(reason));
            assert_eq!(
                editor.feedback.error.get_untracked(),
                Some(Text::AnthropicTryAgain)
            );
        }
    });
}

thread_local! {
    static EXERCISE: Cell<Option<fn(Editor)>> = const { Cell::new(None) };
    static TRIGGER: Cell<nsh_core::NodeId> = const { Cell::new(0) };
    static CONTROLS: Cell<Option<[nsh_core::NodeId; 2]>> = const { Cell::new(None) };
}

struct BoundRow;

impl Component for BoundRow {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let owner = Arc::new(());
        let (binding, send, heard) = bound_key(&owner);
        let inline = signal(None::<Inline>);
        let busy = computed(move || inline.get().is_some_and(|key| indication(key).disabled));
        let editor = Editor::new(busy, Feedback::new(), move |input| {
            inline.set(send(input).inline);
            while let Ok(control) = heard.try_recv() {
                if let kumochi_protocol::message::ControlToBrain::Connection(
                    kumochi_protocol::message::ConnectionOp::BeginAnthropicKeyCheck { .. },
                ) = control
                {
                    BEGINS.set(BEGINS.get() + 1);
                }
            }
        });
        effect(move || {
            editor
                .feedback
                .outcome(inline.get().and_then(|key| key.attempt));
        });
        editor.binding.replace(Some(binding));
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
            .child(controls(
                editor,
                computed(|| false),
                computed(|| false),
                || true,
            ))
    }
}

fn exercise(f: fn(Editor)) -> Vec<MountItem> {
    mounted(f).0.commit().map_or_default(|b| b.items)
}

fn press(core: &mut Core<crate::platform::TextEngine>, f: fn(Editor)) {
    EXERCISE.set(Some(f));
    assert!(core.component_event(
        TRIGGER.get(),
        EventKind::Press,
        &EventPayload::Press(nsh_core::PressEvent::default())
    ));
    assert!(EXERCISE.take().is_none());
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
    TRIGGER.set(trigger);
    press(&mut core, f);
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
struct EditorCalls(RefCell<Vec<(&'static str, Ticket)>>, bool);

impl sensitive::Editors for EditorCalls {
    fn fill(&self, _: Ticket, _: &SensitiveText) -> Result<SensitiveState, Refused> {
        Err(Refused::Unsupported)
    }

    fn clear(&self, ticket: Ticket) -> Result<SensitiveState, Refused> {
        self.0.borrow_mut().push(("clear", ticket));
        Ok(SensitiveState {
            epoch: ticket.epoch + 1,
            visit: SHOWN.visit,
            ..Default::default()
        })
    }

    fn show(&self, _: Ticket, _: bool) -> Result<SensitiveState, Refused> {
        Err(Refused::Unsupported)
    }

    fn take_into_if(
        &self,
        ticket: Ticket,
        into: &mut [u8],
        live: &dyn Fn() -> bool,
    ) -> Result<(sensitive::Took, SensitiveState), Refused> {
        if !live() {
            return Err(Refused::Stale);
        }
        if into.len() != MAX_KEY_CLIPBOARD_BYTES {
            return Err(Refused::TooLong);
        }
        self.0.borrow_mut().push(("take", ticket));
        let took = if self.1 {
            into.fill(0);
            Took::TooLong
        } else {
            let marker = b"sk-ant-api-SENTINEL";
            into[..marker.len()].copy_from_slice(marker);
            Took::Draft { len: marker.len() }
        };
        Ok((
            took,
            SensitiveState {
                visit: SHOWN.visit,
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

fn submit_once(editor: Editor) {
    let (submit, submissions) = async_channel::bounded(1);
    editor.submissions.replace(Some(submissions));
    submit
        .try_send(Submission {
            ticket: Ticket {
                node: editor.field.node().unwrap(),
                epoch: SHOWN.epoch,
            },
            pending: Arc::new(()),
        })
        .unwrap();
    editor.submit();
}

thread_local! {
    static BEGINS: Cell<u32> = const { Cell::new(0) };
}

#[test]
fn a_native_take_begins_one_check_without_staging_the_draft() {
    let calls = Rc::new(EditorCalls::default());
    sensitive::install(Rc::<EditorCalls>::clone(&calls));
    let (mut core, _) = mounted(submit_once);
    core.run_component_tasks();
    assert_eq!(BEGINS.get(), 0);
    for task in core.take_main_thread_tasks() {
        task.run();
    }
    core.run_component_tasks();
    assert_eq!(BEGINS.get(), 1);
    assert!(matches!(calls.0.take().as_slice(), [("take", _)]));
    assert!(
        core.commit()
            .unwrap()
            .items
            .iter()
            .any(|item| matches!(item,
        MountItem::Input { config, .. } if config.sensitive && !config.editable))
    );
    press(&mut core, |editor| {
        assert!(!editor.observed.get_untracked().unwrap().filled);
    });
}

#[test]
fn escape_in_the_field_cancels_the_loan_before_the_native_take() {
    thread_local! {
        static FIELD: Cell<Option<nsh_core::NodeId>> = const { Cell::new(None) };
    }
    let calls = Rc::new(EditorCalls::default());
    sensitive::install(Rc::<EditorCalls>::clone(&calls));
    let (mut core, _) = mounted(|editor| {
        FIELD.set(editor.field.node());
        submit_once(editor);
    });
    core.run_component_tasks();
    press(&mut core, |editor| {
        assert!(editor.checking.get().unwrap().live());
    });
    let escape = EventPayload::Map(vec![("key", nsh_core::PayloadValue::Str("Escape".into()))]);
    assert!(core.component_event(FIELD.take().unwrap(), EventKind::KeyPress, &escape));
    press(&mut core, |editor| {
        assert!(!editor.checking.get().unwrap().live());
    });
    for task in core.take_main_thread_tasks() {
        task.run();
    }
    core.run_component_tasks();
    press(&mut core, |editor| {
        assert!(editor.feedback.error.get_untracked().is_none());
    });
    assert_eq!(calls.0.take(), []);
    assert_eq!(BEGINS.get(), 0);
}

#[test]
fn a_focused_submit_stays_focusable_but_unavailable_through_the_check() {
    sensitive::install(Rc::new(EditorCalls::default()));
    let (mut core, [_, button]) = mounted(|_| {});
    core.set_states(button, nsh_core::tailwind::state::FOCUSED);
    core.component_event(button, EventKind::Focus, &EventPayload::None);
    core.run_frame(nsh_core::time::now());
    core.commit();
    press(&mut core, submit_once);
    core.run_component_tasks();
    for task in core.take_main_thread_tasks() {
        task.run();
    }
    core.run_component_tasks();
    let items = core.commit().unwrap().items;
    assert!(items.iter().any(
        |item| matches!(item, MountItem::AccessibilityLabel { id, label }
        if *id == button && label.as_deref() == Some("Submit, unavailable"))
    ));
    assert!(
        !items
            .iter()
            .any(|item| matches!(item, MountItem::ViewProps { id, props }
        if *id == button && !props.focus_stop(true)))
    );
    assert!(core.component_event(
        button,
        EventKind::Press,
        &EventPayload::Press(nsh_core::PressEvent::default())
    ));
    core.run_component_tasks();
    assert_eq!(BEGINS.get(), 1);
}

#[test]
fn an_oversize_take_reports_a_format_error_instead_of_an_outage() {
    sensitive::install(Rc::new(EditorCalls(RefCell::default(), true)));
    let (mut core, _) = mounted(submit_once);
    core.run_component_tasks();
    for task in core.take_main_thread_tasks() {
        task.run();
    }
    core.run_component_tasks();
    press(&mut core, |editor| {
        assert_eq!(
            editor.feedback.error.get_untracked(),
            Some(Text::AnthropicFormat)
        );
        assert!(!editor.observed.get_untracked().unwrap().filled);
    });
}

#[test]
fn an_edit_before_the_take_cancels_the_check_without_refusing_the_new_draft() {
    let calls = Rc::new(EditorCalls::default());
    sensitive::install(Rc::<EditorCalls>::clone(&calls));
    let (mut core, _) = mounted(submit_once);
    core.run_component_tasks();
    press(&mut core, |editor| {
        editor.observe(SensitiveState { epoch: 12, ..SHOWN });
    });
    for task in core.take_main_thread_tasks() {
        task.run();
    }
    core.run_component_tasks();
    assert_eq!(BEGINS.get(), 0);
    assert_eq!(calls.0.take(), []);
    press(&mut core, |editor| {
        assert_eq!(editor.observed.get_untracked().unwrap().epoch, 12);
        assert!(!editor.busy.get_untracked());
        assert!(editor.feedback.error.get_untracked().is_none());
    });
}

#[test]
fn a_dropped_take_clears_just_the_original_ticket() {
    let calls = Rc::new(EditorCalls::default());
    sensitive::install(Rc::<EditorCalls>::clone(&calls));
    let (mut core, _) = mounted(submit_once);
    core.run_component_tasks();
    drop(core.take_main_thread_tasks());
    core.run_component_tasks();
    for task in core.take_main_thread_tasks() {
        task.run();
    }
    core.run_component_tasks();
    assert!(
        matches!(calls.0.take().as_slice(), [("clear", ticket)] if ticket.epoch == SHOWN.epoch)
    );
    press(&mut core, |editor| {
        let cleared = editor.observed.get_untracked().unwrap();
        assert!(!cleared.filled && !cleared.shown && cleared.epoch == SHOWN.epoch + 1);
    });
}

#[test]
fn a_refusal_outlives_an_earlier_edit_with_the_same_number() {
    let clock = nsh_core::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _entered = clock.enter();
    let (mut core, _) = mounted(|editor| {
        let request = editor.begin(None).unwrap();
        assert!(editor.refused(&request, None, Text::AnthropicTryAgain));
    });
    core.run_component_tasks();
    clock.advance_to(clock.now() + Duration::from_secs(6));
    press(&mut core, |editor| {
        editor
            .feedback
            .outcome(Some((SHOWN.epoch, KeyCheckOutcome::ReadyToSubmit)));
        editor
            .feedback
            .outcome(Some((SHOWN.epoch, KeyCheckOutcome::Unverified)));
    });
    core.run_component_tasks();
    clock.advance_to(clock.now() + Duration::from_secs(4));
    core.run_component_tasks();
    press(&mut core, |editor| {
        assert!(editor.feedback.error.get_untracked().is_some());
    });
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
fn a_replaced_editor_retires_the_take_even_if_it_reports_an_empty_draft() {
    exercise(|editor| {
        let request = editor.begin(None).unwrap();
        let empty = SensitiveState {
            epoch: 12,
            visit: 2,
            ..Default::default()
        };
        editor.observe(empty);
        assert!(!request.live());
        assert!(!editor.refused(&request, None, Text::AnthropicTryAgain));
        assert_eq!(
            editor.feedback.error.get_untracked(),
            Some(Text::AnthropicTryAgain)
        );
        assert!(!editor.ready.get_untracked());
    });
    exercise(|editor| {
        let request = editor.begin(None).unwrap();
        assert!(editor.refused(&request, None, Text::AnthropicTryAgain));
        editor.observe(SensitiveState {
            epoch: 12,
            visit: 2,
            ..Default::default()
        });
        assert_eq!(
            editor.feedback.error.get_untracked(),
            Some(Text::AnthropicTryAgain)
        );
        assert!(!editor.ready.get_untracked());
    });
}

#[test]
fn escape_or_a_different_empty_epoch_supersedes_the_queued_take() {
    exercise(|editor| {
        let request = editor.begin(None).unwrap();
        let empty = SensitiveState {
            epoch: 12,
            visit: SHOWN.visit,
            ..SensitiveState::default()
        };
        editor.observe(empty);
        assert!(!editor.refused(&request, None, Text::AnthropicTryAgain));
        assert_eq!(editor.feedback.error.get_untracked(), None);
        editor.observe(SensitiveState { epoch: 13, ..SHOWN });
        let next = editor.begin(None).unwrap();
        editor.observe(SensitiveState { epoch: 15, ..empty });
        assert!(!editor.refused(
            &next,
            Some(SensitiveState { epoch: 14, ..empty }),
            Text::AnthropicTryAgain
        ));
        assert_eq!(editor.feedback.error.get_untracked(), None);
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
        assert!(editor.refused(&request, None, Text::AnthropicTryAgain));
        assert_eq!(
            editor.feedback.error.get_untracked(),
            Some(Text::AnthropicTryAgain)
        );
        editor.observe(SensitiveState { epoch: 12, ..SHOWN });
        let mut request = editor.begin(None).unwrap();
        request.deadline = Instant::now();
        assert!(!request.live());
        assert!(editor.refused(&request, None, Text::AnthropicTryAgain));
        assert_eq!(
            editor.feedback.error.get_untracked(),
            Some(Text::AnthropicTryAgain)
        );
        editor.observe(SensitiveState { epoch: 13, ..SHOWN });
        let mut request = editor.begin(None).unwrap();
        request.deadline = Instant::now();
        let empty = SensitiveState {
            epoch: 14,
            visit: SHOWN.visit,
            ..SensitiveState::default()
        };
        editor.observe(empty);
        assert!(editor.refused(&request, Some(empty), Text::AnthropicTryAgain));
        assert_eq!(
            editor.feedback.error.get_untracked(),
            Some(Text::AnthropicTryAgain)
        );
        editor.observe(SensitiveState { epoch: 15, ..SHOWN });
        let old = editor.begin(None).unwrap();
        editor.observe(SensitiveState { epoch: 16, ..SHOWN });
        assert!(!editor.refused(&old, None, Text::AnthropicTryAgain));
        assert_eq!(editor.feedback.error.get_untracked(), None);
    });
}
