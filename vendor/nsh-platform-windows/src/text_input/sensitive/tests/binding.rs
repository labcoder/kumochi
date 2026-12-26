use std::sync::{
    Arc, Weak as Lease,
    atomic::{AtomicU64, Ordering},
};

use super::*;
use crate::input::PointerKind;

struct Owner {
    host: Cell<bool>,
    live: Cell<bool>,
    epoch: Arc<AtomicU64>,
    receipt: RefCell<Option<(u64, Lease<()>, Arc<()>)>>,
    intent: Cell<Option<SensitiveState>>,
    eligible: Cell<bool>,
    accept: Cell<bool>,
    submission: Cell<Option<Ticket>>,
    capturing: Cell<Option<Box<dyn FnOnce()>>>,
}

fn bound(s: &Rc<Surface>) -> (NshView, NshView, Rc<Owner>) {
    row(s, false)
}

fn row(s: &Rc<Surface>, hidden: bool) -> (NshView, NshView, Rc<Owner>) {
    s.record_events();
    let (field, _) = mount_input(
        s,
        161,
        ROOT_ID,
        InputConfig {
            editable: false,
            submit_behavior: Some(nsh_core::SubmitBehavior::Submit),
            ..sensitive_config(None)
        },
    );
    s.root.state_mut().frame = Bounds::new(Point::default(), Size::new(Points(300.), Points(80.)));
    container(s, 163);
    let wrapper = s.view(163).unwrap();
    wrapper.state_mut().props.focusable = Some(false);
    wrapper.state_mut().style.hidden = hidden;
    wrapper.state_mut().frame = Bounds::new(
        Point::new(Points(90.), Points(0.)),
        Size::new(Points(80.), Points(32.)),
    );
    container(s, 162);
    let button = s.view(162).unwrap();
    button.insert_before(&wrapper, None);
    for view in [&field, &button] {
        view.state_mut().frame = Bounds::new(Point::default(), Size::new(Points(80.), Points(32.)));
    }
    button.state_mut().events.set(EventKind::Press, true);
    button.state_mut().props.accessibility.state.pressed = Some(nsh_core::Checked::False);
    container(s, 167);
    let wrapper = s.view(167).unwrap();
    wrapper.state_mut().props.focusable = Some(false);
    wrapper.state_mut().style.hidden = hidden;
    wrapper.state_mut().frame = Bounds::new(
        Point::new(Points(210.), Points(0.)),
        Size::new(Points(80.), Points(32.)),
    );
    container(s, 166);
    let submit = s.view(166).unwrap();
    submit.insert_before(&wrapper, None);
    submit.state_mut().frame = button.state().frame;
    submit.state_mut().events.set(EventKind::Press, !hidden);
    submit.state_mut().props.accessibility.state.disabled = hidden;
    let owner = Rc::new(Owner {
        host: Cell::new(true),
        live: Cell::new(true),
        epoch: Arc::default(),
        receipt: RefCell::default(),
        intent: Cell::default(),
        eligible: Cell::new(true),
        accept: Cell::new(true),
        submission: Cell::default(),
        capturing: Cell::default(),
    });
    let first = heard(s, &mut Log::new(), 161);
    let (host, live, paste, eye) = (owner.clone(), owner.clone(), owner.clone(), owner.clone());
    let (eligible, submit) = (owner.clone(), owner.clone());
    crate::presenting::run_for(Rc::downgrade(s), || {
        crate::bind_sensitive(
            ticket(161, first),
            (162, owner.epoch.clone()),
            (
                166,
                move || eligible.eligible.get() && eligible.submission.get().is_none(),
                move |ticket| {
                    if !submit.accept.get() || submit.submission.get().is_some() {
                        return false;
                    }
                    submit.submission.set(Some(ticket));
                    true
                },
            ),
            move |_| host.host.get(),
            move || live.live.get(),
            move |epoch, selection| {
                if let Some(check) = paste.capturing.take() {
                    check();
                }
                let pending = Arc::new(());
                let weak = Arc::downgrade(&pending);
                paste.receipt.replace(Some((epoch, selection, pending)));
                Some(weak)
            },
            move |state| {
                if !eye.accept.get() {
                    return false;
                }
                eye.intent.set(Some(state));
                true
            },
        )
        .unwrap();
    });
    config(
        s,
        &field,
        &InputConfig {
            submit_behavior: Some(nsh_core::SubmitBehavior::Submit),
            ..sensitive_config(None)
        },
    );
    focus(&field);
    s.take_events();
    (field, button, owner)
}

#[test]
fn take_into_keeps_the_visit_but_spends_the_ticket_even_on_overflow() {
    let s = Surface::new(Default::default());
    let (field, _, _owner) = bound(&s);
    let input = input_of(&field).unwrap();
    let initial = input.sensitive.get().unwrap();
    assert_ne!(initial.visit, 0);
    for size in [5, 4, 3] {
        draft(&s, " é ");
        let edited = heard(&s, &mut Log::new(), 161);
        assert_eq!(edited.visit, initial.visit);
        let ticket = ticket(161, edited);
        let mut bytes = vec![7; size];
        let (took, empty) = WindowsEditors
            .take_into_if(ticket, &mut bytes, &|| true)
            .unwrap();
        assert_eq!(initial.visit, empty.visit);
        assert!(!empty.filled && !empty.shown);
        assert_eq!(input.send(EM_CANUNDO, 0, 0).0.0, 0);
        if size < 4 {
            assert_eq!(took, Took::TooLong);
            assert_eq!(bytes, [0; 3]);
        } else {
            assert_eq!(took, Took::Draft { len: 4 });
            assert_eq!(&bytes[..4], " é ".as_bytes());
            assert!(bytes[4..].iter().all(|b| *b == 7));
        }
        assert_eq!(
            WindowsEditors.take_into_if(ticket, &mut bytes, &|| true),
            Err(Refused::Stale)
        );
    }
    blur_all(&s);
}

