//! The typing panel's one claim of the keyboard per opening, shared by every platform: which
//! opening the UI thread serves, whether its claim is ready, in progress, tried or confirmed, and
//! what it took. Each platform keeps its own UI-thread slot and does its OS work in the closures.
//!
//! A slot is only ever read and written whole, never borrowed across a closure, so a serve or a
//! stop made inside a claim or a give-back sees the claim in progress and waits.

use std::cell::Cell;

use crate::platform::shell::{TypingAsk, TypingEvent};

/// Where the opening's one claim is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Claim {
    #[default]
    Ready,
    /// The platform is taking the keyboard, or giving it back.
    Claiming,
    Tried,
    FieldConfirmed,
}

/// The opening the UI thread serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Serving<H, X> {
    pub(crate) opening: u64,
    pub(crate) claim: Claim,
    /// What the claim took, once the platform read it back.
    pub(crate) held: Option<H>,
    /// What only one platform keeps per opening.
    pub(crate) extra: X,
}

impl<H, X: Default> Default for Serving<H, X> {
    fn default() -> Self {
        Self {
            opening: 0,
            claim: Claim::Ready,
            held: None,
            extra: X::default(),
        }
    }
}

pub(crate) type Slot<H, X> = Cell<Option<Serving<H, X>>>;

/// The serving for `opening`, if it's the one served.
pub(crate) fn served<H: Copy, X: Copy>(slot: &Slot<H, X>, opening: u64) -> Option<Serving<H, X>> {
    slot.get().filter(|s| s.opening == opening)
}

/// Serves `opening` from now with `extra`, unless the dock is `busy` or the last opening is
/// claiming or still holds what it took; whether it does.
pub(crate) fn serve<H: Copy, X: Copy>(
    slot: &Slot<H, X>,
    opening: u64,
    busy: impl FnOnce() -> bool,
    extra: X,
) -> bool {
    if busy()
        || slot
            .get()
            .is_some_and(|s| s.claim == Claim::Claiming || s.held.is_some())
    {
        return false;
    }
    slot.set(Some(Serving {
        opening,
        claim: Claim::Ready,
        held: None,
        extra,
    }));
    true
}

/// Claims the keyboard for `opening`, once: `Activated` when `take` reads back what it took,
/// else `Refused`. `Shown`, nothing new, for another opening or one already tried, and `None`
/// while the dock is `busy`. What `take` changes in the slot is kept.
pub(crate) fn claim<H: Copy, X: Copy>(
    slot: &Slot<H, X>,
    opening: u64,
    busy: impl FnOnce() -> bool,
    take: impl FnOnce() -> Option<H>,
) -> Option<TypingEvent> {
    if busy() {
        return None;
    }
    let Some(serving) = served(slot, opening).filter(|s| s.claim == Claim::Ready) else {
        return Some(TypingEvent::Shown(opening));
    };
    slot.set(Some(Serving {
        claim: Claim::Claiming,
        ..serving
    }));
    let held = take();
    if let Some(serving) = served(slot, opening) {
        slot.set(Some(Serving {
            claim: Claim::Tried,
            held,
            ..serving
        }));
    }
    Some(if held.is_some() {
        TypingEvent::Activated(opening)
    } else {
        TypingEvent::Refused(opening)
    })
}

/// Confirms the field once, while what the claim for `opening` took still `holds`.
pub(crate) fn confirm<H: Copy, X: Copy>(
    slot: &Slot<H, X>,
    opening: u64,
    holds: impl FnOnce(H) -> bool,
) -> bool {
    let Some((serving, held)) = served(slot, opening)
        .filter(|s| s.claim == Claim::Tried)
        .and_then(|s| Some((s, s.held?)))
    else {
        return false;
    };
    if !holds(held) {
        return false;
    }
    slot.set(Some(Serving {
        claim: Claim::FieldConfirmed,
        ..serving
    }));
    true
}

/// Stops serving the hide's opening, calling `give_back` first with what the claim took when the
/// hide restores: `Some(true)` then, `Some(false)` for another opening or ask, `None` while the
/// dock is `busy` or the claim is in progress.
pub(crate) fn stop<H: Copy, X: Copy>(
    slot: &Slot<H, X>,
    ask: &TypingAsk,
    busy: impl FnOnce() -> bool,
    give_back: impl FnOnce(H),
) -> Option<bool> {
    if busy() {
        return None;
    }
    let TypingAsk::Hide { opening, restore } = *ask else {
        return Some(false);
    };
    let Some(serving) = served(slot, opening) else {
        return Some(false);
    };
    if serving.claim == Claim::Claiming {
        return None;
    }
    if restore && let Some(held) = serving.held {
        slot.set(Some(Serving {
            claim: Claim::Claiming,
            ..serving
        }));
        give_back(held);
    }
    slot.set(None);
    Some(true)
}

#[cfg(test)]
#[path = "serving/tests.rs"]
mod tests;
