//! The macOS reader for the Accounts key row: on an explicit paste and off the UI thread, the
//! UTF-8 text of the general pasteboard's one item, never another type, and never a write.
//! Only the `key-paste-acceptance` build routes `KeyClipboardRead` here until the signed paste
//! checks admit the row.
//!
//! Every `AppKit` call goes through `clipboard.m`, which catches an Objective-C exception before it
//! reaches a Rust frame, where the release profile's `panic = "abort"` would end the process.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use zeroize::Zeroizing;

use super::super::clipboard::{ClipboardRefusal, KeyClipboardResult, MAX_KEY_CLIPBOARD_BYTES};

const OK: i32 = 0;
const NIL: i32 = 1;

unsafe extern "C" {
    fn kumochi_kp_general(board: *mut *mut c_void) -> i32;
    fn kumochi_kp_release(object: *mut c_void);
    fn kumochi_kp_change_count(board: *mut c_void, count: *mut isize) -> i32;
    fn kumochi_kp_items(board: *mut c_void, count: *mut usize, item: *mut *mut c_void) -> i32;
    fn kumochi_kp_utf8(item: *mut c_void, buf: *mut u8, cap: usize, len: *mut usize) -> i32;
}

/// One native read at a time, held until the shim returns, even past the deadline.
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// The general pasteboard's change count, sampled at the paste action.
pub(in crate::platform) fn capture() -> Result<isize, ClipboardRefusal> {
    Native::general()?.change_count()
}

/// The paste's text, if the pasteboard's owner is still the one [`capture`] saw.
pub(in crate::platform) fn read(
    expected: isize,
    deadline: Instant,
    is_current: impl Fn() -> bool,
) -> KeyClipboardResult {
    read_from(Native::general, &IN_FLIGHT, expected, deadline, is_current)
}

/// What a read asks of a pasteboard: the native one, or a fake in tests.
trait Board {
    type Item;

    fn change_count(&self) -> Result<isize, ClipboardRefusal>;

    /// The board's item when it holds exactly one, `None` for any other count.
    fn sole_item(&self) -> Result<Option<Self::Item>, ClipboardRefusal>;

    /// The item's UTF-8 text length, its bytes in `into` when they fit; `None` for no text.
    fn utf8(&self, item: &Self::Item, into: &mut [u8]) -> Result<Option<usize>, ClipboardRefusal>;
}

/// Gives the slot back when the read ends.
struct Slot<'a>(&'a AtomicBool);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Opens the board only once the slot is held and the attempt is live, and compares the change
/// count before the items are asked for, before the item is asked for its text, and after that,
/// whatever it returned, so a new owner's data is never requested. The calls aren't atomic.
fn read_from<B: Board>(
    open: impl FnOnce() -> Result<B, ClipboardRefusal>,
    slot: &AtomicBool,
    expected: isize,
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
    // shortcut: only Kumochi's copy is bounded and wiped; AppKit holds the provider's whole data
    // first and frees it unwiped, and no API caps or wipes it. Upgrade if a hard process-memory
    // bound is ever required.
    let mut copy = Zeroizing::new(vec![0; MAX_KEY_CLIPBOARD_BYTES]);
    let read = board.utf8(&item, &mut copy);
    checked()?;
    let len = read?.ok_or(ClipboardRefusal::Unavailable)?;
    decode(&copy, len)
}

/// Strict UTF-8, bounded to 2,048 raw bytes before any trim, with no NUL.
fn decode(copy: &[u8], len: usize) -> KeyClipboardResult {
    let bytes = copy.get(..len).ok_or(ClipboardRefusal::TooLong)?;
    if bytes.is_empty() || bytes.contains(&0) {
        return Err(ClipboardRefusal::Invalid);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ClipboardRefusal::Invalid)?;
    let mut owned = Zeroizing::new(String::with_capacity(len));
    owned.push_str(text);
    Ok(owned)
}

/// An Objective-C object the shim handed over at +1; dropping it gives that +1 back.
struct Owned(NonNull<c_void>);

impl Owned {
    /// Takes whatever `object` the shim left, so nothing leaks, and keeps it only on success.
    fn take(status: i32, object: *mut c_void) -> Result<Self, ClipboardRefusal> {
        let owned = NonNull::new(object).map(Self);
        match owned {
            Some(owned) if status == OK => Ok(owned),
            _ => Err(ClipboardRefusal::Unavailable),
        }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the shim handed this object over at +1, and this is the one release of it.
        unsafe { kumochi_kp_release(self.0.as_ptr()) };
    }
}

/// A pasteboard behind the shim: the general one in the product.
struct Native(Owned);

impl Native {
    fn general() -> Result<Self, ClipboardRefusal> {
        let mut board = ptr::null_mut();
        // SAFETY: `board` is writable; the shim leaves it null or sets an object at +1.
        let status = unsafe { kumochi_kp_general(&raw mut board) };
        Owned::take(status, board).map(Self)
    }
}

impl Board for Native {
    type Item = Owned;

    fn change_count(&self) -> Result<isize, ClipboardRefusal> {
        let mut count = 0;
        // SAFETY: the board is a live Objective-C object held here at +1, and `count` is writable; any
        // exception, a wrong class's included, is caught in the shim.
        let status = unsafe { kumochi_kp_change_count(self.0.0.as_ptr(), &raw mut count) };
        if status == OK {
            Ok(count)
        } else {
            Err(ClipboardRefusal::Unavailable)
        }
    }

    fn sole_item(&self) -> Result<Option<Owned>, ClipboardRefusal> {
        let mut count = 0;
        let mut item = ptr::null_mut();
        // SAFETY: the board is a live Objective-C object held here at +1; both outputs are writable,
        // the shim sets `item` at +1 only when the board holds exactly one, and catches any
        // exception, a wrong class's included.
        let status = unsafe { kumochi_kp_items(self.0.0.as_ptr(), &raw mut count, &raw mut item) };
        if count != 1 {
            drop(NonNull::new(item).map(Owned));
            return if status == OK {
                Ok(None)
            } else {
                Err(ClipboardRefusal::Unavailable)
            };
        }
        Owned::take(status, item).map(Some)
    }

    fn utf8(&self, item: &Owned, into: &mut [u8]) -> Result<Option<usize>, ClipboardRefusal> {
        let mut len = 0;
        // SAFETY: the item is a live Objective-C object `item` holds at +1; `into` is writable for its
        // whole length, which the shim never exceeds, and `len` is writable; any exception, a wrong
        // class's included, is caught in the shim.
        let status = unsafe {
            kumochi_kp_utf8(item.0.as_ptr(), into.as_mut_ptr(), into.len(), &raw mut len)
        };
        match status {
            OK => Ok(Some(len)),
            NIL => Ok(None),
            _ => Err(ClipboardRefusal::Unavailable),
        }
    }
}

#[cfg(test)]
#[path = "clipboard_tests.rs"]
mod tests;