#[test]
fn take_into_refuses_composition_and_wipes_on_revocation_or_failed_clear() {
    let s = Surface::new(Default::default());
    let (field, _, _owner) = bound(&s);
    let input = input_of(&field).unwrap();
    draft(&s, MARKER);
    let edited = heard(&s, &mut Log::new(), 161);
    let t = ticket(161, edited);
    let mut bytes = [7; 9];
    input.composing.set(Some((0, 1)));
    assert_eq!(
        WindowsEditors.take_into_if(t, &mut bytes, &|| true),
        Err(Refused::Stale)
    );
    input.composing.set(None);
    assert_eq!(
        WindowsEditors.take_into_if(t, &mut bytes, &|| false),
        Err(Refused::Stale)
    );
    assert_eq!(bytes, [7; 9]);
    let once = Cell::new(true);
    assert_eq!(
        WindowsEditors.take_into_if(t, &mut bytes, &|| once.replace(false)),
        Err(Refused::Stale)
    );
    assert_eq!(bytes, [0; 9]);
    assert_eq!(input.sensitive.get(), Some(edited));
    crate::richedit::fail_next_set_text();
    bytes.fill(7);
    assert_eq!(
        WindowsEditors.take_into_if(t, &mut bytes, &|| true),
        Err(Refused::Stale)
    );
    assert_eq!(bytes, [0; 9]);
    let events = s.take_events();
    let [(161, EventKind::SensitiveChange, report)] = events.as_slice() else {
        panic!("one editor retirement");
    };
    let lost = SensitiveState::from_payload(report).unwrap();
    assert!(!lost.filled && !lost.shown);
    assert_ne!(lost.visit, edited.visit);
    assert_ne!(lost.epoch, edited.epoch);
    assert_eq!(input.sensitive.get(), Some(lost));
    assert!(input.admission.borrow().is_none());
    assert!(input.editor.borrow().is_none());
    blur_all(&s);
}

#[test]
fn invalid_units_never_write_a_prefix_or_a_replacement_character() {
    let mut bytes = [7; 8];
    assert_eq!(write_draft(&[65, 0xd800], &mut bytes), Err(Refused::Stale));
    assert_eq!(bytes, [7; 8]);
    assert_eq!(
        write_draft(&[13, 0xd83d, 0xde03], &mut bytes),
        Ok(Took::Draft { len: 5 })
    );
    assert_eq!(&bytes[..5], "\n😃".as_bytes());
}

#[test]
fn a_retired_mount_cannot_follow_a_new_editor_in_the_same_window() {
    let s = Surface::new(Default::default());
    let (field, eye, old) = bound(&s);
    let input = input_of(&field).unwrap();
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    old.epoch.store(first.epoch, Ordering::Release);
    let shown = WindowsEditors
        .show_if(ticket(161, first), true, &|| true)
        .unwrap();
    paste(&s, &field, &input);
    let (_, selection, _pending) = old.receipt.take().unwrap();
    assert_eq!(selection.strong_count(), 1);
    s.take_events();
    retire_within(&s, &s.root);
    assert_eq!(input.with_editor(Editor::is_empty), Some(true));
    assert!(!input.sensitive.get().unwrap().shown);
    assert_eq!(selection.strong_count(), 0);
    assert_eq!(focused(&s), None);
    paste(&s, &field, &input);
    assert!(old.receipt.borrow().is_none());
    assert!(!crate::access::activate(&s, &eye));
    assert!(!crate::access::activate(&s, &s.view(166).unwrap()));
    sync(&s);
    assert!(!live(&s, &field));
    assert!(s.take_events().is_empty());
    old.live.set(false);
    mount(
        &s,
        [161, 162, 163, 166, 167].map(|id| MountItem::Delete { id }),
    );
    let (fresh, _, next) = bound(&s);
    let editor = input_of(&fresh).unwrap();
    let empty = editor.sensitive.get().unwrap();
    assert!(!empty.shown && !empty.filled && empty.epoch > shown.epoch);
    assert!(matches!(
        WindowsEditors.read_fixture(ticket(161, shown), Some(&|| true)),
        Err(Refused::Stale)
    ));
    assert!(!crate::access::activate(&s, &eye));
    paste(&s, &fresh, &editor);
    let (epoch, lease, pending) = next.receipt.take().unwrap();
    assert_eq!(epoch, empty.epoch);
    let filled = WindowsEditors
        .fill_if(
            ticket(161, empty),
            &SensitiveText::new("fresh".into()),
            &|| lease.strong_count() == 1,
        )
        .unwrap();
    drop(pending);
    assert!(crate::access::activate(&s, &s.view(166).unwrap()));
    let accepted = next.submission.take().unwrap();
    assert_eq!(accepted, ticket(161, filled));
    assert!(
        WindowsEditors
            .read_fixture(accepted, Some(&|| true))
            .unwrap()
            .0
            .as_str()
            == "fresh"
    );
    assert_eq!(old.submission.get(), None);
    blur_all(&s);
}

