// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
use super::*;

#[test]
fn sensitive_show_fill_and_take_each_retire_the_previous_ticket() {
    let mut draft = Draft::new();
    let initial = draft.state();
    assert!(!initial.shown && !initial.filled);
    draft.replace(0..0, "a🐙z", Some(4)).unwrap();
    assert_eq!(draft.display().to_string(), "••••");
    assert!(!draft.matches(initial.epoch));
    let typed = draft.state();
    draft.show(true);
    assert!(!draft.matches(typed.epoch));
    assert_eq!(draft.display().to_string(), "a🐙z");
    let shown = draft.state();
    draft.select(1, 3);
    assert!(!draft.matches(shown.epoch));
    let selected = draft.state();
    assert_eq!(draft.fill("🐙xy", Some(4)), Err(Refused::TooLong));
    assert_eq!(draft.state(), selected);
    assert_eq!(draft.selection(), (1, 3));
    assert_eq!(draft.display().to_string(), "a🐙z");
    draft.fill("🐙X", Some(4)).unwrap();
    assert!(!draft.matches(selected.epoch));
    let pasted = draft.state();
    assert!(pasted.filled && !pasted.shown);
    assert_eq!(draft.selection(), (4, 4));
    assert_eq!(draft.display().to_string(), "•••••");
    draft.show(true);
    assert!(!draft.matches(pasted.epoch));
    let before_take = draft.state();
    let taken = draft.take();
    assert_eq!(taken.as_str(), "a🐙Xz");
    assert!(!draft.matches(before_take.epoch));
    assert!(!draft.state().filled && !draft.state().shown);
    assert_eq!(draft.selection(), (0, 0));
    assert_eq!(draft.take().as_str(), "");
}

#[test]
fn sensitive_edit_caret_blur_and_clear_invalidate_pending_actions() {
    let mut draft = Draft::new();
    draft.fill("A👩‍💻", None).unwrap();
    draft.show(true);
    let revealed = draft.state();
    draft.move_by("ArrowLeft", NSEventModifierFlags::empty());
    assert_eq!(draft.selection(), (1, 1));
    assert!(!draft.matches(revealed.epoch));
    let caret = draft.state();
    draft.move_by("Delete", NSEventModifierFlags::empty());
    assert!(!draft.matches(caret.epoch));
    assert_eq!(draft.display().to_string(), "A");
    let edited = draft.state();
    draft.show(false);
    assert!(!draft.matches(edited.epoch));
    assert_eq!(draft.display().to_string(), "•");
    let blurred = draft.state();
    draft.clear();
    assert!(!draft.matches(blurred.epoch));
    assert_eq!(draft.display().length(), 0);
    assert!(!draft.state().shown && !draft.state().filled);
    assert!(!Draft::new().matches(draft.state().epoch));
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
    assert!(!draft.state().filled);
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
    let epoch = draft.state().epoch;
    assert_eq!(
        draft.state().to_payload(),
        EventPayload::Map(vec![
            ("filled", PayloadValue::Bool(true)),
            ("shown", PayloadValue::Bool(false)),
            ("epoch", PayloadValue::Number(epoch as f64)),
        ])
    );
    assert_eq!(draft.take().as_str(), "a🐙🦀");
    draft.fill("", Some(0)).unwrap();
    assert_eq!(draft.fill("x", Some(0)), Err(Refused::TooLong));
    assert_eq!(draft.take().as_str(), "");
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
    assert_eq!(field.ivars().draft.borrow().state(), before);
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
    let state = || field.ivars().draft.borrow().state();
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
            assert_eq!(field.ivars().draft.borrow().state(), live);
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
        let retired = field.ivars().draft.borrow().state();
        assert_ne!(retired.epoch, live.epoch);
        assert!(!retired.filled && !retired.shown);
        assert!(field.editable().is_none());
        field.keyDown(&key);
        assert_eq!(field.ivars().draft.borrow().state(), retired);
        let current = incoming.ivars().draft.borrow().state();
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
    let retired = field.ivars().draft.borrow().state();
    cover_screen(&inner, true);
    cover_screen(&inner, false);
    assert_eq!(field.ivars().draft.borrow().state(), retired);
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
    let returned = field.ivars().draft.borrow().state();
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
    let returned = field.ivars().draft.borrow().state();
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
