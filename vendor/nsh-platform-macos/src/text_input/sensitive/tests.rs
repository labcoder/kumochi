// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
use super::*;

/// Makes page `id` slide in and out: a desktop's pages come and go at once
/// unless they ask for a motion, and these tests leave during one.
fn slides(id: NodeId) -> nsh_core::MountItem {
    nsh_core::MountItem::ScreenConfig {
        id,
        config: Box::new(nsh_core::ScreenConfig {
            animation: nsh_core::ScreenAnimation::Slide,
            ..Default::default()
        }),
    }
}

#[test]
fn sensitive_show_fill_and_take_each_retire_the_previous_ticket() {
    let mut draft = Draft::new();
    let initial = draft.state(1);
    assert!(!initial.shown && !initial.filled);
    draft.replace(0..0, "a🐙z", Some(4)).unwrap();
    assert_eq!(draft.display().to_string(), "••••");
    assert!(!draft.matches(initial.epoch));
    let typed = draft.state(1);
    draft.show(true);
    assert!(!draft.matches(typed.epoch));
    assert_eq!(draft.display().to_string(), "a🐙z");
    let shown = draft.state(1);
    draft.select(1, 3);
    assert!(!draft.matches(shown.epoch));
    let selected = draft.state(1);
    assert_eq!(draft.fill("🐙xy", Some(4)), Err(Refused::TooLong));
    assert_eq!(draft.state(1), selected);
    assert_eq!(draft.selection(), (1, 3));
    assert_eq!(draft.display().to_string(), "a🐙z");
    draft.fill("🐙X", Some(4)).unwrap();
    assert!(!draft.matches(selected.epoch));
    let pasted = draft.state(1);
    assert!(pasted.filled && !pasted.shown);
    assert_eq!(draft.selection(), (4, 4));
    assert_eq!(draft.display().to_string(), "•••••");
    draft.show(true);
    assert!(!draft.matches(pasted.epoch));
    let before_take = draft.state(1);
    let taken = draft.take();
    assert_eq!(taken.as_str(), "a🐙Xz");
    assert!(!draft.matches(before_take.epoch));
    assert!(!draft.state(1).filled && !draft.state(1).shown);
    assert_eq!(draft.selection(), (0, 0));
    assert_eq!(draft.take().as_str(), "");
}

#[test]
fn sensitive_show_refuses_an_empty_draft_without_moving_its_ticket() {
    let mut draft = Draft::new();
    let before = draft.state(1);
    assert!(!draft.show(true));
    assert_eq!(draft.state(1), before);
}

#[test]
fn sensitive_deleting_the_last_character_masks_the_next_draft() {
    let mut draft = Draft::new();
    draft.type_text(&NSString::from_str("x"), None);
    draft.show(true);
    draft.move_by("Backspace", NSEventModifierFlags::empty());
    assert!(!draft.state(1).filled && !draft.state(1).shown);
    draft.type_text(&NSString::from_str("y"), None);
    assert_eq!(draft.display().to_string(), "•");
}

#[test]
fn sensitive_edit_caret_blur_and_clear_invalidate_pending_actions() {
    let mut draft = Draft::new();
    draft.fill("A👩‍💻", None).unwrap();
    draft.show(true);
    let revealed = draft.state(1);
    draft.move_by("ArrowLeft", NSEventModifierFlags::empty());
    assert_eq!(draft.selection(), (1, 1));
    assert!(!draft.matches(revealed.epoch));
    let caret = draft.state(1);
    draft.move_by("Delete", NSEventModifierFlags::empty());
    assert!(!draft.matches(caret.epoch));
    assert_eq!(draft.display().to_string(), "A");
    let edited = draft.state(1);
    draft.show(false);
    assert!(!draft.matches(edited.epoch));
    assert_eq!(draft.display().to_string(), "•");
    let blurred = draft.state(1);
    draft.clear();
    assert!(!draft.matches(blurred.epoch));
    assert_eq!(draft.display().length(), 0);
    assert!(!draft.state(1).shown && !draft.state(1).filled);
    assert!(!Draft::new().matches(draft.state(1).epoch));
}

#[test]
fn sensitive_keys_never_return_typed_characters_or_native_edit_actions() {
    use NSEventModifierFlags as Flags;
    assert_eq!(key_action(0, Flags::empty(), None), KeyAction::Type);
    assert_eq!(
        key_action(36, Flags::empty(), None),
        KeyAction::Named("Enter")
    );
    assert_eq!(
        key_action(53, Flags::empty(), None),
        KeyAction::Named("Escape")
    );
    for (code, key) in [(6, 'z'), (7, 'x'), (8, 'c')] {
        assert_eq!(
            key_action(code, Flags::Command, Some(key)),
            KeyAction::Ignore
        );
    }
    assert_eq!(key_action(9, Flags::Command, Some('v')), KeyAction::Paste);
    assert_eq!(key_action(114, Flags::Shift, None), KeyAction::Paste);
    assert_eq!(
        key_action(0, Flags::Command, Some('a')),
        KeyAction::SelectAll
    );
    let mut draft = Draft::new();
    draft.type_text(&NSString::from_str("A🐙"), Some(1));
    assert!(!draft.state(1).filled);
    draft.type_text(&NSString::from_str("🐙"), Some(1));
    assert_eq!(draft.take().as_str(), "🐙");
    draft.type_text(&NSString::from_str("A🐙"), Some(2));
    draft.type_text(&NSString::from_str("\n"), None);
    draft.type_text(&NSString::from_str("X\u{f703}"), None);
    assert_eq!(draft.take().as_str(), "A🐙");
}

#[test]
fn sensitive_replacement_keeps_unicode_and_metadata_is_all_that_leaves() {
    let mut draft = Draft::new();
    draft.fill("a🐙b", None).unwrap();
    draft.select(2, u32::MAX);
    assert_eq!(draft.selection(), (3, 4));
    draft.type_text(&NSString::from_str("🦀"), Some(5));
    assert_eq!(draft.selection(), (5, 5));
    let epoch = draft.state(1).epoch;
    assert_eq!(
        draft.state(1).to_payload(),
        EventPayload::Map(vec![
            ("filled", PayloadValue::Bool(true)),
            ("shown", PayloadValue::Bool(false)),
            ("epoch", PayloadValue::Number(epoch as f64)),
            ("visit", PayloadValue::Number(1.0)),
        ])
    );
    assert_eq!(draft.take().as_str(), "a🐙🦀");
    draft.fill("", Some(0)).unwrap();
    assert_eq!(draft.fill("x", Some(0)), Err(Refused::TooLong));
    assert_eq!(draft.take().as_str(), "");
}

