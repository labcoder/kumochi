//! The check order every native key clipboard reader follows around its native calls.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use super::{ClipboardRefusal, KeyClipboardResult};

/// What a read asks of a clipboard: a native one, or a fake in tests.
pub(in crate::platform) trait Board {
    /// The clipboard's owner stamp: a change count or sequence number.
    type Count: PartialEq + Copy;
    type Item;

    fn change_count(&self) -> Result<Self::Count, ClipboardRefusal>;

    /// The board's one text item, `None` when it has no text or, on a board of several items,
    /// more than one.
    fn sole_item(&self) -> Result<Option<Self::Item>, ClipboardRefusal>;

    /// The item's text, copied and decoded within the key paste bound.
    fn text(&self, item: &Self::Item) -> KeyClipboardResult;
}

/// Gives the slot back when the read ends.
struct Slot<'a>(&'a AtomicBool);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Opens the board only once the slot is held and the attempt is live, and compares the owner
/// stamp before the item is asked for, before the item is asked for its text, and after that,
/// whatever it returned, so a new owner's data is never requested. The calls aren't atomic.
pub(in crate::platform) fn read_from<B: Board>(
    open: impl FnOnce() -> Result<B, ClipboardRefusal>,
    slot: &AtomicBool,
    expected: B::Count,
    deadline: Instant,
    is_current: impl Fn() -> bool,
) -> KeyClipboardResult {
    let live = || Instant::now() < deadline && is_current();
    if !live() || slot.swap(true, Ordering::Acquire) {
        return Err(ClipboardRefusal::Unavailable);
    }
    let _slot = Slot(slot);
    let board = open()?;
    let checked = || {
        if board.change_count()? != expected {
            return Err(ClipboardRefusal::Changed);
        }
        if live() {
            Ok(())
        } else {
            Err(ClipboardRefusal::Unavailable)
        }
    };
    checked()?;
    let item = board.sole_item()?.ok_or(ClipboardRefusal::Invalid)?;
    checked()?;
    let text = board.text(&item);
    checked()?;
    text
}

#[cfg(test)]
#[path = "board_tests.rs"]
mod tests;
