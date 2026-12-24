//! Kumo pulled off his perch: one stamped press, the place it took him from and his pose, owned
//! here whichever view draws him. A view that goes takes nothing with it, and the next one draws
//! him where he is. How it works: docs/development/kumo.md, "The pull".

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Instant;

use kumochi_protocol::message::AppName;
use kumochi_shell_core::presence::kumo::{Body, HELD_WIDTH, Lift, Motion, PEEK_WIDTH, PERCH_WIDTH};

use super::DockGeometry;
use super::perch::Offer;
use super::pointer::PullInput;
use super::seat::Perched;
use crate::ui::kumo::{TRAIL_FADE, bar_body, pull_body};

/// Whether Kumo can be pulled. Off, he takes no press on any perch and the pump admits none.
pub(crate) const PULL_ENABLED: bool = false;

/// How far, in points, he may still swing about the peek as its trail comes back.
const LANDED: f64 = 2.0;

/// The perch a press took Kumo from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Origin {
    /// The dock's open peek, held open for the pull.
    Dock,
    /// Another app's window, where he sat like this.
    App(Perched),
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

/// Kumo off the peek, as the view draws him.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Off {
    pub(crate) body: Body,
    /// The seat he is on, or settling onto.
    pub(crate) seat: Option<Perched>,
    /// The window he would be dropped on.
    pub(crate) offer: Option<Offer>,
    /// How much of the trail he left on the peek may show there.
    pub(crate) trail: f32,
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
    /// Him on the perch he was taken from.
    from: Body,
    lift: Lift,
    /// As [`Off::trail`]: gone once he has been far enough from the peek, and back as he lands.
    trail: f32,
}

