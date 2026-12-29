//! The Tasks tab's overview: search, then one group per state in the core's order, each with its
//! mark and count, and what the list shows before or instead of its cards.

use std::rc::Rc;

use kumochi_protocol::message::{ErrorKey, Phase, ThreadId};
use kumochi_shell_core::button::Size as ButtonSize;
use kumochi_shell_core::custody::{EditorId, SlotKey};
use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::tasks::{Ago, Group, List, Open, Pending, Sleeping, Tally, ago};
use nsh_base::{button, theme};
use nsh_core::element::{
    Accessible, AdaptiveColor, Element, ElementRef, FontWeight, Interactive, IntoElement,
    IntoReactive, ParentElement, ReadSignal, SharedString, Signal, StyleRefinement, Styled,
    cleanup, computed, each, effect, element_ref, font_scale, provide_context, px,
    request_animation_frame, scroll, signal, stored, text, untracked, use_context, view, when,
};
use nsh_core::geometry::Length;
use nsh_core::{EllipsizeMode, LiveRegion, StampedEdit, SubmitBehavior};

use crate::platform::box_editor::{BoxEditor, Editors, Phase as Writing, answers};
use crate::platform::shell::chat::TasksInput;
use crate::platform::shell::chat::attach::Seen;
use crate::platform::shell::chat::boxed::BoxTold;
use crate::platform::shell::chat::compose::{self, kept_line};
use crate::platform::shell::chat::tasks::{Card, CardLine, Cards, Opened};
use crate::platform::typing_view::{header_height, host_height, replace_question, short_for_text};
use crate::ui::button::{Kind, action, action_button, compact, cut_to_fit, growing};
use crate::ui::control::{Pressable, clear, focus_ring, inked};
use crate::ui::focus::{self, keep_focus};
use crate::ui::text::{body, heading, muted, muted_on_card};
use crate::ui::theme::{Size, Tone, length, text_input};
use crate::words::catalog;

/// Under this height, in points, Search and New task scroll with the cards.
const SHORT_HOST: f32 = 360.0;
/// Between a card's title and its last message.
const LINE_GAP: f32 = 4.0;

/// The one open reply field's part, which the overview watches for the focus.
#[derive(Clone, Copy)]
struct Reply(ElementRef);

/// What both hosts' Tasks tabs show: the pump's projection, the search field's words and the one
/// open reply field.
#[derive(Clone, Copy)]
pub(crate) struct TasksState {
    pub(crate) cards: Signal<Cards>,
    pub(crate) search: Signal<String>,
    /// The Needs you card whose reply field is open: a custody editor on its task's slot, so
    /// its words are that task's draft.
    pub(crate) answering: Signal<Option<ThreadId>>,
    /// The boxes and reply fields mounted now, by editor.
    pub(crate) editors: Editors,
    /// Why each card's last reply wasn't sent, under that card whether or not its field is open.
    pub(crate) notices: Signal<Vec<(ThreadId, Text, Option<ErrorKey>)>>,
    /// The task whose Delete… question shows; each host asks its own.
    pub(crate) asking: Signal<Option<ThreadId>>,
    /// The open task whose name is being edited, with why the last words weren't sent.
    pub(crate) renaming: Signal<Option<(ThreadId, Option<Text>)>>,
    /// The words typed for it.
    pub(crate) name: Signal<String>,
    /// This mount's reader scope: native scroll samples name the session they moved in.
    pub(crate) reader: u64,
}

impl TasksState {
    pub(crate) fn new(editors: Editors) -> Self {
        Self {
            cards: signal(Cards::default()),
            search: signal(String::new()),
            answering: signal(None),
            editors,
            notices: signal(Vec::new()),
            asking: signal(None),
            renaming: signal(None),
            name: signal(String::new()),
            reader: reader::next_scope(),
        }
    }

