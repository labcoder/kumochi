//! Settings → General: names, language, position, taskbar, frame rates and Quit, as Paper lays
//! them out.

use std::fmt;
use std::rc::Rc;

use kumochi_protocol::constants::DEFAULT_ASSISTANT_NAME;
use kumochi_protocol::message::{DockPosition, HelpError, MAX_HELP_CHARS, MaxFrameRate, UserError};
use kumochi_shell_core::presence::frame_rate;
use kumochi_shell_core::settings::{DockPositionPicker, Field, Settings as Prefs, TaskbarChoice};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::theme;
use nsh_core::LiveRegion;
use nsh_core::element::{
    Accessible, Composition, ElementTarget, Interactive, IntoElement, KeyOptions, Memo,
    ParentElement, Signal, Styled, cleanup, computed, dynamic, effect, input_modality, on_key_with,
    px, signal, stored, use_context, view, when,
};
use nsh_core::keymap::When;
use nsh_core::platform::InputModality;

use super::super::erase::Screen;
use super::PreferencePress;
use super::voice::{Preference, feedback};
use crate::platform::shell::tray::{QuitAction, Ticket};
use crate::platform::{Login as _, LoginState, LoginWords, Os};
use crate::ui::button::{Kind, action, action_with_focus};
use crate::ui::control::focus_ring;
use crate::ui::dropdown::dropdown;
use crate::ui::kumo::view::refresh;
use crate::ui::setting::{Placement, field_height, row, row_with_placement, saving_notes, title};
use crate::ui::switch::switch;
use crate::ui::text::caption;
use crate::ui::theme::{LiveAppearance, text_input};
use crate::words::catalog;

/// What General shows, read from the shared settings each time the screen is made.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct GeneralDisplay {
    pub(crate) assistant: NameDisplay,
    pub(crate) user: NameDisplay,
    /// The saved assistant name, for the help box's label, which is never hard-coded.
    pub(crate) assistant_saved: String,
    pub(crate) help: NameDisplay,
    pub(crate) position: Option<usize>,
    pub(crate) nearest_position: Option<Text>,
    pub(crate) position_save: Preference<()>,
    /// The dock didn't go where it was asked.
    pub(crate) position_failed: bool,
    pub(crate) frame_rate: FrameRateDisplay,
    pub(crate) quit_warning: Preference<bool>,
    pub(crate) quit_action: QuitAction,
    pub(crate) login: LoginDisplay,
    pub(crate) taskbar: Option<TaskbarDisplay>,
    /// Why the brain refused Kumo's frame rate.
    pub(crate) rate_error: Option<UserError>,
}

