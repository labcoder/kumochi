//! The shared ground, its edge light and the peek's full-size, passive text.

use std::sync::{Arc, Weak};

use kumochi_protocol::constants::DEFAULT_ASSISTANT_NAME;
use kumochi_shell_core::presence::geometry::peek::{
    ACTION_HEIGHT, ACTION_TOP, ACTION_WIDTH, Action,
};
use kumochi_shell_core::strings::Text;
use nsh_base::theme;
use nsh_core::element::{
    Accessible, AnyElement, BoxShadow, FontWeight, Interactive, IntoElement, Memo, ParentElement,
    SharedString, Signal, Styled, View, cleanup, color, computed, dynamic, effect, font_scale, px,
    run_on_main_thread, text, view, when,
};
use nsh_core::{
    AccessibilityRole, GlassEffect, MacOsBackdrop, MacOsBackdropBlending, WindowsBackdrop,
};

use crate::platform::shell::{DockGeometry, Hint, PeekCopy};
use crate::ui::keycap::keycap;
use crate::ui::motion::Reveal;
use crate::ui::theme::{Backdrop, Size, Tone, length};
use crate::words::catalog;

/// The card's height under its first line's top, less a 4-point margin.
const REPLY_ROOM: f32 = 61.0;

/// `layer` placed on the reveal's bounds, with the system's glass behind it while `glass` says so:
/// one bound style part, so a moving reveal resolves one refinement a frame, glass or not.
fn surface(layer: View, reveal: Reveal, glass: impl Fn() -> bool + 'static) -> View {
    layer.absolute().style_with(move |s| {
        let Some([left, top, width, height, radius]) = reveal.bounds.get() else {
            return s.hidden();
        };
        let s = s
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .rounded(px(radius));
        if glass() {
            s.glass_effect(GlassEffect::Regular)
        } else {
            s
        }
    })
}

/// The peek's and the panel's one ground: the `glass` tint over the system's blur when Blurred is
/// asked for, the `glass-thin` tint over the system's glass for Glass, the opaque
/// `background` otherwise, each with a hairline. It must stay a plain sibling: a filter, an
/// offscreen layer or a rounded clip around it would lose or spill the material.
pub(crate) fn ground(reveal: Reveal, backdrop: Memo<Backdrop>) -> View {
    let blurred = move || backdrop.get() == Backdrop::Blurred;
    let glass = move || backdrop.get() == Backdrop::Glass;
    // shortcut: Blurred and Glass are requests; a window whose material NativeShell can't make
    // shows the tint over unblurred content and the app isn't told. Report a gap seen upstream.
    let ground = view()
        .bg(move || {
            let t = theme();
            let tint = match backdrop.get() {
                Backdrop::Blurred => t.color(Tone::Glass.token()),
                Backdrop::Glass => t.color(Tone::GlassThin.token()),
                Backdrop::Solid => None,
            };
            tint.unwrap_or(t.background)
        })
        .windows_backdrop(move || blurred().then(WindowsBackdrop::default))
        .macos_backdrop(move || blurred().then(behind_window))
        .border_1()
        .border_color(|| theme().border);
    surface(ground, reveal, glass).opacity(move || {
        if reveal.reduced() {
            reveal.visible()
        } else {
            1.0
        }
    })
}

/// The Mac's blur of what is behind the dock's transparent window, always active, since the dock
/// never becomes key.
fn behind_window() -> MacOsBackdrop {
    let mut backdrop = MacOsBackdrop::default();
    backdrop.blending = MacOsBackdropBlending::BehindWindow;
    backdrop
}

