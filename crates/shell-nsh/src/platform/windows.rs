//! The shell on Windows: the GPUI shell's start-up, then a `NativeShell` app whose one main
//! window, hidden until placed, is the dock: it holds an invisible marker and the dock's line, and
//! its root runs the pump, the one quit, and the binding and placements of that window on the UI
//! thread.

#[expect(
    unsafe_code,
    reason = "raises a UI Automation alert from the dock's window through a COM provider"
)]
mod announce;
#[expect(
    unsafe_code,
    reason = "reads the Windows build with ntdll's RtlGetVersion"
)]
mod backdrop;
#[expect(
    unsafe_code,
    reason = "makes the marker's window and checks its parent with Win32"
)]
mod binding;
#[cfg_attr(
    test,
    expect(
        unsafe_code,
        reason = "the tests read back the affinity of hidden windows of their own"
    )
)]
mod capture;
#[cfg_attr(
    test,
    expect(
        unsafe_code,
        reason = "the tests make and destroy hidden windows of their own"
    )
)]
mod dock;
#[path = "../dock.rs"]
mod dock_view;
#[expect(
    unsafe_code,
    reason = "observes the foreground window and its display through Win32"
)]
mod fullscreen;
mod keys;
mod quit_question;
mod shortcut;
#[expect(
    unsafe_code,
    reason = "loads the icon and defers its menu on the owned proxy"
)]
mod tray;
mod typing;
#[expect(
    unsafe_code,
    reason = "reads Windows audio endpoint metadata and hands a fixed privacy URI to the OS"
)]
pub(crate) mod voice_devices;
mod watch;

use std::cell::RefCell;
use std::future::Future;
use std::pin::pin;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use kumochi_protocol::constants;
use kumochi_render::limits::RETIRE_DEADLINE;
use kumochi_shell_core::instance::InstanceLock;
use kumochi_shell_core::link::LinkHandle;
use kumochi_shell_core::logging;
use kumochi_shell_core::platform::presence::CleanupFailure;
use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::presence::role::{Report, Role};
use kumochi_shell_core::presence::surface::{Failure, Outcome, Receipt, Request};
use kumochi_shell_core::presence::wanted::PeekEvent;
use kumochi_shell_core::startup::{self, Refused};
use nsh_core::NodeId;
use nsh_core::desktop::{QuitMode, WindowKind};
use nsh_core::element::desktop::{
    WindowRef, current_window, on_quit_request, open_window, quit, set_quit_mode, window,
};
use nsh_core::element::{
    Component, Element, ElementRef, IntoElement, Memo, NoEvent, Owner, Props, Scope, Signal,
    blocking, effect, element_ref, global, native, px, run_on_main_thread, signal, spawn, timer,
    timer_until,
};
use nsh_platform_windows::{AppOptions, AppSource, CacheOptions, Components, Root, run_app};

use super::app::{
    APP_SHOWN_BY, app_capabilities, app_window_attributes, ask, dock_window_attributes,
};
use super::backstop::{Backstop, Order};
use super::capture::{Answer, Ask, Held, Op, Reply};
use super::shell::tray::Ticket;
use super::shell::voice_settings::Work;
use super::shell::{
    self, ANSWER, Act, Begun, DockGeometry, NativeEvent, Next, Pick, Post, Quit, Verdict, before,
};
use super::shell::{Announcement, Presentation, WatchAsk};
use super::shortcut::Section as ShortcutSection;
use super::{Aids as _, Dock, Keys, Log as _, Os, Surfaces, Watch as _};
use super::{clipboard, panel, popout, surface_view};
use crate::launch::{Launch, LaunchError};
use crate::platform::erase::{self as erase_view, Page, Press, Screen};
use crate::platform::settings_view::Settings;
use crate::ui::kumo::{Preset, view::displayed_facts};
use crate::ui::theme;
use kumochi_shell_core::presence::exclusion::machine::Slot;
use kumochi_shell_core::presence::navigation::{Section, SettingsTarget};

/// The roles this shell has a backend for, fixed before the app runs: the binding of its own
/// windows, the dock's keys and the pointer's screen watch.
const REPORT: Report = Report::wired(&[Role::Surfaces, Role::Keys, Role::Pointer]);

/// The backstop's handle for the root, since props take only values the engine can decode.
static BACKSTOP: OnceLock<Backstop> = OnceLock::new();

