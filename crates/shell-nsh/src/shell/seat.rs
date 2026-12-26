//! The UI thread's one [`Perch`] over the real windows. Every step of a pull passes it on the way
//! to the pump, and what a look at his seat asks is done to his own window here, with no trip to
//! the pump between another app's window moving and his. How it works: docs/development/kumo.md,
//! "The seat".

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::time::Instant;

use kumochi_shell_core::platform::host::{
    self, HostChange, HostFacts, HostId, HostWatch, Reading, WatchGen,
};
use kumochi_shell_core::presence::kumo::{Body, PERCH_WIDTH};
use nsh_core::time::now;

use super::perch::{Hosts, Look, Notices, Perch};
use super::pointer::PullInput;
use super::{DockGeometry, NativeEvent};
use crate::platform::{Dock as _, Os};
use crate::ui::kumo::Sheet;

/// Where he sits on another app's window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Perched {
    /// Grows with every change of the seat: a place worked out from an older one is refused.
    pub(crate) revision: u64,
    pub(crate) body: Body,
}

impl Perched {
    /// How many pixels make a point where he sits.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a display's scale fits an f32"
    )]
    pub(crate) fn scale(self) -> f32 {
        (self.body.width / PERCH_WIDTH) as f32
    }
}

/// A pose the view shows, for his window to follow.
#[derive(Clone, Debug)]
pub(crate) struct Pose {
    pub(crate) sheet: Sheet,
    pub(crate) scale: f32,
    pub(crate) body: Body,
    /// The seat's revision it was worked out from; none in the hand or on the way home.
    pub(crate) seat: Option<u64>,
    /// He is at rest on that seat, so a press may take him once it is served.
    pub(crate) still: bool,
    /// Hears whether the window got there.
    pub(crate) told: async_channel::Sender<bool>,
}

#[derive(Clone)]
enum Ask {
    Step(u64, PullInput),
    /// The held button's own check, with the pointer still.
    Still,
    /// The label for a watch is on screen.
    Shown(WatchGen),
    Pose(Pose),
    /// The screen capture that covered his window is over.
    Uncovered,
    /// Whether the dock shows its peek and its panel.
    Dock([bool; 2]),
    /// The dock's scale.
    Scale(f32),
    Quit,
}

struct Desk<H: Hosts> {
    hosts: H,
    perch: Perch<H>,
    /// How the view sized his window.
    sheet: Option<(Sheet, f32)>,
    /// Where his window last went.
    at: Option<Body>,
    /// His window is among the other apps' windows, or hidden with one, not above them all.
    down: bool,
    /// Something may still take a press where he sat.
    gripped: bool,
    dock: [bool; 2],
    /// The window he just landed on and that seat's revision, until its app's name is looked up.
    unnamed: Option<(HostId, u64)>,
}

impl<H: Hosts> Desk<H> {
    fn new(hosts: H, notices: Notices) -> Self {
        Self {
            perch: Perch::new(hosts.clone(), notices),
            hosts,
            sheet: None,
            at: None,
            down: false,
            gripped: false,
            dock: [false; 2],
            unnamed: None,
        }
    }

    /// Does what `ask` says; what to tell the pump, in order.
    fn answer(&mut self, ask: Ask, now: Instant) -> [Option<NativeEvent>; 2] {
        // Before too: a granted pull has him off his seat by its first step.
        self.let_go();
        let told = self.serve(ask, now);
        self.let_go();
        told
    }

    /// Nothing takes a press for a Kumo who isn't seated where he can be seen. This is the one rule for
    /// it, whatever took him from there, and what fails is tried again at the next ask.
    fn let_go(&mut self) {
        let seated = self.perch.host().and(self.perch.body()).is_some();
        if !seated && self.gripped {
            self.gripped = !self.hosts.grip(None);
        }
    }

