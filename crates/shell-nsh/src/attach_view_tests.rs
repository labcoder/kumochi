use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient};
use kumochi_shell_core::attach::{Attachments, Context, FileLabel, Picked, Recipient, Shown};
use kumochi_shell_core::custody::{Custody, SlotKey, Source, Why};
use kumochi_shell_core::key_paste::SavedKey;
use nsh_core::element::{Component, Environment, JsEvent, NoEvent, Root, Scope, signal};
use nsh_core::{Core, EventKind, EventPayload, MountItem, NodeId, PressEvent, Size as Extent};

use super::*;
use crate::platform::TextEngine;
use crate::platform::box_editor::BoxEditor;
use crate::platform::shell::chat::attach::ImageShown;
use crate::platform::shell::chat::boxed::BoxInput;
use crate::platform::shell::chat::compose::Trailing;
use crate::platform::shell::chat::pick::ChipShown;
use crate::platform::shell::chat::screen_send::ScreenInput;
use crate::platform::typing_view::{BoxEvents, field};
use crate::ui::theme::tokens;

#[path = "screen_view_tests.rs"]
mod screen;

const NOT_READY: Press = Press::Kept(Text::AttachNotReady);

thread_local! {
    static SHOWN: RefCell<Composer> = RefCell::default();
    static DRAFT: Cell<&'static str> = const { Cell::new("") };
    static REFUSED: Cell<Option<Text>> = const { Cell::new(None) };
    static ASKED: RefCell<Vec<AttachInput>> = const { RefCell::new(Vec::new()) };
    static SCREENED: RefCell<Vec<ScreenInput>> = const { RefCell::new(Vec::new()) };
    static LOOKED: Cell<u32> = const { Cell::new(0) };
    static UNLINKED: Cell<Option<SlotKey>> = const { Cell::new(None) };
    static BOXED: RefCell<Vec<BoxInput>> = const { RefCell::new(Vec::new()) };
    static WRITES_AT: Cell<Option<Source>> = const { Cell::new(None) };
    static STEPS: RefCell<Option<async_channel::Sender<Step>>> = const { RefCell::new(None) };
}

/// Run in the view, where signals can be read and set.
type Step = Box<dyn FnOnce(Signal<Composer>, Stored<Presses>)>;

struct Boxed;

impl Component for Boxed {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let refused = REFUSED.take();
        let mut state = BoxState {
            composer: signal(SHOWN.take()),
            refusal: computed(move || refused),
            ..BoxState::fixture(DRAFT.get(), signal(true))
        };
        if let Some(at) = WRITES_AT.take() {
            state.editor = BoxEditor::fixture(DRAFT.get(), at);
        }
        let (steps, run) = async_channel::unbounded::<Step>();
        STEPS.set(Some(steps));
        nsh_core::element::spawn(async move {
            while let Ok(step) = run.recv().await {
                step(state.composer, state.presses);
            }
        });
        let compose = |input| match input {
            compose::Input::Attach(asked) => ASKED.with_borrow_mut(|all| all.push(asked)),
            compose::Input::Screen(asked) => SCREENED.with_borrow_mut(|all| all.push(asked)),
            compose::Input::Looked => LOOKED.set(LOOKED.get() + 1),
            compose::Input::Unlink(slot) => UNLINKED.set(Some(slot)),
            compose::Input::Box(asked) => BOXED.with_borrow_mut(|all| all.push(asked)),
            _ => {}
        };
        let events = BoxEvents {
            changed: |_: &str| {},
            focused: || {},
            dismiss: || {},
            compose,
        };
        field(
            element_ref(),
            &state,
            || false,
            ((), ()),
            (
                (),
                crate::platform::typing_view::Room::new(&state, || false),
            ),
            events,
        )
    }
}

pub(in crate::platform) struct Mounted {
    core: Core<TextEngine>,
    items: Vec<MountItem>,
    offsets: u32,
}

impl Mounted {
    fn new(image: Option<ImageShown>, draft: &'static str) -> Self {
        Self::sized(composer(image), draft, [520.0, 600.0], 1.0)
    }

    /// A box on `shown` whose field already holds `words` at `at`, a source of the pump's own. It
    /// enters no slot, since the pump's box already did.
    pub(in crate::platform) fn writing(shown: Composer, words: &'static str, at: Source) -> Self {
        WRITES_AT.set(Some(at));
        BOXED.with_borrow_mut(Vec::clear);
        let shown = Composer {
            slot: None,
            ..shown
        };
        Self::sized(shown, words, [520.0, 600.0], 1.0)
    }

    /// The box draws the pump's next projection.
    pub(in crate::platform) fn project(&mut self, next: Composer) {
        self.step(move |shown, _| shown.set(Composer { slot: None, ..next }));
    }

    /// Presses the button named `name`, and gives what the box asked of the pump.
    pub(in crate::platform) fn asks(&mut self, name: &str) -> Vec<compose::Input> {
        let _ = self.press(name);
        (SCREENED.take().into_iter().map(compose::Input::Screen))
            .chain(BOXED.take().into_iter().map(compose::Input::Box))
            .collect()
    }

    fn sized(shown: Composer, draft: &'static str, [w, h]: [f32; 2], font_scale: f32) -> Self {
        ASKED.with_borrow_mut(Vec::clear);
        SCREENED.with_borrow_mut(Vec::clear);
        LOOKED.set(0);
        SHOWN.set(shown);
        DRAFT.set(draft);
        let window = Extent::new(Points(w), Points(h));
        let mut core = Core::new(TextEngine::default(), window);
        core.set_tokens(tokens().expect("the product theme"));
        core.set_font_scale(font_scale);
        core.set_tree_order_tracking(true);
        core.set_environment(Environment {
            window,
            font_scale,
            pixel_ratio: 1.0,
            ..Environment::default()
        });
        core.mount_root(&Root::new::<Boxed>(|| ()));
        let mut mounted = Self {
            core,
            items: Vec::new(),
            offsets: 0,
        };
        mounted.settle();
        mounted
    }

    /// Commits until the box has laid itself out, handing it its frames as the platform does.
    fn settle(&mut self) {
        for _ in 0..4 {
            self.core.run_component_tasks();
            if let Some(batch) = self.core.commit() {
                self.items.extend(batch.items);
            }
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            for event in events {
                if let JsEvent::Event(id, kind @ EventKind::Layout, payload) = event {
                    self.core.component_event(id, kind, &payload);
                }
            }
        }
    }

