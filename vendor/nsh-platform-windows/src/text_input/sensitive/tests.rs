// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
use nsh_core::{
    Command, EventMask, EventPayload, InputConfig, MountItem, NodeId, PasteBehavior, PayloadValue,
    ROOT_ID, ViewKind,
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

mod binding;
pub(crate) mod pump;
mod typing;

impl WindowsEditors {
    fn take(&self, ticket: Ticket) -> Result<(SensitiveText, SensitiveState), Refused> {
        self.read_fixture(ticket, None)
    }

    fn read_fixture(
        &self,
        ticket: Ticket,
        permit: Permit<'_>,
    ) -> Result<(SensitiveText, SensitiveState), Refused> {
        let mut bytes = vec![0; 2048];
        let (took, state) = match permit {
            Some(live) => self.take_into_if(ticket, &mut bytes, live),
            None => Self::take_draft(ticket, None, &mut bytes),
        }?;
        let Took::Draft { len } = took else {
            return Err(Refused::TooLong);
        };
        bytes.truncate(len);
        Ok((SensitiveText::new(String::from_utf8(bytes).unwrap()), state))
    }
}

#[test]
fn guarded_operations_require_a_bound_native_owner() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, _) = sensitive_input(&s, 160, None);
    focus(&field);
    let t = ticket(160, heard(&s, &mut Log::new(), 160));
    assert_eq!(
        WindowsEditors.fill_if(t, &SensitiveText::new(MARKER.into()), &|| true),
        Err(Refused::Stale)
    );
    assert_eq!(
        WindowsEditors.show_if(t, true, &|| true),
        Err(Refused::Stale)
    );
    assert!(matches!(
        WindowsEditors.take_into_if(t, &mut [0; 8], &|| true),
        Err(Refused::Stale)
    ));
    assert_eq!(text(WindowsEditors.take(t)), Ok(String::new()));
    blur_all(&s);
}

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
                    let original = run_on_main_thread(move || WindowsEditors.take(current))
                        .await
                        .unwrap();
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
    laid_out(&view);
    let input = input_of(&view).expect("input");
    (view, input)
}

/// An area, as a laid-out field has: the keyboard acts only on a field it can see.
fn laid_out(view: &NshView) {
    view.state_mut().frame = Bounds::new(Point::default(), Size::new(Points(200.0), Points(40.0)));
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

/// A return held while the focus moves to a field, as from a button that hands it over, submits
/// nothing there until a fresh press, which submits once. Its repeats still break lines with Shift.
#[test]
fn an_ordinary_held_return_submits_no_field_it_moves_to() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, input) = mount_input(
        &s,
        170,
        nsh_core::ROOT_ID,
        InputConfig {
            multiline: true,
            submit_behavior: Some(nsh_core::SubmitBehavior::Submit),
            ..Default::default()
        },
    );
    focus(&field);
    let submits = |down: bool, repeat: bool, shift: bool| {
        let event = KeyEvent {
            repeat,
            modifiers: Modifiers {
                shift,
                ..Modifiers::default()
            },
            ..key(VK_RETURN.0, down)
        };
        crate::input::dispatch_key(&s, event, crate::input::KeyOrigin::Native);
        (s.take_events().iter())
            .filter(|(_, kind, _)| *kind == EventKind::SubmitEditing)
            .count()
    };
    assert_eq!(submits(true, true, false), 0, "held from before");
    assert_eq!(submits(true, true, false), 0);
    assert_eq!(submits(false, false, false), 0);
    assert_eq!(submits(true, false, false), 1, "a fresh press");
    assert_eq!(submits(true, true, false), 0, "and only that one");
    assert_eq!(input.text(), "");
    assert_eq!(submits(true, true, true), 0);
    assert_ne!(input.text(), "", "a held Shift+Return breaks lines");
    blur_all(&s);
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

/// A draft typed into the focused field through the splice a typing key commits with, under the
/// field's side of the owner check (`owns_edit`), for the focus interval a key removed now would
/// find: setup, not a typing test. The window's side (the hook, the input method) is the pump
/// tests' (`tests::typing`), whose fixture has a shown window. `Stale` when the field would not
/// own the key.
fn try_draft(s: &Rc<Surface>, text: &str) -> Result<(), Refused> {
    let view = super::super::receiving(s).ok_or(Refused::Stale)?;
    let input = input_of(&view).ok_or(Refused::Stale)?;
    let generation = focus_at_removal(s, s.input_root().id())
        .ok()
        .flatten()
        .flatten()
        .ok_or(Refused::Stale)?;
    let owns = || input.owns_edit(s, &view, generation);
    if !owns() {
        return Err(Refused::Stale);
    }
    let mut units = super::draft_units(text);
    let max = input.config.borrow().max_length;
    let result = input.splice(
        &view,
        &units,
        max,
        &|| owns().then_some(()).ok_or(Refused::Stale),
        &owns,
    );
    wipe_units(&mut units);
    result?;
    input.typed(s, &view);
    Ok(())
}

/// [`try_draft`], which must go in.
fn draft(s: &Rc<Surface>, text: &str) {
    assert_eq!(
        try_draft(s, text),
        Ok(()),
        "the focused field owns the draft"
    );
}

/// A fresh press of `event`'s key as the thread's hook records it at removal
/// (`turn::claim`), then its dispatch.
fn press(s: &Rc<Surface>, event: KeyEvent) -> bool {
    if let Ok(Some(owner)) = focus_at_removal(s, s.input_root().id()) {
        crate::input::hold_press(crate::input::press_slot(&event), event.vk, owner);
    }
    crate::input::key(s, event)
}

/// A protected release's removal: the press ends there, and the release reaches nothing else.
fn release_removed(event: KeyEvent) {
    crate::input::retire_press(crate::input::press_slot(&event));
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
    draft(&surface, MARKER);
    submit(&surface, &view, &input, false);
    paste(&surface, &view, &input);
    let events = surface.take_events();
    let others: Vec<_> = events
        .iter()
        .map(|(_, kind, _)| *kind)
        .filter(|kind| *kind != EventKind::SensitiveChange)
        .collect();
    assert_eq!(others, [EventKind::SubmitEditing, EventKind::PasteRequest]);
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
            count: 0,
            stamp: 0,
            splice: None,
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
fn deleting_the_last_character_masks_the_next_draft() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (view, input) = sensitive_input(&s, 41, None);
    focus(&view);
    draft(&s, "x");
    let mut log = Log::new();
    let first = ticket(41, heard(&s, &mut log, 41));
    assert!(WindowsEditors.show(first, true).unwrap().shown);
    send_key(&input, VK_BACK.0, Modifiers::default());
    process(&s, &view, &input);
    let empty = heard(&s, &mut log, 41);
    assert!(!empty.filled && !empty.shown);
    draft(&s, "y");
    assert_ne!(input.bits() & TXTBIT_USEPASSWORD, 0);
    blur_all(&s);
}

