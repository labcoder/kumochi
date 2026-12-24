//! The message box's image: the picture button in its second row, the image's own row above the
//! words, and why Send waits for either. The rules are shell-core's (`attach`); this draws the
//! pump's `ImageShown` and reports presses, each with the conversation and the image it was drawn
//! for. Nothing here shows while images can't be attached.

use std::f32::consts::{PI, TAU};
use std::rc::Rc;

use kumochi_shell_core::attach::{AttachId, NoPick, Press};
use kumochi_shell_core::strings::Text;
use nsh_base::{button, theme};
use nsh_core::element::desktop::{WindowRef, current_window};
use nsh_core::element::{
    Accessible, AdaptiveColor, Element, ElementRef, Interactive, IntoElement, Memo, Painter,
    ParentElement, SharedString, Signal, Stored, Styled, View, canvas, computed, effect,
    element_ref, px, reduce_motion, request_animation_frame, stored, text, view, when,
};
use nsh_core::geometry::Bounds;
use nsh_core::{EllipsizeMode, LiveRegion, Points};

use crate::platform::screen_view;
use crate::platform::shell::chat::attach::{AttachInput, Chip, ImageShown};
use crate::platform::shell::chat::compose::{self, Composer};
use crate::platform::shell::chat::pick::ModelShown;
use crate::platform::typing_view::{BoxState, Presses};
use crate::ui::button::{Kind, compact};
use crate::ui::control::{Pressable, clear};
use crate::ui::focus::keep_focus;
use crate::ui::glyph;
use crate::ui::motion::LIGHT_MS;
use crate::ui::picker::chip_text;
use crate::ui::text::{body, note};
use crate::ui::theme::{Size, length};
use crate::words::catalog;

pub(crate) const GLYPH: f32 = 14.0;

/// One host's picture controls: an image's, and the screen's.
#[derive(Clone)]
pub(crate) struct Attaching {
    pub(crate) composer: Signal<Composer>,
    pub(crate) admitted: Signal<bool>,
    /// The host's window, which the file window opens over.
    window: WindowRef,
    /// Where a press leaves it for the pump's answer.
    presses: Stored<Presses>,
    pub(crate) field: ElementRef,
    height: Signal<Points>,
    pub(crate) compose: Rc<dyn Fn(compose::Input)>,
}

impl Attaching {
    pub(crate) fn new(
        state: &BoxState,
        field: ElementRef,
        compose: impl Fn(compose::Input) + 'static,
    ) -> Self {
        Self {
            composer: state.composer,
            admitted: state.admitted,
            window: current_window(),
            presses: state.presses,
            field,
            height: state.image_height,
            compose: Rc::new(compose),
        }
    }

    fn offered(&self) -> impl Fn() -> bool + Copy + 'static {
        let composer = self.composer;
        move || composer.with(|c| c.image.is_some())
    }

    /// Whether an image can't be chosen now.
    fn off(&self) -> impl Fn() -> bool + Copy + 'static {
        let (composer, admitted) = (self.composer, self.admitted);
        move || {
            !admitted.get()
                || composer.with(|c| {
                    c.image
                        .as_ref()
                        .is_none_or(|image| pick_off(c, image).is_some())
                })
        }
    }

    /// Asks for a file window over this host, for the image shown now.
    fn choose(&self) {
        let asked = self.composer.with_untracked(|c| {
            let ((slot, _), image) = (c.slot?, c.image.as_ref()?);
            let over = image.chip.as_ref().map(|(id, _)| *id);
            pick_off(c, image)
                .is_none()
                .then_some(AttachInput::Choose { slot, over })
        });
        if let Some(asked) = asked
            && self.admitted.get_untracked()
        {
            (self.presses).with(|p| p.over = Some(self.window.clone()));
            (self.compose)(compose::Input::Attach(asked));
        }
    }

    /// Takes image `id` off, and gives the field the focus the pressed button had.
    fn remove(&self, id: AttachId) {
        if let Some((slot, _)) = self.composer.with_untracked(|c| c.slot) {
            (self.compose)(compose::Input::Attach(AttachInput::Remove { slot, id }));
        }
        self.field.focus();
    }
}

