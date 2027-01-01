//! Reader position, list measurement and keyboard navigation for one mounted conversation.

use kumochi_shell_core::threads::{
    HistoryAnchor, HistoryEdge,
    chat::{Edges, Mapping, Reading, Row, RowKey, Tail},
};
use nsh_core::element::{
    ElementRef, ReaderScrollEvent, font_scale, px, request_animation_frame, spawn, untracked,
};
use nsh_core::geometry::{Points, Size, percentage};
use nsh_core::{KeyEvent, ListScrollPosition, WheelEvent, keymap::Modifiers};

use crate::ui::control::RING_REACH;

use super::pictures::Place;
use super::{
    Bottom, Input, LIST_SIDE, LIST_TOP, List, Passage, RowLayout, RowPlace, Viewport, same_width,
};

/// The engine moves a list no nearer to a clamp than half a point, so an edge is in view from there.
const CLAMP: f32 = 0.5;

/// How far before an edge a moving reader's page is asked for, once each time they come this near.
/// A page takes 20 to 30 ms, in which the hardest flick logged on a Mac covered 512 points. A page
/// of messages is several times taller, so one lands the reader well outside this again.
pub(super) const AHEAD: f32 = 600.0;

/// A press on a card's button, with the card's place and the rows it was in.
pub(super) type Press = (Place, Mapping);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScrollIntent {
    Read(HistoryEdge),
    FollowAtEnd,
}

impl ScrollIntent {
    fn for_motion(delta: Points) -> Self {
        if delta.0 < 0.0 {
            Self::Read(HistoryEdge::Older)
        } else {
            Self::FollowAtEnd
        }
    }

    fn edge(self) -> HistoryEdge {
        match self {
            Self::Read(edge) => edge,
            Self::FollowAtEnd => HistoryEdge::Newer,
        }
    }
}

impl List {
    pub(super) fn restore(self) {
        let c = self.conversation;
        let reading = c.reading.get_untracked();
        // A list with no room yet keeps its place for when it has some.
        if reading != Reading::Following && c.known_end.get().is_some() && !self.has_room() {
            return;
        }
        if reading != Reading::Following
            && let Some((index, from_top)) = self.held_row()
        {
            self.delta_basis.replace(None);
            self.element
                .scroll_to_index(index, percentage(0.0), from_top, false);
            return;
        }
        match reading {
            Reading::Following => {
                let newest = self.following_newest();
                let state = if newest {
                    self.followed_viewport()
                } else {
                    Viewport::Measured
                };
                let viewport = self.visit.get_untracked().map(|visit| (visit, state));
                let anchored = newest && viewport.is_some() && self.viewport.get() == viewport;
                self.remember_end();
                if !anchored {
                    self.element.scroll_to_end(false);
                    self.viewport.replace(viewport);
                }
            }
            Reading::Paused => {}
            Reading::At(anchor) => {
                let index = c.page.with_untracked(|page| {
                    page.rows
                        .iter()
                        .position(|(key, _)| *key == RowKey::Event(anchor.event))
                });
                if let Some(index) = index.and_then(|i| u32::try_from(i).ok()) {
                    self.delta_basis.replace(None);
                    self.track_viewport(Viewport::Measured);
                    self.element.scroll_to_index(
                        index,
                        percentage(0.0),
                        px(-self.depth_here(anchor).0),
                        false,
                    );
                }
            }
        }
    }

    /// How far into its message `anchor` is in this list, and the passage as it is once counted
    /// from the row's size here. A depth taken at another width or text size counts from a height
    /// the message doesn't have here: a message taller than the list, one whose text changed size
    /// or one that now ends above that depth is placed by its share of the height its row has
    /// here. Until this list has laid that row out it goes to the row's top.
    fn depth_here(self, anchor: HistoryAnchor) -> (f32, Option<Passage>) {
        let (width, text) = (self.column_width(), untracked(font_scale));
        let resized = |p: &Passage| text.to_bits() != p.text.to_bits();
        let taken = self.conversation.passage.get();
        let taken = taken.filter(|p| p.event == anchor.event);
        let Some(mut passage) = taken.filter(|p| !same_width(p.width, width) || resized(p)) else {
            return (anchor.offset, None);
        };
        let row = RowKey::Event(anchor.event);
        let size = self.sizes.with(|sizes| sizes.get(&row).copied());
        let Some(size) = size.filter(|size| same_width(size.width, width)) else {
            return (if size.is_some() { anchor.offset } else { 0.0 }, None);
        };
        passage.by_fraction |= resized(&passage) || anchor.offset >= size.height.0;
        (passage.width, passage.text) = (width, text);
        let by_share = passage
            .by_fraction
            .then_some(size.height.0 * passage.fraction);
        (by_share.unwrap_or(anchor.offset), Some(passage))
    }

