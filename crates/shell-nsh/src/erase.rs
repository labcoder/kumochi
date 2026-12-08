//! Delete everything: Settings → Privacy's "Your data" group with the confirmation each Settings
//! host shows, and the app window's maintenance page. What each says is a plain projection of shell-core's
//! erase status and the link's state, tested without `NativeShell`; the views only lay it out.

use std::{fmt, sync::Arc};

use kumochi_protocol::message::Category;
use kumochi_shell_core::link::LinkState;
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::runs::{EraseStatus, Maintenance, NotSent, Refusal};
use kumochi_shell_core::settings::AppearanceSaving;
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::{checkbox, dialog, theme};
use nsh_core::LiveRegion;
use nsh_core::element::{
    AccessibilityRole, Accessible, AnyElement, ComponentBuilder, Element, ElementTarget,
    IntoElement, Length, ParentElement, Signal, Styled, computed, dynamic, effect, element_ref, px,
    scroll, signal, text, view, when, window,
};

use super::settings_view::{Settings, VoiceDisplay, VoicePress};
use super::welcome_view::{Detail, WelcomeInput, welcome};
use crate::platform::shell::connections;
use crate::ui::button::{Kind, action};
use crate::ui::control::focus_ring;
use crate::ui::text::{body, heading, muted};
use crate::ui::theme::{Size, length};

/// The app window's page; `Hidden` closes the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Page {
    #[default]
    Hidden,
    Maintenance,
    /// The brain refused an erase whose Settings host has since closed.
    Refused,
    Welcome(Welcome),
}

/// The app window's page and what the Settings hosts read, as the pump last decided them.
#[derive(Clone, PartialEq)]
pub(crate) struct Screen {
    pub(crate) page: Page,
    pub(crate) status: EraseStatus,
    pub(crate) link: LinkState,
    /// The link's Retry the maintenance page offers, under its offer's id.
    pub(crate) retry: Option<u64>,
    /// This build may send a confirmation. While it can't, the final button stays disabled.
    pub(crate) offered: bool,
    /// The opening a confirmation made now is for: the pump issues one when an ordinary profile
    /// opens and at each Settings host's visit, and a new connection or a spent press ends it.
    pub(crate) opening: Option<u64>,
    /// The app window this is for: the pump issues one each time the page leaves `Hidden`, and a
    /// close or unshown press about an earlier one changes nothing.
    pub(crate) window: u64,
    /// The assistant's name, for the consent's first line.
    pub(crate) assistant: String,
    pub(crate) welcome: Detail,
    pub(crate) welcome_name: String,
    pub(crate) appearance_generation: Option<u64>,
    pub(crate) appearance_saving: AppearanceSaving,
    pub(crate) appearance_error: bool,
    pub(crate) voice: Option<Arc<VoiceDisplay>>,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            page: Page::Hidden,
            status: EraseStatus::Offline,
            link: LinkState::Connecting,
            retry: None,
            offered: false,
            opening: None,
            window: 0,
            assistant: String::new(),
            welcome: Detail::default(),
            welcome_name: String::new(),
            appearance_generation: None,
            appearance_saving: AppearanceSaving::default(),
            appearance_error: false,
            voice: None,
        }
    }
}

/// Kinds only: the assistant's name is the user's.
impl fmt::Debug for Screen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Screen")
            .field("page", &self.page)
            .field("status", &self.status)
            .field("link", &self.link)
            .field("retry", &self.retry)
            .field("offered", &self.offered)
            .field("opening", &self.opening)
            .field("window", &self.window)
            .field("assistant_len", &self.assistant.len())
            .field("welcome_generation", &self.welcome.generation)
            .field("appearance_generation", &self.appearance_generation)
            .field("appearance_saving", &self.appearance_saving)
            .field("appearance_error", &self.appearance_error)
            .finish_non_exhaustive()
    }
}