struct State {
    enabled: bool,
    dock: Cell<Option<DockGeometry>>,
    live: Cell<Option<Live>>,
    seat: Cell<Option<Perched>>,
    /// The seat his last drop began and its app's name once found, until a new task takes it.
    dropped: RefCell<Option<(u64, Option<AppName>)>>,
    offer: Cell<Option<Offer>>,
    /// The pointer moved him since the last sample.
    moved: Cell<bool>,
    /// The last sample asked for another frame, which will read what changed since.
    framing: Cell<bool>,
    /// The view has a window of his own open for him.
    window: Cell<bool>,
    /// The view has his puffs' sheet open.
    sheet: Cell<bool>,
    /// The dock's scale as he was grabbed, which his own window keeps.
    scale: Cell<f32>,
    view: RefCell<Weak<dyn Fn()>>,
    /// Told whether he is away, for a mount to outlive the peek while he is.
    away: RefCell<Weak<dyn Fn(bool)>>,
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
            seat: Cell::new(None),
            dropped: RefCell::new(None),
            offer: Cell::new(None),
            moved: Cell::new(false),
            framing: Cell::new(false),
            window: Cell::new(false),
            sheet: Cell::new(false),
            scale: Cell::new(1.0),
            view: RefCell::new(Weak::<fn()>::new()),
            away: RefCell::new(Weak::<fn(bool)>::new()),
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
        let sat = self.0.seat.get().map(|seat| seat.revision);
        if let Origin::App(seat) = origin
            && sat != Some(seat.revision)
        {
            return false;
        }
        let Some(home) = self.rest(origin) else {
            return false;
        };
        let trail = if origin == Origin::Dock { 1.0 } else { 0.0 };
        let (shown, trail) = self
            .0
            .live
            .get()
            .map_or((home, trail), |live| (live.lift.body(now), live.trail));
        if let Some(dock) = self.0.dock.get() {
            self.0.scale.set(dock.scale);
        }
        self.0.offer.set(None);
        self.show(Some(Live {
            held: Some(stamp),
            origin,
            from: home,
            lift: Lift::grab(shown, at, origin.held_width(home.width), now),
            trail,
        }));
        true
    }

    /// The pointer that holds him is on a display where `scale` pixels make a point.
    pub(crate) fn over(&self, scale: f32, now: Instant) {
        if let Some(mut live) = self.0.live.get().filter(|live| live.held.is_some()) {
            live.lift.carry(HELD_WIDTH * f64::from(scale), now);
            self.0.live.set(Some(live));
        }
    }

    /// Applies the held press's `input`. Anything but a move ends it, and he settles on the window
    /// he landed on, goes back to his perch, or is just there again when the press never took the
    /// pointer.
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
        if let PullInput::Landed(seat) = input {
            self.0.seat.set(Some(seat));
            self.0.dropped.replace(Some((seat.revision, None)));
            live.origin = Origin::App(seat);
            live.lift.return_to(seat.body, now);
            self.show(Some(live));
            return;
        }
        // The seat he was taken from is told as over before the pull is.
        if self.0.seat.get().is_none() {
            live.origin = Origin::Dock;
        }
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

    /// His host moved and he is there already, or the seat is over and he flies home from it.
    // shortcut: a host moved while he still settles on it takes him to his seat at once; carry
    // the settle along if a desk shows the jump.
    pub(crate) fn perched(&self, seat: Option<Perched>, now: Instant) {
        let was = self.0.seat.replace(seat);
        if seat.is_none() {
            self.0.dropped.take();
        }
        if self.held().is_some() || (seat, was) == (None, None) {
            return;
        }
        let leaving = was.filter(|_| seat.is_none()).and_then(|was| {
            let live = self.0.live.get();
            let shown = live.map_or(was.body, |live| live.lift.body(now));
            Some(Live {
                held: None,
                origin: Origin::Dock,
                from: was.body,
                lift: Lift::leave(shown, self.home(Origin::Dock)?, now),
                trail: 0.0,
            })
        });
        self.show(leaving);
    }

    /// The app under the seat that began at `seat` is `app`. One found for an older seat is dropped.
    pub(crate) fn named(&self, seat: u64, app: AppName) {
        if let Some((began, name)) = &mut *self.0.dropped.borrow_mut()
            && *began == seat
        {
            *name = Some(app);
        }
    }

    /// Whether he sits where he was dropped and no new task was started from there yet.
    pub(crate) fn dropped(&self) -> bool {
        self.held().is_none() && self.0.dropped.borrow().is_some()
    }

    /// A new task starts from his seat: its app's name, if one was found. A drop starts one task.
    pub(super) fn take_dropped(&self) -> Option<AppName> {
        self.0.dropped.take()?.1
    }

    /// Follows the dock as confirmed: a body on its way to a peek that moved or closed goes to
    /// where that is now, and one with no dock to go to is gone. The input surface ends a pull
    /// still held.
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

    /// Whether a capture must wait for him. One leaves his own window out, but only while he sits
    /// still in it, and never his puffs' sheet: only a pull opens either, and a capture admitted
    /// first refuses the pull.
    pub(crate) fn blocks_capture(&self) -> bool {
        self.0.live.get().is_some()
            || self.0.sheet.get()
            || self.0.seat.get().is_some() != self.0.window.get()
    }

    /// Whether he is off the peek or still has his own window or his puffs' sheet open.
    pub(crate) fn away(&self) -> bool {
        self.0.live.get().is_some()
            || self.0.seat.get().is_some()
            || self.0.window.get()
            || self.0.sheet.get()
    }

    /// The view opened a window of his own.
    pub(crate) fn window_opened(&self) {
        self.0.window.set(true);
        self.tell_away();
    }

    pub(crate) fn window_closed(&self) {
        self.0.window.set(false);
        self.tell_away();
    }

    /// The view opened his puffs' sheet.
    pub(crate) fn sheet_opened(&self) {
        self.0.sheet.set(true);
        self.tell_away();
    }

    pub(crate) fn sheet_closed(&self) {
        self.0.sheet.set(false);
        self.tell_away();
    }

    /// Whether the dock's scale changed since he was grabbed, which his windows keep.
    pub(crate) fn rescaled(&self) -> bool {
        let scale = self.0.dock.get().map(|dock| dock.scale.to_bits());
        scale.is_some_and(|scale| scale != self.0.scale.get().to_bits())
    }

    /// Tells `told` whether he is away as that changes.
    pub(crate) fn watch_away(&self, told: &Rc<dyn Fn(bool)>) {
        self.0.away.replace(Rc::downgrade(told));
        self.tell_away();
    }

    fn tell_away(&self) {
        let told = self.0.away.borrow().upgrade();
        if let Some(told) = told {
            told(self.away());
        }
    }

    /// Drops the pull, the seat and his picture.
    pub(super) fn cancel(&self) {
        self.0.dropped.take();
        if self.0.seat.take().is_some() || self.0.live.get().is_some() {
            self.show(None);
        }
    }

    /// Him on the perch at `origin`, where a press can take him; the peek is empty while he sits
    /// elsewhere.
    fn rest(&self, origin: Origin) -> Option<Body> {
        match origin {
            Origin::Dock if self.0.seat.get().is_some() => None,
            Origin::Dock => pull_body(self.0.dock.get()?),
            Origin::App(_) => self.0.seat.get().map(|seat| seat.body),
        }
    }

    /// Where he goes from `origin`: the peek, or the bar it closed into. None once the dock's scale
    /// changed: his window can't take him there, so he is just there again.
    fn home(&self, origin: Origin) -> Option<Body> {
        if self.rescaled() {
            return None;
        }
        self.rest(origin).or_else(|| bar_body(self.0.dock.get()?))
    }

    /// Keeps `live`, and wakes the view unless a frame it asked for is still to come.
    fn show(&self, live: Option<Live>) {
        self.0.live.set(live);
        self.tell_away();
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

    /// Where he is off the peek at `now`, and whether to ask for another frame. The first sample
    /// after he comes to rest ends the pull.
    pub(crate) fn sample(&self, now: Instant, motion: Motion) -> (Option<Off>, bool) {
        let moved = self.0.moved.take();
        let mut live = self.0.live.get();
        let mut frames = false;
        if let Some(pull) = &mut live {
            pull.lift.set_motion(motion);
            pull.trail = self.trail(pull, now);
            let settled = pull.lift.settled(now);
            frames = moved || !settled;
            if settled && pull.held.is_none() {
                live = None;
                frames = false;
            }
        }
        self.0.live.set(live);
        self.0.framing.set(frames);
        self.tell_away();
        // In the hand he is on no seat, though the pull may still give one back.
        let held = live.is_some_and(|live| live.held.is_some());
        let seat = self.0.seat.get().filter(|_| !held);
        let body = live.map(|live| live.lift.body(now));
        let off = body.or(seat.map(|seat| seat.body)).map(|body| Off {
            body,
            seat,
            offer: self.0.offer.get(),
            trail: live.map_or(0.0, |live| live.trail),
        });
        (off, frames)
    }

    /// How much of the peek's trail `pull` leaves showing at `now`. He swings past his place on the
    /// way back, so being near it isn't being home.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a share of 1"
    )]
    fn trail(&self, pull: &Live, now: Instant) -> f32 {
        let scale = f64::from(self.0.scale.get());
        let (body, home) = (pull.lift.body(now), pull.lift.home().unwrap_or(pull.from));
        let [across, down] = [0, 1].map(|i| body.floor[i] - home.floor[i]);
        if across.hypot(down) >= f64::from(TRAIL_FADE) * scale {
            0.0
        } else if pull.held.is_none() && pull.origin == Origin::Dock {
            let landed = 1.0 - pull.lift.swing(now) / (LANDED * scale);
            pull.trail.max(landed as f32)
        } else {
            pull.trail
        }
    }
}