    /// Makes the place being read the one its row's size here gives, and shows it. Only a size
    /// the row's cell has just reported does that: one this list kept from an earlier visit shows
    /// the place meanwhile ([`Self::restore`]), as the message may be another height by now.
    fn count_here(self) {
        let c = self.conversation;
        if let Reading::At(mut anchor) = c.reading.get_untracked()
            && let (depth, Some(passage)) = self.depth_here(anchor)
        {
            anchor.offset = depth;
            c.passage.replace(Some(passage));
            c.reading.set(Reading::At(anchor));
        }
        self.restore();
    }

    /// Runs `act` on the next frame, if nothing has moved the reader or the list by then. The rows
    /// a scroll brought into view are bound and laid out by that frame, and a reused cell has
    /// reported its own row's size after the one it showed before.
    fn a_frame_later(self, act: impl FnOnce(Self) + 'static) {
        let (visit, (serial, ..)) = (self.visit.get_untracked(), self.serial.get());
        request_animation_frame(move |_| {
            if self.accepts(visit) && self.serial.get().0 == serial {
                act(self);
            }
        });
    }

    fn has_room(self) -> bool {
        self.column_width().0 > 0.0 && self.height.get_untracked().0 > 0.0
    }

    /// Where the held row stands now and how far below the list's top it belongs.
    fn held_row(self) -> Option<(u32, Points)> {
        let (c, width) = (self.conversation, self.column_width());
        let place = c.known_end.get().filter(|_| self.has_room())?;
        let index = c
            .page
            .with_untracked(|p| p.rows.iter().position(|&(k, _)| k == place.key))?;
        let index = u32::try_from(index).expect("bounded chat rows");
        Some((index, px(-place.in_column(width, untracked(font_scale)).0)))
    }

    /// Holds the row a reader's place counts from as rows land above it, in the same commit and
    /// without ending a wheel's glide. False where no row is held.
    pub(super) fn hold(self) -> bool {
        let held = self
            .held_row()
            .filter(|_| matches!(self.conversation.reading.get_untracked(), Reading::At(_)));
        if let Some((index, from_top)) = held {
            self.delta_basis.replace(None);
            self.element.keep_index(index, from_top);
        }
        held.is_some()
    }

    fn remember_end(self) {
        if let Some(place) = self.place_from_end(self.height.get_untracked()) {
            self.conversation.known_end.replace(Some(place));
        }
    }

    fn confirm_depth(self, from_end: Points) {
        if let Some(place) = self.place_from_end(from_end) {
            self.conversation.known_end.replace(Some(place));
            self.confirm_row(place);
        }
    }

    fn column_width(self) -> Points {
        px(self.width.get_untracked().0 - 2.0 * LIST_SIDE)
    }

    fn place_from_end(self, from_end: Points) -> Option<RowPlace> {
        let c = self.conversation;
        let width = self.column_width();
        c.page.with_untracked(|p| {
            if p.tail != Tail::Newest || from_end.0 <= 0.0 {
                return None;
            }
            self.sizes.with(|sizes| {
                let Bottom { line, blank, .. } = self.bottom.get();
                let mut left = (from_end - blank.get_untracked() - line.get_untracked()).0;
                for (i, &(key, _)) in p.rows.iter().enumerate().rev() {
                    let size = *sizes.get(&key).filter(|s| same_width(s.width, width))?;
                    left -= size.height.0;
                    if left <= 0.0 || i == 0 {
                        return Some(RowPlace {
                            key,
                            size,
                            inset: px((-left).max(-LIST_TOP)),
                            text: untracked(font_scale),
                            joined: false,
                        });
                    }
                }
                None
            })
        })
    }

