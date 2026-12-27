//! The image waiting to go with a conversation's next typed message: which conversation, connection,
//! account and model it was attached for, and what each change to those does to it. Plain state,
//! no I/O; the pump keeps one beside `Custody`. How it works: `docs/development/custody.md`,
//! "An attached image".

use std::fmt;
use std::path::Path;

use kumochi_protocol::constants::ATTACH_IMAGES;
use kumochi_protocol::message::{ConnectionKind, SavedChoice, ScreenRecipient};

use super::{Attachment, Fit, Refusal, SealCancel, SealError, Unread};
use crate::connections::Connections;
use crate::custody::SlotKey;
use crate::key_paste::SavedKey;
use crate::runs::{Choice, Runs};
use crate::settings::Settings;
use crate::strings::Text;

/// One attached image, never reused: a press or a result that names another one does nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttachId(u64);

/// Which model the shown conversation's next message goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recipient {
    /// Not answered yet, a write to it is unanswered, no catalog lists it now, its account is
    /// changing, or the brain hasn't said whether it takes an image.
    Unknown,
    /// The conversation has none.
    Missing,
    /// It takes no image.
    TextOnly,
    Known(ScreenRecipient),
}

impl Recipient {
    /// The current target's, from the brain's committed answers only.
    pub fn of(runs: &Runs, settings: &Settings, connections: &Connections) -> Self {
        let choice = match runs.model_choice() {
            Choice::Unknown => return Self::Unknown,
            Choice::Found {
                choice: SavedChoice::Chosen(own) | SavedChoice::Kept(own),
                ..
            } => own,
            Choice::Missing
            | Choice::Found {
                choice: SavedChoice::Unavailable,
                ..
            } => return Self::Missing,
            Choice::NoThread
            | Choice::Found {
                choice: SavedChoice::Inherit,
                ..
            } => {
                if settings.model_saving() || settings.view().is_none() {
                    return Self::Unknown;
                }
                let Some(default) = settings.default_model_choice() else {
                    return Self::Missing;
                };
                default.clone()
            }
        };
        let listed = settings
            .model_choices()
            .any(|(route, model)| route == choice.connection && model.slug == choice.model);
        if !listed || !connections.settled(choice.connection) {
            return Self::Unknown;
        }
        match settings.takes_images(&choice) {
            None => Self::Unknown,
            Some(false) => Self::TextOnly,
            Some(true) => Self::Known(ScreenRecipient {
                connection: choice.connection,
                slug: choice.model,
            }),
        }
    }
}

/// The facts an image is checked against, taken fresh at each settle, press and write.
#[derive(Clone, Debug)]
pub struct Context {
    /// The open pair.
    pub pair: Option<u64>,
    /// [`crate::link::LinkHandle::account_revision`].
    pub account: u64,
    pub key: SavedKey,
    /// The conversation the box shows, whose model is the only one the shell keeps read.
    pub shown: Option<SlotKey>,
    pub to: Recipient,
}

/// What the image was attached for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Bound {
    pair: u64,
    account: u64,
    key: SavedKey,
    to: ScreenRecipient,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stands {
    Yes,
    /// Its model isn't known now, so it can't go yet.
    Unsure,
    No(Removed),
}

impl Bound {
    fn new(now: &Context) -> Option<Self> {
        let Recipient::Known(to) = &now.to else {
            return None;
        };
        Some(Self {
            pair: now.pair?,
            account: now.account,
            key: now.key,
            to: to.clone(),
        })
    }

    fn stands(&self, slot: SlotKey, now: &Context) -> Stands {
        if now.pair != Some(self.pair) {
            return Stands::No(Removed::Reconnected);
        }
        if now.account != self.account || self.key_replaced(now) {
            return Stands::No(Removed::Changed);
        }
        if now.shown != Some(slot) {
            return Stands::Unsure;
        }
        match &now.to {
            Recipient::Unknown => Stands::Unsure,
            Recipient::Known(to) if *to == self.to => Stands::Yes,
            Recipient::Known(_) | Recipient::Missing | Recipient::TextOnly => {
                Stands::No(Removed::Changed)
            }
        }
    }