fn seed(t: Ticket) -> Ticket {
    let state = WindowsEditors
        .fill(t, &SensitiveText::new("x".into()))
        .unwrap();
    ticket(t.node, state)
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
    assert_eq!(editors.show(ticket(41, first), true), Err(Refused::Stale));
    let shown = editors.show(seed(ticket(41, first)), true).expect("reveal");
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
    assert_eq!(text(editors.take(ticket(41, filled))), Ok("xsk-1".into()));
}

#[test]
fn windows_editors_take_fill_show_and_clear_only_the_current_epoch() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    let mut log = Log::new();
    let (view, input) = sensitive_input(&surface, 42, Some(6));
    let editors = WindowsEditors;
    focus(&view);
    draft(&surface, "abc");
    let stale = heard(&surface, &mut log, 42);
    draft(&surface, "d");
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
    assert_eq!(
        try_draft(&surface, "😀😀😀😀😀"),
        Err(Refused::TooLong),
        "a typing edit past the limit goes in not at all"
    );
    assert_eq!(try_draft(&surface, "😀😀😀😀"), Ok(()));
    current.set(ticket(43, heard(&surface, &mut log, 43)));
    assert_eq!(take(), "😀😀😀😀");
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
        .show(seed(ticket(50, heard(&a, &mut la, 50))), true)
        .expect("reveal");
    let queued = seed(ticket(51, heard(&a, &mut la, 51)));
    let elsewhere = editors
        .show(seed(ticket(52, heard(&b, &mut lb, 52))), true)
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
    editors.clear(ticket(51, heard(&a, &mut la, 51))).unwrap();
    focus(&masked_view);
    draft(&a, "k1");
    let shown = editors
        .show(ticket(51, heard(&a, &mut la, 51)), true)
        .expect("reveal");
    assert!(super::super::key(
        &a,
        &key(VK_RETURN.0, true),
        crate::input::KeyOrigin::Native
    ));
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
    draft(&surface, "abc");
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
fn a_field_leaves_escape_with_shift_or_the_windows_key_alone() {
    let surface = Surface::new(Default::default());
    surface.record_events();
    for (id, config) in [(54, InputConfig::default()), (55, sensitive_config(None))] {
        let (view, _input) = mount_input(&surface, id, ROOT_ID, config);
        focus(&view);
        let escape = |modifiers| {
            surface.take_events();
            let event = KeyEvent {
                modifiers,
                ..key(VK_ESCAPE.0, true)
            };
            let used = crate::input::key(&surface, event);
            let told = surface.take_events().iter().any(|(node, kind, payload)| {
                let escape = PayloadValue::Str("Escape".into());
                (*node, *kind) == (id, EventKind::KeyPress)
                    && *payload == EventPayload::Map(vec![("key", escape)])
            });
            (used, told, focused(&surface).is_some())
        };
        let none = Modifiers::default();
        for held in [
            Modifiers {
                shift: true,
                ..none
            },
            Modifiers { meta: true, ..none },
        ] {
            assert_eq!(escape(held), (false, false, true), "field {id}, {held:?}");
        }
        assert_eq!(escape(none), (true, true, false), "field {id}");
    }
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
    press(&surface, key(0x41, true));
    blur_all(&surface);
    surface.take_events();
    let repeated = KeyEvent {
        repeat: true,
        ..key(0x41, true)
    };
    assert!(crate::input::sensitive_repeat(&surface, &repeated));
    assert!(crate::input::key(&surface, repeated));
    // A release dispatched late still finds the press and goes nowhere; its removal ended it.
    assert!(crate::input::key(&surface, key(0x41, false)));
    release_removed(key(0x41, false));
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
    super::super::value(&view, "held", 0, 0);
    assert!(input.pending.borrow().is_some());
    config(&surface, &view, &sensitive_config(None));
    sync(&surface);
    assert!(!input.is_composing());
    assert!(input.pending.borrow().is_none());
    assert!(input.composed.borrow().is_none());
    assert!(input.with_editor(Editor::is_empty).unwrap());
    surface.take_events();
    super::super::key(
        &surface,
        &key(VK_RETURN.0, true),
        crate::input::KeyOrigin::Native,
    );
    assert!(
        surface
            .take_events()
            .iter()
            .any(|(_, kind, _)| *kind == EventKind::SubmitEditing),
        "Return submits"
    );
}

#[test]
fn a_paste_choice_is_bound_to_the_selection_and_spent_once() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, _) = sensitive_input(&s, 141, None);
    focus(&field);
    draft(&s, MARKER);
    let menu = || {
        super::super::context_menu(&s, &field, None);
        crate::chrome::pending_paste(&s)
    };
    let old = menu();
    set_selection(&field, 0, 1);
    s.take_events();
    old(&s);
    assert!(s.take_events().is_empty(), "selection moved");
    let paste = menu();
    paste(&s);
    paste(&s);
    assert_eq!(
        s.take_events(),
        [(141, EventKind::PasteRequest, EventPayload::None)]
    );
    blur_all(&s);
}

#[test]
fn a_paste_choice_cannot_follow_a_field_into_a_new_visit() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, _) = sensitive_input(&s, 142, None);
    super::super::context_menu(&s, &field, None);
    let before_blur = crate::chrome::pending_paste(&s);
    blur_all(&s);
    focus(&field);
    s.take_events();
    before_blur(&s);
    assert!(s.take_events().is_empty());
    super::super::context_menu(&s, &field, None);
    let paste = crate::chrome::pending_paste(&s);
    mount(
        &s,
        [
            MountItem::Remove { id: 142 },
            MountItem::Insert {
                parent: ROOT_ID,
                child: 142,
                before: None,
            },
        ],
    );
    focus(&field);
    s.take_events();
    paste(&s);
    assert!(s.take_events().is_empty());
    blur_all(&s);
}