/// The Max frame rate row: the drawings' cap, not Kumo's rate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FrameRateDisplay {
    /// The newest choice, queued or saved, as a place in the list; none until it's read.
    pub(crate) choice: Option<usize>,
    /// The saved cap, which drawings keep to now.
    pub(crate) cap: MaxFrameRate,
    pub(crate) saving: bool,
    pub(crate) error: Option<UserError>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct TaskbarDisplay {
    pub(crate) choice: Option<TaskbarChoice>,
    pub(crate) saving: bool,
    pub(crate) notice: Option<Text>,
    pub(crate) save_notice: Option<TaskbarSaveNotice>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum TaskbarSaveNotice {
    Unsent(Text),
    Refused(UserError),
}

impl TaskbarDisplay {
    pub(crate) fn message(&self, strings: &Strings) -> Option<String> {
        let notice = self.notice.map(|text| strings.get(text));
        let save = self.save_notice.as_ref().map(|save| match save {
            TaskbarSaveNotice::Unsent(text) => strings.get(*text),
            TaskbarSaveNotice::Refused(error) => strings.error(error),
        });
        if self.saving && save.is_none() {
            return Some(strings.get(Text::SettingsSaving));
        }
        match (notice, save) {
            (Some(mut notice), Some(save)) => {
                notice.push('\n');
                notice.push_str(&save);
                Some(notice)
            }
            (notice, save) => notice.or(save),
        }
    }
}

/// The sign-in row: the system's entry as last read, the one read or change in flight, whether
/// the system refused the last change, and whether the last read failed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LoginDisplay {
    /// Whether this system keeps the entry, so the row shows.
    pub(crate) offered: bool,
    pub(crate) state: Option<LoginState>,
    pub(crate) busy: Option<LoginBusy>,
    pub(crate) refused: bool,
    pub(crate) unread: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoginBusy {
    Reading,
    Changing,
}

impl LoginDisplay {
    /// What the switch shows, with why in the system's `words`: unreadable, or turned off in the
    /// system's own startup settings, leaves it inert.
    fn preference(self, words: LoginWords) -> Preference<bool> {
        Preference {
            choice: self.state.map(|state| state == LoginState::On),
            read_only: self.state != Some(LoginState::On) && self.state != Some(LoginState::Off),
            pending: self.busy == Some(LoginBusy::Changing),
            send_error: if self.state == Some(LoginState::OffInStartupApps) {
                Some(words.held)
            } else if self.refused {
                Some(words.refused)
            } else if self.unread {
                Some(words.unread)
            } else {
                None
            },
            error: None,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct NameDisplay {
    pub(crate) value: String,
    /// The save in flight: the field takes no typing until it's answered.
    pub(crate) saving: bool,
    /// Saving…, or why the name wasn't saved.
    pub(crate) status: Option<String>,
    /// Saved or Unsaved, once the settings are read.
    pub(crate) state: Option<Text>,
    /// How many edits of the field were saved.
    pub(crate) saves: u32,
}

impl GeneralDisplay {
    pub(crate) fn new(prefs: &Prefs, words: &Strings, quit_action: QuitAction) -> Self {
        let state = |editing| {
            prefs.view().map(|_| {
                if editing {
                    Text::SettingsFieldUnsaved
                } else {
                    Text::SettingsFieldSaved
                }
            })
        };
        let name = |field| {
            let (saving, error) = prefs.field_status(field, words);
            NameDisplay {
                value: prefs.value(field).to_owned(),
                saving: saving.is_some(),
                status: saving.or(error),
                state: state(prefs.editing(field)),
                saves: prefs.field(field).saves,
            }
        };
        let (position, nearest_position) = match prefs.dock_position_picker() {
            Some(DockPositionPicker::Named(index)) => (Some(index), None),
            Some(DockPositionPicker::Custom { nearest }) => (None, Some(nearest)),
            None => (None, None),
        };
        let (help_saving, help_error) = prefs.help_status(words);
        Self {
            assistant: name(Field::Assistant),
            user: name(Field::User),
            assistant_saved: prefs.view().map_or_else(
                || DEFAULT_ASSISTANT_NAME.to_owned(),
                |view| view.assistant_name.as_str().to_owned(),
            ),
            help: NameDisplay {
                value: prefs.help_value().to_owned(),
                saving: help_saving.is_some(),
                status: help_saving.or(help_error),
                state: state(prefs.help_editing()),
                saves: prefs.help_saves(),
            },
            position,
            nearest_position,
            position_save: Preference {
                pending: prefs.dock_position_saving(),
                error: prefs
                    .dock_position_notice()
                    .and_then(|_| prefs.notice().cloned()),
                ..Preference::default()
            },
            position_failed: false,
            frame_rate: FrameRateDisplay {
                choice: prefs
                    .max_frame_rate_choice()
                    .map(|_| prefs.frame_rate_index()),
                cap: prefs.view().map_or_default(|view| view.max_frame_rate),
                saving: prefs.frame_rate_saving(),
                error: prefs.frame_rate_error().cloned(),
            },
            quit_action,
            login: LoginDisplay::default(),
            quit_warning: Preference {
                choice: prefs.view().map(|view| view.warn_on_working_quit),
                pending: prefs.quit_warning_pending(),
                error: prefs.quit_warning_error().cloned(),
                ..Preference::default()
            },
            taskbar: None,
            rate_error: prefs.kumo_rate_error().cloned(),
        }
    }

    fn name(&self, field: Field) -> &NameDisplay {
        match field {
            Field::Assistant => &self.assistant,
            Field::User => &self.user,
        }
    }
}

/// Lengths only: the names are the user's.
impl fmt::Debug for GeneralDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneralDisplay")
            .field("assistant_len", &self.assistant.value.len())
            .field("user_len", &self.user.value.len())
            .field("help_len", &self.help.value.len())
            .field("position", &self.position)
            .field("nearest_position", &self.nearest_position)
            .field("position_save", &self.position_save)
            .finish_non_exhaustive()
    }
}

/// A text General keeps as a draft until it's saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextField {
    Name(Field),
    Help,
}

/// The host's Esc for the field of General in use, provided where the host mounts its bodies.
#[derive(Clone)]
pub(crate) struct FieldEscape(pub(crate) Rc<dyn Fn(TextField)>);

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum GeneralPress {
    Name(Field, NameInput),
    Help(HelpInput),
    Position(DockPosition),
    FrameRate(MaxFrameRate),
    Taskbar(TaskbarChoice),
    Quit,
    CancelQuit(Ticket),
    WarnOnWorkingQuit(bool),
    OpenAtLogin(bool),
    /// General shows: read the system's sign-in entry again, since Startup apps can change it.
    ReadLogin,
    /// About's switch: check once a day for a newer version and download it, or do neither.
    AutoUpdate(bool),
    /// About's Check for updates.
    CheckForUpdates,
    /// About's Restart to update.
    RestartToUpdate,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum HelpInput {
    /// The box's whole new text.
    Change(String),
    /// Enter or leaving the box.
    Save,
}

/// Kinds and lengths only: the instructions are the user's.
impl fmt::Debug for HelpInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Change(text) => write!(f, "Change(len {})", text.len()),
            Self::Save => f.write_str("Save"),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum NameInput {
    /// The field's whole new text.
    Change(String),
    /// Enter or leaving the field. Esc's cancel is the shell's, in Esc's shared order.
    Save,
}

/// Kinds and lengths only: a name is the user's.
impl fmt::Debug for GeneralPress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(field, NameInput::Change(text)) => {
                write!(f, "Name({field:?}, Change(len {}))", text.len())
            }
            Self::Name(field, NameInput::Save) => write!(f, "Name({field:?}, Save)"),
            Self::Help(input) => write!(f, "Help({input:?})"),
            Self::Position(position) => write!(f, "Position({position:?})"),
            Self::FrameRate(rate) => write!(f, "FrameRate({rate:?})"),
            Self::Taskbar(choice) => write!(f, "Taskbar({choice:?})"),
            Self::Quit => f.write_str("Quit"),
            Self::CancelQuit(_) => f.write_str("CancelQuit"),
            Self::WarnOnWorkingQuit(on) => write!(f, "WarnOnWorkingQuit({on})"),
            Self::OpenAtLogin(on) => write!(f, "OpenAtLogin({on})"),
            Self::ReadLogin => f.write_str("ReadLogin"),
            Self::AutoUpdate(on) => write!(f, "AutoUpdate({on})"),
            Self::CheckForUpdates => f.write_str("CheckForUpdates"),
            Self::RestartToUpdate => f.write_str("RestartToUpdate"),
        }
    }
}

