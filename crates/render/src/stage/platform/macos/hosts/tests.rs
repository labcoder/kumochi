//! The registry against a fake main queue: a `VecDeque` each test drains by hand.

use std::{
    cell::RefCell,
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::NonNull,
    rc::Rc,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use dispatch2::{DispatchSemaphore, DispatchTime};
use kumochi_protocol::geometry::WindowRef;
use objc2::MainThreadMarker;
use objc2_foundation::{NSNotification, NSNotificationCenter, ns_string};

use super::{Hosts, Occlusion, Op, Opener, Panel, Posted, Remote, Reply, proof_delay};
use crate::limits::MAIN_OP_DEADLINE;
use crate::stage::platform::macos::panel::Observer;
use crate::stage::{RETIRE_PROOF_GRACE, Stack};

/// What every fake panel did, in order: the act and the panel's number.
type Log = Arc<Mutex<Vec<(&'static str, u64)>>>;

/// A panel that notes each act with its number, but a place or a stack read, which notes the
/// anchor's number, 0 for none. Its close is verified only when `closes`, and a show answers
/// `shown`: none when it doesn't read ordered in, else whether the system reads it visible.
struct Fake {
    number: u64,
    closes: Arc<AtomicBool>,
    shown: Option<bool>,
    log: Log,
}

impl Fake {
    fn note(&self, act: &'static str) {
        self.noted(act, self.number);
    }

    fn noted(&self, act: &'static str, number: u64) {
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((act, number));
    }
}

impl Panel for Fake {
    fn place(&mut self, behind: Option<WindowRef>) -> Stack {
        self.noted("place", behind.map_or(0, |anchor| anchor.0));
        Stack::Behind
    }

    fn show(&mut self) -> Option<bool> {
        self.note("show");
        self.shown
    }

    fn stack(&mut self, behind: Option<WindowRef>) -> Stack {
        self.noted("stack", behind.map_or(0, |anchor| anchor.0));
        Stack::Unanchored
    }

    fn hide(&mut self) -> bool {
        self.note("hide");
        true
    }

    fn close(&mut self) -> bool {
        self.note("close");
        self.closes.load(Ordering::Relaxed)
    }
}

/// An opener for panel `number`, whose close is verified.
fn opener(log: &Log, number: u64) -> Opener {
    open(Fake {
        number,
        closes: Arc::new(AtomicBool::new(true)),
        shown: Some(true),
        log: Arc::clone(log),
    })
}

/// An opener for panel `number`, which main still finds after every close.
fn stuck(log: &Log, number: u64) -> Opener {
    open(Fake {
        number,
        closes: Arc::new(AtomicBool::new(false)),
        shown: Some(true),
        log: Arc::clone(log),
    })
}

/// An opener that notes its open and makes `panel`.
fn open(panel: Fake) -> Opener {
    Box::new(move |_, _, _| {
        panel.note("open");
        let panel: Box<dyn Panel> = Box::new(panel);
        Some(panel)
    })
}

type Queue = Rc<RefCell<VecDeque<Posted>>>;

/// Main's marker on a test thread.
fn main() -> MainThreadMarker {
    // SAFETY: the fake panels reach no object only main may touch, so nothing relies on the
    // marker's proof.
    unsafe { MainThreadMarker::new_unchecked() }
}

/// A stage's end whose posts wait in `queue` until the test drains it.
fn remote(queue: &Queue) -> Remote<impl Fn(Posted) + use<>> {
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
        assert!(hosts.run(main(), posted).is_none());
    }
}

fn acts(log: &Log) -> Vec<(&'static str, u64)> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The answer to `ticket` already written, without waiting.
fn answered<P: Fn(Posted)>(remote: &Remote<P>, ticket: u64) -> Option<Reply> {
    remote.wait(ticket, Instant::now())
}

/// Posts the next generation's open without waiting, as an open still on main's queue.
fn post_open<P: Fn(Posted)>(remote: &mut Remote<P>, opener: Opener) -> u64 {
    remote.generation += 1;
    remote.send(Op::Open(opener))
}

/// Runs the next queued op on `hosts`, as main would.
fn step(queue: &Queue, hosts: &mut Hosts) {
    let posted = queue.borrow_mut().pop_front().expect("an op is queued");
    assert!(hosts.run(main(), posted).is_none());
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
fn a_retire_before_main_runs_the_open_makes_no_panel_and_answers_only_gone() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    let open = post_open(&mut stage, opener(&log, 1));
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
    post_open(&mut stage, opener(&log, 1));
    drain(&queue, &mut hosts);
    // A place that timed out at the stage, still queued behind main's stall.
    let queued = stage.send(Op::Place(None));
    stage.retire();
    let open = post_open(&mut stage, opener(&log, 2));
    step(&queue, &mut hosts);
    assert_eq!(
        last(&stage),
        Some((queued, Reply::Ran(false))),
        "the queued place, retired with its panel still held, fails at once"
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
    assert!(
        hosts
            .run(
                main(),
                Posted {
                    lane: Arc::clone(&stage.lane),
                    generation: 1,
                    ticket: queued,
                    op: Op::Place(None),
                },
            )
            .is_none()
    );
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
fn a_destroy_that_times_out_closes_when_run_but_cannot_prove_timely_retirement() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    post_open(&mut stage, opener(&log, 1));
    drain(&queue, &mut hosts);
    let asked = Instant::now();
    assert!(
        !stage.destroy(asked + MAIN_OP_DEADLINE),
        "a destroy main hasn't run isn't proved gone"
    );
    assert!(
        asked.elapsed() >= MAIN_OP_DEADLINE,
        "the destroy waited until its deadline"
    );
    drain(&queue, &mut hosts);
    assert_eq!(
        acts(&log),
        [("open", 1), ("close", 1)],
        "the late drain closes"
    );
    assert_eq!(
        last(&stage),
        Some((2, Reply::Ran(false))),
        "the late drain cleaned the panel but cannot return timely proof"
    );
    let open = post_open(&mut stage, opener(&log, 2));
    assert_eq!(
        answered(&stage, open),
        None,
        "the retired generation's answer proves nothing newer"
    );
    drain(&queue, &mut hosts);
    assert_eq!(
        answered(&stage, open),
        Some(Reply::Ran(true)),
        "the open's own answer"
    );
}

#[test]
fn the_last_proof_has_time_to_answer_before_the_deadline() {
    let now = Instant::now();
    let ms = Duration::from_millis;
    assert_eq!(proof_delay(now, now + RETIRE_PROOF_GRACE), Some(ms(8)));
    assert_eq!(proof_delay(now, now + ms(8)), Some(ms(7)));
    assert_eq!(proof_delay(now, now + ms(2)), Some(ms(1)));
    assert_eq!(proof_delay(now, now + ms(1)), None);
    assert_eq!(proof_delay(now, now), None);
}

#[test]
fn retirement_proof_wakes_but_an_older_answer_cannot_overwrite_the_newer_one() {
    let mut stage = remote(&Queue::default());
    let wake = DispatchSemaphore::new(0);
    stage.wake(&wake);
    let until = Instant::now() + RETIRE_PROOF_GRACE;
    let older = stage.begin_destroy(until);
    let pending = stage.begin_destroy(until);
    assert_eq!(stage.poll_destroy(pending), None);
    stage.lane.destroyed(pending.ticket, Reply::Gone, until);
    assert_eq!(wake.wait(DispatchTime::NOW), 0);
    assert!(stage.news());
    assert_eq!(stage.poll_destroy(pending), Some(true));
    stage.lane.destroyed(older.ticket, Reply::Ran(false), until);
    assert_ne!(wake.wait(DispatchTime::NOW), 0);
    assert!(!stage.news());
    assert_eq!(stage.poll_destroy(pending), Some(true));
}

#[test]
fn a_destroy_waits_only_until_the_deadline_it_is_given() {
    let queue = Queue::default();
    let mut stage = remote(&queue);
    post_open(&mut stage, opener(&Log::default(), 1));
    let asked = Instant::now();
    assert!(!stage.destroy(asked), "nothing answered, so not gone");
    assert!(
        asked.elapsed() < MAIN_OP_DEADLINE,
        "a destroy given a spent deadline doesn't wait"
    );
}

#[test]
fn an_open_that_times_out_retires_its_generation() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    assert_eq!(
        stage.open(opener(&log, 1), Instant::now(), Duration::ZERO),
        Err(false),
        "main ran nothing in time, nor the destroy after it"
    );
    drain(&queue, &mut hosts);
    assert_eq!(acts(&log), [], "the late open makes no panel");
    assert_eq!(
        last(&stage),
        Some((2, Reply::Ran(false))),
        "the retire's destroy came after the spent grace"
    );
}

#[test]
fn an_open_whose_opener_fails_holds_nothing() {
    let (queue, mut hosts) = (Queue::default(), Hosts::default());
    let mut stage = remote(&queue);
    let open = post_open(&mut stage, Box::new(|_, _, _| None));
    drain(&queue, &mut hosts);
    assert_eq!(
        answered(&stage, open),
        Some(Reply::Ran(false)),
        "the open failed"
    );
    let place = stage.send(Op::Place(None));
    drain(&queue, &mut hosts);
    assert_eq!(
        answered(&stage, place),
        Some(Reply::Gone),
        "no panel is held for it"
    );
}

#[test]
fn a_closed_panel_still_held_on_main_does_not_finish_the_retire() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    let released = Arc::new(AtomicBool::new(false));
    post_open(
        &mut stage,
        open(Fake {
            number: 1,
            closes: Arc::clone(&released),
            shown: Some(true),
            log: Arc::clone(&log),
        }),
    );
    drain(&queue, &mut hosts);
    let destroy = stage.begin_destroy(Instant::now() + Duration::from_secs(5));
    let posted = queue.borrow_mut().pop_front().expect("destroy was posted");
    let retry = hosts
        .run(main(), posted)
        .expect("the proof needs another turn");
    assert_eq!(
        stage.poll_destroy(destroy),
        None,
        "the proof is still pending"
    );
    assert_eq!(hosts.entries.len(), 1, "main still holds the closed panel");
    released.store(true, Ordering::Relaxed);
    assert!(
        hosts.run(main(), retry).is_none(),
        "the retry proved it gone"
    );
    assert_eq!(
        stage.poll_destroy(destroy),
        Some(true),
        "the same retire got its proof"
    );
    let next = post_open(&mut stage, opener(&log, 2));
    drain(&queue, &mut hosts);
    assert_eq!(
        answered(&stage, next),
        Some(Reply::Ran(true)),
        "a new host can open"
    );
}

#[test]
fn a_proof_after_its_deadline_does_not_finish_a_timed_out_retire() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    post_open(&mut stage, opener(&log, 1));
    drain(&queue, &mut hosts);
    let past = Instant::now()
        .checked_sub(Duration::from_millis(1))
        .expect("the previous millisecond exists");
    let destroy = stage.begin_destroy(past);
    assert_eq!(stage.poll_destroy(destroy), Some(false));
    step(&queue, &mut hosts);
    assert!(hosts.entries.is_empty(), "main cleaned up the late panel");
    assert_eq!(
        stage.poll_destroy(destroy),
        Some(false),
        "the late proof is not timely"
    );
}

