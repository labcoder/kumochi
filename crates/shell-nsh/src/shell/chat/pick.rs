//! The message box's model chip and its picker. In Kumo's chat the chip is the global default, the
//! same value Settings › Models › Chat shows, so a pick writes `SetDefaultModel`; tasks pin their
//! own once their box exists. What each press and key does is shell-core's (`picker`).

use std::fmt;

use kumochi_protocol::message::{ConnectionKind, ControlToBrain, Effort};
use kumochi_shell_core::picker::{self, Chip, Click, Key, Picker};
use kumochi_shell_core::settings::Settings;

use super::super::Shell;
use super::super::voice_settings::Admission;

/// What the box asks of the picker.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum PickInput {
    /// The chip was pressed.
    Open,
    /// A press outside, Esc, or the chip again.
    Close,
    /// The search box's text.
    Search(String),
    /// The model at a place among the rows.
    Model(usize, Click),
    Level(Effort),
    Key(Key),
}

impl fmt::Debug for PickInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open => f.write_str("Open"),
            Self::Close => f.write_str("Close"),
            Self::Search(query) => f.debug_struct("Search").field("len", &query.len()).finish(),
            Self::Model(place, click) => f.debug_tuple("Model").field(place).field(click).finish(),
            Self::Level(effort) => f.debug_tuple("Level").field(effort).finish(),
            Self::Key(key) => f.debug_tuple("Key").field(key).finish(),
        }
    }
}

/// A chip and its picker, as the message box or Settings › Models draws them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChipShown {
    pub(crate) model: ModelShown,
    /// The picker, while it's open.
    pub(crate) picker: Option<PickerShown>,
}

/// Which chip a press came from: each keeps its own open picker, and both write the default.
#[derive(Clone, Copy)]
pub(in super::super) enum PickAt {
    /// Kumo's chat's message box.
    Chat,
    /// Settings › Models › Chat, from the host and view the press was admitted on.
    Settings(Admission),
}

/// What the chip shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ModelShown {
    /// Nothing chosen, or no catalog yet to name it.
    #[default]
    Unknown,
    Model {
        name: String,
        effort: Option<Effort>,
    },
    PickAnother,
}

/// One model row: its place among the rows, its name, and whether it's the picked one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelRow {
    pub(crate) place: usize,
    pub(crate) name: String,
    pub(crate) picked: bool,
}

/// The open picker as the box draws it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PickerShown {
    pub(crate) query: String,
    /// The rows under their connection's heading, in order.
    pub(crate) groups: Vec<(ConnectionKind, Vec<ModelRow>)>,
    pub(crate) highlight: Option<usize>,
    /// The picked model's levels, lowest first.
    pub(crate) levels: Vec<Effort>,
    /// The picked level, when the picked model lists it.
    pub(crate) level: Option<Effort>,
    pub(crate) level_highlight: Option<Effort>,
}

impl fmt::Debug for PickerShown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PickerShown")
            .field("query_len", &self.query.len())
            .field("groups", &self.groups)
            .field("highlight", &self.highlight)
            .field("levels", &self.levels)
            .field("level", &self.level)
            .field("level_highlight", &self.level_highlight)
            .finish()
    }
}

/// The chip for the default, and its picker while `picker` is open.
pub(crate) fn chip_shown(settings: &Settings, picker: Option<&Picker>) -> ChipShown {
    ChipShown {
        model: model_shown(settings),
        picker: picker.map(|picker| picker_shown(picker, settings)),
    }
}

fn model_shown(settings: &Settings) -> ModelShown {
    match picker::chip(settings, settings.default_model_choice()) {
        Chip::Unknown => ModelShown::Unknown,
        Chip::Model { name, effort } => ModelShown::Model {
            name: name.as_str().to_owned(),
            effort,
        },
        Chip::PickAnother => ModelShown::PickAnother,
    }
}

fn picker_shown(picker: &Picker, settings: &Settings) -> PickerShown {
    let mut groups: Vec<(ConnectionKind, Vec<ModelRow>)> = Vec::new();
    for (place, (connection, model)) in picker.rows(settings).into_iter().enumerate() {
        let row = ModelRow {
            place,
            name: model.display_name.as_str().to_owned(),
            picked: picker.picked().is_some_and(|picked| {
                picked.connection == connection && picked.model == model.slug
            }),
        };
        match groups.last_mut() {
            Some((last, rows)) if *last == connection => rows.push(row),
            _ => groups.push((connection, vec![row])),
        }
    }
    let levels = picker.levels(settings);
    PickerShown {
        query: picker.query().to_owned(),
        groups,
        highlight: picker.highlight(settings),
        level: picker
            .picked()
            .map(|picked| picked.effort)
            .filter(|effort| levels.contains(effort)),
        levels,
        level_highlight: picker.level_highlight(settings),
    }
}

impl Shell {
    /// Settings › Models' chip, and its picker while the Settings host it was opened in stays.
    pub(in super::super) fn settings_chip(&mut self) -> ChipShown {
        if let Some((admission, _)) = self.settings_picker
            && !self.settings_admitted(admission)
        {
            self.settings_picker = None;
        }
        chip_shown(
            &self.prefs,
            self.settings_picker.as_ref().map(|(_, picker)| picker),
        )
    }

    /// Carries out `input` on the picker `at` keeps, writing what it picks as the default.
    pub(in super::super) fn pick(&mut self, at: PickAt, input: PickInput) {
        let mut picker = match at {
            PickAt::Chat => self.chat.0.borrow_mut().compose.picker.take(),
            PickAt::Settings(_) => self.settings_picker.take().map(|(_, picker)| picker),
        };
        let outcome = match (input, picker.as_mut()) {
            (PickInput::Open, _) => {
                // One picker is open at a time, so neither shows a pick the other replaced.
                match at {
                    PickAt::Chat => self.settings_picker = None,
                    PickAt::Settings(_) => self.chat.0.borrow_mut().compose.picker = None,
                }
                picker = Some(Picker::open(
                    &self.prefs,
                    self.prefs.default_model_choice().cloned(),
                ));
                None
            }
            (PickInput::Close, _) => {
                picker = None;
                None
            }
            (_, None) => None,
            (PickInput::Search(query), Some(open)) => {
                open.search(&self.prefs, &query);
                None
            }
            (PickInput::Model(place, click), Some(open)) => {
                Some(open.press_model(&self.prefs, place, click))
            }
            (PickInput::Level(effort), Some(open)) => Some(open.press_level(&self.prefs, effort)),
            (PickInput::Key(key), Some(open)) => Some(open.key(&self.prefs, key)),
        };
        if let Some(outcome) = outcome {
            if outcome.close {
                picker = None;
            }
            if let Some(choice) = outcome.send {
                let session = self.open_session();
                let link = &self.link;
                let sent = self.prefs.send_model_choice(choice, |op| {
                    session.as_ref().is_some_and(|session| {
                        link.send_control(session, ControlToBrain::Settings(op))
                    })
                });
                // An unsent pick leaves the popover on what the chip still shows.
                if !sent && let Some(open) = &mut picker {
                    let query = open.query().to_owned();
                    *open = Picker::open(&self.prefs, self.prefs.default_model_choice().cloned());
                    open.search(&self.prefs, &query);
                }
            }
        }
        match at {
            PickAt::Chat => self.chat.0.borrow_mut().compose.picker = picker,
            PickAt::Settings(admission) => {
                self.settings_picker = picker.map(|picker| (admission, picker));
            }
        }
    }
}