    /// A host's state over boxes of its own.
    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self::new(Editors::new())
    }

    /// This host's copy, with its own Delete… question, so only the window that asked shows it.
    pub(crate) fn for_host(self) -> Self {
        Self {
            asking: signal(None),
            ..self
        }
    }

    /// The pump's cards. A notice goes with its card, and an open reply with its card's Needs you,
    /// so neither shows again if the card comes back; a list offline or loading keeps them.
    pub(crate) fn show(self, cards: Cards) {
        let listed = |thread| {
            (cards.groups.iter()).any(|(_, group)| group.iter().any(|card| card.id == thread))
        };
        if matches!(cards.list, List::Ready | List::Narrow) {
            self.unsay(|(thread, ..)| !listed(*thread));
            let asks = |thread| {
                (cards.groups.iter()).any(|(group, held)| {
                    *group == Group::NeedsYou && held.iter().any(|card| card.id == thread)
                })
            };
            if (self.answering).with_untracked(|open| open.is_some_and(|thread| !asks(thread))) {
                self.answering.set(None);
            }
        }
        self.cards.set(cards);
    }

    /// The pump's answer to a rename: none closes the editor; a reason keeps it open under it.
    pub(crate) fn renamed(self, thread: ThreadId, notice: Option<Text>) {
        if self
            .renaming
            .with_untracked(|editing| editing.is_some_and(|(open, _)| open == thread))
        {
            self.renaming.set(notice.map(|text| (thread, Some(text))));
        }
    }

    /// Custody's tell for a card's reply field: a refusal, or a reply that came back unsent,
    /// shows under its card, so one whose sent field closed still says so; a sent reply that
    /// leaves its field empty closes it.
    pub(crate) fn told(self, told: BoxTold) {
        let (to, reason) = match &told {
            BoxTold::Unsent { thread, reason, .. } => (Some(*thread), *reason),
            BoxTold::Clear { write, .. } => (self.card_of(write.editor), None),
            BoxTold::Remind { editor, .. } => (self.card_of(*editor), None),
            _ => (None, None),
        };
        let cleared = match &told {
            BoxTold::Clear { write, .. } => Some(write.editor),
            _ => None,
        };
        let text = self.editors.told(told);
        if let Some(thread) = to {
            self.unsay(|(on, ..)| *on == thread);
            if let Some(text) = text {
                self.notices.update(|all| all.push((thread, text, reason)));
            }
        }
        if cleared.is_some_and(|editor| self.editors.emptied(editor)) {
            self.answering.set(None);
        }
    }

    /// The task whose reply field `editor` is.
    fn card_of(self, editor: EditorId) -> Option<ThreadId> {
        match self.editors.slot(editor)? {
            SlotKey::Task(thread) => Some(thread),
            _ => None,
        }
    }

    /// What `text` told of a kept reply is over.
    pub(crate) fn over(self, text: Text) {
        self.unsay(|(_, said, _)| *said == text);
    }

    /// Takes the notices `gone` picks away, leaving the others.
    fn unsay(self, gone: impl Fn(&(ThreadId, Text, Option<ErrorKey>)) -> bool) {
        if self.notices.with_untracked(|all| all.iter().any(&gone)) {
            self.notices
                .update(|all| all.retain(|notice| !gone(notice)));
        }
    }

    /// Opens a Needs you card's reply field, closing any other, or closes its own.
    fn toggle(self, thread: ThreadId) {
        if self.answering.get_untracked() == Some(thread) {
            self.answering.set(None);
            return;
        }
        self.answering.set(Some(thread));
        self.unsay(|(on, ..)| *on == thread);
    }

    /// The tab's number: the brain's count of tasks that need you.
    pub(crate) fn needs_you(self) -> u32 {
        self.cards
            .with(|c| c.counts.map_or(0, |counts| counts.needs_you))
    }
}

