//! Picker A, the model and thinking picker that the message box's chip and Settings › Models open:
//! the models on offer grouped by connection under a search, and the picked model's levels beside
//! them. It decides what each press and key does; its host draws it and sends the writes.
//!
//! The levels follow only the picked model, never the highlight or the pointer, so they can't
//! change under a pointer crossing other rows on its way to them.

use std::fmt;

use kumochi_protocol::message::{
    ConnectionKind, Effort, ModelChoice, ModelInfo, ModelName, SavedChoice, admit_effort,
    effective_effort,
};

use crate::settings::Settings;
use crate::strings::{Strings, Text};

/// The heading a connection's models sit under.
#[must_use]
pub const fn connection_title(connection: ConnectionKind) -> Text {
    match connection {
        ConnectionKind::ChatGpt => Text::ConnectionChatGptPlan,
        ConnectionKind::AnthropicKey => Text::AnthropicTitle,
        ConnectionKind::ClaudeCode => Text::ConnectionClaudePlan,
        ConnectionKind::LocalChat => Text::ModelLocal,
    }
}

/// A level's name.
#[must_use]
pub const fn effort_name(effort: Effort) -> Text {
    match effort {
        Effort::Low => Text::EffortLow,
        Effort::Medium => Text::EffortMedium,
        Effort::High => Text::EffortHigh,
        Effort::XHigh => Text::EffortXHigh,
        Effort::Max => Text::EffortMax,
    }
}

/// What the chip shows for a choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip<'a> {
    /// Nothing is chosen, or no catalog has arrived to name it.
    Unknown,
    /// The choice as its catalog names it, with the effort the next request would use.
    Model {
        /// The catalog's name for it.
        name: &'a ModelName,
        /// The level or provider default, absent on a local model.
        effort: Option<Text>,
    },
    /// Its model or required effort isn't offered.
    PickAnother,
}

/// What `choice` shows as: its catalog's name, or "Pick another" once no catalog offers it.
#[must_use]
pub fn chip<'a>(settings: &'a Settings, choice: Option<&ModelChoice>) -> Chip<'a> {
    let Some(choice) = choice else {
        return Chip::Unknown;
    };
    match settings
        .model_choices()
        .find(|(connection, model)| is(choice, *connection, model))
    {
        Some((connection, model)) => {
            let effort = match admit_effort(connection, model.supported_efforts, choice.effort) {
                Ok(Some(level)) => Some(effort_name(level)),
                Ok(None) if connection == ConnectionKind::AnthropicKey => {
                    Some(Text::EffortProviderDefault)
                }
                Ok(None) => None,
                Err(_) => return Chip::PickAnother,
            };
            Chip::Model {
                name: &model.display_name,
                effort,
            }
        }
        None if !settings.has_catalog(choice.connection)
            && settings.model_choices().next().is_none() =>
        {
            Chip::Unknown
        }
        None => Chip::PickAnother,
    }
}

/// The conversation's line for a committed choice: the catalog's name, else the model's id, with
/// its level unless the catalog lists the model without levels. A local model no catalog lists has
/// neither: its slug is a tag, not a name.
#[must_use]
pub fn changed_line<'a>(
    strings: &Strings,
    mut models: impl Iterator<Item = (ConnectionKind, &'a ModelInfo)>,
    choice: Option<&ModelChoice>,
) -> String {
    let Some(choice) = choice else {
        return strings.get(Text::ModelChangedDefault);
    };
    let listed = models
        .find(|(connection, model)| is(choice, *connection, model))
        .map(|(_, model)| model);
    if listed.is_none() && choice.connection == ConnectionKind::LocalChat {
        return strings.get(Text::ModelChangedLocal);
    }
    let name = listed.map_or(choice.model.as_str(), |model| model.display_name.as_str());
    let model = if listed.is_some_and(|model| model.supported_efforts.is_none()) {
        name.to_owned()
    } else {
        strings.model_effort(name, effort_name(choice.effort))
    };
    strings.with_model(Text::ModelChanged, &model)
}

fn is(choice: &ModelChoice, connection: ConnectionKind, model: &ModelInfo) -> bool {
    choice.connection == connection && choice.model == model.slug
}

/// A key the picker acts on; typing goes to [`Picker::search`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Tab,
    Enter,
    Escape,
}

/// How a model row was clicked: a double-click also closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    Single,
    Double,
}

/// What a pick writes: a model and level, or, in a chat's picker, a return to the default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Model(ModelChoice),
    /// The chat drops its own choice and follows the default again.
    Default,
}

/// A chat picker's first entry, Use the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefaultEntry {
    /// The chat follows the default.
    pub ticked: bool,
    /// The keys are on it.
    pub highlighted: bool,
}