#[test]
fn a_destroy_main_cannot_verify_stays_not_gone() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    post_open(&mut stage, stuck(&log, 1));
    drain(&queue, &mut hosts);
    stage.begin_destroy(Instant::now());
    let again = stage.begin_destroy(Instant::now()).ticket;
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
}

#[test]
fn an_open_while_an_entry_is_live_is_refused_unrun() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    post_open(&mut stage, opener(&log, 1));
    drain(&queue, &mut hosts);
    let second = post_open(&mut stage, opener(&log, 2));
    let posted = queue
        .borrow_mut()
        .pop_front()
        .expect("the second open is queued");
    let refused = catch_unwind(AssertUnwindSafe(|| hosts.run(main(), posted)));
    let named = refused.as_ref().err().is_some_and(|panic| {
        panic
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
            .is_some_and(|message| message.starts_with("a stage owns at most one host"))
    });
    assert_eq!(
        named,
        cfg!(debug_assertions),
        "a debug build names the invariant"
    );
    assert_eq!(
        answered(&stage, second),
        Some(Reply::Ran(false)),
        "refused in every build"
    );
    assert_eq!(acts(&log), [("open", 1)], "the second opener never ran");
    assert_eq!(hosts.entries.len(), 1, "the first panel stays held");
}

#[test]
fn retire_all_closes_every_panel_and_drops_later_ops() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let (mut first, mut second) = (remote(&queue), remote(&queue));
    post_open(&mut first, opener(&log, 1));
    post_open(&mut second, opener(&log, 2));
    drain(&queue, &mut hosts);
    first.send(Op::Place(None));
    hosts.retire_all();
    let open = post_open(&mut second, opener(&log, 3));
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
fn retire_all_keeps_a_panel_main_still_finds() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    post_open(&mut stage, stuck(&log, 1));
    drain(&queue, &mut hosts);
    hosts.retire_all();
    let hide = stage.send(Op::Hide);
    step(&queue, &mut hosts);
    assert_eq!(
        last(&stage),
        Some((hide, Reply::Ran(false))),
        "an op after quit fails at once while the panel is still found"
    );
    let destroy = stage.begin_destroy(Instant::now()).ticket;
    step(&queue, &mut hosts);
    assert_eq!(
        acts(&log),
        [("open", 1), ("close", 1), ("close", 1)],
        "the destroy after quit tries the kept panel again"
    );
    assert_eq!(
        last(&stage),
        Some((destroy, Reply::Ran(false))),
        "still not gone"
    );
}