#[test]
fn an_empty_row_binds_before_its_eye_becomes_visible() {
    let s = Surface::new(Default::default());
    let (field, eye, owner) = row(&s, true);
    let input = input_of(&field).unwrap();
    paste(&s, &field, &input);
    let (epoch, selection, pending) = owner.receipt.take().unwrap();
    let state = WindowsEditors
        .fill_if(
            Ticket { node: 161, epoch },
            &SensitiveText::new(MARKER.into()),
            &|| selection.strong_count() == 1,
        )
        .unwrap();
    drop(pending);
    owner.epoch.store(state.epoch, Ordering::Release);
    assert!(!crate::access::activate(&s, &eye));
    assert_eq!(owner.intent.take(), None);
    eye.parent_view().unwrap().state_mut().style.hidden = false;
    assert!(crate::access::activate(&s, &eye));
    assert_eq!(owner.intent.take(), Some(state));
    blur_all(&s);
}

#[test]
fn a_mounted_eye_in_another_root_cannot_bind() {
    use crate::app_window::{root_view, selection_fixture_window};
    let s = Surface::new(Default::default());
    s.record_events();
    mount_input(
        &s,
        161,
        ROOT_ID,
        InputConfig {
            editable: false,
            ..sensitive_config(None)
        },
    );
    let state = heard(&s, &mut Log::new(), 161);
    selection_fixture_window(&s, 164);
    container(&s, 162);
    container(&s, 166);
    s.view(162)
        .unwrap()
        .insert_before(&root_view(&s, 164).unwrap(), None);
    crate::presenting::run_for(Rc::downgrade(&s), || {
        assert_eq!(
            crate::bind_sensitive(
                ticket(161, state),
                (162, Arc::default()),
                (166, || true, |_| false),
                |_| true,
                || true,
                |_, _| None,
                |_| false
            ),
            Err(Refused::Stale)
        );
    });
    s.windows.borrow_mut().clear();
}

fn point_at(s: &Rc<Surface>, x: f32, kind: PointerKind) {
    crate::input::pointer(
        s,
        crate::input::PointerEvent {
            kind,
            x,
            y: 10.,
            button: 0,
            buttons: u8::from(kind == PointerKind::Down),
            pointer: 1,
            touch: false,
            pen: false,
            time: 0.,
            clicks: 1,
            modifiers: Modifiers::default(),
        },
    );
}

#[test]
fn submit_down_during_a_queued_paste_is_spent_even_if_it_drains_before_up() {
    let s = Surface::new(Default::default());
    let (field, _, owner) = bound(&s);
    draft(&s, MARKER);
    set_selection(&field, 0, 5);
    let old = heard(&s, &mut Log::new(), 161);
    super::super::super::context_menu(&s, &field, None);
    crate::chrome::pending_paste(&s)(&s);
    assert_eq!(
        s.take_events(),
        [(161, EventKind::PasteRequest, EventPayload::None)]
    );
    point_at(&s, 220., PointerKind::Down);
    assert_eq!(focused(&s).as_ref(), Some(&field));
    let (epoch, lease, pending) = owner.receipt.take().unwrap();
    assert_eq!(epoch, old.epoch);
    assert_eq!(lease.strong_count(), 1);
    assert!(matches!(
        WindowsEditors.read_fixture(ticket(161, old), Some(&|| true)),
        Err(Refused::Stale)
    ));
    let filled = WindowsEditors
        .fill_if(ticket(161, old), &SensitiveText::new("b".into()), &|| {
            lease.strong_count() == 1
        })
        .unwrap();
    drop(pending);
    point_at(&s, 220., PointerKind::Up);
    assert!(s.take_events().is_empty());
    assert_eq!(owner.submission.get(), None);
    assert!(matches!(
        WindowsEditors.read_fixture(ticket(161, old), Some(&|| true)),
        Err(Refused::Stale)
    ));
    point_at(&s, 220., PointerKind::Down);
    assert_eq!(owner.submission.get(), None);
    point_at(&s, 220., PointerKind::Up);
    assert!(matches!(
        s.take_events().as_slice(),
        [(166, EventKind::Press, EventPayload::Press(_))]
    ));
    let submitted = owner.submission.take().unwrap();
    assert_eq!(submitted, ticket(161, filled));
    let (taken, empty) = WindowsEditors
        .read_fixture(submitted, Some(&|| true))
        .unwrap();
    assert!(taken.as_str() == "b");
    assert!(!empty.filled);
    blur_all(&s);
}

#[test]
fn a_paste_during_a_held_press_cancels_it_even_without_a_new_epoch() {
    let s = Surface::new(Default::default());
    let (field, _, owner) = bound(&s);
    let submit = s.view(166).unwrap();
    assert!(!crate::access::activate(&s, &submit));
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    point_at(&s, 220., PointerKind::Down);
    let during = s.clone();
    owner.capturing.set(Some(Box::new(move || {
        assert!(!crate::access::activate(&during, &submit));
    })));
    paste(&s, &field, &input_of(&field).unwrap());
    assert!(owner.capturing.take().is_none());
    assert_eq!(
        s.take_events(),
        [(161, EventKind::PasteRequest, EventPayload::None)]
    );
    let (epoch, _, pending) = owner.receipt.take().unwrap();
    assert_eq!(first.epoch, epoch);
    drop(pending);
    point_at(&s, 220., PointerKind::Up);
    assert_eq!(owner.submission.get(), None);
    assert!(s.take_events().is_empty());
    assert!(crate::access::activate(&s, &s.view(166).unwrap()));
    assert_eq!(owner.submission.take(), Some(ticket(161, first)));
    blur_all(&s);
}

