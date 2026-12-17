//! The one owner of the core: no run, or one live run.
//!
//! Every gate, teardown and naming answer reads this one field through these accessors, so a
//! new owner state can't become a side slot that some gate doesn't know about.

use super::Run;

/// The one owner of the core.
#[expect(
    clippy::large_enum_variant,
    reason = "one owner per coordinator, and boxing would put a pointer chase on every run field access"
)]
pub(super) enum Current {
    /// Nothing owns the core: a turn, erase, preview or hold may start.
    Free,
    /// One run owns it.
    Live(Run),
}

impl Current {
    /// The live run, if any.
    pub(super) fn live(&self) -> Option<&Run> {
        match self {
            Self::Free => None,
            Self::Live(run) => Some(run),
        }
    }

    /// The live run, if any.
    pub(super) fn live_mut(&mut self) -> Option<&mut Run> {
        match self {
            Self::Free => None,
            Self::Live(run) => Some(run),
        }
    }

    /// Every run the core owns, for walks that must reach each.
    pub(super) fn owned(&self) -> impl Iterator<Item = &Run> {
        self.live().into_iter()
    }

    /// Every run the core owns, for walks that must reach each.
    pub(super) fn owned_mut(&mut self) -> impl Iterator<Item = &mut Run> {
        self.live_mut().into_iter()
    }

    /// Whether anything owns the core.
    pub(super) fn occupied(&self) -> bool {
        !matches!(self, Self::Free)
    }

    /// Takes the live run, leaving anything still waiting for the store.
    pub(super) fn take_live(&mut self) -> Option<Run> {
        match std::mem::replace(self, Self::Free) {
            Self::Free => None,
            Self::Live(run) => Some(run),
        }
    }

    /// Takes every run the core owns, for a teardown that must answer each.
    pub(super) fn take_all(&mut self) -> impl Iterator<Item = Run> {
        let mut live = self.take_live();
        if let Some(run) = &mut live {
            run.mcp_authority = None;
        }
        live.into_iter()
    }
}
