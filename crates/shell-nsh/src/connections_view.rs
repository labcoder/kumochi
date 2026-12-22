//! The shared Connections page and its Cancel-first consent.

use kumochi_protocol::message::{RepoName, VERIFICATION_URI};
use kumochi_shell_core::button::Size as ButtonSize;
use kumochi_shell_core::connections::{Action, ActionKind, Line, Provider, RepoChoices, Row};
use kumochi_shell_core::strings::Text;
use nsh_base::{dialog, theme};
use nsh_core::LiveRegion;
use nsh_core::element::{
    AccessibilityRole, Accessible, Element, IntoElement, ParentElement, Signal, Styled, cleanup,
    computed, dynamic, effect, element_ref, font_scale, open_url, px, signal, spawn, view, when,
};

use crate::platform::shell::connections::{Input, Projection, Visit};
use crate::ui::theme::Size;

use super::Settings;
use crate::ui::button::{Kind, action, action_button, compact, wrap_label};
use crate::ui::dropdown::dropdown;
use crate::ui::setting::{action_strip, title};
use crate::ui::text::{body, heading, muted};
use crate::ui::theme::length;
use crate::words::catalog;

#[path = "connections_view/inline.rs"]
mod inline;

/// GitHub's place in `Connections::rows`; Welcome shows no GitHub row.
const GITHUB_ROW: usize = 3;

#[derive(Clone, PartialEq, Eq)]
struct Consent {
    provider: Provider,
    action: Action,
    ticket: Visit,
}

#[derive(Clone, Copy)]
pub(super) struct Mount {
    visit: Signal<Option<Visit>>,
    consent: Signal<Option<Consent>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Settings,
    Welcome,
}

impl Mount {
    pub(super) fn new(active: impl Fn() -> bool + 'static, send: impl Fn(Input) + 'static) -> Self {
        let visit = signal(None::<Visit>);
        let consent = signal(None);
        cleanup(move || {
            if let Some(left) = visit.get_untracked() {
                left.retire();
            }
        });
        effect(move || match (active(), visit.get_untracked()) {
            (true, None) => {
                let entered = Visit::default();
                visit.set(Some(entered.clone()));
                send(Input::Enter(entered));
            }
            (false, Some(left)) => {
                left.retire();
                consent.set(None);
                visit.set(None);
                send(Input::Leave(left));
            }
            _ => {}
        });
        Self { visit, consent }
    }

    pub(super) fn section(
        self,
        settings: Settings,
        active: impl Fn() -> bool + Copy + 'static,
        send: impl Fn(Input) + Clone + 'static,
        mode: Mode,
    ) -> impl IntoElement {
        let strings = catalog();
        let manage = mode == Mode::Settings;
        let key_mount = nsh_core::element::stored(None);
        let exposed = computed(move || active() && self.consent.get().is_none());
        let choose = send.clone();
        view()
            .gap(|| px(length(Size::GapGroupHeader, 8.0)))
            .children(manage.then(|| title(strings.get(Text::Connections))))
            .children(
                (0..4)
                    .filter(|&index| manage || index != GITHUB_ROW)
                    .map(|index| {
                        let row =
                            computed(move || settings.connections.with(|p| p.rows[index].clone()));
                        let inline = computed(move || {
                            settings.connections.with(|p| {
                                p.rows[index].provider == Provider::ClaudeKey && p.inline.is_some()
                            })
                        });
                        let send = send.clone();
                        dynamic(move || {
                            let send = send.clone();
                            let rendered = self.visit.get();
                            let bind = send.clone();
                            let visit = rendered.clone();
                            let press = move |provider, action: Action| {
                                if active()
                                    && let Some(visit) = &rendered
                                    && self.visit.get_untracked().as_ref() == Some(visit)
                                {
                                    if action.kind() == ActionKind::Disconnect {
                                        if self.consent.get_untracked().is_none() {
                                            key_mount.replace(None);
                                            self.consent.set(Some(Consent {
                                                provider,
                                                action,
                                                ticket: Visit::default(),
                                            }));
                                        }
                                    } else {
                                        send(Input::Press(visit.clone(), action));
                                    }
                                }
                            };
                            if inline.get() {
                                let Some(visit) = visit else {
                                    return view().into_element();
                                };
                                return inline::row(
                                    settings.connections,
                                    row,
                                    visit,
                                    mode,
                                    (key_mount, exposed),
                                    bind,
                                    press,
                                )
                                .into_element();
                            }
                            let mut row = row.get();
                            if !manage {
                                row.actions
                                    .retain(|action| action.kind() != ActionKind::Disconnect);
                            }
                            provider_row(row, mode, press).into_element()
                        })
                    }),
            )
            .children(manage.then(|| {
                dynamic(move || {
                    let send = choose.clone();
                    let rendered = self.visit.get();
                    github_details(settings, move |choices, repo| {
                        if active()
                            && let Some(visit) = &rendered
                            && self.visit.get_untracked().as_ref() == Some(visit)
                        {
                            send(Input::ChooseRepository(visit.clone(), choices, repo));
                        }
                    })
                })
            }))
    }

