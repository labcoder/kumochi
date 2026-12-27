//! Settings › Models, "On this computer": the user's own model server, found by its address and saved
//! by picking one of its models.

use kumochi_protocol::local_tier::LocalTier;
use kumochi_protocol::message::{ErrorKey, LocalServer, UserError};
use kumochi_shell_core::settings::{LocalPress, LocalRow, LocalSection, LocalStatus};
use kumochi_shell_core::strings::Text;
use nsh_base::{radio_group, theme};
use nsh_core::SubmitBehavior;
use nsh_core::element::{
    Accessible, ElementTarget, Interactive, IntoElement, Memo, ParentElement, ReadSignal, Signal,
    Styled, computed, dynamic, each, effect, font_scale, px, view, when,
};
use nsh_core::geometry::relative;

use super::super::erase::Screen;
use super::line;
use crate::ui::button::{Kind, action};
use crate::ui::control::{RING_REACH, focus_ring};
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
) -> Memo<Option<T>> {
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
    let offered = shown(screen, |local| local.pictures);
    let note = shown(screen, |local| local.picture_note);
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
            let offered = offered.get() == Some(true);
            asked.get().flatten().map(|server| {
                view()
                    .gap(px(4.0))
                    .child(caption(catalog().get(Text::LocalSwitching)))
                    .child(caption(catalog().with_app(Text::LocalUse)))
                    .children((!offered).then(|| {
                        line(move || note.get().flatten().map(|text| catalog().get(text)))
                    }))
                    .children(offered.then(|| pictures(screen, server, screenshots.clone())))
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
                    .submit_behavior(SubmitBehavior::Submit)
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
                move || offline() || typed().trim().is_empty(),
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

/// One line of the list of models.
#[derive(Clone, PartialEq)]
enum Entry {
    Title(Text),
    Words(Text),
    Model(Model),
}

/// One model's radio; with no row on the server there's nothing to pick.
#[derive(Clone, PartialEq)]
struct Model {
    label: String,
    notes: Vec<String>,
    row: Option<LocalRow>,
    key: Key,
}

/// Which line one is, whatever it says: a model keeps its radio, and so the focus, while its notes
/// change and as it moves between what Kumochi suggests and the server's other models.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Words(Text),
    /// A suggested model the server doesn't list.
    Unlisted(LocalTier),
    /// A server's address and its model.
    Listed(String, String),
}

impl Entry {
    fn key(&self) -> Key {
        match self {
            Self::Title(text) | Self::Words(text) => Key::Words(*text),
            Self::Model(model) => model.key.clone(),
        }
    }
}

impl Key {
    fn listed(row: &LocalRow) -> Self {
        Self::Listed(row.address.to_string(), row.model.as_str().to_owned())
    }
}

/// What Kumochi suggests for this computer, then the server's other models.
fn entries(local: &LocalSection) -> Vec<Entry> {
    let said = |text| catalog().with_app(text);
    let suggested = local.suggested.iter().map(|it| {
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
        Entry::Model(Model {
            label: catalog().with_model(kind, &name),
            notes: it.notes().map(said).collect(),
            row: it.row.clone(),
            key: (it.row.as_ref()).map_or(Key::Unlisted(it.tier), Key::listed),
        })
    });
    let others = local.rows.iter().map(|row| {
        Entry::Model(Model {
            label: row.name.as_str().to_owned(),
            notes: row.notes.iter().copied().map(said).collect(),
            row: Some(row.clone()),
            key: Key::listed(row),
        })
    });
    let suggests = !local.suggested.is_empty();
    let fits = if local.memory_unknown() {
        Entry::Words(Text::LocalMemoryUnknown)
    } else {
        Entry::Title(Text::LocalFits)
    };
    let also = suggests && !local.rows.is_empty();
    (suggests.then_some(fits).into_iter())
        .chain(suggested)
        .chain(suggests.then_some(Entry::Words(Text::LocalUntested)))
        .chain(also.then_some(Entry::Title(Text::LocalAlso)))
        .chain(others)
        .collect()
}

fn models(
    screen: Signal<Screen>,
    press: impl Fn(LocalPress) + Clone + 'static,
) -> impl IntoElement {
    let entries = shown(screen, entries);
    let offline = move || screen.with(|screen| screen.appearance_generation.is_none());
    when(
        move || entries.with(|all| all.as_ref().is_some_and(|all| !all.is_empty())),
        move || {
            let press = press.clone();
            radio_group()
                .accessibility_label(catalog().get(Text::LocalTitle))
                .child(each(
                    move || entries.get().unwrap_or_default(),
                    Entry::key,
                    move |entry, place| match entry.get_untracked() {
                        Entry::Title(text) => {
                            let gap = if text == Text::LocalAlso { 8.0 } else { 0.0 };
                            let title = catalog().get(text);
                            view()
                                .pt(px(gap))
                                .pb(px(RING_REACH))
                                .child(heading(title, Size::TextCaption, Size::LeadingCaption))
                                .into_element()
                        }
                        Entry::Words(text) => {
                            let gap = if text == Text::LocalMemoryUnknown {
                                RING_REACH
                            } else {
                                0.0
                            };
                            caption(catalog().with_app(text)).mb(px(gap)).into_element()
                        }
                        Entry::Model(first) => {
                            let now = computed(move || match entry.get() {
                                Entry::Model(model) => model,
                                _ => first.clone(),
                            });
                            model(place, now, offline, press.clone()).into_element()
                        }
                    },
                ))
        },
    )
}

fn model(
    place: ReadSignal<usize>,
    model: Memo<Model>,
    offline: impl Fn() -> bool + Clone + 'static,
    press: impl Fn(LocalPress) + 'static,
) -> impl IntoElement {
    let row = move |says: fn(&LocalRow) -> bool| model.with(|it| it.row.as_ref().map(says));
    radio::row(
        move || place.get(),
        move || model.with(|it| it.label.clone()),
        move || model.with(|it| it.notes.clone()),
        move || row(|row| row.chosen) == Some(true),
        move || row(|row| row.blocked) != Some(false) || offline(),
        move || {
            if let Some(row) = model.get_untracked().row {
                press(LocalPress::Pick(row.address, row.model));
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
    let offline = move || screen.with(|screen| screen.appearance_generation.is_none());
    let checking = shown(screen, |local| {
        local.status == Some(LocalStatus::Text(Text::LocalChecking))
    });
    let note = shown(screen, |local| local.picture_note);
    let help =
        caption(move || catalog().get(note.get().flatten().unwrap_or(Text::LocalPicturesHelp)));
    row(label.clone(), help, move |notes| {
        switch(
            label,
            given,
            // A yes given before the model was known to read text alone can still be taken back.
            move || note.get().flatten().is_some() && !given() || offline(),
            move |pictures| {
                if pictures && checking.get_untracked() == Some(true) {
                    return;
                }
                press(LocalPress::Pictures(LocalServer {
                    pictures,
                    ..server.clone()
                }));
            },
        )
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
}
