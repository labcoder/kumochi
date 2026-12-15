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