    pub(super) fn confirmation(
        self,
        projection: Signal<Projection>,
        active: impl Fn() -> bool + Copy + 'static,
        send: impl Fn(Input) + Clone + 'static,
    ) -> impl IntoElement {
        let current = move || {
            active()
                && self.consent.with(|consent| {
                    consent.as_ref().is_some_and(|consent| {
                        projection.with(|p| {
                            p.rows
                                .iter()
                                .any(|row| row.actions.contains(&consent.action))
                        })
                    })
                })
        };
        effect(move || {
            if !current() && self.consent.get_untracked().is_some() {
                self.consent.set(None);
            }
        });
        when(current, move || {
            let pending = self.consent.get_untracked().expect("open confirmation");
            let send = send.clone();
            let ticket = pending.ticket;
            let still_pending = move || {
                self.consent
                    .get_untracked()
                    .is_some_and(|consent| consent.ticket == ticket)
            };
            let may_cancel = still_pending.clone();
            confirm(
                pending.provider,
                move || {
                    if may_cancel() {
                        self.consent.set(None);
                    }
                },
                move || {
                    if current()
                        && still_pending()
                        && let Some(visit) = self.visit.get_untracked()
                    {
                        self.consent.set(None);
                        send(Input::ConfirmDisconnect(visit, pending.action.clone()));
                    }
                },
            )
        })
    }
}

fn provider_row(
    row: Row,
    mode: Mode,
    press: impl Fn(Provider, Action) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let provider = row.provider;
    view()
        .gap(|| px(length(Size::GapCard, 6.0)))
        .p(px(8.0))
        .border_b_1()
        .border_color(|| theme().border)
        .child(body(strings.get(provider.title())))
        .children(row.notes.iter().map(|note| muted(strings.get(*note))))
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(muted(strings.get(row.heading)))
                .children(row.lines.iter().map(|line| {
                    muted(match line {
                        Line::Text(text) => strings.get(*text),
                        Line::Error(error) => strings.error(error),
                    })
                }))
                .children(row.saved.map(|saved| muted(strings.get(saved))))
                .children(row.notice.map(|notice| muted(strings.get(notice)))),
        )
        .child(actions(row, mode, press))
}

fn actions(
    row: Row,
    mode: Mode,
    press: impl Fn(Provider, Action) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let provider = row.provider;
    action_strip().children(row.actions.into_iter().map(|item| {
        let label = strings.get(item.label());
        let name = format!("{}, {label}", strings.get(provider.title()));
        let (kind, dense) = match item.kind() {
            ActionKind::PasteKey | ActionKind::CancelSignIn => (Kind::Secondary, false),
            ActionKind::CopyCode => (Kind::Link, false),
            ActionKind::Check => (Kind::Link, true),
            ActionKind::Disconnect => (Kind::Secondary, true),
            ActionKind::SignIn => (Kind::Primary, false),
        };
        let press = press.clone();
        let (button, size) = if dense {
            (compact(label, kind, || false), ButtonSize::Compact)
        } else {
            (action_button(label, kind, || false), ButtonSize::Default)
        };
        button
            .style_when(
                move || mode == Mode::Welcome && font_scale() > 1.0,
                |style| wrap_label(style, size),
            )
            .on_press(move || press(provider, item.clone()))
            .accessibility_label(name)
    }))
}