/// When a Gate build's launch asked the typing panel to open, from the root's mount.
static OPEN_TYPING: OnceLock<Duration> = OnceLock::new();

/// The Kumo a Gate build's launch asked the peek to show.
static KUMO: OnceLock<Preset> = OnceLock::new();

/// The root's one prop: the milliseconds left of the deadline, if there is one, when the engine
/// mounts the root, since props take numbers, not an `Instant`. The view's timer starts one
/// commit later.
#[derive(Clone, PartialEq, Props)]
struct EmptyAppProps {
    quit_after_ms: Option<u64>,
}

/// The dock's app. Its tasks follow the link, bind its window, place it and quit it once.
struct EmptyApp;

impl Component for EmptyApp {
    type Props = EmptyAppProps;
    type Event = NoEvent;

    #[expect(
        clippy::too_many_lines,
        reason = "one root owns the pump and native routes"
    )]
    fn view(props: EmptyAppProps, _: Scope<NoEvent>) -> impl IntoElement {
        let backstop = BACKSTOP
            .get()
            .cloned()
            .expect("`run` keeps the backstop before the app starts");
        // The quit task belongs to the root, not to the handler that asked: a close press runs in
        // an effect whose next run would cancel what it spawned.
        let root = Owner::current();
        let (link, events) = shell::started();
        let (natives, heard) = async_channel::unbounded();
        let cleanups = watch_platform(link.clone(), natives.clone());
        let shortcut = global::<ShortcutSection>();
        let geometry = signal(None);
        let preset = KUMO.get().copied();
        let reveal = crate::ui::motion::Reveal::new(geometry, preset);
        let settings = Settings::new(super::shortcut_section);
        let appearance = settings.appearance;
        clipboard::watch_expiry(settings, natives.clone());
        let backdrop = theme::backdrop(
            move || {
                preset
                    .and_then(|p| p.backdrop)
                    .unwrap_or_else(|| appearance.saved.get().backdrop)
            },
            appearance.drawable,
        );
        let kumo = signal(shell::Told::UNLINKED);
        let facts = displayed_facts(kumo, reveal, preset);
        let mood = bar_status(facts, preset, natives.clone());
        let chat = shell::chat::Chat::new(super::chat_view::local_day);
        let conversation = super::chat_view::Conversation::new(chat.clone());
        let shared_view = surface_view::ViewState::with_chat(conversation);
        let panel = panel::Panel::new_with_reveal(
            natives.clone(),
            root,
            reveal,
            mood,
            settings,
            shared_view,
        );
        let popout = popout::Popout::new(root, natives.clone(), shared_view, mood, settings);
        let quit_question = quit_question::QuitQuestion::new(root, natives.clone());
        let owner = Rc::new(Quit::new(backstop.clone(), link.clone()));
        let asker = |owner: &Rc<Quit>| {
            let owner = Rc::clone(owner);
            let natives = natives.clone();
            let panel = Rc::clone(&panel);
            let cleanups = cleanups.clone();
            move || ask_quit(&owner, root, &natives, &panel, &cleanups)
        };
        let close = asker(&owner);
        let (show, raise_app) = app_shower(root, natives.clone(), settings, asker(&owner));
        on_quit_request(asker(&owner));
        set_quit_mode(QuitMode::Explicit);
        if let Some(left) = props.quit_after_ms {
            let ask = asker(&owner);
            spawn(async move {
                timer(Duration::from_millis(left)).await;
                ask();
            });
        }
        scheduled_typing(&natives);
        let poster = natives.clone();
        let marker = element_ref();
        let copy = signal(shell::PeekCopy::default());
        let speech = Os::announce_start(link.clone(), root);
        let quit_panel = Rc::clone(&panel);
        let acts = move |act: Act| match act {
            Act::Opened => backstop.tell(Order::Connected(Instant::now())),
            Act::Reconnecting => backstop.tell(Order::Reconnecting(Instant::now())),
            Act::Quit => ask_quit(&owner, root, &natives, &quit_panel, &cleanups),
            Act::Restart => leave(owner.restart(), root, &natives, &quit_panel, &cleanups),
            // Detached: ending waits briefly on the output owner's lock, never on this thread.
            Act::End(link, session) => drop(blocking(move || {
                link.end(&session);
                tracing::warn!("ending the connection");
            })),
            Act::Preview(link, session, command) => {
                let report = natives.clone();
                drop(blocking(move || {
                    let _closed = report.try_send(NativeEvent::PreviewSubmitted(
                        command.submit(&link, &session),
                    ));
                }));
            }
            Act::Waiting => backstop.tell(Order::Offered(Instant::now())),
            Act::Retry(link) => drop(blocking(move || link.retry())),
        };
        spawn(shell::serve(
            link,
            chat,
            events,
            heard,
            REPORT,
            acts,
            move |next| match next {
                Next::ChatChanged => conversation.changed(),
                Next::Compose(told) => shared_view.told(told),
                Next::Composer(composer) => shared_view.composer(composer),
                Next::DockPlaced(placed) => {
                    geometry.set(placed);
                    panel.placed(placed);
                    hold_peek(placed, &poster);
                }
                Next::Kumo(facts) => kumo.set(facts),
                Next::Screen(next) => show(next),
                Next::Connections(next) => {
                    if settings
                        .connections
                        .with_untracked(|old| old.challenge != next.challenge)
                    {
                        settings.copy_failed.set(None);
                    }
                    settings.connections.set(next);
                }
                Next::CopyConnectionCode(challenge) => clipboard::copy(challenge, settings),
                Next::Microphone(work) => Os::microphones(&poster, work),
                Next::RaiseApp { window, target } => raise_app(window, target),
                Next::Shortcut(next) => {
                    Os::route(next.route);
                    shortcut.set(next);
                }
                Next::Drawable(most) => appearance.drawable.set(most),
                Next::Appearance(saved) => appearance.apply(saved, preset.and_then(|p| p.look)),
                Next::Announce(said) => drop(speech.try_send((said, Instant::now() + ANSWER))),
                Next::PeekCopy(lines) => copy.set(lines),
                Next::Present(want) => drop(run_on_main_thread(move || Os::present(want))),
                Next::SettleBar(id) => {
                    drop(run_on_main_thread(move || Os::settle(id)));
                }
                Next::Post(next) => post(&next, &poster, root, marker),
                Next::Offer(id) => offer(id, &poster, root),
                Next::Typing(ask) => panel.ask(ask),
                Next::Window(ask) => popout.ask(ask),
                Next::Tray(shell::tray::Ask::Menu(ticket, at)) => {
                    Os::tray_menu(ticket, at, root, &poster);
                }
                Next::Tray(ask) => quit_question.ask(ask),
                Next::Exclusion(ask, held) => exclude(ask, held, &poster, root),
                Next::Watch(ask) => {
                    let route = poster.clone();
                    drop(run_on_main_thread(move || Os::screen_run(ask, &route)));
                }
                Next::Wake(at) => wake(at, &poster, root),
                Next::Note(note) => drop(blocking(move || tracing::warn!("{note}"))),
                // From the blocking pool, since this crate writes no log on the engine thread.
                Next::Bound(Verdict { kind, ms }) => drop(blocking(move || {
                    tracing::info!(kind, ms, "the hidden window's bind answered");
                })),
                Next::Destroyed => drop(blocking(|| {
                    tracing::info!(
                        "the hidden window's marker or proxy was destroyed before its binding retired"
                    );
                })),
            },
        ));
        window()
            .id("main")
            .attributes(dock_window_attributes())
            .on_close_press(move |_| close())
            .content(move || {
                current_window().hide();
                let marker = native(binding::MARKER).element_ref(&marker);
                dock_view::content(
                    marker,
                    geometry,
                    facts,
                    preset,
                    mood,
                    copy,
                    reveal,
                    (backdrop, appearance.saved),
                )
            })
    }
}