    /// `first` is the cell's own: whether its listener hasn't reported yet.
    pub(super) fn row_layout(self, key: RowKey, size: Size<Points>, first: &std::cell::Cell<bool>) {
        let (c, first) = (self.conversation, first.replace(false));
        if !self.active.get_untracked() || size.width.0 <= 0.0 || size.height.0 <= 0.0 {
            return;
        }
        self.sizes.with(|sizes| sizes.insert(key, size));
        if self.viewport.get() == self.visit.get_untracked().map(|v| (v, Viewport::Unseen)) {
            self.track_viewport(Viewport::NeedsMeasurement);
            self.remeasure();
        }
        if c.reading.get_untracked() == Reading::Following
            && c.page
                .with_untracked(|p| p.rows.last().is_some_and(|r| r.0 == key))
        {
            self.confirm_depth(self.height.get_untracked());
        }
        let RowKey::Event(event) = key else { return };
        // The panel can take a new text size and its new width in two layouts.
        if let (Reading::At(anchor), Some(passage)) = (c.reading.get_untracked(), c.passage.get())
            && event == anchor.event
            && event == passage.event
            && (!same_width(size.width, passage.width)
                || untracked(font_scale).to_bits() != passage.text.to_bits())
        {
            // A cell's first report can be the frame of the row it showed before; its own follows.
            if first {
                self.a_frame_later(Self::count_here);
            } else {
                self.count_here();
            }
        }
    }

    pub(super) fn scrolled(self, event: &ReaderScrollEvent, host: &str) {
        if !self.active.get_untracked() || event.delta.y.0 == 0.0 {
            return;
        }
        let c = self.conversation;
        let Some(current) = self.current_mapping() else {
            return;
        };
        let basis = self.delta_basis.replace(None);
        self.invalidate();
        if !event.offset_installed {
            return self.after_uninstalled(current, event, host);
        }
        self.send(Input::Heading(
            ScrollIntent::for_motion(event.delta.y).edge(),
        ));
        let (mapping, tail) = c.page.with_untracked(|p| (p.mapping, p.tail));
        let same_layout = current == mapping && event.host == host;
        let size = Size::new(self.width.get_untracked(), self.height.get_untracked());
        if !event.geometry_available || !same_layout || event.size != size {
            let intent = if same_layout
                && !event.geometry_available
                && (event.size == Size::default() || event.size == size)
            {
                self.advance_within_row(basis, event.delta.y);
                ScrollIntent::for_motion(event.delta.y)
            } else {
                ScrollIntent::Read(HistoryEdge::Inside)
            };
            self.pause(current);
            self.a_frame_later(move |list| list.read_after(intent));
            return;
        }
        // The sample is a settled look of its own: its offset and extent come from one snapshot.
        let at = Edges {
            older: event.offset.y.0 <= CLAMP,
            newer: event.offset.y.0 + CLAMP
                >= (event.content_size.height.0 - event.size.height.0).max(0.0),
        };
        if at.newer && event.delta.y.0 > 0.0 && tail == Tail::Newest {
            self.track_viewport(Viewport::FollowingEnd(event.size));
            self.confirm_depth(self.height.get_untracked());
            c.reading.set(Reading::Following);
            c.passage.replace(None);
            self.send(Input::Scrolled(mapping, Reading::Following, at));
            return;
        }
        // The engine names the row its list starts in, while one of its cells shows that row.
        let index = event.row.and_then(|(index, _)| usize::try_from(index).ok());
        let inset = event.row.map_or(px(0.0), |(_, inset)| inset);
        let key = index.and_then(|i| c.page.with_untracked(|p| p.rows.get(i).map(|r| r.0)));
        let row_size = key
            .and_then(|key| self.sizes.with(|sizes| sizes.get(&key).copied()))
            .unwrap_or_default();
        let anchor = index.and_then(|i| {
            c.chat.with(|chat| {
                chat.read(|threads, rows, _| {
                    rows.measured_anchor(threads, mapping, i, inset.0.max(0.0))
                })
            })
        });
        let reading = anchor.map_or(Reading::Paused, Reading::At);
        if let Some(a) = anchor {
            self.track_viewport(Viewport::Measured);
            c.passage
                .replace((row_size.height.0 > 0.0).then(|| Passage {
                    event: a.event,
                    width: row_size.width,
                    text: untracked(font_scale),
                    fraction: (a.offset / row_size.height.0).clamp(0.0, 1.0),
                    by_fraction: row_size.height > event.size.height,
                }));
            c.reading.set(reading);
        } else {
            self.confirm_depth(event.content_size.height - event.offset.y);
            self.keep_place();
        }
        if let Some(key) = key
            && same_width(row_size.width, self.column_width())
            && row_size.height.0 > 0.0
        {
            let place = RowPlace {
                key,
                inset,
                size: row_size,
                text: untracked(font_scale),
                joined: false,
            };
            self.confirm_row(place);
            self.keep_row(anchor, place);
        }
        self.send(Input::Scrolled(mapping, reading, at));
        self.near(event, mapping, reading);
        if anchor.is_none() {
            self.measure_unnamed(event);
        }
    }

