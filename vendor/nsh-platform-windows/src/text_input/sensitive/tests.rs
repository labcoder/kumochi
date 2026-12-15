// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
use nsh_core::{
    EventMask, EventPayload, InputConfig, MountItem, NodeId, PasteBehavior,
    geometry::{Bounds, Point, Points, Size},
};
use windows::Win32::UI::{
    Controls::RichEdit::TXTBIT_USEPASSWORD,
    Input::KeyboardAndMouse::{VK_BACK, VK_ESCAPE, VK_RETURN},
};

use super::{
    super::{
        EM_CANUNDO, EM_SETSEL, blur_all, char_input, config, focus, focused, input_of, paste,
        process, replace_selection, send_key, set_selection, submit, window_focus,
    },
    *,
};
use crate::input::{KeyEvent, Modifiers};

type Log = Vec<(NodeId, EventKind, EventPayload)>;

const MARKER: &str = "zq7Kx";

#[test]
fn a_fill_expiring_in_the_main_queue_leaves_the_native_draft_alone() {
    use std::{
        sync::Mutex,
        time::{Duration, Instant, SystemTime},
    };

    use nsh_core::{element::input, prelude::*, time::Clock};

    static DONE: Mutex<Option<bool>> = Mutex::new(None);

    #[component]
    fn QueuedFill() -> impl IntoElement {
        let field = element_ref();
        let started = Cell::new(false);
        input().sensitive().element_ref(&field).on_sensitive_change(
            move |&state: &SensitiveState| {
                if started.replace(true) {
                    return;
                }
                let id = field.node().unwrap();
                spawn(async move {
                    let deadline = nsh_core::time::now() + Duration::from_secs(60);
                    let seeded = sensitive::fill(
                        ticket(id, state),
                        SensitiveText::new(MARKER.into()),
                        deadline,
                    )
                    .await
                    .unwrap()
                    .unwrap();
                    let current = ticket(id, seeded);
                    let deadline = nsh_core::time::now() + Duration::from_millis(1);
                    let advance =
                        run_on_main_thread(move || nsh_core::time::current().advance_to(deadline));
                    let late =
                        sensitive::fill(current, SensitiveText::new("late".into()), deadline);
                    advance.await.unwrap();
                    let late = late.await.unwrap();
                    let original = sensitive::take(current).await.unwrap();
                    *DONE.lock().unwrap() = Some(
                        late == Err(Refused::Stale)
                            && original.is_ok_and(|(draft, _)| draft.as_str() == MARKER),
                    );
                });
            },
        )
    }

    let surface = Surface::new(Default::default());
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut config =
        nsh_engine::EngineConfig::new(nsh_engine::App::Rust(nsh_core::element::Root::new::<
            QueuedFill,
        >(|| ())));
    config.clock = clock.clone();
    surface.start(config);
    let end = Instant::now() + Duration::from_secs(5);
    while DONE.lock().unwrap().is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
        surface.drain();
    }
    surface.stop();
    assert_eq!(DONE.lock().unwrap().take(), Some(true));
}

fn mount<const N: usize>(surface: &Rc<Surface>, items: [MountItem; N]) {
    let mut m = surface.mounter.borrow_mut();
    for item in &items {
        m.apply(surface, item);
    }
    m.end_batch(surface);
}

fn sensitive_config(max_length: Option<u32>) -> InputConfig {
    InputConfig {
        sensitive: true,
        secure: true,
        max_length,
        ..Default::default()
    }
}

/// An input in `parent`, mounted as the core mounts one: its listeners, then its config.
fn mount_input(
    surface: &Rc<Surface>,
    id: NodeId,
    parent: NodeId,
    config: InputConfig,
) -> (NshView, Rc<InputState>) {
    let mut events = EventMask::default();
    for kind in [
        EventKind::SensitiveChange,
        EventKind::ChangeText,
        EventKind::KeyPress,
        EventKind::SubmitEditing,
        EventKind::Paste,
        EventKind::PasteRequest,
        EventKind::SelectionChange,
    ] {
        events.set(kind, true);
    }
    mount(
        surface,
        [
            MountItem::Create {
                id,
                kind: nsh_core::ViewKind::Input,
            },
            MountItem::Insert {
                parent,
                child: id,
                before: None,
            },
            MountItem::Events { id, events },
            MountItem::Input {
                id,
                config: Box::new(config),
            },
            MountItem::InputContent {
                id,
                content: Bounds::new(Point::default(), Size::new(Points(200.0), Points(40.0))),
            },
        ],
    );
    let view = surface.view(id).expect("view");
    let input = input_of(&view).expect("input");
    (view, input)
}

fn sensitive_input(
    surface: &Rc<Surface>,
    id: NodeId,
    max_length: Option<u32>,
) -> (NshView, Rc<InputState>) {
    mount_input(surface, id, nsh_core::ROOT_ID, sensitive_config(max_length))
}

fn container(surface: &Rc<Surface>, id: NodeId) {
    mount(
        surface,
        [
            MountItem::Create {
                id,
                kind: nsh_core::ViewKind::View,
            },
            MountItem::Insert {
                parent: nsh_core::ROOT_ID,
                child: id,
                before: None,
            },
        ],
    );
}