    /// Whether a check found another key than the one this goes to, or none.
    fn key_replaced(&self, now: &Context) -> bool {
        self.to.connection == ConnectionKind::AnthropicKey
            && now.key != SavedKey::Unknown
            && now.key != self.key
    }

    fn fit(&self) -> Fit {
        match self.to.connection {
            ConnectionKind::ClaudeCode => Fit::ClaudeCode,
            ConnectionKind::ChatGpt | ConnectionKind::AnthropicKey | ConnectionKind::LocalChat => {
                Fit::Default
            }
        }
    }
}

/// A picked file's name as the chip shows it: no folder, control or text-direction characters.
/// `Debug` prints only its length.
#[derive(Clone, PartialEq, Eq)]
pub struct FileLabel(String);

impl FileLabel {
    fn of(path: &Path) -> Self {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        Self(
            name.chars()
                .filter(|c| !c.is_control() && !turns_text(*c))
                .collect(),
        )
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Unicode's bidirectional controls, which could make a name read as another.
pub(crate) fn turns_text(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

impl fmt::Debug for FileLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FileLabel").field(&self.0.len()).finish()
    }
}

/// Why an attached image is gone. Its words wait until the user chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removed {
    /// The conversation's model or an account changed.
    Changed,
    Reconnected,
    /// Its words came back from a send that took it.
    CameBack,
}

/// Why a conversation has no image though the user attached one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// The file window couldn't open.
    Window,
    Refused(SealError),
    /// The images other conversations hold leave no room for it.
    Full,
    Removed(Removed),
}

impl Blocked {
    /// The line the box shows until the user chooses another image or goes on without one.
    pub const fn text(self) -> Text {
        match self {
            Self::Refused(SealError::Refused(Refusal::InputTooLarge)) => Text::AttachTooLarge,
            Self::Refused(
                SealError::Refused(Refusal::UnsupportedFormat)
                | SealError::Unreadable(Unread::NotAFile),
            ) => Text::AttachNotAnImage,
            Self::Refused(SealError::Refused(Refusal::Dimensions)) => Text::AttachTooManyPixels,
            Self::Refused(SealError::Refused(Refusal::Decode)) => Text::AttachDamaged,
            Self::Refused(SealError::Unreadable(Unread::Missing)) => Text::AttachMissing,
            Self::Refused(SealError::Unreadable(Unread::NotHere)) => Text::AttachNotHere,
            Self::Refused(SealError::Unreadable(Unread::InUse)) => Text::AttachInUse,
            Self::Refused(SealError::Unreadable(Unread::Denied)) => Text::AttachDenied,
            Self::Refused(SealError::Busy) => Text::AttachBusy,
            Self::Window
            | Self::Full
            | Self::Refused(
                SealError::Unavailable
                | SealError::Lost
                | SealError::TimedOut
                | SealError::Cancelled
                | SealError::Unreadable(Unread::Linked | Unread::Changed | Unread::Failed)
                | SealError::Refused(Refusal::Encode | Refusal::OutputTooLarge),
            ) => Text::AttachFailed,
            Self::Removed(Removed::Changed) => Text::AttachRemovedChanged,
            Self::Removed(Removed::Reconnected) => Text::AttachRemovedReconnected,
            Self::Removed(Removed::CameBack) => Text::AttachRemovedCameBack,
        }
    }
}

/// Cancels the seal still running for an image as that image goes, whatever took it.
struct Sealing(SealCancel);

impl Drop for Sealing {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl fmt::Debug for Sealing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sealing")
    }
}

