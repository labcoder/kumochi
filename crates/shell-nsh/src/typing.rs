//! The transparent Chat content above the dock's glass. Its message box is an input custody
//! editor ([`crate::platform::box_editor`]): it writes once custody hands it its slot, and its
//! presses carry the source they were made at.

use std::rc::Rc;

use crate::platform::attach_view::{Attaching, image_row, picture_button, send_off};
use crate::platform::box_editor::{BoxEditor, Phase, answers};
use crate::platform::chat_view;
use crate::platform::screen_view::screen_button;
use crate::platform::shell::chat::compose::{
    self, Composer, Said, Trailing, and_picture, kept_line,
};
use crate::ui::{
    button::{COMPACT_ICON, Kind, action_button, compact, compact_height},
    control::{Pressable, RING_REACH, clear, focus_ring},
    focus::keep_focus,
    keycap::keycap,
    motion::{ComposerFrame, LIGHT_MS},
    picker,
    text::{before_buttons, body, caption, muted_on_card, note},
    theme::{Size, Tone, length, text_input},
};
use crate::words::catalog;
use kumochi_shell_core::custody::Why;
use kumochi_shell_core::link::InputFence;
use kumochi_shell_core::presence::navigation::{Intent, Navigation};
use kumochi_shell_core::presence::wanted::Tab;
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{tab, tabs, theme};
use nsh_core::desktop::{WindowAttributes, WindowFrameStyle};
use nsh_core::element::desktop::{WindowRef, current_window};
use nsh_core::element::{
    Accessible, ComponentBuilder, Element, ElementRef, FontWeight, Interactive, IntoElement,
    IntoElements, Memo, ParentElement, SharedString, Signal, Stored, Styled, View, after_render,
    cleanup, computed, dynamic, effect, element_ref, font_scale, px, reduce_motion,
    request_animation_frame, scroll, signal, stored, text, untracked, view, watch_scroll, when,
};
use nsh_core::geometry::{Length, Points, point, relative};
use nsh_core::keymap::{Key, Keystroke, Modifiers};
use nsh_core::overlay::Placement;
use nsh_core::{
    KeyCapture, KeyEvent, LiveRegion, PressEvent, RevealOptions, StampedEdit, SubmitBehavior,
};

/// The overlay owns the one glass. The text window contributes no backdrop, shadow or chrome.
pub(crate) fn panel_window_attributes() -> WindowAttributes {
    let mut attrs = WindowAttributes::default();
    attrs.transparent = Some(true);
    attrs.shadow = Some(false);
    attrs.frame = Some(WindowFrameStyle::None);
    attrs.closable = Some(false);
    attrs.resizable = Some(false);
    attrs.movable = Some(false);
    attrs
}

pub(crate) fn composer_layer(
    frame: impl Fn() -> Option<ComposerFrame> + 'static,
    content: impl IntoElement,
) -> impl IntoElement {
    // shortcut: the clip is local to the field's frame until glass and editor share a presentation.
    let frame = computed(frame);
    view()
        .absolute()
        .overflow_hidden()
        .style_with(move |s| {
            let Some(f) = frame.get() else {
                return s.opacity(0.0);
            };
            let [x, y, width, height, radius] = f.glass;
            s.left(px(x - f.panel[0]))
                .top(px(y - f.panel[1]))
                .w(px(width))
                .h(px(height))
                .rounded(px(radius))
                .opacity(f.opacity)
        })
        .child(
            view()
                .absolute()
                .style_with(move |s| {
                    let Some(f) = frame.get() else { return s };
                    let [x, y, width, height, _] = f.panel;
                    s.left(px(x - f.glass[0]))
                        .top(px(y - f.glass[1]))
                        .w(px(width))
                        .h(px(height))
                })
                .child(content),
        )
}

/// The Chat, Tasks and Settings tabs as one switch.
fn section_tabs(
    navigation: Signal<Navigation>,
    admitted: Signal<bool>,
    refs: [ElementRef; 3],
    (needs_you, tasks_count): (
        impl Fn() -> bool + Copy + 'static,
        impl Fn() -> u32 + Copy + 'static,
    ),
    choose: impl Fn(Tab, Intent) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    TABS.into_iter().zip(refs).fold(
        tabs()
            .orientation(Some(nsh_core::geometry::Axis::Horizontal))
            .accessibility_label(Some(strings.get(Text::PanelSections).into()))
            .indicator_class(Some("inset-y-[3px] rounded-[9px] bg-accent".into()))
            .flex_row()
            .p(px(3.0))
            .rounded(px(12.0))
            .bg(|| theme().muted),
        |list, ((shown, label), control)| {
            let name = strings.get(label);
            let keyed = choose.clone();
            let pointed = choose.clone();
            let selected = move || navigation.get().tab() == shown;
            let marked = move || shown == Tab::Settings && needs_you();
            let counted = move || {
                if shown == Tab::Tasks {
                    tasks_count()
                } else {
                    0
                }
            };
            list.child(
                tab()
                    .element_ref(&control)
                    .selected(selected)
                    .focusable(move || selected() && admitted.get())
                    .rounded(px(9.0))
                    .pressable(clear, move || {
                        if selected() {
                            clear()
                        } else {
                            theme().foreground
                        }
                    })
                    .disabled(move || !admitted.get())
                    .accessibility_label(tab_name(name.clone(), &strings, (marked, counted)))
                    // A key or a reader: moving onto another tab roves, the selected one activates.
                    // shortcut: a reader's invoke of an unselected tab counts as a rove, until the
                    // pin tells a reader's activation from an arrow's.
                    .on_press(move || {
                        let intent = if navigation.get_untracked().tab() == shown {
                            Intent::Activated
                        } else {
                            Intent::Roved
                        };
                        keyed(shown, intent);
                    })
                    .child(tab_face(
                        name,
                        selected,
                        (marked, counted),
                        shown,
                        move |e: &PressEvent| {
                            if admitted.get_untracked() && e.clicks > 0 {
                                pointed(shown, Intent::Activated);
                            }
                        },
                    )),
            )
        },
    )
}

/// The room between a tab's word and what follows it.
const GAP: f32 = 6.0;

/// The widest count's place above default text: "99+" in the chip's text, with its padding.
fn count_width() -> f32 {
    10.0 + 22.0 * font_scale()
}

/// What a tab shows: its label, the attention dot and, on Tasks, the count.
fn tab_face(
    name: String,
    selected: impl Fn() -> bool + 'static,
    (marked, counted): (
        impl Fn() -> bool + Copy + 'static,
        impl Fn() -> u32 + Copy + 'static,
    ),
    shown: Tab,
    press: impl Fn(&PressEvent) + 'static,
) -> impl IntoElement {
    view()
        .relative()
        .flex_row()
        .gap(px(GAP))
        .min_h(px(30.0))
        // Tighter above default text, so Kumo's place and the tabs still share the first row. While
        // no count shows, its place is split around the word, which stays in the middle.
        .px(move || {
            if font_scale() <= 1.0 {
                return px(12.0);
            }
            let empty = shown == Tab::Tasks && counted() == 0;
            px(8.0
                + if empty {
                    0.5 * GAP + 0.5 * count_width()
                } else {
                    0.0
                })
        })
        .items_center()
        .justify_center()
        .focusable(false)
        .accessibility_elements_hidden(true)
        // A pointer press lands here, before the tab list sees it.
        .on_press(press)
        .child(
            text(name)
                .text_size(px(14.0))
                .line_height(px(20.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if selected() {
                        theme().foreground
                    } else {
                        muted_on_card()
                    }
                }),
        )
        .child(when(marked, attention_dot))
        .children((shown == Tab::Tasks).then(|| count_slot(counted)))
}

/// The count's place, none until there is one. Above default text it is as wide as the widest count,
/// and the tab keeps that width without one, so a count never moves the other tabs or the host's
/// button.
fn count_slot(count: impl Fn() -> u32 + Copy + 'static) -> impl IntoElement {
    view()
        .items_center()
        .style_with(move |s| {
            if count() == 0 {
                s.hidden()
            } else if font_scale() > 1.0 {
                s.w(px(count_width()))
            } else {
                s
            }
        })
        .child(when(move || count() > 0, move || count_chip(count)))
}

/// The height from which a host has room for a second row under its header's first, at default text.
const TALL: f32 = 240.0;
const HEADER_GAP: f32 = 12.0;
pub(crate) const ICON_GAP: f32 = 8.0;

/// What stands at the end of a host's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EndShows {
    /// A tall host: the pop-out's button in words, the panel's as its icon. The panel's Dismiss
    /// one… has a row of its own.
    Words,
    /// Icons in a short panel: Dismiss one…, then the host's button.
    BothIcons,
    DismissIcon,
    WindowIcon,
    Nothing,
}

/// How tall the window that is rendering is, once it says.
pub(crate) fn host_height() -> Memo<Option<Points>> {
    let window = current_window();
    computed(move || window.state().map(|state| state.content_bounds.size.height))
}

/// The end of the header, by the size of the window it is in. The app's `window()` is another
/// window's.
#[derive(Clone, Copy)]
pub(crate) struct HeaderEnd {
    /// How wide Kumo's place and the tabs are.
    lead: Signal<f32>,
    tall: Memo<bool>,
    /// Whether the host's button keeps its words, as the pop-out's does.
    worded: bool,
    pub(crate) shows: Memo<EndShows>,
}

impl HeaderEnd {
    /// For the window that is rendering.
    pub(crate) fn mounted() -> Self {
        let window = current_window();
        let content = computed(move || window.state().map(|state| state.content_bounds.size));
        let tall = computed(move || {
            content
                .get()
                .is_none_or(|size| size.height >= px(TALL * font_scale()))
        });
        let lead = signal(f32::INFINITY);
        let shows = computed(move || {
            let Some(size) = content.get().filter(|_| !tall.get()) else {
                return EndShows::Words;
            };
            let room = size.width.0 - 2.0 * header_side().0 - lead.get() - HEADER_GAP;
            // shortcut: the tabs leave no room for an icon in a panel under about 335 points wide
            // (410 at 150% text), so nothing there dismisses one drawing alone. The tray menu has
            // the host's button.
            if room >= 2.0 * COMPACT_ICON + ICON_GAP {
                EndShows::BothIcons
            } else if room >= COMPACT_ICON {
                EndShows::DismissIcon
            } else {
                EndShows::Nothing
            }
        });
        Self {
            lead,
            tall,
            worded: false,
            shows,
        }
    }

    pub(crate) fn with_dismissal(self, available: impl Fn() -> bool + 'static) -> Self {
        Self {
            shows: computed(move || match self.shows.get() {
                EndShows::BothIcons | EndShows::DismissIcon if !available() => EndShows::WindowIcon,
                shows => shows,
            }),
            ..self
        }
    }

    /// For a host whose button keeps its words at any height, on a second row where they need one.
    pub(crate) fn in_words(self) -> Self {
        Self {
            tall: computed(|| true),
            worded: true,
            shows: computed(|| EndShows::Words),
            ..self
        }
    }

    pub(crate) fn icons(self) -> bool {
        self.shows.get() != EndShows::Words
    }
}

/// The panel's header: Kumo's place (the overlay draws him there), the Chat, Tasks and Settings
/// tabs as one switch, and Kumo's state word. Its tabs take no input until `admitted`, so nothing
/// can take the focus from the field before the opening is confirmed in front.
pub(crate) fn header(
    navigation: Signal<Navigation>,
    admitted: Signal<bool>,
    refs: [ElementRef; 3],
    word: impl Fn() -> Option<(String, Option<SharedString>)> + 'static,
    (needs_you, tasks_count): (
        impl Fn() -> bool + Copy + 'static,
        impl Fn() -> u32 + Copy + 'static,
    ),
    choose: impl Fn(Tab, Intent) + Clone + 'static,
    (leading, status, dismiss, action, end): (
        impl IntoElement,
        View,
        Option<View>,
        impl IntoElement,
        HeaderEnd,
    ),
) -> impl IntoElement {
    let word = computed(word);
    // Reserve eight em even when quiet so a change of state
    // never moves the button. A short dock keeps that room for the draft and its notices.
    let short = short_for_text();
    let status = status
        .flex_1()
        .min_w(move || {
            if !end.worded && font_scale() > 1.0 && !short.get() {
                px(8.0 * 12.0 * font_scale())
            } else {
                px(0.0)
            }
        })
        .self_stretch()
        .relative()
        .child(
            view()
                .absolute()
                .top(px(0.0))
                .bottom(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .flex_row()
                .items_center()
                // The icons' room counts no gap, so the word keeps its own.
                .style_with(move |s| if end.icons() { s.pe(px(HEADER_GAP)) } else { s })
                .child(
                    text(move || word.get().map_or_default(|(visible, _)| visible))
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .truncate()
                        .optional_label(move || word.with(|w| w.as_ref()?.1.clone()))
                        .accessibility_live_region(|| LiveRegion::Polite)
                        .text_size(px(12.0))
                        .line_height(px(16.0))
                        .text_color(|| theme().muted_foreground),
                ),
        );
    view()
        .flex_row()
        // A host too short for two rows (`TALL`) keeps one. So does a worded button at default
        // text, so a first waiting task never adds a row; a window too narrow for it clips it.
        // shortcut: the panel's icon wraps at default text too, where the tabs leave it no room
        // (under about 377 points wide); up to 24 points wider, a first waiting task moves it down.
        // Keep the count's place at default text if such docks turn up.
        .style_with(move |s| {
            if end.tall.get() && (font_scale() > 1.0 || !end.worded) {
                s.flex_wrap()
            } else {
                s
            }
        })
        .items_center()
        .gap_x(px(HEADER_GAP))
        .min_h(header_height)
        .flex_shrink_0()
        .px(header_side)
        // Two items, so there is never a third row: Kumo's place with the tabs, then the word
        // with the button. The first holds its row at the header's height, where the overlay
        // draws Kumo.
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                // A header that isn't laid out, as under the picker, keeps its last width.
                .on_layout(move |frame: &nsh_core::Bounds<nsh_core::Points>| {
                    if frame.size.width > px(0.0) {
                        end.lead.set(frame.size.width.0);
                    }
                })
                .child(view().h(header_height).justify_center().child(leading))
                .child(section_tabs(
                    navigation,
                    admitted,
                    refs,
                    (needs_you, tasks_count),
                    choose,
                )),
        )
        .child(
            view()
                .flex_grow(1.0)
                .min_h(px(44.0))
                .self_stretch()
                .flex_row()
                .items_center()
                .style_with(move |s| {
                    if end.icons() {
                        s
                    } else {
                        s.gap(px(HEADER_GAP))
                    }
                })
                .child(status)
                .children(dismiss)
                .child(action),
        )
}

/// A tab's accessible name: its label, or what its mark says with it.
fn tab_name(
    label: String,
    strings: &Rc<Strings>,
    (marked, counted): (impl Fn() -> bool + 'static, impl Fn() -> u32 + 'static),
) -> impl Fn() -> Option<SharedString> + 'static {
    let (attention, strings) = (strings.get(Text::ConnectionNeedsYou), Rc::clone(strings));
    move || {
        Some(
            match counted() {
                _ if marked() => attention.clone(),
                0 => label.clone(),
                count => strings.counted(Text::TasksNeedYou, count),
            }
            .into(),
        )
    }
}