/// The last state the app heard for `id`, from the events recorded so far.
fn heard(surface: &Surface, log: &mut Log, id: NodeId) -> SensitiveState {
    log.extend(surface.take_events());
    log.iter()
        .rev()
        .filter(|(node, kind, _)| *node == id && *kind == EventKind::SensitiveChange)
        .find_map(|(_, _, payload)| SensitiveState::from_payload(payload))
        .expect("a heard state")
}

/// The ticket the app builds from what it heard or was answered.
fn ticket(id: NodeId, state: SensitiveState) -> Ticket {
    Ticket {
        node: id,
        epoch: state.epoch,
    }
}

fn key(vk: u16, down: bool) -> KeyEvent {
    KeyEvent {
        vk,
        down,
        repeat: false,
        modifiers: Modifiers::default(),
        scan: if vk == 0x41 { 0x1E } else { 0 },
        extended: false,
        sys: false,
        translated: false,
        time: Some(1),
    }
}

fn text(taken: Result<(SensitiveText, SensitiveState), Refused>) -> Result<String, Refused> {
    taken.map(|(text, _)| text.as_str().to_owned())
}

#[test]
fn a_sensitive_input_reports_its_state_and_never_its_text() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    let (view, input) = sensitive_input(&surface, 40, None);
    focus(&view);
    char_input(&surface, MARKER);
    submit(&surface, &view, &input, false);
    paste(&surface, &view, &input);
    let events = surface.take_events();
    let others: Vec<_> = events
        .iter()
        .map(|(_, kind, _)| *kind)
        .filter(|kind| *kind != EventKind::SensitiveChange)
        .collect();
    assert_eq!(
        others,
        [
            EventKind::KeyPress,
            EventKind::SubmitEditing,
            EventKind::PasteRequest,
        ]
    );
    let first = SensitiveState::from_payload(&events[0].2).expect("the first state");
    assert_eq!((first.filled, first.shown), (false, false));
    let typed = heard(&surface, &mut events.clone(), 40);
    assert_eq!((typed.filled, typed.shown), (true, false));
    let submitted = events
        .iter()
        .find(|(_, kind, _)| *kind == EventKind::SubmitEditing)
        .map(|(_, _, payload)| payload.clone());
    assert_eq!(
        submitted,
        Some(EventPayload::Text {
            text: String::new(),
            count: 0
        })
    );
    let printed = format!("{events:?}");
    assert!(!printed.contains(MARKER), "{printed}");
    assert_eq!(input.text(), "");
    assert_eq!(
        input.send(EM_CANUNDO, 0, 0).0.0,
        0,
        "an undo step keeps the text"
    );
    blur_all(&surface);
}

#[test]
fn an_untouched_field_takes_a_reveal_and_a_fill_with_the_ticket_it_reported() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    let mut log = Log::new();
    let (view, input) = sensitive_input(&surface, 41, None);
    let editors = WindowsEditors;
    let first = heard(&surface, &mut log, 41);
    paste(&surface, &view, &input);
    log.extend(surface.take_events());
    assert_eq!(
        log.last().map(|(_, kind, _)| *kind),
        Some(EventKind::PasteRequest)
    );
    let shown = editors.show(ticket(41, first), true).expect("reveal");
    assert!(shown.shown);
    let password = || {
        input
            .with_editor(|e| e.props().bits & TXTBIT_USEPASSWORD)
            .expect("editor")
    };
    assert_eq!(password(), 0);
    let filled = editors
        .fill(ticket(41, shown), &SensitiveText::new("sk-1".into()))
        .expect("fill");
    assert_eq!((filled.filled, filled.shown), (true, false));
    assert_ne!(password(), 0);
    assert_eq!(
        editors.show(ticket(41, first), true).map(|_| ()),
        Err(Refused::Stale)
    );
    assert_eq!(text(editors.take(ticket(41, filled))), Ok("sk-1".into()));
}

#[test]
fn windows_editors_take_fill_show_and_clear_only_the_current_epoch() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    let mut log = Log::new();
    let (view, input) = sensitive_input(&surface, 42, Some(6));
    let editors = WindowsEditors;
    focus(&view);
    char_input(&surface, "abc");
    let stale = heard(&surface, &mut log, 42);
    char_input(&surface, "d");
    assert_eq!(text(editors.take(ticket(42, stale))), Err(Refused::Stale));
    let (taken, state) = editors
        .take(ticket(42, heard(&surface, &mut log, 42)))
        .expect("take");
    assert_eq!(taken.as_str(), "abcd");
    assert_eq!((state.filled, state.shown), (false, false));
    assert!(input.with_editor(Editor::is_empty).expect("editor"));
    let state = editors
        .fill(ticket(42, state), &SensitiveText::new("sk-12".into()))
        .expect("fill");
    assert!(state.filled);
    let over = SensitiveText::new("xy".into());
    assert_eq!(
        editors.fill(ticket(42, state), &over).map(|_| ()),
        Err(Refused::TooLong)
    );
    let state = editors
        .fill(ticket(42, state), &SensitiveText::new("z".into()))
        .expect("the limit fits");
    let (taken, state) = editors.take(ticket(42, state)).expect("take");
    assert_eq!(taken.as_str(), "sk-12z");
    let state = editors
        .fill(ticket(42, state), &SensitiveText::new("again".into()))
        .expect("fill");
    let state = editors.clear(ticket(42, state)).expect("clear");
    assert!(!state.filled);
    assert!(input.with_editor(Editor::is_empty).expect("editor"));
    assert_eq!(editors.show(ticket(99, state), true), Err(Refused::Stale));
    blur_all(&surface);
}

