//! A mounted conversation row. Only the text and the message cursor change in place.

use kumochi_protocol::message::{DeliveryProof, RunId, ThreadId};
use kumochi_shell_core::runs::Shown;
use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::threads::HistoryEdge;
use kumochi_shell_core::threads::chat::{Answer, Delivery, Notice, Row, RowKey};
use nsh_base::theme;
use nsh_core::LiveRegion;
use nsh_core::element::{
    AccessibilityRole, AccessibilityState, Accessible, AnyElement, Element, ElementRef,
    Interactive, IntoElement, IntoReactive, Memo, ParentElement, SharedString, Styled, TextUpdate,
    View, append_text, cleanup, computed, effect, element_ref, px, relative, signal, text, view,
    when,
};

use super::answer;
use super::{Conversation, Input, List};
use crate::platform::settings_view::{Kind, action, length};
use crate::ui::theme::{Size, Tone};
use std::rc::Rc;

pub(super) fn row(list: List, assistant: &str, key: RowKey, row: Row) -> impl IntoElement {
    let c = list.conversation;
    let strings = c.strings.get();
    let visit = list.visit.get();
    match (key, row) {
        (_, Row::Mine(_) | Row::Kumo(_)) => message(list, assistant, key, row),
        (_, Row::Work(work)) => super::work::row(list, key, work),
        (RowKey::Day(_), _) => view()
            .flex_row()
            .items_center()
            .gap(|| px(length(Size::GapGroupHeader, 8.0)))
            .child(rule())
            .child(caption(move || c.body(key).0))
            .child(rule()),
        (RowKey::Loading(edge), _) => centered(caption(strings.get(match edge {
            HistoryEdge::Inside => Text::ChatLoading,
            HistoryEdge::Older => Text::ChatLoadingOlder,
            HistoryEdge::Newer => Text::ChatLoadingNewer,
        }))),
        (RowKey::Notice(Notice::ReadFailed(edge), _), _) => centered(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(caption(strings.get(match edge {
                    HistoryEdge::Inside => Text::ChatPageFailed,
                    HistoryEdge::Older => Text::ChatOlderFailed,
                    HistoryEdge::Newer => Text::ChatNewerFailed,
                }))),
        )
        .gap(|| px(length(Size::GapCard, 6.0)))
        .child(action(
            strings.get(Text::ChatTryAgain),
            Kind::Plain,
            move || !list.active.get(),
            move || {
                if list.accepts(visit) {
                    list.send(Input::Retry);
                }
            },
        )),
        (RowKey::Notice(Notice::Unavailable, _), _) => {
            centered(caption(strings.get(Text::ChatUnavailable)))
        }
        (RowKey::Notice(Notice::TaskDeleted, _), _) => {
            centered(caption(strings.get(Text::ThreadDeleted)))
        }
        (RowKey::Notice(kind, _), _) => {
            let fallback = SharedString::from(strings.get(match kind {
                Notice::Issue => Text::ChatIssue,
                Notice::Screen => Text::ChatScreen,
                _ => unreachable!("status notices have their own rows"),
            }));
            let body = words(c, key);
            centered(caption(move || {
                body.with(|(line, _)| {
                    if line.is_empty() {
                        fallback.clone()
                    } else {
                        line.clone()
                    }
                })
            }))
            .child(cut_caption(move || body.with(|(_, cut)| *cut), c))
        }
        (RowKey::Greeting, _) => centered(caption(
            strings.with_names(Text::OnboardingGreeting, assistant),
        )),
        (RowKey::Answer(_) | RowKey::AnswerAfter(..) | RowKey::Event(_), _) => {
            unreachable!("message keys are paired with message rows")
        }
        (RowKey::Work(..), _) => unreachable!("work keys are paired with work rows"),
    }
}