    fn step(&mut self, step: impl FnOnce(Signal<Composer>, Stored<Presses>) + 'static) {
        STEPS.with_borrow(|steps| {
            let steps = steps.as_ref().expect("a box");
            steps.try_send(Box::new(step)).expect("the view runs steps");
        });
        self.settle();
    }

    /// Whether a press left its window for the file window.
    fn left_window(&mut self) -> bool {
        let left = Rc::new(Cell::new(false));
        let seen = Rc::clone(&left);
        self.step(move |_, presses| seen.set(presses.with(|p| p.over.is_some())));
        left.get()
    }

    fn show(&mut self, image: ImageShown) {
        let slot = Some((SlotKey::Kumo, Custody::default().pane()));
        self.step(move |shown, _| {
            shown.set(Composer {
                slot,
                ..composer(Some(image))
            });
        });
    }

    /// The mounted nodes whose accessible name is `name` now.
    fn all_named(&self, name: &str) -> Vec<NodeId> {
        let mut seen = Vec::new();
        (self.items.iter().rev())
            .filter_map(|item| {
                let (id, label) = match item {
                    MountItem::ViewProps { id, props } => (*id, &props.accessibility.label),
                    MountItem::AccessibilityLabel { id, label } => (*id, label),
                    _ => return None,
                };
                if seen.contains(&id) {
                    return None;
                }
                seen.push(id);
                (label.as_deref() == Some(name) && self.core.measure(id).is_some()).then_some(id)
            })
            .collect()
    }

    fn named(&self, name: &str) -> Option<NodeId> {
        self.all_named(name).first().copied()
    }

    /// The button whose words, and so whose name, are `words`.
    fn button_reading(&self, words: &str) -> Option<NodeId> {
        let text = self.text_of(words)?;
        let mut path = Vec::new();
        self.core.key_path(text, &mut path);
        path.into_iter().find(|node| {
            self.items.iter().any(|item| {
                matches!(item, MountItem::Events { id, events }
                    if id == node && events.contains(EventKind::Press))
            })
        })
    }

    /// Where `node` is in the window: its left, top, right and bottom.
    fn edges(&self, node: NodeId) -> [f32; 4] {
        let at = self.core.measure(node).expect("laid out");
        let [x, y] = [at.page.x.0, at.page.y.0];
        [x, y, x + at.frame.size.width.0, y + at.frame.size.height.0]
    }

    /// The closest view around both nodes.
    fn around(&self, a: NodeId, b: NodeId) -> NodeId {
        let path = |node| {
            let mut path = Vec::new();
            self.core.key_path(node, &mut path);
            path
        };
        let others = path(b);
        (path(a).into_iter())
            .find(|node| others.contains(node))
            .expect("one root")
    }

    fn off(&self, name: &str) -> bool {
        self.disabled(self.named(name).unwrap_or_else(|| panic!("no {name:?}")))
    }

    fn disabled(&self, id: NodeId) -> bool {
        let last = self.items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id: at, props } if *at == id => {
                Some(props.accessibility.state.disabled)
            }
            _ => None,
        });
        last == Some(true)
    }

    pub(in crate::platform) fn reads(&self, words: &str) -> bool {
        self.text_of(words).is_some()
    }

    /// The text that reads `words`.
    fn text_of(&self, words: &str) -> Option<NodeId> {
        self.items.iter().rev().find_map(|item| match item {
            MountItem::Text { id, text, .. }
                if text.text == words && self.core.measure(*id).is_some() =>
            {
                Some(*id)
            }
            _ => None,
        })
    }

    /// The controls Tab reaches, in its order.
    fn tab_stops(&self) -> Vec<NodeId> {
        let order = self.items.iter().rev().find_map(|item| match item {
            MountItem::TreeOrder(order) => Some(order),
            _ => None,
        });
        let stops = |node: &NodeId| {
            (self.items.iter().rev())
                .find_map(|item| match item {
                    MountItem::ViewProps { id, props } if id == node => {
                        Some(props.focus_stop(self.core.listens(*node, EventKind::Press)))
                    }
                    MountItem::Input { id, .. } if id == node => Some(true),
                    _ => None,
                })
                .unwrap_or(false)
        };
        (order.expect("the tree's order").iter())
            .copied()
            .filter(stops)
            .collect()
    }

    /// How many times the box asked the platform for the focus.
    fn focuses(&self) -> usize {
        let focus = nsh_core::Command::Focus;
        (self.items.iter())
            .filter(|item| matches!(item, MountItem::Command { command, .. } if *command == focus))
            .count()
    }

    /// What a screen reader is told of the changes since `from`, as Windows tells it: the new words of
    /// a text or name that was mounted before, in a live region.
    fn told(&self, from: usize) -> Vec<String> {
        let words = |item: &MountItem| match item {
            MountItem::Text { id, text, .. } => Some((*id, true, String::clone(&text.text))),
            MountItem::AccessibilityLabel { id, label } => {
                Some((*id, false, label.as_deref().unwrap_or_default().to_owned()))
            }
            MountItem::ViewProps { id, props } => {
                let label = props.accessibility.label.as_deref();
                Some((*id, false, label.unwrap_or_default().to_owned()))
            }
            _ => None,
        };
        let live = |node| {
            let props = self.items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == node => Some(props),
                _ => None,
            });
            props.is_some_and(|props| props.accessibility.live_region != LiveRegion::None)
        };
        let mut told = Vec::new();
        for (at, (id, text, now)) in (self.items.iter().enumerate().skip(from))
            .filter_map(|(at, item)| words(item).map(|words| (at, words)))
        {
            let before = (self.items[..at].iter().rev().filter_map(words))
                .find(|(was, kind, _)| (*was, *kind) == (id, text));
            if before.is_some_and(|(.., before)| before != now) && !now.is_empty() && live(id) {
                told.push(now);
            }
        }
        told
    }

    /// The row's newest scroll since `from`, done as far as the row goes: the row, if it scrolled.
    fn scrolls(&mut self, from: usize) -> Option<NodeId> {
        self.core.run_frame(nsh_core::time::now());
        self.settle();
        let (row, to) = (self.items[from..].iter().rev()).find_map(|item| match item {
            MountItem::Command {
                id,
                command: nsh_core::Command::ScrollTo { x, .. },
            } if x.0 > 0.0 => Some((*id, *x)),
            _ => None,
        })?;
        self.scrolled(row, to.0);
        Some(row)
    }

    /// The keyboard takes the focus to `button`.
    fn reach(&mut self, button: NodeId) {
        let keyboard = nsh_core::platform::InputModality::Keyboard;
        self.core.set_input_modality(keyboard);
        self.core
            .set_states(button, nsh_core::tailwind::state::FOCUSED);
        self.core
            .component_event(button, EventKind::Focus, &EventPayload::None);
        self.settle();
    }

    fn scrolled(&mut self, row: NodeId, to: f32) {
        self.offsets += 1;
        let to = nsh_core::Point::new(Points(to), Points(0.0));
        self.core.set_scroll_offset(row, to, self.offsets);
        self.settle();
    }

    fn press(&mut self, name: &str) -> Vec<AttachInput> {
        let id = (self.named(name).or_else(|| self.button_reading(name)))
            .unwrap_or_else(|| panic!("no {name:?}"));
        self.press_on(id);
        ASKED.take()
    }

    fn press_on(&mut self, id: NodeId) {
        self.core.component_event(
            id,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default()),
        );
        self.settle();
    }
}

