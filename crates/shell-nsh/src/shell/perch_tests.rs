use std::cell::Cell;
use std::time::Duration;

use kumochi_shell_core::presence::perch::target_fixtures::{HOST, OTHER, facts};

use super::*;

/// On `facts(HOST, 0)`'s title bar, and over nothing.
pub(in crate::platform::shell) const BAR: [i32; 2] = [300, 210];
pub(in crate::platform::shell) const AWAY: [i32; 2] = [1500, 900];

/// What was done to his own window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::platform::shell) enum Own {
    Place([i32; 4]),
    Stand(Option<HostId>),
    Hide,
}

#[derive(Default)]
pub(in crate::platform::shell) struct System {
    /// The window under every point its title bar holds, front first.
    pub(in crate::platform::shell) windows: RefCell<Vec<HostFacts>>,
    pub(in crate::platform::shell) reading: Cell<Option<Reading>>,
    pub(in crate::platform::shell) watches: Cell<usize>,
    most: Cell<usize>,
    refuses: Cell<bool>,
    /// Told the next time a point is read, as a watch can be inside a native call.
    inside: RefCell<Vec<(WatchGen, HostChange)>>,
    pub(in crate::platform::shell) notices: Notices,
    pub(in crate::platform::shell) own: RefCell<Vec<Own>>,
    /// How many more moves of his window the system won't make.
    pub(in crate::platform::shell) unmoved: Cell<u32>,
    /// The system won't put his window anywhere.
    pub(in crate::platform::shell) stuck: Cell<bool>,
    /// How a press can take him now.
    pub(in crate::platform::shell) grip: Cell<Option<(HostId, Perched)>>,
    /// The next grip leaves his window under his host's.
    pub(in crate::platform::shell) buried: Cell<bool>,
    /// The next grip to go stays.
    pub(in crate::platform::shell) clings: Cell<bool>,
    /// The host starts to slide off screen as his window is next put above it.
    pub(in crate::platform::shell) slides: Cell<bool>,
}

#[derive(Clone, Default)]
pub(in crate::platform::shell) struct Fake(pub(in crate::platform::shell) Rc<System>);

pub(in crate::platform::shell) struct Watched(Rc<System>);

impl Drop for Watched {
    fn drop(&mut self) {
        self.0.watches.set(self.0.watches.get() - 1);
    }
}

impl Hosts for Fake {
    type Watch = Watched;

    fn at(&self, [x, y]: [i32; 2]) -> Option<HostFacts> {
        for (watch, change) in self.0.inside.take() {
            self.0.notices.tell(watch, change);
        }
        self.0.windows.borrow().iter().copied().find(|facts| {
            let frame = facts.caption.frame;
            (frame.left..frame.right).contains(&x) && (frame.top..frame.bottom).contains(&y)
        })
    }

    fn read(&self, _: HostId) -> Option<Reading> {
        self.0.reading.get()
    }

    fn watch(&self, _: HostId, _: WatchGen, _: &Notices) -> Option<Watched> {
        if self.0.refuses.get() {
            return None;
        }
        self.0.watches.set(self.0.watches.get() + 1);
        self.0.most.set(self.0.most.get().max(self.0.watches.get()));
        Some(Watched(Rc::clone(&self.0)))
    }

    fn place(&self, frame: [i32; 4], _: f32) -> bool {
        self.0.own.borrow_mut().push(Own::Place(frame));
        let left = self.0.unmoved.get();
        self.0.unmoved.set(left.saturating_sub(1));
        left == 0
    }

    fn stand(&self, host: Option<HostId>) -> bool {
        let left = host.is_none() && self.0.grip.get().is_some();
        assert!(!left, "raised off a grip that is still there");
        self.0.own.borrow_mut().push(Own::Stand(host));
        if self.0.slides.take() {
            self.0.reading.set(Some(Reading::Covered));
            return false;
        }
        !self.0.stuck.get()
    }

    fn hide(&self) {
        self.0.own.borrow_mut().push(Own::Hide);
    }

    fn grip(&self, grip: Option<(HostId, Perched)>) -> bool {
        if grip.is_none() && self.0.clings.take() {
            return false;
        }
        self.0.grip.set(grip);
        grip.is_none() || !self.0.buried.take()
    }
}

