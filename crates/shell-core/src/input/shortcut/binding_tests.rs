use kumochi_protocol::message::{ShortcutChord, ShortcutView};

use super::{Action, Binding, Feedback, Listener, Outcome, Target, Write};

const PAIR: u64 = 11;
const EDITOR: u64 = 7;

fn chord() -> ShortcutChord {
    ShortcutChord::new(1, Some(6)).unwrap()
}

fn captured() -> Binding {
    let mut binding = Binding::default();
    binding.authoritative(PAIR, ShortcutView::Default);
    let default = binding.route().serial;
    assert_eq!(binding.checked(default, Listener::Ready), None);
    assert!(binding.current(default, Target::Default));
    binding.act(EDITOR, Action::Capture);
    let capture = binding.route().serial;
    assert!(!binding.current(default, Target::Default));
    assert_eq!(binding.route().target, Target::Capture(EDITOR));
    assert_eq!(binding.checked(capture, Listener::Ready), None);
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
    assert_eq!(binding.checked(check - 1, Listener::Ready), None);
    let write = binding
        .checked(check, Listener::Ready)
        .expect("checked write");
    assert_eq!(write.pair(), PAIR);
    assert_eq!(write.value(), Some(chord()));
    assert_eq!(binding.route().target, Target::Off);
    binding.authoritative(PAIR, ShortcutView::Custom(chord()));
    binding.saved(PAIR + 1, write, Ok(ShortcutView::Custom(chord())));
    assert_eq!(binding.route().target, Target::Off);
    binding.saved(PAIR, write, Ok(ShortcutView::Custom(chord())));
    assert_eq!(binding.route().target, Target::Custom(chord()));
    binding.act(EDITOR, Action::Try);
    assert_eq!(binding.route().target, Target::Practice(EDITOR, chord()));
}

#[test]
fn a_refused_restore_does_not_write_or_rearm_from_a_late_success() {
    let mut binding = Binding::default();
    binding.authoritative(PAIR, ShortcutView::Custom(chord()));
    binding.act(EDITOR, Action::Restore);
    let check = binding.route();
    assert_eq!(
        check.target,
        Target::Check(EDITOR, crate::input::shortcut::DEFAULT)
    );
    assert_eq!(binding.checked(check.serial, Listener::Unavailable), None);
    assert_eq!(binding.checked(check.serial, Listener::Ready), None);
    binding.authoritative(PAIR, ShortcutView::Custom(chord()));
    assert_eq!(binding.route().target, Target::Off);
    assert_eq!(binding.feedback(), Some(Feedback::ListenerUnavailable));
    assert_eq!(binding.stored(), Some(ShortcutView::Custom(chord())));

    binding.act(EDITOR, Action::Restore);
    let write = binding
        .checked(binding.route().serial, Listener::Ready)
        .expect("fresh explicit restore");
    assert_eq!(write.value(), None);
    binding.saved(PAIR, write, Ok(ShortcutView::Default));
    assert_eq!(binding.route().target, Target::Default);
}

#[test]
fn shortcut_dialog_leaving_retires_queued_capture_and_checks_but_not_an_issued_write() {
    let mut binding = captured();
    binding.act(EDITOR, Action::Save);
    let checking = binding.route();
    binding.act(EDITOR, Action::Leave);
    assert_eq!(binding.checked(checking.serial, Listener::Ready), None);
    assert_eq!(binding.route().target, Target::Default);

    binding.act(EDITOR, Action::Capture);
    let capture = binding.route();
    assert_eq!(binding.checked(capture.serial, Listener::Ready), None);
    binding.act(EDITOR, Action::Leave);
    binding.captured(capture.serial, Outcome::Accepted(chord()));
    assert_eq!(binding.candidate(), None);

    binding.act(EDITOR, Action::Restore);
    let write = binding
        .checked(binding.route().serial, Listener::Ready)
        .unwrap();
    binding.act(EDITOR, Action::Leave);
    assert_eq!(binding.route().target, Target::Off);
    binding.saved(PAIR, write, Ok(ShortcutView::Default));
    assert_eq!(binding.candidate(), None);
    assert_eq!(binding.route().target, Target::Default);
}

#[test]
fn unverified_settings_never_authorize_fallback_and_late_writes_cannot_rebind() {
    let mut binding = captured();
    binding.act(EDITOR, Action::Save);
    let write: Write = binding
        .checked(binding.route().serial, Listener::Ready)
        .unwrap();
    binding.saved(PAIR, write, Err(ShortcutView::Unverified));
    assert_eq!(binding.route().target, Target::Off);
    assert_eq!(binding.feedback(), Some(Feedback::SaveFailed));
    binding.saved(PAIR, write, Ok(ShortcutView::Custom(chord())));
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
        assert_eq!(route.target, Target::Default);
        assert!(!binding.current(route.serial, route.target));
        assert_eq!(binding.checked(route.serial, Listener::Ready), None);
        assert!(binding.current(route.serial, route.target));
    }
}