#[test]
fn a_sensitive_inputs_length_counts_characters_and_a_fill_goes_in_whole_or_not_at_all() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    let mut log = Log::new();
    let (view, input) = sensitive_input(&surface, 43, Some(4));
    let editors = WindowsEditors;
    let current = Cell::new(ticket(43, heard(&surface, &mut log, 43)));
    let fill = |text: &str| {
        editors
            .fill(current.get(), &SensitiveText::new(text.into()))
            .map(|state| {
                current.set(ticket(43, state));
                state.filled
            })
    };
    let take = || {
        let (text, state) = editors.take(current.get()).expect("take");
        current.set(ticket(43, state));
        text.as_str().to_owned()
    };
    // Four characters in six UTF-16 units: exactly the limit, then one over.
    assert_eq!(fill("a😀b😀"), Ok(true));
    assert_eq!(fill("c"), Err(Refused::TooLong));
    assert_eq!(take(), "a😀b😀");
    focus(&view);
    char_input(&surface, "😀😀😀😀😀");
    current.set(ticket(43, heard(&surface, &mut log, 43)));
    assert_eq!(take(), "😀😀😀😀", "typing stops at four characters");
    // Replacing a selection counts what stays.
    assert_eq!(fill("abcd"), Ok(true));
    set_selection(&view, 1, 3);
    current.set(ticket(43, heard(&surface, &mut log, 43)));
    assert_eq!(fill("😀😀😀"), Err(Refused::TooLong));
    assert_eq!(input.selection(), (1, 3));
    assert_eq!(take(), "abcd", "a refused fill changes nothing");
    assert_eq!(fill("abcd"), Ok(true));
    set_selection(&view, 1, 3);
    current.set(ticket(43, heard(&surface, &mut log, 43)));
    assert_eq!(fill("😀😀"), Ok(true));
    assert_eq!(take(), "a😀😀d");
    // A lower limit keeps the draft and its deletions, and takes nothing more.
    assert_eq!(fill("abcd"), Ok(true));
    config(&surface, &view, &sensitive_config(Some(2)));
    assert_eq!(fill("x"), Err(Refused::TooLong));
    send_key(&input, VK_BACK.0, Modifiers::default());
    process(&surface, &view, &input);
    current.set(ticket(43, heard(&surface, &mut log, 43)));
    assert_eq!(take(), "abc");
    blur_all(&surface);
}

#[test]
fn a_fill_that_would_not_go_in_whole_is_refused_and_changes_nothing() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    let mut log = Log::new();
    let (view, input) = sensitive_input(&surface, 44, None);
    let editors = WindowsEditors;
    let state = editors
        .fill(
            ticket(44, heard(&surface, &mut log, 44)),
            &SensitiveText::new("ok".into()),
        )
        .expect("fill");
    input.send(EM_SETSEL, 0, 1);
    assert_eq!(editors.show(ticket(44, state), true), Err(Refused::Stale));
    let state = editors
        .show(ticket(44, heard(&surface, &mut log, 44)), true)
        .unwrap();
    for refused in ["a\0b", "\0", "a\nb", "a\rb"] {
        assert_eq!(
            editors
                .fill(ticket(44, state), &SensitiveText::new(refused.into()))
                .map(|_| ()),
            Err(Refused::Stale),
            "{refused:?}"
        );
    }
    crate::richedit::fail_next_set_selection();
    assert_eq!(
        editors.fill(ticket(44, state), &SensitiveText::new("replacement".into())),
        Err(Refused::Stale)
    );
    assert_eq!(input.selection(), (0, 1));
    assert_eq!(input.bits() & TXTBIT_USEPASSWORD, 0);
    let read_only = InputConfig {
        editable: false,
        ..sensitive_config(None)
    };
    config(&surface, &view, &read_only);
    assert_eq!(
        editors
            .fill(ticket(44, state), &SensitiveText::new("x".into()))
            .map(|_| ()),
        Err(Refused::Stale)
    );
    assert_eq!(input.selection(), (0, 1));
    assert_eq!(text(editors.take(ticket(44, state))), Ok("ok".into()));
}

#[test]
fn losing_the_focus_or_the_active_window_hides_and_stales_only_that_windows_fields() {
    let a = Surface::new(Default::default());
    let b = Surface::new(Default::default());
    a.record_events();
    b.record_events();
    let (mut la, mut lb) = (Log::new(), Log::new());
    let editors = WindowsEditors;
    let (_shown_view, _shown) = sensitive_input(&a, 50, None);
    let (masked_view, masked) = sensitive_input(&a, 51, None);
    let (_other_view, _other) = sensitive_input(&b, 52, None);
    // Revealed from the eye, never focused; another field's reveal still queued.
    let revealed = editors
        .show(ticket(50, heard(&a, &mut la, 50)), true)
        .expect("reveal");
    let queued = ticket(51, heard(&a, &mut la, 51));
    let elsewhere = editors
        .show(ticket(52, heard(&b, &mut lb, 52)), true)
        .expect("reveal");
    window_focus(&a, false);
    let after = heard(&a, &mut la, 50);
    assert_eq!((after.shown, after.epoch == revealed.epoch), (false, false));
    assert_eq!(
        editors.show(ticket(50, revealed), true).map(|_| ()),
        Err(Refused::Stale)
    );
    assert_eq!(editors.show(queued, true).map(|_| ()), Err(Refused::Stale));
    assert!(editors.show(ticket(50, after), true).expect("reveal").shown);
    assert!(b.take_events().is_empty());
    assert_eq!(
        editors.show(ticket(52, elsewhere), false).map(|s| s.shown),
        Ok(false),
        "another window's field keeps its ticket"
    );
    // A revealed field that loses the focus hides, and the submit of Return comes after.
    window_focus(&a, true);
    focus(&masked_view);
    char_input(&a, "k1");
    let shown = editors
        .show(ticket(51, heard(&a, &mut la, 51)), true)
        .expect("reveal");
    assert!(super::super::key(&a, &key(VK_RETURN.0, true)));
    assert!(!masked.focused.get());
    la.extend(a.take_events());
    let tail: Vec<_> = la.iter().rev().take(2).map(|(_, kind, _)| *kind).collect();
    assert_eq!(tail, [EventKind::SubmitEditing, EventKind::SensitiveChange]);
    assert_eq!(
        editors.show(ticket(51, shown), true).map(|_| ()),
        Err(Refused::Stale)
    );
    let blurred = heard(&a, &mut la, 51);
    assert!(!blurred.shown);
    assert_eq!(text(editors.take(ticket(51, blurred))), Ok("k1".into()));
}