/// The Tasks tab's count of tasks that need you; none shows no chip. Its circle grows with the
/// digits and stays shorter than the tab's word, so the row does not grow for it.
fn count_chip(count: impl Fn() -> u32 + Copy + 'static) -> impl IntoElement {
    view()
        .h(|| px(18.0 * font_scale()))
        .min_w(|| px(18.0 * font_scale()))
        // Above default text "99+" needs some of its sides to stay on one line in its place.
        .px(move || {
            px(if font_scale() > 1.0 && count() > 99 {
                3.0
            } else {
                5.0
            })
        })
        .rounded(|| px(9.0 * font_scale()))
        .items_center()
        .justify_center()
        .bg(|| {
            theme()
                .color(Tone::Attention.token())
                .unwrap_or(theme().destructive)
        })
        .accessibility_elements_hidden(true)
        .child(
            text(move || match count() {
                100.. => "99+".into(),
                few => few.to_string(),
            })
            .text_size(px(12.0))
            .line_height(px(16.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(|| {
                theme()
                    .color(Tone::AttentionForeground.token())
                    .unwrap_or(theme().background)
            }),
        )
}

fn attention_dot() -> impl IntoElement {
    view()
        .absolute()
        .top(px(4.0))
        .right(px(4.0))
        .size(px(6.0))
        .rounded(px(3.0))
        .bg(|| {
            theme()
                .color(Tone::Attention.token())
                .unwrap_or(theme().destructive)
        })
}

const TABS: [(Tab, Text); 3] = [
    (Tab::Chat, Text::PanelChat),
    (Tab::Tasks, Text::Threads),
    (Tab::Settings, Text::Settings),
];

/// The room at each side of the header and of the row under it.
pub(crate) fn header_side() -> nsh_core::Points {
    px(theme().number(Size::PadPanel.token()).unwrap_or(16.0))
}

pub(crate) fn header_height() -> nsh_core::Points {
    px(theme().number(Size::Header.token()).unwrap_or(60.0))
}

pub(crate) fn tab_ref(refs: [ElementRef; 3], tab: Tab) -> Option<ElementRef> {
    TABS.into_iter()
        .zip(refs)
        .find(|((t, _), _)| *t == tab)
        .map(|(_, control)| control)
}

/// Focuses the message box once the next display frame's update has rendered: a move to another
/// address makes the field again then (`field`), and a focus asked of the field it takes down
/// would go with it.
pub(crate) fn focus_box(field: ElementRef) {
    drop(request_animation_frame(move |_| {
        after_render(move || field.focus());
    }));
}

pub(crate) fn focus_tab(refs: [ElementRef; 3], tab: Tab) {
    if let Some(control) = tab_ref(refs, tab) {
        control.focus();
    }
}

/// The message box's state: this host's editor, the pump's projection and the one refusal the
/// core picked for the last send.
#[derive(Clone, Copy)]
pub(crate) struct BoxState {
    pub(crate) editor: BoxEditor,
    pub(crate) admitted: Signal<bool>,
    pub(crate) composer: Signal<Composer>,
    pub(crate) refusal: Memo<Option<Text>>,
    /// Advances when the box addresses another conversation: the box leaves, and at the next
    /// display frame the field is made again and the box enters, so every key the old field hears
    /// before it goes is late words for the draft it left.
    pub(crate) seat: Memo<u64>,
    /// The box's name and placeholder: who it addresses.
    pub(crate) hint: Memo<String>,
    pub(crate) presses: Stored<Presses>,
    /// What the image's row takes of the box, which keeps room for it above the words.
    pub(crate) image_height: Signal<Points>,
}

impl BoxState {
    /// The box's least height: its picture's row, a line of words and row two.
    fn composer_min(&self) -> Points {
        self.image_height.get() + field_min() + compact_height() + px(ACTION_GAP_MIN + 2.0)
    }

    fn minimum_room(&self) -> Points {
        self.composer_min() + px(2.0 * RING_REACH)
    }

    fn checking_history(self) -> Signal<bool> {
        use kumochi_shell_core::custody::SlotKey;
        let unknown = computed(move || {
            self.composer.with(|c| {
                let (slot, _) = c.slot?;
                (c.held == Some(Why::DeliveryUnknown) && !matches!(slot, SlotKey::New(_)))
                    .then_some(slot)
            })
        });
        let checking = signal(false);
        effect(move || checking.set(unknown.get().is_some()));
        checking
    }
}

/// What a box's presses use on their way to the pump.
#[derive(Default)]
pub(crate) struct Presses {
    /// Revokes the hold a box's Stop was pressed for, as it is pressed.
    pub(crate) fence: Option<InputFence>,
    /// The window the picture button was last pressed in, until its file window opens over it.
    pub(crate) over: Option<WindowRef>,
}

#[cfg(test)]
impl BoxState {
    /// An online box with no question or refusal, already writing `draft`.
    pub(crate) fn fixture(draft: &str, admitted: Signal<bool>) -> Self {
        use kumochi_shell_core::custody::{Custody, EditorId, Entered, Field, Host, SlotKey};

        let mut custody = Custody::default();
        let pane = custody.pane();
        let Entered::Took { write, .. } =
            custody.enter(EditorId(1), Host(0), Field::Box, SlotKey::Kumo, pane)
        else {
            unreachable!("a first box takes Kumo's slot");
        };
        let at = kumochi_shell_core::custody::Source {
            editor: write.editor,
            basis: write.generation,
            edits: 0,
        };
        Self {
            editor: BoxEditor::fixture(draft, at),
            admitted,
            composer: nsh_core::element::signal(Composer {
                online: true,
                ..Composer::default()
            }),
            refusal: computed(|| None),
            seat: computed(|| 0),
            hint: computed(|| catalog().get(Text::MessageHint)),
            presses: stored(Presses::default()),
            image_height: signal(px(0.0)),
        }
    }
}

/// What the box reports: committed edits, the field's focus, Esc, and the sends it asks for.
pub(crate) struct BoxEvents<C, F, D, S> {
    pub(crate) changed: C,
    pub(crate) focused: F,
    pub(crate) dismiss: D,
    pub(crate) compose: S,
}

const FIELD_PAD: f32 = 12.0;
/// Six default-size lines and the field's padding: past that the text scrolls inside.
const FIELD_MAX: f32 = 6.0 * 20.0 + 2.0 * FIELD_PAD;
const ACTION_GAP_MIN: f32 = 2.0;
/// What the talk keys leave the model chip at 100% text; past it their names are cut.
const CHIP_MIN: f32 = 64.0;

/// The dock's height at default text where the display has room for it.
const FULL_HOST: f32 = 600.0;

/// Whether the window that is rendering is shorter than the dock is for its text size where the
/// display has the room. There the draft comes before a task's heading and the recovery card, and a
/// closed task card is cut.
pub(crate) fn short_for_text() -> Memo<bool> {
    let height = host_height();
    computed(move || {
        // Half a point under, since the dock's height is rounded to whole pixels.
        (height.get()).is_some_and(|height| height < px(FULL_HOST * font_scale() - 0.5))
    })
}

/// How a page with the message box under it shares a height too short for all of it. The place kept
/// for Dismiss one… closes first. Then the box and its rows come first, then three lines of the
/// conversation, then the draft in a short dock (`FULL_HOST`), then the whole recovery card, which
/// scrolls with the box where it doesn't fit, and once the draft took its room until that draft is
/// sent or cleared. The heading takes what they leave, with its name on one line, and scrolls away
/// for the rest.
#[derive(Clone, Copy)]
pub(crate) struct Room {
    height: Signal<Option<Points>>,
    /// What the box at its smallest and its rows leave, once laid out.
    spare: Memo<Option<Points>>,
    checking_history: Signal<bool>,
    /// What the question and the kept message over the refusal take, and the linked app under it.
    rows: [Signal<Points>; 2],
    /// The refusal's line, whose empty room shrinks away while nothing is `refused`.
    refusal: Signal<Points>,
    refused: Signal<bool>,
    /// The recovery card with its margins.
    card: Signal<Points>,
    /// What the conversation has under it: the whole card and Latest's slot, or room for that slot.
    under: Memo<Points>,
    /// The message box, as tall as its draft asks while a card waits out of view over it.
    plate: Signal<Points>,
    heading: Signal<Points>,
    tight: Signal<bool>,
    short_name: Signal<bool>,
    /// A recovery card is mounted.
    carded: Signal<bool>,
    /// The card's buttons, and whether one has the focus.
    pub(crate) moves: ElementRef,
    acting: Signal<bool>,
    /// A short dock's box holds a draft.
    drafting: Memo<bool>,
    shares_footer: Memo<bool>,
    /// The heading's name is being edited, so its new height scrolls nothing.
    naming: Memo<bool>,
    page: ElementRef,
}

impl Room {
    pub(crate) fn new(state: &BoxState, naming: impl Fn() -> bool + 'static) -> Self {
        let state = *state;
        let height = signal(None::<Points>);
        let rows = [signal(px(0.0)), signal(px(0.0))];
        let (refusal, refused) = (signal(px(0.0)), signal(false));
        let checking_history = state.checking_history();
        let spare = computed(move || {
            let said = if refused.get() {
                refusal.get()
            } else {
                px(0.0)
            };
            let rows = rows[0].get() + rows[1].get();
            let height = height.get()?;
            let left = height - state.minimum_room() - rows - said;
            if left < reading_min()
                && checking_history.get()
                && !refused.get()
                && state.composer.with(|c| c.online && c.asking.is_none())
            {
                let footer = rows.max(field_min() + px(2.0 * RING_REACH));
                return Some((height - footer).clamp(px(0.0), reading_min()));
            }
            Some(left.max(px(0.0)))
        });
        let (card, carded) = (signal(px(0.0)), signal(false));
        let under = computed(move || {
            if carded.get() {
                compact_height() + card.get()
            } else {
                own_slot_min()
            }
        });
        let short = short_for_text();
        let drafting =
            computed(move || short.get() && state.editor.draft.with(|draft| !draft.is_empty()));
        let (moves, acting) = (element_ref(), signal(false));
        moves.on_focus_in(move || acting.set(true));
        moves.on_focus_out(move || acting.set(false));
        // The draft took the card's room. It holds while the draft shrinks, so the card doesn't
        // come and go as someone types.
        let displaced = signal(false);
        let room = Self {
            height,
            spare,
            checking_history,
            rows,
            refusal,
            refused,
            card,
            under,
            plate: signal(px(0.0)),
            heading: signal(px(0.0)),
            tight: signal(false),
            short_name: signal(false),
            carded,
            moves,
            acting,
            drafting,
            shares_footer: computed(move || {
                displaced.get()
                    || (spare.get()).is_some_and(|spare| spare < reading_min() + under.get())
            }),
            naming: computed(naming),
            page: element_ref(),
        };
        effect(move || {
            if !carded.get() || !drafting.get() {
                displaced.set(false);
            } else if let Some(spare) = spare.get()
                && spare - (room.plate.get() - state.composer_min()) < reading_min() + under.get()
            {
                displaced.set(true);
            }
        });
        effect(move || {
            let (Some(all), Some(left)) = (room.spare.get(), room.beside_card()) else {
                return;
            };
            let line = length(Size::LeadingTitle, 26.0) * font_scale();
            // The name's row is never shorter than the buttons beside it.
            let cut = if room.short_name.get_untracked() {
                let buttons = compact_height().0;
                px((2.0 * line).max(buttons) - line.max(buttons))
            } else {
                px(0.0)
            };
            let page = room.heading.get() + cut + reading_min();
            room.short_name.set(page + room.latest() > left);
            let under = if room.carded.get() {
                room.under.get()
            } else {
                chat_view::latest_slot()
            };
            let closed = if room.tight.get_untracked() {
                compact_height()
            } else {
                px(0.0)
            };
            room.tight.set(page + under > all - closed);
        });
        room
    }

    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self::new(&BoxState::fixture("", signal(true)), || false)
    }

    /// Three lines beside the box, with Latest over the conversation's end.
    #[cfg(test)]
    pub(crate) fn fixture_short() -> Self {
        let state = BoxState::fixture("", signal(true));
        let room = Self::new(&state, || false);
        room.height
            .set(Some(state.minimum_room() + reading_min() + px(1.0)));
        room
    }

    /// Whether a recovery card has no room of its own, so it scrolls with the box.
    pub(crate) fn shares_footer(self) -> bool {
        self.shares_footer.get()
    }

    /// Whether the list leaves three lines clear above a Latest lying over it.
    pub(crate) fn clears_latest(self) -> bool {
        self.shares_footer() && self.spare.get().is_some_and(|left| left >= reading_min())
    }

    /// Whether the empty place kept for Dismiss one… closes.
    pub(crate) fn tight(self) -> bool {
        self.tight.get()
    }

    /// Whether the name is cut to one line.
    pub(crate) fn short_name(self) -> bool {
        self.short_name.get()
    }

    /// The least height the conversation's list takes.
    pub(crate) fn list_min(self) -> Points {
        self.spare
            .get()
            .map_or(px(0.0), |left| left.min(reading_min()))
    }

    pub(crate) fn show_heading(self) {
        self.page.scroll_to(point(px(0.0), px(0.0)), false);
    }

    fn beside_card(self) -> Option<Points> {
        let card = if self.carded.get() && !self.shares_footer() {
            self.under.get()
        } else {
            px(0.0)
        };
        Some((self.spare.get()? - card).max(px(0.0)))
    }

    /// Follows whether the recovery card is mounted: a new task's page never mounts one.
    pub(crate) fn follow_card(self, mounted: impl Fn() -> bool + 'static) {
        effect(move || self.carded.set(mounted()));
    }

    /// The recovery card's place over the box, which tells the page its height.
    pub(crate) fn card(self, card: impl IntoElement) -> View {
        measured(self.card).child(card)
    }

    /// What the footer holds over the question and the notices.
    fn over_rows(self) -> Points {
        if self.carded.get() {
            self.card.get()
        } else {
            px(0.0)
        }
    }

    /// Latest's slot, which the card holds while it shows.
    fn latest(self) -> Points {
        if self.carded.get() || self.shares_footer() {
            px(0.0)
        } else {
            chat_view::latest_slot()
        }
    }

    /// What the heading and the conversation keep of `left` however long the draft is.
    fn page_floor(self, left: Points) -> Points {
        left.min(self.heading.get() + self.list_min() + self.latest())
    }

    /// The most a draft adds to the box in a short dock, or while a card without room for all of it
    /// waits out of view.
    fn draft_max(self) -> Option<Points> {
        let left = self.spare.get()?;
        if self.drafting.get() {
            Some(left - left.min(self.list_min() + self.latest()))
        } else {
            (self.carded.get() && self.shares_footer()).then(|| left - self.page_floor(left))
        }
    }

    /// The page's least height. Over a waiting card it takes all the draft leaves, so none of the
    /// card shows.
    fn page_min(self, composer_min: Points) -> Points {
        let Some(left) = self.beside_card() else {
            return px(0.0);
        };
        let beside_draft = self.draft_max().map(|most| {
            (left - (self.plate.get() - composer_min).max(px(0.0)).min(most)).max(px(0.0))
        });
        match beside_draft {
            Some(page) if self.shares_footer() => page,
            Some(page) => page.min(self.page_floor(left)),
            None => self.page_floor(left),
        }
    }

    /// The heading over the conversation, in one viewport that rests at the conversation.
    fn page(
        self,
        (seat, composer_min): (Memo<u64>, Memo<Points>),
        heading: impl IntoElements,
        conversation: impl IntoElements,
    ) -> impl IntoElement {
        rest_at_end(
            self.page,
            seat,
            || None,
            move || self.naming.get_untracked(),
        );
        scroll()
            .element_ref(&self.page)
            .keep_content_mounted()
            .flex_1()
            .min_h(move || self.page_min(composer_min.get()))
            .child(
                measured(self.heading)
                    .flex_shrink_0()
                    .children(heading.into_elements()),
            )
            .children(conversation.into_elements())
    }

    fn body(
        self,
        page: impl IntoElement,
        footer: impl IntoElement,
        caption: impl IntoElement,
    ) -> View {
        view()
            .flex_1()
            .min_h(px(0.0))
            .flex_col()
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex_col()
                    .on_layout(move |frame: &nsh_core::Bounds<Points>| {
                        if frame.size.height > px(0.0) {
                            self.height.set(Some(frame.size.height));
                        }
                    })
                    .child(page)
                    .child(footer),
            )
            .child(caption)
    }
}

/// A column that says how tall it is.
fn measured(height: Signal<Points>) -> View {
    view()
        .flex_col()
        .on_layout(move |frame: &nsh_core::Bounds<Points>| height.set(frame.size.height))
}

/// Keeps a viewport at its end, where the box or the newest words are, or no further than `notice`,
/// until the reader moves it. A move to another address starts there again.
fn rest_at_end(
    element: ElementRef,
    seat: Memo<u64>,
    notice: impl Fn() -> Option<Points> + 'static,
    held: impl Fn() -> bool + Copy + 'static,
) {
    let (rested, last) = (stored(true), stored((px(0.0), px(0.0))));
    let notice = computed(notice);
    watch_scroll(
        move || element.node(),
        move |sample| {
            // A hidden page has no height, so its end isn't one to go to or keep.
            if sample.size.height <= px(0.0) {
                last.with(|last| *last = (px(0.0), px(0.0)));
                return;
            }
            let end = (sample.content_size.height - sample.size.height).max(px(0.0));
            let rest = notice.get_untracked().map_or(end, |start| start.min(end));
            let (was, at) = last.replace((end, sample.offset.y));
            if was == end || end <= px(0.0) {
                // A layout can come before the platform says it did the last scroll.
                if sample.offset.y != at || end <= px(0.0) {
                    rested.with(|rested| *rested = sample.offset.y >= rest - px(0.5));
                }
            } else if rested.get() && !held() {
                element.scroll_to_offset(rest, false);
            }
        },
    );
    // The card over a notice can be measured after the notice is laid out.
    effect(move || {
        let start = notice.get();
        let (end, _) = last.get();
        if end > px(0.0) && rested.get() && !held() {
            element.scroll_to_offset(start.map_or(end, |start| start.min(end)), false);
        }
    });
    effect(move || {
        seat.get();
        if !rested.replace(true) {
            element.scroll_to_end(false);
        }
    });
}

#[derive(Clone, Copy)]
struct FooterScroll {
    element: ElementRef,
    focused: Signal<bool>,
    following: Memo<bool>,
    reminder: Memo<Option<String>>,
    reading: Memo<bool>,
    /// Where a question or notice over the box starts, until someone types on past it.
    notice: Memo<Option<Points>>,
    typed: Signal<bool>,
    position: Stored<(Points, Points)>,
}

impl FooterScroll {
    fn new(field: ElementRef, state: &BoxState, shared: Memo<bool>, room: Room) -> Self {
        let BoxState {
            editor,
            admitted,
            composer,
            refusal,
            ..
        } = *state;
        let focused = signal(false);
        field.on_focus_in(move || focused.set(true));
        field.on_focus_out(move || focused.set(false));
        let reminder = computed(move || editor.reminded());
        let said = computed(move || {
            let (held, asking) = composer.with(|c| (c.held.is_some(), c.asking.is_some()));
            [held, asking, room.refused.get()]
        });
        let (typed, before) = (signal(false), stored([false; 3]));
        effect(move || {
            let now = said.get();
            // One that goes, as a refusal does with the first edit, isn't read again.
            if now
                .into_iter()
                .zip(before.replace(now))
                .any(|(now, was)| now && !was)
            {
                typed.set(false);
            }
        });
        let scroll = Self {
            element: element_ref(),
            focused,
            following: computed(move || admitted.get() && focused.get()),
            reminder,
            reading: computed(move || shared.get() && reminder.with(Option::is_some)),
            // The card over the box has the way out of having no model, so it is read first.
            notice: computed(move || {
                (!typed.get() && said.get().contains(&true)).then(|| {
                    if refusal.get() == Some(Text::ChatNoModelTitle) {
                        px(0.0)
                    } else {
                        room.over_rows()
                    }
                })
            }),
            typed,
            position: stored((px(0.0), px(0.0))),
        };
        // The platform shows a button as it takes the focus, not as the footer changes around it.
        let laid = stored((px(0.0), px(0.0)));
        watch_scroll(
            move || scroll.element.node(),
            move |sample| {
                let now = (sample.size.height, sample.content_size.height);
                if laid.replace(now) != now && room.acting.get() {
                    room.moves.reveal(RevealOptions::default().animated(false));
                }
            },
        );
        watch_scroll(
            move || {
                (scroll.following.get() || scroll.reading.get())
                    .then(|| scroll.element.node())
                    .flatten()
            },
            move |sample| {
                // A hidden page's footer has no height, so its end isn't one to go to or keep.
                if sample.size.height <= px(0.0) {
                    return;
                }
                let end = (sample.content_size.height - sample.size.height).max(px(0.0));
                let (_, previous_end) = scroll.position.replace((sample.offset.y, end));
                if end != previous_end && scroll.reminder.with(Option::is_none) {
                    scroll.reveal_if_away();
                }
            },
        );
        effect(move || {
            if scroll.following.get()
                && (shared.get() || scroll.position.get().1 > px(0.0))
                && scroll.reminder.with_untracked(Option::is_none)
            {
                scroll.reveal();
            }
        });
        scroll
    }

    fn reveal(self) {
        let Some(start) = self.notice.get_untracked() else {
            return self.element.scroll_to_end(false);
        };
        let (offset, end) = self.position.get();
        if offset < start.min(end) {
            self.element.scroll_to_offset(start.min(end), false);
        }
    }

    fn reveal_if_away(self) {
        let (offset, end) = self.position.get();
        if self.following.get() && offset < end {
            self.reveal();
        }
    }
}

/// The box takes its own space below the conversation, including while the list scrolls. Enter
/// asks the pump to send; during a composition the input method keeps Enter and Esc (the pin's
/// editor reports neither), and Shift + Enter makes a new line.
pub(crate) fn field(
    field: ElementRef,
    state: &BoxState,
    wide: impl Fn() -> bool + Copy + 'static,
    (heading, conversation): (impl IntoElements, impl IntoElements),
    (recovery, room): (impl IntoElements, Room),
    events: BoxEvents<
        impl Fn(&str) + 'static,
        impl Fn() + 'static,
        impl Fn() + 'static,
        impl Fn(compose::Input) + Clone + 'static,
    >,
) -> View {
    let BoxState {
        admitted,
        composer,
        editor,
        seat: address,
        ..
    } = *state;
    let BoxEvents {
        changed,
        focused,
        dismiss,
        compose,
    } = events;
    let inset = move || {
        px(if wide() {
            28.0
        } else {
            theme().number(Size::PadPanel.token()).unwrap_or(16.0)
        })
    };
    let boxed = *state;
    let composer_min = computed(move || boxed.composer_min());
    let footer = FooterScroll::new(field, state, room.shares_footer, room);
    // What is said over the box is read from its start. A reminder reveals itself, and so does a
    // focused button of the card.
    rest_at_end(
        footer.element,
        address,
        move || footer.notice.get(),
        move || footer.reminder.with_untracked(Option::is_some) || room.acting.get_untracked(),
    );
    let (offline, refusal) = notice_rows(state, inset, footer, room);
    let changed = closing_on_edit(composer, compose.clone(), changed);
    let events = BoxEvents {
        changed: move |words: &str| {
            room.checking_history.set(false);
            footer.typed.set(true);
            footer.reveal_if_away();
            changed(words);
        },
        focused: move || {
            footer.reveal();
            focused();
        },
        dismiss,
        compose: compose.clone(),
    };
    editor.connect(compose.clone());
    // A shown box enters the slot the pump projects; a hidden one keeps what it had (B2).
    effect(move || {
        if admitted.get() {
            let slot = composer.with(|c| c.slot);
            untracked(|| editor.follow(slot));
        }
    });
    let keyed = relinked(address, admitted, composer, editor);
    cleanup(move || editor.unmount());
    let (spacer, notice) = composer_foot(inset, room, composer);
    let below = scroll()
        .element_ref(&footer.element)
        .keep_content_mounted()
        .min_h(px(0.0))
        .flex_shrink(1.0)
        .children(recovery.into_elements())
        .child(
            measured(room.rows[0])
                .flex_shrink_0()
                .child(question(state, field, inset))
                .child(held_row(state, inset)),
        )
        .child(refusal)
        .child(
            measured(room.rows[1])
                .flex_shrink_0()
                .child(linked_row(state, field, inset, compose)),
        )
        .child(
            composer_plate(field, state, inset, keyed, footer.focused, events)
                .on_layout(move |frame: &nsh_core::Bounds<Points>| {
                    room.plate.set(frame.size.height);
                })
                .style_with(move |s| match room.draft_max() {
                    Some(draft) => s.flex_shrink(0.0).max_h(composer_min.get() + draft),
                    None => s.flex_shrink(1.0),
                })
                .mt(px(RING_REACH)),
        )
        .child(spacer);
    view()
        .size_full()
        .flex_col()
        .child(offline)
        .child(room.body(
            room.page((address, composer_min), heading, conversation),
            below,
            notice,
        ))
}

