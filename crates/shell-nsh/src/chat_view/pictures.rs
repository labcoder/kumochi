//! The pictures of one conversation's SVG diagrams: which are drawn, which stay code, and the one
//! drawing out. A picture previews its source, which is always a press away; nothing here is
//! written down, and the conversation's end drops it all.

use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use kumochi_shell_core::svg_check::check;
use kumochi_shell_core::svg_draw::{
    Cancel, DrawError, Fit, MAX_PIXELS, Picture, SvgWorker, TIME, draw_in_worker, worker_exe,
};
use kumochi_shell_core::threads::chat::RowKey;
use nsh_core::element::{ImageSrc, Owner, Signal, Stored, signal, spawn, stored};

use crate::platform::shell::chat::Stretch;

/// The most pictures kept, and the most bytes of pixels they hold between them.
const MOST: usize = 8;
const MOST_BYTES: u32 = 32 * 1024 * 1024;
/// What one drawing may add.
const LARGEST: u32 = MAX_PIXELS * 4;
/// How often a drawing looks again for the worker's slot, which one just ended can still hold.
const SLOT_LOOK: Duration = Duration::from_millis(50);
/// The drawings in a row that may find the slot taken, each after waiting [`TIME`] for it. Then
/// every diagram not yet drawn stays code while the conversation is open.
const BUSY_TRIES: u8 = 3;

/// What became of a drawing.
pub(super) enum Drawn {
    Picture(Shown),
    /// It stays code while the conversation is open.
    Refused,
    /// Nothing was learned: it was cancelled, or an earlier worker still hadn't exited.
    Unknown,
}

/// Draws an SVG's source, off the UI thread.
pub(super) type Draw = Arc<dyn Fn(&str, Fit, &Cancel) -> Drawn + Send + Sync>;

/// A picture ready to show.
#[derive(Clone, PartialEq)]
pub(super) struct Shown {
    pub(super) image: ImageSrc,
    /// Its size in the display's pixels.
    pub(super) size: [u32; 2],
    /// The title the SVG gives itself.
    pub(super) title: Option<String>,
}

impl Shown {
    fn new(picture: Picture, title: Option<String>) -> Self {
        let size @ [width, height] = picture.size();
        Self {
            image: ImageSrc::rgba(width, height, picture.into_rgba()),
            size,
            title,
        }
    }
}

/// A drawn source at one size.
struct Kept {
    source: Arc<str>,
    fit: Fit,
    shown: Shown,
    /// When it was drawn, and when a card last showed it, by [`Store::tick`].
    drawn: u64,
    used: u64,
}

/// A mounted card, and the size it wants once it is laid out.
struct Card {
    id: u64,
    source: Arc<str>,
    fit: Option<Fit>,
}

/// A diagram's place: its answer, and how many of the answer's come before it.
pub(super) type Place = (RowKey, usize);

struct Store {
    draw: Option<Draw>,
    /// Bumped by every change a card shows or waits for.
    changed: Signal<u64>,
    /// Outlives the card that asked, as the drawing does.
    owner: Owner,
    kept: Vec<Kept>,
    cards: Vec<Card>,
    /// Sources that stay code, by hash.
    refused: HashSet<u64>,
    /// The diagrams the person turned back to code.
    read: HashSet<Place>,
    hasher: RandomState,
    /// The stretch of the conversation all this is from, and how many came before it, since the
    /// same thread can be read again.
    stretch: Stretch,
    turns: u64,
    running: Option<Cancel>,
    /// Drawings in a row that found the worker's slot taken.
    busy: u8,
    /// A card found no room.
    starved: bool,
    clock: u64,
}

impl Store {
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn drawn(&self, source: &str, fit: Fit) -> bool {
        self.kept
            .iter()
            .any(|kept| kept.fit == fit && *kept.source == *source)
    }

    fn settled(&self, source: &str, fit: Fit) -> bool {
        self.busy >= BUSY_TRIES
            || self.refused.contains(&self.hasher.hash_one(source))
            || self.drawn(source, fit)
    }
}

