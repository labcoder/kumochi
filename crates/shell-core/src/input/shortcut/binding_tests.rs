use kumochi_protocol::message::{ShortcutChord, ShortcutView};

use super::{
    binding::{Action, Binding, Feedback, Target, Write},
    capture::Outcome,
};

const PAIR: u64 = 11;
const EDITOR: u64 = 7;

fn chord() -> ShortcutChord {
    ShortcutChord::new(1, Some(6)).unwrap()
}

fn captured() -> Binding {
    let mut binding = Binding::default();
    binding.authoritative(PAIR, ShortcutView::Default);
    let default = binding.route().serial;
    assert_eq!(binding.checked(default, true), None);
    assert!(binding.current(default, Target::Live(ShortcutChord::DEFAULT)));
    binding.act(EDITOR, Action::Capture);
    let capture = binding.route().serial;
    assert!(!binding.current(default, Target::Live(ShortcutChord::DEFAULT)));
    assert_eq!(binding.route().target, Target::Capture(EDITOR));
    assert_eq!(binding.checked(capture, true), None);
    binding.captured(capture, Outcome::Accepted(chord()));
    assert_eq!(binding.candidate(), Some(chord()));
    assert_eq!(binding.route().target, Target::Off);
    binding
}

#[test]
fn shortcut_persistence_requires_a_current_listener_check_and_a_matching_answer() {
    let mut binding = captured();
    binding.act(EDITOR, Action::Save);
    let check = binding.route().serial;
    assert_eq!(binding.route().target, Target::Check(EDITOR, chord()));
    assert_eq!(binding.checked(check - 1, true), None);
    let write = binding.checked(check, true).expect("checked write");
    assert_eq!(write.pair(), PAIR);
    assert_eq!(write.value(), Some(chord()));
    assert_eq!(binding.route().target, Target::Off);
    binding.authoritative(PAIR, ShortcutView::Custom(chord()));
    binding.saved(PAIR + 1, write, false, ShortcutView::Custom(chord()));
    assert_eq!(binding.route().target, Target::Off);
    binding.saved(PAIR, write, false, ShortcutView::Custom(chord()));
    let live = binding.route();
    assert_eq!(live.target, Target::Live(chord()));
    assert!(!binding.current(live.serial, live.target));
    assert_eq!(binding.checked(live.serial, true), None);
    assert!(binding.current(live.serial, live.target));
    binding.act(EDITOR, Action::Try);
    assert!(!binding.current(live.serial, live.target));
    assert_eq!(binding.route().target, Target::Practice(EDITOR, chord()));
}

#[test]
fn a_refused_restore_does_not_write_or_rearm_from_a_late_success() {
    let mut binding = Binding::default();
    binding.authoritative(PAIR, ShortcutView::Custom(chord()));
    binding.act(EDITOR, Action::Restore);
    let check = binding.route();
    assert_eq!(check.target, Target::Check(EDITOR, ShortcutChord::DEFAULT));
    assert_eq!(binding.checked(check.serial, false), None);
    assert_eq!(binding.checked(check.serial, true), None);
    binding.authoritative(PAIR, ShortcutView::Custom(chord()));
    assert_eq!(binding.route().target, Target::Off);
    assert_eq!(binding.feedback(), Some(Feedback::ListenerUnavailable));
    assert_eq!(binding.stored(), Some(ShortcutView::Custom(chord())));

    binding.act(EDITOR, Action::Restore);
    let write = binding
        .checked(binding.route().serial, true)
        .expect("fresh explicit restore");
    assert_eq!(write.value(), None);
    binding.saved(PAIR, write, false, ShortcutView::Default);
    assert_eq!(binding.route().target, Target::Live(ShortcutChord::DEFAULT));
}

#[test]
fn shortcut_dialog_leaving_retires_queued_capture_and_checks_but_not_an_issued_write() {
    let mut binding = captured();
    binding.act(EDITOR, Action::Save);
    let checking = binding.route();
    binding.act(EDITOR, Action::Leave);
    assert_eq!(binding.checked(checking.serial, true), None);
    assert_eq!(binding.route().target, Target::Live(ShortcutChord::DEFAULT));

    binding.act(EDITOR, Action::Capture);
    let capture = binding.route();
    assert_eq!(binding.checked(capture.serial, true), None);
    binding.act(EDITOR, Action::Leave);
    binding.captured(capture.serial, Outcome::Accepted(chord()));
    assert_eq!(binding.candidate(), None);

    binding.act(EDITOR, Action::Restore);
    let write = binding.checked(binding.route().serial, true).unwrap();
    binding.act(EDITOR, Action::Leave);
    assert_eq!(binding.route().target, Target::Off);
    binding.saved(PAIR, write, false, ShortcutView::Default);
    assert_eq!(binding.candidate(), None);
    assert_eq!(binding.route().target, Target::Live(ShortcutChord::DEFAULT));
}

#[test]
fn unverified_settings_never_authorize_fallback_and_late_writes_cannot_rebind() {
    let mut binding = captured();
    binding.act(EDITOR, Action::Save);
    let write: Write = binding.checked(binding.route().serial, true).unwrap();
    binding.saved(PAIR, write, true, ShortcutView::Unverified);
    assert_eq!(binding.route().target, Target::Off);
    assert_eq!(binding.feedback(), Some(Feedback::SaveFailed));
    binding.saved(PAIR, write, false, ShortcutView::Custom(chord()));
    assert_eq!(binding.route().target, Target::Off);
    binding.disconnected();
    binding.authoritative(PAIR + 1, ShortcutView::Unverified);
    assert_eq!(binding.route().target, Target::Off);
    assert_eq!(binding.stored(), Some(ShortcutView::Unverified));
    binding.act(EDITOR, Action::Try);
    assert_eq!(binding.route().target, Target::Off);
}

#[test]
fn readable_profiles_with_missing_or_unsupported_old_values_use_the_default() {
    for view in [ShortcutView::Default, ShortcutView::Invalid] {
        let mut binding = Binding::default();
        binding.authoritative(PAIR, view);
        let route = binding.route();
        assert_eq!(route.target, Target::Live(ShortcutChord::DEFAULT));
        assert!(!binding.current(route.serial, route.target));
        assert_eq!(binding.checked(route.serial, true), None);
        assert!(binding.current(route.serial, route.target));
    }
}