/// The box's projection of Kumo's chat on Luna, with no slot: a box that enters one starts empty.
fn composer(image: Option<ImageShown>) -> Composer {
    Composer {
        online: true,
        chip: ChipShown {
            model: ModelShown::Model {
                name: "Luna".into(),
                effort: None,
            },
            ..ChipShown::default()
        },
        image,
        ..Composer::default()
    }
}

fn now() -> Context {
    Context {
        pair: Some(1),
        account: 0,
        key: SavedKey::Unknown,
        shown: Some(SlotKey::Kumo),
        to: Recipient::Known(ScreenRecipient {
            connection: ConnectionKind::ChatGpt,
            slug: ModelSlug::new("a").expect("a slug"),
        }),
    }
}

/// An image's id and the label of its file, as the pump makes them.
fn picked(name: &str) -> (AttachId, FileLabel) {
    let now = now();
    let mut attached = Attachments::default();
    let id = attached.pick(SlotKey::Kumo, None, &now).expect("a window");
    let file = [PathBuf::from(name)];
    assert_eq!(attached.picked(id, Picked::Files(&file), &now).len(), 1);
    attached.sealed(id, Ok(kumochi_shell_core::attach::sealed_for_tests()));
    let [(_, Shown::Ready(label))] = attached.shown(SlotKey::Kumo)[..] else {
        panic!("a sealed image is ready");
    };
    (id, label.clone())
}

fn shown(chip: Option<(AttachId, Chip)>, off: Option<NoPick>, press: Press) -> ImageShown {
    ImageShown {
        stamp: chip.as_ref().map(|(id, _)| *id),
        chips: chip.into_iter().collect(),
        cut: None,
        picking: false,
        off,
        press,
    }
}

/// Why an only image isn't there.
fn refused(why: Text) -> Chip {
    Chip::Blocked {
        why,
        file: None,
        several: false,
    }
}

/// `count` ready images, each with its own id and file name.
fn several(count: usize) -> ImageShown {
    let now = now();
    let mut attached = Attachments::default();
    for at in 1..=count {
        let id = attached.pick(SlotKey::Kumo, None, &now).expect("a window");
        let name = format!("a-very-long-name-for-one-sales-chart-of-every-region-{at}.png");
        let file = [PathBuf::from(&name)];
        assert_eq!(attached.picked(id, Picked::Files(&file), &now).len(), 1);
        attached.sealed(id, Ok(kumochi_shell_core::attach::sealed_for_tests()));
    }
    let chips = (attached.shown(SlotKey::Kumo).into_iter())
        .map(|(id, shown)| match shown {
            Shown::Ready(name) => (id, Chip::Ready(name.clone())),
            other => panic!("{other:?}"),
        })
        .collect();
    ImageShown {
        chips,
        stamp: attached.stamp(SlotKey::Kumo),
        ..shown(None, attached.pickable(&now).err(), Press::Attached)
    }
}

/// Five images take one row as tall as one image's, at any text size and in the shortest box: every
/// chip is on it, no wider than the box, and nothing below moves. Mutations: let the row wrap; let a
/// chip take its whole name.
#[test]
fn five_images_take_one_row_as_tall_as_one() {
    for (font_scale, size) in [
        (1.0, [360.0, 160.0]),
        (1.5, [360.0, 200.0]),
        (2.25, [360.0, 240.0]),
    ] {
        let boxed = |count| {
            let image = several(count);
            let names: Vec<_> = (image.chips.iter())
                .map(|(_, chip)| match chip {
                    Chip::Ready(name) => catalog().with_file(Text::AttachRemove, name.as_str()),
                    chip => panic!("{chip:?}"),
                })
                .collect();
            let mounted = Mounted::sized(composer(Some(image)), "look", size, font_scale);
            let edges = |name: &String| mounted.edges(mounted.named(name).expect("its button"));
            let crosses: Vec<_> = names.iter().map(edges).collect();
            let send = edges(&catalog().get(Text::MessageSend));
            let input = (mounted.items.iter()).find_map(|item| match item {
                MountItem::Input { id, .. } => Some(mounted.edges(*id)),
                _ => None,
            });
            (crosses, input.expect("the field"), send)
        };
        let (one, field, send) = boxed(1);
        let (five, five_field, five_send) = boxed(5);
        let state = format!("at {font_scale}: {one:?} {five:?} {field:?} {five_field:?}");
        assert_eq!((five_field, five_send), (field, send), "{state}");
        assert!(send[3] <= size[1], "{state}");
        assert!(
            five.iter()
                .all(|at| (at[1], at[3]) == (one[0][1], one[0][3])),
            "{state}"
        );
        assert!(five.is_sorted_by(|a, b| a[2] < b[0]), "{state}");
        let widest = five.windows(2).map(|pair| pair[1][2] - pair[0][2]);
        assert!(widest.fold(0.0, f32::max) <= size[0], "{state}");
    }
}