fn github_details(
    settings: Settings,
    choose: impl Fn(RepoChoices, RepoName) + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let (choices, challenge) = settings
        .connections
        .with(|p| (p.repo_choices.clone(), p.challenge.clone()));
    let link_failed = signal(false);
    view()
        .gap(|| px(length(Size::GapCard, 6.0)))
        .px(px(8.0))
        .children(challenge.map(|challenge| {
            let verify = strings.get(Text::GitHubVerification);
            view()
                .gap(|| px(length(Size::GapCard, 6.0)))
                .child(body(challenge.code.as_str().to_owned()))
                .child(
                    action(
                        verify.clone(),
                        Kind::Link,
                        || false,
                        move || {
                            link_failed.set(false);
                            let opened = open_url(VERIFICATION_URI);
                            drop(spawn(async move {
                                if !opened.await {
                                    link_failed.set(true);
                                }
                            }));
                        },
                    )
                    .accessibility_label(verify),
                )
                .child(
                    view()
                        .accessibility_live_region(|| LiveRegion::Polite)
                        .child(when(
                            move || settings.copy_failed.get() == Some(challenge.expires),
                            || muted(catalog().get(Text::ConnectionCopyFailed)),
                        ))
                        .child(when(
                            move || link_failed.get(),
                            || muted(catalog().get(Text::AboutOpenFailed)),
                        )),
                )
        }))
        .children(choices.map(|choices| {
            let titles = choices
                .repos
                .iter()
                .map(|repo| repo.as_str().to_owned())
                .collect();
            let chosen = choices
                .default
                .as_ref()
                .and_then(|default| choices.repos.iter().position(|repo| repo == default));
            let busy = choices.busy;
            let label = strings.get(Text::GitHubDefaultRepository);
            view()
                .gap(|| px(length(Size::GapCard, 6.0)))
                .child(body(label.clone()))
                .child(dropdown(
                    label,
                    titles,
                    Some(strings.get(Text::GitHubChooseRepository)),
                    move || chosen,
                    move || busy,
                    move |place| {
                        if let Some(repo) = choices.repos.get(place) {
                            choose(choices.clone(), repo.clone());
                        }
                    },
                ))
        }))
}

fn confirm(
    provider: Provider,
    cancel: impl Fn() + Clone + 'static,
    disconnect: impl Fn() + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let title = strings.get(Text::ConnectionDisconnectTitle);
    let cancel_name = strings.get(Text::AccountDialogCancel);
    let disconnect_name = strings.get(Text::ConnectionDisconnect);
    let first = element_ref();
    dialog()
        .role(AccessibilityRole::AlertDialog)
        .label(title.clone())
        .close_on_escape(true)
        .close_on_backdrop_press(false)
        .on_cancel(cancel.clone())
        .on_open(move || first.focus())
        .child(
            view()
                .size_full()
                .items_center()
                .justify_center()
                .bg(|| theme().background.opacity(0.6))
                .child(
                    view()
                        .max_w(px(380.0))
                        .p(|| px(length(Size::PadPanel, 20.0)))
                        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
                        .rounded(|| px(length(Size::RadiusPopover, 14.0)))
                        .border_1()
                        .border_color(|| theme().border)
                        .bg(|| theme().popover)
                        .child(heading(title, Size::TextTitle, Size::LeadingTitle))
                        .child(body(strings.get(provider.title())))
                        .child(muted(strings.get(Text::ConnectionDisconnectHelp)))
                        .child(
                            view()
                                .flex_row()
                                .justify_end()
                                .gap(px(8.0))
                                .child(
                                    action(cancel_name.clone(), Kind::Secondary, || false, cancel)
                                        .accessibility_label(cancel_name)
                                        .element_ref(&first),
                                )
                                .child(
                                    action(
                                        disconnect_name.clone(),
                                        Kind::Destructive,
                                        || false,
                                        disconnect,
                                    )
                                    .accessibility_label(disconnect_name),
                                ),
                        ),
                ),
        )
}

#[cfg(test)]
#[path = "connections_view_tests.rs"]
mod tests;