/// What the user did in the app window.
#[derive(Debug)]
pub(crate) enum Press {
    /// A Voice press from the Welcome window's Voice page.
    WelcomeVoice {
        window: u64,
        generation: u64,
        press: VoicePress,
    },
    Connections {
        host: connections::Host,
        input: connections::Input,
    },
    FinishLater {
        window: u64,
    },
    /// Try again on the retry offer the page showed.
    TryAgain {
        offer: u64,
    },
    /// The close button of the app window shown for `window`.
    Close {
        window: u64,
    },
    /// The app window for `window` couldn't open, so nothing the pump asked for shows.
    Unshown {
        window: u64,
    },
}

/// The Delete everything row's control, the line under its title and the lines under it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Row {
    /// Delete…, enabled or not; `None` once a status replaces it.
    pub(crate) open: Option<bool>,
    /// Said under the title in place of its help, as the maintenance window says it after the
    /// restart.
    pub(crate) status: Option<Text>,
    pub(crate) lines: Vec<Text>,
}

pub(crate) fn row(status: EraseStatus, link: LinkState) -> Row {
    let (open, status, lines) = match status {
        // The asking shell's last frame, which the fresh shell's window carries on.
        _ if link == LinkState::Restarting => (Some(false), Some(Text::EraseErasing), vec![]),
        EraseStatus::Requesting => (Some(false), Some(Text::EraseRequesting), vec![]),
        EraseStatus::Available => (Some(true), None, vec![]),
        EraseStatus::NotSent(NotSent::Busy) => (Some(true), None, vec![Text::EraseLocalBusy]),
        EraseStatus::NotSent(NotSent::Unsent) => (Some(true), None, vec![Text::EraseUnsent]),
        EraseStatus::Offline => (Some(false), None, vec![Text::EraseOffline]),
        EraseStatus::InUse => (Some(false), None, vec![Text::EraseInUse]),
        EraseStatus::Refused(Refusal::Busy) => (None, None, vec![Text::EraseBusy]),
        EraseStatus::Refused(Refusal::Failed) => (None, None, vec![Text::EraseFailed]),
        EraseStatus::Refused(Refusal::TooOld) => {
            (None, None, vec![Text::EraseTooOld, Text::EraseOldHelp])
        }
        EraseStatus::Maintenance(_) => (None, None, vec![]),
    };
    Row {
        open,
        status,
        lines,
    }
}

/// One line of the maintenance window, in reading order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Line {
    /// The status, under the row's title.
    Status(Text),
    /// A status that says something went wrong, under the row's title.
    Problem(Text),
    Body(Text),
    /// One reported category.
    Item(Text),
}

/// The maintenance page under its heading.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) lines: Vec<Line>,
    /// Try again, under its offer's id.
    pub(crate) try_again: Option<u64>,
    /// The link's Retry, under its offer's id.
    pub(crate) retry: Option<u64>,
    pub(crate) quit: bool,
}

pub(crate) fn maintenance(state: Maintenance, link: LinkState, retry: Option<u64>) -> Status {
    let failed = matches!(link, LinkState::Failed | LinkState::StoreFull);
    let owed = Line::Body(Text::EraseOwed);
    let (lines, try_again) = match state {
        // The handover's reconnect is expected; only a real failure shows.
        Maintenance::Opening if !failed => {
            return Status {
                lines: vec![Line::Status(Text::EraseOpening)],
                try_again: None,
                retry: None,
                quit: false,
            };
        }
        Maintenance::Starting | Maintenance::Opening => {
            return Status {
                lines: vec![if failed {
                    Line::Problem(link_text(link))
                } else {
                    Line::Status(link_text(link))
                }],
                try_again: None,
                retry: retry.filter(|_| failed),
                quit: true,
            };
        }
        Maintenance::Erasing => (vec![Line::Status(Text::EraseErasing), owed], None),
        Maintenance::Retrying => (vec![Line::Status(Text::EraseRetryPending), owed], None),
        Maintenance::Busy => (vec![Line::Problem(Text::EraseMaintBusy), owed], None),
        Maintenance::Incomplete { remaining, retry } => {
            let mut lines = vec![Line::Problem(Text::EraseIncomplete)];
            let items: Vec<Line> = Category::ALL
                .into_iter()
                .filter(|&category| remaining.contains(category))
                .map(|category| Line::Item(label(category)))
                .collect();
            if !items.is_empty() {
                lines.push(Line::Body(Text::EraseRemaining));
                lines.extend(items);
            }
            if remaining.contains(Category::Connections) {
                lines.push(Line::Body(Text::EraseConnectionsHelp));
            }
            lines.push(owed);
            (lines, retry)
        }
    };
    Status {
        lines,
        try_again,
        retry: None,
        quit: true,
    }
}

