//! Kumo pulled off his perch: one stamped press, the place it took him from and his pose, owned
//! here whichever view draws him. A view that goes takes nothing with it, and the next one draws
//! him where he is. How it works: docs/development/kumo.md, "The pull".

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Instant;

use kumochi_shell_core::presence::kumo::{Body, HELD_WIDTH, Lift, Motion, PEEK_WIDTH, PERCH_WIDTH};

use super::DockGeometry;
use super::perch::Offer;
use super::pointer::PullInput;
use crate::ui::kumo::pull_body;

/// Whether Kumo can be pulled. Off, he takes no press on any perch and the pump admits none.
pub(crate) const PULL_ENABLED: bool = false;

/// The perch a press took Kumo from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Origin {
    /// The dock's open peek, held open for the pull.
    Dock,
    /// Another app's window, where he rested as this body.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no perch on another app exists yet")
    )]
    App(Body),
}

impl Origin {
    /// How wide he is carried from a perch where he rests `width` wide.
    fn held_width(self, width: f64) -> f64 {
        let rest = match self {
            Self::Dock => PEEK_WIDTH,
            Self::App(_) => PERCH_WIDTH,
        };
        width * HELD_WIDTH / rest
    }
}

/// Kumo off his perch, as the view draws him.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Off {
    pub(crate) body: Body,
    /// The window he would be dropped on.
    pub(crate) offer: Option<Offer>,
}

/// The offer carries screen text: only whether there is one shows.
impl fmt::Debug for Off {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Off({:?}, offer: {})", self.body, self.offer.is_some())
    }
}

#[derive(Clone, Copy)]
struct Live {
    /// The press that holds him, until its one ending.
    held: Option<u64>,
    origin: Origin,
    lift: Lift,
}

struct State {
    enabled: bool,
    dock: Cell<Option<DockGeometry>>,
    live: Cell<Option<Live>>,
    offer: Cell<Option<Offer>>,
    /// The pointer moved him since the last sample.
    moved: Cell<bool>,
    /// The last sample asked for another frame, which will read what changed since.
    framing: Cell<bool>,
    /// How many windows the view has open for him: his own and his puffs' sheet.
    windows: Cell<u8>,
    view: RefCell<Weak<dyn Fn()>>,
}

/// The one pull, shared by the pump, which decides it, and the view, which draws it.
#[derive(Clone)]
pub(crate) struct KumoPull(Rc<State>);

impl Default for KumoPull {
    fn default() -> Self {
        Self::switched(PULL_ENABLED)
    }
}

impl std::fmt::Debug for KumoPull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("KumoPull").field(&self.held()).finish()
    }
}

impl KumoPull {
    #[expect(clippy::fn_params_excessive_bools, reason = "the one switch")]
    fn switched(enabled: bool) -> Self {
        Self(Rc::new(State {
            enabled,
            dock: Cell::new(None),
            live: Cell::new(None),
            offer: Cell::new(None),
            moved: Cell::new(false),
            framing: Cell::new(false),
            windows: Cell::new(0),
            view: RefCell::new(Weak::<fn()>::new()),
        }))
    }

    /// A pull with the switch on.
    #[cfg(test)]
    pub(crate) fn enabled() -> Self {
        Self::switched(true)
    }

    /// The stamp of the press that holds him.
    pub(crate) fn held(&self) -> Option<u64> {
        self.0.live.get()?.held
    }

    /// Whether he is held off the peek, which stays open for him.
    pub(super) fn holds_dock(&self) -> bool {
        self.0
            .live
            .get()
            .is_some_and(|live| live.held.is_some() && live.origin == Origin::Dock)
    }

    /// Takes the press `stamp` at `at` on his perch at `origin`; whether it holds him. One he is
    /// already held by, or no perch, takes nothing. A body on its way home is caught where it is.
    pub(crate) fn grab(&self, stamp: u64, origin: Origin, at: [i32; 2], now: Instant) -> bool {
        if !self.0.enabled || self.held().is_some() {
            return false;
        }
        let Some(home) = self.home(origin) else {
            return false;
        };
        let shown = self.0.live.get().map_or(home, |live| live.lift.body(now));
        self.0.offer.set(None);
        self.show(Some(Live {
            held: Some(stamp),
            origin,
            lift: Lift::grab(shown, at, origin.held_width(home.width), now),
        }));
        true
    }

    /// Applies the held press's `input`. Anything but a move ends it, and he goes back to his
    /// perch, or is just there again when the press never took the pointer.
    pub(crate) fn step(&self, input: PullInput, now: Instant) {
        let Some(mut live) = self.0.live.get().filter(|live| live.held.is_some()) else {
            return;
        };
        if let PullInput::Move(at) | PullInput::Up(at) = input {
            live.lift.follow(at);
        }
        if matches!(input, PullInput::Move(_)) {
            self.0.moved.set(true);
            self.show(Some(live));
            return;
        }
        live.held = None;
        self.0.offer.set(None);
        let home = self
            .home(live.origin)
            .filter(|_| input != PullInput::Aborted);
        self.show(home.map(|home| {
            live.lift.return_to(home, now);
            live
        }));
    }

