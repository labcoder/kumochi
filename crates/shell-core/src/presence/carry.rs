//! Candidate sampling and the decision to publish a drop. The shell supplies the native
//! reads, watch, timer, label and queue drains.

use std::fmt;
use std::time::{Duration, Instant};

use super::drag::Generation;
use super::perch::{
    Check, Drop, Extents, Placement, Seat, Spot, Targeting, WindowTarget, seat_target, stand,
};
use crate::platform::host::{HostChange, HostFacts, HostId, Label, WatchGen};

/// The perched body's side and the task card, in logical pixels.
// shortcut: the card is the peek's size; C2b-3 sizes it from the text panel it opens.
const EXTENTS: Extents = Extents {
    body: 56,
    card: [380, 124],
};

/// The least time between two candidate reads under a moving pointer. A pointer that comes
/// to rest inside it gets one trailing read at its end.
const READ_INTERVAL: Duration = Duration::from_millis(50);

/// The carry's candidate reads, apart from the watch they ask for.
#[derive(Default)]
pub struct Candidates {
    targeting: Targeting,
    /// Where the pointer was at the last read, and when; a host event for the watched
    /// generation clears it, so the next frame reads again under a still pointer.
    read_at: Option<([i32; 2], Instant)>,
    /// When a move that the interval held back is read.
    due: Option<Instant>,
    /// The watched generation's title as last read.
    title: Option<(WatchGen, Label)>,
}

/// What a frame's read asks Presence to do.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sample {
    /// Nothing to change.
    Same,
    /// A new candidate: watch it under `w` and label it.
    Arm(HostId, WatchGen, Label),
    /// The watched candidate's title changed: relabel it, keeping the watch.
    Retitle(Label),
}

impl fmt::Debug for Sample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Same => f.write_str("Same"),
            Self::Arm(id, watch, title) => f
                .debug_tuple("Arm")
                .field(id)
                .field(watch)
                .field(title)
                .finish(),
            Self::Retitle(title) => f.debug_tuple("Retitle").field(title).finish(),
        }
    }
}

/// A queued event that can affect a carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Ends whatever carry is under way, whichever drag it belongs to, so it cannot publish. A
    /// stamped step such as a drag's own Esc is checked against the live drag before it becomes
    /// this, in a drain too.
    Cancel,
    /// A watched host changed.
    HostChanged {
        /// The generation that reported the change.
        watch: WatchGen,
        /// What happened to the host.
        change: HostChange,
    },
}

impl Candidates {
    /// The read for one frame of `drag` with the pointer at `point` at `now`. `query` runs
    /// only when a host event made the last read stale, or the pointer moved and
    /// `READ_INTERVAL` has passed since the last read; a move held back sets `due`.
    pub fn sample(
        &mut self,
        drag: Generation,
        point: [i32; 2],
        now: Instant,
        query: impl FnOnce([i32; 2]) -> Option<WindowTarget>,
    ) -> Sample {
        if !self.targeting.carries(drag) {
            if !self.targeting.begin(drag) {
                return Sample::Same;
            }
            self.read_at = None;
            self.title = None;
        }
        if let Some((at, when)) = self.read_at {
            if at == point {
                self.due = None;
                return Sample::Same;
            }
            if now < when + READ_INTERVAL {
                self.due = Some(when + READ_INTERVAL);
                return Sample::Same;
            }
        }
        self.read_at = Some((point, now));
        self.due = None;
        let target = query(point);
        if let Some((id, w)) = self.targeting.candidate(drag, target.as_ref())
            && let Some(target) = target
        {
            self.title = Some((w, target.label));
            return Sample::Arm(id, w, target.label);
        }
        let watching = self.targeting.watching();
        match (target, &mut self.title) {
            (Some(target), Some((w, title))) if Some(*w) == watching && *title != target.label => {
                *title = target.label;
                Sample::Retitle(target.label)
            }
            _ => Sample::Same,
        }
    }

    /// Applies a queued event. A change to the watched host makes the last read stale.
    pub fn event(&mut self, event: Event) {
        match event {
            Event::Cancel => self.targeting.end(),
            Event::HostChanged { watch, change } => {
                if self.watching() == Some(watch) {
                    self.stale();
                }
                self.targeting.host_changed(watch, change);
            }
        }
    }

    /// Whether this drag is the carry being sampled.
    pub fn carries(&self, drag: Generation) -> bool {
        self.targeting.carries(drag)
    }

    /// The generation that should keep its watch and label.
    pub fn watching(&self) -> Option<WatchGen> {
        self.targeting.watching()
    }

