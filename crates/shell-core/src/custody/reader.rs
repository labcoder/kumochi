//! Who reads a slot's words. Words sent to the model on this computer remember it when they come
//! home: a cloud model gets them only once the person, told so, pressed Send again.

use kumochi_protocol::message::{ConnectionKind, ModelChoice, SavedChoice, ScreenRecipient};

use super::slot::Slot;
use super::{Custody, Keep, Kind, Permit, Pressed, SlotKey};
use crate::runs::{Choice, Runs};
use crate::settings::Settings;

/// Who a send would go to now, from the brain's committed answers. A pick of the model on this
/// computer counts from the moment it's made: the send says so, and the brain refuses it if the
/// pick didn't hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reader {
    /// The model on this computer.
    Local,
    Cloud(ScreenRecipient),
    /// No answer yet, a write to it is unanswered, or no model is chosen.
    Unknown {
        /// It may be the model on this computer.
        local: bool,
    },
}

impl Reader {
    /// The current target's.
    pub fn of(runs: &Runs, settings: &Settings) -> Self {
        match runs.model_choice() {
            Choice::NoThread
            | Choice::Found {
                choice: SavedChoice::Inherit,
                ..
            } => Self::by_default(settings),
            Choice::Found { choice, .. } => choice
                .own()
                .map_or_else(|| Self::unknown(settings), Self::to),
            Choice::Unknown => match runs
                .model_asked()
                .map(|asked| Self::of_row(asked.own(), settings))
            {
                Some(Self::Local) => Self::Local,
                _ => Self::unknown(settings),
            },
            Choice::Missing => Self::unknown(settings),
        }
    }

    /// A listed thread's, by the choice its row shows; none follows the default.
    pub fn of_row(own: Option<&ModelChoice>, settings: &Settings) -> Self {
        own.map_or_else(|| Self::by_default(settings), Self::to)
    }

    fn by_default(settings: &Settings) -> Self {
        settings
            .default_model_choice()
            .filter(|choice| {
                !settings.model_saving() || choice.connection == ConnectionKind::LocalChat
            })
            .map_or_else(|| Self::unknown(settings), Self::to)
    }

    fn to(choice: &ModelChoice) -> Self {
        match choice.connection {
            ConnectionKind::LocalChat => Self::Local,
            ConnectionKind::ChatGpt | ConnectionKind::AnthropicKey | ConnectionKind::ClaudeCode => {
                Self::Cloud(ScreenRecipient {
                    connection: choice.connection,
                    slug: choice.model.clone(),
                })
            }
        }
    }

    /// No answer names it.
    pub fn unknown(settings: &Settings) -> Self {
        Self::Unknown {
            local: settings.may_be_local(),
        }
    }

    /// Whether the model on this computer may read what is sent now.
    pub(super) fn may_be_local(&self) -> bool {
        matches!(self, Self::Local | Self::Unknown { local: true })
    }
}

/// Who the brain may give a written frame's words to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Audience {
    /// Whichever model answers.
    Any,
    /// Only the model on this computer.
    Local,
    /// That model, or this cloud one, which the person sent its words on to.
    SentOn(ScreenRecipient),
}

impl Audience {
    /// Words nobody was reminded about, sent to `to`.
    pub fn of(to: &Reader) -> Self {
        match to {
            Reader::Local => Self::Local,
            Reader::Cloud(_) | Reader::Unknown { .. } => Self::Any,
        }
    }
}

/// One line that says a slot's words were for the model on this computer. A press carries it back,
/// so only one made while that line showed is the person's choice to send them on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reminder(pub(super) u64);

/// The line a slot last showed, and the cloud model it named.
#[derive(Clone, Debug)]
pub(super) struct Reminded {
    line: Reminder,
    to: ScreenRecipient,
    /// The person pressed Send again under it: these words may go to that model.
    agreed: bool,
}

impl Slot {
    /// The draft holds words that were for the model on this computer.
    pub(super) fn mark_local(&mut self) {
        self.local = true;
        self.reminded = None;
    }

    pub(super) fn unmark_local(&mut self) {
        self.local = false;
        self.reminded = None;
    }

    /// The line to show before the draft may go to `to`: none once it may. `answers` is the line
    /// the press was made under.
    /// Once shown, it is what the box says of a lost hold's words: that they came back is old news.
    pub(super) fn remind(
        &mut self,
        to: &ScreenRecipient,
        answers: Option<Reminder>,
        id: impl FnOnce() -> u64,
    ) -> Option<Reminder> {
        if !self.local {
            return None;
        }
        let reminded = match self.reminded.take() {
            Some(reminded) if reminded.to == *to => reminded,
            _ => Reminded {
                line: Reminder(id()),
                to: to.clone(),
                agreed: false,
            },
        };
        let reminded = self.reminded.insert(reminded);
        reminded.agreed |= answers == Some(reminded.line);
        let line = (!reminded.agreed).then_some(reminded.line);
        if line.is_some() {
            self.given_back = None;
        }
        line
    }

    /// The cloud model the person sent the draft on to.
    pub(super) fn agreed(&self) -> Option<ScreenRecipient> {
        let told = self.reminded.as_ref().filter(|told| told.agreed)?;
        Some(told.to.clone())
    }
}

impl Custody {
    /// Why a press of `key`'s words doesn't go to `to`: they were for the model on this computer,
    /// and the person hasn't sent them on, or it isn't known who would get them.
    pub(super) fn held_for_local(&mut self, key: SlotKey, to: &Reader) -> Option<Pressed> {
        let (slot, mint) = self.minting(key)?;
        match to {
            Reader::Cloud(to) => slot.remind(to, None, || mint.next()).map(Pressed::Reminded),
            Reader::Unknown { .. } if slot.local => Some(Pressed::Kept(Keep::Changed)),
            Reader::Unknown { .. } | Reader::Local => None,
        }
    }

    /// A press of `key`'s words for `to` is on its way: from here they are the local model's, so
    /// a default changed while it waits never sends them elsewhere.
    pub(super) fn pressed_for(&mut self, key: SlotKey, kind: Kind, to: &Reader) {
        if kind != Kind::Canned
            && *to == Reader::Local
            && let Some(slot) = self.slot_mut(key)
        {
            slot.mark_local();
        }
    }

    /// Who may have `permit`'s frame, about to be written while `to` is the reader; `None` when it
    /// may not go. Words pressed for the model on this computer never follow a change to a cloud
    /// one: the permit goes back through [`Self::unsent`], and the next press is told whose they
    /// were. Otherwise the claim records whose they are.
    pub fn goes(&mut self, permit: &Permit, to: &Reader) -> Option<Audience> {
        self.slots
            .iter_mut()
            .find(|slot| slot.reserved() == Some(permit.id))
            .map_or_else(|| Some(Audience::of(to)), |slot| slot.goes(to))
    }

    /// The field at `source` was emptied: whose its words were goes with them.
    pub fn emptied(&mut self, source: super::Source) {
        if let Some(mounted) = self.live(source)
            && let Some(slot) = self.slot_mut(mounted.slot)
        {
            slot.unmark_local();
        }
    }

    /// Whether `slot`'s draft was for the model on this computer.
    #[cfg(test)]
    pub(super) fn was_local(&self, slot: SlotKey) -> bool {
        self.slot(slot).is_some_and(|slot| slot.local)
    }
}