/// A custom override equal to this platform's default, as a profile saved before the default
/// changed may hold, is the default: heard outside Settings, and practised as it. Mutation: read
/// it as a custom chord.
#[test]
fn a_custom_override_equal_to_the_default_is_the_default() {
    let mut binding = Binding::default();
    binding.authoritative(PAIR, ShortcutView::Custom(crate::input::shortcut::DEFAULT));
    assert_eq!(binding.stored(), Some(ShortcutView::Default));
    assert_eq!(binding.route().target, Target::Default);
    binding.act(EDITOR, Action::Try);
    assert_eq!(
        binding.route().target,
        Target::Practice(EDITOR, crate::input::shortcut::DEFAULT)
    );
}

#[test]
fn entering_and_leaving_practice_cannot_clear_a_failed_write_fence() {
    let mut binding = captured();
    binding.act(EDITOR, Action::Save);
    let write = binding
        .checked(binding.route().serial, Listener::Ready)
        .unwrap();
    binding.not_sent(write);
    binding.act(EDITOR, Action::Try);
    binding.act(EDITOR, Action::Leave);
    assert_eq!(binding.route().target, Target::Off);
}

#[test]
fn a_restore_from_an_older_pair_cannot_save_on_its_replacement() {
    let mut binding = Binding::default();
    binding.authoritative(PAIR, ShortcutView::Custom(chord()));
    let stale = binding.route().serial;
    binding.disconnected();
    binding.authoritative(PAIR + 1, ShortcutView::Custom(chord()));
    let next = binding.route();
    binding.act_from(stale, EDITOR, Action::Restore);
    assert_eq!(binding.route(), next);
    assert_eq!(binding.checked(next.serial, Listener::Ready), None);
    assert_eq!(binding.stored(), Some(ShortcutView::Custom(chord())));
}

/// A saved custom chord is the one live route and the name every hint gives, from a fresh profile
/// view as from a save, and only once its listener checked it; an edit suspends it but keeps the
/// name, and Restore default hands both back. Mutations: leave a custom chord off; name the
/// default; call the route live before its check.
#[test]
fn a_saved_custom_chord_is_live_until_the_default_is_restored() {
    use crate::input::shortcut::DEFAULT;

    let mut binding = Binding::default();
    assert_eq!(binding.named(), Some(DEFAULT));
    binding.authoritative(PAIR, ShortcutView::Custom(chord()));
    let custom = binding.route();
    assert_eq!(custom.target, Target::Custom(chord()));
    assert_eq!(binding.named(), Some(chord()));
    assert!(!binding.live(custom.serial), "unchecked");
    assert_eq!(binding.checked(custom.serial, Listener::Ready), None);
    assert!(binding.live(custom.serial));

    binding.act(EDITOR, Action::Try);
    let practice = binding.route().serial;
    assert_eq!(binding.checked(practice, Listener::Ready), None);
    assert!(!binding.live(custom.serial) && !binding.live(practice));
    assert_eq!(binding.named(), Some(chord()));
    binding.act(EDITOR, Action::Leave);
    assert_eq!(binding.route().target, Target::Custom(chord()));
    assert!(
        binding.route().serial > custom.serial,
        "a new route each time"
    );

    binding.act(EDITOR, Action::Restore);
    let check = binding.route().serial;
    let write = binding.checked(check, Listener::Ready).expect("checked");
    assert_eq!(
        binding.named(),
        Some(chord()),
        "not restored until it is saved"
    );
    binding.saved(PAIR, write, Ok(ShortcutView::Default));
    assert_eq!(binding.route().target, Target::Default);
    assert_eq!(binding.named(), Some(DEFAULT));
}

/// A custom listener that can't start says so and stays off, as a lost default does. Mutation:
/// drop the feedback for a custom route.
#[test]
fn a_custom_listener_that_cannot_start_is_reported() {
    let mut binding = Binding::default();
    binding.authoritative(PAIR, ShortcutView::Custom(chord()));
    let route = binding.route();
    assert_eq!(binding.checked(route.serial, Listener::Unavailable), None);
    assert_eq!(binding.feedback(), Some(Feedback::ListenerUnavailable));
    assert!(!binding.live(route.serial));
}

/// A stored chord this platform can't use falls back to the default, in the route and the name.
/// Mutation: keep the last name.
#[test]
fn an_unusable_saved_chord_falls_back_to_the_default() {
    let mut binding = Binding::default();
    binding.authoritative(PAIR, ShortcutView::Custom(chord()));
    binding.authoritative(PAIR, ShortcutView::Invalid);
    assert_eq!(binding.route().target, Target::Default);
    assert_eq!(binding.named(), Some(crate::input::shortcut::DEFAULT));
    assert_eq!(binding.stored(), Some(ShortcutView::Invalid));
}

