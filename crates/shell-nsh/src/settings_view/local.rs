//! Settings › Models, "On this computer": the user's own model server, found by its address and saved
//! by picking one of its models.

use kumochi_protocol::message::{ErrorKey, LocalModelId, LocalServer, UserError};
use kumochi_shell_core::settings::{LocalPress, LocalRow, LocalSection, LocalStatus};
use kumochi_shell_core::strings::Text;
use nsh_base::{radio_group, theme};
use nsh_core::element::{
    Accessible, ElementTarget, Interactive, IntoElement, ParentElement, Signal, Styled, computed,
    dynamic, effect, font_scale, px, view, when,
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
        .child(when(
            move || saved().is_some(),
            move || {
                view()
                    .gap(px(4.0))
                    .child(caption(catalog().get(Text::LocalUse)))
                    .child(pictures(screen, screenshots.clone()))
            },
        ))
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

/// The server's models. Only another list draws them again, so a pick keeps its focus.
fn models(
    screen: Signal<Screen>,
    press: impl Fn(LocalPress) + Clone + 'static,
) -> impl IntoElement {
    let rows = shown(screen, |local| {
        let rows = local.rows.iter().cloned();
        rows.map(|row| LocalRow {
            chosen: false,
            ..row
        })
        .collect::<Vec<_>>()
    });
    let chosen = shown(screen, |local| -> Option<LocalModelId> {
        let chosen = local.rows.iter().find(|row| row.chosen);
        chosen.map(|row| row.model.clone())
    });
    let offline = move || screen.with(|screen| screen.appearance_generation.is_none());
    dynamic(move || {
        let rows = rows.get().unwrap_or_default();
        if rows.is_empty() {
            return view().into_element();
        }
        let strings = catalog();
        radio_group()
            .accessibility_label(strings.get(Text::LocalTitle))
            .children(rows.into_iter().map(|row| {
                let notes = [
                    row.remote.then_some(Text::LocalRemote),
                    row.text_only.then_some(Text::LocalTextOnly),
                ];
                let picked = row.model.clone();
                let press = press.clone();
                radio::row(
                    row.name.as_str().to_owned(),
                    notes.into_iter().flatten().map(|text| strings.get(text)),
                    move || {
                        chosen.with(|chosen| {
                            chosen.as_ref().and_then(Option::as_ref) == Some(&picked)
                        })
                    },
                    move || row.remote || offline(),
                    move || press(LocalPress::Pick(row.address, row.model.clone())),
                )
            }))
            .into_element()
    })
}

fn pictures(
    screen: Signal<Screen>,
    press: impl Fn(LocalPress) + Clone + 'static,
) -> impl IntoElement {
    let label = catalog().get(Text::LocalPictures);
    let saved = shown(screen, |local| local.saved.clone());
    let allowed = shown(screen, |local| local.pictures);
    let allowed = move || allowed.get().flatten();
    let offline = move || screen.with(|screen| screen.appearance_generation.is_none());
    let help = caption(move || {
        catalog().get(if allowed().is_some() {
            Text::LocalPicturesHelp
        } else {
            Text::LocalPicturesTextOnly
        })
    });
    row(label.clone(), help, move |notes| {
        switch(
            label,
            move || allowed() == Some(true),
            move || allowed().is_none() || offline(),
            move |pictures| {
                if let Some(saved) = saved.get_untracked().flatten() {
                    press(LocalPress::Pictures(LocalServer { pictures, ..saved }));
                }
            },
        )
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
}
