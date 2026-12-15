// Modified for Kumochi: ordered native reader scroll samples (docs/development/shell-nsh.md).
//! How a Rust component's scroll views and lists scroll on the engine:
//! their behavior props reach the platform (and follow what they read),
//! a list's sticky rows, keyboard dismissal, scroll and pull values go
//! with its configuration, its own pull to refresh with its behavior, and
//! the zoom and pulls the platform reports reach the listeners.

use std::time::Duration;

use crossbeam_channel::Receiver;
use nsh_core::{
    ApproxTextEngine, EventKind, EventPayload, KeyboardDismissMode, MountBatch, MountItem, NodeId,
    ScrollBehavior, SnapAlignment,
    element::{ReaderScrollEvent, Root, ScrollEvent},
    geometry::point,
    prelude::*,
};
use nsh_engine::{Engine, EngineConfig};

use crate::ChannelSink;

thread_local! {
    static READER_FLAGS: std::cell::Cell<Option<(bool, bool)>> = const { std::cell::Cell::new(None) };
}

/// Snapping cards, a zooming view and a list with a sticky first row,
/// and a button locking the first two.
#[component]
fn Scrolling() -> impl IntoElement {
    let unlocked = signal(true);
    let offset = animated_value(0.0);
    let pulled = animated_value(0.0);
    let log = signal(String::from("idle"));
    let list_ref = element_ref();
    let legacy = signal(0);
    view()
        .flex_1()
        .child(
            scroll()
                .horizontal()
                .h(px(120.0))
                .snap_interval(px(232.0))
                .snap_alignment(SnapAlignment::Center)
                .deceleration(0.99)
                .disable_interval_momentum(true)
                .scrollable(move || unlocked.get())
                .child(view().w(px(2000.0)).h(px(100.0))),
        )
        .child(
            scroll()
                .h(px(200.0))
                .zoom_range(0.5, 5.0)
                .bounces_zoom(move || unlocked.get())
                .on_scroll(move |e: &ScrollEvent| {
                    log.set(format!("{:.2}x at {}", e.zoom_scale, e.offset.x.0))
                })
                .child(view().size(px(400.0))),
        )
        .child(
            list(
                || 50_usize,
                |at| text(format!("row {}", at.index())).h(px(40.0)),
            )
            .element_ref(&list_ref)
            .native_id("pages")
            .on_reader_scroll(Some(37), move |e: &ReaderScrollEvent| {
                READER_FLAGS.set(Some((e.offset_installed, e.geometry_available)));
                let installed = e.offset_installed;
                let measured = list_ref.measure_scroll_position();
                spawn(async move {
                    if let Some(p) = measured.await {
                        log.set(format!("reader {installed}: {} + {}", p.index, p.offset.0));
                    }
                });
            })
            .on_scroll(move |_: &ScrollEvent| legacy.update(|count| *count += 1))
            .estimated_item_size(px(40.0))
            .h(px(300.0))
            .sticky_header_indices([0])
            .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
            .scroll_value(&offset)
            .pull_value(&pulled)
            .refresh_indicator(Some(px(72.0)))
            .on_refresh(move |_: &()| log.set("refreshing".into())),
        )
        .child(text("Lock").on_press(move |_: &()| unlocked.set(false)))
        .child(text(move || log.get()))
        .child(text(move || format!("legacy: {}", legacy.get())))
}

/// What the platform was sent about scrolling, by node.
#[derive(Default)]
struct Seen {
    texts: Vec<(NodeId, String)>,
    behaviors: Vec<(NodeId, ScrollBehavior)>,
    configs: Vec<(NodeId, MountItem)>,
    sticky: Vec<NodeId>,
    values: Vec<nsh_core::animation::NodeId>,
}