// The wide overview lays the same groups out in columns (`board`) while `wide` holds.
#[expect(
    clippy::too_many_lines,
    reason = "the overview's head, its list or columns, and its foot, mounted together"
)]
pub(crate) fn content(
    state: TasksState,
    wide: impl Fn() -> bool + Copy + 'static,
    send: impl Fn(TasksInput) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let TasksState { cards, search, .. } = state;
    let home = focus::home();
    // A reader reaching the shown list's edge turns its page; the landed page is revealed.
    let seam = reader::Seam::new(state);
    let page_at = element_ref();
    // Crossing the width swaps the list for the board; the focus in the one that goes moves to the tab.
    let (listed, on_board) = (element_ref(), element_ref());
    let boarding = move || wide() && cards.with(|c| !c.groups.is_empty());
    keep_focus(listed, move || !wide(), home.clone());
    keep_focus(on_board, boarding, home.clone());
    // Search and New task scroll with the cards where they would leave the list too little room.
    let short = short_host();
    let (fixed, scrolled) = (element_ref(), element_ref());
    keep_focus(fixed, move || !short(), home.clone());
    keep_focus(scrolled, short, home.clone());
    // The open reply, wherever its card is: a page that drops the card drops the reply with it,
    // and the focus it held moves to the tab from here, since the card's own watch goes too.
    let reply = element_ref();
    provide_context(Reply(reply));
    keep_focus(reply, move || state.answering.get().is_some(), home);
    let (searched, hide, show, unhide) = (send.clone(), send.clone(), send.clone(), send.clone());
    let (start, begin, laid, turn) = (send.clone(), send.clone(), send.clone(), send);
    let empty = move || cards.with(none_yet);
    let hidden_when_empty = move |s: StyleRefinement| if empty() { s.hidden() } else { s };
    let hidden = move || cards.with(|c| c.hidden);
    // Shown, and no Sleeping group carries Hide, so the foot does; wide, the foot always does.
    let unhidable = move || {
        cards.with(|c| {
            c.sleeping == Sleeping::Shown
                && c.searched.is_none()
                && (wide() || !c.groups.iter().any(|(group, _)| *group == Group::Sleeping))
        })
    };
    let (named_search, named, footed, boarded) = (
        Rc::clone(&strings),
        Rc::clone(&strings),
        Rc::clone(&strings),
        Rc::clone(&strings),
    );
    let (first, second) = status_lines(cards, Rc::clone(&strings));
    let titled = strings.get(Text::Threads);
    let inset = move |wide_by: f32| {
        move || {
            px(if wide() {
                wide_by
            } else {
                length(Size::PadPanel, 16.0)
            })
        }
    };
    let search_row = move || {
        let (titled, searched, start) = (titled.clone(), searched.clone(), start.clone());
        view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .style_with(hidden_when_empty)
            .child(when(wide, move || {
                view()
                    .flex_1()
                    .child(heading(titled.clone(), Size::TextTitle, Size::LeadingTitle))
            }))
            .child(
                text_input()
                    .flex_1()
                    .style_with(move |s| if wide() { s.max_w(px(240.0)) } else { s })
                    .label(named_search.get(Text::SearchThreads))
                    .placeholder(named_search.get(Text::TasksSearch))
                    .value(search)
                    .on_change(move |words: &str| {
                        search.set(words.to_owned());
                        searched(TasksInput::Search(words.to_owned()));
                    })
                    .h(px(36.0))
                    .px(px(12.0))
                    .rounded(px(10.0))
                    .bg(|| theme().secondary)
                    .focus_visible(focus_ring)
                    .text_size(|| px(length(Size::TextBody, 14.0)))
                    .line_height(|| px(length(Size::LeadingBody, 20.0))),
            )
            .child(new_task(start))
    };
    let over_list = search_row.clone();
    view()
        .size_full()
        .flex_col()
        .gap(px(16.0))
        .px(inset(28.0))
        .py(inset(20.0))
        .child(when(
            move || !short(),
            move || over_list().element_ref(&fixed),
        ))
        .child(when(empty, move || none_view(begin.clone())))
        .child(
            seam.bind(
                scroll()
                    .flex_1()
                    .min_h(px(0.0))
                    .style_with(hidden_when_empty)
                    // Names the viewport for native code, as the reader's samples carry it.
                    .native_id("tasks:page")
                    .element_ref(&page_at),
                page_at,
                cards,
                state,
                |open| open == Open::Overview,
                turn.clone(),
            )
            .child(
                view()
                    .flex_col()
                    .gap(px(20.0))
                    .pb(px(12.0))
                    .child(when(short, move || search_row().element_ref(&scrolled)))
                    .child(first)
                    .child(second)
                    .child(
                        view()
                            .flex_col()
                            .gap(px(20.0))
                            .element_ref(&listed)
                            .style_with(move |s| if wide() { s.hidden() } else { s })
                            .child(each(
                                move || {
                                    if wide() {
                                        Vec::new()
                                    } else {
                                        cards.with(|c| c.groups.clone())
                                    }
                                },
                                |(group, _)| *group,
                                move |item, _| {
                                    group_view(item, (state, hide.clone()), &named, Face::List)
                                },
                            )),
                    )
                    .child(when(boarding, move || {
                        board::board(state, laid.clone(), &boarded, on_board)
                    }))
                    .child(when(
                        move || hidden() > 0,
                        move || {
                            let (strings, show) = (Rc::clone(&strings), show.clone());
                            view().items_center().child(
                                action_button(
                                    move || strings.counted(Text::TasksShowSleeping, hidden()),
                                    Kind::Link,
                                    || false,
                                )
                                .on_press(move || show(TasksInput::Sleeping(Sleeping::Shown))),
                            )
                        },
                    ))
                    .child(when(unhidable, move || {
                        let hide = unhide.clone();
                        view().items_center().child(action(
                            footed.get(Text::TasksHideSleepingAll),
                            Kind::Link,
                            || false,
                            move || hide(TasksInput::Sleeping(Sleeping::Hidden)),
                        ))
                    }))
                    .child(pager::pager(cards, |open| open == Open::Overview, turn)),
            ),
        )
}