#[test]
fn escape_empties_a_sensitive_field_and_leaves_it() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    let mut log = Log::new();
    let (view, _input) = sensitive_input(&surface, 53, None);
    focus(&view);
    char_input(&surface, "abc");
    crate::input::key(&surface, key(VK_ESCAPE.0, true));
    assert_eq!(focused(&surface), None);
    let state = heard(&surface, &mut log, 53);
    assert_eq!((state.filled, state.shown), (false, false));
    assert_eq!(
        text(WindowsEditors.take(ticket(53, state))),
        Ok(String::new())
    );
}

#[test]
fn a_key_pressed_in_a_sensitive_field_never_repeats_or_comes_up_elsewhere() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    surface.root.state_mut().events.set(EventKind::KeyUp, true);
    surface
        .root
        .state_mut()
        .events
        .set(EventKind::KeyDown, true);
    let (view, _input) = sensitive_input(&surface, 54, None);
    focus(&view);
    crate::input::key(&surface, key(0x41, true));
    blur_all(&surface);
    surface.take_events();
    let repeated = KeyEvent {
        repeat: true,
        ..key(0x41, true)
    };
    assert!(crate::input::sensitive_repeat(&surface, &repeated));
    assert!(crate::input::key(&surface, repeated));
    crate::input::key(&surface, key(0x41, false));
    assert!(surface.take_events().is_empty());
    crate::input::key(&surface, key(0x41, true));
    crate::input::key(&surface, key(0x41, false));
    let codes: Vec<_> = surface
        .take_events()
        .into_iter()
        .filter_map(|(_, kind, payload)| match (kind, payload) {
            (EventKind::KeyUp, EventPayload::Key(key)) => {
                Some((key.key.to_string(), key.code.to_string()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(codes.len(), 1);
    assert_eq!(codes[0].1, "KeyA", "a key no field holds keeps its name");
}

#[test]
fn a_field_promoted_while_composing_keeps_no_composition_and_submits() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    let (view, input) = mount_input(&surface, 55, nsh_core::ROOT_ID, InputConfig::default());
    focus(&view);
    input.with_editor(Editor::start_composition);
    replace_selection(&input, "n");
    process(&surface, &view, &input);
    assert!(input.is_composing());
    super::super::value(&view, "held", 0);
    assert!(input.pending.borrow().is_some());
    config(&surface, &view, &sensitive_config(None));
    sync(&surface);
    assert!(!input.is_composing());
    assert!(input.pending.borrow().is_none());
    assert!(input.composed.borrow().is_none());
    assert!(input.with_editor(Editor::is_empty).unwrap());
    surface.take_events();
    super::super::key(&surface, &key(VK_RETURN.0, true));
    assert!(
        surface
            .take_events()
            .iter()
            .any(|(_, kind, _)| *kind == EventKind::SubmitEditing),
        "Return submits"
    );
}

#[test]
fn an_ordinary_field_that_requests_pastes_asks_without_reading_the_clipboard() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    let request = InputConfig {
        paste_behavior: PasteBehavior::Request,
        ..Default::default()
    };
    let (view, input) = mount_input(&surface, 56, nsh_core::ROOT_ID, request);
    surface.take_events();
    focus(&view);
    let mut shortcut = key(0x56, true);
    shortcut.modifiers.ctrl = true;
    assert!(super::super::key(&surface, &shortcut));
    assert!(super::super::paste_available(&input, || panic!(
        "clipboard probe"
    )));
    super::super::paste_content(&surface, &view, &input, || panic!("clipboard read"));
    let kinds: Vec<_> = surface
        .take_events()
        .into_iter()
        .map(|(_, kind, _)| kind)
        .collect();
    assert_eq!(kinds, [EventKind::PasteRequest, EventKind::PasteRequest]);
    blur_all(&surface);
}

#[test]
fn native_modal_cancel_retires_before_mount_teardown() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    mount(
        &surface,
        [
            MountItem::Create {
                id: 70,
                kind: nsh_core::ViewKind::Modal,
            },
            MountItem::ModalConfig {
                id: 70,
                config: nsh_core::ModalConfig {
                    animation: nsh_core::ModalAnimation::None,
                    close_on_escape: true,
                    ..Default::default()
                },
            },
            MountItem::Insert {
                parent: nsh_core::ROOT_ID,
                child: 70,
                before: None,
            },
        ],
    );
    let (field, input) = mount_input(&surface, 71, 70, sensitive_config(None));
    let fresh = heard(&surface, &mut Log::new(), 71);
    let filled = WindowsEditors
        .fill(ticket(71, fresh), &SensitiveText::new(MARKER.into()))
        .unwrap();
    let shown = WindowsEditors.show(ticket(71, filled), true).unwrap();
    assert_eq!(within(&surface, &surface.view(70).unwrap()).count(), 1);
    assert!(crate::navigation::go_back(&surface));
    assert_eq!(surface.view(71), Some(field));
    assert_eq!(input.with_editor(Editor::is_empty), Some(true));
    assert_eq!(
        WindowsEditors.show(ticket(71, shown), true),
        Err(Refused::Stale)
    );
}

#[test]
fn a_retained_window_loses_only_its_own_tickets_then_empties_on_hide() {
    use crate::app_window::{enter, root_view, selection_fixture_window};
    let surface = Surface::new(Default::default());
    surface.record_events();
    let window = selection_fixture_window(&surface, 80);
    let (field, input) = sensitive_input(&surface, 81, None);
    field.insert_before(&root_view(&surface, 80).unwrap(), None);
    let (_, _other) = sensitive_input(&surface, 82, None);
    let mut log = Log::new();
    let other = WindowsEditors
        .show(ticket(82, heard(&surface, &mut log, 82)), true)
        .unwrap();
    let _window = enter(&surface, 80).unwrap();
    focus(&field);
    char_input(&surface, MARKER);
    let shown = WindowsEditors
        .show(ticket(81, heard(&surface, &mut log, 81)), true)
        .unwrap();
    window_focus(&surface, false);
    let hidden = heard(&surface, &mut log, 81);
    assert_eq!((hidden.filled, hidden.shown), (true, false));
    assert_eq!(
        WindowsEditors.show(ticket(81, shown), true),
        Err(Refused::Stale)
    );
    window.mark_hidden(&surface);
    assert_eq!(focused(&surface), None);
    assert_eq!(input.with_editor(Editor::is_empty), Some(true));
    assert_eq!(
        WindowsEditors.show(ticket(81, hidden), true),
        Err(Refused::Stale)
    );
    assert!(WindowsEditors.show(ticket(82, other), false).is_ok());
    surface.windows.borrow_mut().clear();
}

#[test]
fn a_sensitive_input_retires_when_it_or_a_view_around_it_leaves() {
    use nsh_core::{LayoutAnimation, LayoutCurve, LayoutTransition};
    let surface = Surface::new(Default::default());
    surface.record_events();
    let mut log = Log::new();
    container(&surface, 60);
    let (view, input) = mount_input(&surface, 61, 60, sensitive_config(None));
    let editors = WindowsEditors;
    focus(&view);
    char_input(&surface, "abc");
    let before = heard(&surface, &mut log, 61);
    mount(&surface, [MountItem::Remove { id: 60 }]);
    assert_eq!(super::super::focused(&surface), None);
    assert!(surface.take_events().is_empty());
    assert_eq!(text(editors.take(ticket(61, before))), Err(Refused::Stale));
    assert!(input.with_editor(Editor::is_empty).expect("editor"));
    assert_eq!(
        editors.show(ticket(61, before), true).map(|_| ()),
        Err(Refused::Stale),
        "a field out of its window takes no operation"
    );
    focus(&view);
    assert!(
        !input.focused.get(),
        "a field out of its window takes no keys"
    );
    mount(
        &surface,
        [MountItem::Insert {
            parent: nsh_core::ROOT_ID,
            child: 60,
            before: None,
        }],
    );
    let attached = heard(&surface, &mut log, 61);
    assert_ne!(attached.epoch, before.epoch);
    assert_eq!((attached.filled, attached.shown), (false, false));
    assert_eq!(editors.show(ticket(61, before), true), Err(Refused::Stale));
    assert_eq!(
        editors
            .show(ticket(61, attached), true)
            .map(|state| state.shown),
        Ok(true)
    );
    focus(&view);
    char_input(&surface, MARKER);
    let shown = heard(&surface, &mut log, 61);
    assert!(shown.shown && shown.filled);
    mount(
        &surface,
        [
            MountItem::LayoutAnimation(LayoutAnimation {
                delete: Some(LayoutTransition::new(LayoutCurve::Linear, 200.0)),
                ..Default::default()
            }),
            MountItem::Remove { id: 60 },
        ],
    );
    assert!(view.attached(), "the exit animation still owns the tree");
    focus(&view);
    char_input(&surface, "late");
    assert_eq!(focused(&surface), None);
    assert_eq!(input.with_editor(Editor::is_empty), Some(true));
    assert_eq!(editors.clear(ticket(61, shown)), Err(Refused::Stale));
    assert!(surface.take_events().is_empty());
}

#[test]
fn a_field_richedit_cannot_empty_hands_out_nothing_and_takes_nothing_more() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    let mut log = Log::new();
    let editors = WindowsEditors;
    let (_view, input) = sensitive_input(&surface, 62, None);
    let filled = editors
        .fill(
            ticket(62, heard(&surface, &mut log, 62)),
            &SensitiveText::new("sk-9".into()),
        )
        .expect("fill");
    crate::richedit::fail_next_set_text();
    assert_eq!(text(editors.take(ticket(62, filled))), Err(Refused::Stale));
    assert!(
        input.editor.borrow().is_none(),
        "the editor goes with its text"
    );
    assert_eq!(
        editors
            .fill(ticket(62, filled), &SensitiveText::new("x".into()))
            .map(|_| ()),
        Err(Refused::Stale)
    );
    // Retired with a text it can't drop: back in its window, it still hands out nothing.
    container(&surface, 63);
    let (_view, _input) = mount_input(&surface, 64, 63, sensitive_config(None));
    let filled = editors
        .fill(
            ticket(64, heard(&surface, &mut log, 64)),
            &SensitiveText::new("sk-8".into()),
        )
        .expect("fill");
    assert!(filled.filled);
    crate::richedit::fail_next_set_text();
    mount(&surface, [MountItem::Remove { id: 63 }]);
    mount(
        &surface,
        [MountItem::Insert {
            parent: nsh_core::ROOT_ID,
            child: 63,
            before: None,
        }],
    );
    assert_eq!(text(editors.take(ticket(64, filled))), Err(Refused::Stale));
    let (_, input) = sensitive_input(&surface, 65, None);
    let filled = editors
        .fill(
            ticket(65, heard(&surface, &mut log, 65)),
            &SensitiveText::new("fixture".into()),
        )
        .unwrap();
    crate::richedit::fail_next_set_text();
    assert_eq!(editors.clear(ticket(65, filled)), Err(Refused::Stale));
    assert!(input.editor.borrow().is_none());
}