#[test]
fn an_accepted_submit_blocks_a_queued_show_and_a_new_paste() {
    let s = Surface::new(Default::default());
    let (field, eye, owner) = bound(&s);
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(first.epoch, Ordering::Release);
    assert!(crate::access::activate(&s, &eye));
    let original = owner.intent.take().unwrap();
    assert!(crate::access::activate(&s, &s.view(166).unwrap()));
    assert_eq!(owner.submission.get(), Some(ticket(161, first)));
    s.take_events();
    assert_eq!(
        WindowsEditors.show_if(ticket(161, original), true, &|| true),
        Err(Refused::Stale)
    );
    assert!(!crate::access::activate(&s, &eye));
    paste(&s, &field, &input_of(&field).unwrap());
    assert!(owner.receipt.borrow().is_none());
    assert!(s.take_events().is_empty());
    let submitted = owner.submission.take().unwrap();
    let (taken, _) = WindowsEditors
        .read_fixture(submitted, Some(&|| true))
        .unwrap();
    assert!(taken.as_str() == MARKER);
    blur_all(&s);
}

#[test]
fn submit_never_retargets_a_held_or_denied_press() {
    let s = Surface::new(Default::default());
    let (field, _, owner) = bound(&s);
    draft(&s, "a");
    let a = heard(&s, &mut Log::new(), 161);
    point_at(&s, 220., PointerKind::Down);
    draft(&s, "b");
    let b = heard(&s, &mut Log::new(), 161);
    assert!(b.epoch > a.epoch);
    point_at(&s, 220., PointerKind::Up);
    assert!(s.take_events().is_empty());
    assert_eq!(owner.submission.get(), None);
    owner.eligible.set(false);
    point_at(&s, 220., PointerKind::Down);
    owner.eligible.set(true);
    point_at(&s, 220., PointerKind::Up);
    point_at(&s, 220., PointerKind::Down);
    point_at(&s, 220., PointerKind::Cancel);
    point_at(&s, 220., PointerKind::Up);
    point_at(&s, 220., PointerKind::Down);
    point_at(&s, 10., PointerKind::Up);
    point_at(&s, 220., PointerKind::Down);
    owner.host.set(false);
    point_at(&s, 220., PointerKind::Up);
    owner.host.set(true);
    assert!(s.take_events().is_empty());
    assert_eq!(owner.submission.get(), None);
    assert_eq!(focused(&s), Some(field));
    point_at(&s, 220., PointerKind::Down);
    point_at(&s, 220., PointerKind::Up);
    assert_eq!(owner.submission.take(), Some(ticket(161, b)));
    assert!(matches!(
        s.take_events().as_slice(),
        [(166, EventKind::Press, EventPayload::Press(_))]
    ));
    blur_all(&s);
}

#[test]
fn submitting_a_shown_draft_masks_before_the_wake_and_spends_the_new_ticket() {
    for trigger in ["return", "pointer", "access"] {
        let s = Surface::new(Default::default());
        let (_, eye, owner) = bound(&s);
        draft(&s, MARKER);
        let first = heard(&s, &mut Log::new(), 161);
        owner.epoch.store(first.epoch, Ordering::Release);
        let shown = WindowsEditors
            .show_if(ticket(161, first), true, &|| true)
            .unwrap();
        owner.epoch.store(shown.epoch, Ordering::Release);
        eye.state_mut().props.accessibility.state.pressed = Some(nsh_core::Checked::True);
        match trigger {
            "pointer" => {
                point_at(&s, 220., PointerKind::Down);
                point_at(&s, 220., PointerKind::Up);
            }
            "access" => assert!(crate::access::activate(&s, &s.view(166).unwrap())),
            _ => {
                for down in [true, false] {
                    crate::input::dispatch_key(
                        &s,
                        key(VK_RETURN.0, down),
                        crate::input::KeyOrigin::Native,
                    );
                }
            }
        }
        let accepted = owner.submission.get().unwrap();
        let log = s.take_events();
        let hidden = crate::access::activate(&s, &eye);
        let (taken, empty) = WindowsEditors
            .read_fixture(accepted, Some(&|| owner.submission.get() == Some(accepted)))
            .unwrap();
        assert!(taken.as_str() == MARKER);
        assert!(!hidden && !empty.shown && !empty.filled);
        assert!(s.take_events().is_empty());
        assert_eq!(owner.intent.get(), None);
        let [(161, EventKind::SensitiveChange, payload), (node, kind, _)] = log.as_slice() else {
            panic!("mask before submit")
        };
        let masked = SensitiveState::from_payload(payload).unwrap();
        assert!(masked.filled && !masked.shown && masked.epoch > shown.epoch);
        assert_eq!(accepted, ticket(161, masked));
        assert_eq!(
            (*node, *kind),
            if trigger == "return" {
                (161, EventKind::SubmitEditing)
            } else {
                (166, EventKind::Press)
            }
        );
        assert!(matches!(
            WindowsEditors.read_fixture(accepted, Some(&|| true)),
            Err(Refused::Stale)
        ));
        blur_all(&s);
    }
}

#[test]
fn a_masked_submit_cannot_take_an_edit_made_after_acceptance() {
    let s = Surface::new(Default::default());
    let (_, _, owner) = bound(&s);
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(first.epoch, Ordering::Release);
    let shown = WindowsEditors
        .show_if(ticket(161, first), true, &|| true)
        .unwrap();
    assert!(crate::access::activate(&s, &s.view(166).unwrap()));
    let original = owner.submission.take().unwrap();
    assert!(original.epoch > shown.epoch);
    draft(&s, "b");
    let current = heard(&s, &mut Log::new(), 161);
    assert!(current.filled && !current.shown && current.epoch > original.epoch);
    assert!(matches!(
        WindowsEditors.read_fixture(original, Some(&|| true)),
        Err(Refused::Stale)
    ));
    assert!(crate::access::activate(&s, &s.view(166).unwrap()));
    let fresh = owner.submission.take().unwrap();
    assert_eq!(fresh, ticket(161, current));
    assert!(
        WindowsEditors
            .read_fixture(fresh, Some(&|| true))
            .unwrap()
            .0
            .as_str()
            == "zq7Kxb"
    );
    blur_all(&s);
}