impl Seen {
    fn drain(&mut self, rx: &Receiver<MountBatch>) {
        while let Ok(batch) = rx.recv_timeout(Duration::from_millis(300)) {
            for item in batch.items {
                match item {
                    MountItem::Text { id, ref text, .. } => {
                        self.texts.retain(|t| t.0 != id);
                        self.texts.push((id, text.text.clone()));
                    }
                    MountItem::ScrollBehavior { id, ref behavior } => {
                        self.behaviors.retain(|b| b.0 != id);
                        self.behaviors.push((id, (**behavior).clone()));
                    }
                    MountItem::ScrollConfig { id, .. } => self.configs.push((id, item)),
                    MountItem::StickyCells { id, ref cells } if !cells.is_empty() => {
                        self.sticky.push(id)
                    }
                    MountItem::Animation(nsh_core::animation::AnimationOp::CreateValue {
                        node,
                        ..
                    }) => self.values.push(node),
                    _ => {}
                }
            }
        }
    }

    fn text(&self, text: &str) -> NodeId {
        self.texts
            .iter()
            .find(|t| t.1 == text)
            .unwrap_or_else(|| panic!("no {text}: {:?}", self.texts))
            .0
    }

    fn shows(&self, text: &str) -> bool {
        self.texts.iter().any(|t| t.1 == text)
    }

    /// The scroll views' behaviors, in the order they were made.
    fn behaviors(&self) -> Vec<(NodeId, ScrollBehavior)> {
        let mut all = self.behaviors.clone();
        all.sort_by_key(|b| b.0);
        all
    }
}

fn start() -> (Engine, Receiver<MountBatch>, Seen) {
    let (tx, rx) = crossbeam_channel::unbounded();
    let engine = Engine::start(
        EngineConfig::new(Root::of::<Scrolling>()),
        || ApproxTextEngine,
        ChannelSink(tx),
    )
    .unwrap();
    let mut seen = Seen::default();
    seen.drain(&rx);
    (engine, rx, seen)
}

#[test]
fn rust_scroll_views_and_lists_send_how_they_scroll() {
    let (engine, rx, mut seen) = start();
    let [(cards, snapping), (zoom, zooming), ..] = &seen.behaviors()[..] else {
        panic!("scroll behaviors: {:?}", seen.behaviors);
    };
    let (cards, zoom) = (*cards, *zoom);
    assert_eq!(
        (
            snapping.snap_interval,
            snapping.snap_alignment,
            snapping.deceleration,
            snapping.one_step,
            snapping.enabled
        ),
        (px(232.0), SnapAlignment::Center, 0.99, true, true)
    );
    assert_eq!((zooming.min_zoom, zooming.max_zoom), (0.5, 5.0));
    assert!(zooming.bounces_zoom);

    // The list: its sticky row, how dragging dismisses the keyboard and the
    // value its offset feeds.
    let (list, config) = seen
        .configs
        .iter()
        .find(|(id, _)| seen.sticky.contains(id))
        .expect("the list's configuration and sticky row");
    let MountItem::ScrollConfig {
        keyboard_dismiss,
        scroll_value,
        pull_value,
        ..
    } = config
    else {
        unreachable!()
    };
    assert_eq!(*keyboard_dismiss, KeyboardDismissMode::Interactive);
    assert_eq!(*scroll_value, seen.values.first().copied());
    assert!(scroll_value.is_some());
    assert_eq!(*pull_value, seen.values.get(1).copied());
    assert!(pull_value.is_some());
    let list = *list;
    // It draws its own refresh indicator, 72 tall.
    let behaviors = seen.behaviors();
    let refresh = &behaviors.iter().find(|b| b.0 == list).unwrap().1;
    assert_eq!(refresh.refresh_indicator, Some(px(72.0)));

    // The props follow what they read.
    engine
        .control()
        .dispatch_event(seen.text("Lock"), EventKind::Press, EventPayload::None);
    seen.drain(&rx);
    let behaviors = seen.behaviors();
    let of = |id| &behaviors.iter().find(|b| b.0 == id).unwrap().1;
    assert!(!of(cards).enabled, "scrolling turned off");
    assert!(!of(zoom).bounces_zoom);

    // The zoom the platform reports comes with the next scroll event.
    engine.control().zoom(zoom, 2.0);
    engine
        .control()
        .scroll(zoom, point(px(40.0), px(30.0)), u32::MAX);
    seen.drain(&rx);
    assert!(seen.shows("2.00x at 40"), "{:?}", seen.texts);

    // A pull reaches the list's listener.
    engine
        .control()
        .dispatch_event(list, EventKind::Refresh, EventPayload::None);
    seen.drain(&rx);
    assert!(seen.shows("refreshing"), "{:?}", seen.texts);
}

