//! The registry against a fake main queue: a `VecDeque` each test drains by hand.

use std::{
    cell::RefCell,
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};

use kumochi_protocol::geometry::WindowRef;

use super::{Hosts, Occlusion, Op, Opener, Panel, Posted, Remote, Reply};
use crate::limits::MAIN_OP_DEADLINE;
use crate::stage::Stack;

/// What every fake panel did, in order: the act and the panel's number.
type Log = Arc<Mutex<Vec<(&'static str, u64)>>>;

/// A panel that notes each act; its close is verified only when `closes`, and the system reads
/// it visible after a show only when `seen`.
struct Fake {
    number: u64,
    closes: bool,
    seen: bool,
    log: Log,
}

impl Fake {
    fn note(&self, act: &'static str) {
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((act, self.number));
    }
}

impl Panel for Fake {
    fn place(&mut self, _: Option<WindowRef>) -> Stack {
        self.note("place");
        Stack::Behind
    }

    fn show(&mut self) -> Option<bool> {
        self.note("show");
        Some(self.seen)
    }

    fn stack(&mut self, _: Option<WindowRef>) -> Stack {
        self.note("stack");
        Stack::Unanchored
    }

    fn hide(&mut self) -> bool {
        self.note("hide");
        true
    }

    fn close(&mut self) -> bool {
        self.note("close");
        self.closes
    }
}

/// An opener for panel `number`, whose close is verified.
fn opener(log: &Log, number: u64) -> Opener {
    open(Fake {
        number,
        closes: true,
        seen: true,
        log: Arc::clone(log),
    })
}

/// An opener for panel `number`, which main still finds after every close.
fn stuck(log: &Log, number: u64) -> Opener {
    open(Fake {
        number,
        closes: false,
        seen: true,
        log: Arc::clone(log),
    })
}

/// An opener that notes its open and makes `panel`.
fn open(panel: Fake) -> Opener {
    Box::new(move || {
        panel.note("open");
        let panel: Box<dyn Panel> = Box::new(panel);
        Some(panel)
    })
}

type Queue = Rc<RefCell<VecDeque<Posted>>>;

/// A stage's end whose posts wait in `queue` until the test drains it.
fn remote(queue: &Queue) -> Remote<impl Fn(Posted)> {
    let queue = Rc::clone(queue);
    Remote::new(move |posted| queue.borrow_mut().push_back(posted))
}

/// Runs every queued op on `hosts`, in order, as main would.
fn drain(queue: &Queue, hosts: &mut Hosts) {
    loop {
        let next = queue.borrow_mut().pop_front();
        let Some(posted) = next else {
            return;
        };
        hosts.run(posted);
    }
}

fn acts(log: &Log) -> Vec<(&'static str, u64)> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The answer to `ticket` already written, without waiting.
fn answered<P: Fn(Posted)>(remote: &Remote<P>, ticket: u64) -> Option<Reply> {
    remote.wait(ticket, Instant::now())
}

/// Runs the next queued op on `hosts`, as main would.
fn step(queue: &Queue, hosts: &mut Hosts) {
    let posted = queue.borrow_mut().pop_front().expect("an op is queued");
    hosts.run(posted);
}

/// The newest answer in `remote`'s slot.
fn last<P: Fn(Posted)>(remote: &Remote<P>) -> Option<(u64, Reply)> {
    *remote
        .lane
        .answer
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

#[test]
fn a_quit_with_main_stalled_makes_no_panel_and_answers_only_gone() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    let open = stage.open(opener(&log, 1));
    let destroy = stage.retire();
    step(&queue, &mut hosts);
    assert_eq!(
        last(&stage),
        Some((open, Reply::Gone)),
        "the open retired before main ran it answers gone"
    );
    step(&queue, &mut hosts);
    assert_eq!(
        last(&stage),
        Some((destroy, Reply::Gone)),
        "the destroy finds no panel"
    );
    assert_eq!(acts(&log), [], "no panel was made");
}

#[test]
fn a_stale_place_after_a_newer_open_does_nothing() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    let first = stage.open(opener(&log, 1));
    drain(&queue, &mut hosts);
    // A place that timed out at the stage, still queued behind main's stall.
    let queued = stage.send(Op::Place(None));
    stage.retire();
    let open = stage.open(opener(&log, 2));
    step(&queue, &mut hosts);
    assert_eq!(
        last(&stage),
        Some((first, Reply::Ran(true))),
        "the queued place, retired with its panel still held, answers nothing"
    );
    drain(&queue, &mut hosts);
    assert_eq!(
        last(&stage),
        Some((open, Reply::Ran(true))),
        "the newer open ran"
    );
    let hide = stage.send(Op::Hide);
    step(&queue, &mut hosts);
    assert_eq!(
        last(&stage),
        Some((hide, Reply::Ran(true))),
        "the current generation's op runs"
    );
    hosts.run(Posted {
        lane: Arc::clone(&stage.lane),
        generation: 1,
        ticket: queued,
        op: Op::Place(None),
    });
    assert_eq!(
        acts(&log),
        [("open", 1), ("close", 1), ("open", 2), ("hide", 2)],
        "neither stale place touches a panel"
    );
    assert_eq!(
        last(&stage),
        Some((queued, Reply::Gone)),
        "a place after the newer open finds no panel of its generation"
    );
}

#[test]
fn a_destroy_that_times_out_is_not_gone_and_its_late_gone_is_ignored() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    stage.open(opener(&log, 1));
    drain(&queue, &mut hosts);
    let asked = Instant::now();
    assert!(
        !stage.destroy(),
        "a destroy main hasn't run isn't proved gone"
    );
    assert!(
        asked.elapsed() >= MAIN_OP_DEADLINE,
        "the destroy elapsed its whole bound"
    );
    drain(&queue, &mut hosts);
    assert_eq!(
        acts(&log),
        [("open", 1), ("close", 1)],
        "the late drain closes"
    );
    assert_eq!(
        last(&stage),
        Some((stage.ticket, Reply::Gone)),
        "the late drain writes the destroy's gone"
    );
    let open = stage.open(opener(&log, 2));
    assert_eq!(
        answered(&stage, open),
        None,
        "the retired generation's gone answers nothing newer"
    );
    drain(&queue, &mut hosts);
    assert_eq!(
        answered(&stage, open),
        Some(Reply::Ran(true)),
        "the open's own answer"
    );
}

