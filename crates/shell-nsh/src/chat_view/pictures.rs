//! The pictures of one conversation's diagrams: which are drawn, which stay code, and the one
//! drawing out. A picture previews its source, which is always a press away; nothing here is
//! written down, and the conversation's end drops it all.

use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use kumochi_scene::theme::Theme;
use kumochi_shell_core::mermaid_svg::to_svg;
use kumochi_shell_core::svg_check::check;
use kumochi_shell_core::svg_draw::{
    Cancel, DrawError, Fit, MAX_PIXELS, Picture, SvgWorker, TIME, draw_in_worker, worker_exe,
};
use nsh_core::element::{ImageSrc, Owner, Signal, Stored, signal, spawn, stored};

/// The most pictures kept, and the most bytes of pixels they hold between them.
const MOST: usize = 8;
const MOST_BYTES: u32 = 32 * 1024 * 1024;
/// What one drawing may add.
const LARGEST: u32 = MAX_PIXELS * 4;
/// How often a drawing looks again for the worker's slot, which one just ended can still hold.
const SLOT_LOOK: Duration = Duration::from_millis(50);

/// What became of a drawing.
pub(super) enum Drawn {
    Picture(Shown),
    /// It stays code while the conversation is open.
    Refused,
    /// Nothing was learned: it was cancelled, or an earlier worker still hadn't exited.
    Unknown,
}

/// Draws a diagram's source, off the UI thread.
pub(super) type Draw = Arc<dyn Fn(&str, Form, &Cancel) -> Drawn + Send + Sync>;

/// What a diagram's colors come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ink {
    /// An SVG's own, on white: they are usually black on nothing.
    Own,
    /// A Mermaid chart in Kumochi's Day palette, or its Dusk one.
    Day,
    Dusk,
}

impl Ink {
    fn theme(self) -> Option<Theme> {
        match self {
            Self::Own => None,
            Self::Day => Some(Theme::light()),
            Self::Dusk => Some(Theme::default()),
        }
    }

    /// The plate under a picture in this ink, as `0xRRGGBB`.
    pub(super) fn plate(self) -> u32 {
        self.theme()
            .map_or(0x00ff_ffff, |theme| theme.surface.get())
    }
}

/// How a diagram is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Form {
    pub(super) fit: Fit,
    pub(super) ink: Ink,
}

/// A picture ready to show.
#[derive(Clone, PartialEq)]
pub(super) struct Shown {
    pub(super) image: ImageSrc,
    /// Its size in the display's pixels.
    pub(super) size: [u32; 2],
    /// The title the SVG gives itself.
    pub(super) title: Option<String>,
    pub(super) ink: Ink,
}

impl Shown {
    fn new(picture: Picture, title: Option<String>, ink: Ink) -> Self {
        let size @ [width, height] = picture.size();
        Self {
            image: ImageSrc::rgba(width, height, picture.into_rgba()),
            size,
            title,
            ink,
        }
    }
}

/// One source in one form.
struct Kept {
    source: Arc<str>,
    form: Form,
    shown: Option<Shown>,
    /// The mounted cards in this form; a picture none shows is dropped first.
    cards: usize,
    wanted: bool,
    used: u64,
}

struct Store {
    draw: Option<Draw>,
    /// Bumped by every change a card shows.
    changed: Signal<u64>,
    /// Which stretch of the conversation this is, so nothing from an earlier one lands in it.
    life: Signal<u64>,
    /// Outlives the card that asked, as the drawing does.
    owner: Owner,
    kept: Vec<Kept>,
    /// Sources that stay code, and those the person turned back to code, by hash.
    refused: HashSet<u64>,
    read: HashSet<u64>,
    hasher: RandomState,
    running: Option<Cancel>,
    clock: u64,
}

impl Store {
    fn at(&mut self, source: &str, form: Form) -> Option<&mut Kept> {
        self.kept
            .iter_mut()
            .find(|kept| kept.form == form && *kept.source == *source)
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }
}

