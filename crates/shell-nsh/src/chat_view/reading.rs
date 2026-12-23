//! Reader position, list measurement and keyboard navigation for one mounted conversation.

use kumochi_shell_core::threads::{
    HistoryEdge,
    chat::{Mapping, Reading, Row, RowKey, Tail},
};
use nsh_core::element::{ElementRef, ReaderScrollEvent, px, request_animation_frame, spawn};
use nsh_core::geometry::{Points, Size, percentage};
use nsh_core::{KeyEvent, ListScrollPosition, WheelEvent, keymap::Modifiers};

use super::{
    Input, LIST_BOTTOM, LIST_SIDE, LIST_TOP, List, PageAttempt, Passage, RowLayout, RowPlace,
    Viewport,
};

fn keeps_local_inset(key: RowKey) -> bool {
    matches!(
        key,
        RowKey::Answer(_) | RowKey::AnswerAfter(..) | RowKey::Notice(_, Some(_))
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScrollIntent {
    CheckEdge,
    Read(HistoryEdge),
    FollowAtEnd,
}

#[derive(Clone, Copy)]
struct Edges {
    start: bool,
    end: bool,
}

impl ScrollIntent {
    fn after_motion(delta: Points) -> Self {
        if delta.0 > 0.0 {
            Self::FollowAtEnd
        } else {
            Self::Read(HistoryEdge::Inside)
        }
    }

    fn preferred(self) -> HistoryEdge {
        match self {
            Self::FollowAtEnd => HistoryEdge::Newer,
            Self::Read(edge) => edge,
            Self::CheckEdge => HistoryEdge::Inside,
        }
    }
}

impl List {
    pub(super) fn restore(self) {
        let c = self.conversation;
        let reading = c.reading.get_untracked();
        let width = self.column_width();
        if reading != Reading::Following
            && width.0 > 0.0
            && self.height.get_untracked().0 > 0.0
            && let Some(place) = c.known_end.get()
            && let Some(index) = c
                .page
                .with_untracked(|p| p.rows.iter().position(|&(k, _)| k == place.key))
        {
            self.delta_basis.replace(None);
            self.element.scroll_to_index(
                u32::try_from(index).expect("bounded chat rows"),
                percentage(0.0),
                px(-place.at_width(width).0),
                false,
            );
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
                let anchored = newest
                    && viewport.is_some()
                    && self.viewport.with(|state| state.measured) == viewport;
                self.remember_end();
                if !anchored {
                    self.element.scroll_to_end(false);
                    self.viewport.with(|state| state.measured = viewport);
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
                    self.element
                        .scroll_to_index(index, percentage(0.0), px(-anchor.offset), false);
                }
            }
        }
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
                let mut left = from_end.0 - LIST_BOTTOM;
                for (i, &(key, _)) in p.rows.iter().enumerate().rev() {
                    let size = *sizes.get(&key).filter(|s| s.width == width)?;
                    left -= size.height.0;
                    if left <= 0.0 || i == 0 {
                        return Some(RowPlace {
                            key,
                            size,
                            inset: px((-left).max(-LIST_TOP)),
                        });
                    }
                }
                None
            })
        })
    }

    pub(super) fn row_layout(self, key: RowKey, size: Size<Points>) {
        let c = self.conversation;
        if !self.active.get_untracked() || size.width.0 <= 0.0 || size.height.0 <= 0.0 {
            return;
        }
        self.sizes.with(|sizes| sizes.insert(key, size));
        if c.reading.get_untracked() == Reading::Following
            && c.page
                .with_untracked(|p| p.rows.last().is_some_and(|r| r.0 == key))
        {
            self.confirm_depth(self.height.get_untracked());
        }
        let RowKey::Event(event) = key else { return };
        if let (Reading::At(mut anchor), Some(mut passage)) =
            (c.reading.get_untracked(), c.passage.get())
            && event == anchor.event
            && event == passage.event
            && size.width != passage.width
        {
            anchor.offset = size.height.0 * passage.fraction;
            passage.width = size.width;
            c.passage.replace(Some(passage));
            c.reading.set(Reading::At(anchor));
            self.restore();
        }
    }

    pub(super) fn scrolled(self, event: &ReaderScrollEvent) {
        #[cfg(all(test, windows))]
        if !event.offset_installed
            || !event.geometry_available
            || event.offset.y.0 <= 160.0
            || event.offset.y.0 >= event.content_size.height.0 - event.size.height.0 - 160.0
        {
            let mapped = self.tag.with_untracked(|tag| event.host.as_str() == tag);
            super::history_probe(format_args!(
                "reader visit={} active={} active_visit={:?} installed={} geometry={} tag_current={mapped} y={} size={} content={} dy={} row={}",
                event.scope,
                self.active.get_untracked(),
                self.visit.get_untracked(),
                event.offset_installed,
                event.geometry_available,
                event.offset.y.0,
                event.size.height.0,
                event.content_size.height.0,
                event.delta.y.0,
                event.row.is_some()
            ));
        }
        if !self.active.get_untracked() || event.delta.y.0 == 0.0 {
            return;
        }
        let c = self.conversation;
        if self.visit.get_untracked() != Some(event.scope) {
            return;
        }
        let Some(current) = self.current_mapping() else {
            return;
        };
        let basis = self.delta_basis.replace(None);
        self.invalidate();
        let (mapping, tail) = c.page.with_untracked(|p| (p.mapping, p.tail));
        if !event.offset_installed {
            self.pause(current);
            self.track_viewport(Viewport::OffsetNotInstalled);
            self.check_edge(Some(event.scope));
            return;
        }
        let same_layout =
            current == mapping && self.tag.with_untracked(|tag| event.host.as_str() == tag);
        if same_layout {
            self.rearm_edge(mapping);
        }
        let size = Size::new(self.width.get_untracked(), self.height.get_untracked());
        if !event.geometry_available || !same_layout || event.size != size {
            #[cfg(all(test, windows))]
            super::history_probe(format_args!(
                "receipt=remeasure visit={} mapping={mapping:?} current={current:?} same_layout={same_layout} same_size={}",
                event.scope,
                event.size == size
            ));
            let compatible = same_layout
                && !event.geometry_available
                && (event.size == Size::default() || event.size == size);
            if compatible {
                self.advance_within_row(basis, event.delta.y);
            }
            self.pause(current);
            let delta = if compatible {
                event.delta.y
            } else {
                Points::ZERO
            };
            self.read_after(ScrollIntent::after_motion(delta));
            return;
        }
        let end = event.offset.y.0 >= (event.content_size.height.0 - event.size.height.0).max(0.0);
        if end && event.delta.y.0 > 0.0 && tail == Tail::Newest {
            self.follow_measured_end(mapping);
            return;
        }
        let edge = self.page_edge(
            Edges {
                start: event.offset.y.0 <= 0.0,
                end,
            },
            ScrollIntent::after_motion(event.delta.y).preferred(),
        );
        let index = event.row.as_deref().and_then(|tag| {
            let (host, index) = tag.rsplit_once(':')?;
            (host == event.host)
                .then(|| index.parse::<usize>().ok())
                .flatten()
        });
        let anchor = index.and_then(|i| {
            c.chat.with(|chat| {
                chat.read(|threads, rows, _| {
                    rows.measured_anchor(threads, mapping, i, event.inset.0.max(0.0))
                })
            })
        });
        let reading = anchor.map_or(Reading::Paused, Reading::At);
        if let Some(a) = anchor {
            self.track_viewport(Viewport::Measured);
            c.passage.replace(
                (event.row_size.height > event.size.height).then(|| Passage {
                    event: a.event,
                    width: event.row_size.width,
                    fraction: (a.offset / event.row_size.height.0).clamp(0.0, 1.0),
                }),
            );
            c.reading.set(reading);
        } else {
            self.confirm_depth(event.content_size.height - event.offset.y);
            self.keep_place();
        }
        if let Some(key) = index.and_then(|i| c.page.with_untracked(|p| p.rows.get(i).map(|r| r.0)))
            && event.row_size.width == self.column_width()
            && event.row_size.height.0 > 0.0
        {
            let place = RowPlace {
                key,
                inset: event.inset,
                size: event.row_size,
            };
            self.confirm_row(place);
            if anchor.is_none() || keeps_local_inset(key) {
                c.known_end.replace(Some(place));
            }
        }
        self.report_reading(mapping, reading, edge);
        if anchor.is_none() {
            self.remeasure();
        }
    }

    pub(super) fn invalidate(self) -> u64 {
        self.serial.with(|s| {
            *s = s.wrapping_add(1);
            *s
        })
    }

    fn row_layout_stamp(self) -> Option<RowLayout> {
        Some(RowLayout {
            visit: self.visit.get_untracked()?,
            mapping: self.conversation.page.with_untracked(|p| p.mapping),
            viewport: Size::new(self.width.get_untracked(), self.height.get_untracked()),
        })
    }

    fn confirm_row(self, place: RowPlace) {
        let layout = self
            .row_layout_stamp()
            .filter(|_| place.inset.0 >= 0.0 && place.inset < place.size.height);
        self.delta_basis
            .replace(layout.map(|layout| (layout, place)));
    }

    fn advance_within_row(self, basis: Option<(RowLayout, RowPlace)>, movement: Points) {
        if let Some((layout, mut place)) = basis
            && Some(layout) == self.row_layout_stamp()
            && place.size.width == self.column_width()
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

    fn attempted_page(self, visit: Option<u64>) -> Option<Mapping> {
        self.viewport.with(|state| {
            let attempt = state.page_attempt.as_mut()?;
            if Some(attempt.visit) != visit {
                return None;
            }
            if let Some(receipt) = &attempt.receipt {
                match receipt.try_recv() {
                    Ok(true) => attempt.receipt = None,
                    Err(async_channel::TryRecvError::Empty) => {}
                    Ok(false) | Err(async_channel::TryRecvError::Closed) => {
                        state.page_attempt = None;
                        state.edge_wake = visit;
                        return None;
                    }
                }
            }
            Some(attempt.mapping)
        })
    }

    fn rearm_edge(self, mapping: Mapping) -> bool {
        if self
            .attempted_page(self.visit.get_untracked())
            .is_some_and(|attempted| attempted != mapping)
        {
            self.viewport.with(|state| state.page_attempt = None);
            true
        } else {
            false
        }
    }

    pub(super) fn wheel(self, visit: Option<u64>, event: &WheelEvent) {
        let (x, y) = event.delta.xy();
        if self.accepts(visit)
            && !event.modifiers.ctrl
            && !event.modifiers.shift
            && y.abs() > x.abs()
            && let Some(mapping) = self.current_mapping()
            && (self.rearm_edge(mapping) || self.viewport.with(|state| state.edge_wake == visit))
        {
            self.check_edge(visit);
        }
    }

    pub(super) fn check_edge(self, visit: Option<u64>) {
        if !self.accepts(visit) {
            #[cfg(all(test, windows))]
            super::history_probe(format_args!("wake=stale_visit visit={visit:?}"));
            return;
        }
        if let Some(attempted) = self.attempted_page(visit) {
            #[cfg(all(test, windows))]
            super::history_probe(format_args!(
                "wake=attempted visit={visit:?} attempted={attempted:?}"
            ));
            return;
        }
        self.viewport.with(|state| state.edge_wake = visit);
        if !self
            .conversation
            .page
            .with_untracked(|p| p.older || p.newer)
        {
            #[cfg(all(test, windows))]
            super::history_probe(format_args!("wake=not_ready visit={visit:?}"));
            return;
        }
        let serial = self.serial.get();
        #[cfg(all(test, windows))]
        super::history_probe(format_args!(
            "wake=scheduled visit={visit:?} serial={serial}"
        ));
        request_animation_frame(move |_| {
            if self.accepts(visit) && self.serial.get() == serial {
                self.read_after(ScrollIntent::CheckEdge);
            } else {
                #[cfg(all(test, windows))]
                super::history_probe(format_args!(
                    "wake=superseded visit={visit:?} serial={serial}"
                ));
            }
        });
    }

    fn page_edge(self, edges: Edges, preferred: HistoryEdge) -> HistoryEdge {
        let visit = self.visit.get_untracked();
        if (!edges.start && !edges.end) || self.attempted_page(visit).is_some() {
            self.viewport.with(|state| state.edge_wake = None);
            return HistoryEdge::Inside;
        }
        let c = self.conversation;
        if c.chat
            .with(|chat| chat.read(|threads, _, _| threads.reading()))
        {
            #[cfg(all(test, windows))]
            super::history_probe(format_args!(
                "edge=read_pending visit={visit:?} start={} end={}",
                edges.start, edges.end
            ));
            self.viewport.with(|state| state.edge_wake = visit);
            return HistoryEdge::Inside;
        }
        let edge = c.page.with_untracked(|p| {
            let older = edges.start && p.older;
            let newer = edges.end && p.newer;
            if older && (!newer || preferred != HistoryEdge::Newer) {
                HistoryEdge::Older
            } else if newer {
                HistoryEdge::Newer
            } else {
                HistoryEdge::Inside
            }
        });
        self.viewport.with(|state| state.edge_wake = None);
        edge
    }

    fn report_reading(self, mapping: Mapping, reading: Reading, edge: HistoryEdge) {
        #[cfg(all(test, windows))]
        if edge != HistoryEdge::Inside {
            super::history_probe(format_args!(
                "proposed={edge:?} visit={:?} mapping={mapping:?} reading={reading:?}",
                self.visit.get_untracked()
            ));
        }
        let receipt = self
            .visit
            .get_untracked()
            .filter(|_| edge != HistoryEdge::Inside)
            .map(|visit| {
                let (admit, receipt) = async_channel::bounded(1);
                self.viewport.with(|state| {
                    state.page_attempt = Some(PageAttempt {
                        visit,
                        mapping,
                        receipt: Some(receipt),
                    });
                });
                admit
            });
        self.send(Input::Scrolled(mapping, reading, edge, receipt));
    }

    fn read_after(self, intent: ScrollIntent) {
        let extent = if !matches!(intent, ScrollIntent::Read(_))
            || self.conversation.page.with_untracked(|p| p.newer)
        {
            HistoryEdge::Newer
        } else {
            HistoryEdge::Inside
        };
        self.at_viewport(extent, move |mapping, pos, height, end| {
            let c = self.conversation;
            if intent == ScrollIntent::FollowAtEnd
                && end
                && c.page.with_untracked(|p| p.tail == Tail::Newest)
            {
                self.follow_measured_end(mapping);
                return;
            }
            let start = pos.is_some_and(|pos| pos.index == 0 && pos.offset.0 <= -LIST_TOP);
            #[cfg(all(test, windows))]
            if intent == ScrollIntent::CheckEdge || start || end {
                super::history_probe(format_args!(
                    "measure_visit={:?} mapping={mapping:?} position={pos:?} start={start} end={end} check={}",
                    self.visit.get_untracked(), intent == ScrollIntent::CheckEdge
                ));
            }
            if intent == ScrollIntent::CheckEdge && !start && !end {
                self.viewport.with(|state| state.edge_wake = None);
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
            if intent == ScrollIntent::CheckEdge && anchor.is_none() {
                #[cfg(all(test, windows))]
                super::history_probe(format_args!("wake=no_anchor mapping={mapping:?}"));
                self.viewport.with(|state| state.edge_wake = None);
                return;
            }
            let edge = self.page_edge(Edges { start, end }, intent.preferred());
            if intent == ScrollIntent::CheckEdge {
                if edge == HistoryEdge::Inside {
                    #[cfg(all(test, windows))]
                    super::history_probe(format_args!("wake=inside mapping={mapping:?}"));
                    return;
                }
                if start && end {
                    self.report_reading(mapping, c.reading.get_untracked(), edge);
                    return;
                }
            }
            self.delta_basis.replace(None);
            if let Some(a) = anchor {
                self.track_viewport(Viewport::Measured);
                c.passage.replace(self.sizes.with(|sizes| {
                    let size = sizes.get(&RowKey::Event(a.event))?;
                    (size.height > height).then(|| Passage {
                        event: a.event,
                        width: size.width,
                        fraction: (a.offset / size.height.0).clamp(0.0, 1.0),
                    })
                }));
                c.reading.set(Reading::At(a));
                self.report_reading(mapping, Reading::At(a), edge);
            } else if edge != HistoryEdge::Inside {
                self.report_reading(mapping, Reading::Paused, edge);
            }
            if let Some(pos) = pos
                && let Some(key) = c
                    .page
                    .with_untracked(|p| p.rows.get(usize::try_from(pos.index).ok()?).map(|r| r.0))
                && let Some(size) = self.sizes.with(|sizes| sizes.get(&key).copied())
                && size.width == self.column_width()
            {
                let place = RowPlace {
                    key,
                    inset: pos.offset,
                    size,
                };
                self.confirm_row(place);
                if anchor.is_none() || keeps_local_inset(key) {
                    c.known_end.replace(Some(place));
                }
            }
        });
    }

    fn keyboard_scroll(self, intent: ScrollIntent, command: impl FnOnce(ElementRef)) {
        let Some(current) = self.current_mapping() else {
            return;
        };
        self.invalidate();
        self.viewport.with(|state| state.page_attempt = None);
        self.delta_basis.replace(None);
        if !(intent == ScrollIntent::FollowAtEnd && self.following_newest()) {
            self.pause(current);
        }
        command(self.element);
        self.read_after(intent);
    }

    fn current_mapping(self) -> Option<Mapping> {
        let c = self.conversation;
        let life = c.page.with_untracked(|p| p.life)?;
        c.chat.with(|chat| {
            (chat.reading_life() == Some(life)).then(|| chat.read(|_, rows, _| rows.mapping()))
        })
    }

    fn pause(self, mapping: Mapping) {
        self.keep_place();
        self.send(Input::Scrolled(
            mapping,
            Reading::Paused,
            HistoryEdge::Inside,
            None,
        ));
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

    fn follow_measured_end(self, mapping: Mapping) {
        self.delta_basis.replace(None);
        self.viewport.with(|state| state.edge_wake = None);
        self.track_viewport(self.followed_viewport());
        self.confirm_depth(self.height.get_untracked());
        self.conversation.passage.replace(None);
        self.conversation.reading.set(Reading::Following);
        self.send(Input::Scrolled(
            mapping,
            Reading::Following,
            HistoryEdge::Newer,
            None,
        ));
    }

    fn track_viewport(self, state: Viewport) {
        if matches!(state, Viewport::Measured | Viewport::FollowingEnd(_)) {
            self.conversation.known_end.replace(None);
        }
        self.viewport
            .with(|viewport| viewport.measured = self.visit.get_untracked().map(|v| (v, state)));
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

    fn at_viewport(
        self,
        toward: HistoryEdge,
        act: impl FnOnce(Mapping, Option<ListScrollPosition>, Points, bool) + 'static,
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
        let serial = self.serial.get();
        let measured = self.element.measure_scroll_position();
        let end =
            (toward == HistoryEdge::Newer).then(|| (self.element.measure(), self.bottom.measure()));
        spawn(async move {
            let position = measured.await;
            let end = if let Some((viewport, bottom)) = end {
                let measured = (viewport.await, bottom.await);
                #[cfg(all(test, windows))]
                if toward == HistoryEdge::Newer {
                    super::history_probe(format_args!(
                        "extent visit={visit:?} serial={serial} mapping={mapping:?} observed_h={} viewport={:?} footer={:?}",
                        height.0,
                        measured.0.map(|v| (v.page.y.0, v.frame.size.height.0)),
                        measured.1.map(|b| (b.page.y.0, b.frame.size.height.0))
                    ));
                }
                matches!(measured, (Some(viewport), Some(bottom))
                    if height.0 > 0.0 && viewport.frame.size.height == height
                        && bottom.frame.size.height.0 > 0.0
                        && bottom.page.y + bottom.frame.size.height <= viewport.page.y + height)
            } else {
                false
            };
            if self.active.get_untracked()
                && self.visit.get_untracked() == visit
                && self.serial.get() == serial
                && self.width.get_untracked() == width
                && self.height.get_untracked() == height
                && c.life.get_untracked() == life
                && c.page.with_untracked(|p| p.mapping) == mapping
                && self.current_mapping() == Some(mapping)
            {
                act(mapping, position, height, end);
            } else {
                #[cfg(all(test, windows))]
                super::history_probe(format_args!(
                    "measure=discarded visit={visit:?} serial={serial} current_serial={} mapping={mapping:?} current_mapping={:?} active={} dimensions_match={}",
                    self.serial.get(),
                    self.current_mapping(),
                    self.active.get_untracked(),
                    self.width.get_untracked() == width && self.height.get_untracked() == height
                ));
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
            } else {
                self.keep_place();
            }
            self.report_reading(mapping, reading, HistoryEdge::Older);
        });
    }

    fn page_by(self, intent: ScrollIntent) {
        let down = intent == ScrollIntent::FollowAtEnd;
        let extent = if down {
            HistoryEdge::Newer
        } else {
            HistoryEdge::Inside
        };
        self.at_viewport(extent, move |mapping, position, height, end| {
            if down
                && end
                && self
                    .conversation
                    .page
                    .with_untracked(|p| p.tail == Tail::Newest)
            {
                if !self.following_newest() {
                    self.invalidate();
                    self.follow_measured_end(mapping);
                }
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
        let intent = ScrollIntent::Read(if down {
            HistoryEdge::Newer
        } else {
            HistoryEdge::Older
        });
        if let Some((i, key)) = target {
            self.cursor.set(Some(key));
            self.keyboard_scroll(intent, move |list| {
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
            self.keyboard_scroll(intent, move |list| {
                if down {
                    list.scroll_to_end(false);
                } else {
                    list.scroll_to_offset(px(0.0), false);
                }
            });
        }
    }
}
