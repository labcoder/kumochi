//! The model chips and their pickers. The message box's chip edits what the open chat follows
//! (`ChipTarget`): the default in a New chat or while Kumo's follows it, else the chat's own
//! choice, and it shows only what the brain committed. Settings › Models' chip edits the default.
//! What each press and key does is shell-core's (`picker`).

use std::fmt;
use std::time::Instant;

use kumochi_protocol::message::{ConnectionKind, Effort, ModelChoice, SavedChoice};
use kumochi_shell_core::picker::{self, Chip, Click, DefaultEntry, Key, Picker};
use kumochi_shell_core::runs::Choice;
use kumochi_shell_core::settings::Settings;
use kumochi_shell_core::strings::Text;

use super::super::Shell;
use super::super::voice_settings::Admission;
use super::model::ChipTarget;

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
    /// A chat picker's Use the default.
    UseDefault,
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
            Self::UseDefault => f.write_str("UseDefault"),
            Self::Key(key) => f.debug_tuple("Key").field(key).finish(),
        }
    }
}

/// A chip and its picker, as the message box or Settings › Models draws them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChipShown {
    pub(crate) model: ModelShown,
    /// The chip can't be pressed: it's Checking, or the brain takes no write for what it shows.
    pub(crate) read_only: bool,
    /// The picker, while it's open.
    pub(crate) picker: Option<PickerShown>,
}

/// Which chip a press came from: each keeps its own open picker.
#[derive(Clone, Copy)]
pub(in super::super) enum PickAt {
    /// The message box, which edits what its chat follows (`ChipTarget`).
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
        effort: Option<Text>,
    },
    PickAnother,
    /// No committed answer for the chat yet, or a write is unanswered: drawn as `Unknown`.
    Checking,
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
    /// A chat's Use the default, with the default's model and level.
    pub(crate) default: Option<(DefaultEntry, ModelShown)>,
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
            .field("default", &self.default)
            .finish()
    }
}

/// The chip for the default, and its picker while `picker` is open.
pub(crate) fn chip_shown(settings: &Settings, picker: Option<&Picker>) -> ChipShown {
    ChipShown {
        model: model_shown(settings, settings.default_model_choice()),
        read_only: false,
        picker: picker.map(|picker| picker_shown(picker, settings)),
    }
}

/// The box's chip: what the open chat runs on as the brain committed it, never a pick in flight.
pub(super) fn chat_chip(
    settings: &Settings,
    choice: &Choice,
    target: ChipTarget,
    picker: Option<&Picker>,
) -> ChipShown {
    let model = match choice {
        Choice::Unknown => ModelShown::Checking,
        Choice::Found {
            choice: SavedChoice::Chosen(own) | SavedChoice::Kept(own),
            ..
        } => model_shown(settings, Some(own)),
        Choice::Found {
            choice: SavedChoice::Unavailable,
            ..
        } => ModelShown::PickAnother,
        Choice::NoThread
        | Choice::Missing
        | Choice::Found {
            choice: SavedChoice::Inherit,
            ..
        } => model_shown(settings, settings.default_model_choice()),
    };
    ChipShown {
        model,
        read_only: !matches!(target, ChipTarget::Global | ChipTarget::Chat(_)),
        picker: picker.map(|picker| picker_shown(picker, settings)),
    }
}

fn model_shown(settings: &Settings, choice: Option<&ModelChoice>) -> ModelShown {
    match picker::chip(settings, choice) {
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
        default: picker.default_entry().map(|entry| {
            (
                entry,
                model_shown(settings, settings.default_model_choice()),
            )
        }),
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

    /// A picker on what `target` holds now: a chat's own choice, or the default it follows.
    pub(super) fn open_picker(&self, target: ChipTarget) -> Picker {
        let default = self.prefs.default_model_choice().cloned();
        let ChipTarget::Chat(_) = target else {
            return Picker::open(&self.prefs, default);
        };
        let saved = match self.chat.runs().model_choice() {
            Choice::Found { choice, .. } => choice,
            _ => SavedChoice::Inherit,
        };
        Picker::for_chat(&self.prefs, &saved, default)
    }

    /// Carries out `input` on the picker `at` keeps, writing what it picks to what its chip
    /// edits. A chip that takes no write now, Checking or read-only, or that edits another chat
    /// than its popover opened on, drops every input but a close or Esc; `chip_settle` decides the
    /// rest.
    pub(in super::super) fn pick(&mut self, at: PickAt, input: PickInput) {
        let target = match at {
            PickAt::Chat => self.chip_target(),
            PickAt::Settings(_) => ChipTarget::Global,
        };
        let mut held = match at {
            PickAt::Chat => self.chat.0.borrow_mut().compose.picker.take(),
            PickAt::Settings(_) => self
                .settings_picker
                .take()
                .map(|(_, picker)| (ChipTarget::Global, picker)),
        };
        let writable = matches!(target, ChipTarget::Global | ChipTarget::Chat(_))
            && held.as_ref().is_none_or(|(bound, _)| *bound == target);
        let outcome = match (input, held.as_mut()) {
            (PickInput::Close | PickInput::Key(Key::Escape), _) => {
                held = None;
                None
            }
            _ if !writable => None,
            (PickInput::Open, _) => {
                // One picker is open at a time, so neither shows a pick the other replaced.
                match at {
                    PickAt::Chat => self.settings_picker = None,
                    PickAt::Settings(_) => self.chat.0.borrow_mut().compose.picker = None,
                }
                held = Some((target, self.open_picker(target)));
                None
            }
            (_, None) => None,
            (PickInput::Search(query), Some((_, open))) => {
                open.search(&self.prefs, &query);
                None
            }
            (PickInput::Model(place, click), Some((_, open))) => {
                Some(open.press_model(&self.prefs, place, click))
            }
            (PickInput::Level(effort), Some((_, open))) => {
                Some(open.press_level(&self.prefs, effort))
            }
            (PickInput::UseDefault, Some((_, open))) => Some(open.press_default()),
            (PickInput::Key(key), Some((_, open))) => Some(open.key(&self.prefs, key)),
        };
        if let Some(outcome) = outcome {
            if outcome.close {
                held = None;
            }
            // An unsent pick leaves the popover on what the chip still shows; a chat's settles
            // with the reread its lost write owes (`chip_settle`).
            if let Some(pick) = outcome.send
                && !self.write_model(target, pick, Instant::now())
                && target == ChipTarget::Global
                && let Some((_, open)) = &mut held
            {
                let query = open.query().to_owned();
                *open = self.open_picker(target);
                open.search(&self.prefs, &query);
            }
        }
        match at {
            PickAt::Chat => self.chat.0.borrow_mut().compose.picker = held,
            PickAt::Settings(admission) => {
                self.settings_picker = held.map(|(_, picker)| (admission, picker));
            }
        }
    }
}