/// The open app window, under the pump's id for it.
type AppWindow = Rc<RefCell<Option<(u64, WindowRef)>>>;

/// What the root does with each screen the pump hands it: shows it in the one app window.
fn app_shower(
    root: Owner,
    natives: Sender<NativeEvent>,
    settings: Settings,
    leave: impl Fn() + Clone + 'static,
) -> (impl Fn(Screen), impl Fn(u64, Option<SettingsTarget>)) {
    let screen = settings.screen;
    let section = signal(Section::default());
    let app: AppWindow = Rc::default();
    let tried = Rc::new(std::cell::Cell::new(0_u64));
    let window = Rc::clone(&app);
    let raise = move |id, target| {
        let app = window.borrow();
        if app.as_ref().is_some_and(|(current, _)| *current != id) {
            return;
        }
        if let Some(SettingsTarget::Section(target)) = target {
            section.set(target);
        }
        if let Some((_, window)) = app.as_ref() {
            window.focus();
        }
    };
    let show = move |next: Screen| {
        let (page, id) = (next.page, next.window);
        if page == Page::Maintenance
            && screen.with_untracked(|s| s.page != page)
            && let Some((current, window)) = app.borrow().as_ref()
            && *current == id
        {
            window.focus();
        }
        screen.set(next);
        show_app(
            (page, id),
            root,
            (&app, &tried),
            (settings, section),
            &natives,
            leave.clone(),
        );
    };
    (show, raise)
}