#[test]
fn moving_an_ancestor_to_another_root_retires_but_reordering_does_not() {
    use crate::app_window::{root_view, selection_fixture_window};
    let s = Surface::new(Default::default());
    s.record_events();
    selection_fixture_window(&s, 90);
    container(&s, 91);
    container(&s, 92);
    s.view(92)
        .unwrap()
        .insert_before(&root_view(&s, 90).unwrap(), None);
    let (field, input) = mount_input(&s, 93, 91, sensitive_config(None));
    focus(&field);
    char_input(&s, MARKER);
    let mut log = Log::new();
    let shown = WindowsEditors
        .show(ticket(93, heard(&s, &mut log, 93)), true)
        .unwrap();
    let move_to = |parent| {
        mount(
            &s,
            [MountItem::Insert {
                parent,
                child: 91,
                before: None,
            }],
        )
    };
    move_to(nsh_core::ROOT_ID);
    assert!(s.take_events().is_empty());
    assert_eq!(input.with_editor(Editor::is_empty), Some(false));
    move_to(92);
    assert_eq!(WindowsEditors.clear(ticket(93, shown)), Err(Refused::Stale));
    let current = heard(&s, &mut log, 93);
    assert_ne!(current.epoch, shown.epoch);
    assert_eq!((current.filled, current.shown), (false, false));
    assert_eq!(
        text(WindowsEditors.take(ticket(93, current))),
        Ok(String::new())
    );
    assert_eq!(focused(&s), None);
    s.windows.borrow_mut().clear();
}