fn message(list: List, assistant: &str, key: RowKey, row: Row) -> View {
    let c = list.conversation;
    let strings = c.strings.get();
    let mine = matches!(row, Row::Mine(_));
    let speaker = if mine {
        strings.get(Text::ThreadUser)
    } else {
        strings.assistant(assistant)
    };
    let status = match row {
        Row::Mine(mine) => delivery(mine.delivery),
        Row::Kumo(Answer::Stopped) => Some(Text::ChatStopped),
        Row::Kumo(Answer::BrokeOff) => Some(Text::ChatBrokeOff),
        _ => None,
    }
    .map(|key| strings.with_names(key, assistant));
    let writing = match (key, row, c.life.get()) {
        (
            RowKey::Answer(run) | RowKey::AnswerAfter(run, _),
            Row::Kumo(Answer::Writing),
            Some(life),
        ) => Some(LiveText {
            c,
            life,
            run,
            part: part(key),
        }),
        _ => None,
    };
    let body = writing.is_none().then(|| words(c, key));
    let current = computed(move || list.cursor.get() == Some(key));
    let target = element_ref();
    effect(move || {
        if current.get() {
            list.active_message.set(Some((key, target)));
        }
    });
    cleanup(move || {
        if list.active_message.try_get() == Some(Some((key, target))) {
            list.active_message.set(None);
        }
    });
    let words = message_text(writing, body, &strings, speaker, current, target, row);
    let mut bubble = view().style_with(move |style| {
        if current.get() {
            style
                .ring(px(2.0))
                .ring_color(|| theme().ring)
                .ring_offset(px(2.0))
        } else {
            style
        }
    });
    if mine {
        bubble = bubble
            .px(px(14.0))
            .py(px(8.0))
            .rounded(|| px(length(Size::RadiusBox, 16.0)))
            .rounded_br(|| px(length(Size::RadiusBubbleTail, 4.0)))
            .bg(|| {
                let t = theme();
                t.color(Tone::Bubble.token()).unwrap_or(t.secondary)
            });
    }
    // A settled answer spans the chat so its code and tables can; its prose keeps the reading width.
    let settled_answer = !mine && writing.is_none();
    let mut content = if settled_answer {
        view().w_full()
    } else if mine {
        view()
            .self_end()
            .items_end()
            .max_w(relative(answer::READING_WIDTH))
    } else {
        view().self_start().max_w(relative(answer::READING_WIDTH))
    }
    .gap(|| px(length(Size::GapCard, 6.0)))
    .child(bubble.child(words))
    .child(cut_caption(
        move || {
            writing.map_or_else(
                || body.is_some_and(|body| body.with(|(_, cut)| *cut)),
                |live| {
                    live.c.live.get();
                    live.read(|shown| shown.is_some_and(|s| s.part(live.part).1))
                },
            )
        },
        c,
    ));
    if writing.is_some() {
        content = content.w(relative(answer::READING_WIDTH));
    }
    if let Some(status) = status {
        content = content.child(caption(status));
    }
    view().child(content)
}

/// The message's own text: the live answer while it writes as plain appended text, a settled answer
/// as rich text, and the person's own words as they typed them.
fn message_text(
    writing: Option<LiveText>,
    body: Option<Memo<(SharedString, bool)>>,
    strings: &Rc<Strings>,
    speaker: String,
    current: Memo<bool>,
    target: ElementRef,
    row: Row,
) -> AnyElement {
    let mine = matches!(row, Row::Mine(_));
    let rich = body
        .filter(|_| !mine && writing.is_none())
        .map(|body| computed(move || body.with(|(s, _)| answer::read(s))));
    let focus = signal(0_u64);
    let name = {
        let strings = Rc::clone(strings);
        move || {
            if let Some(live) = writing {
                live.c.life.get();
                live.c.spoken.get();
                focus.get();
                current.get();
                live.read(|shown| {
                    shown.map_or_else(String::new, |s| {
                        strings.chat_message(&speaker, s.part(live.part).0)
                    })
                })
            } else if let Some(document) = rich {
                document.with(|d| strings.chat_message(&speaker, &d.plain_text()))
            } else {
                body.map_or_else(String::new, |body| {
                    body.with(|(s, _)| strings.chat_message(&speaker, s))
                })
            }
        }
    };
    let state = move || AccessibilityState {
        selected: current.get(),
        ..Default::default()
    };
    if let Some(document) = rich {
        // Labelled but not one element, so its pictures and Copy code stay their own elements.
        return view()
            .element_ref(&target)
            .label(name)
            .accessibility_state(state)
            .child(answer::rich(document, strings))
            .into_element();
    }
    let mut words = writing
        .map_or_else(
            || text(move || body.map_or_default(|body| body.with(|(s, _)| s.clone()))),
            |live| {
                append_text(move |prior| {
                    live.c.live.get();
                    live.read(|shown| {
                        stream_update(prior, shown.map_or("", |s| s.part(live.part).0))
                    })
                })
            },
        )
        .element_ref(&target)
        .select_text()
        .accessible(true)
        .role(AccessibilityRole::Text)
        .label(name)
        .accessibility_state(state)
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .text_color(move || {
            let t = theme();
            if mine {
                t.color(Tone::BubbleForeground.token())
                    .unwrap_or(t.foreground)
            } else {
                t.foreground
            }
        });
    if row == Row::Kumo(Answer::Writing) {
        if let Some(LiveText {
            life: (epoch, thread),
            run,
            ..
        }) = writing
        {
            words = words.native_id(&format!("nsh:append:{epoch}:{}:{}", thread.0, run.0));
            words = words.on_focus(move |(): &()| focus.update(|n| *n = n.wrapping_add(1)));
        }
        words = words.child(
            view()
                .accessibility_elements_hidden(true)
                .w(px(2.0))
                .h(|| px(length(Size::TextBody, 14.0)))
                .bg(|| theme().primary),
        );
    }
    words.into_element()
}