    /// The watch could not be installed; that generation cannot publish a drop.
    pub fn watch_failed(&mut self, watch: WatchGen) {
        self.targeting.watch_failed(watch);
    }

    /// The deadline of a read held back by the interval.
    pub fn due(&self) -> Option<Instant> {
        self.due
    }

    /// The next sample reads, whatever the pointer and the interval say.
    pub fn stale(&mut self) {
        self.read_at = None;
    }

    /// Ends the carry and clears its reads.
    pub fn end(&mut self) {
        self.targeting.end();
        self.read_at = None;
        self.due = None;
        self.title = None;
    }
}

/// §10.4's drop on `Released` in `drag`: the first check, a drain, the second check, a
/// second drain and the publish, each once. `query` reads the window under the release point
/// now, `from` is the body's top-left, and `drain` handles every queued event.
pub fn decide<S>(
    owner: &mut S,
    drag: Generation,
    candidates: fn(&mut S) -> &mut Candidates,
    query: impl Fn() -> Option<WindowTarget>,
    from: [i32; 2],
    mut drain: impl FnMut(&mut S),
) -> Option<Placement> {
    if candidates(owner)
        .targeting
        .first_check(drag, query().as_ref())
        == Check::Return
    {
        return None;
    }
    drain(owner);
    let Drop::Ready(_, w) =
        candidates(owner)
            .targeting
            .second_check(query().as_ref(), from, EXTENTS)
    else {
        return None;
    };
    drain(owner);
    candidates(owner).targeting.publish(drag, w)
}

