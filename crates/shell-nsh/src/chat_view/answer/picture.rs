//! A finished diagram in a settled answer, as a picture card: its code until the picture is drawn,
//! then the picture on a plate, with Show code under it. Nothing is asked for until the block is on
//! screen.

use std::rc::Rc;
use std::time::Duration;

use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::svg_check::MAX_BLOCKS_PER_ANSWER;
use kumochi_shell_core::svg_draw::Fit;
use kumochi_shell_core::threads::chat::RowKey;
use nsh_base::text_view::{Block, CustomNode, Document};
use nsh_base::{
    TextViewClasses, TextViewCodeAction, TextViewCodeActionEvent, TextViewMenuItem, text_view,
    theme,
};
use nsh_core::color::rgb;
use nsh_core::element::{
    AccessibilityRole, Accessible, Element, ElementRef, Image, ImageSrc, Interactive, IntoElement,
    Memo, Owner, ParentElement, Styled, View, cleanup, computed, dark, dynamic, effect,
    element_ref, image, pixel_ratio, px, relative, signal, spawn, stored, timer, untracked,
    use_context, view, watch_scroll, when,
};
use nsh_core::geometry::{Bounds, Points};

use super::super::pictures::{Form, Ink, Opened, Pictures, Place, Shown, Written};
use super::super::{Conversation, List};
use super::{COPY_CODE, Names, Notes, copy, copy_face, diagram};
use crate::ui::button::{COMPACT_LINK_INSET, Kind, compact};
use crate::ui::theme::{Size, length};

/// The plate's room around the picture, and its border.
pub(in super::super) const PLATE: f32 = 12.0;
pub(in super::super) const BORDER: f32 = 1.0;
/// The tallest a picture shows in its message.
const TALLEST: f32 = 560.0;
/// How many times that size it may be drawn over the chat.
pub(in super::super) const LARGER: f32 = 2.0;
/// How long after a change a card looks at where it is, so a fast scroll past one starts nothing
/// at each step.
pub(in super::super) const LOOK: Duration = Duration::from_millis(150);

/// Where the conversation shows, for a card in it to tell whether it is on screen.
#[derive(Clone, Copy)]
pub(in super::super) struct Screen {
    pub(in super::super) list: ElementRef,
    pub(in super::super) active: Memo<bool>,
}

/// Where one card is.
#[derive(Clone, Copy)]
pub(in super::super) struct Spot {
    frame: ElementRef,
    screen: Screen,
}

impl Spot {
    pub(in super::super) fn new(frame: ElementRef, screen: Screen) -> Self {
        Self { frame, screen }
    }

    /// How far the card is off screen, in the list's heights, or below zero when it is on it. It is
    /// measured with the next commit, and the list can have moved by the time the answer is read.
    pub(in super::super) fn away(self) -> impl Future<Output = f32> {
        let (block, list) = (self.frame.measure(), self.screen.list.measure());
        async move {
            let (block, list) = (block.await, list.await);
            let active = untracked(|| self.screen.active.try_get()) == Some(true);
            let (Some(block), Some(list), true) = (block, list, active) else {
                return f32::INFINITY;
            };
            let height = list.frame.size.height;
            let under = block.page.y - (list.page.y + height);
            let over = list.page.y - (block.page.y + block.frame.size.height);
            under.0.max(over.0) / height.0
        }
    }
}

/// The box a picture gets in a card `width` points wide, on a display of `ratio` pixels a point,
/// `times` its usual size.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "`as` saturates, and Fit refuses an empty box and cuts a large one"
)]
pub(in super::super) fn fit(width: Points, ratio: f32, times: f32) -> Option<Fit> {
    let side = |points: f32| (points * times * ratio).floor() as u32;
    let inside = width.0 - 2.0 * (PLATE + BORDER);
    Fit::new([side(inside), side(TALLEST)], ratio)
}

/// What a card needs of the answer's row it is in.
#[derive(Clone, Copy)]
pub(super) struct Row {
    pub(super) conversation: Conversation,
    pub(super) key: RowKey,
    pub(super) names: Names,
}

