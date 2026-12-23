use std::cell::Cell;
use std::time::Duration;

use kumochi_shell_core::presence::perch::target_fixtures::{HOST, OTHER, facts};

use super::*;

/// On `facts(HOST, 0)`'s title bar, and over nothing.
pub(in crate::platform::shell) const BAR: [i32; 2] = [300, 210];
pub(in crate::platform::shell) const AWAY: [i32; 2] = [1500, 900];

#[derive(Default)]
pub(in crate::platform::shell) struct System {
    /// The window under every point its frame holds, front first.
    pub(in crate::platform::shell) windows: RefCell<Vec<HostFacts>>,
    pub(in crate::platform::shell) watches: Cell<usize>,
    most: Cell<usize>,
    refuses: Cell<bool>,
    pub(in crate::platform::shell) notices: Notices,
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
        self.0.windows.borrow().iter().copied().find(|facts| {
            let frame = facts.caption.frame;
            (frame.left..frame.right).contains(&x) && (frame.top..frame.bottom).contains(&y)
        })
    }

    fn watch(&self, _: HostId, _: WatchGen, _: &Notices) -> Option<Watched> {
        if self.0.refuses.get() {
            return None;
        }
        self.0.watches.set(self.0.watches.get() + 1);
        self.0.most.set(self.0.most.get().max(self.0.watches.get()));
        Some(Watched(Rc::clone(&self.0)))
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

    /// Carries him over a window in the pull `stamp`; its watch.
    fn offered(&mut self, stamp: u64) -> WatchGen {
        assert!(self.moved(stamp, BAR), "new");
        self.perch.offer().expect("offered").watch
    }
}

/// Mutations: reconcile only on a new window; let the old watch outlive the next one's start; read
/// only on a move.
#[test]
fn the_offer_follows_what_is_under_him_even_at_rest() {
    let mut desk = Desk::new(&[facts(HOST, 0)]);
    let first = desk.offered(1);
    assert!(desk.moved(1, AWAY));
    assert_eq!(desk.perch.offer(), None, "over nothing");
    assert_eq!(desk.system.watches.get(), 0);
    let again = desk.offered(1);
    assert!(again > first);

    desk.system.windows.replace(vec![facts(OTHER, 0)]);
    desk.system.notices.tell(again, HostChange::Moved);
    assert!(desk.perch.sample(desk.now), "read again at rest");
    let behind = desk.perch.offer().expect("the one behind").watch;
    assert_ne!(behind, again);
    assert_eq!(desk.system.most.get(), 1, "one watch at a time");

    assert!(!desk.perch.moved(1, AWAY, desk.now), "held back");
    let later = desk.now + Duration::from_millis(60);
    assert!(desk.perch.sample(later), "read later");
    assert_eq!(desk.perch.offer(), None);
}

/// Mutation: offer a window nobody watches.
#[test]
fn a_window_that_can_t_be_watched_is_not_offered() {
    let mut desk = Desk::new(&[facts(HOST, 0)]);
    desk.system.refuses.set(true);
    assert!(!desk.moved(1, BAR));
    assert_eq!(desk.perch.offer(), None);
}

/// Mutations: keep the watch of a pull that ended; end the pull under way on another one's step.
#[test]
fn a_pull_s_watch_ends_with_it_and_a_late_step_leaves_the_next_one_alone() {
    let mut desk = Desk::new(&[facts(HOST, 0)]);
    desk.offered(1);
    desk.perch.ended(1);
    assert_eq!((desk.perch.carried(), desk.system.watches.get()), (None, 0));
    assert_eq!(desk.perch.candidates.watching(), None);
    let next = desk.offered(2);
    desk.perch.ended(1);
    assert_eq!(desk.perch.offer().map(|offer| offer.watch), Some(next));
    assert_eq!(desk.system.watches.get(), 1);
    desk.perch.quit();
    assert_eq!((desk.perch.offer(), desk.system.watches.get()), (None, 0));
}
