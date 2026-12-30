//! The images waiting to go with a conversation's next typed message: which conversation, connection,
//! account and model they were attached for, and what each change to those does to them. Plain state,
//! no I/O; the pump keeps one beside `Custody`. How it works: `docs/development/custody.md`,
//! "Attached images".

use std::fmt;
use std::path::{Path, PathBuf};

use kumochi_protocol::constants::ATTACH_IMAGES;
use kumochi_protocol::message::{ConnectionKind, MAX_IMAGES, SavedChoice, ScreenRecipient};

use super::{Attachment, Fit, Refusal, SealCancel, SealError, Unread};
use crate::connections::Connections;
use crate::custody::SlotKey;
use crate::key_paste::SavedKey;
use crate::runs::{Choice, Runs};
use crate::settings::Settings;
use crate::strings::Text;

/// One attached image, or one state of a conversation's set, never reused: a press or a result that
/// names another one does nothing. A newer one is greater.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AttachId(u64);

/// Which model the shown conversation's next message goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recipient {
    /// Not answered yet, a write to it is unanswered, no catalog has arrived, its account is
    /// changing, or the brain hasn't said whether it takes an image.
    Unknown,
    Withdrawn,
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
        if !connections.settled(choice.connection) || !settings.has_catalog(choice.connection) {
            return Self::Unknown;
        }
        let listed = settings
            .model_choices()
            .any(|(route, model)| route == choice.connection && model.slug == choice.model);
        if !listed {
            return Self::Withdrawn;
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

/// What a conversation's images were attached for: one recipient for them all.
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
    Wait(Text),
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
            return Stands::Wait(Text::AttachNotReady);
        }
        match &now.to {
            Recipient::Unknown => Stands::Wait(Text::AttachNotReady),
            Recipient::Withdrawn => Stands::Wait(Text::ChatRepeatModelUnavailable),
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

/// Why a conversation's images are gone. Their words wait until the user chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removed {
    /// The conversation's model or an account changed.
    Changed,
    Reconnected,
    /// Their words came back from a send that took them.
    CameBack,
}

/// Why an image the user attached isn't there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// The file window couldn't open.
    Window,
    Refused(SealError),
    /// The images already held leave no room for it.
    Full,
    /// All of the conversation's, however many there were.
    Removed {
        why: Removed,
        several: bool,
    },
}

