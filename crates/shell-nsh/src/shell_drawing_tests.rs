//! The pump with the drawing owner in place of the refuser: its three routes, its one timer and
//! what each event owes the drawing, over a fake stage.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Wake, Waker};

use kumochi_protocol::geometry::WindowRef;
use kumochi_protocol::message::{DataToBrain, DataToShell, Incarnation, SceneId};
use kumochi_render::fixture::{self, Asked};
use kumochi_render::limits::SINK_EVENTS;
use kumochi_render::{EventSink, HostId, Outcome, Report as StageReport, RequestId, Tick};
use kumochi_shell_core::link::Session;
use kumochi_shell_core::presence::geometry::peek::Action;
use kumochi_shell_core::presenter::fixture::{
    RUN, Shaper, arrive, commit_frame, header, rect, step,
};
use kumochi_shell_core::presenter::owner::{self, Port};

use super::tests::{WIRED, active, controls, open, owed, place, place_with, recording, typed};
use super::*;
use crate::drawing::tests::{Jobs, queued, staged, system_dark, system_turns_light};
use crate::drawing::{Sink, route};
use crate::words::catalog;

const A: SceneId = SceneId(1);
const B: SceneId = SceneId(2);
const C: SceneId = SceneId(3);
const D: SceneId = SceneId(4);
const PANEL: SpeechEscapeOwner = SpeechEscapeOwner::Panel;
pub(super) const OUTSIDE: SpeechEscapeOwner = SpeechEscapeOwner::Outside;

/// Counts its wakes.
#[derive(Default)]
struct Wakes(AtomicUsize);

impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// The deadlines the pump set timers for and dropped them at, and the one the test fired.
#[derive(Default)]
struct Timers {
    set: RefCell<Vec<Instant>>,
    dropped: RefCell<Vec<Instant>>,
    fired: Cell<Option<Instant>>,
}

fn timer(timers: &Rc<Timers>, at: Instant) -> Timer {
    timers.set.borrow_mut().push(at);
    Timer {
        at,
        timers: Rc::clone(timers),
    }
}

/// One of the pump's timers: ready once the test fires its deadline, noted when dropped.
struct Timer {
    at: Instant,
    timers: Rc<Timers>,
}

impl Future for Timer {
    type Output = ();

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if self.timers.fired.get() == Some(self.at) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.timers.dropped.borrow_mut().push(self.at);
    }
}

/// The routes' far ends, the fake stage, what the pump asked, and its timers.
struct Rig {
    links: Sender<LinkEvent>,
    natives: Sender<NativeEvent>,
    sink: Rc<Sink>,
    stage: Rc<fixture::Stage>,
    /// An event the root's quit posts on the stage route, and whether the route took it.
    at_quit: Rc<RefCell<(Option<kumochi_render::Event>, Option<bool>)>>,
    cut_at_quit: Rc<Cell<Option<bool>>>,
    opened: kumochi_render::Event,
    controls: Receiver<ControlToBrain>,
    acts: Rc<RefCell<Vec<&'static str>>>,
    timers: Rc<Timers>,
}

/// A pump over a drawing shell whose host is shown, its open's receipt already on the stage
/// route, and whose preparations run inline and come back on the native route.
fn pump() -> (Rig, impl Future<Output = ()>) {
    let (mut rig, running) = unopened();
    let tick = rig.stage().tick(None);
    let opened = std::mem::replace(&mut rig.opened, tick);
    assert!(rig.sink.post(opened).is_ok());
    (rig, running)
}

/// The same with the open's receipt held in `opened`, not yet posted.
fn unopened() -> (Rig, impl Future<Output = ()>) {
    rigged(Host::Ahead, None)
}

/// A pump whose host opens only when the first visible sample asks, as in production.
fn closed() -> (Rig, impl Future<Output = ()>) {
    rigged(Host::Asked, None)
}

/// When the pump's host opens.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Host {
    /// Before the pump runs, its receipt held in `opened`.
    Ahead,
    /// When a visible sample asks for it.
    Asked,
    /// The painter's stage route is gone before the pump starts.
    Closed,
}

/// The pump, its host opened as `host` says.
fn rigged(host: Host, admitted_at: Option<Instant>) -> (Rig, impl Future<Output = ()>) {
    let (links, link_events) = async_channel::unbounded();
    let (natives, native_events) = async_channel::unbounded();
    let (sink, stage_events) = route();
    let sink = Rc::new(sink);
    let at_quit = Rc::new(RefCell::new((None, None)));
    let (quitting, late) = (Rc::clone(&sink), Rc::clone(&at_quit));
    let (painter, stage) = fixture::painter();
    let painter = if host == Host::Closed {
        let mut closed = fixture::closed();
        closed.want_tick();
        assert!(closed.closed(), "the stage refused the tick");
        closed
    } else {
        painter
    };
    let stage = Rc::new(stage);
    let stage_at_quit = Rc::downgrade(&stage);
    let cut_at_quit = Rc::new(Cell::new(None));
    let observed_cut = Rc::clone(&cut_at_quit);
    let prepared = natives.clone();
    let spawn: crate::drawing::Spawn = Box::new(move |work| {
        if admitted_at.is_some() {
            return;
        }
        let done = work(&mut Shaper);
        prepared
            .try_send(NativeEvent::Prepared(Box::new(done)))
            .expect("the native route is open");
    });
    let mut drawings = Drawings::new(staged(), painter, spawn, system_dark);
    let opened = if host == Host::Ahead {
        drawings.open();
        let [(host, request)] = opens(&stage)[..] else {
            panic!("one open is sent");
        };
        stage.opened(host, request)
    } else {
        stage.tick(None)
    };
    let mut link = LinkHandle::detached();
    let controls = link.record_controls();
    let mut shell = Shell::drawing(link.clone(), drawings);
    if let Some(at) = admitted_at {
        seed_admission(&mut shell, at);
    }
    let acts = Rc::new(RefCell::new(Vec::new()));
    let timers = Rc::new(Timers::default());
    let (done, set) = (Rc::clone(&acts), Rc::clone(&timers));
    let timer = move |at| timer(&set, at);
    let running = run(
        shell,
        link_events,
        native_events,
        Some(Stage {
            events: stage_events,
            timer,
        }),
        Report::wired(&[]),
        move |act| {
            if matches!(act, Act::Quit) {
                if let Some(stage) = stage_at_quit.upgrade() {
                    observed_cut.set(Some(
                        stage
                            .controls()
                            .iter()
                            .any(|ask| matches!(ask, Asked::Barrier { .. })),
                    ));
                }
                let mut late = late.borrow_mut();
                if let Some(event) = late.0.take() {
                    late.1 = Some(quitting.post(event).is_ok());
                }
            }
            done.borrow_mut().push(match act {
                Act::Quit => "quit",
                Act::End(..) => "end",
                _ => "other",
            });
        },
        |_| {},
    );
    let rig = Rig {
        links,
        natives,
        sink,
        stage,
        at_quit,
        cut_at_quit,
        opened,
        controls,
        acts,
        timers,
    };
    (rig, running)
}

fn seed_admission(shell: &mut Shell, at: Instant) {
    let (_, open) = connected(1);
    for event in open {
        let _opened = shell.apply(event);
    }
    shell.drive(|driver| {
        for frame in [begin(A), commit_frame(A, 0, rect("a"))] {
            let effects = arrive(driver.presenter(), frame, at);
            owner::scene_effects_at(driver, effects, at);
        }
        assert!(
            driver.armed().is_some(),
            "the unfinished admission arms a watchdog"
        );
    });
}

/// The opens the stage was asked for, other requests dropped.
pub(super) fn opens(stage: &fixture::Stage) -> Vec<(HostId, RequestId)> {
    let asked = stage.controls().into_iter();
    let opens = asked.filter_map(|asked| match asked {
        Asked::Open { host, request, .. } => Some((host, request)),
        _ => None,
    });
    opens.collect()
}

fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

/// Polls until the pump waits with nothing ready, at most a few times.
fn drain<F: Future<Output = ()>>(mut future: Pin<&mut F>) {
    for _ in 0..16 {
        if poll(future.as_mut()).is_ready() {
            return;
        }
    }
}

fn connected(generation: u64) -> (Session, [LinkEvent; 2]) {
    let session = Session::detached(generation, Incarnation(generation));
    let events = [
        LinkEvent::Connected(session.clone()),
        LinkEvent::ScenesV1 {
            generation,
            scenes: Bounded::default(),
        },
    ];
    (session, events)
}

fn scene(generation: u64, frame: DataToShell, bytes: u32) -> LinkEvent {
    LinkEvent::SceneData {
        generation,
        frame: kumochi_scene::deferred::Deferred::new(frame, 0),
        bytes,
    }
}

fn begin(scene: SceneId) -> DataToShell {
    DataToShell::SceneBegin {
        scene,
        header: header(),
    }
}

impl Rig {
    fn send(&self, events: impl IntoIterator<Item = LinkEvent>) {
        for event in events {
            self.links.try_send(event).expect("unbounded");
        }
    }

    fn heard(&self) -> Vec<ControlToBrain> {
        std::iter::from_fn(|| self.controls.try_recv().ok()).collect()
    }

    fn stage(&self) -> &fixture::Stage {
        &self.stage
    }

    fn set(&self) -> Vec<Instant> {
        self.timers.set.borrow().clone()
    }

    fn dropped(&self) -> Vec<Instant> {
        self.timers.dropped.borrow().clone()
    }

    /// Fires an already-due timer without waiting on the wall clock.
    fn fire(&self, at: Instant) {
        assert!(
            at <= Instant::now(),
            "the test must seed an already-due timer"
        );
        self.timers.fired.set(Some(at));
    }
}

#[test]
fn legacy_steps_never_draw_and_only_their_own_connection_earns_credit() {
    use kumochi_protocol::message::{MAX_STEP_LABEL, MAX_STEPS, Step};

    let jobs = Jobs::default();
    let (mut drawn, _, _stage) = escapable(&jobs);
    for shell in [&mut drawn, &mut Shell::new(LinkHandle::detached())] {
        shell.apply(LinkEvent::State(LinkState::Reconnecting));
        let pair = Session::detached(2, Incarnation(2));
        shell.apply(LinkEvent::Connected(pair.clone()));
        shell.apply(LinkEvent::Scenes(Vec::new()));
        let step = Step {
            label: "x".repeat(MAX_STEP_LABEL),
        };
        for generation in [1, 2] {
            for message in [
                DataToShell::SceneSnapshot {
                    scene: A,
                    revision: 1,
                    chunk: vec![step.clone(); MAX_STEPS],
                    last: true,
                },
                DataToShell::StepCommit {
                    run: RUN,
                    scene: B,
                    index: 0,
                    step: step.clone(),
                },
            ] {
                shell.apply(LinkEvent::Data {
                    generation,
                    message,
                    bytes: 10,
                });
            }
        }
        assert_eq!(pair.granted(), 20);
        assert!(pair.open());
        if let Scenes::Drawn(drawings) = &shell.scenes {
            assert!(drawings.presenter().membership_ready());
            assert!(!drawings.presenter().holds_scenes());
        }
    }
}

#[test]
fn every_frame_earns_its_bytes_once_on_its_own_connection_only() {
    let (rig, running) = pump();
    let (session, open) = connected(1);
    rig.send(open);
    rig.send([
        scene(1, begin(A), 10),
        LinkEvent::RunState {
            generation: 1,
            run: RUN,
            thread: kumochi_protocol::message::ThreadId(1),
            phase: kumochi_protocol::message::Phase::Answering,
            error: None,
            origin: None,
        },
        LinkEvent::Data {
            generation: 1,
            message: DataToShell::RunEnd { run: RUN },
            bytes: 7,
        },
        LinkEvent::Data {
            generation: 2,
            message: DataToShell::RunEnd { run: RUN },
            bytes: 5,
        },
        scene(0, begin(SceneId(2)), 3),
    ]);
    drop(rig.links);
    let mut running = pin!(running);
    drain(running.as_mut());
    assert_eq!(session.granted(), 17);
}

#[test]
fn a_drawing_through_the_pump_is_shown_once_and_cut_when_the_link_leaves() {
    let (rig, running) = closed();
    let mut running = pin!(running);
    let (_session, open) = connected(1);
    rig.send(open);
    rig.send([
        drawing_started(),
        scene(1, begin(A), 10),
        scene(1, commit_frame(A, 0, rect("a")), 20),
    ]);
    drain(running.as_mut());
    let [(host, request)] = opens(rig.stage())[..] else {
        panic!("the visible sample opens the host once");
    };
    assert!(rig.sink.post(rig.stage().opened(host, request)).is_ok());
    drain(running.as_mut());
    let mut answered = 0;
    while answered < 16
        && let Some(event) = rig.stage().answer(Outcome::Presented, None)
    {
        answered += 1;
        assert!(rig.sink.post(event).is_ok());
        drain(running.as_mut());
    }
    let shown = rig
        .heard()
        .into_iter()
        .filter(|control| matches!(control, ControlToBrain::StepShown { .. }))
        .count();
    let _asked = rig.stage().controls();
    rig.send([LinkEvent::State(LinkState::Reconnecting)]);
    drain(running.as_mut());
    let cut = rig.stage().controls();
    let behind = rig.stage().answer(Outcome::Presented, None).is_none();
    let (set, dropped) = (rig.set(), rig.dropped());
    assert!(answered > 0, "the step was painted");
    assert_eq!(shown, 1);
    assert!(
        matches!(cut[..], [Asked::Retire { .. }, Asked::Barrier { .. }]),
        "the empty host retires, then the cut: {cut:?}"
    );
    assert!(behind, "nothing is painted behind the cut");
    assert!(!set.is_empty(), "the step's watchdog set a timer");
    assert!(
        set.windows(2).all(|pair| pair[0] != pair[1]),
        "a timer is set again only for a new deadline: {set:?}"
    );
    assert_eq!(
        dropped,
        set[..set.len() - 1],
        "each timer replaced is dropped"
    );
}

#[test]
fn the_root_s_drawing_owner_draws_through_serve_in_place_of_the_refuser() {
    let (links, link_events) = async_channel::unbounded();
    let (natives, native_events) = async_channel::unbounded();
    let (_sink, events) = route();
    let (painter, stage) = fixture::painter();
    let spawn: crate::drawing::Spawn = Box::new(move |work| {
        let done = work(&mut Shaper);
        natives
            .try_send(NativeEvent::Prepared(Box::new(done)))
            .expect("the native route is open");
    });
    let drawing = Stage {
        events,
        timer: |_| std::future::pending::<()>(),
    };
    let mut link = LinkHandle::detached();
    let controls = link.record_controls();
    let running = serve(
        Some(link),
        chat::Chat::default(),
        CutView::default(),
        pull::KumoPull::default(),
        link_events,
        native_events,
        Some(Drawing {
            drawings: Drawings::new(staged(), painter, spawn, system_dark),
            stage: drawing,
            fixture: None,
        }),
        Report::wired(&[]),
        |_| {},
        |_| {},
    );
    let mut running = pin!(running);
    let (_session, open) = connected(1);
    let frames = [
        drawing_started(),
        scene(1, begin(A), 10),
        scene(1, commit_frame(A, 0, rect("a")), 20),
    ];
    for event in open.into_iter().chain(frames) {
        links.try_send(event).expect("unbounded");
    }
    drain(running.as_mut());
    assert_eq!(opens(&stage).len(), 1, "the visible sample opens the host");
    let failed = std::iter::from_fn(|| controls.try_recv().ok())
        .filter(|control| matches!(control, ControlToBrain::SceneFailed { .. }))
        .count();
    assert_eq!(failed, 0, "the refuser would fail the scene");
}

/// The same root on a platform that draws, its preparation threads refused: it links nothing, so
/// no scene, retained or drawn on, reaches the refuser, whose `SceneFailed` would end a retained
/// scene and its stored copy; nothing is credited or shown, and the pump asks the quit.
#[test]
fn a_root_whose_preparations_did_not_start_links_nothing_and_quits() {
    let refused = Some(Err::<NoDrawing, _>(std::io::Error::other("no thread")));
    let (drawing, link, link_events) = linked(refused, |_| {
        panic!("a shell that must draw links only once its presenter started")
    });
    assert!(drawing.is_none());
    assert!(link.is_none());
    assert!(link_events.is_closed(), "no scene traffic can arrive");
    let (_natives, native_events) = async_channel::unbounded();
    let acts = RefCell::new(Vec::new());
    let running = serve(
        link,
        chat::Chat::default(),
        CutView::default(),
        pull::KumoPull::default(),
        link_events,
        native_events,
        drawing,
        Report::wired(&[Role::Drawing]),
        |act| acts.borrow_mut().push(format!("{act:?}")),
        |_| {},
    );
    assert_eq!(poll(pin!(running)), Poll::Ready(()));
    assert_eq!(acts.into_inner(), ["Quit"]);
}

/// A normal launch on a stage that doesn't host: it starts no presenter, and the refuser credits
/// a retained drawing's snapshot and leaves it alone. A presenter would open the dormant host
/// for it, refuse it, and so end its stored copy.
#[test]
fn a_normal_launch_on_a_non_hosting_stage_credits_a_retained_drawing_and_never_fails_it() {
    use kumochi_shell_core::presenter::fixture::snapshot;

    let mac = Report::wired(&[Role::Surfaces, Role::Escape, Role::Drawing]);
    let (_natives, native_events) = async_channel::unbounded();
    assert!(!crate::drawing::draws(
        mac,
        false,
        kumochi_protocol::constants::StartMode::Normal
    ));
    let (links, link_events) = async_channel::unbounded();
    let mut link = LinkHandle::detached();
    let controls = link.record_controls();
    let running = serve(
        Some(link),
        chat::Chat::default(),
        CutView::default(),
        pull::KumoPull::default(),
        link_events,
        native_events,
        None::<NoDrawing>,
        mac,
        |_| {},
        |_| {},
    );
    let mut running = pin!(running);
    let (session, open) = connected(1);
    for event in open
        .into_iter()
        .chain([scene(1, snapshot(A, rect("a")), 40)])
    {
        links.try_send(event).expect("unbounded");
    }
    drain(running.as_mut());
    assert_eq!(session.granted(), 40);
    let failed = std::iter::from_fn(|| controls.try_recv().ok())
        .filter(|control| matches!(control, ControlToBrain::SceneFailed { .. }))
        .count();
    assert_eq!(failed, 0);
}

#[test]
fn a_root_links_once_its_presenter_started_and_without_drawing_where_the_platform_has_none() {
    let mut told = Vec::new();
    let mut start = |draws| {
        told.push(draws);
        (None, async_channel::unbounded().1)
    };
    assert!(linked(Some(Ok(())), &mut start).0.is_some());
    assert!(linked(None::<std::io::Result<()>>, &mut start).0.is_none());
    assert_eq!(told, [true, false]);
}

#[test]
fn each_route_takes_one_turn_a_poll_with_the_stage_attached() {
    let (rig, running) = pump();
    let stale = || LinkEvent::Data {
        generation: 9,
        message: DataToShell::RunEnd { run: RUN },
        bytes: 1,
    };
    rig.send((0..1000).map(|_| stale()));
    for _ in 0..1000 {
        rig.natives.try_send(NativeEvent::Due).expect("unbounded");
    }
    let flood = SINK_EVENTS - 1;
    for _ in 0..flood {
        assert!(rig.sink.post(rig.stage().tick(None)).is_ok());
    }
    let mut running = pin!(running);
    let mut taken = Vec::new();
    for _ in 0..2 {
        assert_eq!(poll(running.as_mut()), Poll::Pending);
        taken.push((rig.links.len(), rig.natives.len(), rig.sink_len()));
    }
    assert_eq!(
        taken,
        [(744, 999, flood), (488, 998, flood - 1)],
        "each poll: one batch of 256 link events, one native event, one stage event"
    );
}

#[test]
fn a_link_event_cuts_the_drawing_before_the_next_event_in_its_batch() {
    let (rig, running) = pump();
    let mut running = pin!(running);
    let (_session, open) = connected(1);
    rig.send(open);
    drain(running.as_mut());
    let _prior = rig.stage().controls();
    rig.send([
        LinkEvent::State(LinkState::Reconnecting),
        LinkEvent::State(LinkState::OutputUnavailable),
    ]);
    drain(running.as_mut());
    assert_eq!(
        rig.cut_at_quit.get(),
        Some(true),
        "the root saw the cut before quit"
    );
}

#[test]
fn a_deadline_owed_when_the_pump_starts_is_armed_and_dropped_once_met() {
    let (mut rig, running) = unopened();
    let mut running = pin!(running);
    assert_eq!(poll(running.as_mut()), Poll::Pending);
    let owed = rig.set();
    let tick = rig.stage().tick(None);
    let opened = std::mem::replace(&mut rig.opened, tick);
    assert!(rig.sink.post(opened).is_ok());
    drain(running.as_mut());
    for _ in 0..16 {
        let Some(frame) = rig.stage().answer(Outcome::Presented, None) else {
            break;
        };
        assert!(rig.sink.post(frame).is_ok());
        drain(running.as_mut());
    }
    let (set, dropped) = (rig.set(), rig.dropped());
    assert_eq!(owed.len(), 1, "armed before the pump first waits: {owed:?}");
    assert_eq!(set.first(), owed.first());
    assert_eq!(dropped, set, "every timer is gone once nothing is due");
}

#[test]
fn the_watchdog_comes_through_the_pump_timer_after_the_painter_closed() {
    let at = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .expect("a past admission time");
    let (rig, running) = rigged(Host::Closed, Some(at));
    let mut running = pin!(running);
    drain(running.as_mut());
    assert_eq!(rig.heard(), [], "no failure before the pump timer fires");
    let watchdog = *rig.set().last().expect("the step's watchdog");
    rig.fire(watchdog);
    drain(running.as_mut());
    assert_eq!(rig.heard(), [ControlToBrain::SceneFailed { scene: A }]);
    assert!(rig.dropped().contains(&watchdog), "the fired timer is gone");
}

#[test]
fn the_pump_end_settles_the_queued_stage_events_and_refuses_later_ones() {
    let (rig, running) = pump();
    let mut running = pin!(running);
    assert!(rig.sink.post(rig.stage().tick(None)).is_ok());
    rig.at_quit.borrow_mut().0 = Some(rig.stage().tick(None));
    rig.links.close();
    assert_eq!(poll(running.as_mut()), Poll::Ready(()));
    assert_eq!(
        (rig.sink_len(), rig.at_quit.borrow().1),
        (0, Some(false)),
        "a post after the drain, while the pump still runs, comes back to the stage"
    );
}

#[test]
fn the_pump_with_the_stage_attached_never_wakes_itself_at_rest() {
    let (rig, running) = pump();
    let wakes = Arc::new(Wakes::default());
    let noted = Waker::from(Arc::clone(&wakes));
    let mut cx = Context::from_waker(&noted);
    let mut running = pin!(running);
    let mut quiet = || quiet(running.as_mut(), &mut cx, &wakes);
    assert!(quiet(), "the open's receipt and the frame it owed");
    let frame = rig
        .stage()
        .answer(Outcome::Presented, None)
        .expect("the owed frame");
    assert!(rig.sink.post(frame).is_ok());
    let settled = (0..4).any(|_| quiet());
    assert!(settled && quiet(), "no wake of its own at rest");
    assert_eq!((rig.acts.borrow().len(), rig.sink_len()), (0, 0));
}