/// What a press or a key asks of the host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// What to write, when it changed.
    pub send: Option<Pick>,
    /// The popover closes.
    pub close: bool,
}

/// One open popover: its search, what it has picked and where the keys are. Its Debug prints
/// the search's length, never its words.
#[derive(Clone, PartialEq, Eq)]
pub struct Picker {
    query: String,
    picked: Option<ModelChoice>,
    /// A place among [`Picker::rows`].
    highlight: Option<usize>,
    /// The level the keys are on, once Right or Tab moved them to the levels.
    level: Option<Effort>,
    /// A chat's picker: whether the chat follows the default. None in the default's own picker.
    inherits: Option<bool>,
    /// The keys are on Use the default.
    on_default: bool,
}

impl fmt::Debug for Picker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Picker")
            .field("query_len", &self.query.len())
            .field("picked", &self.picked)
            .field("highlight", &self.highlight)
            .field("level", &self.level)
            .field("inherits", &self.inherits)
            .field("on_default", &self.on_default)
            .finish()
    }
}

impl Picker {
    /// Opens on `current`, highlighted in the list when a catalog offers it.
    #[must_use]
    pub fn open(settings: &Settings, current: Option<ModelChoice>) -> Self {
        Self::opened(settings, current, None)
    }

    /// Opens a chat's picker on its saved choice, or on `default` while it follows it, with Use
    /// the default first. It offers no local model: the brain sets no chat to one.
    #[must_use]
    pub fn for_chat(
        settings: &Settings,
        saved: &SavedChoice,
        default: Option<ModelChoice>,
    ) -> Self {
        let (current, inherits) = match saved {
            SavedChoice::Inherit => (default, true),
            SavedChoice::Chosen(own) | SavedChoice::Kept(own) => (Some(own.clone()), false),
            SavedChoice::Unavailable => (None, false),
        };
        Self::opened(settings, current, Some(inherits))
    }

    fn opened(settings: &Settings, current: Option<ModelChoice>, inherits: Option<bool>) -> Self {
        let mut picker = Self {
            query: String::new(),
            picked: current,
            highlight: None,
            level: None,
            inherits,
            on_default: inherits == Some(true),
        };
        picker.highlight = picker
            .rows(settings)
            .iter()
            .position(|(connection, model)| {
                picker
                    .picked
                    .as_ref()
                    .is_some_and(|picked| is(picked, *connection, model))
            });
        picker
    }