/// Which picture a card shows: the one at its size, or the last drawn at another.
fn face(kept: &[Kept], source: &str, fit: Option<Fit>) -> Option<usize> {
    kept.iter()
        .enumerate()
        .filter(|(_, kept)| *kept.source == *source)
        .max_by_key(|(_, kept)| (Some(kept.fit) == fit, kept.drawn))
        .map(|(at, _)| at)
}

/// Drops the pictures used longest ago that no card shows until one more fits.
fn room(kept: &mut Vec<Kept>, cards: &[Card]) -> bool {
    loop {
        let bytes: u32 = kept.iter().map(|kept| bytes_of(kept.shown.size)).sum();
        if kept.len() < MOST && bytes + LARGEST <= MOST_BYTES {
            return true;
        }
        let faces: Vec<_> = cards
            .iter()
            .filter_map(|card| face(kept, &card.source, card.fit))
            .collect();
        let oldest = kept
            .iter()
            .enumerate()
            .filter(|(at, _)| !faces.contains(at))
            .min_by_key(|(_, kept)| kept.used)
            .map(|(at, _)| at);
        let Some(oldest) = oldest else {
            return false;
        };
        kept.swap_remove(oldest);
    }
}

/// The bytes a picture's pixels take; `Fit` keeps them within [`LARGEST`].
fn bytes_of([width, height]: [u32; 2]) -> u32 {
    width * height * 4
}

/// A conversation's pictures.
#[derive(Clone, Copy)]
pub(super) struct Pictures(Stored<Store>);

impl Pictures {
    /// Pictures drawn by `draw`; none without it, and every diagram is its code block.
    pub(super) fn new(draw: Option<Draw>) -> Self {
        Self(stored(Store {
            draw,
            changed: signal(0),
            owner: Owner::current(),
            kept: Vec::new(),
            cards: Vec::new(),
            refused: HashSet::new(),
            read: HashSet::new(),
            hasher: RandomState::new(),
            stretch: Stretch::default(),
            turns: 0,
            running: None,
            busy: 0,
            starved: false,
            clock: 0,
        }))
    }

    pub(super) fn on(self) -> bool {
        self.0.with(|store| store.draw.is_some())
    }

    fn changed(self) -> Signal<u64> {
        self.0.with(|store| store.changed)
    }

    fn change(self) {
        self.changed().update(|n| *n = n.wrapping_add(1));
    }

    /// The picture of `source` at `fit`, or its last one at another size until that is drawn.
    pub(super) fn shown(self, source: &str, fit: Option<Fit>) -> Option<Shown> {
        self.changed().get();
        self.0.with(|store| {
            let at = face(&store.kept, source, fit)?;
            Some(store.kept[at].shown.clone())
        })
    }

    /// Whether asking for `source` at `fit` can change nothing: it is drawn, or stays code.
    pub(super) fn settled(self, source: &str, fit: Fit) -> bool {
        self.changed().get();
        self.0.with(|store| store.settled(source, fit))
    }

    /// Whether the person turned this diagram's picture back to its code.
    pub(super) fn reads_code(self, place: Place) -> bool {
        self.changed().get();
        self.0.with(|store| store.read.contains(&place))
    }

    /// Shows the code of a picture, or its picture again.
    pub(super) fn turn(self, place: Place) {
        self.0.with(|store| {
            if !store.read.remove(&place) {
                store.read.insert(place);
            }
        });
        self.change();
    }

    /// Counts a mounted card, so the picture it shows isn't dropped, until [`Self::release`] takes
    /// what this returns.
    pub(super) fn hold(self, source: &Arc<str>, fit: Option<Fit>) -> u64 {
        self.0.with(|store| {
            let id = store.tick();
            store.cards.push(Card {
                id,
                source: Arc::clone(source),
                fit,
            });
            id
        })
    }