#[test]
fn an_ordinary_paste_menu_cannot_follow_promotion_to_sensitive() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, _) = mount_input(
        &s,
        144,
        ROOT_ID,
        InputConfig {
            paste_behavior: PasteBehavior::Request,
            ..Default::default()
        },
    );
    super::super::context_menu(&s, &field, None);
    let paste = crate::chrome::pending_paste(&s);
    config(&s, &field, &sensitive_config(None));
    sync(&s);
    s.take_events();
    paste(&s);
    assert!(s.take_events().is_empty());
    blur_all(&s);
}

#[test]
fn a_paste_press_does_not_turn_into_a_shortcut_when_ctrl_is_released() {
    for shift in [false, true] {
        paste_repeat_after_modifier_release(shift);
    }
}

fn paste_repeat_after_modifier_release(shift: bool) {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, _) = sensitive_input(&s, 145, None);
    focus(&field);
    let mut press = key(0x56, true);
    press.modifiers.ctrl = true;
    press.modifiers.shift = shift;
    s.take_events();
    assert!(crate::input::key(&s, press));
    let seen = Rc::new(Cell::new(0));
    let calls = seen.clone();
    s.shortcuts.borrow_mut().push(Box::new(move |_| {
        calls.set(calls.get() + 1);
        true
    }));
    assert!(crate::input::key(
        &s,
        KeyEvent {
            repeat: true,
            ..key(0x56, true)
        }
    ));
    assert_eq!(seen.get(), 0);
    assert!(crate::input::key(&s, key(0x56, false)));
    assert_eq!(
        s.take_events(),
        [(145, EventKind::PasteRequest, EventPayload::None)]
    );
    let mut settings = key(0xBC, true);
    settings.modifiers.ctrl = true;
    assert!(crate::input::key(&s, settings));
    assert_eq!(seen.get(), 1);
    blur_all(&s);
}

#[test]
fn system_overlays_own_only_their_windows_paste_and_return() {
    use crate::app_window::{enter, selection_fixture_window};
    for (sheet, modified) in [(false, false), (true, false), (false, true), (true, true)] {
        let s = Surface::new(Default::default());
        s.record_events();
        selection_fixture_window(&s, 148);
        let (field, _) = mount_input(
            &s,
            149,
            ROOT_ID,
            InputConfig {
                submit_behavior: Some(nsh_core::SubmitBehavior::Submit),
                ..sensitive_config(None)
            },
        );
        focus(&field);
        draft(&s, MARKER);
        let first = heard(&s, &mut Log::new(), 149);
        let alert = nsh_core::AlertDialogRequest {
            id: 1,
            title: None,
            message: None,
            cancelable: true,
            sheet,
            input: None,
            buttons: vec![nsh_core::DialogButton {
                text: "OK".into(),
                style: nsh_core::DialogButtonStyle::Default,
            }],
        };
        let press = |down: KeyEvent| {
            assert!(crate::input::key(&s, down));
            crate::input::key(
                &s,
                KeyEvent {
                    down: false,
                    ..down
                },
            );
        };
        let mut paste = key(0x56, true);
        paste.modifiers.ctrl = true;
        crate::system::show_dialog(&s, 148, &alert);
        press(paste);
        assert_eq!(
            s.take_events(),
            [(149, EventKind::PasteRequest, EventPayload::None)]
        );
        super::super::context_menu(&s, &field, None);
        let choice = crate::chrome::pending_paste(&s);
        crate::system::show_dialog(&s, ROOT_ID, &alert);
        assert!(crate::system::dialog_shown(&s));
        assert_eq!(focused(&s).as_ref(), Some(&field));
        paste.modifiers.shift = modified;
        assert!(crate::input::key(&s, paste));
        choice(&s);
        let mut submit = key(VK_RETURN.0, true);
        submit.modifiers.ctrl = modified;
        assert!(crate::input::key(&s, submit));
        assert!(!crate::system::dialog_shown(&s));
        assert!(s.take_events().is_empty());
        assert_eq!(find(ticket(149, first)).unwrap().0, field);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let calls = seen.clone();
        s.shortcuts.borrow_mut().push(Box::new(move |event| {
            calls.borrow_mut().push(event.vk);
            true
        }));
        for down in [submit, paste] {
            for held in [down, key(down.vk, true)] {
                assert!(crate::input::key(
                    &s,
                    KeyEvent {
                        repeat: true,
                        ..held
                    }
                ));
            }
            assert!(crate::input::key(&s, key(down.vk, false)));
        }
        assert_eq!(*seen.borrow(), Vec::<u16>::new());
        assert!(s.take_events().is_empty());
        paste.modifiers.shift = true;
        press(paste);
        assert_eq!(*seen.borrow(), [0x56]);
        assert!(s.take_events().is_empty());
        s.shortcuts.borrow_mut().clear();
        {
            let _other = enter(&s, 148).unwrap();
            assert!(crate::system::dialog_shown(&s));
        }
        // The field rests until the answered alert is gone, a message later.
        pump::pump_for(0);
        s.take_events();
        press(key(VK_RETURN.0, true));
        assert!(matches!(s.take_events().as_slice(), [
            (149, EventKind::SensitiveChange, _),
            (149, EventKind::SubmitEditing, EventPayload::Text { text, count: 0, stamp: 0, splice: None }),
        ] if text.is_empty()));
        crate::system::clear(&s);
        blur_all(&s);
        s.windows.borrow_mut().clear();
    }
}

#[test]
fn only_plain_main_and_keypad_return_submit_a_sensitive_field() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, _) = mount_input(
        &s,
        156,
        ROOT_ID,
        InputConfig {
            submit_behavior: Some(nsh_core::SubmitBehavior::Submit),
            ..sensitive_config(None)
        },
    );
    focus(&field);
    s.take_events();
    for extended in [false, true] {
        let enter = KeyEvent {
            scan: 0x1c,
            extended,
            ..key(VK_RETURN.0, true)
        };
        for modifiers in [
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
            Modifiers {
                shift: true,
                ..Default::default()
            },
            Modifiers {
                alt: true,
                ..Default::default()
            },
            Modifiers {
                meta: true,
                ..Default::default()
            },
        ] {
            let modified = KeyEvent {
                modifiers,
                sys: modifiers.alt,
                ..enter
            };
            assert!(crate::input::key(&s, modified));
            assert!(crate::input::key(
                &s,
                KeyEvent {
                    repeat: true,
                    ..enter
                }
            ));
            assert!(crate::input::key(
                &s,
                KeyEvent {
                    down: false,
                    ..enter
                }
            ));
            assert!(s.take_events().is_empty());
        }
        assert!(crate::input::key(&s, enter));
        assert!(crate::input::key(
            &s,
            KeyEvent {
                down: false,
                ..enter
            }
        ));
        assert!(matches!(s.take_events().as_slice(), [
            (156, EventKind::SensitiveChange, _),
            (156, EventKind::SubmitEditing, EventPayload::Text { text, count: 0, stamp: 0, splice: None }),
        ] if text.is_empty()));
    }
    blur_all(&s);
}

