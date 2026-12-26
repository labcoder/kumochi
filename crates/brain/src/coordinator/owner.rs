//! The one owner of the core: no run, one live run, or a live run with a repeat admitting
//! behind it.
//!
//! Every gate, teardown and naming answer reads this one field through these accessors, so a
//! new owner state can't become a side slot that some gate doesn't know about.

use kumochi_protocol::message::{RunId, ThreadId};

use super::{Run, StoreOp};

/// The one owner of the core, and how often it changed.
pub(super) struct Owner {
    current: Current,
    generation: u64,
}

/// What owns the core.
#[expect(
    clippy::large_enum_variant,
    reason = "one owner per coordinator, and boxing would put a pointer chase on every run field access"
)]
pub(super) enum Current {
    /// Nothing owns the core: a turn, erase, preview or hold may start.
    Free,
    /// One run owns it.
    Live(Run),
    /// A repeat's begin is written and waits for the store. The live run, if any, keeps
    /// running and stays stoppable until the store answers; a refused repeat leaves it
    /// untouched.
    Admitting(Box<Admitting>),
}

/// A repeat waiting for the store, and the run that still owns the core meanwhile.
pub(super) struct Admitting {
    /// The run that still owns the core, until it ends.
    pub(super) live: Option<Run>,
    /// The repeat's turn.
    pub(super) repeat: Repeat,
}

/// A repeat whose begin is written but not answered.
pub(super) struct Repeat {
    /// The user's turn, answered if the store refuses it.
    pub(super) turn: u32,
    /// The thread the repeat goes to.
    pub(super) thread: ThreadId,
    /// The run the begin names; the run itself is built at promotion.
    pub(super) run: RunId,
    /// The begin, until an older outcome is written.
    pub(super) begin: Option<StoreOp>,
    /// The default it was sent under; `None` only until the input that started it is applied.
    pub(super) default: Option<crate::config::DefaultIntent>,
    /// As the built run's.
    pub(super) sent_on: Option<kumochi_protocol::message::ScreenRecipient>,
    /// The local server the begin was written with, which the built run keeps.
    pub(super) local: Option<super::store_op::LocalArrival>,
    /// The tag that server was ready under then; none while it was only saved.
    pub(super) local_ready: Option<crate::context::ConnectionTag>,
    /// The store has the begin.
    pub(super) stored: bool,
    /// Its thread was deleted, so the stored begin is answered and never built.
    pub(super) doomed: bool,
    /// The run it replaces, noted in the turn's thread once its outcome is written.
    pub(super) stopped: Option<(ThreadId, RunId)>,
}

impl Owner {
    /// No run owns the core.
    pub(super) const fn new() -> Self {
        Self {
            current: Current::Free,
            generation: 0,
        }
    }

    /// How many owner changes happened, so a watcher can notice one.
    pub(super) const fn generation(&self) -> u64 {
        self.generation
    }

    /// Takes a new owner state.
    pub(super) fn set(&mut self, current: Current) {
        self.current = current;
        self.generation += 1;
    }

    /// The live run, if any.
    pub(super) fn live(&self) -> Option<&Run> {
        self.current.live()
    }

    /// The live run, if any.
    pub(super) fn live_mut(&mut self) -> Option<&mut Run> {
        self.current.live_mut()
    }

    /// The repeat waiting for the store, if any.
    pub(super) fn repeat(&self) -> Option<&Repeat> {
        self.current.repeat()
    }

    /// The repeat waiting for the store, if any.
    pub(super) fn repeat_mut(&mut self) -> Option<&mut Repeat> {
        self.current.repeat_mut()
    }

    /// Every run the core owns, for walks that must reach each.
    pub(super) fn owned(&self) -> impl Iterator<Item = &Run> {
        self.current.owned()
    }

    /// Every run the core owns, for walks that must reach each.
    pub(super) fn owned_mut(&mut self) -> impl Iterator<Item = &mut Run> {
        self.current.owned_mut()
    }

    /// Whether anything owns the core.
    pub(super) fn occupied(&self) -> bool {
        self.current.occupied()
    }

    /// Takes the live run, leaving anything still waiting for the store.
    pub(super) fn take_live(&mut self) -> Option<Run> {
        let live = self.current.take_live();
        if live.is_some() {
            self.generation += 1;
        }
        live
    }

    /// Takes the waiting repeat and the run beside it, if any, leaving the core free.
    pub(super) fn take_repeat(&mut self) -> Option<(Option<Run>, Repeat)> {
        let taken = self.current.take_repeat();
        if taken.is_some() {
            self.generation += 1;
        }
        taken
    }

    /// Takes every run the core owns, for a teardown that must answer each.
    pub(super) fn take_all(&mut self) -> impl Iterator<Item = Run> {
        let mut live = self.current.take_live();
        if let Some(run) = &mut live {
            run.mcp_authority = None;
            self.generation += 1;
        }
        live.into_iter()
    }
}

impl Current {
    /// The live run, if any.
    fn live(&self) -> Option<&Run> {
        match self {
            Self::Free => None,
            Self::Live(run) => Some(run),
            Self::Admitting(admitting) => admitting.live.as_ref(),
        }
    }

    /// The live run, if any.
    fn live_mut(&mut self) -> Option<&mut Run> {
        match self {
            Self::Free => None,
            Self::Live(run) => Some(run),
            Self::Admitting(admitting) => admitting.live.as_mut(),
        }
    }

    /// The repeat waiting for the store, if any.
    fn repeat(&self) -> Option<&Repeat> {
        match self {
            Self::Admitting(admitting) => Some(&admitting.repeat),
            Self::Free | Self::Live(_) => None,
        }
    }

    /// The repeat waiting for the store, if any.
    fn repeat_mut(&mut self) -> Option<&mut Repeat> {
        match self {
            Self::Admitting(admitting) => Some(&mut admitting.repeat),
            Self::Free | Self::Live(_) => None,
        }
    }

    /// Every run the core owns, for walks that must reach each.
    fn owned(&self) -> impl Iterator<Item = &Run> {
        self.live().into_iter()
    }

    /// Every run the core owns, for walks that must reach each.
    fn owned_mut(&mut self) -> impl Iterator<Item = &mut Run> {
        self.live_mut().into_iter()
    }

    /// Whether anything owns the core.
    const fn occupied(&self) -> bool {
        !matches!(self, Self::Free)
    }

    /// Takes the live run, leaving anything still waiting for the store.
    fn take_live(&mut self) -> Option<Run> {
        match self {
            Self::Free => None,
            Self::Live(_) => match std::mem::replace(self, Self::Free) {
                Self::Live(run) => Some(run),
                Self::Free | Self::Admitting(_) => None,
            },
            Self::Admitting(admitting) => admitting.live.take(),
        }
    }

    /// Takes the waiting repeat and the run beside it, if any, leaving the core free.
    fn take_repeat(&mut self) -> Option<(Option<Run>, Repeat)> {
        match std::mem::replace(self, Self::Free) {
            Self::Admitting(admitting) => {
                let Admitting { live, repeat } = *admitting;
                Some((live, repeat))
            }
            other => {
                *self = other;
                None
            }
        }
    }
}
