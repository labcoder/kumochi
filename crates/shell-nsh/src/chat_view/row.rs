//! A mounted conversation row. Only the text and the message cursor change in place.

use kumochi_protocol::message::DeliveryProof;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::threads::HistoryEdge;
use kumochi_shell_core::threads::chat::{Answer, Delivery, Notice, Row, RowKey};
use nsh_base::theme;
use nsh_core::LiveRegion;
use nsh_core::element::{
    AccessibilityRole, AccessibilityState, Accessible, Element, Interactive, IntoElement,
    IntoReactive, Memo, ParentElement, SharedString, Styled, View, cleanup, computed, effect,
    element_ref, px, relative, text, view, when,
};

use super::{Conversation, Input, List};
use crate::platform::settings_view::{Kind, action, length};
use crate::ui::theme::{Size, Tone};

pub(super) fn row(list: List, assistant: &str, key: RowKey, row: Row) -> impl IntoElement {
    let c = list.conversation;
    let strings = c.strings.get();
    let visit = list.visit.get();
    match (key, row) {
        (_, Row::Mine(_) | Row::Kumo(_)) => message(list, assistant, key, row),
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
                Notice::Drawing => Text::ThreadNoVisual,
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
            .child(cut_caption(body, c))
        }
        (RowKey::Greeting, _) => centered(caption(
            strings.with_names(Text::OnboardingGreeting, assistant),
        )),
        (RowKey::Answer(_) | RowKey::Event(_), _) => {
            unreachable!("message keys are paired with message rows")
        }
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
    let body = words(c, key);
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
    let mut words = text(move || body.with(|(s, _)| s.clone()))
        .element_ref(&target)
        .select_text()
        .accessible(true)
        .role(AccessibilityRole::Text)
        .label(move || body.with(|(s, _)| strings.chat_message(&speaker, s)))
        .accessibility_state(move || AccessibilityState {
            selected: current.get(),
            ..Default::default()
        })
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
        if let RowKey::Answer(run) = key
            && let Some((epoch, thread)) = c.life.get()
        {
            words = words.native_id(&format!("nsh:append:{epoch}:{}:{}", thread.0, run.0));
        }
        words = words.child(
            view()
                .accessibility_elements_hidden(true)
                .w(px(2.0))
                .h(|| px(length(Size::TextBody, 14.0)))
                .bg(|| theme().primary),
        );
    }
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
    let mut content = if mine {
        view().self_end().items_end()
    } else {
        view().self_start()
    }
    .max_w(relative(0.85))
    .gap(|| px(length(Size::GapCard, 6.0)))
    .child(bubble.child(words))
    .child(cut_caption(body, c));
    if let Some(status) = status {
        content = content.child(caption(status));
    }
    view().child(content)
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

fn cut_caption(body: Memo<(SharedString, bool)>, c: Conversation) -> impl IntoElement {
    let cut = computed(move || body.with(|(_, cut)| *cut));
    when(
        move || cut.get(),
        move || caption(c.strings.with(|s| s.get(Text::ThreadCut))),
    )
}

fn caption(line: impl IntoReactive<SharedString>) -> impl IntoElement {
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