/// General's rows, sending presses for the settings view `generation` they were made on.
pub(super) fn content(
    screen: Signal<Screen>,
    visible: impl Fn() -> bool + Copy + 'static,
    appearance: LiveAppearance,
    generation: Option<u64>,
    preference: impl Fn(u64, PreferencePress) + Clone + 'static,
    (editing, focus_general): (Signal<Option<TextField>>, impl Fn() + Clone + 'static),
) -> impl IntoElement {
    // A field that goes with this page may not be heard to blur.
    cleanup(move || editing.set(None));
    let composing = signal(false);
    let fields = (editing, composing);
    let strings = catalog();
    let save = {
        let preference = preference.clone();
        move |change| {
            if let Some(generation) = generation {
                preference(generation, PreferencePress::Appearance(change));
            }
        }
    };
    let press = move |press| {
        if let Some(generation) = generation {
            preference(generation, PreferencePress::General(press));
        }
    };
    let quit = strings.with_app(Text::QuitApp);
    let cancel = strings.get(Text::SettingsCancelQuit);
    let offered = computed(move || screen.with(|s| s.general.quit_action));
    let taskbar_press = press.clone();
    let rate_press = press.clone();
    view()
        .child(title(strings.get(Text::General)))
        .child(caption(strings.get(Text::SettingsSaveHelp)))
        .child(name(
            screen,
            visible,
            Field::Assistant,
            fields,
            press.clone(),
        ))
        .child(name(screen, visible, Field::User, fields, press.clone()))
        .child(help(screen, visible, fields, press.clone()))
        .child(when(
            move || visible() && editing.get().is_some() && !composing.get(),
            move || field_escape(editing),
        ))
        .child(language())
        .child(position(screen, press.clone()))
        .child(when(
            move || screen.with(|s| s.general.taskbar.is_some()),
            move || taskbar(screen, taskbar_press.clone()),
        ))
        .child(super::frame_rate(screen, appearance, save))
        .child(max_frame_rate(screen, rate_press))
        .child(when(move || screen.with(|s| s.general.login.offered), {
            let press = press.clone();
            move || open_at_login(screen, press.clone())
        }))
        .child(quit_warning(screen, press.clone()))
        .child(view().pt(px(16.0)).items_end().child(dynamic(move || {
            let shown = offered.get();
            let (label, intent) = match shown {
                QuitAction::Quit => (quit.clone(), GeneralPress::Quit),
                QuitAction::Cancel(ticket) => (cancel.clone(), GeneralPress::CancelQuit(ticket)),
                QuitAction::Pending => {
                    return action(quit.clone(), Kind::Secondary, || true, || {});
                }
            };
            let Some(generation) = generation else {
                return action(label, Kind::Secondary, || true, || {});
            };
            let press = press.clone();
            let focus_general = focus_general.clone();
            action_with_focus(label, Kind::Secondary, move |focused| {
                if focused
                    && input_modality() == Some(InputModality::Keyboard)
                    && screen.with(|s| {
                        s.appearance_generation == Some(generation)
                            && s.general.quit_action == shown
                    })
                {
                    focus_general();
                }
                press(intent.clone());
            })
        })))
}

/// Esc in the field in use, which goes to the host. The engine gives a focused field's keys to that
/// field alone and takes the focus from it at Esc, which would save the text; a window's bound key
/// comes first and leaves the focus. An input method's composition keeps its own Esc.
// shortcut: the window learns of the binding a turn of the UI after a field takes the focus or a
// composition ends, and an Esc within that turn still saves the text. The engine would have to tell
// the two apart as it dispatches the key.
fn field_escape(editing: Signal<Option<TextField>>) -> impl IntoElement {
    if let Some(FieldEscape(escape)) = use_context() {
        let options = KeyOptions {
            when: When::Always,
            ..KeyOptions::default()
        };
        on_key_with("escape", options, move |_| {
            if let Some(field) = editing.get_untracked() {
                escape(field);
            }
        });
    }
    view().absolute()
}

fn name(
    screen: Signal<Screen>,
    visible: impl Fn() -> bool + 'static,
    field: Field,
    (editing, composing): (Signal<Option<TextField>>, Signal<bool>),
    press: impl Fn(GeneralPress) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let label = strings.get(match field {
        Field::Assistant => Text::SettingsKumoName,
        Field::User => Text::UserName,
    });
    let shown = computed(move || screen.with(|s| s.general.name(field).clone()));
    let offline = move || screen.with(|s| s.appearance_generation.is_none());
    let notes = view()
        .children((field == Field::User).then(|| caption(strings.get(Text::SettingsUserNameHint))))
        .child(saved_line(shown, visible));
    let kept = [strings.get(Text::RenameNameTooLong)];
    let notes = saving_notes(notes, move || shown.get().status, kept);
    let change = press.clone();
    let submit = press.clone();
    row(label.clone(), notes, move |notes| {
        text_input()
            .label(label)
            .readonly(move || offline() || shown.get().saving)
            .value(move || shown.get().value)
            .on_change(move |value: &str| {
                change(GeneralPress::Name(
                    field,
                    NameInput::Change(value.to_owned()),
                ));
            })
            .on_submit(move |_: &str| submit(GeneralPress::Name(field, NameInput::Save)))
            .on_composition_change(move |event: &Composition| composing.set(event.composing))
            .on_focus(move || editing.set(Some(TextField::Name(field))))
            .on_blur(move || {
                editing.set(None);
                composing.set(false);
                press(GeneralPress::Name(field, NameInput::Save));
            })
            .accessibility_described_by(move || Some(notes))
            .w(px(150.0))
            .h(field_height)
            .px(px(12.0))
            .rounded_md()
            .border_1()
            .border_color(|| theme().input)
            .focus_visible(focus_ring)
    })
}

/// Saved or Unsaved under a field. Once an edit made here is saved, a check and the text's own
/// colour say so until the next edit, or until the section is no longer `visible`.
fn saved_line(field: Memo<NameDisplay>, visible: impl Fn() -> bool + 'static) -> impl IntoElement {
    let confirmed = signal(false);
    let counted = stored(None::<u32>);
    effect(move || {
        let field = field.get();
        let visible = visible();
        let before = counted.replace(field.state.map(|_| field.saves));
        if !visible || field.state != Some(Text::SettingsFieldSaved) {
            confirmed.set(false);
        } else if before.is_some_and(|before| before != field.saves) {
            confirmed.set(true);
        }
    });
    dynamic(move || {
        let ink = move || {
            if confirmed.get() {
                theme().foreground
            } else {
                theme().muted_foreground
            }
        };
        let words = field
            .with(|field| field.state)
            .map(|text| catalog().get(text));
        view()
            .flex_row()
            .gap(px(4.0))
            .children(confirmed.get().then(|| {
                caption("✓")
                    .text_color(ink)
                    .accessibility_elements_hidden(true)
            }))
            .children(words.map(|words| caption(words).text_color(ink)))
    })
}

/// The one free-text help box, saved like a name but several lines long and bounded.
fn help(
    screen: Signal<Screen>,
    visible: impl Fn() -> bool + 'static,
    (editing, composing): (Signal<Option<TextField>>, Signal<bool>),
    press: impl Fn(GeneralPress) + Clone + 'static,
) -> impl IntoElement {
    let label = move || {
        let assistant = screen.with(|s| s.general.assistant_saved.clone());
        catalog().with_names(Text::SettingsHelpInstructions, &assistant)
    };
    let hint = move || {
        let assistant = screen.with(|s| s.general.assistant_saved.clone());
        catalog().with_names(Text::SettingsHelpInstructionsHint, &assistant)
    };
    let shown = computed(move || screen.with(|s| s.general.help.clone()));
    let offline = move || screen.with(|s| s.appearance_generation.is_none());
    let notes = view()
        .child(caption(hint))
        .child(caption(move || {
            let text = &shown.get().value;
            catalog().help_count(text.chars().count(), MAX_HELP_CHARS)
        }))
        .child(saved_line(shown, visible));
    let kept = [HelpError::Empty, HelpError::TooLong, HelpError::Control];
    let kept = kept.map(|error| catalog().help_error(error));
    let notes = saving_notes(notes, move || shown.get().status, kept);
    let change = press.clone();
    let submit = press;
    row_with_placement(label, notes, Placement::Filling, move |notes| {
        text_input()
            .label(label)
            .multiline(true)
            .max_length(u32::try_from(MAX_HELP_CHARS).expect("the bound fits u32"))
            .readonly(move || offline() || shown.get().saving)
            .value(move || shown.get().value)
            .on_change(move |text: &str| {
                change(GeneralPress::Help(HelpInput::Change(text.to_owned())));
            })
            .on_composition_change(move |event: &Composition| composing.set(event.composing))
            .on_focus(move || editing.set(Some(TextField::Help)))
            .on_blur(move || {
                editing.set(None);
                composing.set(false);
                submit(GeneralPress::Help(HelpInput::Save));
            })
            .accessibility_described_by(move || Some(notes))
            .flex_1()
            .h(px(88.0))
            .p(px(8.0))
            .rounded_md()
            .border_1()
            .border_color(|| theme().input)
            .focus_visible(focus_ring)
    })
}

/// English is the only language yet, so the list holds it alone and choosing saves nothing.
fn language() -> impl IntoElement {
    let strings = catalog();
    let label = strings.get(Text::OnboardingLanguage);
    row(label.clone(), view(), move |_| {
        dropdown(
            label,
            vec![strings.get(Text::OnboardingEnglish)],
            None,
            || Some(0),
            || false,
            |_| {},
        )
    })
}

fn position(screen: Signal<Screen>, press: impl Fn(GeneralPress) + 'static) -> impl IntoElement {
    let strings = catalog();
    let label = strings.get(Text::SettingsBarPosition);
    let custom = strings.get(Text::SettingsBarPositionCustom);
    let options: Vec<_> = Prefs::dock_position_options().collect();
    let titles = options.iter().map(|(_, text)| strings.get(*text)).collect();
    let help = strings.get(Text::SettingsBarPositionHelp);
    let hints = options
        .iter()
        .map(|(_, text)| strings.nearest_dock_preset(*text));
    let longest = hints.max_by_key(String::len).unwrap_or_default();
    let unmoved = strings.get(Text::SettingsPositionUnavailable);
    let kept = [help.clone(), longest, unmoved.clone()];
    let nearest = computed(move || screen.with(|s| s.general.nearest_position));
    let notes = caption(move || {
        let hint = nearest.get().map(|near| strings.nearest_dock_preset(near));
        hint.unwrap_or_else(|| help.clone())
    });
    let status = move || {
        screen.with(|s| {
            let general = &s.general;
            feedback(&general.position_save)
                .or_else(|| general.position_failed.then(|| unmoved.clone()))
        })
    };
    let notes = saving_notes(notes, status, kept);
    row(label.clone(), notes, move |notes| {
        dropdown(
            label,
            titles,
            computed(move || {
                let read =
                    |g: &GeneralDisplay| g.position.is_some() || g.nearest_position.is_some();
                screen.with(|s| read(&s.general)).then(|| custom.clone())
            }),
            move || screen.with(|s| s.general.position),
            move || screen.with(|s| s.appearance_generation.is_none()),
            move |place| {
                if let Some((position, _)) = options.get(place) {
                    press(GeneralPress::Position(*position));
                }
            },
        )
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
}

/// The cap on how fast drawings animate, and the rate it comes to on this window's display.
fn max_frame_rate(
    screen: Signal<Screen>,
    press: impl Fn(GeneralPress) + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let label = strings.get(Text::MaxFrameRate);
    let titles = Prefs::frame_rate_options()
        .map(|rate| match rate.fps() {
            Some(fps) => fps.to_string(),
            None => strings.get(Text::FrameRateAutomatic),
        })
        .collect();
    let help = move || {
        let assistant = screen.with(|s| s.general.assistant_saved.clone());
        catalog().with_names(Text::MaxFrameRateHelp, &assistant)
    };
    let drawn = computed(move || {
        let cap = screen.with(|s| s.general.frame_rate.cap);
        catalog().frame_rate(frame_rate::effective(cap, refresh()))
    });
    let notes = view()
        .child(caption(help))
        .child(caption(move || drawn.get()));
    let status = move || {
        screen.with(|s| {
            let rate = &s.general.frame_rate;
            if rate.saving {
                return Some(catalog().get(Text::SettingsSaving));
            }
            rate.error.as_ref().map(|error| catalog().error(error))
        })
    };
    let notes = saving_notes(notes, status, []);
    row(label.clone(), notes, move |notes| {
        dropdown(
            label,
            titles,
            None,
            move || screen.with(|s| s.general.frame_rate.choice),
            move || screen.with(|s| s.appearance_generation.is_none()),
            move |place| {
                if let Some(rate) = Prefs::frame_rate_at(place) {
                    press(GeneralPress::FrameRate(rate));
                }
            },
        )
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
}

/// The sign-in row, in this system's words: a switch over the system's entry, inert while it
/// can't be read or the user turned it off in the system's own startup settings, with why under it.
fn open_at_login(
    screen: Signal<Screen>,
    press: impl Fn(GeneralPress) + 'static,
) -> impl IntoElement {
    let label = catalog().get(Os::WORDS.label);
    let shown = computed(move || screen.with(|s| s.general.login.preference(Os::WORDS)));
    let unavailable = move || {
        let shown = shown.get();
        screen.with(|s| s.appearance_generation.is_none())
            || shown.read_only
            || shown.choice.is_none()
            || screen.with(|s| s.general.login.busy.is_some())
    };
    // The system's own state isn't a save's, so it takes the description's line instead.
    let saves =
        |shown: &Preference<bool>| shown.pending || shown.send_error == Some(Os::WORDS.refused);
    let state = move || shown.with(|shown| feedback(shown).filter(|_| !saves(shown)));
    let notes = standing(catalog().with_app(Text::SettingsOpenAtLoginHelp), state);
    let status = move || shown.with(|shown| feedback(shown).filter(|_| saves(shown)));
    let notes = saving_notes(notes, status, [catalog().get(Os::WORDS.refused)]);
    row(label.clone(), notes, move |notes| {
        switch(
            label,
            move || shown.get().choice == Some(true),
            unavailable,
            move |on| {
                if !unavailable() {
                    press(GeneralPress::OpenAtLogin(on));
                }
            },
        )
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
}

/// A row's `help`, or what the system itself says of the setting in its place.
fn standing(help: String, state: impl Fn() -> Option<String> + 'static) -> impl IntoElement {
    view()
        .accessibility_live_region(|| LiveRegion::Polite)
        .child(caption(move || state().unwrap_or_else(|| help.clone())))
}

fn quit_warning(
    screen: Signal<Screen>,
    press: impl Fn(GeneralPress) + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let label = strings.get(Text::SettingsWorkingQuitWarning);
    let shown = computed(move || screen.with(|s| s.general.quit_warning.clone()));
    let unavailable =
        move || screen.with(|s| s.appearance_generation.is_none()) || shown.get().choice.is_none();
    let help = caption(strings.get(Text::SettingsWorkingQuitWarningHelp));
    let notes = saving_notes(help, move || feedback(&shown.get()), []);
    row(label.clone(), notes, move |notes| {
        switch(
            label,
            move || shown.get().choice == Some(true),
            unavailable,
            move |on| {
                if !unavailable() && !shown.get().pending {
                    press(GeneralPress::WarnOnWorkingQuit(on));
                }
            },
        )
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
}

fn taskbar(screen: Signal<Screen>, press: impl Fn(GeneralPress) + 'static) -> impl IntoElement {
    let strings = catalog();
    let label = strings.get(Text::SettingsShowInTaskbar);
    let display = computed(move || screen.with(|s| s.general.taskbar.clone()));
    let choice = move || screen.with(|s| s.general.taskbar.as_ref().and_then(|state| state.choice));
    // What the taskbar itself did isn't a save's answer, so it takes the help's line, and keeps it
    // until the next save shows.
    let native = move || display.get()?.notice.map(|text| catalog().get(text));
    let notes = standing(strings.get(Text::SettingsTaskbarHelp), native);
    let status = move || {
        let saves = |state: &TaskbarDisplay| state.saving || state.save_notice.is_some();
        display.get().filter(saves)?.message(&catalog())
    };
    let notes = saving_notes(notes, status, []);
    row(label.clone(), notes, move |notes| {
        switch(
            label,
            move || choice() == Some(TaskbarChoice::Shown),
            move || choice().is_none(),
            move |on| {
                press(GeneralPress::Taskbar(if on {
                    TaskbarChoice::Shown
                } else {
                    TaskbarChoice::Hidden
                }));
            },
        )
        .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::HashMap;

    use nsh_core::element::{Component, NoEvent, Root, Scope, spawn};
    use nsh_core::{ApproxTextEngine, Core, MountItem, Size};

    use super::*;

    /// The switch shows the entry read back: inert until it's read and while Startup apps holds
    /// it off, Saving… only while a change is out, and why under it, Startup apps' reason first.
    /// Mutations: let a Startup apps choice be switched; show Saving… while reading; put the
    /// refusal before Startup apps; say nothing for a failed read.
    #[test]
    fn the_sign_in_switch_shows_the_entry_read_back() {
        const WORDS: LoginWords = LoginWords {
            label: Text::SettingsOpenAtLoginWindows,
            refused: Text::SettingsLoginRefusedWindows,
            held: Text::SettingsLoginStartupApps,
            unread: Text::SettingsLoginUnreadWindows,
        };
        let shown = |state, busy, refused| {
            let login = LoginDisplay {
                offered: true,
                state,
                busy,
                refused,
                unread: false,
            };
            let shown = login.preference(WORDS);
            (
                shown.choice,
                shown.read_only,
                shown.pending,
                shown.send_error,
            )
        };
        let on = Some(LoginState::On);
        let off = Some(LoginState::Off);
        let held = Some(LoginState::OffInStartupApps);
        let reading = Some(LoginBusy::Reading);
        let changing = Some(LoginBusy::Changing);
        let refused = Some(WORDS.refused);
        let startup = Some(WORDS.held);
        assert_eq!(shown(None, reading, false), (None, true, false, None));
        assert_eq!(shown(on, None, false), (Some(true), false, false, None));
        assert_eq!(
            shown(off, reading, false),
            (Some(false), false, false, None)
        );
        assert_eq!(
            shown(off, changing, false),
            (Some(false), false, true, None)
        );
        assert_eq!(shown(off, None, true), (Some(false), false, false, refused));
        assert_eq!(
            shown(held, None, false),
            (Some(false), true, false, startup)
        );
        assert_eq!(shown(held, None, true), (Some(false), true, false, startup));
        let unread = LoginDisplay {
            offered: true,
            unread: true,
            ..LoginDisplay::default()
        }
        .preference(WORDS);
        assert_eq!(
            (unread.choice, unread.read_only, unread.send_error),
            (None, true, Some(WORDS.unread))
        );
    }

    thread_local! {
        static LINE: Cell<Option<async_channel::Receiver<(NameDisplay, bool)>>> =
            const { Cell::new(None) };
    }

    struct SavedLine;

    impl Component for SavedLine {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let shown = signal((NameDisplay::default(), true));
            let changes = LINE.take().expect("the test's changes");
            drop(spawn(async move {
                while let Ok(change) = changes.recv().await {
                    shown.set(change);
                }
            }));
            let field = computed(move || shown.with(|(field, _)| field.clone()));
            saved_line(field, move || shown.with(|(_, visible)| *visible))
        }
    }

    /// A save is confirmed until the next edit or until Settings is left. Text put back unsaved, a
    /// name changed from elsewhere, a refused save and one answered out of sight aren't. Mutations:
    /// confirm any Saved; keep it through an edit; keep it out of sight; keep the quiet color.
    #[test]
    fn a_saved_edit_is_confirmed_until_the_next_one() {
        use Text::{SettingsFieldSaved as Saved, SettingsFieldUnsaved as Unsaved};
        let (send, changes) = async_channel::unbounded();
        LINE.set(Some(changes));
        let mut core = Core::new(ApproxTextEngine, Size::new(px(300.0), px(40.0)));
        core.mount_root(&Root::new::<SavedLine>(|| ()));
        core.commit();
        core.run_component_tasks();
        let mut words = HashMap::new();
        let mut quiet = None;
        for (step, value, state, saves, visible, confirmed) in [
            ("read", "Sam", Saved, 3, true, false),
            ("typed", "Max", Unsaved, 3, true, false),
            ("put back", "Sam", Saved, 3, true, false),
            ("typed again", "Max", Unsaved, 3, true, false),
            ("refused, and the text kept", "Max", Saved, 3, true, false),
            ("typed once more", "Maxi", Unsaved, 3, true, false),
            ("saved", "Maxi", Saved, 4, true, true),
            ("edited", "Maxim", Unsaved, 4, true, false),
            ("saved again", "Maxim", Saved, 5, true, true),
            ("left", "Maxim", Saved, 5, false, false),
            ("back", "Maxim", Saved, 5, true, false),
            ("changed elsewhere", "Sam", Saved, 5, true, false),
            ("typed last", "Max", Unsaved, 5, true, false),
            ("left while saving", "Max", Unsaved, 5, false, false),
            ("saved out of sight", "Max", Saved, 6, false, false),
            ("back again", "Max", Saved, 6, true, false),
        ] {
            let field = NameDisplay {
                value: value.to_owned(),
                state: Some(state),
                saves,
                ..NameDisplay::default()
            };
            send.try_send((field, visible)).expect("the line listens");
            core.run_component_tasks();
            let items = core.commit().map_or_default(|batch| batch.items);
            for item in items {
                if let MountItem::Text { id, text, .. } = item {
                    words.insert(id, (text.text.clone(), text.spans[0].style.color));
                }
            }
            let shown = words
                .iter()
                .any(|(id, (word, _))| *word == "✓" && core.measure(*id).is_some());
            assert_eq!(shown, confirmed, "{step}");
            for (id, (word, color)) in &words {
                if core.measure(*id).is_some() {
                    let quiet = *quiet.get_or_insert(*color);
                    assert_eq!(*color != quiet, confirmed, "{step}: {word}");
                }
            }
        }
    }

    struct FrameRateRow;

    impl Component for FrameRateRow {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            max_frame_rate(signal(Screen::default()), |_| {})
        }
    }

    /// The rate under Max frame rate follows the display's refresh rate when nothing else changes.
    /// Mutation: read the refresh rate untracked.
    #[test]
    fn the_shown_frame_rate_follows_the_display_s_refresh_rate() {
        let display = |hertz| {
            let mut primary = nsh_core::desktop::Display::default();
            primary.primary = true;
            primary.refresh_rate = Some(hertz);
            vec![primary].into()
        };
        let mut core = Core::new(ApproxTextEngine, Size::new(px(600.0), px(200.0)));
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.set_displays(display(60.0));
        core.mount_root(&Root::new::<FrameRateRow>(|| ()));
        for (hertz, line) in [
            (60.0, "Drawing at 60 frames a second on this display."),
            (144.0, "Drawing at 72 frames a second on this display."),
        ] {
            core.set_displays(display(hertz));
            core.run_component_tasks();
            let items = core.commit().map_or_default(|batch| batch.items);
            assert!(
                items
                    .iter()
                    .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == line)),
                "{hertz} Hz"
            );
        }
    }

    #[test]
    fn general_s_debug_never_prints_a_name() {
        const MARK: &str = "Zebra-7731";
        let name = || NameDisplay {
            value: MARK.to_owned(),
            ..NameDisplay::default()
        };
        let display = GeneralDisplay {
            assistant: name(),
            user: name(),
            assistant_saved: MARK.to_owned(),
            help: name(),
            ..GeneralDisplay::default()
        };
        let press = GeneralPress::Name(Field::User, NameInput::Change(MARK.to_owned()));
        let help = GeneralPress::Help(HelpInput::Change(MARK.to_owned()));
        for text in [
            format!("{display:?}"),
            format!("{press:?}"),
            format!("{help:?}"),
        ] {
            assert!(!text.contains(MARK), "{text}");
            assert!(
                !text
                    .as_bytes()
                    .windows(MARK.len())
                    .any(|window| window == MARK.as_bytes()),
                "{text}"
            );
        }
    }
}