#[test]
fn a_stale_popup_wake_leaves_the_replacement_for_its_own_window() {
    use crate::app_window::{enter, root_view, selection_fixture_window};
    let s = Surface::new(Default::default());
    s.record_events();
    selection_fixture_window(&s, 152);
    selection_fixture_window(&s, 153);
    let (a, _) = mount_input(
        &s,
        154,
        ROOT_ID,
        InputConfig {
            paste_behavior: PasteBehavior::Request,
            ..Default::default()
        },
    );
    let (b, _) = sensitive_input(&s, 155, None);
    a.insert_before(&root_view(&s, 152).unwrap(), None);
    b.insert_before(&root_view(&s, 153).unwrap(), None);
    sync(&s);
    let stale = {
        let _a = enter(&s, 152).unwrap();
        super::super::context_menu(&s, &a, None);
        crate::chrome::pending_wake(&s)
    };
    {
        let _b = enter(&s, 153).unwrap();
        super::super::context_menu(&s, &b, None);
    }
    s.take_events();
    {
        let _a = enter(&s, 152).unwrap();
        assert!(stale().is_none());
    }
    {
        let _b = enter(&s, 153).unwrap();
        let choose = crate::chrome::pending_paste(&s);
        choose(&s);
        assert_eq!(
            s.take_events(),
            [(155, EventKind::PasteRequest, EventPayload::None)]
        );
        blur_all(&s);
    }
    s.windows.borrow_mut().clear();
}

#[test]
fn a_host_edit_menu_command_belongs_to_the_focused_auxiliary_field() {
    use crate::app_window::{enter, root_view, selection_fixture_window};
    let s = Surface::new(Default::default());
    s.record_events();
    selection_fixture_window(&s, 150);
    let (field, _) = sensitive_input(&s, 151, None);
    field.insert_before(&root_view(&s, 150).unwrap(), None);
    sync(&s);
    {
        let _other = enter(&s, 150).unwrap();
        focus(&field);
    }
    let open = || {
        assert_eq!(s.input_root().id(), ROOT_ID);
        mount(
            &s,
            [MountItem::Command {
                id: 151,
                command: Command::OpenEditMenu {
                    bounds: Bounds::default(),
                    actions: vec![nsh_core::EditAction::Paste],
                },
            }],
        );
        crate::chrome::pending_paste(&s)
    };
    s.take_events();
    let wrong = open();
    wrong(&s);
    assert!(s.take_events().is_empty());
    let right = open();
    {
        let _other = enter(&s, 150).unwrap();
        right(&s);
        right(&s);
        assert_eq!(
            s.take_events(),
            [(151, EventKind::PasteRequest, EventPayload::None)]
        );
        blur_all(&s);
    }
    s.windows.borrow_mut().clear();
}

#[test]
fn focused_return_masks_before_submit_and_retires_the_reveal_ticket() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, _) = mount_input(
        &s,
        147,
        ROOT_ID,
        InputConfig {
            submit_behavior: Some(nsh_core::SubmitBehavior::Submit),
            ..sensitive_config(None)
        },
    );
    focus(&field);
    draft(&s, MARKER);
    let first = heard(&s, &mut Log::new(), 147);
    let shown = WindowsEditors.show(ticket(147, first), true).unwrap();
    assert!(crate::input::key(&s, key(VK_RETURN.0, true)));
    let events = s.take_events();
    let [
        (147, EventKind::SensitiveChange, state),
        (
            147,
            EventKind::SubmitEditing,
            EventPayload::Text {
                text,
                count: 0,
                stamp: 0,
                splice: None,
            },
        ),
    ] = events.as_slice()
    else {
        panic!("expected a masked ticket followed by a single submit");
    };
    assert!(text.is_empty());
    let masked = SensitiveState::from_payload(state).unwrap();
    assert_eq!((masked.filled, masked.shown), (true, false));
    assert_eq!(
        WindowsEditors.show(ticket(147, shown), true),
        Err(Refused::Stale)
    );
    assert!(WindowsEditors.take(ticket(147, masked)).unwrap().0.as_str() == MARKER);
    assert_eq!(focused(&s), Some(field));
    blur_all(&s);
}

#[test]
fn local_commands_wait_for_an_observed_live_editor() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, _) = sensitive_input(&s, 146, None);
    focus(&field);
    let mut paste = key(0x56, true);
    paste.modifiers.ctrl = true;
    let press = |down: KeyEvent| {
        assert!(crate::input::key(&s, down));
        crate::input::key(
            &s,
            KeyEvent {
                down: false,
                ..down
            },
        );
    };
    field
        .state_mut()
        .events
        .set(EventKind::SensitiveChange, false);
    sync(&s);
    s.take_events();
    press(paste);
    press(key(VK_RETURN.0, true));
    let mut modified = paste;
    modified.modifiers.shift = true;
    press(modified);
    press(KeyEvent {
        vk: VK_RETURN.0,
        ..modified
    });
    assert!(s.take_events().is_empty());
    assert_eq!(focused(&s).as_ref(), Some(&field));
    field
        .state_mut()
        .events
        .set(EventKind::SensitiveChange, true);
    sync(&s);
    let first = heard(&s, &mut Log::new(), 146);
    assert_eq!((first.filled, first.shown), (false, false));
    press(paste);
    assert_eq!(
        s.take_events(),
        [(146, EventKind::PasteRequest, EventPayload::None)]
    );
    blur_all(&s);
}

