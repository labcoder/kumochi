//! The message box's screen button, beside the picture button, and its line in the picture's row:
//! the chip while the next message includes the screen, or that the screen was dropped. It draws the
//! pump's `ScreenShown`, and a press hands back the offer it was drawn for. Pressing takes no
//! picture; Send does. Nothing here shows while typed messages can't include the screen.

use std::rc::Rc;

use kumochi_shell_core::strings::Text;
use nsh_base::theme;
use nsh_core::LiveRegion;
use nsh_core::element::{
    Accessible, Element, Interactive, IntoElement, ParentElement, SharedString, Styled, View,
    canvas, computed, dynamic, effect, element_ref, px, request_animation_frame, stored, view,
    when,
};

use crate::platform::attach_view::{Attaching, GLYPH, chip_pill, glyph_button};
use crate::platform::shell::chat::compose::{self, Composer};
use crate::platform::shell::chat::pick::ModelShown;
use crate::platform::shell::chat::screen_send::{ScreenInput, ScreenShown};
use crate::ui::focus::keep_focus;
use crate::ui::glyph;
use crate::ui::text::{body, note};
use crate::ui::theme::{Size, length};
use crate::words::catalog;

/// The screen button, right of the picture button. Its name says what a press does or why it's off,
/// and so does its note. What a press asks makes the button: a press queued before that changed is
/// for a button that's gone, so a late one never does the opposite of what it showed.
pub(crate) fn screen_button(attaching: &Attaching) -> impl IntoElement {
    let (composer, admitted) = (attaching.composer, attaching.admitted);
    let (field, compose) = (attaching.field, Rc::clone(&attaching.compose));
    let drawn = computed(move || composer.with(|c| c.screen.as_ref().map(asked)));
    let (part, inside) = (element_ref(), stored(false));
    part.on_focus_in(move || {
        inside.replace(true);
    });
    part.on_focus_out(move || {
        inside.replace(false);
    });
    // shortcut: the field takes the focus a frame later, even from a control focused meanwhile, and
    // a second change in that frame loses it. Use OSC-1946's focus check before `TYPED_SCREEN` is on.
    effect(move || {
        drawn.with(|_| ());
        if inside.get() {
            drop(request_animation_frame(move |_| field.focus()));
        }
    });
    let button = move || {
        let asked = drawn.get().flatten();
        let compose = Rc::clone(&compose);
        glyph_button(
            move || composer.with(button_name).into(),
            glyph::screen,
            move || asked == Some(ScreenInput::Remove),
            move || !admitted.get() || asked.is_none(),
            move || {
                if let Some(asked) = asked
                    && admitted.get_untracked()
                {
                    compose(compose::Input::Screen(asked));
                }
                field.focus();
            },
        )
    };
    when(
        move || drawn.with(Option::is_some),
        move || view().element_ref(&part).child(dynamic(button.clone())),
    )
}

/// What the picture's row says of the screen.
pub(crate) fn screen_row(attaching: &Attaching) -> [impl IntoElement; 2] {
    let (composer, field) = (attaching.composer, attaching.field);
    let compose = Rc::clone(&attaching.compose);
    let holds = move || composer.with(included);
    let chip = element_ref();
    keep_focus(chip, holds, move || field.focus());
    let gone = move || composer.with(gone);
    [
        when(holds, move || {
            let compose = Rc::clone(&compose);
            screen_chip(
                move || composer.with(said),
                move || {
                    compose(compose::Input::Screen(ScreenInput::Remove));
                    field.focus();
                },
            )
            .element_ref(&chip)
        }),
        when(
            move || gone().is_some(),
            move || {
                view()
                    .mx(px(8.0))
                    .mt(px(8.0))
                    .p(px(8.0))
                    .rounded(|| px(length(Size::RadiusSm, 6.0)))
                    .bg(|| theme().secondary)
                    .child(
                        body(move || {
                            gone().map_or_default(|why| SharedString::from(catalog().get(why)))
                        })
                        .accessibility_live_region(|| LiveRegion::Polite)
                        .text_color(|| theme().secondary_foreground),
                    )
            },
        ),
    ]
}

/// Whether [`screen_row`] shows anything.
pub(crate) fn fills_row(c: &Composer) -> bool {
    included(c) || gone(c).is_some()
}

fn screen_chip(said: impl Fn() -> String + Copy + 'static, remove: impl Fn() + 'static) -> View {
    let mark = canvas(|| glyph::screen(theme().secondary_foreground))
        .size(px(GLYPH))
        .flex_shrink_0();
    let words = || catalog().get(Text::TypedScreenChip).into();
    let pill = chip_pill(mark, words, said, || Text::TypedScreenRemove, remove);
    view()
        .flex_row()
        .mx(px(8.0))
        .mt(px(8.0))
        .child(pill.tooltip(note(move || said().into())))
}

/// What a press asks of the pump, if it can ask anything.
fn asked(screen: &ScreenShown) -> Option<ScreenInput> {
    match screen.included {
        Some(_) => Some(ScreenInput::Remove),
        None => screen.offer.ok().map(ScreenInput::Include),
    }
}

fn button_name(c: &Composer) -> String {
    let screen = c.screen.as_ref();
    catalog().get(match screen.map(|screen| screen.offer) {
        _ if included(c) => Text::TypedScreenRemove,
        Some(Err(why)) => why.text(),
        _ => Text::TypedScreenInclude,
    })
}

fn included(c: &Composer) -> bool {
    (c.screen.as_ref()).is_some_and(|screen| screen.included.is_some())
}

fn gone(c: &Composer) -> Option<Text> {
    c.screen.as_ref().and_then(|screen| screen.gone)
}

/// Where the screenshot goes, and that Send takes it.
fn said(c: &Composer) -> String {
    match &c.chip.model {
        ModelShown::Model { name, .. } => catalog().with_model(Text::TypedScreenReady, name),
        _ => catalog().get(Text::TypedScreenReadyUnsure),
    }
}
