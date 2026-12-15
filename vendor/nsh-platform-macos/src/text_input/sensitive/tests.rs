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
    assert_eq!(draft.fill("🐙x", Some(4)), Err(Refused::TooLong));
    assert_eq!(draft.state(), selected);
    assert_eq!(draft.selection(), (1, 3));
    assert_eq!(draft.display().to_string(), "a🐙z");
    draft.fill("XY", Some(4)).unwrap();
    assert!(!draft.matches(selected.epoch));
    let pasted = draft.state();
    assert!(pasted.filled && !pasted.shown);
    assert_eq!(draft.selection(), (3, 3));
    assert_eq!(draft.display().to_string(), "••••");
    draft.show(true);
    assert!(!draft.matches(pasted.epoch));
    let before_take = draft.state();
    let taken = draft.take();
    assert_eq!(taken.as_str(), "aXYz");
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
    draft.move_by("ArrowLeft", NSEventModifierFlags::empty(), None);
    assert_eq!(draft.selection(), (1, 1));
    assert!(!draft.matches(revealed.epoch));
    let caret = draft.state();
    draft.move_by("Delete", NSEventModifierFlags::empty(), None);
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
    draft.type_text(&NSString::from_str("A🐙"), Some(2));
    assert!(!draft.state().filled);
    draft.type_text(&NSString::from_str("A🐙"), Some(3));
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