#[test]
fn local_paste_and_return_precede_shortcuts_without_repeating() {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_INSERT;
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, _) = mount_input(
        &s,
        143,
        ROOT_ID,
        InputConfig {
            submit_behavior: Some(nsh_core::SubmitBehavior::Submit),
            ..sensitive_config(None)
        },
    );
    focus(&field);
    s.shortcuts.borrow_mut().push(Box::new(|_| true));
    s.take_events();
    for (vk, ctrl, shift) in [
        (0x56, true, false),
        (VK_INSERT.0, false, true),
        (VK_RETURN.0, false, false),
    ] {
        let press = KeyEvent {
            modifiers: Modifiers {
                ctrl,
                shift,
                ..Default::default()
            },
            ..key(vk, true)
        };
        assert!(crate::input::key(&s, press));
        assert!(crate::input::key(
            &s,
            KeyEvent {
                repeat: true,
                ..press
            }
        ));
        assert!(crate::input::key(
            &s,
            KeyEvent {
                down: false,
                ..press
            }
        ));
    }
    let events = s.take_events();
    let [
        (143, EventKind::PasteRequest, EventPayload::None),
        (143, EventKind::PasteRequest, EventPayload::None),
        (143, EventKind::SensitiveChange, state),
        (
            143,
            EventKind::SubmitEditing,
            EventPayload::Text {
                text,
                count: 0,
                stamp: 0,
                splice: None,
            },
        ),
    ] = events.as_slice()
    else {
        panic!("expected two paste requests and one masked submit");
    };
    assert!(text.is_empty());
    let masked = SensitiveState::from_payload(state).unwrap();
    assert_eq!((masked.filled, masked.shown), (false, false));
    assert_eq!(focused(&s), Some(field));
    blur_all(&s);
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
    assert!(super::super::key(
        &surface,
        &shortcut,
        crate::input::KeyOrigin::Native
    ));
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

fn modal_surface() -> Rc<Surface> {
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
    surface
}

#[test]
fn native_modal_cancel_retires_before_mount_teardown() {
    let surface = modal_surface();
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
        .show(seed(ticket(82, heard(&surface, &mut log, 82))), true)
        .unwrap();
    let _window = enter(&surface, 80).unwrap();
    focus(&field);
    draft(&surface, MARKER);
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
    draft(&surface, "abc");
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
    assert_ne!(attached.visit, before.visit);
    assert_eq!((attached.filled, attached.shown), (false, false));
    assert_eq!(editors.show(ticket(61, before), true), Err(Refused::Stale));
    assert_eq!(
        editors.show(ticket(61, attached), true),
        Err(Refused::Stale)
    );
    focus(&view);
    draft(&surface, MARKER);
    let shown = editors
        .show(ticket(61, heard(&surface, &mut log, 61)), true)
        .unwrap();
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
    assert_eq!(try_draft(&surface, "late"), Err(Refused::Stale));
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
    draft(&s, MARKER);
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
        draft(&s, MARKER);
        let shown = WindowsEditors
            .show(ticket(94, heard(&s, &mut log, 94)), true)
            .unwrap();
        main_visible(&s, visible, minimized);
        assert_eq!(input.with_editor(Editor::is_empty), Some(true));
        assert_eq!(WindowsEditors.clear(ticket(94, shown)), Err(Refused::Stale));
        focus(&field);
        assert_eq!(try_draft(&s, "late"), Err(Refused::Stale));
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
    draft(&s, MARKER);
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
    assert_eq!(
        try_draft(&s, "fresh"),
        Err(Refused::Stale),
        "a field nobody observes takes no typing"
    );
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

/// Pages change at once unless they ask for a motion.
fn sliding(id: NodeId) -> MountItem {
    MountItem::ScreenConfig {
        id,
        config: Box::new(nsh_core::ScreenConfig {
            animation: nsh_core::ScreenAnimation::Slide,
            ..Default::default()
        }),
    }
}

fn stack_surface() -> Rc<Surface> {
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
            sliding(101),
            insert(100, 101),
            MountItem::Create {
                id: 102,
                kind: ViewKind::Screen,
            },
            sliding(102),
            insert(100, 102),
        ],
    );
    s
}

#[test]
fn native_back_retires_the_outgoing_screen_during_the_pop() {
    let s = stack_surface();
    let (field, input) = mount_input(&s, 103, 102, sensitive_config(None));
    focus(&field);
    draft(&s, MARKER);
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
    let press = || press(&s, key(0x41, true));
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
    release_removed(key(0x41, false));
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
    let focus = |editing| {
        let mut focus = nsh_core::keymap::KeyFocus::default();
        focus.editing = editing;
        focus
    };
    assert_eq!(
        crate::keymap::typed(
            &s,
            &table,
            &event,
            nsh_core::ROOT_ID,
            focus(false),
            || Some("a".into())
        ),
        KeyMatch::Fire(42)
    );
    assert_eq!(
        crate::keymap::typed(
            &s,
            &table,
            &event,
            nsh_core::ROOT_ID,
            focus(true),
            || panic!("read an excluded character")
        ),
        KeyMatch::None
    );
}

