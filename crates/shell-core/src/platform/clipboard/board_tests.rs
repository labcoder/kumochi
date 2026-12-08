use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::time::Duration;

use zeroize::Zeroizing;

use super::*;

const KEY: &str = "sk-ant-api03-test";

/// A scripted clipboard: each owner-stamp read takes the next count, the last one repeating.
struct Fake {
    counts: RefCell<VecDeque<u32>>,
    items: Result<usize, ClipboardRefusal>,
    text: KeyClipboardResult,
    asked: RefCell<Vec<&'static str>>,
    after_text: Cell<bool>,
}

impl Fake {
    fn holding(text: &str) -> Self {
        Self {
            counts: RefCell::new(VecDeque::from([7])),
            items: Ok(1),
            text: Ok(Zeroizing::new(text.to_owned())),
            asked: RefCell::new(Vec::new()),
            after_text: Cell::new(false),
        }
    }

    fn counts(self, counts: &[u32]) -> Self {
        *self.counts.borrow_mut() = counts.iter().copied().collect();
        self
    }

    fn asked(&self) -> Vec<&'static str> {
        self.asked.borrow().clone()
    }
}

impl Board for &Fake {
    type Count = u32;
    type Item = ();

    fn change_count(&self) -> Result<u32, ClipboardRefusal> {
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

    fn text(&self, (): &()) -> KeyClipboardResult {
        self.asked.borrow_mut().push("text");
        self.after_text.set(true);
        self.text.clone()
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
fn the_one_items_text_is_read_while_the_owner_is_unchanged() {
    let fake = Fake::holding(KEY);
    assert_eq!(read_fake(&fake).expect("the key").as_str(), KEY);
    assert_eq!(
        fake.asked(),
        ["count", "items", "count", "text", "count"],
        "a stamp check around each native call"
    );
}

#[test]
fn a_new_owner_before_the_items_are_asked_for_is_never_asked() {
    let fake = Fake::holding(KEY).counts(&[8]);
    assert_eq!(read_fake(&fake), Err(ClipboardRefusal::Changed));
    assert!(
        !fake.asked().contains(&"items"),
        "the items weren't asked for"
    );
}

#[test]
fn a_new_owner_before_the_text_is_asked_for_is_never_asked() {
    let fake = Fake::holding(KEY).counts(&[7, 8]);
    assert_eq!(read_fake(&fake), Err(ClipboardRefusal::Changed));
    assert!(!fake.asked().contains(&"text"), "the text wasn't asked for");
}

#[test]
fn a_new_owner_after_the_read_refuses_it_whatever_the_read_returned() {
    for text in [
        Ok(Zeroizing::new(KEY.to_owned())),
        Err(ClipboardRefusal::Unavailable),
        Err(ClipboardRefusal::TooLong),
    ] {
        let mut fake = Fake::holding("").counts(&[7, 7, 8]);
        fake.text = text;
        assert_eq!(read_fake(&fake), Err(ClipboardRefusal::Changed));
    }
}

#[test]
fn the_texts_own_refusal_stands_while_the_owner_is_unchanged() {
    for refusal in [
        ClipboardRefusal::Invalid,
        ClipboardRefusal::TooLong,
        ClipboardRefusal::Unavailable,
    ] {
        let mut fake = Fake::holding("");
        fake.text = Err(refusal);
        assert_eq!(read_fake(&fake), Err(refusal));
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
        let mut fake = Fake::holding(KEY);
        fake.items = items;
        assert_eq!(read_fake(&fake), Err(refusal), "{items:?}");
        assert!(!fake.asked().contains(&"text"), "no text is asked for");
    }
}

#[test]
fn a_spent_deadline_or_stale_row_opens_no_board() {
    let fake = Fake::holding(KEY);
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
    assert!(!slot.load(Ordering::Acquire), "no slot taken");
}

#[test]
fn a_board_that_wont_open_is_refused_and_frees_the_slot() {
    let slot = AtomicBool::new(false);
    assert_eq!(
        read_from(
            || Err::<&Fake, _>(ClipboardRefusal::Unavailable),
            &slot,
            7,
            later(),
            || true
        ),
        Err(ClipboardRefusal::Unavailable)
    );
    assert!(!slot.load(Ordering::Acquire), "the slot is given back");
}

#[test]
fn a_row_gone_during_the_read_refuses_its_text() {
    let fake = Fake::holding(KEY);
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
    let fake = Fake::holding(KEY);
    let slot = AtomicBool::new(true);
    assert_eq!(
        read_from(|| Ok(&fake), &slot, 7, later(), || true),
        Err(ClipboardRefusal::Unavailable)
    );
    assert_eq!(fake.asked(), Vec::<&str>::new(), "nothing asked");
    assert!(
        slot.load(Ordering::Acquire),
        "the holder's slot stays taken"
    );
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
fn a_row_gone_before_the_text_is_asked_for_is_never_asked() {
    let fake = Fake::holding(KEY);
    let slot = AtomicBool::new(false);
    let current = || !fake.asked().contains(&"items");
    assert_eq!(
        read_from(|| Ok(&fake), &slot, 7, later(), current),
        Err(ClipboardRefusal::Unavailable)
    );
    assert!(!fake.asked().contains(&"text"), "the text wasn't asked for");
}

#[test]
fn a_new_owner_outranks_a_gone_row() {
    let fake = Fake::holding(KEY).counts(&[8]);
    let slot = AtomicBool::new(false);
    let opened = Cell::new(false);
    let current = || !opened.replace(true);
    assert_eq!(
        read_from(|| Ok(&fake), &slot, 7, later(), current),
        Err(ClipboardRefusal::Changed)
    );
}