/// Tab goes through each image's button in order and then the words, a screen reader hears the group,
/// each one's place, file and model, and each button names its file. Taking one off gives the words the
/// focus. Mutations: name every button alike; leave out the
/// place; draw them newest first.
#[test]
fn several_images_are_reached_in_order_and_each_is_named() {
    let image = several(3);
    let files: Vec<_> = (image.chips.iter())
        .map(|(id, chip)| match chip {
            Chip::Ready(name) => (*id, name.as_str().to_owned()),
            chip => panic!("{chip:?}"),
        })
        .collect();
    let mut mounted = Mounted::new(None, "look");
    mounted.show(image);
    let strings = catalog();
    assert!(mounted.named(&strings.get(Text::AttachImages)).is_some());
    assert!(!mounted.off(&strings.get(Text::AttachAnother)));
    let mut reached = Vec::new();
    for (at, (_, file)) in (1..).zip(&files) {
        let said = format!(
            "Image {at} of 3 attached: {file}. It goes to Luna with your next typed message."
        );
        assert!(mounted.named(&said).is_some(), "{said}");
        reached.push(
            mounted
                .named(&format!("Remove {file}"))
                .expect("its button"),
        );
    }
    let input = (mounted.items.iter()).find_map(|item| match item {
        MountItem::Input { id, .. } => Some(*id),
        _ => None,
    });
    reached.extend(input);
    assert_eq!(mounted.tab_stops()[..4], reached);
    let before = mounted.focuses();
    let (id, file) = &files[1];
    let asked = mounted.press(&format!("Remove {file}"));
    let slot = SlotKey::Kumo;
    assert_eq!(asked, [AttachInput::Remove { slot, id: *id }]);
    assert_eq!(mounted.focuses(), before + 1);
}

/// An image comes into view whole as it's added, and again as its button takes the focus, whichever
/// way the user came to it; the next one shows beside a whole one at any text size. Mutations: show
/// only the button; leave the row where it was; let one take the whole row.
#[test]
fn a_chip_comes_into_view_whole_as_its_added_and_as_its_button_is_reached() {
    for font_scale in [1.0, 2.25] {
        let mut mounted = Mounted::sized(composer(None), "look", [360.0, 600.0], font_scale);
        mounted.show(several(4));
        let from = mounted.items.len();
        let five = several(5);
        let files: Vec<_> = (five.chips.iter())
            .map(|(_, chip)| match chip {
                Chip::Ready(name) => name.as_str().to_owned(),
                chip => panic!("{chip:?}"),
            })
            .collect();
        mounted.show(five);
        let chip = |mounted: &Mounted, at: usize| {
            let said = catalog().attached(&files[at], [at + 1, 5], Some("Luna"));
            let button = mounted.named(&catalog().with_file(Text::AttachRemove, &files[at]));
            let button = button.expect("its button");
            let name = mounted.named(&said).expect("its name");
            (button, mounted.edges(mounted.around(name, button)))
        };
        let row = mounted.scrolls(from).expect("the new one is off the row");
        let [start, _, end, _] = mounted.edges(row);
        let whole = |[left, _, right, _]: [f32; 4]| left >= start && right <= end;
        let (_, added) = chip(&mounted, 4);
        assert!(whole(added), "at {font_scale}: {added:?}");

        // Back along the row, where the system shows only the button.
        let (button, [_, _, right, _]) = chip(&mounted, 2);
        let first = chip(&mounted, 0).1[0] - 8.0;
        mounted.scrolled(row, right - 40.0 - first);
        assert!(!whole(chip(&mounted, 2).1), "only its button shows");
        let from = mounted.items.len();
        mounted.reach(button);
        mounted.scrolls(from);
        let (_, reached) = chip(&mounted, 2);
        assert!(whole(reached), "at {font_scale}: {reached:?}");
        let (_, next) = chip(&mounted, 3);
        assert!(next[0] + 24.0 <= end, "at {font_scale}: {next:?}");
    }
}

/// An image that gets ready while the keyboard is on another one's button leaves that one in view, so
/// Enter never removes an image nobody sees. Mutation: show the newest whatever has the focus.
#[test]
fn an_image_getting_ready_leaves_the_chip_with_the_focus_in_view() {
    let five = several(5);
    let files: Vec<_> = (five.chips.iter())
        .map(|(_, chip)| match chip {
            Chip::Ready(name) => name.clone(),
            chip => panic!("{chip:?}"),
        })
        .collect();
    let mut preparing = five.clone();
    preparing.chips[4].1 = Chip::Preparing(files[4].clone());
    preparing.press = NOT_READY;
    let mut mounted = Mounted::sized(composer(None), "look", [360.0, 600.0], 1.0);
    let from = mounted.items.len();
    mounted.show(preparing);
    let row = mounted.scrolls(from).expect("the new one is off the row");
    let remove = catalog().with_file(Text::AttachRemove, files[2].as_str());
    let button = mounted.named(&remove).expect("its button");
    let from = mounted.items.len();
    mounted.reach(button);
    mounted.scrolls(from);

    let from = mounted.items.len();
    mounted.show(five);
    assert_eq!(mounted.scrolls(from), None);
    let said = catalog().attached(files[2].as_str(), [3, 5], Some("Luna"));
    let name = mounted.named(&said).expect("its name");
    let [left, _, right, _] = mounted.edges(mounted.around(name, button));
    let [start, _, end, _] = mounted.edges(row);
    assert!(left >= start && right <= end, "{left} {right}");
}