/// The card-less drop on a release at `point` in `drag`: Kumo's seat on the window `named`, the
/// generation whose label was showing, or `None` and he goes home. It never takes another window,
/// even one now under the point. `query` reads that point once, between two drains of every queued
/// event. `drag`'s carry is over either way, and a later one is left alone; on a seat, `named`'s
/// running watch becomes the seat's.
pub fn land<S>(
    owner: &mut S,
    drag: Generation,
    named: WatchGen,
    point: [i32; 2],
    candidates: fn(&mut S) -> &mut Candidates,
    query: impl FnOnce([i32; 2]) -> Option<HostFacts>,
    mut drain: impl FnMut(&mut S),
) -> Option<Seat> {
    drain(owner);
    let facts = query(point);
    let target = facts.and_then(|facts| seat_target(&facts, point));
    let check = candidates(owner)
        .targeting
        .first_check(drag, target.as_ref());
    let body = match facts.as_ref().map(stand) {
        Some(Spot::At(body)) if check == Check::Proceed => Some(body),
        _ => None,
    };
    if body.is_some() {
        drain(owner);
    }
    let carried = candidates(owner);
    let seat = body.and_then(|body| {
        let (host, changed) = carried.targeting.hand_over(drag, named)?;
        let mut seat = Seat::new(host, named, body);
        if changed {
            seat.host_changed(named, HostChange::Moved);
        }
        Some(seat)
    });
    if carried.carries(drag) {
        carried.end();
    }
    seat
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    use super::{Candidates, Event, READ_INTERVAL, Sample, decide, land};
    use crate::platform::host::{
        HostChange, HostFacts, HostId, Label, PhysicalRect, Reading, WatchGen,
    };
    use crate::presence::kumo::Body;
    use crate::presence::perch::target_fixtures::{
        HOST, OTHER, drag, facts, host, placement_above, watch,
    };
    use crate::presence::perch::{Answer, Placement, Seat, WindowTarget};

    /// The perch on `host(HOST, 0)` at `EXTENTS`: centred above the caption, with the card on
    /// the left, since on the right it would cover the caption buttons.
    const PERCH: Placement = placement_above(
        PhysicalRect {
            left: 418,
            top: 144,
            right: 474,
            bottom: 200,
        },
        PhysicalRect {
            left: 34,
            top: 144,
            right: 414,
            bottom: 268,
        },
    );

    struct Owner {
        candidates: Candidates,
        /// What each drain finds queued, in order.
        queued: [Vec<Event>; 2],
        drains: usize,
    }

    /// A drop in drag 1 over `HOST`, armed as `w`, with `queued` waiting at each drain.
    fn drop(queued: impl FnOnce(WatchGen) -> [Vec<Event>; 2]) -> (Option<Placement>, usize) {
        let (candidates, w, _) = watching();
        let mut owner = Owner {
            candidates,
            queued: queued(w),
            drains: 0,
        };
        let placed = decide(
            &mut owner,
            drag(1),
            |owner| &mut owner.candidates,
            || Some(host(HOST, 0)),
            [418, 144],
            |owner| {
                for event in std::mem::take(&mut owner.queued[owner.drains]) {
                    owner.candidates.event(event);
                }
                owner.drains += 1;
            },
        );
        (placed, owner.drains)
    }

    /// A release at `STILL` in drag 1 of a carry labelled `HOST`, naming `named` or that label's
    /// watch, over what `under` reads there, with `queued` waiting at each drain.
    fn landed(
        named: Option<WatchGen>,
        under: Option<HostFacts>,
        queued: impl FnOnce(WatchGen) -> [Vec<Event>; 2],
    ) -> (Option<Seat>, Owner) {
        let (candidates, w, _) = watching();
        let mut owner = Owner {
            candidates,
            queued: queued(w),
            drains: 0,
        };
        let seat = land(
            &mut owner,
            drag(1),
            named.unwrap_or(w),
            STILL,
            |owner| &mut owner.candidates,
            |point| {
                assert_eq!(point, STILL);
                under
            },
            |owner| {
                for event in std::mem::take(&mut owner.queued[owner.drains]) {
                    owner.candidates.event(event);
                }
                owner.drains += 1;
            },
        );
        (seat, owner)
    }

    /// Mutations: start the seat under a new generation; keep the carry's claim on the watch.
    #[test]
    fn a_release_over_the_named_window_seats_kumo_under_the_same_watch() {
        let (seat, owner) = landed(None, Some(facts(HOST, 0)), |_| [vec![], vec![]]);
        let mut seat = seat.expect("he lands");
        assert_eq!((seat.host(), seat.watch()), (HOST, watch(1)));
        let body = Body {
            floor: [500.0, 200.0],
            width: 32.0,
        };
        assert_eq!(seat.body(), Some(body));
        assert_eq!(seat.look(|_| panic!("nothing changed")), Answer::Stay);
        assert_eq!(owner.candidates.watching(), None);
    }

    /// Mutations: skip either drain; drop the change the second one found.
    #[test]
    fn a_change_during_the_drop_is_never_lost() {
        for queued in [|w| [vec![gone(w)], vec![]], |w| [vec![], vec![gone(w)]]] {
            assert!(landed(None, Some(facts(HOST, 0)), queued).0.is_none());
        }
        for queued in [
            |_| [vec![Event::Cancel], vec![]],
            |_| [vec![], vec![Event::Cancel]],
        ] {
            assert!(landed(None, Some(facts(HOST, 0)), queued).0.is_none());
        }
        let (seat, _) = landed(None, Some(facts(HOST, 0)), |w| [vec![], vec![moved(w)]]);
        let answer = seat
            .expect("a move keeps the seat")
            .look(|_| Some(Reading::Seen(facts(HOST, 50))));
        assert!(matches!(answer, Answer::Move(body) if (body.floor[0] - 550.0).abs() < 1e-9));
    }

    /// Mutations: arm what's under the release; accept any live watch.
    #[test]
    fn a_release_never_takes_a_window_the_label_did_not_name() {
        let quiet = |_| [vec![], vec![]];
        assert!(landed(None, Some(facts(OTHER, 0)), quiet).0.is_none());
        assert!(landed(None, None, quiet).0.is_none(), "nothing under it");
        assert!(
            landed(Some(watch(2)), Some(facts(HOST, 0)), quiet)
                .0
                .is_none(),
            "another label's watch"
        );
        let mut full = facts(HOST, 0);
        full.caption.captioned = false;
        full.caption.work_area = full.caption.frame;
        assert!(landed(None, Some(full), quiet).0.is_none(), "no place");
    }

    /// Mutation: let a late read begin the carry again.
    #[test]
    fn a_read_after_the_release_starts_nothing() {
        let (_, mut owner) = landed(None, None, |_| [vec![], vec![]]);
        let late = owner.candidates.sample(
            drag(1),
            [401, 210],
            Instant::now() + 2 * READ_INTERVAL,
            |_| panic!("no read after the end"),
        );
        assert_eq!(late, Sample::Same);
        assert_eq!(owner.candidates.watching(), None);
    }

    fn arm(candidates: &mut Candidates, n: u64, id: HostId) -> WatchGen {
        let read = |_: [i32; 2]| Some(host(id, 0));
        match candidates.sample(drag(n), STILL, Instant::now(), read) {
            Sample::Arm(armed, w, _) if armed == id => w,
            other => panic!("carry {n} arms: {other:?}"),
        }
    }

    /// Mutation: remember only the last carry to end.
    #[test]
    fn a_late_read_of_any_earlier_carry_leaves_the_current_one_alone() {
        let mut candidates = Candidates::default();
        for n in [1, 2] {
            arm(&mut candidates, n, HOST);
            candidates.end();
        }
        let w = arm(&mut candidates, 3, HOST);
        for n in [1, 2] {
            let late = candidates.sample(drag(n), STILL, Instant::now(), |_| {
                panic!("no read for an earlier carry")
            });
            assert_eq!(late, Sample::Same);
        }
        assert!(candidates.carries(drag(3)));
        assert_eq!(candidates.watching(), Some(w));
    }

    /// The next carry begins before the old drop runs, or in either of its drains. Mutation: end
    /// whatever carry is under way.
    #[test]
    fn an_old_drop_leaves_the_next_carry_and_its_watch_alone() {
        for begins in 0..3 {
            let (mut candidates, w, _) = watching();
            let mut next = None;
            if begins == 0 {
                next = Some(arm(&mut candidates, 2, OTHER));
            }
            let mut owner = (candidates, next, 0);
            let seat = land(
                &mut owner,
                drag(1),
                w,
                STILL,
                |owner| &mut owner.0,
                |_| Some(facts(HOST, 0)),
                |owner| {
                    owner.2 += 1;
                    if owner.2 == begins {
                        owner.1 = Some(arm(&mut owner.0, 2, OTHER));
                    }
                },
            );
            assert!(seat.is_none(), "begins at {begins}");
            let (candidates, next, _) = owner;
            assert!(candidates.carries(drag(2)));
            assert!(next.is_some() && candidates.watching() == next);
        }
    }

    fn gone(w: WatchGen) -> Event {
        Event::HostChanged {
            watch: w,
            change: HostChange::Gone,
        }
    }

    #[test]
    fn an_unchanged_host_publishes_its_placement_after_both_drains() {
        assert_eq!(drop(|_| [vec![], vec![]]).0, Some(PERCH));
    }

    #[test]
    fn a_host_gone_in_the_final_drain_publishes_nothing() {
        assert_eq!(drop(|w| [vec![], vec![gone(w)]]), (None, 2));
    }

    #[test]
    fn a_host_gone_in_the_first_drain_returns_before_the_second() {
        assert_eq!(drop(|w| [vec![gone(w)], vec![]]), (None, 1));
    }

    #[test]
    fn cancellation_in_either_drain_ends_the_drop() {
        assert_eq!(drop(|_| [vec![Event::Cancel], vec![]]), (None, 1));
        assert_eq!(drop(|_| [vec![], vec![Event::Cancel]]), (None, 2));
    }

    #[test]
    fn a_stale_generation_in_the_final_drain_changes_nothing() {
        assert_eq!(drop(|_| [vec![], vec![gone(watch(2))]]), (Some(PERCH), 2));
    }

    /// The pointer, still, over `HOST`'s caption.
    const STILL: [i32; 2] = [400, 210];

    fn titled(id: HostId, title: &str) -> WindowTarget {
        let mut target = host(id, 0);
        target.label = Label::new(&title.encode_utf16().collect::<Vec<_>>());
        target
    }

    fn moved(w: WatchGen) -> Event {
        Event::HostChanged {
            watch: w,
            change: HostChange::Moved,
        }
    }

    /// A carry in drag 1 watching `HOST` titled Alpha under `STILL`, read at the instant
    /// it returns.
    fn watching() -> (Candidates, WatchGen, Instant) {
        let mut candidates = Candidates::default();
        let alpha = titled(HOST, "Alpha");
        let t0 = Instant::now();
        let Sample::Arm(id, w, title) = candidates.sample(drag(1), STILL, t0, |_| Some(alpha))
        else {
            panic!("the first read arms");
        };
        assert_eq!((id, title), (HOST, alpha.label));
        (candidates, w, t0)
    }

    #[test]
    fn a_new_or_empty_title_relabels_the_same_watch() {
        let (mut candidates, w, mut now) = watching();
        let [alpha, beta, empty] = ["Alpha", "Beta", ""].map(|title| titled(HOST, title));
        let mut at = STILL;
        let mut read = |candidates: &mut Candidates, target: WindowTarget| {
            at[0] += 1;
            now += READ_INTERVAL;
            candidates.sample(drag(1), at, now, |_| Some(target))
        };
        assert_eq!(
            read(&mut candidates, alpha),
            Sample::Same,
            "an unchanged title"
        );
        assert_eq!(read(&mut candidates, beta), Sample::Retitle(beta.label));
        assert_eq!(read(&mut candidates, beta), Sample::Same, "unchanged again");
        assert_eq!(read(&mut candidates, empty), Sample::Retitle(empty.label));
        assert_eq!(
            candidates.watching(),
            Some(w),
            "the watch and generation stay"
        );
    }

    #[test]
    fn a_still_pointer_reads_again_only_after_its_own_host_changes() {
        let (mut candidates, w, t0) = watching();
        let unread =
            |_: [i32; 2]| -> Option<WindowTarget> { panic!("no read under a still pointer") };
        assert_eq!(candidates.sample(drag(1), STILL, t0, unread), Sample::Same);
        candidates.event(moved(watch(2)));
        assert_eq!(
            candidates.sample(drag(1), STILL, t0, unread),
            Sample::Same,
            "another generation's event"
        );
        candidates.event(moved(w));
        assert_eq!(candidates.watching(), Some(w), "a move alone keeps it");
        assert_eq!(
            candidates.sample(drag(1), STILL, t0, |_| None),
            Sample::Same
        );
        assert_eq!(candidates.watching(), None, "moved away from the pointer");
        candidates.event(moved(w));
        assert_eq!(
            candidates.sample(drag(1), STILL, t0, unread),
            Sample::Same,
            "a late event for the candidate it left"
        );
    }

    #[test]
    fn a_host_gone_under_a_still_pointer_arms_the_window_now_under_it() {
        let (mut candidates, w, t0) = watching();
        candidates.event(gone(w));
        assert_eq!(candidates.watching(), None);
        let beneath = titled(OTHER, "Beneath");
        let sample = candidates.sample(drag(1), STILL, t0, |_| Some(beneath));
        assert_eq!(sample, Sample::Arm(OTHER, watch(2), beneath.label));
    }

    #[test]
    fn a_move_inside_the_interval_then_rest_reads_once_at_the_deadline() {
        let (mut candidates, _, t0) = watching();
        let reads = Cell::new(0);
        let beta = titled(HOST, "Beta");
        let read = |_: [i32; 2]| {
            reads.set(reads.get() + 1);
            Some(beta)
        };
        let rest = [STILL[0] + 5, STILL[1]];
        let ms = |ms| t0 + Duration::from_millis(ms);
        assert_eq!(candidates.sample(drag(1), rest, ms(10), read), Sample::Same);
        assert_eq!(
            (reads.get(), candidates.due()),
            (0, Some(t0 + READ_INTERVAL)),
            "held back to the deadline"
        );
        assert_eq!(
            candidates.sample(drag(1), rest, t0 + READ_INTERVAL, read),
            Sample::Retitle(beta.label),
            "the label settles under the resting pointer"
        );
        assert_eq!((reads.get(), candidates.due()), (1, None));
        assert_eq!(
            candidates.sample(drag(1), rest, ms(200), read),
            Sample::Same
        );
        assert_eq!(reads.get(), 1, "exactly one read");
    }

    #[test]
    fn a_stale_read_runs_at_once_inside_the_interval() {
        let (mut candidates, _, t0) = watching();
        let reads = Cell::new(0);
        let read = |_: [i32; 2]| {
            reads.set(reads.get() + 1);
            Some(titled(OTHER, "Beneath"))
        };
        let released = [STILL[0] + 9, STILL[1]];
        let soon = t0 + Duration::from_millis(5);
        assert_eq!(
            candidates.sample(drag(1), released, soon, read),
            Sample::Same
        );
        assert_eq!(reads.get(), 0, "held back");
        candidates.stale();
        assert!(matches!(
            candidates.sample(drag(1), released, soon, read),
            Sample::Arm(OTHER, ..)
        ));
        assert_eq!(
            (reads.get(), candidates.due()),
            (1, None),
            "the release reads now"
        );
    }

    #[test]
    fn sample_debug_does_not_expose_window_titles() {
        let sentinel = "window title sentinel";
        let target = titled(HOST, sentinel);
        let bytes = format!("{:?}", sentinel.as_bytes());
        let units = format!("{:?}", target.label.units());
        for sample in [
            Sample::Arm(HOST, watch(1), target.label),
            Sample::Retitle(target.label),
        ] {
            let debug = format!("{sample:?}");
            assert!(!debug.contains(sentinel));
            assert!(!debug.contains(&bytes[1..bytes.len() - 1]));
            assert!(!debug.contains(&units[1..units.len() - 1]));
        }
    }
}
