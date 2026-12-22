use std::cell::{Cell, RefCell};
use std::path::Path;

use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient};
use kumochi_shell_core::attach::{Attachments, Context, FileLabel, Picked, Recipient, Shown};
use kumochi_shell_core::custody::{Custody, SlotKey};
use kumochi_shell_core::key_paste::SavedKey;
use nsh_core::element::{Component, NoEvent, Root, Scope, signal};
use nsh_core::{
    Core, EventKind, EventPayload, MountItem, NodeId, Points, PressEvent, Size as Extent,
};

use super::*;
use crate::platform::TextEngine;
use crate::platform::shell::chat::attach::ImageShown;
use crate::platform::shell::chat::compose::Trailing;
use crate::platform::shell::chat::pick::ChipShown;
use crate::platform::typing_view::{BoxEvents, field};
use crate::ui::theme::tokens;

const NOT_READY: Press = Press::Kept(Text::AttachNotReady);

thread_local! {
    static SHOWN: RefCell<Composer> = RefCell::default();
    static DRAFT: Cell<&'static str> = const { Cell::new("") };
    static ASKED: RefCell<Vec<AttachInput>> = const { RefCell::new(Vec::new()) };
    static STEPS: RefCell<Option<async_channel::Sender<Step>>> = const { RefCell::new(None) };
}

/// Run in the view, where signals can be read and set.
type Step = Box<dyn FnOnce(Signal<Composer>, Stored<Presses>)>;

struct Boxed;

impl Component for Boxed {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let state = BoxState {
            composer: signal(SHOWN.take()),
            ..BoxState::fixture(DRAFT.get(), signal(true))
        };
        let (steps, run) = async_channel::unbounded::<Step>();
        STEPS.set(Some(steps));
        nsh_core::element::spawn(async move {
            while let Ok(step) = run.recv().await {
                step(state.composer, state.presses);
            }
        });
        let compose = |input| {
            if let compose::Input::Attach(asked) = input {
                ASKED.with_borrow_mut(|all| all.push(asked));
            }
        };
        let events = BoxEvents {
            changed: |_: &str| {},
            focused: || {},
            dismiss: || {},
            compose,
        };
        field(element_ref(), state, || false, (), events)
    }
}

struct Mounted {
    core: Core<TextEngine>,
    items: Vec<MountItem>,
}