#[cfg(windows)]
#[test]
fn an_authored_rest_owns_one_fine_timer_until_the_wait_ends() {
    use crate::platform::fine_held;

    #[derive(Debug, Clone, Copy)]
    enum End {
        Link,
        Removed,
        Escape,
        Replaced,
        Hidden,
    }

    for end in [
        End::Link,
        End::Removed,
        End::Escape,
        End::Replaced,
        End::Hidden,
    ] {
        let (rig, running) = closed();
        let mut running = pin!(running);
        let (host, armed) = authored_rest(&rig, running.as_mut());
        assert_eq!(fine_held(), 1, "exactly one fine timer before {end:?}");
        let (set, dropped) = (rig.set(), rig.dropped());
        drain(running.as_mut());
        assert_eq!(fine_held(), 1, "an unchanged rest still holds one guard");
        assert_eq!(rig.set(), set, "the same wait wasn't rearmed");
        assert_eq!(rig.dropped(), dropped, "the same wait wasn't dropped");

        match end {
            End::Link => {
                rig.links.close();
                assert_eq!(poll(running.as_mut()), Poll::Ready(()));
            }
            End::Removed => {
                rig.send([scene(1, DataToShell::ScenesRemoved { scenes: vec![A] }, 10)]);
            }
            End::Escape => {
                rig.natives
                    .try_send(NativeEvent::KeysLost(KeysLoss::Failed))
                    .expect("the key listener can fall back to the on-screen Esc control");
                rig.natives
                    .try_send(NativeEvent::Picked(Pick::Escape(Escape::Stop, 1)))
                    .expect("the native route");
            }
            End::Replaced => {
                rig.send([scene(
                    1,
                    DataToShell::ScenesReplaced {
                        scenes: vec![A],
                        successor: B,
                    },
                    10,
                )]);
            }
            End::Hidden => {
                let ended = rig.stage().report(StageReport::Ended {
                    host,
                    why: kumochi_render::HostEnd::Display,
                });
                assert!(rig.sink.post(ended).is_ok());
            }
        }
        if !matches!(end, End::Link) {
            drain(running.as_mut());
        }
        assert!(
            rig.dropped()[dropped.len()..].contains(&armed),
            "the old wait ended: {end:?}"
        );
        assert_eq!(fine_held(), 0, "no fine timer after {end:?}");
        if matches!(end, End::Escape) {
            assert!(rig.heard().iter().any(|control| {
                matches!(control, ControlToBrain::StopScenes { run, cuts }
                    if *run == RUN && cuts.len() == 1 && cuts[0].scene == A
                        && cuts[0].cut.activated == 1)
            }));
        }
    }
}

#[cfg(windows)]
#[test]
fn firing_an_already_due_authored_rest_releases_its_fine_timer() {
    use crate::platform::fine_held;

    let (mut shell, _heard, _stage) = presented(&Jobs::default());
    let at = Instant::now();
    shell.drive(|driver| driver.arm_watchdog(Some((at, owner::WakeKind::AuthoredRest))));
    let (_links, links) = async_channel::unbounded();
    let (_natives, natives) = async_channel::unbounded();
    let (_sink, events) = route();
    let timers = Rc::new(Timers::default());
    let mut running = pin!(run(
        shell,
        links,
        natives,
        Some(Stage {
            events,
            timer: |at| timer(&timers, at),
        }),
        WIRED,
        |_| {},
        |_| {},
    ));
    assert!(poll(running.as_mut()).is_pending());
    assert_eq!(timers.set.borrow().as_slice(), &[at]);
    assert_eq!(fine_held(), 1);
    timers.fired.set(Some(at));
    assert!(poll(running.as_mut()).is_pending());
    assert_eq!(timers.dropped.borrow().as_slice(), &[at]);
    assert_eq!(fine_held(), 0);
}

#[cfg(windows)]
fn authored_rest<F: Future<Output = ()>>(rig: &Rig, mut running: Pin<&mut F>) -> (HostId, Instant) {
    use crate::platform::fine_held;

    let (_, open) = connected(1);
    rig.send(open);
    drain(running.as_mut());
    assert_eq!(fine_held(), 0, "no fine timer before a rest");

    let delayed = step(
        r#"{"step":{"id":"first","put":[{"shape":{"id":"now","kind":"rect","box":[0,0,10,10],"enter":"none"}},{"shape":{"id":"later","kind":"rect","box":[20,0,10,10],"enter":"none","delay":1500}}]}}"#,
    );
    let started = Instant::now();
    rig.send([
        drawing_started(),
        scene(1, begin(A), 10),
        scene(1, commit_frame(A, 0, delayed), 20),
    ]);
    drain(running.as_mut());
    let &[(host, request)] = opens(rig.stage()).as_slice() else {
        panic!("one drawing host");
    };
    assert_eq!(fine_held(), 0, "the unopened host has no fine timer");
    assert!(rig.sink.post(rig.stage().opened(host, request)).is_ok());
    drain(running.as_mut());
    for _ in 0..16 {
        let Some(frame) = rig.stage().answer(Outcome::Presented, None) else {
            break;
        };
        assert!(rig.sink.post(frame).is_ok());
        drain(running.as_mut());
    }
    assert!(rig.heard().contains(&ControlToBrain::StepShown {
        run: RUN,
        scene: A,
        index: 0,
    }));
    let rest = Duration::from_millis(1500);
    let (set, dropped) = (rig.set(), rig.dropped());
    let &[armed] = &set[dropped.len()..] else {
        panic!("one nondropped timer for the authored rest");
    };
    assert!((started + rest..=Instant::now() + rest).contains(&armed));
    (host, armed)
}

/// Polls once: true when the pump waited without waking itself.
fn quiet<F: Future>(running: Pin<&mut F>, cx: &mut Context<'_>, wakes: &Wakes) -> bool {
    let before = wakes.0.load(Ordering::Relaxed);
    running.poll(cx).is_pending() && wakes.0.load(Ordering::Relaxed) == before
}

impl Rig {
    fn sink_len(&self) -> usize {
        self.sink.len()
    }
}

/// The stage the drawing owner last gave its drawings.
fn drawn_stage(shell: &Shell) -> Option<kumochi_scene::geom::Rect> {
    let Scenes::Drawn(drawings) = &shell.scenes else {
        panic!("the drawing owner");
    };
    drawings.stage()
}

#[test]
fn a_settled_dock_reaches_the_drawings_and_an_unconfirmed_one_keeps_their_stage() {
    let (painter, _stage) = fixture::painter();
    let drawings = Drawings::new(staged(), painter, Box::new(|_| {}), system_dark);
    let mut shell = Shell::drawing(LinkHandle::detached(), drawings);
    let position = kumochi_shell_core::presence::geometry::Position::BottomCenter;
    let g = DockGeometry::new(position, [0, 0, 2560, 1400], 1.0, None).expect("a dock fits");
    let now = Instant::now();
    shell.native(NativeEvent::DockPlaced(Some(g)), now);
    let settled = drawn_stage(&shell);
    shell.native(NativeEvent::DockPlaced(None), now);
    // Above the bottom-centre dock, clear of Kumo's square at 1,214, inside the 32-pixel margin.
    let above = kumochi_scene::geom::Rect {
        origin: kumochi_scene::geom::Vec2::new(32.0, 32.0),
        size: kumochi_scene::geom::Vec2::new(2496.0, 1150.0),
    };
    assert_eq!((settled, drawn_stage(&shell)), (Some(above), Some(above)));
}

#[test]
fn artwork_keeps_painting_on_the_same_host_after_the_dock_loses_placement() {
    artwork_after_dock_placement(None);
    artwork_after_dock_placement(Some(NativeEvent::DockPlaced(None)));
}

fn artwork_after_dock_placement(placement_notice: Option<NativeEvent>) {
    let (rig, running) = closed();
    let mut running = pin!(running);
    let tell = |event| rig.natives.try_send(event).expect("unbounded");
    let begin_scene = |id| {
        let mut header = header();
        header.begin.others = kumochi_scene::record::Others::Keep;
        rig.send([scene(1, DataToShell::SceneBegin { scene: id, header }, 10)]);
    };
    let commit = |id, step| rig.send([scene(1, commit_frame(id, 0, step), 20)]);
    let shown = |scene| ControlToBrain::StepShown {
        run: RUN,
        scene,
        index: 0,
    };
    let dock = WindowRef(7);
    let geometry = DockGeometry::new(Position::BottomCenter, [0, 0, 2560, 1400], 1.0, None)
        .expect("a dock fits");
    tell(NativeEvent::DockPlaced(Some(geometry)));
    tell(NativeEvent::Anchored(Anchor(dock)));
    drain(running.as_mut());
    rig.send(connected(1).1);
    rig.send([drawing_started()]);
    begin_scene(A);
    commit(
        A,
        step(
            r#"{"step":{"id":"a","put":[
                {"shape":{"id":"a","kind":"rect","box":[0,0,10,10],"enter":"none"}}
            ]}}"#,
        ),
    );
    drain(running.as_mut());
    let [
        Asked::Open {
            host,
            request,
            behind,
            ..
        },
    ] = rig.stage().controls()[..]
    else {
        panic!("the first picture opens one host");
    };
    assert_eq!(behind, Some(dock));
    assert!(rig.sink.post(rig.stage().opened(host, request)).is_ok());
    drain(running.as_mut());
    drop(rig.heard());
    let paint = |tick, pictures| answered_paint(rig.stage(), tick, (host, pictures));
    assert!(rig.sink.post(paint(None, 1)).is_ok());
    drain(running.as_mut());
    assert_eq!(rig.heard(), [shown(A)]);

    if let Some(notice) = placement_notice {
        tell(notice);
    }
    drain(running.as_mut());
    assert_eq!(rig.stage().controls(), []);

    let b = SceneId(2);
    begin_scene(b);
    drain(running.as_mut());
    assert!(rig.sink.post(paint(None, 1)).is_ok());
    drain(running.as_mut());
    assert_eq!(rig.heard(), []);

    commit(b, rect("b"));
    drain(running.as_mut());
    assert_eq!(rig.stage().controls(), [Asked::Tick]);
    assert_eq!(
        rig.heard(),
        [ControlToBrain::StepReady {
            run: RUN,
            scene: b,
            index: 0,
        }]
    );
    let wakes = Arc::new(Wakes::default());
    let noted = Waker::from(Arc::clone(&wakes));
    let mut cx = Context::from_waker(&noted);
    assert!(quiet(running.as_mut(), &mut cx, &wakes));
    let tick = Tick {
        at: Instant::now(),
        interval: None,
    };
    assert!(rig.sink.post(paint(Some(tick), 2)).is_ok());
    assert_eq!(
        wakes.0.load(Ordering::Relaxed),
        1,
        "the stage alone wakes the pump"
    );
    drain(running.as_mut());
    assert_eq!(rig.heard(), [shown(b)]);
}

pub(super) fn answered_paint(
    stage: &fixture::Stage,
    tick: Option<Tick>,
    expected: (HostId, usize),
) -> StageEvent {
    let frame = stage
        .answer(Outcome::Presented, tick)
        .expect("the next paint");
    let StageReport::Frame { host, outcomes, .. } = frame.as_report() else {
        panic!("a paint receipt");
    };
    assert_eq!((*host, outcomes.iter().flatten().count()), expected);
    frame
}

/// A placed drawing shell connected on generation 1 over a link that records controls, its
/// preparations queued in `jobs` and its stage kept for the test's life.
fn escapable(jobs: &Jobs) -> (Shell, Receiver<ControlToBrain>, fixture::Stage) {
    escapable_with(jobs, WIRED)
}

/// [`escapable`], its roles `report`'s.
fn escapable_with(
    jobs: &Jobs,
    report: Report,
) -> (Shell, Receiver<ControlToBrain>, fixture::Stage) {
    let (link, heard) = recording();
    let (painter, stage) = fixture::painter();
    let drawings = Drawings::new(staged(), painter, queued(jobs), system_dark);
    let (mut shell, _) = place_with(Shell::drawing(link, drawings), report, Instant::now());
    let (_session, open) = connected(1);
    for event in open {
        let _ = shell.apply(event);
    }
    drop(controls(&heard));
    (shell, heard, stage)
}

fn typed_state(run: kumochi_protocol::message::RunId, turn: u32, phase: Phase) -> LinkEvent {
    LinkEvent::RunState {
        generation: 1,
        run,
        thread: kumochi_protocol::message::ThreadId(1),
        phase,
        error: None,
        origin: Some(RunOrigin::Typed { turn }),
    }
}

fn drawing_started() -> LinkEvent {
    typed_state(RUN, 9, Phase::Thinking)
}

fn drawing_alone(shell: &mut Shell) {
    drawing_alone_with(shell, rect("a"));
}

pub(super) fn dismissible_drawing(shell: &mut Shell) {
    drawing_alone_with(shell, step(FILLED));
}

fn drawing_alone_with(shell: &mut Shell, first: kumochi_scene::Step) {
    shell.apply(drawing_started());
    shell.apply(scene(1, begin(A), 10));
    shell.apply(scene(1, commit_frame(A, 0, first), 20));
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RUN,
        thread: kumochi_protocol::message::ThreadId(1),
        phase: Phase::Done,
        error: None,
        origin: None,
    });
    shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::RunEnd { run: RUN },
        bytes: 5,
    });
    assert!(!shell.chat.runs().working());
}

fn answering() -> LinkEvent {
    LinkEvent::RunState {
        generation: 1,
        run: RUN,
        thread: kumochi_protocol::message::ThreadId(1),
        phase: kumochi_protocol::message::Phase::Answering,
        error: None,
        origin: None,
    }
}

/// The `StopScenes` of Esc's stop for `scene`, its run's only one, activated through revision
/// `activated`, with nothing revealed.
fn stopped(scene: SceneId, activated: u32) -> ControlToBrain {
    use kumochi_protocol::message::{SceneCut, SceneCuts};
    use kumochi_scene::StopCut;

    let cut = SceneCut {
        scene,
        cut: StopCut {
            activated,
            revealed: Bounded::default(),
        },
    };
    ControlToBrain::StopScenes {
        run: RUN,
        cuts: SceneCuts::new(vec![cut]).expect("one cut is valid"),
    }
}

/// Runs every job asked off the UI thread, and those their completions ask, inline: how many.
pub(super) fn prepare(shell: &mut Shell, jobs: &Jobs) -> usize {
    let mut ran = 0;
    loop {
        let asked: Vec<_> = jobs.borrow_mut().drain(..).collect();
        if asked.is_empty() {
            return ran;
        }
        ran += asked.len();
        for work in asked {
            let done = work(&mut Shaper);
            let _ = shell.native(NativeEvent::Prepared(Box::new(done)), Instant::now());
        }
    }
}

#[test]
fn a_typed_esc_drops_its_run_s_late_commit_on_a_drawing_shell() {
    let jobs = Jobs::default();
    let (mut shell, heard, stage) = escapable(&jobs);
    let _ = shell.apply(answering());
    let _ = shell.apply(scene(1, begin(A), 10));
    open(&mut shell);
    active(&mut shell, 1);
    drop(controls(&heard));
    assert_eq!(
        typed(&mut shell, [TypingEvent::Escape(1)]),
        Vec::<String>::new(),
        "the press stops the run and keeps the panel"
    );
    assert_eq!(controls(&heard), [stopped(A, 0)]);
    let _ = shell.apply(scene(1, commit_frame(A, 0, rect("a")), 20));
    assert_eq!(
        prepare(&mut shell, &jobs),
        1,
        "the late commit is admitted and dropped: no preparation follows its admission"
    );
    shell.drawn();
    assert_eq!(opens(&stage), [], "nothing of the late commit opens a host");
}

fn speaking_run(shell: &mut Shell) {
    let _ = shell.apply(answering());
    let now = Instant::now();
    let until = now + Duration::from_secs(600);
    shell.link.output().speech_for_tests(|speech| {
        speech.lease = Some((1, RUN, until));
    });
    shell.native(NativeEvent::Tick, now);
    assert_eq!(shell.speaking(now), Some((RUN, until)));
}

#[test]
fn typing_panel_esc_does_not_stop_a_run_for_stale_speech() {
    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = escapable(&jobs);
    open(&mut shell);
    active(&mut shell, 1);
    speaking_run(&mut shell);
    shell.session.as_ref().expect("the speech pair").close();

    typed(&mut shell, [TypingEvent::Escape(1)]);
    assert!(
        shell.panel().is_some_and(|panel| panel.activated),
        "the typing panel stays open"
    );
    assert_eq!(shell.chat.runs().stoppable(), Some(RUN));
}

#[test]
fn typing_panel_esc_uses_the_press_time_at_speech_expiry() {
    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = escapable(&jobs);
    open(&mut shell);
    active(&mut shell, 1);
    let _ = shell.apply(answering());
    shell.session.as_ref().expect("the speech pair").close();
    let until = Instant::now();
    let before = until
        .checked_sub(Duration::from_millis(1))
        .expect("one millisecond before the lease ends");
    let lease = Some((1, RUN, until));
    let press = |shell: &mut Shell, now| {
        shell.speech.lease = lease;
        shell.native(NativeEvent::Typing(TypingEvent::Escape(1)), now);
        shell.chat.runs().stoppable()
    };

    assert_eq!(
        press(&mut shell, before),
        Some(RUN),
        "before expiry the closed pair's speech protects the run"
    );
    assert_eq!(press(&mut shell, until), None, "at expiry Esc stops work");
}

/// Plain Esc while Kumo speaks a drawing run whose scene credit the shell still holds: the brain's
/// stop goes out on the control pipe at once, then the speaker's, and the held credit is released
/// to the brain. Mutations: leave the speaker's stop unqueued once the brain took the stop; hold
/// the dropped scene's credit.
///
/// The real-brain fixture is Windows- and debug-only, so this models
/// credit exhaustion as held commit bytes against a scripted speaker. An exhausted data pipe is
/// not exercised.
#[test]
fn plain_escape_stops_a_speaking_drawing_run_while_its_data_credit_is_held() {
    use kumochi_shell_core::speaker::Command;

    let jobs = Jobs::default();
    let (link, heard) = recording();
    let (painter, stage) = fixture::painter();
    let drawings = Drawings::new(staged(), painter, queued(&jobs), system_dark);
    let (mut shell, _) = place_with(
        Shell::drawing(link.clone(), drawings),
        WIRED,
        Instant::now(),
    );
    let (session, open) = connected(1);
    for event in open {
        let _ = shell.apply(event);
    }
    let (speaker, _tail) = link.output().scripted(1);
    let _ = shell.apply(answering());
    let _ = shell.apply(scene(1, begin(A), 10));
    let _ = shell.apply(scene(1, commit_frame(A, 0, rect("a")), 20));
    link.output().speech_for_tests(|speech| {
        speech.lease = Some((1, RUN, Instant::now() + Duration::from_secs(5)));
    });
    assert!(shell.native(NativeEvent::Tick, Instant::now()).is_none());
    drop(controls(&heard));
    assert_eq!(
        session.granted(),
        10,
        "the begin's 10 bytes went back; the commit's 20 are held until its step is shown"
    );
    assert!(speaker.try_recv().is_err(), "nothing stops before the Esc");
    assert_eq!(
        key_escape(&mut shell, OUTSIDE),
        ["wake"],
        "the speaker's stop is owed a pump turn"
    );
    assert_eq!(controls(&heard), [stopped(A, 0)]);
    assert_eq!(speaker.try_recv(), Ok(Command::Stop(RUN)));
    assert!(speaker.try_recv().is_err(), "the speaker is stopped once");
    assert_eq!(shell.chat.runs().stoppable(), None, "the run is fenced");
    assert_eq!(
        prepare(&mut shell, &jobs),
        1,
        "the held commit's preparation still runs"
    );
    shell.drawn();
    assert_eq!(opens(&stage), [], "and shows nothing of the stopped run");
    assert_eq!(
        session.granted(),
        30,
        "the held credit goes back to the brain"
    );
}

/// Esc while Kumo reads out a fully written answer tells the brain and the speaker, and the
/// drawing still takes its waiting step; the next Esc stops the drawing. Mutation: fence a written
/// run as any other.
#[test]
fn esc_over_a_written_answer_stops_its_voice_and_the_next_stops_its_drawing() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = escapable(&jobs);
    speaking_run(&mut shell);
    shell.apply(scene(1, begin(A), 10));
    shell.apply(scene(1, commit_frame(A, 0, rect("a")), 20));
    shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::ReplyWritten { run: RUN },
        bytes: 2,
    });
    drop(controls(&heard));
    let stops = |shell: &Shell| {
        let output = shell.link.output();
        output.speech_for_tests(|speech| std::mem::take(&mut speech.stops))
    };
    key_escape(&mut shell, OUTSIDE);
    assert_eq!(controls(&heard), [ControlToBrain::StopSpeech { run: RUN }]);
    assert_eq!(stops(&shell), [(RUN, false)]);
    assert_eq!(shell.chat.runs().stoppable(), Some(RUN));
    prepare(&mut shell, &jobs);
    let shown = shell
        .drive(|driver| kumochi_shell_core::presenter::fixture::activated(driver.presenter(), A));
    assert_eq!(shown, Some(1), "the waiting step still shows");
    drop(controls(&heard));
    key_escape(&mut shell, PANEL);
    assert_eq!(controls(&heard), [stopped(A, 1)]);
    assert_eq!(shell.chat.runs().stoppable(), None);
}

/// Once its voice is stopped, a written answer with no drawing leaves Esc to the typing panel,
/// though its `RunEnd` isn't here yet. Mutation: count a quieted run as working.
#[test]
fn esc_after_a_written_answers_voice_stopped_closes_the_panel() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = escapable(&jobs);
    open(&mut shell);
    active(&mut shell, 1);
    speaking_run(&mut shell);
    shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::ReplyWritten { run: RUN },
        bytes: 2,
    });
    drop((controls(&heard), owed(&mut shell)));
    let mut press = || {
        let hides = typed(&mut shell, [TypingEvent::Escape(1)]);
        let output = shell.link.output();
        output.speech_for_tests(|speech| speech.lease = None);
        shell.native(NativeEvent::Tick, Instant::now());
        hides
    };
    assert_eq!(press(), Vec::<String>::new(), "the first stops the voice");
    assert_eq!(controls(&heard), [ControlToBrain::StopSpeech { run: RUN }]);
    assert_eq!(press(), ["Hide { opening: 1, restore: true }"]);
    assert_eq!(controls(&heard), [], "and tells the brain nothing more");
}

#[test]
fn with_the_panel_open_esc_stops_then_clears_a_drawing_before_it_dismisses() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = escapable(&jobs);
    drawing_alone(&mut shell);
    open(&mut shell);
    active(&mut shell, 1);
    drop(controls(&heard));
    let mut press = || typed(&mut shell, [TypingEvent::Escape(1)]);
    assert_eq!(
        press(),
        Vec::<String>::new(),
        "the first press stops the drawing"
    );
    assert_eq!(controls(&heard), [stopped(A, 0)]);
    assert_eq!(press(), Vec::<String>::new(), "the second clears it");
    assert_eq!(
        controls(&heard),
        [ControlToBrain::ClearDrawing { scene_ids: vec![A] }]
    );
    assert_eq!(press(), ["Hide { opening: 1, restore: true }"]);
}

/// Whether the box's Esc keeps the panel, as the pump's next settle tells the box, if it changed.
fn stops(shell: &mut Shell) -> Option<bool> {
    shell.chat_settle(Instant::now());
    shell.owed.drain(..).find_map(|owed| match owed {
        Owed::Next(Next::Composer(shown)) => Some(shown.stops),
        _ => None,
    })
}

#[test]
fn the_box_keeps_its_field_for_an_esc_that_stops_a_drawing_alone() {
    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = escapable(&jobs);
    drawing_alone(&mut shell);
    open(&mut shell);
    active(&mut shell, 1);
    let visit = chat::Visit::new(chat::Host::Panel(1));
    let _ = shell.native(NativeEvent::Chat(visit, chat::Input::Enter), Instant::now());
    assert_eq!(
        stops(&mut shell),
        Some(true),
        "no run works, and Esc stops the drawing, so the panel stays"
    );
    let mut press = || typed(&mut shell, [TypingEvent::Escape(1)]);
    assert_eq!(
        press(),
        Vec::<String>::new(),
        "the first press stops the drawing"
    );
    assert_eq!(press(), Vec::<String>::new(), "the second clears it");
    assert_eq!(
        stops(&mut shell),
        Some(false),
        "with the drawing cleared, the next Esc dismisses"
    );
}