#[test]
fn return_and_accessible_submit_share_one_post_mask_receipt() {
    let s = Surface::new(Default::default());
    let (field, _, owner) = bound(&s);
    let submit = s.view(166).unwrap();
    let enter = || {
        for down in [true, false] {
            crate::input::dispatch_key(&s, key(VK_RETURN.0, down), crate::input::KeyOrigin::Native);
        }
    };
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(first.epoch, Ordering::Release);
    let shown = WindowsEditors
        .show_if(ticket(161, first), true, &|| true)
        .unwrap();
    enter();
    let mut log = Log::new();
    let masked = heard(&s, &mut log, 161);
    assert!(masked.filled && !masked.shown && masked.epoch > shown.epoch);
    assert_eq!(owner.submission.get(), Some(ticket(161, masked)));
    assert!(
        matches!(log.as_slice(), [(161, EventKind::SensitiveChange, _), (161, EventKind::SubmitEditing, EventPayload::Text { text, count: 0, stamp: 0, splice: None })] if text.is_empty())
    );
    assert!(!crate::access::activate(&s, &submit));
    enter();
    assert!(s.take_events().is_empty());
    assert_eq!(owner.submission.take(), Some(ticket(161, masked)));
    assert_eq!(focused(&s), Some(field));
    owner.accept.set(false);
    assert!(!crate::access::activate(&s, &submit));
    assert!(s.take_events().is_empty());
    owner.accept.set(true);
    assert!(crate::access::activate(&s, &submit));
    assert_eq!(
        s.take_events(),
        [(166, EventKind::Press, EventPayload::None)]
    );
    assert_eq!(owner.submission.take(), Some(ticket(161, masked)));
    blur_all(&s);
}

#[test]
fn submit_keyboard_and_uia_require_an_available_original_button() {
    let s = Surface::new(Default::default());
    let (_, eye, owner) = row(&s, true);
    let submit = s.view(166).unwrap();
    draft(&s, MARKER);
    heard(&s, &mut Log::new(), 161);
    submit.state_mut().events.set(EventKind::Press, true);
    submit.state_mut().props.accessibility.state.disabled = false;
    assert!(!crate::access::activate(&s, &submit));
    submit.parent_view().unwrap().state_mut().style.hidden = false;
    eye.parent_view().unwrap().state_mut().style.hidden = false;
    assert!(crate::keyboard::focus_control(&s, &submit));
    let current = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(current.epoch, Ordering::Release);
    assert_eq!(
        WindowsEditors.show_if(ticket(161, current), true, &|| true),
        Err(Refused::Stale)
    );
    owner.eligible.set(false);
    assert!(crate::keyboard::activate(&s, &key(VK_RETURN.0, true)));
    assert!(!crate::access::activate(&s, &submit));
    assert!(s.take_events().is_empty());
    owner.eligible.set(true);
    submit.state_mut().props.accessibility.state.disabled = true;
    assert!(!crate::access::activate(&s, &submit));
    submit.state_mut().props.accessibility.state.disabled = false;
    assert!(crate::keyboard::activate(&s, &key(VK_RETURN.0, true)));
    assert_eq!(
        s.take_events(),
        [(166, EventKind::Press, EventPayload::None)]
    );
    assert_eq!(owner.submission.take(), Some(ticket(161, current)));
    owner.live.set(false);
    assert!(!crate::access::activate(&s, &submit));
    assert!(s.take_events().is_empty());
    crate::keyboard::blur(&s, &submit);
}

#[test]
fn a_focus_preserving_wrapper_routes_a_completed_eye_press_once() {
    let s = Surface::new(Default::default());
    let (field, _, owner) = bound(&s);
    draft(&s, MARKER);
    set_selection(&field, 0, 1);
    let first = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(first.epoch, Ordering::Release);
    let send = |kind| point_at(&s, 100., kind);
    send(PointerKind::Down);
    assert_eq!(owner.intent.get(), None);
    send(PointerKind::Up);
    assert_eq!(owner.intent.take(), Some(first));
    assert!(matches!(
        s.take_events().as_slice(),
        [(162, EventKind::Press, EventPayload::Press(_))]
    ));
    assert_eq!(focused(&s).as_ref(), Some(&field));
    assert_eq!(
        input_of(&field).unwrap().with_editor(Editor::selection),
        Some((0, 1))
    );
    container(&s, 165);
    let sibling = s.view(165).unwrap();
    sibling.state_mut().frame = Bounds::new(
        Point::new(Points(180.), Points(0.)),
        Size::new(Points(80.), Points(32.)),
    );
    sibling.state_mut().events.set(EventKind::Press, true);
    sibling.state_mut().props.focusable = Some(false);
    point_at(&s, 190., PointerKind::Down);
    point_at(&s, 190., PointerKind::Up);
    assert!(matches!(
        s.take_events().as_slice(),
        [(165, EventKind::Press, EventPayload::Press(_))]
    ));
    assert_eq!(focused(&s), Some(field));
    send(PointerKind::Down);
    blur_all(&s);
    s.take_events();
    send(PointerKind::Up);
    assert_eq!(owner.intent.take(), None);
    assert!(s.take_events().is_empty());
}