/// Opens the app window for `page` under the pump's `id`, or closes it for
/// `Hidden` or an older id. Each id gets one window: one that isn't open by [`APP_SHOWN_BY`] is
/// reported `Unshown` under its id and never opened again, so the pump can tell it apart.
fn show_app(
    (page, id): (Page, u64),
    root: Owner,
    (app, tried): (&AppWindow, &Rc<std::cell::Cell<u64>>),
    (settings, section): (Settings, Signal<Section>),
    natives: &Sender<NativeEvent>,
    leave: impl Fn() + Clone + 'static,
) {
    let shown = app.borrow_mut().take();
    match shown {
        Some((current, window)) if current == id && page != Page::Hidden => {
            app.replace(Some((current, window)));
            return;
        }
        Some((_, window)) => window.close(),
        None => {}
    }
    if page == Page::Hidden || tried.replace(id) == id {
        return;
    }
    let tell = {
        let natives = natives.clone();
        move |press: Press| drop(natives.try_send(NativeEvent::Erase(press)))
    };
    let retry = {
        let natives = natives.clone();
        move |offer: u64| drop(natives.try_send(NativeEvent::Picked(Pick::Retry(offer))))
    };
    let onboard = {
        let natives = natives.clone();
        move |window, generation, step, input| {
            drop(natives.try_send(NativeEvent::Welcome {
                window,
                generation,
                step,
                input,
            }));
        }
    };
    let closed = tell.clone();
    let unshown = {
        let tell = tell.clone();
        move || tell(Press::Unshown { window: id })
    };
    let welcome = matches!(page, Page::Welcome(_));
    let mut attributes = app_window_attributes();
    if welcome {
        attributes.min_size = Some(Some(nsh_core::element::size(px(360.0), px(320.0))));
    }
    let (width, height) = if welcome {
        (440.0, 620.0)
    } else {
        (640.0, 600.0)
    };
    let declared = window()
        .id(if welcome { "welcome" } else { "app" })
        .kind(WindowKind::Normal)
        .attributes(attributes)
        .default_size(nsh_core::element::size(px(width), px(height)))
        .on_close_press(move |_| closed(Press::Close { window: id }))
        .content(move || {
            erase_view::content(
                id,
                settings,
                section,
                tell.clone(),
                onboard.clone(),
                leave.clone(),
                retry.clone(),
            )
        });
    let Some(window) = open_window(declared) else {
        unshown();
        return;
    };
    app.replace(Some((id, window)));
    let app = Rc::clone(app);
    root.run(|| {
        spawn(async move {
            timer(APP_SHOWN_BY).await;
            let never_opened = app
                .borrow()
                .as_ref()
                .is_some_and(|(current, window)| *current == id && window.state().is_none());
            // Closed too, so the declaration can't open late as a window nothing answers.
            let late = never_opened.then(|| app.borrow_mut().take()).flatten();
            if let Some((_, window)) = late {
                window.close();
                unshown();
            }
        })
    });
}

fn watch_platform(link: Option<LinkHandle>, route: Sender<NativeEvent>) -> Receiver<()> {
    if link.is_none() {
        drop(blocking(|| tracing::error!("can't start the link")));
    }
    let (reports, cleanups) = async_channel::unbounded::<<Os as Dock>::CleanupFailure>();
    let (done, logged) = async_channel::bounded(1);
    // The link pump can have exited by the time its final retire drops the proxy.
    spawn(record_cleanups(cleanups, done, |failure| async move {
        let _written = blocking(move || failure.log()).await;
    }));
    // Queued before the pump's first bind or placement makes the dock and its keys.
    let started = run_on_main_thread(move || {
        <Os as Surfaces>::watch(route.clone());
        Os::wire(route.clone());
        Os::watch_cleanup(reports);
        let backdrop = Os::backdrop_start(route.clone());
        Os::fullscreen_start();
        if let Some(link) = link {
            <Os as Keys>::watch(link, route);
        }
        backdrop
    });
    spawn(async move {
        if let Ok(Err(unwatched)) = started.await {
            drop(blocking(move || unwatched.log()));
        }
    });
    logged
}