#[test]
fn from_the_popout_esc_stops_then_clears_a_drawing_and_never_closes_it() {
    let jobs = Jobs::default();
    let (mut shell, heard, stage) = escapable(&jobs);
    let now = Instant::now();
    drawing_alone(&mut shell);
    prepare(&mut shell, &jobs);
    shell.drawn();
    let [(host, request)] = opens(&stage)[..] else {
        panic!("the prepared step opens the host once");
    };
    shell.stage(stage.opened(host, request));
    shell.drawn();
    while let Some(event) = stage.answer(Outcome::Presented, None) {
        shell.stage(event);
        shell.drawn();
    }
    super::tests::profile(&mut shell, 1);
    shell.surface(SurfaceEvent::OpenWindow(Tab::Chat), now);
    let generation = shell.popout().expect("window requested").generation;
    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    drop(controls(&heard));
    let mut press = || {
        shell.window_event(WindowEvent::Escape(generation), now);
        controls(&heard)
    };
    assert_eq!(
        press(),
        [stopped(A, 1)],
        "the first press stops the shown drawing"
    );
    assert_eq!(
        press(),
        [ControlToBrain::ClearDrawing { scene_ids: vec![A] }],
        "the second clears it"
    );
    assert_eq!(
        press(),
        [],
        "with nothing left, Esc leaves the pop-out alone"
    );
    assert!(shell.window_admitted(generation), "the pop-out stays open");
}

#[test]
fn from_welcome_esc_stops_then_clears_a_drawing_before_it_closes_welcome() {
    use crate::platform::erase::{Page, Press};

    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    let mut fresh = super::tests::settings_at(1, kumochi_protocol::message::DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut fresh else {
        unreachable!("the fixture sends settings")
    };
    view.onboarded = false;
    let _ = shell.apply(fresh);
    shell.erase_screen();
    assert!(matches!(shell.screen.page, Page::Welcome(_)));
    let window = shell.screen.window;
    drop(controls(&heard));
    let press = |shell: &mut Shell| {
        shell.native(
            NativeEvent::Erase(Press::WelcomeEscape { window }),
            Instant::now(),
        );
        shell.erase_screen();
        controls(&heard)
    };
    assert_eq!(
        press(&mut shell),
        [stopped(A, 1)],
        "the first press stops the drawing"
    );
    assert!(matches!(shell.screen.page, Page::Welcome(_)));
    assert_eq!(
        press(&mut shell),
        [ControlToBrain::ClearDrawing { scene_ids: vec![A] }],
        "the second clears it"
    );
    assert!(matches!(shell.screen.page, Page::Welcome(_)));
    shell.drawn();
    press(&mut shell);
    assert_eq!(
        shell.screen.page,
        Page::Hidden,
        "only then does Esc close Welcome"
    );
}

#[test]
fn off_welcome_the_app_windows_esc_leaves_a_drawing_and_the_page_alone() {
    use crate::platform::erase::{Page, Press};

    for page in [Page::Refused, Page::Maintenance] {
        let jobs = Jobs::default();
        let (mut shell, heard, _stage) = presented(&jobs);
        let mut fresh =
            super::tests::settings_at(1, kumochi_protocol::message::DockPosition::Center);
        let LinkEvent::Settings { view, .. } = &mut fresh else {
            unreachable!("the fixture sends settings")
        };
        view.onboarded = false;
        let _ = shell.apply(fresh);
        shell.erase_screen();
        assert!(matches!(shell.screen.page, Page::Welcome(_)));
        shell.show(page);
        let window = shell.window;
        drop(controls(&heard));
        shell.native(
            NativeEvent::Erase(Press::WelcomeEscape { window }),
            Instant::now(),
        );
        shell.erase_screen();
        assert_eq!(controls(&heard), [], "{page:?}: Esc stops nothing");
    }
}

/// A drawing shell whose scene A is prepared, opened and presented.
pub(super) fn presented(jobs: &Jobs) -> (Shell, Receiver<ControlToBrain>, fixture::Stage) {
    presented_with(jobs, WIRED)
}

/// [`presented`], its roles `report`'s.
pub(super) fn presented_with(
    jobs: &Jobs,
    report: Report,
) -> (Shell, Receiver<ControlToBrain>, fixture::Stage) {
    let (mut shell, heard, stage) = escapable_with(jobs, report);
    drawing_alone(&mut shell);
    show(&mut shell, jobs, &stage);
    drop(controls(&heard));
    (shell, heard, stage)
}

fn show(shell: &mut Shell, jobs: &Jobs, stage: &fixture::Stage) {
    show_on(shell, jobs, stage, |host, request| {
        stage.opened(host, request)
    });
}

pub(super) fn show_on(
    shell: &mut Shell,
    jobs: &Jobs,
    stage: &fixture::Stage,
    open_host: impl FnOnce(HostId, RequestId) -> kumochi_render::Event,
) {
    prepare(shell, jobs);
    shell.drawn();
    let [(host, request)] = opens(stage)[..] else {
        panic!("the prepared step opens the host once");
    };
    shell.stage(open_host(host, request));
    shell.drawn();
    while let Some(event) = stage.answer(Outcome::Presented, None) {
        shell.stage(event);
        shell.drawn();
    }
}

fn drawing_at_dock(dock: DockGeometry) -> (Shell, fixture::Stage) {
    let (shell, stage, ..) = step_at_dock(dock, STILL_A);
    (shell, stage)
}

/// The connection ends at the first control sent once the receiver is dropped.
fn step_at_dock(
    dock: DockGeometry,
    first: &str,
) -> (Shell, fixture::Stage, Jobs, Receiver<ControlToBrain>) {
    let jobs = Jobs::default();
    let (mut shell, heard, stage) = escapable_with(&jobs, WIRED);
    super::tests::profile(&mut shell, 1);
    shell.native(NativeEvent::DockPlaced(Some(dock)), Instant::now());
    shell.apply(drawing_started());
    shell.apply(scene(1, begin(A), 10));
    shell.apply(scene(1, commit_frame(A, 0, step(first)), 20));
    show(&mut shell, &jobs, &stage);
    shell.owed.clear();
    (shell, stage, jobs, heard)
}

fn drawing_card(shell: &mut Shell) -> kumochi_scene::geom::Rect {
    shell
        .drive(|driver| {
            let mut cards = [None; kumochi_protocol::message::MAX_VISIBLE_SCENES];
            driver.presenter().cards(&mut cards);
            cards[0].expect("a visible card").0
        })
        .expect("the drawing owner")
}

#[test]
fn an_equal_geometry_display_replacement_revokes_the_picker_offer() {
    use crate::drawing::DismissChoice;
    use kumochi_protocol::geometry::PhysicalRect;
    use kumochi_shell_core::presence::geometry::Position;
    use kumochi_shell_core::{platform::screen_watch::Changed, presenter::DismissTarget};

    let jobs = Jobs::default();
    let (mut shell, heard, stage) = escapable(&jobs);
    let now = Instant::now();
    let old_display = Changed::default();
    let display = PhysicalRect {
        origin: [0, 0],
        size: [1280, 800],
    };
    shell.drive(|driver| {
        driver.drawings.primary = || {
            Some((
                PhysicalRect {
                    origin: [0, 0],
                    size: [1280, 800],
                },
                1.0,
            ))
        };
    });
    let dock =
        DockGeometry::new(Position::BottomCenter, [0, 0, 1280, 800], 1.0, None).expect("dock");
    shell.native(NativeEvent::DockPlaced(Some(dock)), now);
    shell.native(NativeEvent::Display(old_display.clone()), now);
    open(&mut shell);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    shell.apply(drawing_started());
    shell.apply(scene(1, begin(A), 10));
    shell.apply(scene(1, commit_frame(A, 0, step(STILL_A)), 20));
    show_on(&mut shell, &jobs, &stage, |host, request| {
        stage.opened_on(
            host,
            request,
            kumochi_render::Opened {
                origin: display.origin,
                size: display.size,
                scale: 1.0,
                excluded: None,
            },
        )
    });
    drop(controls(&heard));

    let choice = DismissChoice::Listed(DismissTarget::Card(A));
    let old = picker_offer(&mut shell, 1, now);
    old_display.set();
    shell.native(NativeEvent::Display(Changed::default()), now);
    let fresh = picker_offer(&mut shell, 2, now);
    picker_confirm(&mut shell, old, choice, now);
    assert_eq!(controls(&heard), []);
    picker_confirm(&mut shell, fresh, choice, now);
    assert_eq!(
        controls(&heard),
        [ControlToBrain::DismissDrawing {
            scene: A,
            revision: 1,
            cut_revision: 0
        }]
    );
}

#[test]
fn the_picker_refuses_an_off_display_point_and_an_offer_from_before_a_move() {
    use crate::drawing::DismissChoice;
    use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect};
    use kumochi_shell_core::presence::geometry::Position;
    use kumochi_shell_core::presenter::DismissTarget;

    const DISPLAY: PhysicalRect = PhysicalRect {
        origin: [0, 0],
        size: [1280, 800],
    };
    let jobs = Jobs::default();
    let (mut shell, heard, stage) = escapable_with(&jobs, WIRED);
    shell.drive(|driver| {
        driver.drawings.primary = || Some((DISPLAY, 1.0));
    });
    let dock =
        DockGeometry::new(Position::TopLeft, [0, 0, 1280, 800], 1.0, None).expect("dock fits");
    let now = Instant::now();
    shell.native(NativeEvent::DockPlaced(Some(dock)), now);
    open(&mut shell);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    shell.apply(drawing_started());
    shell.apply(scene(1, begin(A), 10));
    let filled = step(
        r#"{"step":{"id":"a","put":[
        {"shape":{"id":"a","kind":"rect","box":[0,0,120,100],"fill":"blue","enter":"none"}}
    ]}}"#,
    );
    shell.apply(scene(1, commit_frame(A, 0, filled), 20));
    show_on(&mut shell, &jobs, &stage, |host, request| {
        stage.opened_on(
            host,
            request,
            kumochi_render::Opened {
                origin: DISPLAY.origin,
                size: DISPLAY.size,
                scale: 1.0,
                excluded: None,
            },
        )
    });
    let _ = controls(&heard);
    let offer = picker_offer(&mut shell, 1, now);
    assert_eq!(offer.targets.len(), 1);
    assert_eq!(offer.targets[0].0, DismissTarget::Card(A));

    picker_confirm(
        &mut shell,
        Arc::clone(&offer),
        DismissChoice::Point(PhysicalPoint([1280, 0])),
        now,
    );
    let moved = DockGeometry::new(dock.position, [0, 0, 1280, 820], 1.0, None).expect("dock fits");
    shell.native(NativeEvent::DockPlaced(Some(moved)), now);
    picker_confirm(
        &mut shell,
        offer,
        DismissChoice::Listed(DismissTarget::Card(A)),
        now,
    );
    assert_eq!(controls(&heard), []);

    shell.drawn();
    while let Some(event) = stage.answer(Outcome::Presented, None) {
        shell.stage(event);
        shell.drawn();
    }
    let offer = picker_offer(&mut shell, 2, now);
    let ink = drawing_card(&mut shell).center();
    assert_eq!(
        shell
            .drive(|driver| driver.presenter().pick_dismissal(ink))
            .flatten(),
        Some(DismissTarget::Card(A)),
    );
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the 1280×800 fixture bounds its center"
    )]
    let point = PhysicalPoint([ink.x.round() as i32, ink.y.round() as i32]);
    picker_confirm(&mut shell, offer, DismissChoice::Point(point), now);
    assert_eq!(
        controls(&heard),
        [ControlToBrain::DismissDrawing {
            scene: A,
            revision: 1,
            cut_revision: 0
        }]
    );
}

fn picker_offer(shell: &mut Shell, serial: u64, now: Instant) -> Arc<crate::drawing::DismissOffer> {
    assert_eq!(shell.dismissal_connection(1), Some(1));
    shell.native(NativeEvent::ArmDismissal { opening: 1, serial }, now);
    shell
        .owed
        .drain(..)
        .find_map(|owed| match owed {
            Owed::Next(Next::DismissOffer(found, Some(offer))) if found == serial => {
                Some(offer.into())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("the current picture offers targets for serial {serial}"))
}

fn picker_confirm(
    shell: &mut Shell,
    offer: Arc<crate::drawing::DismissOffer>,
    choice: crate::drawing::DismissChoice,
    now: Instant,
) {
    shell.native(
        NativeEvent::ConfirmDismissal {
            opening: 1,
            serial: 1,
            offer,
            choice,
        },
        now,
    );
}

const DISMISS_AREA: kumochi_protocol::geometry::PhysicalRect =
    kumochi_protocol::geometry::PhysicalRect {
        origin: [0, 0],
        size: [2560, 1440],
    };

fn dismissal_panel(jobs: &Jobs) -> (Shell, Receiver<ControlToBrain>, fixture::Stage) {
    use kumochi_shell_core::presence::geometry::Position;

    let (mut shell, heard, stage) = escapable(jobs);
    let now = Instant::now();
    let dock =
        DockGeometry::new(Position::BottomCenter, [0, 0, 2560, 1440], 1.0, None).expect("dock");
    shell.drive(|driver| driver.drawings.primary = || Some((DISMISS_AREA, 1.0)));
    shell.native(NativeEvent::DockPlaced(Some(dock)), now);
    shell.native(NativeEvent::Display(Changed::default()), now);
    open(&mut shell);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    (shell, heard, stage)
}

pub(super) fn dismissal_updates(shell: &mut Shell) -> Vec<bool> {
    let mut changed = Vec::new();
    super::settle(shell, &mut drop, &mut |event| {
        if let Next::DismissAvailable(available) = event {
            changed.push(available);
        }
    });
    changed
}

#[test]
fn a_failed_primary_read_is_retried_on_the_next_drawing_sample_not_an_idle_turn() {
    thread_local! {
        static READS: Cell<usize> = const { Cell::new(0) };
    }

    let jobs = Jobs::default();
    let (mut shell, _heard, stage) = dismissal_panel(&jobs);
    shell.apply(drawing_started());
    shell.apply(scene(1, begin(A), 10));
    shell.apply(scene(1, commit_frame(A, 0, step(FILLED)), 20));
    prepare(&mut shell, &jobs);
    shell.drawn();
    let [(host, request)] = opens(&stage)[..] else {
        panic!("the drawing opens one host");
    };
    shell.stage(stage.opened_on(
        host,
        request,
        kumochi_render::Opened {
            origin: DISMISS_AREA.origin,
            size: DISMISS_AREA.size,
            scale: 1.0,
            excluded: None,
        },
    ));
    shell.drawn();
    shell.drive(|driver| {
        driver.drawings.primary = || {
            READS.with(|reads| {
                let first = reads.replace(reads.get() + 1) == 0;
                (!first).then_some((DISMISS_AREA, 1.0))
            })
        };
    });
    assert_eq!(dismissal_updates(&mut shell), [false; 0]);
    assert_eq!(READS.get(), 1);
    assert_eq!(dismissal_updates(&mut shell), [false; 0]);
    assert_eq!(READS.get(), 1, "the same sample costs no display read");

    let receipt = stage
        .answer(Outcome::Presented, None)
        .expect("the first paint");
    shell.stage(receipt);
    shell.drawn();
    assert_eq!(dismissal_updates(&mut shell), [true]);
    assert_eq!(READS.get(), 2);

    let mut next = rect("next");
    next.start = kumochi_scene::record::Start::Now;
    shell.apply(scene(1, commit_frame(A, 1, next), 20));
    prepare(&mut shell, &jobs);
    shell.drawn();
    shell.stage(
        stage
            .answer(Outcome::Presented, None)
            .expect("the next paint on the same host"),
    );
    shell.drawn();
    assert_eq!(dismissal_updates(&mut shell), [false; 0]);
    assert_eq!(READS.get(), 2, "the same display and host already matched");
}

#[test]
fn the_panel_is_told_once_when_the_first_and_last_target_change_availability() {
    let jobs = Jobs::default();
    let (mut shell, heard, stage) = dismissal_panel(&jobs);
    let now = Instant::now();
    let changes = dismissal_updates;
    assert_eq!(changes(&mut shell), [false; 0]);
    dismissible_drawing(&mut shell);
    assert_eq!(changes(&mut shell), [false; 0], "nothing is presented");
    show_on(&mut shell, &jobs, &stage, |host, request| {
        stage.opened_on(
            host,
            request,
            kumochi_render::Opened {
                origin: DISMISS_AREA.origin,
                size: DISMISS_AREA.size,
                scale: 1.0,
                excluded: None,
            },
        )
    });
    assert_eq!(changes(&mut shell), [true]);
    let offer = picker_offer(&mut shell, 1, now);
    assert_eq!(
        offered_targets(&offer),
        [kumochi_shell_core::presenter::DismissTarget::Card(A)]
    );
    assert_eq!(changes(&mut shell), [false; 0], "no duplicate update");
    drop(controls(&heard));
    picker_confirm(
        &mut shell,
        offer,
        crate::drawing::DismissChoice::Listed(kumochi_shell_core::presenter::DismissTarget::Card(
            A,
        )),
        now,
    );
    assert_eq!(
        controls(&heard),
        [ControlToBrain::DismissDrawing {
            scene: A,
            revision: 1,
            cut_revision: 0,
        }]
    );
    assert_eq!(changes(&mut shell), [false; 0], "still on screen");
    shell.apply(scene(1, DataToShell::ScenesRemoved { scenes: vec![A] }, 10));
    shell.drawn();
    assert_eq!(changes(&mut shell), [false]);
    assert_eq!(changes(&mut shell), [false; 0]);
}

#[test]
fn the_picker_only_selects_a_screen_mark_outside_the_panel() {
    use crate::drawing::DismissChoice;
    use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect};
    use kumochi_protocol::message::RunId;
    use kumochi_scene::Handle;
    use kumochi_scene::geom::Vec2;
    use kumochi_shell_core::presence::geometry::Position;
    use kumochi_shell_core::presenter::DismissTarget;

    const AREA: PhysicalRect = PhysicalRect {
        origin: [0, 0],
        size: [1280, 800],
    };
    let jobs = Jobs::default();
    let (mut shell, _heard, stage) = escapable(&jobs);
    let now = Instant::now();
    let dock =
        DockGeometry::new(Position::BottomCenter, [0, 0, 1280, 800], 1.0, None).expect("dock fits");
    let [x, y, ..] = dock.panel_site().panel;
    shell.drive(|driver| driver.drawings.primary = || Some((AREA, 1.0)));
    shell.native(NativeEvent::DockPlaced(Some(dock)), now);
    shell.native(NativeEvent::Display(Changed::default()), now);
    open(&mut shell);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    shell.drive(|driver| {
        driver.marks_released(
            Some(RunOrigin::Typed { turn: 9 }),
            LeaseGeneration(9),
            RunId(0),
            TalkHeld::default(),
            now,
        );
        assert!(
            driver.presenter().screen_unchanged(),
            "the fixture watch listens"
        );
    });
    shell.apply(drawing_started());
    show_picker_marks(&mut shell, A, AREA, [x + 64, y + 64]);
    show_on(&mut shell, &jobs, &stage, |host, request| {
        stage.opened_on(
            host,
            request,
            kumochi_render::Opened {
                origin: AREA.origin,
                size: AREA.size,
                scale: 1.0,
                excluded: None,
            },
        )
    });
    let inside = DismissTarget::Mark(A, Handle::new(1, 0).expect("first mark"));
    let outside = DismissTarget::Mark(A, Handle::new(1, 1).expect("second mark"));
    let under_panel = [x + 79, y + 79];
    let [px, py] = under_panel.map(|axis| f32::from(i16::try_from(axis).expect("small fixture")));
    assert_eq!(
        shell
            .drive(|driver| driver.presenter().pick_dismissal(Vec2::new(px, py)))
            .flatten(),
        Some(inside)
    );
    let offer = picker_offer(&mut shell, 1, now);
    assert_eq!(offer.targets[0], (outside, Some(Text::TopLeft)));
    picker_confirm(
        &mut shell,
        offer,
        DismissChoice::Point(PhysicalPoint(under_panel)),
        now,
    );
    let targets = |shell: &mut Shell| {
        shell
            .drive(|driver| driver.presenter().dismiss_targets())
            .expect("drawing owner")
    };
    assert_eq!(targets(&mut shell), [outside, inside]);
    let offer = picker_offer(&mut shell, 2, now);
    picker_confirm(
        &mut shell,
        offer,
        DismissChoice::Point(PhysicalPoint([55, 55])),
        now,
    );
    assert_eq!(targets(&mut shell), [inside]);
}

/// The picker open over `drawings`, each one step, and two screen marks named by `D`.
fn picking(
    jobs: &Jobs,
    drawings: &[(SceneId, &str)],
) -> (Shell, Receiver<ControlToBrain>, fixture::Stage) {
    let untitled: Vec<_> = drawings
        .iter()
        .map(|&(id, step)| (id, step, None))
        .collect();
    picking_titled(jobs, &untitled)
}

/// [`picking`] with a title for each drawing that has one.
fn picking_titled(
    jobs: &Jobs,
    drawings: &[(SceneId, &str, Option<&str>)],
) -> (Shell, Receiver<ControlToBrain>, fixture::Stage) {
    use kumochi_protocol::geometry::PhysicalRect;
    use kumochi_protocol::message::RunId;
    use kumochi_shell_core::presence::geometry::Position;

    const AREA: PhysicalRect = PhysicalRect {
        origin: [0, 0],
        size: [2560, 1440],
    };
    let (mut shell, heard, stage) = escapable(jobs);
    let now = Instant::now();
    let dock = DockGeometry {
        panel: Some(1),
        ..DockGeometry::new(Position::BottomCenter, [0, 0, 2560, 1440], 1.0, None).expect("dock")
    };
    shell.drive(|driver| driver.drawings.primary = || Some((AREA, 1.0)));
    shell.native(NativeEvent::DockPlaced(Some(dock)), now);
    shell.native(NativeEvent::Display(Changed::default()), now);
    open(&mut shell);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    shell.drive(|driver| {
        driver.marks_released(
            Some(RunOrigin::Typed { turn: 9 }),
            LeaseGeneration(9),
            RunId(0),
            TalkHeld::default(),
            now,
        );
    });
    shell.apply(drawing_started());
    for (id, first, title) in drawings {
        let mut header = kept_header(&format!("s{}", id.0));
        header.begin.title = title.map(|title| title.to_owned().try_into().expect("a title"));
        shell.apply(scene(1, DataToShell::SceneBegin { scene: *id, header }, 10));
        shell.apply(scene(1, commit_frame(*id, 0, step(first)), 20));
    }
    show_picker_marks(&mut shell, D, AREA, [90, 40]);
    show_on(&mut shell, jobs, &stage, |host, request| {
        stage.opened_on(
            host,
            request,
            kumochi_render::Opened {
                origin: AREA.origin,
                size: AREA.size,
                scale: 1.0,
                excluded: None,
            },
        )
    });
    drop(controls(&heard));
    (shell, heard, stage)
}

const FILLED: &str = r#"{"step":{"id":"s","put":[
    {"shape":{"id":"s","kind":"rect","box":[0,0,120,100],"fill":"blue","enter":"none"}}
]}}"#;

/// Still fading in, and then moving, for as long as a test looks.
const RESTLESS: &str = r#"{"step":{"id":"s","put":[
    {"shape":{"id":"s","kind":"rect","box":[0,0,120,100],"fill":"blue","enter":"fade","dur":30000}},
    {"anim":{"target":"s","track":"x","ease":"linear","keys":[[0,0],[30000,40]]}}
]}}"#;

/// Mutations: keep the title's own line breaks; print a title.
#[test]
fn the_list_names_a_drawing_by_its_title_on_one_line_and_never_logs_it() {
    use kumochi_shell_core::presenter::DismissTarget;

    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = picking_titled(
        &jobs,
        &[
            (A, FILLED, None),
            (B, FILLED, None),
            (C, FILLED, Some(" Rain\n cycle ")),
        ],
    );
    let offer = picker_offer(&mut shell, 1, Instant::now());
    let named: Vec<_> = [A, B, C]
        .into_iter()
        .map(|id| {
            let at = offered_targets(&offer)
                .iter()
                .position(|target| *target == DismissTarget::Card(id))
                .expect("listed");
            let name = &offer.names[at];
            (name.title.as_deref(), name.side)
        })
        .collect();
    assert_eq!(
        named,
        [(None, None), (None, None), (Some("Rain cycle"), None)],
        "each stands in a part of the display of its own"
    );
    assert!(!format!("{offer:?}").contains("Rain"));
}

/// The two marks [`picking`] shows, then the cards of `ids`: the picker's order.
fn listed(ids: &[SceneId]) -> Vec<kumochi_shell_core::presenter::DismissTarget> {
    use kumochi_scene::Handle;
    use kumochi_shell_core::presenter::DismissTarget::{Card, Mark};

    let marks = [1, 0].map(|index| Mark(D, Handle::new(1, index).expect("a mark")));
    let cards = ids.iter().rev().map(|id| Card(*id));
    marks.into_iter().chain(cards).collect()
}