/// A task open's head: All tasks, and Next to the following task that needs you, over the task's
/// name with Rename and Delete…, its state, and the app it was started from. A new task shows All
/// tasks alone. Wide, the sidebar does what All tasks and Next do, so their bar goes.
#[expect(
    clippy::too_many_lines,
    reason = "the bar, the name row and the state, mounted together"
)]
pub(crate) fn task_header(
    state: TasksState,
    wide: impl Fn() -> bool + Copy + 'static,
    short_name: impl Fn() -> bool + Copy + 'static,
    send: impl Fn(TasksInput) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let cards = state.cards;
    let (back, edit) = (send.clone(), send.clone());
    let next = move || cards.with(|c| c.next().map(|card| (card.id, card.title.clone())));
    let open = move || {
        cards.with(|c| match &c.open {
            Opened::Task {
                id, title, group, ..
            } => Some((*id, title.clone(), *group)),
            Opened::Overview | Opened::New => None,
        })
    };
    let linked = move || {
        cards.with(|c| match &c.open {
            Opened::Task { app, .. } => app.clone(),
            Opened::Overview | Opened::New => None,
        })
    };
    let pad = move || {
        px(if wide() {
            28.0
        } else {
            length(Size::PadPanel, 16.0)
        })
    };
    let (named, all) = (Rc::clone(&strings), strings.get(Text::TasksAll));
    // Widening takes the bar's All tasks and Next away; the focus in it moves to the tab.
    let bar = element_ref();
    keep_focus(bar, move || !wide(), focus::home());
    view()
        .flex_col()
        .flex_shrink_0()
        .child(when(
            move || !wide(),
            move || {
                let (back, named, send) = (back.clone(), Rc::clone(&named), send.clone());
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .element_ref(&bar)
                    .h(px(48.0))
                    .px(pad)
                    .border_b_1()
                    .border_color(|| theme().border)
                    .child(muted("\u{2039}").accessibility_elements_hidden(true))
                    .child(action(
                        all.clone(),
                        Kind::Link,
                        || false,
                        move || back(TasksInput::Open(Open::Overview)),
                    ))
                    .child(view().flex_1())
                    .child(when(
                        move || next().is_some(),
                        move || {
                            let (named, send) = (Rc::clone(&named), send.clone());
                            view()
                                .flex_shrink(1.0)
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(mark(Group::NeedsYou))
                                .child(
                                    growing(
                                        cut_to_fit(
                                            move || {
                                                next()
                                                    .map_or_default(|(_, title)| {
                                                        named.with_task(Text::TasksNext, &title)
                                                    })
                                                    .into()
                                            },
                                            Kind::Link,
                                            ButtonSize::Default,
                                            EllipsizeMode::Tail,
                                            || false,
                                        ),
                                        ButtonSize::Default,
                                    )
                                    .on_press(move || {
                                        if let Some((id, _)) = next() {
                                            send(TasksInput::Open(Open::Task(id)));
                                        }
                                    }),
                                )
                        },
                    ))
            },
        ))
        .child(when(
            move || open().is_some_and(|(_, title, _)| !title.is_empty()),
            move || {
                let group = move || open().and_then(|(_, _, group)| group);
                let (strings, words) = (Rc::clone(&strings), Rc::clone(&strings));
                view()
                    .flex_col()
                    .gap(px(4.0))
                    .px(pad)
                    .pt(px(16.0))
                    .pb(px(8.0))
                    .child(edits::name_row(
                        state,
                        move || open().map(|(id, title, _)| (id, title)),
                        short_name,
                        edit.clone(),
                    ))
                    .child(when(
                        move || group().is_some(),
                        move || {
                            let strings = Rc::clone(&strings);
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(mark_of(group))
                                .child(
                                    body(move || {
                                        group()
                                            .map_or_default(|group| strings.get(group_name(group)))
                                    })
                                    .text_color(move || {
                                        group().map_or_else(|| theme().muted_foreground, ink)
                                    }),
                                )
                        },
                    ))
                    .child(when(
                        move || linked().is_some(),
                        move || {
                            let words = Rc::clone(&words);
                            muted(move || {
                                SharedString::from(
                                    linked().map_or_default(|app| words.linked_app(app.as_str())),
                                )
                            })
                        },
                    ))
            },
        ))
}

/// A new task's empty conversation: what it's for, until its first message names it.
// shortcut: the line leaves out the model the task starts on until the model picker (N-5).
pub(crate) fn new_prompt() -> impl IntoElement {
    let strings = catalog();
    view()
        .flex_grow(1.0)
        .flex_col()
        .justify_end()
        .gap(px(4.0))
        .px(|| px(length(Size::PadPanel, 16.0)))
        .pb(px(12.0))
        .child(heading(
            strings.get(Text::TasksNewAsk),
            Size::TextTitle,
            Size::LeadingTitle,
        ))
        .child(muted(strings.get(Text::TasksNewLine)))
}

fn group_name(group: Group) -> Text {
    match group {
        Group::NeedsYou => Text::TasksNeedsYou,
        Group::Working => Text::TasksWorking,
        Group::Done => Text::TasksDone,
        Group::Earlier => Text::TasksEarlier,
        Group::Sleeping => Text::TasksSleeping,
    }
}

/// No task to list and no search: the tab shows what tasks are for and New task, with Search
/// hidden. A search that finds nothing keeps it, with its no-match line.
fn none_yet(cards: &Cards) -> bool {
    cards.list == List::Ready
        && cards.groups.is_empty()
        && cards.hidden == 0
        && cards.searched.is_none()
        && !cards.too_long
        && !elsewhere(cards)
}

/// The shown page holds no card, but a turn is offered or, outside a search, the list's other
/// pages hold tasks.
fn elsewhere(cards: &Cards) -> bool {
    cards.pager.is_some() || (cards.searched.is_none() && cards.tally != Tally::default())
}

/// The empty state, centred: the title, its line close under it, then New task.
fn none_view(start: impl Fn(TasksInput) + 'static) -> impl IntoElement {
    let strings = catalog();
    view()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .child(heading(
            strings.get(Text::TasksNone),
            Size::TextTitle,
            Size::LeadingTitle,
        ))
        .child(muted(strings.get(Text::TasksNoneLine)).text_center())
        .child(view().pt(px(12.0)).child(new_task(start)))
}