/// The picture button, left of the model chip. Its name says why it's off, and so does its note.
pub(crate) fn picture_button(attaching: Attaching) -> impl IntoElement {
    let (composer, off) = (attaching.composer, attaching.off());
    let offered = attaching.offered();
    let picking = computed(move || composer.with(|c| c.image.as_ref().is_some_and(|i| i.picking)));
    let (admitted, field) = (attaching.admitted, attaching.field);
    let was = stored(false);
    effect(move || {
        let open = picking.get();
        // However the file window closed, the words are next.
        if was.replace(open) && !open && admitted.get_untracked() {
            drop(request_animation_frame(move |_| field.focus()));
        }
    });
    when(offered, move || {
        let name = move || SharedString::from(composer.with(button_name));
        let attaching = attaching.clone();
        glyph_button(
            name,
            glyph::picture,
            move || picking.get(),
            off,
            move || {
                attaching.choose();
            },
        )
    })
}

/// A button of row two that shows only `glyph`: `name` is what a screen reader hears and what its
/// note reads, and `held` keeps it lit.
pub(crate) fn glyph_button(
    name: impl Fn() -> SharedString + Clone + 'static,
    glyph: fn(AdaptiveColor) -> Painter,
    held: impl Fn() -> bool + Copy + 'static,
    off: impl Fn() -> bool + Copy + 'static,
    press: impl Fn() + 'static,
) -> View {
    view().tooltip(note(name.clone())).child(
        button()
            .accessibility_label(move || Some(name()))
            .disabled(off)
            .size(px(28.0))
            .rounded(|| px(length(Size::RadiusSm, 6.0)))
            .items_center()
            .justify_center()
            .pressable(
                move || if held() { theme().accent } else { clear() },
                || theme().foreground,
            )
            .on_press(press)
            .child(
                canvas(move || {
                    let t = theme();
                    glyph(if off() && !held() {
                        t.muted_foreground.opacity(0.5)
                    } else {
                        t.foreground
                    })
                })
                .size(px(GLYPH)),
            ),
    )
}

/// The picture's row above the words: the image's chip, or why there's no image and the two ways on,
/// and the screen's. It is always the field's sibling, empty without either, so the field keeps its
/// node.
pub(crate) fn image_row(attaching: &Attaching) -> View {
    let composer = attaching.composer;
    let chip =
        computed(move || composer.with(|c| c.image.as_ref().and_then(|image| image.chip.clone())));
    let blocked = move || matches!(chip.get(), Some((_, Chip::Blocked(_))));
    let held = move || chip.with(Option::is_some) && !blocked();
    let (chip_part, blocked_part, field) = (element_ref(), element_ref(), attaching.field);
    keep_focus(chip_part, held, move || field.focus());
    keep_focus(blocked_part, blocked, move || field.focus());
    let (holds, refuses) = (attaching.clone(), attaching.clone());
    let height = attaching.height;
    let (screen, screen_gone) = screen_view::screen_row(attaching);
    view()
        .on_layout(move |bounds: &Bounds<Points>| height.set(bounds.size.height))
        .flex_shrink_0()
        .flex_col()
        .style_with(move |s| {
            let s = if reduce_motion() {
                s
            } else {
                s.transition_opacity().duration(LIGHT_MS).ease_out()
            };
            let shows = chip.with(Option::is_some) || composer.with(screen_view::fills_row);
            s.opacity(if shows { 1.0 } else { 0.0 })
        })
        .child(when(held, move || {
            image_chip(&holds, chip).element_ref(&chip_part)
        }))
        .child(when(blocked, move || {
            blocked_line(&refuses, chip).element_ref(&blocked_part)
        }))
        .child(screen)
        .child(screen_gone)
}