#[test]
fn a_destroy_main_cannot_verify_stays_not_gone() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    stage.open(stuck(&log, 1));
    drain(&queue, &mut hosts);
    let first = stage.retire();
    let again = stage.retire();
    drain(&queue, &mut hosts);
    assert_eq!(
        acts(&log),
        [("open", 1), ("close", 1), ("close", 1)],
        "the second destroy tries the kept panel again"
    );
    assert_eq!(
        answered(&stage, again),
        Some(Reply::Ran(false)),
        "still not gone"
    );
    assert_eq!(answered(&stage, first), None, "one slot: the newest answer");
}

#[test]
fn an_open_while_an_entry_is_live_is_refused_unrun() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    stage.open(opener(&log, 1));
    drain(&queue, &mut hosts);
    let second = stage.open(opener(&log, 2));
    let posted = queue
        .borrow_mut()
        .pop_front()
        .expect("the second open is queued");
    let refused = catch_unwind(AssertUnwindSafe(|| hosts.run(posted)));
    let message = refused.as_ref().err().and_then(|panic| {
        panic
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
    });
    if cfg!(debug_assertions) {
        assert!(
            message.is_some_and(|message| message.starts_with("a stage owns at most one host")),
            "a debug build names the invariant"
        );
    } else {
        assert_eq!(answered(&stage, second), Some(Reply::Ran(false)), "refused");
    }
    assert_eq!(acts(&log), [("open", 1)], "the second opener never ran");
    assert_eq!(hosts.entries.len(), 1, "the first panel stays held");
}

