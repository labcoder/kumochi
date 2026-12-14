//! One conversation's draft: its generation, its writer, the words parked while no editor is
//! mounted, its one unsent item, and the claims that say where sent words come home.

use std::fmt;
use std::mem;

use kumochi_protocol::message::{Content, RunId, ThreadId};

use super::{EditorId, Gen, Kind, SlotKey, Source, Write};

/// Why words came back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    NotSent,
    /// The pair closed before the brain answered; it may have kept the turn.
    DeliveryUnknown,
}

/// How a named run ended, as the pump classifies its terminal state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    /// Refused before the brain kept the turn (`UNKEPT`): a New thread was never made.
    Unkept,
    /// A sign-in failure before answering (`RECONNECT`); the turn may already be stored.
    SignIn,
    /// Any other end: the run, or its Retry, owns what follows.
    Other,
}

/// Text-free: the text is in `Runs`' ledger under the same pair and turn.
#[derive(Clone, Copy, Debug)]
pub(super) struct Claim {
    pub(super) slot: SlotKey,
    pub(super) pair: u64,
    pub(super) turn: u32,
    pub(super) target: Option<ThreadId>,
    /// The generation the send left the slot at; words refill the field only while it stands.
    pub(super) spent: Gen,
    pub(super) kind: Kind,
    pub(super) run: Option<RunId>,
}

#[cfg_attr(test, derive(Clone))]
pub(super) struct Unsent {
    pub(super) words: Content,
    pub(super) why: Why,
}

/// A conditional write in flight: the generation it mints, the exact source it needs, and
/// whether it carries the unsent item, which stays reserved until the editor takes it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pending {
    generation: Gen,
    cond: Source,
    carries: bool,
}

#[cfg_attr(test, derive(Clone))]
pub(super) struct Slot {
    pub(super) key: SlotKey,
    pub(super) generation: Gen,
    /// The most edits an event at `generation` has counted; an event with fewer is older.
    seen: u32,
    pub(super) writer: Option<EditorId>,
    /// An editor whose entry waits for the writer's final snapshot.
    pub(super) next: Option<EditorId>,
    pub(super) parked: Content,
    pub(super) unsent: Option<Unsent>,
    offer: Option<Pending>,
}

impl fmt::Debug for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slot")
            .field("key", &self.key)
            .field("generation", &self.generation)
            .field("writer", &self.writer)
            .field("parked_len", &self.parked.len())
            .field(
                "unsent",
                &self
                    .unsent
                    .as_ref()
                    .map(|item| (item.why, item.words.len())),
            )
            .field("offer", &self.offer)
            .finish_non_exhaustive()
    }
}

impl Slot {
    pub(super) fn new(key: SlotKey, generation: Gen) -> Self {
        Self {
            key,
            generation,
            seen: 0,
            writer: None,
            next: None,
            parked: Content::default(),
            unsent: None,
            offer: None,
        }
    }

    pub(super) fn take(&mut self, editor: EditorId) -> Write {
        Write {
            editor,
            generation: self.generation,
            if_at: None,
            words: mem::take(&mut self.parked),
        }
    }

    /// Whether `source` is current, settling an outstanding write against it: an event at the
    /// write's generation means it was applied; one at the old generation from anywhere but its
    /// exact source means it was declined. An event at exactly that source is moot, since the
    /// write replaces the field it was made in.
    pub(super) fn current(&mut self, source: Source) -> bool {
        if let Some(offer) = self.offer {
            if offer.generation == source.basis {
                self.adopt(offer.generation);
                self.offer = None;
                if offer.carries {
                    self.unsent = None;
                }
            } else if offer.cond == source {
                return false;
            } else if source.basis == self.generation && source.edits >= self.seen {
                self.offer = None;
            }
        }
        let current = source.basis == self.generation && source.edits >= self.seen;
        if current {
            self.seen = source.edits;
        }
        current
    }

    fn adopt(&mut self, generation: Gen) {
        self.generation = generation;
        self.seen = 0;
    }

    pub(super) fn leave(&mut self, source: Source, words: Content, fresh: Gen) -> Option<Write> {
        if self.next == Some(source.editor) {
            self.next = None;
            return None;
        }
        if self.writer != Some(source.editor) {
            return None;
        }
        self.writer = None;
        match self.offer.filter(|offer| offer.cond == source) {
            Some(offer) => {
                self.adopt(offer.generation);
                self.offer = None;
                self.parked = match self.unsent.take().filter(|_| offer.carries) {
                    Some(item) => join(item.words, &words),
                    None => Content::default(),
                };
            }
            None if self.current(source) => {
                self.parked = words;
                if source.edits > 0 {
                    self.adopt(fresh);
                }
            }
            None => {}
        }
        self.offer = self
            .offer
            .filter(|offer| offer.cond.editor != source.editor);
        let next = self.next.take()?;
        self.writer = Some(next);
        Some(self.take(next))
    }

    /// Spends the generation a send was pressed at, returning the write that empties its field.
    /// Canned words were never the field's, so they spend nothing.
    pub(super) fn spend(&mut self, source: Source, kind: Kind, fresh: Gen) -> Option<Write> {
        if kind == Kind::Canned {
            return None;
        }
        let clear = Pending {
            generation: fresh,
            cond: source,
            carries: false,
        };
        Some(self.offer(clear, Content::default()))
    }

    fn offer(&mut self, pending: Pending, words: Content) -> Write {
        self.offer = Some(pending);
        Write {
            editor: pending.cond.editor,
            generation: pending.generation,
            if_at: Some(pending.cond),
            words,
        }
    }

    fn carrying(&mut self, cond: Source, words: Content, generation: Gen) -> Write {
        let carries = true;
        self.offer(
            Pending {
                generation,
                cond,
                carries,
            },
            words,
        )
    }

    /// Words come home: into the field only at the untouched spent generation, else as the
    /// slot's one unsent item, which nothing evicts.
    pub(super) fn home(
        &mut self,
        spent: Gen,
        why: Why,
        words: Content,
        fresh: Gen,
    ) -> Option<Write> {
        if self.unsent.is_none() && self.offer.is_none() && self.generation == spent {
            let Some(editor) = self.writer else {
                self.parked = words;
                self.adopt(fresh);
                return None;
            };
            let cond = Source {
                editor,
                basis: spent,
                edits: 0,
            };
            self.unsent = Some(Unsent {
                words: words.clone(),
                why,
            });
            return Some(self.carrying(cond, words, fresh));
        }
        self.unsent = Some(match self.unsent.take() {
            Some(item) => Unsent {
                words: join(item.words, &words),
                why: item.why,
            },
            None => Unsent { words, why },
        });
        None
    }

    pub(super) fn restore(&mut self, source: Source, field: &str, fresh: Gen) -> Option<Write> {
        let words = join(self.unsent.as_ref()?.words.clone(), field);
        Some(self.carrying(source, words, fresh))
    }

    pub(super) fn stands(&self, write: &Write) -> bool {
        self.writer == Some(write.editor)
            && match write.if_at {
                Some(_) => self
                    .offer
                    .is_some_and(|offer| offer.generation == write.generation),
                None => self.generation == write.generation,
            }
    }

    /// A clear or erase: the item and any write carrying it are gone.
    pub(super) fn drop_unsent(&mut self) {
        self.unsent = None;
        self.offer = self.offer.filter(|offer| !offer.carries);
    }
}

/// The unsent words first, then a blank line, then what the field holds.
fn join(mut unsent: Content, field: &str) -> Content {
    if !field.is_empty() {
        unsent.push_str("\n\n");
        unsent.push_str(field);
    }
    unsent
}