    /// The pull `stamp` is over the window it would drop him on, or over none.
    pub(crate) fn offered(&self, stamp: u64, offer: Option<Offer>) {
        if self.held() == Some(stamp) {
            self.0.offer.set(offer);
            self.show(self.0.live.get());
        }
    }

    /// Follows the dock as confirmed: a body on its way to a peek that moved goes there instead,
    /// and one whose peek closed is gone. The input surface ends a pull still held.
    pub(crate) fn placed(&self, dock: Option<DockGeometry>, now: Instant) {
        self.0.dock.set(dock);
        let returning = |live: &Live| live.held.is_none() && live.origin == Origin::Dock;
        let Some(mut live) = self.0.live.get().filter(returning) else {
            return;
        };
        let home = self.home(Origin::Dock);
        if live.lift.home() != home {
            self.show(home.map(|home| {
                live.lift.return_to(home, now);
                live
            }));
        }
    }

    /// Whether he is off his perch or still has a window open, which no capture leaves out.
    pub(crate) fn away(&self) -> bool {
        self.0.live.get().is_some() || self.0.windows.get() > 0
    }

    /// The view opened a window for him, which it says it closed once.
    pub(crate) fn window_opened(&self) {
        self.0.windows.set(self.0.windows.get() + 1);
    }

    pub(crate) fn window_closed(&self) {
        self.0.windows.set(self.0.windows.get().saturating_sub(1));
    }

    /// Drops the pull and its picture, held or returning.
    pub(super) fn cancel(&self) {
        if self.0.live.get().is_some() {
            self.show(None);
        }
    }

    fn home(&self, origin: Origin) -> Option<Body> {
        match origin {
            Origin::Dock => pull_body(self.0.dock.get()?),
            Origin::App(body) => Some(body),
        }
    }

    /// Keeps `live`, and wakes the view unless a frame it asked for is still to come.
    fn show(&self, live: Option<Live>) {
        self.0.live.set(live);
        if self.0.framing.get() {
            return;
        }
        let view = self.0.view.borrow().upgrade();
        if let Some(wake) = view {
            wake();
        }
    }

    /// Makes `wake` the view to call when he moves with no frame under way.
    pub(crate) fn mount(&self, wake: &Rc<dyn Fn()>) {
        self.0.framing.set(false);
        self.0.view.replace(Rc::downgrade(wake));
    }

    /// Where he is off his perch at `now`, and whether to ask for another frame. The first
    /// sample after he comes to rest at home ends the pull.
    pub(crate) fn sample(&self, now: Instant, motion: Motion) -> (Option<Off>, bool) {
        let moved = self.0.moved.take();
        let mut live = self.0.live.get();
        let mut frames = false;
        if let Some(pull) = &mut live {
            pull.lift.set_motion(motion);
            let settled = pull.lift.settled(now);
            frames = moved || !settled;
            if settled && pull.held.is_none() {
                live = None;
                frames = false;
            }
        }
        self.0.live.set(live);
        self.0.framing.set(frames);
        let off = live.map(|live| Off {
            body: live.lift.body(now),
            offer: self.0.offer.get(),
        });
        (off, frames)
    }
}