struct Desk {
    system: Rc<System>,
    perch: Perch<Fake>,
    now: Instant,
}

impl Desk {
    fn new(windows: &[HostFacts]) -> Self {
        let system = Rc::new(System::default());
        system.windows.replace(windows.to_vec());
        system
            .reading
            .set(windows.first().copied().map(Reading::Seen));
        let perch = Perch::new(Fake(Rc::clone(&system)), system.notices.clone());
        Self {
            system,
            perch,
            now: Instant::now(),
        }
    }

    /// Moves the pull `stamp` past the read interval; whether what it offers changed.
    fn moved(&mut self, stamp: u64, at: [i32; 2]) -> bool {
        self.now += Duration::from_millis(60);
        self.perch.moved(stamp, at, self.now)
    }

    /// Carries him over `HOST` in the pull `stamp` with its label on screen.
    fn named(&mut self, stamp: u64) -> WatchGen {
        assert!(self.moved(stamp, BAR), "new");
        let watch = self.perch.offer().expect("offered").watch;
        self.perch.shown(watch);
        watch
    }

    fn told(&mut self, watch: WatchGen, change: HostChange) {
        self.system.notices.tell(watch, change);
    }
}

/// Mutations: take the last offer, shown or not; keep the watch of a pull that ended.
#[test]
fn only_the_window_whose_label_is_on_screen_takes_him() {
    let mut desk = Desk::new(&[facts(HOST, 0)]);
    assert!(desk.moved(1, BAR));
    let offer = desk.perch.offer().expect("offered");
    assert_eq!(desk.perch.released(1, BAR), None, "not on screen yet");
    assert_eq!(desk.system.watches.get(), 0);
    assert_eq!(desk.perch.candidates.watching(), None, "and it's over");
    desk.perch.shown(offer.watch);

    desk.named(2);
    let body = desk.perch.released(2, BAR).expect("seated");
    assert_eq!((body.floor, body.width), ([500.0, 200.0], 32.0));
    assert_eq!(desk.perch.host(), Some(HOST));
    assert_eq!(desk.system.watches.get(), 1, "the label's own watch");

    let mut desk = Desk::new(&[facts(HOST, 0)]);
    desk.named(1);
    desk.system.windows.replace(vec![facts(OTHER, 0)]);
    assert_eq!(desk.perch.released(1, BAR), None, "never another window");
    desk.named(2);
    assert_eq!(desk.perch.cancelled(2), Look::Home);
    assert_eq!(desk.system.watches.get(), 0);
}

/// Mutations: reconcile only on a new window; let the old watch outlive the next one's start; read
/// only on a move.
#[test]
fn the_offer_follows_what_is_under_him_even_at_rest() {
    let mut desk = Desk::new(&[facts(HOST, 0)]);
    let first = desk.named(1);
    assert!(desk.moved(1, AWAY));
    assert_eq!(desk.perch.offer(), None, "over nothing");
    assert_eq!(desk.system.watches.get(), 0);
    let again = desk.named(1);
    assert!(again > first);

    desk.system.windows.replace(vec![facts(OTHER, 0)]);
    desk.told(again, HostChange::Moved);
    assert!(desk.perch.sample(desk.now), "read again at rest");
    let behind = desk.perch.offer().expect("the one behind").watch;
    assert_ne!(behind, again);
    assert_eq!(desk.system.most.get(), 1, "one watch at a time");
    assert_eq!(desk.perch.released(1, BAR), None, "its label isn't shown");

    desk.moved(2, BAR);
    assert!(!desk.perch.moved(2, AWAY, desk.now), "held back");
    let later = desk.now + Duration::from_millis(60);
    assert!(desk.perch.sample(later), "read later");
    assert_eq!(desk.perch.offer(), None);

    let old = desk.named(3);
    desk.moved(3, AWAY);
    desk.named(3);
    desk.perch.shown(old);
    assert!(
        desk.perch.released(3, BAR).is_some(),
        "a late label is no news"
    );
}