    /// A sample whose offset the engine didn't install says only which way the reader went: a
    /// scroll of the list's own or a command still on its way decides where the list is. A
    /// jump can interrupt a held swipe under the new host id and still put the list at the end;
    /// a relative adjustment for a growing answer keeps the reader's movement. Measure the
    /// row a frame later when the cells that came into view are bound.
    fn after_uninstalled(self, mapping: Mapping, event: &ReaderScrollEvent, host: &str) {
        let same_host = event.host == host;
        let toward = ScrollIntent::for_motion(event.delta.y).edge();
        let read = move |mapping| {
            self.send(Input::Heading(toward));
            self.pause(mapping);
            if same_host {
                self.a_frame_later(Self::remeasure);
            } else {
                self.track_viewport(Viewport::OffsetNotInstalled);
            }
        };
        if same_host && self.following_newest() {
            let visit = self.visit.get_untracked();
            let serial = self.serial.get().0;
            self.track_viewport(Viewport::CheckingEnd(serial));
            let checking = self.viewport.get();
            let end = self.measure_end();
            spawn(async move {
                let at_end = end.await;
                if !self.accepts(visit) || self.viewport.get() != checking {
                    return;
                }
                let current = self.current_mapping();
                if at_end == Some(true) && self.serial.get().0 == serial && current == Some(mapping)
                {
                    self.track_viewport(self.followed_viewport());
                    self.remember_end();
                } else {
                    read(current.unwrap_or(mapping));
                }
            });
        } else {
            read(mapping);
        }
    }

    /// Measures the place of a sample that named no message. Rows no cell shows are placed by an
    /// estimate or an old size, so theirs is measured when rows are next laid out
    /// ([`Self::row_layout`]).
    fn measure_unnamed(self, event: &ReaderScrollEvent) {
        if event.row.is_some() {
            self.remeasure();
        } else {
            self.track_viewport(Viewport::Unseen);
        }
    }

    /// Tells the shell of an edge this sample brought the reader within [`AHEAD`] of.
    fn near(self, event: &ReaderScrollEvent, mapping: Mapping, reading: Reading) {
        let came_near = |left: Points, moved: Points| left.0 <= AHEAD && (left + moved).0 > AHEAD;
        let (y, moved) = (event.offset.y, event.delta.y);
        let below = event.content_size.height - event.size.height - y;
        let near = Edges {
            older: came_near(y, -moved),
            newer: came_near(below, moved),
        };
        if near != Edges::default() {
            self.send(Input::Nearing(mapping, reading, near));
        }
    }

    /// A wheel notch always says where the reader is heading. One that moves the list is followed
    /// by its sample; one at the clamp moves nothing, so the list is looked at on the next frame.
    // shortcut: a notch the composer's scroll still owns is heard here too, and at a clamp under
    // the pointer it loads one page; ask the engine which view a notch moved if that is seen.
    pub(super) fn wheel(self, visit: Option<u64>, event: &WheelEvent) {
        let (x, y) = event.delta.xy();
        if self.accepts(visit)
            && !event.modifiers.ctrl
            && !event.modifiers.shift
            && y.abs() > x.abs()
        {
            self.press(None);
            self.send(Input::Heading(ScrollIntent::for_motion(px(y)).edge()));
            let (serial, ..) = self.serial.get();
            request_animation_frame(move |_| {
                if self.accepts(visit) && self.serial.get().0 == serial {
                    self.look();
                }
            });
        }
    }

    /// Looks at where the list has settled, moving nothing, and reports an edge in view that has
    /// more to load. A look is taken whenever the list or what it can load changes, and after a
    /// notch that moved nothing.
    pub(super) fn look(self) {
        let c = self.conversation;
        self.at_viewport(HistoryEdge::Inside, move |mapping, _, _, at| {
            if c.page
                .with_untracked(|p| at.older && p.older || at.newer && p.newer)
            {
                self.send(Input::Scrolled(mapping, c.reading.get_untracked(), at));
            }
        });
    }

    pub(super) fn invalidate(self) -> u64 {
        self.serial.with(|s| {
            *s = (s.0.wrapping_add(1), s.1, None);
            s.0
        })
    }

    fn row_layout_stamp(self) -> Option<RowLayout> {
        Some(RowLayout {
            visit: self.visit.get_untracked()?,
            mapping: self.conversation.page.with_untracked(|p| p.mapping),
            viewport: Size::new(self.width.get_untracked(), self.height.get_untracked()),
            text: untracked(font_scale),
        })
    }

