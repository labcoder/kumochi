use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use async_channel::Receiver;
use kumochi_protocol::message::{AppearanceSettings, KumoStyle};
use nsh_core::desktop::{WindowPlacement, WindowState};
use nsh_core::element::{
    Component, Environment, IntoElement, NoEvent, ParentElement, Root, Scope, Styled, effect,
    point, signal, spawn, view, when,
};
use nsh_core::{
    ApproxTextEngine, Bounds, Core, EventKind, EventPayload, MountItem, MouseEvent, NodeId, Points,
    Size, ViewKind,
};

use super::{Attention, AttentionInput, BLOCKED, DockSample, EMPTY, watch_window};
use crate::ui::theme::secret_input;

thread_local! {
    static FIXTURE: Cell<Option<(KumoStyle, Receiver<()>)>> = const { Cell::new(None) };
    static SEEN: Cell<AttentionInput> = const { Cell::new(AttentionInput::Rest) };
}

struct Window;

impl Component for Window {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (kumo_style, remove) = FIXTURE.take().expect("the setup supplies the window");
        let appearance = signal(AppearanceSettings {
            kumo_style,
            ..AppearanceSettings::default()
        });
        let root = watch_window(view(), appearance);
        let attention = Attention::current().expect("the existing root provides the source");
        effect(move || SEEN.set(attention.get()));
        let shown = signal(true);
        spawn(async move {
            if remove.recv().await.is_ok() {
                shown.set(false);
            }
        });
        root.size_full()
            .child(when(move || shown.get(), secret_input))
    }
}

fn mount(
    style: KumoStyle,
    removed: Receiver<()>,
) -> (Core<ApproxTextEngine>, NodeId, NodeId, WindowState) {
    let size = Size::new(Points(320.0), Points(240.0));
    let bounds = Bounds::new(point(Points(800.0), Points(200.0)), size);
    let mut shown = WindowState::new(bounds, WindowPlacement::default());
    shown.focused = true;
    let mut core = Core::new(ApproxTextEngine, size);
    report(&mut core, shown);
    FIXTURE.set(Some((style, removed)));
    core.mount_root(&Root::new::<Window>(|| ()));
    let items = core.commit().expect("the window mounts").items;
    let root = items
        .iter()
        .find_map(|item| match item {
            MountItem::Events { id, events } if events.contains(EventKind::MouseMove) => Some(*id),
            _ => None,
        })
        .expect("the existing root hears movement");
    let field = items
        .iter()
        .find_map(|item| match item {
            MountItem::Create {
                id,
                kind: ViewKind::Input,
            } => Some(*id),
            _ => None,
        })
        .expect("the private field mounts");
    assert!(items.iter().any(|item| {
        matches!(item, MountItem::Events { id, events } if *id == field
            && events.contains(EventKind::Focus)
            && events.contains(EventKind::Blur)
            && !events.contains(EventKind::CaretMove))
    }));
    (core, root, field, shown)
}

fn report(core: &mut Core<ApproxTextEngine>, state: WindowState) {
    core.set_environment(Environment {
        window_state: Some(state),
        ..Environment::default()
    });
    drop(core.commit());
}

fn move_at(core: &mut Core<ApproxTextEngine>, root: NodeId, x: f32, y: f32) {
    let mut mouse = MouseEvent::default();
    mouse.page_position = point(Points(x), Points(y));
    assert!(core.component_event(root, EventKind::MouseMove, &EventPayload::Mouse(mouse)));
    drop(core.commit());
}

fn focus_event(core: &mut Core<ApproxTextEngine>, field: NodeId, event: EventKind) {
    assert!(core.component_event(field, event, &EventPayload::None));
    drop(core.commit());
}