/// Mutations: keep the work area the window was first read in, or that display's scale.
#[test]
fn an_offer_has_the_work_area_and_scale_its_window_is_in_now() {
    let mut desk = Desk::new(&[facts(HOST, 0)]);
    let watch = desk.named(1);
    let mut moved = facts(HOST, 0);
    assert_eq!(
        desk.perch.offer().expect("offered").area,
        moved.caption.work_area
    );
    assert_eq!(desk.perch.offer().map(|offer| offer.scale()), Some(1.0));
    moved.caption.work_area.bottom -= 200;
    moved.caption.monitor_dpi = 144;
    moved.caption.layout_dpi = 144;
    desk.system.windows.replace(vec![moved]);
    desk.told(watch, HostChange::Moved);
    assert!(desk.perch.sample(desk.now), "the label may have to move");
    let offer = desk.perch.offer().expect("still offered");
    assert_eq!((offer.watch, offer.area), (watch, moved.caption.work_area));
    assert!((offer.scale() - 1.5).abs() < f64::EPSILON);
}

/// Mutation: take him where the label can't be shown, once it has been elsewhere.
#[test]
fn a_release_on_another_display_than_the_window_s_own_sends_him_home() {
    let mut across = facts(HOST, 0);
    let bar = PhysicalRect {
        bottom: 231,
        ..across.caption.frame
    };
    across.caption.work_area.left = 400;
    across.caption.title_bar = Some(bar);
    across.caption.buttons = Some(PhysicalRect {
        left: 8,
        top: 7,
        right: 68,
        bottom: 21,
    });
    for (at, seated) in [([500, 210], true), (BAR, false)] {
        let mut desk = Desk::new(&[across]);
        assert!(desk.moved(1, [500, 210]), "offered on its own display");
        let watch = desk.perch.offer().expect("offered").watch;
        desk.perch.shown(watch);
        assert_eq!(desk.perch.released(1, at).is_some(), seated);
    }
}

/// Mutation: offer a window nobody watches.
#[test]
fn a_window_that_can_t_be_watched_is_not_offered() {
    let mut desk = Desk::new(&[facts(HOST, 0)]);
    desk.system.refuses.set(true);
    assert!(!desk.moved(1, BAR));
    assert_eq!(desk.perch.offer(), None);
    assert_eq!(desk.perch.released(1, BAR), None);
}

/// Mutations: keep the watch of a pull that ended; end the pull under way on another one's step;
/// begin an old one again.
#[test]
fn a_pull_s_watch_ends_with_it_and_a_late_step_leaves_the_next_one_alone() {
    let mut desk = Desk::new(&[facts(HOST, 0)]);
    let old = desk.named(1);
    desk.perch.cancelled(1);
    assert_eq!((desk.perch.carried(), desk.system.watches.get()), (None, 0));
    assert_eq!(desk.perch.candidates.watching(), None);
    desk.named(2);
    desk.perch.cancelled(1);
    desk.perch.shown(old);
    assert_eq!(desk.perch.released(1, BAR), None);
    assert_eq!(desk.system.watches.get(), 1);
    assert!(desk.perch.released(2, BAR).is_some());
}

/// Mutations: show him where the window was; seat him on one that went while he landed.
#[test]
fn a_change_told_while_he_lands_is_looked_at_before_he_shows() {
    for (change, reading, seated) in [
        (HostChange::Moved, Some(facts(HOST, 50)), Some(550.0)),
        (HostChange::Moved, None, None),
        (HostChange::Gone, Some(facts(HOST, 0)), None),
    ] {
        let mut desk = Desk::new(&[facts(HOST, 0)]);
        let watch = desk.named(1);
        desk.system.inside.replace(vec![(watch, change)]);
        desk.system.reading.set(reading.map(Reading::Seen));
        let body = desk.perch.released(1, BAR);
        assert_eq!(body.map(|body| body.floor[0]), seated);
        assert_eq!(desk.system.watches.get(), usize::from(seated.is_some()));
    }
}