fn image_chip(attaching: &Attaching, chip: Memo<Option<(AttachId, Chip)>>) -> View {
    let composer = attaching.composer;
    let preparing = move || matches!(chip.get(), Some((_, Chip::Preparing)));
    let words = move || match chip.get() {
        Some((_, Chip::Ready(name))) => name.as_str().to_owned().into(),
        Some((_, Chip::Preparing)) => catalog().get(Text::AttachPreparing).into(),
        Some((_, Chip::Blocked(_))) | None => SharedString::default(),
    };
    let said = move || match chip.get() {
        Some((_, Chip::Ready(name))) => composer.with(|c| match &c.chip.model {
            // Named only once the image would go: a model can show while its account is unsettled.
            ModelShown::Model { name: model, .. }
                if (c.image.as_ref()).is_some_and(|image| image.press == Press::Attached) =>
            {
                catalog().attached(name.as_str(), Some(model))
            }
            _ => catalog().attached(name.as_str(), None),
        }),
        Some((_, Chip::Preparing)) => catalog().get(Text::AttachPreparing),
        Some((_, Chip::Blocked(_))) | None => String::new(),
    };
    let remove = attaching.clone();
    let mark = view()
        .relative()
        .size(px(GLYPH))
        .flex_shrink_0()
        .child(layer(
            move || !preparing(),
            canvas(|| glyph::picture(theme().secondary_foreground)).size(px(GLYPH)),
        ))
        .child(layer(
            preparing,
            view().size(px(GLYPH)).child(when(preparing, spinner)),
        ));
    let remove_name = move || {
        if preparing() {
            Text::AttachStop
        } else {
            Text::AttachRemove
        }
    };
    let pill = chip_pill(mark, words, said, remove_name, move || {
        if let Some((id, _)) = chip.get_untracked() {
            remove.remove(id);
        }
    });
    view().flex_row().mx(px(8.0)).mt(px(8.0)).child(pill)
}

/// What the message carries: `mark`, its `words`, which a screen reader hears as `said`, and the
/// button that takes it off.
pub(crate) fn chip_pill(
    mark: impl IntoElement,
    words: impl Fn() -> SharedString + 'static,
    said: impl Fn() -> String + 'static,
    remove_name: impl Fn() -> Text + 'static,
    remove: impl Fn() + 'static,
) -> View {
    let foreground = || theme().secondary_foreground;
    view()
        .flex_row()
        .items_center()
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .min_h(px(28.0))
        .pl(px(8.0))
        .pr(px(2.0))
        .gap(px(6.0))
        .rounded(|| px(length(Size::RadiusSm, 6.0)))
        .bg(|| theme().secondary)
        .child(mark)
        .child(
            text(words)
                .label(move || SharedString::from(said()))
                .accessibility_live_region(|| LiveRegion::Polite)
                // One line that loses its middle, so a file's extension stays.
                .truncate()
                .text_overflow(EllipsizeMode::Middle)
                .flex_shrink(1.0)
                .text_size(|| px(length(Size::TextCaption, 12.0)))
                .line_height(|| px(length(Size::LeadingCaption, 16.0)))
                .text_color(foreground),
        )
        .child(
            button()
                .accessibility_label(move || Some(catalog().get(remove_name()).into()))
                .size(px(24.0))
                .flex_shrink_0()
                .rounded(|| px(length(Size::RadiusSm, 6.0)))
                .items_center()
                .justify_center()
                .pressable(clear, foreground)
                .on_press(remove)
                .child(canvas(move || glyph::cross(foreground())).size(px(GLYPH))),
        )
}

/// One of the two pictures the chip's glyph cross-fades between, in place.
fn layer(shown: impl Fn() -> bool + 'static, content: impl IntoElement) -> View {
    view()
        .absolute()
        .inset_0()
        .style_with(move |s| {
            let s = if reduce_motion() {
                s
            } else {
                s.transition_opacity().duration(LIGHT_MS).ease_out()
            };
            s.opacity(if shown() { 1.0 } else { 0.0 })
        })
        .child(content)
}

/// Turns only while an image is prepared, and stands still with Reduce motion.
fn spinner() -> impl IntoElement {
    let arc = canvas(|| {
        glyph::pen(theme().secondary_foreground)
            .begin_path()
            .arc(7.0, 7.0, 5.0, 0.0, TAU - PI / 2.0)
            .stroke()
    })
    .size(px(GLYPH));
    view()
        .size(px(GLYPH))
        .child(when(reduce_motion, {
            let still = arc.clone();
            move || still.clone()
        }))
        .child(when(
            || !reduce_motion(),
            move || view().size(px(GLYPH)).animate_spin().child(arc.clone()),
        ))
}