#[test]
fn retire_all_closes_every_panel_and_drops_later_ops() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let (mut first, mut second) = (remote(&queue), remote(&queue));
    first.open(opener(&log, 1));
    second.open(opener(&log, 2));
    drain(&queue, &mut hosts);
    first.send(Op::Place(None));
    hosts.retire_all();
    let open = second.open(opener(&log, 3));
    let destroy = first.retire();
    drain(&queue, &mut hosts);
    assert_eq!(
        acts(&log),
        [("open", 1), ("open", 2), ("close", 1), ("close", 2)],
        "both panels closed and nothing ran after"
    );
    assert!(hosts.entries.is_empty(), "no panel is held");
    assert_eq!(
        answered(&second, open),
        Some(Reply::Gone),
        "the open after quit"
    );
    assert_eq!(
        answered(&first, destroy),
        Some(Reply::Gone),
        "the destroy after quit"
    );
}

#[test]
fn a_wait_ends_at_its_deadline_through_other_answers() {
    let (queue, log) = (Queue::default(), Log::default());
    let mut stage = remote(&queue);
    let ticket = stage.open(opener(&log, 1));
    let lane = Arc::clone(&stage.lane);
    let bound = Duration::from_millis(200);
    let (done, ended) = mpsc::channel();
    let waiter = thread::spawn({
        let lane = Arc::clone(&lane);
        move || {
            let stage = Remote {
                post: |_: Posted| {},
                lane,
                generation: 1,
                ticket,
            };
            let asked = Instant::now();
            let answer = stage.wait(ticket, asked + bound);
            done.send((answer, asked.elapsed())).ok();
        }
    });
    thread::sleep(bound / 4);
    lane.answer(ticket + 1, Reply::Gone);
    let (answer, elapsed) = ended
        .recv_timeout(Duration::from_secs(5))
        .expect("the wait ends by its deadline");
    assert_eq!(answer, None, "another ticket's answer isn't this one's");
    assert!(
        elapsed >= bound,
        "the wait ran to its deadline, {elapsed:?}"
    );
    waiter.join().expect("the waiter ends");
}

#[test]
fn a_stale_generation_never_overwrites_a_newer_answer() {
    let occlusion = Occlusion::default();
    occlusion.write(2, true);
    occlusion.write(1, false);
    assert!(
        occlusion.visible(2),
        "the older generation's late write changed nothing"
    );
    assert!(!occlusion.visible(1), "another generation reads hidden");
    occlusion.write(2, false);
    assert!(!occlusion.visible(2), "the same generation overwrites");
    occlusion.write(3, true);
    assert_eq!(
        [occlusion.visible(2), occlusion.visible(3)],
        [false, true],
        "a newer generation overwrites"
    );
}

#[test]
fn a_show_keeps_what_the_system_reads_not_a_constant() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    stage.open(open(Fake {
        number: 1,
        closes: true,
        seen: false,
        log: Arc::clone(&log),
    }));
    let show = stage.send(Op::Show);
    drain(&queue, &mut hosts);
    assert_eq!(answered(&stage, show), Some(Reply::Ran(true)), "ordered in");
    assert!(
        !stage.lane.occlusion.visible(1),
        "ordered in while the system reads it occluded, it reads hidden"
    );
    stage.retire();
    stage.open(opener(&log, 2));
    let show = stage.send(Op::Show);
    drain(&queue, &mut hosts);
    assert_eq!(answered(&stage, show), Some(Reply::Ran(true)), "ordered in");
    assert!(
        stage.lane.occlusion.visible(2),
        "read visible, it reads visible"
    );
}

#[test]
fn a_place_and_a_stack_read_each_answer_their_own_read() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    stage.open(opener(&log, 1));
    let place = stage.send(Op::Place(Some(WindowRef(7))));
    drain(&queue, &mut hosts);
    let placed = answered(&stage, place);
    let stack = stage.send(Op::Stack(Some(WindowRef(7))));
    drain(&queue, &mut hosts);
    assert_eq!(
        (placed, answered(&stage, stack)),
        (
            Some(Reply::Stacked(Stack::Behind)),
            Some(Reply::Stacked(Stack::Unanchored))
        ),
        "the fake's place reads behind and its stack unanchored"
    );
}