    fn serve(&mut self, ask: Ask, now: Instant) -> [Option<NativeEvent>; 2] {
        match ask {
            Ask::Step(stamp, input) => return self.step(stamp, input, now),
            Ask::Still => return [self.sample(now), None],
            Ask::Shown(watch) => self.perch.shown(watch),
            Ask::Pose(pose) => return [self.pose(&pose), None],
            // Hidden meanwhile, his window wasn't shown again, and no press could take him.
            Ask::Uncovered if self.perch.host().is_none() => {
                self.down = true;
                self.raise();
            }
            Ask::Uncovered if self.perch.body().is_some() => {
                return [self.follow(Look::Stay(true)), None];
            }
            Ask::Uncovered => {}
            Ask::Dock(open) => {
                let was = std::mem::replace(&mut self.dock, open);
                let opened = (0..2).any(|part| open[part] && !was[part]);
                if opened && self.perch.host().is_some() {
                    let look = self.perch.call_home();
                    return [self.follow(look), None];
                }
            }
            // His window was sized at the old scale, and on the Mac that scale is also the unit of
            // every place on the desktop, so nothing worked out with it can follow his host.
            Ask::Scale(scale) => {
                let was = self.sheet.map(|(_, was)| was.to_bits());
                if was.is_some_and(|was| was != scale.to_bits()) && self.perch.seated() {
                    self.perch.call_home();
                    return [Some(NativeEvent::Perched(None)), None];
                }
            }
            Ask::Quit => self.perch.quit(),
        }
        [None, None]
    }

    fn step(&mut self, stamp: u64, input: PullInput, now: Instant) -> [Option<NativeEvent>; 2] {
        match input {
            PullInput::Move(at) => {
                if self.perch.has_lifted(stamp) {
                    self.raise();
                }
                let changed = self.perch.moved(stamp, at, now);
                let offer = changed.then(|| NativeEvent::KumoOffer(stamp, self.perch.offer()));
                [Some(NativeEvent::Pull(stamp, input)), offer]
            }
            PullInput::Up(at) => {
                let lifted = self.perch.has_lifted(stamp);
                let landed = self.perch.released(stamp, at);
                // A panel that opened while he was in the hand has him home, as one that opens does.
                let landed = landed.filter(|_| !self.dock[1] && self.stand());
                self.unnamed = landed
                    .and(self.perch.host())
                    .map(|host| (host, self.perch.revision()));
                if landed.is_none() {
                    self.perch.call_home();
                }
                // Told first, so the pump sends him home and not back to it.
                let left = (lifted && landed.is_none()).then_some(NativeEvent::Perched(None));
                let input = landed.map_or(input, |body| {
                    PullInput::Landed(Perched {
                        revision: self.perch.revision(),
                        body,
                    })
                });
                [left, Some(NativeEvent::Pull(stamp, input))]
            }
            // On the peek he had no seat to leave, and the click opens typing.
            PullInput::Clicked if !self.perch.has_lifted(stamp) => {
                self.perch.cancelled(stamp);
                let click = Some(NativeEvent::PeekClicked);
                [Some(NativeEvent::Pull(stamp, input)), click]
            }
            _ => [self.put_back(stamp), Some(NativeEvent::Pull(stamp, input))],
        }
    }

    /// The pull `stamp` chose nothing. If it took him off his seat he gets that back, told before the
    /// pull's end for him to settle there, unless its window went or the dock is open by now.
    fn put_back(&mut self, stamp: u64) -> Option<NativeEvent> {
        let lifted = self.perch.has_lifted(stamp);
        let mut look = self.perch.cancelled(stamp);
        if !lifted {
            return None;
        }
        if self.dock.contains(&true) {
            look = self.perch.call_home();
        }
        let told = match look {
            Look::Covered => {
                self.down = true;
                self.follow(look)
            }
            Look::Home => self.follow(look),
            // Above his host from here on, while the pump's poses take him there.
            Look::Move(_) | Look::Stay(_) => self.follow(Look::Stay(true)),
        };
        told.or_else(|| {
            let revision = self.perch.revision();
            let body = self.perch.body()?;
            Some(NativeEvent::Perched(Some(Perched { revision, body })))
        })
    }

    fn sample(&mut self, now: Instant) -> Option<NativeEvent> {
        let stamp = self.perch.carried()?;
        let changed = self.perch.sample(now);
        changed.then(|| NativeEvent::KumoOffer(stamp, self.perch.offer()))
    }

    /// Answers what the watches told.
    fn look(&mut self, now: Instant) -> [Option<NativeEvent>; 2] {
        let offer = self.sample(now);
        let look = self.perch.look();
        let told = self.follow(look);
        self.let_go();
        [offer, told]
    }