fn targets(shell: &mut Shell) -> Vec<kumochi_shell_core::presenter::DismissTarget> {
    shell
        .drive(|driver| driver.presenter().dismiss_targets())
        .expect("the drawing owner")
}

fn offered_targets(
    offer: &crate::drawing::DismissOffer,
) -> Vec<kumochi_shell_core::presenter::DismissTarget> {
    offer.targets.iter().map(|(target, _)| *target).collect()
}

/// The offer a refused choice opened the picker again on.
fn picker_again(shell: &mut Shell) -> Option<crate::drawing::DismissOffer> {
    shell.owed.drain(..).find_map(|owed| match owed {
        Owed::Next(Next::DismissAgain {
            opening: 1,
            serial: 1,
            offer,
        }) => Some(offer.expect("something to choose")),
        _ => None,
    })
}

fn dismissal(id: SceneId) -> ControlToBrain {
    dismissal_at(id, 1)
}

fn dismissal_at(id: SceneId, revision: u32) -> ControlToBrain {
    ControlToBrain::DismissDrawing {
        scene: id,
        revision,
        cut_revision: 0,
    }
}

/// A pointer at the middle of `id`'s card.
fn over(shell: &mut Shell, id: SceneId) -> crate::drawing::DismissChoice {
    let card = kumochi_shell_core::presenter::DismissTarget::Card(id);
    let middle = shell
        .drive(|driver| driver.presenter().dismiss_target_position(card))
        .flatten()
        .expect("the card");
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the fixture's display bounds its card"
    )]
    let point = kumochi_protocol::geometry::PhysicalPoint([
        middle.x.round() as i32,
        middle.y.round() as i32,
    ]);
    crate::drawing::DismissChoice::Point(point)
}

/// Mutations: clear every drawing for one; take the topmost target for the listed one; take the
/// oldest card under the pointer.
#[test]
fn the_picker_takes_one_of_several_drawings_by_pointer_or_from_the_list() {
    use crate::drawing::DismissChoice;
    use kumochi_shell_core::presenter::DismissTarget::Card;

    let jobs = Jobs::default();
    let (mut shell, heard, stage) = picking(&jobs, &[(A, FILLED), (B, FILLED), (C, FILLED)]);
    let now = Instant::now();
    let gone = |shell: &mut Shell, id| {
        assert_eq!(controls(&heard), [dismissal(id)]);
        shell.apply(scene(
            1,
            DataToShell::ScenesRemoved { scenes: vec![id] },
            10,
        ));
        shell.drawn();
        while let Some(event) = stage.answer(Outcome::Presented, None) {
            shell.stage(event);
            shell.drawn();
        }
        assert_eq!(controls(&heard), [], "nothing else is asked of the brain");
    };
    assert_eq!(targets(&mut shell), listed(&[A, B, C]));

    let over = over(&mut shell, B);
    let offer = picker_offer(&mut shell, 1, now);
    picker_confirm(&mut shell, offer, over, now);
    gone(&mut shell, B);
    assert_eq!(targets(&mut shell), listed(&[A, C]), "by pointer");

    let offer = picker_offer(&mut shell, 2, now);
    picker_confirm(&mut shell, offer, DismissChoice::Listed(Card(A)), now);
    gone(&mut shell, A);
    assert_eq!(targets(&mut shell), listed(&[C]), "from the list");
}

/// The list opens and stays good over a picture that never rests, while the pointer is sent to the
/// list. Mutations: offer or take a listed choice only on the exact frame; judge the pointer by
/// anything less.
#[test]
fn the_list_dismisses_a_still_or_a_moving_drawing_or_a_mark_while_one_moves() {
    use crate::drawing::DismissChoice;
    use kumochi_protocol::geometry::PhysicalPoint;
    use kumochi_shell_core::presenter::DismissTarget::Card;

    let mark = listed(&[])[0];
    for (choice, asked) in [
        (Card(A), Some(dismissal(A))),
        (Card(B), Some(dismissal(B))),
        (mark, None),
    ] {
        let jobs = Jobs::default();
        let (mut shell, heard, stage) = picking(&jobs, &[(A, FILLED), (B, RESTLESS)]);
        refresh(&mut shell, &stage);
        let now = Instant::now();
        let offer = picker_offer(&mut shell, 1, now);
        assert_eq!(offered_targets(&offer), listed(&[A, B]));
        assert_eq!(offer.notice(), Some(Text::DismissMoving), "it says so");
        let frames: usize = (0..4).map(|_| refresh(&mut shell, &stage)).sum();
        assert!(frames > 0, "the picture moved on");
        drop(controls(&heard));

        let over = DismissChoice::Point(PhysicalPoint([105, 55]));
        picker_confirm(&mut shell, Arc::clone(&offer), over, now);
        let again = picker_again(&mut shell).expect("the list again");
        assert_eq!(again.notice(), Some(Text::DismissMoving));
        assert_eq!(controls(&heard), []);
        assert_eq!(targets(&mut shell), listed(&[A, B]), "a pointer takes none");

        picker_confirm(&mut shell, offer, DismissChoice::Listed(choice), now);
        assert!(picker_again(&mut shell).is_none(), "{choice:?} was taken");
        assert_eq!(controls(&heard), Vec::from_iter(asked));
        let left = targets(&mut shell);
        assert_eq!(left.contains(&mark), choice != mark);
        assert_eq!(left.len(), if choice == mark { 3 } else { 4 });
    }
}

/// Mutations: take any drawing under its id; take the topmost in its place.
#[test]
fn a_listed_drawing_that_went_is_not_dismissed_and_the_list_says_so() {
    use crate::drawing::DismissChoice;
    use kumochi_shell_core::presenter::DismissTarget::Card;

    for replaced in [true, false] {
        let jobs = Jobs::default();
        let (mut shell, heard, stage) = picking(&jobs, &[(A, FILLED), (B, RESTLESS)]);
        let now = Instant::now();
        let offer = picker_offer(&mut shell, 1, now);
        let (id, after) = if replaced {
            let scenes = vec![A];
            let frame = DataToShell::ScenesReplaced {
                scenes,
                successor: C,
            };
            shell.apply(scene(1, frame, 10));
            (C, listed(&[B, C]))
        } else {
            // Another drawing takes A's id on the same connection.
            shell.drive(|driver| {
                let presenter = driver.presenter();
                presenter.connected(1);
                presenter
                    .described(1, &kumochi_scene::text::Bounded::default(), now)
                    .expect("empty membership");
            });
            (A, vec![Card(A)])
        };
        let header = kept_header("other");
        shell.apply(scene(1, DataToShell::SceneBegin { scene: id, header }, 10));
        shell.apply(scene(1, commit_frame(id, 0, step(FILLED)), 20));
        for _ in 0..4 {
            prepare(&mut shell, &jobs);
            refresh(&mut shell, &stage);
        }
        assert_eq!(targets(&mut shell), after, "replaced: {replaced}");
        drop(controls(&heard));

        picker_confirm(&mut shell, offer, DismissChoice::Listed(Card(A)), now);
        assert_eq!(controls(&heard), [], "replaced: {replaced}");
        assert_eq!(targets(&mut shell), after);
        let again = picker_again(&mut shell).expect("the list again");
        assert_eq!(again.notice(), Some(Text::DismissChanged));
        assert_eq!(offered_targets(&again), after);
    }
}

/// A still picture hides that a step is waiting. Mutations: let the pointer take a drawing with a
/// step it lacks; close the picker without a word; ask again after a pointer.
#[test]
fn a_pointer_never_dismisses_a_step_that_was_not_shown() {
    for arrived in [true, false] {
        let jobs = Jobs::default();
        let (mut shell, heard, _stage) = picking(&jobs, &[(A, FILLED)]);
        let now = Instant::now();
        let over = over(&mut shell, A);
        let offer = picker_offer(&mut shell, 1, now);
        assert_eq!(offer.notice(), None, "nothing moves");
        let late = scene(1, commit_frame(A, 1, rect("b")), 20);
        if arrived {
            shell.apply(late);
            picker_confirm(&mut shell, offer, over, now);
            let again = picker_again(&mut shell).expect("the list");
            assert_eq!(again.notice(), Some(Text::DismissMoving));
            assert_eq!(controls(&heard), []);
        } else {
            picker_confirm(&mut shell, offer, over, now);
            assert!(picker_again(&mut shell).is_none());
            assert_eq!(controls(&heard), [dismissal(A)]);
            shell.apply(late);
            assert_eq!(controls(&heard), [], "the person never saw it");
        }
    }
}

/// Steps land while the person chooses and while the brain hears of it. Mutations: name the
/// revision on screen; never ask again.
#[test]
fn a_listed_drawing_or_mark_that_only_gained_steps_is_dismissed() {
    use crate::drawing::DismissChoice;
    use kumochi_scene::{Record, parse_screen_draw_record};
    use kumochi_shell_core::presenter::DismissTarget::Card;

    let still = |id: &str| {
        let mut step = rect(id);
        step.start = kumochi_scene::record::Start::Now;
        step
    };
    let asked = |heard: &Receiver<ControlToBrain>| -> Vec<ControlToBrain> {
        let mut said = controls(heard);
        said.retain(|control| matches!(control, ControlToBrain::DismissDrawing { .. }));
        said
    };
    for shown in [false, true] {
        let jobs = Jobs::default();
        let (mut shell, heard, stage) = picking(&jobs, &[(A, FILLED), (B, RESTLESS)]);
        let now = Instant::now();
        let mark = listed(&[])[0];
        let settle = |shell: &mut Shell| {
            for _ in 0..4 {
                prepare(shell, &jobs);
                refresh(shell, &stage);
            }
        };
        let offer = picker_offer(&mut shell, 1, now);
        shell.apply(scene(1, commit_frame(A, 1, still("b")), 20));
        let more = br#"{"step":{"id":"more","start":"now","put":[
            {"highlight":{"id":"more","target":{"box":[300,40,30,30]},"style":"box","enter":"none"}}
        ]}}"#;
        let Record::Step(more) = parse_screen_draw_record(more).expect("a mark") else {
            panic!("mark step")
        };
        shell.apply(scene(1, commit_frame(D, 1, more), 20));
        if shown {
            settle(&mut shell);
        }
        assert!(targets(&mut shell).contains(&Card(A)), "still offered");
        drop(controls(&heard));

        let choice = DismissChoice::Listed(mark);
        picker_confirm(&mut shell, Arc::clone(&offer), choice, now);
        assert!(picker_again(&mut shell).is_none(), "shown: {shown}");
        picker_confirm(&mut shell, offer, DismissChoice::Listed(Card(A)), now);
        assert!(picker_again(&mut shell).is_none(), "shown: {shown}");
        assert_eq!(asked(&heard), [dismissal_at(A, 2)], "shown: {shown}");

        shell.apply(scene(1, commit_frame(A, 2, still("c")), 20));
        assert_eq!(asked(&heard), [dismissal_at(A, 3)], "a step was on its way");
        shell.apply(scene(1, commit_frame(A, 3, still("d")), 20));
        assert_eq!(asked(&heard), [], "once");
        settle(&mut shell);
        let left = targets(&mut shell);
        assert!(!left.contains(&mark), "the mark stays hidden");
        assert_eq!(left.len(), 4, "the new mark, the other one and both cards");
    }
}

fn show_picker_marks(
    shell: &mut Shell,
    id: SceneId,
    area: kumochi_protocol::geometry::PhysicalRect,
    [x, y]: [i32; 2],
) {
    use kumochi_protocol::message::SceneHeader;
    use kumochi_scene::record::ScreenDisplay;
    use kumochi_scene::{Record, parse_screen_draw_record, screen};

    let Record::Begin(mut begin) = parse_screen_draw_record(
        br#"{"begin":{"scene":"marks","surface":"screen","others":"keep","alt":""}}"#,
    )
    .expect("begin") else {
        panic!("screen scene")
    };
    screen::stamp(
        &mut begin,
        area.size,
        ScreenDisplay {
            origin: area.origin,
            size: area.size,
            dpi: 96,
        },
    )
    .expect("same display");
    shell.apply(scene(
        1,
        DataToShell::SceneBegin {
            scene: id,
            header: SceneHeader {
                begin,
                layout_version: header().layout_version,
            },
        },
        10,
    ));
    let marks = format!(
        r#"{{"step":{{"id":"marks","put":[
        {{"highlight":{{"id":"inside","style":"marker","target":{{"box":[{x}, {y}, 30, 30]}},"enter":"none"}}}},
        {{"highlight":{{"id":"outside","style":"marker","target":{{"box":[40, 40, 30, 30]}},"enter":"none"}}}}
    ]}}}}"#
    );
    let Record::Step(marks) = parse_screen_draw_record(marks.as_bytes()).expect("marks") else {
        panic!("mark step")
    };
    shell.apply(scene(1, commit_frame(id, 0, marks), 20));
}

fn panel_opens(shell: &Shell) -> usize {
    shell
        .owed
        .iter()
        .filter(|owed| {
            matches!(
                owed,
                Owed::Next(
                    Next::Typing(TypingAsk::Open { .. })
                        | Next::TypingPlaced(TypingAsk::Open { .. }, _)
                )
            )
        })
        .count()
}

fn overlapping_dock() -> DockGeometry {
    use kumochi_shell_core::presence::geometry::Position;

    DockGeometry::new(Position::Center, [0, 0, 1280, 800], 1.0, None)
        .expect("the dock and panel fit")
}

#[test]
fn chat_waits_for_the_repositioned_drawing_to_be_presented() {
    let initial = overlapping_dock();
    let dock = DockGeometry::new(initial.position, [0, 0, 1280, 820], 1.0, None)
        .expect("the dock fits the changed work area");
    let panel = dock.panel_site().bounds();
    let (mut shell, stage) = drawing_at_dock(initial);
    shell.native(NativeEvent::DockPlaced(Some(dock)), Instant::now());
    assert!(
        drawing_card(&mut shell).intersects(panel),
        "the old drawing crosses the panel"
    );
    shell.drawn();
    let old = stage
        .answer(Outcome::Presented, None)
        .expect("a frame of the old pose");

    let now = Instant::now() + Duration::from_secs(30);
    shell.native(NativeEvent::OpenTyping, now);
    assert_eq!(panel_opens(&shell), 0, "the glass is still hidden");
    shell.drawn();
    assert!(
        !drawing_card(&mut shell).intersects(panel),
        "the new pose clears the glass"
    );
    assert_eq!(
        panel_opens(&shell),
        0,
        "submitting the moved frame is not enough"
    );
    shell.stage(old);
    assert_eq!(
        panel_opens(&shell),
        0,
        "the old pose was presented too late"
    );
    shell.stage(
        stage
            .answer(Outcome::Dropped, None)
            .expect("the moved pose"),
    );
    assert_eq!(panel_opens(&shell), 0, "a drop is not presentation");

    shell.drawn();
    shell.stage(
        stage
            .answer(Outcome::Presented, None)
            .expect("the moved pose was submitted again"),
    );
    let opening = shell.panel().expect("Chat is wanted").opening.id();
    let [permit] = shell
        .owed
        .iter()
        .filter_map(|owed| match owed {
            Owed::Next(Next::TypingPlaced(TypingAsk::Open { opening: id, .. }, permit))
                if *id == opening =>
            {
                Some(*permit)
            }
            _ => None,
        })
        .collect::<Vec<_>>()[..]
    else {
        panic!("only the moved pose authorizes opening");
    };
    assert!(permit.allows(opening, dock.panel_site(), now));
    assert_eq!(panel_opens(&shell), 1);
}

/// One 60 Hz refresh of a stage whose answers wait for it, so each carries the tick that moves the
/// drawing on; how many frames it answered.
fn refresh(shell: &mut Shell, stage: &fixture::Stage) -> usize {
    let interval = Duration::from_millis(17);
    std::thread::sleep(interval);
    drop(stage.controls());
    let tick = Tick {
        at: Instant::now(),
        interval: Some(interval),
    };
    let answered = stage.answer(Outcome::Presented, Some(tick));
    let frames = usize::from(answered.is_some());
    shell.stage(answered.unwrap_or_else(|| stage.report(StageReport::Tick(tick))));
    shell.drawn();
    frames
}

/// A drawing still animating moves on with each answer, which doesn't undo where it was shown.
/// Mutation: renew the proof with every sample.
#[test]
fn chat_opens_on_a_moving_drawings_first_frame_clear_of_it() {
    use kumochi_shell_core::presence::geometry::Position;

    const FADING: &str = r#"{"step":{"id":"a","put":[
        {"shape":{"id":"a","kind":"rect","box":[0,0,10,10],"enter":"fade","dur":10000}}
    ]}}"#;
    let beside = DockGeometry::new(Position::TopLeft, [0, 0, 2560, 1440], 1.0, None)
        .expect("the dock and panel fit");
    for (dock, in_the_way) in [(beside, false), (overlapping_dock(), true)] {
        let panel = dock.panel_site().bounds();
        let (mut shell, stage, _jobs, _heard) = step_at_dock(dock, FADING);
        let before: usize = (0..4).map(|_| refresh(&mut shell, &stage)).sum();
        assert!(before > 1, "it is still moving");
        assert_eq!(drawing_card(&mut shell).intersects(panel), in_the_way);

        let now = Instant::now() + Duration::from_secs(30);
        shell.native(NativeEvent::OpenTyping, now);
        shell.drawn();
        assert_eq!(panel_opens(&shell), usize::from(!in_the_way));
        assert!(!drawing_card(&mut shell).intersects(panel));
        // At most the frame already out, then the moved one.
        let mut frames = 0;
        for _ in 0..8 {
            if panel_opens(&shell) == 0 && frames < 2 {
                frames += refresh(&mut shell, &stage);
            }
        }
        assert_eq!(panel_opens(&shell), 1, "in the way: {in_the_way}");
    }
}

#[test]
fn turning_reduce_motion_on_draws_the_finished_picture_once_and_rests() {
    let dock = overlapping_dock();
    let (mut shell, stage, _jobs, _heard) = step_at_dock(dock, RESTLESS);
    assert!((0..4).map(|_| refresh(&mut shell, &stage)).sum::<usize>() > 1);
    shell.native(
        NativeEvent::Motion(kumochi_shell_core::presence::kumo::Motion::Reduced),
        Instant::now(),
    );
    shell.drawn();
    let ink = shell
        .drive(|driver| {
            let frames = driver.presenter().frames();
            let frames = frames.borrow();
            let mut ink = Vec::new();
            frames.paint_with(|_, frame, _| {
                ink.extend(frame.items().iter().map(|item| item.opacity));
                Ok::<_, ()>(kumochi_shell_core::presenter::Drawn::Later)
            });
            ink
        })
        .expect("the drawing owner");
    assert_eq!(ink, [1.0]);
    // At most the frame already out, then the finished one.
    let frames: usize = (0..6).map(|_| refresh(&mut shell, &stage)).sum();
    assert!((1..=2).contains(&frames), "{frames} frames");
}

#[test]
fn turning_reduce_motion_on_draws_a_drawing_that_waits_without_frames() {
    const WAITING: &str = r#"{"step":{"id":"s","put":[
        {"shape":{"id":"now","kind":"rect","box":[0,0,10,10],"enter":"none"}},
        {"shape":{"id":"later","kind":"rect","box":[20,0,10,10],"enter":"none","delay":30000}}
    ]}}"#;
    let (mut shell, stage, _jobs, _heard) = step_at_dock(overlapping_dock(), WAITING);
    for _ in 0..4 {
        refresh(&mut shell, &stage);
    }
    shell.drawn();
    assert!(stage.answer(Outcome::Presented, None).is_none(), "it rests");
    shell.native(
        NativeEvent::Motion(kumochi_shell_core::presence::kumo::Motion::Reduced),
        Instant::now(),
    );
    shell.drawn();
    assert!(stage.answer(Outcome::Presented, None).is_some());
}

/// Whether the last sample's ink lies over `panel`, wherever its card is.
fn ink_over(shell: &mut Shell, panel: kumochi_scene::geom::Rect) -> bool {
    let frames = shell
        .drive(|driver| driver.presenter().frames())
        .expect("the drawing owner");
    let mut over = false;
    frames.borrow().paint_with(|_, frame, _| {
        over |= frame.items().iter().any(|item| {
            item.primitives.iter().any(|prim| {
                matches!(prim, kumochi_scene::display::Prim::Rect { rect, .. }
                    if item.transform.bounds(*rect).intersects(panel))
            })
        });
        Ok::<_, ()>(kumochi_shell_core::presenter::Drawn::Later)
    });
    over
}

/// The card rests beside Chat's place while a track holds the ink over it. Mutations: compare the
/// cards alone; take a frame from during the motion once it ends.
#[test]
fn chat_waits_out_a_motion_that_carries_ink_over_its_place() {
    use kumochi_shell_core::presence::geometry::Position;

    let dock = DockGeometry::new(Position::TopLeft, [0, 0, 2560, 1440], 1.0, None)
        .expect("the dock and panel fit");
    let panel = dock.panel_site().bounds();
    let crossing = |ms: u32| {
        format!(
            r#"{{"step":{{"id":"a","put":[
            {{"shape":{{"id":"a","kind":"rect","box":[0,0,200,200],"enter":"none"}}}},
            {{"anim":{{"target":"a","track":"x","ease":"linear","keys":[[0,-600],[{ms},-600],[{},0]]}}}}
        ]}}}}"#,
            ms + 1
        )
    };

    let (mut shell, stage, _jobs, _heard) = step_at_dock(dock, &crossing(30_000));
    let now = Instant::now() + Duration::from_secs(30);
    assert!(
        !drawing_card(&mut shell).intersects(panel),
        "it rests clear"
    );
    assert!(ink_over(&mut shell, panel), "its ink doesn't");
    shell.native(NativeEvent::OpenTyping, now);
    shell.drawn();
    for _ in 0..4 {
        refresh(&mut shell, &stage);
        assert_eq!(panel_opens(&shell), 0, "a frame that rides with a refresh");
    }
    if let Some(answered) = stage.answer(Outcome::Presented, None) {
        shell.stage(answered);
    }
    assert_eq!(panel_opens(&shell), 0, "the newest pose's own frame");
    shell.due(now + Duration::from_millis(99));
    assert_eq!(panel_opens(&shell), 0);
    shell.due(now + Duration::from_millis(100));
    assert_eq!(panel_opens(&shell), 1, "the limit stays");

    let (mut shell, stage, _jobs, _heard) = step_at_dock(dock, &crossing(200));
    shell.native(
        NativeEvent::OpenTyping,
        Instant::now() + Duration::from_secs(30),
    );
    shell.drawn();
    while ink_over(&mut shell, panel) {
        assert_eq!(panel_opens(&shell), 0, "its ink is over the place");
        refresh(&mut shell, &stage);
    }
    assert_eq!(panel_opens(&shell), 0, "no frame shows it back yet");
    for _ in 0..4 {
        refresh(&mut shell, &stage);
    }
    assert_eq!(
        panel_opens(&shell),
        1,
        "a frame of the rested drawing opens it"
    );
}

/// A step that lands while Chat waits replaces what the frame already out shows. Mutation: take
/// any answered frame for the proof.
#[test]
fn chat_waits_for_a_frame_of_the_step_that_landed_meanwhile() {
    let (mut shell, stage, jobs, _heard) = step_at_dock(overlapping_dock(), STILL_A);
    shell.native(
        NativeEvent::OpenTyping,
        Instant::now() + Duration::from_secs(30),
    );
    shell.drawn();
    let moved = stage
        .answer(Outcome::Presented, None)
        .expect("the moved frame");
    let mut second = rect("b");
    second.start = kumochi_scene::record::Start::Now;
    shell.apply(scene(1, commit_frame(A, 1, second), 20));
    while prepare(&mut shell, &jobs) > 0 {
        shell.drawn();
    }
    shell.stage(moved);
    assert_eq!(panel_opens(&shell), 0, "it shows the step before");
    shell.drawn();
    let mut frames = 0;
    for _ in 0..8 {
        if panel_opens(&shell) == 0 && frames < 2 {
            frames += refresh(&mut shell, &stage);
        }
    }
    assert!(frames > 0, "only a new frame opens it");
    assert_eq!(panel_opens(&shell), 1);
}