/// A saved chord whose function key this platform's keyboards can't send, as a profile from
/// another system may hold, is unusable here. Mutation: allow every portable chord.
#[test]
fn a_function_key_this_platform_cannot_send_is_unusable() {
    let saved = |n| ShortcutView::Custom(ShortcutChord::new(1, Some(n)).unwrap());
    assert_eq!(super::platform_view(saved(20), 20), saved(20));
    assert_eq!(super::platform_view(saved(21), 20), ShortcutView::Invalid);
    assert_eq!(super::platform_view(saved(24), 24), saved(24));
}

/// No hint names a chord the keys refuse, one from a profile that can't be read, or one whose save
/// is unconfirmed, even after the editor is left, until it can be heard again. Mutations: name a
/// refused chord; name an unverified one; name an unconfirmed one.
#[test]
fn a_chord_that_cannot_be_heard_is_not_named() {
    let mut binding = Binding::default();
    binding.authoritative(PAIR, ShortcutView::Custom(chord()));
    assert_eq!(binding.named(), Some(chord()));
    let serial = binding.route().serial;
    assert_eq!(binding.checked(serial, Listener::Unavailable), None);
    assert_eq!(binding.named(), None);
    binding.authoritative(PAIR + 1, ShortcutView::Custom(chord()));
    assert_eq!(binding.named(), Some(chord()));
    binding.authoritative(PAIR + 2, ShortcutView::Unverified);
    assert_eq!(binding.named(), None);

    let mut binding = captured();
    binding.act(EDITOR, Action::Save);
    let check = binding.route().serial;
    let write = binding.checked(check, Listener::Ready).expect("a write");
    binding.not_sent(write);
    binding.act(EDITOR, Action::Capture);
    binding.act(EDITOR, Action::Leave);
    assert_eq!(binding.route().target, Target::Off);
    assert_eq!(binding.named(), None);
}

/// A lost pair keeps the chord it last confirmed, on a new route its listener must check, until a
/// new pair's own view or a close; an edit under way ends, and nothing can start one. The kept
/// route may start nothing itself. Mutations: call it live; go off with the pair; hear the default; hear an unsaved chord; stay live past a close.
#[test]
fn a_lost_pair_keeps_its_confirmed_chord_live_until_a_new_view_or_a_close() {
    let live = |view| match view {
        ShortcutView::Custom(chord) => Target::Custom(chord),
        _ => Target::Default,
    };
    for view in [ShortcutView::Default, ShortcutView::Custom(chord())] {
        for edit in [None, Some(Action::Try), Some(Action::Capture)] {
            let mut binding = Binding::default();
            binding.authoritative(PAIR, view);
            if let Some(action) = edit {
                binding.act(EDITOR, action);
            }
            let before = binding.route().serial;
            binding.disconnected();
            let lost = binding.route();
            assert_eq!(lost.target, live(view), "{view:?} {edit:?}");
            assert!(lost.serial > before);
            assert_eq!(binding.checked(lost.serial, Listener::Ready), None);
            assert!(binding.current(lost.serial, lost.target));
            assert!(!binding.live(lost.serial), "heard, but starts nothing");
            assert_eq!(binding.stored(), None, "no saved view to edit");
            binding.act(EDITOR, Action::Capture);
            binding.disconnected();
            assert_eq!(binding.route(), lost, "a second loss changes nothing");

            let changed = ShortcutChord::new(1, Some(7)).unwrap();
            binding.authoritative(PAIR + 1, ShortcutView::Custom(changed));
            let next = binding.route();
            assert_eq!(next.target, Target::Custom(changed));
            assert!(next.serial > lost.serial);
            binding.disconnected();
            binding.close();
            assert_eq!(binding.route().target, Target::Off);
        }
    }

    let mut writing = captured();
    writing.act(EDITOR, Action::Save);
    let check = writing.route().serial;
    assert!(writing.checked(check, Listener::Ready).is_some());
    writing.disconnected();
    assert_eq!(
        writing.route().target,
        Target::Default,
        "the last confirmed"
    );
}

/// A loss makes nothing live that wasn't: no pair yet, a profile that can't be read, or a save that
/// was never sent. Mutation: hear the chord a hint would name.
#[test]
fn a_lost_pair_arms_no_chord_that_was_not_confirmed() {
    let mut binding = Binding::default();
    binding.disconnected();
    assert_eq!(binding.route().target, Target::Off);
    binding.authoritative(PAIR, ShortcutView::Unverified);
    binding.disconnected();
    assert_eq!(binding.route().target, Target::Off);

    let mut binding = captured();
    binding.act(EDITOR, Action::Save);
    let check = binding.route().serial;
    let write = binding.checked(check, Listener::Ready).expect("a write");
    binding.not_sent(write);
    binding.disconnected();
    assert_eq!(binding.route().target, Target::Off);
}