    fn confirm_row(self, place: RowPlace) {
        let layout = self
            .row_layout_stamp()
            .filter(|_| place.inset.0 >= 0.0 && place.inset < place.size.height);
        self.delta_basis
            .replace(layout.map(|layout| (layout, place)));
    }

    /// Keeps the place of a measured row the anchor can't: the anchor holds a depth only in its own
    /// message. An older page can replace a day's or loading line, or part it from the reader, so
    /// those are kept by the first other row under them, and any other row by itself.
    fn keep_row(self, anchor: Option<HistoryAnchor>, place: RowPlace) {
        let line = |key| {
            matches!(
                key,
                RowKey::Day(_) | RowKey::Greeting | RowKey::Loading(_) | RowKey::Notice(_, None)
            )
        };
        let known = match (anchor, place.key) {
            (Some(at), RowKey::Event(event)) if event == at.event => None,
            (Some(_), key) if line(key) => self.place_under(place, |key| !line(key)),
            _ => Some(place),
        };
        self.conversation.known_end.replace(known);
    }

    /// `place` as the distance to the row under its own, which nothing older can come between.
    pub(super) fn row_under(self, place: RowPlace) -> Option<RowPlace> {
        self.place_under(place, |key| key != place.key)
    }

    /// `place` as the distance to the first row under its own that `holds`, if every row above that
    /// one has been measured at this width. The row itself can be too far down to have been.
    fn place_under(self, mut place: RowPlace, holds: impl Fn(RowKey) -> bool) -> Option<RowPlace> {
        let (start, width) = (place.key, self.column_width());
        place.inset = place.in_column(width, untracked(font_scale));
        self.conversation.page.with_untracked(|p| {
            self.sizes.with(|sizes| {
                for &(key, _) in p.rows.iter().skip_while(|(key, _)| *key != start) {
                    if holds(key) {
                        // Told for this width, so it isn't estimated for it a second time.
                        return Some(RowPlace {
                            key,
                            inset: place.inset,
                            size: Size::new(width, place.size.height),
                            text: untracked(font_scale),
                            joined: false,
                        });
                    }
                    let size = sizes.get(&key).filter(|s| same_width(s.width, width))?;
                    place.inset -= size.height;
                }
                None
            })
        })
    }

    fn advance_within_row(self, basis: Option<(RowLayout, RowPlace)>, movement: Points) {
        if let Some((layout, mut place)) = basis
            && Some(layout) == self.row_layout_stamp()
            && same_width(place.size.width, self.column_width())
            && self
                .sizes
                .with(|sizes| sizes.get(&place.key) == Some(&place.size))
        {
            let next = place.inset + movement;
            if next.0 >= 0.0 && next < place.size.height {
                place.inset = next;
                self.conversation.known_end.replace(Some(place));
                self.confirm_row(place);
            }
        }
    }

    pub(super) fn remeasure(self) {
        self.read_after(ScrollIntent::Read(HistoryEdge::Inside));
    }

    fn read_after(self, intent: ScrollIntent) {
        self.at_viewport(intent.edge(), move |mapping, pos, height, at| {
            let c = self.conversation;
            self.delta_basis.replace(None);
            if intent == ScrollIntent::FollowAtEnd
                && at.newer
                && c.page.with_untracked(|p| p.tail == Tail::Newest)
            {
                self.track_viewport(self.followed_viewport());
                self.confirm_depth(self.height.get_untracked());
                c.passage.replace(None);
                c.reading.set(Reading::Following);
                self.send(Input::Scrolled(mapping, Reading::Following, at));
                return;
            }
            let anchor = pos.and_then(|pos| {
                c.chat.with(|chat| {
                    chat.read(|threads, rows, _| {
                        rows.measured_anchor(
                            threads,
                            mapping,
                            usize::try_from(pos.index).ok()?,
                            pos.offset.0.max(0.0),
                        )
                    })
                })
            });
            if let Some(a) = anchor {
                self.track_viewport(Viewport::Measured);
                c.passage.replace(self.sizes.with(|sizes| {
                    let size = sizes.get(&RowKey::Event(a.event))?;
                    Some(Passage {
                        event: a.event,
                        width: size.width,
                        text: untracked(font_scale),
                        fraction: (a.offset / size.height.0).clamp(0.0, 1.0),
                        by_fraction: size.height > height,
                    })
                }));
                c.reading.set(Reading::At(a));
                self.send(Input::Scrolled(mapping, Reading::At(a), at));
            } else if at != Edges::default() {
                self.send(Input::Scrolled(mapping, Reading::Paused, at));
            }
            if let Some(place) = pos.and_then(|pos| self.measured_place(pos)) {
                self.confirm_row(place);
                self.keep_row(anchor, place);
            }
        });
    }

