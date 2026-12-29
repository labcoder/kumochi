//! The pump: one task that takes the link's, the windows' and the drawing stage's events in turn,
//! and settles the shell after each.

use std::cell::Cell;
use std::future::{Future, Pending, poll_fn};
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::task::{Context, Poll};
use std::time::Instant;

use async_channel::{Receiver, RecvError, TryRecvError};
use kumochi_protocol::message::Narration;
use kumochi_render::Event as StageEvent;
use kumochi_shell_core::link::{DrawingText, LinkEvent, LinkHandle, batch};
use kumochi_shell_core::presence::role::Report;
use kumochi_shell_core::presence::surface::{Failure, Outcome};
use kumochi_shell_core::settings::VoiceModels;
use kumochi_shell_core::voice::gates::CutView;

use super::{Act, NativeEvent, Next, Owed, Recovery, Scenes, Shell, WatchAsk, chat, pull};
use crate::drawing::{Drawings, Events};
use crate::platform::backstop::{Backstop, Order};
use crate::platform::{Host as _, Keys as _, Os, Timers};

/// The turns the pump takes in one poll before it returns once, already woken, so the engine polls
/// its other tasks (an answer's waiter, a close press, the quit) before more of a backlog: one for
/// each route, so with two routes a poll takes at most two of the link's 256-event batches, or one
/// and a native event; the drawing's stage route makes it three.
const TURNS: usize = 2;

/// An answer in time as the fixed kind the bind's log line names.
pub(crate) fn answer_kind(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Done => "done",
        Outcome::Failed(Failure::Refused) => "refused",
        Outcome::Failed(Failure::Gone) => "gone",
        Outcome::Failed(Failure::Lost) => "lost",
        Outcome::Failed(Failure::Os) => "os",
    }
}

/// [`serve`] with no native route and no role wired: the link alone, as it ran before the shell
/// had windows of its own.
#[cfg(test)]
pub(crate) async fn pump(
    link: Option<LinkHandle>,
    events: Receiver<LinkEvent>,
    act: impl FnMut(Act),
) {
    let (_, natives) = async_channel::unbounded();
    serve(
        link,
        chat::Chat::default(),
        CutView::default(),
        pull::KumoPull::default(),
        events,
        natives,
        None::<NoDrawing>,
        Report::wired(&[]),
        act,
        |_| {},
    )
    .await;
}

/// The drawing's own route into the pump: the stage thread's events, and the one timer the
/// pump keeps for the drawing's earliest deadline, made by `timer` and dropped when replaced.
pub(crate) struct Stage<T> {
    pub(crate) events: Events,
    pub(crate) timer: T,
}

/// A pump that doesn't draw has no stage route, and so no drawing timer.
pub(super) type NoStage = Stage<fn(Instant) -> Pending<()>>;

/// What the root hands the pump when the shell draws: the drawing owner, its stage route, and the
/// question a Gate draw-timing launch asks once its pair admits turns.
pub(crate) struct Drawing<T> {
    pub(crate) drawings: Drawings,
    pub(crate) stage: Stage<T>,
    pub(crate) fixture: Option<&'static str>,
}

/// A pump that doesn't draw.
#[cfg(test)]
pub(crate) type NoDrawing = Drawing<fn(Instant) -> Pending<()>>;

/// Drains the link's events in order for as long as it sends them, telling `act` what each asks,
/// and the native events beside them, telling `post` what to ask the UI thread and how the bind
/// ended; when both routes have one, each takes its turn, and after `TURNS` it lets the engine run
/// its other tasks. When the link's channel ends the binding retires and the pump asks for quit,
/// whatever the native route holds, unless the shell holds the failed link's recovery: then the
/// pump serves the native route until the quit's retire, or that route's end. Otherwise the native
/// route's end only stops its reads. `link` is
/// `None` when it never started. With `drawing`, the shell draws scenes and its stage route
/// is the pump's third; without it, every scene is refused. `cuts` is what the dock keys read of
/// the pump's hold gates from the UI thread.
#[expect(
    clippy::too_many_arguments,
    reason = "the root hands over each route the pump drains"
)]
pub(crate) async fn serve<F: Future<Output = ()>>(
    link: Option<LinkHandle>,
    chat: chat::Chat,
    cuts: CutView,
    pulls: pull::KumoPull,
    links: Receiver<LinkEvent>,
    natives: Receiver<NativeEvent>,
    drawing: Option<Drawing<impl Fn(Instant) -> F>>,
    report: Report,
    mut act: impl FnMut(Act),
    post: impl FnMut(Next),
) {
    let Some(link) = link else {
        act(Act::Quit);
        return;
    };
    let mut shell = Shell::with_chat(link, chat, cuts);
    shell.pulls = pulls;
    let Some(Drawing {
        drawings,
        stage,
        fixture,
    }) = drawing
    else {
        return run(shell, links, natives, None::<NoStage>, report, act, post).await;
    };
    shell.scenes = Scenes::Drawn(Box::new(drawings));
    shell.fixture = fixture;
    run(shell, links, natives, Some(stage), report, act, post).await;
}

