//! Settings → Privacy: whether Kumo sees your screen, what stays and what leaves, then Your data.

use kumochi_shell_core::settings::{Settings as Prefs, VoicePreference};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_core::LiveRegion;
use nsh_core::element::{Accessible, IntoElement, ParentElement, Signal, Styled, px, view};

use super::super::erase::{self, Screen, row};
use super::voice::{Preference, toggle};
use crate::ui::button::{Kind, action};
use crate::ui::setting::{self, title};
use crate::ui::text::{body, caption, muted};
use crate::ui::theme::{Size, length};

/// What Privacy shows, read from the shared settings each time the screen is made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PrivacyDisplay {
    pub(crate) show_screen: Preference<bool>,
}

impl PrivacyDisplay {
    pub(crate) fn new(prefs: &Prefs) -> Self {
        Self {
            show_screen: VoicePreference {
                choice: prefs.show_screen_choice(),
                pending: prefs.show_screen_pending(),
                error: prefs.show_screen_error(),
                send_error: None,
            }
            .into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivacyPress {
    ShowScreen(bool),
}

pub(super) fn content(
    screen: Signal<Screen>,
    press: impl Fn(PrivacyPress) + 'static,
    open: impl Fn() + 'static,
) -> impl IntoElement {
    let strings = Strings::english();
    let assistant = screen.with(|screen| screen.assistant.clone());
    let show_screen = move || screen.with(|screen| screen.privacy.show_screen.clone());
    // shortcut: this shell offers no screen hold yet, so the help can't name Claude Code's
    // variant; read the offer once screen holds are admitted (OSC-953).
    let help = strings.with_app(Text::show_screen_help(None));
    let said = |label, help| {
        setting::row(strings.get(label), caption(strings.with_app(help)), |_| {
            view()
        })
    };
    view()
        .gap(|| px(length(Size::GapGroup, 20.0)))
        .child(title(strings.get(Text::Privacy)))
        .child(
            view()
                .child(toggle(
                    strings.with_names(Text::ShowScreen, &assistant),
                    caption(help),
                    show_screen,
                    move |on| press(PrivacyPress::ShowScreen(on)),
                ))
                .child(said(Text::PrivacyStays, Text::PrivacyStaysHelp))
                .child(said(Text::PrivacyLeaves, Text::PrivacyLeavesHelp))
                .child(said(Text::PrivacyTracking, Text::PrivacyTrackingHelp)),
        )
        .child(your_data(screen, &assistant, open))
}

/// Your data: Clear Kumo's chat, then Delete everything.
fn your_data(
    screen: Signal<Screen>,
    assistant: &str,
    open: impl Fn() + 'static,
) -> impl IntoElement {
    let strings = Strings::english();
    let (status, link) = screen.with(|screen| (screen.status, screen.link));
    let row_state = row(status, link);
    let gap = || px(length(Size::GapGroupHeader, 8.0));
    let under = row_state.status.map_or_else(
        || muted(strings.get(Text::EraseRowHelp)).into_element(),
        |status| erase::status_line(erase::Line::Status(status)),
    );
    let erase_row = view()
        .gap(gap)
        .child(erase::erase_row(
            under,
            row_state
                .open
                .map(|enabled| erase::delete_button(move || !enabled, open)),
        ))
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .gap(gap)
                .children(
                    row_state
                        .lines
                        .into_iter()
                        .map(|line| body(strings.with_app(line))),
                ),
        );
    view()
        .gap(|| px(length(Size::GapCard, 6.0)))
        .child(muted(strings.get(Text::EraseGroup)))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .child(body(strings.with_names(Text::ClearChatTitle, assistant))),
                )
                // shortcut: Clear's flow isn't built here, so its row is placed inert.
                .child(action(
                    strings.get(Text::ClearChatOpen),
                    Kind::Secondary,
                    || true,
                    || {},
                )),
        )
        .child(erase_row)
}