fn delivery(fact: Delivery) -> Option<Text> {
    match fact {
        Delivery::Sent => None,
        Delivery::Failed(Some(DeliveryProof::NotSent)) => Some(Text::ChatNotSent),
        Delivery::Failed(Some(DeliveryProof::NotAccepted)) => Some(Text::ChatNotDelivered),
        Delivery::Failed(Some(DeliveryProof::PartialAnswer)) => Some(Text::ChatBrokeOff),
        Delivery::Failed(None) => Some(Text::ChatUnknownDelivery),
    }
}

fn words(c: Conversation, key: RowKey) -> Memo<(SharedString, bool)> {
    computed(move || c.body(key))
}

fn cut_caption(cut: impl Fn() -> bool + 'static, c: Conversation) -> impl IntoElement {
    let cut = computed(cut);
    when(
        move || cut.get(),
        move || caption(c.strings.with(|s| s.get(Text::ThreadCut))),
    )
}

#[derive(Clone, Copy)]
struct LiveText {
    c: Conversation,
    life: (u64, ThreadId),
    run: RunId,
    part: usize,
}

/// Which of the live answer's text parts a key shows: the first, or the one after work row `n`.
pub(super) fn part(key: RowKey) -> usize {
    match key {
        RowKey::AnswerAfter(_, n) => usize::try_from(n).map_or(usize::MAX, |n| n + 1),
        _ => 0,
    }
}

impl LiveText {
    fn read<T>(self, read: impl FnOnce(Option<&Shown>) -> T) -> T {
        self.c
            .chat
            .with(|chat| chat.answer_text(self.life, self.run, read))
    }
}

fn stream_update(prior: Option<usize>, current: &str) -> TextUpdate {
    // Runs::for_chat_history publishes a prefix that can only grow for a
    // single run in one reading lifetime. Retirement returns empty instead.
    match prior.and_then(|start| current.get(start..)) {
        Some("") => TextUpdate::Unchanged,
        Some(suffix) => TextUpdate::Append(suffix.into()),
        None => TextUpdate::Replace(current.into()),
    }
}

#[cfg(test)]
mod append_tests {
    use super::{TextUpdate, stream_update};

    #[test]
    fn a_stream_update_copies_only_the_unseen_suffix_or_explicitly_replaces() {
        assert!(matches!(stream_update(None, "é"), TextUpdate::Replace(s) if s == "é"));
        assert!(matches!(stream_update(Some(2), "é🦀"), TextUpdate::Append(s) if s == "🦀"));
        assert!(matches!(
            stream_update(Some(6), "é🦀"),
            TextUpdate::Unchanged
        ));
        assert!(matches!(stream_update(Some(6), ""), TextUpdate::Replace(s) if s.is_empty()));
        assert!(matches!(stream_update(Some(1), "é"), TextUpdate::Replace(s) if s == "é"));
    }
}

pub(super) fn caption(line: impl IntoReactive<SharedString>) -> impl IntoElement {
    text(line)
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground)
}

fn centered(child: impl IntoElement) -> View {
    view().items_center().child(child)
}

fn rule() -> View {
    view().flex_1().h(px(1.0)).bg(|| theme().border)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumochi_shell_core::strings::Strings;

    #[test]
    fn failed_message_captions_claim_only_the_recorded_delivery() {
        let strings = Strings::english();
        for (receipt, expected) in [
            (Delivery::Sent, None),
            (
                Delivery::Failed(Some(DeliveryProof::NotSent)),
                Some("Not sent"),
            ),
            (
                Delivery::Failed(Some(DeliveryProof::NotAccepted)),
                Some("Not delivered"),
            ),
            (
                Delivery::Failed(Some(DeliveryProof::PartialAnswer)),
                Some("The answer broke off."),
            ),
            (
                Delivery::Failed(None),
                Some("Something went wrong. Mochi may already have started on this."),
            ),
        ] {
            let line = delivery(receipt).map(|key| strings.with_names(key, "Mochi"));
            assert_eq!(line.as_deref(), expected);
        }
    }
}
