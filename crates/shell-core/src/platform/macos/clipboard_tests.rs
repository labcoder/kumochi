use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::time::Duration;

use super::*;

unsafe extern "C" {
    fn kumochi_kp_test_object(object: *mut *mut c_void) -> i32;
    fn kumochi_kp_test_board(board: *mut *mut c_void) -> i32;
    fn kumochi_kp_test_put(board: *mut c_void, bytes: *const u8, len: usize, items: usize) -> i32;
    fn kumochi_kp_test_forget(board: *mut c_void) -> i32;
}

const KEY: &str = "sk-ant-api03-test";

/// A scripted pasteboard: each change-count read takes the next count, the last one repeating.
struct Fake {
    counts: RefCell<VecDeque<isize>>,
    items: Result<usize, ClipboardRefusal>,
    text: Option<Vec<u8>>,
    asked: RefCell<Vec<&'static str>>,
    after_text: Cell<bool>,
}

impl Fake {
    fn holding(text: &[u8]) -> Self {
        Self {
            counts: RefCell::new(VecDeque::from([7])),
            items: Ok(1),
            text: Some(text.to_vec()),
            asked: RefCell::new(Vec::new()),
            after_text: Cell::new(false),
        }
    }

    fn counts(self, counts: &[isize]) -> Self {
        *self.counts.borrow_mut() = counts.iter().copied().collect();
        self
    }

    fn asked(&self) -> Vec<&'static str> {
        self.asked.borrow().clone()
    }
}

impl Board for Fake {
    type Item = ();

    fn change_count(&self) -> Result<isize, ClipboardRefusal> {
        self.asked.borrow_mut().push("count");
        let mut counts = self.counts.borrow_mut();
        let count = *counts.front().expect("a scripted count");
        if counts.len() > 1 {
            counts.pop_front();
        }
        Ok(count)
    }

    fn sole_item(&self) -> Result<Option<()>, ClipboardRefusal> {
        self.asked.borrow_mut().push("items");
        self.items.map(|count| (count == 1).then_some(()))
    }

    fn utf8(&self, (): &(), into: &mut [u8]) -> Result<Option<usize>, ClipboardRefusal> {
        self.asked.borrow_mut().push("text");
        self.after_text.set(true);
        Ok(self.text.as_ref().map(|text| {
            if let Some(room) = into.get_mut(..text.len()) {
                room.copy_from_slice(text);
            }
            text.len()
        }))
    }
}

fn read_fake(fake: &Fake) -> KeyClipboardResult {
    let slot = AtomicBool::new(false);
    read_from(|| Ok(fake), &slot, 7, later(), || true)
}

fn later() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

#[test]
fn the_one_items_text_is_read_after_three_unchanged_counts() {
    let fake = Fake::holding(KEY.as_bytes());
    assert_eq!(read_fake(&fake).expect("the key").as_str(), KEY);
    assert_eq!(
        fake.asked(),
        ["count", "items", "count", "text", "count"],
        "each count compared before its request and after the text"
    );
}

#[test]
fn a_new_owner_before_the_items_are_asked_for_is_never_asked() {
    let fake = Fake::holding(KEY.as_bytes()).counts(&[8]);
    assert_eq!(read_fake(&fake), Err(ClipboardRefusal::Changed));
    assert_eq!(fake.asked(), ["count"]);
}

#[test]
fn a_new_owner_before_the_text_is_asked_for_is_never_asked() {
    let fake = Fake::holding(KEY.as_bytes()).counts(&[7, 8]);
    assert_eq!(read_fake(&fake), Err(ClipboardRefusal::Changed));
    assert_eq!(fake.asked(), ["count", "items", "count"]);
}

#[test]
fn a_new_owner_after_the_read_refuses_it_even_when_it_found_no_text() {
    for text in [Some(KEY.as_bytes().to_vec()), None] {
        let mut fake = Fake::holding(b"").counts(&[7, 7, 8]);
        fake.text = text;
        assert_eq!(read_fake(&fake), Err(ClipboardRefusal::Changed));
    }
}

#[test]
fn any_item_count_but_one_is_invalid_and_no_items_is_unavailable() {
    for (items, refusal) in [
        (Ok(0), ClipboardRefusal::Invalid),
        (Ok(2), ClipboardRefusal::Invalid),
        (
            Err(ClipboardRefusal::Unavailable),
            ClipboardRefusal::Unavailable,
        ),
    ] {
        let mut fake = Fake::holding(KEY.as_bytes());
        fake.items = items;
        assert_eq!(read_fake(&fake), Err(refusal), "{items:?}");
        assert!(!fake.asked().contains(&"text"), "no text is asked for");
    }
}

