//! Turning the shown task page from the reader's own scroll: reaching an edge of the list, or
//! pushing against one the page rests at, turns to the page beyond it, and the page that lands is
//! revealed from the edge it continued.

use std::sync::atomic::{AtomicU64, Ordering};

use kumochi_shell_core::tasks::Open;
use kumochi_shell_core::threads::{Paging, Turn};
use nsh_core::element::{
    ElementRef, Interactive, Owner, ReaderScrollEvent, ScrollEvent, Scrollable, Signal, effect,
    request_animation_frame, stored, watch_scroll,
};
use nsh_core::input::WHEEL_LATCH;
use nsh_core::time::{Instant, now};
use nsh_core::{Points, WheelEvent};

use super::TasksState;
use crate::platform::shell::chat::TasksInput;
use crate::platform::shell::chat::tasks::Cards;
use crate::ui::scroll::{CLAMP, vertical};

/// The next mount's reader scope: a native sample names the session it moved in, so a remount
/// with new geometry starts a new one.
static NEXT_SCOPE: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_scope() -> u64 {
    NEXT_SCOPE.fetch_add(1, Ordering::Relaxed)
}

/// The wheel or touchpad scroll going on: when it last moved, and the page it began on. The system's
/// glide after a swipe is heard just as fingers are, so only a scroll that began on the shown page
/// may push against its edge.
#[derive(Clone, Copy, Default)]
struct Push {
    last: Option<Instant>,
    page: Option<Paging>,
}

impl Push {
    /// Takes the next event, heard at `at` over `shown`: whether its scroll began on that page.
    fn began_on(&mut self, shown: Option<Paging>, at: Instant) -> bool {
        let paused = |last: Instant| (at - last).as_secs_f64() * 1000.0 >= WHEEL_LATCH;
        if self.last.replace(at).is_none_or(paused) {
            self.page = shown;
        }
        (shown.zip(self.page)).is_some_and(|(shown, page)| !shown.landed_since(page))
    }
}

/// A mounted list's reader seam: the scope its native samples carry.
#[derive(Clone, Copy)]
pub(super) struct Seam {
    scope: u64,
}

impl Seam {
    pub(super) fn new(state: TasksState) -> Self {
        Self {
            scope: state.reader,
        }
    }

    /// Binds `list`'s reader scroll. At its end it turns to the page after, at its start to the
    /// page before, while `placed` says the shown target owns those turns. The pump holds each
    /// turn: a page turned once waits for its own read, and the page that lands is revealed
    /// from the edge it continued. A scroll that moves nothing sends no sample, so one against an
    /// edge is heard from the wheel.
    pub(super) fn bind<S: Scrollable + Interactive>(
        self,
        list: S,
        at: ElementRef,
        cards: Signal<Cards>,
        state: TasksState,
        placed: fn(Open) -> bool,
        send: impl Fn(TasksInput) + Clone + 'static,
    ) -> S {
        let Self { scope } = self;
        let (owner, pending) = (Owner::current(), stored(None));
        // Where the list is, for the wheel: as last reported, or where the last reveal puts it.
        let (view, push) = (stored(ScrollEvent::default()), stored(Push::default()));
        let shown = move |c: &Cards| {
            let pager = c.pager.as_ref().filter(|pager| placed(pager.open))?;
            Some((pager.paging, pager.reveal))
        };
        let reveal = move |_| {
            let Some((page, turn)) = pending.replace(None) else {
                return;
            };
            if cards.with_untracked(shown).map(|(p, _)| p) != Some(page) || editing(state, cards) {
                return;
            }
            // The report comes later, and never comes if the page before was left at this very
            // place, so until then the old one would stand for the new page.
            match turn {
                Turn::More => {
                    view.with(|view| view.offset.y = Points(0.0));
                    at.scroll_to_offset(Points(0.0), false);
                }
                Turn::Previous => {
                    view.with(|view| view.offset.y = end(view));
                    at.scroll_to_end(false);
                }
                Turn::Retry => {}
            }
        };
        effect(move || {
            let Some((page, Some(turn))) = cards.with(shown) else {
                return;
            };
            if !editing(state, cards) && pending.replace(Some((page, turn))).is_none() {
                owner.run(|| drop(request_animation_frame(reveal)));
            }
        });
        let turn = move |turn| {
            if pending.get().is_some() || editing(state, cards) {
                return;
            }
            let Some(pager) = cards.with(|c| c.pager.clone()) else {
                return;
            };
            if pager.loading || pager.paging.retry || !placed(pager.open) {
                return;
            }
            if pager.offers(turn) {
                send(TasksInput::Page(pager, turn));
            }
        };
        watch_scroll(
            move || at.node(),
            move |now| {
                view.replace(*now);
            },
        );
        let pushed = turn.clone();
        list.on_reader_scroll(Some(scope), move |event: &ReaderScrollEvent| {
            if event.scope == scope
                && let Some(edge) = edge_of(event)
            {
                turn(edge);
            }
        })
        .on_wheel(move |event: &WheelEvent| {
            let shown = cards.with_untracked(|c| c.pager.as_ref().map(|pager| pager.paging));
            if push.with(|push| push.began_on(shown, now()))
                && let Some(edge) = vertical(event).and_then(|delta| edge(&view.get(), delta))
            {
                pushed(edge);
            }
        })
    }
}