fn composer_foot(
    inset: impl Fn() -> Points + Copy + 'static,
    room: Room,
    composer: Signal<Composer>,
) -> (View, impl IntoElement) {
    let height = host_height();
    let short = short_for_text();
    let showing = computed(move || {
        height.get().is_some()
            && !short.get()
            && !room.carded.get()
            && !room.refused.get()
            && composer.with(|c| c.online && c.held.is_none())
    });
    let gap = px(6.0);
    let spacer = view()
        .h(move || if showing.get() { gap } else { inset() })
        .min_h(move || if showing.get() { gap } else { px(RING_REACH) })
        .flex_shrink(1.0);
    let notice = when(
        move || showing.get(),
        move || {
            caption(catalog().get(Text::ChatAiNotice))
                .px(inset)
                .pb(|| px(10.0))
                .text_center()
                .flex_shrink_0()
        },
    );
    (spacer, notice)
}

/// The old field hears keys until it is made again, and a native field drops its listeners at
/// the render that replaces it, so the box leaves first and the field is made again at the
/// next display frame: the keys queued until then are late words for the draft it left
/// (custody.md).
fn relinked(
    address: Memo<u64>,
    admitted: Signal<bool>,
    composer: Signal<Composer>,
    editor: BoxEditor,
) -> Signal<u64> {
    let keyed = nsh_core::element::signal(address.get_untracked());
    effect(move || {
        let seat = address.get();
        untracked(|| {
            if seat == keyed.get() {
                // Back before its field was made again, whose frame this run cancelled.
                if editor.release() && admitted.get() {
                    editor.follow(composer.with(|c| c.slot));
                }
                return;
            }
            if !admitted.get() {
                keyed.set(seat);
                return;
            }
            editor.hold();
            drop(request_animation_frame(move |_| {
                keyed.set(address.get_untracked());
                editor.release();
                if admitted.get_untracked() {
                    editor.follow(composer.with_untracked(|c| c.slot));
                }
            }));
        });
    });
    keyed
}

fn composer_plate(
    field: ElementRef,
    state: &BoxState,
    inset: impl Fn() -> nsh_core::Points + Copy + 'static,
    seat: Signal<u64>,
    had_focus: Signal<bool>,
    events: BoxEvents<
        impl Fn(&str) + 'static,
        impl Fn() + 'static,
        impl Fn() + 'static,
        impl Fn(compose::Input) + Clone + 'static,
    >,
) -> View {
    let compose = events.compose.clone();
    let shown = *state;
    let BoxState {
        editor,
        admitted,
        composer,
        ..
    } = shown;
    let attaching = Attaching::new(state, field, compose.clone());
    view()
        .mx(inset)
        .min_h(move || shown.composer_min())
        .flex_col()
        .rounded(px(16.0))
        .border_1()
        .border_color(|| theme().border)
        .bg(|| theme().card)
        // The ring is the box's, so it goes around Send and Stop and keeps the card's corners.
        .focus_within(|s| {
            s.outline(px(2.0))
                .outline_offset(px(2.0))
                .outline_color(|| theme().primary)
        })
        .child(image_row(&attaching))
        .child(field_input(field, state, seat, had_focus, events))
        .child(answers(editor, field, move || {
            if admitted.get_untracked() {
                editor.press(composer.with_untracked(Composer::seen));
            }
        }))
        .child(send_row(state, field, &attaching, compose))
        .child(view().h(px(8.0)).min_h(px(ACTION_GAP_MIN)).flex_shrink(1.0))
}

fn leading() -> nsh_core::Points {
    px(crate::ui::theme::length(Size::LeadingBody, 20.0))
}

fn field_min() -> nsh_core::Points {
    leading() * nsh_core::element::font_scale() + px(2.0 * FIELD_PAD)
}

/// Three lines of the conversation, the least that reads, and what the newest message has under it.
pub(crate) fn reading_min() -> nsh_core::Points {
    leading() * (3.0 * font_scale()) + chat_view::under_newest()
}

/// The least room under those lines where Latest has a slot of its own while no card shows. In less
/// it lies over the list.
fn own_slot_min() -> nsh_core::Points {
    compact_height() + px(16.0) + leading() * font_scale()
}

/// The native field, made again for each address the box takes (`BoxState::seat`) once its box
/// left the old one. The new field takes the focus the old one had.
fn field_input(
    field: ElementRef,
    state: &BoxState,
    seat: Signal<u64>,
    had_focus: Signal<bool>,
    events: BoxEvents<
        impl Fn(&str) + 'static,
        impl Fn() + 'static,
        impl Fn() + 'static,
        impl Fn(compose::Input) + Clone + 'static,
    >,
) -> impl IntoElement {
    let BoxState {
        editor,
        admitted,
        composer,
        hint,
        ..
    } = *state;
    let BoxEvents {
        changed,
        focused,
        dismiss,
        ..
    } = events;
    let (changed, focused, dismiss) = (Rc::new(changed), Rc::new(focused), Rc::new(dismiss));
    dynamic(move || {
        let changed = Rc::clone(&changed);
        editor
            .bind(
                text_input(),
                move || changed(&editor.draft.get_untracked()),
                || {},
            )
            // Each address gets its own native field, so no undo or composition crosses them.
            .key(seat.get().to_string())
            .element_ref(&field)
            .auto_focus(had_focus.get_untracked())
            // The name a screen reader says as Chat opens and focuses it.
            .label(move || SharedString::from(hint.get()))
            .placeholder(move || {
                if composer.with(Composer::awaits_words) {
                    catalog().get(Text::AttachHint)
                } else {
                    hint.get()
                }
            })
            // Read-only only while a key would reach no draft (`BoxEditor::hears`).
            .readonly(move || !editor.hears())
            .multiline(true)
            .submit_behavior(SubmitBehavior::Submit)
            .on_focus({
                let focused = Rc::clone(&focused);
                move || focused()
            })
            .on_stamped_submit(move |edit: &StampedEdit| {
                if admitted.get_untracked() {
                    editor.submitted(edit.stamp, composer.with_untracked(Composer::seen));
                }
            })
            .on_key_press({
                let dismiss = Rc::clone(&dismiss);
                move |key: &str| {
                    if key == "Escape" {
                        // An Esc that stops keeps the panel, but navigation still takes the
                        // focus from the field, so the field takes it back.
                        let stops = composer.with_untracked(|c| c.stops);
                        dismiss();
                        if stops {
                            drop(request_animation_frame(move |_| field.focus()));
                        }
                    }
                }
            })
            .flex_shrink(1.0)
            .min_h(field_min)
            .max_h(px(FIELD_MAX))
            .p(px(FIELD_PAD))
            .text_size(|| px(theme().number(Size::TextBody.token()).unwrap_or(14.0)))
            .line_height(leading)
            .rounded(px(16.0))
    })
}

fn up_and_down() -> KeyCapture {
    KeyCapture::keys([Key::Up, Key::Down].map(|key| Keystroke {
        key,
        modifiers: Modifiers::default(),
    }))
}

fn offline_row(
    show: impl Fn() -> bool + Copy + 'static,
    inset: impl Fn() -> nsh_core::Points + Copy + 'static,
) -> impl IntoElement {
    let offline = catalog().get(Text::MessageOffline);
    view()
        .flex_shrink_0()
        .mx(inset)
        .overflow_hidden()
        .h(move || if show() { Length::Auto } else { px(0.0).into() })
        .child(
            crate::ui::text::body(move || {
                if show() {
                    offline.clone()
                } else {
                    String::new()
                }
            })
            .accessibility_live_region(|| LiveRegion::Polite),
        )
}

fn notice_rows(
    state: &BoxState,
    inset: impl Fn() -> nsh_core::Points + Copy + 'static,
    footer: FooterScroll,
    room: Room,
) -> (impl IntoElement, impl IntoElement) {
    let reminder = footer.reminder;
    let reading = move || footer.reading.get();
    let warning = element_ref();
    effect(move || {
        if reminder.with(Option::is_some) {
            footer.reading.with(|_| ());
            room.height.with(|_| ());
            warning.reveal(RevealOptions::default().animated(false));
        }
    });
    let (shown, live) = notice_content(state, reminder);
    let not_connected = Said::Text(Text::MessageOffline);
    let refused = computed(move || {
        shown.with(|s| s.is_some_and(|said| said != not_connected))
            || reminder.with(Option::is_some)
    });
    effect(move || room.refused.set(refused.get()));
    let show_offline = move || shown.get() == Some(not_connected);
    let strings = catalog();
    (
        offline_row(show_offline, inset),
        text(move || {
            reminder.get().unwrap_or_else(|| {
                (shown.get())
                    .filter(|&said| said != not_connected)
                    .map_or_default(|said| said.words(&strings))
            })
        })
        .element_ref(&warning)
        .accessibility_live_region(live)
        .focusable(reading)
        .focus_visible(focus_ring)
        .capture_keys(move || {
            if reading() {
                up_and_down()
            } else {
                KeyCapture::None
            }
        })
        .on_key_down(move |key: &KeyEvent| {
            if !key.default_prevented || !reading() {
                return;
            }
            let direction = match key.key.as_ref() {
                "ArrowUp" => -1.0,
                "ArrowDown" => 1.0,
                _ => return,
            };
            let step = leading() * font_scale() * direction;
            let (offset, _) = footer.position.get();
            footer
                .element
                .scroll_to_offset((offset + step).max(px(0.0)), false);
        })
        .on_layout(move |frame: &nsh_core::Bounds<Points>| {
            room.refusal.set(frame.size.height);
        })
        .flex_shrink(move || f32::from(!refused.get()))
        .mx(inset)
        .text_size(|| px(theme().number(Size::TextBody.token()).unwrap_or(14.0)))
        .line_height(|| px(theme().number(Size::LeadingBody.token()).unwrap_or(20.0)))
        .text_color(|| theme().destructive),
    )
}

fn notice_content(
    state: &BoxState,
    reminder: Memo<Option<String>>,
) -> (Memo<Option<Said>>, impl Fn() -> LiveRegion + use<>) {
    let BoxState {
        composer,
        refusal,
        editor,
        ..
    } = *state;
    // "Press Send again" ends this line in custody, but comes a step before the projection that
    // says so.
    let given_back = computed(move || {
        composer
            .with(|c| c.given_back)
            .filter(|_| !editor.edited.get() && reminder.with(Option::is_none))
    });
    let shown = computed(move || {
        let said = refusal.get().map(Said::Text).or(given_back.get());
        composer.with(|c| notice(said, c))
    });
    let reply = move || {
        composer.with(|c| c.reply_notice).filter(|text| {
            matches!(
                text,
                Text::DrawingNotReturned
                    | Text::SpokenPlaybackUnavailable
                    | Text::SpokenPlaybackFailed
            )
        })
    };
    let shows_reply = move || {
        reminder.with(Option::is_none)
            && reply().is_some_and(|text| shown.get() == Some(Said::Text(text)))
    };
    let returned = said_once(
        composer,
        move || refusal.with(Option::is_none) && given_back.with(Option::is_some),
        || true,
    );
    let announced = said_once(composer, move || reply().is_some(), shows_reply);
    let shows_cut =
        move || reminder.with(Option::is_none) && matches!(shown.get(), Some(Said::ImagesCut(_)));
    let cut = said_once(
        composer,
        move || composer.with(images_cut).is_some(),
        shows_cut,
    );
    (shown, move || {
        let (returned, announced, cut) = (returned.get(), announced.get(), cut.get());
        if shows_reply() {
            announced
        } else if shows_cut() {
            cut
        } else {
            returned
        }
    })
}

/// How a line about the words of the conversation the box is on is announced: politely as it comes
/// up, and silently when the box comes back to that conversation and it still stands. The texts
/// it is for stay mounted, since a platform announces a text's change and never a new text.
// shortcut: it remembers one conversation, so lines standing in two are announced at each switch
// between them; keep a set if that bites.
pub(crate) fn said_once(
    composer: Signal<Composer>,
    stands: impl Fn() -> bool + 'static,
    visible: impl Fn() -> bool + 'static,
) -> Memo<LiveRegion> {
    let at = computed(move || {
        (
            composer.with(|c| c.slot.map(|(slot, _)| slot)),
            stands(),
            visible(),
        )
    });
    let said = stored(None);
    computed(move || {
        let (slot, stands, visible) = at.get();
        match (stands, visible, said.get() == Some(slot)) {
            (true, true, true) => return LiveRegion::None,
            (true, true, false) => drop(said.replace(Some(slot))),
            (false, _, true) => drop(said.replace(None)),
            _ => {}
        }
        LiveRegion::Polite
    })
}

/// What the box must say, a refusal or that its words came back unsent, else why Send can't be
/// pressed, else that a drawing or some chosen images were left out.
fn notice(said: Option<Said>, composer: &Composer) -> Option<Said> {
    said.or_else(|| {
        if !composer.online {
            Some(Text::MessageOffline.into())
        } else if composer.held.is_none() && composer.asking.is_none() {
            (composer.reply_notice.map(Said::Text)).or_else(|| images_cut(composer))
        } else {
            None
        }
    })
}

/// That not every image just chosen fitted on the message.
fn images_cut(composer: &Composer) -> Option<Said> {
    composer.image.as_ref()?.cut.map(Said::ImagesCut)
}

/// Row two: the model chip on the left; on the right the talk keys (while they talk) when the box is
/// empty, Send once it holds words, Stop while Kumo works, cross-fading in `LIGHT_MS`. Send is
/// pressable only with words, a pair and no open question, and its name says why it can't be.
/// A press hands the focus back to the field, since
/// the pressed button leaves as Kumo starts or stops. A faded-out end takes no press and stays out
/// of a screen reader's way.
fn send_row(
    state: &BoxState,
    field: ElementRef,
    attaching: &Attaching,
    compose: impl Fn(compose::Input) + Clone + 'static,
) -> impl IntoElement {
    let BoxState {
        editor,
        admitted,
        composer,
        ..
    } = *state;
    let strings = catalog();
    let shows =
        move |end: Trailing| move || composer.with(|c| editor.draft.with(|d| c.trailing(d))) == end;
    let off = move || composer.with(|c| editor.draft.with(|d| send_off(c, d)));
    let sendable = move || admitted.get() && off().is_none();
    let pick = compose.clone();
    let stop_with = compose;
    let send = compact(strings.get(Text::MessageSend), Kind::Primary, move || {
        !(shows(Trailing::Send)() && sendable())
    })
    .accessibility_label(move || Some(catalog().get(off().unwrap_or(Text::MessageSend)).into()))
    .on_press(move || {
        if shows(Trailing::Send)() && sendable() {
            editor.press(composer.with_untracked(Composer::seen));
        }
        field.focus();
    });
    let stop = compact(strings.get(Text::MessageStop), Kind::Secondary, move || {
        !(shows(Trailing::Stop)() && admitted.get())
    })
    .on_press(move || {
        if shows(Trailing::Stop)()
            && let Some(stop) = composer.with_untracked(|c| c.stop)
        {
            stop_with(compose::Input::Stop(stop));
        }
        field.focus();
    });
    let chord = computed(crate::platform::shortcut::talk_chord);
    let keys = dynamic(move || {
        let Some(chord) = chord.get() else {
            return view().absolute().into_element();
        };
        let caps = view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .accessible(true)
            .label(strings.with_keys(Text::MessageTalkKeys, chord))
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .children(
                strings
                    .keycaps(chord)
                    .into_iter()
                    .map(|key| keycap(key).flex_shrink(1.0).min_w(px(0.0))),
            );
        end(shows(Trailing::Keys), caps)
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .into_element()
    });
    view()
        .relative()
        .flex_row()
        .justify_end()
        .gap(px(8.0))
        .h(compact_height)
        .mx(px(8.0))
        .child(
            view()
                .flex_1()
                .min_w(|| px(CHIP_MIN * font_scale()))
                .h_full()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(picture_button(attaching.clone()))
                .child(screen_button(attaching))
                .child(picker::model_chip(
                    computed(move || composer.with(|c| c.chip.clone())),
                    move || admitted.get(),
                    Placement::Top,
                    picker::ChipHeight::Row,
                    move |input| pick(compose::Input::Pick(input)),
                )),
        )
        .child(keys)
        .child(end(
            shows(Trailing::Send),
            view()
                .tooltip(note(move || {
                    off().map_or_default(|off| catalog().get(off).into())
                }))
                .child(send),
        ))
        .child(end(shows(Trailing::Stop), stop))
}

/// One of row two's ends, at its right edge; only the shown one is opaque, heard and takes room
/// from the chip.
fn end(shown: impl Fn() -> bool + Copy + 'static, content: impl IntoElement) -> View {
    view()
        .flex_shrink_0()
        .h_full()
        .flex_row()
        .items_center()
        .accessibility_elements_hidden(move || !shown())
        .pointer_events(move || {
            if shown() {
                nsh_core::PointerEvents::Auto
            } else {
                nsh_core::PointerEvents::None
            }
        })
        .style_with(move |s| {
            let s = if shown() { s.relative() } else { s.absolute() };
            let s = if reduce_motion() {
                s
            } else {
                s.transition_all().duration(LIGHT_MS).ease_out()
            };
            s.opacity(if shown() { 1.0 } else { 0.0 })
        })
        .child(content)
}

/// The field's `changed`, which also tells the pump the words changed while a question shows: a
/// send's asked about the words as they were, so it closes and the words stay.
fn closing_on_edit(
    composer: Signal<Composer>,
    compose: impl Fn(compose::Input) + 'static,
    changed: impl Fn(&str) + 'static,
) -> impl Fn(&str) + 'static {
    move |words| {
        if composer.with_untracked(|c| c.asking.is_some()) {
            compose(compose::Input::Edited);
        }
        changed(words);
    }
}

/// "Pricing notes is working. Sending this stops it." Not now takes the focus as the question
/// opens, and the field takes it back as it closes; neither answer touches the words.
fn question(
    state: &BoxState,
    field: ElementRef,
    inset: impl Fn() -> nsh_core::Points + Copy + 'static,
) -> impl IntoElement {
    let BoxState {
        editor,
        admitted,
        composer,
        ..
    } = *state;
    let asking = computed(move || composer.with(|c| c.asking.is_some()));
    let not_now = element_ref();
    let was = stored(false);
    effect(move || {
        let open = asking.get();
        if was.replace(open) != open && open {
            drop(request_animation_frame(move |_| not_now.focus()));
        }
    });
    // Closing with the focus in the question gives it back to the field; elsewhere it stays.
    let row = element_ref();
    keep_focus(
        row,
        move || asking.get(),
        move || {
            if admitted.get_untracked() {
                field.focus();
            }
        },
    );
    when(asking, move || {
        // The question's identity: the row is keyed by the offer, so a replaced question is
        // remade and each press carries the offer it was drawn with.
        let offer =
            computed(move || composer.with(|c| c.asking.as_ref().and_then(|asking| asking.offer)));
        dynamic(move || {
            let offer = offer.get();
            replace_question(
                move || composer.with(|c| c.asking.as_ref().and_then(|asking| asking.task.clone())),
                move || !admitted.get(),
                not_now,
                move || editor.not_now(offer),
                move || editor.confirm(offer),
            )
            .key(offer.map_or_else(|| "question".to_owned(), |offer| offer.id().to_string()))
            .element_ref(&row)
            .mx(inset)
            .mb(px(8.0))
        })
    })
}

