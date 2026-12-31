// Added for Kumochi: autofocus and a held Return (docs/development/shell-nsh.md).
use nsh_core::{Command, InputConfig, MountItem, NodeId, ROOT_ID, ViewKind};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;

use super::*;

fn mount<const N: usize>(surface: &Rc<Surface>, items: [MountItem; N]) {
    let mut m = surface.mounter.borrow_mut();
    for item in &items {
        m.apply(surface, item);
    }
    m.end_batch(surface);
}

fn main_visible(s: &Surface, visible: bool, minimized: bool) {
    let mut env = s.environment.get();
    let mut state = nsh_core::desktop::WindowState::new(Default::default(), Default::default());
    state.visible = visible;
    state.minimized = minimized;
    env.window_state = Some(state);
    s.set_environment(env);
}

/// An auto-focusing input's creation and config, not yet in a window.
fn waiting(id: NodeId) -> [MountItem; 2] {
    [
        MountItem::Create {
            id,
            kind: ViewKind::Input,
        },
        MountItem::Input {
            id,
            config: Box::new(InputConfig {
                auto_focus: true,
                ..Default::default()
            }),
        },
    ]
}

fn insert(parent: NodeId, child: NodeId) -> MountItem {
    MountItem::Insert {
        parent,
        child,
        before: None,
    }
}

/// A return held while the focus moves to a field, as from a button that hands it over, submits
/// nothing there until a fresh press, which submits once. Its repeats still break lines with Shift.
#[test]
fn a_held_return_submits_no_field_it_moves_to() {
    let s = Surface::new(Default::default());
    s.record_events();
    mount(
        &s,
        [
            MountItem::Create {
                id: 170,
                kind: ViewKind::Input,
            },
            MountItem::Input {
                id: 170,
                config: Box::new(InputConfig {
                    multiline: true,
                    submit_behavior: Some(SubmitBehavior::Submit),
                    ..Default::default()
                }),
            },
            insert(ROOT_ID, 170),
        ],
    );
    let field = s.view(170).unwrap();
    field.state_mut().events.set(EventKind::SubmitEditing, true);
    let input = input_of(&field).unwrap();
    focus(&field);
    let submits = |down: bool, repeat: bool, shift: bool| {
        let event = KeyEvent {
            vk: VK_RETURN.0,
            down,
            repeat,
            modifiers: Modifiers {
                shift,
                ..Modifiers::default()
            },
            scan: 0,
            extended: false,
            sys: false,
            translated: false,
            time: Some(1),
        };
        crate::input::key(&s, event);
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

#[test]
fn an_unattached_autofocus_does_not_cost_another_field_its_frame() {
    let s = Surface::new(Default::default());
    let [create_a, config_a] = waiting(130);
    let [create_b, config_b] = waiting(131);
    mount(
        &s,
        [create_a, config_a, create_b, config_b, insert(ROOT_ID, 131)],
    );
    s.step_frame_clients_at(0.01);
    assert_eq!(focused(&s).map(|v| v.id()), Some(131));
    char_input(&s, "local");
    assert_eq!(input_of(&s.view(131).unwrap()).unwrap().text(), "local");
    mount(&s, [insert(ROOT_ID, 130)]);
    s.step_frame_clients_at(0.02);
    assert_eq!(focused(&s).map(|v| v.id()), Some(131));
    blur_all(&s);
}

fn autofocus_across_roots(immediate: bool) {
    use crate::app_window::{enter, root_view, selection_fixture_window};
    let s = Surface::new(Default::default());
    main_visible(&s, false, false);
    selection_fixture_window(&s, 137);
    mount(
        &s,
        [
            MountItem::Create {
                id: 138,
                kind: ViewKind::View,
            },
            insert(ROOT_ID, 138),
        ],
    );
    s.view(138)
        .unwrap()
        .insert_before(&root_view(&s, 137).unwrap(), None);
    let [create_hidden, hidden_wants] = waiting(139);
    let [create_visible, visible_wants] = waiting(140);
    let hidden = insert(ROOT_ID, 139);
    let visible = insert(138, 140);
    let actions = if immediate {
        [visible_wants, visible, hidden, hidden_wants]
    } else {
        [hidden_wants, visible_wants, hidden, visible]
    };
    mount(&s, [create_hidden, create_visible]);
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
    autofocus_across_roots(true);
}

#[test]
fn hidden_root_cannot_take_deferred_autofocus_from_a_visible_sibling() {
    autofocus_across_roots(false);
}

#[test]
fn a_blur_cancels_an_autofocus_waiting_for_its_window() {
    for blurred in [None, Some(124), Some(ROOT_ID)] {
        let s = Surface::new(Default::default());
        main_visible(&s, false, false);
        let [create, config] = waiting(124);
        mount(&s, [create, config, insert(ROOT_ID, 124)]);
        s.step_frame_clients_at(0.01);
        assert_eq!(focused(&s), None, "no one sees it yet");
        if let Some(id) = blurred {
            let command = Command::Blur;
            mount(&s, [MountItem::Command { id, command }]);
        }
        main_visible(&s, true, false);
        s.step_frame_clients_at(0.02);
        let expected = blurred.is_none().then_some(124);
        assert_eq!(focused(&s).map(|v| v.id()), expected);
        blur_all(&s);
    }
}
