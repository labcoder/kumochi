//! The shared Connections page and its Cancel-first consent.

use kumochi_protocol::message::{RepoName, VERIFICATION_URI};
use kumochi_shell_core::button::Size as ButtonSize;
use kumochi_shell_core::connections::{Action, ActionKind, Line, Provider, RepoChoices, Row};
use kumochi_shell_core::strings::Text;
use nsh_base::theme;
use nsh_core::element::{
    Accessible, Element, IntoElement, Memo, ParentElement, SharedString, Signal, Styled,
    after_render, cleanup, computed, dynamic, each, effect, element_ref, open_url, px, signal,
    spawn, untracked, view, when,
};
use nsh_core::{LiveRegion, RevealOptions, ScrollAlignment};

use crate::platform::shell::connections::{Input, Projection, Visit};
use crate::ui::theme::Size;

use super::Settings;
use crate::ui::button::{Kind, action, action_button, compact, compact_link, growing};
use crate::ui::dropdown::fitting_dropdown;
use crate::ui::question::{hold_section_keys, question};
use crate::ui::setting::{action_strip, title};
use crate::ui::text::{body, muted};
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
                            provider_row(row, mode, settings, exposed, press).into_element()
                        })
                    }),
            )
            .children(manage.then(|| {
                dynamic(move || {
                    let send = choose.clone();
                    let rendered = self.visit.get();
                    github_repository(settings, move |choices, repo| {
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
                pending.action.label(),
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

/// The words are made again as they change, and the buttons aren't (see [`actions`]).
fn provider_row(
    row: Memo<Row>,
    mode: Mode,
    settings: Settings,
    exposed: Memo<bool>,
    press: impl Fn(Provider, Action) + Clone + 'static,
) -> impl IntoElement {
    let provider = row.with_untracked(|row| row.provider);
    let notes = computed(move || row.with(|row| row.notes));
    let said =
        computed(move || row.with(|row| (row.heading, row.lines.clone(), row.saved, row.notice)));
    // Welcome withholds the control its text names, so it says where that is.
    let elsewhere = computed(move || {
        let retry = |it: &Action| (it.kind(), it.label()) == (ActionKind::Disconnect, Text::Retry);
        mode == Mode::Welcome && row.with(|row| row.actions.iter().any(retry))
    });
    let offered = move || {
        let mut offered = row.with(|row| row.actions.clone());
        offered.retain(|action| mode == Mode::Settings || action.kind() != ActionKind::Disconnect);
        offered
    };
    let actions = actions(provider, offered, press).into_element();
    let actions = if provider == Provider::GitHub {
        github_sign_in(settings, exposed, actions).into_element()
    } else {
        actions
    };
    view()
        .gap(|| px(length(Size::GapCard, 6.0)))
        .py(px(8.0))
        .border_b_1()
        .border_color(|| theme().border)
        .child(body(catalog().get(provider.title())))
        .child(each(
            move || notes.get().to_vec(),
            |note| *note,
            |note, _| muted(catalog().get(note.get_untracked())),
        ))
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(dynamic(move || {
                    let strings = catalog();
                    let (heading, lines, saved, notice) = said.get();
                    view()
                        .child(muted(strings.get(heading)))
                        .children(lines.iter().map(|line| {
                            muted(match line {
                                Line::Text(text) => strings.get(*text),
                                Line::Error(error) => strings.error(error),
                                Line::Claude(view) => strings.claude_status(Some(*view)),
                            })
                        }))
                        .children(saved.map(|saved| muted(strings.get(saved))))
                        .children(notice.map(|notice| muted(strings.get(notice))))
                        .children(
                            elsewhere
                                .get()
                                .then(|| muted(strings.get(Text::AccountRetryInSettings))),
                        )
                })),
        )
        .child(actions)
}

/// A row's buttons. Each stays, and so keeps the focus, while the row offers the same thing under the
/// same words, and a press sends the action of the row as it shows then. A row takes its Check away as
/// it starts checking, so one with the focus stays until the focus leaves: while the row doesn't offer
/// it, it only looks and reads as unavailable, and a press on it does nothing.
fn actions(
    provider: Provider,
    offered: impl Fn() -> Vec<Action> + 'static,
    press: impl Fn(Provider, Action) + Clone + 'static,
) -> impl IntoElement {
    let offered = computed(offered);
    let checks = computed(move || offered.with(|all| all.iter().any(is_check)));
    let held = signal(None::<Action>);
    let all = move || {
        let mut all = offered.get();
        if let Some(check) = held.get().filter(|_| !checks.get()) {
            let after =
                |it: &Action| matches!(it.kind(), ActionKind::Disconnect | ActionKind::CopyCode);
            all.insert(all.iter().position(after).unwrap_or(all.len()), check);
        }
        all
    };
    action_strip().child(each(
        all,
        |action| (action.kind(), (!is_check(action)).then(|| action.label())),
        move |shown, _| {
            let kind = shown.with_untracked(Action::kind);
            let label = move || catalog().get(shown.with(Action::label));
            let off = move || kind == ActionKind::Check && !checks.get();
            let name = move || {
                let strings = catalog();
                let name = strings.row_action(&strings.get(provider.title()), &label());
                if off() {
                    strings.with_model(Text::LocalUnavailable, &name)
                } else {
                    name
                }
            };
            let words = move || SharedString::from(label());
            let button = match kind {
                ActionKind::PasteKey | ActionKind::CancelSignIn => {
                    action_button(words, Kind::Secondary, || false)
                }
                ActionKind::CopyCode => action_button(words, Kind::Link, || false),
                ActionKind::Check => growing(compact_link(words, off), ButtonSize::Compact),
                ActionKind::Disconnect => growing(
                    compact(words, Kind::Secondary, || false),
                    ButtonSize::Compact,
                ),
                ActionKind::SignIn => action_button(words, Kind::Primary, || false),
            };
            let button = if kind == ActionKind::Check {
                let check = element_ref();
                check.on_focus_in(move || held.set(Some(shown.get_untracked())));
                check.on_focus_out(move || held.set(None));
                effect(move || {
                    let now = shown.get();
                    if held.with_untracked(Option::is_some) {
                        held.set(Some(now));
                    }
                });
                button.element_ref(&check)
            } else {
                button
            };
            let press = press.clone();
            button
                .on_press(move || {
                    if !untracked(off) {
                        press(provider, shown.get_untracked());
                    }
                })
                .accessibility_label(move || Some(name().into()))
        },
    ))
}

fn is_check(action: &Action) -> bool {
    action.kind() == ActionKind::Check
}

fn github_sign_in(
    settings: Settings,
    exposed: Memo<bool>,
    actions: impl IntoElement,
) -> impl IntoElement {
    let challenge = computed(move || settings.connections.with(|p| p.challenge.clone()));
    let controls = element_ref();
    effect(move || {
        if exposed.get() && challenge.with(Option::is_some) {
            after_render(move || {
                controls.reveal(
                    RevealOptions::default()
                        .vertical(ScrollAlignment::Nearest)
                        .animated(false),
                );
            });
        }
    });
    view()
        .gap(|| px(length(Size::GapCard, 6.0)))
        .element_ref(&controls)
        .child(actions)
        .child(dynamic(move || {
            let challenge = challenge.get()?;
            let verify = catalog().get(Text::GitHubVerification);
            let link_failed = signal(false);
            Some(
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
                        .self_start()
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
                    ),
            )
        }))
}

fn github_repository(
    settings: Settings,
    choose: impl Fn(RepoChoices, RepoName) + 'static,
) -> Option<impl IntoElement> {
    let strings = catalog();
    let choices = settings.connections.with(|p| p.repo_choices.clone());
    choices.map(|choices| {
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
            .child(fitting_dropdown(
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
    })
}

/// Asks before the row's `label` control, in the words for what its request does.
fn confirm(
    provider: Provider,
    label: Text,
    cancel: impl Fn() + Clone + 'static,
    disconnect: impl Fn() + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let (title, help, answer): (_, &[Text], _) = match label {
        Text::Retry => (
            Text::AccountSignOutRetryTitle,
            &[Text::AccountSignOutRetryBody],
            Text::Retry,
        ),
        Text::AccountForget => (
            Text::AccountForgetTitle,
            &[Text::AccountForgetBody],
            Text::AccountForgetConfirm,
        ),
        _ => (
            Text::ConnectionDisconnectTitle,
            match provider {
                Provider::ChatGptPlan => {
                    &[Text::AccountSignOutBody, Text::AccountSignOutRegistration]
                }
                Provider::ClaudePlan => &[Text::ClaudeDisconnectBody],
                Provider::ClaudeKey => &[Text::AnthropicRemoveBody],
                Provider::GitHub => &[Text::ConnectionDisconnectHelp],
            },
            Text::ConnectionDisconnect,
        ),
    };
    hold_section_keys();
    question(
        strings.get(title),
        view()
            .gap(|| px(length(Size::GapGroupHeader, 8.0)))
            .child(body(strings.get(provider.title())))
            .children(help.iter().map(|&line| muted(strings.get(line)))),
        (strings.get(Text::AccountDialogCancel), strings.get(answer)),
        || false,
        cancel,
        disconnect,
    )
}

#[cfg(test)]
#[path = "connections_view_tests.rs"]
mod tests;