/// Runs `stage.wait(ticket, until)` on a thread of its own, after telling `started`; its answer
/// and how long it took arrive on the receiver.
fn waiter(
    lane: Arc<super::Lane>,
    ticket: u64,
    bound: Duration,
) -> (
    mpsc::Receiver<()>,
    mpsc::Receiver<(Option<Reply>, Duration)>,
) {
    let (started, waiting) = mpsc::channel();
    let (done, ended) = mpsc::channel();
    thread::spawn(move || {
        let stage = Remote {
            post: |_: Posted| {},
            lane,
            generation: 1,
            ticket,
        };
        let asked = Instant::now();
        started.send(()).ok();
        let answer = stage.wait(ticket, asked + bound);
        done.send((answer, asked.elapsed())).ok();
    });
    (waiting, ended)
}

#[test]
fn a_wait_ends_at_its_deadline_through_other_answers() {
    let mut stage = remote(&Queue::default());
    let ticket = post_open(&mut stage, opener(&Log::default(), 1));
    let bound = Duration::from_millis(200);
    let (waiting, ended) = waiter(Arc::clone(&stage.lane), ticket, bound);
    waiting.recv().expect("the waiter starts");
    stage.lane.answer(ticket + 1, Reply::Gone);
    let (answer, elapsed) = ended
        .recv_timeout(Duration::from_secs(5))
        .expect("the wait ends by its deadline");
    assert_eq!(answer, None, "another ticket's answer isn't this one's");
    assert!(
        elapsed >= bound,
        "the wait ran to its deadline, {elapsed:?}"
    );
}