    /// Does to his window what a `look` at the seat asks: a move that isn't made is refused as much
    /// as a place above his host. A host that slides off screen refuses to have him above it, so a
    /// refusal is looked at once more; a second one ends the seat, and he never floats over
    /// another app or where his host was.
    fn follow(&mut self, mut look: Look) -> Option<NativeEvent> {
        let mut moved = None;
        let mut refused = false;
        loop {
            match look {
                Look::Stay(false) => break,
                Look::Stay(true) => {}
                Look::Move(body) => moved = Some(body),
                Look::Covered => {
                    self.hosts.hide();
                    return None;
                }
                Look::Home => return Some(NativeEvent::Perched(None)),
            }
            if moved.is_none_or(|body| self.place(body)) && self.stand() && self.grip() {
                break;
            }
            look = if std::mem::replace(&mut refused, true) {
                self.perch.call_home()
            } else {
                self.perch.look_again()
            };
        }
        let seat = moved.map(|body| Perched {
            revision: self.perch.revision(),
            body,
        })?;
        Some(NativeEvent::Perched(Some(seat)))
    }

    /// Puts his window around `body`; whether it went there.
    fn place(&mut self, body: Body) -> bool {
        self.at = self
            .sheet
            .is_some_and(|(sheet, scale)| self.hosts.place(sheet.frame(body), scale))
            .then_some(body);
        self.at.is_some()
    }

    /// Lets a press take him once he sits still, and not before; whether his window is still
    /// directly above his host's.
    fn grip(&mut self) -> bool {
        let revision = self.perch.revision();
        let still = self.perch.body().filter(|_| self.perch.body() == self.at);
        let grip = self
            .perch
            .host()
            .zip(still.map(|body| Perched { revision, body }));
        let there = self.hosts.grip(grip);
        self.gripped = grip.is_some() || !there;
        there
    }

    /// Puts his window directly above his host's; whether it went there.
    fn stand(&mut self) -> bool {
        self.down = true;
        self.hosts.stand(self.perch.host())
    }

    /// Puts his window above every other from among the apps', and tries again at the next pose or step
    /// if the system won't.
    fn raise(&mut self) {
        self.down = self.down && !self.hosts.stand(None);
    }

    /// Follows the view's `pose`, unless he has sat, moved with his host or left it since. One on
    /// the way to his seat that the system refuses takes him straight there, or home.
    fn pose(&mut self, pose: &Pose) -> Option<NativeEvent> {
        self.sheet = Some((pose.sheet, pose.scale));
        let seat = self.perch.host().map(|_| self.perch.revision());
        if pose.seat != seat {
            return None;
        }
        if seat.is_none() {
            self.raise();
        }
        let there = self.place(pose.body);
        pose.told.try_send(there).ok();
        seat?;
        let body = self.perch.body().filter(|_| !there || !self.grip())?;
        self.follow(Look::Move(body))
    }
}

#[derive(Clone)]
struct System;

impl Hosts for System {
    type Watch = HostWatch;

    fn at(&self, point: [i32; 2]) -> Option<HostFacts> {
        // A test's pointer is over nothing, and reads nothing of this desktop.
        if cfg!(test) {
            return None;
        }
        host::host_at(point)
    }

    fn read(&self, id: HostId) -> Option<Reading> {
        host::read(id)
    }

    fn watch(&self, id: HostId, w: WatchGen, heard: &Notices) -> Option<HostWatch> {
        let heard = heard.clone();
        let heard = move |watch, change| SEAT.with(|seat| seat.heard(&heard, watch, change));
        host::watch_host(id, w, heard).ok()
    }

    fn place(&self, frame: [i32; 4], scale: f32) -> bool {
        Os::place_kumo(frame, scale)
    }

    fn stand(&self, host: Option<HostId>) -> bool {
        Os::stand_kumo(host)
    }

    fn hide(&self) {
        Os::hide_kumo();
    }

    fn grip(&self, grip: Option<(HostId, Perched)>) -> bool {
        Os::grip_kumo(grip)
    }
}

/// Finds the name of the app `host` belongs to, off this thread, and tells the pump it for the seat
/// that began at `seat`.
fn name_app(host: HostId, seat: u64) {
    let Some(natives) = Os::natives() else { return };
    // With no thread to look on there is no name, and so no link.
    drop(
        std::thread::Builder::new()
            .name("kumochi-app-name".into())
            .spawn(move || {
                if let Some(app) = host::app_name(host) {
                    drop(natives.try_send(NativeEvent::KumoApp(seat, app)));
                }
            }),
    );
}

/// The desk and what is asked of it, served in order.
struct Seat<H: Hosts> {
    desk: RefCell<Desk<H>>,
    /// What was asked and nobody has served yet: a native call can hear more from inside itself.
    asked: RefCell<VecDeque<Ask>>,
    /// A still pose waits for its frame to be through. What is asked meanwhile waits behind it.
    framing: Cell<bool>,
}

