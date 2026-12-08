use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::{NSObject, ProtocolObject};
use objc2::{Message, msg_send};
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString};

use super::*;

const KEY: &str = "sk-ant-api03-test";

fn later() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

#[test]
fn the_bound_is_2048_raw_bytes_and_one_over_is_never_copied() {
    let exact = "é".repeat(MAX_KEY_CLIPBOARD_BYTES / 2);
    assert_eq!(
        decode(exact.as_bytes(), exact.len())
            .expect("fits")
            .as_str(),
        exact
    );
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
fn an_objective_c_exception_in_each_board_and_item_call_is_caught_in_the_shim() {
    let board = raising();
    assert_eq!(board.change_count(), Err(ClipboardRefusal::Unavailable));
    assert_eq!(board.sole_item().err(), Some(ClipboardRefusal::Unavailable));
    let item = raising().0;
    let mut copy = [0; MAX_KEY_CLIPBOARD_BYTES];
    assert_eq!(
        Native::utf8(&item, &mut copy),
        Err(ClipboardRefusal::Unavailable)
    );
    assert_eq!(board.text(&item), Err(ClipboardRefusal::Unavailable));
    assert_eq!(copy, [0; MAX_KEY_CLIPBOARD_BYTES], "nothing written");
}

#[test]
fn the_shim_copies_text_only_into_a_buffer_it_fits() {
    let twelve = item(b"twelve bytes", text_type());
    let mut copy = [0; 16];
    assert_eq!(Native::utf8(&twelve, &mut copy[..11]), Ok(Some(12)));
    assert_eq!(
        copy, [0; 16],
        "nothing copied past or into the short buffer"
    );
    assert_eq!(Native::utf8(&twelve, &mut copy[..12]), Ok(Some(12)));
    assert_eq!(
        (&copy[..12], &copy[12..]),
        (&b"twelve bytes"[..], &[0; 4][..])
    );
}

#[test]
fn an_item_without_text_answers_none() {
    let other = item(KEY.as_bytes(), &NSString::from_str("org.example.not-text"));
    let mut copy = [0; MAX_KEY_CLIPBOARD_BYTES];
    assert_eq!(Native::utf8(&other, &mut copy), Ok(None));
    assert_eq!(raising().text(&other), Err(ClipboardRefusal::Unavailable));
}

#[test]
fn an_items_text_is_bounded_before_it_is_decoded() {
    let exact = "é".repeat(MAX_KEY_CLIPBOARD_BYTES / 2);
    let fits = item(exact.as_bytes(), text_type());
    assert_eq!(raising().text(&fits).expect("fits").as_str(), exact);
    let over = item(format!("{exact}x").as_bytes(), text_type());
    assert_eq!(raising().text(&over), Err(ClipboardRefusal::TooLong));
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