#[test]
fn an_item_with_no_text_is_unavailable() {
    let mut fake = Fake::holding(b"");
    fake.text = None;
    assert_eq!(read_fake(&fake), Err(ClipboardRefusal::Unavailable));
}

#[test]
fn a_spent_deadline_or_stale_row_opens_no_board() {
    let fake = Fake::holding(KEY.as_bytes());
    let slot = AtomicBool::new(false);
    let opened = Cell::new(false);
    let open = || {
        opened.set(true);
        Ok(&fake)
    };
    assert_eq!(
        read_from(open, &slot, 7, Instant::now(), || true),
        Err(ClipboardRefusal::Unavailable)
    );
    let open = || {
        opened.set(true);
        Ok(&fake)
    };
    assert_eq!(
        read_from(open, &slot, 7, later(), || false),
        Err(ClipboardRefusal::Unavailable)
    );
    assert!(!opened.get(), "no board opened");
}

#[test]
fn a_row_gone_during_the_read_refuses_its_text() {
    let fake = Fake::holding(KEY.as_bytes());
    let slot = AtomicBool::new(false);
    let current = || !fake.after_text.get();
    assert_eq!(
        read_from(|| Ok(&fake), &slot, 7, later(), current),
        Err(ClipboardRefusal::Unavailable)
    );
    assert_eq!(fake.asked(), ["count", "items", "count", "text", "count"]);
}

#[test]
fn a_second_read_while_one_is_in_flight_is_unavailable_and_the_slot_frees_after() {
    let fake = Fake::holding(KEY.as_bytes());
    let slot = AtomicBool::new(true);
    assert_eq!(
        read_from(|| Ok(&fake), &slot, 7, later(), || true),
        Err(ClipboardRefusal::Unavailable)
    );
    assert_eq!(fake.asked(), Vec::<&str>::new(), "nothing asked");
    slot.store(false, Ordering::Release);
    let (calls, held) = (Cell::new(0), Cell::new(true));
    let current = || {
        calls.set(calls.get() + 1);
        if calls.get() > 1 {
            held.set(held.get() && slot.load(Ordering::Acquire));
        }
        true
    };
    assert_eq!(
        read_from(|| Ok(&fake), &slot, 7, later(), current)
            .expect("the key")
            .as_str(),
        KEY
    );
    assert!(held.get(), "the slot is held throughout the read");
    assert!(!slot.load(Ordering::Acquire), "the slot is given back");
}

#[test]
fn the_bound_is_2048_raw_bytes_and_one_over_is_never_copied() {
    let exact = "é".repeat(MAX_KEY_CLIPBOARD_BYTES / 2);
    let fake = Fake::holding(exact.as_bytes());
    assert_eq!(read_fake(&fake).expect("fits").as_str(), exact);
    let over = format!("{exact}x");
    let fake = Fake::holding(over.as_bytes());
    assert_eq!(read_fake(&fake), Err(ClipboardRefusal::TooLong));
    let mut copy = [0; MAX_KEY_CLIPBOARD_BYTES];
    assert_eq!(
        decode(&copy, MAX_KEY_CLIPBOARD_BYTES + 1),
        Err(ClipboardRefusal::TooLong)
    );
    copy[0] = b'x';
    assert_eq!(decode(&copy, 1).expect("one byte").as_str(), "x");
}

#[test]
fn empty_nul_and_malformed_utf8_are_invalid() {
    let surrogate = [0xED, 0xA0, 0x80];
    let cases: [&[u8]; 5] = [b"", b"sk\0ant", &[0xFF, 0x61], &surrogate, &[0xE2, 0x82]];
    for bytes in cases {
        let mut copy = [0; MAX_KEY_CLIPBOARD_BYTES];
        copy[..bytes.len()].copy_from_slice(bytes);
        assert_eq!(
            decode(&copy, bytes.len()),
            Err(ClipboardRefusal::Invalid),
            "{bytes:?}"
        );
    }
}

