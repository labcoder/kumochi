//! A finished diagram in a settled answer, as a picture card: its code until the picture is drawn, then
//! the picture on a plate, with Show code under it. Nothing is asked for until the block is
//! on screen.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::svg_draw::Fit;
use nsh_base::text_view::{Block, CustomNode, Document};
use nsh_base::{
    TextViewClasses, TextViewCodeAction, TextViewCodeActionEvent, TextViewMenuItem, text_view,
    theme,
};
use nsh_core::color::rgb;
use nsh_core::element::{
    AccessibilityRole, Accessible, Element, ElementRef, Interactive, IntoElement, Memo, Owner,
    ParentElement, Styled, cleanup, computed, dark, dynamic, effect, element_ref, image,
    pixel_ratio, px, relative, signal, spawn, stored, timer, use_context, view, watch_scroll, when,
};
use nsh_core::geometry::{Bounds, Points};

use super::super::pictures::{Form, Ink, Pictures, Shown};
use super::{COPY_CODE, Notes, copy, copy_face, diagram};
use crate::ui::button::{COMPACT_LINK_INSET, Kind, compact};
use crate::ui::theme::{Size, length};

/// The plate's room around the picture, and its border.
const PLATE: f32 = 12.0;
const BORDER: f32 = 1.0;
/// The tallest a picture shows.
const TALLEST: f32 = 560.0;
/// How long after a change a card looks at where it is, so a fast scroll past one starts nothing
/// at each step.
const LOOK: Duration = Duration::from_millis(150);

/// Where the conversation shows, for a card in it to tell whether it is on screen.
#[derive(Clone, Copy)]
pub(in super::super) struct Screen {
    pub(in super::super) list: ElementRef,
    pub(in super::super) active: Memo<bool>,
}

/// The box a picture gets in a card `width` points wide, on a display of `ratio` pixels a point.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "`as` saturates, and Fit refuses an empty box and cuts a large one"
)]
fn fit(width: Points, ratio: f32) -> Option<Fit> {
    let side = |points: f32| (points * ratio).floor() as u32;
    let inside = width.0 - 2.0 * (PLATE + BORDER);
    Fit::new([side(inside), side(TALLEST)], ratio)
}

/// Shows `node`, one of [`diagram::Finished`]'s.
pub(super) fn card(
    node: &CustomNode,
    pictures: Pictures,
    strings: &Rc<Strings>,
    notes: Notes,
) -> impl IntoElement + use<> {
    let (code, copied) = (node.children.clone(), Rc::clone(strings));
    let code = move || code_block(code.clone(), &copied, notes);
    let Some((kind, source)) = diagram::drawable(node) else {
        return view().child(code());
    };
    let source = Arc::<str>::from(source);
    let (frame, width) = (element_ref(), signal(Points(0.0)));
    let form = computed(move || {
        let ink = match kind {
            diagram::Kind::Svg => Ink::Own,
            diagram::Kind::Mermaid if dark() => Ink::Dusk,
            diagram::Kind::Mermaid => Ink::Day,
        };
        fit(width.get(), pixel_ratio()).map(|fit| Form { fit, ink })
    });
    ask_on_screen(frame, pictures, &source, form);

    let of = Arc::clone(&source);
    let shown = computed(move || pictures.shown(&of, form.get()));
    let of = Arc::clone(&source);
    let reads = computed(move || pictures.reads_code(&of));
    let (plain, words) = (strings.get(Text::ChatDiagram), Rc::clone(strings));
    view()
        .w_full()
        .element_ref(&frame)
        .on_layout(move |bounds: &Bounds<Points>| width.set(bounds.size.width))
        .child(dynamic(move || {
            shown.get().filter(|_| !reads.get()).map_or_else(
                || code().into_element(),
                |s| plate(s, &plain).into_element(),
            )
        }))
        .child(when(
            move || shown.with(Option::is_some),
            move || {
                let (source, words) = (Arc::clone(&source), Rc::clone(&words));
                let label = move || {
                    words.get(if reads.get() {
                        Text::ChatShowPicture
                    } else {
                        Text::ChatShowCode
                    })
                };
                view().flex_row().pt(px(4.0)).child(
                    compact(label, Kind::Link, || false)
                        .ml(px(-COMPACT_LINK_INSET))
                        .on_press(move || pictures.turn(&source)),
                )
            },
        ))
}

/// Asks for the picture once `frame` is inside its conversation's list, looking when the list
/// moves, its contents or the picture's form change, or a drawing ends.
fn ask_on_screen(
    frame: ElementRef,
    pictures: Pictures,
    source: &Arc<str>,
    form: Memo<Option<Form>>,
) {
    let Some(screen) = use_context::<Screen>() else {
        return;
    };
    let of = Arc::clone(source);
    effect(move || {
        if let Some(form) = form.get() {
            let (life, of) = (pictures.hold(&of, form), Arc::clone(&of));
            cleanup(move || pictures.release(life, &of, form));
        }
    });
    let (owner, looking) = (Owner::current(), stored(false));
    let of = Arc::clone(source);
    let look = Rc::new(move || {
        let ready = screen.active.get() && form.get().is_some_and(|f| !pictures.settled(&of, f));
        if !ready || looking.replace(true) {
            return;
        }
        let of = Arc::clone(&of);
        owner.run(|| {
            drop(spawn(async move {
                timer(LOOK).await;
                let (block, list) = (frame.measure().await, screen.list.measure().await);
                looking.replace(false);
                if let (Some(block), Some(list), Some(form)) = (block, list, form.get_untracked())
                    && screen.active.get_untracked()
                    && block.page.y < list.page.y + list.frame.size.height
                    && list.page.y < block.page.y + block.frame.size.height
                {
                    pictures.want(&of, form);
                }
            }));
        });
    });
    let moved = Rc::clone(&look);
    effect(move || look());
    watch_scroll(move || screen.list.node(), move |_| moved());
}

/// The picture at its own size, or as wide as the card when that is less, on the plate its
/// [`Ink`] is read on.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "a picture's side is at most 2,048"
)]
fn plate(shown: Shown, plain: &str) -> impl IntoElement + use<> {
    let [width, height] = shown.size.map(|side| side as f32);
    let name = shown.title.unwrap_or_else(|| plain.to_owned());
    view()
        .self_start()
        .max_w(relative(1.0))
        .p(px(PLATE))
        .border(px(BORDER))
        .border_color(|| theme().border)
        .rounded(|| px(length(Size::RadiusCard, 10.0)))
        .bg(rgb(shown.ink.plate()))
        .child(
            image(shown.image)
                .accessible(true)
                .role(AccessibilityRole::Image)
                .label(name)
                .w(move || px(width / pixel_ratio()))
                .max_w(relative(1.0))
                .aspect_ratio(width / height),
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
        assert_eq!(fit(Points(480.0), 1.0), Fit::new([454, 560], 1.0));
        assert_eq!(fit(Points(480.0), 1.5), Fit::new([681, 840], 1.5));
        assert_eq!(fit(Points(27.0), 1.0), Fit::new([1, 560], 1.0));
        assert_eq!(fit(Points(26.0), 1.0), None, "no room inside the plate");
    }
}