    fn measured_place(self, at: ListScrollPosition) -> Option<RowPlace> {
        let index = usize::try_from(at.index).ok()?;
        let page = self.conversation.page;
        let key = page.with_untracked(|p| p.rows.get(index).map(|r| r.0))?;
        let size = self.sizes.with(|sizes| sizes.get(&key).copied())?;
        same_width(size.width, self.column_width()).then_some(RowPlace {
            key,
            inset: at.offset,
            size,
            text: untracked(font_scale),
            joined: false,
        })
    }

    fn keyboard_scroll(self, intent: ScrollIntent, command: impl FnOnce(ElementRef)) {
        let Some(current) = self.current_mapping() else {
            return;
        };
        self.invalidate();
        self.delta_basis.replace(None);
        self.send(Input::Heading(intent.edge()));
        if !(intent == ScrollIntent::FollowAtEnd && self.following_newest()) {
            self.pause(current);
        }
        command(self.element);
        self.read_after(intent);
    }

    pub(super) fn current_mapping(self) -> Option<Mapping> {
        let c = self.conversation;
        let life = c.page.with_untracked(|p| p.life)?;
        c.chat.with(|chat| {
            (chat.reading_life() == Some(life)).then(|| chat.read(|_, rows, _| rows.mapping()))
        })
    }

    fn pause(self, mapping: Mapping) {
        self.keep_place();
        self.send(Input::Scrolled(mapping, Reading::Paused, Edges::default()));
    }

    fn keep_place(self) {
        let c = self.conversation;
        self.track_viewport(Viewport::NeedsMeasurement);
        if !matches!(c.reading.get_untracked(), Reading::At(_)) {
            c.reading.set(Reading::Paused);
            c.passage.replace(None);
        }
    }

    fn followed_viewport(self) -> Viewport {
        Viewport::FollowingEnd(Size::new(
            self.width.get_untracked(),
            self.height.get_untracked(),
        ))
    }

    fn track_viewport(self, state: Viewport) {
        if matches!(state, Viewport::Measured | Viewport::FollowingEnd(_)) {
            self.conversation.known_end.replace(None);
        }
        self.viewport
            .replace(self.visit.get_untracked().map(|v| (v, state)));
    }

    fn following_newest(self) -> bool {
        let c = self.conversation;
        c.page
            .with_untracked(|p| p.tail.follows(c.reading.get_untracked()))
    }

    pub(super) fn latest(self) {
        if !self.active.get_untracked() {
            return;
        }
        let c = self.conversation;
        self.jump.update(|jump| *jump = jump.wrapping_add(1));
        self.invalidate();
        self.delta_basis.replace(None);
        let newest = c.page.with_untracked(|page| page.tail == Tail::Newest);
        self.track_viewport(if newest {
            self.followed_viewport()
        } else {
            Viewport::Measured
        });
        self.send(Input::Latest);
        if newest {
            self.remember_end();
            self.element.scroll_to_end(false);
        }
        c.reading.set(Reading::Following);
    }

    fn measure_end(self) -> impl Future<Output = Option<bool>> {
        let height = self.height.get_untracked();
        let (viewport, bottom) = (self.element.measure(), self.bottom.get().end.measure());
        async move {
            let (viewport, bottom) = (viewport.await?, bottom.await?);
            (height.0 > 0.0
                && viewport.frame.size.height == height
                && bottom.frame.size.height.0 > 0.0)
                .then_some(
                    bottom.page.y.0 + bottom.frame.size.height.0
                        <= viewport.page.y.0 + height.0 + CLAMP,
                )
        }
    }