/// [`serve`] on `shell`, with the drawing's stage route as a third route when it has one:
/// then each of the three takes its turn, a turn more per poll, and after every event the pump
/// settles the drawing (its cut, its paint and its one deadline) before the next. When the link
/// ends, the stage's queued events are settled, so their leases are home, and not applied.
pub(crate) async fn run<F: Future<Output = ()>>(
    mut shell: Shell,
    links: Receiver<LinkEvent>,
    natives: Receiver<NativeEvent>,
    stage: Option<Stage<impl Fn(Instant) -> F>>,
    report: Report,
    mut act: impl FnMut(Act),
    mut post: impl FnMut(Next),
) {
    shell.plain_escape.source = Os::PLAIN_ESCAPE;
    if let Some(next) = shell.start(report, Instant::now()) {
        post(Next::Post(next));
    }
    let turns = if stage.is_some() { TURNS + 1 } else { TURNS };
    let (mut events, timer) = stage.map_or((None, None), |stage| {
        (Some(stage.events), Some(stage.timer))
    });
    let mut wake = Wake {
        armed: None,
        fine: None,
        timer: timer.as_ref(),
    };
    let mut due = pin!(None::<F>);
    wake.settle(&mut shell, due.as_mut());
    settle(&mut shell, &mut act, &mut post);
    let mut linked = true;
    let mut natives = Some(natives);
    let mut turn = Route::Link;
    let mut ready = 0;
    loop {
        if shell.recovery == Recovery::Ended {
            break;
        }
        if wake.stale_fine(&shell) {
            wake.settle(&mut shell, due.as_mut());
            settle(&mut shell, &mut act, &mut post);
            continue;
        }
        let heard = heard(
            linked.then_some(&links),
            natives.as_ref(),
            events.as_ref(),
            due.as_mut(),
            turn,
            (&mut ready, turns),
        );
        match heard.await {
            Heard::Link(Ok(first)) => {
                let mut ready = batch(first, &links);
                for event in ready.drain(..) {
                    if let Some(next) = shell.apply(event) {
                        act(next);
                    }
                    wake.settle(&mut shell, due.as_mut());
                    settle(&mut shell, &mut act, &mut post);
                }
                ready.attribute(ready.capacity() * size_of::<LinkEvent>());
                turn = Route::Native;
            }
            Heard::Link(Err(RecvError)) if shell.link_ended() => linked = false,
            Heard::Link(Err(RecvError)) => break,
            Heard::Native(Ok(event)) => {
                if let Some(next) = shell.native(event, Instant::now()) {
                    post(Next::Post(next));
                }
                if let Some(verdict) = shell.decided.take() {
                    post(Next::Bound(verdict));
                }
                if std::mem::take(&mut shell.ended) {
                    post(Next::Destroyed);
                }
                wake.settle(&mut shell, due.as_mut());
                settle(&mut shell, &mut act, &mut post);
                turn = Route::Stage;
            }
            Heard::Native(Err(RecvError)) => {
                natives = None;
                shell.natives_ended();
            }
            Heard::Stage(Ok(event)) => {
                shell.stage(event);
                wake.settle(&mut shell, due.as_mut());
                settle(&mut shell, &mut act, &mut post);
                turn = Route::Link;
            }
            Heard::Stage(Err(RecvError)) => {
                events = None;
                shell.stage_ended();
                wake.settle(&mut shell, due.as_mut());
                settle(&mut shell, &mut act, &mut post);
            }
            Heard::Due => {
                wake.disarm(due.as_mut());
                shell.due(Instant::now());
                wake.settle(&mut shell, due.as_mut());
                settle(&mut shell, &mut act, &mut post);
            }
        }
        if shell.chat.take_change() {
            post(Next::ChatChanged);
        }
    }
    wake.clear(due.as_mut());
    close(shell, events.as_ref(), act, post);
}

