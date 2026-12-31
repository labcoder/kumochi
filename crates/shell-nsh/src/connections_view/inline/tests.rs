use std::cell::{Cell, RefCell};
use std::time::SystemTime;

use kumochi_shell_core::connections::Taken;
use nsh_core::desktop::{WindowPlacement, WindowState};
use nsh_core::element::{Component, Environment, NoEvent, Root, Scope, point};
use nsh_core::keymap::{Keymap, Keystroke};
use nsh_core::time::Clock;
use nsh_core::{
    Bounds, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue, Points, ROOT_ID, Size,
};

use super::*;
use crate::platform::shell::connections::tests::bound_key;

/// A stand-in no check accepts, planted to prove it never prints or returns to the platform.
const PLANTED: &str = "sk-ant-api-planted-1736";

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
fn only_the_current_attempt_can_fail_and_an_edit_retires_its_error() {
    use KeyCheckOutcome::{Checked, Failed, ReadyToSubmit, Rejected};
    mounted(|editor| {
        let send = |id, state| editor.feedback.outcome(Some((id, state)));
        send(1, Checked);
        send(2, ReadyToSubmit);
        send(1, Rejected(KeyRejection::Refused));
        assert_eq!(editor.feedback.error.get_untracked(), None);
        send(2, Rejected(KeyRejection::AdminKey));
        assert_eq!(
            editor.feedback.error.get_untracked(),
            Some(Text::AnthropicAdminKeyReason)
        );
        editor.edited("k");
        assert_eq!(editor.feedback.error.get_untracked(), None);
        send(2, Rejected(KeyRejection::AdminKey));
        assert_eq!(editor.feedback.error.get_untracked(), None);
        send(3, Checked);
        send(3, Failed(KeyCheckFailure::Unavailable));
        assert_eq!(
            editor.feedback.error.get_untracked(),
            Some(Text::AnthropicTryAgain)
        );
        // Emptying the field is no new draft: the reason stays until one is typed.
        editor.edited("");
        assert_eq!(
            editor.feedback.error.get_untracked(),
            Some(Text::AnthropicTryAgain)
        );
    });
}

thread_local! {
    static EXERCISE: Cell<Option<fn(Editor)>> = const { Cell::new(None) };
    static TRIGGER: Cell<NodeId> = const { Cell::new(0) };
    static NODES: Cell<Option<[NodeId; 3]>> = const { Cell::new(None) };
    static BEGINS: Cell<u32> = const { Cell::new(0) };
    static CANCELS: Cell<u32> = const { Cell::new(0) };
    static LEND: Cell<bool> = const { Cell::new(true) };
    /// The loan request the pump hasn't answered, while `LEND` is off.
    static HELD: RefCell<Option<Input>> = const { RefCell::new(None) };
}

struct BoundRow;