async fn record_cleanups<T, F: Future<Output = ()>>(
    reports: Receiver<T>,
    done: Sender<()>,
    mut record: impl FnMut(T) -> F,
) {
    while let Ok(failure) = reports.recv().await {
        record(failure).await;
    }
    let _logged = done.try_send(());
}

/// Runs `next` on the UI thread and hands its answer to the pump, as `Lost` if it never comes back,
/// or `Due` if its deadline comes first.
fn post(next: &Post, natives: &Sender<NativeEvent>, root: Owner, marker: ElementRef) {
    let request = next.request;
    let node = marker.node();
    let natives = natives.clone();
    ask(
        move || Os::answer(request, node),
        next.due,
        root,
        move |answered| {
            let event = answered.map_or(NativeEvent::Due, |answered| {
                NativeEvent::Receipt(
                    answered.unwrap_or_else(|| request.answer(Outcome::Failed(Failure::Lost))),
                )
            });
            // A pump that has ended needs no answer.
            natives.try_send(event).ok();
        },
    );
}

/// Applies one of the capture exclusion's asks on the UI thread and hands the pump its reply, as
/// `Lost` if it never comes back.
fn exclude(asked: Ask, held: Option<Held>, natives: &Sender<NativeEvent>, root: Owner) {
    let natives = natives.clone();
    let route = natives.clone();
    ask(
        move || {
            if asked.slot == Slot::Dock && asked.op == Op::Snapshot {
                Os::screen_prepare(&route);
            }
            Some(Os::exclude(asked.slot, asked.op, held))
        },
        None,
        root,
        move |answered| {
            let reply = answered.flatten().unwrap_or(Reply::Lost);
            let answer = Answer {
                ask: asked,
                held,
                reply,
            };
            // A pump that has ended needs no answer.
            natives.try_send(NativeEvent::Exclusion(answer)).ok();
        },
    );
}

fn scheduled_typing(natives: &Sender<NativeEvent>) {
    if let Some(&after) = OPEN_TYPING.get() {
        let natives = natives.clone();
        spawn(async move {
            timer(after).await;
            natives.try_send(NativeEvent::OpenTyping).ok();
        });
    }
}

fn bar_status(
    facts: Memo<shell::Told>,
    preset: Option<Preset>,
    route: Sender<NativeEvent>,
) -> Signal<Mood> {
    let mood = dock_view::mood(facts, preset, move || {
        route.try_send(NativeEvent::Tick).ok();
    });
    let strings = kumochi_shell_core::strings::Strings::english();
    effect(move || {
        let tip = strings.dock_tooltip(mood.get().word());
        drop(run_on_main_thread(move || Os::tooltip(&tip)));
    });
    mood
}

/// Unless it names the bar, a preset holds the peek open at each placement.
fn hold_peek(placed: Option<DockGeometry>, natives: &Sender<NativeEvent>) {
    if placed.is_some() && KUMO.get().is_some_and(|preset| !preset.bar) {
        natives
            .try_send(NativeEvent::Pointer(PeekEvent::HoverEntered))
            .ok();
    }
}

/// Tells the pump `Tick` at `at`, from a task `root` owns.
fn wake(at: Instant, natives: &Sender<NativeEvent>, root: Owner) {
    let natives = natives.clone();
    root.run(|| {
        spawn(async move {
            timer_until(at).await;
            natives.try_send(NativeEvent::Tick).ok();
        })
    });
}

/// Offers the tray's Retry under `id`, or withdraws it. An offer's answer goes to the pump as
/// `Offered`, not shown if none comes by `ANSWER`; a withdrawal's is nobody's.
fn offer(id: Option<u64>, natives: &Sender<NativeEvent>, root: Owner) {
    let natives = natives.clone();
    let due = id.map(|_| Instant::now() + ANSWER);
    ask(
        move || Os::offer(id),
        due,
        root,
        move |shown| {
            if let Some(id) = id {
                let shown = shown == Some(Some(true));
                natives.try_send(NativeEvent::Offered { id, shown }).ok();
            }
        },
    );
}