/// One text, mounted all along, tells a screen reader that an image is ready, that one failed or that
/// all are gone, each once, and nothing else is news: not the file window, the one being prepared,
/// what the images already there now read, or the box coming back to a conversation. Mutations: make the
/// chips live; mount the failure with its words; read the press into what was told; forget what was told.
#[test]
fn each_image_is_told_once_as_it_ends_and_the_others_say_nothing() {
    let strings = catalog();
    let mut mounted = Mounted::new(Some(shown(None, None, Press::Plain)), "look");
    let mut hears = |image: ImageShown| {
        let from = mounted.items.len();
        mounted.show(image);
        mounted.told(from)
    };
    let two = several(2);
    let file = |at: usize| match &two.chips[at].1 {
        Chip::Ready(name) => name.clone(),
        chip => panic!("{chip:?}"),
    };
    let one = || ImageShown {
        chips: two.chips[..1].to_vec(),
        stamp: Some(two.chips[0].0),
        ..two.clone()
    };
    let with_second = |chip| {
        let mut image = two.clone();
        image.chips[1].1 = chip;
        image
    };
    let first = strings.attached(file(0).as_str(), [1, 1], Some("Luna"));
    assert_eq!(hears(one()), [first]);
    let choosing = ImageShown {
        picking: true,
        press: Press::Kept(Text::AttachPicking),
        ..one()
    };
    let nothing: [String; 0] = [];
    assert_eq!(hears(choosing), nothing, "the file window opens");
    assert_eq!(hears(one()), nothing, "and closes");
    let preparing = ImageShown {
        press: NOT_READY,
        ..with_second(Chip::Preparing(file(1)))
    };
    assert_eq!(hears(preparing), nothing);
    let failed = ImageShown {
        press: Press::Kept(Text::AttachChoose),
        ..with_second(Chip::Blocked {
            why: Text::AttachTooLarge,
            file: Some(file(1)),
            several: false,
        })
    };
    let line = strings.file_why(file(1).as_str(), Text::AttachTooLarge);
    let kept = strings.get(Text::AttachOthersKept);
    assert_eq!(hears(failed), [format!("{line} {kept}")]);
    let left = ImageShown {
        stamp: None,
        ..one()
    };
    assert_eq!(hears(left), nothing, "went on without it");

    let more = several(3);
    let [.., (gone, _)] = more.chips[..] else {
        panic!("three")
    };
    let third = match &more.chips[2].1 {
        Chip::Ready(name) => strings.attached(name.as_str(), [3, 3], Some("Luna")),
        chip => panic!("{chip:?}"),
    };
    assert_eq!(hears(more.clone()), [third]);
    let four = several(4).chips[3].0;
    let away = ImageShown {
        chips: Vec::new(),
        stamp: None,
        ..one()
    };
    let all = Chip::Blocked {
        why: Text::AttachSeveralRemovedChanged,
        file: None,
        several: true,
    };
    let all = shown(Some((four, all)), None, Press::Kept(Text::AttachChoose));
    let line = strings.get(Text::AttachSeveralRemovedChanged);
    assert_ne!(four, gone);
    assert_eq!(hears(all.clone()), [line]);
    assert_eq!(hears(away.clone()), nothing);
    assert_eq!(hears(all), nothing, "told already");
    assert_eq!(hears(away), nothing);
    assert_eq!(hears(more), nothing, "told before that");
}

/// Several images being prepared each show their file, and each × stops its own; one alone still says
/// it's being prepared. Mutations: say the same of each; name one that's alone; stop the first.
#[test]
fn images_prepared_together_show_which_is_which() {
    let mut image = several(2);
    let names = image.chips.iter_mut().map(|(_, chip)| {
        let Chip::Ready(name) = chip.clone() else {
            panic!("{chip:?}");
        };
        *chip = Chip::Preparing(name.clone());
        name.as_str().to_owned()
    });
    let names: Vec<_> = names.collect();
    image.press = NOT_READY;
    let id = image.chips[1].0;
    let preparing = catalog().get(Text::AttachPreparing);

    let mut mounted = Mounted::new(None, "look");
    mounted.show(image.clone());
    assert!(!mounted.reads(&preparing));
    for name in &names {
        assert!(mounted.reads(name));
        let said = format!("{name}: {preparing}");
        assert!(mounted.named(&said).is_some(), "{said}");
    }
    let slot = SlotKey::Kumo;
    let stop = catalog().with_file(Text::AttachStop, &names[1]);
    assert_eq!(mounted.press(&stop), [AttachInput::Remove { slot, id }]);

    image.chips.pop();
    let mut alone = Mounted::new(None, "look");
    alone.show(image);
    assert!(alone.reads(&preparing) && !alone.reads(&names[0]));
}

/// Images prepared together are each told as they're ready, in one line when they end at once, also
/// beside one that failed, and not again. Mutations: tell the newest alone; tell only the first of a
/// projection; forget what was told; drop what was ready as another failed.
#[test]
fn images_prepared_together_are_each_told_as_they_end() {
    let ready = several(2);
    let named = |at: usize| match &ready.chips[at].1 {
        Chip::Ready(name) => name.clone(),
        chip => panic!("{chip:?}"),
    };
    let line = |at: usize, model| catalog().attached(named(at).as_str(), [at + 1, 2], model);
    let with = |[a, b]: [fn(FileLabel) -> Chip; 2]| {
        let mut image = ready.clone();
        image.press = NOT_READY;
        (image.chips[0].1, image.chips[1].1) = (a(named(0)), b(named(1)));
        image
    };
    let failed = |file| Chip::Blocked {
        why: Text::AttachDamaged,
        file: Some(file),
        several: false,
    };
    let hears = |shows: &[ImageShown]| {
        let mut mounted = Mounted::new(None, "look");
        (shows.iter())
            .map(|image| {
                let from = mounted.items.len();
                mounted.show(image.clone());
                mounted.told(from)
            })
            .collect::<Vec<_>>()
    };
    let both = with([Chip::Preparing, Chip::Preparing]);
    let first = with([Chip::Ready, Chip::Preparing]);
    let told = hears(&[both.clone(), first, ready.clone(), ready.clone()]);
    let nothing = Vec::new;
    let one = |line| vec![line];
    assert_eq!(
        told,
        [
            nothing(),
            one(line(0, None)),
            one(line(1, Some("Luna"))),
            nothing()
        ]
    );
    let together = format!("{} {}", line(0, Some("Luna")), line(1, Some("Luna")));
    assert_eq!(
        hears(&[both.clone(), ready.clone()]),
        [nothing(), one(together)]
    );

    let why = catalog().file_why(named(1).as_str(), Text::AttachDamaged);
    let rest = catalog().get(Text::AttachOthersKept);
    let beside = format!("{} {why} {rest}", line(0, None));
    assert_eq!(
        hears(&[both, with([Chip::Ready, failed])]),
        [nothing(), one(beside)]
    );
}