#[derive(Debug)]
enum State {
    Preparing {
        bound: Bound,
        name: FileLabel,
        _sealing: Sealing,
    },
    Ready {
        bound: Bound,
        name: FileLabel,
        image: Attachment,
    },
    /// No bytes: only the user clears it.
    Blocked(Blocked),
}

#[derive(Debug)]
struct Held {
    slot: SlotKey,
    id: AttachId,
    state: State,
}

/// The open file window, and the conversation it was opened for while that still exists.
#[derive(Debug)]
struct Picking {
    id: AttachId,
    slot: Option<SlotKey>,
    bound: Bound,
    /// Why no file it gives may be read. Kept once seen, though what changed may change back.
    gone: Option<Removed>,
}

/// What the file window answered.
#[derive(Clone, Copy)]
pub enum Picked<'a> {
    Cancelled,
    Failed,
    File(&'a Path),
}

/// How to seal a picked file, cancelled once its image is removed, replaced or no longer backed.
pub struct SealAsk {
    pub fit: Fit,
    pub cancel: SealCancel,
}

/// Why no image can be picked for the shown conversation now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoPick {
    Offline,
    /// One is still being prepared, here or in another conversation: a worker may take 512 MiB, so
    /// the app runs one at a time.
    Preparing,
    /// A screenshot could still capture the file window.
    Capturing,
    /// Its model isn't known yet, or not whether it takes an image.
    ModelUnknown,
    NoModel,
    TextOnly,
    /// The next message includes the screen, and one carries at most one picture.
    Screen,
}

/// What a press in a conversation is, decided once for the box and for a card's reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Plain,
    Attached,
    /// Nothing goes, and why.
    Kept(Text),
}

/// A chip as the view draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown<'a> {
    Preparing,
    Ready(&'a FileLabel),
    Blocked(Blocked),
}

/// The most bytes the ready images hold together: 24 of the largest a seal gives.
const HELD_CAP: usize = 48 * 1024 * 1024;

/// Every conversation's attached image: at most one each, and [`HELD_CAP`] in all.
#[derive(Debug, Default)]
pub struct Attachments {
    held: Vec<Held>,
    picking: Option<Picking>,
    next: u64,
    #[cfg(any(test, feature = "test-support"))]
    on: Option<bool>,
}

impl Attachments {
    /// Whether an image can be attached at all: the release's switch, where a sealing worker's
    /// memory can be capped.
    pub fn offered(&self) -> bool {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(on) = self.on {
            return on;
        }
        ATTACH_IMAGES && crate::platform::CAPS_WORKERS
    }

    /// Switched on whatever the release and the system say.
    #[cfg(any(test, feature = "test-support"))]
    pub fn offer_for_tests(&mut self) {
        self.on = Some(true);
    }

    /// Switched off whatever the release and the system say.
    #[cfg(any(test, feature = "test-support"))]
    pub fn refuse_for_tests(&mut self) {
        self.on = Some(false);
    }

    fn at(&self, slot: SlotKey) -> Option<&Held> {
        self.held.iter().find(|held| held.slot == slot)
    }

    fn mint(&mut self) -> AttachId {
        self.next += 1;
        AttachId(self.next)
    }

    /// Replaces what `slot` holds, whose bytes are wiped as they drop.
    fn put(&mut self, slot: SlotKey, id: AttachId, state: State) {
        self.held.retain(|held| held.slot != slot);
        self.held.push(Held { slot, id, state });
    }

    /// The chip `slot` shows, and the id its buttons carry.
    pub fn shown(&self, slot: SlotKey) -> Option<(AttachId, Shown<'_>)> {
        self.at(slot).map(|held| {
            let shown = match &held.state {
                State::Preparing { .. } => Shown::Preparing,
                State::Ready { name, .. } => Shown::Ready(name),
                State::Blocked(why) => Shown::Blocked(*why),
            };
            (held.id, shown)
        })
    }

    /// Whether a file window is open, for any conversation.
    pub fn picking(&self) -> bool {
        self.picking.is_some()
    }

