//! The Mac's host panels, owned on main (docs/development/render.md). `AppKit` objects live only
//! on the main thread, in [`Hosts`]. A stage thread names its host by a generation, posts each op
//! to main with a ticket, and waits a bounded time for the answer in its [`Lane`]. An op for a
//! generation the stage retired is dropped unrun, but a `Destroy`, which answers `Gone` only once
//! main no longer finds the panel. Main answers a show with what the system reads of the panel
//! straight after, into the stage's [`Occlusion`], and the panel's occlusion notes keep it after,
//! waking the stage's wait once the wait has taken the lane.

use std::{
    cell::RefCell,
    ptr,
    sync::{
        Arc, Condvar, Mutex, OnceLock, PoisonError, TryLockError,
        atomic::{self, AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use dispatch2::{DispatchQueue, DispatchRetained, DispatchSemaphore, DispatchTime};
use kumochi_protocol::geometry::WindowRef;
use objc2::MainThreadMarker;

use crate::stage::Stack;

use super::panel::wake_event_loop;

#[cfg(test)]
mod tests;

const PROOF_INTERVAL: Duration = Duration::from_millis(8);
const PROOF_MARGIN: Duration = Duration::from_millis(1);

/// What main does to one host's panel.
pub(crate) trait Panel {
    /// Keeps `behind` as the panel's anchor, or none, and orders a shown panel behind it; where
    /// the panel reads, which before a show is where the show will put it.
    fn place(&mut self, behind: Option<WindowRef>) -> Stack;
    /// Orders the panel in behind its anchor, or in front with none; none when it doesn't read
    /// ordered in, else whether the system reads it visible straight after.
    fn show(&mut self) -> Option<bool>;
    /// Where the panel reads in the window list against `behind`.
    fn stack(&mut self, behind: Option<WindowRef>) -> Stack;
    /// Hides the panel and reads it back.
    fn hide(&mut self) -> bool;
    /// Orders the panel out and closes it, then whether main no longer finds it.
    fn close(&mut self) -> bool;
}

/// Makes a host's panel on main, which the marker proves, for the lane and the generation it
/// opens; none when it can't, with nothing left.
pub(crate) type Opener =
    Box<dyn FnOnce(MainThreadMarker, &Arc<Lane>, u64) -> Option<Box<dyn Panel>> + Send>;

/// One op on a host's panel, one per step of the shared `Window`.
pub(crate) enum Op {
    /// Makes the panel, unless the lane already holds one.
    Open(Opener),
    /// Anchors the panel; answered `Stacked`.
    Place(Option<WindowRef>),
    /// Orders the panel in, and keeps what the system reads of it in the stage's occlusion.
    Show,
    /// Reads the panel's place against an anchor; answered `Stacked`.
    Stack(Option<WindowRef>),
    /// Takes the panel off screen.
    Hide,
    /// Closes the panel and proves it gone before this deadline.
    Destroy(Instant),
}

/// Main's answer to one op.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reply {
    /// Main holds the op's panel: whether the op did what was asked. An op dropped unrun while
    /// the panel is still held answers false, a place or a stack read included.
    Ran(bool),
    /// A place or a stack read ran: where the panel reads. The stage reads any other answer to
    /// one, `Ran(false)` or `Gone`, as `Wrong`.
    Stacked(Stack),
    /// Main checked that it holds no panel of the op's generation. A destroy also proved this
    /// before its deadline.
    Gone,
}

/// One op on its way to main.
pub(crate) struct Posted {
    lane: Arc<Lane>,
    generation: u64,
    ticket: u64,
    op: Op,
}

const _: () = {
    const fn sent<T: Send>() {}
    sent::<Posted>();
};

/// What a stage thread and main share: the watermark that cancels its stale ops, and the one
/// reply slot main answers in.
#[derive(Default)]
pub(crate) struct Lane {
    /// The newest generation the stage retired. The stage owns at most one host, so one
    /// watermark cancels every stale op it posted.
    retired: AtomicU64,
    /// The newest answer: the ticket it answers, and the reply.
    answer: Mutex<Option<(u64, Reply)>>,
    answered: Condvar,
    /// Whether the stage's host shows, as main last read it.
    occlusion: Occlusion,
    /// The stage thread's semaphore, once its wait has taken the lane.
    wake: OnceLock<DispatchRetained<DispatchSemaphore>>,
    /// Main noted the host since the wait last asked.
    noted: AtomicBool,
    /// How many screen changes main noted since the lane was made.
    screens: AtomicU64,
}

/// Whether a stage's host shows, as main last read it: one word holding the generation it was
/// read for and the answer, so a read for any other generation answers hidden, and a late write
/// for an older generation, such as a stale notification's, changes nothing.
#[derive(Default)]
pub(crate) struct Occlusion(AtomicU64);

impl Occlusion {
    /// Keeps `visible` for `generation`, unless a newer generation's answer is already kept.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "what the system reads of a host is one yes or no"
    )]
    pub(crate) fn write(&self, generation: u64, visible: bool) {
        let word = generation << 1 | u64::from(visible);
        let newest = |kept: u64| (kept >> 1 <= generation).then_some(word);
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, newest)
            .ok();
    }

    /// Whether `generation`'s host reads visible.
    pub(crate) fn visible(&self, generation: u64) -> bool {
        self.0.load(Ordering::Acquire) == generation << 1 | 1
    }
}