#[test]
fn sensitive_take_writes_once_without_trimming_and_masks_even_on_overflow() {
    let _guard = crate::text::detached_views_lock();
    let (_surface, _owner, field) = mounted_field();
    let initial = field.state();
    assert_ne!(initial.visit, 0);
    let marker = " é ";
    for size in [5, 4, 3] {
        field.update(|d| d.fill(marker, None)).0.unwrap();
        assert!(!field.ivars().draft.borrow().taken);
        field.update(|d| d.show(true));
        field.end_admission();
        let before = field.state();
        assert_eq!(before.visit, initial.visit);
        let mut bytes = vec![7; size];
        let (result, state) = field.update(|d| d.take_into(&mut bytes, &|| true));
        if size < marker.len() {
            assert_eq!(result, Ok(Took::TooLong));
            assert_eq!(bytes, [0; 3]);
        } else {
            assert_eq!(result, Ok(Took::Draft { len: 4 }));
            assert_eq!(&bytes[..4], marker.as_bytes());
            assert!(bytes[4..].iter().all(|b| *b == 7));
        }
        assert!(!state.shown && !state.filled);
        assert!(field.ivars().draft.borrow().taken);
        assert_ne!(state.epoch, before.epoch);
        field.clear();
        assert!(!field.ivars().draft.borrow().taken);
        assert_eq!(field.state().visit, initial.visit);
        assert!(!field.state().filled);
    }
}

#[test]
fn sensitive_revocation_after_the_copy_wipes_the_output_and_keeps_the_draft() {
    let mut draft = Draft::new();
    draft.fill("x", None).unwrap();
    let epoch = draft.epoch;
    let mut bytes = [7; 3];
    assert_eq!(draft.take_into(&mut bytes, &|| false), Err(Refused::Stale));
    assert_eq!(bytes, [0; 3]);
    assert!(draft.matches(epoch));
    assert_eq!(draft.take().as_str(), "x");
}

#[test]
fn sensitive_word_deletion_selection_and_splicing_keep_whole_clusters() {
    use NSEventModifierFlags as Flags;
    let mut draft = Draft::new();
    draft.fill("👩‍💻", None).unwrap();
    draft.select(0, 0);
    draft.move_by("Delete", Flags::Option);
    assert_eq!(draft.take().as_str(), "");
    draft.fill("a👩‍💻e\u{301}z", None).unwrap();
    draft.select(3, 7);
    assert_eq!(draft.selection(), (6, 8));
    draft.move_by("Backspace", Flags::empty());
    draft.move_by("Backspace", Flags::Option);
    assert_eq!(draft.take().as_str(), "az");
    draft.fill("👩💻", None).unwrap();
    draft.select(2, 2);
    draft.fill("\u{200d}", None).unwrap();
    assert_eq!(draft.selection(), (5, 5));
    draft.move_by("Backspace", Flags::empty());
    assert_eq!(draft.take().as_str(), "");
}

const PARENT: u32 = 10;
const NODE: u32 = 11;

fn submit_button(surface: &Rc<Surface>) -> NshView {
    mounted_button(surface, 31)
}

fn mounted_button(surface: &Rc<Surface>, button: u32) -> NshView {
    use nsh_core::MountItem;
    let mut m = surface.mounter.borrow_mut();
    for (id, parent) in [(button - 1, PARENT), (button, button - 1)] {
        m.apply(
            surface,
            &MountItem::Create {
                id,
                kind: ViewKind::View,
            },
        );
        m.apply(
            surface,
            &MountItem::Insert {
                parent,
                child: id,
                before: None,
            },
        );
    }
    m.views[&(button - 1)].state_mut().props_mut().focusable = Some(false);
    let button = m.views[&button].clone();
    button.state_mut().events.set(EventKind::Press, true);
    button
}

fn mounted_field() -> (Rc<Surface>, NshView, Retained<Field>) {
    use nsh_core::{MountItem, ROOT_ID};
    let surface = crate::text::mounted_surface();
    let apply = |item| surface.mounter.borrow_mut().apply(&surface, &item);
    let insert = |parent, child| {
        apply(MountItem::Insert {
            parent,
            child,
            before: None,
        })
    };
    apply(MountItem::Create {
        id: PARENT,
        kind: ViewKind::View,
    });
    apply(MountItem::Create {
        id: NODE,
        kind: ViewKind::Input,
    });
    insert(ROOT_ID, PARENT);
    insert(PARENT, NODE);
    let mut config = InputConfig::default();
    config.sensitive = true;
    config.max_length = Some(6);
    apply(MountItem::Input {
        id: NODE,
        config: Box::new(config),
    });
    let owner = surface.mounter.borrow().views[&NODE].clone();
    let input = owner.state().input.clone().unwrap();
    let Editor::Sensitive(field) = input.editor.borrow().clone() else {
        panic!("sensitive field")
    };
    (surface, owner, field)
}

#[test]
fn sensitive_lower_limit_allows_shrinking_without_truncation() {
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    field.keyDown(&crate::keyboard::test_key(
        0,
        "abcdef",
        "abcdef",
        NSEventModifierFlags::empty(),
    ));
    let mut config = field.editable().unwrap().config.borrow().clone();
    config.max_length = Some(3);
    super::super::config(&surface, &owner, &config);
    assert_eq!(field.selection(), (6, 6));
    field.keyDown(&crate::keyboard::test_key(
        51,
        "\u{7f}",
        "\u{7f}",
        NSEventModifierFlags::empty(),
    ));
    assert_eq!(field.selection(), (5, 5));
    field.keyDown(&crate::keyboard::test_key(
        7,
        "x",
        "x",
        NSEventModifierFlags::empty(),
    ));
    assert_eq!(field.update(Draft::take).0.as_str(), "abcde");
}

#[test]
fn sensitive_disabled_submission_only_accepts_tab_and_escape_until_reenabled() {
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    let input = field.editable().unwrap();
    let key = crate::keyboard::test_key(7, "x", "x", NSEventModifierFlags::empty());
    field.keyDown(&key);
    field
        .update(|d| d.take_into(&mut [0; 6], &|| true))
        .0
        .unwrap();
    input.config.borrow_mut().editable = false;
    owner.state_mut().props_mut().accessibility.state.disabled = true;
    field.keyDown(&key);
    assert!(!field.state().filled);
    for code in 0..=127 {
        assert_eq!(field.submission_key(code), matches!(code, 48 | 53));
    }
    owner.state_mut().props_mut().accessibility.state.disabled = false;
    let mut config = input.config.borrow().clone();
    config.editable = true;
    super::super::config(&surface, &owner, &config);
    assert!(!field.submission_key(53));
    field.keyDown(&key);
    assert_eq!(field.update(Draft::take).0.as_str(), "x");
}

