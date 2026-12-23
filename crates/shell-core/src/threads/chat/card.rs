//! The card under a chat's list that says why Kumo can't answer now, with the move that fixes it.

use kumochi_protocol::message::{HistoryFailure, HistoryFailureCause, PageEventKind};

use super::Tail;
use crate::threads::Threads;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Card {
    /// Nothing is connected that could answer.
    NoModel,
    /// The newest turn failed on the `ChatGPT` plan's usage limit, and no model was picked since.
    /// `pick` while the box's picker picks this chat's model, so its pick lands on this page.
    PlanUsedUp { pick: bool },
}

/// Whether anything connected could answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Connected {
    /// Something is, or may be once its state arrives.
    #[default]
    Something,
    /// Every engine reads not set up, and no catalog lists a model.
    Nothing,
}

/// What the card reads beside the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CardFacts {
    pub connected: Connected,
    /// An answer is live in the conversation.
    pub live: bool,
    /// The box's picker picks this conversation's model: Kumo's chat, whose pick is the default
    /// and leaves its model change on this page.
    pub picks: bool,
}

/// The card a chat shows: `NoModel` while nothing could answer, else `PlanUsedUp` while no answer
/// is live and the page, read at its newest end, ends on a turn the plan's limit failed: a later
/// turn or model change takes it away, and a reload shows it again from the stored cause.
#[must_use]
pub fn card(threads: &Threads, facts: CardFacts) -> Option<Card> {
    if facts.connected == Connected::Nothing {
        return Some(Card::NoModel);
    }
    if facts.live || threads.chat_tail() != Tail::Newest {
        return None;
    }
    let newest = threads.events.iter().find(|event| {
        matches!(
            event.kind,
            PageEventKind::User
                | PageEventKind::HeldTurn { .. }
                | PageEventKind::FailedUser
                | PageEventKind::FailedHeldTurn { .. }
                | PageEventKind::ConnectionFailed { .. }
                | PageEventKind::Repeated { .. }
                | PageEventKind::FailedLocal { .. }
                | PageEventKind::ModelChanged { .. }
        )
    })?;
    matches!(
        newest.kind,
        PageEventKind::ConnectionFailed {
            failure: HistoryFailure {
                cause: HistoryFailureCause::ChatGptUsageLimit,
                ..
            },
            ..
        }
    )
    .then_some(Card::PlanUsedUp { pick: facts.picks })
}
