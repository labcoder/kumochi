//! Settings › Models, "On this computer": the user's own model server, found by its address and saved
//! by picking one of its models.

use kumochi_protocol::local_tier::LocalTier;
use kumochi_protocol::message::{ErrorKey, LocalServer, UserError};
use kumochi_shell_core::settings::{LocalPress, LocalRow, LocalSection, LocalStatus};
use kumochi_shell_core::strings::Text;
use nsh_base::{radio_group, theme};
use nsh_core::element::{
    Accessible, ElementTarget, Interactive, IntoElement, ParentElement, Signal, Styled, computed,
    dynamic, each, effect, font_scale, px, view, when,
};
use nsh_core::geometry::relative;

use super::super::erase::Screen;
use super::line;
use crate::ui::button::{Kind, action};
use crate::ui::control::focus_ring;
use crate::ui::radio;
use crate::ui::setting::{Notes, action_strip, field_height, row, saving_notes, wrapping_row};
use crate::ui::switch::switch;
use crate::ui::text::{caption, heading};
use crate::ui::theme::{Size, text_input};
use crate::words::catalog;

/// What finding a server can say, and what a saved one can. Its row keeps room for each, so none moves
/// what's under it.
const FINDING: [Text; 4] = [
    Text::LocalFinding,
    Text::LocalPick,
    Text::LocalNoModels,
    Text::LocalAddressWrong,
];
const SAVED: [Text; 4] = [
    Text::LocalChecking,
    Text::LocalReady,
    Text::LocalGone,
    Text::LocalRemote,
];
/// Why a server can't be read, and the last only of a saved one.
const REASONS: [ErrorKey; 6] = [
    ErrorKey::LocalOff,
    ErrorKey::LocalNotAnswering,
    ErrorKey::LocalUnfinished,
    ErrorKey::LocalRefused,
    ErrorKey::LocalUnreadable,
    ErrorKey::LocalOllamaOld,
];

/// What the section has shown, which is nothing while this build has no local models.
fn shown<T: Clone + PartialEq + 'static>(
    screen: Signal<Screen>,
    read: impl Fn(&LocalSection) -> T + 'static,
) -> nsh_core::element::Memo<Option<T>> {
    computed(move || screen.with(|screen| screen.local.as_deref().map(&read)))
}

pub(super) fn section(
    screen: Signal<Screen>,
    visible: impl Fn() -> bool + Copy + 'static,
    press: impl Fn(LocalPress) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let saved = shown(screen, |local| {
        local.saved.as_ref().map(|saved| saved.address)
    });
    let saved = move || saved.get().flatten();
    // The switch asks of one server and model, so another gets a switch of its own.
    let asked = shown(screen, |local| {
        let saved = local.saved.clone();
        saved.map(|saved| LocalServer {
            pictures: false,
            ..saved
        })
    });
    let show = press.clone();
    effect(move || {
        if visible() && saved().is_some() {
            show(LocalPress::Shown);
        }
    });
    let more = shown(screen, |local| local.more);
    let (server, screenshots) = (press.clone(), press.clone());
    view()
        .gap(px(4.0))
        .pt(px(16.0))
        .child(heading(
            strings.get(Text::LocalTitle),
            Size::TextBody,
            Size::LeadingBody,
        ))
        .child(caption(strings.get(Text::LocalNote)))
        .child(dynamic(move || match saved() {
            Some(address) => in_use(screen, address.to_string(), server.clone()).into_element(),
            None => connect(screen, server.clone()).into_element(),
        }))
        .child(models(screen, press))
        .child(line(move || {
            (more.get() == Some(true)).then(|| catalog().get(Text::LocalMore))
        }))
        .child(dynamic(move || {
            asked.get().flatten().map(|server| {
                view()
                    .gap(px(4.0))
                    .child(caption(catalog().get(Text::LocalSwitching)))
                    .child(caption(catalog().get(Text::LocalUse)))
                    .child(pictures(screen, server, screenshots.clone()))
            })
        }))
        .child(caption(strings.with_app(Text::LocalTrust)))
}