fn blocked_line(attaching: &Attaching, chip: Memo<Option<(AttachId, Chip)>>) -> View {
    let (choose, leave, off) = (attaching.clone(), attaching.clone(), attaching.off());
    let composer = attaching.composer;
    let why_off = move || {
        composer.with(|c| {
            (c.image.as_ref())
                .and_then(|image| pick_off(c, image))
                .unwrap_or_default()
        })
    };
    let why = move || match chip.get() {
        Some((_, Chip::Blocked(why))) => SharedString::from(catalog().get(why)),
        _ => SharedString::default(),
    };
    view()
        .flex_col()
        .gap(px(6.0))
        .mx(px(8.0))
        .mt(px(8.0))
        .p(px(8.0))
        .rounded(|| px(length(Size::RadiusSm, 6.0)))
        .bg(|| theme().secondary)
        .child(
            body(why)
                .accessibility_live_region(|| LiveRegion::Polite)
                .text_color(|| theme().destructive),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    view().tooltip(note(move || why_off().into())).child(
                        compact(catalog().get(Text::AttachChooseAgain), Kind::Secondary, off)
                            .accessibility_label(move || {
                                let name = match why_off() {
                                    why if why.is_empty() => catalog().get(Text::AttachChooseAgain),
                                    why => why,
                                };
                                Some(SharedString::from(name))
                            })
                            .on_press(move || choose.choose()),
                    ),
                )
                .child(
                    compact(catalog().get(Text::AttachContinue), Kind::Secondary, || {
                        false
                    })
                    .on_press(move || {
                        if let Some((id, _)) = chip.get_untracked() {
                            leave.remove(id);
                        }
                    }),
                ),
        )
}

/// What the picture button does, or why it can't.
fn button_name(c: &Composer) -> String {
    let image = c.image.as_ref();
    (image.and_then(|image| pick_off(c, image))).unwrap_or_else(|| {
        catalog().get(match image.and_then(|image| image.chip.as_ref()) {
            Some((_, Chip::Ready(_))) => Text::AttachReplace,
            _ => Text::AttachOpen,
        })
    })
}

/// Why no image can be chosen, if none can: what turns the buttons off, names them and is noted.
fn pick_off(c: &Composer, image: &ImageShown) -> Option<String> {
    let why = match image.off {
        _ if image.picking => Text::AttachOffPicking,
        None => return None,
        Some(NoPick::Offline) => Text::AttachOffOffline,
        Some(NoPick::Preparing) => Text::AttachOffPreparing,
        Some(NoPick::ModelUnknown) => Text::AttachOffModelUnknown,
        Some(NoPick::NoModel) => Text::AttachOffNoModel,
        Some(NoPick::Screen) => Text::AttachOffScreen,
        Some(NoPick::TextOnly) => {
            let model = match &c.chip.model {
                ModelShown::Model { name, .. } => name.clone(),
                other => chip_text(other),
            };
            return Some(catalog().with_model(Text::AttachOffTextOnly, &model));
        }
    };
    Some(catalog().get(why))
}

/// Why Send can't be pressed on `draft`, if it can't: what turns it off, names it and is noted.
pub(crate) fn send_off(c: &Composer, draft: &str) -> Option<Text> {
    if !c.online {
        return Some(Text::MessageSendOffline);
    }
    if c.asking.is_some() {
        return Some(Text::MessageSendAsking);
    }
    let image = c.image.as_ref()?;
    match (&image.chip, image.press) {
        (_, Press::Kept(Text::AttachPicking)) => Some(Text::MessageSendPicking),
        (Some((_, Chip::Preparing)), _) => Some(Text::MessageSendPreparing),
        (Some((_, Chip::Blocked(_))), _) => Some(Text::MessageSendChoose),
        (Some((_, Chip::Ready(_))), Press::Attached) => {
            draft.trim().is_empty().then_some(Text::MessageSendNoWords)
        }
        (Some((_, Chip::Ready(_))), _) => Some(Text::MessageSendModelUnknown),
        (None, _) => None,
    }
}

#[cfg(test)]
#[path = "attach_view_tests.rs"]
pub(in crate::platform) mod tests;