fn label(category: Category) -> Text {
    match category {
        Category::History => Text::EraseRemHistory,
        Category::Connections => Text::EraseRemConnections,
        Category::ClaudeSignIn => Text::EraseRemClaude,
        Category::Settings => Text::EraseRemSettings,
        Category::Logs => Text::EraseRemLogs,
        Category::Models => Text::EraseRemModels,
        Category::Other => Text::EraseRemOther,
    }
}

/// A checkbox with its help line under it, which screen readers read after its name.
fn choice(
    checked: impl Fn() -> bool + Copy + 'static,
    check: impl Fn(bool) + 'static,
    label: String,
    help: String,
) -> impl IntoElement {
    let described = element_ref();
    view()
        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
        .child(
            checkbox()
                .checked(checked)
                .on_change(move |next: &bool| check(*next))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .focus_visible(focus_ring)
                .indicator_style(|s| {
                    s.size(px(18.0))
                        .items_center()
                        .justify_center()
                        .rounded(px(4.0))
                        .border_2()
                        .border_color(|| theme().input)
                        .checked(|s| s.bg(|| theme().primary).border_color(|| theme().primary))
                })
                .indicator(
                    text(move || if checked() { "✓" } else { "" })
                        .text_color(|| theme().primary_foreground),
                )
                .accessibility_described_by(move || Option::<ElementTarget>::from(described))
                .child(body(label)),
        )
        .child(view().element_ref(&described).child(muted(help)))
}

/// The app window's content: the page `screen` names, every press told to `tell`.
pub(crate) fn content(
    window: u64,
    settings: Settings,
    tell: impl Fn(Press) + Clone + 'static,
    onboard: impl Fn(u64, u64, Welcome, WelcomeInput) + Clone + 'static,
    quit: impl Fn() + Clone + 'static,
    retry: impl Fn(u64) + Clone + 'static,
) -> impl IntoElement {
    let screen = settings.screen;
    let page = computed(move || {
        screen.with(|screen| {
            if screen.window == window {
                screen.page
            } else {
                Page::Hidden
            }
        })
    });
    let pad = || px(length(Size::PadWindow, 28.0));
    view()
        .size_full()
        .bg(|| theme().background)
        .child(dynamic(move || {
            let tell = tell.clone();
            match page.get() {
                Page::Maintenance => scroll()
                    .size_full()
                    .child(view().p(pad).child(maintenance_page(
                        screen,
                        tell,
                        quit.clone(),
                        retry.clone(),
                    )))
                    .into_element(),
                Page::Welcome(step) => view()
                    .key(step.recorded().progress().to_string())
                    .size_full()
                    .p(pad)
                    .child(welcome(step, window, settings, tell, onboard.clone()))
                    .into_element(),
                Page::Refused => scroll()
                    .size_full()
                    .child(view().p(pad).child(refused_page(screen, move || {
                        tell(Press::Close { window });
                    })))
                    .into_element(),
                Page::Hidden => view().into_element(),
            }
        }))
}

/// The confirmation a host shows: the opening Delete… took and the checkbox as it stands. The
/// final press sends this value, so nothing reads the dialog after it closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    opening: u64,
    remove_models: bool,
}