#[test]
fn chat_fails_open_at_the_original_deadline_after_the_dock_moves() {
    let dock = overlapping_dock();
    let (mut shell, _stage) = drawing_at_dock(dock);
    let now = Instant::now() + Duration::from_secs(30);
    shell.native(NativeEvent::OpenTyping, now);
    let moved = DockGeometry::new(dock.position, [0, 0, 1920, 1200], 1.5, None)
        .expect("the dock fits its new display");
    shell.native(
        NativeEvent::DockPlaced(Some(moved)),
        now + Duration::from_millis(75),
    );
    shell.due(now + Duration::from_millis(99));
    assert_eq!(panel_opens(&shell), 0);
    shell.due(now + Duration::from_millis(100));
    assert_eq!(panel_opens(&shell), 1);
    shell.due(now + Duration::from_millis(101));
    assert_eq!(panel_opens(&shell), 1, "the deadline releases only once");
}

#[test]
fn hiding_a_waiting_chat_never_sends_its_open_or_waits_for_a_hide_receipt() {
    use kumochi_shell_core::presence::wanted::Event;

    let (mut shell, stage) = drawing_at_dock(overlapping_dock());
    let now = Instant::now() + Duration::from_secs(30);
    shell.native(NativeEvent::OpenTyping, now);
    shell.drawn();
    let late = stage
        .answer(Outcome::Presented, None)
        .expect("the moved pose");
    shell.surface(Event::TrayClicked, now + Duration::from_millis(1));
    shell.stage(late);
    shell.due(now + Duration::from_millis(100));
    assert_eq!(panel_opens(&shell), 0);
    assert!(shell.panel().is_none());
    assert!(!shell.panel_hiding(), "no native panel was asked");
}

/// Mutation: let either ask wait on after its lease ended.
#[test]
fn a_panel_waiting_for_its_place_is_refused_once_its_lease_ends() {
    use kumochi_shell_core::presence::wanted::Event;

    let ended = ShortcutLease {
        serial: 7,
        epoch: 0,
    };
    for event in [Event::DoubleTap, Event::SeatedDoubleTap] {
        let (mut shell, _stage) = drawing_at_dock(overlapping_dock());
        let now = Instant::now() + Duration::from_secs(30);
        shell.surface_from_shortcut(event, now, Some(ended));
        assert!(shell.waiting_panel().is_some(), "a drawing is in its place");
        assert_eq!(shell.follow_panel_placement(now), None);
        assert!(shell.panel().is_none(), "{event:?}");
    }
}

#[test]
fn a_drawing_outside_the_glass_does_not_delay_chat() {
    use kumochi_shell_core::presence::geometry::Position;

    let dock = DockGeometry::new(Position::TopLeft, [0, 0, 2560, 1440], 1.0, None)
        .expect("the dock and panel fit");
    let (mut shell, _stage) = drawing_at_dock(dock);
    assert!(!drawing_card(&mut shell).intersects(dock.panel_site().bounds()));
    shell.native(NativeEvent::OpenTyping, Instant::now());
    assert_eq!(panel_opens(&shell), 1);
    assert!(shell.owed.iter().any(|owed| matches!(
        owed,
        Owed::Next(Next::TypingPlaced(TypingAsk::Open { .. }, _))
    )));
}

#[test]
fn a_modelled_clear_pose_does_not_open_chat_over_the_last_presented_drawing() {
    let old = overlapping_dock();
    let (mut shell, stage) = drawing_at_dock(old);
    let tall = DockGeometry::new(old.position, [0, 0, 1280, 1600], 1.0, None).unwrap();
    let panel = tall.panel_site().bounds();
    assert!(drawing_card(&mut shell).intersects(panel));
    let now = Instant::now() + Duration::from_secs(30);
    shell.native(NativeEvent::DockPlaced(Some(tall)), now);
    shell.drawn();
    assert!(!drawing_card(&mut shell).intersects(panel));
    shell.native(NativeEvent::OpenTyping, now);
    assert_eq!(
        panel_opens(&shell),
        0,
        "the last presented pose still overlaps"
    );
    shell.stage(stage.answer(Outcome::Dropped, None).unwrap());
    assert_eq!(
        panel_opens(&shell),
        0,
        "dropping a pose does not clear the old ink"
    );
    shell.drawn();
    shell.stage(stage.answer(Outcome::Presented, None).unwrap());
    assert_eq!(panel_opens(&shell), 1);
}

#[test]
fn a_receipt_for_the_same_logical_stage_cannot_prove_the_new_work_area() {
    let old = overlapping_dock();
    let (mut shell, stage) = drawing_at_dock(old);
    let now = Instant::now() + Duration::from_secs(30);
    shell.native(NativeEvent::OpenTyping, now);
    shell.drawn();
    let before = drawn_stage(&shell);
    let late = stage.answer(Outcome::Presented, None).unwrap();
    let new = DockGeometry::new(old.position, [0, 0, 1279, 800], 1.0, None).unwrap();
    shell.native(
        NativeEvent::DockPlaced(Some(new)),
        now + Duration::from_millis(1),
    );
    assert_eq!(
        drawn_stage(&shell),
        before,
        "a work-area-only change can keep the stage"
    );
    shell.stage(late);
    assert_eq!(
        panel_opens(&shell),
        0,
        "the old receipt is not proof for the new work area"
    );
    shell.drawn();
    shell.stage(stage.answer(Outcome::Presented, None).unwrap());
    assert_eq!(panel_opens(&shell), 1);
}

#[test]
fn a_revoked_shortcut_does_not_send_a_held_open_or_owe_hidden() {
    use kumochi_shell_core::presence::wanted::Event;

    let (mut shell, stage) = drawing_at_dock(overlapping_dock());
    let now = Instant::now() + Duration::from_secs(30);
    shell.surface_from_shortcut(
        Event::DoubleTap,
        now,
        Some(super::ShortcutLease {
            serial: 0,
            epoch: 0,
        }),
    );
    assert!(shell.panel().is_some());
    shell.drawn();
    if let Some(frame) = stage.answer(Outcome::Presented, None) {
        shell.stage(frame);
    }
    shell.due(now + Duration::from_millis(100));
    assert!(
        shell.panel().is_none(),
        "an unowned opening must be canceled"
    );
    assert!(
        !shell.panel_hiding(),
        "an unowned opening cannot acknowledge Hidden"
    );
}

#[test]
fn a_rejected_panel_offer_does_not_post_again_until_a_new_site_or_the_deadline() {
    let dock = overlapping_dock();
    let (mut shell, stage) = drawing_at_dock(dock);
    let now = Instant::now() + Duration::from_secs(30);
    shell.native(NativeEvent::OpenTyping, now);
    let opening = shell.panel().unwrap().opening.id();
    shell.drawn();
    shell.stage(stage.answer(Outcome::Presented, None).unwrap());
    assert_eq!(panel_opens(&shell), 1);
    shell.owed.clear();
    shell.native(
        NativeEvent::Typing(TypingEvent::PlacementChanged(opening)),
        now + Duration::from_millis(20),
    );
    shell.drawn();
    shell.due(now + Duration::from_millis(99));
    assert_eq!(panel_opens(&shell), 0, "the old proof cannot be re-posted");
    shell.due(now + Duration::from_millis(100));
    assert_eq!(panel_opens(&shell), 1, "the original deadline still opens");
}

#[test]
fn a_rejected_offer_releases_the_hide_that_overtook_it() {
    use kumochi_shell_core::presence::wanted::Event;

    let (mut shell, opening, now) = offered_drawing_panel();
    shell.surface(Event::TrayClicked, now);
    shell.drawn();
    assert!(shell.panel().is_none());
    assert!(
        shell.panel_hiding(),
        "Hide cannot yet know the dock rejected it"
    );
    shell.native(
        NativeEvent::Typing(TypingEvent::PlacementChanged(opening)),
        now,
    );
    assert!(
        !shell.panel_hiding(),
        "the rejected offer will never report Hidden"
    );
    assert_eq!(panel_opens(&shell), 0);
}

#[test]
fn a_rejected_offer_ends_the_opening_when_dock_loss_overtakes_it() {
    use kumochi_shell_core::presence::surface::Outcome as DockOutcome;

    let (mut shell, opening, now) = offered_drawing_panel();
    let replace = shell
        .native(NativeEvent::DockPlaced(None), now)
        .expect("the dock is asked back");
    shell.drawn();
    shell.native(
        NativeEvent::Typing(TypingEvent::PlacementChanged(opening)),
        now,
    );
    assert!(
        shell.panel().is_none(),
        "dock loss leaves neither native ownership nor a waiter"
    );
    assert!(!shell.panel_hiding());
    shell.due(now + Duration::from_millis(100));
    assert_eq!(panel_opens(&shell), 0);
    let later = now + Duration::from_millis(200);
    shell.native(NativeEvent::DockPlaced(Some(overlapping_dock())), later);
    shell.native(
        NativeEvent::Receipt(replace.request.answer(DockOutcome::Done)),
        later,
    );
    shell.native(NativeEvent::OpenTyping, later);
    let fresh = shell
        .panel()
        .expect("a fresh opening after the dock returns")
        .opening
        .id();
    assert_ne!(fresh, opening);
    shell.native(
        NativeEvent::Typing(TypingEvent::PlacementChanged(opening)),
        later,
    );
    assert_eq!(
        shell
            .panel()
            .expect("old rejection leaves the fresh one alone")
            .opening
            .id(),
        fresh
    );
}

fn offered_drawing_panel() -> (Shell, u64, Instant) {
    let (mut shell, stage) = drawing_at_dock(overlapping_dock());
    let now = Instant::now() + Duration::from_secs(30);
    shell.native(NativeEvent::OpenTyping, now);
    shell.drawn();
    shell.stage(
        stage
            .answer(Outcome::Presented, None)
            .expect("the moved pose"),
    );
    let opening = shell.panel().expect("the wanted opening").opening.id();
    assert_eq!(
        panel_opens(&shell),
        1,
        "the permit already reached the dock"
    );
    shell.owed.clear();
    (shell, opening, now)
}

#[test]
fn a_chunk_held_across_the_answer_installs_and_leaves_at_the_marker() {
    use kumochi_protocol::message::{Deleted, SceneDescriptorV1, ThreadId};
    use kumochi_shell_core::presenter::fixture::{scene_ids, snapshot};

    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = escapable(&jobs);
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let pair = Session::detached(2, Incarnation(2));
    shell.apply(LinkEvent::Connected(pair.clone()));
    shell.apply(LinkEvent::ScenesV1 {
        generation: 2,
        scenes: Bounded::new(vec![SceneDescriptorV1::new(A, 1, 1, 1).unwrap()]).unwrap(),
    });
    assert!(shell.chat.runs_mut().confirm_delete(ThreadId(9)));
    shell.apply(LinkEvent::ThreadDeleted {
        generation: 2,
        thread: ThreadId(9),
        outcome: Deleted::Removed,
        last_run: None,
    });
    shell.apply(scene(2, snapshot(A, rect("a")), 40));
    prepare(&mut shell, &jobs);
    assert_eq!(
        shell.drive(|driver| scene_ids(driver.presenter())),
        Some(vec![A])
    );
    shell.apply(scene(2, DataToShell::ScenesRemoved { scenes: vec![A] }, 10));
    assert_eq!(
        shell.drive(|driver| scene_ids(driver.presenter())),
        Some(vec![])
    );
    assert_eq!(
        pair.granted(),
        50,
        "no second grant for the removed snapshot"
    );
}

#[test]
fn a_restored_scene_paints_on_the_new_host_after_reconnect() {
    use kumochi_protocol::frame::{self, Pipe};
    use kumochi_protocol::message::SceneDescriptorV1;
    use kumochi_render::Report as StageReport;
    use kumochi_shell_core::presenter::fixture::{painted, snapshot};

    let jobs = Jobs::default();
    let (mut shell, heard, stage) = presented(&jobs);
    let frames = shell.drive(|driver| driver.presenter().frames()).unwrap();
    let painted_bound = || painted(&frames.borrow(), A).map(|(_, bound)| bound);
    assert_eq!(painted_bound(), Some(1), "the old scene was on screen");
    let _asked = stage.controls();

    assert!(matches!(
        shell.apply(LinkEvent::State(LinkState::Reconnecting)),
        Some(Act::Reconnecting)
    ));
    shell.drawn();
    assert_eq!(painted_bound(), None, "the old paint is forgotten");
    let [
        Asked::Retire { host, request },
        Asked::Barrier { request: barrier },
    ] = stage.controls()[..]
    else {
        panic!("the old host retires before the cut");
    };
    shell.stage(stage.report(StageReport::Retired {
        request,
        host,
        gone: true,
    }));
    shell.drawn();
    shell.stage(stage.report(StageReport::Barrier {
        request: barrier,
        cleared: false,
    }));
    shell.drawn();

    let session = Session::detached(2, Incarnation(2));
    assert!(matches!(
        shell.apply(LinkEvent::Connected(session.clone())),
        Some(Act::Opened)
    ));
    let descriptor = SceneDescriptorV1::new(A, 1, 1, 1).expect("one committed step");
    let _ = shell.apply(LinkEvent::ScenesV1 {
        generation: 2,
        scenes: Bounded::new(vec![descriptor]).expect("one scene"),
    });
    let snapshot = snapshot(A, rect("a"));
    let bytes = frame::encode(&snapshot, Pipe::Data).unwrap().len();
    let bytes = u32::try_from(bytes).expect("one data frame");
    let _ = shell.apply(scene(2, snapshot, bytes));
    assert_eq!(session.granted(), bytes);
    prepare(&mut shell, &jobs);
    shell.drawn();

    let [(reopened, request)] = opens(&stage)[..] else {
        panic!("the restored scene opens a host");
    };
    assert_ne!(reopened, host);
    shell.stage(stage.opened(reopened, request));
    shell.drawn();
    assert_eq!(painted_bound(), None, "submitting is not painting");
    let event = stage
        .answer(Outcome::Presented, None)
        .expect("the recovered frame reached the stage");
    shell.stage(event);
    shell.drawn();
    assert_eq!(painted_bound(), Some(1), "the restored step painted");
    assert!(
        !controls(&heard)
            .iter()
            .any(|control| matches!(control, ControlToBrain::StepShown { .. })),
        "recovery must not acknowledge a new live step"
    );
}

const STILL_A: &str = r#"{"step":{"id":"a","put":[
    {"shape":{"id":"a","kind":"rect","box":[0,0,10,10],"enter":"none"}}
]}}"#;

fn submitted_drawing(
    jobs: &Jobs,
    now: Instant,
) -> (
    Shell,
    Receiver<ControlToBrain>,
    fixture::Stage,
    chat::Visit,
    Receiver<DataToBrain>,
) {
    use kumochi_protocol::message::DockPosition;
    let (mut link, sent) = LinkHandle::recording();
    let heard = link.record_controls();
    let (painter, stage) = fixture::painter();
    let drawings = Drawings::new(staged(), painter, queued(jobs), system_dark);
    let (mut shell, _) = place_with(Shell::drawing(link, drawings), WIRED, now);
    let (pair, events) = connected(1);
    for event in events {
        shell.apply(event);
    }
    shell.apply(super::tests::settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    let visit = chat::Visit::new(chat::Host::Panel(1));
    shell.native(NativeEvent::Chat(visit.clone(), chat::Input::Enter), now);
    shell.chat_settle(now);
    shell
        .chat
        .runs_mut()
        .submit("turn", |turn| shell.link.send_data(&pair, turn).is_ok())
        .expect("accepted");
    assert_eq!(
        std::iter::from_fn(|| sent.try_recv().ok())
            .filter(|frame| matches!(frame, DataToBrain::TextSubmit { turn: 1, .. }))
            .count(),
        1
    );
    shell.chat_settle(now);
    assert!(shell.chat.runs().working());
    drop(controls(&heard));
    (shell, heard, stage, visit, sent)
}

#[test]
fn stopping_a_named_turn_before_its_first_scene_still_cancels_its_commit() {
    use kumochi_protocol::message::SceneFailure;
    use kumochi_shell_core::presenter::fixture::failed;

    let now = Instant::now();
    let jobs = Jobs::default();
    let (mut shell, heard, stage, visit, _sent) = submitted_drawing(&jobs, now);
    let pair = shell.session.clone().expect("connected");
    let before = pair.granted();
    shell.apply(typed_state(RUN, 1, Phase::Thinking));
    shell.native(NativeEvent::Compose(visit, shell.stop_for_tests()), now);
    shell.chat_settle(now);
    assert_eq!(
        controls(&heard),
        [ControlToBrain::Stop {
            run: RUN,
            revealed: vec![]
        }]
    );
    shell.apply(scene(1, begin(A), 10));
    shell.apply(scene(1, commit_frame(A, 0, step(STILL_A)), 20));
    assert_eq!(prepare(&mut shell, &jobs), 1, "mirror only");
    shell.drawn();
    assert_eq!(opens(&stage), []);
    assert_eq!(controls(&heard), [failed(A, 0, SceneFailure::Cancelled)]);
    assert_eq!(pair.granted(), before + 30);
    assert!(pair.open());
}

#[test]
fn a_commit_missing_its_earlier_registration_breaks_only_that_pair() {
    for proof in [
        typed_state(kumochi_protocol::message::RunId(6), 2, Phase::Thinking),
        LinkEvent::Data {
            generation: 1,
            message: DataToShell::RunEnd { run: RUN },
            bytes: 5,
        },
    ] {
        let jobs = Jobs::default();
        let (mut shell, heard, stage) = escapable(&jobs);
        let pair = shell.session.clone().expect("connected");
        let before = pair.granted();
        shell.apply(proof);
        shell.apply(scene(1, begin(A), 10));
        shell.apply(scene(1, commit_frame(A, 0, step(STILL_A)), 20));
        let ends: Vec<_> = shell
            .owed
            .iter()
            .filter_map(|act| match act {
                Owed::Act(Act::End(_, session)) => Some(session.generation()),
                _ => None,
            })
            .collect();
        assert_eq!(ends, [pair.generation()]);
        assert!(shell.session.is_none());
        shell.apply(typed_state(RUN, 1, Phase::Thinking));
        assert_eq!(pair.granted(), before + 10);
        assert_eq!(prepare(&mut shell, &jobs), 0);
        assert_eq!(controls(&heard), []);
        assert_eq!(opens(&stage), []);
    }
}

#[test]
fn a_stopped_turn_never_opens_its_scene_whichever_pipe_arrives_first() {
    use kumochi_protocol::message::SceneFailure;
    use kumochi_shell_core::presenter::fixture::failed;

    for order in ["stop first", "commit first", "state first", "data ended"] {
        let now = Instant::now();
        let jobs = Jobs::default();
        let (mut shell, heard, stage, visit, _sent) = submitted_drawing(&jobs, now);
        let pair = shell.session.clone().expect("connected");
        let before = pair.granted();
        let commit = |shell: &mut Shell| {
            shell.apply(scene(1, begin(A), 10));
            shell.apply(scene(1, commit_frame(A, 0, step(STILL_A)), 20));
        };
        if order == "commit first" {
            commit(&mut shell);
        }
        shell.native(NativeEvent::Compose(visit, shell.stop_for_tests()), now);
        shell.chat_settle(now);
        assert!(!shell.chat.runs().working());
        if matches!(order, "stop first" | "data ended") {
            commit(&mut shell);
        }
        if order == "data ended" {
            shell.apply(LinkEvent::Data {
                generation: 1,
                message: DataToShell::RunEnd { run: RUN },
                bytes: 5,
            });
        }
        assert_eq!(prepare(&mut shell, &jobs), 0, "{order}: no early admission");
        shell.drawn();
        assert_eq!(opens(&stage), [], "{order}");
        assert_eq!(controls(&heard), [], "{order}");
        assert_eq!(
            pair.granted(),
            before + if order == "state first" { 0 } else { 10 }
        );
        let phase = if order == "data ended" {
            Phase::Interrupted
        } else {
            Phase::Thinking
        };
        shell.apply(typed_state(RUN, 1, phase));
        shell.chat_settle(now);
        if order == "state first" {
            commit(&mut shell);
        }
        assert_eq!(prepare(&mut shell, &jobs), 1, "{order}: mirror only");
        shell.drawn();
        assert_eq!(opens(&stage), [], "{order}");
        let expected = if order == "state first" {
            vec![
                ControlToBrain::Stop {
                    run: RUN,
                    revealed: Vec::new(),
                },
                failed(A, 0, SceneFailure::Cancelled),
            ]
        } else {
            vec![stopped(A, 0)]
        };
        assert_eq!(controls(&heard), expected, "{order}");
        assert_eq!(
            pair.granted(),
            before + if order == "data ended" { 35 } else { 30 }
        );
        assert!(pair.open());
    }
}

#[test]
fn the_next_turns_drawing_waits_for_its_own_name_not_the_stopped_turns() {
    use kumochi_protocol::message::RunId;

    let now = Instant::now();
    let jobs = Jobs::default();
    let (mut shell, heard, stage, visit, sent) = submitted_drawing(&jobs, now);
    let pair = shell.session.clone().expect("connected");
    let before = pair.granted();
    shell.native(NativeEvent::Compose(visit, shell.stop_for_tests()), now);
    shell.chat_settle(now);
    shell
        .chat
        .runs_mut()
        .submit("next", |turn| shell.link.send_data(&pair, turn).is_ok())
        .expect("accepted");
    assert!(matches!(
        sent.try_recv(),
        Ok(DataToBrain::TextSubmit { turn: 2, .. })
    ));
    shell.apply(scene(1, begin(A), 10));
    shell.apply(scene(1, commit_frame(A, 0, step(STILL_A)), 20));
    shell.apply(scene(
        1,
        DataToShell::SceneBegin {
            scene: B,
            header: second_scene_header(),
        },
        10,
    ));
    let run = RunId(6);
    let next = DataToShell::SceneStepCommit {
        run,
        scene: B,
        index: 0,
        step: step(STILL_A),
        speech: None,
    };
    shell.apply(scene(1, next, 20));
    assert_eq!(pair.granted(), before + 10);
    shell.apply(typed_state(RUN, 1, Phase::Thinking));
    assert_eq!(prepare(&mut shell, &jobs), 1);
    assert_eq!(controls(&heard), [stopped(A, 0)]);
    assert_eq!(pair.granted(), before + 40);
    shell.drawn();
    let [Asked::Barrier { request }] = stage.controls()[..] else {
        panic!("only the stopped scene's cut precedes the next drawing");
    };
    shell.stage(stage.cleared(request));
    shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::RunEnd { run },
        bytes: 5,
    });
    assert_eq!(prepare(&mut shell, &jobs), 0);
    assert_eq!(pair.granted(), before + 40);
    shell.apply(typed_state(run, 2, Phase::Thinking));
    show(&mut shell, &jobs, &stage);
    assert_eq!(
        controls(&heard),
        [
            ControlToBrain::StepReady {
                run,
                scene: B,
                index: 0
            },
            ControlToBrain::StepShown {
                run,
                scene: B,
                index: 0
            },
        ]
    );
    assert_eq!(pair.granted(), before + 65);
    assert!(pair.open());
}

fn second_scene_header() -> kumochi_protocol::message::SceneHeader {
    kept_header("second")
}

/// A scene named `name` that keeps the scenes before it.
fn kept_header(name: &str) -> kumochi_protocol::message::SceneHeader {
    let mut header = header();
    header.begin.scene = name.to_owned().try_into().expect("a scene name");
    header.begin.others = kumochi_scene::record::Others::Keep;
    header
}

fn drawing_with_a_pending_second_scene(
    jobs: &Jobs,
) -> (
    Shell,
    Session,
    Receiver<ControlToBrain>,
    fixture::Stage,
    HostId,
) {
    let drawn = drawing_with_pending_scenes(jobs, step(STILL_A), [(B, "second", rect("b"))]);
    assert_eq!(drawn.1.granted(), 40, "B's commit still owes 20 bytes");
    drawn
}

/// One scene's share of the visible scenes' path cap, as the brain's saturated Stop draws it:
/// 2,500 flattened segments, which their halos charge twice, shown at once.
fn at_the_path_cap(id: &str) -> kumochi_scene::Step {
    let long = "M0 0 C0 20000 20000 20000 20000 0 ".repeat(4);
    let short = format!("M0 0 {}", "L0 0 ".repeat(452));
    step(&format!(
        r#"{{"step":{{"id":"{id}","put":[{{"path":{{"id":"long","d":"{long}","enter":"none"}}}},{{"path":{{"id":"short","d":"{short}","enter":"none"}}}}]}}}}"#
    ))
}

