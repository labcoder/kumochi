//! The stage side's host against a fake main thread that runs the registry, with no panel or
//! window made: the open's answers, the configure's transaction, and the wait's wake on a note.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

use kumochi_protocol::geometry::WindowRef;
use objc2::{
    MainThreadMarker,
    runtime::{AnyObject, NSObject},
};

use super::{STAGE, open, wrapped};
use crate::stage::platform::macos::hosts::{Hosts, Opener, Panel, Posted, Remote};
use crate::stage::platform::macos::panel::{is_no_window, no_window};
use crate::stage::platform::{Signal, Timer, Woke, wait};
use crate::stage::{HostFailure, OpenFailure, Stack};

/// How long a test waits for any thread before it fails.
const BOUND: Duration = Duration::from_secs(5);

/// A panel whose every read succeeds.
struct Fake;

impl Panel for Fake {
    fn place(&mut self, _: Option<WindowRef>) -> Stack {
        Stack::Unanchored
    }

    fn show(&mut self) -> Option<bool> {
        Some(true)
    }

    fn stack(&mut self, _: Option<WindowRef>) -> Stack {
        Stack::Unanchored
    }

    fn hide(&mut self) -> bool {
        true
    }

    fn close(&mut self) -> bool {
        true
    }
}

/// Main's marker on the fake main thread.
fn marker() -> MainThreadMarker {
    // SAFETY: the fake panels reach no object only main may touch, so nothing relies on the
    // marker's proof.
    unsafe { MainThreadMarker::new_unchecked() }
}

/// Main as a thread: it runs every op it is posted, first holding them until `held` have come,
/// and ends once the posts stop for the bound.
fn main_thread(posts: Receiver<Posted>, held: usize) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut hosts = Hosts::default();
        let mut early = Vec::new();
        while early.len() < held {
            match posts.recv_timeout(BOUND) {
                Ok(posted) => early.push(posted),
                Err(_) => return,
            }
        }
        for posted in early {
            hosts.run(marker(), posted);
        }
        while let Ok(posted) = posts.recv_timeout(BOUND) {
            hosts.run(marker(), posted);
        }
    })
}

/// An opener whose panel is made only when `delegate` reads back as `NoWindow`.
fn reading(delegate: fn() -> bool) -> Opener {
    Box::new(move |_, _, _| {
        delegate().then(|| {
            let panel: Box<dyn Panel> = Box::new(Fake);
            panel
        })
    })
}

/// The answer to an open through a remote whose main holds its first `held` posts.
fn opened(opener: Opener, held: usize) -> Result<(), OpenFailure> {
    let (post, posts) = mpsc::channel();
    let main = main_thread(posts, held);
    let mut remote = Remote::new(move |posted| drop(post.send(posted)));
    let answer = open(&mut remote, opener);
    drop(remote);
    main.join().expect("main ends");
    answer
}

#[test]
fn an_open_whose_delegate_reads_back_as_anything_but_no_window_fails_as_window() {
    let other = || {
        let other = NSObject::new();
        let other: &AnyObject = other.as_ref();
        is_no_window(Some(other))
    };
    let own = || is_no_window(Some(no_window().as_ref()));
    assert_eq!(
        (opened(reading(other), 0), opened(reading(own), 0)),
        (
            Err(OpenFailure {
                kind: HostFailure::Window,
                gone: true
            }),
            Ok(())
        )
    );
}

#[test]
fn an_open_main_answers_late_is_destroyed_and_proved_gone() {
    let asked = Instant::now();
    // Main holds the open until the timed-out open's retire has posted its destroy.
    let answer = opened(reading(|| true), 2);
    assert_eq!(
        answer,
        Err(OpenFailure {
            kind: HostFailure::Window,
            gone: true
        }),
        "the destroy after the timeout proves nothing is left"
    );
    assert!(asked.elapsed() < BOUND, "every wait ended");
}

#[test]
fn the_configure_runs_inside_the_transaction_and_the_fix_follows_it() {
    let steps = Rc::new(RefCell::new(Vec::new()));
    let step = |name: &'static str| {
        let steps = Rc::clone(&steps);
        move || steps.borrow_mut().push(name)
    };
    wrapped(
        step("begin"),
        step("configure"),
        step("fix"),
        step("commit"),
    );
    assert_eq!(*steps.borrow(), ["begin", "configure", "fix", "commit"]);
}

#[test]
fn each_note_from_main_wakes_the_stage_before_its_due() {
    let (lanes, lane) = mpsc::channel();
    let (woken, woke) = mpsc::channel();
    let stage = thread::spawn(move || {
        lanes
            .send(STAGE.with_borrow(|remote| Arc::clone(remote.lane())))
            .ok();
        let signal = Signal::new().expect("a signal");
        let mut timer = Timer::new().expect("a timer");
        for _ in 0..2 {
            let now = Instant::now();
            timer.arm(Some(now + BOUND), now);
            let answer = wait(&signal, &mut timer, None);
            woken.send((answer, now.elapsed())).ok();
        }
    });
    let lane = lane.recv_timeout(BOUND).expect("the stage's lane");
    thread::sleep(Duration::from_millis(100));
    lane.note(1, true, |wake| {
        wake.signal();
    });
    let asleep = woke.recv_timeout(BOUND).expect("the first wait ends");
    lane.note(1, false, |wake| {
        wake.signal();
    });
    let before = woke.recv_timeout(BOUND).expect("the second wait ends");
    stage.join().expect("the stage ends");
    for (answer, elapsed) in [asleep, before] {
        assert_eq!(answer, Some(Woke::Signal));
        assert!(
            elapsed < BOUND,
            "woken by the note, not the due: {elapsed:?}"
        );
    }
}