/// Delete everything confirms in the Settings host where Delete… was pressed: Delete… (the first
/// half) takes the pump's current opening, the dialog (the second) shows while that opening is
/// current and the host shows Settings, and a host leaving Settings cancels it.
pub(super) fn consent(
    screen: Signal<Screen>,
    visible: impl Fn() -> bool + Copy + 'static,
    confirm: impl Fn(u64, bool) + Clone + 'static,
) -> (impl Fn() + Copy + 'static, impl IntoElement) {
    let consent = signal(None::<Pending>);
    effect(move || {
        if !visible() && consent.get_untracked().is_some() {
            consent.set(None);
        }
    });
    let shows = move || {
        let held = consent.get().map(|pending| pending.opening);
        visible() && held.is_some() && held == screen.with(|s| s.opening)
    };
    (
        move || {
            if visible() {
                // Unchecked at every opening.
                consent.set(screen.with_untracked(|s| s.opening).map(|opening| Pending {
                    opening,
                    remove_models: false,
                }));
            }
        },
        when(shows, move || {
            confirmation(screen, consent, confirm.clone())
        }),
    )
}

/// Delete everything's Cancel-first confirmation for what `consent` holds; `confirm` gets that
/// opening and the checkbox once, and the dialog closes.
fn confirmation(
    screen: Signal<Screen>,
    consent: Signal<Option<Pending>>,
    confirm: impl Fn(u64, bool) + 'static,
) -> impl IntoElement {
    let strings = Strings::english();
    let (assistant, offered) = screen.with(|screen| (screen.assistant.clone(), screen.offered));
    let close = move || consent.set(None);
    let scope = [
        strings.with_names(Text::EraseScopeHistory, &assistant),
        strings.with_app(Text::EraseScopeConnections),
        strings.get(Text::EraseScopeSettings),
        strings.with_app(Text::EraseScopeLogs),
    ];
    let title = strings.get(Text::EraseConfirmTitle);
    let cancel = element_ref();
    dialog()
        .role(AccessibilityRole::AlertDialog)
        .label(title.clone())
        .close_on_escape(true)
        .close_on_backdrop_press(false)
        .on_cancel(close)
        // Cancel takes the focus first, so Enter or Space alone never confirms.
        .on_open(move || cancel.focus())
        .child(
            // The backdrop takes presses and does nothing with them, so none click through.
            view()
                .size_full()
                .items_center()
                .justify_center()
                .bg(|| theme().background.opacity(0.6))
                .child(
                    // At most the window's height, less a margin: the body scrolls and the
                    // buttons stay in reach however the copy wraps.
                    view()
                        .max_w(px(460.0))
                        .max_h(|| Length::from(window().height - px(32.0)))
                        .p(|| px(length(Size::PadPanel, 20.0)))
                        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                        .rounded(|| px(length(Size::RadiusPopover, 14.0)))
                        .border_1()
                        .border_color(|| theme().border)
                        .bg(|| theme().popover)
                        .child(heading(title, Size::TextTitle, Size::LeadingTitle))
                        .child(
                            scroll().flex_shrink(1.0).min_h(px(0.0)).child(
                                view()
                                    .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                                    .children(scope.into_iter().map(body))
                                    .child(muted(strings.get(Text::EraseOutside)))
                                    .child(choice(
                                        move || consent.get().is_some_and(|p| p.remove_models),
                                        move |checked| {
                                            consent.update(|pending| {
                                                if let Some(pending) = pending {
                                                    pending.remove_models = checked;
                                                }
                                            });
                                        },
                                        strings.get(Text::EraseModelsChoice),
                                        strings.get(Text::EraseModelsHelp),
                                    ))
                                    .child(body(strings.with_app(Text::EraseWarning))),
                            ),
                        )
                        .child(
                            view()
                                .flex_shrink_0()
                                .flex_row()
                                .justify_end()
                                .gap(px(8.0))
                                .child(
                                    action(
                                        strings.get(Text::EraseCancel),
                                        Kind::Secondary,
                                        || false,
                                        close,
                                    )
                                    .element_ref(&cancel),
                                )
                                .child(action(
                                    strings.get(Text::EraseTitle),
                                    Kind::Destructive,
                                    move || !offered,
                                    move || {
                                        // Taken before anything re-renders, so a second press finds
                                        // nothing to confirm.
                                        if let Some(pending) = consent.get() {
                                            consent.set(None);
                                            confirm(pending.opening, pending.remove_models);
                                        }
                                    },
                                )),
                        ),
                ),
        )
}

