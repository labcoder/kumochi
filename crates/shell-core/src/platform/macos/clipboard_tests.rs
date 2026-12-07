use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::{NSObject, ProtocolObject};
use objc2::{Message, msg_send};
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString};

use super::*;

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
}

#[test]
fn a_new_owner_before_the_items_are_asked_for_is_never_asked() {
    let fake = Fake::holding(KEY.as_bytes()).counts(&[8]);
    assert_eq!(read_fake(&fake), Err(ClipboardRefusal::Changed));
    assert!(
        !fake.asked().contains(&"items"),
        "the items weren't asked for"
    );
}

#[test]
fn a_new_owner_before_the_text_is_asked_for_is_never_asked() {
    let fake = Fake::holding(KEY.as_bytes()).counts(&[7, 8]);
    assert_eq!(read_fake(&fake), Err(ClipboardRefusal::Changed));
    assert!(!fake.asked().contains(&"text"), "the text wasn't asked for");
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
fn any_item_count_but_one_is_invalid_and_a_failed_items_call_is_unavailable() {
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
    assert!(
        fake.asked().contains(&"text"),
        "refused after the text was read"
    );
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
    let cases: [&[u8]; 6] = [
        b"",
        b"sk\0ant",
        &[0xFF, 0x61],
        &surrogate,
        &[0xE2, 0x82],
        &[0xC0, 0x80],
    ];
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

/// Hands a test object over under the shim's rule: at +1, given back when `Owned` drops.
fn owned<T: Message>(object: Retained<T>) -> Owned {
    Owned(NonNull::new(Retained::into_raw(object).cast()).expect("an object"))
}

/// A plain object as a board: every pasteboard selector sent to it raises.
fn raising() -> Native {
    Native(owned(NSObject::new()))
}

/// A pasteboard item on no pasteboard, holding `data` as `kind`.
fn item(data: &[u8], kind: &NSString) -> Owned {
    let item = NSPasteboardItem::new();
    assert!(item.setData_forType(&NSData::with_bytes(data), kind));
    owned(item)
}

fn text_type() -> &'static NSString {
    // SAFETY: AppKit's constant, initialized before any code runs and never written.
    unsafe { NSPasteboardTypeString }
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

#[test]
fn the_shim_copies_text_only_into_a_buffer_it_fits() {
    let native = raising();
    let twelve = item(b"twelve bytes", text_type());
    let mut copy = [0; 16];
    assert_eq!(native.utf8(&twelve, &mut copy[..4]), Ok(Some(12)));
    assert_eq!(
        copy, [0; 16],
        "nothing copied past or into the short buffer"
    );
    assert_eq!(native.utf8(&twelve, &mut copy[..12]), Ok(Some(12)));
    assert_eq!(
        (&copy[..12], &copy[12..]),
        (&b"twelve bytes"[..], &[0; 4][..])
    );
}

#[test]
fn an_item_without_text_answers_none() {
    let other = item(KEY.as_bytes(), &NSString::from_str("org.example.not-text"));
    let mut copy = [0; MAX_KEY_CLIPBOARD_BYTES];
    assert_eq!(raising().utf8(&other, &mut copy), Ok(None));
}

/// A private pasteboard, never the user's clipboard, ended for every process when dropped.
struct Private(Retained<NSPasteboard>);

impl Private {
    fn holding(text: &[u8], items: usize) -> Self {
        let board = Self(NSPasteboard::pasteboardWithUniqueName());
        board.put(text, items);
        board
    }

    /// `items` items holding `text`, or with 0 one item holding it as another type.
    fn put(&self, text: &[u8], items: usize) {
        let other = NSString::from_str("org.example.not-text");
        let kind = if items == 0 { &other } else { text_type() };
        let written: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = (0..items.max(1))
            .map(|_| {
                let item = NSPasteboardItem::new();
                assert!(item.setData_forType(&NSData::with_bytes(text), kind));
                ProtocolObject::from_retained(item)
            })
            .collect();
        self.0.clearContents();
        assert!(self.0.writeObjects(&NSArray::from_retained_slice(&written)));
    }

    fn native(&self) -> Native {
        Native(owned(self.0.retain()))
    }

    fn read(&self, expected: isize) -> KeyClipboardResult {
        let slot = AtomicBool::new(false);
        read_from(|| Ok(self.native()), &slot, expected, later(), || true)
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        // SAFETY: `releaseGlobally` takes no arguments and returns nothing; the board is live.
        let () = unsafe { msg_send![&*self.0, releaseGlobally] };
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

const NATIVE: &str = "needs a logged-in macOS session's pasteboard server; private boards only: \
    cargo test -p kumochi-shell-core --lib platform::macos::clipboard::tests::native_ -- --ignored --test-threads=1";

#[test]
#[ignore = "needs a logged-in macOS session's pasteboard server; private boards only: cargo test -p kumochi-shell-core --lib platform::macos::clipboard::tests::native_ -- --ignored --test-threads=1"]
fn native_a_private_boards_one_item_reads_exactly_and_a_change_refuses() {
    let board = Private::holding(KEY.as_bytes(), 1);
    let count = board.native().change_count().expect("a count");
    assert_eq!(board.read(count).expect("the key").as_str(), KEY);
    board.put(KEY.as_bytes(), 1);
    assert_eq!(board.read(count), Err(ClipboardRefusal::Changed));
}

#[test]
#[ignore = "needs a logged-in macOS session's pasteboard server; private boards only: cargo test -p kumochi-shell-core --lib platform::macos::clipboard::tests::native_ -- --ignored --test-threads=1"]
fn native_two_items_are_invalid_and_no_text_type_is_unavailable() {
    let board = Private::holding(KEY.as_bytes(), 2);
    let count = board.native().change_count().expect("a count");
    assert_eq!(board.read(count), Err(ClipboardRefusal::Invalid));
    board.put(KEY.as_bytes(), 0);
    let count = board.native().change_count().expect("a count");
    assert_eq!(board.read(count), Err(ClipboardRefusal::Unavailable));
}

#[test]
#[ignore = "needs a logged-in macOS session's pasteboard server; private boards only: cargo test -p kumochi-shell-core --lib platform::macos::clipboard::tests::native_ -- --ignored --test-threads=1"]
fn native_text_over_2048_bytes_is_too_long() {
    let over = "x".repeat(MAX_KEY_CLIPBOARD_BYTES + 1);
    let board = Private::holding(over.as_bytes(), 1);
    let count = board.native().change_count().expect("a count");
    assert_eq!(board.read(count), Err(ClipboardRefusal::TooLong));
}