#[test]
fn a_wait_ends_when_its_answer_comes() {
    let mut stage = remote(&Queue::default());
    let ticket = post_open(&mut stage, opener(&Log::default(), 1));
    let bound = Duration::from_secs(5);
    let (waiting, ended) = waiter(Arc::clone(&stage.lane), ticket, bound);
    waiting.recv().expect("the waiter starts");
    // Long enough for the waiter to be parked in its wait, so only the answer's wake ends it.
    thread::sleep(Duration::from_millis(50));
    stage.lane.answer(ticket, Reply::Ran(true));
    let (answer, elapsed) = ended.recv_timeout(bound * 2).expect("the wait ends");
    assert_eq!(answer, Some(Reply::Ran(true)), "its own answer");
    assert!(elapsed < bound, "woken by the answer, {elapsed:?}");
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
    post_open(
        &mut stage,
        open(Fake {
            number: 1,
            closes: Arc::new(AtomicBool::new(true)),
            shown: Some(false),
            log: Arc::clone(&log),
        }),
    );
    let show = stage.send(Op::Show);
    drain(&queue, &mut hosts);
    assert_eq!(answered(&stage, show), Some(Reply::Ran(true)), "ordered in");
    assert!(
        !stage.lane.occlusion.visible(1),
        "ordered in while the system reads it occluded, it reads hidden"
    );
    stage.retire();
    post_open(&mut stage, opener(&log, 2));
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
    post_open(&mut stage, opener(&log, 1));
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
    assert_eq!(
        acts(&log),
        [("open", 1), ("place", 7), ("stack", 7)],
        "each read was given its anchor"
    );
}