/// The pump's last step once the link ended: the stage's queued events settled, the surfaces,
/// the watch and the dock retired, and the open permission attempt released, so the backend stops
/// serving it, before the root hears the shell closed.
fn close(
    mut shell: Shell,
    events: Option<&Events>,
    mut act: impl FnMut(Act),
    mut post: impl FnMut(Next),
) {
    if let Some(events) = events {
        shell.drain(events);
    }
    for hide in shell.close_surfaces().into_iter().flatten() {
        post(hide);
    }
    if let Some(watch) = shell.watch.take() {
        watch.unchanged.lapse();
        post(Next::Watch(WatchAsk::Stop));
    }
    if let Some(next) = shell.retire() {
        post(Next::Post(next));
    }
    for effect in shell.grants_quit() {
        post(Next::Grant(effect));
    }
    if let Some(next) = shell.closed() {
        act(next);
    }
}

/// The drawing's one timer: the deadline it is set for, and how to make one.
struct Wake<'a, T> {
    armed: Option<(Instant, bool)>,
    fine: Option<<Os as Timers>::Fine>,
    timer: Option<&'a T>,
}

impl<T: Fn(Instant) -> F, F: Future<Output = ()>> Wake<'_, T> {
    fn stale_fine(&self, shell: &Shell) -> bool {
        self.armed
            .is_some_and(|(at, fine)| fine && !shell.fine_drawing_wait(at))
    }

    /// Settles the drawing; rearms only when the deadline or its precision changes.
    fn settle(&mut self, shell: &mut Shell, mut due: Pin<&mut Option<F>>) {
        let next = shell.drawn().map(|at| (at, shell.fine_drawing_wait(at)));
        let Some(timer) = self.timer else {
            return;
        };
        let fine = next.is_some_and(|(_, fine)| fine);
        if fine != self.fine.is_some() {
            self.fine = fine.then(Os::fine);
        }
        if next != self.armed {
            self.armed = next;
            due.set(next.map(|(at, _)| timer(at)));
        }
    }

    fn disarm(&mut self, mut due: Pin<&mut Option<F>>) {
        due.set(None);
        self.armed = None;
    }

    fn clear(&mut self, due: Pin<&mut Option<F>>) {
        self.disarm(due);
        self.fine = None;
    }
}

/// Hands the root what the last event owed, in order.
pub(super) fn settle(shell: &mut Shell, act: &mut impl FnMut(Act), post: &mut impl FnMut(Next)) {
    shell.erase_screen();
    let now = Instant::now();
    shell.screen_moved();
    let lapse = shell.exclusion_turn(now);
    shell.tell_lapse(lapse);
    shell.connections_settle(now);
    shell.chat_settle(now);
    shell.screen_moved();
    shell.escape_settle();
    shell.follow_dismissal();
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Act(next) => act(next),
            Owed::Next(next) => post(next),
        }
    }
    shell.screen_settled();
}

/// A route's queued event or its end, as a waiter would hear them; none while it is empty.
fn taken<T>(tried: Result<T, TryRecvError>) -> Option<Result<T, RecvError>> {
    match tried {
        Ok(event) => Some(Ok(event)),
        Err(TryRecvError::Closed) => Some(Err(RecvError)),
        Err(TryRecvError::Empty) => None,
    }
}

enum Heard {
    Link(Result<LinkEvent, RecvError>),
    Native(Result<NativeEvent, RecvError>),
    Stage(Result<StageEvent, RecvError>),
    /// The drawing's timer fired.
    Due,
}

/// Which route goes first when more than one has an event; the others follow in this order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Link,
    Native,
    Stage,
}

impl Route {
    /// This route, then the ones after it in turn.
    fn order(self) -> [Self; 3] {
        match self {
            Self::Link => [Self::Link, Self::Native, Self::Stage],
            Self::Native => [Self::Native, Self::Stage, Self::Link],
            Self::Stage => [Self::Stage, Self::Link, Self::Native],
        }
    }
}