/// That some of the files chosen didn't fit stands beside the box until the set changes. It's told as
/// it comes up, and not again as the box comes back to its conversation; a refusal goes before it.
/// Mutations: leave the count out of the notice; announce it on each return; put it first.
#[test]
fn files_that_did_not_fit_are_said_once() {
    let line = "A message can have up to 5 images. Only the first 3 you chose were added.";
    let mut mounted = Mounted::new(None, "look");
    mounted.show(several(2));
    // The notice's text stays mounted, so what it reads now is its newest.
    let reads = |mounted: &Mounted| {
        let notice = mounted.text_of(line);
        (mounted.items.iter().rev())
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if Some(*id) == notice => Some(text.text == line),
                _ => None,
            })
            .unwrap_or(false)
    };
    let mut told = |slot, cut| {
        let from = mounted.items.len();
        mounted.step(move |shown, _| {
            shown.set(Composer {
                slot: Some((slot, Custody::default().pane())),
                ..composer(Some(ImageShown { cut, ..several(5) }))
            });
        });
        let told = mounted.told(from);
        (
            reads(&mounted),
            told.iter().filter(|told| *told == line).count(),
        )
    };
    let elsewhere = SlotKey::Task(kumochi_protocol::message::ThreadId(9));
    assert_eq!(told(SlotKey::Kumo, Some(3)), (true, 1));
    assert_eq!(told(elsewhere, None), (false, 0));
    assert_eq!(told(SlotKey::Kumo, Some(3)), (true, 0), "told already");
    assert_eq!(told(SlotKey::Kumo, None), (false, 0));

    let offline = Composer {
        online: false,
        ..composer(Some(ImageShown {
            cut: Some(3),
            ..several(5)
        }))
    };
    mounted.show(ImageShown {
        cut: Some(3),
        ..several(5)
    });
    assert!(reads(&mounted));
    mounted.project(offline);
    assert!(!reads(&mounted), "why it can't send goes before it");
}

/// A message with five says so on its button. One that failed among them takes the row's place, says
/// which and that the rest are there, and both ways on are for that one; when all went, one line says
/// so. Mutations: leave the button on; ask about the first image; leave out the others.
#[test]
fn a_full_message_and_one_that_failed_say_so() {
    let slot = SlotKey::Kumo;
    let strings = catalog();
    let mut mounted = Mounted::new(None, "look");
    mounted.show(several(5));
    let full = "Attach an image, unavailable because a message can have up to 5 images";
    assert!(mounted.off(full));
    assert_eq!(mounted.press(full), []);

    let mut image = several(3);
    let (id, Chip::Ready(file)) = image.chips[1].clone() else {
        panic!("a ready image");
    };
    let line = format!(
        "{}: That image is over 25 MB. Choose a smaller one. The rest stayed attached.",
        file.as_str()
    );
    image.chips[1].1 = Chip::Blocked {
        why: Text::AttachTooLarge,
        file: Some(file),
        several: false,
    };
    image.press = Press::Kept(Text::AttachChoose);
    mounted.show(image);
    assert!(mounted.reads(&line));
    assert!(mounted.off(&strings.get(Text::MessageSendChoose)));
    let over = Some(id);
    for name in [Text::AttachChooseAgain, Text::AttachOpen] {
        let asked = mounted.press(&strings.get(name));
        assert_eq!(asked, [AttachInput::Choose { slot, over }], "{name:?}");
    }
    let asked = mounted.press(&strings.get(Text::AttachContinue));
    assert_eq!(asked, [AttachInput::Remove { slot, id }]);

    let gone = Chip::Blocked {
        why: Text::AttachSeveralRemovedChanged,
        file: None,
        several: true,
    };
    mounted.show(shown(
        Some((id, gone)),
        None,
        Press::Kept(Text::AttachChoose),
    ));
    assert!(mounted.reads(&strings.get(Text::AttachSeveralRemovedChanged)));
    let asked = mounted.press(&strings.get(Text::AttachContinueSeveral));
    assert_eq!(asked, [AttachInput::Remove { slot, id }]);
}

/// An image that can't go any more, until the user chooses.
pub(in crate::platform) fn refused_image() -> ImageShown {
    let (id, _) = picked("a.png");
    shown(
        Some((id, refused(Text::AttachRemovedCameBack))),
        None,
        Press::Kept(Text::AttachChoose),
    )
}

/// Each state's picture button and Send, whether each is off, and what the row says. Mutations:
/// leave a reason out of a name; let Send be pressed before the image can go.
#[test]
fn each_state_says_what_it_shows_and_why_a_button_is_off() {
    let (id, label) = picked("chart.png");
    let ready = || Some((id, Chip::Ready(label.clone())));
    let preparing = Some((id, Chip::Preparing(label.clone())));
    let blocked = Some((id, refused(Text::AttachTooLarge)));
    let open = (Text::AttachOpen, false);
    let choose = Press::Kept(Text::AttachChoose);
    for (image, draft, (button, button_off), (send, send_off), line) in [
        (
            shown(None, None, Press::Plain),
            "look",
            open,
            (Text::MessageSend, false),
            None,
        ),
        (
            shown(None, Some(NoPick::ModelUnknown), Press::Plain),
            "look",
            (Text::AttachOffModelUnknown, true),
            (Text::MessageSend, false),
            None,
        ),
        (
            shown(preparing, Some(NoPick::Preparing), NOT_READY),
            "look",
            (Text::AttachOffPreparing, true),
            (Text::MessageSendPreparing, true),
            Some(Text::AttachPreparing),
        ),
        (
            shown(None, Some(NoPick::Capturing), Press::Plain),
            "look",
            (Text::AttachOffCapturing, true),
            (Text::MessageSend, false),
            None,
        ),
        (
            shown(ready(), None, Press::Attached),
            "look",
            (Text::AttachAnother, false),
            (Text::MessageSend, false),
            None,
        ),
        (
            shown(ready(), None, Press::Attached),
            "",
            (Text::AttachAnother, false),
            (Text::MessageSendNoWords, true),
            None,
        ),
        (
            shown(ready(), Some(NoPick::ModelUnknown), NOT_READY),
            "look",
            (Text::AttachOffModelUnknown, true),
            (Text::MessageSendModelUnknown, true),
            None,
        ),
        (
            shown(blocked, None, choose),
            "look",
            open,
            (Text::MessageSendChoose, true),
            Some(Text::AttachTooLarge),
        ),
    ] {
        let state = format!("{image:?} {draft:?}");
        let mounted = Mounted::new(Some(image), draft);
        let strings = catalog();
        assert_eq!(mounted.off(&strings.get(button)), button_off, "{state}");
        assert_eq!(mounted.off(&strings.get(send)), send_off, "{state}");
        if let Some(line) = line {
            assert!(mounted.reads(&strings.get(line)), "{state}");
        }
    }
}