impl Lane {
    fn answer(&self, ticket: u64, reply: Reply) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some((ticket, reply));
        self.answered.notify_all();
    }

    fn destroyed(&self, ticket: u64, reply: Reply, until: Instant) {
        let mut answer = self.answer.lock().unwrap_or_else(PoisonError::into_inner);
        if answer.is_some_and(|(kept, _)| kept > ticket) {
            return;
        }
        let timely = if Instant::now() < until {
            reply
        } else {
            Reply::Ran(false)
        };
        *answer = Some((ticket, timely));
        drop(answer);
        self.answered.notify_all();
        self.noted(|wake| {
            wake.signal();
        });
    }

    /// Keeps what main read of `generation`'s host, then hands the stage's semaphore to `signal`
    /// once its wait has taken the lane, so the stage reads the write after it wakes.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "what the system reads of a host is one yes or no"
    )]
    pub(crate) fn note(
        &self,
        generation: u64,
        visible: bool,
        signal: impl FnOnce(&DispatchSemaphore),
    ) {
        self.occlusion.write(generation, visible);
        self.noted(signal);
    }

    /// Counts a screen change main noted, then wakes the stage as [`Lane::note`] does.
    pub(crate) fn screened(&self, signal: impl FnOnce(&DispatchSemaphore)) {
        self.screens.fetch_add(1, Ordering::AcqRel);
        self.noted(signal);
    }

    /// Marks the lane noted, then hands the stage's semaphore to `signal` once its wait has taken
    /// the lane.
    fn noted(&self, signal: impl FnOnce(&DispatchSemaphore)) {
        self.noted.store(true, Ordering::Release);
        // Paired with `Remote::wake`'s: one side sees the other, so no note goes unseen.
        atomic::fence(Ordering::SeqCst);
        if let Some(wake) = self.wake.get() {
            signal(wake);
        }
    }
}

/// The stage thread's end of its host on main: its lane, the generation it holds and the last
/// ticket, and `post`, which hands an op to main.
pub(crate) struct Remote<P> {
    post: P,
    lane: Arc<Lane>,
    generation: u64,
    ticket: u64,
}

/// The one `Destroy` a stage is waiting to prove.
#[derive(Clone, Copy)]
pub(super) struct Retirement {
    ticket: u64,
    pub(super) until: Instant,
}

impl<P: Fn(Posted)> Remote<P> {
    /// A stage's end with no host, posting through `post`.
    pub(crate) fn new(post: P) -> Self {
        Self {
            post,
            lane: Arc::default(),
            generation: 0,
            ticket: 0,
        }
    }

    /// Opens the next generation's host with `opener`, waiting until `until` at most for main's
    /// answer. One that doesn't come in time is destroyed with `grace` more: the retire makes a
    /// late open make nothing, and main's `Destroy` closes one already made. Then the error says
    /// whether main proved no panel is left.
    pub(crate) fn open(
        &mut self,
        opener: Opener,
        until: Instant,
        grace: Duration,
    ) -> Result<Reply, bool> {
        self.generation += 1;
        self.ask(Op::Open(opener), until)
            .ok_or_else(|| self.destroy(Instant::now() + grace))
    }