    /// The conversation whose chip is `id`.
    pub fn slot_of(&self, id: AttachId) -> Option<SlotKey> {
        (self.held.iter().find(|held| held.id == id)).map(|held| held.slot)
    }

    /// Whether an image could be picked for the shown conversation now, and why not.
    pub fn pickable(&self, now: &Context) -> Result<(), NoPick> {
        if now.pair.is_none() {
            return Err(NoPick::Offline);
        }
        if (self.held.iter()).any(|held| matches!(held.state, State::Preparing { .. })) {
            return Err(NoPick::Preparing);
        }
        match now.to {
            Recipient::Unknown => Err(NoPick::ModelUnknown),
            Recipient::Missing => Err(NoPick::NoModel),
            Recipient::TextOnly => Err(NoPick::TextOnly),
            Recipient::Known(_) => Ok(()),
        }
    }

    /// Opens a file window for `slot`, pressed while its chip was `over`. None while another is
    /// open, for a chip that has changed since, or while no known model would get the image.
    pub fn pick(
        &mut self,
        slot: SlotKey,
        over: Option<AttachId>,
        now: &Context,
    ) -> Option<AttachId> {
        if self.picking.is_some()
            || now.shown != Some(slot)
            || self.at(slot).map(|held| held.id) != over
            || self.pickable(now).is_err()
        {
            return None;
        }
        let bound = Bound::new(now)?;
        let id = self.mint();
        self.picking = Some(Picking {
            id,
            slot: Some(slot),
            bound,
            gone: None,
        });
        Some(id)
    }

    /// The file window `id` answered. A file replaces the chip and is to be sealed as
    /// returned; one picked for a connection, account or model that changed meanwhile isn't read.
    pub fn picked(&mut self, id: AttachId, picked: Picked<'_>, now: &Context) -> Option<SealAsk> {
        let picking = self.picking.take_if(|picking| picking.id == id)?;
        let slot = picking.slot?;
        let bound = picking.bound;
        let stands = picking
            .gone
            .map_or_else(|| bound.stands(slot, now), Stands::No);
        let (state, ask) = match picked {
            Picked::Cancelled => return None,
            Picked::Failed => (State::Blocked(Blocked::Window), None),
            Picked::File(path) => match stands {
                Stands::No(why) => (State::Blocked(Blocked::Removed(why)), None),
                Stands::Yes | Stands::Unsure => {
                    let (fit, cancel) = (bound.fit(), SealCancel::new());
                    let preparing = State::Preparing {
                        bound,
                        name: FileLabel::of(path),
                        _sealing: Sealing(cancel.clone()),
                    };
                    (preparing, Some(SealAsk { fit, cancel }))
                }
            },
        };
        self.put(slot, id, state);
        ask
    }

    /// The seal of `id` ended. One for an image removed or replaced since is wiped here, and so is
    /// one past [`HELD_CAP`], which never costs a conversation the image it holds.
    pub fn sealed(&mut self, id: AttachId, result: Result<Attachment, SealError>) {
        let held_bytes: usize = (self.held.iter())
            .filter_map(|held| match &held.state {
                State::Ready { image, .. } => Some(image.jpeg().len()),
                State::Preparing { .. } | State::Blocked(_) => None,
            })
            .sum();
        let Some(held) = self.held.iter_mut().find(|held| held.id == id) else {
            return;
        };
        if let State::Preparing { bound, name, .. } = &held.state {
            held.state = match result {
                Ok(image) if held_bytes + image.jpeg().len() > HELD_CAP => {
                    State::Blocked(Blocked::Full)
                }
                Ok(image) => State::Ready {
                    bound: bound.clone(),
                    name: name.clone(),
                    image,
                },
                Err(why) => State::Blocked(Blocked::Refused(why)),
            };
        }
    }

