//! The shared ground, its edge light and the peek's full-size, passive text.

use std::cell::RefCell;
use std::sync::{Arc, Weak};

use kumochi_protocol::constants::DEFAULT_ASSISTANT_NAME;
use kumochi_shell_core::presence::geometry::peek::{
    ACTION_TOP, Action, CARD_ROOM, CARD_TOP, TextSize, action_box,
};
use kumochi_shell_core::strings::Text;
use nsh_base::theme;
use nsh_core::element::{
    Accessible, AnyElement, BoxShadow, FontWeight, Interactive, IntoElement, Memo, ParentElement,
    SharedString, Signal, Styled, View, cleanup, color, computed, dynamic, effect, font_scale, px,
    run_on_main_thread, text, untracked, view, when,
};
use nsh_core::{
    AccessibilityRole, Bounds, GlassEffect, MacOsBackdrop, MacOsBackdropBlending, PointerEvents,
    Points, WindowsBackdrop,
};

use crate::platform::shell::{DockGeometry, Hint, PeekCopy};
use crate::ui::keycap::keycap;
use crate::ui::kumo::palette::SKYLIGHT;
use crate::ui::motion::Reveal;
use crate::ui::theme::{Backdrop, Size, Tone, length};
use crate::ui::written;
use crate::words::catalog;

/// The least room beside the peek's words.
const SIDE: f32 = 12.0;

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
            let tint = SKYLIGHT.flat.adaptive();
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
/// between words.
fn hint_row(hint: &Hint) -> View {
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
    view()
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
        .children(words(&hint.after))
}

/// Lays the shortcut hint out unseen at the peek's width, before the peek opens, and `report`s how
/// much more than its one usual line it takes. The last hint stays while other words show, so the
/// card keeps its height from one state to the next.
pub(crate) fn measured_hint(
    geometry: Signal<Option<DockGeometry>>,
    shown: impl Fn() -> Option<Hint> + 'static,
    report: impl Fn(u16) + Clone + 'static,
) -> View {
    let last = RefCell::new(None);
    let hint = computed(move || {
        if let Some(shown) = shown() {
            last.replace(Some(shown));
        }
        last.borrow().clone()
    });
    let across = computed(move || geometry.get().map(|g| g.local_shape(g.shapes.card())[2]));
    view()
        .absolute()
        .invisible()
        .pointer_events(PointerEvents::None)
        .accessibility_elements_hidden(true)
        .style_with(move |s| match across.get() {
            Some(across) => s.w(px(across - 2.0 * SIDE)),
            None => s.hidden(),
        })
        .child(dynamic(move || {
            let report = report.clone();
            hint.with(|hint| {
                hint.as_ref().map(|hint| {
                    hint_row(hint).on_layout(move |frame: &Bounds<Points>| {
                        // Hidden with the dock, it has no height, and the last one stands.
                        if frame.size.height > px(0.0) {
                            report(over_a_line(frame.size.height));
                        }
                    })
                })
            })
        }))
}

/// How much taller `tall` is than one line on a card grown with the text, in whole points.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "clamped to a u16"
)]
fn over_a_line(tall: Points) -> u16 {
    let grown = TextSize::new(untracked(font_scale)).factor();
    let over = tall.0 - length(Size::LeadingBody, 20.0) * grown;
    over.ceil().clamp(0.0, f32::from(u16::MAX)) as u16
}

/// The hint, and the glance row after it in flow, so a wrapped hint pushes it down.
fn hint_line(hint: &Hint, copy: Memo<PeekCopy>, grown: Memo<f32>) -> View {
    let word = text(move || copy.with(|c| c.second.clone()))
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground);
    let glance = view()
        .mt(move || px(under_first() * grown.get()))
        .h(move || px(action_box(grown.get())[2]))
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
        .top(px(CARD_TOP))
        .left(px(SIDE))
        .right(px(SIDE))
        .child(hint_row(hint))
        .child(glance)
}

/// The gap between the card's two lines at 100% text.
fn under_first() -> f32 {
    ACTION_TOP - CARD_TOP - length(Size::LeadingBody, 20.0)
}