/// Shows `node`, one of [`diagram::Finished`]'s.
pub(super) fn card(
    node: &CustomNode,
    row: Row,
    strings: &Rc<Strings>,
    notes: Notes,
) -> impl IntoElement + use<> {
    let (code, copied) = (node.children.clone(), Rc::clone(strings));
    let code = move || code_block(code.clone(), &copied, notes);
    let numbered = diagram::drawable(node).filter(|&(place, ..)| place < MAX_BLOCKS_PER_ANSWER);
    let Some((place, kind, source)) = numbered else {
        return view().child(code());
    };
    let pictures = row.conversation.pictures;
    let source = Written {
        kind,
        text: source.into(),
    };
    let answer = row.conversation.chat.with(|chat| chat.answer_of(row.key));
    let above = super::drawable_above(row.conversation, row.key);
    // An answer's first two are drawn, whatever becomes of them. Its rows can mount in any order.
    let nth = computed(move || Some(above.get()? + place).filter(|&n| n < MAX_BLOCKS_PER_ANSWER));
    let at = computed(move || nth.get().map(|n| (answer, n)));
    let (frame, width) = (element_ref(), signal(Points(0.0)));
    let form = computed(move || {
        nth.get()?;
        Some(Form {
            fit: fit(width.get(), pixel_ratio(), 1.0)?,
            ink: ink(kind),
            expanded: false,
        })
    });
    ask_on_screen(frame, pictures, &source, form, at);

    let of = source.clone();
    let shown = computed(move || nth.get().and_then(|_| pictures.shown(&of, form.get())));
    let reads = computed(move || at.get().is_some_and(|at| pictures.reads_code(at)));
    // The code goes only once the focus has left it, so a picture landing never drops the focus.
    let (block, held) = (element_ref(), signal(false));
    block.on_focus_in(move || held.set(true));
    block.on_focus_out(move || held.set(false));
    let plain = strings.get(Text::ChatDiagram);
    let face = computed(move || {
        let shown = shown.get().filter(|_| !reads.get() && !held.get())?;
        let name = shown.title.clone().unwrap_or_else(|| plain.clone());
        Some((shown, name))
    });
    name_picture(row.names, place, face);
    let words = Rc::clone(strings);
    let (list, height, under) = (use_context::<List>(), stored(Points(0.0)), element_ref());
    let expand = move |opener| {
        let visit = list.and_then(|list| list.visit.get_untracked());
        if let Some((visit, at)) = visit.zip(at.get_untracked()) {
            pictures.open(Some(Opened {
                visit,
                at,
                source: source.clone(),
                width: width.get_untracked(),
                opener,
            }));
        }
    };
    let press = expand.clone();
    let press = move || press(None);
    view()
        .w_full()
        .element_ref(&frame)
        .on_layout(move |bounds: &Bounds<Points>| {
            width.set(bounds.size.width);
            if height.replace(bounds.size.height) != bounds.size.height
                && let Some((list, at)) = list.zip(at.get_untracked())
            {
                list.keep_in_view(at, under);
            }
        })
        .child(dynamic(move || {
            if height.get().0 > 0.0
                && let Some((list, at)) = list.zip(at.get_untracked())
            {
                list.replacing(at, frame);
            }
            face.get().map_or_else(
                || view().element_ref(&block).child(code()).into_element(),
                |(shown, name)| plate(shown, name, press.clone()).into_element(),
            )
        }))
        .child(when(
            move || face.with(Option::is_some) || (reads.get() && shown.with(Option::is_some)),
            move || {
                let turn = move || {
                    if let Some(at) = at.get_untracked() {
                        if let Some(list) = list {
                            list.pressed(at, row.key, frame);
                        }
                        pictures.turn(at);
                    }
                };
                let can_expand = move || face.with(Option::is_some);
                let buttons = buttons(&words, reads, turn, can_expand, expand.clone());
                view().element_ref(&under).child(buttons)
            },
        ))
}

fn name_picture(names: Names, place: usize, face: Memo<Option<(Shown, String)>>) {
    effect(move || {
        let Some((_, name)) = face.get() else {
            return;
        };
        names.update(|names| drop(names.insert(place, name)));
        cleanup(move || {
            if let Some(mut current) = untracked(|| names.try_get()) {
                current.remove(&place);
                names.set(current);
            }
        });
    });
}

/// Show code, and Expand while it `can_expand`.
fn buttons(
    words: &Rc<Strings>,
    reads: Memo<bool>,
    turn: impl Fn() + 'static,
    can_expand: impl Fn() -> bool + 'static,
    expand: impl Fn(Option<ElementRef>) + Clone + 'static,
) -> View {
    let (code, picture) = (
        words.get(Text::ChatShowCode),
        words.get(Text::ChatShowPicture),
    );
    let label = move || {
        if reads.get() {
            picture.clone()
        } else {
            code.clone()
        }
    };
    let bigger = words.get(Text::ChatExpand);
    view()
        .flex_row()
        .pt(px(4.0))
        .child(
            compact(label, Kind::Link, || false)
                .ml(px(-COMPACT_LINK_INSET))
                .on_press(turn),
        )
        .child(when(can_expand, move || {
            let (button, expand) = (element_ref(), expand.clone());
            compact(bigger.clone(), Kind::Link, || false)
                .element_ref(&button)
                .on_press(move || expand(Some(button)))
        }))
}