impl Blocked {
    /// The line the box shows until the user chooses another image or goes on without it.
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
            Self::Removed { why, several } => match (why, several) {
                (Removed::Changed, false) => Text::AttachRemovedChanged,
                (Removed::Changed, true) => Text::AttachSeveralRemovedChanged,
                (Removed::Reconnected, false) => Text::AttachRemovedReconnected,
                (Removed::Reconnected, true) => Text::AttachSeveralRemovedReconnected,
                (Removed::CameBack, false) => Text::AttachRemovedCameBack,
                (Removed::CameBack, true) => Text::AttachSeveralRemovedCameBack,
            },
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
    Preparing(#[expect(dead_code, reason = "dropping it cancels the seal")] Sealing),
    Ready(Attachment),
    /// No bytes: only the user clears it.
    Failed(Blocked),
}

#[derive(Debug)]
struct Image {
    id: AttachId,
    name: FileLabel,
    state: State,
}

#[derive(Debug)]
enum Set {
    /// In the order they were added, at least one.
    Images {
        bound: Bound,
        images: Vec<Image>,
        /// How many of the files last chosen were added, when not all fitted.
        cut: Option<usize>,
    },
    /// They're gone, and only the user clears the line that says so.
    Gone { why: Removed, several: bool },
}

#[derive(Debug)]
struct Held {
    slot: SlotKey,
    /// Changes as images come and go, and names the line that they're gone.
    stamp: AttachId,
    set: Set,
}

/// The open file window, and the conversation it was opened for while that still exists.
#[derive(Debug)]
struct Picking {
    id: AttachId,
    slot: Option<SlotKey>,
    /// The failed image its file replaces, if that is still there.
    over: Option<AttachId>,
    bound: Bound,
    /// Why no file it gives may be read. Kept once seen, though what changed may change back.
    gone: Option<Removed>,
}

/// What the file window answered.
#[derive(Clone, Copy)]
pub enum Picked<'a> {
    Cancelled,
    Failed,
    /// In the order the system gave them.
    Files(&'a [PathBuf]),
}

/// How to seal a picked file, cancelled once its image is removed, replaced or no longer backed.
pub struct SealAsk {
    pub id: AttachId,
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
    /// The conversation has [`MAX_IMAGES`].
    Full,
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

/// One image as the view draws it, or why it or all of them are gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown<'a> {
    Preparing(&'a FileLabel),
    Ready(&'a FileLabel),
    Blocked(Blocked, Option<&'a FileLabel>),
}

/// The most bytes the ready images hold together: 24 of the largest a seal gives.
const HELD_CAP: usize = 48 * 1024 * 1024;

/// Every conversation's attached images: at most [`MAX_IMAGES`] each, and [`HELD_CAP`] in all.
#[derive(Debug, Default)]
pub struct Attachments {
    held: Vec<Held>,
    picking: Option<Picking>,
    next: u64,
    /// Whether the newest send took several: a pair has one attached send at a time.
    sent_several: bool,
    #[cfg(any(test, feature = "test-support"))]
    on: Option<bool>,
}

impl Attachments {
    /// Whether this build offers attachments and admits a picture worker.
    pub fn offered(&self) -> bool {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(on) = self.on {
            return on;
        }
        ATTACH_IMAGES && crate::platform::picture_workers()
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
    fn put(&mut self, slot: SlotKey, stamp: AttachId, set: Set) {
        self.held.retain(|held| held.slot != slot);
        self.held.push(Held { slot, stamp, set });
    }

    /// What `slot` shows, in order, each with the id its buttons carry.
    pub fn shown(&self, slot: SlotKey) -> Vec<(AttachId, Shown<'_>)> {
        let Some(held) = self.at(slot) else {
            return Vec::new();
        };
        match &held.set {
            Set::Gone { why, several } => {
                let (why, several) = (*why, *several);
                vec![(
                    held.stamp,
                    Shown::Blocked(Blocked::Removed { why, several }, None),
                )]
            }
            Set::Images { images, .. } => images
                .iter()
                .map(|image| {
                    let shown = match &image.state {
                        State::Preparing(_) => Shown::Preparing(&image.name),
                        State::Ready(_) => Shown::Ready(&image.name),
                        State::Failed(why) => Shown::Blocked(*why, Some(&image.name)),
                    };
                    (image.id, shown)
                })
                .collect(),
        }
    }

    /// What `slot`'s images are now: another one once any came, went or was replaced.
    pub fn stamp(&self, slot: SlotKey) -> Option<AttachId> {
        self.at(slot).map(|held| held.stamp)
    }

    /// How many of the files last chosen for `slot` were added, when that was the most it could
    /// hold and not all. None once any image came or went since.
    pub fn cut(&self, slot: SlotKey) -> Option<usize> {
        match self.at(slot)?.set {
            Set::Images { cut, .. } => cut,
            Set::Gone { .. } => None,
        }
    }

    fn images(&self) -> impl Iterator<Item = &Image> {
        self.held.iter().flat_map(|held| match &held.set {
            Set::Images { images, .. } => images.as_slice(),
            Set::Gone { .. } => &[],
        })
    }

    /// Whether a file window is open, for any conversation.
    pub fn picking(&self) -> bool {
        self.picking.is_some()
    }

    /// How many images the open file window can add: the failed one it replaces leaves its place.
    pub fn room(&self) -> usize {
        let Some(picking) = &self.picking else {
            return 0;
        };
        match (picking.slot.and_then(|slot| self.at(slot))).map(|held| &held.set) {
            Some(Set::Images { images, .. }) => {
                let stay = images.iter().filter(|image| Some(image.id) != picking.over);
                MAX_IMAGES - stay.count()
            }
            Some(Set::Gone { .. }) | None => MAX_IMAGES,
        }
    }

    /// The conversation whose set the file window `id` last changed.
    pub fn slot_of(&self, id: AttachId) -> Option<SlotKey> {
        (self.held.iter().find(|held| held.stamp == id)).map(|held| held.slot)
    }

    /// Whether an image could be picked for the shown conversation now, and why not. A failed one
    /// leaves its place to the next.
    pub fn pickable(&self, now: &Context) -> Result<(), NoPick> {
        if now.pair.is_none() {
            return Err(NoPick::Offline);
        }
        if (self.images()).any(|image| matches!(image.state, State::Preparing(_))) {
            return Err(NoPick::Preparing);
        }
        match now.to {
            Recipient::Unknown | Recipient::Withdrawn => return Err(NoPick::ModelUnknown),
            Recipient::Missing => return Err(NoPick::NoModel),
            Recipient::TextOnly => return Err(NoPick::TextOnly),
            Recipient::Known(_) => {}
        }
        match now
            .shown
            .and_then(|slot| self.at(slot))
            .map(|held| &held.set)
        {
            Some(Set::Images { images, .. })
                if images.len() >= MAX_IMAGES
                    && !(images.iter()).any(|image| matches!(image.state, State::Failed(_))) =>
            {
                Err(NoPick::Full)
            }
            _ => Ok(()),
        }
    }

    /// Opens a file window for `slot`: to add images, or to replace the failed one or the line
    /// `over`. None while another is open, when `over` has changed since, or while no known model
    /// would get the image.
    pub fn pick(
        &mut self,
        slot: SlotKey,
        over: Option<AttachId>,
        now: &Context,
    ) -> Option<AttachId> {
        if self.picking.is_some() || now.shown != Some(slot) || self.pickable(now).is_err() {
            return None;
        }
        let mut bound = Bound::new(now)?;
        match self.at(slot).map(|held| (held.stamp, &held.set)) {
            Some((
                _,
                Set::Images {
                    bound: theirs,
                    images,
                    ..
                },
            )) => {
                let failed = |id| {
                    (images.iter())
                        .any(|image| image.id == id && matches!(image.state, State::Failed(_)))
                };
                if theirs.stands(slot, now) != Stands::Yes
                    || over.map_or(images.len() >= MAX_IMAGES, |id| !failed(id))
                {
                    return None;
                }
                // One recipient for them all.
                bound = theirs.clone();
            }
            Some((stamp, Set::Gone { .. })) if over == Some(stamp) => {}
            None if over.is_none() => {}
            _ => return None,
        }
        let id = self.mint();
        self.picking = Some(Picking {
            id,
            slot: Some(slot),
            over,
            bound,
            gone: None,
        });
        Some(id)
    }

    /// The file window `id` answered. Its files join the conversation's images as far as there is
    /// room, the first in the failed one's place, and are to be sealed as returned, in order and one
    /// at a time. Files picked for a connection, account or model that changed meanwhile aren't read.
    pub fn picked(&mut self, id: AttachId, picked: Picked<'_>, now: &Context) -> Vec<SealAsk> {
        let room = self.room();
        let Some(picking) = self.picking.take_if(|picking| picking.id == id) else {
            return Vec::new();
        };
        let Some(slot) = picking.slot else {
            return Vec::new();
        };
        let bound = picking.bound;
        let stands = picking
            .gone
            .map_or_else(|| bound.stands(slot, now), Stands::No);
        let fit = bound.fit();
        let mut asks = Vec::new();
        let cut = matches!(picked, Picked::Files(files) if files.len() > room).then_some(room);
        let added: Vec<Image> = match picked {
            Picked::Cancelled | Picked::Files([]) => return asks,
            Picked::Failed => {
                let state = State::Failed(Blocked::Window);
                let name = FileLabel(String::new());
                vec![Image { id, name, state }]
            }
            Picked::Files(files) => match stands {
                Stands::No(why) => {
                    let several = match self.at(slot).map(|held| &held.set) {
                        Some(Set::Gone { several, .. }) => *several,
                        held => held.is_some(),
                    };
                    self.put(slot, id, Set::Gone { why, several });
                    return asks;
                }
                Stands::Yes | Stands::Wait(_) => {
                    (files.iter().take(room).enumerate())
                        .map(|(at, path)| {
                            // The first is the window's own, whose id the set takes too.
                            let id = if at == 0 { id } else { self.mint() };
                            let cancel = SealCancel::new();
                            let state = State::Preparing(Sealing(cancel.clone()));
                            let name = FileLabel::of(path);
                            asks.push(SealAsk { id, fit, cancel });
                            Image { id, name, state }
                        })
                        .collect()
                }
            },
        };
        match self.held.iter_mut().find(|held| held.slot == slot) {
            Some(Held {
                stamp,
                set:
                    Set::Images {
                        images,
                        cut: before,
                        ..
                    },
                ..
            }) => {
                (*stamp, *before) = (id, cut);
                let mut added = added.into_iter();
                if let Some(failed) = (images.iter_mut()).find(|held| Some(held.id) == picking.over)
                    && let Some(first) = added.next()
                {
                    *failed = first;
                }
                images.extend(added);
            }
            _ => self.put(
                slot,
                id,
                Set::Images {
                    bound,
                    images: added,
                    cut,
                },
            ),
        }
        asks
    }

    /// The seal of `id` ended. One for an image removed or replaced since is wiped here, and so is
    /// one past [`HELD_CAP`], which never costs a conversation the images it holds.
    pub fn sealed(&mut self, id: AttachId, result: Result<Attachment, SealError>) {
        let held_bytes: usize = (self.images())
            .filter_map(|image| match &image.state {
                State::Ready(image) => Some(image.jpeg().len()),
                State::Preparing(_) | State::Failed(_) => None,
            })
            .sum();
        let image = (self.held.iter_mut())
            .filter_map(|held| match &mut held.set {
                Set::Images { images, .. } => Some(images),
                Set::Gone { .. } => None,
            })
            .flatten()
            .find(|image| image.id == id);
        if let Some(image) = image
            && matches!(image.state, State::Preparing(_))
        {
            image.state = match result {
                Ok(sealed) if held_bytes + sealed.jpeg().len() > HELD_CAP => {
                    State::Failed(Blocked::Full)
                }
                Ok(sealed) => State::Ready(sealed),
                Err(why) => State::Failed(Blocked::Refused(why)),
            };
        }
    }

    /// An image's remove button or "Continue without it", pressed on `id`: that image, or the line
    /// that all are gone. False when `slot` doesn't show it now.
    pub fn remove(&mut self, slot: SlotKey, id: AttachId) -> bool {
        let stamp = self.mint();
        let Some(at) = self.held.iter().position(|held| held.slot == slot) else {
            return false;
        };
        let held = &mut self.held[at];
        let (removed, empty) = match &mut held.set {
            Set::Gone { .. } => (held.stamp == id, held.stamp == id),
            Set::Images { images, cut, .. } => {
                let before = images.len();
                images.retain(|image| image.id != id);
                let removed = images.len() < before;
                if removed {
                    *cut = None;
                }
                (removed, images.is_empty())
            }
        };
        if removed {
            held.stamp = stamp;
        }
        if empty {
            self.held.remove(at);
        }
        removed
    }

    /// What a press in `slot` is now. None goes while its file window is open: whether an image goes
    /// with the words isn't decided yet. Images go all together or not at all.
    pub fn press(&self, slot: SlotKey, now: &Context) -> Press {
        if matches!(&self.picking, Some(picking) if picking.slot == Some(slot)) {
            return Press::Kept(Text::AttachPicking);
        }
        let Some(held) = self.at(slot) else {
            return Press::Plain;
        };
        let Set::Images { bound, images, .. } = &held.set else {
            return Press::Kept(Text::AttachChoose);
        };
        if (images.iter()).any(|image| matches!(image.state, State::Failed(_))) {
            return Press::Kept(Text::AttachChoose);
        }
        if (images.iter()).any(|image| matches!(image.state, State::Preparing(_))) {
            return Press::Kept(Text::AttachNotReady);
        }
        match bound.stands(slot, now) {
            Stands::Yes => Press::Attached,
            Stands::Wait(why) => Press::Kept(why),
            Stands::No(_) => Press::Kept(Text::AttachChoose),
        }
    }

    /// Hands all of `slot`'s images and who they go to to the `write` that carries them, only while
    /// they stand. They leave the conversation once `write` keeps them; given back, they stay as they
    /// were.
    pub fn send<T, E>(
        &mut self,
        slot: SlotKey,
        now: &Context,
        write: impl FnOnce(ScreenRecipient, Vec<Attachment>) -> Result<T, (E, Vec<Attachment>)>,
    ) -> Option<Result<T, E>> {
        if self.press(slot, now) != Press::Attached {
            return None;
        }
        let at = self.held.iter().position(|held| held.slot == slot)?;
        let Held { stamp, set, .. } = self.held.swap_remove(at);
        let Set::Images { bound, images, cut } = set else {
            unreachable!("only ready images go")
        };
        let (names, sealed): (Vec<_>, Vec<_>) = (images.into_iter())
            .filter_map(|image| match image.state {
                State::Ready(sealed) => Some(((image.id, image.name), sealed)),
                State::Preparing(_) | State::Failed(_) => None,
            })
            .unzip();
        let several = sealed.len() > 1;
        let sent = write(bound.to.clone(), sealed).map_err(|(why, back)| {
            let images = (names.into_iter().zip(back))
                .map(|((id, name), sealed)| Image {
                    id,
                    name,
                    state: State::Ready(sealed),
                })
                .collect();
            let set = Set::Images { bound, images, cut };
            self.held.push(Held { slot, stamp, set });
            why
        });
        if sent.is_ok() {
            self.sent_several = several;
        }
        Some(sent)
    }

    /// A send that took `slot`'s images brought its words back without them. One attached since
    /// stays.
    pub fn came_back(&mut self, slot: SlotKey) {
        if self.at(slot).is_none() {
            let (why, several) = (Removed::CameBack, self.sent_several);
            let stamp = self.mint();
            self.put(slot, stamp, Set::Gone { why, several });
        }
    }

    /// Custody rekeyed a draft: its images go with it.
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
    /// and forgets a conversation `lives` says is gone. Returns the conversations whose images
    /// it wiped with a line.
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
            let Set::Images { bound, images, .. } = &held.set else {
                continue;
            };
            if let Stands::No(why) = bound.stands(held.slot, now) {
                let several = images.len() > 1;
                self.next += 1;
                held.stamp = AttachId(self.next);
                held.set = Set::Gone { why, several };
                wiped.push(held.slot);
            }
        }
        wiped
    }
}

#[cfg(test)]
#[path = "pending_tests.rs"]
mod tests;