/// A plain object, which raises for every pasteboard selector, as a board.
fn raising() -> Native {
    let mut object = ptr::null_mut();
    // SAFETY: `object` is writable; the shim sets a new object at +1.
    let status = unsafe { kumochi_kp_test_object(&raw mut object) };
    Native(Owned::take(status, object).expect("a test object"))
}

#[test]
fn an_objective_c_exception_in_each_call_is_caught_in_the_shim() {
    let board = raising();
    assert_eq!(board.change_count(), Err(ClipboardRefusal::Unavailable));
    assert_eq!(board.sole_item().err(), Some(ClipboardRefusal::Unavailable));
    let item = raising().0;
    let mut copy = [0; MAX_KEY_CLIPBOARD_BYTES];
    assert_eq!(
        board.utf8(&item, &mut copy),
        Err(ClipboardRefusal::Unavailable)
    );
    assert_eq!(copy, [0; MAX_KEY_CLIPBOARD_BYTES], "nothing written");
}

/// A private pasteboard holding `items` copies of `text`, forgotten when dropped.
struct Private(Native);

impl Private {
    fn holding(text: &[u8], items: usize) -> Self {
        let mut board = ptr::null_mut();
        // SAFETY: `board` is writable; the shim sets a private pasteboard at +1.
        let status = unsafe { kumochi_kp_test_board(&raw mut board) };
        let private = Self(Native(Owned::take(status, board).expect("a private board")));
        private.put(text, items);
        private
    }

    fn put(&self, text: &[u8], items: usize) {
        // SAFETY: the board is live and owned here, and `text` is readable for its length.
        let status =
            unsafe { kumochi_kp_test_put(self.0.0.0.as_ptr(), text.as_ptr(), text.len(), items) };
        assert_eq!(status, OK, "the private board was written");
    }

    fn read(&self, expected: isize) -> KeyClipboardResult {
        let slot = AtomicBool::new(false);
        read_from(|| Ok(&self.0), &slot, expected, later(), || true)
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        // SAFETY: the board is live and owned here; this ends it for every process.
        let _forgotten = unsafe { kumochi_kp_test_forget(self.0.0.0.as_ptr()) };
    }
}

impl<B: Board> Board for &B {
    type Item = B::Item;

    fn change_count(&self) -> Result<isize, ClipboardRefusal> {
        (**self).change_count()
    }

    fn sole_item(&self) -> Result<Option<B::Item>, ClipboardRefusal> {
        (**self).sole_item()
    }

    fn utf8(&self, item: &B::Item, into: &mut [u8]) -> Result<Option<usize>, ClipboardRefusal> {
        (**self).utf8(item, into)
    }
}

#[test]
#[ignore = "uses a private AppKit pasteboard; run in the owner's Shelby session: cargo test -p kumochi-shell-core --lib platform::macos::clipboard::tests::native_ -- --ignored --test-threads=1"]
fn native_a_private_boards_one_item_reads_exactly_and_a_change_refuses() {
    let board = Private::holding(KEY.as_bytes(), 1);
    let count = board.0.change_count().expect("a count");
    assert_eq!(board.read(count).expect("the key").as_str(), KEY);
    board.put(KEY.as_bytes(), 1);
    assert_eq!(board.read(count), Err(ClipboardRefusal::Changed));
}

#[test]
#[ignore = "uses a private AppKit pasteboard; run in the owner's Shelby session: cargo test -p kumochi-shell-core --lib platform::macos::clipboard::tests::native_ -- --ignored --test-threads=1"]
fn native_two_items_are_invalid_and_no_text_type_is_unavailable() {
    let board = Private::holding(KEY.as_bytes(), 2);
    let count = board.0.change_count().expect("a count");
    assert_eq!(board.read(count), Err(ClipboardRefusal::Invalid));
    board.put(KEY.as_bytes(), 0);
    let count = board.0.change_count().expect("a count");
    assert_eq!(board.read(count), Err(ClipboardRefusal::Unavailable));
}

#[test]
#[ignore = "uses a private AppKit pasteboard; run in the owner's Shelby session: cargo test -p kumochi-shell-core --lib platform::macos::clipboard::tests::native_ -- --ignored --test-threads=1"]
fn native_text_over_2048_bytes_is_too_long() {
    let over = "x".repeat(MAX_KEY_CLIPBOARD_BYTES + 1);
    let board = Private::holding(over.as_bytes(), 1);
    let count = board.0.change_count().expect("a count");
    assert_eq!(board.read(count), Err(ClipboardRefusal::TooLong));
}