/// The path segments the shown scenes charge, and how many scenes.
fn charged(shell: &mut Shell) -> (usize, usize) {
    let usage = shell
        .drive(|driver| kumochi_shell_core::presenter::fixture::usage(driver.presenter()))
        .expect("a drawing owner");
    (usage.scenes, usage.segments)
}

/// A drawing run with A shown from `first`, then `pending`'s scenes committed while the first of
/// them waits for its admission.
fn drawing_with_pending_scenes<const N: usize>(
    jobs: &Jobs,
    first: kumochi_scene::Step,
    pending: [(SceneId, &str, kumochi_scene::Step); N],
) -> (
    Shell,
    Session,
    Receiver<ControlToBrain>,
    fixture::Stage,
    HostId,
) {
    let mut link = LinkHandle::detached();
    let heard = link.record_controls_bounded();
    link.set_recorded_generation(1);
    let (painter, stage) = fixture::painter();
    let drawings = Drawings::new(staged(), painter, queued(jobs), system_dark);
    let (mut shell, _) = place_with(Shell::drawing(link, drawings), WIRED, Instant::now());
    let (pair, events) = connected(1);
    for event in events {
        let _ = shell.apply(event);
    }
    drop(controls(&heard));
    let _ = shell.apply(answering());
    let _ = shell.apply(scene(1, begin(A), 10));
    let _ = shell.apply(scene(1, commit_frame(A, 0, first), 20));
    assert_eq!(prepare(&mut shell, jobs), 2, "admit and prepare A");
    shell.drawn();
    let [(host, request)] = opens(&stage)[..] else {
        panic!("A opens exactly one host");
    };
    shell.stage(stage.opened(host, request));
    shell.drawn();
    shell.stage(answered_paint(&stage, None, (host, 1)));
    shell.drawn();
    assert_eq!(
        controls(&heard),
        [
            ControlToBrain::StepReady {
                run: RUN,
                scene: A,
                index: 0
            },
            ControlToBrain::StepShown {
                run: RUN,
                scene: A,
                index: 0
            },
        ]
    );

    for (id, name, step) in pending {
        let begin = DataToShell::SceneBegin {
            scene: id,
            header: kept_header(name),
        };
        let _ = shell.apply(scene(1, begin, 10));
        let _ = shell.apply(scene(1, commit_frame(id, 0, step), 20));
    }
    assert_eq!(jobs.borrow().len(), 1, "B's admission is outstanding");
    assert_eq!(controls(&heard), []);
    drop(stage.controls());
    shell.owed.clear();
    (shell, pair, heard, stage, host)
}

#[test]
fn escape_with_room_sends_one_stop_with_both_scene_cuts() {
    use kumochi_protocol::message::{SceneCut, SceneCuts};
    use kumochi_scene::{Handle, StopCut};

    let jobs = Jobs::default();
    let (mut shell, pair, heard, _stage, _) = drawing_with_a_pending_second_scene(&jobs);
    key_escape(&mut shell, OUTSIDE);
    let shown = Handle::new(1, 0).expect("A's first object");
    let cuts = SceneCuts::new(vec![
        SceneCut {
            scene: A,
            cut: StopCut {
                activated: 1,
                revealed: Bounded::new(vec![shown]).expect("one object"),
            },
        },
        SceneCut {
            scene: B,
            cut: StopCut {
                activated: 0,
                revealed: Bounded::default(),
            },
        },
    ])
    .expect("two distinct scene cuts");
    assert_eq!(
        controls(&heard),
        [ControlToBrain::StopScenes { run: RUN, cuts }]
    );
    assert!(pair.open());
    assert_eq!(shell.chat.runs().stoppable(), None);
    assert_eq!(prepare(&mut shell, &jobs), 1);
    assert_eq!(pair.granted(), 60);
    assert_eq!(controls(&heard), [], "B was neither prepared nor shown");
}

/// Answers `host`'s retirement and its barrier.
fn retired(shell: &mut Shell, stage: &fixture::Stage, host: HostId) {
    let [
        Asked::Retire { host: old, request },
        Asked::Barrier { request: barrier },
    ] = stage.controls()[..]
    else {
        panic!("one retirement and its barrier");
    };
    assert_eq!(old, host);
    shell.stage(stage.report(StageReport::Retired {
        request,
        host,
        gone: true,
    }));
    shell.drawn();
    shell.stage(stage.report(StageReport::Barrier {
        request: barrier,
        cleared: false,
    }));
    shell.drawn();
}

fn reconnect_after_refused_stop(
    shell: &mut Shell,
    stage: &fixture::Stage,
    host: HostId,
) -> Session {
    assert!(matches!(
        shell.apply(LinkEvent::State(LinkState::Reconnecting)),
        Some(Act::Reconnecting)
    ));
    shell.drawn();
    retired(shell, stage, host);

    let next = Session::detached(2, Incarnation(2));
    shell.link.set_recorded_generation(2);
    assert!(matches!(
        shell.apply(LinkEvent::Connected(next.clone())),
        Some(Act::Opened)
    ));
    next
}

#[test]
fn escape_with_a_full_control_queue_recovers_both_scenes_on_the_next_pair() {
    use kumochi_protocol::frame::{self, Pipe};
    use kumochi_protocol::message::SceneDescriptorV1;
    use kumochi_shell_core::presenter::fixture::{painted, snapshot};

    let jobs = Jobs::default();
    let (mut shell, pair, heard, stage, host) = drawing_with_a_pending_second_scene(&jobs);
    let frames = shell.drive(|driver| driver.presenter().frames()).unwrap();
    let bounds = || [A, B].map(|id| painted(&frames.borrow(), id).map(|(_, bound)| bound));
    assert_eq!(bounds(), [Some(1), None]);
    for _ in 0..64 {
        assert!(shell.link.send_control(&pair, ControlToBrain::Pong));
    }
    assert!(!shell.link.send_control(&pair, ControlToBrain::Pong));
    assert!(pair.open(), "full, not already closed");

    assert_eq!(key_escape(&mut shell, OUTSIDE), ["end"]);
    assert!(!pair.open());
    assert!(shell.session.is_none());
    assert_eq!(shell.chat.runs().stoppable(), None);
    assert_eq!(bounds(), [None, None]);
    assert_eq!(controls(&heard), vec![ControlToBrain::Pong; 64]);
    assert_eq!(key_escape(&mut shell, OUTSIDE), Vec::<String>::new());
    assert_eq!(
        controls(&heard),
        [],
        "making room did not replay the rejected Stop"
    );

    let next = reconnect_after_refused_stop(&mut shell, &stage, host);
    let descriptors =
        [A, B].map(|id| SceneDescriptorV1::new(id, 1, 1, 1).expect("one committed step"));
    let _ = shell.apply(LinkEvent::ScenesV1 {
        generation: 2,
        scenes: Bounded::new(descriptors.to_vec()).expect("two scenes"),
    });
    assert_eq!(
        prepare(&mut shell, &jobs),
        1,
        "only B's cancelled admission"
    );
    assert_eq!((pair.granted(), next.granted()), (40, 0));
    assert_eq!(controls(&heard), []);

    let first = snapshot(A, step(STILL_A));
    let mut second = snapshot(B, rect("b"));
    let DataToShell::SceneSnapshotV1 { chunk } = &mut second else {
        panic!("B's snapshot");
    };
    chunk.header = Some(second_scene_header());
    let mut credit = 0;
    for (index, frame) in [first, second].into_iter().enumerate() {
        let bytes = u32::try_from(frame::encode(&frame, Pipe::Data).unwrap().len()).unwrap();
        let _ = shell.apply(scene(2, frame, bytes));
        credit += bytes;
        assert_eq!(next.granted(), credit);
        assert_eq!(
            jobs.borrow().len(),
            index,
            "one batch only after both snapshots"
        );
    }
    assert_eq!(prepare(&mut shell, &jobs), 1);
    shell.drawn();
    let [(reopened, request)] = opens(&stage)[..] else {
        panic!("one host for both restored scenes");
    };
    assert_ne!(reopened, host);
    shell.stage(stage.opened(reopened, request));
    shell.drawn();
    assert_eq!(bounds(), [None, None], "submission is not a paint");
    shell.stage(answered_paint(&stage, None, (reopened, 2)));
    shell.drawn();
    let _ = shell.apply(scene(1, DataToShell::ScenesRemoved { scenes: vec![B] }, 13));
    assert_eq!(bounds(), [Some(1), Some(1)]);
    assert_eq!((pair.granted(), next.granted()), (40, credit));
    assert_eq!(controls(&heard), [], "no replay, live acks or old removal");

    key_escape(&mut shell, OUTSIDE);
    assert_eq!(
        controls(&heard),
        [ControlToBrain::ClearDrawing {
            scene_ids: vec![A, B]
        }]
    );
    assert_eq!(bounds(), [None, None]);
    assert!(next.open());
}

/// A at the path cap and shown, with B, C and D each at it too and still to show: the four
/// visible scenes at their whole path budget.
fn four_scenes_at_the_path_cap(
    jobs: &Jobs,
) -> (
    Shell,
    Session,
    Receiver<ControlToBrain>,
    fixture::Stage,
    HostId,
) {
    let mut drawn = drawing_with_pending_scenes(
        jobs,
        at_the_path_cap("one"),
        [
            (B, "two", at_the_path_cap("two")),
            (C, "three", at_the_path_cap("three")),
            (D, "four", at_the_path_cap("four")),
        ],
    );
    assert_eq!(charged(&mut drawn.0), (1, 5_000), "A holds its share");
    drawn
}

/// With room on the control pipe, Esc over the four visible scenes at the path cap sends one Stop
/// naming all four, A with both its objects shown and the three waiting with none. The waiting
/// scenes are still admitted, as the brain keeps them, at exactly the whole path budget; their
/// bytes all come back and none of them is shown.
#[test]
fn escape_with_room_at_the_path_cap_sends_one_stop_with_four_scene_cuts() {
    use kumochi_protocol::message::{SceneCut, SceneCuts};
    use kumochi_scene::{Handle, StopCut};

    let jobs = Jobs::default();
    let (mut shell, pair, heard, _stage, _) = four_scenes_at_the_path_cap(&jobs);
    key_escape(&mut shell, OUTSIDE);
    let shown = [0, 1].map(|slot| Handle::new(1, slot).expect("A's object"));
    let waiting = |scene| SceneCut {
        scene,
        cut: StopCut {
            activated: 0,
            revealed: Bounded::default(),
        },
    };
    let cuts = SceneCuts::new(vec![
        SceneCut {
            scene: A,
            cut: StopCut {
                activated: 1,
                revealed: Bounded::new(shown.to_vec()).expect("two objects"),
            },
        },
        waiting(B),
        waiting(C),
        waiting(D),
    ])
    .expect("four distinct scene cuts");
    assert_eq!(
        controls(&heard),
        [ControlToBrain::StopScenes { run: RUN, cuts }]
    );
    assert!(pair.open());
    assert_eq!(shell.chat.runs().stoppable(), None);
    assert_eq!(prepare(&mut shell, &jobs), 3, "B's, C's and D's admissions");
    assert_eq!(pair.granted(), 30 + 3 * 30, "every waiting byte comes back");
    assert_eq!(
        charged(&mut shell),
        (4, 20_000),
        "the whole path budget, legally"
    );
    assert_eq!(controls(&heard), [], "none was shown");
}

/// With the control pipe full, Esc over the four scenes at the path cap ends the pair, and the
/// next pair restores all four at the whole path budget in one batch and one four-picture paint;
/// the next Esc clears all four.
#[test]
fn escape_with_a_full_control_queue_recovers_four_scenes_at_the_path_cap() {
    use kumochi_protocol::frame::{self, Pipe};
    use kumochi_protocol::message::SceneDescriptorV1;
    use kumochi_shell_core::presenter::fixture::{painted, snapshot};

    let jobs = Jobs::default();
    let (mut shell, pair, heard, stage, host) = four_scenes_at_the_path_cap(&jobs);
    let frames = shell.drive(|driver| driver.presenter().frames()).unwrap();
    let scenes = [A, B, C, D];
    let bounds = || scenes.map(|id| painted(&frames.borrow(), id).map(|(_, bound)| bound));
    assert_eq!(bounds(), [Some(1), None, None, None]);
    for _ in 0..64 {
        assert!(shell.link.send_control(&pair, ControlToBrain::Pong));
    }
    assert!(!shell.link.send_control(&pair, ControlToBrain::Pong));
    assert!(pair.open(), "full, not already closed");

    assert_eq!(key_escape(&mut shell, OUTSIDE), ["end"]);
    assert!(!pair.open());
    assert_eq!(bounds(), [None; 4]);
    assert_eq!(controls(&heard), vec![ControlToBrain::Pong; 64]);
    assert_eq!(key_escape(&mut shell, OUTSIDE), Vec::<String>::new());
    assert_eq!(controls(&heard), [], "making room did not replay the Stop");

    let next = reconnect_after_refused_stop(&mut shell, &stage, host);
    let descriptors =
        scenes.map(|id| SceneDescriptorV1::new(id, 1, 1, 1).expect("one committed step"));
    let _ = shell.apply(LinkEvent::ScenesV1 {
        generation: 2,
        scenes: Bounded::new(descriptors.to_vec()).expect("four scenes"),
    });
    assert_eq!(
        prepare(&mut shell, &jobs),
        1,
        "only B's cancelled admission"
    );
    assert_eq!((pair.granted(), next.granted()), (40, 0));
    assert_eq!(controls(&heard), []);

    let mut credit = 0;
    for (index, (id, name)) in scenes
        .into_iter()
        .zip(["one", "two", "three", "four"])
        .enumerate()
    {
        let mut frame = snapshot(id, at_the_path_cap(name));
        let DataToShell::SceneSnapshotV1 { chunk } = &mut frame else {
            panic!("a snapshot");
        };
        chunk.header = Some(kept_header(name));
        let bytes = u32::try_from(frame::encode(&frame, Pipe::Data).unwrap().len()).unwrap();
        let _ = shell.apply(scene(2, frame, bytes));
        credit += bytes;
        assert_eq!(next.granted(), credit);
        assert_eq!(
            jobs.borrow().len(),
            usize::from(index == 3),
            "one batch only after all four snapshots"
        );
    }
    assert_eq!(prepare(&mut shell, &jobs), 1);
    assert_eq!(
        charged(&mut shell),
        (4, 20_000),
        "the whole path budget, legally"
    );
    shell.drawn();
    let [(reopened, request)] = opens(&stage)[..] else {
        panic!("one host for all four restored scenes");
    };
    assert_ne!(reopened, host);
    shell.stage(stage.opened(reopened, request));
    shell.drawn();
    assert_eq!(bounds(), [None; 4], "submission is not a paint");
    shell.stage(answered_paint(&stage, None, (reopened, 4)));
    shell.drawn();
    assert_eq!(bounds(), [Some(1); 4]);
    assert_eq!(next.granted(), credit);
    assert_eq!(controls(&heard), [], "no replay or live acks");

    key_escape(&mut shell, OUTSIDE);
    assert_eq!(
        controls(&heard),
        [ControlToBrain::ClearDrawing {
            scene_ids: scenes.to_vec()
        }]
    );
    assert_eq!(bounds(), [None; 4]);
    assert!(next.open());
}

/// The plain Esc asks the next settle owes.
fn escape_asks(shell: &mut Shell) -> Vec<EscapeAsk> {
    shell.escape_settle();
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Escape(want)) => Some(want),
            _ => None,
        })
        .collect()
}

pub(super) fn key_escape(shell: &mut Shell, owner: SpeechEscapeOwner) -> Vec<String> {
    let effect = KeyEffect::Escape(owner);
    let next = shell.native(NativeEvent::Keys { stamp: 1, effect }, Instant::now());
    assert!(next.is_none(), "a key asks no request of the binding");
    owed(shell)
}

#[test]
fn plain_escape_is_asked_for_while_a_drawing_is_shown_and_its_press_never_dismisses() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    assert_eq!(
        escape_asks(&mut shell),
        [EscapeAsk::Hold],
        "a shown drawing holds Esc"
    );
    assert_eq!(escape_asks(&mut shell), [], "asked once");
    assert_eq!(key_escape(&mut shell, OUTSIDE), Vec::<String>::new());
    assert_eq!(
        controls(&heard),
        [stopped(A, 1)],
        "the first press stops it"
    );
    assert_eq!(key_escape(&mut shell, OUTSIDE), Vec::<String>::new());
    assert_eq!(
        controls(&heard),
        [ControlToBrain::ClearDrawing { scene_ids: vec![A] }],
        "the second clears it"
    );
    shell.drawn();
    assert_eq!(
        escape_asks(&mut shell),
        [EscapeAsk::Release],
        "nothing shown, Esc goes back"
    );
    assert_eq!(key_escape(&mut shell, OUTSIDE), Vec::<String>::new());
    assert_eq!(controls(&heard), [], "a late press does nothing");
}

/// The process now in front, as the platform reports it, and what the brain is then told.
fn in_front(
    shell: &mut Shell,
    heard: &Receiver<ControlToBrain>,
    process: u32,
) -> Vec<ControlToBrain> {
    seen_in_front(shell, heard, process, Instant::now())
}

/// [`in_front`], as the platform saw it at `at` and the pump reached it now.
fn seen_in_front(
    shell: &mut Shell,
    heard: &Receiver<ControlToBrain>,
    process: u32,
    at: Instant,
) -> Vec<ControlToBrain> {
    let next = shell.native(NativeEvent::Front(process, at), Instant::now());
    assert!(next.is_none(), "a switch asks no request of the binding");
    controls(heard)
}

const EDITOR: u32 = u32::MAX - 1;
const BROWSER: u32 = u32::MAX;

#[test]
fn an_ordinary_erase_receipt_leaves_the_drawing_on_screen() {
    use kumochi_protocol::message::EraseState;

    let jobs = Jobs::default();
    let (mut shell, _, _stage) = presented(&jobs);
    shell.chat.runs_mut().profile_opened(1);
    shell.apply(LinkEvent::ProfileErase {
        generation: 1,
        request: None,
        state: EraseState::Complete {
            remote_confirmed: true,
            others: 2,
        },
        maintenance: false,
    });
    assert!(shell.chat.runs().erase_notice().is_some());
    assert_eq!(shell.drive(|driver| driver.presenter().drawn()), Some(true));
}

#[test]
fn another_app_in_front_takes_the_drawing_down_once_and_our_own_window_never_does() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    let drawn = |shell: &mut Shell| {
        shell
            .drive(|driver| driver.presenter().drawn())
            .expect("the drawing owner")
    };
    // The first report is the app the drawing is shown over; our own window comes and goes.
    for process in [EDITOR, std::process::id(), 0, EDITOR] {
        assert_eq!(in_front(&mut shell, &heard, process), [], "{process}");
        assert!(drawn(&mut shell), "{process}");
    }
    assert_eq!(in_front(&mut shell, &heard, std::process::id()), []);
    {
        use kumochi_protocol::message::{GestureId, ThreadId};
        use kumochi_shell_core::runs::ScreenTarget;

        let mut runs = shell.chat.runs_mut();
        runs.settings(ThreadId(1));
        runs.begin_screen_hold(GestureId(1), 0, ScreenTarget::Unsettled, None)
            .expect("hold");
    }
    assert_eq!(
        in_front(&mut shell, &heard, BROWSER),
        [ControlToBrain::ClearScenes { scene_ids: vec![A] }]
    );
    shell.drawn();
    assert!(shell.chat.runs().working());
    assert_eq!(shell.chat.runs_mut().take_hold_cancel(), None);
    assert!(!drawn(&mut shell));
    assert_eq!(in_front(&mut shell, &heard, BROWSER), [], "told twice");
    assert_eq!(in_front(&mut shell, &heard, EDITOR), [], "nothing is shown");
}

#[test]
fn an_app_switch_before_a_drawing_shows_is_the_app_it_is_shown_over() {
    let jobs = Jobs::default();
    let (mut shell, heard, stage) = escapable(&jobs);
    for process in [EDITOR, BROWSER, std::process::id()] {
        assert_eq!(in_front(&mut shell, &heard, process), []);
    }
    drawing_alone(&mut shell);
    show(&mut shell, &jobs, &stage);
    drop(controls(&heard));
    assert_eq!(in_front(&mut shell, &heard, BROWSER), [], "back to it");
    assert_eq!(
        in_front(&mut shell, &heard, EDITOR),
        [ControlToBrain::ClearScenes { scene_ids: vec![A] }]
    );
}

#[test]
fn an_app_switch_during_an_answer_takes_its_drawings_and_leaves_it_running() {
    let jobs = Jobs::default();
    let (mut shell, _pair, heard, stage, host) = drawing_with_a_pending_second_scene(&jobs);
    assert_eq!(in_front(&mut shell, &heard, EDITOR), []);
    assert_eq!(
        in_front(&mut shell, &heard, BROWSER),
        [ControlToBrain::ClearScenes { scene_ids: vec![A] }],
        "no Stop, and B hasn't shown yet"
    );
    assert!(shell.chat.runs().working());
    let shown_over_the_browser = ControlToBrain::StepShown {
        run: RUN,
        scene: B,
        index: 0,
    };
    shell.drawn();
    retired(&mut shell, &stage, host);
    prepare(&mut shell, &jobs);
    shell.drawn();
    let [(host, request)] = opens(&stage)[..] else {
        panic!("B opens a host of its own");
    };
    shell.stage(stage.opened(host, request));
    shell.drawn();
    while let Some(event) = stage.answer(Outcome::Presented, None) {
        shell.stage(event);
        shell.drawn();
    }
    assert!(controls(&heard).contains(&shown_over_the_browser));
    assert_eq!(
        in_front(&mut shell, &heard, EDITOR),
        [ControlToBrain::ClearScenes { scene_ids: vec![B] }],
        "it was shown over the browser"
    );
}

#[test]
fn an_app_switch_before_the_first_paint_leaves_the_drawing_to_show_over_the_new_app() {
    let jobs = Jobs::default();
    let (mut shell, heard, stage) = escapable(&jobs);
    assert_eq!(in_front(&mut shell, &heard, EDITOR), []);
    drawing_alone(&mut shell);
    prepare(&mut shell, &jobs);
    shell.drawn();
    let [(host, request)] = opens(&stage)[..] else {
        panic!("the prepared step opens the host once");
    };
    shell.stage(stage.opened(host, request));
    shell.drawn();
    drop(controls(&heard));
    // Its first paint is out, unanswered.
    assert_eq!(in_front(&mut shell, &heard, BROWSER), []);
    while let Some(event) = stage.answer(Outcome::Presented, None) {
        shell.stage(event);
        shell.drawn();
    }
    assert_eq!(
        controls(&heard),
        [ControlToBrain::StepShown {
            run: RUN,
            scene: A,
            index: 0
        }]
    );
    assert_eq!(
        in_front(&mut shell, &heard, EDITOR),
        [ControlToBrain::ClearScenes { scene_ids: vec![A] }]
    );
}