#[test]
fn window_attention_releases_on_exit_or_blur_without_restoring_the_last_point() {
    let (_, removed) = async_channel::bounded(1);
    let (mut core, root, _, mut shown) = mount(KumoStyle::Relief, removed);
    let at = AttentionInput::Pointer(point(Points(40.0), Points(96.0)));

    move_at(&mut core, root, 40.0, 96.0);
    assert_eq!(SEEN.get(), at);
    move_at(&mut core, root, 320.0, 96.0);
    assert_eq!(SEEN.get(), AttentionInput::Rest);
    move_at(&mut core, root, 40.0, 96.0);
    assert!(core.component_event(
        root,
        EventKind::MouseLeave,
        &EventPayload::Mouse(MouseEvent::default())
    ));
    drop(core.commit());
    assert_eq!(SEEN.get(), AttentionInput::Rest);

    move_at(&mut core, root, 40.0, 96.0);
    shown.focused = false;
    report(&mut core, shown);
    assert_eq!(SEEN.get(), AttentionInput::Rest);
    move_at(&mut core, root, 40.0, 96.0);
    shown.focused = true;
    report(&mut core, shown);
    assert_eq!(SEEN.get(), AttentionInput::Rest);
    move_at(&mut core, root, 40.0, 96.0);
    assert_eq!(SEEN.get(), at);
}

#[test]
fn private_focus_discards_points_until_blur_or_field_removal() {
    let (remove, removed) = async_channel::bounded(1);
    let (mut core, root, field, _) = mount(KumoStyle::Solid, removed);
    move_at(&mut core, root, 40.0, 96.0);

    focus_event(&mut core, field, EventKind::Focus);
    assert_eq!(SEEN.get(), AttentionInput::Averted);
    move_at(&mut core, root, 240.0, 150.0);
    assert_eq!(SEEN.get(), AttentionInput::Averted);
    focus_event(&mut core, field, EventKind::Blur);
    assert_eq!(SEEN.get(), AttentionInput::Rest);

    focus_event(&mut core, field, EventKind::Focus);
    remove.try_send(()).expect("one removal");
    core.run_component_tasks();
    drop(core.commit());
    assert_eq!(SEEN.get(), AttentionInput::Rest);
}

#[test]
fn current_style_does_not_publish_a_pointer_position() {
    let (_, removed) = async_channel::bounded(1);
    let (mut core, root, _, _) = mount(KumoStyle::Current, removed);
    move_at(&mut core, root, 40.0, 96.0);
    assert_eq!(SEEN.get(), AttentionInput::Rest);
}

#[test]
fn dock_keeps_only_the_latest_point_and_refuses_it_while_blocked() {
    let (changed, moves) = async_channel::bounded(1);
    let dock = DockSample {
        point: AtomicU64::new(EMPTY),
        changed,
    };
    let first = point(Points(8.0), Points(1.0));
    let last = point(Points(24.0), Points(40.0));
    dock.tell(Some(first));
    dock.tell(Some(last));
    assert_eq!(dock.get(), Some(last));
    assert_eq!(moves.try_recv(), Ok(()));
    assert!(moves.is_empty());
    dock.tell(None);
    assert_eq!(dock.get(), None);
    assert_eq!(moves.try_recv(), Ok(()));

    dock.point.store(BLOCKED, Relaxed);
    dock.tell(Some(last));
    dock.tell(None);
    assert_eq!(dock.get(), None);
    assert!(moves.is_empty());
    dock.point.store(EMPTY, Relaxed);
    assert_eq!(dock.get(), None);
}

#[test]
fn dock_converts_only_open_peek_points_into_overlay_coordinates() {
    use std::sync::Arc;

    use kumochi_shell_core::presence::geometry::{Position, peek::Visibility};

    use super::{DOCK, dock_leave, dock_move};
    use crate::platform::shell::DockGeometry;

    let (changed, _changes) = async_channel::bounded(1);
    let sample = Arc::new(DockSample {
        point: AtomicU64::new(EMPTY),
        changed,
    });
    DOCK.with_borrow_mut(|route| *route = Arc::downgrade(&sample));
    let mut geometry = DockGeometry::new(
        Position::TopCenter,
        [0, 0, 1920, 1080],
        2.0,
        Some(Visibility::Open),
    )
    .expect("a placed peek");
    let [x, y, width, _] = geometry.envelope;

    dock_move(&geometry, [x + 20, y + 16]);
    assert_eq!(sample.get(), Some(point(Points(10.0), Points(8.0))));
    dock_leave();
    assert_eq!(sample.get(), None);
    dock_move(&geometry, [x + 20, y + 16]);
    dock_move(&geometry, [x + width, y + 16]);
    assert_eq!(sample.get(), None);
    geometry.visibility = Some(Visibility::Rest);
    dock_move(&geometry, [x + 20, y + 16]);
    assert_eq!(sample.get(), None);
}