fn first_line(copy: Memo<PeekCopy>, grown: Memo<f32>) -> AnyElement {
    let hint = computed(move || copy.with(|c| c.hint.clone()));
    let reply = computed(move || copy.with(|c| c.reply.is_some()));
    let alone = computed(move || copy.with(PeekCopy::failed_alone));
    let notice = computed(move || copy.with(|c| c.notice));
    // The state of a reply being spoken, where its words leave the state no room under them.
    let state = computed(move || {
        let cramped = !written::room(1, grown.get()).1;
        copy.with(|c| c.state_alone().filter(|_| cramped))
    });
    let cramped = computed(move || state.with(Option::is_some));
    let sized = |line: nsh_core::element::Text| {
        if font_scale() > 1.0 {
            // Down to its size at 100%, where a narrow desktop stops the card growing.
            line.shrink_to_fit(to_usual)
        } else {
            line
        }
    };
    dynamic(move || {
        if cramped.get() {
            let state = computed(move || state.get().unwrap_or_default());
            if notice.get() {
                return noticed(state, grown).into_element();
            }
            return sized(state_line(state)).into_element();
        }
        if reply.get() {
            return written::lines(copy, grown).into_element();
        }
        if notice.get() {
            return noticed(copy, grown).into_element();
        }
        hint.with(|hint| hint.as_ref().map(|hint| hint_line(hint, copy, grown)))
            .map_or_else(
                || {
                    let line = state_line(copy);
                    if alone.get() {
                        whole(line, grown)
                    } else {
                        sized(line)
                    }
                    .into_element()
                },
                IntoElement::into_element,
            )
    })
}

/// A failure with nothing under it, on as many lines as fit the card. At larger text it shrinks to
/// fit them, to a caption's usual size at the least.
fn whole(line: nsh_core::element::Text, grown: Memo<f32>) -> nsh_core::element::Text {
    line.number_of_lines(0)
        .shrink_to_fit(|| {
            let body = length(Size::TextBody, 14.0) * font_scale();
            (length(Size::TextCaption, 12.0) / body).min(1.0)
        })
        .h(move || px(CARD_ROOM * grown.get()))
}

/// The state and the notice under it, which share the card's room. At larger text each shrinks only
/// as far as both need to fit whole, to its size at 100% at the least.
fn noticed(copy: Memo<PeekCopy>, grown: Memo<f32>) -> View {
    let body = || length(Size::LeadingBody, 20.0);
    let captions = || 2.0 * length(Size::LeadingCaption, 16.0);
    let room = move || CARD_ROOM * grown.get() - under_first();
    let words = text(move || copy.with(|c| c.second.clone()))
        .role(AccessibilityRole::Text)
        .number_of_lines(0)
        .shrink_to_fit(to_usual)
        .min_h(px(0.0))
        .flex_shrink(1.0)
        .text_center()
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground);
    let state = state_line(copy)
        .relative()
        .top(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .shrink_to_fit(to_usual)
        .flex_shrink(1.0)
        // Its part of the room when the notice needs two lines.
        .min_h(move || {
            let share = room() * body() / (body() + captions());
            px((body() * font_scale()).min(share))
        });
    view()
        .absolute()
        .top(px(CARD_TOP))
        .left(px(12.0))
        .right(px(12.0))
        .h(move || px(CARD_ROOM * grown.get()))
        .flex_col()
        .gap(|| px(under_first()))
        .child(state)
        .child(
            view()
                .flex_col()
                .justify_center()
                .flex_shrink(1.0)
                // Two lines' room while there is any to spare, so one line sits in the middle.
                .min_h(move || px((room() - body() * font_scale()).clamp(0.0, captions())))
                .child(words),
        )
}

/// How far words may shrink before their size at 100% text.
fn to_usual() -> f32 {
    (1.0 / font_scale()).min(1.0)
}