#[test]
fn sensitive_disabled_field_keeps_one_empty_epoch_until_binding() {
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    let mut config = field.editable().unwrap().config.borrow().clone();
    owner
        .state_mut()
        .events
        .set(EventKind::SensitiveChange, true);
    config.editable = false;
    super::super::config(&surface, &owner, &config);
    let initial = field.state();
    assert!(!initial.filled && !initial.shown);
    config.placeholder = "••••••••".to_owned();
    super::super::config(&surface, &owner, &config);
    // SAFETY: Field implements these two NSString accessibility getters.
    let placeholder: Option<Retained<NSString>> =
        unsafe { msg_send![&field, accessibilityPlaceholderValue] };
    // SAFETY: Field returns a non-null NSString for this selector.
    let value: Retained<NSString> = unsafe { msg_send![&field, accessibilityValue] };
    assert_eq!(placeholder.unwrap().to_string(), "••••••••");
    assert_eq!(value.length(), 0);
    assert_eq!(
        surface.detached_events.take(),
        [(NODE, EventKind::SensitiveChange, initial.to_payload())]
    );
    assert_eq!(field.state(), initial);
}

#[test]
fn sensitive_eye_departure_masks_and_invalidates_even_without_a_blur_listener() {
    use nsh_core::{MountItem, tailwind::state::FOCUSED};
    let _guard = crate::text::detached_views_lock();
    let (surface, _, field) = mounted_field();
    let eye = NODE + 1;
    for item in [
        MountItem::Create {
            id: eye,
            kind: ViewKind::View,
        },
        MountItem::Insert {
            parent: PARENT,
            child: eye,
            before: None,
        },
    ] {
        surface.mounter.borrow_mut().apply(&surface, &item);
    }
    let button = surface.mounter.borrow().views[&eye].clone();
    let other = surface.mounter.borrow().views[&PARENT].clone();
    let initial = field.ivars().draft.borrow().epoch;
    assert_eq!(field.check(initial, Access::Host, None), Ok(()));
    field
        .bind_controls(
            (&button, Default::default()),
            (submit_button(&surface), || true, |_| false),
            (|_| false, false),
            || true,
            |_, _| None,
            |_| false,
        )
        .unwrap();
    assert_eq!(
        field.check(initial, Access::Host, None),
        Err(Refused::Stale)
    );
    assert_eq!(
        field.check(initial, Access::Host, Some(&|| true)),
        Err(Refused::Stale)
    );
    assert_eq!(
        crate::text_input::activate_control(&surface, &button, None),
        group::Activation::Refused
    );
    field.update(|draft| draft.fill("abc", None)).0.unwrap();
    let (_, shown) = field.update(|draft| draft.show(true));
    crate::input::set_state(&surface, &other, FOCUSED, false);
    assert_eq!(field.state(), shown);
    crate::input::set_state(&surface, &button, FOCUSED, false);
    let hidden = field.state();
    assert!(hidden.filled && !hidden.shown);
    assert_ne!(hidden.epoch, shown.epoch);
    assert!(surface.detached_events.take().is_empty());
    field.update(|draft| draft.show(true));
    // SAFETY: the field's notification selector accepts a nullable notification.
    let _: () = unsafe { msg_send![&field, nshApplicationResigned: None::<&NSNotification>] };
    assert!(!field.ivars().draft.borrow().shown);
    assert_eq!(field.update(Draft::take).0.as_str(), "abc");
}

#[test]
fn sensitive_only_plain_return_and_keypad_enter_submit() {
    use NSEventModifierFlags as Flags;
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    let input = field.editable().unwrap();
    input.focused.set(true);
    input.config.borrow_mut().submit_behavior = Some(SubmitBehavior::Submit);
    for kind in [EventKind::SubmitEditing, EventKind::KeyPress] {
        owner.state_mut().events.set(kind, true);
    }
    for (code, base) in [(36, Flags::empty()), (76, Flags::NumericPad)] {
        for extra in [
            Flags::Command,
            Flags::Shift,
            Flags::Control,
            Flags::Option,
            Flags::Function,
        ] {
            field.keyDown(&crate::keyboard::test_key(code, "\r", "\r", base | extra));
        }
        assert!(surface.detached_events.take().is_empty());
        field.keyDown(&crate::keyboard::test_key(code, "\r", "\r", base));
        assert_eq!(
            surface.detached_events.take(),
            [
                (
                    NODE,
                    EventKind::KeyPress,
                    EventPayload::Map(vec![("key", PayloadValue::Str("Enter".into()))])
                ),
                (
                    NODE,
                    EventKind::SubmitEditing,
                    EventPayload::Text {
                        text: String::new(),
                        count: 0,
                        stamp: 0,
                        splice: None,
                    }
                ),
            ]
        );
    }
}

#[test]
fn sensitive_hidden_window_retires_only_the_editor_awaiting_remount() {
    use nsh_core::{
        ROOT_ID,
        desktop::{WindowEvent, WindowState},
    };

    let _guard = crate::text::detached_views_lock();
    for (remount, minimized) in [(false, true), (false, false), (true, true), (true, false)] {
        let (surface, _, field) = mounted_field();
        let input = field.editable().unwrap();
        let eye = mounted_button(&surface, 21);
        let calls = Rc::new(Cell::new(0));
        let count = calls.clone();
        field
            .bind_controls(
                (&eye, Default::default()),
                (submit_button(&surface), || true, |_| false),
                (|_| false, remount),
                || true,
                move |_, _| {
                    count.set(count.get() + 1);
                    None
                },
                |_| false,
            )
            .unwrap();
        field.update(|d| d.fill("abc", None)).0.unwrap();
        field.update(|d| d.show(true));
        let mut shown = WindowState::default();
        shown.visible = true;
        let report = |state| crate::window::report_state(&surface, ROOT_ID, state);
        field.end_admission();
        report(shown);
        let masked = field.state();
        assert!(masked.filled && !masked.shown && field.editable().is_some());
        assert!(!field.capture_paste(masked.epoch));
        assert_eq!(calls.get(), 1);
        surface.detached_events.take();
        let mut hidden = WindowState::default();
        hidden.minimized = minimized;
        if minimized || !remount {
            crate::input::window_hidden(&surface, ROOT_ID);
        }
        report(hidden);
        assert_eq!(field.binding_live(), !remount);
        shown.focused = true;
        report(shown);
        let empty = field.state();
        assert_ne!(empty.epoch, masked.epoch);
        assert!(!empty.filled && !empty.shown);
        assert!(!field.capture_paste(empty.epoch));
        assert_eq!(field.editable().is_some(), !remount);
        assert_eq!(calls.get(), if remount { 1 } else { 2 });
        if remount {
            super::super::set_hidden(&input, false);
            assert!(input.pad.isHidden());
            assert!(!field.acceptsFirstResponder());
        }
        assert_eq!(
            surface.detached_events.take(),
            [hidden, shown].map(|s| (
                ROOT_ID,
                EventKind::Window,
                EventPayload::Window(Box::new(WindowEvent::State(Box::new(s))))
            ))
        );
    }
}