/// The next event of any route, `first`'s polled first and the rest in turn, each once a wake, after
/// the drawing's timer; `natives` and `stage` are `None` once their route has ended or when there is
/// none. `ready` counts the turns taken since the pump last waited: at `turns` this returns once,
/// already woken, before it polls anything.
async fn heard<F: Future<Output = ()>>(
    links: Option<&Receiver<LinkEvent>>,
    natives: Option<&Receiver<NativeEvent>>,
    stage: Option<&Events>,
    mut due: Pin<&mut Option<F>>,
    first: Route,
    (ready, turns): (&mut usize, usize),
) -> Heard {
    let mut link = pin!(links.map(Receiver::recv));
    let mut native = pin!(natives.map(Receiver::recv));
    let mut next = |cx: &mut Context<'_>| {
        if let Some(timer) = due.as_mut().as_pin_mut()
            && timer.poll(cx).is_ready()
        {
            return Poll::Ready(Heard::Due);
        }
        // A queued event is taken without a waiter, so a backlog on one route registers none on
        // the idle others.
        for route in first.order() {
            let queued = match route {
                Route::Link => links
                    .and_then(|links| taken(links.try_recv()))
                    .map(Heard::Link),
                Route::Native => natives
                    .and_then(|natives| taken(natives.try_recv()))
                    .map(Heard::Native),
                Route::Stage => stage
                    .and_then(|stage| taken(stage.try_recv()))
                    .map(Heard::Stage),
            };
            if let Some(heard) = queued {
                return Poll::Ready(heard);
            }
        }
        for route in first.order() {
            let heard = match route {
                Route::Link => match link.as_mut().as_pin_mut() {
                    Some(link) => link.poll(cx).map(Heard::Link),
                    None => Poll::Pending,
                },
                Route::Native => match native.as_mut().as_pin_mut() {
                    Some(native) => native.poll(cx).map(Heard::Native),
                    None => Poll::Pending,
                },
                Route::Stage => match stage {
                    Some(stage) => stage.poll_recv(cx).map(Heard::Stage),
                    None => Poll::Pending,
                },
            };
            if heard.is_ready() {
                return heard;
            }
        }
        Poll::Pending
    };
    poll_fn(|cx| {
        if *ready == turns {
            *ready = 0;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        let heard = next(cx);
        match &heard {
            Poll::Pending => *ready = 0,
            Poll::Ready(
                Heard::Link(Ok(_)) | Heard::Native(Ok(_)) | Heard::Stage(Ok(_)) | Heard::Due,
            ) => *ready += 1,
            Poll::Ready(_) => {}
        }
        heard
    })
    .await
}

/// `answer`'s output if it ends before `due` does, else `None`, with `answer` left to finish:
/// how a wait on another thread sees its deadline. Dropped, it leaves `answer` as it was.
pub(crate) async fn before<T>(
    mut answer: Pin<&mut impl Future<Output = T>>,
    due: impl Future<Output = ()>,
) -> Option<T> {
    let mut due = pin!(due);
    poll_fn(|cx| {
        if let Poll::Ready(output) = answer.as_mut().poll(cx) {
            return Poll::Ready(Some(output));
        }
        due.as_mut().poll(cx).map(|()| None)
    })
    .await
}

/// The quit's wait for the binding's retire, all by one `deadline`: until `settled` ends, as the
/// pump drops its sender once nothing is owed, then until `barrier()` ends, a no-op it queues on
/// the UI thread behind the retire. `settled` is `None` when the pump had already ended. A
/// deadline that ends the first wait skips the second.
pub(crate) async fn retired<B: Future>(
    settled: Option<impl Future>,
    barrier: impl FnOnce() -> B,
    deadline: impl Future<Output = ()>,
) {
    let mut deadline = pin!(deadline);
    if let Some(settled) = settled {
        let settled = pin!(settled);
        if before(settled, deadline.as_mut()).await.is_none() {
            return;
        }
    }
    let _ran = before(pin!(barrier()), deadline.as_mut()).await;
}

/// The drawing owner and the link the root starts beside it, from `drawing`, the owner's start
/// where the platform draws: `start` links, told whether the shell draws. An owner that didn't
/// start leaves no link, so the pump asks the quit before any scene reaches a refusal, whose
/// `SceneFailed` would end a retained scene and its stored copy.
pub(crate) fn linked<D>(
    drawing: Option<std::io::Result<D>>,
    start: impl FnOnce(bool) -> (Option<LinkHandle>, Receiver<LinkEvent>),
) -> (Option<D>, Option<LinkHandle>, Receiver<LinkEvent>) {
    let drawing = match drawing {
        Some(Err(_)) => return (None, None, async_channel::unbounded().1),
        Some(Ok(drawing)) => Some(drawing),
        None => None,
    };
    let (link, events) = start(drawing.is_some());
    (drawing, link, events)
}