/// The state, on one line.
fn state_line(copy: Memo<PeekCopy>) -> nsh_core::element::Text {
    let detail = text(move || copy.with(|c| c.first_parts().1.to_owned()))
        .font_weight(FontWeight::NORMAL)
        .text_color(|| theme().muted_foreground);
    text(move || copy.with(|c| c.first_parts().0.to_owned()))
        .absolute()
        .top(px(CARD_TOP))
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
fn glance_row(
    copy: Memo<PeekCopy>,
    card: Memo<Option<[f32; 3]>>,
    action: Memo<Option<Action>>,
    [retry_hint, escape_hint]: [SharedString; 2],
    grown: Memo<f32>,
) -> View {
    let second = text(move || copy.with(|c| c.second.clone()))
        .role(AccessibilityRole::Text)
        .optional_label(move || action.get().map(|_| copy.with(|c| c.second.clone().into())))
        .optional_hint(move || {
            action.get().map(|action| match action {
                Action::Retry(_) => retry_hint.clone(),
                Action::Escape(..) => escape_hint.clone(),
            })
        })
        .text_center()
        .flex_shrink(1.0)
        .text_size(|| px(theme().number(Size::TextCaption.token()).unwrap_or(12.0)))
        .line_height(|| px(theme().number(Size::LeadingCaption.token()).unwrap_or(16.0)))
        .style_with(move |s| {
            if copy.with(|c| c.action.is_some()) {
                s.truncate().text_color(theme().primary).underline()
            } else {
                s.truncate().text_color(theme().muted_foreground)
            }
        });
    view()
        .absolute()
        .top(move || px(action_box(grown.get())[1]))
        .h(move || px(action_box(grown.get())[2]))
        .flex_row()
        .items_center()
        .justify_center()
        .style_with(move |s| {
            if copy.with(|c| c.action.is_some()) {
                let width = card.get().map_or(0.0, |[_, _, width]| width);
                let [button, ..] = action_box(grown.get());
                s.left(px((width - button) * 0.5)).w(px(button))
            } else {
                s.left(px(12.0)).right(px(12.0))
            }
        })
        .children([
            voice(copy, second).justify_center().into_element(),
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
    let grown = computed(move || reveal.text());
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
                    && (top..top + down).contains(&(y + CARD_TOP + 10.0 * grown.get()))
            });
            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full()
                .opacity(move || f32::from(shown.get()))
                .accessibility_elements_hidden(move || !shown.get())
                .child(first_line(copy, grown))
        },
    );
    let action = computed(move || {
        let action = copy.with(|c| (!c.second.is_empty()).then_some(c.action).flatten())?;
        let [_, _, width, height, _] = reveal.bounds.get()?;
        let [button, top, tall] = action_box(grown.get());
        (reveal.open() && reveal.words() >= 1.0 && width >= button && height >= top + tall)
            .then_some(action)
    });
    let row = when(
        move || {
            copy.with(|c| c.glance() && !c.notice && (c.action.is_none() || action.get().is_some()))
        },
        move || {
            effect(move || {
                if let Some(action) = action.get() {
                    let visible = Arc::new(action);
                    let offer = Arc::downgrade(&visible);
                    cleanup(move || drop(visible));
                    drop(run_on_main_thread(move || publish(offer)));
                }
            });
            glance_row(copy, card, action, hints.clone(), grown)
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
            let [_, button, tall] = action_box(grown.get());
            s.left(px(x - left))
                .top(px(y - top))
                .w(px(width))
                .h(px(button + tall))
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
    use kumochi_shell_core::presence::geometry::Position;
    use kumochi_shell_core::presence::geometry::peek::{DockArea, Visibility};
    use kumochi_shell_core::presence::kumo::Mood;
    use kumochi_shell_core::voice::reply::Written;
    use nsh_core::element::{Component, JsEvent, NoEvent, Root, Scope, signal};
    use nsh_core::{ApproxTextEngine, AttributedText, Core, MountItem, Points, Size, TextEngine};

    use super::*;
    use crate::platform::shell::DockGeometry;

    thread_local! {
        static COPY: std::cell::Cell<Option<PeekCopy>> = const { std::cell::Cell::new(None) };
    }

    fn placed() -> DockGeometry {
        sized_for(1.0)
    }

    /// The open peek on a dock sized for `text`.
    fn sized_for(text: f32) -> DockGeometry {
        let area = DockArea {
            text: TextSize::new(text),
            ..[0, 0, 1600, 900].into()
        };
        DockGeometry::new(Position::TopCenter, area, 1.0, Some(Visibility::Open))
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

    /// How far the lines of a text that shrinks to fit may pass its box: a pixel of the display
    /// these cases mount on, which the library allows for the rounding of the box.
    const PIXEL: f32 = 1.0;

    fn mounted(copy: PeekCopy, scale: f32) -> Core<ApproxTextEngine> {
        COPY.set(Some(copy));
        let window = Size::new(Points(584.0), Points(656.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.set_font_scale(scale);
        core.set_environment(nsh_core::element::Environment {
            window,
            font_scale: scale,
            ..Default::default()
        });
        core.mount_root(&Root::new::<Peek>(|| ()));
        core
    }

    thread_local! {
        static HINT: std::cell::Cell<Option<Hint>> = const { std::cell::Cell::new(None) };
    }

    /// The dock's peek at rest, placed again as its hint asks.
    struct Resting;

    impl Component for Resting {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            // The dock is placed after its view mounts.
            let geometry = signal(None);
            let placed = sized_for(untracked(font_scale));
            nsh_core::element::spawn(async move { geometry.set(Some(placed)) });
            let copy = signal(PeekCopy {
                hint: HINT.take(),
                second: "Voice on".into(),
                dot: true,
                model: "Example model".into(),
                ..PeekCopy::default()
            });
            let card = computed(move || {
                geometry.get().map(|g| {
                    let [left, top, width, ..] = g.local_shape(g.shapes.card());
                    [left, top, width]
                })
            });
            view()
                .size_full()
                .child(measured_hint(
                    geometry,
                    move || copy.with(|c| c.hint.clone()),
                    move |taller| {
                        let area = DockArea {
                            taller,
                            ..placed.area
                        };
                        let open = Some(Visibility::Open);
                        geometry.set(DockGeometry::new(Position::TopCenter, area, 1.0, open));
                    },
                ))
                .child(lines(
                    card,
                    computed(move || copy.get()),
                    Reveal::new(geometry, None),
                    |_| {},
                ))
        }
    }

    /// All that is mounted once the hint's height is told and the card placed again.
    fn settled(core: &mut Core<ApproxTextEngine>) -> Vec<MountItem> {
        let mut items = core.commit().expect("the peek mounted").items;
        loop {
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                if let JsEvent::Event(id, kind, payload) = event {
                    core.component_event(id, kind, &payload);
                }
            }
            core.run_component_tasks();
            let Some(more) = core.commit() else { break };
            items.extend(more.items);
        }
        items
    }

    thread_local! {
        static TOLD: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
    }

    /// A dock that hides as soon as its hint's height is told.
    struct Hiding;

    impl Component for Hiding {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let geometry = signal(None);
            nsh_core::element::spawn(async move { geometry.set(Some(placed())) });
            measured_hint(
                geometry,
                || Some(wrapping()),
                move |taller| {
                    TOLD.with_borrow_mut(|told| told.push(taller));
                    geometry.set(None);
                },
            )
        }
    }

    fn wrapping() -> Hint {
        Hint {
            before: "Hold".into(),
            keys: ["Control", "Command"].map(Into::into).into(),
            join: "+".into(),
            after: "to speak, double tap to write".into(),
        }
    }

    /// Mutation: tell a hidden hint's height.
    #[test]
    fn a_hidden_dock_keeps_the_height_its_hint_needs() {
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Hiding>(|| ()));
        settled(&mut core);
        assert_eq!(TOLD.take(), [24]);
    }

    /// The peek's height, and how far under its last words the card ends.
    fn resting(keys: [&str; 2], after: &str, scale: f32) -> [f32; 2] {
        HINT.set(Some(Hint {
            before: "Hold".into(),
            keys: keys.map(Into::into).into(),
            join: "+".into(),
            after: after.into(),
        }));
        let window = Size::new(Points(584.0), Points(656.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.set_font_scale(scale);
        core.set_environment(nsh_core::element::Environment {
            window,
            font_scale: scale,
            ..Default::default()
        });
        core.mount_root(&Root::new::<Resting>(|| ()));
        let items = settled(&mut core);
        let model = items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == "Example model" => Some(*id),
                _ => None,
            })
            .expect("the model's name");
        let card = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref() == Some(DEFAULT_ASSISTANT_NAME) =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .expect("the card");
        let [card, model] = [card, model].map(|id| {
            let at = core.measure(id).expect("laid out");
            [at.page.y.0, at.frame.size.height.0]
        });
        [card[1], card[0] + card[1] - model[0] - model[1]]
    }

    /// The card is as tall as a wrapped hint needs, so the voice word and the model's name under it
    /// are whole, and as tall as ever where the hint fits one line.
    /// Mutations: place the card without the hint's lines; make every card taller.
    #[test]
    fn a_wrapped_hint_never_cuts_the_words_under_it() {
        let [usual, foot] = resting(["Ctrl", "Alt"], "to speak", 1.0);
        assert_eq!(usual, 92.0);
        for scale in [1.0, 1.25, 1.5, 2.0, 2.25] {
            let [tall, under] = resting(
                ["Control", "Command"],
                "to speak, double tap to write",
                scale,
            );
            assert!(tall > usual, "the hint wraps at {scale}×");
            assert!(under >= 4.0, "{under} under the words at {scale}×");
            if scale <= 1.0 {
                assert_eq!(under, foot, "as much room as under one line");
            }
        }
    }

    /// Every sentence a refused hold can end on.
    const REFUSED: [Text; 22] = [
        Text::TurnBusy,
        Text::HoldUnavailable,
        Text::HoldMicrophoneUnavailable,
        Text::HoldUnconfirmed,
        Text::HoldFailed,
        Text::HoldNoConnection,
        Text::HoldLocalNotAnswering,
        Text::HoldLocalUnavailable,
        Text::HoldEmpty,
        Text::HoldLost,
        Text::HoldLostRestored,
        Text::HoldLostPictured,
        Text::HoldLostRestoredPictured,
        Text::VoiceInputUnsupported,
        Text::VoiceStatusUnknown,
        Text::VoiceNotInstalled,
        Text::VoiceUnloaded,
        Text::VoiceVerifying,
        Text::VoiceDownloading,
        Text::VoiceRestartRequired,
        Text::VoiceInstalledFailed,
        Text::VoiceNotInstalledFailed,
    ];

    /// A refused hold's whole sentence is on the card at any text size: over as many lines as it
    /// needs, and smaller only when those don't fit, never under a caption's usual size.
    /// Mutations: keep it to one line; give it no room of its own; never shrink it.
    #[test]
    fn a_refused_hold_s_whole_sentence_is_on_the_card() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25] {
            for sentence in REFUSED {
                let words = catalog().get(sentence);
                let mut core = mounted(PeekCopy::refused_for_tests(sentence), scale);
                let items = core.commit().expect("the peek mounted").items;
                let (id, text, content) = items
                    .into_iter()
                    .find_map(|item| match item {
                        MountItem::Text {
                            id, text, content, ..
                        } if text.text == words => Some((id, text, content)),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{words:?} is on the peek"));
                let engine = ApproxTextEngine;
                let whole = AttributedText {
                    max_lines: 0,
                    ..(*text).clone()
                };
                let needs = engine.measure(&engine.prepare(&whole), Some(content.size.width));
                let shown = match text.max_lines {
                    0 => needs.height,
                    _ => {
                        engine
                            .measure(&engine.prepare(&text), Some(content.size.width))
                            .height
                    }
                };
                assert_eq!(needs.height, shown, "{words:?} is cut at {scale}");
                let frame = core.measure(id).expect("laid out").frame;
                let bottom = frame.origin.y + content.origin.y + needs.height;
                assert!(
                    bottom.0 <= 88.0 + PIXEL,
                    "{words:?} ends at {bottom:?} at {scale}"
                );
                let size = text.spans[0].style.font_size.0;
                assert!(size >= 12.0, "{words:?} is {size} at {scale}");
            }
        }
    }

    #[test]
    fn a_refused_hold_s_whole_sentence_is_on_the_card_in_spanish() {
        crate::words::in_spanish(a_refused_hold_s_whole_sentence_is_on_the_card);
    }

    /// Large text on a card that can't grow has no room for a spoken reply's words and the way to
    /// stop it, so the way to stop it has the card alone, whole and found by a screen reader.
    /// Mutations: show the words there; drop the line under them; do the same with room for both.
    #[test]
    fn a_cramped_card_says_how_to_stop_a_spoken_reply_in_place_of_its_words() {
        let speaking = catalog().get(Text::PeekSpeakingEscape);
        for (scale, words) in [(1.0, true), (1.5, false), (2.25, false)] {
            let copy = PeekCopy {
                first: "It rains until six.".into(),
                reply: Some(Written::default()),
                state: Some(speaking.clone()),
                second: speaking.clone(),
                speaking: true,
                ..PeekCopy::default()
            };
            let mut core = mounted(copy, scale);
            let items = settled(&mut core);
            let shown = |wanted: &str| {
                items
                    .iter()
                    .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == wanted))
            };
            let both = [shown("It rains until six."), shown(&speaking)];
            assert_eq!(both, [words, true], "{scale}");
            let line = items.iter().find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == speaking => Some(*id),
                _ => None,
            });
            let found = items.iter().any(|item| {
                matches!(item, MountItem::ViewProps { id, props }
                    if Some(*id) == line && props.accessibility.accessible == Some(true))
            });
            assert_eq!(found, !words, "the state's own line at {scale}");
        }
    }

    /// Every notice the peek can show over two lines.
    pub(crate) const NOTICES: [Text; 13] = [
        Text::SettingsNotSaved,
        Text::ScreenNotIncludedModel,
        Text::ScreenNotIncludedNotReady,
        Text::ScreenNotIncludedNothingThere,
        Text::ScreenNotIncludedCantShare,
        Text::ScreenNotIncludedPictureTooLarge,
        Text::ScreenNotIncludedMirrored,
        Text::ScreenNotIncludedNotPermitted,
        Text::ScreenNotIncludedTurnedOff,
        Text::ShowScreenChanged,
        Text::DrawingReplacementFailed,
        Text::DrawingNotReturned,
        Text::SavedDrawingRejected,
    ];

    /// A notice and the state over it are both whole on the card at any text size, one under the
    /// other. They keep the size asked for while both fit, and are never under their size at 100%.
    /// Mutations: never shrink the state, or the notice, or the notice's room; let the notice take
    /// the state's part; keep two lines' room for one line.
    #[test]
    fn a_notice_and_its_state_are_whole_on_the_card() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25] {
            for (mood, notice) in [Mood::Listening, Mood::NeedsYou]
                .into_iter()
                .flat_map(|mood| NOTICES.map(|notice| (mood, notice)))
            {
                let copy = PeekCopy::notice_for_tests(mood, notice);
                let (state, words) = (copy.first.clone(), copy.second.clone());
                let mut core = mounted(copy, scale);
                let items = core.commit().expect("the peek mounted").items;
                let engine = ApproxTextEngine;
                // Its top on the card, its whole height, its box's, its font size, and its whole
                // height at the size asked for.
                let shown = |wanted: &str, usual: f32| {
                    let (id, text, content) = items
                        .iter()
                        .find_map(|item| match item {
                            MountItem::Text {
                                id, text, content, ..
                            } if text.text == wanted => Some((*id, text, *content)),
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("{wanted:?} is on the peek"));
                    let mut whole = AttributedText {
                        max_lines: 0,
                        no_wrap: false,
                        ..(**text).clone()
                    };
                    let tall = |text: &AttributedText| {
                        let prepared = engine.prepare(text);
                        engine.measure(&prepared, Some(content.size.width)).height.0
                    };
                    let (height, size) = (tall(&whole), whole.spans[0].style.font_size.0);
                    let grown = usual * scale / size;
                    for span in &mut whole.spans {
                        span.style.font_size *= grown;
                        span.style.line_height *= grown;
                    }
                    if let Some(strut) = &mut whole.paragraph_strut {
                        strut.font_size *= grown;
                        strut.line_height *= grown;
                    }
                    let top = core.measure(id).expect("laid out").page.y + content.origin.y;
                    let top = top.0 - placed().local_shape(placed().shapes.card())[1];
                    (top, height, content.size.height.0, size, tall(&whole))
                };
                let (top, height, room, size, asked) = shown(&state, 14.0);
                let (under, tall, space, small, wanted) = shown(&words, 12.0);
                let case = format!(
                    "{words:?} at {scale}: {:?}",
                    [
                        [top, height, room, size, asked],
                        [under, tall, space, small, wanted]
                    ]
                );
                assert!(size >= 14.0 && small >= 12.0, "too small: {case}");
                assert!(
                    height <= room + PIXEL && tall <= space + PIXEL,
                    "cut: {case}"
                );
                assert!(
                    top >= 26.5 && top + height <= under + 0.5,
                    "overlap: {case}"
                );
                assert!(under + tall <= 88.0 + PIXEL, "off the card: {case}");
                if asked + 3.0 + wanted <= 61.0 {
                    let full = [14.0 * scale, 12.0 * scale];
                    assert_eq!([size, small], full, "shrunk with room: {case}");
                }
            }
        }
    }

    #[test]
    fn a_notice_and_its_state_are_whole_on_the_card_in_spanish() {
        crate::words::in_spanish(a_notice_and_its_state_are_whole_on_the_card);
    }

    /// The words on the card, from the top, of a peek whose room doesn't grow with its text.
    pub(crate) fn texts(copy: PeekCopy, scale: f32) -> Vec<String> {
        let mut core = mounted(copy, scale);
        let mut texts = settled(&mut core)
            .into_iter()
            .filter_map(|item| match item {
                MountItem::Text { id, text, .. } if !text.text.is_empty() => {
                    Some((core.measure(id)?.page.y.0, text.text.clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        texts.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        texts.into_iter().map(|(_, text)| text).collect()
    }

    pub(crate) fn mounted_glance(copy: PeekCopy, expected: &str) -> nsh_core::Bounds<Points> {
        let mut core = mounted(copy, 1.0);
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