/// Drops the pictures used longest ago that no card shows until one more fits.
fn room(kept: &mut Vec<Kept>) -> bool {
    loop {
        let sizes = kept.iter().filter_map(|kept| kept.shown.as_ref());
        let (count, bytes) = sizes.fold((0, 0), |(count, bytes), shown| {
            (count + 1, bytes + bytes_of(shown.size))
        });
        if count < MOST && bytes + LARGEST <= MOST_BYTES {
            return true;
        }
        let oldest = kept
            .iter()
            .enumerate()
            .filter(|(_, kept)| kept.cards == 0 && kept.shown.is_some())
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
            life: signal(0),
            owner: Owner::current(),
            kept: Vec::new(),
            refused: HashSet::new(),
            read: HashSet::new(),
            hasher: RandomState::new(),
            running: None,
            clock: 0,
        }))
    }

    pub(super) fn on(self) -> bool {
        self.0.with(|store| store.draw.is_some())
    }

    fn changed(self) -> Signal<u64> {
        self.0.with(|store| store.changed)
    }

    fn life(self) -> Signal<u64> {
        self.0.with(|store| store.life)
    }

    /// The picture of `source` at `form`, or its last one in another form until that is drawn.
    pub(super) fn shown(self, source: &str, form: Option<Form>) -> Option<Shown> {
        self.changed().get();
        self.0.with(|store| {
            let drawn = |kept: &&Kept| kept.shown.is_some() && *kept.source == *source;
            store
                .kept
                .iter()
                .filter(drawn)
                .max_by_key(|kept| (Some(kept.form) == form, kept.used))
                .and_then(|kept| kept.shown.clone())
        })
    }

    /// Whether asking for `source` at `form` can change nothing: it is drawn, or stays code.
    pub(super) fn settled(self, source: &str, form: Form) -> bool {
        self.changed().get();
        self.0.with(|store| {
            store.refused.contains(&store.hasher.hash_one(source))
                || store.at(source, form).is_some_and(|k| k.shown.is_some())
        })
    }

    /// Whether the person turned this picture back to its code.
    pub(super) fn reads_code(self, source: &str) -> bool {
        self.changed().get();
        self.0
            .with(|store| store.read.contains(&store.hasher.hash_one(source)))
    }

    /// Shows the code of a picture, or its picture again.
    pub(super) fn turn(self, source: &str) {
        self.0.with(|store| {
            let key = store.hasher.hash_one(source);
            if !store.read.remove(&key) {
                store.read.insert(key);
            }
        });
        self.changed().update(|n| *n += 1);
    }

    /// Counts a card mounted in this form, and returns what [`Self::release`] takes back.
    pub(super) fn hold(self, source: &Arc<str>, form: Form) -> u64 {
        self.0.with(|store| {
            if let Some(kept) = store.at(source, form) {
                kept.cards += 1;
            } else {
                store.kept.push(Kept {
                    source: Arc::clone(source),
                    form,
                    shown: None,
                    cards: 1,
                    wanted: false,
                    used: 0,
                });
            }
        });
        self.life().get()
    }

    /// Takes back a [`Self::hold`] of `life`, which may make room for a waiting drawing.
    pub(super) fn release(self, life: u64, source: &str, form: Form) {
        if self.0.try_with(|store| store.life.get_untracked()) != Some(life) {
            return;
        }
        self.0.with(|store| {
            let used = store.tick();
            if let Some(kept) = store.at(source, form) {
                kept.cards = kept.cards.saturating_sub(1);
                kept.used = used;
            }
            store
                .kept
                .retain(|kept| kept.cards > 0 || kept.shown.is_some());
        });
        self.next();
    }

    /// Asks for `source` at `form`, which a card on screen shows.
    pub(super) fn want(self, source: &str, form: Form) {
        if self.settled(source, form) {
            return;
        }
        self.0.with(|store| {
            if let Some(kept) = store.at(source, form) {
                kept.wanted = true;
            }
        });
        self.next();
    }

    /// Drops everything and ends the drawing out, when the conversation is left.
    pub(super) fn clear(self) {
        self.0.with(|store| {
            store.kept.clear();
            store.refused.clear();
            store.read.clear();
            if let Some(cancel) = &store.running {
                cancel.cancel();
            }
        });
        self.life().update(|n| *n += 1);
        self.changed().update(|n| *n += 1);
    }

    /// Starts the next wanted drawing, once none is out and its picture has room.
    fn next(self) {
        let started = self.0.with(|store| {
            if store.running.is_some() || !store.kept.iter().any(|kept| kept.wanted) {
                return None;
            }
            if !room(&mut store.kept) {
                return None;
            }
            let kept = store.kept.iter_mut().find(|kept| kept.wanted)?;
            kept.wanted = false;
            let cancel = Cancel::new();
            store.running = Some(cancel.clone());
            let (source, form) = (Arc::clone(&kept.source), kept.form);
            Some((store.draw.clone()?, store.owner, source, form, cancel))
        });
        let Some((draw, owner, source, form, cancel)) = started else {
            return;
        };
        let life = self.life().get_untracked();
        let (tell, told) = async_channel::bounded(1);
        let asked = Arc::clone(&source);
        // A thread that never starts, or ends without a word, drops `tell`, and the block stays code.
        let working = thread::Builder::new()
            .name("diagram".into())
            .spawn(move || drop(tell.try_send(draw(&asked, form, &cancel))));
        if let Err(error) = working {
            tracing::warn!(kind = ?error.kind(), "a diagram's thread didn't start");
        }
        owner.run(|| {
            drop(spawn(async move {
                let drawn = told.recv().await.unwrap_or(Drawn::Refused);
                self.landed(life, source, form, drawn);
            }));
        });
    }

    fn landed(self, life: u64, source: Arc<str>, form: Form, drawn: Drawn) {
        let current = self.life().get_untracked() == life;
        self.0.with(|store| {
            store.running = None;
            if !current {
                return;
            }
            match drawn {
                Drawn::Picture(shown) => {
                    let (used, shown) = (store.tick(), Some(shown));
                    if let Some(kept) = store.at(&source, form) {
                        (kept.shown, kept.used, kept.wanted) = (shown, used, false);
                    } else {
                        store.kept.push(Kept {
                            source,
                            form,
                            shown,
                            cards: 0,
                            wanted: false,
                            used,
                        });
                    }
                }
                Drawn::Refused => {
                    let key = store.hasher.hash_one(&*source);
                    store.refused.insert(key);
                    for kept in store.kept.iter_mut().filter(|k| k.source == source) {
                        kept.wanted = false;
                    }
                }
                Drawn::Unknown => {}
            }
        });
        self.changed().update(|n| *n += 1);
        self.next();
    }
}

/// Draws in the brain's contained worker, or None when this shell can't name the brain.
pub(super) fn in_worker() -> Option<Draw> {
    let exe = worker_exe().ok()?;
    Some(Arc::new(move |source, Form { fit, ink }, cancel| {
        let chart = ink.theme().map(|theme| to_svg(source, &theme));
        let source = match &chart {
            None => source,
            Some(Some(svg)) => svg,
            Some(None) => return Drawn::Refused,
        };
        let Ok(svg) = check(source) else {
            return Drawn::Refused;
        };
        let started = Instant::now();
        loop {
            return match draw_in_worker(SvgWorker::new(&exe), svg, fit, cancel) {
                Ok(picture) => Drawn::Picture(Shown::new(picture, svg.title(), ink)),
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
