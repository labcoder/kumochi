//! The pictures of one conversation's diagrams: which are drawn, which stay code, and the one
//! drawing out. A picture previews its source, which is always a press away; nothing here is
//! written down, and the conversation's end drops it all.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use kumochi_scene::theme::Theme;
use kumochi_shell_core::mermaid_svg::to_svg;
use kumochi_shell_core::svg_check::{CheckedSvg, check};
use kumochi_shell_core::svg_draw::{
    Cancel, DrawError, Fit, MAX_PIXELS, Picture, SvgWorker, TIME, draw_in_worker, worker_exe,
};
use kumochi_shell_core::threads::chat::RowKey;
use nsh_core::element::{
    ElementRef, ImageSrc, Memo, Owner, Signal, Stored, cleanup, signal, spawn, stored,
};
use nsh_core::geometry::Points;

use super::answer::diagram::Kind;
use super::answer::picture::Spot;
use crate::platform::shell::chat::Stretch;

/// The most pictures kept, and the most bytes of pixels they hold between them.
const MOST: usize = 8;
const MOST_BYTES: u32 = 32 * 1024 * 1024;
/// What one drawing may add.
const LARGEST: u32 = MAX_PIXELS * 4;
/// How far off screen a card is before its picture can give up its room, in the list's heights. A
/// position is a turn old when it is used, and few scrolls go this far in one.
const AFAR: f32 = 1.0;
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
    /// It is for the view over the chat, so a failure says nothing about the one in the message.
    pub(super) expanded: bool,
}

/// A diagram's source. The same text in the other language is another diagram.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Written {
    pub(super) kind: Kind,
    pub(super) text: Arc<str>,
}

/// A picture ready to show.
#[derive(Clone, PartialEq)]
pub(super) struct Shown {
    /// None once it gave up its room. Its plate then stands empty at the same size.
    pub(super) image: Option<ImageSrc>,
    /// Its size in the display's pixels.
    pub(super) size: [u32; 2],
    /// The title the SVG gives itself.
    pub(super) title: Option<String>,
    pub(super) ink: Ink,
}

impl Shown {
    fn new(picture: Picture, svg: CheckedSvg<'_>, ink: Ink) -> Self {
        let size @ [width, height] = picture.size();
        Self {
            image: Some(ImageSrc::rgba(width, height, picture.into_rgba())),
            size,
            title: svg.title(),
            ink,
        }
    }
}

/// A drawn source in one form, or the empty plate it left.
struct Kept {
    source: Written,
    form: Form,
    shown: Shown,
    /// When it was drawn, and when a card last showed it, by [`Store::tick`].
    drawn: u64,
    used: u64,
}

impl Kept {
    fn is(&self, source: &Written, form: Form) -> bool {
        self.form == form && self.source == *source
    }
}

/// A mounted card, and the form it wants once it is laid out.
struct Card {
    id: u64,
    source: Written,
    form: Option<Form>,
}

/// A diagram's place: its answer, and how many of the answer's come before it.
pub(super) type Place = (RowKey, usize);

/// The picture shown over the chat.
#[derive(Clone, PartialEq)]
pub(super) struct Opened {
    /// The visit it was opened in, which ends as its host hides.
    pub(super) visit: u64,
    pub(super) at: Place,
    pub(super) source: Written,
    /// The width of its card.
    pub(super) width: Points,
    /// Expand, if that opened it, which has the focus back.
    pub(super) opener: Option<ElementRef>,
}

struct Store {
    draw: Option<Draw>,
    /// Bumped by every change a card shows or waits for.
    changed: Signal<u64>,
    /// Outlives the card that asked, as the drawing does.
    owner: Owner,
    kept: Vec<Kept>,
    cards: Vec<Card>,
    /// Where each of `cards` is, by its id.
    spots: HashMap<u64, Spot>,
    /// Diagrams that stay code, by hash of their [`Written`].
    refused: HashSet<u64>,
    /// The diagrams the person turned back to code.
    read: HashSet<Place>,
    opened: Option<Opened>,
    /// How many were opened so far, which numbers the one that is.
    openings: u64,
    /// The visit a video is expanded in.
    video: Option<u64>,
    /// This picture, or an expanded video, covers the host the conversation shows in.
    covered: Signal<bool>,
    /// The opened picture couldn't be drawn for its view, which goes on showing the message's.
    stuck: bool,
    hasher: RandomState,
    /// The stretch of the conversation all this is from, and how many came before it, since the
    /// same thread can be read again.
    stretch: Stretch,
    turns: u64,
    paused: bool,
    running: Option<Cancel>,
    /// Drawings in a row that found the worker's slot taken.
    busy: u8,
    /// A card found no room.
    starved: bool,
    clock: u64,
}

