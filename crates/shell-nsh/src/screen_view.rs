//! The message box's screen button, beside the picture button, and its line in the picture's row:
//! the chip while the next message includes the screen, or that the screen was dropped. It draws the
//! pump's `ScreenShown`, and a press hands back the offer it was drawn for. Pressing takes no
//! picture; Send does. Nothing here shows while typed messages can't include the screen.

use std::rc::Rc;

use kumochi_shell_core::strings::Text;
use nsh_base::theme;
use nsh_core::element::desktop::current_window;
use nsh_core::element::{
    Accessible, Element, Interactive, IntoElement, ParentElement, SharedString, Styled, View,
    canvas, computed, dynamic, element_ref, px, view, when,
};

use nsh_core::LiveRegion;

use crate::platform::attach_view::{Attaching, GLYPH, chip_pill, glyph_button};
use crate::platform::shell::chat::compose::{self, Composer};
use crate::platform::shell::chat::pick::ModelShown;
use crate::platform::shell::chat::screen_send::{ScreenInput, ScreenShown};
use crate::platform::typing_view::said_once;
use crate::ui::focus::hand_on_focus;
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
    let look = Rc::clone(&compose);
    let drawn = computed(move || composer.with(|c| c.screen.as_ref().map(asked)));
    let part = element_ref();
    hand_on_focus(part, move || drawn.with(|_| ()), move || field.focus());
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
        move || {
            // The pump reads Screen Recording as the box starts to show this button; the view
            // adds only its window taking focus, never the box being typed in.
            let look = Rc::clone(&look);
            current_window().on_focus_change(move |now| {
                if now {
                    look(compose::Input::Looked);
                }
            });
            view().element_ref(&part).child(dynamic(button.clone()))
        },
    )
}

/// What the picture's row says of the screen: the chip, and the line that the screen was removed. The
/// line's text stays mounted, since a platform announces a text's change and never a new text.
pub(crate) fn screen_row(attaching: &Attaching) -> (impl IntoElement, View) {
    let (composer, field) = (attaching.composer, attaching.field);
    let compose = Rc::clone(&attaching.compose);
    let holds = move || composer.with(included);
    let chip = element_ref();
    let shown = move || {
        holds();
    };
    hand_on_focus(chip, shown, move || field.focus());
    let gone = move || composer.with(gone);
    let live = said_once(composer, move || gone().is_some(), || true);
    let screen = when(holds, move || {
        let compose = Rc::clone(&compose);
        screen_chip(
            move || composer.with(said),
            move || {
                compose(compose::Input::Screen(ScreenInput::Remove));
                field.focus();
            },
        )
        .element_ref(&chip)
    });
    let removed = view()
        .flex_shrink_0()
        .mx(px(8.0))
        .overflow_hidden()
        .rounded(|| px(length(Size::RadiusSm, 6.0)))
        .bg(|| theme().secondary)
        .style_with(move |s| {
            if gone().is_some() {
                s.mt(px(8.0)).p(px(8.0))
            } else {
                s.h(px(0.0))
            }
        })
        .child(
            body(move || gone().map_or_default(|why| SharedString::from(catalog().get(why))))
                .accessibility_live_region(move || live.get())
                .text_color(|| theme().secondary_foreground),
        );
    (screen, removed)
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
    let heard = (words, said, || LiveRegion::Polite);
    let pill = chip_pill(
        mark,
        heard,
        || catalog().get(Text::TypedScreenRemove),
        remove,
    );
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
        _ if screen.is_some_and(|screen| screen.refused) => Text::TypedScreenIncludeRefused,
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
