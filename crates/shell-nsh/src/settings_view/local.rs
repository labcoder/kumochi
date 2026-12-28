//! Settings › Models, "On this computer": the user's own model server, found by its address and saved
//! by picking one of its models.

use kumochi_protocol::local_tier::LocalTier;
use kumochi_protocol::message::{
    ErrorKey, LocalServer, OllamaCatalog, OllamaModel, PullState, UserError,
};
use kumochi_shell_core::settings::{Download, LocalPress, LocalRow, LocalSection, LocalStatus};
use kumochi_shell_core::strings::Text;
use nsh_base::{radio_group, theme};
use nsh_core::element::{
    Accessible, ElementRef, ElementTarget, Interactive, IntoElement, Memo, ParentElement,
    ReadSignal, Signal, Styled, computed, dynamic, each, effect, element_ref, font_scale, px,
    signal, view, when,
};
use nsh_core::geometry::relative;
use nsh_core::{LiveRegion, SubmitBehavior};

use super::super::erase::Screen;
use super::line;
use crate::ui::button::{Kind, action, action_button};
use crate::ui::control::{RING_REACH, focus_ring};
use crate::ui::radio;
use crate::ui::setting::{Notes, action_strip, field_height, row, saving_notes, wrapping_row};
use crate::ui::switch::switch;
use crate::ui::text::{caption, heading};
use crate::ui::theme::{Size, text_input};
use crate::words::catalog;

/// What finding a server can say, and what a saved one can. Its row keeps room for each, so none moves
/// what's under it.
const FINDING: [Text; 8] = [
    Text::OllamaLooking,
    Text::OllamaInstall,
    Text::OllamaLost,
    Text::OllamaUnknown,
    Text::LocalFinding,
    Text::LocalPick,
    Text::LocalNoModels,
    Text::LocalAddressWrong,
];
const SAVED: [Text; 5] = [
    Text::OllamaLost,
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
        if visible() {
            show(if saved().is_some() {
                LocalPress::Shown
            } else {
                LocalPress::Discover
            });
        }
    });
    let more = shown(screen, |local| local.more);
    let offered = shown(screen, |local| local.pictures);
    let note = shown(screen, |local| local.picture_note);
    let install = shown(screen, |local| {
        matches!(local.status, Some(LocalStatus::Text(Text::OllamaInstall)))
            || local.ollama == Some(OllamaCatalog::Old)
    });
    let failed = signal(false);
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
        .child(when(
            move || install.get() == Some(true),
            move || {
                action_strip().child(super::web(
                    Text::OllamaGet,
                    "https://ollama.com/download",
                    failed,
                ))
            },
        ))
        .child(models(screen, press, failed))
        .child(line(move || {
            failed.get().then(|| catalog().get(Text::AboutOpenFailed))
        }))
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

fn unavailable(screen: Signal<Screen>) -> bool {
    screen.with(|s| {
        s.appearance_generation.is_none()
            || s.local.as_deref().is_none_or(LocalSection::downloading)
    })
}