#[test]
fn sensitive_revoked_mount_wipes_before_transition_and_cannot_reappear() {
    let _guard = crate::text::detached_views_lock();
    let (surface, _, field) = mounted_field();
    let input = field.editable().unwrap();
    let eye = surface.mounter.borrow().views[&PARENT].clone();
    let live = Rc::new(Cell::new(true));
    let permit = live.clone();
    field
        .bind_controls(
            (&eye, Default::default()),
            (submit_button(&surface), || true, |_| false),
            (|_| false, false),
            move || permit.get(),
            |_, _| None,
            |_| false,
        )
        .unwrap();
    field.update(|d| d.fill("abc", None)).0.unwrap();
    field.update(|d| d.show(true));
    surface.detached_batch();
    assert!(field.ivars().draft.borrow().shown);
    live.set(false);
    assert!(field.editable().is_none());
    assert!(field.line(&input).is_none());
    surface.detached_batch();
    assert!(input.pad.isHidden());
    super::super::sync(&surface);
    let state = field.state();
    assert!(!state.shown && !state.filled);
    super::super::set_hidden(&input, false);
    assert!(input.pad.isHidden());
}

#[test]
fn sensitive_submit_never_rearms_a_blocked_down_or_resamples_a_successor() {
    use std::sync::Arc;
    let _guard = crate::text::detached_views_lock();
    let (surface, _, field) = mounted_field();
    let eye = mounted_button(&surface, 41);
    let button = submit_button(&surface);
    let pending = Arc::new(());
    let held = Arc::downgrade(&pending);
    let receipt = held.clone();
    field
        .bind_controls(
            (&eye, Default::default()),
            (
                button.clone(),
                move || held.strong_count() == 0,
                |_| panic!("no live window"),
            ),
            (|_| false, false),
            || true,
            move |_, _| Some(receipt.clone()),
            |_| false,
        )
        .unwrap();
    let group = field.ivars().group.get().unwrap();
    let (_, a) = field.update(|d| d.fill("a", None));
    assert!(field.capture_paste(a.epoch));
    for id in [PARENT, 30, 31] {
        surface.mounter.borrow().views[&id].state_mut().frame.size =
            nsh_core::Size::new(Points(44.), Points(44.));
    }
    button.state_mut().events.set(EventKind::PressDown, true);
    surface.detached_events.take();
    crate::input::down(&surface, 10., 10., 1., 1, NSEventModifierFlags::empty());
    field.end_admission();
    assert!(!group.start_press(&field, &button, 2));
    drop(pending);
    crate::input::up(&surface, 10., 10., 2.);
    assert!(surface.detached_events.take().is_empty());
    assert_eq!(group.activation(&field, &button, Some(2)), None);
    assert!(group.start_press(&field, &button, 3));
    let (_, b) = field.update(|d| d.fill("b", None));
    assert_eq!(group.activation(&field, &button, Some(3)), None);
    let expected = Some(group::Intent::Submit(Ticket {
        node: NODE,
        epoch: b.epoch,
    }));
    assert!(group.start_press(&field, &button, 4));
    assert_eq!(group.activation(&field, &button, Some(4)), expected);
    assert_eq!(group.activation(&field, &button, Some(4)), None);
    assert_eq!(group.activation(&field, &button, None), expected);
    assert!(!crate::input::accessibility_press(&surface, &button));
    crate::text_input::eye_resigned(&surface, button.id());
    assert_eq!(field.state(), b);
}

#[test]
fn sensitive_submit_publishes_the_mask_ticket_before_a_late_hide_or_edit() {
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    let eye = mounted_button(&surface, 41);
    let submit = submit_button(&surface);
    let published = Rc::new(Cell::new(None));
    let record = published.clone();
    let weak = Rc::downgrade(&surface);
    field
        .bind_controls(
            (&eye, Default::default()),
            (
                submit.clone(),
                || true,
                move |ticket| {
                    let surface = weak.upgrade().unwrap();
                    record.set(Some((ticket, surface.detached_events.borrow().len())));
                    true
                },
            ),
            (|_| false, false),
            || true,
            |_, _| None,
            |_| panic!("a masked draft cannot send another eye intent"),
        )
        .unwrap();
    let group = field.ivars().group.get().unwrap();
    field.update(|d| d.fill("a", None)).0.unwrap();
    let (_, shown) = field.update(|d| d.show(true));
    eye.state_mut().props_mut().accessibility.state.pressed = Some(nsh_core::Checked::True);
    owner
        .state_mut()
        .events
        .set(EventKind::SensitiveChange, true);
    surface.detached_events.take();
    assert!(group.start_press(&field, &submit, 5));
    let Some(group::Intent::Submit(original)) = group.activation(&field, &submit, Some(5)) else {
        panic!("expected a completed Submit");
    };
    assert_eq!(
        original,
        Ticket {
            node: NODE,
            epoch: shown.epoch
        }
    );
    assert!(group.publish_submit(&field, original));
    let (ticket, before_wake) = published.take().unwrap();
    let masked = field.state();
    assert!(masked.filled && !masked.shown && masked.epoch > shown.epoch);
    assert_eq!(
        ticket,
        Ticket {
            node: NODE,
            epoch: masked.epoch
        }
    );
    assert_eq!(before_wake, 1);
    assert!(crate::input::accessibility_press(&surface, &eye));
    assert_eq!(field.state(), masked);
    assert_eq!(
        surface.detached_events.take(),
        [(NODE, EventKind::SensitiveChange, masked.to_payload())]
    );
    assert!(mounted(&owner, ticket.epoch).is_some());
    assert!(!group.publish_submit(&field, original));
    field.select(0, 1);
    assert!(!group.publish_submit(&field, ticket));
    field.update(|d| d.fill("b", None)).0.unwrap();
    let (_, b) = field.update(|d| d.show(true));
    assert!(!group.publish_submit(&field, ticket));
    assert!(mounted(&owner, ticket.epoch).is_none());
    assert_eq!(field.state(), b);
    field.clear();
    assert!(!group.publish_submit(
        &field,
        Ticket {
            node: NODE,
            epoch: b.epoch
        }
    ));
    assert!(published.take().is_none());
}