#[test]
fn promotion_erases_ordinary_undo_and_keeps_the_placeholder_out_of_the_value() {
    let s = Surface::new(Default::default());
    s.record_events();
    let (field, input) = mount_input(&s, 114, ROOT_ID, InputConfig::default());
    focus(&field);
    char_input(&s, "z");
    assert_ne!(input.send(EM_CANUNDO, 0, 0).0.0, 0);
    let mut sensitive = sensitive_config(None);
    sensitive.placeholder = "••••••••".into();
    config(&s, &field, &sensitive);
    sync(&s);
    let state = heard(&s, &mut Log::new(), 114);
    assert!(!state.filled && !state.shown);
    assert_eq!(input.send(EM_CANUNDO, 0, 0).0.0, 0);
    assert!(input.placeholder_layout().is_some());
    input.composing.set(Some((0, 1)));
    assert!(input.placeholder_layout().is_none());
    input.composing.set(None);
    assert!(
        super::super::accessible_value(&field)
            .unwrap()
            .text
            .is_empty()
    );
    blur_all(&s);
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
    draft(&s, MARKER);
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
    press(&s, key(0x41, true));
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

#[test]
fn fresh_input_in_a_sibling_window_neither_edits_nor_submits_the_retained_field() {
    use crate::app_window::{enter, root_view, selection_fixture_window};
    let s = Surface::new(Default::default());
    s.record_events();
    selection_fixture_window(&s, 120);
    root_view(&s, 120)
        .unwrap()
        .state_mut()
        .events
        .set(EventKind::KeyDown, true);
    let (field, input) = sensitive_input(&s, 121, None);
    focus(&field);
    draft(&s, MARKER);
    window_focus(&s, false);
    let state = heard(&s, &mut Log::new(), 121);
    let paste = || KeyEvent {
        time: None,
        modifiers: Modifiers {
            ctrl: true,
            ..Default::default()
        },
        ..key(0x56, true)
    };
    {
        let _root = enter(&s, 120).unwrap();
        window_focus(&s, true);
        let active = input.active.get();
        crate::input::key(&s, key(0x41, true));
        assert_eq!(try_draft(&s, "b"), Err(Refused::Stale));
        crate::input::key(&s, paste());
        crate::input::key(&s, key(VK_RETURN.0, true));
        let events = s.take_events();
        assert!(
            events
                .iter()
                .any(|(id, k, _)| *id == 120 && *k == EventKind::KeyDown)
        );
        let wrong: Vec<_> = events
            .iter()
            .filter(|(id, _, _)| *id == 121)
            .map(|(_, k, _)| *k)
            .collect();
        assert_eq!((active, wrong), (false, vec![]));
        assert_eq!(focused(&s), Some(field.clone()));
        window_focus(&s, false);
    }
    window_focus(&s, true);
    assert!(input.active.get());
    assert_eq!(
        text(WindowsEditors.take(ticket(121, state))),
        Ok(MARKER.into())
    );
    assert!(crate::input::key(&s, paste()));
    assert!(
        s.take_events()
            .iter()
            .any(|(id, k, _)| *id == 121 && *k == EventKind::PasteRequest)
    );
    blur_all(&s);
    let (ordinary, editor) = mount_input(&s, 128, ROOT_ID, InputConfig::default());
    ordinary.insert_before(&root_view(&s, 120).unwrap(), None);
    {
        let _root = enter(&s, 120).unwrap();
        focus(&ordinary);
        char_input(&s, "local");
        assert_eq!(editor.text(), "local");
        assert!(crate::input::key(&s, key(VK_RETURN.0, true)));
        assert!(
            s.take_events()
                .iter()
                .any(|(id, k, _)| *id == 128 && *k == EventKind::SubmitEditing)
        );
    }
    blur_all(&s);
    s.windows.borrow_mut().clear();
}

fn outgoing_screen(action: MountItem, animated: bool) {
    let s = stack_surface();
    let (field, input) = mount_input(&s, 103, 102, sensitive_config(None));
    let fresh = heard(&s, &mut Log::new(), 103);
    let filled = WindowsEditors
        .fill(ticket(103, fresh), &SensitiveText::new(MARKER.into()))
        .unwrap();
    let shown = WindowsEditors.show(ticket(103, filled), true).unwrap();
    assert_eq!(focused(&s), None);
    mount(
        &s,
        [
            MountItem::Create {
                id: 104,
                kind: ViewKind::Screen,
            },
            MountItem::ScreenConfig {
                id: 104,
                config: Box::new(nsh_core::ScreenConfig {
                    animation: if animated {
                        nsh_core::ScreenAnimation::Slide
                    } else {
                        nsh_core::ScreenAnimation::None
                    },
                    ..Default::default()
                }),
            },
            action,
        ],
    );
    assert_eq!(s.view(102).unwrap().state().concealed, !animated);
    assert_eq!(input.with_editor(Editor::is_empty), Some(true));
    sync(&s);
    focus(&field);
    assert_eq!(focused(&s), None);
    assert_eq!(
        WindowsEditors.take(ticket(103, shown)).map(|_| ()),
        Err(Refused::Stale)
    );
}

#[test]
fn a_push_retires_the_previous_top_even_while_drawn() {
    for animated in [false, true] {
        outgoing_screen(
            MountItem::Insert {
                parent: 100,
                child: 104,
                before: None,
            },
            animated,
        );
    }
}

#[test]
fn a_stack_reorder_retires_the_outgoing_top_before_animation() {
    outgoing_screen(
        MountItem::Insert {
            parent: 100,
            child: 101,
            before: None,
        },
        true,
    );
}

fn focus_command(id: NodeId, command: Command) -> MountItem {
    MountItem::Command { id, command }
}

#[test]
fn a_mount_focus_waits_for_admission_but_respects_later_commands() {
    for (last, expected) in [
        (None, Some(122)),
        (Some((122, Command::Blur)), None),
        (Some((ROOT_ID, Command::Blur)), None),
        (Some((123, Command::Focus)), Some(123)),
    ] {
        let s = Surface::new(Default::default());
        s.record_events();
        mount_input(&s, 123, ROOT_ID, InputConfig::default());
        let mut events = EventMask::default();
        events.set(EventKind::SensitiveChange, true);
        {
            let mut m = s.mounter.borrow_mut();
            for item in [
                MountItem::Create {
                    id: 122,
                    kind: ViewKind::Input,
                },
                MountItem::Input {
                    id: 122,
                    config: Box::new(sensitive_config(None)),
                },
                MountItem::Insert {
                    parent: ROOT_ID,
                    child: 122,
                    before: None,
                },
                MountItem::Events { id: 122, events },
                focus_command(122, Command::Focus),
            ] {
                m.apply(&s, &item);
            }
            if let Some((id, command)) = last {
                m.apply(&s, &focus_command(id, command));
            }
            m.end_batch(&s);
        }
        assert_eq!(focused(&s).map(|v| v.id()), expected);
        laid_out(&s.view(122).unwrap());
        if expected == Some(122) {
            draft(&s, MARKER);
        } else {
            assert_eq!(try_draft(&s, MARKER), Err(Refused::Stale));
        }
        let current = heard(&s, &mut Log::new(), 122);
        let want = if expected == Some(122) { MARKER } else { "" };
        assert_eq!(
            text(WindowsEditors.take(ticket(122, current))),
            Ok(want.into())
        );
        blur_all(&s);
    }
}

#[test]
fn explicit_blur_cancels_autofocus_before_the_window_opens() {
    for blur in [124, ROOT_ID] {
        let s = Surface::new(Default::default());
        main_visible(&s, false, false);
        mount_input(
            &s,
            124,
            ROOT_ID,
            InputConfig {
                auto_focus: true,
                ..sensitive_config(None)
            },
        );
        mount(&s, [focus_command(blur, Command::Blur)]);
        main_visible(&s, true, false);
        assert_eq!(focused(&s), None);
    }
}

#[test]
fn promoting_an_unattached_input_preserves_its_pending_autofocus() {
    let s = Surface::new(Default::default());
    let auto = InputConfig {
        auto_focus: true,
        ..Default::default()
    };
    mount(
        &s,
        [
            MountItem::Create {
                id: 125,
                kind: ViewKind::Input,
            },
            MountItem::Input {
                id: 125,
                config: Box::new(auto.clone()),
            },
            MountItem::Input {
                id: 125,
                config: Box::new(InputConfig {
                    sensitive: true,
                    secure: true,
                    ..auto
                }),
            },
            MountItem::Insert {
                parent: ROOT_ID,
                child: 125,
                before: None,
            },
        ],
    );
    assert_eq!(focused(&s).map(|v| v.id()), Some(125));
    blur_all(&s);
}

#[test]
fn failed_clear_on_escape_exits_the_field_without_dismissing_its_modal() {
    let s = modal_surface();
    let (field, input) = mount_input(&s, 71, 70, sensitive_config(None));
    field.state_mut().events.set(EventKind::Blur, true);
    focus(&field);
    draft(&s, MARKER);
    let before = heard(&s, &mut Log::new(), 71);
    crate::richedit::fail_next_set_text();
    let escape = || {
        assert!(crate::input::key(&s, key(VK_ESCAPE.0, true)));
        crate::input::key(&s, key(VK_ESCAPE.0, false));
        s.take_events()
            .into_iter()
            .filter_map(|(id, k, _)| {
                matches!(k, EventKind::Blur | EventKind::Dismiss).then_some((id, k))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(escape(), [(71, EventKind::Blur)]);
    assert_eq!(focused(&s), None);
    assert!(input.editor.borrow().is_none());
    assert_eq!(
        WindowsEditors.show(ticket(71, before), true),
        Err(Refused::Stale)
    );
    assert_eq!(escape(), [(70, EventKind::Dismiss)]);
}

#[test]
fn main_and_keypad_enter_have_independent_press_owners() {
    let s = Surface::new(Default::default());
    s.record_events();
    s.root.state_mut().events.set(EventKind::KeyUp, true);
    let (field, _) = sensitive_input(&s, 126, None);
    let enter = |extended, down| KeyEvent {
        scan: 0x1c,
        extended,
        ..key(VK_RETURN.0, down)
    };
    focus(&field);
    crate::input::key(&s, enter(false, true));
    blur_all(&s);
    s.take_events();
    crate::input::key(&s, enter(true, true));
    let protected = crate::input::key(&s, enter(false, false));
    crate::input::key(&s, enter(true, false));
    let releases: Vec<_> = s
        .take_events()
        .into_iter()
        .filter_map(|(_, kind, payload)| match (kind, payload) {
            (EventKind::KeyUp, EventPayload::Key(event)) => Some(event.code.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(releases, ["NumpadEnter"]);
    assert!(protected);
}

#[test]
fn refocusing_the_same_editor_does_not_reclaim_an_old_press() {
    let s = Surface::new(Default::default());
    let (field, _) = sensitive_input(&s, 127, None);
    let repeat = KeyEvent {
        repeat: true,
        ..key(0x41, true)
    };
    focus(&field);
    for deactivate in [false, true] {
        press(&s, key(0x41, true));
        assert!(!crate::input::sensitive_repeat(&s, &repeat));
        if deactivate {
            window_focus(&s, false);
            window_focus(&s, true);
        } else {
            blur_all(&s);
            focus(&field);
        }
        let blocked = crate::input::sensitive_repeat(&s, &repeat);
        assert!(crate::input::key(&s, key(0x41, false)));
        assert!(blocked);
    }
    blur_all(&s);
}

#[test]
fn an_unattached_autofocus_does_not_cost_another_field_its_frame() {
    let s = Surface::new(Default::default());
    let request = |id| MountItem::Input {
        id,
        config: Box::new(InputConfig {
            auto_focus: true,
            ..Default::default()
        }),
    };
    let insert = |child| MountItem::Insert {
        parent: ROOT_ID,
        child,
        before: None,
    };
    mount(
        &s,
        [
            MountItem::Create {
                id: 130,
                kind: ViewKind::Input,
            },
            request(130),
            MountItem::Create {
                id: 131,
                kind: ViewKind::Input,
            },
            request(131),
            insert(131),
        ],
    );
    s.step_frame_clients_at(0.01);
    assert_eq!(focused(&s).map(|v| v.id()), Some(131));
    char_input(&s, "local");
    assert_eq!(input_of(&s.view(131).unwrap()).unwrap().text(), "local");
    mount(&s, [insert(130)]);
    s.step_frame_clients_at(0.02);
    assert_eq!(focused(&s).map(|v| v.id()), Some(131));
    blur_all(&s);
}

#[test]
fn an_ineligible_sensitive_request_cannot_block_ordinary_sibling_autofocus() {
    use crate::app_window::{enter, root_view, selection_fixture_window};
    for discarded in [false, true] {
        let s = Surface::new(Default::default());
        s.record_events();
        let (_, a) = sensitive_input(&s, 132, None);
        if discarded {
            crate::richedit::fail_next_set_text();
            let state = heard(&s, &mut Log::new(), 132);
            assert_eq!(
                WindowsEditors.clear(ticket(132, state)),
                Err(Refused::Stale)
            );
            assert!(a.editor.borrow().is_none());
        } else {
            main_visible(&s, false, false);
        }
        mount(&s, [focus_command(132, Command::Focus)]);
        selection_fixture_window(&s, 133);
        container(&s, 134);
        s.view(134)
            .unwrap()
            .insert_before(&root_view(&s, 133).unwrap(), None);
        let _root = enter(&s, 133).unwrap();
        let (field, editor) = mount_input(
            &s,
            135,
            134,
            InputConfig {
                auto_focus: true,
                ..Default::default()
            },
        );
        assert_eq!(focused(&s), Some(field.clone()));
        s.step_frame_clients_at(0.01);
        assert_eq!(focused(&s), Some(field.clone()));
        char_input(&s, "local");
        assert_eq!(editor.text(), "local");
        main_visible(&s, true, false);
        assert_eq!(focused(&s), Some(field));
        blur_all(&s);
        s.windows.borrow_mut().clear();
    }
}

#[test]
fn a_first_show_can_defer_focus_but_a_retired_editor_cannot_reserve_it() {
    let s = Surface::new(Default::default());
    main_visible(&s, false, false);
    let (field, _) = sensitive_input(&s, 136, None);
    mount(&s, [focus_command(136, Command::Focus)]);
    main_visible(&s, true, false);
    assert_eq!(focused(&s), Some(field));
    main_visible(&s, false, false);
    mount(&s, [focus_command(136, Command::Focus)]);
    main_visible(&s, true, false);
    assert_eq!(focused(&s), None);
}

#[test]
fn retained_screen_exit_reports_one_blur_but_removal_is_quiet() {
    for next in [None, Some(104), Some(101)] {
        let s = stack_surface();
        let (field, input) = mount_input(&s, 103, 102, sensitive_config(None));
        field.state_mut().events.set(EventKind::Blur, true);
        focus(&field);
        draft(&s, MARKER);
        let shown = WindowsEditors
            .show(ticket(103, heard(&s, &mut Log::new(), 103)), true)
            .unwrap();
        match next {
            None => mount(&s, [MountItem::Remove { id: 103 }]),
            Some(child) => mount(
                &s,
                [
                    MountItem::Create {
                        id: 104,
                        kind: ViewKind::Screen,
                    },
                    MountItem::Insert {
                        parent: 100,
                        child,
                        before: None,
                    },
                ],
            ),
        }
        assert_eq!(focused(&s), None);
        assert_eq!(input.with_editor(Editor::is_empty), Some(true));
        assert_ne!(
            input.with_editor(|e| e.props().bits).unwrap() & TXTBIT_USEPASSWORD,
            0
        );
        assert_eq!(
            WindowsEditors.clear(ticket(103, shown)),
            Err(Refused::Stale)
        );
        let blurs = || {
            s.take_events()
                .iter()
                .filter(|(id, k, _)| *id == 103 && *k == EventKind::Blur)
                .count()
        };
        assert_eq!(blurs(), usize::from(next.is_some()));
        s.step_frame_clients_at(1.0);
        assert_eq!(blurs(), 0);
    }
}

fn ordinary_autofocus_across_roots(immediate: bool) {
    use crate::app_window::{enter, root_view, selection_fixture_window};
    let s = Surface::new(Default::default());
    main_visible(&s, false, false);
    selection_fixture_window(&s, 137);
    container(&s, 138);
    s.view(138)
        .unwrap()
        .insert_before(&root_view(&s, 137).unwrap(), None);
    let create = |id| MountItem::Create {
        id,
        kind: ViewKind::Input,
    };
    let request = |id| MountItem::Input {
        id,
        config: Box::new(InputConfig {
            auto_focus: true,
            ..Default::default()
        }),
    };
    let insert = |parent, child| MountItem::Insert {
        parent,
        child,
        before: None,
    };
    let hidden = insert(ROOT_ID, 139);
    let visible = insert(138, 140);
    let actions = if immediate {
        [request(140), visible, hidden, request(139)]
    } else {
        [request(139), request(140), hidden, visible]
    };
    mount(&s, [create(139), create(140)]);
    mount(&s, actions);
    let _root = enter(&s, 137).unwrap();
    s.step_frame_clients_at(0.01);
    assert_eq!(focused(&s).map(|field| field.id()), Some(140));
    char_input(&s, "first");
    assert_eq!(input_of(&s.view(140).unwrap()).unwrap().text(), "first");
    assert_eq!(input_of(&s.view(139).unwrap()).unwrap().text(), "");
    main_visible(&s, true, false);
    s.step_frame_clients_at(0.02);
    assert_eq!(focused(&s).map(|field| field.id()), Some(140));
    blur_all(&s);
    s.windows.borrow_mut().clear();
}

#[test]
fn hidden_root_cannot_take_immediate_autofocus_from_a_visible_sibling() {
    ordinary_autofocus_across_roots(true);
}

#[test]
fn hidden_root_cannot_take_deferred_autofocus_from_a_visible_sibling() {
    ordinary_autofocus_across_roots(false);
}

#[test]
fn a_drafts_units_are_written_into_one_allocation_made_first() {
    let key = "k".repeat(100);
    let units = super::draft_units(&key);
    assert_eq!(units.len(), 100);
    assert_eq!(
        units.capacity(),
        100,
        "no grown-out copy of the key was freed"
    );
    assert_eq!(
        super::draft_units("a\nb"),
        [u16::from(b'a'), 13, u16::from(b'b')]
    );
}

#[test]
fn an_ordinary_dialogs_return_and_paste_hold_no_key() {
    let s = Surface::new(Default::default());
    let alert = nsh_core::AlertDialogRequest {
        id: 1,
        title: None,
        message: None,
        cancelable: true,
        sheet: false,
        input: None,
        buttons: vec![nsh_core::DialogButton {
            text: "OK".into(),
            style: nsh_core::DialogButtonStyle::Default,
        }],
    };
    let mut paste = key(0x56, true);
    paste.modifiers.ctrl = true;
    for down in [paste, key(VK_RETURN.0, true)] {
        crate::system::show_dialog(&s, ROOT_ID, &alert);
        assert!(crate::system::dialog_shown(&s));
        crate::input::key(&s, down);
        assert!(
            crate::input::held(crate::input::press_slot(&down)).is_none(),
            "no sensitive field: no hold"
        );
        crate::input::key(
            &s,
            KeyEvent {
                down: false,
                ..down
            },
        );
    }
}

#[test]
fn with_no_sensitive_input_the_hook_leaves_every_key_alone() {
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::WindowsAndMessaging::{MSG, WM_KEYDOWN},
    };

    let s = Surface::new(Default::default());
    let hwnd = crate::window::create(&s, "NSH sensitive hook test", (100, 100), None, false)
        .expect("the test window");
    let original = MSG {
        hwnd,
        message: WM_KEYDOWN,
        wParam: WPARAM(0x41),
        lParam: LPARAM(1 | (0x1E << 16)),
        ..Default::default()
    };
    let mut msg = original;
    // Even while the focus state is being changed, which consumes a key when a field lives.
    super::super::FOCUS.with(|focus| {
        let _changing = focus.borrow_mut();
        assert!(!turn::claim(&mut msg, true));
    });
    assert_eq!(
        (msg.message, msg.wParam, msg.lParam),
        (original.message, original.wParam, original.lParam)
    );
    assert_eq!(turn::stored(), None);
}