    /// Hands the stage thread's `semaphore` to the lane, so main's notes and retirement proofs
    /// wake its wait. The lane keeps the first it is handed: a stage thread waits on one `Signal`.
    pub(crate) fn wake(&self, semaphore: &DispatchRetained<DispatchSemaphore>) {
        let held = self.lane.wake.get_or_init(|| semaphore.clone());
        debug_assert!(
            ptr::eq::<DispatchSemaphore>(&raw const **held, &raw const **semaphore),
            "one signal waits on a stage thread"
        );
        atomic::fence(Ordering::SeqCst);
    }

    /// Whether main noted the host since the wait last asked, including before the wait took the
    /// lane.
    pub(crate) fn news(&self) -> bool {
        self.lane.noted.swap(false, Ordering::AcqRel)
    }

    /// The lane main answers this remote in.
    #[cfg(test)]
    pub(crate) fn lane(&self) -> &Arc<Lane> {
        &self.lane
    }

    /// How many screen changes main noted for this stage.
    pub(crate) fn screens(&self) -> u64 {
        self.lane.screens.load(Ordering::Acquire)
    }

    /// Whether the current generation's host reads visible.
    pub(crate) fn visible(&self) -> bool {
        self.lane.occlusion.visible(self.generation)
    }

    /// Asks `op` of the current generation, waiting until `until` at most for main's answer.
    pub(crate) fn ask(&mut self, op: Op, until: Instant) -> Option<Reply> {
        let ticket = self.send(op);
        self.wait(ticket, until)
    }

    /// Retires the current generation and waits until `until` at most for main to find no panel
    /// of it. False when main answers otherwise or not in time.
    pub(crate) fn destroy(&mut self, until: Instant) -> bool {
        let pending = self.begin_destroy(until);
        self.wait_destroy(pending)
    }

    /// Posts `op` on the current generation; its ticket.
    fn send(&mut self, op: Op) -> u64 {
        self.ticket += 1;
        (self.post)(Posted {
            lane: Arc::clone(&self.lane),
            generation: self.generation,
            ticket: self.ticket,
            op,
        });
        self.ticket
    }

    /// Raises the watermark to the current generation, so main drops its ops still queued, then
    /// posts its `Destroy` without waiting for the proof.
    pub(super) fn begin_destroy(&mut self, until: Instant) -> Retirement {
        self.lane.retired.store(self.generation, Ordering::Release);
        Retirement {
            ticket: self.send(Op::Destroy(until)),
            until,
        }
    }

    pub(super) fn poll_destroy(&self, pending: Retirement) -> Option<bool> {
        let answer = match self.lane.answer.try_lock() {
            Ok(answer) => *answer,
            Err(TryLockError::Poisoned(answer)) => *answer.into_inner(),
            Err(TryLockError::WouldBlock) => None,
        };
        if let Some((ticket, reply)) = answer
            && ticket == pending.ticket
        {
            Some(reply == Reply::Gone)
        } else {
            (Instant::now() >= pending.until).then_some(false)
        }
    }

    pub(super) fn wait_destroy(&self, pending: Retirement) -> bool {
        self.wait(pending.ticket, pending.until) == Some(Reply::Gone)
    }

    #[cfg(test)]
    fn retire(&mut self) -> u64 {
        self.begin_destroy(Instant::now() + Duration::from_secs(5))
            .ticket
    }