    /// Lets go of a card, which may make the room another waits for.
    pub(super) fn release(self, id: u64) {
        let starved = self.0.try_with(|store| {
            let used = store.tick();
            if let Some(at) = store.cards.iter().position(|card| card.id == id) {
                let card = store.cards.swap_remove(at);
                if let Some(at) = face(&store.kept, &card.source, card.fit) {
                    store.kept[at].used = used;
                }
            }
            std::mem::take(&mut store.starved)
        });
        if starved == Some(true) {
            self.change();
        }
    }

    /// Draws `source` at `fit`, which a card on screen shows, unless a drawing is out or its
    /// picture has no room. Nothing is queued: the card looks again at the next change.
    pub(super) fn want(self, source: &Arc<str>, fit: Fit) {
        let started = self.0.with(|store| {
            if store.running.is_some() || store.settled(source, fit) {
                return None;
            }
            if !room(&mut store.kept, &store.cards) {
                store.starved = true;
                return None;
            }
            let draw = store.draw.clone()?;
            let cancel = Cancel::new();
            store.running = Some(cancel.clone());
            Some((draw, store.owner, store.turns, cancel))
        });
        let Some((draw, owner, turn, cancel)) = started else {
            return;
        };
        let (tell, told) = async_channel::bounded(1);
        let (source, asked) = (Arc::clone(source), Arc::clone(source));
        // A thread that never starts, or ends without a word, drops `tell`, and the block stays code.
        let working = thread::Builder::new()
            .name("diagram".into())
            .spawn(move || drop(tell.try_send(draw(&asked, fit, &cancel))));
        if let Err(error) = working {
            tracing::warn!(kind = ?error.kind(), "a diagram's thread didn't start");
        }
        owner.run(|| {
            drop(spawn(async move {
                let drawn = told.recv().await.unwrap_or(Drawn::Refused);
                self.landed(turn, source, fit, drawn);
            }));
        });
    }

    fn landed(self, turn: u64, source: Arc<str>, fit: Fit, drawn: Drawn) {
        self.0.with(|store| {
            store.running = None;
            if store.turns != turn {
                return;
            }
            store.busy = match &drawn {
                Drawn::Unknown => store.busy.saturating_add(1),
                _ => 0,
            };
            match drawn {
                Drawn::Picture(shown) => {
                    let now = store.tick();
                    store.kept.push(Kept {
                        source,
                        fit,
                        shown,
                        drawn: now,
                        used: now,
                    });
                }
                Drawn::Refused => {
                    let key = store.hasher.hash_one(&*source);
                    store.refused.insert(key);
                }
                Drawn::Unknown => {}
            }
        });
        self.change();
    }

    /// Follows the conversation to `stretch`: anything from an earlier one is dropped, and its
    /// drawing ended, whose answer is then dropped too. Returns whether there was one to leave.
    pub(super) fn follow(self, stretch: Stretch) -> bool {
        let left = self.0.with(|store| {
            if std::mem::replace(&mut store.stretch, stretch) == stretch {
                return false;
            }
            store.turns += 1;
            store.kept.clear();
            store.refused.clear();
            store.read.clear();
            store.busy = 0;
            if let Some(cancel) = &store.running {
                cancel.cancel();
            }
            true
        });
        if left {
            self.change();
        }
        left
    }
}

/// Draws in the brain's contained worker, or None when this shell can't name the brain.
pub(super) fn in_worker() -> Option<Draw> {
    let exe = worker_exe().ok()?;
    Some(Arc::new(move |source, fit, cancel| {
        let Ok(svg) = check(source) else {
            return Drawn::Refused;
        };
        let started = Instant::now();
        loop {
            return match draw_in_worker(SvgWorker::new(&exe), svg, fit, cancel) {
                Ok(picture) => Drawn::Picture(Shown::new(picture, svg.title())),
                Err(DrawError::Busy) if started.elapsed() < TIME => {
                    thread::sleep(SLOT_LOOK);
                    continue;
                }
                Err(DrawError::Busy | DrawError::Cancelled) => Drawn::Unknown,
                Err(why) => {
                    tracing::debug!(%why, "a diagram stays code");
                    Drawn::Refused
                }
            };
        }
    }))
}

#[cfg(test)]
#[path = "pictures_tests.rs"]
mod tests;