fn new_task(start: impl Fn(TasksInput) + 'static) -> impl IntoElement {
    compact(catalog().get(Text::NewThread), Kind::Primary, || false)
        .on_press(move || start(TasksInput::Open(Open::New)))
}

/// The status line and the one under it, each mounted only while it has words.
fn status_lines(
    cards: Signal<Cards>,
    strings: Rc<Strings>,
) -> (impl IntoElement, impl IntoElement) {
    let lines = Rc::new(move || cards.with(|c| status(c, &strings)));
    let line = move |second: bool| {
        let lines = Rc::clone(&lines);
        move || {
            let (first, under) = lines();
            if second { under } else { first }
        }
    };
    let (first, second) = (line(false), line(true));
    let (has_first, has_second) = (first.clone(), second.clone());
    (
        when(move || !has_first().is_empty(), move || body(first.clone())),
        when(
            move || !has_second().is_empty(),
            move || muted(second.clone()),
        ),
    )
}

/// What the list says before or instead of its cards: the state's line and the one under it.
fn status(cards: &Cards, strings: &Strings) -> (String, String) {
    let one = |text| (strings.get(text), String::new());
    match cards.list {
        List::Offline => one(Text::ThreadsOffline),
        List::Failed => one(Text::ThreadsFailed),
        _ if cards.too_long => one(Text::ThreadSearchTooLong),
        List::Loading => one(Text::TasksLoading),
        // The pager's live line says it, so it's announced as well as shown.
        List::Narrow => Default::default(),
        List::Ready if !cards.groups.is_empty() || cards.hidden > 0 || elsewhere(cards) => {
            Default::default()
        }
        List::Ready => match &cards.searched {
            Some(words) => (strings.with_words(Text::TasksNoMatch, words), String::new()),
            None => (
                strings.get(Text::TasksNone),
                strings.get(Text::TasksNoneLine),
            ),
        },
    }
}

/// How a group's cards look: the panel's list, or a wide overview's column.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Face {
    List,
    Column,
}

/// Whether the window that is rendering is too short for Search to stay over the list.
fn short_host() -> impl Fn() -> bool + Copy + 'static {
    let height = host_height();
    let short = computed(move || height.get().is_some_and(|height| height < px(SHORT_HOST)));
    move || short.get()
}

/// The lines a closed card gives its last message in a host short for its text, beside one for its
/// title: two, or what the list's view holds. A focused card taller than the view doesn't scroll, so
/// the next one may never be mounted for Tab.
fn closed_lines() -> impl Fn() -> Option<u32> + Copy + 'static {
    let (height, short) = (host_height(), short_for_text());
    let lines = computed(move || {
        let height = height.get().filter(|_| short.get())?;
        // While Search stays over the list, its host is tall enough for both lines.
        let view = height - header_height() - px(2.0 * length(Size::PadPanel, 16.0));
        let line = length(Size::LeadingBody, 20.0) * font_scale();
        let left = view.0 - line - LINE_GAP;
        Some(if left >= 2.0 * line {
            2
        } else {
            u32::from(left >= line)
        })
    });
    move || lines.get()
}

/// A group's header and its cards, in `face`.
fn group_view<S: Fn(TasksInput) + Clone + 'static>(
    item: ReadSignal<(Group, Vec<Card>)>,
    (state, send): (TasksState, S),
    strings: &Rc<Strings>,
    face: Face,
) -> impl IntoElement + use<S> {
    let hide = send.clone();
    let hide_label = strings.get(Text::TasksHideSleeping);
    let group = item.with_untracked(|(group, _)| *group);
    // A sleeping search hit shows while Sleeping is hidden; Hide shows only for the choice.
    let hidable = move || {
        group == Group::Sleeping
            && state
                .cards
                .with(|c| c.sleeping == Sleeping::Shown && c.searched.is_none())
    };
    let (name, one) = (
        strings.get(group_name(group)),
        strings.get(Text::TasksOneAtATime),
    );
    view()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .h(px(28.0))
                .child(mark(group))
                .child(
                    body(name)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || ink(group)),
                )
                .child(muted(move || {
                    state.cards.with(|c| c.tally.of(group).to_string())
                }))
                .child(view().flex_1())
                .child(when(hidable, move || {
                    let hide = hide.clone();
                    action_button(hide_label.clone(), Kind::Link, || false)
                        .on_press(move || hide(TasksInput::Sleeping(Sleeping::Hidden)))
                })),
        )
        .child(view().flex_col().gap(px(6.0)).child(each(
            move || item.with(|(_, cards)| cards.clone()),
            |card| card.id,
            {
                let strings = Rc::clone(strings);
                move |card, _| {
                    let (strings, send) = (Rc::clone(&strings), (state, send.clone()));
                    if face == Face::Column {
                        board::column_card(group, card, &strings, send).into_element()
                    } else {
                        card_view(group, card, strings, send).into_element()
                    }
                }
            },
        )))
        .child(when(
            move || group == Group::Working && item.with(|(_, cards)| !cards.is_empty()),
            move || caption(one.clone()),
        ))
}