impl Mounted {
    fn new(image: Option<ImageShown>, draft: &'static str) -> Self {
        ASKED.with_borrow_mut(Vec::clear);
        SHOWN.set(composer(image));
        DRAFT.set(draft);
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Boxed>(|| ()));
        let mut mounted = Self {
            core,
            items: Vec::new(),
        };
        mounted.settle();
        mounted
    }

    fn settle(&mut self) {
        self.core.run_component_tasks();
        if let Some(batch) = self.core.commit() {
            self.items.extend(batch.items);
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

    /// The mounted node whose accessible name is `name` now.
    fn named(&self, name: &str) -> Option<NodeId> {
        let mut seen = Vec::new();
        self.items.iter().rev().find_map(|item| {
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
    }

    /// The button whose words, and so whose name, are `words`.
    fn button_reading(&self, words: &str) -> Option<NodeId> {
        let text = self.items.iter().rev().find_map(|item| match item {
            MountItem::Text { id, text, .. }
                if text.text == words && self.core.measure(*id).is_some() =>
            {
                Some(*id)
            }
            _ => None,
        })?;
        let mut path = Vec::new();
        self.core.key_path(text, &mut path);
        path.into_iter().find(|node| {
            self.items.iter().any(|item| {
                matches!(item, MountItem::Events { id, events }
                    if id == node && events.contains(EventKind::Press))
            })
        })
    }

    fn off(&self, name: &str) -> bool {
        let id = self.named(name).unwrap_or_else(|| panic!("no {name:?}"));
        let last = self.items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id: at, props } if *at == id => {
                Some(props.accessibility.state.disabled)
            }
            _ => None,
        });
        last == Some(true)
    }

    fn reads(&self, words: &str) -> bool {
        self.items.iter().any(|item| {
            matches!(item, MountItem::Text { id, text, .. }
                if text.text == words && self.core.measure(*id).is_some())
        })
    }

    fn press(&mut self, name: &str) -> Vec<AttachInput> {
        let id = (self.named(name).or_else(|| self.button_reading(name)))
            .unwrap_or_else(|| panic!("no {name:?}"));
        self.core.component_event(
            id,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default()),
        );
        self.settle();
        ASKED.take()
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

/// An image's id and the label of its file, as the pump makes them.
fn picked(name: &str) -> (AttachId, FileLabel) {
    let now = Context {
        pair: Some(1),
        account: 0,
        key: SavedKey::Unknown,
        shown: Some(SlotKey::Kumo),
        to: Recipient::Known(ScreenRecipient {
            connection: ConnectionKind::ChatGpt,
            slug: ModelSlug::new("a").expect("a slug"),
        }),
    };
    let mut attached = Attachments::default();
    let id = attached.pick(SlotKey::Kumo, None, &now).expect("a window");
    let sealing = attached.picked(id, Picked::File(Path::new(name)), &now);
    assert!(sealing.is_some());
    attached.sealed(id, Ok(kumochi_shell_core::attach::sealed_for_tests()));
    let Some((_, Shown::Ready(label))) = attached.shown(SlotKey::Kumo) else {
        panic!("a sealed image is ready");
    };
    (id, label.clone())
}

fn shown(chip: Option<(AttachId, Chip)>, off: Option<NoPick>, press: Press) -> ImageShown {
    ImageShown {
        chip,
        picking: false,
        off,
        press,
    }
}

/// Each state's picture button and Send, whether each is off, and what the row says. Mutations:
/// leave a reason out of a name; let Send be pressed before the image can go.
#[test]
fn each_state_says_what_it_shows_and_why_a_button_is_off() {
    let (id, label) = picked("chart.png");
    let ready = || Some((id, Chip::Ready(label.clone())));
    let preparing = Some((id, Chip::Preparing));
    let blocked = Some((id, Chip::Blocked(Text::AttachTooLarge)));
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
            shown(ready(), None, Press::Attached),
            "look",
            (Text::AttachReplace, false),
            (Text::MessageSend, false),
            None,
        ),
        (
            shown(ready(), None, Press::Attached),
            "",
            (Text::AttachReplace, false),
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
    assert!(mounted.reads("a-very-long-name-for-…t-november.png"));
    let said = format!(
        "Image attached: {}. It goes to Luna with your next typed message.",
        label.as_str()
    );
    assert!(mounted.named(&said).is_some());
}

/// An image with no words ends the box in Send, whose name says what's missing, and the hint asks for
/// the words while the image can still go. Mutations: keep the talk keys; ask with none to go.
#[test]
fn an_image_without_words_ends_the_box_in_send_and_asks_for_them() {
    let (id, label) = picked("chart.png");
    for (chip, end, asks) in [
        (None, Trailing::Keys, false),
        (Some((id, Chip::Preparing)), Trailing::Send, true),
        (Some((id, Chip::Ready(label))), Trailing::Send, true),
        (
            Some((id, Chip::Blocked(Text::AttachFailed))),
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

    let ready = Some((id, Chip::Ready(label)));
    mounted.show(shown(ready, None, Press::Attached));
    let over = Some(id);
    let asked = mounted.press(&strings.get(Text::AttachReplace));
    assert_eq!(asked, [AttachInput::Choose { slot, over }]);
    let asked = mounted.press(&strings.get(Text::AttachRemove));
    assert_eq!(asked, [AttachInput::Remove { slot, id }]);

    let preparing = Some((id, Chip::Preparing));
    mounted.show(shown(preparing, Some(NoPick::Preparing), NOT_READY));
    assert_eq!(mounted.press(&strings.get(Text::AttachOffPreparing)), []);
    let asked = mounted.press(&strings.get(Text::AttachStop));
    assert_eq!(asked, [AttachInput::Remove { slot, id }]);

    let blocked = Some((id, Chip::Blocked(Text::AttachFailed)));
    mounted.show(shown(blocked, None, Press::Kept(Text::AttachChoose)));
    let asked = mounted.press(&strings.get(Text::AttachChooseAgain));
    assert_eq!(asked, [AttachInput::Choose { slot, over }]);
    let asked = mounted.press(&strings.get(Text::AttachContinue));
    assert_eq!(asked, [AttachInput::Remove { slot, id }]);
}

/// The field gets the focus back once the file window closes, however it closed. Mutation: leave
/// the focus on the button.
#[test]
fn the_field_takes_the_focus_as_the_file_window_closes() {
    let idle = || shown(None, None, Press::Plain);
    let mut mounted = Mounted::new(Some(idle()), "look");
    let focuses = |mounted: &Mounted| {
        let focus = nsh_core::Command::Focus;
        (mounted.items.iter())
            .filter(|item| matches!(item, MountItem::Command { command, .. } if *command == focus))
            .count()
    };
    let before = focuses(&mounted);
    mounted.show(ImageShown {
        picking: true,
        ..idle()
    });
    assert_eq!(focuses(&mounted), before);
    mounted.show(idle());
    mounted.core.run_frame(nsh_core::time::now());
    mounted.settle();
    assert_eq!(focuses(&mounted), before + 1);
}
