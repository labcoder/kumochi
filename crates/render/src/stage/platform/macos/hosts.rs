//! The Mac's host panels, owned on main (docs/development/render.md). `AppKit` objects live only
//! on the main thread, in [`Hosts`]. A stage thread names its host by a generation, posts each op
//! to main with a ticket, and waits a bounded time for the answer in its [`Lane`]. An op for a
//! generation the stage retired is dropped unrun, but a `Destroy`, which answers `Gone` only once
//! main no longer finds the panel. D5b adds the panel and the main-queue post, and extends the op
//! set: `Show`, `Stack`, an anchored `Place`, a richer answer, and handing back the layer.

use std::{
    cell::RefCell,
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use objc2::MainThreadMarker;

#[cfg(test)]
mod tests;

/// What main does to one host's panel.
pub(crate) trait Panel {
    /// Orders the panel behind its anchor and reads it back.
    fn place(&mut self) -> bool;
    /// Hides the panel and reads it back.
    fn hide(&mut self) -> bool;
    /// Orders the panel out and closes it, then whether main no longer finds it.
    fn close(&mut self) -> bool;
}

/// Makes a host's panel on main; none when it can't, with nothing left.
pub(crate) type Opener = Box<dyn FnOnce() -> Option<Box<dyn Panel>> + Send>;

/// One op on a host's panel: the set D5a's tests drive, which D5b extends.
pub(crate) enum Op {
    /// Makes the panel, unless the lane already holds one.
    Open(Opener),
    Place,
    /// Takes the panel off screen.
    Hide,
    /// Closes the panel; never dropped, so a retire always gets its answer.
    Destroy,
}

/// Main's answer to one op.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reply {
    /// The op ran: whether it did what was asked.
    Ran(bool),
    /// Main holds no panel of the op's generation, checked.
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
}

impl Lane {
    fn answer(&self, ticket: u64, reply: Reply) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some((ticket, reply));
        self.answered.notify_all();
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
    /// answer. One that doesn't come in time retires the generation, so a late open makes
    /// nothing, and main's `Destroy` closes one already made; none then, as nothing is proved.
    pub(crate) fn open(&mut self, opener: Opener, until: Instant) -> Option<Reply> {
        self.generation += 1;
        let reply = self.ask(Op::Open(opener), until);
        if reply.is_none() {
            self.retire();
        }
        reply
    }

    /// Asks `op` of the current generation, waiting until `until` at most for main's answer.
    pub(crate) fn ask(&mut self, op: Op, until: Instant) -> Option<Reply> {
        let ticket = self.send(op);
        self.wait(ticket, until)
    }

    /// Retires the current generation and waits until `until` at most for main to find no panel
    /// of it, so a teardown's last destroy gets what its deadline has left. False when main
    /// answers otherwise or not in time.
    pub(crate) fn destroy(&mut self, until: Instant) -> bool {
        let ticket = self.retire();
        self.wait(ticket, until) == Some(Reply::Gone)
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
    /// posts its `Destroy`; its ticket.
    fn retire(&mut self) -> u64 {
        self.lane.retired.store(self.generation, Ordering::Release);
        self.send(Op::Destroy)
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
    /// Runs one op main took from its queue, and answers it in its lane. A dropped op answers
    /// `Gone` when main holds no panel of its generation, and `Ran(false)` while it holds one.
    pub(crate) fn run(&mut self, posted: Posted) {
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
            Op::Destroy => Some(match held {
                Some((at, entry)) => {
                    if entry.panel.close() {
                        self.entries.swap_remove(at);
                        Reply::Gone
                    } else {
                        Reply::Ran(false)
                    }
                }
                None => Reply::Gone,
            }),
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
            Op::Open(opener) => Some(Reply::Ran(self.open(&lane, generation, opener))),
            Op::Place => {
                Some(held.map_or(Reply::Gone, |(_, entry)| Reply::Ran(entry.panel.place())))
            }
            Op::Hide => Some(held.map_or(Reply::Gone, |(_, entry)| Reply::Ran(entry.panel.hide()))),
        };
        if let Some(reply) = reply {
            lane.answer(ticket, reply);
        }
    }

    /// Makes `generation`'s panel for `lane`; whether it did.
    fn open(&mut self, lane: &Arc<Lane>, generation: u64, opener: Opener) -> bool {
        let Some(panel) = opener() else {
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