/// The brain's refusal of an erase whose Settings host has closed, with the row's own lines.
fn refused_page(screen: Signal<Screen>, close: impl Fn() + 'static) -> AnyElement {
    let strings = Strings::english();
    let (status, link) = screen.with(|screen| (screen.status, screen.link));
    let gap = || px(length(Size::GapGroupHeader, 8.0));
    view()
        .gap(|| px(length(Size::GapGroup, 20.0)))
        .child(heading(
            strings.get(Text::EraseTitle),
            Size::TextHeading,
            Size::LeadingHeading,
        ))
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .gap(gap)
                .children(
                    row(status, link)
                        .lines
                        .into_iter()
                        .map(|line| body(strings.with_app(line))),
                ),
        )
        .child(view().flex_row().child(action(
            strings.get(Text::EraseClose),
            Kind::Secondary,
            || false,
            close,
        )))
        .into_element()
}

/// What the window says of the link while it has no erase state to show.
fn link_text(link: LinkState) -> Text {
    match link {
        LinkState::Failed => Text::Failed,
        LinkState::StoreFull => Text::StoreFull,
        LinkState::OutputUnavailable => Text::OutputUnavailable,
        LinkState::Connecting | LinkState::Connected => Text::Connecting,
        LinkState::Reconnecting | LinkState::Restarting => Text::Reconnecting,
    }
}

/// The Delete everything row as both sides of the restart draw it: Settings until the asking
/// shell exits, then the fresh shell's maintenance window, so the hand-off reads as one row.
pub(super) fn erase_row(under: AnyElement, control: Option<AnyElement>) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .child(
            view()
                .flex_1()
                .child(body(Strings::english().get(Text::EraseTitle)))
                .child(
                    view()
                        .accessibility_live_region(|| LiveRegion::Polite)
                        .child(under),
                ),
        )
        .children(control)
}

/// The row's line under its title.
pub(super) fn status_line(line: Line) -> AnyElement {
    let strings = Strings::english();
    match line {
        Line::Problem(problem) => text(strings.with_app(problem))
            .text_size(|| px(length(Size::TextBody, 14.0)))
            .line_height(|| px(length(Size::LeadingBody, 20.0)))
            .text_color(|| theme().destructive)
            .into_element(),
        Line::Status(status) => muted(strings.with_app(status)).into_element(),
        Line::Body(text) | Line::Item(text) => body(strings.with_app(text)).into_element(),
    }
}

/// Delete…, which stays in the row, disabled, while the profile is deleting.
pub(super) fn delete_button(
    disabled: impl Fn() -> bool + Clone + 'static,
    open: impl Fn() + 'static,
) -> AnyElement {
    let strings = Strings::english();
    action(
        strings.get(Text::EraseOpen),
        Kind::Destructive,
        disabled,
        open,
    )
    .accessibility_label(format!(
        "{}, {}",
        strings.get(Text::EraseTitle),
        strings.get(Text::EraseOpen)
    ))
    .into_element()
}