/// Asks the one quit. The first ask retires the drawing host at once, waits for the link's quit on
/// the blocking pool, since it can take 13 s and quit hooks get 200 ms, then for the host's proof
/// until `RETIRE_DEADLINE` from the ask, then for the binding's retire, then calls `quit()`, once,
/// in a task `root` owns.
fn ask_quit(
    owner: &Quit,
    root: Owner,
    natives: &Sender<NativeEvent>,
    panel: &Rc<panel::Panel>,
    cleanups: &Receiver<()>,
) {
    leave(owner.begin(), root, natives, panel, cleanups);
}

/// The one way out, quit or restart, once `begun` is the first ask's.
fn leave(
    begun: Option<Begun>,
    root: Owner,
    natives: &Sender<NativeEvent>,
    panel: &Rc<panel::Panel>,
    cleanups: &Receiver<()>,
) {
    let Some(begun) = begun else {
        return;
    };
    panel.end();
    // Here, not in the retire barrier: a binding that doesn't settle by `ANSWER` skips the barrier.
    drop(run_on_main_thread(Os::backdrop_stop));
    let asked = Instant::now();
    let (drawn, proved) = async_channel::bounded::<()>(1);
    let told = natives.try_send(NativeEvent::QuitBegun(drawn)).is_ok();
    let natives = natives.clone();
    let cleanups = cleanups.clone();
    root.run(|| {
        spawn(async move {
            // A restart the link decides while the quit is under way still ends as one.
            let restart = match begun {
                Begun::Restart => true,
                Begun::Finish(link) => {
                    let decided = link.clone();
                    // Quit goes on however the wait ended.
                    let _ended = blocking(move || link.finish_quit()).await;
                    decided.restarting()
                }
                Begun::Now => false,
            };
            // The host's retire ran beside the link's quit; quit goes on however this ends.
            if told {
                let _proved =
                    before(pin!(proved.recv()), timer_until(asked + RETIRE_DEADLINE)).await;
            }
            retire(&natives, cleanups).await;
            if restart {
                // `run_app` ends the process with 0 or 1 on its own, so the restart's code can't
                // wait for it.
                std::process::exit(i32::from(constants::SHELL_EXIT_RESTART));
            }
            quit();
        })
    });
}

/// Retires the binding on the UI thread while it still pumps, before the framework quits: the
/// pump asks the retire and drops `told` once nothing is owed, or asked it as it ended; then a
/// barrier drops the watch sources and the root's cleanup sender on the UI thread, after the
/// retire. The logger ends after the dock's sender drops and its last write finishes. All of
/// this ends by `ANSWER`, and quit goes on either way.
async fn retire(natives: &Sender<NativeEvent>, cleanups: Receiver<()>) {
    let (told, settled) = async_channel::bounded::<()>(1);
    let asked = natives.try_send(NativeEvent::Quitting(told)).is_ok();
    shell::retired(
        asked.then_some(async move { settled.recv().await }),
        || async move {
            let stopped = run_on_main_thread(|| {
                let fullscreen = Os::fullscreen_stop();
                Os::screen_shutdown();
                Os::finish_cleanup();
                fullscreen
            })
            .await
            .ok()
            .flatten();
            if let Some(summary) = stopped {
                let _logged = blocking(move || summary.log()).await;
            }
            let _logged = cleanups.recv().await;
        },
        timer_until(Instant::now() + ANSWER),
    )
    .await;
}

/// The Windows backend's process edges.
pub(crate) struct Windows;

impl super::Host for Windows {
    fn start(launch: Result<Launch, LaunchError>) -> Result<(Launch, InstanceLock), ExitCode> {
        start(launch)
    }

    fn run(deadline: Option<Instant>, backstop: Backstop) -> ExitCode {
        run(deadline, backstop)
    }
}

impl super::Surfaces for Windows {
    fn watch(route: Sender<NativeEvent>) {
        binding::watch(route);
    }

    fn answer(request: Request, node: Option<NodeId>) -> Option<Receipt> {
        binding::run(request, node)
    }

    fn exclude(slot: Slot, op: Op, held: Option<Held>) -> Reply {
        capture::answer(slot, op, held)
    }
}

impl super::Dock for Windows {
    type CleanupFailure = CleanupFailure;

    fn present(want: Presentation) {
        dock::present(want);
    }

    fn settle(id: u64) {
        dock::preview(dock::Preview::Settle(id));
    }

    fn offer(id: Option<u64>) -> Option<bool> {
        dock::offer(id)
    }

    fn tooltip(text: &str) {
        tray::tooltip(text);
    }