/// A card: its mark, title and, on the right, a working task's phase or when it last moved; a task
/// that needs you or one that is done shows its last line under its title, a done one cut to a line
/// with an ellipsis so the title never gives way to it. Pressing a Needs you card opens its reply
/// field; pressing any other card opens its task.
fn card_view(
    group: Group,
    card: ReadSignal<Card>,
    strings: Rc<Strings>,
    (state, send): (TasksState, impl Fn(TasksInput) + Clone + 'static),
) -> impl IntoElement {
    let id = card.with_untracked(|card| card.id);
    let closed_lines = closed_lines();
    let pending = move || card.with(|card| card.pending);
    let open = move || group == Group::NeedsYou && state.answering.get() == Some(id);
    // An open card shows its every word.
    let cut = move || closed_lines().filter(|_| !open());
    // The overview hands the focus a closing reply held to the tab.
    let part = use_context::<Reply>().map_or_else(element_ref, |Reply(part)| part);
    let (replied, named) = (Rc::clone(&strings), Rc::clone(&strings));
    let notice = notice_line(state, id, &strings, Face::List);
    let opens = send.clone();
    let aside = move || {
        let shown_ms = state.cards.with(|c| c.shown_ms);
        card.with(|card| {
            let line = Some(line_of(card, &strings)).filter(|line| !line.is_empty());
            match group {
                Group::Working => line,
                Group::NeedsYou | Group::Done | Group::Earlier | Group::Sleeping => None,
            }
            .unwrap_or_else(|| time(&strings, card.moved_ms, shown_ms))
        })
    };
    let last_line = move || {
        card.with(|card| match &card.line {
            Some(CardLine::Said(said)) => said.clone(),
            _ => String::new(),
        })
    };
    let under = group == Group::NeedsYou || group == Group::Done;
    let aside = Rc::new(aside);
    let said = Rc::clone(&aside);
    let lines = view()
        .flex_col()
        .gap(px(LINE_GAP))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(mark(group))
                .child(
                    body(move || card.with(|card| card.title.clone()))
                        .flex_1()
                        .number_of_lines(move || u32::from(cut().is_some()))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(caption(move || aside()).text_color(muted_on_card)),
        )
        .child(when(
            move || under && !last_line().is_empty() && cut() != Some(0),
            move || {
                let line = body(last_line).text_color(muted_on_card).pl(px(24.0));
                if group == Group::Done {
                    line.truncate()
                } else {
                    line.number_of_lines(move || cut().unwrap_or(0))
                }
            },
        ));
    let head = button()
        .accessibility_label(move || {
            let title = card.with(|card| card.title.clone());
            let line = if let Some(text) = edits::pending_text(pending()) {
                named.get(text)
            } else if group == Group::NeedsYou || (group == Group::Done && !last_line().is_empty())
            {
                last_line()
            } else {
                said()
            };
            Some(named.task_card(&title, group_name(group), &line).into())
        })
        .rounded(px(8.0))
        .disabled(move || pending() == Pending::Deleting)
        .pressable(clear, || theme().foreground);
    let head = if group == Group::NeedsYou {
        head.expanded(move || Some(open()))
            .on_press(move || state.toggle(id))
    } else {
        head.on_press(move || opens(TasksInput::Open(Open::Task(id))))
    }
    .child(lines);
    view()
        .flex_col()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(12.0))
        .bg(|| theme().card)
        .border_1()
        .border_color(move || {
            if group == Group::NeedsYou {
                ink(group).opacity(0.5)
            } else {
                theme().card
            }
        })
        .child(head)
        .child(edits::pending_line(state, id, pending, Face::List))
        .child(when(open, move || {
            reply(state, card, &replied, send.clone(), part)
        }))
        .child(notice)
}

/// Why `thread`'s last reply wasn't sent, under its card whether or not its field is open. It is
/// mounted empty and with no height until then: a reader is told of a text that changes, not of a new
/// one.
fn notice_line(
    state: TasksState,
    thread: ThreadId,
    strings: &Rc<Strings>,
    face: Face,
) -> impl IntoElement + use<> {
    let strings = Rc::clone(strings);
    let said = move || {
        state.notices.with(|all| {
            (all.iter().find(|(on, ..)| *on == thread)).map(|(_, text, reason)| (*text, *reason))
        })
    };
    let line =
        caption(move || said().map_or_default(|(text, reason)| kept_line(&strings, text, reason)))
            .pl(px(24.0))
            .accessibility_live_region(|| LiveRegion::Polite)
            .text_color(move || {
                let t = theme();
                match face {
                    Face::List => inked(t.destructive, t.foreground, 0.3),
                    Face::Column => t.destructive,
                }
            });
    view()
        .overflow_hidden()
        .h(move || {
            if said().is_some() {
                Length::Auto
            } else {
                px(0.0).into()
            }
        })
        .child(line)
}

