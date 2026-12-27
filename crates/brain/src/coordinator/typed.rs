//! A typed turn that asks for the screen: the read that pins its recipient, and its picture
//! frozen to that recipient.

use std::fmt;
use std::time::Instant;

use kumochi_protocol::message::{Content, ScreenRecipient, ThreadId, TypedRelease};

use super::availability::Arrived;
use super::hold::{PictureOrigin, RunScreen, TypedKey};
use super::{Coordinator, StoreOp};
use crate::context::{PictureRecipient, RunSnapshot, Screen};
use crate::recall::control::{Control, READ_TIME};
use crate::store::Generation;

/// A typed turn that asked for the screen, with the shell's covered release. `Debug` prints
/// neither its words nor its stamps and pointer.
#[derive(Clone, PartialEq, Eq)]
pub struct TypedTurn {
    pub(crate) turn: u32,
    pub(crate) thread: Option<ThreadId>,
    pub(crate) text: Content,
    pub(crate) release: Box<TypedRelease>,
    /// The cloud model the user sent words for a local one on to.
    pub(crate) sent_on: Option<ScreenRecipient>,
}

impl fmt::Debug for TypedTurn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedTurn")
            .field("turn", &self.turn)
            .field("thread", &self.thread)
            .field("release", &self.release)
            .finish_non_exhaustive()
    }
}

/// What a typed screen turn's thread answers on, read as a hold's is: its choice, or the default,
/// and the sign-in each kind had when the read was asked.
#[derive(Clone, PartialEq, Eq)]
pub struct TypedSnapshot {
    pub(crate) key: TypedKey,
    pub(crate) thread: Option<ThreadId>,
    pub(crate) generation: Option<Generation>,
    pub(crate) defaults: RunSnapshot,
    pub(crate) arrived: Arrived,
}

impl fmt::Debug for TypedSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedSnapshot")
            .field("key", &self.key)
            .field("thread", &self.thread)
            .field("generation", &self.generation)
            .field("connection", &self.defaults.connection)
            .field("arrived", &self.arrived)
            .finish_non_exhaustive()
    }
}

/// Where a typed turn's picture came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picked {
    /// The screen, captured when the user sent the turn.
    Screen,
    /// A file the user attached to the turn.
    File,
}

/// A typed turn whose picture is ready: its read, its words, the picture, where it came from, and
/// the recipient the read pinned. `Debug` prints neither the words nor the picture, only what it
/// holds.
#[derive(Clone)]
pub struct TypedPicture {
    pub(crate) snapshot: TypedSnapshot,
    pub(crate) text: Content,
    pub(crate) screen: Screen,
    pub(crate) recipient: PictureRecipient,
    pub(crate) picked: Picked,
    /// The cloud model the user sent words for a local one on to.
    pub(crate) sent_on: Option<ScreenRecipient>,
}

impl fmt::Debug for TypedPicture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedPicture")
            .field("snapshot", &self.snapshot)
            .field("screen", &self.screen.held())
            .field("picked", &self.picked)
            .finish_non_exhaustive()
    }
}

/// Equal reads, words, recipients and kinds of picture; the image bytes aren't compared.
impl PartialEq for TypedPicture {
    fn eq(&self, other: &Self) -> bool {
        self.snapshot == other.snapshot
            && self.text == other.text
            && self.recipient == other.recipient
            && self.picked == other.picked
            && self.sent_on == other.sent_on
            && self.screen.held() == other.screen.held()
    }
}

/// A typed screen turn's read, ordered after previously accepted store writes.
#[derive(Clone, Debug)]
pub struct TypedRead {
    pub(crate) control: Control,
    pub(crate) snapshot: TypedSnapshot,
}

impl PartialEq for TypedRead {
    fn eq(&self, other: &Self) -> bool {
        self.snapshot == other.snapshot
    }
}
impl Eq for TypedRead {}

#[cfg(test)]
impl Picked {
    /// Where a test's `screen` came from, by its kind.
    pub(super) fn of(screen: &Screen) -> Self {
        if matches!(screen, Screen::Images(_)) {
            Self::File
        } else {
            Self::Screen
        }
    }
}

impl RunScreen {
    /// A typed turn's picture from where it was `picked`, for the recipient its read pinned.
    pub(super) fn picked(
        key: TypedKey,
        picked: Picked,
        screen: Screen,
        recipient: PictureRecipient,
    ) -> Self {
        Self {
            screen,
            origin: match picked {
                Picked::Screen => PictureOrigin::Typed(key),
                Picked::File => PictureOrigin::Attached(key),
            },
            route: recipient.route,
            model: Some(recipient.model),
            told: false,
        }
    }
}

impl Coordinator {
    /// The read that pins typed turn `key`'s thread to its choice, or `None` when no kind has a
    /// sign-in or the thread is being deleted.
    pub(crate) fn prepare_typed(
        &self,
        key: TypedKey,
        thread: Option<ThreadId>,
        mut defaults: RunSnapshot,
    ) -> Option<StoreOp> {
        let arrived = self.arrived_now();
        if arrived.is_empty() || thread.is_some_and(|thread| self.deleting_thread(thread)) {
            return None;
        }
        defaults.connection = arrived.replay(defaults.choice.as_ref());
        Some(StoreOp::ReadTyped(TypedRead {
            control: Control::new(Instant::now() + READ_TIME),
            snapshot: TypedSnapshot {
                key,
                thread,
                generation: None,
                defaults,
                arrived,
            },
        }))
    }

    /// The one recipient a typed turn's picture may go to: its read choice's model on the
    /// sign-in its kind had when the read was asked. `None` with no choice or no such sign-in.
    pub(crate) fn typed_recipient(&self, snapshot: &TypedSnapshot) -> Option<PictureRecipient> {
        let choice = snapshot.defaults.choice.as_ref()?;
        let route = self.route_for(&snapshot.arrived, Some(choice)).ok()?;
        Some(PictureRecipient {
            route,
            model: choice.model.clone(),
        })
    }
}