    fn tray_menu(ticket: Ticket, at: [i32; 2], root: Owner, natives: &Sender<NativeEvent>) {
        tray::ask_menu(ticket, at, root, natives);
    }

    fn watch_cleanup(reports: Sender<CleanupFailure>) {
        dock::watch_cleanup(reports);
    }

    fn finish_cleanup() {
        dock::finish_cleanup();
    }
}

impl super::Watch for Windows {
    type Summary = fullscreen::Summary;
    type Unwatched = backdrop::Unwatched;

    fn screen_prepare(route: &Sender<NativeEvent>) {
        watch::prepare(route);
    }

    fn screen_run(ask: WatchAsk, route: &Sender<NativeEvent>) {
        watch::run(ask, route);
    }

    fn screen_shutdown() {
        watch::shutdown();
    }

    fn fullscreen_start() {
        fullscreen::start();
    }

    fn fullscreen_stop() -> Option<fullscreen::Summary> {
        fullscreen::stop()
    }

    fn backdrop_start(route: Sender<NativeEvent>) -> Result<(), backdrop::Unwatched> {
        backdrop::start(route)
    }

    fn backdrop_stop() {
        backdrop::stop();
    }
}

impl super::Aids for Windows {
    fn announce_start(link: Option<LinkHandle>, root: Owner) -> Sender<(Announcement, Instant)> {
        announce::start(link, root)
    }

    fn microphones(natives: &Sender<NativeEvent>, work: Work) {
        voice_devices::work(natives, work);
    }
}

impl super::Log for CleanupFailure {
    fn log(self) {
        CleanupFailure::log(self);
    }
}

impl super::Log for fullscreen::Summary {
    fn log(self) {
        fullscreen::Summary::log(self);
    }
}

impl super::Log for backdrop::Unwatched {
    fn log(self) {
        tracing::warn!("{self}");
    }
}

/// The GPUI shell's own start: the same lock and log, so the two shells exclude each other.
fn start(launch: Result<Launch, LaunchError>) -> Result<(Launch, InstanceLock), ExitCode> {
    let (launch, lock) = startup::start(InstanceLock::admit_current_session, launch, || {
        logging::init(constants::SHELL_LOG)
    })
    .map_err(Refused::exit_code)?;
    if let Some(after) = launch.open_typing_after {
        OPEN_TYPING.set(after).ok();
    }
    if let Some(preset) = launch.kumo {
        KUMO.set(preset).ok();
    }
    Ok((launch, lock))
}