fn maintenance_page(
    screen: Signal<Screen>,
    tell: impl Fn(Press) + 'static,
    quit: impl Fn() + 'static,
    retry: impl Fn(u64) + 'static,
) -> AnyElement {
    let strings = Strings::english();
    let (status, link, offer) = screen.with(|screen| (screen.status, screen.link, screen.retry));
    let EraseStatus::Maintenance(state) = status else {
        return view().into_element();
    };
    let page = maintenance(state, link, offer);
    let gap = || px(length(Size::GapGroupHeader, 8.0));
    let mut lines = page.lines.into_iter();
    let under = lines
        .next()
        .map_or_else(|| view().into_element(), status_line);
    let control = match page.try_again {
        Some(offer) => action(
            strings.get(Text::EraseTryAgain),
            Kind::Secondary,
            || false,
            move || tell(Press::TryAgain { offer }),
        )
        .into_element(),
        None => delete_button(|| true, || {}),
    };
    let mut below = view()
        .accessibility_live_region(|| LiveRegion::Polite)
        .gap(gap);
    // The reported categories read as one list, in the page's order.
    let mut items = Vec::new();
    for line in lines.map(Some).chain([None]) {
        if let Some(Line::Item(text)) = line {
            items.push(body(format!("• {}", strings.with_app(text))).into_element());
            continue;
        }
        if !items.is_empty() {
            let list = view().role(AccessibilityRole::List).gap(gap);
            below = below.child(list.children(std::mem::take(&mut items)));
        }
        if let Some(line) = line {
            below = below.child(status_line(line));
        }
    }
    view()
        .gap(|| px(length(Size::GapGroup, 20.0)))
        .child(heading(
            strings.get(Text::Privacy),
            Size::TextTitle,
            Size::LeadingTitle,
        ))
        .child(
            view()
                .gap(|| px(length(Size::GapCard, 6.0)))
                .child(muted(strings.get(Text::EraseGroup)))
                .child(erase_row(under, Some(control))),
        )
        .child(below)
        .child(
            view()
                .flex_row()
                .gap(px(8.0))
                .children(
                    page.quit
                        .then(|| action(strings.get(Text::Quit), Kind::Secondary, || false, quit)),
                )
                .children(page.retry.map(|id| {
                    action(
                        strings.get(Text::Retry),
                        Kind::Secondary,
                        || false,
                        move || retry(id),
                    )
                })),
        )
        .into_element()
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::Remaining;

    use super::*;

    fn left(categories: &[Category]) -> Remaining {
        let mut remaining = Remaining::default();
        for &category in categories {
            remaining.add(category);
        }
        remaining
    }

    #[test]
    fn the_row_shows_the_brain_s_answer_not_a_guess() {
        let link = LinkState::Connected;
        for (status, open, lines) in [
            (EraseStatus::Available, Some(true), vec![]),
            (EraseStatus::Offline, Some(false), vec![Text::EraseOffline]),
            (EraseStatus::InUse, Some(false), vec![Text::EraseInUse]),
            (
                EraseStatus::NotSent(NotSent::Unsent),
                Some(true),
                vec![Text::EraseUnsent],
            ),
            (
                EraseStatus::NotSent(NotSent::Busy),
                Some(true),
                vec![Text::EraseLocalBusy],
            ),
            (
                EraseStatus::Refused(Refusal::Busy),
                None,
                vec![Text::EraseBusy],
            ),
            (
                EraseStatus::Refused(Refusal::Failed),
                None,
                vec![Text::EraseFailed],
            ),
            (
                EraseStatus::Refused(Refusal::TooOld),
                None,
                vec![Text::EraseTooOld, Text::EraseOldHelp],
            ),
        ] {
            assert_eq!(
                row(status, link),
                Row {
                    open,
                    status: None,
                    lines
                },
                "{status:?}"
            );
        }
        // Under the title, with Delete… still there, disabled: the request, then Paper's
        // "Deleting…" as the asking shell's last frame.
        assert_eq!(
            row(EraseStatus::Requesting, LinkState::Connected),
            Row {
                open: Some(false),
                status: Some(Text::EraseRequesting),
                lines: vec![]
            }
        );
        for status in [EraseStatus::Requesting, EraseStatus::Available] {
            assert_eq!(
                row(status, LinkState::Restarting),
                Row {
                    open: Some(false),
                    status: Some(Text::EraseErasing),
                    lines: vec![]
                },
                "{status:?}"
            );
        }
    }

    /// The reported categories in the order the user reads them, Other last, and the Connections help only while Connections is reported.
    #[test]
    fn incomplete_lists_exactly_what_was_reported() {
        let remaining = left(&[
            Category::Other,
            Category::Models,
            Category::Connections,
            Category::History,
        ]);
        let page = maintenance(
            Maintenance::Incomplete {
                remaining,
                retry: Some(4),
            },
            LinkState::Connected,
            None,
        );
        assert_eq!(
            page,
            Status {
                lines: vec![
                    Line::Problem(Text::EraseIncomplete),
                    Line::Body(Text::EraseRemaining),
                    Line::Item(Text::EraseRemHistory),
                    Line::Item(Text::EraseRemConnections),
                    Line::Item(Text::EraseRemModels),
                    Line::Item(Text::EraseRemOther),
                    Line::Body(Text::EraseConnectionsHelp),
                    Line::Body(Text::EraseOwed),
                ],
                try_again: Some(4),
                retry: None,
                quit: true,
            }
        );
        let logs = maintenance(
            Maintenance::Incomplete {
                remaining: left(&[Category::Logs]),
                retry: None,
            },
            LinkState::Connected,
            None,
        );
        assert_eq!(
            logs.lines,
            [
                Line::Problem(Text::EraseIncomplete),
                Line::Body(Text::EraseRemaining),
                Line::Item(Text::EraseRemLogs),
                Line::Body(Text::EraseOwed),
            ]
        );
        assert_eq!(
            logs.try_again, None,
            "no retry without this connection's offer"
        );
        let none = maintenance(
            Maintenance::Incomplete {
                remaining: Remaining::default(),
                retry: Some(4),
            },
            LinkState::Connected,
            None,
        );
        assert_eq!(
            none.lines,
            [
                Line::Problem(Text::EraseIncomplete),
                Line::Body(Text::EraseOwed)
            ],
            "no empty list or its label"
        );
    }

    /// What went wrong reads as the row's problem line; a reconnect or a connection still coming
    /// keeps the link's own words.
    #[test]
    fn failures_read_as_the_row_s_problem() {
        for (link, line) in [
            (LinkState::Failed, Line::Problem(Text::Failed)),
            (LinkState::StoreFull, Line::Problem(Text::StoreFull)),
            (LinkState::Connecting, Line::Status(Text::Connecting)),
            (
                LinkState::OutputUnavailable,
                Line::Status(Text::OutputUnavailable),
            ),
        ] {
            assert_eq!(
                maintenance(Maintenance::Starting, link, None).lines,
                [line],
                "{link:?}"
            );
        }
        assert_eq!(
            maintenance(Maintenance::Busy, LinkState::Connected, None).lines,
            [
                Line::Problem(Text::EraseMaintBusy),
                Line::Body(Text::EraseOwed)
            ]
        );
    }

    /// The handover keeps saying it's opening through its expected reconnect; a real failure
    /// gets the link's own recovery, never an erase retry.
    #[test]
    fn opening_survives_the_handover_but_not_a_failure() {
        let opening = maintenance(Maintenance::Opening, LinkState::Reconnecting, Some(3));
        assert_eq!(
            opening,
            Status {
                lines: vec![Line::Status(Text::EraseOpening)],
                try_again: None,
                retry: None,
                quit: false,
            }
        );
        for state in [Maintenance::Opening, Maintenance::Starting] {
            assert_eq!(
                maintenance(state, LinkState::Failed, Some(3)),
                Status {
                    lines: vec![Line::Problem(Text::Failed)],
                    try_again: None,
                    retry: Some(3),
                    quit: true,
                }
            );
        }
        assert_eq!(
            maintenance(Maintenance::Starting, LinkState::Reconnecting, Some(3)),
            Status {
                lines: vec![Line::Status(Text::Reconnecting)],
                try_again: None,
                retry: None,
                quit: true,
            }
        );
        assert_eq!(
            maintenance(Maintenance::Erasing, LinkState::Connected, None).lines,
            [
                Line::Status(Text::EraseErasing),
                Line::Body(Text::EraseOwed)
            ]
        );
    }
}