/// Both orders of a drawing's first frame and a switch, whichever the pump hears first: only the
/// one presented over the last app goes. Mutations: compare with when the pump heard; don't look
/// again at a receipt.
#[test]
fn a_switch_takes_what_was_presented_before_it_whichever_the_pump_hears_first() {
    use std::cmp::Ordering;

    let orders = [Ordering::Less, Ordering::Equal, Ordering::Greater];
    for (switch, frame_first) in orders.into_iter().flat_map(|o| [(o, true), (o, false)]) {
        let case = format!("switch to frame: {switch:?}, frame heard first: {frame_first}");
        let presented_first = switch != Ordering::Less;
        let jobs = Jobs::default();
        let (mut shell, heard, stage) = escapable(&jobs);
        assert_eq!(in_front(&mut shell, &heard, EDITOR), []);
        drawing_alone(&mut shell);
        first_paint_out(&mut shell, &jobs, &stage);
        drop(controls(&heard));
        let mut frame = stage.answer(Outcome::Presented, None);
        let Some(&StageReport::Frame { at, .. }) = frame.as_ref().map(StageEvent::as_report) else {
            panic!("the first paint");
        };
        let apart = Duration::from_millis(1);
        let seen = match switch {
            Ordering::Less => at.checked_sub(apart).expect("a clock past its start"),
            Ordering::Equal => at,
            Ordering::Greater => at + apart,
        };
        if let Some(frame) = frame.take_if(|_| frame_first) {
            shell.stage(frame);
        }
        let mut told = seen_in_front(&mut shell, &heard, BROWSER, seen);
        if let Some(frame) = frame {
            assert_eq!(told, [], "{case}");
            shell.stage(frame);
            told = controls(&heard);
        }
        shell.drawn();
        let shown = shell.drive(|driver| driver.presenter().drawn());
        assert_eq!(shown, Some(!presented_first), "{case}");
        let mut left = in_front(&mut shell, &heard, EDITOR);
        let clear = ControlToBrain::ClearScenes { scene_ids: vec![A] };
        let step = ControlToBrain::StepShown {
            run: RUN,
            scene: A,
            index: 0,
        };
        let gone = if presented_first {
            &mut told
        } else {
            &mut left
        };
        assert_eq!(gone.pop(), Some(clear), "{case}");
        assert_eq!((told, left), (vec![step], vec![]), "{case}");
    }
}

/// A's clear cuts the frame B first showed in while its receipt is still queued. Mutation: record
/// a first frame only when its receipt still counts.
#[test]
fn a_switch_takes_a_drawing_whose_first_receipt_the_clear_of_another_cut() {
    let jobs = Jobs::default();
    let (mut shell, _pair, heard, stage, _host) = drawing_with_a_pending_second_scene(&jobs);
    assert_eq!(in_front(&mut shell, &heard, EDITOR), []);
    prepare(&mut shell, &jobs);
    shell.drawn();
    let both = stage
        .answer(Outcome::Presented, None)
        .expect("B's first paint, beside A");
    drop(controls(&heard));
    assert_eq!(
        in_front(&mut shell, &heard, BROWSER),
        [ControlToBrain::ClearScenes { scene_ids: vec![A] }]
    );
    shell.drawn();
    shell.stage(both);
    assert_eq!(
        controls(&heard),
        [ControlToBrain::ClearScenes { scene_ids: vec![B] }],
        "the cut voided the receipt, so its step isn't told"
    );
}

/// A second step installed before the first one's receipt starts a new paint, and the drawing was
/// still shown over the last app. Mutation: tie the first frame to the newest step's paint.
#[test]
fn a_switch_takes_a_drawing_whose_next_step_landed_before_its_first_receipt() {
    for presented in [true, false] {
        let jobs = Jobs::default();
        let (mut shell, heard, stage) = escapable(&jobs);
        assert_eq!(in_front(&mut shell, &heard, EDITOR), []);
        shell.apply(drawing_started());
        shell.apply(scene(1, begin(A), 10));
        shell.apply(scene(1, commit_frame(A, 0, rect("a")), 20));
        first_paint_out(&mut shell, &jobs, &stage);
        let outcome = if presented {
            Outcome::Presented
        } else {
            Outcome::Dropped
        };
        let first = stage.answer(outcome, None).expect("the first paint");
        let mut second = rect("b");
        second.start = kumochi_scene::record::Start::Now;
        shell.apply(scene(1, commit_frame(A, 1, second), 20));
        while prepare(&mut shell, &jobs) > 0 {
            shell.drawn();
        }
        let steps = shell.drive(|driver| {
            kumochi_shell_core::presenter::fixture::activated(driver.presenter(), A)
        });
        assert_eq!(steps, Some(2), "the second step is installed");
        shell.stage(first);
        drop(controls(&heard));
        let left = in_front(&mut shell, &heard, BROWSER);
        assert_eq!(left.len(), usize::from(presented), "presented: {presented}");
    }
}

/// The host opened for A's one prepared step, with its first paint submitted and unanswered.
fn first_paint_out(shell: &mut Shell, jobs: &Jobs, stage: &fixture::Stage) {
    prepare(shell, jobs);
    shell.drawn();
    let [(host, request)] = opens(stage)[..] else {
        panic!("the prepared step opens the host once");
    };
    shell.stage(stage.opened(host, request));
    shell.drawn();
}

#[test]
fn plain_escape_needs_only_its_own_role_and_outlives_the_hold_chord() {
    let jobs = Jobs::default();
    let report = Report::wired(&[Role::Surfaces, Role::Escape]);
    let (mut shell, heard, _stage) = presented_with(&jobs, report);
    assert_eq!(
        escape_asks(&mut shell),
        [EscapeAsk::Hold],
        "with no keys, a shown drawing still holds plain Esc"
    );
    let effect = KeyEffect::OpenInput;
    shell.native(NativeEvent::Keys { stamp: 1, effect }, Instant::now());
    assert_eq!(
        owed(&mut shell),
        Vec::<String>::new(),
        "the double tap stays failed"
    );
    key_escape(&mut shell, OUTSIDE);
    assert_eq!(
        controls(&heard),
        [stopped(A, 1)],
        "the press stops the drawing"
    );
    let newer = KeyEffect::EscapeRefused(false);
    shell.native(
        NativeEvent::Keys {
            stamp: 2,
            effect: newer,
        },
        Instant::now(),
    );
    let effect = KeyEffect::OpenInput;
    shell.native(NativeEvent::Keys { stamp: 2, effect }, Instant::now());
    assert_eq!(
        owed(&mut shell),
        Vec::<String>::new(),
        "newer keys don't revive the chord"
    );
}

/// What the pump does with plain Esc's own lease telling `effect`, as the Mac's pointer tells it.
fn leased(shell: &mut Shell, effect: KeyEffect) -> Vec<String> {
    let next = shell.native(NativeEvent::PlainEscape(effect), Instant::now());
    assert!(next.is_none(), "plain Esc asks no request of the binding");
    owed(shell)
}

/// A lost chord, here a `Keys` role not wired, leaves plain Esc's own lease working. Mutation:
/// fail plain Esc's effects with the chord.
#[test]
fn a_lost_chord_leaves_the_leases_plain_escape_stopping_and_clearing_a_drawing() {
    let jobs = Jobs::default();
    let report = Report::wired(&[Role::Surfaces, Role::Escape, Role::Drawing]);
    let (mut shell, heard, _stage) = presented_with(&jobs, report);
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    assert_eq!(
        leased(&mut shell, KeyEffect::Escape(OUTSIDE)),
        Vec::<String>::new()
    );
    assert_eq!(controls(&heard), [stopped(A, 1)], "the press stops it");
    assert_eq!(
        leased(&mut shell, KeyEffect::Escape(OUTSIDE)),
        Vec::<String>::new()
    );
    assert_eq!(
        controls(&heard),
        [ControlToBrain::ClearDrawing { scene_ids: vec![A] }],
        "the second clears it"
    );
}

/// The lease's plain Esc is no keys' effect, so newer keys never make its press stale. Mutation:
/// hand the lease's effects to the keys at stamp 0.
#[test]
fn newer_keys_leave_the_leases_plain_escape_current() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    let newer = KeyEffect::Ended(kumochi_protocol::message::GestureId(9));
    shell.native(
        NativeEvent::Keys {
            stamp: 5,
            effect: newer,
        },
        Instant::now(),
    );
    leased(&mut shell, KeyEffect::Escape(OUTSIDE));
    assert_eq!(controls(&heard), [stopped(A, 1)], "the press stops it");
}

/// The keys lost with the plain Esc they register fail the lease's too. Mutation: let the lease's
/// effects past a failed plain Esc.
#[test]
fn a_failed_plain_escape_ignores_its_leases_press() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    shell.native(NativeEvent::KeysLost(KeysLoss::Failed), Instant::now());
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Release]);
    leased(&mut shell, KeyEffect::Escape(OUTSIDE));
    assert_eq!(controls(&heard), [], "the press does nothing");
}

/// With the keys failed and plain Esc refused, which only the Mac reaches, the peek says the
/// shortcut failed first, destructive, and offers Esc's Stop below it. Mutation: let Esc's control
/// keep the shortcut's second line.
#[test]
fn failed_keys_and_a_refused_plain_escape_put_the_shortcut_first_and_stop_below() {
    let jobs = Jobs::default();
    let report = Report::wired(&[Role::Surfaces, Role::Escape, Role::Drawing, Role::Keys]);
    let (mut shell, _heard, _stage) = presented_with(&jobs, report);
    shell.plain_escape.source = EscapeSource::Own;
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    shell.native(NativeEvent::KeysLost(KeysLoss::Failed), Instant::now());
    shell.native(
        NativeEvent::PlainEscape(KeyEffect::EscapeRefused(true)),
        Instant::now(),
    );
    let copy = shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::PeekCopy(copy)) => Some(copy),
            _ => None,
        })
        .next_back()
        .expect("the refusal changes the peek");
    assert_eq!(
        (
            copy.first.as_str(),
            copy.second.as_str(),
            copy.action,
            copy.destructive
        ),
        (
            "Kumochi can’t hear your shortcut.",
            "Stop",
            Some(Action::Escape(Escape::Stop, 1)),
            true
        )
    );
}

/// Where plain Esc is a lease of its own (the Mac's pointer), neither newer keys nor lost keys
/// touch it: the refusal stays on the peek and the lease's presses still stop and clear the
/// drawing. Mutations: let newer keys clear the refusal; let lost keys fail plain Esc.
#[test]
fn a_lost_chord_and_newer_keys_leave_the_own_plain_escape_lease_working() {
    let jobs = Jobs::default();
    let report = Report::wired(&[Role::Surfaces, Role::Escape, Role::Drawing, Role::Keys]);
    let (mut shell, heard, _stage) = presented_with(&jobs, report);
    shell.plain_escape.source = EscapeSource::Own;
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    shell.native(
        NativeEvent::PlainEscape(KeyEffect::EscapeRefused(true)),
        Instant::now(),
    );
    assert_eq!(
        peek_button(&mut shell),
        Some(("Stop".into(), Some(Action::Escape(Escape::Stop, 1)))),
        "the refusal puts Esc's Stop on the peek"
    );
    let newer = KeyEffect::Ended(kumochi_protocol::message::GestureId(9));
    shell.native(
        NativeEvent::Keys {
            stamp: 2,
            effect: newer,
        },
        Instant::now(),
    );
    shell.native(NativeEvent::KeysLost(KeysLoss::Failed), Instant::now());
    assert_eq!(
        shell.escape_control(Instant::now()),
        Some((Escape::Stop, 1)),
        "the lease's refusal stays shown"
    );
    assert_eq!(escape_asks(&mut shell), [], "the hold stays asked");
    leased(&mut shell, KeyEffect::Escape(OUTSIDE));
    assert_eq!(controls(&heard), [stopped(A, 1)], "the press stops it");
    leased(&mut shell, KeyEffect::Escape(OUTSIDE));
    assert_eq!(
        controls(&heard),
        [ControlToBrain::ClearDrawing { scene_ids: vec![A] }],
        "the second clears it"
    );
}

#[test]
fn without_its_role_plain_escape_is_never_asked_while_the_keys_still_work() {
    let jobs = Jobs::default();
    let report = Report::wired(&[Role::Surfaces, Role::Keys]);
    let (mut shell, heard, _stage) = presented_with(&jobs, report);
    assert_eq!(escape_asks(&mut shell), [], "no plain Esc to hold");
    key_escape(&mut shell, OUTSIDE);
    assert_eq!(controls(&heard), [], "a press nothing held does nothing");
    let effect = KeyEffect::OpenInput;
    shell.native(NativeEvent::Keys { stamp: 1, effect }, Instant::now());
    assert_eq!(
        owed(&mut shell),
        ["Open { opening: 1, position: Center }"],
        "the double tap still opens the panel"
    );
    let newer = KeyEffect::Ended(kumochi_protocol::message::GestureId(9));
    shell.native(
        NativeEvent::Keys {
            stamp: 2,
            effect: newer,
        },
        Instant::now(),
    );
    assert_eq!(
        escape_asks(&mut shell),
        [],
        "newer keys don't wire plain Esc"
    );
}

#[test]
fn lost_keys_lose_plain_escape_too() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    shell.native(NativeEvent::KeysLost(KeysLoss::Failed), Instant::now());
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Release], "given back");
    key_escape(&mut shell, OUTSIDE);
    assert_eq!(controls(&heard), [], "a late press does nothing");
}

#[test]
fn plain_escape_from_the_typing_panel_in_front_is_the_panel_s_own() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    open(&mut shell);
    active(&mut shell, 1);
    drop(controls(&heard));
    assert_eq!(key_escape(&mut shell, PANEL), Vec::<String>::new());
    assert_eq!(controls(&heard), [stopped(A, 1)]);
    assert_eq!(key_escape(&mut shell, PANEL), Vec::<String>::new());
    assert_eq!(
        controls(&heard),
        [ControlToBrain::ClearDrawing { scene_ids: vec![A] }]
    );
    shell.drawn();
    assert_eq!(
        key_escape(&mut shell, OUTSIDE),
        Vec::<String>::new(),
        "from outside the panel, nothing left to stop or clear: ignored"
    );
    assert_eq!(
        key_escape(&mut shell, PANEL),
        ["Hide { opening: 1, restore: true }"],
        "the panel in front dismisses last"
    );
}

/// The peek's second line and its button, as the newest copy the pump owes posts them.
fn peek_button(shell: &mut Shell) -> Option<(String, Option<Action>)> {
    peek_copy(shell).map(|copy| (copy.second, copy.action))
}

fn peek_copy(shell: &mut Shell) -> Option<PeekCopy> {
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::PeekCopy(copy)) => Some(copy),
            _ => None,
        })
        .next_back()
}

/// Whether Windows refused the drawing's Esc, as the keys tell it, and the peek's button after.
fn refused(shell: &mut Shell, effect: KeyEffect) -> Option<(String, Option<Action>)> {
    shell.native(NativeEvent::Keys { stamp: 1, effect }, Instant::now());
    peek_button(shell)
}

#[test]
fn a_refused_plain_escape_puts_esc_on_the_peek_until_its_presses_end_the_drawing() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    let [stop, clear] = [Escape::Stop, Escape::Clear];
    assert_eq!(
        refused(&mut shell, KeyEffect::EscapeRefused(true)),
        Some(("Stop".to_owned(), Some(Action::Escape(stop, 1)))),
        "Windows refused the drawing's Esc, so the peek offers its stop"
    );
    let now = Instant::now();
    let press = |shell: &mut Shell, shown, pair| {
        let next = shell.native(NativeEvent::Picked(Pick::Escape(shown, pair)), now);
        assert!(next.is_none(), "a press asks no request of the binding");
    };
    press(&mut shell, stop, 2);
    assert_eq!(
        controls(&heard),
        [],
        "another connection's Stop does nothing"
    );
    press(&mut shell, stop, 1);
    assert_eq!(controls(&heard), [stopped(A, 1)], "the press stops it");
    assert_eq!(
        peek_button(&mut shell),
        Some(("Clear".to_owned(), Some(Action::Escape(clear, 1))))
    );
    press(&mut shell, stop, 1);
    assert_eq!(
        controls(&heard),
        [],
        "a Stop pressed before it became Clear clears nothing"
    );
    press(&mut shell, clear, 2);
    assert_eq!(
        controls(&heard),
        [ControlToBrain::ClearDrawing { scene_ids: vec![A] }],
        "a drawing outlives its connection, so any connection's Clear clears it"
    );
    shell.drawn();
    shell.native(NativeEvent::Tick, now);
    let gone = peek_button(&mut shell).expect("the peek changes");
    assert_eq!(gone.1, None, "nothing left to stop or clear");
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Release]);
    press(&mut shell, clear, 1);
    assert_eq!(controls(&heard), [], "a late press does nothing");
}

#[test]
fn peek_stop_does_not_stop_a_run_for_stale_speech() {
    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = escapable(&jobs);
    speaking_run(&mut shell);
    assert_eq!(
        refused(&mut shell, KeyEffect::EscapeRefused(true)),
        Some(("Stop".to_owned(), Some(Action::Escape(Escape::Stop, 1))))
    );
    shell.session.as_ref().expect("the speech pair").close();

    shell.native(
        NativeEvent::Picked(Pick::Escape(Escape::Stop, 1)),
        Instant::now(),
    );
    assert_eq!(shell.chat.runs().stoppable(), Some(RUN));
}

#[test]
fn peek_stop_cannot_become_clear_at_speech_expiry() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    key_escape(&mut shell, OUTSIDE);
    assert_eq!(controls(&heard), [stopped(A, 1)]);
    refused(&mut shell, KeyEffect::EscapeRefused(true));
    let until = Instant::now();
    let before = until
        .checked_sub(Duration::from_millis(1))
        .expect("one millisecond before the lease ends");
    let press = |shell: &mut Shell, now| {
        shell.speech.lease = Some((1, RUN, until));
        shell.native(NativeEvent::Picked(Pick::Escape(Escape::Stop, 1)), now);
        controls(&heard)
    };

    assert_eq!(
        press(&mut shell, before),
        [],
        "a valid speech Stop does not clear the idle drawing"
    );
    assert_eq!(
        press(&mut shell, until),
        [],
        "at expiry the old Stop pick does not match Clear"
    );
    shell.native(NativeEvent::Picked(Pick::Escape(Escape::Clear, 1)), until);
    assert_eq!(
        controls(&heard),
        [ControlToBrain::ClearDrawing { scene_ids: vec![A] }]
    );
}

/// The tray menu a right-click on the icon asks for, and its ticket.
fn tray_menu(shell: &mut Shell) -> (tray::Ticket, Option<Escape>) {
    shell.native(
        NativeEvent::TrayMenu(crate::platform::test_tray_anchor([0, 0])),
        Instant::now(),
    );
    let asks: Vec<_> = shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Tray(tray::Ask::Menu(ticket, _, shows))) => {
                Some((ticket, shows.escape.map(|(shown, _)| shown)))
            }
            _ => None,
        })
        .collect();
    let [menu] = asks[..] else {
        panic!("one right-click asks one menu");
    };
    menu
}

#[test]
fn the_tray_menu_mirrors_the_peeks_esc_control_and_its_pick_stops_the_drawing() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    let (ticket, escape) = tray_menu(&mut shell);
    assert_eq!(escape, None, "Esc is held, so the menu has no Stop");
    shell.native(
        NativeEvent::Tray(tray::Reply::MenuClosed(ticket, None)),
        Instant::now(),
    );
    refused(&mut shell, KeyEffect::EscapeRefused(true));
    let (ticket, escape) = tray_menu(&mut shell);
    assert_eq!(
        escape,
        Some(Escape::Stop),
        "the menu offers the peek's stop"
    );
    let pick = Some(Pick::Escape(Escape::Stop, 1));
    shell.native(
        NativeEvent::Tray(tray::Reply::MenuClosed(ticket, pick)),
        Instant::now(),
    );
    assert_eq!(controls(&heard), [stopped(A, 1)], "the pick stops it");
}

/// The Esc action of the peek's newest copy and the tray menu's Esc, each picked after.
fn offered(shell: &mut Shell, now: Instant) -> (Option<Action>, Option<Escape>) {
    shell.native(NativeEvent::Tick, now);
    let peek = peek_button(shell).and_then(|(_, action)| action);
    let (ticket, tray) = tray_menu(shell);
    let pick = Some(Pick::Escape(Escape::Stop, 1));
    shell.native(
        NativeEvent::Tray(tray::Reply::MenuClosed(ticket, pick)),
        now,
    );
    shell.native(NativeEvent::Picked(Pick::Escape(Escape::Stop, 1)), now);
    (peek, tray)
}

/// A presented drawing whose plain Esc Windows refused, with voice ready and hold-to-talk on.
fn refused_with_voice(jobs: &Jobs) -> (Shell, Receiver<ControlToBrain>) {
    let (mut shell, heard, _stage) = presented(jobs);
    assert_eq!(
        refused(&mut shell, KeyEffect::EscapeRefused(true)).map(|button| button.1),
        Some(Some(Action::Escape(Escape::Stop, 1))),
        "the peek offers the drawing's stop"
    );
    shell.link.output().begin_quiet(1);
    shell.voice_models = kumochi_shell_core::settings::VoiceModels::BOTH;
    let ready = kumochi_protocol::message::PartState::Ready;
    let view = kumochi_protocol::message::VoiceView {
        speech_input: ready,
        spoken_replies: ready,
        multilingual: None,
        gpu: None,
    };
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view,
    });
    let center = kumochi_protocol::message::DockPosition::Center;
    shell.apply(super::tests::settings_at(1, center));
    (shell, heard)
}

/// A pending hold takes Esc before the drawing, so neither the peek nor the tray menu offers Esc's
/// stop while it lasts, a stale pick of it leaves the hold alone, and the stop comes back once the
/// hold's own Esc ends it. Mutation: let the control ignore a pending hold.
#[test]
fn a_pending_hold_takes_esc_before_the_peeks_control() {
    use super::hold::tests::{recognize, warm};
    let jobs = Jobs::default();
    let (mut shell, heard) = refused_with_voice(&jobs);
    let now = Instant::now();
    let gesture = kumochi_protocol::message::GestureId(1);
    warm(&mut shell, gesture, now);
    recognize(&mut shell, gesture, None, now);
    assert_eq!(
        shell.hold.state.escape_owner(),
        Some(gesture),
        "the hold is pending"
    );
    drop(controls(&heard));
    assert_eq!(
        offered(&mut shell, now),
        (None, None),
        "the hold takes Esc first"
    );
    assert_eq!(
        shell.hold.state.escape_owner(),
        Some(gesture),
        "a stale pick leaves the hold"
    );
    assert_eq!(controls(&heard), [], "and tells the brain nothing");
    let press = NativeEvent::PlainEscape(KeyEffect::Escape(OUTSIDE));
    assert!(shell.native(press, now).is_none());
    assert_eq!(
        shell.hold.state.escape_owner(),
        None,
        "Esc cancels the hold"
    );
    drop(controls(&heard));
    let stop = Some(Action::Escape(Escape::Stop, 1));
    assert_eq!(offered(&mut shell, now), (stop, Some(Escape::Stop)));
    assert_eq!(
        controls(&heard),
        [stopped(A, 1)],
        "and its pick stops the drawing"
    );
}

/// The Esc that ends a hold does nothing else, with its keys still down or already let go, and the
/// next one stops the drawing. Let go, its keys tell the press as plain Esc before the hold's end.
/// Mutation: give a press to the drawing while a hold is pending.
#[test]
fn the_esc_that_ends_a_hold_leaves_the_drawing_for_the_next_one() {
    use super::hold::tests::{recognize, sent, warm};
    let gesture = kumochi_protocol::message::GestureId(1);
    for let_go in [false, true] {
        let jobs = Jobs::default();
        let (mut shell, heard) = refused_with_voice(&jobs);
        let now = Instant::now();
        if let_go {
            sent(&mut shell);
        } else {
            warm(&mut shell, gesture, now);
            recognize(&mut shell, gesture, None, now);
        }
        assert_eq!(shell.hold.state.escape_owner(), Some(gesture));
        drop(controls(&heard));
        if let_go {
            key_escape(&mut shell, OUTSIDE);
        }
        let stamp = kumochi_shell_core::voice::Stamp {
            target: (None, 0),
            session: 1,
            choice: shell.link.choice_revision(),
        };
        let key = HoldKey::End {
            gesture,
            reason: HoldEnd::Cancelled,
            released_at: now,
            qpc: 4,
            pointer: None,
            display: None,
            held: kumochi_shell_core::input::TalkHeld::default(),
            continuous: false,
        };
        shell.native(NativeEvent::Hold { stamp, key }, now);
        assert_eq!(shell.hold.state.escape_owner(), None, "let go {let_go}");
        let mut hold_s = vec![ControlToBrain::GestureCancel { gesture }];
        if !let_go {
            hold_s.push(ControlToBrain::VoiceHoldStopped { gesture });
        }
        assert_eq!(
            controls(&heard),
            hold_s,
            "let go {let_go}: the hold's own end and nothing else"
        );
        key_escape(&mut shell, OUTSIDE);
        assert_eq!(controls(&heard), [stopped(A, 1)], "let go {let_go}");
    }
}