#[test]
fn sensitive_hide_survives_selection_without_an_ack_or_an_accepted_callback() {
    use std::sync::{Arc, atomic::AtomicU64};
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    let eye = mounted_button(&surface, 41);
    field.update(|d| d.fill("abc", None)).0.unwrap();
    let (_, shown) = field.update(|d| d.show(true));
    let pending = Arc::new(());
    let permit = Arc::downgrade(&pending);
    let accept = Rc::new(Cell::new(false));
    let callback = accept.clone();
    field
        .bind_controls(
            (&eye, Arc::new(AtomicU64::new(shown.epoch))),
            (submit_button(&surface), || true, |_| false),
            (|_| false, false),
            || true,
            move |_, _| Some(permit.clone()),
            move |state| {
                assert!(state.shown);
                callback.get()
            },
        )
        .unwrap();
    eye.state_mut().props_mut().accessibility.state.pressed = Some(nsh_core::Checked::True);
    for id in [PARENT, 40, 41] {
        surface.mounter.borrow().views[&id].state_mut().frame.size =
            nsh_core::Size::new(Points(44.), Points(44.));
    }
    let down = || crate::input::down(&surface, 10., 10., 1., 1, NSEventModifierFlags::empty());
    down();
    crate::input::up(&surface, 90., 90., 2.);
    assert!(field.ivars().draft.borrow().shown);
    down();
    field.select(0, 0);
    let changed = field.state();
    assert!(changed.shown && changed.epoch > shown.epoch);
    assert!(field.capture_paste(changed.epoch));
    crate::input::up(&surface, 10., 10., 2.);
    let hidden = field.state();
    assert!(!hidden.shown && hidden.epoch > changed.epoch);
    assert!(!field.paste_pending());
    assert_eq!(
        crate::text_input::activate_control(&surface, &eye, None),
        group::Activation::Handled
    );
    assert_eq!(field.state(), hidden);
    eye.state_mut().events.set(EventKind::Press, true);
    field.update(|d| d.show(true));
    field.select(1, 1);
    assert!(crate::text_input::control_down(
        &surface,
        std::slice::from_ref(&eye),
        8
    ));
    assert_eq!(
        crate::text_input::activate_control(&surface, &eye, Some(9)),
        group::Activation::Refused
    );
    assert!(field.ivars().draft.borrow().shown);
    owner
        .state_mut()
        .events
        .set(EventKind::SensitiveChange, true);
    surface.detached_events.take();
    assert!(crate::input::accessibility_press(&surface, &eye));
    let masked = field.state();
    assert!(!masked.shown);
    assert_eq!(
        surface.detached_events.take(),
        [(NODE, EventKind::SensitiveChange, masked.to_payload())]
    );
    accept.set(true);
    field.update(|d| d.show(true));
    surface.detached_events.take();
    assert!(crate::input::accessibility_press(&surface, &eye));
    let masked = field.state();
    assert!(!masked.shown);
    assert_eq!(
        surface.detached_events.take(),
        [
            (NODE, EventKind::SensitiveChange, masked.to_payload()),
            (eye.id(), EventKind::Press, EventPayload::None),
        ]
    );
    assert!(crate::input::accessibility_press(&surface, &eye));
    assert!(surface.detached_events.take().is_empty());
    eye.state_mut().props_mut().accessibility.state.pressed = Some(nsh_core::Checked::False);
    assert!(!crate::text_input::control_down(
        &surface,
        std::slice::from_ref(&eye),
        10
    ));
}

#[test]
fn sensitive_scripted_or_connected_paste_never_calls_the_bound_stamp() {
    let _guard = crate::text::detached_views_lock();
    let (surface, _, field) = mounted_field();
    let eye = surface.mounter.borrow().views[&PARENT].clone();
    let calls = Rc::new(Cell::new(0));
    let count = calls.clone();
    field
        .bind_controls(
            (&eye, Default::default()),
            (submit_button(&surface), || true, |_| false),
            (|_| false, false),
            || true,
            move |_, _| {
                count.set(count.get() + 1);
                None
            },
            |_| false,
        )
        .unwrap();
    let epoch = field.ivars().draft.borrow().epoch;
    let key = crate::keyboard::test_key(9, "v", "v", NSEventModifierFlags::Command);
    assert!(!crate::view::scripted(&key, || field.capture_paste(epoch)));
    #[cfg(feature = "dev")]
    for testing in [false, true] {
        surface.set_test_model(Some(Default::default()), testing);
        assert!(!field.capture_paste(epoch));
        surface.set_test_model(None, false);
    }
    assert_eq!(calls.get(), 0);
    assert!(!field.capture_paste(epoch));
    assert_eq!(calls.get(), 1);
}

#[test]
fn sensitive_presented_hide_never_becomes_show_after_focus_loss() {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };
    let _guard = crate::text::detached_views_lock();
    let (surface, _, field) = mounted_field();
    let button = surface.mounter.borrow().views[&PARENT].clone();
    field.update(|d| d.fill("abc", None)).0.unwrap();
    let (_, shown) = field.update(|d| d.show(true));
    let presented = Arc::new(AtomicU64::new(shown.epoch));
    field
        .bind_controls(
            (&button, presented.clone()),
            (submit_button(&surface), || true, |_| false),
            (|_| false, false),
            || true,
            |_, _| None,
            |_| false,
        )
        .unwrap();
    button.state_mut().props_mut().accessibility.state.pressed = Some(nsh_core::Checked::True);
    assert_eq!(group::presented(&field, &button), Some(shown));
    field.end_admission();
    presented.store(field.ivars().draft.borrow().epoch, Ordering::Release);
    assert_eq!(group::presented(&field, &button), None);
    button.state_mut().props_mut().accessibility.state.pressed = Some(nsh_core::Checked::False);
    let masked = group::presented(&field, &button).unwrap();
    assert!(!masked.shown);
    field.select(0, 0);
    field.select(3, 3);
    assert_eq!(group::presented(&field, &button), None);
}

#[test]
fn sensitive_selection_and_admission_loss_revoke_paste_before_engine_delivery() {
    let _guard = crate::text::detached_views_lock();
    let (surface, _, field) = mounted_field();
    let eye = surface.mounter.borrow().views[&PARENT].clone();
    let received = Rc::new(Cell::new(None));
    let send = received.clone();
    let pending = std::sync::Arc::new(());
    let permit = std::sync::Arc::downgrade(&pending);
    field
        .bind_controls(
            (&eye, Default::default()),
            (submit_button(&surface), || true, |_| false),
            (|_| false, false),
            || true,
            move |epoch, lease| {
                send.set(Some((epoch, lease)));
                Some(permit.clone())
            },
            |_| false,
        )
        .unwrap();
    field.update(|d| d.fill("abc", None)).0.unwrap();
    let capture = || {
        let epoch = field.ivars().draft.borrow().epoch;
        assert!(field.capture_paste(epoch));
        assert!(field.paste_pending());
        assert!(!field.capture_paste(epoch));
        let (sent, lease) = received.take().unwrap();
        assert_eq!(sent, epoch);
        assert_eq!(lease.strong_count(), 1);
        lease
    };
    let old = capture();
    field.select(0, 0);
    assert!(!field.paste_pending());
    field.select(3, 3);
    assert_eq!(old.strong_count(), 0);
    let old = capture();
    field.end_admission();
    assert_eq!(old.strong_count(), 0);
    let old = capture();
    field.erase();
    assert_eq!(old.strong_count(), 0);
    let _read = capture();
    drop(pending);
    assert!(!field.paste_pending());
}

