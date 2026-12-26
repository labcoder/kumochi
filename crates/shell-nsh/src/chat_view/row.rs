//! A mounted conversation row. Only the text and the message cursor change in place.

use std::cell::{OnceCell, RefCell};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use kumochi_protocol::message::{
    DeliveryProof, DraftId, ErrorKey, EventId, HeldScreen, HistoryFailureCause, RepeatHow, RunId,
    ShortcutChord, ThreadId,
};
use kumochi_shell_core::clip::ClipPath;
use kumochi_shell_core::runs::Shown;
use kumochi_shell_core::runs::{Asking, RepeatRefusal};
use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::threads::HistoryEdge;
use kumochi_shell_core::threads::chat::{
    Answer, Delivery, Mine, Notice, Reading, Row, RowKey, Tail,
};
use nsh_base::text_view::Document;
use nsh_base::theme;
use nsh_core::element::{
    AccessibilityRole, AccessibilityState, Accessible, AnyElement, ComponentBuilder, Element,
    ElementRef, FluentBuilder, FontWeight, Interactive, IntoElement, IntoReactive, Memo, Painter,
    ParentElement, SharedString, Signal, Styled, TextUpdate, View, canvas, cleanup, computed,
    effect, element_ref, if_focus_unclaimed, px, relative, signal, text, view, when,
};
use nsh_core::geometry::{Bounds, Length, Points, bounds, point, size};
use nsh_core::{LiveRegion, PointerEvents};

use super::answer::{self, Note, Notes};
use super::{Bottom, Conversation, Input, IssueRow, LIST_BOTTOM, List};
use crate::platform::shell::chat::cause_fix;
use crate::platform::shortcut::heard_chord;
use crate::ui::button::{Kind, compact, compact_height, compact_link_with_confirmation};
use crate::ui::control::focus_ring;
use crate::ui::glyph;
use crate::ui::text::{body, tooltip};
use crate::ui::theme::{Size, Tone, length};
use crate::words::with_catalog;
use std::rc::Rc;

#[path = "writing.rs"]
mod writing;

/// The group a message's row makes, so its Copy shows under the pointer anywhere on the row.
const MESSAGE: &str = "message";
/// How long Copy reads what the clipboard did.
pub(crate) const COPIED_FOR: Duration = Duration::from_millis(1400);
/// A failed bubble's fill, as a share of a sent one's; its words keep their full contrast.
const FAILED_FILL: f32 = 0.5;

