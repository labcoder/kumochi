//! Settings → Privacy: whether Kumo sees your screen, what stays and what leaves, the permission
//! rows, then Your data.

use std::rc::Rc;

use kumochi_protocol::message::ModelName;
use kumochi_shell_core::link::LinkState;
use kumochi_shell_core::runs::Runs;
use kumochi_shell_core::settings::{Settings as Prefs, VoicePreference};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_core::LiveRegion;
use nsh_core::element::{
    Accessible, ElementRef, IntoElement, ParentElement, Signal, Styled, computed, dynamic, effect,
    px, signal, view, when,
};

use super::super::erase::{self, Screen, row};
use super::PreferencePress;
use super::voice::{Preference, toggle};
use crate::ui::button::{Kind, action};
use crate::ui::question::{hold_section_keys, question};
use crate::ui::setting::{self, title};
use crate::ui::text::{body, caption, muted};
use crate::ui::theme::{Size, length};
use crate::words::catalog;

/// What Privacy shows, read from the shared settings and the shell each time the screen is made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PrivacyDisplay {
    pub(crate) show_screen: Preference<bool>,
    pub(crate) screen_hold_wired: bool,
    pub(crate) screen_recipient: Option<ModelName>,
    /// A Clear of Kumo's chat waits for the brain's answer.
    pub(crate) clearing: bool,
    /// What the last Clear came to, until the next Settings visit.
    pub(crate) clear_said: Option<Text>,
    /// The brain's purge debt for deleted history: `Some(true)` while old copies stay.
    pub(crate) cleanup_pending: Option<bool>,
    /// The profile's folder didn't open, until the next press or Settings visit.
    pub(crate) folder_failed: bool,
}

impl PrivacyDisplay {
    pub(crate) fn new(prefs: &Prefs, runs: &Runs, clear_said: Option<Text>) -> Self {
        Self {
            show_screen: VoicePreference {
                choice: prefs.show_screen_choice(),
                pending: prefs.show_screen_pending(),
                error: prefs.show_screen_error(),
                send_error: prefs.show_screen_send_error(),
            }
            .into(),
            screen_hold_wired: false,
            screen_recipient: None,
            folder_failed: false,
            clearing: runs.unconfirmed_main_chat_clear().is_some(),
            clear_said,
            cleanup_pending: runs.history_cleanup_pending(),
        }
    }