pub(crate) fn contact(geometry: Signal<Option<DockGeometry>>, reveal: Reveal) -> View {
    view()
        .absolute()
        .accessibility_elements_hidden(true)
        .rounded_full()
        .style_with(|s| {
            let t = theme();
            let tint = t.color(Tone::KumoMid.token()).unwrap_or(t.primary);
            s.bg(tint).shadow([BoxShadow {
                blur: px(5.0),
                color: color(tint).into(),
                ..BoxShadow::default()
            }])
        })
        .style_with(move |s| {
            let Some(g) = geometry.get().filter(|g| g.visibility.is_some()) else {
                return s.hidden();
            };
            let p = reveal.visible();
            let strength = if reveal.reduced() {
                p * 0.4
            } else {
                let beat = (p / 0.8).min(1.0);
                4.0 * beat * (1.0 - beat)
            };
            if strength <= 0.0 {
                return s.hidden();
            }
            let [left, top, width, height, _] = g.local_shape(g.shapes.pill());
            let (across, down) = if width >= height {
                (9.0, 2.0)
            } else {
                (2.0, 9.0)
            };
            s.left(px(left + (width - across) * 0.5))
                .top(px(top + (height - down) * 0.5))
                .w(px(across))
                .h(px(down))
                .opacity(strength)
        })
}

/// The hint's words and keycaps as items of one row, so a narrow peek or larger text wraps
/// between words. The glance row follows it in flow, so a wrapped hint pushes it down and the
/// card's clip lets it give way instead of overlapping.
fn hint_line(hint: &Hint, copy: Memo<PeekCopy>) -> View {
    let words = |part: &str| {
        part.split_whitespace()
            .map(|word| text(word.to_owned()).into_element())
            .collect::<Vec<AnyElement>>()
    };
    let mut keys = Vec::new();
    for (index, key) in hint.keys.iter().enumerate() {
        if index > 0 {
            keys.push(text(hint.join.clone()).into_element());
        }
        keys.push(keycap(key.clone()).into_element());
    }
    let row = view()
        .flex_row()
        .flex_wrap()
        .justify_center()
        .items_center()
        .gap(px(4.0))
        .accessible(true)
        .label(hint.sentence())
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .text_color(|| theme().foreground)
        .children(words(&hint.before))
        .children(keys)
        .children(words(&hint.after));
    let word = text(move || copy.with(|c| c.second.clone()))
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground);
    let glance = view()
        .mt(|| px(ACTION_TOP - 27.0 - length(Size::LeadingBody, 20.0)))
        .h(px(ACTION_HEIGHT))
        .flex_row()
        .items_center()
        .justify_center()
        .child(voice(copy, word))
        .child(when(
            move || copy.with(|c| !c.model.is_empty()),
            move || model(copy),
        ));
    view()
        .absolute()
        .top(px(27.0))
        .left(px(12.0))
        .right(px(12.0))
        .child(row)
        .child(glance)
}

fn first_line(copy: Memo<PeekCopy>) -> AnyElement {
    let hint = computed(move || copy.with(|c| c.hint.clone()));
    let reply = computed(move || copy.with(|c| c.reply));
    dynamic(move || {
        if reply.get() {
            return reply_lines(copy).into_element();
        }
        hint.with(|hint| hint.as_ref().map(|hint| hint_line(hint, copy)))
            .map_or_else(
                || state_line(copy).into_element(),
                IntoElement::into_element,
            )
    })
}

/// How many lines a reply takes on the card, and whether the line under it fits too.
fn reply_fit(copy: &PeekCopy) -> (u8, bool) {
    if copy.action.is_some() {
        return (1, false);
    }
    let line = length(Size::LeadingBody, 20.0) * font_scale();
    let captions = if copy.drawing_notice { 2.0 } else { 1.0 };
    let under = length(Size::LeadingCaption, 16.0) * font_scale() * captions;
    let fits = |lines: f32, under: f32| lines * line + under <= REPLY_ROOM;
    if copy.drawing_notice && !fits(2.0, under) {
        return (1, fits(1.0, under));
    }
    let lines = if fits(2.0, 0.0) { 2 } else { 1 };
    (
        lines,
        !copy.second.is_empty() && fits(f32::from(lines), under),
    )
}