#[test]
fn a_held_hide_survives_selection_but_a_held_show_does_not() {
    let s = Surface::new(Default::default());
    let (field, eye, owner) = bound(&s);
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(first.epoch, Ordering::Release);
    point_at(&s, 100., PointerKind::Down);
    set_selection(&field, 0, 1);
    let changed = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(changed.epoch, Ordering::Release);
    point_at(&s, 100., PointerKind::Up);
    assert_eq!(owner.intent.take(), None);
    assert!(s.take_events().is_empty());
    let shown = WindowsEditors
        .show_if(ticket(161, changed), true, &|| true)
        .unwrap();
    owner.epoch.store(shown.epoch, Ordering::Release);
    eye.state_mut().props.accessibility.state.pressed = Some(nsh_core::Checked::True);
    point_at(&s, 100., PointerKind::Down);
    set_selection(&field, 1, 1);
    let moved = heard(&s, &mut Log::new(), 161);
    assert!(moved.shown && moved.epoch > shown.epoch);
    point_at(&s, 100., PointerKind::Up);
    let masked = heard(&s, &mut Log::new(), 161);
    assert!(!masked.shown && masked.epoch > moved.epoch);
    assert_eq!(owner.intent.take(), None);
    assert_eq!(focused(&s), Some(field));
    blur_all(&s);
}

#[test]
fn a_visible_hide_remasks_without_waiting_for_selection_acknowledgment() {
    let s = Surface::new(Default::default());
    let (field, eye, owner) = bound(&s);
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(first.epoch, Ordering::Release);
    let shown = WindowsEditors
        .show_if(ticket(161, first), true, &|| true)
        .unwrap();
    owner.epoch.store(shown.epoch, Ordering::Release);
    eye.state_mut().props.accessibility.state.pressed = Some(nsh_core::Checked::True);
    set_selection(&field, 0, 1);
    let changed = heard(&s, &mut Log::new(), 161);
    assert!(changed.shown && changed.epoch > shown.epoch);
    let handled = crate::access::activate(&s, &eye);
    let mut log = Log::new();
    let masked = heard(&s, &mut log, 161);
    assert!(!masked.shown && masked.filled && masked.epoch > changed.epoch);
    assert!(handled);
    assert!(matches!(
        log.as_slice(),
        [(161, EventKind::SensitiveChange, _)]
    ));
    assert!(!crate::access::activate(&s, &eye));
    assert!(s.take_events().is_empty());
    assert_eq!(owner.intent.take(), None);
    assert_eq!(
        WindowsEditors.show_if(ticket(161, changed), true, &|| true),
        Err(Refused::Stale)
    );
    blur_all(&s);
}

#[test]
fn a_local_hide_is_handled_even_when_the_intent_was_refused() {
    let s = Surface::new(Default::default());
    let (_, eye, owner) = bound(&s);
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(first.epoch, Ordering::Release);
    let shown = WindowsEditors
        .show_if(ticket(161, first), true, &|| true)
        .unwrap();
    owner.epoch.store(shown.epoch, Ordering::Release);
    eye.state_mut().props.accessibility.state.pressed = Some(nsh_core::Checked::True);
    owner.accept.set(false);
    let handled = crate::access::activate(&s, &eye);
    let mut log = Log::new();
    let masked = heard(&s, &mut log, 161);
    assert!(!masked.shown && masked.epoch > shown.epoch);
    assert!(handled);
    assert!(matches!(
        log.as_slice(),
        [(161, EventKind::SensitiveChange, _)]
    ));
    assert_eq!(owner.intent.take(), None);
    eye.state_mut().props.accessibility.state.pressed = Some(nsh_core::Checked::False);
    owner.epoch.store(masked.epoch, Ordering::Release);
    assert!(!crate::access::activate(&s, &eye));
    assert!(s.take_events().is_empty());
    blur_all(&s);
}

#[test]
fn a_reveal_cannot_be_cached_in_a_translating_ancestor() {
    let s = Surface::new(Default::default());
    let (_, _, owner) = bound(&s);
    let pane = &s.root;
    pane.set_anim_translating(1);
    pane.state_mut().style.overflow_hidden = true;
    for id in 170..190 {
        container(&s, id);
        s.view(id).unwrap().state_mut().frame =
            Bounds::new(Point::default(), Size::new(Points(20.), Points(16.)));
    }
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(first.epoch, Ordering::Release);
    let shown = WindowsEditors
        .show_if(ticket(161, first), true, &|| true)
        .unwrap();
    assert!(shown.shown);
    let stamp = pane.content_changes();
    let admitted = crate::render::cacheable_for_test(pane);
    owner.live.set(false);
    assert_eq!(pane.content_changes(), stamp);
    assert!(!admitted && !crate::render::cacheable_for_test(pane));
    retire_revoked(&s);
    mount(&s, [MountItem::Remove { id: 161 }]);
    let (ordinary, _) = mount_input(&s, 191, ROOT_ID, InputConfig::default());
    ordinary.state_mut().frame = Bounds::new(Point::default(), Size::new(Points(80.), Points(32.)));
    assert!(crate::render::cacheable_for_test(pane));
}