    pub(crate) fn screen_help(&self, strings: &Strings) -> String {
        if !self.screen_hold_wired {
            return strings.get(Text::ShowScreenSaveOnly);
        }
        let help = strings.get(Text::NshShowScreenHelp);
        let notice = match &self.screen_recipient {
            Some(model) => strings.with_model(Text::ScreenNoteCan, model.as_str()),
            None if self.show_screen.choice == Some(true) => strings.get(Text::ScreenNoteCant),
            None => return help,
        };
        format!("{notice}\n{help}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrivacyPress {
    ShowScreen(bool),
    /// Clear's final button, under the opening its question was asked in.
    ClearChat {
        opening: u64,
    },
    /// Your files' Open folder.
    OpenFolder,
}

/// Clear asks first in the Settings host where Clear… was pressed, as Delete everything does: the
/// question shows while the opening it took is current and the host shows Settings, and a host
/// leaving Settings cancels it. Its final button sends that opening once, under the settings view
/// shown, and the question closes.
pub(super) fn consent(
    screen: Signal<Screen>,
    visible: impl Fn() -> bool + Copy + 'static,
    preference: impl Fn(u64, PreferencePress) + Clone + 'static,
) -> (impl Fn() + Copy + 'static, impl IntoElement) {
    let asked = signal(None::<u64>);
    effect(move || {
        if !visible() && asked.get_untracked().is_some() {
            asked.set(None);
        }
    });
    let shows = move || {
        let held = asked.get();
        visible() && held.is_some() && held == screen.with(|s| s.opening)
    };
    let ask = move || {
        if visible() {
            asked.set(screen.with_untracked(|s| s.opening));
        }
    };
    let question = move || {
        let strings = catalog();
        let assistant = screen.with_untracked(|s| s.assistant.clone());
        let preference = preference.clone();
        hold_section_keys();
        question(
            strings.with_names(Text::ClearChatAsk, &assistant),
            view()
                .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                .child(body(strings.with_names(Text::ClearChatHelp, &assistant)))
                .child(muted(strings.get(Text::ClearChatOutside))),
            (
                strings.get(Text::EraseCancel),
                strings.get(Text::ClearChatConfirm),
            ),
            || false,
            move || asked.set(None),
            move || {
                // Taken before anything re-renders, so a second press finds nothing to confirm.
                if let Some(opening) = asked.get() {
                    asked.set(None);
                    if let Some(generation) = screen.with_untracked(|s| s.appearance_generation) {
                        let press = PrivacyPress::ClearChat { opening };
                        preference(generation, PreferencePress::Privacy(press));
                    }
                }
            },
        )
    };
    (ask, when(shows, question))
}

pub(super) fn content(
    screen: Signal<Screen>,
    press: impl Fn(PrivacyPress) + 'static,
    (clear, delete): (impl Fn() + 'static, impl Fn() + 'static),
    grants: impl IntoElement,
    control: ElementRef,
) -> impl IntoElement {
    let strings = catalog();
    let press = Rc::new(press);
    let (clear, delete) = (Rc::new(clear), Rc::new(delete));
    // Only a new name draws the switch's row again, so its save's status and focus stay.
    let assistant = computed(move || screen.with(|screen| screen.assistant.clone()));
    let assistant = move || assistant.get();
    let gap = || px(length(Size::GapGroup, 20.0));
    // Each part that reads the screen redraws on its own, so the rows between them stay mounted.
    let showing = Rc::clone(&press);
    let help_strings = Rc::clone(&strings);
    let shown = dynamic(move || {
        let (strings, press) = (Rc::clone(&help_strings), Rc::clone(&showing));
        let help = move || screen.with(|screen| screen.privacy.screen_help(&strings));
        let said = |label, help| {
            let strings = Rc::clone(&help_strings);
            let words = move || {
                let mut words = strings.with_app(help);
                if label == Text::PrivacyLeaves {
                    screen.with(|screen| {
                        if let Some(server) = screen
                            .local
                            .as_ref()
                            .and_then(|local| local.saved.as_ref())
                            .filter(|server| server.pictures)
                        {
                            words.push(' ');
                            words.push_str(&strings.local_screenshots(server));
                        }
                    });
                }
                words
            };
            setting::row(help_strings.get(label), caption(words), |_| view())
        };
        view()
            .child(toggle(
                help_strings.with_names(Text::ShowScreen, &assistant()),
                caption(help),
                control,
                move || screen.with(|screen| screen.privacy.show_screen.clone()),
                move |on| press(PrivacyPress::ShowScreen(on)),
            ))
            .child(said(Text::PrivacyStays, Text::PrivacyStaysHelp))
            .child(said(Text::PrivacyLeaves, Text::PrivacyLeavesHelp))
            .child(said(Text::PrivacyTracking, Text::PrivacyTrackingHelp))
    });
    let data = dynamic(move || {
        let (clear, delete, open_folder) =
            (Rc::clone(&clear), Rc::clone(&delete), Rc::clone(&press));
        view()
            .gap(gap)
            .child(your_data(
                screen,
                &assistant(),
                move || clear(),
                move || delete(),
            ))
            .child(your_files(screen, move || {
                open_folder(PrivacyPress::OpenFolder);
            }))
    });
    view()
        .gap(gap)
        .child(title(strings.get(Text::Privacy)))
        .child(shown)
        .child(grants)
        .child(data)
}

/// Your files: the profile's folder opens in the system's file manager.
fn your_files(screen: Signal<Screen>, open: impl Fn() + 'static) -> impl IntoElement {
    let strings = catalog();
    let failed = computed(move || screen.with(|screen| screen.privacy.folder_failed));
    let title = strings.get(Text::PrivacyFiles);
    let under = dynamic(move || {
        if failed.get() {
            erase::status_line(erase::Line::Problem(Text::PrivacyFolderFailed))
        } else {
            muted(catalog().with_app(Text::PrivacyFilesHelp)).into_element()
        }
    });
    let open_label = strings.get(Text::PrivacyOpenFolder);
    let button = action(open_label.clone(), Kind::Secondary, || false, open)
        .accessibility_label(format!("{title}, {open_label}"))
        .into_element();
    erase::erase_row(title, under, Some(button))
}

/// Your data: Clear Kumo's chat, then Delete everything. Only the words under a button are made again
/// as they change, so the button keeps the focus.
fn your_data(
    screen: Signal<Screen>,
    assistant: &str,
    clear: impl Fn() + 'static,
    delete: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let erasing = computed(move || screen.with(|screen| (screen.status, screen.link)));
    let erasing = move || {
        let (status, link) = erasing.get();
        row(status, link)
    };
    let gap = || px(length(Size::GapGroupHeader, 8.0));
    let under = dynamic(move || {
        erasing().status.map_or_else(
            || muted(catalog().get(Text::EraseRowHelp)).into_element(),
            |status| erase::status_line(erase::Line::Status(status)),
        )
    });
    let offered = computed(move || erasing().open);
    let button = when(
        move || offered.get().is_some(),
        move || erase::delete_button(move || offered.get() != Some(true), delete.clone()),
    );
    let erase_row = view()
        .gap(gap)
        .child(erase::erase_row(
            strings.get(Text::EraseTitle),
            under,
            Some(button.into_element()),
        ))
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(dynamic(move || {
                    let row = erasing();
                    let lines = row.lines.into_iter();
                    view()
                        .gap(gap)
                        .children(lines.map(|line| body(catalog().with_app(line))))
                        .children(row.guide.map(erase::guide_link))
                })),
        );
    let clear_title = strings.with_names(Text::ClearChatTitle, assistant);
    let clearing = computed(move || {
        screen.with(|screen| {
            let privacy = &screen.privacy;
            let offline = screen.link != LinkState::Connected;
            (privacy.clearing, privacy.clear_said, offline)
        })
    });
    let named = assistant.to_owned();
    let clear_under = dynamic(move || {
        let strings = catalog();
        match clearing.get() {
            (true, ..) => muted(strings.get(Text::ClearChatClearing)).into_element(),
            (false, None, true) => muted(strings.get(Text::ClearChatOffline)).into_element(),
            (false, Some(Text::ClearChatDone), _) => {
                muted(strings.with_names(Text::ClearChatDone, &named)).into_element()
            }
            (false, Some(Text::ClearChatRemnantsStay), _) => {
                muted(strings.with_names(Text::ClearChatRemnantsStay, &named)).into_element()
            }
            (false, Some(problem), _) => erase::status_line(erase::Line::Problem(problem)),
            (false, None, false) => {
                muted(strings.with_names(Text::ClearChatHelp, &named)).into_element()
            }
        }
    });
    let clear_button = action(
        strings.get(Text::ClearChatOpen),
        Kind::Destructive,
        // Without a settings view to send under, its question could only close unanswered.
        move || screen.with(|s| s.privacy.clearing || s.appearance_generation.is_none()),
        clear,
    )
    .accessibility_label(format!(
        "{clear_title}, {}",
        strings.get(Text::ClearChatOpen)
    ))
    .into_element();
    let cleanup_line = strings.get(Text::HistoryCleanupPending);
    view()
        .gap(|| px(length(Size::GapCard, 6.0)))
        .child(muted(strings.get(Text::EraseGroup)))
        .child(erase::erase_row(
            clear_title,
            clear_under,
            Some(clear_button),
        ))
        .child(when(
            move || screen.with(|screen| screen.privacy.cleanup_pending == Some(true)),
            move || muted(cleanup_line.clone()),
        ))
        .child(erase_row)
}
