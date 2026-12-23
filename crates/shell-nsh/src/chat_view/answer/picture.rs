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
    AccessibilityRole, Accessible, Element, ElementRef, ImageSrc, Interactive, IntoElement, Memo,
    Owner, ParentElement, Signal, Styled, cleanup, computed, dark, dynamic, effect, element_ref,
    image, pixel_ratio, px, relative, scroll, signal, spawn, stored, timer, untracked, use_context,
    view, watch_scroll, when,
};
use nsh_core::geometry::{Bounds, Points};

use super::super::pictures::{Form, Ink, Pictures, Place, Shown, Written};
use super::super::{Conversation, List};
use super::{COPY_CODE, Names, Notes, copy, copy_face, diagram};
use crate::ui::button::{COMPACT_LINK_INSET, Kind, compact};
use crate::ui::control::focus_ring;
use crate::ui::theme::{Size, length};

/// The plate's room around the picture, and its border.
const PLATE: f32 = 12.0;
const BORDER: f32 = 1.0;
/// The tallest a picture shows, before Larger.
const TALLEST: f32 = 560.0;
/// How many times its usual size Larger may draw a picture.
const LARGER: f32 = 2.0;
/// How long after a change a card looks at where it is, so a fast scroll past one starts nothing
/// at each step.
const LOOK: Duration = Duration::from_millis(150);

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
fn fit(width: Points, ratio: f32, times: f32) -> Option<Fit> {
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
    let large = computed(move || at.get().filter(|&at| pictures.enlarged(at)));
    let (frame, width) = (element_ref(), signal(Points(0.0)));
    let boxes = computed(move || {
        nth.get()?;
        let boxed = |times| fit(width.get(), pixel_ratio(), times);
        Some([boxed(1.0)?, boxed(LARGER)?])
    });
    let form = computed(move || {
        let ink = match kind {
            diagram::Kind::Svg => Ink::Own,
            diagram::Kind::Mermaid if dark() => Ink::Dusk,
            diagram::Kind::Mermaid => Ink::Day,
        };
        let [usual, larger] = boxes.get()?;
        let fit = if large.get().is_some() { larger } else { usual };
        Some(Form { fit, ink })
    });
    ask_on_screen(frame, pictures, &source, form, at);

    let of = source.clone();
    let shown = computed(move || nth.get().and_then(|_| pictures.shown(&of, form.get())));
    let under = element_ref();
    let act = kept_in_view(under, pictures, source.clone(), form, at);
    let grows = computed(move || {
        let natural = shown.with(|shown| shown.as_ref().map(|shown| shown.natural));
        let sizes = boxes.get().zip(natural);
        let grows = sizes.is_some_and(|([usual, larger], natural)| {
            usual.fitted(natural) != larger.fitted(natural)
        });
        grows && !pictures.given_up(&source)
    });
    let reads = computed(move || at.get().is_some_and(|at| pictures.reads_code(at)));
    // The code goes only once the focus has left it, so a picture landing never drops the focus.
    let (block, held) = (element_ref(), signal(false));
    block.on_focus_in(move || held.set(true));
    block.on_focus_out(move || held.set(false));
    let plain = strings.get(Text::ChatDiagram);
    let face = computed(move || {
        let shown = shown.get().filter(|_| !reads.get() && !held.get())?;
        let name = shown.title.clone().unwrap_or_else(|| plain.clone());
        Some((shown, name, large.get()))
    });
    effect(move || {
        let Some((_, name, _)) = face.get() else {
            return;
        };
        row.names.update(|names| drop(names.insert(place, name)));
        cleanup(move || {
            if let Some(mut names) = untracked(|| row.names.try_get()) {
                names.remove(&place);
                row.names.set(names);
            }
        });
    });
    let words = Rc::clone(strings);
    view()
        .w_full()
        .element_ref(&frame)
        .on_layout(move |bounds: &Bounds<Points>| width.set(bounds.size.width))
        .child(dynamic(move || {
            face.get().map_or_else(
                || view().element_ref(&block).child(code()).into_element(),
                |(shown, name, large)| plate(shown, name, large, width).into_element(),
            )
        }))
        .child(when(
            move || face.with(Option::is_some) || (reads.get() && shown.with(Option::is_some)),
            move || {
                let sized = move || {
                    let sized = grows.get() || large.get().is_some();
                    sized && face.with(Option::is_some)
                };
                buttons(&words, act, reads, large, computed(sized)).element_ref(&under)
            },
        ))
}