fn connect(
    screen: Signal<Screen>,
    press: impl Fn(LocalPress) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let label = strings.get(Text::LocalAddress);
    let typed = shown(screen, |local| local.typed.clone());
    let typed = move || typed.get().unwrap_or_default();
    let offline = move || unavailable(screen);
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
    let offline = move || unavailable(screen);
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
    Download(LocalTier),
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
        let download = local.missing(it.tier);
        let finished = local.download.is_some_and(|d| d.finished_on(it));
        let mut notes: Vec<_> = it
            .notes()
            .filter(|&text| text != Text::LocalNotListed || local.ollama.is_none())
            .map(said)
            .collect();
        if it.row.is_none()
            && let Some(OllamaCatalog::Ready(_)) = local.ollama
        {
            notes.push(said(match download {
                Some(OllamaModel::Light) => Text::OllamaLight,
                Some(OllamaModel::Balanced) => Text::OllamaBalanced,
                None => Text::OllamaUnavailable,
            }));
        }
        Entry::Model(Model {
            label: catalog().with_model(kind, &name),
            notes,
            row: it.row.clone(),
            key: if download.is_some() || finished {
                Key::Download(it.tier)
            } else {
                it.row.as_ref().map_or(Key::Unlisted(it.tier), Key::listed)
            },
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
    let note = match local.ollama {
        Some(OllamaCatalog::Old) => Some(Text::OllamaUpdateForDownloads),
        Some(OllamaCatalog::Ready(_))
            if local
                .suggested
                .iter()
                .any(|it| local.missing(it.tier).is_some()) =>
        {
            Some(Text::OllamaStores)
        }
        _ => None,
    };
    note.map(Entry::Words)
        .into_iter()
        .chain(suggests.then_some(fits))
        .chain(suggested)
        .chain(suggests.then_some(Entry::Words(Text::LocalUntested)))
        .chain(also.then_some(Entry::Title(Text::LocalAlso)))
        .chain(others)
        .collect()
}

fn models(
    screen: Signal<Screen>,
    press: impl Fn(LocalPress) + Clone + 'static,
    failed: Signal<bool>,
) -> impl IntoElement {
    let entries = shown(screen, entries);
    let offline = move || unavailable(screen);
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
                            let file = OllamaModel::ALL
                                .into_iter()
                                .find(|m| first.key == Key::Download(m.tier()));
                            let now = computed(move || match entry.get() {
                                Entry::Model(model) => model,
                                _ => first.clone(),
                            });
                            match file {
                                Some(file) => {
                                    transfer_row(screen, place, now, file, failed, press.clone())
                                        .into_element()
                                }
                                None => model(element_ref(), place, now, offline, press.clone())
                                    .into_element(),
                            }
                        }
                    },
                ))
        },
    )
}

fn transfer_row(
    screen: Signal<Screen>,
    place: ReadSignal<usize>,
    row: Memo<Model>,
    file: OllamaModel,
    failed: Signal<bool>,
    press: impl Fn(LocalPress) + Clone + 'static,
) -> impl IntoElement {
    let button = element_ref();
    let radio = element_ref();
    let finished = computed(move || row.with(|m| m.row.is_some()));
    let use_it = shown(screen, move |local| local.use_for_chat == Some(file));
    let buttoned = move || !finished.get() || use_it.get() == Some(true);
    let opening = shown(screen, move |local| local.chat_ready == Some(file));
    crate::ui::focus::keep_focus(button, buttoned, move || {
        if opening.get() == Some(false) {
            radio.focus();
        }
    });
    let pick = press.clone();
    view()
        .child(when(buttoned, move || {
            download(screen, row, file, failed, button, press.clone())
        }))
        .child(when(
            move || !buttoned(),
            move || model(radio, place, row, move || unavailable(screen), pick.clone()),
        ))
        .child(announcement(move || {
            finished.get().then_some(Text::OllamaDownloaded)
        }))
}

fn announcement(read: impl Fn() -> Option<Text> + 'static) -> impl IntoElement {
    let text = computed(read);
    view()
        .accessibility_live_region(|| LiveRegion::Polite)
        .child(caption(move || {
            text.get().map_or_default(|t| catalog().get(t))
        }))
}

fn phase(job: Download) -> Option<Text> {
    Some(match job.state {
        _ if job.cancelling && job.active() => Text::OllamaCancelling,
        PullState::Downloading(0) => Text::OllamaStarting,
        PullState::Downloading(_) => return None,
        PullState::Checking | PullState::Finished => Text::OllamaChecking,
        PullState::Cancelled => Text::OllamaCancelled,
        PullState::Update => Text::OllamaUpdate,
        PullState::DiskFull => Text::OllamaDisk,
        PullState::Offline => Text::OllamaOffline,
        PullState::Stopped => Text::OllamaStopped,
        PullState::Failed => Text::OllamaFailed,
        PullState::Interrupted => Text::OllamaInterrupted,
    })
}