/// The status over `resting`, in a place as tall as the tallest of `states` and `reasons`, so the
/// controls beside it stay.
fn status(
    screen: Signal<Screen>,
    resting: impl IntoElement,
    states: &[Text],
    reasons: &[ErrorKey],
) -> Notes {
    let strings = catalog();
    let states: Vec<_> = states.iter().map(|text| strings.get(*text)).collect();
    let reasons = reasons
        .iter()
        .map(|key| strings.error(&UserError::from(*key)));
    let now = shown(screen, |local| local.status.clone());
    let told = move || {
        now.get().flatten().map(|status| match status {
            LocalStatus::Text(text) => catalog().get(text),
            LocalStatus::Error(error) => catalog().error(&error),
        })
    };
    saving_notes(resting, told, states.into_iter().chain(reasons))
}

fn connect(
    screen: Signal<Screen>,
    press: impl Fn(LocalPress) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let label = strings.get(Text::LocalAddress);
    let typed = shown(screen, |local| local.typed.clone());
    let typed = move || typed.get().unwrap_or_default();
    let busy = shown(screen, |local| local.busy);
    let offline = move || screen.with(|screen| screen.appearance_generation.is_none());
    let notes = status(
        screen,
        caption(strings.get(Text::LocalAddressHint)),
        &FINDING,
        &REASONS[..5],
    );
    let (change, submit) = (press.clone(), press.clone());
    wrapping_row(label.clone(), notes, move |notes| {
        action_strip()
            .child(
                text_input()
                    .label(label)
                    .readonly(offline)
                    .value(typed)
                    .on_change(move |text: &str| change(LocalPress::Address(text.to_owned())))
                    .on_submit(move |_: &str| submit(LocalPress::Find))
                    .accessibility_described_by(move || Some(notes))
                    .w(|| px(150.0 * font_scale().max(1.0)))
                    .max_w(relative(1.0))
                    .h(field_height)
                    .px(px(12.0))
                    .rounded_md()
                    .border_1()
                    .border_color(|| theme().input)
                    .focus_visible(focus_ring),
            )
            .child(action(
                strings.get(Text::LocalFind),
                Kind::Primary,
                move || offline() || busy.get() == Some(true) || typed().trim().is_empty(),
                move || press(LocalPress::Find),
            ))
    })
}

fn in_use(
    screen: Signal<Screen>,
    address: String,
    press: impl Fn(LocalPress) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let offline = move || screen.with(|screen| screen.appearance_generation.is_none());
    let button = |text, sent: LocalPress| {
        let press = press.clone();
        action(strings.get(text), Kind::Secondary, offline, move || {
            press(sent.clone());
        })
    };
    wrapping_row(address, status(screen, view(), &SAVED, &REASONS), |_| {
        action_strip()
            .child(button(Text::LocalCheck, LocalPress::Check))
            .child(button(Text::LocalRemove, LocalPress::Remove))
    })
}