/// What a press on one of `row`'s buttons does: the card's height changes, at once or when the
/// picture it asks for is drawn, and the list then shows `row`.
fn kept_in_view(
    row: ElementRef,
    pictures: Pictures,
    source: Written,
    form: Memo<Option<Form>>,
    at: Memo<Option<Place>>,
) -> impl Fn(fn(Pictures, Place)) + Copy + 'static {
    let (list, pressed) = (use_context::<List>(), stored(None));
    let show = move || {
        if let Some((list, press)) = list.zip(pressed.replace(None)) {
            list.keep_in_view(row, press);
        }
    };
    let settled = computed(move || {
        form.get()
            .is_some_and(|form| pictures.settled(&source, form))
    });
    effect(move || {
        if settled.get() {
            show();
        }
    });
    move |act: fn(Pictures, Place)| {
        let Some(at) = at.get_untracked() else {
            return;
        };
        pressed.replace(list.map(List::press));
        act(pictures, at);
        if settled.get_untracked() {
            show();
        }
    }
}

/// Show code, and Larger or Smaller while the picture is `sized`: it can grow, or has.
fn buttons(
    words: &Rc<Strings>,
    act: impl Fn(fn(Pictures, Place)) + Copy + 'static,
    reads: Memo<bool>,
    large: Memo<Option<Place>>,
    sized: Memo<bool>,
) -> nsh_core::element::View {
    let word = {
        let words = Rc::clone(words);
        move |text| words.get(text)
    };
    let code = word.clone();
    let code = move || {
        code(if reads.get() {
            Text::ChatShowPicture
        } else {
            Text::ChatShowCode
        })
    };
    view()
        .flex_row()
        .pt(px(4.0))
        .child(
            compact(code, Kind::Link, || false)
                .ml(px(-COMPACT_LINK_INSET))
                .on_press(move || act(Pictures::turn)),
        )
        .child(when(
            move || sized.get(),
            move || {
                let word = word.clone();
                let size = move || {
                    word(if large.get().is_some() {
                        Text::ChatSmaller
                    } else {
                        Text::ChatLarger
                    })
                };
                compact(size, Kind::Link, || false).on_press(move || act(Pictures::resize))
            },
        ))
}

/// Asks for the picture once `frame` is inside its conversation's list, looking when the list
/// moves, its contents or the picture's form change, or a drawing ends.
fn ask_on_screen(
    frame: ElementRef,
    pictures: Pictures,
    source: &Written,
    form: Memo<Option<Form>>,
    at: Memo<Option<Place>>,
) {
    let Some(screen) = use_context::<Screen>() else {
        return;
    };
    let spot = Spot { frame, screen };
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

/// The picture on the plate its [`Ink`] is read on, which stands empty at the same size once the
/// picture gave up its room. A `large` one is at its own size, and scrolls sideways when that is
/// wider than the card, where Tab stops at it so the arrow keys can move it. Any other is within
/// the card and [`TALLEST`], whatever box its pixels were drawn for. `across` is the card's width.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "a picture's side is at most 2,048"
)]
fn plate(
    shown: Shown,
    name: String,
    large: Option<Place>,
    across: Signal<Points>,
) -> impl IntoElement + use<> {
    let [width, height] = shown.size.map(|side| side as f32);
    let widest = if large.is_some() {
        f32::INFINITY
    } else {
        TALLEST * width / height
    };
    let empty = || ImageSrc::rgba(1, 1, vec![0; 4]);
    let picture = image(shown.image.unwrap_or_else(empty))
        .w(move || px((width / pixel_ratio()).min(widest)))
        .aspect_ratio(width / height);
    let plate = view()
        .self_start()
        .max_w(relative(1.0))
        .border(px(BORDER))
        .border_color(|| theme().border)
        .rounded(|| px(length(Size::RadiusCard, 10.0)))
        .bg(rgb(shown.ink.plate()));
    if large.is_none() {
        let picture = picture
            .accessible(true)
            .role(AccessibilityRole::Image)
            .label(name)
            .max_w(relative(1.0));
        return plate.overflow_hidden().p(px(PLATE)).child(picture);
    }
    // Worked out, not watched: a wide picture drawn again must stay a stop, or a Mac takes the
    // focus off it.
    let wider = move || width / pixel_ratio() > across.get().0 - 2.0 * (PLATE + BORDER) + 0.5;
    let room = view().p(px(PLATE)).child(picture.flex_shrink(0.0));
    // It clips itself, so the plate doesn't cut its ring off, and is the picture to a screen
    // reader, so the name is read once.
    plate.child(
        scroll()
            .horizontal()
            .overflow_hidden()
            .rounded(|| px(length(Size::RadiusCard, 10.0) - BORDER))
            .accessible(true)
            .role(AccessibilityRole::Image)
            .label(name)
            .focusable(wider)
            .focus_visible(focus_ring)
            .child(room),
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