    /// Measures where the list has settled and which of its edges are in view, then acts if
    /// nothing moved meanwhile. A caller `toward` the newer edge acts only on a measured end.
    fn at_viewport(
        self,
        toward: HistoryEdge,
        act: impl FnOnce(Mapping, Option<ListScrollPosition>, Points, Edges) + 'static,
    ) {
        if !self.active.get_untracked() {
            return;
        }
        let c = self.conversation;
        let mapping = c.page.with_untracked(|p| p.mapping);
        let life = c.life.get_untracked();
        let visit = self.visit.get_untracked();
        let width = self.width.get_untracked();
        let height = self.height.get_untracked();
        let (serial, ..) = self.serial.get();
        let measured = self.element.measure_scroll_position();
        let must = toward == HistoryEdge::Newer;
        let end =
            (must || c.page.with_untracked(|p| p.older || p.newer)).then(|| self.measure_end());
        spawn(async move {
            let position = measured.await;
            let mut at = Edges {
                older: position
                    .is_some_and(|pos| pos.index == 0 && pos.offset.0 <= CLAMP - LIST_TOP),
                newer: false,
            };
            if let Some(end) = end {
                match end.await {
                    Some(visible) => at.newer = visible,
                    None if must => return,
                    None => {}
                }
            }
            if self.active.get_untracked()
                && self.visit.get_untracked() == visit
                && self.serial.get().0 == serial
                && self.width.get_untracked() == width
                && self.height.get_untracked() == height
                && c.life.get_untracked() == life
                && c.page.with_untracked(|p| p.mapping) == mapping
                && self.current_mapping() == Some(mapping)
            {
                act(mapping, position, height, at);
            }
        });
    }

    pub(super) fn older(self) {
        self.at_viewport(HistoryEdge::Inside, move |mapping, position, _, _| {
            let c = self.conversation;
            if !c.page.with_untracked(|p| p.older) {
                return;
            }
            let anchor = position.and_then(|position| {
                c.chat.with(|chat| {
                    chat.read(|threads, rows, _| {
                        rows.measured_anchor(
                            threads,
                            mapping,
                            usize::try_from(position.index).ok()?,
                            position.offset.0.max(0.0),
                        )
                    })
                })
            });
            let reading = anchor.map_or(Reading::Paused, Reading::At);
            if anchor.is_some() {
                self.track_viewport(Viewport::Measured);
                c.reading.set(reading);
                if let Some(place) = position.and_then(|at| self.measured_place(at)) {
                    self.keep_row(anchor, place);
                }
            } else {
                self.keep_place();
            }
            // The button is drawn at the start of the list, so pressing it is a look from there.
            self.send(Input::Heading(HistoryEdge::Older));
            let start = Edges {
                older: true,
                newer: false,
            };
            self.send(Input::Scrolled(mapping, reading, start));
        });
    }

    fn page_by(self, intent: ScrollIntent) {
        self.press(None);
        let down = intent.edge() == HistoryEdge::Newer;
        let check = if down && self.following_newest() {
            HistoryEdge::Newer
        } else {
            HistoryEdge::Inside
        };
        self.at_viewport(check, move |_, position, height, at| {
            if down && at.newer && self.following_newest() {
                return;
            }
            let distance = if down { height.0 } else { -height.0 };
            self.keyboard_scroll(intent, move |list| {
                if let Some(position) = position {
                    list.scroll_to_index(
                        position.index,
                        percentage(0.0),
                        px(-position.offset.0 - distance),
                        false,
                    );
                } else if down {
                    list.scroll_to_end(false);
                } else {
                    list.scroll_to_offset(px(0.0), false);
                }
            });
        });
    }

    /// A late picture changes the depth of the passage below it within the same row.
    /// Remember that new depth for the next change of rows, not just this layout.
    pub(super) fn replacing(self, place: Place, card: ElementRef) {
        if self.active.get_untracked()
            && !self.following_newest()
            && !matches!(self.serial.get().2, Some((at, _)) if at == place)
        {
            self.element.keep_below(card);
            self.track_viewport(Viewport::NeedsMeasurement);
            self.remeasure();
        }
    }

    /// Notes a press that changes the height of the `card` at `place`, in the row `key`.
    /// One that shrinks to more than a list's height above the list is taken off screen before it
    /// has a layout. Its row is then scrolled to, and [`Self::keep_in_view`] does the rest.
    pub(super) fn pressed(self, place: Place, key: RowKey, card: ElementRef) {
        let page = self.conversation.page;
        let rows = page.with_untracked(|p| p.mapping);
        self.press(Some((place, rows)));
        let noted = self.serial.get();
        let (card, list) = (card.measure(), self.element.measure());
        spawn(async move {
            let (card, Some(list)) = (card.await, list.await) else {
                return;
            };
            let near = list.page.y - list.frame.size.height;
            let gone = card.is_none_or(|card| card.page.y + card.frame.size.height < near);
            let index = page.with_untracked(|p| p.rows.iter().position(|(k, _)| *k == key));
            if gone
                && self.serial.get() == noted
                && self.current_mapping() == Some(rows)
                && self.active.get_untracked()
                && let Some(index) = index.and_then(|i| u32::try_from(i).ok())
            {
                self.keyboard_scroll(ScrollIntent::Read(HistoryEdge::Older), move |list| {
                    list.scroll_to_index(index, percentage(0.0), px(0.0), false);
                });
                self.press(Some((place, rows)));
            }
        });
    }