/// Mutations: draw the button whatever the pump offers; leave the model out of what's said.
#[test]
fn nothing_shows_without_the_offer_and_the_chip_names_its_file_and_model() {
    let mounted = Mounted::new(None, "look");
    assert_eq!(mounted.named(&catalog().get(Text::AttachOpen)), None);
    assert!(!mounted.off(&catalog().get(Text::MessageSend)));

    let (id, label) = picked("a-very-long-name-for-one-sales-chart-november.png");
    let ready = Some((id, Chip::Ready(label.clone())));
    let mounted = Mounted::new(Some(shown(ready, None, Press::Attached)), "look");
    assert!(mounted.reads(label.as_str()), "cut only as it's drawn");
    let cut = (mounted.items.iter()).find_map(|item| match item {
        MountItem::Text { text, .. } if text.text == label.as_str() => {
            Some((text.max_lines, text.ellipsize))
        }
        _ => None,
    });
    assert_eq!(cut, Some((1, EllipsizeMode::Middle)));
    let said = format!(
        "Image attached: {}. It goes to Luna with your next typed message.",
        label.as_str()
    );
    assert!(mounted.named(&said).is_some());
}

/// A question or an open file window turns Send off and says so, whatever image the box holds, and
/// each button that chooses one says why it can't. Mutations: leave either out of Send's reasons;
/// name the button by what it would do.
#[test]
fn a_question_and_an_open_file_window_say_why_nothing_can_be_pressed() {
    let strings = catalog();
    let (id, label) = picked("chart.png");
    let ready = Some((id, Chip::Ready(label)));
    let blocked = Some((id, refused(Text::AttachTooLarge)));
    for chip in [None, ready, blocked] {
        let state = format!("{chip:?}");
        let choosing = ImageShown {
            picking: true,
            ..shown(chip.clone(), None, Press::Kept(Text::AttachPicking))
        };
        let mounted = Mounted::new(Some(choosing), "look");
        assert!(
            mounted.off(&strings.get(Text::MessageSendPicking)),
            "{state}"
        );
        let why = strings.get(Text::AttachOffPicking);
        let named = mounted.all_named(&why);
        let buttons = 1 + usize::from(matches!(chip, Some((_, Chip::Blocked { .. }))));
        assert_eq!(named.len(), buttons, "{state}");
        assert!(named.iter().all(|id| mounted.disabled(*id)), "{state}");
    }
    let asking = Composer {
        asking: Some(compose::Asking {
            task: None,
            offer: None,
        }),
        ..composer(None)
    };
    let mounted = Mounted::sized(asking, "look", [520.0, 600.0], 1.0);
    assert!(mounted.off(&strings.get(Text::MessageSendAsking)));
}

/// The chip names a recipient only once the image would go to it: the model can show while its
/// account changes. Mutation: name the model whatever the press would be.
#[test]
fn an_image_that_cannot_go_yet_names_no_recipient() {
    let (id, label) = picked("chart.png");
    let said = catalog().attached(label.as_str(), [1, 1], None);
    let ready = Some((id, Chip::Ready(label)));
    let mounted = Mounted::new(Some(shown(ready, None, NOT_READY)), "look");
    assert!(mounted.named(&said).is_some());
}