#[test]
fn synthetic_key_dispatch_cannot_mint_a_bound_paste_receipt() {
    let s = Surface::new(Default::default());
    let (_, _, owner) = bound(&s);
    let mut synthetic = key(0x56, true);
    synthetic.modifiers.ctrl = true;
    synthetic.time = None;
    assert!(crate::input::key(&s, synthetic));
    let mut insert = key(0x2D, true);
    insert.modifiers.shift = true;
    assert!(crate::input::key(&s, insert));
    crate::input::key(
        &s,
        KeyEvent {
            down: false,
            ..insert
        },
    );
    let mut alternate = synthetic;
    alternate.modifiers.shift = true;
    assert!(crate::input::key(&s, alternate));
    assert!(owner.receipt.borrow().is_none());
    assert!(s.take_events().is_empty());
    assert!(crate::input::dispatch_key(
        &s,
        synthetic,
        crate::input::KeyOrigin::Native
    ));
    let (_, selection, _pending) = owner.receipt.take().unwrap();
    assert_eq!(selection.strong_count(), 1);
    assert_eq!(
        s.take_events(),
        [(161, EventKind::PasteRequest, EventPayload::None)]
    );
    blur_all(&s);
    let (ordinary, _) = mount_input(
        &s,
        192,
        ROOT_ID,
        InputConfig {
            paste_behavior: PasteBehavior::Request,
            ..Default::default()
        },
    );
    focus(&ordinary);
    s.take_events();
    assert!(crate::input::key(&s, synthetic));
    assert_eq!(
        s.take_events(),
        [(192, EventKind::PasteRequest, EventPayload::None)]
    );
    blur_all(&s);
}

#[test]
fn guarded_access_needs_the_original_host_and_a_live_permit_at_mutation() {
    let s = Surface::new(Default::default());
    let (field, _, owner) = bound(&s);
    draft(&s, MARKER);
    let t = ticket(161, heard(&s, &mut Log::new(), 161));
    assert!(matches!(WindowsEditors.take(t), Err(Refused::Stale)));
    assert_eq!(WindowsEditors.show(t, true), Err(Refused::Stale));
    let extra = SensitiveText::new("x".into());
    assert_eq!(WindowsEditors.fill(t, &extra), Err(Refused::Stale));
    owner.host.set(false);
    assert!(matches!(
        WindowsEditors.read_fixture(t, Some(&|| true)),
        Err(Refused::Stale)
    ));
    owner.host.set(true);
    let once = Cell::new(true);
    assert!(matches!(
        WindowsEditors.read_fixture(t, Some(&|| once.replace(false))),
        Err(Refused::Stale)
    ));
    paste(&s, &field, &input_of(&field).unwrap());
    let (_, selection, pending) = owner.receipt.take().unwrap();
    once.set(true);
    assert_eq!(
        WindowsEditors.fill_if(t, &extra, &|| once.replace(false)),
        Err(Refused::Stale)
    );
    assert!(!once.get());
    assert_eq!(selection.strong_count(), 1);
    drop(pending);
    owner.epoch.store(t.epoch, Ordering::Release);
    once.set(true);
    assert_eq!(
        WindowsEditors.show_if(t, true, &|| once.replace(false)),
        Err(Refused::Stale)
    );
    assert!(!once.get());
    blur_all(&s);
    let blurred = ticket(161, heard(&s, &mut Log::new(), 161));
    assert_eq!(
        WindowsEditors.show_if(blurred, true, &|| true),
        Err(Refused::Stale)
    );
    assert_eq!(
        WindowsEditors.fill_if(blurred, &extra, &|| true),
        Err(Refused::Stale)
    );
    let (taken, empty) = WindowsEditors
        .read_fixture(blurred, Some(&|| true))
        .unwrap();
    assert!(taken.as_str() == MARKER);
    assert!(!empty.filled && !empty.shown);
    assert!(matches!(
        WindowsEditors.read_fixture(blurred, Some(&|| true)),
        Err(Refused::Stale)
    ));
    assert!(
        input_of(&field)
            .unwrap()
            .with_editor(Editor::is_empty)
            .unwrap()
    );
}

#[test]
fn accepted_paste_owns_selection_and_blocks_submit_before_delivery() {
    let s = Surface::new(Default::default());
    let (field, _, owner) = bound(&s);
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    assert_eq!(
        WindowsEditors.fill_if(ticket(161, first), &SensitiveText::new("q".into()), &|| {
            true
        }),
        Err(Refused::Stale)
    );
    let mut paste = key(0x56, true);
    paste.modifiers.ctrl = true;
    let press = |down: KeyEvent| {
        assert!(crate::input::dispatch_key(
            &s,
            down,
            crate::input::KeyOrigin::Native
        ));
        crate::input::dispatch_key(
            &s,
            KeyEvent {
                down: false,
                ..down
            },
            crate::input::KeyOrigin::Native,
        );
    };
    press(paste);
    press(paste);
    press(key(VK_RETURN.0, true));
    assert_eq!(
        s.take_events(),
        [(161, EventKind::PasteRequest, EventPayload::None)]
    );
    let (epoch, selection, pending) = owner.receipt.take().unwrap();
    assert_eq!(epoch, first.epoch);
    assert_eq!(selection.strong_count(), 1);
    set_selection(&field, 0, 1);
    assert_eq!(selection.strong_count(), 0);
    drop(pending);
    let moved = heard(&s, &mut Log::new(), 161);
    super::super::super::context_menu(&s, &field, None);
    assert!(owner.receipt.borrow().is_none());
    crate::chrome::pending_paste(&s)(&s);
    assert_eq!(
        s.take_events(),
        [(161, EventKind::PasteRequest, EventPayload::None)]
    );
    let (epoch, lease, _pending) = owner.receipt.take().unwrap();
    assert_eq!(epoch, moved.epoch);
    let result = WindowsEditors
        .fill_if(ticket(161, moved), &SensitiveText::new("q".into()), &|| {
            lease.strong_count() == 1
        })
        .unwrap();
    assert_eq!(lease.strong_count(), 0);
    assert!(result.filled && !result.shown);
    blur_all(&s);
}