/// What Kumochi suggests for this computer, then the server's other models. A row stays while it says
/// the same, so a pick or another list keeps the focus on it.
fn models(
    screen: Signal<Screen>,
    press: impl Fn(LocalPress) + Clone + 'static,
) -> impl IntoElement {
    let suggested = shown(screen, |local| local.suggested.clone());
    let rows = shown(screen, |local| local.rows.clone());
    let suggests = move || suggested.with(|all| all.as_ref().is_some_and(|all| !all.is_empty()));
    let lists = move || rows.with(|all| all.as_ref().is_some_and(|all| !all.is_empty()));
    let unknown = shown(screen, LocalSection::memory_unknown);
    let offline = move || screen.with(|screen| screen.appearance_generation.is_none());
    let title = |text| heading(catalog().get(text), Size::TextCaption, Size::LeadingCaption);
    when(
        move || suggests() || lists(),
        move || {
            let (best, other) = (press.clone(), press.clone());
            radio_group()
                .accessibility_label(catalog().get(Text::LocalTitle))
                .child(when(suggests, move || {
                    let best = best.clone();
                    view()
                        .child(dynamic(move || {
                            if unknown.get() == Some(true) {
                                caption(catalog().with_app(Text::LocalMemoryUnknown))
                            } else {
                                title(Text::LocalFits)
                            }
                        }))
                        .child(each(
                            move || suggested.get().unwrap_or_default(),
                            |it| (it.tier, it.best, key(it.row.as_ref()), said(it.notes())),
                            move |shown, _| {
                                let it = shown.get_untracked();
                                let name = catalog().get(match it.tier {
                                    LocalTier::Light => Text::LocalLight,
                                    LocalTier::Balanced => Text::LocalBalanced,
                                    LocalTier::Strong => Text::LocalStrong,
                                });
                                let kind = if it.best {
                                    Text::LocalBest
                                } else {
                                    Text::LocalLighter
                                };
                                model(
                                    catalog().with_model(kind, &name),
                                    said(it.notes()),
                                    it.row,
                                    move || {
                                        shown.with(|it| it.row.as_ref().is_some_and(|r| r.chosen))
                                    },
                                    offline,
                                    best.clone(),
                                )
                            },
                        ))
                        .child(caption(catalog().with_app(Text::LocalUntested)))
                }))
                .child(when(
                    move || suggests() && lists(),
                    move || view().pt(px(8.0)).child(title(Text::LocalAlso)),
                ))
                .child(each(
                    move || rows.get().unwrap_or_default(),
                    |row| (key(Some(row)), said(row.notes.iter().copied())),
                    move |shown, _| {
                        let row = shown.get_untracked();
                        model(
                            row.name.as_str().to_owned(),
                            said(row.notes.iter().copied()),
                            Some(row),
                            move || shown.with(|row| row.chosen),
                            offline,
                            other.clone(),
                        )
                    },
                ))
        },
    )
}

/// Which model a row is for.
fn key(row: Option<&LocalRow>) -> Option<(String, String)> {
    row.map(|row| (row.address.to_string(), row.model.as_str().to_owned()))
}

fn said(notes: impl Iterator<Item = Text>) -> Vec<String> {
    notes.map(|text| catalog().with_app(text)).collect()
}

/// One model's radio; with no row on the server there's nothing to pick.
fn model(
    label: String,
    notes: Vec<String>,
    row: Option<LocalRow>,
    chosen: impl Fn() -> bool + Clone + 'static,
    offline: impl Fn() -> bool + Clone + 'static,
    press: impl Fn(LocalPress) + 'static,
) -> impl IntoElement {
    let blocked = row.as_ref().is_none_or(|row| row.blocked);
    radio::row(
        label,
        notes,
        chosen,
        move || blocked || offline(),
        move || {
            if let Some(row) = &row {
                press(LocalPress::Pick(row.address, row.model.clone()));
            }
        },
    )
}

/// The switch for `server`'s screenshots.
fn pictures(
    screen: Signal<Screen>,
    server: LocalServer,
    press: impl Fn(LocalPress) + Clone + 'static,
) -> impl IntoElement {
    let label = catalog().get(Text::LocalPictures);
    let given = shown(screen, |local| {
        local.saved.as_ref().is_some_and(|saved| saved.pictures)
    });
    let given = move || given.get() == Some(true);
    let blind = shown(screen, |local| local.text_only);
    let blind = move || blind.get() == Some(true);
    let offline = move || screen.with(|screen| screen.appearance_generation.is_none());
    let help = caption(move || {
        catalog().get(if blind() {
            Text::LocalPicturesTextOnly
        } else {
            Text::LocalPicturesHelp
        })
    });
    row(label.clone(), help, move |notes| {
        switch(
            label,
            given,
            // A yes given before the model was known to read text alone can still be taken back.
            move || blind() && !given() || offline(),
            move |pictures| {
                press(LocalPress::Pictures(LocalServer {
                    pictures,
                    ..server.clone()
                }));
            },
        )
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
}