impl Store {
    /// Whether nothing is over the chat in `visit`. The first of two presses has the room, before
    /// what it opens shows.
    fn free(&self, visit: u64) -> bool {
        let picture = self.opened.as_ref().map(|opened| opened.visit);
        picture != Some(visit) && self.video != Some(visit)
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn drawn(&self, source: &Written, form: Form) -> bool {
        self.kept
            .iter()
            .any(|kept| kept.is(source, form) && kept.shown.image.is_some())
    }

    fn given_up(&self, source: &Written) -> bool {
        self.busy >= BUSY_TRIES || self.refused.contains(&self.hasher.hash_one(source))
    }

    fn settled(&self, source: &Written, form: Form) -> bool {
        if self.paused {
            return true;
        }
        let empty = |kept: &Kept| kept.source == *source && kept.shown.image.is_none();
        self.drawn(source, form) || self.given_up(source) && !self.kept.iter().any(empty)
    }
}

/// Which picture a card shows: the one in its form, or the last drawn in another.
fn face(kept: &[Kept], source: &Written, form: Option<Form>) -> Option<usize> {
    kept.iter()
        .enumerate()
        .filter(|(_, kept)| kept.source == *source)
        .max_by_key(|(_, kept)| (Some(kept.form) == form, kept.drawn))
        .map(|(at, _)| at)
}

/// Makes room for one more picture. The ones no card shows go first, unseen longest first. Then the
/// ones whose every card is [`AFAR`], by how far each card is `away`, farthest first; a card not in
/// it counts as on screen. Those leave an empty plate, so nothing around them moves.
fn room(kept: &mut Vec<Kept>, cards: &[Card], away: &HashMap<u64, f32>) -> bool {
    loop {
        let drawn = kept.iter().filter(|kept| kept.shown.image.is_some());
        let sizes: Vec<_> = drawn.map(|kept| bytes_of(kept.shown.size)).collect();
        if sizes.len() < MOST && sizes.iter().sum::<u32>() + LARGEST <= MOST_BYTES {
            return true;
        }
        let mut nearest = vec![None; kept.len()];
        for card in cards {
            if let Some(at) = face(kept, &card.source, card.form) {
                let away = away.get(&card.id).copied().unwrap_or(0.0);
                nearest[at] = Some(nearest[at].map_or(away, |near: f32| near.min(away)));
            }
        }
        let unseen = (0..kept.len())
            .filter(|&at| nearest[at].is_none())
            .min_by_key(|&at| kept[at].used);
        if let Some(unseen) = unseen {
            kept.swap_remove(unseen);
            continue;
        }
        let farthest = nearest
            .iter()
            .enumerate()
            .filter(|&(at, _)| kept[at].shown.image.is_some())
            .filter_map(|(at, near)| near.filter(|near| *near >= AFAR).map(|near| (at, near)))
            .max_by(|(_, a), (_, b)| a.total_cmp(b));
        let Some((farthest, _)) = farthest else {
            return false;
        };
        kept[farthest].shown.image = None;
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
            spots: HashMap::new(),
            refused: HashSet::new(),
            read: HashSet::new(),
            opened: None,
            openings: 0,
            video: None,
            covered: signal(false),
            stuck: false,
            hasher: RandomState::new(),
            stretch: Stretch::default(),
            turns: 0,
            paused: false,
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

    /// The picture of `source` at `form`, or its last one in another form until that is drawn.
    pub(super) fn shown(self, source: &Written, form: Option<Form>) -> Option<Shown> {
        self.changed().get();
        self.0.with(|store| {
            let at = face(&store.kept, source, form)?;
            Some(store.kept[at].shown.clone())
        })
    }

    /// Whether asking for `source` at `form` can change nothing: it is drawn, or is code and stays
    /// it.
    pub(super) fn settled(self, source: &Written, form: Form) -> bool {
        self.changed().get();
        self.0.with(|store| store.settled(source, form))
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

    /// The picture shown over the chat.
    pub(super) fn opened(self) -> Option<Opened> {
        self.changed().get();
        self.0.with(|store| store.opened.clone())
    }

    pub(super) fn covered(self) -> bool {
        self.0.with(|store| store.covered).get()
    }

    /// Covers the host while the caller's owner lives.
    pub(super) fn cover(self) {
        let covered = self.0.with(|store| store.covered);
        covered.set(true);
        cleanup(move || {
            // The conversation can be gone by the time what covers it is.
            if covered.try_get().is_some() {
                covered.set(false);
            }
        });
    }

    /// Whether the opened picture stays at the size it has in its message.
    pub(super) fn stuck(self) -> bool {
        self.changed().get();
        self.0.with(|store| store.stuck)
    }

    /// Whether a video can be expanded in `visit`, which then has the room over the chat until
    /// `video_closes`.
    pub(super) fn video_opens(self, visit: u64) -> bool {
        self.0.with(|store| {
            let free = store.free(visit);
            if free {
                store.video = Some(visit);
            }
            free
        })
    }

    pub(super) fn video_closes(self, visit: u64) {
        // The conversation can be gone by the time its last card is.
        self.0.try_with(|store| {
            store.video.take_if(|video| *video == visit);
        });
    }

    /// Shows a picture over the chat, or none.
    pub(super) fn open(self, opened: Option<Opened>) {
        self.0.with(|store| {
            if opened.as_ref().is_some_and(|new| !store.free(new.visit)) {
                return;
            }
            store.openings += u64::from(opened.is_some());
            store.opened = opened;
            store.stuck = false;
        });
        self.change();
    }

    /// Counts a mounted card, so the picture it shows is among the last to go, until
    /// [`Self::release`] takes what this returns.
    pub(super) fn hold(self, source: &Written, form: Option<Form>, spot: Spot) -> u64 {
        self.0.with(|store| {
            let id = store.tick();
            store.cards.push(Card {
                id,
                source: source.clone(),
                form,
            });
            store.spots.insert(id, spot);
            id
        })
    }

    /// Lets go of a card, which may make the room another waits for.
    pub(super) fn release(self, id: u64) {
        let starved = self.0.try_with(|store| {
            let used = store.tick();
            store.spots.remove(&id);
            if let Some(at) = store.cards.iter().position(|card| card.id == id) {
                let card = store.cards.swap_remove(at);
                if let Some(at) = face(&store.kept, &card.source, card.form) {
                    store.kept[at].used = used;
                }
            }
            std::mem::take(&mut store.starved)
        });
        if starved == Some(true) {
            self.change();
        }
    }

    /// How many conversations came before this one, for [`Self::want`].
    pub(super) fn turns(self) -> u64 {
        self.0.with(|store| store.turns)
    }

    /// Draws `source` at `form`, for the card at `at` seen on screen in the conversation's `turn`,
    /// unless a drawing is out or there is no room. The list keeps cards mounted past both its
    /// edges, so when those hold all the room, the ones [`AFAR`] give theirs up. Nothing is queued:
    /// the card looks again at the next change.
    pub(super) async fn want(
        self,
        source: &Written,
        form: Memo<Option<Form>>,
        at: Memo<Option<Place>>,
        turn: u64,
    ) {
        let full = self.0.with(|store| {
            store.running.is_none() && !room(&mut store.kept, &store.cards, &HashMap::new())
        });
        let mut away = HashMap::new();
        if full {
            let spots = self.0.with(|store| store.spots.clone());
            let looks: Vec<_> = spots.iter().map(|(id, spot)| (*id, spot.away())).collect();
            for (id, look) in looks {
                away.insert(id, look.await);
            }
        }
        if let (Some(form), Some(at)) = (form.get_untracked(), at.get_untracked()) {
            self.draw(source, form, at, &away, turn);
        }
    }

    fn draw(self, source: &Written, form: Form, at: Place, away: &HashMap<u64, f32>, turn: u64) {
        let mut shows = false;
        let started = self.0.with(|store| {
            if store.running.is_some() || store.turns != turn || store.settled(source, form) {
                return None;
            }
            let drawn = |store: &Store| {
                let drawn = store.kept.iter().filter(|kept| kept.shown.image.is_some());
                drawn.count()
            };
            let before = drawn(store);
            let given_up = store.given_up(source);
            let fits = !given_up && room(&mut store.kept, &store.cards, away);
            shows = drawn(store) != before;
            if !fits {
                store.starved |= !given_up;
                // No picture comes for an empty plate on screen, so this card reads its code.
                let face = face(&store.kept, source, Some(form));
                if face.is_some_and(|at| store.kept[at].shown.image.is_none()) {
                    shows |= store.read.insert(at);
                }
                return None;
            }
            let draw = store.draw.clone()?;
            let cancel = Cancel::new();
            store.running = Some(cancel.clone());
            Some((draw, store.owner, cancel, store.openings))
        });
        if shows {
            self.change();
        }
        let Some((draw, owner, cancel, opening)) = started else {
            return;
        };
        let (tell, told) = async_channel::bounded(1);
        let (source, asked) = (source.clone(), Arc::clone(&source.text));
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
                self.landed(turn, opening, source, form, drawn);
            }));
        });
    }

    fn landed(self, turn: u64, opening: u64, source: Written, form: Form, drawn: Drawn) {
        self.0.with(|store| {
            store.running = None;
            if store.turns != turn {
                return;
            }
            match drawn {
                Drawn::Refused | Drawn::Unknown if form.expanded => {
                    // One closed since then says nothing about the next, which asks for itself.
                    store.stuck |= store.openings == opening;
                }
                Drawn::Picture(shown) => {
                    store.busy = 0;
                    let now = store.tick();
                    store.kept.retain(|kept| !kept.is(&source, form));
                    store.kept.push(Kept {
                        source,
                        form,
                        shown,
                        drawn: now,
                        used: now,
                    });
                }
                Drawn::Refused => {
                    store.busy = 0;
                    let key = store.hasher.hash_one(&source);
                    store.refused.insert(key);
                }
                Drawn::Unknown => store.busy = store.busy.saturating_add(1),
            }
        });
        self.change();
    }

    pub(super) fn erase_status(self, status: kumochi_shell_core::runs::EraseStatus) {
        let paused = crate::platform::erase::inert(status);
        self.reset_if(|store| std::mem::replace(&mut store.paused, paused) != paused);
    }

    /// Follows the conversation to `stretch`: anything from an earlier one is dropped, and its
    /// drawing ended, whose answer is then dropped too. Returns whether there was one to leave.
    pub(super) fn follow(self, stretch: Stretch) -> bool {
        self.reset_if(|store| std::mem::replace(&mut store.stretch, stretch) != stretch)
    }

    fn reset_if(self, changed: impl FnOnce(&mut Store) -> bool) -> bool {
        let left = self.0.with(|store| {
            if !changed(store) {
                return false;
            }
            store.turns += 1;
            store.kept.clear();
            store.refused.clear();
            store.read.clear();
            store.opened = None;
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

/// Draws in the contained picture worker, or None when this shell can't name it.
pub(super) fn in_worker() -> Option<Draw> {
    worker_exe().ok().map(drawing)
}

/// Draws in a worker started from `exe`, once the source passes the check.
fn drawing(exe: PathBuf) -> Draw {
    Arc::new(move |source, form, cancel| {
        let chart = form.ink.theme().map(|theme| to_svg(source, &theme, cancel));
        let source = match &chart {
            None => source,
            Some(Some(svg)) => svg,
            Some(None) if cancel.cancelled() => return Drawn::Unknown,
            Some(None) => return Drawn::Refused,
        };
        let Ok(svg) = check(source) else {
            return Drawn::Refused;
        };
        match attempts(TIME, || {
            draw_in_worker(SvgWorker::new(&exe), svg, form.fit, cancel)
        }) {
            Ok(picture) => Drawn::Picture(Shown::new(picture, svg, form.ink)),
            Err(DrawError::Busy | DrawError::Cancelled) => Drawn::Unknown,
            Err(why) => {
                tracing::debug!(%why, "a diagram stays code");
                Drawn::Refused
            }
        }
    })
}

/// Runs `draw`, again while the worker's slot is taken, for up to `wait`, and once more if it runs out
/// of time, since that counts the worker's start, which can be slow the first time.
fn attempts<T>(
    wait: Duration,
    mut draw: impl FnMut() -> Result<T, DrawError>,
) -> Result<T, DrawError> {
    let mut started = Instant::now();
    let mut late = false;
    loop {
        match draw() {
            Err(DrawError::Busy) if started.elapsed() < wait => thread::sleep(SLOT_LOOK),
            Err(DrawError::Busy) if late => return Err(DrawError::TimedOut),
            Err(DrawError::TimedOut) if !late => {
                tracing::debug!("a diagram ran out of time and is drawn once more");
                late = true;
                started = Instant::now();
            }
            drawn => return drawn,
        }
    }
}

#[cfg(test)]
#[path = "pictures_tests.rs"]
pub(super) mod tests;