impl<H: Hosts> Seat<H> {
    fn new(desk: Desk<H>) -> Self {
        Self {
            desk: RefCell::new(desk),
            asked: RefCell::default(),
            framing: Cell::new(false),
        }
    }

    fn ask(&self, ask: Ask) {
        self.asked.borrow_mut().push_back(ask);
        self.settle();
    }

    /// Keeps the `change` that `watch` told of among `notices`, and serves it in its turn.
    fn heard(&self, notices: &Notices, watch: WatchGen, change: HostChange) {
        notices.tell(watch, change);
        self.settle();
    }

    /// Serves all that was asked and told, unless a still pose waits, or a call further up this
    /// thread's stack is at it and will get to it.
    fn settle(&self) {
        while !self.framing.get() {
            let Ok(mut desk) = self.desk.try_borrow_mut() else {
                return;
            };
            let next = self.asked.borrow_mut().pop_front();
            let told = match next {
                Some(ask) => desk.answer(ask, now()),
                None if desk.perch.waiting() => desk.look(now()),
                None => return,
            };
            let unnamed = desk.unnamed.take();
            drop(desk);
            for event in told.into_iter().flatten() {
                Os::tell(event);
            }
            // After the landing, which has to reach the pump before the name found for it.
            if let Some((host, seat)) = unnamed {
                name_app(host, seat);
            }
        }
    }

    /// Follows `pose` with its frame, or once `after_frame` has had `framed` called for the one that
    /// has him at rest on his seat. That one orders windows, for the handle to come up, and nothing
    /// asks for that again before his host changes.
    fn pose(&self, pose: Pose, after_frame: impl FnOnce()) {
        let still = pose.still;
        if still {
            self.framing.set(true);
        }
        self.ask(Ask::Pose(pose));
        if still {
            after_frame();
        }
    }

    fn framed(&self) {
        self.framing.set(false);
        self.settle();
    }

    /// Not before what was asked already, which may end the seat.
    fn lift(&self, stamp: u64, revision: u64) -> bool {
        !self.framing.get()
            && (self.desk.try_borrow_mut()).is_ok_and(|mut desk| desk.perch.lift(stamp, revision))
    }
}

thread_local! {
    static SEAT: Seat<System> = Seat::new(Desk::new(System, Notices::default()));
}

/// Tells the pump `event`; a pull's step goes by the seat first, which may answer it with a
/// landing. With the pointer rules let go: this reads and moves windows.
pub(crate) fn tell(event: NativeEvent) {
    if let NativeEvent::Pull(stamp, input) = event {
        ask(Ask::Step(stamp, input));
    } else {
        Os::tell(event);
    }
}

/// The held button's own check, which reads what a still pointer is over.
pub(crate) fn still() {
    ask(Ask::Still);
}

pub(crate) fn shown(watch: WatchGen) {
    ask(Ask::Shown(watch));
}

pub(crate) fn pose(pose: Pose) {
    let framed = || SEAT.with(Seat::framed);
    SEAT.with(|seat| seat.pose(pose, || Os::after_frame(framed)));
}

/// Takes him off his seat for the granted press `stamp`, made as he sat at `revision`; whether he
/// was still there. Not while a call further up this thread's stack is at the seat, or a pose waits
/// for its frame.
pub(crate) fn lift(stamp: u64, revision: u64) -> bool {
    SEAT.with(|seat| seat.lift(stamp, revision))
}

/// The screen capture that covered his window is over: it stands where it belongs by now.
pub(crate) fn uncovered() {
    ask(Ask::Uncovered);
}

/// The dock is confirmed as `geometry`: one that opened, or changed scale, calls him home.
pub(crate) fn dock(geometry: Option<DockGeometry>) {
    let parts = geometry.map_or([false; 2], |g| [g.peek_open(), g.panel.is_some()]);
    ask(Ask::Dock(parts));
    if let Some(g) = geometry {
        ask(Ask::Scale(g.scale));
    }
}

/// Kumochi is going: nothing is watched any more.
pub(crate) fn quit() {
    ask(Ask::Quit);
}

fn ask(ask: Ask) {
    SEAT.with(|seat| seat.ask(ask));
}

#[cfg(test)]
#[path = "seat_tests.rs"]
mod tests;