fn download(
    screen: Signal<Screen>,
    row: Memo<Model>,
    file: OllamaModel,
    failed: Signal<bool>,
    button: ElementRef,
    press: impl Fn(LocalPress) + 'static,
) -> impl IntoElement {
    use nsh_core::element::{ComponentBuilder, Element, SharedString};

    let label = row.get_untracked().label;
    let transfer = shown(screen, move |local| {
        local.download.filter(|d| d.model == file)
    });
    let current = move || transfer.get().flatten();
    let active = move || current().is_some_and(Download::active);
    let ready = move || row.with(|m| m.row.is_some());
    let retry = shown(screen, |l| l.saved.is_some() && !l.busy);
    let relisting = move || !ready() && current().is_some_and(|d| d.state == PullState::Finished);
    let held = signal(false);
    button.on_focus_in(move || held.set(true));
    button.on_focus_out(move || held.set(false));
    let percent = move || {
        let PullState::Downloading(done) = current()?.state else {
            return None;
        };
        Some(file.percent(done))
    };
    let status = move || match current() {
        Some(job) => phase(job),
        None => unavailable(screen).then_some(Text::OllamaBusy),
    };
    let bar = label.clone();
    let notes = view()
        .gap(px(4.0))
        .child(caption(move || row.with(|m| m.notes.join(" "))))
        .child(when(
            move || !ready(),
            move || {
                let bar = bar.clone();
                view()
                    .child(announcement(status))
                    .child(line(move || {
                        let job = current()?;
                        if job.cancelling || job.state == PullState::Downloading(0) {
                            return None;
                        }
                        Some(catalog().with_words(Text::OllamaProgress, &percent()?.to_string()))
                    }))
                    .child(when(active, move || {
                        view()
                            .child(super::download_bar(bar.clone(), move || {
                                f32::from(percent().unwrap_or(100))
                            }))
                            .child(caption(catalog().with_app(Text::OllamaKeepOpen)))
                    }))
            },
        ));
    wrapping_row(label.clone(), notes, move |_| {
        let verb = move || {
            catalog().get(if ready() && retry.get() != Some(true) {
                Text::OllamaUse
            } else if active() || relisting() {
                Text::OllamaCancel
            } else if current().is_some() {
                Text::Retry
            } else {
                Text::OllamaDownload
            })
        };
        let waiting = move || {
            if active() {
                current().is_some_and(|d| d.cancelling)
            } else {
                unavailable(screen) || screen.with(|s| s.local.as_ref().is_none_or(|l| l.busy))
            }
        };
        let button = action_button(verb, Kind::Secondary, move || waiting() && !held.get())
            .element_ref(&button)
            .accessibility_label(move || Some(catalog().row_action(&label, &verb()).into()))
            .accessibility_description(move || SharedString::from(row.with(|m| m.notes.join(" "))))
            .on_press(move || {
                if waiting() {
                    return;
                }
                press(if ready() {
                    LocalPress::UseForChat(file)
                } else if let Some(job) = current().filter(|job| job.active()) {
                    LocalPress::Cancel(job.job)
                } else {
                    LocalPress::Download(file)
                });
            });
        action_strip().child(button).child(when(
            move || file == OllamaModel::Light && !ready(),
            move || {
                super::web(
                    Text::OllamaLicense,
                    "https://ollama.com/library/lfm3-vl:2b-q4_K_M/blobs/30adf9d64781",
                    failed,
                )
            },
        ))
    })
}

fn model(
    radio: ElementRef,
    place: ReadSignal<usize>,
    model: Memo<Model>,
    offline: impl Fn() -> bool + Clone + 'static,
    press: impl Fn(LocalPress) + 'static,
) -> impl IntoElement {
    let row = move |says: fn(&LocalRow) -> bool| model.with(|it| it.row.as_ref().map(says));
    radio::row(
        radio,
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