fn reply_lines(copy: Memo<PeekCopy>) -> View {
    let words = text(move || copy.with(|c| c.first.clone()))
        .text_center()
        .number_of_lines(move || u32::from(copy.with(reply_fit).0))
        .accessible(true)
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .text_color(|| theme().foreground);
    let under = when(
        move || copy.with(reply_fit).1,
        move || {
            text(move || copy.with(|c| c.second.clone()))
                .text_center()
                .text_size(|| px(length(Size::TextCaption, 12.0)))
                .line_height(|| px(length(Size::LeadingCaption, 16.0)))
                .text_color(|| theme().muted_foreground)
        },
    );
    view()
        .absolute()
        .top(px(27.0))
        .left(px(12.0))
        .right(px(12.0))
        .child(words)
        .child(under)
}

fn state_line(copy: Memo<PeekCopy>) -> nsh_core::element::Text {
    let detail = text(move || copy.with(|c| c.first_parts().1.to_owned()))
        .font_weight(FontWeight::NORMAL)
        .text_color(|| theme().muted_foreground);
    text(move || copy.with(|c| c.first_parts().0.to_owned()))
        .absolute()
        .top(px(27.0))
        .left(px(12.0))
        .right(px(12.0))
        .text_center()
        .truncate()
        .accessible(true)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(|| px(theme().number(Size::TextBody.token()).unwrap_or(14.0)))
        .line_height(|| px(theme().number(Size::LeadingBody.token()).unwrap_or(20.0)))
        .text_color(move || {
            if copy.with(|c| c.destructive) {
                theme().destructive
            } else {
                theme().foreground
            }
        })
        .child(detail)
}

/// The glance row's first word, after its dot while voice is on.
fn voice(copy: Memo<PeekCopy>, word: nsh_core::element::Text) -> View {
    let dot = when(
        move || copy.with(|c| c.dot),
        || {
            view()
                .w(px(6.0))
                .h(px(6.0))
                .rounded_full()
                .bg(|| theme().primary)
        },
    );
    view()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(6.0))
        .child(dot)
        .child(word)
}

fn model(copy: Memo<PeekCopy>) -> nsh_core::element::Text {
    text(move || copy.with(|c| c.model.clone()))
        .min_w(px(0.0))
        .flex_shrink(1.0)
        .truncate()
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground)
        .style_with(move |s| {
            if copy.with(|c| c.second.is_empty()) {
                s
            } else {
                s.pl(px(16.0))
            }
        })
}

/// The glance row, or the button in its place: the recovery link or Esc's control.
fn glance_height(copy: Memo<PeekCopy>) -> f32 {
    if copy.with(|c| c.drawing_notice) {
        2.0 * length(Size::LeadingCaption, 16.0)
    } else {
        ACTION_HEIGHT
    }
}

fn glance_row(
    copy: Memo<PeekCopy>,
    card: Memo<Option<[f32; 3]>>,
    action: Memo<Option<Action>>,
    [retry_hint, escape_hint]: [SharedString; 2],
) -> View {
    let second = text(move || copy.with(|c| c.second.clone()))
        .role(AccessibilityRole::Text)
        .optional_label(move || action.get().map(|_| copy.with(|c| c.second.clone().into())))
        .optional_hint(move || {
            action.get().map(|action| match action {
                Action::Retry(_) => retry_hint.clone(),
                Action::Escape(_) => escape_hint.clone(),
            })
        })
        .text_center()
        .flex_shrink(1.0)
        .text_size(|| px(theme().number(Size::TextCaption.token()).unwrap_or(12.0)))
        .line_height(|| px(theme().number(Size::LeadingCaption.token()).unwrap_or(16.0)))
        .style_with(move |s| {
            if copy.with(|c| c.drawing_notice) {
                s.whitespace_normal().text_color(theme().muted_foreground)
            } else if copy.with(|c| c.action.is_some()) {
                s.truncate().text_color(theme().primary).underline()
            } else {
                s.truncate().text_color(theme().muted_foreground)
            }
        });
    view()
        .absolute()
        .top(px(ACTION_TOP))
        .h(move || px(glance_height(copy)))
        .flex_row()
        .items_center()
        .justify_center()
        .style_with(move |s| {
            if copy.with(|c| c.action.is_some()) {
                let width = card.get().map_or(0.0, |[_, _, width]| width);
                s.left(px((width - ACTION_WIDTH) * 0.5)).w(px(ACTION_WIDTH))
            } else {
                s.left(px(12.0)).right(px(12.0))
            }
        })
        .children([
            voice(copy, second)
                .style_with(move |s| {
                    if copy.with(|c| c.drawing_notice) {
                        s.w_full()
                    } else {
                        s
                    }
                })
                .justify_center()
                .into_element(),
            when(
                move || copy.with(|c| !c.model.is_empty()),
                move || model(copy),
            )
            .into_element(),
        ])
}