fn main_visible(s: &Surface, visible: bool, minimized: bool) {
    let mut env = s.environment.get();
    let mut state = nsh_core::desktop::WindowState::new(Default::default(), Default::default());
    state.visible = visible;
    state.minimized = minimized;
    env.window_state = Some(state);
    s.set_environment(env);
}

#[test]
fn a_hidden_or_minimized_host_renews_tickets_only_when_back() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, input) = sensitive_input(&s, 94, None);
    let mut log = Log::new();
    for (visible, minimized) in [(false, false), (true, true)] {
        focus(&field);
        char_input(&s, MARKER);
        let shown = WindowsEditors
            .show(ticket(94, heard(&s, &mut log, 94)), true)
            .unwrap();
        main_visible(&s, visible, minimized);
        assert_eq!(input.with_editor(Editor::is_empty), Some(true));
        assert_eq!(WindowsEditors.clear(ticket(94, shown)), Err(Refused::Stale));
        focus(&field);
        char_input(&s, "late");
        assert_eq!(focused(&s), None);
        assert!(s.take_events().is_empty());
        main_visible(&s, true, false);
        let state = heard(&s, &mut log, 94);
        assert_ne!(state.epoch, shown.epoch);
        assert_eq!((state.filled, state.shown), (false, false));
        assert_eq!(
            text(WindowsEditors.take(ticket(94, state))),
            Ok(String::new())
        );
    }
}

#[test]
fn observing_the_field_does_not_own_its_lifetime() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, input) = sensitive_input(&s, 95, None);
    focus(&field);
    char_input(&s, MARKER);
    let listeners = field.state().events;
    mount(
        &s,
        [MountItem::Events {
            id: 95,
            events: EventMask::default(),
        }],
    );
    assert_eq!(input.with_editor(Editor::is_empty), Some(false));
    main_visible(&s, false, false);
    assert_eq!(input.with_editor(Editor::is_empty), Some(true));
    main_visible(&s, true, false);
    focus(&field);
    char_input(&s, "fresh");
    main_visible(&s, false, false);
    assert_eq!(input.with_editor(Editor::is_empty), Some(true));
    main_visible(&s, true, false);
    s.take_events();
    mount(
        &s,
        [MountItem::Events {
            id: 95,
            events: listeners,
        }],
    );
    assert!(!heard(&s, &mut Log::new(), 95).filled);
}

