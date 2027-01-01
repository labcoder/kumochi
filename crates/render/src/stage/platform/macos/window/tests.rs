//! The stage side's host against a fake main thread that runs the registry, with no panel or
//! window made: the open's answers, the wait's wake on a note, and the display read on a screen
//! change. The configure runs on a headless layer, and skips with no Metal adapter.

use std::{
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

use kumochi_protocol::geometry::WindowRef;
use objc2::MainThreadMarker;
use objc2_app_kit::NSApplicationDidChangeScreenParametersNotification;
use objc2_core_graphics::CGDirectDisplayID;
use objc2_foundation::NSNotificationCenter;
use objc2_quartz_core::CAMetalLayer;

use super::{STAGE, Visual, Window, display, open, unread};
use crate::stage::platform::macos::hosts::{Hosts, Opener, Panel, Posted, Remote};
use crate::stage::platform::macos::{panel, watch::tests::gpu};
use crate::stage::platform::{Signal, Timer, Woke, wait};
use crate::stage::{HostFailure, OpenFailure, Opened, Released, Stack};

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
            assert!(hosts.run(marker(), posted).is_none());
        }
        while let Ok(posted) = posts.recv_timeout(BOUND) {
            assert!(hosts.run(marker(), posted).is_none());
        }
    })
}

/// An opener that makes a panel, as when its layer's delegate reads back.
fn making() -> Opener {
    Box::new(|_, _, _| {
        let panel: Box<dyn Panel> = Box::new(Fake);
        Some(panel)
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
fn an_open_answers_window_with_nothing_left_unless_main_made_the_panel() {
    assert_eq!(
        (opened(Box::new(|_, _, _| None), 0), opened(making(), 0)),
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
    // Main holds the open until the timed-out open has posted its destroy.
    let answer = opened(making(), 2);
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
fn an_open_main_never_answers_is_not_proved_gone() {
    let asked = Instant::now();
    // Main holds every post past the open and its destroy, so it runs neither in time.
    let answer = opened(making(), 3);
    assert_eq!(
        answer,
        Err(OpenFailure {
            kind: HostFailure::Window,
            gone: false
        }),
        "nothing proves the open made no panel"
    );
    assert!(asked.elapsed() < BOUND, "every wait ended");
}

#[test]
fn a_configured_layer_lets_its_acquire_time_out_and_stays_clear() {
    let Some(mut gpu) = gpu() else {
        return;
    };
    let layer = CAMetalLayer::new();
    let surface = gpu
        .surface(&Visual(layer.clone()), [64, 64])
        .expect("a headless layer takes a surface");
    assert_eq!(
        (layer.allowsNextDrawableTimeout(), layer.isOpaque()),
        (true, false),
        "the fix outlasts wgpu's configure, and the alpha composites"
    );
    assert_eq!(gpu.release_surface(surface).ok(), Some(Released::Dropped));
}

/// A refused cover fails every open under a lease, so no drawing could answer a screen hold.
#[test]
fn a_cover_changes_nothing_and_its_restore_puts_nothing_back() {
    let window = Window {
        visual: Visual(CAMetalLayer::new()),
        main: 1,
        opened: Opened {
            origin: [0, 0],
            scale: 1.0,
            size: [1, 1],
            excluded: None,
        },
        gone: true,
        retiring: None,
        screens: unread(0),
    };
    assert_eq!(window.exclude(), Ok(0));
    assert!(window.restore(0));
}

/// A window opened over display `main`, which read as `opened`, with its first read still due.
fn over((main, opened): (CGDirectDisplayID, Opened)) -> Window {
    Window {
        visual: Visual(CAMetalLayer::new()),
        main,
        opened,
        gone: true,
        retiring: None,
        screens: unread(STAGE.with_borrow(Remote::screens)),
    }
}

/// Another display of the same size and scale can become the main one, and marks would then land
/// on the old one. Mutation: compare only the size and scale.
#[test]
fn a_host_has_moved_when_an_identical_display_becomes_the_main_one() {
    // None where Core Graphics reads none, as on a headless runner.
    let Some((main, opened)) = display() else {
        return;
    };
    assert!(!over((main, opened)).moved());
    assert!(over((main.wrapping_add(1), opened)).moved());
}

#[test]
fn moved_reads_the_display_only_after_a_screen_change_main_noted() {
    let lane = STAGE.with_borrow(|remote| Arc::clone(remote.lane()));
    // No display reads as this, so each read reports a move.
    let unlike = Opened {
        origin: [0, 0],
        scale: 7.0,
        size: [1, 1],
        excluded: None,
    };
    let elsewhere = over((1, unlike));
    // The display as it reads now; none where Core Graphics reads none, as on a headless runner.
    let here = display().map(over);
    let first = (elsewhere.moved(), here.as_ref().map(Window::moved));
    let unchanged = elsewhere.moved();
    let _observer = panel::screens(lane);
    // SAFETY: a constant AppKit exports, posted with no object or user info.
    unsafe {
        NSNotificationCenter::defaultCenter()
            .postNotificationName_object(NSApplicationDidChangeScreenParametersNotification, None);
    }
    let noted = (elsewhere.moved(), here.as_ref().map(Window::moved));
    let still = here.is_some().then_some(false);
    assert_eq!(
        (first, unchanged, noted),
        ((true, still), false, (true, still)),
        "read once after the open, then only after main noted a change, and a moved display only"
    );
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
