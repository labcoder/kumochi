//! The message box's images: the picture button in its second row, their own row above the
//! words, and why Send waits for either. The rules are shell-core's (`attach`); this draws the
//! pump's `ImageShown` and reports presses, each with the conversation and the image it was drawn
//! for. Nothing here shows while images can't be attached.

use std::rc::Rc;

use kumochi_shell_core::attach::{AttachId, FileLabel, NoPick, Press};
use kumochi_shell_core::strings::Text;
use nsh_base::{button, theme};
use nsh_core::element::desktop::current_window;
use nsh_core::element::{
    Accessible, AdaptiveColor, Element, ElementRef, Interactive, IntoElement, Memo, Painter,
    ParentElement, ReadSignal, SharedString, Signal, Stored, Styled, View, canvas, computed, each,
    effect, element_ref, font_scale, input_modality, px, reduce_motion, request_animation_frame,
    scroll, signal, stored, text, view, when,
};
use nsh_core::geometry::Bounds;
use nsh_core::platform::InputModality;
use nsh_core::{
    AccessibilityRole, EllipsizeMode, LiveRegion, Points, RevealOptions, ScrollAlignment,
};

use crate::platform::screen_view;
use crate::platform::shell::chat::attach::{AttachInput, Chip, ImageShown};
use crate::platform::shell::chat::compose::{self, Composer};
use crate::platform::shell::chat::pick::ModelShown;
use crate::platform::typing_view::{BoxState, Presses};
use crate::platform::{Os, Panels as _};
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
/// The widest one of several chips gets, in points at the usual text size.
const CHIP_WIDEST: f32 = 200.0;
/// The room several chips leave in the row for the next one's start, in points.
const NEXT_SHOWS: f32 = 24.0;

/// One host's picture controls: an image's, and the screen's.
#[derive(Clone)]
pub(crate) struct Attaching {
    pub(crate) composer: Signal<Composer>,
    pub(crate) admitted: Signal<bool>,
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