    /// The models the search leaves: by connection in a fixed order, each catalog in its own.
    #[must_use]
    pub fn rows<'a>(&self, settings: &'a Settings) -> Vec<(ConnectionKind, &'a ModelInfo)> {
        let query = self.query.trim().to_lowercase();
        settings
            .model_choices()
            .filter(|(connection, _)| {
                self.inherits.is_none() || *connection != ConnectionKind::LocalChat
            })
            .filter(|(_, model)| {
                query.is_empty()
                    || model.display_name.as_str().to_lowercase().contains(&query)
                    || model.slug.as_str().contains(&query)
            })
            .collect()
    }

    /// The picked model's levels, lowest first: none when it lists none or no catalog offers it.
    #[must_use]
    pub fn levels(&self, settings: &Settings) -> Vec<Effort> {
        let Some(picked) = &self.picked else {
            return Vec::new();
        };
        settings
            .model_choices()
            .find(|(connection, model)| is(picked, *connection, model))
            .and_then(|(_, model)| model.supported_efforts)
            .map_or_else(Vec::new, |levels| levels.iter().collect())
    }

    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// What the popover has picked, none while a chat follows the default; the chip shows the
    /// same once the host sent it.
    #[must_use]
    pub fn picked(&self) -> Option<&ModelChoice> {
        self.picked.as_ref().filter(|_| self.inherits != Some(true))
    }

    /// Use the default, in a chat's picker only.
    #[must_use]
    pub fn default_entry(&self) -> Option<DefaultEntry> {
        self.inherits.map(|ticked| DefaultEntry {
            ticked,
            highlighted: self.on_default,
        })
    }

    /// The highlighted row, none while the keys are on Use the default or once a catalog change
    /// left it past the end.
    #[must_use]
    pub fn highlight(&self, settings: &Settings) -> Option<usize> {
        let count = self.rows(settings).len();
        self.highlight
            .filter(|place| *place < count && !self.on_default)
    }

    /// The level the keys are on: none while they're in the list, or once the picked model no
    /// longer lists it.
    #[must_use]
    pub fn level_highlight(&self, settings: &Settings) -> Option<Effort> {
        self.level
            .filter(|level| self.levels(settings).contains(level))
    }

    /// Filters the list by `query` and highlights its first row; the levels stay the picked
    /// model's even when the search hides it.
    pub fn search(&mut self, settings: &Settings, query: &str) {
        query.clone_into(&mut self.query);
        self.highlight = (!self.rows(settings).is_empty()).then_some(0);
        self.level = None;
        self.on_default = false;
    }

    /// Picks Use the default and closes; nothing to write while the chat follows it already.
    pub fn press_default(&mut self) -> Outcome {
        let Some(inherits) = self.inherits else {
            return Outcome::default();
        };
        self.inherits = Some(true);
        self.on_default = true;
        self.level = None;
        Outcome {
            send: (!inherits).then_some(Pick::Default),
            close: true,
        }
    }

    /// Picks the model at `place` among the rows, keeping the level when it lists it and else the
    /// nearest below. The popover stays open for a single click.
    pub fn press_model(&mut self, settings: &Settings, place: usize, click: Click) -> Outcome {
        let Some((connection, model)) = self.rows(settings).get(place).copied() else {
            return Outcome::default();
        };
        self.highlight = Some(place);
        self.level = None;
        let wanted = self
            .picked
            .as_ref()
            .map_or(Effort::Low, |picked| picked.effort);
        let choice = ModelChoice {
            model: model.slug.clone(),
            effort: model
                .supported_efforts
                .map_or(wanted, |levels| effective_effort(levels, wanted)),
            connection,
        };
        Outcome {
            send: self.pick(choice),
            close: click == Click::Double,
        }
    }

    /// Picks `effort` for the picked model and closes; a level it doesn't list does nothing.
    pub fn press_level(&mut self, settings: &Settings, effort: Effort) -> Outcome {
        match &self.picked {
            Some(picked) if self.levels(settings).contains(&effort) => {
                let choice = ModelChoice {
                    effort,
                    ..picked.clone()
                };
                Outcome {
                    send: self.pick(choice),
                    close: true,
                }
            }
            _ => Outcome::default(),
        }
    }

    /// Up and Down move in the list or the levels, Use the default above the list; Right or Tab
    /// picks the highlighted model and moves to its levels, Left or Tab back; Enter picks and
    /// closes; Esc closes, keeping what's picked.
    pub fn key(&mut self, settings: &Settings, key: Key) -> Outcome {
        if key == Key::Escape {
            return Outcome {
                send: None,
                close: true,
            };
        }
        if self.on_default {
            match key {
                Key::Down => {
                    self.on_default = false;
                    self.highlight = (!self.rows(settings).is_empty()).then_some(0);
                }
                Key::Enter => return self.press_default(),
                _ => {}
            }
            return Outcome::default();
        }
        if let Some(level) = self.level_highlight(settings) {
            let levels = self.levels(settings);
            let at = levels
                .iter()
                .position(|effort| *effort == level)
                .unwrap_or(0);
            match key {
                Key::Up => self.level = Some(levels[at.saturating_sub(1)]),
                Key::Down => self.level = Some(levels[(at + 1).min(levels.len() - 1)]),
                Key::Left | Key::Tab => self.level = None,
                Key::Enter => return self.press_level(settings, level),
                Key::Right | Key::Escape => {}
            }
            return Outcome::default();
        }
        self.level = None;
        let count = self.rows(settings).len();
        match (key, self.highlight(settings)) {
            (Key::Up, Some(0) | None) if self.inherits.is_some() => self.on_default = true,
            (Key::Up, Some(place)) => self.highlight = Some(place.saturating_sub(1)),
            (Key::Down, Some(place)) => self.highlight = Some((place + 1).min(count - 1)),
            (Key::Up | Key::Down, None) if count > 0 => self.highlight = Some(0),
            (Key::Right | Key::Tab, Some(place)) => {
                let outcome = self.press_model(settings, place, Click::Single);
                let levels = self.levels(settings);
                self.level = self
                    .picked
                    .as_ref()
                    .filter(|picked| levels.contains(&picked.effort))
                    .map(|picked| picked.effort)
                    .or_else(|| levels.first().copied());
                return outcome;
            }
            (Key::Enter, Some(place)) => return self.press_model(settings, place, Click::Double),
            _ => {}
        }
        Outcome::default()
    }

    /// Picks `choice`, giving it back to write when it changed or the chat followed the default.
    fn pick(&mut self, choice: ModelChoice) -> Option<Pick> {
        let send = (self.picked() != Some(&choice)).then(|| Pick::Model(choice.clone()));
        self.picked = Some(choice);
        self.on_default = false;
        self.inherits = self.inherits.map(|_| false);
        send
    }
}

#[cfg(test)]
mod tests;