#[test]
fn autofocus_waits_for_first_admission_and_never_replays_after_exit() {
    let s = Surface::new(Default::default());
    main_visible(&s, false, false);
    let cfg = InputConfig {
        auto_focus: true,
        ..sensitive_config(None)
    };
    let (field, _) = mount_input(&s, 96, nsh_core::ROOT_ID, cfg.clone());
    mount_input(&s, 97, nsh_core::ROOT_ID, cfg);
    mount(&s, [MountItem::Remove { id: 97 }]);
    assert_eq!(focused(&s), None);
    main_visible(&s, true, false);
    assert_eq!(focused(&s), Some(field));
    main_visible(&s, false, false);
    main_visible(&s, true, false);
    mount(
        &s,
        [MountItem::Insert {
            parent: nsh_core::ROOT_ID,
            child: 97,
            before: None,
        }],
    );
    assert_eq!(focused(&s), None);
    crate::app_window::selection_fixture_window(&s, 98);
    container(&s, 99);
    s.view(99)
        .unwrap()
        .insert_before(&crate::app_window::root_view(&s, 98).unwrap(), None);
    let opening = s.windows.take();
    let (secondary, _) = mount_input(
        &s,
        108,
        99,
        InputConfig {
            auto_focus: true,
            ..sensitive_config(None)
        },
    );
    assert_eq!(focused(&s), None);
    s.windows.replace(opening);
    sync(&s);
    assert_eq!(focused(&s), Some(secondary));
    blur_all(&s);
    sync(&s);
    assert_eq!(focused(&s), None);
    s.windows.borrow_mut().clear();
}

#[test]
fn native_back_retires_the_outgoing_screen_during_the_pop() {
    use nsh_core::ViewKind;
    let s = Surface::new(Default::default());
    s.record_events();
    let insert = |parent, child| MountItem::Insert {
        parent,
        child,
        before: None,
    };
    mount(
        &s,
        [
            MountItem::Create {
                id: 100,
                kind: ViewKind::Stack,
            },
            insert(nsh_core::ROOT_ID, 100),
            MountItem::Frame {
                id: 100,
                frame: crate::geom::rect(0.0, 0.0, 320.0, 240.0),
            },
            MountItem::Create {
                id: 101,
                kind: ViewKind::Screen,
            },
            insert(100, 101),
            MountItem::Create {
                id: 102,
                kind: ViewKind::Screen,
            },
            insert(100, 102),
        ],
    );
    let (field, input) = mount_input(&s, 103, 102, sensitive_config(None));
    focus(&field);
    char_input(&s, MARKER);
    let state = heard(&s, &mut Log::new(), 103);
    assert!(crate::navigation::go_back(&s));
    assert!(!s.view(102).unwrap().state().concealed);
    assert_eq!(input.with_editor(Editor::is_empty), Some(true));
    sync(&s);
    focus(&field);
    assert_eq!(focused(&s), None);
    assert_eq!(
        WindowsEditors.clear(ticket(103, state)),
        Err(Refused::Stale)
    );
}

#[test]
fn ordinary_modal_dismissal_still_delivers_one_blur() {
    let s = Surface::new(Default::default());
    s.record_events();
    mount(
        &s,
        [
            MountItem::Create {
                id: 104,
                kind: nsh_core::ViewKind::Modal,
            },
            MountItem::ModalConfig {
                id: 104,
                config: nsh_core::ModalConfig {
                    animation: nsh_core::ModalAnimation::None,
                    close_on_escape: true,
                    ..Default::default()
                },
            },
            MountItem::Insert {
                parent: nsh_core::ROOT_ID,
                child: 104,
                before: None,
            },
        ],
    );
    let (field, _) = mount_input(&s, 105, 104, InputConfig::default());
    field.state_mut().events.set(EventKind::Blur, true);
    focus(&field);
    assert!(crate::navigation::go_back(&s));
    assert_eq!(
        s.take_events()
            .iter()
            .filter(|(id, kind, _)| *id == 105 && *kind == EventKind::Blur)
            .count(),
        1
    );
}

#[test]
fn a_sensitive_promotion_leaves_gdi_before_reveal() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, input) = mount_input(&s, 106, nsh_core::ROOT_ID, InputConfig::default());
    input.ensure_editor_mode(true);
    assert!(input.use_gdi.get());
    config(&s, &field, &sensitive_config(None));
    sync(&s);
    let filled = WindowsEditors
        .fill(
            ticket(106, heard(&s, &mut Log::new(), 106)),
            &SensitiveText::new(MARKER.into()),
        )
        .unwrap();
    WindowsEditors.show(ticket(106, filled), true).unwrap();
    assert!(!input.use_gdi.get());
    assert_ne!(
        input.with_editor(|e| e.props().bits).unwrap() & super::super::TXTBIT_D2DDWRITE,
        0
    );
}

#[test]
fn multiline_fill_preserves_lf_and_rejects_cr_without_moving_the_selection() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, input) = mount_input(
        &s,
        107,
        nsh_core::ROOT_ID,
        InputConfig {
            multiline: true,
            ..sensitive_config(None)
        },
    );
    let mut log = Log::new();
    WindowsEditors
        .fill(
            ticket(107, heard(&s, &mut log, 107)),
            &SensitiveText::new("a\nb".into()),
        )
        .unwrap();
    set_selection(&field, 1, 2);
    let before = ticket(107, heard(&s, &mut log, 107));
    for refused in ["\r", "\r\n"] {
        assert_eq!(
            WindowsEditors.fill(before, &SensitiveText::new(refused.into())),
            Err(Refused::Stale)
        );
        assert_eq!(input.selection(), (1, 2));
    }
    assert_eq!(text(WindowsEditors.take(before)), Ok("a\nb".into()));
}