    /// The chip's remove button or "Continue without it", pressed on `id`. False when `slot`'s chip
    /// is another one now.
    pub fn remove(&mut self, slot: SlotKey, id: AttachId) -> bool {
        let held = self.held.len();
        self.held.retain(|held| (held.slot, held.id) != (slot, id));
        self.held.len() != held
    }

    /// What a press in `slot` is now. None goes while its file window is open: whether an image goes
    /// with the words isn't decided yet.
    pub fn press(&self, slot: SlotKey, now: &Context) -> Press {
        if matches!(&self.picking, Some(picking) if picking.slot == Some(slot)) {
            return Press::Kept(Text::AttachPicking);
        }
        let Some(held) = self.at(slot) else {
            return Press::Plain;
        };
        match &held.state {
            State::Preparing { .. } => Press::Kept(Text::AttachNotReady),
            State::Ready { bound, .. } => match bound.stands(slot, now) {
                Stands::Yes => Press::Attached,
                Stands::Unsure => Press::Kept(Text::AttachNotReady),
                Stands::No(_) => Press::Kept(Text::AttachChoose),
            },
            State::Blocked(_) => Press::Kept(Text::AttachChoose),
        }
    }

    /// Hands `slot`'s image and who it goes to to the `write` that carries it, only while it stands.
    /// It leaves the conversation once `write` keeps it; one given back stays as it was.
    pub fn send<T, E>(
        &mut self,
        slot: SlotKey,
        now: &Context,
        write: impl FnOnce(ScreenRecipient, Attachment) -> Result<T, (E, Attachment)>,
    ) -> Option<Result<T, E>> {
        let at = self.held.iter().position(|held| {
            held.slot == slot
                && matches!(&held.state, State::Ready { bound, .. } if bound.stands(slot, now) == Stands::Yes)
        })?;
        let Held { id, state, .. } = self.held.swap_remove(at);
        let State::Ready { bound, name, image } = state else {
            unreachable!("only a ready image stands")
        };
        Some(write(bound.to.clone(), image).map_err(|(why, image)| {
            self.put(slot, id, State::Ready { bound, name, image });
            why
        }))
    }

    /// A send that took `slot`'s image brought its words back without it. An image attached since
    /// stays.
    pub fn came_back(&mut self, slot: SlotKey) {
        if self.at(slot).is_none() {
            let id = self.mint();
            self.put(
                slot,
                id,
                State::Blocked(Blocked::Removed(Removed::CameBack)),
            );
        }
    }

    /// Custody rekeyed a draft: its image goes with it.
    pub fn moved(&mut self, from: SlotKey, to: SlotKey) {
        for held in &mut self.held {
            if held.slot == from {
                held.slot = to;
            }
        }
        if let Some(picking) = &mut self.picking
            && picking.slot == Some(from)
        {
            picking.slot = Some(to);
        }
    }

    /// Once per settle: wipes what `now` no longer backs, spoils an open file window's pick likewise,
    /// and forgets a conversation `lives` says is gone. Returns the conversations whose image it
    /// wiped with a line.
    pub fn settle(&mut self, now: &Context, lives: impl Fn(SlotKey) -> bool) -> Vec<SlotKey> {
        self.held.retain(|held| lives(held.slot));
        if let Some(picking) = &mut self.picking {
            picking.slot = picking.slot.filter(|slot| lives(*slot));
            if let (Some(slot), None) = (picking.slot, picking.gone)
                && let Stands::No(why) = picking.bound.stands(slot, now)
            {
                picking.gone = Some(why);
            }
        }
        let mut wiped = Vec::new();
        for held in &mut self.held {
            let (State::Preparing { bound, .. } | State::Ready { bound, .. }) = &held.state else {
                continue;
            };
            if let Stands::No(why) = bound.stands(held.slot, now) {
                held.state = State::Blocked(Blocked::Removed(why));
                wiped.push(held.slot);
            }
        }
        wiped
    }
}

#[cfg(test)]
#[path = "pending_tests.rs"]
mod tests;