/// The custody editor of `thread`'s reply field, sending what it tells the pump as the card's.
/// It enters the task's slot under custody's projection, again under a new one, and leaves with
/// the field.
fn card_editor(
    editors: Editors,
    cards: Signal<Cards>,
    thread: ThreadId,
    send: impl Fn(TasksInput) + 'static,
) -> BoxEditor {
    let editor = BoxEditor::card(editors);
    editor.connect(move |input| {
        if let compose::Input::Box(input) = input {
            send(TasksInput::Card(thread, input));
        }
    });
    effect(move || {
        let pane = cards.with(|c| c.reply_pane);
        untracked(|| editor.follow(pane.map(|pane| (SlotKey::Task(thread), pane))));
    });
    cleanup(move || editor.unmount());
    editor
}

/// A Needs you card's reply field, focused as it opens: a custody editor on the card's task, so
/// its words are that task's draft. Enter or Send sends them to the task, and its card says why
/// a reply wasn't sent. One that would stop another task's run asks the box's question
/// first, whose Not now takes the focus and whose answer leaves the words.
fn reply<S: Fn(TasksInput) + Clone + 'static>(
    state: TasksState,
    card: ReadSignal<Card>,
    strings: &Rc<Strings>,
    send: S,
    part: ElementRef,
) -> impl IntoElement + use<S> {
    let TasksState { cards, editors, .. } = state;
    let thread = card.with_untracked(|card| card.id);
    let words = Rc::clone(strings);
    let hint = computed(move || card.with(|card| words.with_task(Text::TasksReply, &card.title)));
    let editor = card_editor(editors, cards, thread, send.clone());
    let draft = editor.draft;
    let writes = move || editor.phase.get() == Writing::Writes;
    let sendable = move || {
        state.answering.get() == Some(thread)
            && writes()
            && draft.with(|words| !words.trim().is_empty())
            && cards.with(|c| c.asking.is_none())
    };
    let press = move || {
        if sendable() {
            editor.press(Seen::default());
        }
    };
    let opened = send;
    let open_label = strings.get(Text::TasksOpenTask);
    let field = element_ref();
    drop(request_animation_frame(move |_| field.focus()));
    let escape = use_context::<focus::Escape>();
    view()
        .element_ref(&part)
        .flex_col()
        .gap(px(4.0))
        .pt(px(8.0))
        .pl(px(24.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .pr(px(6.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(|| theme().primary)
                .bg(|| theme().secondary)
                .child(
                    editor
                        .bind(
                            text_input(),
                            move || {
                                state.unsay(|(on, ..)| *on == thread);
                                if cards.with_untracked(|c| {
                                    c.asking.as_ref().is_some_and(|q| q.thread == thread)
                                }) {
                                    editor.not_now(None);
                                }
                            },
                            move || {
                                if state.answering.get_untracked() == Some(thread) {
                                    state.answering.set(None);
                                }
                            },
                        )
                        .element_ref(&field)
                        .label(move || SharedString::from(hint.get()))
                        .placeholder(move || hint.get())
                        // Read-only only while a key would reach no draft (`BoxEditor::hears`).
                        .readonly(move || !editor.hears())
                        .submit_behavior(SubmitBehavior::Submit)
                        .on_stamped_submit(move |edit: &StampedEdit| {
                            if sendable() {
                                editor.submitted(edit.stamp, Seen::default());
                            }
                        })
                        .on_key_press(move |key: &str| {
                            if key == "Escape"
                                && let Some(focus::Escape(escape)) = &escape
                            {
                                escape();
                            }
                        })
                        .flex_1()
                        .h(px(40.0))
                        .px(px(12.0))
                        .text_size(|| px(length(Size::TextBody, 14.0)))
                        .line_height(|| px(length(Size::LeadingBody, 20.0))),
                )
                .child(
                    compact(strings.get(Text::MessageSend), Kind::Primary, move || {
                        !sendable()
                    })
                    // Refused, it hands the focus back to the field, as the box's Send does.
                    .on_press(move || {
                        press();
                        field.focus();
                    }),
                ),
        )
        .child(answers(editor, field, press))
        .child(reminder(editor))
        .child(question(cards, thread, editor, field))
        .child(view().flex_row().child(action(
            open_label,
            Kind::Link,
            || false,
            move || opened(TasksInput::Open(Open::Task(thread))),
        )))
}

/// The line under a reply whose words were for the model on this computer (`BoxEditor::reminded`).
fn reminder(editor: BoxEditor) -> impl IntoElement {
    when(
        move || editor.reminded().is_some(),
        move || {
            caption(move || editor.reminded().unwrap_or_default())
                .accessibility_live_region(|| LiveRegion::Polite)
                .text_color(|| {
                    let t = theme();
                    inked(t.destructive, t.foreground, 0.3)
                })
        },
    )
}

/// The box's one-task question under `thread`'s reply, open while that reply would stop another
/// task's run: Not now takes the focus as it opens, and the reply field gets it back as it closes.
/// The field closing on it answers Not now, so the pump never keeps a question no card shows.
fn question(
    cards: Signal<Cards>,
    thread: ThreadId,
    editor: BoxEditor,
    field: ElementRef,
) -> impl IntoElement {
    let asked =
        computed(move || cards.with(|c| c.asking.as_ref().is_some_and(|q| q.thread == thread)));
    let not_now = element_ref();
    let was = stored(false);
    effect(move || {
        let open = asked.get();
        if was.replace(open) != open && open {
            drop(request_animation_frame(move |_| not_now.focus()));
        }
    });
    // Closing with the focus in the question gives it back to the field; elsewhere it stays.
    let row = element_ref();
    keep_focus(row, move || asked.get(), move || field.focus());
    when(asked, move || {
        cleanup(move || editor.not_now(None));
        replace_question(
            move || cards.with(|c| c.asking.as_ref().and_then(|q| q.working.clone())),
            || false,
            not_now,
            move || editor.not_now(None),
            move || editor.confirm(None),
        )
        .element_ref(&row)
    })
}

/// A card's line: a working task's phase, or the first line of its last message; empty for none.
fn line_of(card: &Card, strings: &Strings) -> String {
    match &card.line {
        Some(CardLine::Phase(Phase::Thinking)) => strings.get(Text::TasksThinking),
        Some(CardLine::Phase(_)) => strings.get(Text::TasksAnswering),
        Some(CardLine::Said(said)) => said.clone(),
        None => String::new(),
    }
}

fn caption(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    text(content)
        .text_size(|| px(length(Size::TextCaption, 12.0)))
        .line_height(|| px(length(Size::LeadingCaption, 16.0)))
        .text_color(|| theme().muted_foreground)
}

// shortcut: a card's time is read as the overview changes or the tab is entered, not on a timer;
// a clock tick comes if a card left open for hours shows a stale time.
fn time(strings: &Strings, moved_ms: i64, shown_ms: i64) -> String {
    let (text, count) = match ago(moved_ms, shown_ms) {
        Ago::Now => return strings.get(Text::TasksAgoNow),
        Ago::Minutes(n) => (Text::TasksAgoMinutes, n),
        Ago::Hours(n) => (Text::TasksAgoHours, n),
        Ago::Days(n) => (Text::TasksAgoDays, n),
        Ago::Weeks(n) => (Text::TasksAgoWeeks, n),
    };
    strings.counted(text, count)
}

/// A state's label colour, also used for marks other than the sleeping crescent.
fn ink(group: Group) -> AdaptiveColor {
    let theme = theme();
    let tone = |tone: Tone, fallback| theme.color(tone.token()).unwrap_or(fallback);
    match group {
        Group::NeedsYou => tone(Tone::Attention, theme.destructive),
        Group::Working => tone(Tone::Info, theme.primary),
        Group::Done => theme.primary,
        Group::Earlier | Group::Sleeping => theme.muted_foreground,
    }
}

/// The mark of the group `group` reads, keyed by it so a change draws the new group's.
fn mark_of(group: impl Fn() -> Option<Group> + 'static) -> impl IntoElement {
    each(
        move || Vec::from_iter(group()),
        |group| *group,
        |group, _| mark(group.with_untracked(|group| *group)),
    )
}

/// A state's mark, a shape as well as a colour: a ringed dot, a dot, a tick, a crescent, or room
/// for one under Earlier.
fn mark(group: Group) -> impl IntoElement {
    let slot = view()
        .size(px(14.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .accessibility_elements_hidden(true);
    let glyph = |glyph: &'static str, ink: fn() -> AdaptiveColor| {
        text(glyph)
            .text_size(px(12.0))
            .line_height(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
    };
    match group {
        Group::NeedsYou => slot.child(dot(group, 10.0)),
        Group::Working => slot
            .rounded(px(7.0))
            .border_2()
            .border_color(move || ink(group).opacity(0.35))
            .child(dot(group, 6.0)),
        Group::Done => slot.child(glyph("\u{2713}", || ink(Group::Done))),
        Group::Sleeping => slot.child(glyph("\u{263E}", || {
            let theme = theme();
            theme
                .color(Tone::SubtleForeground.token())
                .unwrap_or(theme.muted_foreground)
        })),
        Group::Earlier => slot,
    }
}

fn dot(group: Group, size: f32) -> impl IntoElement {
    view()
        .size(px(size))
        .rounded(px(size / 2.0))
        .bg(move || ink(group))
}

#[path = "tasks_view/board.rs"]
mod board;
#[path = "tasks_view/pager.rs"]
mod pager;
pub(crate) use board::sidebar;

#[path = "tasks_view/reader.rs"]
mod reader;

#[path = "tasks_view/stopped.rs"]
mod stopped;
pub(crate) use stopped::stopped_line;

#[path = "tasks_view/edits.rs"]
mod edits;
pub(crate) use edits::delete_question;

#[cfg(test)]
#[path = "tasks_view/board_tests.rs"]
mod board_tests;
#[cfg(test)]
#[path = "tasks_view/edits_tests.rs"]
mod edits_tests;
#[cfg(test)]
#[path = "tasks_view/focus_tests.rs"]
mod focus_tests;
#[cfg(test)]
#[path = "tasks_view/tests.rs"]
mod tests;