/// Runs the app until it quits, then ends the process: 0 when its message loop ended with 0, else 1.
fn run(deadline: Option<Instant>, backstop: Backstop) -> ExitCode {
    BACKSTOP
        .set(backstop)
        .expect("the app runs once in a process");
    // The engine makes the props as it mounts the root, which can come late: only what's left then,
    // so the quit can trail the deadline by the one commit before the view's timer starts.
    let look = KUMO
        .get()
        .and_then(|preset| preset.look)
        .unwrap_or_default();
    let root = Root::new::<EmptyApp>(move || EmptyAppProps {
        quit_after_ms: deadline.map(|deadline| {
            let left = deadline.saturating_duration_since(Instant::now());
            u64::try_from(left.as_millis()).unwrap_or(u64::MAX)
        }),
    })
    .app_id(constants::SHELL_APP_ID)
    .capabilities(app_capabilities())
    .appearance(theme::appearance(look));
    // Read here, on the main thread, since this crate never logs on the engine thread.
    let root = if let Ok(tokens) = theme::tokens() {
        root.tokens(tokens)
    } else {
        tracing::error!("can't read the theme; drawing with NativeShell's default");
        root
    };
    let components = Components::default();
    binding::register(&components);
    // shortcut: NativeShell's own `log` lines go nowhere, since their content (paths, foreign
    // error text) isn't vetted for Kumochi's log; bridge them through an allow-list of targets
    // once the shell shows something worth diagnosing.
    run_app(
        AppSource::Rust(root),
        AppOptions {
            app_id: constants::SHELL_APP_ID.to_owned(),
            title: constants::DISPLAY_NAME.to_owned(),
            skip_taskbar: true,
            components,
            cache: CacheOptions::off(),
            ..AppOptions::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::task::{Context, Poll, Waker};

    use nsh_core::desktop::WindowAttributes;

    use super::*;

    struct Greeting;

    impl Component for Greeting {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            use kumochi_shell_core::onboarding::Welcome;

            let screen = signal(Screen {
                assistant: "Kumo".to_owned(),
                ..Screen::default()
            });
            super::super::welcome_view::welcome(
                Welcome::Greeting,
                0,
                Settings {
                    screen,
                    ..Settings::new(super::super::shortcut_section)
                },
                |_| {},
                |_, _, _, _| {},
            )
        }
    }

    #[test]
    fn the_greeting_editor_resolves_readable_ink_and_caret_in_each_look() {
        use nsh_core::{Core, MountItem, Points, Size};
        use nsh_platform_windows::DWriteTextEngine;

        for (look, color) in [
            (theme::Look::Day, 0x1B1A_2BFF),
            (theme::Look::Dusk, 0xF5F3_FFFF),
        ] {
            let mut core = Core::new(
                DWriteTextEngine::default(),
                Size::new(Points(440.0), Points(500.0)),
            );
            core.set_tokens(theme::tokens().expect("the product theme"));
            core.set_appearance(theme::appearance(look));
            core.mount_root(&Root::new::<Greeting>(|| ()));
            let mounted = core.commit().expect("the greeting mounted");
            let config = mounted
                .items
                .iter()
                .rev()
                .find_map(|item| match item {
                    MountItem::Input { config, .. } => Some(config),
                    _ => None,
                })
                .expect("the greeting editor");
            assert_eq!(config.style.color.0, color, "{look:?} text");
            assert_eq!(
                config.caret_color.map(|color| color.0),
                Some(color),
                "{look:?} caret"
            );
        }
    }

    #[test]
    fn quit_waits_for_the_last_cleanup_write_even_after_it_left_the_queue() {
        let (send, reports) = async_channel::unbounded();
        let (done, logged) = async_channel::bounded(1);
        let (finish_write, writing) = async_channel::bounded::<()>(1);
        let failure = CleanupFailure::DeleteMaskBitmap;
        send.try_send(failure).expect("the cleanup report");
        drop(send);
        let mut writer = pin!(record_cleanups(reports, done, |reported| {
            assert_eq!(reported, failure);
            async { writing.recv().await.expect("the write finished") }
        }));
        let mut quit = pin!(shell::retired(
            None::<std::future::Ready<()>>,
            || logged.recv(),
            std::future::pending(),
        ));
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(writer.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(quit.as_mut().poll(&mut cx), Poll::Pending);
        finish_write
            .try_send(())
            .expect("finish the blocking write");
        assert_eq!(writer.as_mut().poll(&mut cx), Poll::Ready(()));
        assert_eq!(quit.as_mut().poll(&mut cx), Poll::Ready(()));
    }

    #[test]
    fn the_binary_has_the_name_the_staging_task_copies() {
        assert_eq!(
            concat!(env!("CARGO_BIN_NAME"), ".exe"),
            constants::NSH_SHELL_EXE
        );
    }

    #[test]
    fn the_window_grant_admits_the_dock_its_panel_both_app_windows_and_the_quit_question() {
        let access = nsh_core::access::Access {
            declared: app_capabilities(),
            granted: None,
        };
        assert_eq!(
            access.check_window(WindowKind::Normal, &dock_window_attributes(), 0),
            Ok(())
        );
        assert_eq!(
            access.check_window(WindowKind::Panel, &WindowAttributes::default(), 1),
            Ok(())
        );
        assert_eq!(
            access.check_window(WindowKind::Normal, &app_window_attributes(), 2),
            Ok(()),
            "the setup and maintenance host still has a slot"
        );
        assert_eq!(
            access.check_window(WindowKind::Normal, &app_window_attributes(), 3),
            Ok(()),
            "the pop-out has a separate normal window slot"
        );
        assert_eq!(
            access.check_window(WindowKind::Dialog, &quit_question::attributes(), 4),
            Ok(()),
            "the quit question opens over every other window"
        );
        assert!(access.allows_application(), "the root owns explicit quit");
    }

    #[test]
    fn an_argument_that_isnt_unicode_is_unknown() {
        // The flag with a valid delay, then an unpaired surrogate: a Windows argument, not Unicode.
        let mut arg: Vec<u16> = "--quit-after-ms=2000".encode_utf16().collect();
        arg.push(0xD800);
        assert_eq!(
            Launch::parse(std::iter::once(OsString::from_wide(&arg))),
            Err(LaunchError::Unknown)
        );
    }
}
