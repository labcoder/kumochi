//! A mounted conversation row.

use std::rc::Rc;

use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::threads::chat::{Answer, Delivery, Notice, Row, RowKey};
use nsh_base::theme;
use nsh_core::element::{
    AccessibilityRole, Accessible, IntoElement, IntoReactive, Memo, ParentElement, SharedString,
    Styled, View, computed, px, relative, text, view, when,
};

use crate::platform::settings_view::{Kind, action, length};
use crate::ui::theme::{Size, Tone};

pub(super) fn row(
    strings: Rc<Strings>,
    assistant: &str,
    key: RowKey,
    row: Row,
    body: impl Fn() -> (SharedString, bool) + 'static,
    retry: impl Fn() + 'static,
) -> impl IntoElement {
    match (key, row) {
        (_, Row::Mine(_) | Row::Kumo(_)) => message(strings, assistant, row, body),

        (RowKey::Day(_), _) => centered(caption(move || body().0)),
        (RowKey::Loading(_), _) => centered(caption(strings.get(Text::ChatLoading))),
        (RowKey::Notice(Notice::ReadFailed(_), _), _) => {
            centered(caption(strings.get(Text::ChatPageFailed))).child(action(
                strings.get(Text::ChatTryAgain),
                Kind::Plain,
                || false,
                retry,
            ))
        }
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
            let body = computed(body);
            centered(caption(move || {
                body.with(|(line, _)| {
                    if line.is_empty() {
                        fallback.clone()
                    } else {
                        line.clone()
                    }
                })
            }))
            .child(cut_caption(body, strings))
        }
        (RowKey::Greeting, _) => centered(caption(
            strings.with_names(Text::OnboardingGreeting, assistant),
        )),
        (RowKey::Answer(_) | RowKey::Event(_), _) => {
            unreachable!("message keys are paired with message rows")
        }
    }
}

fn message(
    strings: Rc<Strings>,
    assistant: &str,
    row: Row,
    body: impl Fn() -> (SharedString, bool) + 'static,
) -> View {
    let mine = matches!(row, Row::Mine(_));
    let speaker = if mine {
        strings.get(Text::ThreadUser)
    } else {
        strings.assistant(assistant)
    };
    let status = match row {
        Row::Mine(mine) if matches!(mine.delivery, Delivery::Failed(_)) => Some(Text::KumoFailed),
        Row::Kumo(Answer::Stopped) => Some(Text::ChatStopped),
        Row::Kumo(Answer::BrokeOff) => Some(Text::ChatBrokeOff),
        _ => None,
    }
    .map(|key| strings.with_names(key, assistant));
    let body = computed(body);
    let label = Rc::clone(&strings);
    let words = text(move || body.with(|(words, _)| words.clone()))
        .select_text()
        .accessible(true)
        .role(AccessibilityRole::Text)
        .label(move || body.with(|(words, _)| label.chat_message(&speaker, words)))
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
    let mut bubble = view();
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
    .child(cut_caption(body, strings));
    if let Some(status) = status {
        content = content.child(caption(status));
    }
    view().child(content)
}

fn cut_caption(body: Memo<(SharedString, bool)>, strings: Rc<Strings>) -> impl IntoElement {
    let cut = computed(move || body.with(|(_, cut)| *cut));
    when(
        move || cut.get(),
        move || caption(strings.get(Text::ThreadCut)),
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