pub(crate) fn lines(
    card: Memo<Option<[f32; 3]>>,
    copy: Memo<PeekCopy>,
    reveal: Reveal,
    publish: fn(Weak<Action>),
) -> View {
    let strings = catalog();
    let open = strings.with_app(Text::OpenApp);
    let [keyboard, menu] = [Text::PeekKeyboardOpen, Text::PeekMenuOpen]
        .map(|hint| SharedString::from(strings.with_app(hint)));
    let open_hint = move || {
        if crate::platform::shortcut::heard_chord().is_some() {
            &keyboard
        } else {
            &menu
        }
        .clone()
    };
    let hints = [Text::PeekKeyboardRetry, Text::PeekKeyboardEscape]
        .map(|hint| SharedString::from(strings.get(hint)));
    // Mounted when the peek is asked for, not as the words fade in: a mount inside the motion
    // drops its frames. A panel asked for from the bar shows no peek words and mounts none.
    let first = when(
        move || reveal.open() || reveal.words() > 0.0,
        move || {
            // Drawn, and found by a reader, only once the words show and the card's clip has
            // passed the line's centre: a card growing up from the bar uncovers it from below.
            let shown = computed(move || {
                let Some([x, y, width]) = card.get() else {
                    return false;
                };
                let Some([left, top, across, down, _]) = reveal.bounds.get() else {
                    return false;
                };
                reveal.words() > 0.0
                    && (left..left + across).contains(&(x + width * 0.5))
                    && (top..top + down).contains(&(y + 37.0))
            });
            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full()
                .opacity(move || f32::from(shown.get()))
                .accessibility_elements_hidden(move || !shown.get())
                .child(first_line(copy))
        },
    );
    let action = computed(move || {
        let action = copy.with(|c| (!c.second.is_empty()).then_some(c.action).flatten())?;
        let [_, _, width, height, _] = reveal.bounds.get()?;
        (reveal.open()
            && reveal.words() >= 1.0
            && width >= ACTION_WIDTH
            && height >= ACTION_TOP + ACTION_HEIGHT)
            .then_some(action)
    });
    let row = when(
        move || copy.with(|c| c.glance() && (c.action.is_none() || action.get().is_some())),
        move || {
            effect(move || {
                if let Some(action) = action.get() {
                    let visible = Arc::new(action);
                    let offer = Arc::downgrade(&visible);
                    cleanup(move || drop(visible));
                    drop(run_on_main_thread(move || publish(offer)));
                }
            });
            glance_row(copy, card, action, hints.clone())
        },
    );
    let canvas = view()
        .absolute()
        .role(AccessibilityRole::Group)
        .label(open)
        .hint(open_hint)
        .style_with(move |s| {
            let Some([x, y, width]) = card.get() else {
                return s.hidden();
            };
            let Some([left, top, ..]) = reveal.bounds.get() else {
                return s.hidden();
            };
            s.left(px(x - left))
                .top(px(y - top))
                .w(px(width))
                .h(px(ACTION_TOP + glance_height(copy)))
        })
        .child(first)
        .child(row);
    surface(view(), reveal, || false)
        .overflow_hidden()
        .role(AccessibilityRole::Group)
        .label(DEFAULT_ASSISTANT_NAME)
        // Laid out from the ask; a reader finds the words only while they show.
        .accessibility_elements_hidden(move || !reveal.open() || reveal.words() <= 0.0)
        .opacity(move || reveal.words())
        .child(canvas)
}