/// Mutations: leave the revision as it was on any one change; keep the watch of a seat that ended.
#[test]
fn every_change_of_the_seat_makes_older_places_stale() {
    let mut desk = Desk::new(&[facts(HOST, 0)]);
    let watch = desk.named(1);
    let home = desk.perch.released(1, BAR).expect("seated");
    let mut last = desk.perch.revision();
    let there = Body {
        floor: [550.0, 200.0],
        ..home
    };
    for (reading, look) in [
        (Reading::Seen(facts(HOST, 50)), Look::Move(there)),
        (Reading::Seen(facts(HOST, 0)), Look::Move(home)),
        (Reading::Covered, Look::Covered),
        (Reading::Seen(facts(HOST, 0)), Look::Move(home)),
    ] {
        desk.system.reading.set(Some(reading));
        desk.told(watch, HostChange::Moved);
        assert_eq!(desk.perch.look(), look);
        assert!(desk.perch.revision() > last, "{look:?}");
        last = desk.perch.revision();
    }
    desk.told(watch, HostChange::Moved);
    assert_eq!(
        desk.perch.look(),
        Look::Stay(true),
        "raised: above it again"
    );
    assert_eq!(desk.perch.look(), Look::Stay(false));
    assert_eq!(desk.perch.revision(), last);

    assert_eq!(desk.perch.call_home(), Look::Home);
    assert!(desk.perch.revision() > last);
    assert_eq!((desk.perch.host(), desk.system.watches.get()), (None, 0));
}

/// Mutations: go home on Esc; go back to the old seat on a miss; let the lifted seat move him; put
/// him where the window was when he was lifted.
#[test]
fn a_pull_off_his_seat_can_give_it_back_until_he_is_let_go() {
    let there = Body {
        floor: [550.0, 200.0],
        width: 32.0,
    };
    for (reading, back) in [
        (Some(Reading::Seen(facts(HOST, 50))), Look::Move(there)),
        (Some(Reading::Covered), Look::Covered),
        (None, Look::Home),
    ] {
        let mut desk = Desk::new(&[facts(HOST, 0)]);
        let watch = desk.named(1);
        desk.perch.released(1, BAR).expect("seated");
        assert!(desk.perch.lift(2, desk.perch.revision()));
        desk.moved(2, AWAY);
        desk.system
            .reading
            .set(Some(Reading::Seen(facts(HOST, 25))));
        desk.told(watch, HostChange::Moved);
        assert_eq!(desk.perch.look(), Look::Stay(false), "he is in the hand");
        desk.system.reading.set(reading);
        desk.told(watch, HostChange::Moved);
        assert_eq!(desk.perch.cancelled(2), back);
        let kept = usize::from(back != Look::Home);
        assert_eq!(desk.system.watches.get(), kept);
    }

    let mut desk = Desk::new(&[facts(HOST, 0)]);
    desk.named(1);
    desk.perch.released(1, BAR).expect("seated");
    assert!(desk.perch.lift(2, desk.perch.revision()));
    desk.moved(2, AWAY);
    assert_eq!(desk.perch.released(2, AWAY), None);
    assert_eq!((desk.perch.host(), desk.system.watches.get()), (None, 0));
}

/// Mutations: keep the seat he was lifted from beside the new one; reuse its place.
#[test]
fn a_new_seat_replaces_the_one_he_was_lifted_from() {
    let mut desk = Desk::new(&[facts(HOST, 0)]);
    let old = desk.named(1);
    let first = desk.perch.released(1, BAR).expect("seated");
    let last = desk.perch.revision();
    assert!(desk.perch.lift(2, desk.perch.revision()));
    desk.system.windows.replace(vec![facts(OTHER, 0)]);
    desk.system
        .reading
        .set(Some(Reading::Seen(facts(OTHER, 0))));
    desk.named(2);
    assert_eq!(
        desk.system.watches.get(),
        2,
        "the old seat's and the label's"
    );
    assert_eq!(desk.perch.released(2, BAR), Some(first), "the same pixels");
    assert!(desk.perch.revision() > last);
    assert_eq!(desk.perch.host(), Some(OTHER));
    assert_eq!(desk.system.watches.get(), 1);
    desk.told(old, HostChange::Gone);
    assert_eq!(desk.perch.look(), Look::Stay(false), "the old window's end");
}