#[test]
fn a_show_not_ordered_in_answers_false_and_keeps_no_occlusion() {
    let (queue, log, mut hosts) = (Queue::default(), Log::default(), Hosts::default());
    let mut stage = remote(&queue);
    post_open(
        &mut stage,
        open(Fake {
            number: 1,
            closes: Arc::new(AtomicBool::new(true)),
            shown: None,
            log: Arc::clone(&log),
        }),
    );
    stage.lane.occlusion.write(1, true);
    let show = stage.send(Op::Show);
    drain(&queue, &mut hosts);
    assert_eq!(
        answered(&stage, show),
        Some(Reply::Ran(false)),
        "not ordered in"
    );
    assert!(
        stage.lane.occlusion.visible(1),
        "the occlusion main kept before is unchanged"
    );
}

#[test]
fn a_note_is_written_before_the_stage_is_woken_and_is_news_before_the_wait_takes_the_lane() {
    let stage = remote(&Queue::default());
    let lane = Arc::clone(&stage.lane);
    lane.note(1, true, |_| panic!("no wait has taken the lane"));
    assert!(stage.news(), "a note before the wait is still news");
    assert!(!stage.news(), "news is answered once");
    stage.wake(&DispatchSemaphore::new(0));
    let mut seen = None;
    lane.note(2, true, |_| {
        seen = Some((lane.occlusion.visible(2), stage.news()));
    });
    assert_eq!(seen, Some((true, true)), "the wake finds the note written");
}

/// A panel that only holds an observer, and closes verified.
struct Watched(#[expect(dead_code, reason = "held for its drop")] Observer);

impl Panel for Watched {
    fn place(&mut self, _: Option<WindowRef>) -> Stack {
        Stack::Wrong
    }

    fn show(&mut self) -> Option<bool> {
        None
    }

    fn stack(&mut self, _: Option<WindowRef>) -> Stack {
        Stack::Wrong
    }

    fn hide(&mut self) -> bool {
        true
    }

    fn close(&mut self) -> bool {
        true
    }
}

#[test]
fn a_destroy_takes_the_panels_observer_off_its_center() {
    let name = || ns_string!("StageTestDestroyRemovesItsObserver");
    let post = || {
        // SAFETY: the name is a constant string, and no object or user info is passed.
        unsafe { NSNotificationCenter::defaultCenter().postNotificationName_object(name(), None) };
    };
    let (queue, mut hosts) = (Queue::default(), Hosts::default());
    let mut stage = remote(&queue);
    let heard = Arc::new(AtomicUsize::new(0));
    let observing = Arc::clone(&heard);
    post_open(
        &mut stage,
        Box::new(move |_, _, _| {
            let heard = move |_: NonNull<NSNotification>| {
                observing.fetch_add(1, Ordering::Relaxed);
            };
            let center = NSNotificationCenter::defaultCenter();
            let panel: Box<dyn Panel> =
                Box::new(Watched(Observer::new(center, name(), None, heard)));
            Some(panel)
        }),
    );
    drain(&queue, &mut hosts);
    post();
    let destroy = stage.retire();
    drain(&queue, &mut hosts);
    post();
    assert_eq!(answered(&stage, destroy), Some(Reply::Gone), "destroyed");
    assert_eq!(
        heard.load(Ordering::Relaxed),
        1,
        "heard before the destroy, and not after"
    );
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "one signal waits on a stage thread")]
fn a_second_semaphore_handed_to_a_lane_is_refused_in_debug() {
    let stage = remote(&Queue::default());
    stage.wake(&DispatchSemaphore::new(0));
    stage.wake(&DispatchSemaphore::new(0));
}
