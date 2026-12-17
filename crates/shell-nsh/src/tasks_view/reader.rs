//! Turning the shown task page from the reader's own scroll: reaching an edge of the list turns
//! to the page beyond it, and the page that lands is revealed from the edge it continued.

use std::sync::atomic::{AtomicU64, Ordering};

use kumochi_shell_core::tasks::Open;
use kumochi_shell_core::threads::{Paging, Turn};
use nsh_core::Points;
use nsh_core::element::{ElementRef, ReaderScrollEvent, Scrollable, Signal, effect, signal};

use super::TasksState;
use crate::platform::shell::chat::TasksInput;
use crate::platform::shell::chat::tasks::Cards;

/// The next mount's reader scope: a native sample names the session it moved in, so a remount
/// with new geometry starts a new one.
static NEXT_SCOPE: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_scope() -> u64 {
    NEXT_SCOPE.fetch_add(1, Ordering::Relaxed)
}

/// Which page a reader's edge turns to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Previous,
    More,
}

impl Edge {
    fn turn(self) -> Turn {
        match self {
            Self::Previous => Turn::Previous,
            Self::More => Turn::More,
        }
    }
}

/// A mounted list's reader seam: the scope its native samples carry, and the page turn sent from
/// it that hasn't landed, so the reveal waits for that page and not another.
#[derive(Clone, Copy)]
pub(super) struct Seam {
    scope: u64,
    sent: Signal<Option<(Edge, Paging)>>,
}

impl Seam {
    pub(super) fn new(state: TasksState) -> Self {
        Self {
            scope: state.reader,
            sent: signal(None),
        }
    }

    /// Binds `list`'s reader scroll. At its end it turns to the page after, at its start to the
    /// page before, while `placed` says the shown target owns those turns. Once a turned page
    /// lands, it reveals that page's leading boundary, or the end a step back continues from.
    pub(super) fn bind<S: Scrollable>(
        self,
        list: S,
        at: ElementRef,
        cards: Signal<Cards>,
        state: TasksState,
        placed: fn(Open) -> bool,
        send: impl Fn(TasksInput) + Clone + 'static,
    ) -> S {
        let Self { scope, sent } = self;
        effect(move || {
            let pager = cards.with(|c| c.pager.clone());
            let Some((edge, offered)) = sent.get() else {
                return;
            };
            let landed = pager
                .as_ref()
                .is_none_or(|pager| !pager.paging.same_page(offered));
            if !landed {
                return;
            }
            sent.set(None);
            // An editor took words since the turn: keep the view, and let the reader act.
            if editing(state, cards) {
                return;
            }
            match edge {
                Edge::More => at.scroll_to_offset(Points(0.0), false),
                Edge::Previous => at.scroll_to_end(false),
            }
        });
        list.on_reader_scroll(Some(scope), move |event: &ReaderScrollEvent| {
            if event.scope != scope {
                return;
            }
            let Some(edge) = edge_of(event) else {
                return;
            };
            if editing(state, cards) {
                return;
            }
            let Some(pager) = cards.with(|c| c.pager.clone()) else {
                return;
            };
            if pager.loading || !placed(pager.open) {
                return;
            }
            let offered = match edge {
                Edge::More => pager.paging.next,
                Edge::Previous => pager.paging.previous,
            };
            if !offered {
                return;
            }
            let paging = pager.paging;
            // The same page once more before its reply: one turn, not a run of them.
            if sent.get_untracked().is_some_and(|(_, sent)| sent == paging) {
                return;
            }
            send(TasksInput::Page(pager, edge.turn()));
            sent.set(Some((edge, paging)));
        })
    }
}

/// The edge a committed reader movement entered, if any: a signed displacement into the real
/// end of an overflowing list, with installed geometry to trust its offset.
fn edge_of(event: &ReaderScrollEvent) -> Option<Edge> {
    if !event.offset_installed || !event.geometry_available || event.size.height.0 <= 0.0 {
        return None;
    }
    let end = event.content_size.height.0 - event.size.height.0;
    if end <= 0.0 || event.delta.y.0 == 0.0 {
        return None;
    }
    if event.delta.y.0 > 0.0 && event.offset.y.0 >= end {
        return Some(Edge::More);
    }
    if event.delta.y.0 < 0.0 && event.offset.y.0 <= 0.0 {
        return Some(Edge::Previous);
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
            inset: Points(0.0),
            row_size: Size::default(),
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
            Some(Edge::More)
        );
        assert_eq!(
            edge_of(&sample(0.0, -1.0, 1200.0, 600.0)),
            Some(Edge::Previous)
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