/// Why the box's slot holds an unsent item, and Restore, which puts it first in the field.
fn held_row(
    state: &BoxState,
    inset: impl Fn() -> nsh_core::Points + Copy + 'static,
) -> impl IntoElement {
    let BoxState {
        editor,
        admitted,
        composer,
        ..
    } = *state;
    let held = computed(move || composer.with(|c| Some((c.held?, c.held_for, c.held_pictured))));
    let holds = move || held.with(Option::is_some);
    let live = said_once(composer, holds, || true);
    let strings = catalog();
    let why = move || {
        held.get().map_or_default(|(why, reason, pictured)| {
            let text = match why {
                Why::DeliveryUnknown => Text::TurnDeliveryUnknown,
                Why::NotSent => Text::TurnUnsentKept,
            };
            let said = kept_line(&strings, text, reason);
            if pictured {
                and_picture(&strings, &said)
            } else {
                said
            }
        })
    };
    view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .mx(inset)
        .mb(move || px(if holds() { 8.0 } else { 0.0 }))
        .h(move || {
            if holds() {
                Length::Auto
            } else {
                px(0.0).into()
            }
        })
        .child(
            text(why)
                .accessibility_live_region(move || live.get())
                .flex_1()
                .text_size(|| px(theme().number(Size::TextBody.token()).unwrap_or(14.0)))
                .line_height(|| px(theme().number(Size::LeadingBody.token()).unwrap_or(20.0)))
                .text_color(|| theme().foreground),
        )
        .child(when(holds, move || {
            action_button(
                catalog().get(Text::TurnUnsentRestore),
                Kind::Secondary,
                move || !admitted.get() || editor.phase.get() != Phase::Writes,
            )
            .on_press(move || editor.restore())
        }))
}

/// The app a new task will be linked to, directly over the box, and the button that removes it.
fn linked_row(
    state: &BoxState,
    field: ElementRef,
    inset: impl Fn() -> nsh_core::Points + Copy + 'static,
    compose: impl Fn(compose::Input) + Clone + 'static,
) -> impl IntoElement {
    let BoxState {
        admitted, composer, ..
    } = *state;
    let app = computed(move || composer.with(|c| c.app.clone()));
    let linked = move || app.with(Option::is_some);
    let live = said_once(composer, linked, || true);
    let strings = catalog();
    view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .mx(inset)
        .h(move || {
            if linked() {
                Length::Auto
            } else {
                px(0.0).into()
            }
        })
        .child(
            text(move || {
                app.with(|app| {
                    app.as_ref()
                        .map_or_default(|app| strings.linked_app(app.as_str()))
                })
            })
            .accessibility_live_region(move || live.get())
            .flex_1()
            .text_size(|| px(theme().number(Size::TextBody.token()).unwrap_or(14.0)))
            .line_height(|| px(theme().number(Size::LeadingBody.token()).unwrap_or(20.0)))
            .text_color(|| theme().foreground),
        )
        .child(when(linked, move || {
            let compose = compose.clone();
            compact(
                catalog().get(Text::TasksUnlink),
                Kind::Secondary,
                move || !admitted.get(),
            )
            .on_press(move || {
                if let Some((slot, _)) = composer.with_untracked(|c| c.slot) {
                    compose(compose::Input::Unlink(slot));
                }
                // The pressed button goes, so the words get its focus.
                field.focus();
            })
        }))
}

/// The one-task question's row: what sending stops, Not now and Send and stop it. The message box
/// and a Needs you card's reply ask it alike; `task` is the working task's title when known.
pub(crate) fn replace_question(
    task: impl Fn() -> Option<String> + 'static,
    disabled: impl Fn() -> bool + Clone + 'static,
    not_now: ElementRef,
    declined: impl Fn() + 'static,
    confirmed: impl Fn() + 'static,
) -> View {
    let strings = catalog();
    let row = || view().flex_row().flex_wrap().items_center().gap(px(8.0));
    let asks = body(move || match task() {
        Some(task) => strings.with_task(Text::TaskReplaceAsk, &task),
        None => strings.get(Text::TaskReplaceAskUnnamed),
    })
    .accessibility_live_region(|| LiveRegion::Assertive);
    let answers = row()
        .max_w(relative(1.0))
        .child(
            action_button(
                catalog().get(Text::TaskReplaceNotNow),
                Kind::Secondary,
                disabled.clone(),
            )
            .element_ref(&not_now)
            .on_press(declined),
        )
        .child(
            action_button(
                catalog().get(Text::TaskReplaceConfirm),
                Kind::Primary,
                disabled,
            )
            .on_press(confirmed),
        );
    row().child(before_buttons(asks)).child(answers)
}

#[cfg(test)]
pub(super) mod tests {
    use crate::platform::TextEngine;
    use kumochi_protocol::message::ErrorKey;
    use nsh_core::element::{Component, Environment, NoEvent, Root, Scope, element_ref, signal};
    use nsh_core::{Core, MountItem, Points, Size as Extent};

    use super::*;
    use crate::platform::shell::chat::boxed::BoxInput;
    use crate::platform::shell::chat::compose::Asking;
    use crate::platform::shortcut::names::{CTRL, SECOND, TALK};
    use crate::ui::theme::{self as palette, Look};
    use kumochi_shell_core::custody::Offer;

    struct Composer;

    struct Header;

    /// Events that report nowhere.
    fn quiet() -> BoxEvents<impl Fn(&str), impl Fn(), impl Fn(), impl Fn(compose::Input) + Clone> {
        BoxEvents {
            changed: |_: &str| {},
            focused: || {},
            dismiss: || {},
            compose: |_| {},
        }
    }

