use std::cell::Cell;
use std::collections::HashMap;

use async_channel::{Receiver, Sender};
use nsh_core::animation::{AnimationOp, Driver};
use nsh_core::element::{Component, IntoElement, JsEvent, NoEvent, Root, Scope, signal, spawn};
use nsh_core::{ApproxTextEngine, Core, MountItem, NodeId, Points, Size};

use kumochi_shell_core::voice::reply::Written;

use super::{computed, lines};
use crate::platform::shell::PeekCopy;

thread_local! {
    static COPY: Cell<Option<Receiver<PeekCopy>>> = const { Cell::new(None) };
    /// How much taller than usual the card is.
    static GROWN: Cell<f32> = const { Cell::new(1.0) };
    /// How wide the card is: its Small width unless a test says otherwise.
    static WIDTH: Cell<f32> = const { Cell::new(340.0) };
}

struct Card;

impl Component for Card {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let copy = signal(reply("", (0, false)));
        let written = COPY.take().expect("one card");
        spawn(async move {
            while let Ok(next) = written.recv().await {
                copy.set(next);
            }
        });
        lines(computed(move || copy.get()), computed(|| GROWN.get()))
    }
}

fn reply(words: &str, (before, whole): (usize, bool)) -> PeekCopy {
    PeekCopy {
        first: words.to_owned(),
        reply: Some(Written { before, whole }),
        second: String::new(),
        ..PeekCopy::default()
    }
}

/// What one change asked of the card.
#[derive(Debug, Default)]
struct Moved {
    /// Where the text was put at once, and where it eases to.
    set: Vec<f32>,
    eased: Vec<f32>,
    /// Each text shown anew with its bottom on the card.
    texts: Vec<(String, f32)>,
}

struct Mounted {
    core: Core<ApproxTextEngine>,
    copy: Sender<PeekCopy>,
    /// The views hidden from a screen reader, each view's parent, and the words of each text.
    hidden: HashMap<NodeId, bool>,
    parents: HashMap<NodeId, NodeId>,
    words: HashMap<NodeId, String>,
}

impl Mounted {
    fn new((scale, reduce_motion): (f32, bool)) -> Self {
        let extent = Size::new(Points(WIDTH.get()), Points(92.0));
        let mut core = Core::new(ApproxTextEngine, extent);
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.set_font_scale(scale);
        core.set_environment(nsh_core::element::Environment {
            window: extent,
            font_scale: scale,
            reduce_motion,
            ..Default::default()
        });
        let (copy, written) = async_channel::unbounded();
        COPY.set(Some(written));
        core.mount_root(&Root::new::<Card>(|| ()));
        let mut mounted = Self {
            core,
            copy,
            hidden: HashMap::new(),
            parents: HashMap::new(),
            words: HashMap::new(),
        };
        mounted.write("", (0, false));
        mounted
    }

    /// Writes `words` and lays them out as the engine does: layouts answer before the frame.
    fn write(&mut self, words: &str, written: (usize, bool)) -> Moved {
        self.show(reply(words, written))
    }