/// An offer of a window whose title must reach no log.
#[cfg(test)]
pub(crate) fn offer() -> Offer {
    use kumochi_shell_core::platform::host::fixture::sentinel;
    use kumochi_shell_core::presence::carry::{Candidates, Sample};
    use kumochi_shell_core::presence::drag::Generation;
    use kumochi_shell_core::presence::perch::target_fixtures::{HOST, host};

    let target = |_| Some(host(HOST, 0));
    let mut candidates = Candidates::default();
    let sample = candidates.sample(Generation::new(1), [300, 210], Instant::now(), target);
    let Sample::Arm(_, watch, _) = sample else {
        panic!("a new window");
    };
    Offer {
        watch,
        label: sentinel(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use kumochi_shell_core::platform::host::fixture::assert_no_sentinel;
    use kumochi_shell_core::presence::geometry::Position;
    use kumochi_shell_core::presence::geometry::peek::Visibility;

    use super::*;

    const FULL: Motion = Motion::Full;

    fn peek(position: Position) -> Option<DockGeometry> {
        DockGeometry::new(position, [0, 0, 1440, 900], 1.0, Some(Visibility::Open))
    }

    fn pulled(now: Instant) -> KumoPull {
        let pulls = KumoPull::enabled();
        pulls.placed(peek(Position::TopCenter), now);
        assert!(pulls.grab(7, Origin::Dock, [720, 60], now));
        pulls
    }

    fn width(pulls: &KumoPull, now: Instant) -> f64 {
        pulls.sample(now, FULL).0.expect("off his perch").body.width
    }

    /// Mutation: carry an app's Kumo at the peek's share of his width.
    #[test]
    fn he_is_carried_at_one_size_from_either_perch() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        assert!((width(&pulled(now), later) - 48.0).abs() < 0.25);
        let pulls = KumoPull::enabled();
        let small = Body {
            floor: [300.0, 200.0],
            width: 32.0,
        };
        assert!(pulls.grab(7, Origin::App(small), [300, 190], now));
        assert!((width(&pulls, later) - 48.0).abs() < 0.25);
        pulls.step(PullInput::Lost, later);
        assert_eq!(
            pulls.sample(later + Duration::from_secs(1), FULL),
            (None, false)
        );
    }

    #[test]
    fn a_press_with_no_open_peek_takes_nothing() {
        let now = Instant::now();
        let pulls = KumoPull::enabled();
        assert!(!pulls.grab(7, Origin::Dock, [720, 60], now));
        pulls.placed(peek(Position::TopCenter), now);
        assert!(pulls.grab(7, Origin::Dock, [720, 60], now));
    }

    /// Mutations: end the return at the place it started for; keep it for a closed peek.
    #[test]
    fn a_returning_body_follows_its_peek_and_goes_with_it() {
        let now = Instant::now();
        let moved = peek(Position::BottomCenter);
        let home = pull_body(moved.expect("fits")).expect("open");
        let pulls = pulled(now);
        pulls.step(PullInput::Up([900, 400]), now);
        let shown = pulls.sample(now, FULL).0;
        pulls.placed(moved, now);
        assert_eq!(pulls.sample(now, FULL).0, shown, "no jump");
        let nearly = now + Duration::from_millis(600);
        let [x, y] = pulls
            .sample(nearly, FULL)
            .0
            .expect("still settling")
            .body
            .floor;
        assert!((x - home.floor[0]).hypot(y - home.floor[1]) < 5.0);

        let pulls = pulled(now);
        pulls.step(PullInput::Up([900, 400]), now);
        pulls.placed(None, now);
        assert_eq!(pulls.sample(now, FULL), (None, false));
    }

    /// Mutations: end the pull as the dock changes, before its surface tells its one ending; send
    /// him to the dock's new place meanwhile.
    #[test]
    fn a_dock_change_leaves_a_held_pull_to_its_surface() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let pulls = pulled(now);
        let held = pulls.sample(later, FULL).0;
        pulls.placed(peek(Position::BottomCenter), now);
        assert_eq!(pulls.sample(later, FULL).0, held, "still in the hand");
        pulls.placed(None, now);
        assert_eq!(pulls.held(), Some(7));
        pulls.step(PullInput::Lost, now);
        assert_eq!(
            (pulls.held(), pulls.sample(now, FULL)),
            (None, (None, false))
        );
    }

    /// The view is woken only when no frame is coming, and a new view starts afresh. Mutations:
    /// wake on every move; keep the last view's frame.
    #[test]
    fn a_move_wakes_the_view_only_when_no_frame_is_coming() {
        let now = Instant::now();
        let pulls = pulled(now);
        let wakes = Rc::new(Cell::new(0));
        let count = Rc::clone(&wakes);
        let wake: Rc<dyn Fn()> = Rc::new(move || count.set(count.get() + 1));
        pulls.mount(&wake);
        let step = |x| pulls.step(PullInput::Move([x, 300]), now);
        step(800);
        assert_eq!(wakes.get(), 1);
        assert!(pulls.sample(now, FULL).1);
        step(801);
        step(802);
        assert_eq!(wakes.get(), 1, "the frame asked for reads both");
        let still = now + Duration::from_secs(1);
        assert!(pulls.sample(still, FULL).1, "it moved since");
        assert!(!pulls.sample(still, FULL).1);
        step(803);
        assert_eq!(wakes.get(), 2);
        assert!(pulls.sample(still, FULL).1);
        pulls.mount(&wake);
        step(804);
        assert_eq!(wakes.get(), 3);
    }

    /// Mutations: show another pull's offer; keep the last one once he is let go.
    #[test]
    fn an_offer_is_shown_only_while_its_own_pull_holds_him() {
        let now = Instant::now();
        let pulls = pulled(now);
        let offer = offer();
        let shown = |pulls: &KumoPull| pulls.sample(now, FULL).0.expect("off").offer;
        pulls.offered(6, Some(offer));
        assert_eq!(shown(&pulls), None);
        pulls.offered(7, Some(offer));
        assert_eq!(shown(&pulls), Some(offer));
        assert_no_sentinel(&format!("{:?}", pulls.sample(now, FULL)));
        pulls.step(PullInput::Up([900, 400]), now);
        assert_eq!(shown(&pulls), None);
        pulls.offered(7, Some(offer));
        assert_eq!(shown(&pulls), None);
    }
}
