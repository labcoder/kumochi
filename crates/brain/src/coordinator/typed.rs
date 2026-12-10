//! A typed turn that asks for the screen: the read that pins its recipient, and the one way its
//! picture goes onto a run.

use std::fmt;
use std::time::Instant;

use kumochi_protocol::message::{Content, ThreadId, TypedRelease};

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
/// and the sign-in each kind had when the turn came in.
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

impl RunScreen {
    /// A typed turn's picture, for the recipient its read pinned.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "C2 hands a typed turn its picture")
    )]
    pub(super) fn typed(key: TypedKey, screen: Screen, recipient: PictureRecipient) -> Self {
        Self {
            screen,
            origin: PictureOrigin::Typed(key),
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
    /// sign-in its kind had when the turn came in. `None` with no choice or no such sign-in.
    pub(crate) fn typed_recipient(&self, snapshot: &TypedSnapshot) -> Option<PictureRecipient> {
        let choice = snapshot.defaults.choice.as_ref()?;
        let route = self.route_for(snapshot.arrived, Some(choice)).ok()?;
        Some(PictureRecipient {
            route,
            model: choice.model.clone(),
        })
    }
}