/// Nothing in the box runs under or past anything else in a narrow or short host, with a long file and
/// model name, also under a kept message and a refusal: the names give way, not a control. Mutations:
/// leave the ends out of the row's width; leave the image out of the card's least height.
#[test]
fn a_narrow_box_with_large_text_keeps_every_control_whole() {
    let strings = catalog();
    let (id, label) = picked("a-very-long-name-for-one-sales-chart-of-every-region-november.png");
    let model = "A model with a very long name that a connection lists in full, preview";
    let ready = || {
        let chip = Some((id, Chip::Ready(label.clone())));
        shown(chip, None, Press::Attached)
    };
    let blocked = || {
        let chip = Some((id, refused(Text::AttachRemovedReconnected)));
        shown(chip, None, Press::Kept(Text::AttachChoose))
    };
    for (image, full, font_scale, [width, height]) in [
        (ready(), false, 1.0, [360.0, 150.0]),
        (ready(), false, 1.5, [360.0, 150.0]),
        (blocked(), false, 1.0, [360.0, 260.0]),
        (blocked(), true, 1.0, [360.0, 330.0]),
        (blocked(), false, 1.5, [360.0, 320.0]),
        (blocked(), true, 1.5, [360.0, 480.0]),
        // About what the smallest pop-out leaves the box.
        (blocked(), true, 1.5, [520.0, 380.0]),
        // Shorter than Chat's least size leaves: the box scrolls to Send, off until the user chooses.
        (blocked(), true, 1.0, [360.0, 260.0]),
    ] {
        let state = format!("{image:?}, {full}, at {font_scale}");
        let sends = image.press == Press::Attached;
        let shown = Composer {
            chip: ChipShown {
                model: ModelShown::Model {
                    name: model.into(),
                    effort: Some(kumochi_shell_core::strings::Text::EffortXHigh),
                },
                ..ChipShown::default()
            },
            held: full.then_some(Why::NotSent),
            ..composer(Some(image))
        };
        REFUSED.set(full.then_some(Text::AttachChoose));
        let mounted = Mounted::sized(shown, "look", [width, height], font_scale);
        let named = |name: String| {
            let id = mounted.named(&name);
            mounted.edges(id.unwrap_or_else(|| panic!("no {name:?}")))
        };
        let send_name = strings.get(if sends {
            Text::MessageSend
        } else {
            Text::MessageSendChoose
        });
        let send = named(send_name.clone());
        let model = named(format!("{model} · Extra high"));
        let input = (mounted.items.iter())
            .find_map(|item| match item {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the field");
        let field = mounted.edges(input);
        let card = mounted.around(input, mounted.named(&send_name).expect("Send"));
        let card = mounted.edges(card);
        let last = if sends {
            named(strings.with_file(Text::AttachRemove, label.as_str()))
        } else {
            let on = mounted.button_reading(&strings.get(Text::AttachContinue));
            let on = mounted.edges(on.expect("Continue without it"));
            let choose = named(strings.get(Text::AttachChooseAgain));
            assert!(
                choose[2] <= field[2] && choose[3] <= on[3],
                "{state}: {choose:?}"
            );
            on
        };
        let state = format!("{state}: {last:?} {field:?} {model:?} {send:?}");
        assert!(last[2] <= field[2] && last[3] <= field[1], "{state}");
        assert!(field[3] <= send[1], "{state}");
        assert!(
            model[2] <= send[0] && model[2] - model[0] > 100.0,
            "{state}"
        );
        assert!(send[2] <= field[2], "{state}");
        assert!(
            card[1] <= last[1] && send[3] <= card[3],
            "{state}: {card:?}"
        );
        let whole = if full && height < 300.0 { last } else { send };
        assert!(whole[3] < height, "{state}");
    }
}

/// An image with no words ends the box in Send, whose name says what's missing, and the hint asks for
/// the words while the image can still go. Mutations: keep the talk keys; ask with none to go.
#[test]
fn an_image_without_words_ends_the_box_in_send_and_asks_for_them() {
    let (id, label) = picked("chart.png");
    for (chip, end, asks) in [
        (None, Trailing::Keys, false),
        (
            Some((id, Chip::Preparing(label.clone()))),
            Trailing::Send,
            true,
        ),
        (Some((id, Chip::Ready(label))), Trailing::Send, true),
        (
            Some((id, refused(Text::AttachFailed))),
            Trailing::Send,
            false,
        ),
    ] {
        let state = format!("{chip:?}");
        let held = composer(Some(shown(chip, None, Press::Plain)));
        assert_eq!(held.trailing(" "), end, "{state}");
        assert_eq!(held.awaits_words(), asks, "{state}");
    }
}

/// Every press names the conversation and the image it was drawn for, and choosing leaves the
/// window for the file window to open over. Mutations: leave out the image; press while off.
#[test]
fn a_press_names_the_image_it_was_drawn_for() {
    let slot = SlotKey::Kumo;
    let (id, label) = picked("chart.png");
    let strings = catalog();
    let mut mounted = Mounted::new(None, "look");
    mounted.show(shown(None, None, Press::Plain));
    assert!(!mounted.left_window());
    let asked = mounted.press(&strings.get(Text::AttachOpen));
    assert_eq!(asked, [AttachInput::Choose { slot, over: None }]);
    assert!(mounted.left_window());

    let ready = Some((id, Chip::Ready(label.clone())));
    mounted.show(shown(ready, None, Press::Attached));
    let asked = mounted.press(&strings.get(Text::AttachAnother));
    assert_eq!(
        asked,
        [AttachInput::Choose { slot, over: None }],
        "one more"
    );
    let over = Some(id);
    let asked = mounted.press(&strings.with_file(Text::AttachRemove, label.as_str()));
    assert_eq!(asked, [AttachInput::Remove { slot, id }]);

    let preparing = Some((id, Chip::Preparing(label.clone())));
    mounted.show(shown(preparing, Some(NoPick::Preparing), NOT_READY));
    assert_eq!(mounted.press(&strings.get(Text::AttachOffPreparing)), []);
    let asked = mounted.press(&strings.with_file(Text::AttachStop, label.as_str()));
    assert_eq!(asked, [AttachInput::Remove { slot, id }]);

    let blocked = Some((id, refused(Text::AttachFailed)));
    mounted.show(shown(blocked, None, Press::Kept(Text::AttachChoose)));
    let asked = mounted.press(&strings.get(Text::AttachChooseAgain));
    assert_eq!(asked, [AttachInput::Choose { slot, over }]);
    let asked = mounted.press(&strings.get(Text::AttachContinue));
    assert_eq!(asked, [AttachInput::Remove { slot, id }]);
}

/// The box's second row is as tall as its labels at every text size, and the words, the row and the
/// box keep apart in the shortest box. Mutations: keep the row, or any one of its buttons, at 28 points.
#[test]
fn the_boxes_buttons_hold_their_labels_at_every_text_size() {
    let strings = catalog();
    for (font_scale, least) in [(1.0, 28.0), (1.5, 28.0), (2.25, 38.0)] {
        for stops in [false, true] {
            let shown = Composer {
                working: stops,
                ..composer(None)
            };
            let mounted = Mounted::sized(shown, "look", [360.0, 160.0], font_scale);
            let field = (mounted.items.iter()).find_map(|item| match item {
                MountItem::Input { id, .. } => Some(mounted.edges(*id)),
                _ => None,
            });
            let field = field.expect("the field");
            let end = strings.get(if stops {
                Text::MessageStop
            } else {
                Text::MessageSend
            });
            for words in ["Luna".to_owned(), end] {
                let label = mounted.text_of(&words).expect("a label");
                let button = mounted.button_reading(&words).expect("its button");
                let [label, button] = [label, button].map(|id| mounted.edges(id));
                let state = format!("{words} at {font_scale}: {label:?} in {button:?}, {field:?}");
                assert!(label[1] >= button[1] && label[3] <= button[3], "{state}");
                assert!(button[3] - button[1] >= least, "{state}");
                assert!(field[3] <= button[1] && button[3] < 160.0, "{state}");
            }
        }
    }
}

/// The field gets the focus back once the file window closes, however it closed. Mutation: leave
/// the focus on the button.
#[test]
fn the_field_takes_the_focus_as_the_file_window_closes() {
    let idle = || shown(None, None, Press::Plain);
    let mut mounted = Mounted::new(Some(idle()), "look");
    let before = mounted.focuses();
    mounted.show(ImageShown {
        picking: true,
        ..idle()
    });
    assert_eq!(mounted.focuses(), before);
    mounted.show(idle());
    mounted.core.run_frame(nsh_core::time::now());
    mounted.settle();
    assert_eq!(mounted.focuses(), before + 1);
}

/// A new task's box says the app it will be linked to, and its button asks to remove that link.
/// Mutations: show the row with no app; ask for no slot.
#[test]
fn a_linked_box_names_its_app_and_removes_the_link() {
    let strings = catalog();
    let (line, remove) = (strings.linked_app("Notes"), strings.get(Text::TasksUnlink));
    let mut mounted = Mounted::new(None, "");
    assert!(!mounted.reads(&line) && mounted.button_reading(&remove).is_none());
    let mut custody = Custody::default();
    let slot = custody.new_draft();
    let pane = custody.pane();
    mounted.step(move |shown, _| {
        shown.set(Composer {
            slot: Some((slot, pane)),
            app: Some(kumochi_protocol::message::AppName::new("Notes").expect("a name")),
            ..composer(None)
        });
    });
    assert!(mounted.reads(&line));
    let _ = mounted.press(&remove);
    assert_eq!(UNLINKED.take(), Some(slot));
}