/// Asks for the picture once `frame` is inside its conversation's list, looking when the list
/// moves, its contents or the picture's form change, or a drawing ends.
pub(in super::super) fn ask_on_screen(
    frame: ElementRef,
    pictures: Pictures,
    source: &Written,
    form: Memo<Option<Form>>,
    at: Memo<Option<Place>>,
) {
    let Some(screen) = use_context::<Screen>() else {
        return;
    };
    let spot = Spot::new(frame, screen);
    let of = source.clone();
    effect(move || {
        let card = pictures.hold(&of, form.get(), spot);
        cleanup(move || pictures.release(card));
    });
    let (owner, looking) = (Owner::current(), stored(false));
    let of = source.clone();
    let look = Rc::new(move || {
        let ready = screen.active.get() && form.get().is_some_and(|f| !pictures.settled(&of, f));
        if !ready || looking.replace(true) {
            return;
        }
        let of = of.clone();
        owner.run(|| {
            drop(spawn(async move {
                timer(LOOK).await;
                // A change from here on is looked at anew.
                looking.replace(false);
                let turn = pictures.turns();
                if spot.away().await < 0.0 {
                    pictures.want(&of, form, at, turn).await;
                }
            }));
        });
    });
    let moved = Rc::clone(&look);
    effect(move || look());
    watch_scroll(move || screen.list.node(), move |_| moved());
}

/// What a diagram is drawn in under the present look.
pub(in super::super) fn ink(kind: diagram::Kind) -> Ink {
    match kind {
        diagram::Kind::Svg => Ink::Own,
        diagram::Kind::Mermaid if dark() => Ink::Dusk,
        diagram::Kind::Mermaid => Ink::Day,
    }
}

/// A picture `tallest` points tall at most and its size in pixels. It is empty at the same size once
/// it gave up its room.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "a picture's side is at most 2,048"
)]
pub(in super::super) fn drawn(shown: Shown, tallest: f32) -> (Image, [f32; 2]) {
    let [width, height] = shown.size.map(|side| side as f32);
    let empty = || ImageSrc::rgba(1, 1, vec![0; 4]);
    let widest = tallest * width / height;
    let picture = image(shown.image.unwrap_or_else(empty))
        .w(move || px((width / pixel_ratio()).min(widest)))
        .aspect_ratio(width / height);
    (picture, [width, height])
}

/// The picture on the plate its [`Ink`] is read on, within the card and [`TALLEST`], whatever box
/// its pixels were drawn for. A press on it is Expand's, which Tab and a screen reader have.
fn plate(shown: Shown, name: String, expand: impl Fn() + 'static) -> View {
    let ground = rgb(shown.ink.plate());
    let (picture, _) = drawn(shown, TALLEST);
    view()
        .self_start()
        .max_w(relative(1.0))
        .border(px(BORDER))
        .border_color(|| theme().border)
        .rounded(|| px(length(Size::RadiusCard, 10.0)))
        .bg(ground)
        .overflow_hidden()
        .p(px(PLATE))
        .child(
            picture
                .accessible(true)
                .role(AccessibilityRole::Image)
                .label(name)
                .max_w(relative(1.0))
                .focusable(false)
                .on_press(expand),
        )
}

/// The block as an answer without pictures shows it. The styles come down from the answer's view.
fn code_block(blocks: Vec<Block>, strings: &Strings, notes: Notes) -> impl IntoElement + use<> {
    let (document, word) = (Document::new(blocks), strings.get(Text::ChatCopy));
    text_view()
        .document(Some(document))
        .selectable(true)
        .classes(TextViewClasses {
            code_block_header: Some("focus-within:opacity-100".into()),
            ..TextViewClasses::default()
        })
        .context_menu(vec![TextViewMenuItem::new(TextViewMenuItem::COPY)])
        .code_block_actions(vec![
            TextViewCodeAction::new(COPY_CODE).with_label(strings.get(Text::ChatCopyCode)),
        ])
        .render_code_block_action(move |_: &TextViewCodeAction| copy_face(word.clone()))
        .on_code_block_action(move |action: &TextViewCodeActionEvent| {
            if action.id == COPY_CODE {
                copy(action.code.code.clone(), notes);
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_gets_the_card_less_the_plate_and_at_most_560_points_of_height() {
        assert_eq!(fit(Points(480.0), 1.0, 1.0), Fit::new([454, 560], 1.0));
        assert_eq!(fit(Points(480.0), 1.5, 1.0), Fit::new([681, 840], 1.5));
        assert_eq!(fit(Points(27.0), 1.0, 1.0), Fit::new([1, 560], 1.0));
        assert_eq!(
            fit(Points(26.0), 1.0, 1.0),
            None,
            "no room inside the plate"
        );
        assert_eq!(
            fit(Points(480.0), 1.5, LARGER),
            Fit::new([1362, 1680], 1.5),
            "twice the box, at no more pixels to a unit"
        );
    }
}