impl Component for BoundRow {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use kumochi_protocol::message::{ConnectionOp, ControlToBrain};
        let owner = Arc::new(());
        let (binding, send, heard) = bound_key(&owner);
        let inline = signal(None::<Inline>);
        let busy = computed(move || inline.get().is_some_and(|key| indication(key).disabled));
        let editor = Editor::new(busy, Feedback::new(), move |input| {
            if matches!(input, Input::LendKey(..)) && !LEND.get() {
                HELD.set(Some(input));
                return;
            }
            inline.set(send(input).inline);
            while let Ok(control) = heard.try_recv() {
                match control {
                    ControlToBrain::Connection(ConnectionOp::BeginAnthropicKeyCheck { .. }) => {
                        BEGINS.set(BEGINS.get() + 1);
                    }
                    ControlToBrain::Connection(ConnectionOp::CancelAnthropicKeyCheck {
                        ..
                    }) => {
                        CANCELS.set(CANCELS.get() + 1);
                    }
                    _ => {}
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
        view()
            .on_press(move |(): &()| {
                assert_eq!(Arc::strong_count(&owner), 1);
                NODES.set(Some([
                    editor.field.node().unwrap(),
                    editor.eye.node().unwrap(),
                    editor.button.node().unwrap(),
                ]));
                EXERCISE.get().unwrap()(editor);
                EXERCISE.set(None);
            })
            .child(controls(editor, computed(|| false), computed(|| false)))
    }
}

type TestCore = Core<crate::platform::TextEngine>;

struct Mounted {
    core: TestCore,
    clock: Clock,
    window: WindowState,
    keys: Option<Arc<Keymap>>,
    _time: nsh_core::time::ClockGuard,
}

impl Mounted {
    fn press(&mut self, f: fn(Editor)) -> [NodeId; 3] {
        EXERCISE.set(Some(f));
        assert!(self.core.component_event(
            TRIGGER.get(),
            EventKind::Press,
            &EventPayload::Press(nsh_core::PressEvent::default())
        ));
        assert!(EXERCISE.take().is_none());
        NODES.take().unwrap()
    }

    /// Runs the UI until it rests: the tasks, the timers due now, and the commits.
    fn settle(&mut self) -> Vec<MountItem> {
        let mut items = Vec::new();
        // A focus watch runs as its commit ends, and what it starts is due the turn after.
        for _ in 0..3 {
            self.core.run_component_tasks();
            self.clock.advance_to(self.clock.now());
            self.core.run_component_tasks();
            items.extend(self.core.commit().map_or_default(|batch| batch.items));
        }
        for item in &items {
            if let MountItem::Keymap(keys) = item {
                self.keys = Some(Arc::clone(keys));
            }
        }
        items
    }

    /// Enter in the field, as the platform reports it. Nothing has run yet when it returns.
    fn enter(&mut self, field: NodeId, text: &str) {
        let text = EventPayload::Text {
            text: text.into(),
            count: 1,
            stamp: 0,
            splice: None,
        };
        assert!(
            self.core
                .component_event(field, EventKind::SubmitEditing, &text)
        );
    }

    /// Esc while a field has the keyboard, as the engine routes it: only a binding of the window
    /// hears it. Nothing has run yet when it returns.
    fn esc(&mut self) -> bool {
        let stroke = Keystroke::parse("escape", nsh_core::platform::Os::Windows).unwrap();
        let bound = self
            .keys
            .as_ref()
            .and_then(|keys| keys.find_at(ROOT_ID, stroke, true, false, false).fired());
        bound.is_some_and(|id| {
            let id = EventPayload::Value(PayloadValue::Number(f64::from(id)));
            self.core
                .component_event(ROOT_ID, EventKind::KeyCommand, &id)
        })
    }

    fn event(&mut self, node: NodeId, kind: EventKind, payload: &EventPayload) -> Vec<MountItem> {
        assert!(self.core.component_event(node, kind, payload));
        self.settle()
    }

    fn typed(&mut self, text: &str) -> Vec<MountItem> {
        let [field, ..] = self.press(|_| {});
        let text = EventPayload::Text {
            text: text.into(),
            count: 1,
            stamp: 0,
            splice: None,
        };
        self.event(field, EventKind::ChangeText, &text)
    }

    /// The platform reports the keyboard coming to `node` (`Focus`) or leaving it (`Blur`).
    fn focus(&mut self, node: NodeId, kind: EventKind) -> Vec<MountItem> {
        let states = if kind == EventKind::Focus {
            nsh_core::tailwind::state::FOCUSED
        } else {
            0
        };
        self.core.set_states(node, states);
        self.core.component_event(node, kind, &EventPayload::None);
        self.core.run_frame(nsh_core::time::now());
        self.settle()
    }

    /// Tab moves the keyboard: the platform reports both ends before the turn is over.
    fn tab(&mut self, from: NodeId, to: NodeId) -> Vec<MountItem> {
        self.core.set_states(from, 0);
        self.core
            .component_event(from, EventKind::Blur, &EventPayload::None);
        self.focus(to, EventKind::Focus)
    }

    fn gone(&self, field: NodeId) -> bool {
        !self.core.listens(field, EventKind::ChangeText)
    }

    fn report(&mut self, window: WindowState) -> Vec<MountItem> {
        self.core.set_environment(Environment {
            window_state: Some(window),
            ..Environment::default()
        });
        self.settle()
    }

    fn shown(&mut self) -> bool {
        thread_local!(static SHOWN: Cell<bool> = const { Cell::new(false) });
        self.press(|editor| SHOWN.set(editor.shown.get_untracked()));
        SHOWN.get()
    }

    /// Types the planted key, shows it from the eye and checks the platform was told so.
    fn show(&mut self) -> [NodeId; 3] {
        self.typed(PLANTED);
        let [field, eye, button] = self.press(|_| {});
        self.focus(field, EventKind::Focus);
        let items = self.event(
            eye,
            EventKind::Press,
            &EventPayload::Press(nsh_core::PressEvent::default()),
        );
        assert!(
            masked(&items, field) == Some(false) && self.shown(),
            "the eye shows the draft"
        );
        [field, eye, button]
    }
}

fn masked(items: &[MountItem], field: NodeId) -> Option<bool> {
    items.iter().rev().find_map(|item| match item {
        MountItem::Input { id, config } if *id == field => Some(config.secure),
        _ => None,
    })
}

fn mounted(f: fn(Editor)) -> Mounted {
    BEGINS.set(0);
    CANCELS.set(0);
    LEND.set(true);
    HELD.set(None);
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let time = clock.enter();
    let size = Size::new(Points(332.), Points(900.));
    let mut core = Core::new(crate::platform::TextEngine::default(), size);
    core.set_tokens(crate::ui::theme::tokens().unwrap());
    let mut window = WindowState::new(
        Bounds::new(point(Points(0.), Points(0.)), size),
        WindowPlacement::default(),
    );
    window.focused = true;
    window.visible = true;
    core.set_environment(Environment {
        window_state: Some(window),
        ..Environment::default()
    });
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
    let mut row = Mounted {
        core,
        clock,
        window,
        keys: None,
        _time: time,
    };
    let [field, eye, submit] = row.press(f);
    assert!(items.iter().any(|item| matches!(item,
        MountItem::Input { id, config } if *id == field
            && config.secure
            && !config.auto_correct
            && config.auto_fill == nsh_core::AutoFill::Password
            && config.max_length == Some(2048)
    )));
    assert_ne!(eye, submit);
    row
}

#[test]
fn submit_moves_the_draft_into_one_check_and_leaves_a_fresh_empty_field() {
    let mut row = mounted(|_| {});
    let typed = row.typed(PLANTED);
    assert!(
        !format!("{typed:?}").contains(PLANTED),
        "the typed key never goes back to the platform"
    );
    let [old, ..] = row.press(|editor| {
        assert_eq!(editor.draft.with(|d| format!("{d:?}")), "Draft(***)");
    });
    row.enter(old, PLANTED);
    let items = row.settle();
    assert_eq!(BEGINS.get(), 1);
    assert!(!format!("{items:?}").contains(PLANTED));
    // Undo has nothing to bring back: the field that held the key is gone, not emptied.
    assert!(row.gone(old));
    let [field, ..] = row.press(|editor| {
        assert!(editor.draft.with(|draft| draft.is_empty()));
        assert!(!editor.filled.get_untracked() && !editor.shown.get_untracked());
        assert!(editor.checking.get().unwrap().live());
    });
    assert_ne!(field, old);
    assert!(items.iter().any(|item| matches!(item,
        MountItem::Input { id, config } if *id == field && config.secure && !config.editable)));
    // A second Enter has no draft to send.
    row.enter(field, "");
    row.settle();
    assert_eq!(BEGINS.get(), 1);
}

#[test]
fn the_field_hears_no_key_and_what_it_hears_never_prints_the_draft() {
    let mut row = mounted(|_| {});
    row.typed(PLANTED);
    let [field, ..] = row.press(|_| {});
    // A key event carries the characters it inserts, a paste's among them, and prints them.
    for kind in [
        EventKind::KeyPress,
        EventKind::KeyDown,
        EventKind::KeyUp,
        EventKind::Paste,
        EventKind::CompositionChange,
        EventKind::SelectionChange,
    ] {
        assert!(!row.core.listens(field, kind), "{kind:?}");
    }
    let text = EventPayload::Text {
        text: PLANTED.into(),
        count: 1,
        stamp: 0,
        splice: None,
    };
    for kind in [EventKind::ChangeText, EventKind::SubmitEditing] {
        assert!(row.core.listens(field, kind));
    }
    assert!(!format!("{text:?}").contains(PLANTED));
}

#[test]
fn a_key_longer_than_the_loan_is_a_format_error_not_an_outage() {
    thread_local!(static LONG: Cell<bool> = const { Cell::new(false) });
    let mut row = mounted(|_| {});
    row.typed(&"é".repeat(MAX_KEY_CLIPBOARD_BYTES));
    let [field, ..] = row.press(|_| {});
    row.enter(field, "");
    row.settle();
    assert_eq!(BEGINS.get(), 0);
    row.press(|editor| {
        LONG.set(editor.feedback.error.get_untracked() == Some(Text::AnthropicFormat));
        assert!(editor.draft.with(|draft| draft.is_empty()));
    });
    assert!(LONG.get());
}

#[test]
fn a_loan_that_never_comes_clears_the_draft_and_asks_to_try_again() {
    let asked = |row: &mut Mounted, old| {
        assert_eq!(BEGINS.get(), 0);
        assert!(row.gone(old));
        row.press(|editor| {
            assert!(!editor.taking.get_untracked() && editor.draft.with(|draft| draft.is_empty()));
            assert_eq!(
                editor.feedback.error.get_untracked(),
                Some(Text::AnthropicTryAgain)
            );
        });
    };
    // The pump holds the request and never answers: the deadline ends the wait.
    let mut row = mounted(|_| {});
    LEND.set(false);
    row.typed(PLANTED);
    let [old, ..] = row.press(|_| {});
    row.enter(old, PLANTED);
    let start = row.clock.now();
    let items = row.settle();
    row.clock
        .advance_to(start + TIMEOUT.saturating_sub(Duration::from_millis(1)));
    row.settle();
    assert!(!row.gone(old) && HELD.with_borrow(Option::is_some));
    assert!(
        items.iter().any(|item| matches!(item,
            MountItem::Input { id, config } if *id == old && config.secure && !config.editable)),
        "the draft waits masked and read-only"
    );
    row.press(|editor| assert!(editor.taking.get_untracked()));
    row.clock.advance_to(start + TIMEOUT);
    row.settle();
    asked(&mut row, old);

    // The pump refuses the request by dropping it: no wait.
    let mut row = mounted(|_| {});
    LEND.set(false);
    row.typed(PLANTED);
    let [old, ..] = row.press(|_| {});
    row.enter(old, PLANTED);
    drop(HELD.take());
    row.settle();
    asked(&mut row, old);
}

#[test]
fn escape_right_after_submit_stops_it_and_a_queued_edit_cannot_change_it() {
    let mut row = mounted(|_| {});
    row.typed(PLANTED);
    let [old, ..] = row.press(|_| {});
    row.focus(old, EventKind::Focus);
    // Enter, then Esc before anything ran: the loan is already on its way.
    row.enter(old, PLANTED);
    assert!(row.esc());
    row.settle();
    assert_eq!((BEGINS.get(), CANCELS.get()), (0, 0));
    assert!(row.gone(old));
    row.press(|editor| {
        assert!(!editor.taking.get_untracked() && editor.draft.with(|draft| draft.is_empty()));
        assert!(editor.checking.get().is_none());
        assert_eq!(editor.feedback.error.get_untracked(), None);
    });
    // The row takes a new draft at once.
    row.typed(PLANTED);
    let [field, ..] = row.press(|_| {});
    row.enter(field, PLANTED);
    row.settle();
    assert_eq!(BEGINS.get(), 1);

    // An edit queued behind Enter isn't the one submitted: this one would be refused unsent.
    let mut row = mounted(|_| {});
    row.typed(PLANTED);
    let [old, ..] = row.press(|_| {});
    row.enter(old, PLANTED);
    let later = EventPayload::Text {
        text: "x".into(),
        count: 2,
        stamp: 0,
        splice: None,
    };
    assert!(row.core.component_event(old, EventKind::ChangeText, &later));
    row.settle();
    assert_eq!(BEGINS.get(), 1);
    row.press(|editor| assert_eq!(editor.feedback.error.get_untracked(), None));
}

#[test]
fn escape_cancels_a_check_and_otherwise_clears_the_draft_for_good() {
    let mut row = mounted(|_| {});
    let [old, ..] = row.press(|_| {});
    row.focus(old, EventKind::Focus);
    assert!(!row.esc(), "an empty field leaves Esc to the window");
    row.typed(PLANTED);
    assert!(row.esc());
    let items = row.settle();
    assert!(row.gone(old));
    let [field, ..] = row.press(|editor| {
        assert!(editor.draft.with(|draft| draft.is_empty()) && !editor.filled.get_untracked());
    });
    assert_ne!(field, old);
    // Esc leaves the field, as it leaves any field: the new one doesn't take the keyboard.
    assert!(items.iter().any(|item| matches!(item,
        MountItem::Input { id, config } if *id == field && !config.auto_focus)));
    assert!(!row.esc(), "and a cleared row binds nothing");

    row.focus(field, EventKind::Focus);
    row.typed(PLANTED);
    row.enter(field, PLANTED);
    row.settle();
    assert_eq!((BEGINS.get(), CANCELS.get()), (1, 0));
    // The new field took the keyboard, and Esc there cancels the check.
    let [field, ..] = row.press(|_| {});
    row.focus(field, EventKind::Focus);
    assert!(row.esc());
    row.settle();
    row.press(|editor| assert!(!editor.checking.get().unwrap().live()));
    assert_eq!(CANCELS.get(), 1);
}

#[test]
fn show_ends_when_the_keyboard_leaves_the_field_and_its_eye() {
    let mut row = mounted(|_| {});
    let [field, eye, button] = row.show();
    // Tab from the field to its eye and back keeps it.
    row.tab(field, eye);
    assert!(row.shown());
    row.tab(eye, field);
    assert!(row.shown());
    let items = row.tab(field, button);
    assert!(!row.shown());
    assert_eq!(masked(&items, field), Some(true));

    // The keyboard going nowhere ends it too.
    let [field, ..] = row.show();
    let items = row.focus(field, EventKind::Blur);
    assert!(!row.shown());
    assert_eq!(masked(&items, field), Some(true));
}

#[test]
fn show_ends_when_the_window_loses_the_keyboard_hides_or_is_minimized() {
    let leaves: [fn(&mut WindowState); 3] = [
        |w| w.focused = false,
        |w| w.visible = false,
        |w| w.minimized = true,
    ];
    for leave in leaves {
        let mut row = mounted(|_| {});
        let [field, ..] = row.show();
        let mut window = row.window;
        leave(&mut window);
        let items = row.report(window);
        assert!(!row.shown());
        assert_eq!(masked(&items, field), Some(true));
        // Coming back doesn't show it again.
        let back = row.window;
        row.report(back);
        assert!(!row.shown());
    }
}

#[test]
fn show_ends_at_submit_and_when_the_draft_is_emptied() {
    let mut row = mounted(|_| {});
    row.show();
    row.typed("");
    assert!(!row.shown());
    // At the press, while the loan is still on its way and the field still holds the draft.
    let [field, ..] = row.show();
    LEND.set(false);
    row.enter(field, PLANTED);
    let items = row.settle();
    assert!(!row.gone(field) && !row.shown());
    assert_eq!(masked(&items, field), Some(true));
}

#[test]
fn a_row_without_a_draft_or_the_windows_keyboard_cannot_be_shown() {
    let mut row = mounted(|editor| {
        editor.toggle();
        assert!(!editor.shown.get_untracked(), "nothing to show");
    });
    row.typed(PLANTED);
    let mut away = row.window;
    away.focused = false;
    row.report(away);
    row.press(Editor::toggle);
    row.settle();
    assert!(!row.shown(), "a window without the keyboard shows no key");
}

fn press() -> EventPayload {
    EventPayload::Press(nsh_core::PressEvent::default())
}

#[test]
fn a_focused_submit_stays_focusable_but_unavailable_through_the_check() {
    let mut row = mounted(|_| {});
    let [_, _, button] = row.press(|_| {});
    row.focus(button, EventKind::Focus);
    row.typed(PLANTED);
    let items = row.event(button, EventKind::Press, &press());
    assert_eq!(BEGINS.get(), 1, "the button submits the draft");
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
    row.event(button, EventKind::Press, &press());
    assert_eq!(BEGINS.get(), 1);
}

#[test]
fn a_fresh_field_takes_the_keyboard_only_after_a_submit_from_the_field() {
    let created = |items: &[MountItem], field: NodeId| {
        items.iter().find_map(|item| match item {
            MountItem::Input { id, config } if *id == field => Some(config.auto_focus),
            _ => None,
        })
    };
    let mut row = mounted(|_| {});
    row.typed(PLANTED);
    let [old, ..] = row.press(|_| {});
    row.focus(old, EventKind::Focus);
    row.enter(old, PLANTED);
    let items = row.settle();
    let [field, ..] = row.press(|_| {});
    assert_eq!(created(&items, field), Some(true));

    // A pressed Submit keeps the keyboard itself.
    let mut row = mounted(|_| {});
    row.typed(PLANTED);
    let [_, _, button] = row.press(|_| {});
    let items = row.event(button, EventKind::Press, &press());
    let [field, ..] = row.press(|_| {});
    assert_eq!((BEGINS.get(), created(&items, field)), (1, Some(false)));
}