#[test]
fn reader_handler_measures_the_new_native_offset_without_an_ordinary_scroll_report() {
    let (engine, rx, mut seen) = start();
    let list = seen
        .behaviors
        .iter()
        .find(|(_, b)| b.reader_scope == Some(37))
        .unwrap()
        .0;
    engine
        .control()
        .reader_scrolled(list, 0, receipt(37, "pages", 84.0));
    seen.drain(&rx);
    assert!(seen.shows("reader true: 2 + 4"), "{:?}", seen.texts);
    assert!(seen.shows("legacy: 0"), "{:?}", seen.texts);
}

fn receipt(scope: u64, host: &str, y: f32) -> ReaderScrollEvent {
    ReaderScrollEvent {
        scope,
        offset_installed: false,
        geometry_available: true,
        host: host.into(),
        row: None,
        inset: px(0.0),
        row_size: Default::default(),
        size: Default::default(),
        content_size: Default::default(),
        offset: point(px(0.0), px(y)),
        delta: point(px(0.0), px(y)),
    }
}

#[test]
fn reused_reader_node_rejects_an_old_scope_and_never_installs_an_old_mappings_offset() {
    use nsh_core::{Core, Op, Prop, ScrollProp};
    let mut core = Core::new(ApproxTextEngine, nsh_core::Size::new(px(390.0), px(844.0)));
    core.mount_root(&Root::of::<Scrolling>());
    let batch = core.commit().unwrap();
    let list = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::ScrollBehavior { id, behavior } if behavior.reader_scope == Some(37) => {
                Some(*id)
            }
            _ => None,
        })
        .unwrap();
    let start = core.list_scroll_position(list).unwrap();
    let previous = receipt(37, "pages", 123.0);
    core.apply(Op::SetProp {
        id: list,
        prop: Prop::Scroll(ScrollProp::ReaderScope(Some(38))),
    })
    .unwrap();
    core.apply(Op::SetProp {
        id: list,
        prop: Prop::NativeId(Some("other-pages".into())),
    })
    .unwrap();
    core.commit();
    READER_FLAGS.set(None);
    assert!(!core.reader_scrolled(list, 0, previous));
    assert_eq!(READER_FLAGS.take(), None);
    assert_eq!(core.list_scroll_position(list), Some(start));
    assert!(core.reader_scrolled(list, 0, receipt(38, "pages", 123.0)));
    assert_eq!(READER_FLAGS.take(), Some((false, false)));
    assert_eq!(core.list_scroll_position(list), Some(start));
    assert!(core.reader_scrolled(list, 0, receipt(38, "other-pages", 84.0)));
    assert_eq!(READER_FLAGS.take(), Some((true, true)));
    let at = core.list_scroll_position(list).unwrap();
    assert_eq!((at.index, at.offset), (2, px(4.0)));
    core.apply(Op::Command {
        id: list,
        command: nsh_core::Command::ScrollTo {
            x: px(0.0),
            y: px(240.0),
            animated: false,
        },
    })
    .unwrap();
    core.commit();
    assert!(core.reader_scrolled(list, 0, receipt(38, "other-pages", 100.0)));
    assert_eq!(READER_FLAGS.take(), Some((false, false)));
    let at = core.list_scroll_position(list).unwrap();
    assert_eq!((at.index, at.offset), (6, px(0.0)));
}