    fn show(&mut self, copy: PeekCopy) -> Moved {
        (self.copy.try_send(copy)).expect("the card is mounted");
        let mut moved = Moved::default();
        loop {
            self.core.run_component_tasks();
            let batch = self.core.commit();
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            if batch.is_none() && events.is_empty() {
                return moved;
            }
            for item in batch.into_iter().flat_map(|batch| batch.items) {
                match item {
                    MountItem::Animation(AnimationOp::Set { value, .. }) => moved.set.push(value),
                    MountItem::Animation(AnimationOp::Start {
                        driver: Driver::Timing { to, .. },
                        ..
                    }) => moved.eased.push(to),
                    MountItem::Text { id, text, .. } => {
                        let node = self.core.measure(id).expect("laid out");
                        let bottom = node.page.y + node.frame.size.height;
                        moved.texts.push((text.text.clone(), bottom.0));
                        self.words.insert(id, text.text.clone());
                    }
                    MountItem::ViewProps { id, props } => {
                        self.hidden.insert(id, props.accessibility.hidden);
                    }
                    MountItem::Insert { parent, child, .. } => {
                        self.parents.insert(child, parent);
                    }
                    _ => {}
                }
            }
            for event in events {
                match event {
                    JsEvent::Event(id, kind, payload) => {
                        self.core.component_event(id, kind, &payload);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => self.core.component_layout(host, id, &listener, frame),
                    _ => {}
                }
            }
        }
    }
}

impl Mounted {
    /// The words on the card a screen reader finds.
    fn found(&self) -> Vec<&str> {
        let kept = |id: &NodeId| {
            std::iter::successors(Some(*id), |id| self.parents.get(id).copied())
                .all(|id| !self.hidden.get(&id).copied().unwrap_or_default())
        };
        let shown = |id: &NodeId| self.core.measure(*id).is_some();
        (self.words.iter())
            .filter(|(id, words)| !words.is_empty() && shown(id) && kept(id))
            .map(|(_, words)| &**words)
            .collect()
    }
}

const MORE: &str = "Click for the rest in Chat";
const SPEAKING: &str = "Speaking · Esc to stop";

fn more(moved: &Moved) -> bool {
    moved.texts.iter().any(|(text, _)| text == MORE)
}

/// `count` lines, each its own.
fn rows(count: usize) -> String {
    vec!["line"; count].join("\n")
}

/// Each line past the second rolls the text up by one, eased, with the way to the rest under it
/// from then on; nothing moves with the lines there were. Mutations: show the first two lines;
/// jump; ease again at each word.
#[test]
fn the_text_rolls_up_as_each_line_fills() {
    let mut card = Mounted::new((1.0, false));
    for count in [1, 2] {
        let moved = card.write(&rows(count), (0, false));
        assert_eq!(
            (&moved.eased[..], more(&moved)),
            (&[][..], false),
            "{count}"
        );
    }
    let third = card.write(&rows(3), (0, false));
    assert_eq!((&third.eased[..], more(&third)), (&[-20.0][..], true));
    let same = card.write(&format!("{} on", rows(3)), (0, false));
    assert_eq!((same.eased, same.set), (vec![], vec![]));
    assert_eq!(card.write(&rows(5), (0, false)).eased, [-60.0]);
}

/// Letting go of old lines moves the ones on the card with no roll. Mutation: ease there.
#[test]
fn letting_go_of_old_lines_moves_nothing_on_the_card() {
    let mut card = Mounted::new((1.0, false));
    let _ = card.write(&rows(6), (0, false));
    let moved = card.write(&rows(3), (12, false));
    assert_eq!((moved.eased, moved.set.last()), (vec![], Some(&-20.0)));
}

/// With reduced motion nothing eases, and the line being written waits below until it's whole or
/// the reply is. Mutations: ease; show the line as it's written.
#[test]
fn reduced_motion_shows_a_whole_line_at_a_time() {
    let mut card = Mounted::new((1.0, true));
    for (count, whole, want) in [
        (3, false, None),
        (4, false, Some(-20.0)),
        (4, true, Some(-40.0)),
    ] {
        let moved = card.write(&rows(count), (0, whole));
        assert_eq!(moved.eased, [0.0; 0], "{count}");
        let put = moved.set.last().copied().filter(|up| *up != 0.0);
        assert_eq!(put, want, "{count}, whole: {whole}");
    }
}

/// On the 92-point card two lines show with the way to the rest under them, two without it at
/// 150%, and one at 225%. Mutation: leave the text's scale out of the fit.
#[test]
fn a_reply_takes_the_lines_the_card_has_room_for() {
    for (scale, up, rest) in [
        (1.0, -40.0, true),
        (1.5, -60.0, false),
        (2.25, -135.0, false),
    ] {
        let mut card = Mounted::new((scale, false));
        let moved = card.write(&rows(4), (0, true));
        assert_eq!(
            (&moved.eased[..], more(&moved)),
            (&[up][..], rest),
            "{scale}"
        );
        let under = moved.texts.iter().find(|(text, _)| text == MORE);
        assert!(under.is_none_or(|(_, bottom)| *bottom <= 92.0), "{under:?}");
    }
}

/// Every notice is whole under a written reply, on its two lines inside the card's room, at each
/// width the card comes in and at each text size the card grows with, with one line of the reply
/// left over it. Mutations: give the notice one line's room; cut it at one line; let it run off the
/// card.
#[test]
fn a_notice_is_whole_under_a_reply_at_every_width() {
    for (width, scale) in [340.0, 480.0, 600.0]
        .into_iter()
        .flat_map(|width| [1.0, 1.5, 2.25].map(|scale| (width, scale)))
    {
        WIDTH.set(width * scale);
        GROWN.set(scale);
        for notice in crate::ui::card::tests::NOTICES {
            let words = crate::words::catalog().with_app(notice);
            let mut card = Mounted::new((scale, false));
            let moved = card.show(PeekCopy {
                second: words.clone(),
                notice: true,
                ..reply(&rows(4), (0, true))
            });
            let under = moved.texts.iter().find(|(text, _)| *text == words);
            let bottom = under.map(|(_, bottom)| *bottom);
            assert!(
                bottom.is_some_and(|bottom| bottom <= 27.0 + 61.0 * scale),
                "{words:?} at {width} and {scale}: {bottom:?}"
            );
            assert_eq!(moved.eased, [-60.0 * scale], "{width} and {scale}");
        }
    }
    WIDTH.set(340.0);
    GROWN.set(1.0);
}

/// While Kumo speaks the reply its state stands under the words, and the way to the rest takes its
/// place, on the same line and moving nothing, once it's done. Mutations: give the two different
/// room; roll the words as they swap.
#[test]
fn the_line_under_a_spoken_reply_changes_in_place() {
    for (scale, lines) in [(1.0, 2.0), (2.25, 2.0)] {
        GROWN.set(scale);
        let mut card = Mounted::new((scale, false));
        let spoken = |second: &str, whole| PeekCopy {
            second: second.to_owned(),
            speaking: !second.is_empty(),
            ..reply(&rows(4), (0, whole))
        };
        let during = card.show(spoken(SPEAKING, false));
        assert_eq!(during.eased, [(lines - 4.0) * 20.0 * scale], "{scale}");
        let after = card.show(spoken("", true));
        assert_eq!((&after.eased[..], &after.set[..]), (&[][..], &[][..]));
        let bottom = |moved: &Moved, line| {
            (moved.texts.iter())
                .find(|(text, _)| text == line)
                .map(|(_, bottom)| *bottom)
        };
        let (was, is) = (bottom(&during, SPEAKING), bottom(&after, MORE));
        assert!(was.is_some() && was == is, "{scale}: {was:?} then {is:?}");
    }
    GROWN.set(1.0);
}

/// A screen reader finds that Kumo is speaking while the words are being written, and the words
/// once they're whole, as in a reply nothing speaks. Mutations: hide the state with the words; let
/// a reader find words still being written.
#[test]
fn a_reader_finds_the_state_and_not_the_words_being_written() {
    let mut card = Mounted::new((1.0, false));
    let _ = card.write(&rows(1), (0, false));
    assert_eq!(card.found(), [""; 0], "nothing speaks it");
    let _ = card.show(PeekCopy {
        second: SPEAKING.to_owned(),
        speaking: true,
        ..reply(&rows(1), (0, false))
    });
    assert_eq!(card.found(), [SPEAKING]);
    let _ = card.write(&rows(1), (0, true));
    assert_eq!(card.found(), ["line"]);
}