#[test]
fn sensitive_held_return_submits_only_the_initial_press() {
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    let input = field.editable().unwrap();
    input.focused.set(true);
    input.config.borrow_mut().submit_behavior = Some(SubmitBehavior::Submit);
    owner.state_mut().events.set(EventKind::SubmitEditing, true);
    for repeat in [false, true, true] {
        let key = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,
            NSPoint::default(),
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            &NSString::from_str("\r"),
            &NSString::from_str("\r"),
            repeat,
            36,
        )
        .unwrap();
        field.keyDown(&key);
    }
    assert_eq!(
        surface.detached_events.take(),
        [(
            NODE,
            EventKind::SubmitEditing,
            EventPayload::Text {
                text: String::new(),
                count: 0,
                stamp: 0,
                splice: None,
            }
        )]
    );
    assert!(input.focused.get());
}

/// A return held while the focus moves to an ordinary field, as from a button that hands it over,
/// submits nothing there; a fresh press submits. Its repeats still break lines with Shift.
#[test]
fn an_ordinary_held_return_submits_no_field_it_moves_to() {
    let does = |repeat, behavior, breaks| {
        let key = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,
            NSPoint::default(),
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            &NSString::from_str("\r"),
            &NSString::from_str("\r"),
            repeat,
            36,
        )
        .unwrap();
        crate::navigation::with_key_event(&key, || on_return(behavior, breaks))
    };
    for (behavior, blur) in [
        (SubmitBehavior::Submit, false),
        (SubmitBehavior::BlurAndSubmit, true),
    ] {
        assert_eq!(does(true, behavior, false), Return::Nothing);
        assert_eq!(does(false, behavior, false), Return::Submits { blur });
        assert_eq!(does(true, behavior, true), Return::Breaks);
    }
    assert_eq!(does(true, SubmitBehavior::Newline, false), Return::Breaks);
}

#[test]
fn sensitive_context_paste_is_spent_once_on_its_original_selection_and_admission() {
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    let input = field.editable().unwrap();
    input.focused.set(true);
    owner.state_mut().events.set(EventKind::PasteRequest, true);
    field.update(|draft| draft.fill("abc", None)).0.unwrap();
    let open = || PasteTarget::for_field(&field, surface.mtm);
    let invoke = |target: &PasteTarget| {
        // SAFETY: the detached target takes a nullable sender, not a pasteboard.
        let _: () = unsafe { msg_send![target, nshPasteSelection: None::<&AnyObject>] };
    };
    let selection = open();
    field.select(0, 0);
    field.select(3, 3);
    let admission = open();
    field.end_admission();
    let current = open();
    assert!(surface.detached_events.take().is_empty());
    invoke(&selection);
    invoke(&admission);
    assert!(surface.detached_events.take().is_empty());
    invoke(&current);
    invoke(&current);
    assert_eq!(
        surface.detached_events.take(),
        [(NODE, EventKind::PasteRequest, EventPayload::None)]
    );
    assert_eq!(field.update(Draft::take).0.as_str(), "abc");
}

#[test]
fn sensitive_menu_and_key_ask_once_without_a_draft_edit() {
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    let input = field.editable().unwrap();
    input.focused.set(true);
    owner.state_mut().events.set(EventKind::PasteRequest, true);
    let (result, before) = field.update(|draft| draft.fill("abc", Some(6)));
    result.unwrap();
    // SAFETY: the detached responder's own paste: selector, with no sender or pasteboard.
    let _: () = unsafe { msg_send![&field, paste: None::<&AnyObject>] };
    let request = (NODE, EventKind::PasteRequest, EventPayload::None);
    assert_eq!(surface.detached_events.take(), [request.clone()]);
    field.keyDown(&crate::keyboard::test_key(
        9,
        "v",
        "v",
        NSEventModifierFlags::Command,
    ));
    assert_eq!(surface.detached_events.take(), [request]);
    assert_eq!(field.state(), before);
    assert_eq!(field.update(Draft::take).0.as_str(), "abc");
}

#[test]
fn sensitive_remove_retires_the_retained_field_until_its_own_reattachment() {
    use nsh_core::{LayoutAnimation, LayoutCurve, LayoutTransition, MountItem, ROOT_ID};
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    let apply = |item| surface.mounter.borrow_mut().apply(&surface, &item);
    let insert = |parent, child| {
        apply(MountItem::Insert {
            parent,
            child,
            before: None,
        })
    };
    let input = field.editable().unwrap();
    let config = input.config.borrow().clone();
    let panel = surface.mounter.borrow().views[&PARENT].clone();
    input.pad.addSubview(&field);
    surface
        .root
        .set_raised(&input.pad, Bounds::default(), panel.ns());
    assert!(!field.isDescendantOf(panel.ns()));
    let state = || field.state();
    let transition = LayoutTransition::new(LayoutCurve::Linear, 100.0);
    for (id, host) in [(PARENT, ROOT_ID), (NODE, PARENT)] {
        assert!(field.editable().is_some());
        field
            .update(|draft| draft.fill("abcdef", Some(6)))
            .0
            .unwrap();
        field.update(|draft| draft.show(true));
        let live = state();
        assert!(std::ptr::eq(
            &*mounted(&owner, live.epoch).unwrap(),
            &*field
        ));
        input.focused.set(true);
        let leaving = surface.mounter.borrow().views[&id].clone();
        // Keep this frame pending without starting a display link in the detached fixture.
        leaving
            .state_mut()
            .live
            .get_or_insert_with(Box::default)
            .set_ticking(true);
        apply(MountItem::LayoutAnimation(LayoutAnimation {
            delete: Some(transition),
            ..Default::default()
        }));
        apply(MountItem::Remove { id });
        assert!(leaving.has_parent());
        assert!(leaving.state().live.as_ref().unwrap().dying());
        let cleared = state();
        assert_ne!(cleared.epoch, live.epoch);
        assert_ne!(cleared.visit, live.visit);
        assert!(!cleared.filled && !cleared.shown);
        assert!(mounted(&owner, live.epoch).is_none());
        assert!(mounted(&owner, cleared.epoch).is_none());
        assert!(field.editable().is_none());
        assert!(!input.focused.get());
        field.keyDown(&crate::keyboard::test_key(
            0,
            "a",
            "a",
            NSEventModifierFlags::empty(),
        ));
        assert_eq!(state(), cleared);
        apply(MountItem::Input {
            id: NODE,
            config: Box::new(config.clone()),
        });
        assert!(field.editable().is_none());
        insert(host, id);
        assert!(field.editable().is_some());
        assert_ne!(state().epoch, cleared.epoch);
        assert!(mounted(&owner, cleared.epoch).is_none());
        assert!(std::ptr::eq(
            &*mounted(&owner, state().epoch).unwrap(),
            &*field
        ));
        assert!(!state().filled && !state().shown);
    }
}