/// A question let go with a drawing on screen: Esc, or the peek's Stop where plain Esc is refused,
/// ends only the question, and Esc stays held for the drawing, which the next press stops. Mutation:
/// let the Stop that ends a question go on to what moves.
#[test]
fn ending_a_waiting_question_leaves_the_drawing_and_its_esc() {
    use super::hold::tests::{gesture_cancels, sent};
    let gesture = kumochi_protocol::message::GestureId(1);
    let stop = || NativeEvent::Picked(Pick::Escape(Escape::Stop, 1));
    // The view marks the holds a Stop covers before it posts the press.
    for (esc, marked) in [(true, false), (false, true), (false, false)] {
        let case = format!("esc {esc}, marked {marked}");
        let jobs = Jobs::default();
        let (mut shell, heard) = refused_with_voice(&jobs);
        shell.link.set_recorded_generation(1);
        sent(&mut shell);
        assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold], "{case}");
        drop(controls(&heard));
        let now = Instant::now();
        if esc {
            key_escape(&mut shell, OUTSIDE);
        } else {
            assert_eq!(shell.escape_control(now), Some((Escape::Stop, 1)), "{case}");
            if marked {
                shell.link.input_fence().stop_holds(1);
            }
            shell.native(stop(), now);
        }
        assert_eq!(gesture_cancels(&heard), [gesture], "{case}");
        assert!(!shell.hold_takes_escape(), "{case}");
        assert_eq!(escape_asks(&mut shell), [], "{case}: the drawing keeps Esc");
        shell.native(stop(), now);
        assert_eq!(controls(&heard), [stopped(A, 1)], "{case}: the next press");
    }
}

/// A Stop pressed on the peek after a hold was recognized, but before the peek could show it, ends
/// that hold and then stops the drawing it was pressed for: a hold that listens, and one that waits
/// for the speech it cut, whose fully written answer goes on drawing. Mutation: leave the hold in the
/// way of the pick.
#[test]
fn a_peek_stop_ends_the_hold_it_marked_and_the_drawing() {
    use kumochi_protocol::message::GestureId;
    use kumochi_shell_core::link::output::{ActiveRun, PairForTests, TurnBlock};

    use super::hold::tests::{key, recognize, warm};
    let hold = GestureId(1);
    for waits in [false, true] {
        let jobs = Jobs::default();
        let (mut shell, heard) = refused_with_voice(&jobs);
        let now = Instant::now();
        if waits {
            shell.apply(LinkEvent::Data {
                generation: 1,
                message: DataToShell::ReplyWritten { run: RUN },
                bytes: 2,
            });
            let pair = PairForTests {
                session: 1,
                block: TurnBlock::Speech,
                active: Some(ActiveRun::Live(RUN)),
                ready: false,
                turns: false,
            };
            (shell.link.output()).speech_for_tests(|speech| speech.pair = Some(pair));
            let recognized = HoldKey::Recognized {
                gesture: hold,
                released_at: Arc::default(),
                generation: shell.link.microphone_gate().arm(hold),
                qpc: 2,
                checked: None,
                cut: Some((RUN, true, None)),
                pointer: None,
            };
            key(&mut shell, recognized, now);
            assert_eq!(shell.hold_waiting(1), Some(hold));
        } else {
            warm(&mut shell, hold, now);
            recognize(&mut shell, hold, None, now);
            assert_eq!(shell.hold.state.escape_owner(), Some(hold));
        }
        drop(controls(&heard));

        shell.link.set_recorded_generation(1);
        shell.link.input_fence().stop_holds(1);
        shell.native(NativeEvent::Picked(Pick::Escape(Escape::Stop, 1)), now);
        assert!(!shell.hold_takes_escape(), "waits {waits}: the hold ended");
        let told = controls(&heard);
        assert!(told.contains(&stopped(A, 1)), "waits {waits}: {told:?}");
    }
}

#[test]
fn keys_that_cannot_hold_escape_put_esc_on_the_peek_too() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Hold]);
    shell.native(NativeEvent::KeysLost(KeysLoss::Failed), Instant::now());
    let copy = peek_copy(&mut shell).expect("the lost keys' copy");
    let failed = catalog().with_app(kumochi_shell_core::strings::Text::PeekShortcutFailed);
    assert_eq!(
        (copy.first, copy.destructive),
        (failed, true),
        "the failure keeps the first line"
    );
    assert_eq!(
        copy.action,
        Some(Action::Escape(Escape::Stop, 1)),
        "nothing holds the drawing's Esc, so the peek offers its stop"
    );
    assert_eq!(escape_asks(&mut shell), [EscapeAsk::Release]);
    let press = NativeEvent::Picked(Pick::Escape(Escape::Stop, 1));
    assert!(shell.native(press, Instant::now()).is_none());
    assert_eq!(controls(&heard), [stopped(A, 1)], "the press stops it");
}

#[test]
fn an_unwired_escape_role_puts_esc_on_the_peek_and_never_asks_a_hold() {
    let jobs = Jobs::default();
    let report = Report::wired(&[Role::Surfaces, Role::Keys]);
    let (mut shell, heard, _stage) = presented_with(&jobs, report);
    assert_eq!(
        escape_asks(&mut shell),
        Vec::<EscapeAsk>::new(),
        "nothing can hold it"
    );
    shell.native(NativeEvent::Tick, Instant::now());
    let (_, action) = peek_button(&mut shell).expect("the drawing's copy");
    assert_eq!(action, Some(Action::Escape(Escape::Stop, 1)));
    let press = NativeEvent::Picked(Pick::Escape(Escape::Stop, 1));
    assert!(shell.native(press, Instant::now()).is_none());
    assert_eq!(controls(&heard), [stopped(A, 1)], "the press stops it");
}

#[test]
fn a_tray_pick_the_peek_no_longer_shows_does_nothing() {
    let jobs = Jobs::default();
    let (mut shell, heard, _stage) = presented(&jobs);
    refused(&mut shell, KeyEffect::EscapeRefused(true));
    let (ticket, escape) = tray_menu(&mut shell);
    assert_eq!(escape, Some(Escape::Stop));
    refused(&mut shell, KeyEffect::EscapeRefused(false));
    let pick = Some(Pick::Escape(Escape::Stop, 1));
    shell.native(
        NativeEvent::Tray(tray::Reply::MenuClosed(ticket, pick)),
        Instant::now(),
    );
    assert_eq!(
        controls(&heard),
        [],
        "Esc is held again, so the stale pick stops nothing"
    );
}

#[test]
fn a_held_escape_newer_keys_or_a_playing_sample_take_the_control_away() {
    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = presented(&jobs);
    let button = |shell: &mut Shell, effect| refused(shell, effect).and_then(|(_, action)| action);
    let shown = Some(Action::Escape(Escape::Stop, 1));
    assert_eq!(button(&mut shell, KeyEffect::EscapeRefused(true)), shown);
    assert_eq!(
        button(&mut shell, KeyEffect::EscapeRefused(false)),
        None,
        "held"
    );
    assert_eq!(button(&mut shell, KeyEffect::EscapeRefused(true)), shown);
    let newer = KeyEffect::Ended(kumochi_protocol::message::GestureId(9));
    shell.native(
        NativeEvent::Keys {
            stamp: 2,
            effect: newer,
        },
        Instant::now(),
    );
    let reset = peek_button(&mut shell).expect("the newer keys' copy");
    assert_eq!(reset.1, None, "newer keys haven't been refused");
    let refused = KeyEffect::EscapeRefused(true);
    shell.native(
        NativeEvent::Keys {
            stamp: 2,
            effect: refused,
        },
        Instant::now(),
    );
    assert_eq!(
        peek_button(&mut shell).and_then(|(_, action)| action),
        shown
    );
    shell.sample_plays();
    shell.native(NativeEvent::Tick, Instant::now());
    let sample = peek_button(&mut shell).expect("the sample's copy");
    assert_eq!(
        sample.1, None,
        "a playing sample would take the press first"
    );
    shell.native(
        NativeEvent::Picked(Pick::Escape(Escape::Stop, 1)),
        Instant::now(),
    );
    assert!(
        !shell.sample_view().stopping,
        "a press not shown stops nothing"
    );
}

/// A connected drawing shell's stage stays cold at rest and through a run's end, and a run's start
/// wakes it, whether it starts thinking or answering. Mutations: warm the stage in
/// `Drawings::new`; drop the wake at a run's start; drop `Answering` from it.
#[test]
fn a_drawing_shell_wakes_its_stage_when_a_run_starts_and_not_before() {
    use kumochi_protocol::message::{Phase, ThreadId};

    let run = |phase| LinkEvent::RunState {
        generation: 1,
        run: RUN,
        thread: ThreadId(1),
        phase,
        error: None,
        origin: None,
    };
    for phase in [Phase::Thinking, Phase::Answering] {
        let jobs = Jobs::default();
        let (mut shell, _heard, stage) = escapable(&jobs);
        let rest = stage.warm();
        let _ = shell.apply(run(Phase::Done));
        let ended = stage.warm();
        let _ = shell.apply(run(phase));
        assert_eq!(
            (rest, ended, stage.warm()),
            (false, false, true),
            "cold until a run starts {phase:?}"
        );
    }
}

/// Opening Chat leaves a drawing shell's stage cold, in the window and in the typing panel: a
/// warm there would hold a second graphics device for a send that may never come. Mutations: wake
/// the stage at the window's admitted `Shown`; wake it at the panel's activation.
#[test]
fn a_drawing_shell_s_stage_stays_cold_when_chat_opens() {
    let jobs = Jobs::default();
    let (mut shell, _heard, stage) = escapable(&jobs);
    let now = Instant::now();
    super::tests::profile(&mut shell, 1);
    shell.surface(SurfaceEvent::OpenWindow(Tab::Chat), now);
    let generation = shell.popout().expect("window requested").generation;
    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    assert!(!stage.warm(), "cold with the window shown");

    let jobs = Jobs::default();
    let (mut shell, _heard, stage) = escapable(&jobs);
    shell.native(NativeEvent::OpenTyping, now);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    assert_eq!(
        (shell.panel().is_some_and(|p| p.activated), stage.warm()),
        (true, false),
        "cold with the field focused"
    );
}

/// Prepares every job asked, inline, and gives back the fills of the rects they prepared.
fn prepared_fills(shell: &mut Shell, jobs: &Jobs) -> Vec<u32> {
    use kumochi_scene::display::Prim;

    let mut fills = Vec::new();
    loop {
        let asked: Vec<_> = jobs.borrow_mut().drain(..).collect();
        if asked.is_empty() {
            return fills;
        }
        for work in asked {
            let done = work(&mut Shaper);
            if let Completion::Prepared { result, .. } = &done
                && let Ok(prepared) = &**result
            {
                let prims = prepared
                    .display
                    .items
                    .iter()
                    .flat_map(|item| item.primitives.iter());
                fills.extend(prims.filter_map(|prim| match prim {
                    Prim::Rect {
                        fill: Some(fill), ..
                    } => Some(fill.rgb.get()),
                    _ => None,
                }));
            }
            let _ = shell.native(NativeEvent::Prepared(Box::new(done)), Instant::now());
        }
    }
}

/// A step that puts one blue rect named `id`.
fn blue(id: &str) -> kumochi_scene::Step {
    kumochi_shell_core::presenter::fixture::step(&format!(
        r#"{{"step":{{"id":"{id}","put":[{{"shape":{{"id":"{id}","kind":"rect","box":[0,0,10,10],"fill":"blue"}}}}]}}}}"#
    ))
}

/// The settings snapshot of generation 1 with `look` saved.
fn saved(look: kumochi_protocol::message::Look) -> LinkEvent {
    let mut settings =
        super::tests::settings_at(1, kumochi_protocol::message::DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut settings else {
        unreachable!("the fixture sends settings")
    };
    view.appearance.look = look;
    settings
}

#[test]
fn the_look_as_shown_reaches_the_next_drawing_s_palette() {
    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = escapable(&jobs);
    shell.apply(drawing_started());
    let _ = shell.apply(scene(1, begin(A), 10));
    system_turns_light();
    let _ = shell.native(
        NativeEvent::Palette(Arc::new(Theme::light())),
        Instant::now(),
    );
    let _ = shell.apply(scene(1, commit_frame(A, 0, blue("a")), 20));
    assert_eq!(
        prepared_fills(&mut shell, &jobs),
        [Theme::default().series[0].get()],
        "the shown drawing keeps its palette"
    );
    let next = SceneId(2);
    let _ = shell.apply(scene(1, begin(next), 10));
    let _ = shell.apply(scene(1, commit_frame(next, 0, blue("b")), 20));
    assert_eq!(
        prepared_fills(&mut shell, &jobs),
        [Theme::light().series[0].get()]
    );
}

#[test]
fn a_saved_look_picks_the_next_drawing_s_palette_before_the_window_shows_it() {
    use kumochi_protocol::message::Look;

    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = escapable(&jobs);
    let _ = shell.apply(saved(Look::Day));
    shell.apply(drawing_started());
    let _ = shell.apply(scene(1, begin(A), 10));
    let _ = shell.apply(scene(1, commit_frame(A, 0, blue("a")), 20));
    assert_eq!(
        prepared_fills(&mut shell, &jobs),
        [Theme::light().series[0].get()],
        "Day, while the window still shows the system's dark"
    );
    let _ = shell.apply(saved(Look::MatchSystem));
    let next = SceneId(2);
    let _ = shell.apply(scene(1, begin(next), 10));
    let _ = shell.apply(scene(1, commit_frame(next, 0, blue("b")), 20));
    assert_eq!(
        prepared_fills(&mut shell, &jobs),
        [Theme::default().series[0].get()],
        "Match system takes the system's dark"
    );
}

#[test]
fn a_gate_preset_s_look_keeps_the_shown_palette_over_a_saved_one() {
    use kumochi_protocol::message::Look;

    let jobs = Jobs::default();
    let (link, _heard) = recording();
    let (painter, _stage) = fixture::painter();
    let mut drawings = Drawings::new(staged(), painter, queued(&jobs), system_dark);
    drawings.hold_shown_look();
    let (mut shell, _) = place(Shell::drawing(link, drawings), Instant::now());
    let (_session, open) = connected(1);
    for event in open {
        let _ = shell.apply(event);
    }
    let _ = shell.native(
        NativeEvent::Palette(Arc::new(Theme::light())),
        Instant::now(),
    );
    let _ = shell.apply(saved(Look::Dusk));
    shell.apply(drawing_started());
    let _ = shell.apply(scene(1, begin(A), 10));
    let _ = shell.apply(scene(1, commit_frame(A, 0, blue("a")), 20));
    assert_eq!(
        prepared_fills(&mut shell, &jobs),
        [Theme::light().series[0].get()],
        "the preset's Day, whatever is saved"
    );
}

#[test]
fn match_system_s_first_drawing_takes_the_system_s_palette_before_the_window_reports_it() {
    system_turns_light();
    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = escapable(&jobs);
    shell.apply(drawing_started());
    let _ = shell.apply(scene(1, begin(A), 10));
    let _ = shell.apply(scene(1, commit_frame(A, 0, blue("a")), 20));
    assert_eq!(
        prepared_fills(&mut shell, &jobs),
        [Theme::light().series[0].get()],
        "a light system, before the window's first report"
    );
}

#[test]
fn a_drawing_begun_with_the_switch_to_match_system_takes_the_system_s_palette() {
    use kumochi_protocol::message::Look;

    let jobs = Jobs::default();
    let (mut shell, _heard, _stage) = escapable(&jobs);
    let _ = shell.apply(saved(Look::Day));
    let _ = shell.native(
        NativeEvent::Palette(Arc::new(Theme::light())),
        Instant::now(),
    );
    let _ = shell.apply(saved(Look::MatchSystem));
    shell.apply(drawing_started());
    let _ = shell.apply(scene(1, begin(A), 10));
    let _ = shell.apply(scene(1, commit_frame(A, 0, blue("a")), 20));
    assert_eq!(
        prepared_fills(&mut shell, &jobs),
        [Theme::default().series[0].get()],
        "the dark system, while the window still shows Day"
    );
}

/// Hold G1 began and was cancelled before the brain named its run, then the brain names `run` for
/// it: the runs fence it with an owed stop.
fn hold_named_late(shell: &mut Shell, run: kumochi_protocol::message::RunId) {
    use kumochi_protocol::message::{GestureId, Phase, RunOrigin, ThreadId};
    use kumochi_shell_core::runs::ScreenTarget;

    {
        let mut runs = shell.chat.runs_mut();
        runs.settings(ThreadId(1));
        let _offer = (runs.begin_screen_hold(GestureId(1), 0, ScreenTarget::Unsettled, None))
            .expect("the hold begins");
        runs.cancel_hold();
    }
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run,
        thread: ThreadId(1),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Hold {
            gesture: GestureId(1),
        }),
    });
}

/// A hold's run named after its hold ended is stopped through the drawings: the scene it already shows is cut with `StopScenes`, never a bare `Stop`. Mutation:
/// tell a hold run's owed stop directly.
#[test]
fn a_late_named_hold_run_s_stop_cuts_the_scene_it_shows() {
    let jobs = Jobs::default();
    let (mut shell, heard, stage) = escapable(&jobs);
    shell.drive(|driver| {
        for frame in [begin(A), commit_frame(A, 0, rect("a"))] {
            let effects = arrive(driver.presenter(), frame, Instant::now());
            owner::scene_effects(driver, effects);
        }
    });
    show(&mut shell, &jobs, &stage);
    drop(controls(&heard));
    hold_named_late(&mut shell, RUN);
    assert_eq!(controls(&heard), [stopped(A, 1)]);
}

/// A scene a stopped hold run begins after its stop is admitted as stopped: nothing of it is
/// prepared or shown. Mutation: admit every scene frame as `Live`.
#[test]
fn a_stopped_hold_run_s_later_scene_is_never_shown() {
    let jobs = Jobs::default();
    let (mut shell, heard, stage) = escapable(&jobs);
    hold_named_late(&mut shell, RUN);
    assert_eq!(
        controls(&heard),
        [ControlToBrain::Stop {
            run: RUN,
            revealed: Vec::new(),
        }],
        "with nothing drawn the run's own stop goes"
    );
    let _ = shell.apply(scene(1, begin(A), 10));
    let _ = shell.apply(scene(1, commit_frame(A, 0, rect("a")), 20));
    prepare(&mut shell, &jobs);
    shell.drawn();
    assert_eq!(
        opens(&stage),
        [],
        "nothing of the stopped run's scene opens a host"
    );
}

/// A released hold left for another task, its run named late beside another run's shown scene:
/// the late run's stop cuts only its own work. Its later commit is admitted once and cancelled back
/// to the brain with nothing prepared after, both its frames are credited, and the shown scene still
/// takes its next step. Mutation: admit every scene frame as `Live`.
#[test]
fn a_retired_hold_s_late_run_is_cancelled_beside_another_run_s_scene() {
    use kumochi_protocol::message::{DockPosition, Phase, RunId, SceneFailure, ThreadId};
    use kumochi_scene::StopCut;

    use super::hold::tests::{leave_for_task, ready_on, released_on};
    use super::tests::settings_at;

    const ANSWER: RunId = RunId(6);
    let now = Instant::now();
    let jobs = Jobs::default();
    let (mut shell, heard, stage) = escapable(&jobs);
    shell.apply(drawing_started());
    shell.apply(scene(1, begin(A), 10));
    shell.apply(scene(1, commit_frame(A, 0, rect("a")), 20));
    show(&mut shell, &jobs, &stage);
    let ready = ready_on((shell, heard), settings_at(1, DockPosition::Center));
    let (mut shell, heard) = released_on(ready, now);
    let pair = shell.session.clone().expect("connected");
    leave_for_task(&mut shell, now);
    drop(controls(&heard));
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: ANSWER,
        thread: ThreadId(1),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Hold {
            gesture: GestureId(1),
        }),
    });
    let stops: Vec<_> = (controls(&heard).into_iter())
        .filter(|sent| {
            matches!(
                sent,
                ControlToBrain::Stop { .. } | ControlToBrain::StopScenes { .. }
            )
        })
        .collect();
    assert_eq!(
        stops,
        [ControlToBrain::Stop {
            run: ANSWER,
            revealed: Vec::new(),
        }],
        "A is another run's, so nothing of it is cut"
    );

    let granted = pair.granted();
    let second = DataToShell::SceneBegin {
        scene: B,
        header: second_scene_header(),
    };
    let _ = shell.apply(scene(1, second, 10));
    let late = DataToShell::SceneStepCommit {
        run: ANSWER,
        scene: B,
        index: 0,
        step: rect("b"),
        speech: None,
    };
    let _ = shell.apply(scene(1, late, 20));
    assert_eq!(
        prepare(&mut shell, &jobs),
        1,
        "the late commit is admitted, and nothing of it is prepared after"
    );
    shell.drawn();
    assert_eq!(
        controls(&heard),
        [ControlToBrain::StepFailed {
            run: ANSWER,
            scene: B,
            index: 0,
            reason: SceneFailure::Cancelled,
            cut: StopCut {
                activated: 0,
                revealed: Bounded::default(),
            },
        }]
    );
    assert_eq!(pair.granted(), granted + 30, "both frames are credited");

    let _ = shell.apply(scene(1, commit_frame(A, 1, rect("a2")), 20));
    assert_eq!(
        prepare(&mut shell, &jobs),
        2,
        "A's next step is admitted and prepared"
    );
    shell.drawn();
    assert_eq!(
        controls(&heard),
        [ControlToBrain::StepReady {
            run: RUN,
            scene: A,
            index: 1,
        }],
        "A still advances"
    );
    assert!(pair.open());
}

/// A drawing seal that ends the pair still gives a thinking hold's words back: the hold's loss
/// reads its target before the chat forgets the pair. Mutation: forget the pair's chat at the seal
/// without the hold's loss.
#[test]
fn a_drawing_seal_still_gives_the_held_words_back() {
    let jobs = Jobs::default();
    let (shell, heard, _stage) = escapable(&jobs);
    let settings = super::tests::settings_at(1, DockPosition::Center);
    let (mut shell, _heard) = super::hold::tests::ready_on((shell, heard), settings);
    super::hold::tests::thinking_in_chat(&mut shell);
    shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::HoldWords {
            gesture: GestureId(1),
            words: "held".into(),
        },
        bytes: 4,
    });
    shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::RunEnd { run: RUN },
        bytes: 5,
    });
    shell.apply(scene(1, begin(A), 10));
    shell.apply(scene(1, commit_frame(A, 0, step(STILL_A)), 20));
    assert!(shell.session.is_none(), "the seal ended the pair");
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let says = shell.hold.failed(Instant::now()).map(|(_, text)| text);
    assert_eq!(says, Some(Text::HoldLostRestored));
}

/// The link closes the pair and wakes the pump while a shown drawing's next step is being prepared,
/// and its loss isn't heard yet. The step's refused control drops the session as a seal does, and
/// gives a released hold's words back the same way, before custody ends the hold. Mutation: count
/// only a sealed pair as lost.
#[test]
fn a_scene_control_refused_on_a_closed_pair_still_gives_the_held_words_back() {
    use super::hold::tests::{ready_on, released_on};

    let jobs = Jobs::default();
    let (mut shell, heard, stage) = escapable(&jobs);
    shell.apply(drawing_started());
    shell.apply(scene(1, begin(A), 10));
    shell.apply(scene(1, commit_frame(A, 0, rect("a")), 20));
    show(&mut shell, &jobs, &stage);
    let settings = super::tests::settings_at(1, DockPosition::Center);
    let ready = ready_on((shell, heard), settings);
    let (mut shell, _heard) = released_on(ready, Instant::now());
    shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::HoldWords {
            gesture: GestureId(1),
            words: "held".into(),
        },
        bytes: 4,
    });
    shell.apply(scene(1, commit_frame(A, 1, rect("a2")), 20));
    shell.session.as_ref().expect("pair 1 is up").close();
    shell.native(NativeEvent::Tick, Instant::now());
    shell.chat_settle(Instant::now());
    prepare(&mut shell, &jobs);
    shell.drawn();
    assert!(shell.session.is_none(), "the refusal dropped the session");
    shell.chat_settle(Instant::now());
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let says = shell.hold.failed(Instant::now()).map(|(_, text)| text);
    assert_eq!(says, Some(Text::HoldLostRestored));
}

#[path = "shell_narration_tests.rs"]
mod narration;