pub(super) fn row(list: List, assistant: &str, key: RowKey, row: Row) -> impl IntoElement {
    let c = list.conversation;
    let strings = c.strings.get();
    let visit = list.visit.get();
    match (key, row) {
        (_, Row::Mine(_) | Row::Kumo(_)) => message(list, assistant, key, row),
        (_, Row::Work(work)) => super::work::row(list, key, work),
        (RowKey::Notice(Notice::Issue, Some(event)), Row::Issue(draft)) => {
            issue(list, event, draft)
        }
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
        .child(
            compact(strings.get(Text::ChatTryAgain), Kind::Link, move || {
                !list.active.get()
            })
            .on_press(move || {
                if list.accepts(visit) {
                    list.send(Input::Retry);
                }
            }),
        ),
        (RowKey::Notice(Notice::Unavailable, _), _) => {
            centered(caption(strings.get(Text::ChatUnavailable)))
        }
        (RowKey::Notice(Notice::TaskDeleted, _), _) => {
            centered(caption(strings.get(Text::ThreadDeleted)))
        }
        (RowKey::Notice(Notice::TurnsLeftOut, _), _) => {
            centered(caption(strings.get(Text::ChatTurnsLeftOut)))
        }
        (RowKey::Notice(Notice::OlderLeftOut, _), _) => {
            centered(caption(strings.get(Text::ChatOlderLeftOut)))
        }
        (RowKey::Notice(Notice::ModelChanged | Notice::FellBack, _), _) => {
            let body = words(c, key);
            centered(caption(move || body.with(|(line, _)| line.clone())))
        }
        (RowKey::Notice(Notice::TaskStopped, Some(event)), _) => stopped(list, event),
        (RowKey::Notice(kind, _), _) => {
            let fallback = SharedString::from(strings.get(match kind {
                Notice::Screen => Text::ChatScreen,
                _ => unreachable!("status and issue notices have their own rows"),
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
        ))
        .child(greeting_caption()),
        (RowKey::Answer(_) | RowKey::AnswerAfter(..) | RowKey::Event(_), _) => {
            unreachable!("message keys are paired with message rows")
        }
        (RowKey::Work(..), _) => unreachable!("work keys are paired with work rows"),
    }
}

/// The list's bottom inset, under the line for a turn the model on this computer is slow to start.
/// The line's text stays mounted, empty and folded away, since a screen reader is told of a text
/// that changes in a live region, not of a new one. It also stays while older pages push the turn
/// out, so coming back says nothing again. Its room stays until a paused reader is back at the end,
/// since taking it away could move them.
pub(super) fn footer(list: List) -> impl IntoElement {
    let c = list.conversation;
    let Bottom {
        line: room,
        end,
        blank,
        ..
    } = list.bottom.get();
    let slow = computed(move || c.page.with(|p| p.slow));
    let shown = computed(move || c.page.with(|p| p.slow && p.tail == Tail::Newest));
    let paused = computed(move || {
        c.page.with(|p| p.tail) == Tail::Newest && c.reading.get() != Reading::Following
    });
    let line = c.strings.with(|s| s.get(Text::ChatLocalSlow));
    let said = move || SharedString::from(String::from(if slow.get() { &line } else { "" }));
    let fold = centered(caption(said).text_center())
        .accessibility_live_region(|| LiveRegion::Polite)
        .overflow_hidden()
        .h(move || {
            if paused.get() {
                room.get_untracked()
            } else {
                px(0.0)
            }
        })
        .style_when(shown, |style| style.h(Length::Auto).pt(px(8.0)))
        .on_layout(move |bounds: &Bounds<Points>| room.set(bounds.size.height));
    view()
        .child(fold)
        .child(view().h(move || blank.get()).element_ref(&end))
}

/// The greeting's hint: the live talk keys while they're heard, else typing.
fn greeting_caption() -> impl IntoElement {
    let chord = computed(heard_chord);
    caption(move || SharedString::from(with_catalog(|words| greeting_hint(words, chord.get()))))
}

fn greeting_hint(strings: &Strings, chord: Option<ShortcutChord>) -> String {
    match chord {
        Some(keys) => strings.with_keys(Text::ChatGreetingHowto, keys),
        None => strings.get(Text::ChatGreetingTyping),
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
    let speech = LiveText::for_row(c, key);
    let writing = speech.filter(|_| row == Row::Kumo(Answer::Writing));
    let part = speech.filter(|_| writing.is_none()).map(LiveText::stored);
    let body = writing.is_none().then(|| match part {
        Some(part) => computed(move || {
            part.with(|p| p.as_ref().map_or_default(|p| (p.source.clone(), p.cut)))
        }),
        None => words(c, key),
    });
    let current = computed(move || list.cursor.get() == Some(key));
    let rich = body.filter(|_| !mine).map(answer::document);
    let focus = signal(0_u64);
    let pictures = signal(std::collections::BTreeMap::new());
    let named = writing
        .map(Named::Writing)
        .or_else(|| rich.map(|document| Named::Rich(document, pictures, part)))
        .or_else(|| body.map(Named::Body));
    let name = names(&strings, speaker, named, focus, current);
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
    let words = if let Some(document) = rich {
        // Labelled but not one element, so its pictures and Copy code stay their own elements.
        LiveText::settled_area(c, key)
            .element_ref(&target)
            .label(name)
            .accessibility_state(move || AccessibilityState {
                selected: current.get(),
                ..Default::default()
            })
            .child(answer::rich(
                document,
                &strings,
                c,
                key,
                pictures,
                move |input| list.send(input),
            ))
            .into_element()
    } else if let Some(live) = writing {
        writing::show(live, name, focus, current, target)
    } else {
        message_text(body, name, current, target, row)
    };
    let mut content = if mine {
        view()
            .self_end()
            .items_end()
            .w(relative(answer::READING_WIDTH))
    } else {
        view().w_full()
    }
    .gap(|| px(length(Size::GapCard, 6.0)))
    .child(bubble(row, current).child(words))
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
    if let (Some(body), Row::Mine(Mine { written: true, .. })) = (body, row) {
        let named = move || body.with(|(words, _)| ClipPath::in_message(words));
        content = content.children(super::clip::under(list, key, named));
    }
    content = status_lines(content, list, &strings, (key, row), status, body);
    if let Some(body) = body.filter(|_| row != Row::Kumo(Answer::Writing)) {
        content = content.child(actions(&strings, body, assistant, current, row));
    }
    let group = view().group_named(MESSAGE).child(content);
    group.when(speech.is_some(), |message| {
        message.element_ref(&live_focus(list, key, row))
    })
}

fn live_focus(list: List, key: RowKey, row: Row) -> ElementRef {
    let visit = list.visit.get();
    let group = element_ref();
    let inside = signal(false);
    group.on_focus_in(move || inside.set(true));
    group.on_focus_out(move || inside.set(false));
    cleanup(move || {
        if !inside.get_untracked() {
            return;
        }
        if_focus_unclaimed(move || {
            if visit.is_none() || list.visit.try_get() != Some(visit) {
                return;
            }
            list.conversation.page.with_untracked(|page| {
                let next = page.stored_key(key);
                if page.rows.iter().any(|&(id, other)| {
                    id == next && (id != key || row != other) && matches!(other, Row::Kumo(_))
                }) {
                    // shortcut: Tab can reach an older control first until traversal follows the cursor.
                    list.cursor.set(Some(next));
                    list.element.focus();
                }
            });
        });
    });
    group
}

/// What a message's name reads.
#[derive(Clone, Copy)]
enum Named {
    /// The live row still being written, named by its shown text on the accessibility clock.
    Writing(LiveText),
    Rich(
        Memo<Document>,
        answer::Names,
        Option<Memo<Option<RichPart>>>,
    ),
    /// A plain body: the person's message, or a row with no rich text.
    Body(Memo<(SharedString, bool)>),
}

#[derive(Clone, Default)]
struct RichPart {
    source: SharedString,
    cut: bool,
    unspoken: Option<Rc<[Range<usize>]>>,
    name_cache: Rc<RichName>,
}

#[derive(Default)]
struct RichName {
    full: OnceCell<String>,
    ranges: RefCell<answer::PlainRanges>,
}

impl PartialEq for RichPart {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.cut == other.cut && self.unspoken == other.unspoken
    }
}

impl RichPart {
    fn update(&mut self, shown: &Shown, part: usize) {
        let (source, cut) = shown.part(part);
        if self.source != source {
            self.source = Arc::<str>::from(source).into();
            self.name_cache = Rc::default();
        }
        self.cut = cut;
        if !shown.pacing.paced() {
            if self.unspoken.take().is_some() {
                self.name_cache.ranges.take();
            }
        } else if !self
            .unspoken
            .as_deref()
            .is_some_and(|prior| prior.iter().cloned().eq(shown.unspoken(part)))
        {
            self.unspoken = Some(shown.unspoken(part).collect());
        }
    }

    fn name(
        &self,
        document: Memo<Document>,
        pictures: answer::Names,
        strings: &Strings,
        speaker: &str,
    ) -> String {
        let full = || {
            self.name_cache
                .full
                .get_or_init(|| document.with(Document::plain_text))
        };
        match self.unspoken.as_deref() {
            None if pictures.with(std::collections::BTreeMap::is_empty) => {
                strings.chat_message(speaker, full())
            }
            None => document.with(|d| strings.chat_message(speaker, &answer::spoken(d, pictures))),
            Some([]) => strings.chat_message(speaker, ""),
            Some(ranges) => {
                let full = full();
                let words = self
                    .name_cache
                    .ranges
                    .borrow_mut()
                    .text(&self.source, ranges, full);
                strings.chat_message(speaker, &words)
            }
        }
    }
}

fn names(
    strings: &Rc<Strings>,
    speaker: String,
    named: Option<Named>,
    focus: Signal<u64>,
    current: Memo<bool>,
) -> impl Fn() -> String + 'static {
    let strings = Rc::clone(strings);
    move || match named {
        Some(Named::Writing(live)) => {
            live.c.life.get();
            live.c.spoken.get();
            focus.get();
            current.get();
            live.read(|shown| {
                shown.map_or_else(String::new, |s| {
                    strings.chat_message(&speaker, &live_words(s, live.part))
                })
            })
        }
        Some(Named::Rich(document, pictures, None)) => {
            document.with(|d| strings.chat_message(&speaker, &answer::spoken(d, pictures)))
        }
        Some(Named::Rich(document, pictures, Some(part))) => part.with(|p| {
            p.as_ref().map_or_else(String::new, |p| {
                p.name(document, pictures, &strings, &speaker)
            })
        }),
        Some(Named::Body(body)) => body.with(|(s, _)| strings.chat_message(&speaker, s)),
        None => String::new(),
    }
}

/// The words a live row names. While speech paces the reply the voice carries it, so the name
/// holds at the speaker instead of following each reveal; only the text of segments that
/// completed with no audio is named, and opening the run names the whole text.
fn live_words(shown: &Shown, part: usize) -> String {
    let (text, _) = shown.part(part);
    if !shown.pacing.paced() {
        return text.to_owned();
    }
    let mut words = String::new();
    for range in shown.unspoken(part) {
        if let Some(piece) = text.get(range) {
            words.push_str(piece);
        }
    }
    words
}

/// The ground behind a message's words: the cursor's ring, and for the person's own message the
/// bubble, its fill dimmed when the message failed.
fn bubble(row: Row, current: Memo<bool>) -> View {
    let bubble = view().style_with(move |style| {
        if current.get() {
            style
                .ring(px(2.0))
                .ring_color(|| theme().ring)
                .ring_offset(px(2.0))
        } else {
            style
        }
    });
    let Row::Mine(mine) = row else {
        return bubble;
    };
    let failed = mine.delivery != Delivery::Sent;
    bubble
        .px(px(14.0))
        .py(px(8.0))
        .rounded(|| px(length(Size::RadiusBox, 16.0)))
        .rounded_br(|| px(length(Size::RadiusBubbleTail, 4.0)))
        .bg(move || {
            let t = theme();
            let fill = t.color(Tone::Bubble.token()).unwrap_or(t.secondary);
            if failed {
                fill.opacity(FAILED_FILL)
            } else {
                fill
            }
        })
}

/// What a message says of itself under its words: its status, then for the person's own message
/// the cause its failure recorded and whether a later message repeated it.
fn status_lines(
    mut content: View,
    list: List,
    strings: &Strings,
    (key, row): (RowKey, Row),
    status: Option<String>,
    body: Option<Memo<(SharedString, bool)>>,
) -> View {
    if let Some(status) = status {
        content = content.child(match (key, row) {
            (RowKey::Event(event), Row::Mine(mine)) => {
                delivery_line(list, strings, (event, mine), status, body)
            }
            _ => view().child(caption(status)),
        });
    }
    let Row::Mine(mine) = row else {
        return content;
    };
    if let Some(said) = mine.cause.and_then(|failed| cause(strings, failed)) {
        content = content.child(cause_line(list, strings, said));
    }
    if mine.asked_below {
        content = content.child(caption(strings.get(Text::ChatAskedAgainBelow)));
    }
    content
}

/// A failed message's delivery line: its status, then the repeat its page offers, which reads
/// Sending… and can't be pressed while it goes, so a press hands the focus to the message box as a
/// send does. A refusal's reason shows beside it, or alone once the page no longer offers it. A
/// message written for the model on this computer shows the line that says so, and a press goes
/// with the cloud model that line names.
fn delivery_line(
    list: List,
    strings: &Strings,
    (event, mine): (kumochi_protocol::message::EventId, Mine),
    status: String,
    body: Option<Memo<(SharedString, bool)>>,
) -> View {
    let line = sentence_row().child(sentence(status));
    let reason = match mine.asking {
        Asking::Refused(why) => Some(strings.get(match why {
            RepeatRefusal::Offline => Text::TurnOffline,
            RepeatRefusal::Busy => Text::ChatRepeatBusy,
            RepeatRefusal::Superseded => Text::ChatRepeatSuperseded,
            RepeatRefusal::Unrepeatable => Text::ChatRepeatRefused,
            RepeatRefusal::ModelUnavailable => Text::ChatRepeatModelUnavailable,
        })),
        _ => None,
    };
    let reason = reason.map(|reason| {
        view()
            .flex_shrink(1.0)
            .accessibility_live_region(|| LiveRegion::Polite)
            .child(caption(reason))
    });
    let Some(how) = mine.repeat else {
        return line.children(reason);
    };
    let sending = mine.asking == Asking::Sending;
    let label = strings.get(if sending {
        Text::ChatSending
    } else {
        repeat_label(how, mine.screen)
    });
    let name = body.map_or_else(
        || label.clone(),
        |body| body.with_untracked(|(words, _)| strings.chat_message(&label, words)),
    );
    let visit = list.visit.get();
    let c = list.conversation;
    let asked = computed(move || mine.for_local.then(|| c.repeat_line(event)).flatten());
    line.child(
        compact(label, Kind::Link, move || sending || !list.active.get())
            .accessibility_label(move || Some(SharedString::from(name.clone())))
            .on_press(move || {
                if !sending && list.accepts(visit) {
                    let under = asked.get_untracked().map(|(_, to)| to);
                    list.send(Input::Repeat(event, how, under));
                    list.field.focus();
                }
            }),
    )
    .children(reason)
    .child(when(
        move || !sending && asked.with(Option::is_some),
        move || {
            view()
                .flex_shrink(1.0)
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(caption(move || {
                    SharedString::from(asked.get().map_or_else(String::new, |(line, _)| line))
                }))
        },
    ))
}

/// Kumo's sentence for what a failure's recorded cause was, and the move that fixes it here, if
/// one does. Pick another model opens the box's own picker; the others lead to Settings ›
/// Connections, where each sign-in and key is mended. What is wrong with the model on this computer is
/// said in the error's own words, beside Try again. Any other refusal has none: its reason went out on
/// the live run state, and "Not sent" says the rest, as it does for a stopped or replaced one.
fn cause(strings: &Strings, cause: HistoryFailureCause) -> Option<(String, Option<Text>)> {
    let local = |key: ErrorKey| Some((strings.error(&key.into()), None));
    let says = match cause {
        HistoryFailureCause::ChatGptSignIn => Text::ChatCauseChatGptSignedOut,
        HistoryFailureCause::ChatGptUsageLimit => Text::PeekChatGptLimit,
        HistoryFailureCause::AnthropicKeyRejected => Text::PeekAnthropicKeyRejected,
        HistoryFailureCause::AnthropicCredit => Text::PeekAnthropicCredit,
        HistoryFailureCause::ChatGptPlanOffline => Text::PeekChatGptPlanOffline,
        HistoryFailureCause::ChatGptUnsupported => Text::PeekChatGptUnsupported,
        HistoryFailureCause::ChatGptInvalid => Text::PeekChatGptInvalid,
        HistoryFailureCause::AnthropicSpendLimit => Text::PeekAnthropicSpendLimit,
        HistoryFailureCause::AnthropicBilling => Text::PeekAnthropicBilling,
        HistoryFailureCause::AnthropicPermission => Text::PeekAnthropicPermission,
        HistoryFailureCause::AnthropicTooLarge => Text::PeekAnthropicTooLarge,
        HistoryFailureCause::AnthropicInvalid => Text::PeekAnthropicInvalid,
        HistoryFailureCause::AnthropicBusy => Text::PeekAnthropicBusy,
        HistoryFailureCause::ClaudeCodeBilling => Text::PeekClaudeCodeBilling,
        HistoryFailureCause::ClaudeCodeAuth => Text::PeekClaudeCodeAuth,
        HistoryFailureCause::ClaudeCodeAccess => Text::PeekClaudeCodeAccess,
        HistoryFailureCause::ClaudeCodeRateLimited => Text::PeekClaudeCodeRateLimited,
        HistoryFailureCause::ClaudeCodeInvalid => Text::PeekClaudeCodeInvalid,
        HistoryFailureCause::ClaudeCodeOverloaded => Text::PeekClaudeCodeOverloaded,
        HistoryFailureCause::PlanUnavailable => Text::PeekPlanUnavailable,
        HistoryFailureCause::AccountMisconfigured => Text::PeekAccountMisconfigured,
        HistoryFailureCause::AnthropicRateLimited => Text::PeekAnthropicRateLimited,
        HistoryFailureCause::AnthropicRetention => Text::ChatCauseAnthropicRetention,
        HistoryFailureCause::ClaudeCodeSignedOut => Text::ChatCauseClaudeSignedOut,
        HistoryFailureCause::LiveBudgetSpent => Text::ChatCauseLiveBudgetSpent,
        HistoryFailureCause::ChatGptUnreachable => Text::ChatCauseChatGptUnreachable,
        HistoryFailureCause::AnthropicUnreachable => Text::ChatCauseAnthropicUnreachable,
        HistoryFailureCause::LocalNotAnswering => return local(ErrorKey::LocalNotAnswering),
        HistoryFailureCause::LocalModelGone => return local(ErrorKey::LocalModelGone),
        HistoryFailureCause::LocalTooLong => return local(ErrorKey::LocalTooLong),
        HistoryFailureCause::LocalRemote => return local(ErrorKey::LocalRemote),
        HistoryFailureCause::LocalOllamaOld => return local(ErrorKey::LocalOllamaOld),
        HistoryFailureCause::LocalMoved => return local(ErrorKey::LocalMoved),
        HistoryFailureCause::Refused
        | HistoryFailureCause::Replaced
        | HistoryFailureCause::Stopped => return None,
    };
    Some((strings.get(says), cause_fix(cause)))
}

/// Kumo's note that the user's turn stopped a task, and while the task still waits on that stop,
/// "It's waiting in Tasks." and Carry on, with why its last Carry on wasn't sent.
fn stopped(list: List, event: EventId) -> View {
    let c = list.conversation;
    let strings = c.strings.get();
    let shown = computed(move || c.stopped(event));
    let (waiting, carry_on) = (
        strings.get(Text::ChatTaskStoppedWaiting),
        strings.get(Text::TaskCarryOn),
    );
    let visit = list.visit.get();
    centered(caption(move || {
        SharedString::from(shown.with(|row| row.line.clone()))
    }))
    .gap(|| px(length(Size::GapCard, 6.0)))
    .child(when(
        move || shown.with(|row| row.waiting),
        move || {
            sentence_row().child(sentence(waiting.clone())).child(
                compact(carry_on.clone(), Kind::Link, move || !list.active.get())
                    .accessibility_label(move || {
                        Some(SharedString::from(shown.with(|row| row.label.clone())))
                    })
                    .on_press(move || {
                        if list.accepts(visit) {
                            list.send(Input::CarryOn(event));
                            list.field.focus();
                        }
                    }),
            )
        },
    ))
    .child(when(
        move || shown.with(|row| row.refused.is_some()),
        move || {
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(caption(move || {
                    SharedString::from(shown.with(|row| row.refused.clone().unwrap_or_default()))
                }))
        },
    ))
}

/// A saved issue's card: its state, title, details and notes, Review to file… (or Cancel while
/// its review is saved), Check again and Dismiss, and what would let it be filed. The card is
/// plain text; nothing in it is read as Markdown.
fn issue(list: List, event: EventId, draft: DraftId) -> View {
    let c = list.conversation;
    let strings = c.strings.get();
    let shown = computed(move || c.issue(event, draft));
    let line = move |read: fn(&IssueRow) -> &str| {
        move || SharedString::from(shown.with(|row| read(row).to_owned()))
    };
    let note = move |read: fn(&IssueRow) -> Option<&str>| {
        when(
            move || shown.with(|row| read(row).is_some()),
            move || {
                caption(move || {
                    SharedString::from(shown.with(|row| read(row).unwrap_or_default().to_owned()))
                })
            },
        )
    };
    let visit = list.visit.get();
    let press = move |input: Input| {
        move || {
            if list.accepts(visit) {
                list.send(input.clone());
            }
        }
    };
    let (review, cancel, check, dismiss) = (
        strings.get(Text::IssueConsentOpen),
        strings.get(Text::IssueConsentCancel),
        strings.get(Text::IssueCheckAgain),
        strings.get(Text::IssueDismiss),
    );
    let open = strings.get(Text::ChatOpenConnections);
    view()
        .flex_col()
        .gap(|| px(length(Size::GapCard, 6.0)))
        .child(caption(line(|row| &row.text.status)))
        .child(body(line(|row| &row.text.title)).font_weight(FontWeight::SEMIBOLD))
        .child(note(|row| row.text.cut.as_deref()))
        .child(note(|row| row.text.warning.as_deref()))
        .child(body(line(|row| &row.text.details)))
        .child(note(|row| row.text.feedback.as_deref()))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(|| px(length(Size::GapCard, 6.0)))
                .child(when(
                    move || shown.with(|row| row.review.is_some()),
                    move || {
                        compact(review.clone(), Kind::Primary, move || {
                            !list.active.get() || shown.with(|row| row.review == Some(true))
                        })
                        .on_press(press(Input::IssueReview(draft)))
                    },
                ))
                .child(when(
                    move || shown.with(|row| row.cancel_review),
                    move || {
                        compact(cancel.clone(), Kind::Secondary, move || !list.active.get())
                            .on_press(press(Input::IssueCancelReview(draft)))
                    },
                ))
                .child(when(
                    move || shown.with(|row| row.check_again),
                    move || {
                        compact(check.clone(), Kind::Secondary, move || !list.active.get())
                            .on_press(press(Input::IssueCheckAgain(draft)))
                    },
                ))
                .child(when(
                    move || shown.with(|row| row.dismiss),
                    move || {
                        compact(dismiss.clone(), Kind::Link, move || !list.active.get())
                            .on_press(press(Input::IssueDismiss(draft)))
                    },
                )),
        )
        .child(
            sentence_row()
                .child(view().flex_shrink(1.0).child(note(|row| {
                    row.guidance.as_ref().map(|(text, _)| text.as_str())
                })))
                .child(when(
                    move || shown.with(|row| row.guidance.as_ref().is_some_and(|(_, mend)| *mend)),
                    move || {
                        compact(open.clone(), Kind::Link, move || !list.active.get()).on_press(
                            move || {
                                if list.accepts(visit) {
                                    list.connections();
                                }
                            },
                        )
                    },
                )),
        )
}