#[test]
fn sensitive_stack_departure_retires_before_push_reorder_and_back_motion() {
    use nsh_core::{MountItem, ROOT_ID};

    let _guard = crate::text::detached_views_lock();
    let surface = crate::text::mounted_surface();
    let apply = |item| surface.mounter.borrow_mut().apply(&surface, &item);
    let insert = |parent, child| {
        apply(MountItem::Insert {
            parent,
            child,
            before: None,
        });
    };
    let stack = 2;
    apply(MountItem::Create {
        id: stack,
        kind: ViewKind::Stack,
    });
    insert(ROOT_ID, stack);
    surface.mounter.borrow().views[&stack].state_mut().frame = surface.root.state().frame;
    let page = |id| {
        apply(MountItem::Create {
            id,
            kind: ViewKind::Screen,
        });
        apply(slides(id));
        apply(MountItem::Create {
            id: id + 1,
            kind: ViewKind::Input,
        });
        insert(id, id + 1);
        let owner = surface.mounter.borrow().views[&(id + 1)].clone();
        owner
            .state_mut()
            .events
            .set(EventKind::SensitiveChange, true);
        let mut config = InputConfig::default();
        config.sensitive = true;
        apply(MountItem::Input {
            id: id + 1,
            config: Box::new(config),
        });
        let input = owner.state().input.clone().unwrap();
        let Editor::Sensitive(field) = input.editor.borrow().clone() else {
            panic!("sensitive field")
        };
        (owner, field)
    };
    let a = page(10);
    let b = page(20);
    let top = |id| {
        insert(stack, id);
        crate::navigation::end_batch(&surface);
    };
    let reported = |owner: &NshView| {
        let events = surface.detached_events.take();
        events
            .iter()
            .rev()
            .find_map(|(id, kind, payload)| {
                (*id == owner.id() && *kind == EventKind::SensitiveChange)
                    .then(|| SensitiveState::from_payload(payload).unwrap())
            })
            .unwrap()
    };
    top(10);
    let key = crate::keyboard::test_key(0, "a", "a", NSEventModifierFlags::empty());
    let raised = a.1.editable().unwrap();
    raised.pad.addSubview(&a.1);
    surface.root.set_raised(
        &raised.pad,
        Bounds::default(),
        surface.mounter.borrow().views[&stack].ns(),
    );
    assert!(!a.1.isDescendantOf(a.0.parent_view().unwrap().ns()));
    for ((owner, field), (next, incoming), push) in
        [(&a, &b, Some(20)), (&b, &a, Some(10)), (&a, &b, None)]
    {
        let input = field.editable().unwrap();
        input.pad.setHidden(false);
        field.keyDown(&key);
        field.update(|draft| draft.show(true));
        let live = reported(owner);
        assert!(live.filled && live.shown);
        assert!(mounted(owner, live.epoch).is_some());
        if push == Some(20) {
            crate::navigation::test_back(&surface, stack);
            top(10);
            assert_eq!(field.state(), live);
            assert!(!input.pad.isHidden());
        }
        match push {
            Some(id) => top(id),
            None => crate::navigation::test_back(&surface, stack),
        }
        assert!(surface.wants_frames());
        assert!(!owner.parent_view().unwrap().state().nav_hidden);
        assert!(input.pad.isHidden());
        assert!(input.pad.layer().unwrap().isHidden());
        assert!(mounted(owner, live.epoch).is_none());
        let retired = field.state();
        assert_ne!(retired.epoch, live.epoch);
        assert!(!retired.filled && !retired.shown);
        assert!(field.editable().is_none());
        field.keyDown(&key);
        assert_eq!(field.state(), retired);
        let current = incoming.state();
        assert!(!current.filled && !current.shown);
        assert!(mounted(next, current.epoch).is_some());
        if push != Some(20) {
            assert_eq!(
                surface
                    .detached_events
                    .borrow()
                    .iter()
                    .filter(|(_, kind, _)| *kind == EventKind::SensitiveChange)
                    .count(),
                1
            );
            assert_eq!(reported(next), current);
        }
        incoming.keyDown(&key);
        assert_eq!(incoming.selection(), (1, 1));
    }
}

#[test]
fn sensitive_press_admission_outlives_edits_but_not_resignation() {
    let _guard = crate::text::detached_views_lock();
    let (_surface, _, field) = mounted_field();
    let admission = || field.ivars().admission.get();
    let first = admission();
    field.keyDown(&crate::keyboard::test_key(
        0,
        "a",
        "a",
        NSEventModifierFlags::empty(),
    ));
    field.update(|draft| draft.show(true));
    field.select(0, 1);
    assert_eq!(admission(), first);
    assert!(field.resignFirstResponder());
    let second = admission();
    assert_ne!(second, first);
    field.end_admission();
    let third = admission();
    assert_ne!(third, second);
    field.erase();
    assert_ne!(admission(), third);
}

#[test]
fn sensitive_nested_return_respects_coverage_and_later_focus_intent() {
    use nsh_core::{Command, MountItem, ROOT_ID};
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    let input = field.editable().unwrap();
    let apply = |item| surface.mounter.borrow_mut().apply(&surface, &item);
    let mut child = PARENT;
    for id in [12, 13] {
        apply(MountItem::Create {
            id,
            kind: ViewKind::Screen,
        });
        apply(MountItem::Insert {
            parent: id,
            child,
            before: None,
        });
        child = id;
    }
    apply(MountItem::Insert {
        parent: ROOT_ID,
        child,
        before: None,
    });
    let inner = surface.mounter.borrow().views[&12].clone();
    let outer = surface.mounter.borrow().views[&13].clone();
    owner
        .state_mut()
        .events
        .set(EventKind::SensitiveChange, true);
    let request = |command| apply(MountItem::Command { id: NODE, command });
    cover_screen(&outer, true);
    let retired = field.state();
    cover_screen(&inner, true);
    cover_screen(&inner, false);
    assert_eq!(field.state(), retired);
    assert!(field.editable().is_none());
    assert!(surface.detached_events.take().is_empty());
    request(Command::Focus);
    request(Command::Blur);
    assert!(input.pending_focus.get().is_none());
    request(Command::Focus);
    focus_claimed(&surface, &outer);
    assert!(input.pending_focus.get().is_none());
    request(Command::Focus);
    cover_screen(&outer, false);
    assert!(input.pending_focus.get() == Some(PendingFocus::AfterNavigation));
    assert!(field.editable().is_some());
    focus_after_navigation(&surface);
    assert!(input.pending_focus.get().is_none());
    let returned = field.state();
    assert_ne!(returned.epoch, retired.epoch);
    assert_eq!(
        surface.detached_events.take(),
        [(NODE, EventKind::SensitiveChange, returned.to_payload())]
    );
}