    impl Component for Header {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let mut navigation = Navigation::default();
            navigation.choose(Tab::Settings, Intent::Roved);
            let navigation = signal(navigation);
            header(
                navigation,
                signal(true),
                std::array::from_fn(|_| element_ref()),
                || None,
                (|| false, || 0),
                move |tab, intent| {
                    navigation.update(|n| {
                        n.choose(tab, intent);
                    });
                },
                (
                    view().w(px(40.0)),
                    view(),
                    None,
                    view(),
                    HeaderEnd::mounted(),
                ),
            )
        }
    }

    #[test]
    fn the_selected_tab_is_marked_by_its_label_and_accent_pill_not_an_underline() {
        use nsh_core::tailwind::state::{HOVERED, PRESSED};

        /// Day's `accent`, `foreground` and the quieter ink on the tab track.
        const DAY_ACCENT: u32 = 0x1B1A_2B1A;
        const DAY_INK: u32 = 0x1B1A_2BFF;
        const DAY_MUTED: u32 = 0x1B1A_2BBF;
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(60.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Header>(|| ()));
        let batch = core.commit().expect("the unfocused header");
        let labels: Vec<_> = batch
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { text, .. } if !text.text.is_empty() => Some((
                    text.text.as_str(),
                    text.spans[0].style.color.0,
                    text.spans
                        .iter()
                        .any(|span| span.style.decoration.underline),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(
            labels,
            [
                ("Chat", DAY_MUTED, false),
                ("Tasks", DAY_MUTED, false),
                ("Settings", DAY_INK, false)
            ]
        );
        let accent = batch
            .items
            .iter()
            .filter(|item| {
                matches!(item, MountItem::ViewStyle { style, .. }
                    if style.background_color.0 == DAY_ACCENT)
            })
            .count();
        assert_eq!(accent, 1, "one pill, under the selected tab");

        let mut items = batch.items;
        for (look, pill, selected, target) in [
            (Look::Day, DAY_ACCENT, "Settings", "Chat"),
            (Look::Dusk, 0xF5F3_FF1A, "Chat", "Settings"),
        ] {
            core.set_appearance(palette::appearance(look));
            items.extend(core.commit().map_or_default(|b| b.items));
            let tab = items
                .iter()
                .find_map(|item| match item {
                    MountItem::ViewProps { id, props }
                        if props.accessibility.role == nsh_core::AccessibilityRole::Tab
                            && props.accessibility.label.as_deref() == Some(target) =>
                    {
                        Some(*id)
                    }
                    _ => None,
                })
                .expect("the unselected tab");
            let accent = items
                .iter()
                .rev()
                .find_map(|item| match item {
                    MountItem::ViewStyle { style, .. } if style.background_color.0 == pill => {
                        Some(style.background_color)
                    }
                    _ => None,
                })
                .expect("the selected tab's accent pill");
            palette::tests::assert_card_text(&core, &items, look, selected, Some(accent));
            for state in [0, HOVERED, HOVERED | PRESSED] {
                core.set_states(tab, state);
                items.extend(core.commit().map_or_default(|b| b.items));
                palette::tests::assert_card_text(&core, &items, look, target, None);
            }
            assert!(core.component_event(
                tab,
                nsh_core::EventKind::Press,
                &nsh_core::EventPayload::Press(PressEvent::default())
            ));
            items.extend(core.commit().expect("the newly selected tab").items);
            palette::tests::assert_card_text(&core, &items, look, target, Some(accent));
            palette::tests::assert_card_text(&core, &items, look, selected, None);
            core.set_states(tab, 0);
        }
    }

    struct Counted<const N: u32>;

    impl<const N: u32> Component for Counted<N> {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            header(
                signal(Navigation::default()),
                signal(true),
                std::array::from_fn(|_| element_ref()),
                || None,
                (|| false, || N),
                |_, _| {},
                (
                    view().w(px(40.0)),
                    view(),
                    None,
                    view(),
                    HeaderEnd::mounted(),
                ),
            )
        }
    }

    /// The header's texts, sorted, and the Tasks tab's accessible name, with this many tasks
    /// needing you.
    fn tasks_tab<const N: u32>() -> (Vec<String>, Option<String>) {
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(60.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Counted<N>>(|| ()));
        let items = core.commit().expect("the header").items;
        let mut texts: Vec<String> = items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { text, .. } if !text.text.is_empty() => Some(text.text.clone()),
                _ => None,
            })
            .collect();
        texts.sort();
        let name = items
            .iter()
            .filter_map(|item| match item {
                MountItem::ViewProps { props, .. } => props.accessibility.label.as_deref(),
                _ => None,
            })
            .find(|label| label.starts_with("Tasks"))
            .map(str::to_owned);
        (texts, name)
    }

    #[test]
    fn the_tasks_tab_counts_tasks_that_need_you_and_shows_no_chip_at_none() {
        assert_eq!(
            tasks_tab::<2>(),
            (
                vec!["2".into(), "Chat".into(), "Settings".into(), "Tasks".into()],
                Some("Tasks, 2 need you".into())
            )
        );
        assert_eq!(
            tasks_tab::<0>(),
            (
                vec!["Chat".into(), "Settings".into(), "Tasks".into()],
                Some("Tasks".into())
            )
        );
    }

    struct Withdrawing;

    impl Component for Withdrawing {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            view().size_full().child(composer_layer(
                || {
                    Some(ComposerFrame {
                        glass: [50.0, 22.0, 484.0, 553.0, 21.5],
                        panel: [32.0, 24.0, 520.0, 600.0, 22.0],
                        opacity: 0.8,
                    })
                },
                field(
                    element_ref(),
                    &BoxState::fixture("", signal(true)),
                    || false,
                    ((), ()),
                    ((), Room::fixture()),
                    quiet(),
                ),
            ))
        }
    }

    #[test]
    fn the_moving_glass_clips_the_final_size_composer_in_panel_coordinates() {
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Withdrawing>(|| ()));
        let items = core.commit().expect("the composer mounted").items;
        let input = items
            .iter()
            .find_map(|i| match i {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the editor stays mounted");
        let mut id = input;
        let mut origin = nsh_core::Point::new(Points::ZERO, Points::ZERO);
        let mut clipped = None;
        loop {
            let frame = items.iter().rev().find_map(|i| match i {
                MountItem::Frame { id: node, frame } if *node == id => Some(frame),
                _ => None,
            });
            if let Some(f) = frame {
                origin.x += f.origin.x;
                origin.y += f.origin.y;
                if let Some(style) = items.iter().rev().find_map(|i| match i {
                    MountItem::ViewStyle { id: node, style } if *node == id => Some(style),
                    _ => None,
                }) && style.overflow_hidden
                    && id != input
                {
                    clipped = Some((f.origin, f.size, style.border_radius));
                }
            }
            let Some(parent) = items.iter().rev().find_map(|i| match i {
                MountItem::Insert { parent, child, .. } if *child == id => Some(*parent),
                _ => None,
            }) else {
                break;
            };
            id = parent;
        }
        assert_eq!(
            origin,
            nsh_core::Point::new(Points(21.0), Points(499.0)),
            "the editor does not travel with the mask"
        );
        assert_eq!(
            clipped,
            Some((
                nsh_core::Point::new(Points(18.0), Points(-2.0)),
                Extent::new(Points(484.0), Points(553.0)),
                Points(21.5)
            )),
            "part of the editor would otherwise paint below the rounded glass"
        );
    }

    impl Component for Composer {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let frame = [0.0, 0.0, 520.0, 600.0, 22.0];
            composer_layer(
                move || {
                    Some(ComposerFrame {
                        glass: frame,
                        panel: frame,
                        opacity: 1.0,
                    })
                },
                field(
                    element_ref(),
                    &BoxState::fixture("Ag", signal(true)),
                    || false,
                    ((), ()),
                    ((), Room::fixture()),
                    quiet(),
                ),
            )
        }
    }

    #[test]
    fn chat_opens_on_a_composer_a_screen_reader_can_name() {
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Composer>(|| ()));
        let items = core.commit().expect("the composer mounted").items;
        let input = items
            .iter()
            .find_map(|i| match i {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the editor");
        let label = items.iter().rev().find_map(|i| match i {
            MountItem::ViewProps { id, props } if *id == input => props.accessibility.label.clone(),
            _ => None,
        });
        assert_eq!(
            label.as_deref(),
            Some("Message Kumo"),
            "Narrator says only \"Edit\" for a field without a name"
        );
    }

    /// Whether the mounted tree puts `node` somewhere inside `frame`.
    fn holds(items: &[MountItem], frame: nsh_core::NodeId, mut node: nsh_core::NodeId) -> bool {
        loop {
            let parent = items.iter().find_map(|item| match item {
                MountItem::Insert { parent, child, .. } if *child == node => Some(*parent),
                _ => None,
            });
            match parent {
                Some(p) if p == frame => return true,
                Some(p) => node = p,
                None => return false,
            }
        }
    }

    #[test]
    fn the_focused_composer_draws_a_two_point_outline_with_a_two_point_gap() {
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.set_appearance(crate::ui::theme::appearance(Look::Day));
        core.mount_root(&Root::new::<Composer>(|| ()));
        let initial = core.commit().expect("the composer mounted");
        let fields: Vec<_> = initial
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        let [input] = fields.as_slice() else {
            panic!("the composer should be the only input");
        };
        let input = *input;
        let labelled = |label: &str| {
            initial.items.iter().find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref() == Some(label) =>
                {
                    Some(*id)
                }
                _ => None,
            })
        };
        let send = labelled("Send").expect("the box has its Send button");
        let chip = labelled("Choose a model").expect("the box has its model chip");
        assert!(
            !initial.items.iter().any(|item| {
                let id = match item {
                    MountItem::ViewProps { id, .. } | MountItem::Events { id, .. }
                        if ![input, send, chip].contains(id) =>
                    {
                        id
                    }
                    _ => return false,
                };
                let press = initial.items.iter().any(|item| {
                    matches!(
                        item, MountItem::Events { id: node, events }
                            if node == id && events.contains(nsh_core::EventKind::Press)
                    )
                });
                initial
                    .items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::ViewProps { id: node, props } if node == id => {
                            Some(props.focus_stop(press))
                        }
                        _ => None,
                    })
                    .unwrap_or(press)
            }),
            "the composer must have no additional Tab stop"
        );
        core.set_states(input, nsh_core::tailwind::state::FOCUSED);
        let focused = core.commit().expect("the focused style");
        let ringed: Vec<_> = focused
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::ViewStyle { id, style } if style.outline.is_visible() => {
                    Some((*id, style.outline, style.border_radius))
                }
                _ => None,
            })
            .collect();
        let [(frame, outline, radius)] = ringed.as_slice() else {
            panic!("one ring while the field edits: {ringed:?}");
        };
        assert!(
            holds(&initial.items, *frame, input) && holds(&initial.items, *frame, send),
            "the ring goes around the whole box, so it never crosses Send"
        );
        assert_eq!((outline.width, outline.offset), (Points(2.0), Points(2.0)));
        assert_eq!(outline.color.0, 0x4F48_C9FF);
        assert_eq!(*radius, Points(16.0), "the ring follows the card's corners");

        core.set_states(input, 0);
        core.run_frame(nsh_core::time::now());
        let unfocused = core.commit().expect("the unfocused style");
        assert!(unfocused.items.iter().any(|item| matches!(
            item, MountItem::ViewStyle { id, style } if id == frame && !style.outline.is_visible()
        )));
    }

    #[test]
    fn composer_mounts_readable_centered_native_text_at_96_and_144_dpi() {
        for ratio in [1.0, 1.5] {
            for (look, ink, hint) in [
                (Look::Day, 0x1B1A_2BFF, 0x1B1A_2BBF),
                (Look::Dusk, 0xF5F3_FFFF, 0xF5F3_FFBF),
            ] {
                let mut core = Core::new(
                    TextEngine::default(),
                    Extent::new(Points(520.0), Points(600.0)),
                );
                core.set_environment(Environment {
                    pixel_ratio: ratio,
                    ..Default::default()
                });
                core.set_tokens(palette::tokens().expect("the product theme"));
                core.set_appearance(crate::ui::theme::appearance(look));
                core.mount_root(&Root::new::<Composer>(|| ()));
                let items = core.commit().expect("the field mounted").items;
                let (id, config) = items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::Input { id, config } => Some((*id, config)),
                        _ => None,
                    })
                    .expect("one native editor");
                let frame = items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::Frame { id: placed, frame } if *placed == id => Some(frame),
                        _ => None,
                    })
                    .expect("the field's hit box");
                let content = items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::InputContent {
                            id: placed,
                            content,
                        } if *placed == id => Some(content),
                        _ => None,
                    })
                    .expect("the editing rectangle");
                let top = content.origin.y.0;
                let height = content.size.height.0;
                let bottom = frame.size.height.0 - top - height;
                assert_eq!(
                    (top, height, bottom),
                    (12.0, 20.0, 12.0),
                    "native editing area in points at {ratio}x"
                );
                assert_eq!(
                    (config.style.font_size, config.style.line_height),
                    (Points(14.0), Points(20.0)),
                    "native font in points at {ratio}x"
                );
                assert_eq!(config.style.color.0, ink, "{look:?} at {ratio}x");
                assert_eq!(
                    config.placeholder_color.map(|c| c.0),
                    Some(hint),
                    "{look:?} at {ratio}x"
                );
            }
        }
    }

    thread_local! {
        static ASKED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
        static SHOWN: std::cell::Cell<compose::Composer> = std::cell::Cell::default();
        static DRAFT: std::cell::Cell<Option<String>> = const { std::cell::Cell::new(None) };
        /// Arms the keys before mounting, for the loss fixture; every other mount keeps the
        /// host's report.
        static ARMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    struct Sending;

    impl Component for Sending {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            use crate::platform::{Host as _, Os};

            if ARMED.replace(false) {
                crate::platform::shortcut::arm_keys();
            } else {
                crate::platform::shortcut::report_keys(Os::REPORT);
            }
            crate::platform::shortcut::lose_keys_later();
            let state = BoxState {
                composer: signal(SHOWN.take()),
                ..BoxState::fixture(
                    &DRAFT.take().unwrap_or_else(|| "hello".into()),
                    signal(true),
                )
            };
            field(
                element_ref(),
                &state,
                || false,
                ((), ()),
                ((), Room::fixture()),
                BoxEvents {
                    changed: |_: &str| {},
                    focused: || {},
                    dismiss: || {},
                    compose: |input| {
                        let asked = match input {
                            compose::Input::Box(BoxInput::Press { words, .. }) => {
                                format!("Send({words})")
                            }
                            other => format!("{other:?}"),
                        };
                        ASKED.with_borrow_mut(|all| all.push(asked));
                    },
                },
            )
        }
    }

    /// The box mounted with `shown`: its editor and the names and texts it mounted.
    fn sending(shown: compose::Composer) -> (Core<TextEngine>, nsh_core::NodeId, Vec<String>) {
        ASKED.with_borrow_mut(Vec::clear);
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        SHOWN.set(shown);
        core.mount_root(&Root::new::<Sending>(|| ()));
        let items = core.commit().expect("the box mounted").items;
        let input = items
            .iter()
            .find_map(|i| match i {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .expect("one editor");
        let said = items
            .iter()
            .filter_map(|item| match item {
                MountItem::ViewProps { props, .. } => {
                    props.accessibility.label.as_deref().map(str::to_owned)
                }
                MountItem::Text { text, .. } if !text.text.is_empty() => Some(text.text.clone()),
                MountItem::InputValue { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        (core, input, said)
    }

    #[test]
    fn the_ai_notice_fits_below_the_composer_and_gives_way_in_a_short_window() {
        use nsh_core::desktop::{WindowMode, WindowPlacement, WindowState};
        use nsh_core::geometry::Bounds;

        for (width, height, scale, online, held, visible) in [
            (520.0, 600.0, 1.0, true, None, true),
            (320.0, 920.0, 1.5, true, None, true),
            (320.0, 420.0, 1.5, true, None, false),
            (520.0, 600.0, 1.0, false, None, false),
            (520.0, 600.0, 1.0, true, Some(Why::NotSent), false),
        ] {
            let viewport = Extent::new(px(width), px(height));
            let bounds = Bounds::new(point(px(0.0), px(0.0)), viewport);
            let placement = WindowPlacement::new(WindowMode::Normal, bounds);
            let mut core = Core::new(TextEngine::default(), viewport);
            core.set_tokens(palette::tokens().expect("the product theme"));
            core.set_font_scale(scale);
            core.set_environment(Environment {
                window: viewport,
                window_state: Some(WindowState::new(bounds, placement)),
                font_scale: scale,
                ..Environment::default()
            });
            SHOWN.set(compose::Composer {
                online,
                held,
                ..compose::Composer::default()
            });
            core.mount_root(&Root::new::<Sending>(|| ()));
            let items = core.commit().expect("the shared box mounted").items;
            let editor = items
                .iter()
                .find_map(|item| match item {
                    MountItem::Input { id, .. } => core.measure(*id),
                    _ => None,
                })
                .expect("the editor stays mounted");
            let notice = items.iter().find_map(|item| match item {
                MountItem::Text { id, text, .. }
                    if text.text == "Kumo is an AI and can make mistakes." =>
                {
                    core.measure(*id)
                }
                _ => None,
            });
            assert_eq!(
                notice.is_some(),
                visible,
                "{width}×{height} at {scale}×, online={online}, held={held:?}"
            );
            assert!(editor.frame.size.height > px(0.0));
            if let Some(notice) = notice {
                assert!(notice.page.y >= editor.page.y + editor.frame.size.height);
                assert!(notice.page.y + notice.frame.size.height <= viewport.height);
            }
        }
    }

    /// The talk keys an empty box shows are a newly saved shortcut's at once, and leave once the
    /// keys are lost. Mutations: read the build's report instead of the keys' state; name the
    /// default whatever is saved.
    #[test]
    fn the_empty_composer_unmounts_its_keycaps_once_the_keys_are_lost() {
        ARMED.set(true);
        DRAFT.set(Some(String::new()));
        SHOWN.set(compose::Composer::default());
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Sending>(|| ()));
        let items = core.commit().expect("the box mounted").items;
        let caps = items
            .iter()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref()
                        == Some(format!("Hold {TALK} to speak").as_str()) =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .expect("the talk keys of a host with keys");
        assert!(core.measure(caps).is_some(), "shown at first");
        let custom = kumochi_protocol::message::ShortcutChord::new(1, Some(6)).unwrap();
        crate::platform::shortcut::save_chord_now(custom);
        core.run_component_tasks();
        let items = core.commit().expect("the keys changed").items;
        let named = items.iter().find_map(|item| match item {
            MountItem::AccessibilityLabel { id, label } if *id == caps => label.clone(),
            _ => None,
        });
        assert_eq!(
            named.as_deref(),
            Some(format!("Hold {CTRL} + F6 to speak").as_str())
        );
        assert!(
            items
                .iter()
                .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == "F6"))
        );
        assert!(core.measure(caps).is_some());
        crate::platform::shortcut::lose_keys_now();
        core.run_component_tasks();
        core.commit().expect("the keys left");
        assert!(core.measure(caps).is_none(), "gone once lost");
    }

    #[test]
    fn the_empty_composer_only_mounts_keycaps_and_their_name_on_hosts_with_keys() {
        use crate::platform::{Host as _, Os};
        use kumochi_shell_core::presence::role::{Capability, Role};

        let wired = Os::REPORT.get(Role::Keys) == Capability::Available;
        for draft in ["", "  \t"] {
            DRAFT.set(Some(draft.to_owned()));
            let (_, _, said) = sending(compose::Composer::default());
            for label in [
                CTRL.to_owned(),
                SECOND.to_owned(),
                format!("Hold {TALK} to speak"),
            ] {
                assert_eq!(said.contains(&label), wired, "{label}");
            }
        }
    }

    /// Which of row two's ends a screen reader hears, or None for an unmounted end.
    fn heard_ends(shown: compose::Composer, draft: &str) -> [Option<bool>; 3] {
        DRAFT.set(Some(draft.to_owned()));
        SHOWN.set(shown);
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Sending>(|| ()));
        let items = core.commit().expect("the box mounted").items;
        let hidden = |node: &nsh_core::NodeId| {
            items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if id == node => {
                    Some(props.accessibility.hidden)
                }
                _ => None,
            }) == Some(true)
        };
        let strings = catalog();
        [
            strings.with_keys(
                Text::MessageTalkKeys,
                kumochi_shell_core::input::shortcut::DEFAULT,
            ),
            strings.get(Text::MessageSend),
            strings.get(Text::MessageStop),
        ]
        .map(|label| {
            let end = items.iter().find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref() == Some(label.as_str()) =>
                {
                    Some(*id)
                }
                MountItem::Text { id, text, .. } if text.text == label => Some(*id),
                _ => None,
            })?;
            let mut path = vec![end];
            while let Some(parent) = items.iter().rev().find_map(|item| match item {
                MountItem::Insert { parent, child, .. } if Some(child) == path.last() => {
                    Some(*parent)
                }
                _ => None,
            }) {
                path.push(parent);
            }
            Some(!path.iter().any(hidden))
        })
    }

    #[test]
    fn only_the_end_the_box_shows_is_heard_keys_then_send_then_stop() {
        use crate::platform::{Host as _, Os};
        use kumochi_shell_core::presence::role::{Capability, Role};

        let wired = Os::REPORT.get(Role::Keys) == Capability::Available;
        let online = compose::Composer {
            online: true,
            ..compose::Composer::default()
        };
        let working = compose::Composer {
            working: true,
            ..online.clone()
        };
        assert_eq!(
            [
                heard_ends(online.clone(), ""),
                heard_ends(online, "hi"),
                heard_ends(working, "hi"),
            ],
            [
                [wired.then_some(true), Some(false), Some(false)],
                [wired.then_some(false), Some(true), Some(false)],
                [wired.then_some(false), Some(false), Some(true)]
            ]
        );
    }

    #[test]
    fn offline_the_words_stay_and_send_says_why_it_cannot_be_pressed() {
        let (_, _, said) = sending(compose::Composer::default());
        assert!(
            said.iter()
                .any(|s| s == &catalog().get(Text::MessageSendOffline)),
            "{said:?}"
        );
        assert!(
            said.iter()
                .any(|s| s == &catalog().get(Text::MessageOffline)),
            "{said:?}"
        );
        assert!(
            said.iter().any(|s| s == "hello"),
            "the words stay: {said:?}"
        );
    }

    #[test]
    fn a_short_composer_keeps_one_full_line_when_only_text_size_changes() {
        let viewport = Extent::new(px(402.0), px(94.0));
        let mut core = Core::new(TextEngine::default(), viewport);
        core.set_tokens(palette::tokens().expect("the product theme"));
        SHOWN.set(compose::Composer {
            online: true,
            ..compose::Composer::default()
        });
        DRAFT.set(Some("gyp".into()));
        core.mount_root(&Root::new::<Sending>(|| ()));
        let mut items = core.commit().expect("the online composer").items;
        let input = items
            .iter()
            .find_map(|item| match item {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the editor");
        let send = items
            .iter()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref() == Some("Send")
                        && !props.accessibility.state.disabled =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .expect("enabled Send");
        core.set_states(input, nsh_core::tailwind::state::FOCUSED);
        let focused = core.commit().expect("the focused composer");
        let card = focused
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::ViewStyle { id, style }
                    if style.outline.is_visible() && holds(&items, *id, input) =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .expect("the card with the focus ring");
        for (font_scale, pitch) in [(1.5, px(30.0)), (1.0, px(20.0))] {
            core.set_font_scale(font_scale);
            core.set_environment(Environment {
                window: viewport,
                font_scale,
                pixel_ratio: 1.0,
                ..Environment::default()
            });
            items.extend(core.commit().expect("the text size changed").items);
            let latest = || items.iter().rev();
            let line = latest().find_map(|item| match item {
                MountItem::Input { id, config } if *id == input => Some(config.style.line_height),
                _ => None,
            });
            assert_eq!(line, Some(pitch));
            let client = latest()
                .find_map(|item| match item {
                    MountItem::InputContent { id, content } if *id == input => Some(*content),
                    _ => None,
                })
                .expect("the editor's content box");
            assert_eq!(client.size.height, pitch, "the full configured line fits");
            let editor = core.measure(input).expect("the same editor");
            let frame = core.measure(card).expect("the same card");
            let button = core.measure(send).expect("the same Send button");
            let card_bottom = frame.page.y + frame.frame.size.height;
            assert!(frame.page.y >= px(4.0) && card_bottom + px(4.0) <= viewport.height);
            assert!(editor.page.y + client.origin.y + client.size.height <= button.page.y);
            assert_eq!(button.frame.size.height, px(28.0));
            assert!(button.page.y + button.frame.size.height + px(3.0) <= card_bottom);
        }
    }

    #[test]
    fn the_chip_names_the_model_and_its_level_or_asks_for_one() {
        use crate::platform::shell::chat::pick::{ChipShown, ModelShown};
        for (model, expected) in [
            (
                ModelShown::Model {
                    name: "Luna".into(),
                    effort: Some(Text::EffortXHigh),
                },
                "Luna · Extra high",
            ),
            (
                ModelShown::Model {
                    name: "Plain".into(),
                    effort: None,
                },
                "Plain",
            ),
            (ModelShown::PickAnother, "Pick another"),
            (ModelShown::Unknown, "Choose a model"),
            (ModelShown::Checking, "Checking this chat's model"),
        ] {
            let (_, _, said) = sending(compose::Composer {
                online: true,
                chip: ChipShown {
                    model,
                    read_only: false,
                    picker: None,
                },
                ..compose::Composer::default()
            });
            assert!(said.iter().any(|s| s == expected), "{expected}: {said:?}");
        }
    }

    #[test]
    fn a_question_names_the_task_and_offers_not_now_and_send_and_stop_it() {
        let (_, _, said) = sending(compose::Composer {
            online: true,
            working: false,
            stops: false,
            asking: Some(Asking {
                task: Some("Pricing notes".into()),
                offer: None,
            }),
            ..compose::Composer::default()
        });
        for expected in [
            "Pricing notes is working. Sending this stops it.",
            "Not now",
            "Send and stop it",
        ] {
            assert!(
                said.iter().any(|s| s == expected),
                "{expected:?} in {said:?}"
            );
        }
    }

    /// The box asking its question, beside a control outside it, and "Withdraw" closing the
    /// question (the working task ended).
    struct Withdrawn;

    impl Component for Withdrawn {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            use nsh_base::button;

            let composer = signal(compose::Composer {
                online: true,
                asking: Some(Asking {
                    task: Some("Pricing notes".into()),
                    offer: None,
                }),
                ..compose::Composer::default()
            });
            let state = BoxState {
                composer,
                ..BoxState::fixture("hello", signal(true))
            };
            view()
                .size_full()
                .child(
                    button()
                        .accessibility_label("Withdraw")
                        .on_press(move || composer.update(|c| c.asking = None)),
                )
                .child(button().accessibility_label("Elsewhere"))
                .child(field(
                    element_ref(),
                    &state,
                    || false,
                    ((), ()),
                    ((), Room::fixture()),
                    BoxEvents {
                        changed: |_: &str| {},
                        focused: || {},
                        dismiss: || {},
                        compose: |_| {},
                    },
                ))
        }
    }

    /// A closing question gives the focus back to the editor only when the focus was in it.
    /// Mutation: close with an unconditional `field.focus()`, as before.
    #[test]
    fn a_question_that_closes_returns_the_focus_to_the_editor_only_from_inside_it() {
        use nsh_core::tailwind::state::FOCUSED;
        use nsh_core::{Command, EventKind, EventPayload};

        for (held, to_editor) in [("Not now", true), ("Elsewhere", false)] {
            let mut core = Core::new(
                TextEngine::default(),
                Extent::new(Points(520.0), Points(600.0)),
            );
            core.set_tokens(palette::tokens().expect("the product theme"));
            core.mount_root(&Root::new::<Withdrawn>(|| ()));
            let mut items = core.commit().expect("the box mounted").items;
            let button = |core: &Core<TextEngine>, items: &[MountItem], label: &str| {
                let is_button = |node: &nsh_core::NodeId| {
                    items.iter().any(|item| {
                        matches!(item, MountItem::ViewProps { id, props } if id == node
                            && props.accessibility.role == nsh_core::AccessibilityRole::Button)
                    })
                };
                let named = items.iter().find_map(|item| match item {
                    MountItem::ViewProps { id, props }
                        if props.accessibility.label.as_deref() == Some(label) && is_button(id) =>
                    {
                        Some(*id)
                    }
                    _ => None,
                });
                named
                    .or_else(|| {
                        let text = items.iter().find_map(|item| match item {
                            MountItem::Text { id, text, .. } if text.text == label => Some(*id),
                            _ => None,
                        })?;
                        let mut path = Vec::new();
                        core.key_path(text, &mut path);
                        path.into_iter().find(|node| is_button(node))
                    })
                    .unwrap_or_else(|| panic!("no button reads {label:?}"))
            };
            let editor = items
                .iter()
                .find_map(|item| match item {
                    MountItem::Input { id, .. } => Some(*id),
                    _ => None,
                })
                .expect("one editor");
            core.set_states(button(&core, &items, held), FOCUSED);
            drop(core.commit());
            assert!(core.component_event(
                button(&core, &items, "Withdraw"),
                EventKind::Press,
                &EventPayload::Press(nsh_core::PressEvent::default())
            ));
            let mut batch = core.commit().map_or_else(Vec::new, |batch| batch.items);
            core.run_component_tasks();
            core.run_frame(nsh_core::time::now());
            core.run_component_tasks();
            batch.extend(core.commit().map_or_else(Vec::new, |batch| batch.items));
            items.extend(batch.iter().cloned());
            let focused: Vec<_> = batch
                .iter()
                .filter_map(|item| match item {
                    MountItem::Command {
                        id,
                        command: Command::Focus,
                    } if *id == editor => Some(*id),
                    _ => None,
                })
                .collect();
            assert_eq!(
                focused,
                if to_editor { vec![editor] } else { Vec::new() },
                "{held}"
            );
        }
    }

    thread_local! {
        /// The offers the `Replaced` fixture shows, in order: the question, then its replacement.
        static REPLACED: std::cell::RefCell<Option<(Offer, Offer)>> = const { std::cell::RefCell::new(None) };
        static HEARD: std::cell::RefCell<Vec<BoxInput>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// The box asking a question, and a control outside it that replaces that question.
    struct Replaced;

    impl Component for Replaced {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            use nsh_base::button;

            let (first, second) =
                REPLACED.with(|offers| offers.borrow().expect("the offers are set"));
            let composer = signal(compose::Composer {
                online: true,
                asking: Some(Asking {
                    task: Some("Pricing notes".into()),
                    offer: Some(first),
                }),
                ..compose::Composer::default()
            });
            let state = BoxState {
                composer,
                ..BoxState::fixture("hello", signal(true))
            };
            view()
                .size_full()
                .child(button().accessibility_label("Replace").on_press(move || {
                    composer.update(|c| {
                        c.asking = Some(Asking {
                            task: Some("Pricing notes".into()),
                            offer: Some(second),
                        });
                    });
                }))
                .child(field(
                    element_ref(),
                    &state,
                    || false,
                    ((), ()),
                    ((), Room::fixture()),
                    BoxEvents {
                        changed: |_: &str| {},
                        focused: || {},
                        dismiss: || {},
                        compose: |input| {
                            if let compose::Input::Box(input) = input {
                                HEARD.with(|heard| heard.borrow_mut().push(input));
                            }
                        },
                    },
                ))
        }
    }

    /// A press on one question's button answers nothing once another question replaced it: each
    /// offer's row is remade, so the release of the old press finds no listener.
    /// Mutation: the row kept mounted, its press reading the offer when it fires.
    #[test]
    fn a_press_that_started_on_a_replaced_question_answers_nothing() {
        use kumochi_protocol::message::{RunId, ThreadId, WorkingTask};
        use kumochi_shell_core::custody::{Custody, Facts, Pressed, Reader, SlotKey};
        use kumochi_shell_core::presence::typing::Admission;
        use nsh_core::{EventKind, EventPayload};

        let offer = |custody: &mut Custody, working| {
            let facts = Facts {
                pair: Some(1),
                admission: Admission::Proceed,
                main: Some(ThreadId(1)),
                turn: 1,
                working: Some(working),
                connected: kumochi_shell_core::threads::chat::Connected::Something,
                needs_you: &[],
                to: Reader::Unknown { local: false },
            };
            match custody.press_canned(SlotKey::Kumo, &facts) {
                Pressed::Asked(offer) => offer,
                other => panic!("no offer: {other:?}"),
            }
        };
        let mut custody = Custody::default();
        let working = |run| WorkingTask {
            thread: ThreadId(8),
            run: RunId(run),
        };
        let (first, second) = (
            offer(&mut custody, working(1)),
            offer(&mut custody, working(2)),
        );
        assert_ne!(first, second);
        REPLACED.with(|offers| *offers.borrow_mut() = Some((first, second)));
        HEARD.with(|heard| heard.borrow_mut().clear());

        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Replaced>(|| ()));
        let mut items = core.commit().expect("the box mounted").items;
        let button = |core: &Core<TextEngine>, items: &[MountItem], label: &str| {
            let is_button = |node: &nsh_core::NodeId| {
                items.iter().any(|item| {
                    matches!(item, MountItem::ViewProps { id, props } if id == node
                        && props.accessibility.role == nsh_core::AccessibilityRole::Button)
                })
            };
            let named = items.iter().find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.label.as_deref() == Some(label) && is_button(id) =>
                {
                    Some(*id)
                }
                _ => None,
            });
            named
                .or_else(|| {
                    let text = items.iter().find_map(|item| match item {
                        MountItem::Text { id, text, .. } if text.text == label => Some(*id),
                        _ => None,
                    })?;
                    let mut path = Vec::new();
                    core.key_path(text, &mut path);
                    path.into_iter().find(|node| is_button(node))
                })
                .unwrap_or_else(|| panic!("no button reads {label:?}"))
        };
        let old = button(&core, &items, "Send and stop it");
        assert!(core.component_event(
            button(&core, &items, "Replace"),
            EventKind::Press,
            &EventPayload::Press(nsh_core::PressEvent::default())
        ));
        let mut batch = core.commit().map_or_else(Vec::new, |batch| batch.items);
        core.run_component_tasks();
        core.run_frame(nsh_core::time::now());
        core.run_component_tasks();
        batch.extend(core.commit().map_or_else(Vec::new, |batch| batch.items));
        items.extend(batch);
        // The release of the press that went down on the old question.
        let _ = core.component_event(
            old,
            EventKind::Press,
            &EventPayload::Press(nsh_core::PressEvent::default()),
        );
        drop(core.commit());
        HEARD.with(|heard| {
            let heard = heard.borrow();
            assert!(heard.is_empty(), "{heard:?}");
        });
    }

    /// An edit while a question shows tells the pump the words changed, and with no question it
    /// tells it nothing. Mutation: drop that in the field's `on_change`, or tell it without a
    /// question.
    #[test]
    fn editing_the_words_tells_the_pump_while_a_question_shows_and_only_then() {
        use nsh_core::{EventKind, EventPayload};

        for (asking, closed) in [
            (
                Some(Asking {
                    task: Some("Pricing notes".into()),
                    offer: None,
                }),
                vec!["Edited".to_owned()],
            ),
            (None, Vec::new()),
        ] {
            let (mut core, input, _) = sending(compose::Composer {
                online: true,
                asking,
                ..compose::Composer::default()
            });
            let typed = EventPayload::Text {
                text: "hello there".into(),
                count: 1,
                stamp: core.input_stamp(input),
                splice: None,
            };
            core.component_event(input, EventKind::ChangeText, &typed);
            assert_eq!(ASKED.with_borrow(Clone::clone), closed);
        }
    }

    #[test]
    fn enter_asks_to_send_the_words_and_a_line_break_asks_nothing() {
        use nsh_core::{EventKind, EventPayload, PayloadValue};

        let (mut core, input, _) = sending(compose::Composer {
            online: true,
            ..compose::Composer::default()
        });
        // A line break (Shift + Enter) is reported as a key press of Enter, and no submit.
        let key = EventPayload::Map(vec![("key", PayloadValue::Str("Enter".into()))]);
        core.component_event(input, EventKind::KeyPress, &key);
        assert_eq!(ASKED.with_borrow(Clone::clone), Vec::<String>::new());
        let submit = EventPayload::Text {
            text: "hello".into(),
            count: 1,
            stamp: core.input_stamp(input),
            splice: None,
        };
        core.component_event(input, EventKind::SubmitEditing, &submit);
        assert_eq!(ASKED.with_borrow(Clone::clone), ["Send(hello)"]);
    }

    /// Enter made on words older than the box's newest write asks nothing: the field doesn't show
    /// the draft yet. Mutation: press on any Enter.
    #[test]
    fn enter_on_older_words_asks_nothing() {
        use nsh_core::{EventKind, EventPayload};

        DRAFT.set(Some("for task 4".into()));
        let (mut core, input, _) = sending(compose::Composer {
            online: true,
            ..compose::Composer::default()
        });
        let submit = EventPayload::Text {
            text: "for task".into(),
            count: 1,
            stamp: core.input_stamp(input) - 1,
            splice: None,
        };
        core.component_event(input, EventKind::SubmitEditing, &submit);
        assert_eq!(ASKED.with_borrow(Clone::clone), Vec::<String>::new());
    }

    /// Enter presses the box's own draft whatever words the native submit carried, as a late
    /// submit of the words another pane showed; the press's source lets custody refuse a stale
    /// one. Mutation: send the submit's own words.
    #[test]
    fn enter_presses_the_box_s_own_draft_whatever_the_submit_carries() {
        use nsh_core::{EventKind, EventPayload};

        DRAFT.set(Some("for task 4".into()));
        let (mut core, input, _) = sending(compose::Composer {
            online: true,
            ..compose::Composer::default()
        });
        for words in ["for task 3", "for task 4"] {
            let submit = EventPayload::Text {
                text: words.into(),
                count: 1,
                stamp: core.input_stamp(input),
                splice: None,
            };
            core.component_event(input, EventKind::SubmitEditing, &submit);
        }
        assert_eq!(
            ASKED.with_borrow(Clone::clone),
            ["Send(for task 4)", "Send(for task 4)"]
        );
    }

    const HISTORY: &str = "An earlier answer";
    type NoticeProjection = (bool, Option<Text>);
    thread_local! {
        static NOTICE_UPDATES: std::cell::Cell<Option<async_channel::Receiver<NoticeProjection>>> =
            const { std::cell::Cell::new(None) };
    }

    struct NoticeBox;

    impl Component for NoticeBox {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let refused = signal(None);
            let state = BoxState {
                refusal: computed(move || refused.get()),
                ..BoxState::fixture("kept draft", signal(true))
            };
            let updates = NOTICE_UPDATES.take().expect("one projection feed");
            nsh_core::element::spawn(async move {
                while let Ok((online, refusal)) = updates.recv().await {
                    state.composer.update(|c| c.online = online);
                    refused.set(refusal);
                }
            });
            field(
                element_ref(),
                &state,
                || false,
                ((), text(HISTORY)),
                ((), Room::fixture()),
                quiet(),
            )
        }
    }

    #[test]
    fn chat_presents_the_offline_reason_above_history_until_refused_or_reconnected() {
        const OFFLINE: &str = "Not connected to the background process. Your message stays here.";
        const REFUSED: &str = "That message is too long to send.";
        let (send, updates) = async_channel::unbounded();
        NOTICE_UPDATES.set(Some(updates));
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<NoticeBox>(|| ()));
        let online = core.commit().expect("online composer").items;
        let paragraph = |items: &[MountItem], copy: &str| {
            items.iter().find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == copy => Some(*id),
                _ => None,
            })
        };
        let words = |items: &[MountItem], node, expected: &str| {
            assert_eq!(
                items.iter().rev().find_map(|item| match item {
                    MountItem::Text { id, text, .. } if *id == node => Some(text.text.as_str()),
                    _ => None,
                }),
                Some(expected),
                "text update on {node}",
            );
        };
        let history = paragraph(&online, HISTORY).expect("the history row");
        let editor = online
            .iter()
            .find_map(|item| match item {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the editor");
        let placement = |core: &Core<TextEngine>, id| core.measure(id).expect("laid out");
        let normal_top = placement(&core, history).page.y;
        let project = |core: &mut Core<TextEngine>, shown| {
            send.try_send(shown).unwrap();
            core.run_component_tasks();
            core.commit().expect("the changed projection").items
        };
        let disconnected = project(&mut core, (false, None));
        let offline = paragraph(&disconnected, OFFLINE).expect("the offline reason");
        let notice = placement(&core, offline);
        assert!(notice.frame.size.height.0 >= 20.0);
        assert!(notice.page.y + notice.frame.size.height <= placement(&core, history).page.y);
        words(&online, offline, "");

        let refused = project(&mut core, (false, Some(Text::TurnTooLong)));
        let refusal = paragraph(&refused, REFUSED).expect("the refusal");
        assert_ne!(offline, refusal);
        words(&online, refusal, "");
        words(&refused, offline, "");
        let history_row = placement(&core, history);
        let reason = placement(&core, refusal);
        assert_eq!(history_row.page.y, normal_top);
        assert!(reason.frame.size.height.0 >= 20.0);
        assert!(history_row.page.y + history_row.frame.size.height <= reason.page.y);
        assert!(reason.page.y + reason.frame.size.height <= placement(&core, editor).page.y);

        let resumed = project(&mut core, (false, None));
        words(&resumed, offline, OFFLINE);
        words(&resumed, refusal, "");
        let reconnected = project(&mut core, (true, None));
        words(&reconnected, offline, "");
        assert_eq!(placement(&core, history).page.y, normal_top);

        for node in [offline, refusal] {
            let props = [&online, &disconnected, &refused, &resumed, &reconnected]
                .into_iter()
                .rev()
                .find_map(|batch| {
                    batch.iter().rev().find_map(|item| match item {
                        MountItem::ViewProps { id, props } if *id == node => {
                            Some(&props.accessibility)
                        }
                        _ => None,
                    })
                })
                .expect("the text leaf's own final accessibility props");
            assert_eq!(props.live_region, LiveRegion::Polite);
            assert!(!props.hidden);
        }
    }

    thread_local! {
        static PROJECTED: std::cell::Cell<Option<async_channel::Receiver<compose::Composer>>> =
            const { std::cell::Cell::new(None) };
    }

    /// The box under a feed of the pump's projections.
    struct Projected<const SCROLLED: bool = false>;

    impl<const SCROLLED: bool> Component for Projected<SCROLLED> {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let editors = crate::platform::box_editor::Editors::new();
            let state = BoxState {
                editor: BoxEditor::new(editors),
                ..BoxState::fixture("", signal(true))
            };
            let updates = PROJECTED.take().expect("one projection feed");
            nsh_core::element::spawn(async move {
                while let Ok(shown) = updates.recv().await {
                    state.composer.set(shown);
                    editors.took_for_tests("spoken");
                }
            });
            field(
                element_ref(),
                &state,
                || false,
                (
                    (),
                    if SCROLLED {
                        nsh_core::element::scroll()
                            .flex_1()
                            .min_h(px(0.0))
                            .child(view().h(px(1200.0)).child(text(HISTORY)))
                            .into_element()
                    } else {
                        text(HISTORY).into_element()
                    },
                ),
                (view(), Room::fixture()),
                quiet(),
            )
        }
    }

    pub(in crate::platform) fn mounted_box_text(
        shown: impl IntoIterator<Item = compose::Composer>,
    ) -> Vec<String> {
        let (send, updates) = async_channel::unbounded();
        PROJECTED.set(Some(updates));
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(360.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Projected>(|| ()));
        let mut items = core.commit().expect("the box mounted").items;
        for composer in shown {
            send.try_send(composer).unwrap();
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                items.extend(batch.items);
            }
        }
        items
            .into_iter()
            .filter_map(|item| match item {
                MountItem::Text { text, .. } => Some(text.text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_drawing_notice_is_polite_once_without_moving_the_reader() {
        use kumochi_protocol::message::ThreadId;
        use kumochi_shell_core::custody::{Custody, SlotKey};
        use nsh_core::Command;

        const LINE: &str = "No drawing came back.";
        let (send, updates) = async_channel::unbounded();
        PROJECTED.set(Some(updates));
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(360.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Projected<true>>(|| ()));
        let mounted = core.commit().expect("the box mounted").items;
        let find_text = |items: &[MountItem], words| {
            items.iter().find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == words => Some(*id),
                _ => None,
            })
        };
        let history = find_text(&mounted, HISTORY).expect("earlier answer");
        let scroll = mounted
            .iter()
            .find_map(|item| match item {
                MountItem::ScrollContent { id, size } if size.height == px(1200.0) => Some(*id),
                _ => None,
            })
            .expect("history viewport with room to scroll");
        let project = |core: &mut Core<TextEngine>, slot, reply_notice, given_back| {
            send.try_send(compose::Composer {
                slot: Some((slot, Custody::default().pane())),
                online: true,
                reply_notice,
                given_back,
                ..compose::Composer::default()
            })
            .unwrap();
            core.run_component_tasks();
            core.commit()
                .into_iter()
                .flat_map(|b| b.items)
                .collect::<Vec<_>>()
        };
        drop(project(&mut core, SlotKey::Kumo, None, None));
        let before_scroll = core.measure(history).expect("earlier answer").page.y;
        core.set_scroll_offset(scroll, nsh_core::element::point(px(0.0), px(130.0)), 0);
        let resting = core
            .measure(history)
            .expect("scrolled earlier answer")
            .page
            .y;
        assert_eq!(before_scroll - resting, px(130.0));

        let notice = Some(Text::DrawingNotReturned);
        let changed = project(&mut core, SlotKey::Kumo, notice, None);
        let node = find_text(&changed, LINE).expect("the mounted warning got its text");
        let region = |items: &[MountItem]| {
            items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == node => {
                    Some(props.accessibility.live_region)
                }
                _ => None,
            })
        };
        assert_eq!(region(&mounted), Some(LiveRegion::Polite));
        assert_eq!(
            region(&changed),
            None,
            "the updated text was already polite"
        );
        assert!(!changed.iter().any(|item| matches!(
            item,
            MountItem::ScrollBy { .. }
                | MountItem::Command {
                    command: Command::Focus | Command::Blur | Command::ScrollTo { .. },
                    ..
                }
        )));
        assert_eq!(
            core.measure(history).expect("the same answer").page.y,
            resting
        );
        let returned_words = Some(Said::Text(Text::HoldLostRestored));
        drop(project(&mut core, SlotKey::Kumo, notice, returned_words));
        let uncovered = project(&mut core, SlotKey::Kumo, notice, None);
        assert_eq!(find_text(&uncovered, LINE), Some(node));
        assert_eq!(region(&uncovered), Some(LiveRegion::None));

        drop(project(&mut core, SlotKey::Task(ThreadId(9)), None, None));
        let back = project(&mut core, SlotKey::Kumo, notice, None);
        assert_eq!(find_text(&back, LINE), Some(node));
        assert_eq!(region(&back), Some(LiveRegion::None));

        let returned = project(&mut core, SlotKey::Kumo, notice, returned_words);
        assert_eq!(
            find_text(&returned, "Not sent. Your words are in the box."),
            Some(node)
        );
        assert_eq!(region(&returned), Some(LiveRegion::Polite));
        let back = project(&mut core, SlotKey::Kumo, notice, None);
        assert_eq!(find_text(&back, LINE), Some(node));
        assert_eq!(region(&back), Some(LiveRegion::None));
    }

    /// What the draft says, the unsent item with the brain's reason and whether a picture was lost
    /// with it, and the line that shows.
    type Unsent = (
        Option<Said>,
        Option<(Why, Option<ErrorKey>, bool)>,
        &'static str,
    );

    const UNSENT: [Unsent; 8] = [
        (
            Some(Said::Text(Text::HoldLostRestored)),
            None,
            "Not sent. Your words are in the box.",
        ),
        (
            Some(Said::Error(ErrorKey::LocalUnsent)),
            None,
            "The model changed, so this wasn't sent. You wrote it for the model on this computer.",
        ),
        (
            None,
            Some((Why::NotSent, None, false)),
            "Not sent. Your message is kept.",
        ),
        (
            None,
            Some((Why::NotSent, None, true)),
            "Not sent. Your message is kept. The picture wasn't kept.",
        ),
        (
            Some(Said::Text(Text::PictureNotKept)),
            None,
            "The picture wasn't kept.",
        ),
        (
            Some(Said::Text(Text::TurnNotSentPictured)),
            None,
            "Not sent. Try again. The picture wasn't kept.",
        ),
        (
            Some(Said::ErrorPictured(ErrorKey::LocalUnsent)),
            None,
            "The model changed, so this wasn't sent. You wrote it for the model on this computer. \
             The picture wasn't kept.",
        ),
        (
            None,
            Some((Why::NotSent, Some(ErrorKey::LocalUnsent), false)),
            "Not sent. Your message is kept. The model changed, so this wasn't sent. You wrote \
             it for the model on this computer.",
        ),
    ];

    /// What is said of words that came back, and of an unsent item, stands in full between the
    /// conversation and the field, in a text mounted before it so its change is announced. Coming
    /// back to its conversation it shows again and isn't announced again. The draft's line goes
    /// with the first edit, and stands again for words that come back later. Mutations: mount the
    /// item's text as it comes; announce on each return; keep the line past an edit; never forget
    /// the edit.
    #[test]
    fn words_that_came_back_unsent_say_so_beside_the_field_and_are_announced_once() {
        use kumochi_protocol::message::ThreadId;
        use kumochi_shell_core::custody::{Custody, SlotKey};

        let on =
            |slot, given_back, held: Option<(Why, Option<ErrorKey>, bool)>| compose::Composer {
                slot: Some((slot, Custody::default().pane())),
                given_back,
                held: held.map(|(why, ..)| why),
                held_for: held.and_then(|(_, reason, _)| reason),
                held_pictured: held.is_some_and(|(.., pictured)| pictured),
                ..compose::Composer::default()
            };
        for (given_back, held, copy) in UNSENT {
            let (send, updates) = async_channel::unbounded();
            PROJECTED.set(Some(updates));
            let mut core = Core::new(
                TextEngine::default(),
                Extent::new(Points(360.0), Points(600.0)),
            );
            core.set_tokens(palette::tokens().expect("the product theme"));
            core.mount_root(&Root::new::<Projected>(|| ()));
            let mounted = core.commit().expect("the box mounted").items;
            let project = |core: &mut Core<TextEngine>, shown| {
                send.try_send(shown).unwrap();
                core.run_component_tasks();
                core.commit().expect("the changed projection").items
            };
            let text_of = |items: &[MountItem], node| {
                items.iter().rposition(|item| {
                    matches!(item, MountItem::Text { id, text, .. }
                        if *id == node && text.text == copy)
                })
            };
            let region_of = |items: &[MountItem], node| {
                items
                    .iter()
                    .enumerate()
                    .rev()
                    .find_map(|(at, item)| match item {
                        MountItem::ViewProps { id, props } if *id == node => {
                            Some((at, props.accessibility.live_region))
                        }
                        _ => None,
                    })
            };

            let shown = project(&mut core, on(SlotKey::Kumo, given_back, held));
            let node = shown.iter().find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == copy => Some(*id),
                _ => None,
            });
            let node = node.unwrap_or_else(|| panic!("no text says {copy:?}"));
            let region = region_of(&mounted, node).map(|(_, region)| region);
            assert_eq!(region, Some(LiveRegion::Polite), "{copy}: mounted before");
            assert_eq!(region_of(&shown, node), None, "{copy}: and still polite");
            let find = |copy: &str| {
                mounted.iter().find_map(|item| match item {
                    MountItem::Text { id, text, .. } if text.text == copy => Some(*id),
                    _ => None,
                })
            };
            let input = mounted.iter().find_map(|item| match item {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            });
            let input = input.expect("the field");
            let place = |id| core.measure(id).expect("laid out");
            let history = place(find(HISTORY).expect("the history row"));
            let notice = place(node);
            assert!(notice.frame.size.height.0 >= 20.0, "{copy}: a whole line");
            assert!(history.page.y + history.frame.size.height <= notice.page.y);
            assert!(notice.page.y + notice.frame.size.height <= place(input).page.y);

            let task = SlotKey::Task(ThreadId(9));
            assert_eq!(
                text_of(&project(&mut core, on(task, None, None)), node),
                None
            );
            let back = project(&mut core, on(SlotKey::Kumo, given_back, held));
            let said = text_of(&back, node).expect("it stands again");
            let (at, region) = region_of(&back, node).expect("its region changed");
            assert_eq!(region, LiveRegion::None, "{copy}: not announced again");
            assert!(at < said, "{copy}: silent before its words come");

            if given_back.is_some() {
                first_edit(&mut core, input, "spoken on");
                let edited = core.commit().expect("the line goes").items;
                let gone = edited.iter().any(|item| {
                    matches!(item, MountItem::Text { id, text, .. }
                        if *id == node && text.text != copy)
                });
                assert!(gone, "an edit takes the line");
                let region = region_of(&edited, node).map(|(_, region)| region);
                assert_eq!(region, Some(LiveRegion::Polite), "the next one is news");

                drop(project(&mut core, on(task, None, None)));
                let next = project(&mut core, on(SlotKey::Kumo, given_back, held));
                assert!(text_of(&next, node).is_some(), "untouched words again");
            }
        }
    }

    /// The slot's unsent item says why in a notice a screen reader hears politely, and Restore
    /// posts the field's words with its source. Mutation: post nothing on Restore, or say "Not
    /// sent" for an unknown delivery.
    #[test]
    fn the_held_item_says_why_and_restore_posts_the_field() {
        use nsh_core::{EventKind, EventPayload};

        let strings = catalog();
        for (why, copy) in [
            (Why::NotSent, strings.get(Text::TurnUnsentKept)),
            (Why::DeliveryUnknown, strings.get(Text::TurnDeliveryUnknown)),
        ] {
            ASKED.with_borrow_mut(Vec::clear);
            DRAFT.set(Some("typed".into()));
            SHOWN.set(compose::Composer {
                online: true,
                held: Some(why),
                ..compose::Composer::default()
            });
            let mut core = Core::new(
                TextEngine::default(),
                Extent::new(Points(520.0), Points(600.0)),
            );
            core.set_tokens(palette::tokens().expect("the product theme"));
            core.mount_root(&Root::new::<Sending>(|| ()));
            let items = core.commit().expect("the box mounted").items;
            let leaf = |copy: &str| {
                items.iter().find_map(|item| match item {
                    MountItem::Text { id, text, .. } if text.text == copy => Some(*id),
                    _ => None,
                })
            };
            let notice = leaf(&copy).unwrap_or_else(|| panic!("{why:?}'s notice"));
            let live = items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == notice => {
                    Some(props.accessibility.live_region)
                }
                _ => None,
            });
            assert_eq!(live, Some(LiveRegion::Polite), "{why:?}");
            let label = leaf(&strings.get(Text::TurnUnsentRestore)).expect("Restore's label");
            let mut path = Vec::new();
            core.key_path(label, &mut path);
            let restore = path
                .into_iter()
                .find(|node| {
                    items.iter().any(|item| {
                        matches!(item, MountItem::ViewProps { id, props } if id == node
                            && props.accessibility.role == nsh_core::AccessibilityRole::Button)
                    })
                })
                .expect("Restore is a button");
            assert!(core.component_event(
                restore,
                EventKind::Press,
                &EventPayload::Press(PressEvent::default())
            ));
            core.run_component_tasks();
            let asked = ASKED.with_borrow(Clone::clone);
            let [asked] = asked.as_slice() else {
                panic!("{why:?}: one post, {asked:?}");
            };
            assert!(
                asked.starts_with("Box(Restore {") && asked.ends_with("len: 5 })"),
                "{asked}"
            );
        }
    }

    thread_local! {
        static GONE: std::cell::Cell<Option<async_channel::Sender<()>>> = const { std::cell::Cell::new(None) };
    }

    /// A box whose host content goes away, as a discarded panel's or a closed window's does.
    struct Unmounting;

    impl Component for Unmounting {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let shows = signal(true);
            let (go, going) = async_channel::bounded(1);
            GONE.set(Some(go));
            drop(nsh_core::element::spawn(async move {
                if going.recv().await.is_ok() {
                    shows.set(false);
                }
            }));
            view().size_full().child(when(
                move || shows.get(),
                move || {
                    let events = BoxEvents {
                        changed: |_: &str| {},
                        focused: || {},
                        dismiss: || {},
                        compose: |input| {
                            ASKED.with_borrow_mut(|all| all.push(format!("{input:?}")));
                        },
                    };
                    let state = BoxState::fixture("draft", signal(true));
                    field(
                        element_ref(),
                        &state,
                        || false,
                        ((), ()),
                        ((), Room::fixture()),
                        events,
                    )
                },
            ))
        }
    }

    /// The box's host content going away takes the field with it, and the box leaves with its
    /// words on the way out. Mutation: make the editor's state under the field's owner.
    #[test]
    fn a_box_whose_content_goes_leaves_with_its_words() {
        ASKED.with_borrow_mut(Vec::clear);
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Unmounting>(|| ()));
        drop(core.commit().expect("the box mounted"));
        ASKED.with_borrow_mut(Vec::clear);
        GONE.take()
            .expect("mounted")
            .try_send(())
            .expect("the view waits");
        core.run_component_tasks();
        let gone = core.commit().expect("the box went").items;
        assert!(gone.iter().any(|i| matches!(i, MountItem::Delete { .. })));
        let asked = ASKED.with_borrow(Clone::clone);
        let [left] = asked.as_slice() else {
            panic!("one post: {asked:?}");
        };
        assert!(
            left.starts_with("Box(Leave {") && left.ends_with("len: 5 })"),
            "{left}"
        );
    }

    thread_local! {
        static ADMIT: std::cell::Cell<Option<async_channel::Sender<bool>>> = const { std::cell::Cell::new(None) };
    }

    /// A box on Kumo's projected slot whose host is admitted or hidden as the test says.
    struct Hidden;

    impl Component for Hidden {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            use kumochi_shell_core::custody::{Custody, SlotKey};

            let admitted = signal(false);
            let (admit, admits) = async_channel::unbounded();
            ADMIT.set(Some(admit));
            drop(nsh_core::element::spawn(async move {
                while let Ok(shown) = admits.recv().await {
                    admitted.set(shown);
                }
            }));
            let slot = Some((SlotKey::Kumo, Custody::default().pane()));
            let state = BoxState {
                composer: signal(compose::Composer {
                    online: true,
                    slot,
                    ..compose::Composer::default()
                }),
                ..BoxState::fixture("", admitted)
            };
            let events = BoxEvents {
                changed: |_: &str| {},
                focused: || {},
                dismiss: || {},
                compose: |input| {
                    let asked = match input {
                        compose::Input::Box(BoxInput::Enter { .. }) => "Enter".to_owned(),
                        other => format!("{other:?}"),
                    };
                    ASKED.with_borrow_mut(|all| all.push(asked));
                },
            };
            field(
                element_ref(),
                &state,
                || false,
                ((), ()),
                ((), Room::fixture()),
                events,
            )
        }
    }

    /// A hidden host's box never enters the slot the pump projects, and hiding one that entered
    /// changes nothing (B2). Mutation: follow the projection whether the host is admitted or not.
    #[test]
    fn a_hidden_hosts_box_never_enters() {
        ASKED.with_borrow_mut(Vec::clear);
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Hidden>(|| ()));
        drop(core.commit().expect("the box mounted"));
        let admit = ADMIT.take().expect("mounted");
        let mut asked = |shown: bool| {
            admit.try_send(shown).expect("the view listens");
            core.run_component_tasks();
            drop(core.commit());
            ASKED.with_borrow_mut(std::mem::take)
        };
        assert_eq!(ASKED.with_borrow_mut(std::mem::take), Vec::<String>::new());
        let entered = asked(true);
        let [left, enter] = entered.as_slice() else {
            panic!("the fixture's empty field leaves, then the box enters: {entered:?}");
        };
        assert!(
            left.starts_with("Box(Leave {") && left.ends_with("len: 0 })"),
            "{left}"
        );
        assert_eq!(enter, "Enter");
        assert_eq!(asked(false), Vec::<String>::new(), "hiding changes nothing");
    }

    type Step =
        Box<dyn FnOnce(crate::platform::box_editor::Editors, Signal<compose::Composer>, BoxEditor)>;

    thread_local! {
        static STEPS: std::cell::Cell<Option<async_channel::Sender<Step>>> = const { std::cell::Cell::new(None) };
        /// The relinking box's seat and whether its host shows.
        static SEATED: std::cell::Cell<Option<(Signal<u64>, Signal<bool>)>> = const { std::cell::Cell::new(None) };
    }

    /// A box on Kumo's slot whose field stays mounted while custody moves it between slots; the
    /// test runs each step inside the view.
    struct Relinking<const SHORT: bool = false>;

    impl<const SHORT: bool> Component for Relinking<SHORT> {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            use crate::platform::box_editor::Editors;
            use kumochi_shell_core::custody::{Custody, SlotKey};

            let editors = Editors::new();
            let composer = signal(compose::Composer {
                online: true,
                slot: Some((SlotKey::Kumo, Custody::default().pane())),
                ..compose::Composer::default()
            });
            let editor = BoxEditor::new(editors);
            let (step, steps) = async_channel::unbounded::<Step>();
            STEPS.set(Some(step));
            drop(nsh_core::element::spawn(async move {
                while let Ok(step) = steps.recv().await {
                    step(editors, composer, editor);
                }
            }));
            let (seat, admitted) = (signal(0), signal(true));
            SEATED.set(Some((seat, admitted)));
            let state = BoxState {
                editor,
                composer,
                admitted,
                seat: computed(move || seat.get()),
                ..BoxState::fixture("", signal(true))
            };
            let room = Room {
                shares_footer: computed(|| SHORT),
                ..Room::fixture()
            };
            field(
                element_ref(),
                &state,
                || false,
                ((), ()),
                ((), room),
                quiet(),
            )
        }
    }

    #[test]
    fn the_tight_footer_keeps_space_for_the_composers_top_ring() {
        assert_footer_keeps_space_for_the_composers_ring::<true>();
    }

    #[test]
    fn the_separate_footer_keeps_the_composers_ring_outside() {
        assert_footer_keeps_space_for_the_composers_ring::<false>();
    }

    fn assert_footer_keeps_space_for_the_composers_ring<const SHARED: bool>() {
        use nsh_core::{EventKind, EventPayload, MountItem};

        let mut core = Core::new(TextEngine::default(), Extent::new(px(403.0), px(84.0)));
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Relinking<SHARED>>(|| ()));
        let items = core.commit().expect("the box mounted").items;
        let input = items
            .iter()
            .find_map(|item| match item {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .expect("the native editor");
        let parent = |node| {
            items
                .iter()
                .find_map(|item| match item {
                    MountItem::Insert { parent, child, .. } if *child == node => Some(*parent),
                    _ => None,
                })
                .expect("the mounted parent")
        };
        let composer = parent(input);
        let footer = parent(composer);
        let end = items
            .iter()
            .find_map(|item| match item {
                MountItem::ScrollContent { id, size } if *id == footer => Some(size.height),
                _ => None,
            })
            .expect("footer contents");
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
        let clip = core.measure(footer).expect("the footer");
        let end = (end - clip.frame.size.height).max(px(0.0));
        core.set_scroll_offset(footer, nsh_core::element::point(px(0.0), end), 0);
        let body = core.measure(composer).expect("the composer");
        assert_eq!(body.page.y, px(4.0), "the box stays put at 100% text");
        assert!(
            body.page.y - clip.page.y >= px(4.0),
            "the top ring fits inside the footer at its end: box {:?}, clip {:?}",
            body.page,
            clip.page,
        );
        core.set_states(input, nsh_core::tailwind::state::FOCUSED);
        let focused = core.commit().expect("the focused footer");
        assert_eq!(
            focused.items.iter().rev().find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == composer => {
                    Some((style.outline.width, style.outline.offset))
                }
                _ => None,
            }),
            Some((px(2.0), px(2.0))),
            "the focus outline stays outside the composer"
        );
    }

    /// The mounted relinking box, its field, and a runner of steps that answers with the values
    /// the field was sent and whether the field was made again.
    fn relinking() -> (Core<TextEngine>, nsh_core::NodeId) {
        let (core, input, _) = relinking_mounted();
        (core, input)
    }

    /// [`relinking`], with what its mount sent.
    fn relinking_mounted() -> (Core<TextEngine>, nsh_core::NodeId, Vec<MountItem>) {
        let mut core = Core::new(
            TextEngine::default(),
            Extent::new(Points(520.0), Points(600.0)),
        );
        core.set_tokens(palette::tokens().expect("the product theme"));
        core.mount_root(&Root::new::<Relinking>(|| ()));
        let items = core.commit().expect("the box mounted").items;
        let input = items
            .iter()
            .find_map(|i| match i {
                MountItem::Input { id, .. } => Some(*id),
                _ => None,
            })
            .expect("one editor");
        (core, input, items)
    }

    fn step(core: &mut Core<TextEngine>, step: Step) {
        let steps = STEPS.take().expect("mounted");
        steps.try_send(step).expect("the view runs steps");
        STEPS.set(Some(steps));
        core.run_component_tasks();
    }

    /// The values sent to `input` since the last commit, failing if the field was made again.
    fn values(core: &mut Core<TextEngine>, input: nsh_core::NodeId) -> Vec<(String, u32)> {
        let Some(batch) = core.commit() else {
            return Vec::new();
        };
        assert!(
            !batch.items.iter().any(|i| matches!(i,
                MountItem::Delete { id } | MountItem::Remove { id } if *id == input)),
            "the field stays"
        );
        (batch.items.iter())
            .filter_map(|i| match i {
                MountItem::InputValue {
                    id, text, count, ..
                } if *id == input => Some((text.clone(), *count)),
                _ => None,
            })
            .collect()
    }

    /// An Enter going down, or a repeat of one held down.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Down {
        Anew,
        Held,
    }

    /// What the platform makes of an Enter in the field.
    fn enter(
        core: &mut Core<TextEngine>,
        input: nsh_core::NodeId,
        keymap: &mut std::sync::Arc<nsh_core::keymap::Keymap>,
        down: Down,
    ) {
        use nsh_core::keymap::{KeyMatch, Keystroke};
        use nsh_core::{EventKind, EventPayload, PayloadValue, ROOT_ID};

        if let Some(batch) = core.commit() {
            for item in batch.items {
                if let MountItem::Keymap(next) = item {
                    *keymap = next;
                }
            }
        }
        let stroke = Keystroke::parse("enter", nsh_core::platform::Os::Windows).expect("a key");
        match keymap.find(stroke, true, down == Down::Held) {
            KeyMatch::Fire(id) => {
                let id = EventPayload::Value(PayloadValue::Number(f64::from(id)));
                core.component_event(ROOT_ID, EventKind::KeyCommand, &id);
            }
            KeyMatch::Held => {}
            _ => {
                let text = EventPayload::Text {
                    text: "mine".into(),
                    count: 0,
                    stamp: core.input_stamp(input),
                    splice: None,
                };
                core.component_event(input, EventKind::SubmitEditing, &text);
            }
        }
        core.run_component_tasks();
    }

    /// Enter sends once and brings the line up; held down, its repeats never answer the line; let
    /// go and pressed again, it does. Mutation: bind no key under the line, bind one that repeats,
    /// or let the field's Enter answer.
    #[test]
    fn only_an_enter_pressed_anew_answers_the_line() {
        use crate::platform::shell::chat::boxed::{BoxInput, BoxTold};

        let (mut core, input) = relinking();
        take_over(&mut core, "mine");
        let posted: Rc<std::cell::RefCell<Vec<BoxInput>>> = Rc::default();
        let post = Rc::clone(&posted);
        step(
            &mut core,
            Box::new(move |_, _, editor| {
                editor.connect(move |input| {
                    if let compose::Input::Box(input) = input {
                        post.borrow_mut().push(input);
                    }
                });
            }),
        );
        core.set_states(input, nsh_core::tailwind::state::FOCUSED);
        core.run_component_tasks();
        let mut keymap = std::sync::Arc::default();
        enter(&mut core, input, &mut keymap, Down::Anew);
        let editor = match &posted.take()[..] {
            [BoxInput::Press { source, .. }] => source.editor,
            other => panic!("one press: {other:?}"),
        };
        let line = a_line();
        step(
            &mut core,
            Box::new(move |editors, _, _| {
                let model = "Luna".to_owned();
                let told = BoxTold::Remind {
                    editor,
                    line,
                    model,
                };
                assert_eq!(editors.told(told), None);
            }),
        );
        for _ in 0..3 {
            enter(&mut core, input, &mut keymap, Down::Held);
        }
        assert!(posted.borrow().is_empty(), "held: {posted:?}");
        enter(&mut core, input, &mut keymap, Down::Anew);
        assert!(
            matches!(&posted.take()[..], [BoxInput::PressAgain { line: under, .. }] if *under == line),
            "let go and pressed again"
        );
    }

    /// An Enter held since before the field had the focus, as on a button that hands it over, sends
    /// nothing; let go and pressed again it sends once, and its own repeats nothing. Mutation: bind
    /// the key only under the line, so the field takes the repeats.
    #[test]
    fn an_enter_held_from_before_the_field_had_the_focus_sends_nothing() {
        use crate::platform::shell::chat::boxed::BoxInput;

        let (mut core, input) = relinking();
        take_over(&mut core, "mine");
        let posted: Rc<std::cell::RefCell<Vec<BoxInput>>> = Rc::default();
        let post = Rc::clone(&posted);
        step(
            &mut core,
            Box::new(move |_, _, editor| {
                editor.connect(move |input| {
                    if let compose::Input::Box(input) = input {
                        post.borrow_mut().push(input);
                    }
                });
            }),
        );
        core.set_states(input, nsh_core::tailwind::state::FOCUSED);
        core.run_component_tasks();
        let mut keymap = std::sync::Arc::default();
        for _ in 0..3 {
            enter(&mut core, input, &mut keymap, Down::Held);
        }
        assert!(posted.borrow().is_empty(), "held: {posted:?}");
        enter(&mut core, input, &mut keymap, Down::Anew);
        for _ in 0..3 {
            enter(&mut core, input, &mut keymap, Down::Held);
        }
        assert!(
            matches!(&posted.take()[..], [BoxInput::Press { words, .. }] if words == "mine"),
            "let go and pressed again"
        );
    }

    /// A lost hold's words that were for the model on this computer: a press gets "Press Send
    /// again" in place of what became of them, announced even when the box came back to that line
    /// silently and before the pump's next projection takes that line. A press that answers it
    /// leaves nothing said, and an edit leaves whose the words were. Mutations: let the lost hold's
    /// line stand over the press's, or keep it standing for the announcement.
    #[test]
    fn a_press_on_given_back_local_words_says_press_send_again_first() {
        use crate::platform::shell::chat::boxed::BoxTold;
        use kumochi_protocol::message::ThreadId;
        use kumochi_shell_core::custody::{Custody, EditorId, SlotKey};

        const LOST: &str = "Not sent. Your words are in the box.";
        const AGAIN: &str =
            "You wrote this for the model on this computer. Press Send again to send it to Luna.";

        let (mut core, input, mounted) = relinking_mounted();
        let mut texts = std::collections::BTreeMap::new();
        let mut regions = std::collections::BTreeMap::new();
        let mut fresh = Some(mounted);
        let mut says = |core: &mut Core<TextEngine>| {
            let changed = core.commit().map_or_default(|batch| batch.items);
            for item in fresh.take().unwrap_or_default().into_iter().chain(changed) {
                match item {
                    MountItem::Text { id, text, .. } => {
                        texts.insert(id, text.text.clone());
                    }
                    MountItem::ViewProps { id, props } => {
                        regions.insert(id, props.accessibility.live_region);
                    }
                    _ => {}
                }
            }
            (texts.iter())
                .filter(|(_, text)| [LOST, AGAIN].contains(&text.as_str()))
                .map(|(id, text)| (text.clone(), regions.get(id).copied()))
                .collect::<Vec<_>>()
        };
        // The third editor: the mount's, the task's, then Kumo's again.
        let remind = |core: &mut Core<TextEngine>| {
            let line = a_line();
            step(
                core,
                Box::new(move |editors, _, _| {
                    let told = BoxTold::Remind {
                        editor: EditorId(3),
                        line,
                        model: "Luna".to_owned(),
                    };
                    assert_eq!(editors.told(told), None);
                }),
            );
        };
        let lost = [(LOST.to_owned(), Some(LiveRegion::Polite))];
        let again = [(AGAIN.to_owned(), Some(LiveRegion::Polite))];

        let given_back = || -> Step {
            Box::new(|_, composer, _| {
                composer.update(|c| c.given_back = Some(Text::HoldLostRestored.into()));
            })
        };
        take_over(&mut core, "mine");
        step(&mut core, given_back());
        assert_eq!(says(&mut core), lost);
        for slot in [SlotKey::Task(ThreadId(9)), SlotKey::Kumo] {
            let there = slot == SlotKey::Kumo;
            step(
                &mut core,
                Box::new(move |_, composer, _| {
                    composer.update(|c| {
                        c.slot = Some((slot, Custody::default().pane()));
                        c.given_back = there.then_some(Text::HoldLostRestored.into());
                    });
                }),
            );
            drop(says(&mut core));
        }
        take_over(&mut core, "mine");
        let silent = [(LOST.to_owned(), Some(LiveRegion::None))];
        assert_eq!(says(&mut core), silent, "back, and already said");
        remind(&mut core);
        assert_eq!(says(&mut core), again, "it answers the press");
        step(
            &mut core,
            Box::new(|_, composer, editor| {
                composer.update(|c| c.given_back = None);
                editor.press(composer.with_untracked(compose::Composer::seen));
            }),
        );
        assert_eq!(says(&mut core), [], "the words are on their way");

        remind(&mut core);
        first_edit(&mut core, input, "mine too");
        assert_eq!(says(&mut core), again, "an edit leaves whose they were");
    }

    #[test]
    fn a_drawing_notice_never_silences_the_send_again_warning() {
        use crate::platform::shell::chat::boxed::BoxTold;
        use kumochi_protocol::message::ThreadId;
        use kumochi_shell_core::custody::{Custody, EditorId, SlotKey};

        const AGAIN: &str =
            "You wrote this for the model on this computer. Press Send again to send it to Luna.";
        let (mut core, _, _) = relinking_mounted();
        for slot in [SlotKey::Kumo, SlotKey::Task(ThreadId(9)), SlotKey::Kumo] {
            step(
                &mut core,
                Box::new(move |_, composer, _| {
                    composer.update(|c| {
                        c.slot = Some((slot, Custody::default().pane()));
                        c.reply_notice =
                            (slot == SlotKey::Kumo).then_some(Text::DrawingNotReturned);
                    });
                }),
            );
            drop(core.commit());
        }
        take_over(&mut core, "mine");
        let line = a_line();
        step(
            &mut core,
            Box::new(move |editors, _, _| {
                assert_eq!(
                    editors.told(BoxTold::Remind {
                        editor: EditorId(3),
                        line,
                        model: "Luna".into(),
                    }),
                    None
                );
            }),
        );
        let items = core.commit().expect("the warning changed").items;
        let writes: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == AGAIN => Some(*id),
                _ => None,
            })
            .collect();
        let &[warning] = writes.as_slice() else {
            panic!("the warning is projected once");
        };
        assert_eq!(
            items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == warning => {
                    Some(props.accessibility.live_region)
                }
                _ => None,
            }),
            Some(LiveRegion::Polite)
        );
        assert!(
            !core
                .commit()
                .into_iter()
                .flat_map(|b| b.items)
                .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == AGAIN))
        );
    }

    /// The line custody shows for a local model's words about to go to a cloud one.
    fn a_line() -> kumochi_shell_core::custody::Reminder {
        use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient, ThreadId};
        use kumochi_shell_core::custody::{
            Answer, Custody, EditorId, Entered, Facts, Field, Host, Kind, Pressed, Reader, SlotKey,
            Source,
        };

        let mut custody = Custody::default();
        let _ = custody.spoken_home(SlotKey::Kumo, "mine".into(), &Reader::Local);
        let pane = custody.pane();
        let editor = EditorId(1);
        let Entered::Took { write, .. } =
            custody.enter(editor, Host(0), Field::Box, SlotKey::Kumo, pane)
        else {
            panic!("a free slot takes its box");
        };
        let at = Source {
            editor,
            basis: write.generation,
            edits: 0,
        };
        let _ = custody.answered(write.id, Answer::Applied(at));
        let facts = Facts {
            pair: Some(1),
            admission: kumochi_shell_core::presence::typing::Admission::Proceed,
            main: Some(ThreadId(1)),
            turn: 1,
            working: None,
            connected: kumochi_shell_core::threads::chat::Connected::Something,
            needs_you: &[],
            to: Reader::Cloud(ScreenRecipient {
                connection: ConnectionKind::ChatGpt,
                slug: ModelSlug::new("luna").expect("a slug"),
            }),
        };
        match custody.press(at, Kind::Plain, &facts) {
            Pressed::Reminded(line) => line,
            other => panic!("the line: {other:?}"),
        }
    }

    /// The person makes the field's first edit, on the words it shows.
    fn first_edit(core: &mut Core<TextEngine>, input: nsh_core::NodeId, text: &str) {
        use nsh_core::{EventKind, EventPayload};

        let typed = EventPayload::Text {
            text: text.into(),
            count: 1,
            stamp: core.input_stamp(input),
            splice: None,
        };
        core.component_event(input, EventKind::ChangeText, &typed);
        core.run_component_tasks();
    }

    /// Custody moves the box to Task 3's slot; then, before its takeover lands, the read-only
    /// field reports an edit that was already on its way, made on the words it showed before.
    fn relink_past(core: &mut Core<TextEngine>, input: nsh_core::NodeId, late: &str) {
        use kumochi_shell_core::custody::SlotKey;
        use nsh_core::{EventKind, EventPayload};

        let shown = core.input_stamp(input);
        step(
            core,
            Box::new(|_, composer, _| {
                composer.update(|c| {
                    let pane = c.slot.map(|(_, pane)| pane);
                    c.slot = pane
                        .map(|pane| (SlotKey::Task(kumochi_protocol::message::ThreadId(3)), pane));
                });
            }),
        );
        core.input_changed(input, late, 1);
        let typed = EventPayload::Text {
            text: late.into(),
            count: 1,
            stamp: shown,
            splice: None,
        };
        core.component_event(input, EventKind::ChangeText, &typed);
    }

    fn take_over(core: &mut Core<TextEngine>, words: &'static str) {
        step(
            core,
            Box::new(move |editors, _, _| editors.took_for_tests(words)),
        );
    }

    fn late_append(core: &mut Core<TextEngine>) {
        use kumochi_shell_core::custody::{Custody, Entered, Field, Host, SlotKey};
        step(
            core,
            Box::new(|editors, _, _| {
                let (at, _) = editors.writing_for_tests(Field::Box).unwrap();
                let mut custody = Custody::default();
                let Entered::Took { mut write, .. } = custody.enter(
                    at.editor,
                    Host(0),
                    Field::Box,
                    SlotKey::Kumo,
                    custody.pane(),
                ) else {
                    panic!()
                };
                write.if_at = Some(at);
                write.words = "😀!".into();
                write.late = true;
                editors.told(crate::platform::shell::chat::boxed::BoxTold::Write(write));
            }),
        );
    }

    #[test]
    fn a_rejected_join_leaves_the_core_on_the_fields_text_and_stamp() {
        let (mut core, input) = relinking();
        take_over(&mut core, "😀");
        assert_eq!(values(&mut core, input), [("😀".into(), 0)]);
        let stamp = core.input_stamp(input);
        late_append(&mut core);
        let batch = core.commit().unwrap();
        let rejection = batch
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::InputValue {
                    id,
                    stamp,
                    stage: Some(stage),
                    ..
                } if *id == input => Some(stage.rejected(*stamp)),
                _ => None,
            })
            .unwrap();
        assert!(core.component_event(input, nsh_core::EventKind::InputWrite, &rejection));
        assert_eq!(values(&mut core, input), [("😀".into(), 0)]);
        assert_eq!(core.input_stamp(input), stamp);
    }

    #[test]
    fn a_mounted_late_join_waits_for_conversion_and_native_delivery() {
        use nsh_core::{EventKind, EventPayload, InputSplice, InputWrite, PayloadValue};
        let (mut core, input) = relinking();
        take_over(&mut core, "😀");
        assert_eq!(values(&mut core, input), [("😀".into(), 0)]);
        let stamp = core.input_stamp(input);
        let mark =
            |composing| EventPayload::Map(vec![("composing", PayloadValue::Bool(composing))]);
        assert!(core.component_event(input, EventKind::CompositionChange, &mark(true)));
        late_append(&mut core);
        for (count, text) in [(1, "😀に"), (2, "😀日本")] {
            core.input_changed(input, text, count);
            core.component_event(
                input,
                EventKind::ChangeText,
                &EventPayload::Text {
                    text: text.into(),
                    count,
                    stamp,
                    splice: None,
                },
            );
            assert_eq!(values(&mut core, input), []);
        }
        core.component_event(input, EventKind::CompositionChange, &mark(false));
        let items = core.commit().unwrap().items;
        let (next, stage) = items
            .iter()
            .find_map(|item| match item {
                MountItem::InputValue {
                    id,
                    text,
                    count: 2,
                    stamp,
                    stage: Some(stage),
                } if *id == input && text == "😀日本!" => Some((*stamp, stage)),
                _ => None,
            })
            .expect("one staged join on the committed words");
        assert_eq!(
            stage.join,
            Some(InputSplice {
                start: 4,
                end: 4,
                inserted: 1
            })
        );
        assert!(stage.claim());
        assert!(
            core.component_event(
                input,
                EventKind::InputWrite,
                &InputWrite {
                    stamp: next,
                    shown: true
                }
                .payload()
            )
        );
        let accepted = std::rc::Rc::new(std::cell::Cell::new(None));
        let result = std::rc::Rc::clone(&accepted);
        step(
            &mut core,
            Box::new(move |_, _, editor| {
                result.set(Some((editor.stamp(), editor.draft.get_untracked())));
            }),
        );
        assert_eq!(accepted.take(), Some((next, "😀日本!".into())));
    }

    /// An empty draft taking over the same field is a write of its own: the field is sent the
    /// empty words once, with the edit count it is based on. Each write's stamp reaches the field
    /// though it already shows the words, and the late edit made on the words the field showed
    /// before the move is replaced at once by the waiting box's empty field. Mutation: bind the
    /// draft as a plain value, which isn't sent again while it stays empty.
    #[test]
    fn an_empty_takeover_on_the_same_field_sends_its_empty_words_once() {
        let (mut core, input) = relinking();
        take_over(&mut core, "");
        assert_eq!(
            values(&mut core, input),
            [(String::new(), 0)],
            "the field already shows it, and takes the stamp"
        );
        relink_past(&mut core, input, "x");
        assert_eq!(
            values(&mut core, input),
            [(String::new(), 1)],
            "the edit made on older words is replaced"
        );
        take_over(&mut core, "");
        assert_eq!(
            values(&mut core, input),
            [(String::new(), 1)],
            "the relinked empty draft"
        );
        assert_eq!(values(&mut core, input), [], "once");
    }

    /// The box hands its field over with "a" and refuses a late edit, "ab", that was already on
    /// its way; when it takes the slot back with "a" in one reactive turn, the equal words still
    /// reach the field and replace the refused edit, rather than leaving "ab" shown under a draft
    /// of "a". Mutation: as above.
    #[test]
    fn an_equal_takeover_replaces_a_refused_late_edit() {
        use kumochi_shell_core::custody::SlotKey;
        use nsh_core::{EventKind, EventPayload};

        let (mut core, input) = relinking();
        take_over(&mut core, "a");
        assert_eq!(values(&mut core, input), [("a".to_owned(), 0)]);
        step(&mut core, Box::new(|_, _, editor| editor.leave()));
        core.input_changed(input, "ab", 1);
        let typed = EventPayload::Text {
            text: "ab".into(),
            count: 1,
            stamp: core.input_stamp(input),
            splice: None,
        };
        core.component_event(input, EventKind::ChangeText, &typed);
        assert_eq!(
            values(&mut core, input),
            [],
            "the refused edit stays native"
        );
        step(
            &mut core,
            Box::new(|editors, composer, editor| {
                let slot = composer.with_untracked(|c| c.slot);
                nsh_core::element::batch(|| {
                    editor.follow(slot.map(|(_, pane)| (SlotKey::Kumo, pane)));
                    editors.took_for_tests("a");
                });
            }),
        );
        assert_eq!(
            values(&mut core, input),
            [("a".to_owned(), 1)],
            "the equal draft replaces the refused edit"
        );
        assert_eq!(values(&mut core, input), [], "once");
    }

    /// The next display frame, and the component tasks waiting for it.
    fn frame(core: &mut Core<TextEngine>) {
        core.run_frame(nsh_core::time::now());
        core.run_component_tasks();
    }

    fn seated() -> (Signal<u64>, Signal<bool>) {
        SEATED.get().expect("mounted")
    }

    /// A move to another conversation and straight back within one turn leaves the box where it
    /// was: it enters its slot again and takes its words, with no field made again. Mutation:
    /// leave the box held when the seat comes back before its field was made again.
    #[test]
    fn a_move_away_and_back_in_one_turn_enters_again() {
        let (mut core, input) = relinking();
        take_over(&mut core, "a");
        assert_eq!(values(&mut core, input), [("a".to_owned(), 0)]);
        let phases = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = std::rc::Rc::clone(&phases);
        step(
            &mut core,
            Box::new(move |_, _, editor| {
                let (seat, _) = seated();
                seat.set(1);
                seen.borrow_mut().push(editor.phase.get_untracked());
                seat.set(0);
                seen.borrow_mut().push(editor.phase.get_untracked());
            }),
        );
        assert_eq!(*phases.borrow(), [Phase::Gone, Phase::Waiting]);
        take_over(&mut core, "a");
        assert_eq!(
            values(&mut core, input),
            [("a".to_owned(), 0)],
            "the same field"
        );
    }

    /// The phase the box is in, read inside the view after each of `turn`'s steps.
    fn phases(core: &mut Core<TextEngine>, turn: impl FnOnce(&dyn Fn()) + 'static) -> Vec<Phase> {
        let phases = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = std::rc::Rc::clone(&phases);
        step(
            core,
            Box::new(move |_, _, editor| {
                turn(&|| seen.borrow_mut().push(editor.phase.get_untracked()));
            }),
        );
        phases.take()
    }

    /// A hidden box enters nothing (B2): a move while hidden makes its field again at once and the
    /// box keeps its slot, and a box hidden before its field is made again enters only once shown.
    /// Mutation: hold a hidden box, or let the made-again field's box enter while hidden.
    #[test]
    fn a_hidden_box_enters_nothing_on_a_move() {
        let (mut core, input) = relinking();
        take_over(&mut core, "a");
        drop(values(&mut core, input));
        let moved = phases(&mut core, |seen| {
            let (seat, admitted) = seated();
            admitted.set(false);
            seat.set(1);
            seen();
        });
        assert_eq!(moved, [Phase::Writes]);
        let made = core.commit().expect("the field made again").items;
        assert!(made.iter().any(|item| matches!(item,
            MountItem::Delete { id } | MountItem::Remove { id } if *id == input)));

        let (mut core, _) = relinking();
        take_over(&mut core, "a");
        let hidden = phases(&mut core, |seen| {
            let (seat, admitted) = seated();
            seat.set(1);
            admitted.set(false);
            seen();
        });
        frame(&mut core);
        let after = phases(&mut core, |seen| seen());
        let shown = phases(&mut core, |seen| {
            seated().1.set(true);
            seen();
        });
        assert_eq!(
            (hidden, after, shown),
            (vec![Phase::Gone], vec![Phase::Gone], vec![Phase::Waiting])
        );
    }

    /// The editable flag the next commit sets on `input`, if it sets one.
    fn editable(core: &mut Core<TextEngine>, input: nsh_core::NodeId) -> Option<bool> {
        let items = core.commit().map_or_default(|batch| batch.items);
        items.iter().rev().find_map(|item| match item {
            MountItem::Input { id, config } if *id == input => Some(config.editable),
            _ => None,
        })
    }

    /// The field made again for a move, if the next commit made one, and whether it is editable.
    fn made_again(
        core: &mut Core<TextEngine>,
        old: nsh_core::NodeId,
    ) -> Option<(nsh_core::NodeId, bool)> {
        let items = core.commit().map_or_default(|batch| batch.items);
        items.iter().find_map(|item| match item {
            MountItem::Input { id, config } if *id != old => Some((*id, config.editable)),
            _ => None,
        })
    }

    /// A field whose box left takes keys while it still shows the words it left with, since each is
    /// late words for that draft: a dock that lost its admission to the window and then handed its
    /// box over, and a field held for its next conversation. The field made again for that
    /// conversation is emptied, so it is read-only until its takeover lands. Mutations: make the
    /// field read-only once its box left, or while its host isn't admitted; let the field made
    /// again take keys before its takeover.
    #[test]
    fn a_left_field_takes_keys_only_while_it_shows_the_words_it_left_with() {
        let (mut core, input) = relinking();
        take_over(&mut core, "kumo ");
        assert_eq!(editable(&mut core, input), Some(true));
        step(&mut core, Box::new(|_, _, _| seated().1.set(false)));
        assert_ne!(
            editable(&mut core, input),
            Some(false),
            "a writing box still writes"
        );
        step(&mut core, Box::new(|_, _, editor| editor.leave()));
        assert_ne!(
            editable(&mut core, input),
            Some(false),
            "its keys are late words"
        );
        assert_eq!(phases(&mut core, |seen| seen()), [Phase::Gone]);

        let (mut core, input) = relinking();
        take_over(&mut core, "task ");
        assert_eq!(editable(&mut core, input), Some(true));
        step(&mut core, Box::new(|_, _, _| seated().0.set(1)));
        assert_ne!(
            editable(&mut core, input),
            Some(false),
            "held until made again"
        );
        frame(&mut core);
        let (field, open) = made_again(&mut core, input).expect("the field made again");
        assert!(!open, "the emptied field waits for its takeover");
        take_over(&mut core, "kumo ");
        assert_eq!(editable(&mut core, field), Some(true));
    }

    /// The pump's projection that comes during a move waits for the field made again: the box
    /// enters nothing until then, and the new slot after. Mutation: let a held box follow.
    #[test]
    fn a_projection_during_a_move_waits_for_the_new_field() {
        use kumochi_shell_core::custody::SlotKey;

        let (mut core, _) = relinking();
        take_over(&mut core, "a");
        let during = std::rc::Rc::new(std::cell::Cell::new(None));
        let seen = std::rc::Rc::clone(&during);
        step(
            &mut core,
            Box::new(move |_, composer, editor| {
                seated().0.set(1);
                composer.update(|c| {
                    c.slot = c.slot.map(|(_, pane)| {
                        (SlotKey::Task(kumochi_protocol::message::ThreadId(3)), pane)
                    });
                });
                seen.set(Some(editor.phase.get_untracked()));
            }),
        );
        frame(&mut core);
        let after = phases(&mut core, |seen| seen());
        assert_eq!(
            (during.get(), after),
            (Some(Phase::Gone), vec![Phase::Waiting])
        );
    }
}