/// What a link asks of its pairs: a drawing step waits for its sentence where the host speaks
/// replies and the shell draws. A shell that doesn't draw has no presenter to answer for a step,
/// so its speech would end the pair.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "whether the shell draws, passed in so each case runs on any host"
)]
pub(crate) fn narration(models: VoiceModels, draws: bool) -> Narration {
    if models.spoken_replies && draws {
        Narration::Conducted
    } else {
        Narration::Plain
    }
}

/// Starts the scene dropper, then the backend's link with the ordinary queued speaker, which
/// samples the drawing font on each attempt with `profiles` when the shell draws, and sends none
/// when it doesn't. `None` when either can't start, and the pump asks for quit;
/// nothing then holds the sender, so no clone of it outlives the link.
pub(crate) fn started(
    profiles: Option<impl FnMut(Instant) -> DrawingText + Send + 'static>,
    live_budget: Option<u32>,
) -> (Option<LinkHandle>, Receiver<LinkEvent>) {
    // Unbounded and always drained: a stopped link can't strand the pump behind its own events.
    let (sender, events) = async_channel::unbounded();
    let link = kumochi_scene::deferred::start()
        .and_then(|()| {
            let narration = narration(Os::VOICE_MODELS, profiles.is_some());
            Os::link(sender, narration, live_budget)
        })
        .and_then(|(link, start)| {
            let mut profiles = profiles;
            let sample = move |now| {
                profiles
                    .as_mut()
                    .map_or_else(DrawingText::default, |p| p(now))
            };
            start.spawn(sample).map(|()| link)
        })
        .ok();
    (link, events)
}

/// The one quit: every way out asks it, and only the first ask goes on.
#[derive(Debug)]
pub(crate) struct Quit {
    backstop: Backstop,
    link: Option<LinkHandle>,
    asked: Rc<Cell<bool>>,
}

/// What a begun quit waits for before `NativeShell`'s `quit()`.
#[derive(Debug)]
pub(crate) enum Begun {
    /// `finish_quit` on this link, off the engine thread, since it can take 13 s.
    Finish(LinkHandle),
    /// As `Finish`, for Restart to update: a shell that installs by itself does so after it.
    Update(LinkHandle),
    /// Nothing: quit now.
    Now,
    /// An erase ended the link: no Quit is marked or sent, and the process ends with
    /// `SHELL_EXIT_RESTART` for the fresh shell the brain starts.
    Restart,
}

impl Quit {
    pub(crate) fn new(backstop: Backstop, link: Option<LinkHandle>) -> Self {
        Self {
            backstop,
            link,
            asked: Rc::default(),
        }
    }

    pub(in crate::platform) fn asked(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.asked)
    }

    pub(crate) fn begun(&self) -> bool {
        self.asked.get()
    }

    /// The first ask arms the backstop's grace, then marks Quit on the link; later asks get
    /// `None`.
    pub(crate) fn begin(&self) -> Option<Begun> {
        if self.asked.replace(true) {
            return None;
        }
        // A restart the link already decided wins: no Quit is marked after it.
        if self.link.as_ref().is_some_and(LinkHandle::restarting) {
            self.backstop.restarting(Instant::now());
            return Some(Begun::Restart);
        }
        self.backstop.tell(Order::Quitting(Instant::now()));
        Some(match &self.link {
            Some(link) if link.begin_quit() => Begun::Finish(link.clone()),
            _ => Begun::Now,
        })
    }

    /// [`Self::begin`] for Restart to update, once the brain was told.
    pub(crate) fn update(&self) -> Option<Begun> {
        self.begin().map(|begun| match begun {
            Begun::Finish(link) => Begun::Update(link),
            begun => begun,
        })
    }

    /// The restart takes the one ask, so no quit follows it, and arms the grace; it never marks
    /// Quit on the link, which already ended. `None` once anything asked.
    pub(crate) fn restart(&self) -> Option<Begun> {
        if self.asked.replace(true) {
            return None;
        }
        self.backstop.restarting(Instant::now());
        Some(Begun::Restart)
    }
}