    /// Asks for a file window over this host: to add an image, or to replace what failed or went.
    fn choose(&self) {
        let asked = self.composer.with_untracked(|c| {
            let ((slot, _), image) = (c.slot?, c.image.as_ref()?);
            let over = image.blocked().map(|(id, _)| *id);
            pick_off(c, image)
                .is_none()
                .then_some(AttachInput::Choose { slot, over })
        });
        if let Some(asked) = asked
            && self.admitted.get_untracked()
        {
            (self.presses).with(|p| p.over = self.field.node());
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

#[cfg(test)]
thread_local! {
    /// What a test says is in front, in place of the system's answer.
    pub(crate) static OURS_IN_FRONT: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// The picture button, left of the model chip. Its name says why it's off, and so does its note.
pub(crate) fn picture_button(attaching: Attaching) -> impl IntoElement {
    let (composer, off) = (attaching.composer, attaching.off());
    let offered = attaching.offered();
    let picking = computed(move || composer.with(|c| c.image.as_ref().is_some_and(|i| i.picking)));
    let (admitted, field) = (attaching.admitted, attaching.field);
    let was = stored(false);
    // NativeShell's dialog can have another of Kumochi's windows as its owner, which Windows puts
    // in front as the dialog closes: the field would then count as focused and take no key. Its
    // own window comes back first, but only from a window of Kumochi's own, read in the frame
    // that asks: Windows lets the request through over another app that came forward meanwhile.
    let window = current_window();
    effect(move || {
        let open = picking.get();
        // However the file window closed, the words are next.
        if was.replace(open) && !open && admitted.get_untracked() {
            let window = window.clone();
            drop(request_animation_frame(move |_| {
                #[cfg(not(test))]
                let ours = Os::own_window_in_front();
                #[cfg(test)]
                let ours = OURS_IN_FRONT.get().unwrap_or_else(Os::own_window_in_front);
                // A host that hid since the file window closed stays hidden.
                if ours && admitted.get_untracked() {
                    window.focus();
                }
                field.focus();
            }));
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

/// The pictures' row above the words: the images' chips, or why one or all aren't there and the two
/// ways on, and the screen's. It is always the field's sibling, empty without either, so the field
/// keeps its node.
pub(crate) fn image_row(attaching: &Attaching) -> View {
    let composer = attaching.composer;
    let chips = computed(move || {
        composer.with(|c| (c.image.as_ref()).map_or_else(Vec::new, |image| image.chips.clone()))
    });
    let failed = computed(move || {
        composer.with(|c| c.image.as_ref().and_then(|image| image.blocked().cloned()))
    });
    let blocked = move || failed.with(Option::is_some);
    let held = move || !chips.with(Vec::is_empty) && !blocked();
    let (chip_part, blocked_part, field) = (element_ref(), element_ref(), attaching.field);
    keep_focus(chip_part, held, move || field.focus());
    keep_focus(blocked_part, blocked, move || field.focus());
    let (holds, refuses) = (attaching.clone(), attaching.clone());
    let (height, width) = (attaching.height, signal(None));
    let (screen, screen_gone) = screen_view::screen_row(attaching);
    view()
        .on_layout(move |bounds: &Bounds<Points>| {
            height.set(bounds.size.height);
            width.set(Some(bounds.size.width));
        })
        .flex_shrink_0()
        .flex_col()
        .style_with(move |s| {
            let s = if reduce_motion() {
                s
            } else {
                s.transition_opacity().duration(LIGHT_MS).ease_out()
            };
            let shows = !chips.with(Vec::is_empty) || composer.with(screen_view::fills_row);
            s.opacity(if shows { 1.0 } else { 0.0 })
        })
        .child(when(held, move || {
            image_chips(&holds, chips, width).element_ref(&chip_part)
        }))
        .child(when(blocked, move || {
            blocked_line(&refuses, failed).element_ref(&blocked_part)
        }))
        .child(status(composer))
        .child(screen)
        .child(screen_gone)
}

/// What a screen reader is told as an image is ready, fails or goes, once each. It draws nothing, and
/// its text stays mounted, since a platform announces a text's change and never a new text.
fn status(composer: Signal<Composer>) -> View {
    let ids = |ended: &[(AttachId, String)]| ended.iter().map(|(id, _)| *id).collect::<Vec<_>>();
    // Every image told, never forgotten since no id comes back, then the last ones and their words.
    let shown = ids(&composer.with_untracked(ended));
    let told = stored((shown, Vec::new(), String::new()));
    let news = computed(move || {
        let ended = composer.with(ended);
        told.with(|(told, last, words)| {
            let here = ids(&ended);
            let (now, said): (Vec<_>, Vec<_>) = (ended.into_iter())
                .filter(|(id, _)| !told.contains(id))
                .unzip();
            if !now.is_empty() {
                told.extend(&now);
                (*last, *words) = (now, said.join(" "));
            } else if !last.iter().all(|id| here.contains(id)) {
                words.clear();
            }
            SharedString::from(words.clone())
        })
    });
    view()
        .h(px(0.0))
        .overflow_hidden()
        .child(text(move || news.get()).accessibility_live_region(|| LiveRegion::Polite))
}

/// The images that are ready and the one that failed or went, in their order, with what is said of each.
fn ended(c: &Composer) -> Vec<(AttachId, String)> {
    let Some(image) = &c.image else {
        return Vec::new();
    };
    let failed = image.blocked().map(|(id, _)| *id);
    (image.chips.iter().enumerate())
        .filter_map(|(at, (id, chip))| {
            let said = match chip {
                Chip::Ready(file) => attached(c, file.as_str(), [at + 1, image.chips.len()]),
                Chip::Blocked { .. } if failed == Some(*id) => failure(image)?,
                Chip::Blocked { .. } | Chip::Preparing(_) => return None,
            };
            Some((*id, said))
        })
        .collect()
}

/// That `file` is attached, its place among them, and who it goes to.
fn attached(c: &Composer, file: &str, place: [usize; 2]) -> String {
    let model = match &c.chip.model {
        // Named only once the images would go: a model can show while its account is unsettled.
        ModelShown::Model { name, .. }
            if (c.image.as_ref()).is_some_and(|image| image.press == Press::Attached) =>
        {
            Some(name.as_str())
        }
        _ => None,
    };
    catalog().attached(file, place, model)
}

/// Why an image or all of them aren't there: of several, which one, and that the rest are.
fn failure(image: &ImageShown) -> Option<String> {
    let (_, Chip::Blocked { why, file, .. }) = image.blocked()? else {
        return None;
    };
    let line = match file.as_ref().map(FileLabel::as_str) {
        Some(file) if image.chips.len() > 1 && !file.is_empty() => catalog().file_why(file, *why),
        _ => catalog().get(*why),
    };
    let kept = |(_, chip): &(AttachId, Chip)| !matches!(chip, Chip::Blocked { .. });
    Some(if image.chips.iter().any(kept) {
        let strings = catalog();
        strings.notice_pair(&line, &strings.get(Text::AttachOthersKept))
    } else {
        line
    })
}

/// The images' chips in one row that scrolls sideways, as tall as one chip whatever their number. The
/// newest comes into view as it's added and once it's ready, and any as the keyboard reaches its
/// button: the platform would show only the button.
fn image_chips(
    attaching: &Attaching,
    chips: Memo<Vec<(AttachId, Chip)>>,
    width: Signal<Option<Points>>,
) -> View {
    let attaching = attaching.clone();
    // The image whose button has the focus. One removed with it stays here, and is on no chip.
    let focused = stored(None);
    // The whole row for one image; less for each of several, so the next one shows at any text size.
    let widest = move || {
        let row = width.get().map_or(px(CHIP_WIDEST), |row| row - px(16.0));
        if chips.with(Vec::len) > 1 {
            (row - px(NEXT_SHOWS)).min(px(CHIP_WIDEST) * font_scale())
        } else {
            row
        }
    };
    view()
        .role(AccessibilityRole::Group)
        .label(catalog().get(Text::AttachImages))
        .child(
            scroll()
                .horizontal()
                .scrollbar(false)
                .keep_content_mounted()
                .flex_shrink_0()
                .child(
                    view()
                        .flex_row()
                        .gap(px(6.0))
                        .px(px(8.0))
                        .pt(px(8.0))
                        .child(each(
                            move || chips.get(),
                            |(id, _)| *id,
                            move |chip, _| {
                                let me = element_ref();
                                let reveal = move || {
                                    let nearest = ScrollAlignment::Nearest;
                                    me.reveal(RevealOptions::default().vertical(nearest));
                                };
                                let id = chip.with_untracked(|(id, _)| *id);
                                me.on_focus_out(move || {
                                    focused.with(|at| at.take_if(|at| *at == id));
                                });
                                me.on_focus_in(move || {
                                    focused.replace(Some(id));
                                    // A pointer's press keeps what it is on under it.
                                    if input_modality() == Some(InputModality::Keyboard) {
                                        reveal();
                                    }
                                });
                                let ready = computed(move || {
                                    chip.with(|(_, chip)| matches!(chip, Chip::Ready(_)))
                                });
                                effect(move || {
                                    ready.get();
                                    if chips.with_untracked(|all| all.iter().all(|c| c.0 <= id)) {
                                        // Once it's laid out at its own width, and never over the
                                        // one whose button has the focus: Enter would remove it.
                                        drop(request_animation_frame(move |_| {
                                            let other = focused.get().filter(|at| *at != id);
                                            let held = |all: &Vec<(AttachId, Chip)>| {
                                                all.iter().any(|c| Some(c.0) == other)
                                            };
                                            if !chips.with_untracked(held) {
                                                reveal();
                                            }
                                        }));
                                    }
                                });
                                view()
                                    .element_ref(&me)
                                    .max_w(widest)
                                    .flex_row()
                                    .flex_shrink_0()
                                    .child(image_chip(&attaching, chip, chips))
                            },
                        )),
                ),
        )
}

fn image_chip(
    attaching: &Attaching,
    chip: ReadSignal<(AttachId, Chip)>,
    chips: Memo<Vec<(AttachId, Chip)>>,
) -> View {
    let composer = attaching.composer;
    let preparing = move || chip.with(|(_, chip)| matches!(chip, Chip::Preparing(_)));
    let file = move || {
        chip.with(|(_, chip)| match chip {
            Chip::Ready(name) | Chip::Preparing(name) => name.as_str().to_owned(),
            Chip::Blocked { .. } => String::new(),
        })
    };
    // Beside others, a name tells which one its button stops.
    let alone = move || chips.with(Vec::len) == 1;
    let words = move || {
        SharedString::from(if preparing() && alone() {
            catalog().get(Text::AttachPreparing)
        } else {
            file()
        })
    };
    // Its place among them, from 1, and how many there are.
    let place = move || {
        let id = chip.with(|(id, _)| *id);
        chips.with(|all| {
            let at = all.iter().position(|(other, _)| *other == id);
            [at.map_or(1, |at| at + 1), all.len()]
        })
    };
    let said = move || {
        if preparing() {
            return if alone() {
                catalog().get(Text::AttachPreparing)
            } else {
                catalog().file_why(&file(), Text::AttachPreparing)
            };
        }
        composer.with(|c| attached(c, &file(), place()))
    };
    // Its words change as others come and go; the row's status tells what is news.
    let live = || LiveRegion::None;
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
            view()
                .size(px(GLYPH))
                .child(when(preparing, glyph::spinner)),
        ));
    let remove_name = move || {
        let text = if preparing() {
            Text::AttachStop
        } else {
            Text::AttachRemove
        };
        catalog().with_file(text, &file())
    };
    chip_pill(mark, (words, said, live), remove_name, move || {
        remove.remove(chip.with_untracked(|(id, _)| *id));
    })
}

/// What the message carries: `mark`, its words, what a screen reader hears of them and whether it is
/// told as that changes, and the button that takes it off.
pub(crate) fn chip_pill(
    mark: impl IntoElement,
    (words, said, live): (
        impl Fn() -> SharedString + 'static,
        impl Fn() -> String + 'static,
        impl Fn() -> LiveRegion + 'static,
    ),
    remove_name: impl Fn() -> String + 'static,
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
                .accessibility_live_region(live)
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
                .accessibility_label(move || Some(remove_name().into()))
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

fn blocked_line(attaching: &Attaching, failed: Memo<Option<(AttachId, Chip)>>) -> View {
    let (choose, leave, off) = (attaching.clone(), attaching.clone(), attaching.off());
    let composer = attaching.composer;
    let why_off = move || {
        composer.with(|c| {
            (c.image.as_ref())
                .and_then(|image| pick_off(c, image))
                .unwrap_or_default()
        })
    };
    let why = move || {
        let line = composer.with(|c| c.image.as_ref().and_then(failure));
        SharedString::from(line.unwrap_or_default())
    };
    let goes_on = move || {
        let several = matches!(failed.get(), Some((_, Chip::Blocked { several: true, .. })));
        SharedString::from(catalog().get(if several {
            Text::AttachContinueSeveral
        } else {
            Text::AttachContinue
        }))
    };
    view()
        .flex_col()
        .gap(px(6.0))
        .mx(px(8.0))
        .mt(px(8.0))
        .p(px(8.0))
        .rounded(|| px(length(Size::RadiusSm, 6.0)))
        .bg(|| theme().secondary)
        .child(body(why).text_color(|| theme().destructive))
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
                    compact(goes_on, Kind::Secondary, || false).on_press(move || {
                        if let Some((id, _)) = failed.get_untracked() {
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
        let adds = image.is_some_and(|i| !i.chips.is_empty() && i.blocked().is_none());
        catalog().get(if adds {
            Text::AttachAnother
        } else {
            Text::AttachOpen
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
        Some(NoPick::Capturing) => Text::AttachOffCapturing,
        Some(NoPick::ModelUnknown) => Text::AttachOffModelUnknown,
        Some(NoPick::NoModel) => Text::AttachOffNoModel,
        Some(NoPick::Screen) => Text::AttachOffScreen,
        Some(NoPick::Full) => return Some(catalog().images_full()),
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
    if image.press == Press::Kept(Text::AttachPicking) {
        return Some(Text::MessageSendPicking);
    }
    if image.blocked().is_some() {
        return Some(Text::MessageSendChoose);
    }
    if image.chips.is_empty() {
        return None;
    }
    if (image.chips.iter()).any(|(_, chip)| matches!(chip, Chip::Preparing(_))) {
        return Some(Text::MessageSendPreparing);
    }
    if image.press == Press::Attached {
        draft.trim().is_empty().then_some(Text::MessageSendNoWords)
    } else {
        Some(Text::MessageSendModelUnknown)
    }
}

#[cfg(test)]
#[path = "attach_view_tests.rs"]
pub(in crate::platform) mod tests;