#[cfg(test)]
pub(crate) mod tests {
    use kumochi_shell_core::presence::geometry::{Position, peek::Visibility};
    use nsh_core::element::{Component, NoEvent, Root, Scope, signal};
    use nsh_core::{ApproxTextEngine, Core, MountItem, Points, Size};

    use super::*;
    use crate::platform::shell::DockGeometry;

    thread_local! {
        static COPY: std::cell::Cell<Option<PeekCopy>> = const { std::cell::Cell::new(None) };
    }

    fn placed() -> DockGeometry {
        DockGeometry::new(
            Position::TopCenter,
            [0, 0, 1600, 900],
            1.0,
            Some(Visibility::Open),
        )
        .expect("the desktop fits the peek")
    }

    struct Peek;

    impl Component for Peek {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let geometry = placed();
            let [left, top, width, ..] = geometry.local_shape(geometry.shapes.card());
            let reveal = Reveal::new(signal(Some(geometry)), None);
            let copy = signal(COPY.take().expect("one projection for the peek"));
            lines(
                computed(move || Some([left, top, width])),
                computed(move || copy.get()),
                reveal,
                |_| {},
            )
        }
    }

    /// The peek's texts at `scale`, each with its frame on the card and the most lines it takes.
    fn mounted_reply(first: &str, scale: f32) -> Vec<(String, nsh_core::Bounds<Points>, u32)> {
        COPY.set(Some(PeekCopy {
            first: first.to_owned(),
            reply: true,
            second: MORE.to_owned(),
            ..PeekCopy::default()
        }));
        let extent = Size::new(Points(584.0), Points(656.0));
        let mut core = Core::new(ApproxTextEngine, extent);
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.set_font_scale(scale);
        core.set_environment(nsh_core::element::Environment {
            window: extent,
            font_scale: scale,
            ..Default::default()
        });
        core.mount_root(&Root::new::<Peek>(|| ()));
        let items = core.commit().expect("the peek mounted").items;
        let geometry = placed();
        let [left, top, ..] = geometry.local_shape(geometry.shapes.card());
        (items.iter())
            .filter_map(|item| match item {
                MountItem::Text { id, text, .. } => {
                    let node = core.measure(*id).expect("the text is laid out");
                    let mut on_card = nsh_core::Bounds::new(node.page, node.frame.size);
                    on_card.origin.x -= Points(left);
                    on_card.origin.y -= Points(top);
                    Some((text.text.clone(), on_card, text.max_lines))
                }
                _ => None,
            })
            .collect()
    }

    const MORE: &str = "Click for the rest in Chat";

    /// A reply takes two lines with the way to Chat under them, all on the card, and one line
    /// alone at the largest text. Mutations: measure the room without the text's scale; keep the
    /// glance row under a reply.
    #[test]
    fn a_reply_takes_the_lines_the_card_has_room_for() {
        let long = format!("{}…", "word ".repeat(18));
        for (scale, lines, more) in [(1.0, 2, true), (1.5, 2, false), (2.25, 1, false)] {
            let texts = mounted_reply(&long, scale);
            let names: Vec<_> = texts.iter().map(|(text, ..)| text.as_str()).collect();
            let want: &[&str] = if more { &[&long, MORE] } else { &[&long] };
            assert_eq!(names, want, "at {scale}");
            assert_eq!(texts[0].2, lines, "at {scale}");
            for (text, frame, _) in texts {
                let bottom = frame.origin.y + frame.size.height;
                assert!(
                    bottom <= Points(92.0),
                    "{text} ends at {bottom:?} at {scale}"
                );
            }
        }
    }

    pub(crate) fn mounted_glance(copy: PeekCopy, expected: &str) -> nsh_core::Bounds<Points> {
        COPY.set(Some(copy));
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Peek>(|| ()));
        let items = core.commit().expect("the peek mounted").items;
        let id = items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == expected => Some(*id),
                _ => None,
            })
            .expect("the full notice in the glance row");
        core.measure(id).expect("the notice is laid out").frame
    }
}