/// The edge a committed reader movement entered, if any: a signed displacement into the real
/// end of an overflowing list, with installed geometry to trust its offset.
fn edge_of(event: &ReaderScrollEvent) -> Option<Turn> {
    if !event.offset_installed || !event.geometry_available {
        return None;
    }
    let view = ScrollEvent {
        offset: event.offset,
        content_size: event.content_size,
        size: event.size,
        ..ScrollEvent::default()
    };
    edge(&view, event.delta.y)
}

/// The offset a list rests at its end at; not above zero for one that fits.
fn end(view: &ScrollEvent) -> Points {
    view.content_size.height - view.size.height
}

/// The edge of an overflowing list that a scroll by `delta` is at and heads past, if any.
fn edge(view: &ScrollEvent, delta: Points) -> Option<Turn> {
    let end = end(view).0;
    if view.size.height.0 <= 0.0 || end <= 0.0 {
        return None;
    }
    if delta.0 > 0.0 && view.offset.y.0 + CLAMP >= end {
        return Some(Turn::More);
    }
    if delta.0 < 0.0 && view.offset.y.0 <= CLAMP {
        return Some(Turn::Previous);
    }
    None
}

/// Whether an editor holds words a page turn could take away.
fn editing(state: TasksState, cards: Signal<Cards>) -> bool {
    state.answering.get_untracked().is_some()
        || state.renaming.get_untracked().is_some()
        || state.asking.get_untracked().is_some()
        || cards.with_untracked(|c| c.asking.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::Size;
    use nsh_core::geometry::point;

    fn sample(offset: f32, delta: f32, content: f32, size: f32) -> ReaderScrollEvent {
        ReaderScrollEvent {
            scope: 1,
            offset_installed: true,
            geometry_available: true,
            host: "tasks:page".into(),
            row: None,
            size: Size::new(Points(0.0), Points(size)),
            content_size: Size::new(Points(0.0), Points(content)),
            offset: point(Points(0.0), Points(offset)),
            delta: point(Points(0.0), Points(delta)),
        }
    }

    #[test]
    fn an_edge_is_a_signed_move_into_the_real_end_of_an_overflowing_list() {
        // 1200 of content in 600 of viewport: the end is 600.
        assert_eq!(
            edge_of(&sample(600.0, 1.0, 1200.0, 600.0)),
            Some(Turn::More)
        );
        assert_eq!(
            edge_of(&sample(0.0, -1.0, 1200.0, 600.0)),
            Some(Turn::Previous)
        );
        // One point short of the end, or moving away from it, is inside.
        assert_eq!(edge_of(&sample(599.0, 1.0, 1200.0, 600.0)), None);
        assert_eq!(edge_of(&sample(600.0, -1.0, 1200.0, 600.0)), None);
        assert_eq!(edge_of(&sample(0.0, 1.0, 1200.0, 600.0)), None);
        // No signed movement, no turn.
        assert_eq!(edge_of(&sample(600.0, 0.0, 1200.0, 600.0)), None);
        // A list that fits has no end to reach.
        assert_eq!(edge_of(&sample(600.0, 1.0, 600.0, 600.0)), None);
        // Geometry the core didn't install, or knows nothing of, is not an offset to trust.
        let mut uninstalled = sample(600.0, 1.0, 1200.0, 600.0);
        uninstalled.offset_installed = false;
        assert_eq!(edge_of(&uninstalled), None);
        let mut partial = sample(600.0, 1.0, 1200.0, 600.0);
        partial.geometry_available = false;
        assert_eq!(edge_of(&partial), None);
    }
}