    /// The answer to `ticket`, waiting until `until` at most. An answer to another ticket is
    /// never this one's.
    fn wait(&self, ticket: u64, until: Instant) -> Option<Reply> {
        let mut answer = self
            .lane
            .answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some((answered, reply)) = *answer
                && answered == ticket
            {
                return Some(reply);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            answer = self
                .lane
                .answered
                .wait_timeout(answer, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// One host's panel on main.
struct Entry {
    lane: Arc<Lane>,
    generation: u64,
    panel: Box<dyn Panel>,
}

/// Main's registry: every host panel, at most one per lane, until main no longer finds it.
#[derive(Default)]
pub(crate) struct Hosts {
    entries: Vec<Entry>,
    /// Set at quit: every op after it, but `Destroy`, is dropped.
    quit: bool,
}

impl Hosts {
    /// Runs one op and answers it, or hands a `Destroy` back to recheck later on main.
    pub(crate) fn run(&mut self, mtm: MainThreadMarker, posted: Posted) -> Option<Posted> {
        let Posted {
            lane,
            generation,
            ticket,
            op,
        } = posted;
        let at = self
            .entries
            .iter()
            .position(|entry| Arc::ptr_eq(&entry.lane, &lane));
        let held = at.and_then(|at| {
            self.entries
                .get_mut(at)
                .filter(|entry| entry.generation == generation)
                .map(|entry| (at, entry))
        });
        let reply = match op {
            Op::Destroy(until) => {
                let reply = match held {
                    Some((at, entry)) => {
                        if entry.panel.close() {
                            self.entries.swap_remove(at);
                            Reply::Gone
                        } else if Instant::now() < until {
                            return Some(Posted {
                                lane,
                                generation,
                                ticket,
                                op,
                            });
                        } else {
                            Reply::Ran(false)
                        }
                    }
                    None => Reply::Gone,
                };
                lane.destroyed(ticket, reply, until);
                return None;
            }
            _ if self.quit || generation <= lane.retired.load(Ordering::Acquire) => {
                Some(held.map_or(Reply::Gone, |_| Reply::Ran(false)))
            }
            Op::Open(_) if at.is_some() => {
                lane.answer(ticket, Reply::Ran(false));
                debug_assert!(
                    at.is_none(),
                    "a stage owns at most one host, which is why one retired watermark cancels its \
                     stale ops"
                );
                None
            }
            Op::Open(opener) => Some(Reply::Ran(self.open(mtm, &lane, generation, opener))),
            Op::Place(behind) => Some(held.map_or(Reply::Gone, |(_, entry)| {
                Reply::Stacked(entry.panel.place(behind))
            })),
            Op::Show => Some(held.map_or(Reply::Gone, |(_, entry)| {
                let shown = entry.panel.show();
                if let Some(visible) = shown {
                    lane.occlusion.write(generation, visible);
                }
                Reply::Ran(shown.is_some())
            })),
            Op::Stack(behind) => Some(held.map_or(Reply::Gone, |(_, entry)| {
                Reply::Stacked(entry.panel.stack(behind))
            })),
            Op::Hide => Some(held.map_or(Reply::Gone, |(_, entry)| Reply::Ran(entry.panel.hide()))),
        };
        if let Some(reply) = reply {
            lane.answer(ticket, reply);
        }
        None
    }

    /// Makes `generation`'s panel for `lane`; whether it did.
    fn open(
        &mut self,
        mtm: MainThreadMarker,
        lane: &Arc<Lane>,
        generation: u64,
        opener: Opener,
    ) -> bool {
        let Some(panel) = opener(mtm, lane, generation) else {
            return false;
        };
        self.entries.push(Entry {
            lane: Arc::clone(lane),
            generation,
            panel,
        });
        true
    }

    /// Quit: drops every later op but `Destroy`, and closes every panel. One main no longer
    /// finds is let go; one it still finds stays, for a `Destroy` to try again.
    pub(crate) fn retire_all(&mut self) {
        self.quit = true;
        self.entries.retain_mut(|entry| !entry.panel.close());
    }
}

thread_local! {
    /// The registry, on main only.
    static HOSTS: RefCell<Hosts> = RefCell::default();
}

/// Hands `posted` to main's queue, where the registry runs it. Main's queue runs on main, so the
/// marker is always there; were it not, the op would be dropped unanswered, as a late one is.
pub(crate) fn post(posted: Posted) {
    DispatchQueue::main().exec_async(move || run_on_main(posted, true));
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "only the first main turn asks for an AppKit wake"
)]
fn run_on_main(posted: Posted, first: bool) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(again) = HOSTS.with_borrow_mut(|hosts| hosts.run(mtm, posted)) else {
        return;
    };
    let Op::Destroy(until) = again.op else {
        return;
    };
    if first {
        wake_event_loop(mtm);
    }
    if let Some(delay) = proof_delay(Instant::now(), until)
        && let Ok(when) = DispatchTime::try_from(delay)
    {
        DispatchQueue::main()
            .after(when, move || run_on_main(again, false))
            .ok();
    }
}

fn proof_delay(now: Instant, until: Instant) -> Option<Duration> {
    let wait = until
        .saturating_duration_since(now)
        .saturating_sub(PROOF_MARGIN);
    (!wait.is_zero()).then_some(wait.min(PROOF_INTERVAL))
}

/// At quit, on main: closes every host panel synchronously, and drops every op still queued for
/// one but its `Destroy`. A stage still waiting reads `Gone` when main reaches its op, or
/// `Ran(false)` while main still finds its panel.
pub fn retire_all() {
    debug_assert!(
        MainThreadMarker::new().is_some(),
        "the hosts are main's, so only main retires them"
    );
    HOSTS.with_borrow_mut(Hosts::retire_all);
}
