// Added for Kumochi: a held return submits once (docs/development/shell-nsh.md).
use super::*;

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