fn cause_line(list: List, strings: &Strings, (says, fix): (String, Option<Text>)) -> View {
    let visit = list.visit.get();
    sentence_row()
        .child(sentence(says))
        .children(fix.map(|fix| {
            if fix == Text::ChatPickAnotherModel {
                return list.pick_model(visit);
            }
            compact(strings.get(fix), Kind::Link, move || !list.active.get()).on_press(move || {
                if list.accepts(visit) {
                    list.connections();
                }
            })
        }))
}

/// The gap, Copy's kept height and the list's end, all under the newest message's words.
pub(crate) fn under_newest() -> nsh_core::Points {
    compact_height() + px(length(Size::GapCard, 6.0) + LIST_BOTTOM)
}

/// Copy under a settled message, named for whose it is. It shows under the pointer, with the
/// message cursor or the focus and while it reads what the clipboard did; otherwise it fades out,
/// keeping its height so nothing moves and taking no pointer so a tap under the message copies
/// nothing. The keyboard reaches it from the message cursor.
fn copy(
    strings: &Rc<Strings>,
    body: Memo<(SharedString, bool)>,
    assistant: Option<&str>,
    current: Memo<bool>,
) -> View {
    let name = assistant.map_or_else(
        || strings.get(Text::ChatCopyMine),
        |assistant| strings.with_names(Text::ChatCopyAssistant, assistant),
    );
    let notes = Notes::new(COPIED_FOR);
    let copied = move || notes.note() == Some(Note::Copied);
    let word = move |strings: &Strings| {
        strings.get(match notes.note() {
            Some(Note::Copied) => Text::ChatCopied,
            Some(Note::CopyFailed) => Text::ChatCopyFailed,
            _ => Text::ChatCopy,
        })
    };
    let (shown, named) = (Rc::clone(strings), Rc::clone(strings));
    let mark = strings.get(Text::ChatCopiedMark);
    let confirmation = strings.get(Text::ChatCopied);
    let showing = move || current.get() || notes.note().is_some();
    view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .transition_opacity()
        .opacity(move || if showing() { 1.0_f32 } else { 0.0 })
        .pointer_events(move || {
            if showing() {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .group_hover_named(MESSAGE, |s| {
            s.opacity(1.0).pointer_events(PointerEvents::Auto)
        })
        .focus_within(|s| s.opacity(1.0).pointer_events(PointerEvents::Auto))
        .child(when(copied, move || {
            text(mark.clone())
                .accessibility_elements_hidden(true)
                .text_color(|| {
                    let t = theme();
                    t.color(Tone::Success.token()).unwrap_or(t.foreground)
                })
        }))
        .child(
            compact_link_with_confirmation(
                move || SharedString::from(word(&shown)),
                copied,
                confirmation.into(),
            )
            .accessibility_label(move || {
                Some(SharedString::from(if notes.note().is_some() {
                    word(&named)
                } else {
                    name.clone()
                }))
            })
            .on_press(move || answer::copy(body.with(|(s, _)| s.to_string()), notes))
            .focusable(move || current.get()),
        )
}

/// What a settled message has under it: Copy, then its picture's mark when the picture left.
fn actions(
    strings: &Rc<Strings>,
    body: Memo<(SharedString, bool)>,
    assistant: &str,
    current: Memo<bool>,
    row: Row,
) -> View {
    let Row::Mine(Mine { screen, .. }) = row else {
        return copy(strings, body, Some(assistant), current);
    };
    let copy = copy(strings, body, None, current);
    let (note, glyph): (Text, fn() -> Painter) = match screen {
        Some(HeldScreen::Attached | HeldScreen::Screen) => (Text::ChatScreenSent, monitor),
        Some(HeldScreen::Image) => (Text::ImageHistory, || {
            glyph::picture(theme().muted_foreground)
        }),
        Some(HeldScreen::NotIncluded(_) | HeldScreen::Withdrawn | HeldScreen::Unsent) | None => {
            return match screen.and_then(Text::held_screen) {
                Some(why) => beside(copy).child(sentence(strings.get(why))),
                None => copy,
            };
        }
    };
    beside(copy).child(picture_mark(strings.with_app(note), glyph, current))
}

/// Copy's row, for what became of the message's picture.
fn beside(copy: View) -> View {
    view()
        .max_w(relative(1.0))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(copy)
}

/// A screenshot's mark: a monitor on its stand.
fn monitor() -> Painter {
    glyph::pen(theme().muted_foreground)
        .begin_path()
        .round_rect(
            bounds(point(px(1.5), px(2.0)), size(px(11.0), px(7.5))),
            px(1.5),
        )
        .stroke()
        .begin_path()
        .move_to(7.0, 9.5)
        .line_to(7.0, 12.0)
        .move_to(4.5, 12.0)
        .line_to(9.5, 12.0)
        .stroke()
}

/// The mark under a message whose picture may have left the machine. It always shows; its note is
/// its name and shows while the pointer rests on it or the keyboard focuses it; the shown copy is
/// hidden from screen readers, which read the name. The keyboard reaches it from the message cursor,
/// as it does Copy.
fn picture_mark(note: String, glyph: fn() -> Painter, current: Memo<bool>) -> View {
    let note = SharedString::from(note);
    view()
        .size(px(24.0))
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .accessible(true)
        .role(AccessibilityRole::Image)
        .label(note.clone())
        .focusable(move || current.get())
        .focus_visible(focus_ring)
        .tooltip(tooltip(note))
        .child(canvas(glyph).size(px(14.0)))
}

fn message_text(
    body: Option<Memo<(SharedString, bool)>>,
    name: impl Fn() -> String + 'static,
    current: Memo<bool>,
    target: ElementRef,
    row: Row,
) -> AnyElement {
    let mine = matches!(row, Row::Mine(_));
    let state = move || AccessibilityState {
        selected: current.get(),
        ..Default::default()
    };
    let mut words = text(move || body.map_or_default(|body| body.with(|(s, _)| s.clone())))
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
        words = words.child(caret());
    }
    words.into_element()
}

fn caret() -> View {
    view()
        .accessibility_elements_hidden(true)
        .w(px(2.0))
        .h(|| px(length(Size::TextBody, 14.0)))
        .bg(|| theme().primary)
}

fn repeat_label(how: RepeatHow, screen: Option<HeldScreen>) -> Text {
    match (how, screen) {
        (RepeatHow::TryAgain, Some(HeldScreen::Unsent | HeldScreen::Image)) => {
            Text::ChatTryAgainWithoutImage
        }
        (RepeatHow::AskAgain, Some(HeldScreen::Image)) => Text::ChatAskAgainWithoutImage,
        (RepeatHow::TryAgain, _) => Text::ChatTryAgain,
        (RepeatHow::AskAgain, _) => Text::ChatAskAgain,
    }
}

fn delivery(fact: Delivery) -> Option<Text> {
    match fact {
        Delivery::Sent => None,
        Delivery::Failed(Some(DeliveryProof::NotSent)) => Some(Text::ChatNotSent),
        Delivery::Failed(Some(DeliveryProof::NotAccepted)) => Some(Text::ChatNotDelivered),
        Delivery::Failed(Some(DeliveryProof::PartialAnswer)) => Some(Text::ChatBrokeOff),
        Delivery::Failed(Some(DeliveryProof::Unproven) | None) => Some(Text::ChatUnknownDelivery),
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
    fn settled_area(c: Conversation, key: RowKey) -> View {
        let listed = c
            .page
            .with_untracked(|p| p.list_keys.get(&key).copied().unwrap_or(key));
        Self::for_row(c, listed).map_or_else(view, |live| {
            live.area()
                .native_id(nsh_core::selection::SelectionModel::RETAIN_SELECTION)
        })
    }

    fn area(self) -> View {
        let (epoch, thread) = self.life;
        view()
            .key(format!("{epoch}:{}:{}:{}", thread.0, self.run.0, self.part))
            .selectable(true)
    }

    fn for_row(c: Conversation, key: RowKey) -> Option<Self> {
        let life = c.life.get()?;
        let (RowKey::Answer(run) | RowKey::AnswerAfter(run, _)) = key else {
            return None;
        };
        Some(Self {
            c,
            life,
            run,
            part: part(key),
        })
    }

    fn stored(self) -> Memo<Option<RichPart>> {
        let last = RefCell::<Option<RichPart>>::default();
        computed(move || {
            self.c.live.get();
            self.read(|shown| {
                let mut last = last.borrow_mut();
                if let Some(shown) = shown {
                    last.get_or_insert_default().update(shown, self.part);
                } else {
                    *last = None;
                }
                last.clone()
            })
        })
    }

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

pub(super) fn caption(line: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    text(line)
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground)
}

/// A [`sentence`] and its buttons, which go under it where they don't fit beside it.
fn sentence_row() -> View {
    view()
        .max_w(relative(1.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(|| px(length(Size::GapCard, 6.0)))
}

/// A caption in a [`sentence_row`], which wraps rather than run past the row's side.
fn sentence(words: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    caption(words).flex_shrink(1.0)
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
    use crate::platform::shortcut::names::{CTRL, TALK};
    use crate::words::catalog;
    use kumochi_shell_core::speaker::SEGMENT_WORDS;

    #[test]
    fn a_spoken_reveal_changes_the_body_but_not_the_live_name() {
        use crate::platform::shell::chat::Chat;
        use kumochi_protocol::message::{DataToShell, Phase, SegmentId};
        use kumochi_shell_core::speaker::Frontier;
        use nsh_core::element::{Runtime, create_root};
        use std::time::Instant;

        let chat = Chat::default();
        let thread = ThreadId(1);
        let run = RunId(7);
        chat.fixture_update(|threads, runs| {
            runs.settings(thread);
            threads.connected();
            threads.show_for(Some(thread));
            runs.apply_state(run, thread, Phase::Answering, None);
            for message in [
                DataToShell::ReplySpeech { run, spoken: true },
                DataToShell::AssistantText {
                    run,
                    delta: "One. Two.".into(),
                },
                DataToShell::ReplySegment {
                    run,
                    segment: SegmentId(0),
                    text_end: 5,
                },
            ] {
                runs.apply_data(message, 1);
            }
            runs.frontier(
                Frontier {
                    run,
                    started: Some(SegmentId(0)),
                    heard: true,
                    ..Default::default()
                },
                Instant::now(),
            );
        });
        chat.fixture_input(&Input::Enter);
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (root, (live, focus, current)) = create_root(|| {
            let c = Conversation::new(chat.clone());
            let live = LiveText {
                c,
                life: c.life.get().expect("the conversation is open"),
                run,
                part: 0,
            };
            (live, signal(0), computed(|| false))
        });
        let strings = catalog();
        let name = names(
            &strings,
            "Kumo".into(),
            Some(Named::Writing(live)),
            focus,
            current,
        );
        live.read(|shown| assert_eq!(shown.unwrap().part(0).0, "One. "));
        assert_eq!(name(), "Kumo: ");
        chat.fixture_update(|_, runs| runs.speech_stopped(run));
        assert_eq!(name(), "Kumo: One. Two.");
        root.dispose();
    }

    #[test]
    fn the_greeting_offers_the_talk_shortcut_only_when_keys_are_wired() {
        let strings = catalog();
        let chord = ShortcutChord::new(2 | 64, Some(9)).unwrap();
        assert_eq!(greeting_hint(&strings, None), "Type a message below.");
        let keys = if cfg!(target_os = "macos") {
            "Right Control + Command + F9"
        } else {
            "Right Ctrl + Win + F9"
        };
        assert_eq!(
            greeting_hint(&strings, Some(chord)),
            format!("Type below, or hold {keys} to speak")
        );
    }

    /// A greeting already shown follows a newly saved shortcut, and stops naming the talk keys once
    /// they're lost, on a host that had them. Mutations: read the build's report; read the keys'
    /// state once; name the default whatever is saved.
    #[test]
    fn a_shown_greeting_drops_the_talk_keys_once_the_keys_are_lost() {
        use nsh_core::element::{Component, NoEvent, Root, Scope};
        use nsh_core::{ApproxTextEngine, Core, MountItem, Points};

        struct Greeting;

        impl Component for Greeting {
            type Props = ();
            type Event = NoEvent;

            fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
                crate::platform::shortcut::arm_keys();
                crate::platform::shortcut::lose_keys_later();
                greeting_caption()
            }
        }

        let said = |core: &mut Core<ApproxTextEngine>| {
            let items = core.commit().expect("the greeting changed").items;
            items.into_iter().find_map(|item| match item {
                MountItem::Text { text, .. } => Some(text.text.clone()),
                _ => None,
            })
        };
        let mut core = Core::new(
            ApproxTextEngine,
            nsh_core::Size::new(Points(440.0), Points(200.0)),
        );
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Greeting>(|| ()));
        assert_eq!(
            said(&mut core).as_deref(),
            Some(format!("Type below, or hold {TALK} to speak").as_str())
        );
        crate::platform::shortcut::save_chord_now(ShortcutChord::new(1, Some(6)).unwrap());
        core.run_component_tasks();
        assert_eq!(
            said(&mut core).as_deref(),
            Some(format!("Type below, or hold {CTRL} + F6 to speak").as_str())
        );
        crate::platform::shortcut::lose_keys_now();
        core.run_component_tasks();
        assert_eq!(said(&mut core).as_deref(), Some("Type a message below."));
    }

    #[test]
    fn rich_name_cache_keys_on_its_inputs() {
        use nsh_core::element::{Runtime, create_root};

        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (root, (part, name)) = create_root(|| {
            let part = signal(RichPart::default());
            let body = computed(move || part.with(|p| (p.source.clone(), p.cut)));
            let document = answer::document(body);
            let strings = catalog();
            let pictures = signal(std::collections::BTreeMap::new());
            (
                part,
                computed(move || part.with(|p| p.name(document, pictures, &strings, "Kumo"))),
            )
        });
        let mut shown = Shown::replied(10);
        shown.text = "**First.**".into();
        let mut next = RichPart::default();
        next.update(&shown, 0);
        part.set(next.clone());
        assert_eq!(name.get(), "Kumo: First.");
        next.unspoken = Some(Rc::from([]));
        part.set(next.clone());
        assert_eq!(name.get(), "Kumo: ");
        assert_eq!(
            next.name_cache.full.get().map(String::as_str),
            Some("First.")
        );
        next.unspoken = Some(std::iter::once(0..10).collect());
        part.set(next.clone());
        assert_eq!(name.get(), "Kumo: First.");
        shown.text = "**Other.**".into();
        next.update(&shown, 0);
        part.set(next);
        assert_eq!(name.get(), "Kumo: Other.");
        root.dispose();
    }

    #[test]
    fn a_changed_stored_source_drops_its_name_boundaries() {
        use std::time::Instant;

        use kumochi_protocol::message::SegmentId;
        use kumochi_shell_core::runs::pacing::Pacing;
        use kumochi_shell_core::speaker::Frontier;
        use nsh_core::element::{Runtime, create_root};

        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (root, (part, name)) = create_root(|| {
            let part = signal(RichPart::default());
            let body = computed(move || part.with(|p| (p.source.clone(), p.cut)));
            let document = answer::document(body);
            let strings = catalog();
            let pictures = signal(std::collections::BTreeMap::new());
            let name =
                computed(move || part.with(|p| p.name(document, pictures, &strings, "Kumo")));
            (part, name)
        });
        let mut shown = Shown::replied(13);
        let now = Instant::now();
        let mut unspoken = [0; SEGMENT_WORDS];
        unspoken[0] = 1;
        shown.pacing = Pacing::default();
        shown.pacing.spoken();
        shown.pacing.text(13, now);
        shown.pacing.segment(SegmentId(0), 7, now);
        shown.pacing.segment(SegmentId(1), 13, now);
        shown.pacing.frontier(
            Frontier {
                run: RunId(7),
                started: Some(SegmentId(1)),
                finished: Some(SegmentId(0)),
                silent: false,
                heard: false,
                unspoken,
            },
            now,
        );
        let mut next = RichPart::default();
        for (text, expected) in [
            ("**Hi.** Rest.", "Kumo: Hi."),
            ("Morning Text.", "Kumo: Morning"),
        ] {
            shown.text = text.to_owned();
            next.update(&shown, 0);
            part.set(next.clone());
            assert_eq!(name.get(), expected);
            assert_eq!(next.name_cache.ranges.borrow().parses(), (1, 0));
        }
        shown.pacing.ended();
        next.update(&shown, 0);
        assert_eq!(next.name_cache.ranges.borrow().parses(), (0, 0));
        part.set(next);
        assert_eq!(name.get(), "Kumo: Morning Text.");
        root.dispose();
    }

    /// A stored part's name depends on its own source and unspoken ranges. Later segments being
    /// announced and revealed changes the run's `name_state` and `revealed`, but not those inputs,
    /// so the part must not be parsed again. Mutation: key the cache by the global pacing state.
    #[test]
    fn a_stored_part_reuses_its_name_when_later_speech_arrives() {
        use std::time::Instant;

        use kumochi_protocol::message::SegmentId;
        use kumochi_shell_core::runs::pacing::Pacing;
        use kumochi_shell_core::speaker::Frontier;

        let now = Instant::now();
        let level = |started: Option<u32>, finished: Option<u32>, unspoken: &[u32]| {
            let mut bits = [0; SEGMENT_WORDS];
            for &id in unspoken {
                let id = usize::try_from(id).expect("test segment id");
                bits[id / 64] |= 1_u64 << (id % 64);
            }
            Frontier {
                run: RunId(7),
                started: started.map(SegmentId),
                finished: finished.map(SegmentId),
                silent: false,
                heard: false,
                unspoken: bits,
            }
        };
        let mut shown = Shown::replied(6);
        shown.text = "First. Second.".to_owned();
        shown.pacing = Pacing::default();
        shown.pacing.spoken();
        shown.pacing.text(14, now);
        shown.pacing.segment(SegmentId(0), 6, now);
        shown.pacing.segment(SegmentId(1), 14, now);
        shown.pacing.frontier(level(Some(0), Some(0), &[0]), now);
        assert_eq!(shown.part(0).0, "First.");
        assert_eq!(
            shown.unspoken(0).collect::<Vec<_>>(),
            std::iter::once(0_usize..6).collect::<Vec<_>>()
        );
        let global_before = (shown.pacing.name_state(), shown.pacing.revealed());

        let mut part = RichPart::default();
        part.update(&shown, 0);
        assert_eq!(part.source, "First.");
        assert!(
            part.unspoken
                .as_deref()
                .is_some_and(|r| r.iter().cloned().eq(std::iter::once(0..6)))
        );
        let before = part.clone();

        shown.pacing.frontier(level(Some(1), Some(1), &[0]), now);
        let global_after = (shown.pacing.name_state(), shown.pacing.revealed());
        assert_ne!(
            global_before, global_after,
            "later speech moved the run state"
        );
        assert_eq!(shown.part(0).0, "First.");
        assert_eq!(
            shown.unspoken(0).collect::<Vec<_>>(),
            std::iter::once(0_usize..6).collect::<Vec<_>>()
        );
        #[cfg(windows)]
        let made = crate::platform::counting::made();
        part.update(&shown, 0);
        #[cfg(windows)]
        assert_eq!(
            crate::platform::counting::made() - made,
            0,
            "later speech does not copy the stored name"
        );
        assert!(
            part == before,
            "later speech does not invalidate the stored part"
        );
    }

    #[test]
    fn a_paced_reply_is_named_by_its_speaker_until_speech_opens_it() {
        use std::time::Instant;

        use kumochi_protocol::message::SegmentId;
        use kumochi_shell_core::runs::pacing::Pacing;
        use kumochi_shell_core::speaker::Frontier;

        let now = Instant::now();
        let level = |started: Option<u32>, finished: Option<u32>, unspoken: &[u32]| {
            let mut bits = [0; kumochi_shell_core::speaker::SEGMENT_WORDS];
            for &id in unspoken {
                let id = usize::try_from(id).expect("test segment id");
                bits[id / 64] |= 1_u64 << (id % 64);
            }
            Frontier {
                run: RunId(7),
                started: started.map(SegmentId),
                finished: finished.map(SegmentId),
                silent: false,
                heard: false,
                unspoken: bits,
            }
        };
        let mut shown = Shown::replied(9);
        shown.text = "One. Two.".to_owned();
        shown.pacing = Pacing::default();
        shown.pacing.spoken();
        shown.pacing.text(9, now);
        shown.pacing.segment(SegmentId(0), 5, now);
        shown.pacing.segment(SegmentId(1), 9, now);
        shown.pacing.frontier(level(Some(0), None, &[]), now);
        assert_eq!(shown.part(0).0, "One. ");
        assert_eq!(live_words(&shown, 0), "");
        shown.pacing.frontier(level(Some(0), Some(0), &[]), now);
        assert_eq!(live_words(&shown, 0), "", "an ordinary gap stays silent");
        shown.pacing.frontier(level(Some(0), Some(1), &[1]), now);
        assert_eq!(
            live_words(&shown, 0),
            "Two.",
            "only the segment with no audio gives its text back"
        );
        shown.pacing.ended();
        assert_eq!(live_words(&shown, 0), "One. Two.");

        let mut coalesced = Shown::replied(9);
        coalesced.text = "One. Two.".to_owned();
        coalesced.pacing = Pacing::default();
        coalesced.pacing.spoken();
        coalesced.pacing.text(9, now);
        coalesced.pacing.segment(SegmentId(0), 5, now);
        coalesced.pacing.segment(SegmentId(1), 9, now);
        coalesced
            .pacing
            .frontier(level(Some(1), Some(1), &[0]), now);
        assert_eq!(
            live_words(&coalesced, 0),
            "One. ",
            "a silent segment stays named when later speech is already presented"
        );

        let mut plain = Shown::replied(9);
        plain.text = "One. Two.".to_owned();
        assert_eq!(live_words(&plain, 0), "One. Two.");
    }

    /// An image that went with a message its provider refused whole doesn't go with the repeat.
    #[test]
    fn a_repeat_of_a_message_with_an_image_says_it_goes_without_it() {
        let image = Some(HeldScreen::Image);
        for (how, label) in [
            (RepeatHow::TryAgain, Text::ChatTryAgainWithoutImage),
            (RepeatHow::AskAgain, Text::ChatAskAgainWithoutImage),
        ] {
            assert_eq!(repeat_label(how, image), label);
        }
    }

    #[test]
    fn failed_message_captions_claim_only_the_recorded_delivery() {
        let strings = catalog();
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
                Delivery::Failed(Some(DeliveryProof::Unproven)),
                Some("Something went wrong. Mochi may already have started on this."),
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