#[test]
fn protected_presses_follow_the_original_editor_across_windows_and_surfaces() {
    use crate::app_window::{enter, root_view, selection_fixture_window};
    let s = Surface::new(Default::default());
    let other = Surface::new(Default::default());
    selection_fixture_window(&s, 110);
    let root = root_view(&s, 110).unwrap();
    for target in [&root, &other.root, &s.root] {
        target.state_mut().events.set(EventKind::KeyDown, true);
        target.state_mut().events.set(EventKind::KeyUp, true);
    }
    s.record_events();
    other.record_events();
    let (first, _) = sensitive_input(&s, 111, None);
    let (second, _) = sensitive_input(&s, 112, None);
    let press = || crate::input::key(&s, key(0x41, true));
    let repeat = || KeyEvent {
        repeat: true,
        ..key(0x41, true)
    };
    focus(&first);
    press();
    assert!(!crate::input::sensitive_repeat(&s, &repeat()));
    assert!(crate::input::sensitive_repeat_in(&s, 110, &repeat()));
    {
        let _window = enter(&s, 110).unwrap();
        assert!(crate::input::sensitive_repeat(&s, &repeat()));
        s.take_events();
        assert!(crate::input::key(&s, repeat()));
        assert!(s.take_events().is_empty());
    }
    focus(&second);
    assert!(crate::input::sensitive_repeat(&s, &repeat()));
    assert!(crate::input::key(&s, repeat()));
    mount(
        &s,
        [
            MountItem::Remove { id: 111 },
            MountItem::Insert {
                parent: nsh_core::ROOT_ID,
                child: 111,
                before: None,
            },
        ],
    );
    focus(&first);
    assert!(crate::input::sensitive_repeat(&s, &repeat()));
    assert!(crate::input::sensitive_repeat(&other, &repeat()));
    assert!(crate::input::key(&other, repeat()));
    assert!(crate::input::key(&other, key(0x41, false)));
    assert!(other.take_events().is_empty());
    assert!(!crate::input::sensitive_repeat(&other, &repeat()));
    blur_all(&s);
    s.windows.borrow_mut().clear();
}

#[test]
fn typeahead_never_reads_an_editors_queued_character() {
    use nsh_core::keymap::{KeyBinding, KeyMatch, Keymap, Keystroke, When};
    let s = Surface::new(Default::default());
    let binding = KeyBinding::new(
        42,
        Keystroke::parse_with("a", false).unwrap(),
        When::Auto,
        true,
    );
    let table = Keymap::new(vec![]).with_typed(vec![binding]);
    let event = KeyEvent {
        translated: true,
        ..key(0x41, true)
    };
    assert_eq!(
        crate::keymap::typed(&s, &table, &event, nsh_core::ROOT_ID, false, || Some(
            "a".into()
        )),
        KeyMatch::Fire(42)
    );
    assert_eq!(
        crate::keymap::typed(&s, &table, &event, nsh_core::ROOT_ID, true, || panic!(
            "read an excluded character"
        )),
        KeyMatch::None
    );
}

#[test]
fn uia_value_fails_for_passwords_even_while_revealed() {
    use windows::Win32::UI::Accessibility::UIA_E_NOTSUPPORTED;

    let s = Surface::new(Default::default());
    s.record_events();
    let (field, _) = mount_input(&s, 114, nsh_core::ROOT_ID, InputConfig::default());
    focus(&field);
    char_input(&s, "ordinary");
    let (password, value) = s.uia_value(&field);
    assert!(!password);
    assert_eq!(value.unwrap().to_string(), "ordinary");
    let password_result = || {
        let (password, value) = s.uia_value(&field);
        assert!(password);
        value.map(|_| ()).map_err(|e| e.code().0)
    };
    config(
        &s,
        &field,
        &InputConfig {
            secure: true,
            ..Default::default()
        },
    );
    let secure = password_result();
    config(&s, &field, &sensitive_config(None));
    sync(&s);
    char_input(&s, MARKER);
    let masked = password_result();
    let state = heard(&s, &mut Log::new(), 114);
    assert_eq!((state.filled, state.shown), (true, false));
    assert!(WindowsEditors.show(ticket(114, state), true).unwrap().shown);
    let shown = password_result();
    blur_all(&s);
    assert_eq!([secure, masked, shown], [Err(UIA_E_NOTSUPPORTED as i32); 3]);
}

#[test]
fn a_menu_role_cannot_replace_a_protected_physical_press() {
    let s = Surface::new(Default::default());
    s.record_events();
    s.root.state_mut().events.set(EventKind::KeyUp, true);
    let (field, _) = sensitive_input(&s, 113, None);
    focus(&field);
    crate::input::key(&s, key(0x41, true));
    blur_all(&s);
    let mut menu = key(0x41, true);
    menu.scan = 0;
    menu.time = None;
    menu.modifiers.ctrl = true;
    crate::input::key(&s, menu);
    s.take_events();
    assert!(crate::input::key(&s, key(0x41, false)));
    assert!(s.take_events().is_empty());
}