#[test]
fn sensitive_departure_detaches_only_the_transition_output_that_sampled_it() {
    use nsh_core::{MountItem, ROOT_ID};

    let _guard = crate::text::detached_views_lock();
    let (surface, _, field) = mounted_field();
    let apply = |item| surface.mounter.borrow_mut().apply(&surface, &item);
    let insert = |parent, child| {
        apply(MountItem::Insert {
            parent,
            child,
            before: None,
        })
    };
    let add = |parent, id, kind| {
        apply(MountItem::Create { id, kind });
        if kind == ViewKind::Screen {
            apply(slides(id));
        }
        insert(parent, id);
        let view = surface.mounter.borrow().views[&id].clone();
        view.state_mut().frame = surface.root.state().frame;
        view
    };
    let outer = add(ROOT_ID, 2, ViewKind::Stack);
    let page = add(2, 3, ViewKind::Screen);
    let child = add(3, 4, ViewKind::Stack);
    let lower = add(4, 5, ViewKind::Screen);
    insert(5, PARENT);
    let upper = add(4, 8, ViewKind::Screen);
    let other = add(ROOT_ID, 6, ViewKind::Stack);
    add(6, 30, ViewKind::Screen);
    let unrelated_upper = add(6, 31, ViewKind::Screen);
    crate::navigation::end_batch(&surface);
    let unrelated = crate::navigation::test_back_shader(&surface, &other);
    let pop = || {
        let output = crate::navigation::test_back_shader(&surface, &child);
        field.update(|draft| draft.fill("abc", None)).0.unwrap();
        field.update(|draft| draft.show(true));
        output
    };
    let first = pop();
    assert!(!upper.state().nav_hidden && !lower.state().nav_hidden);
    assert!(first.attached());
    add(outer.id(), 7, ViewKind::Screen);
    crate::navigation::end_batch(&surface);
    assert!(surface.wants_frames());
    assert!(!page.state().nav_hidden);
    assert!(first.retired());
    assert!(!first.attached());
    assert!(upper.state().nav_hidden);
    assert!(!lower.state().nav_hidden);
    let dismissals = || {
        surface
            .detached_events
            .borrow()
            .iter()
            .filter(|(id, kind, _)| *id == upper.id() && *kind == EventKind::Dismiss)
            .count()
    };
    assert_eq!(dismissals(), 1);
    assert!(unrelated.attached());
    assert!(!unrelated_upper.state().nav_hidden);
    insert(2, 3);
    let next_upper = add(4, 9, ViewKind::Screen);
    crate::navigation::end_batch(&surface);
    let second = pop();
    assert!(!next_upper.state().nav_hidden);
    crate::navigation::test_back(&surface, outer.id());
    assert!(next_upper.state().nav_hidden);
    assert!(second.retired());
    assert!(!second.attached());
    assert!(!unrelated.retired());
    assert!(unrelated.attached());
    crate::navigation::test_finish_motions(&surface);
    assert_eq!(dismissals(), 1);
    assert!(upper.state().nav_hidden);
    assert!(!lower.state().nav_hidden);
    assert!(unrelated_upper.state().nav_hidden);
    assert!(!unrelated.attached());
}

#[test]
fn sensitive_content_accepts_first_mouse_like_its_pad() {
    let _guard = crate::text::detached_views_lock();
    let (_surface, _owner, field) = mounted_field();
    let input = field.editable().unwrap();
    assert!(input.pad.acceptsFirstMouse(None));
    assert!(field.acceptsFirstMouse(None));
    assert!(!input.focused.get());
    assert!(!field.ivars().draft.borrow().shown);
}

#[test]
fn sensitive_outer_return_publishes_only_the_final_inner_top() {
    use nsh_core::{MountItem, ROOT_ID};

    let _guard = crate::text::detached_views_lock();
    let (surface, x, field) = mounted_field();
    let apply = |item| surface.mounter.borrow_mut().apply(&surface, &item);
    let insert = |parent, child| {
        apply(MountItem::Insert {
            parent,
            child,
            before: None,
        })
    };
    for (parent, id, kind) in [
        (ROOT_ID, 2, ViewKind::Stack),
        (2, 3, ViewKind::Screen),
        (3, 4, ViewKind::Stack),
        (4, 5, ViewKind::Screen),
        (4, 6, ViewKind::Screen),
        (6, 7, ViewKind::Input),
        (2, 8, ViewKind::Screen),
    ] {
        apply(MountItem::Create { id, kind });
        if kind == ViewKind::Screen {
            apply(slides(id));
        }
        insert(parent, id);
    }
    insert(5, PARENT);
    let y = surface.mounter.borrow().views[&7].clone();
    for owner in [&x, &y] {
        owner
            .state_mut()
            .events
            .set(EventKind::SensitiveChange, true);
    }
    let mut config = InputConfig::default();
    config.sensitive = true;
    apply(MountItem::Input {
        id: 7,
        config: Box::new(config),
    });
    let initial = surface.detached_events.take();
    let previous = SensitiveState::from_payload(&initial.last().unwrap().2).unwrap();
    crate::navigation::end_batch(&surface);
    surface.detached_events.take();
    apply(MountItem::Remove { id: 8 });
    insert(4, 5);
    crate::navigation::end_batch(&surface);
    let returned = field.state();
    assert!(!returned.shown && !returned.filled);
    assert!(mounted(&x, returned.epoch).is_some());
    assert!(mounted(&y, previous.epoch).is_none());
    assert_eq!(
        surface.detached_events.take(),
        [(NODE, EventKind::SensitiveChange, returned.to_payload())]
    );
    let child = surface.mounter.borrow().views[&4].clone();
    apply(MountItem::Create {
        id: 13,
        kind: ViewKind::Screen,
    });
    apply(slides(13));
    insert(4, 13);
    crate::navigation::end_batch(&surface);
    let output = crate::navigation::test_back_shader(&surface, &child);
    let popped = surface.mounter.borrow().views[&13].clone();
    assert!(!popped.state().nav_hidden);
    apply(MountItem::Remove { id: 3 });
    assert!(output.retired());
    assert!(!output.attached());
    assert!(popped.state().nav_hidden);
}

#[test]
fn sensitive_disabled_current_responder_cannot_cancel_another_autofocus() {
    use nsh_core::{MountItem, ROOT_ID};
    let _guard = crate::text::detached_views_lock();
    let (surface, owner, field) = mounted_field();
    let current = field.editable().unwrap();
    let apply = |item| surface.mounter.borrow_mut().apply(&surface, &item);
    apply(MountItem::Create {
        id: 12,
        kind: ViewKind::Input,
    });
    apply(MountItem::Insert {
        parent: ROOT_ID,
        child: 12,
        before: None,
    });
    let mut config = InputConfig::default();
    config.sensitive = true;
    config.auto_focus = true;
    apply(MountItem::Input {
        id: 12,
        config: Box::new(config),
    });
    let pending = surface.mounter.borrow().views[&12]
        .state()
        .input
        .clone()
        .unwrap();
    owner.state_mut().props_mut().accessibility.state.disabled = true;
    claim_current(&owner, &current);
    assert!(pending.pending_focus.get() == Some(PendingFocus::Automatic));
    owner.state_mut().props_mut().accessibility.state.disabled = false;
    claim_current(&owner, &current);
    assert!(pending.pending_focus.get().is_none());
}