/// An offer of a window whose title must reach no log.
#[cfg(test)]
pub(crate) fn offer() -> Offer {
    use kumochi_shell_core::platform::host::fixture::sentinel;
    use kumochi_shell_core::presence::carry::{Candidates, Sample};
    use kumochi_shell_core::presence::drag::Generation;
    use kumochi_shell_core::presence::perch::target_fixtures::{HOST, host};

    let host = host(HOST, 0);
    let target = |_| Some(host);
    let mut candidates = Candidates::default();
    let sample = candidates.sample(Generation::new(1), [300, 210], Instant::now(), target);
    let Sample::Arm(_, watch, _) = sample else {
        panic!("a new window");
    };
    Offer {
        watch,
        label: sentinel(),
        area: host.work_area,
        dpi: host.monitor_dpi,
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
        let small = seat(4, 300.0);
        pulls.perched(Some(small), now);
        assert!(pulls.grab(7, Origin::App(small), [300, 290], now));
        assert!((width(&pulls, later) - 48.0).abs() < 0.25);
        pulls.step(PullInput::Lost, later);
        let rest = later + Duration::from_secs(1);
        assert!((width(&pulls, rest) - 32.0).abs() < 0.25, "on it again");
    }

    /// Mutations: forget that he was far when he is caught again; hide the trail of a small pull;
    /// give it back as he settles on another app.
    #[test]
    fn the_peek_s_trail_stays_gone_from_a_long_pull_until_he_lands() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let trail = |pulls: &KumoPull, ms| Some(pulls.sample(at(ms), FULL).0?.trail);
        let far = || {
            let pulls = pulled(now);
            pulls.step(PullInput::Move([720, 660]), now);
            assert_eq!(trail(&pulls, 500), Some(0.0));
            pulls
        };

        let pulls = far();
        pulls.step(PullInput::Lost, at(500));
        // He first passes his place after about 110 ms.
        for ms in 500..900 {
            assert_eq!(trail(&pulls, ms), Some(0.0), "{ms}");
        }
        assert!(pulls.grab(8, Origin::Dock, [720, 60], at(900)));
        assert_eq!(trail(&pulls, 900), Some(0.0), "caught near the peek");
        pulls.step(PullInput::Lost, at(900));
        let back = (900..2000).map_while(|ms| trail(&pulls, ms)).last();
        assert!(back.is_some_and(|trail| trail > 0.8), "{back:?}");
        assert_eq!(trail(&pulls, 2000), None, "home");

        let pulls = pulled(now);
        pulls.step(PullInput::Move([720, 70]), now);
        assert_eq!(trail(&pulls, 500), Some(1.0));
        pulls.step(PullInput::Lost, at(500));
        for ms in 500..700 {
            assert_eq!(trail(&pulls, ms), Some(1.0), "{ms}");
        }

        let pulls = far();
        pulls.step(PullInput::Landed(seat(4, 500.0)), at(500));
        for ms in 500..2000 {
            assert_eq!(trail(&pulls, ms), Some(0.0), "{ms}");
        }
        pulls.perched(None, at(2000));
        assert_eq!(trail(&pulls, 2001), Some(0.0), "on his way from there");
    }

    /// Mutations: take him from a seat he has left; draw him on it in the hand; go back to where the
    /// seat was when he was taken; fly back to a seat that is over; hold the dock.
    #[test]
    fn a_pull_off_his_seat_goes_back_to_it_as_it_is_now_or_home() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let rest = later + Duration::from_secs(1);
        let taken = || {
            let pulls = pulled(now);
            pulls.step(PullInput::Landed(seat(4, 500.0)), now);
            pulls.sample(later, FULL);
            assert!(!pulls.grab(8, Origin::App(seat(3, 500.0)), [500, 290], later));
            assert!(pulls.grab(8, Origin::App(seat(4, 500.0)), [500, 290], later));
            assert!(!pulls.holds_dock());
            let off = pulls.sample(later, FULL).0.expect("held");
            assert_eq!((off.body, off.seat), (seat(4, 500.0).body, None));
            pulls.step(PullInput::Move([900, 600]), later);
            pulls
        };

        let pulls = taken();
        pulls.perched(Some(seat(6, 560.0)), later);
        assert!(pulls.held().is_some());
        pulls.step(PullInput::Escaped, later);
        let off = pulls.sample(later, FULL).0.expect("on his way");
        assert!((off.body.floor[0] - 560.0).abs() > 50.0, "no jump");
        let off = pulls.sample(rest, FULL).0.expect("seated");
        assert_eq!(
            (off.body, off.seat),
            (seat(6, 560.0).body, Some(seat(6, 560.0)))
        );

        let pulls = taken();
        pulls.step(PullInput::Aborted, later);
        let off = pulls.sample(later, FULL).0.expect("on it at once");
        assert_eq!(
            (off.body, off.seat),
            (seat(4, 500.0).body, Some(seat(4, 500.0)))
        );

        let pulls = taken();
        pulls.perched(None, later);
        pulls.step(PullInput::Up([900, 600]), later);
        assert!(
            pulls
                .sample(later, FULL)
                .0
                .is_some_and(|off| off.seat.is_none())
        );
        assert_eq!(pulls.sample(rest, FULL), (None, false), "on the peek");
        assert!(!pulls.away());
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

    fn seat(revision: u64, x: f64) -> Perched {
        let body = Body {
            floor: [x, 300.0],
            width: 32.0,
        };
        Perched { revision, body }
    }

    /// Mutations: settle back on the peek; end the seat once he rests; follow his host late; let
    /// the empty peek be pulled.
    #[test]
    fn he_settles_where_he_landed_and_stays_with_his_host() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let pulls = pulled(now);
        pulls.step(PullInput::Move([500, 280]), now);
        pulls.sample(later, FULL);
        let held = pulls.sample(later, FULL).0.expect("held").body;
        pulls.step(PullInput::Landed(seat(4, 500.0)), later);
        assert!(!pulls.holds_dock(), "the peek may close");
        let off = pulls.sample(later, FULL).0.expect("off");
        assert_eq!(
            (off.body, off.seat),
            (held, Some(seat(4, 500.0))),
            "no jump"
        );

        let rest = later + Duration::from_secs(1);
        for _ in 0..2 {
            let (off, frames) = pulls.sample(rest, FULL);
            assert_eq!(off.expect("seated").body, seat(4, 500.0).body);
            assert!(!frames, "and asleep");
        }
        assert!(pulls.away());
        assert!(
            !pulls.grab(8, Origin::Dock, [720, 60], rest),
            "he isn't there"
        );
        pulls.perched(Some(seat(5, 560.0)), rest);
        let off = pulls.sample(rest, FULL).0.expect("seated");
        assert_eq!(off.body, seat(5, 560.0).body, "at once");
        assert_eq!(off.seat, Some(seat(5, 560.0)));
    }

    /// Mutations: vanish with the seat; fly to the peek that closed; come back from an end told
    /// twice.
    #[test]
    fn a_seat_that_ends_sends_him_home_to_the_bar_of_a_closed_dock() {
        let now = Instant::now();
        let pulls = pulled(now);
        pulls.step(PullInput::Landed(seat(4, 500.0)), now);
        let shut = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 1440, 900],
            1.0,
            Some(Visibility::Rest),
        )
        .expect("fits");
        pulls.placed(Some(shut), now);
        let rest = now + Duration::from_secs(1);
        assert_eq!(
            pulls.sample(rest, FULL).0.map(|off| off.body),
            Some(seat(4, 500.0).body)
        );

        pulls.perched(None, rest);
        let (off, frames) = pulls.sample(rest, FULL);
        let off = off.expect("on his way");
        assert_eq!(
            (off.body, off.seat),
            (seat(4, 500.0).body, None),
            "from there"
        );
        assert!(frames);
        let nearly = rest + Duration::from_millis(600);
        let near = pulls.sample(nearly, FULL).0.expect("still settling").body;
        let bar = bar_body(shut).expect("closed");
        assert!((near.floor[0] - bar.floor[0]).hypot(near.floor[1] - bar.floor[1]) < 5.0);
        let home = rest + Duration::from_secs(2);
        assert_eq!(pulls.sample(home, FULL), (None, false));
        assert!(!pulls.away());
        pulls.perched(None, home);
        assert_eq!(pulls.sample(home, FULL), (None, false));
    }

    /// Mutations: take a name found for an older seat; keep one past its seat; start a task from
    /// him in the hand, or a second one from the same drop.
    #[test]
    fn a_drop_starts_one_task_named_for_its_own_seat() {
        let now = Instant::now();
        let app = |name| AppName::new(name).expect("a name");
        let pulls = pulled(now);
        assert!(!pulls.dropped());
        pulls.step(PullInput::Landed(seat(4, 500.0)), now);
        pulls.named(4, app("Notes"));
        pulls.named(3, app("Mail"));
        pulls.perched(Some(seat(6, 560.0)), now);
        assert!(pulls.dropped());

        assert!(pulls.grab(8, Origin::App(seat(6, 560.0)), [560, 290], now));
        assert!(!pulls.dropped(), "in the hand");
        pulls.step(PullInput::Escaped, now);
        assert!(pulls.dropped(), "given back");
        assert_eq!(pulls.take_dropped(), Some(app("Notes")));
        assert!(!pulls.dropped());
        pulls.named(4, app("Notes"));
        assert_eq!(pulls.take_dropped(), None);

        for over in [
            |pulls: &KumoPull, now| pulls.perched(None, now),
            |pulls: &KumoPull, _| pulls.cancel(),
        ] {
            let pulls = pulled(now);
            pulls.step(PullInput::Landed(seat(4, 500.0)), now);
            pulls.named(4, app("Notes"));
            over(&pulls, now);
            assert!(!pulls.dropped());
        }
    }

    /// Mutation: fly him home in the units of a scale the dock no longer has.
    #[test]
    fn a_dock_of_another_scale_has_him_at_once_however_he_was_away() {
        let now = Instant::now();
        let twice = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 2880, 1800],
            2.0,
            Some(Visibility::Open),
        );
        let gone = |pulls: &KumoPull| {
            assert_eq!(pulls.sample(now, FULL), (None, false));
            assert!(!pulls.away());
            assert!(pulls.grab(8, Origin::Dock, [1440, 120], now), "there again");
            pulls.step(PullInput::Up([1800, 800]), now);
            assert!(pulls.sample(now, FULL).0.is_some(), "and he can fly");
        };

        let returning = pulled(now);
        returning.step(PullInput::Up([900, 400]), now);
        returning.placed(twice, now);
        gone(&returning);

        let held = pulled(now);
        held.placed(twice, now);
        assert_eq!(held.held(), Some(7), "until its surface ends it");
        held.step(PullInput::Lost, now);
        gone(&held);

        let seated = pulled(now);
        seated.step(PullInput::Landed(seat(4, 500.0)), now);
        seated.placed(twice, now);
        seated.perched(None, now);
        gone(&seated);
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