    /// Drops what an earlier press still had to scroll, at once: a page key measures first, and a
    /// notch at the clamp moves nothing.
    fn press(self, on: Option<Press>) {
        self.serial.with(|s| *s = (s.0, s.1.wrapping_add(1), on));
    }

    /// Scrolls just far enough to show `buttons` and a focus ring around them, once the card at
    /// `place` has the height its press gave it. Another press, a move by the reader or new rows
    /// drop that, and a list following its end keeps what is above it in place already.
    pub(super) fn keep_in_view(self, place: Place, buttons: ElementRef) {
        let (serial, count, Some(pressed)) = self.serial.get() else {
            return;
        };
        if pressed.0 != place {
            return;
        }
        let rows = pressed.1;
        self.serial.with(|s| s.2 = None);
        let position = self.element.measure_scroll_position();
        let (buttons, list) = (buttons.measure(), self.element.measure());
        spawn(async move {
            let (Some(at), Some(buttons), Some(list)) = (position.await, buttons.await, list.await)
            else {
                return;
            };
            let same =
                self.serial.get() == (serial, count, None) && self.current_mapping() == Some(rows);
            if !same || !self.active.get_untracked() || self.following_newest() {
                return;
            }
            let top = buttons.page.y - list.page.y - px(LIST_TOP + RING_REACH);
            let hidden = untracked(|| self.hidden().bottom);
            let below = buttons.page.y + buttons.frame.size.height + px(RING_REACH)
                - (list.page.y + list.frame.size.height - hidden);
            let distance = if below.0 > 0.0 {
                below
            } else {
                top.min(px(0.0))
            };
            if distance.0 != 0.0 {
                self.keyboard_scroll(ScrollIntent::for_motion(distance), move |list| {
                    list.scroll_to_index(at.index, percentage(0.0), -at.offset - distance, false);
                });
            }
        });
    }

    pub(super) fn move_cursor(self, key: &KeyEvent) {
        if !self.active.get_untracked() || key.modifiers != Modifiers::default() {
            return;
        }
        let down = match key.key.as_ref() {
            "ArrowDown" => true,
            "ArrowUp" => false,
            "PageDown" => return self.page_by(ScrollIntent::FollowAtEnd),
            "PageUp" => return self.page_by(ScrollIntent::Read(HistoryEdge::Older)),
            "End" => return self.latest(),
            "Home" => {
                return self.keyboard_scroll(ScrollIntent::Read(HistoryEdge::Older), |list| {
                    list.scroll_to_offset(px(0.0), false);
                });
            }
            _ => return,
        };
        let c = self.conversation;
        let current = self
            .cursor
            .get_untracked()
            .or_else(|| match c.reading.get_untracked() {
                Reading::At(anchor) => Some(RowKey::Event(anchor.event)),
                Reading::Following | Reading::Paused => None,
            });
        let target = c.page.with_untracked(|page| {
            let at = page.rows.iter().position(|(key, _)| Some(*key) == current);
            let mut messages = page
                .rows
                .iter()
                .enumerate()
                .filter(|(_, (_, row))| matches!(row, Row::Mine(_) | Row::Kumo(_)));
            if down {
                messages.find(|(i, _)| at.is_none_or(|at| *i > at))
            } else {
                messages.rfind(|(i, _)| at.is_none_or(|at| *i < at))
            }
            .map(|(i, &(key, _))| (i, key))
        });
        let toward = if down {
            HistoryEdge::Newer
        } else {
            HistoryEdge::Older
        };
        if let Some((i, key)) = target {
            self.cursor.set(Some(key));
            self.keyboard_scroll(ScrollIntent::Read(toward), move |list| {
                list.scroll_to_index(
                    u32::try_from(i).expect("bounded chat rows"),
                    percentage(0.0),
                    px(0.0),
                    false,
                );
            });
        } else if c.page.with_untracked(|p| {
            if down {
                p.tail == Tail::Evicted
            } else {
                p.older
            }
        }) {
            self.keyboard_scroll(ScrollIntent::Read(toward), move |list| {
                if down {
                    list.scroll_to_end(false);
                } else {
                    list.scroll_to_offset(px(0.0), false);
                }
            });
        }
    }
}