#[test]
fn cover_masks_the_draft_and_invalidates_a_read_before_it_can_resume() {
    let s = Surface::new(Default::default());
    let (field, _, owner) = bound(&s);
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(first.epoch, Ordering::Release);
    let shown = WindowsEditors
        .show_if(ticket(161, first), true, &|| true)
        .unwrap();
    let input = input_of(&field).unwrap();
    paste(&s, &field, &input);
    let (_, lease, _pending) = owner.receipt.take().unwrap();
    assert_eq!(lease.strong_count(), 1);
    crate::system::show_dialog(
        &s,
        ROOT_ID,
        &nsh_core::AlertDialogRequest {
            id: 3,
            title: None,
            message: None,
            cancelable: true,
            sheet: false,
            input: None,
            buttons: vec![nsh_core::DialogButton {
                text: "OK".into(),
                style: nsh_core::DialogButtonStyle::Default,
            }],
        },
    );
    assert_eq!(lease.strong_count(), 0);
    let masked = heard(&s, &mut Log::new(), 161);
    assert!(!masked.shown && masked.filled && masked.epoch > shown.epoch);
    crate::system::clear(&s);
    assert_eq!(
        WindowsEditors.show_if(ticket(161, shown), true, &|| true),
        Err(Refused::Stale)
    );
    blur_all(&s);
}

#[test]
fn a_pointer_eye_press_cannot_reverse_direction_or_follow_a_blur() {
    let s = Surface::new(Default::default());
    let (field, eye, owner) = bound(&s);
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(first.epoch, Ordering::Release);
    assert_eq!(button_down(&s, &eye, 1), PressFocus::Keep);
    assert_eq!(activate_button(&s, &eye, Some(1)), Activation::Press);
    assert_eq!(owner.intent.take(), Some(first));
    assert_eq!(activate_button(&s, &eye, Some(1)), Activation::Refused);
    let shown = WindowsEditors
        .show_if(ticket(161, first), true, &|| true)
        .unwrap();
    owner.epoch.store(shown.epoch, Ordering::Release);
    eye.state_mut().props.accessibility.state.pressed = Some(nsh_core::Checked::True);
    assert_eq!(button_down(&s, &eye, 2), PressFocus::Keep);
    blur_all(&s);
    let masked = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(masked.epoch, Ordering::Release);
    eye.state_mut().props.accessibility.state.pressed = Some(nsh_core::Checked::False);
    focus(&field);
    assert_eq!(activate_button(&s, &eye, Some(2)), Activation::Refused);
    assert_eq!(owner.intent.take(), None);
    assert!(crate::keyboard::focus_control(&s, &eye));
    let after = heard(&s, &mut Log::new(), 161);
    owner.epoch.store(after.epoch, Ordering::Release);
    assert!(crate::keyboard::activate(&s, &key(VK_RETURN.0, true)));
    assert_eq!(owner.intent.take(), Some(after));
    let shown = WindowsEditors
        .show_if(ticket(161, after), true, &|| true)
        .unwrap();
    crate::keyboard::blur(&s, &eye);
    let left = heard(&s, &mut Log::new(), 161);
    assert!(!left.shown && left.epoch > shown.epoch);
}

#[test]
fn eye_requires_matching_presentation_and_revoked_draft_cannot_return() {
    let s = Surface::new(Default::default());
    let (field, eye, owner) = bound(&s);
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 161);
    assert!(!crate::access::activate(&s, &eye));
    assert!(s.take_events().is_empty());
    owner.epoch.store(first.epoch, Ordering::Release);
    assert!(crate::access::activate(&s, &eye));
    assert_eq!(owner.intent.take(), Some(first));
    assert_eq!(
        s.take_events(),
        [(162, EventKind::Press, EventPayload::None)]
    );
    let shown = WindowsEditors
        .show_if(ticket(161, first), true, &|| true)
        .unwrap();
    assert!(shown.shown);
    owner.epoch.store(shown.epoch, Ordering::Release);
    assert!(!crate::access::activate(&s, &eye));
    eye.state_mut().props.accessibility.state.pressed = Some(nsh_core::Checked::True);
    assert!(crate::access::activate(&s, &eye));
    assert_eq!(owner.intent.take(), Some(shown));
    let masked = heard(&s, &mut Log::new(), 161);
    assert!(masked.filled && !masked.shown);
    assert_eq!(
        WindowsEditors.show_if(ticket(161, masked), true, &|| true),
        Err(Refused::Stale)
    );
    owner.epoch.store(masked.epoch, Ordering::Release);
    eye.state_mut().props.accessibility.state.pressed = Some(nsh_core::Checked::False);
    let revealed = WindowsEditors
        .show_if(ticket(161, masked), true, &|| true)
        .unwrap();
    owner.live.set(false);
    retire_revoked(&s);
    let input = input_of(&field).unwrap();
    assert_eq!(input.with_editor(Editor::is_empty), Some(true));
    assert!(!input.sensitive.get().unwrap().shown);
    assert!(input.drawn.borrow().is_none());
    assert!(matches!(
        WindowsEditors.read_fixture(ticket(161, revealed), Some(&|| true)),
        Err(Refused::Stale)
    ));
    sync(&s);
    assert!(!live(&s, &field));
    assert!(!crate::access::activate(&s, &eye));
}
