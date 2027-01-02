//! The app's root, shared by every system: the link and its pump, the one quit, the app window,
//! and each `Next` dispatched to `Os`. Beside it, its helpers that name no system: the windows it
//! opens and what it may do, the UI thread's asks, and the host of the shortcut section, which the
//! typing panel and the pop-out use too.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::pin;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::Poll;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use kumochi_protocol::constants;
use kumochi_render::limits::RETIRE_DEADLINE;
use kumochi_render::system_family;
use kumochi_scene::theme::Theme;
use kumochi_shell_core::grants::Effect;
use kumochi_shell_core::input::shortcut::binding::Action;
use kumochi_shell_core::link::{LinkHandle, LinkState};
use kumochi_shell_core::presence::kumo::{Mood, Motion};
use kumochi_shell_core::presence::surface::{Failure, Op, Outcome};
use kumochi_shell_core::presence::wanted::PeekEvent;
use kumochi_shell_core::settings::TaskbarApplication;
use kumochi_shell_core::voice::gates::CutView;
use nsh_core::access::{Capabilities, OpenUrlGrant, WindowsGrant};
use nsh_core::desktop::{
    QuitMode, WindowAttributes, WindowFrameStyle, WindowKind, WindowLevel, WindowPointerEvents,
    WindowState, Workspaces,
};
use nsh_core::element::desktop::{
    WindowRef, current_window, on_quit_request, open_window, quit, set_quit_mode,
    set_quit_request_options, window,
};
use nsh_core::element::{
    AnyElement, Component, Element, ElementRef, IntoElement, Memo, NoEvent, Owner, Props, Root,
    Scope, Signal, blocking, computed, dark, effect, element_ref, global, native, open_path,
    open_url, px, reduce_motion, run_on_main_thread, signal, spawn, timer, timer_until,
};
use nsh_core::storage::Storage;

use crate::drawing::{Drawings, text_profiles};
use crate::launch::Launch;
use crate::platform::backstop::{Backstop, Order};
use crate::platform::capture::{Answer, Ask, Held, Reply};
use crate::platform::chat_view::{Conversation, LINK_SCHEMES};
use crate::platform::erase::{self as erase_view, Page, Press, Screen};
use crate::platform::grant_helper::Helper as GrantHelper;
use crate::platform::grants_view;
use crate::platform::quit_question;
use crate::platform::settings_view::{Document, Settings};
use crate::platform::shell::{
    self, ANSWER, Act, Begun, DockGeometry, GrantPress, NativeEvent, Next, Pick, Post, Quit,
    Verdict, before,
};
use crate::platform::shortcut::{self, Section as ShortcutSection};
use crate::platform::{
    Aids as _, DOCK_MARKER, Dock, Grants as _, Host as _, Keys, Log as _, Login as _, Os,
    Scheme as _, Surfaces, Watch as _,
};
use crate::platform::{
    check_source, clipboard, dock_view, hold_source, panel, popout, surface_view,
};
use crate::ui::kumo::Preset;
use crate::ui::kumo::view::{HeaderKumo, displayed_facts};
use crate::ui::theme;
use crate::words::catalog;

/// The app window's frame: a normal, resizable window with a taskbar entry, whose close press the
/// pump decides.
pub(crate) fn app_window_attributes() -> WindowAttributes {
    let mut attrs = WindowAttributes::default();
    attrs.title = Some(constants::DISPLAY_NAME.to_owned());
    attrs.min_size = Some(Some(nsh_core::element::size(px(520.0), px(480.0))));
    attrs.close_on_press = Some(false);
    attrs.taskbar = Some(true);
    attrs.resizable = Some(true);
    attrs
}

/// How long the app window may take to appear before the pump hears it never will.
// shortcut: a budget, not a measured bound; a window normally opens within a frame or two.
pub(crate) const APP_SHOWN_BY: Duration = Duration::from_secs(5);

/// Runs `task` on the UI thread after the batches before it, and again behind a dock turn it finds
/// open, then hands `then` its answer from a task `root` owns: `Some(None)` if it never comes
/// back, and `None` if `due` comes first, which ends the task there; the closure still runs, and
/// whatever the pump asks next is queued behind it.
pub(crate) fn ask<T: Send + 'static>(
    task: impl FnOnce() -> Option<T> + Clone + Send + 'static,
    due: Option<Instant>,
    root: Owner,
    then: impl FnOnce(Option<Option<T>>) + 'static,
) {
    let mut reply = Box::pin(run_on_main_thread(task.clone()));
    root.run(|| {
        spawn(async move {
            let answered = loop {
                let answered = match due {
                    Some(due) => before(reply.as_mut(), timer_until(due)).await,
                    None => Some(reply.as_mut().await),
                };
                match answered {
                    Some(Ok(None)) => reply = Box::pin(run_on_main_thread(task.clone())),
                    answered => break answered.map(|answer| answer.ok().flatten()),
                }
            };
            then(answered);
        })
    });
}

/// Runs `then` once the platform's own file window was asked to end, in a later turn where there
/// is one and at once elsewhere. On the Mac it is a sheet on a host: a host hidden or closed under
/// its sheet can lose the sheet and its answer, and the UI thread runs a task only after the
/// window commands of the turn that asked.
pub(crate) fn after_file_window(root: Owner, then: impl FnOnce() + 'static) {
    if <Os as crate::platform::Panels>::OWN_FILE_WINDOW {
        let end = || {
            <Os as crate::platform::Panels>::close_file_window();
            Some(())
        };
        ask(end, None, root, move |_| then());
    } else {
        then();
    }
}

/// The main window, the dock: hidden until its first placement, frameless, never focused or
/// activated, above the dock level, click-through, transparent, off the taskbar and on every
/// workspace, and fixed but for where the shell puts it.
pub(crate) fn dock_window_attributes() -> WindowAttributes {
    let mut attributes = WindowAttributes::default();
    // A close press asks the one quit instead of closing at once.
    attributes.close_on_press = Some(false);
    attributes.frame = Some(WindowFrameStyle::None);
    for off in [
        &mut attributes.resizable,
        &mut attributes.movable,
        &mut attributes.minimizable,
        &mut attributes.maximizable,
        &mut attributes.focusable,
        &mut attributes.activate,
        &mut attributes.taskbar,
        &mut attributes.shadow,
    ] {
        *off = Some(false);
    }
    attributes.level = Some(WindowLevel::AboveDock);
    attributes.pointer_events = Some(WindowPointerEvents::None);
    attributes.transparent = Some(true);
    attributes.workspaces = Some(Workspaces::All);
    attributes
}

pub(crate) fn app_capabilities() -> Capabilities {
    let mut windows = WindowsGrant::default();
    windows.overlay = true;
    windows.kinds = vec![WindowKind::Normal, WindowKind::Panel, WindowKind::Dialog];
    windows.max = Some(7);
    let mut capabilities = Capabilities::default();
    capabilities.application = true;
    capabilities.clipboard = true;
    // Answers' links: the schemes Chat's opener checks first.
    let mut links = OpenUrlGrant::default();
    links.schemes = LINK_SCHEMES.map(String::from).to_vec();
    capabilities.open_url = Some(links);
    capabilities.windows = Some(windows);
    capabilities
}

/// Each mounted section owns an opening, including a revisit in the same window, and its
/// permission row's presses go to `ask` under the opening's visit (`grants_view::visit`).
pub(crate) fn shortcut_section(ask: Rc<dyn Fn(GrantPress)>) -> AnyElement {
    let opening = grants_view::opening();
    let (visit, ask) = grants_view::visit(opening, ask, shortcut::ROW);
    let model = global::<ShortcutSection>();
    let window = nsh_core::element::desktop::current_window();
    let area = element_ref();
    let current = Rc::new(RefCell::new(None::<Arc<AtomicBool>>));
    shortcut::section(
        model,
        (area, visit),
        move |serial, action| {
            if action != Action::Leave && !window.state().is_some_and(|state| state.focused) {
                return;
            }
            let live = match action {
                Action::Capture | Action::Try | Action::Restore => {
                    let next = Arc::new(AtomicBool::new(true));
                    if let Some(old) = current.replace(Some(Arc::clone(&next))) {
                        old.store(false, Ordering::Release);
                    }
                    Some(next)
                }
                Action::Save => current.borrow().clone(),
                Action::Leave => {
                    if let Some(old) = current.take() {
                        old.store(false, Ordering::Release);
                    }
                    None
                }
            };
            let node = (action != Action::Leave).then(|| area.node()).flatten();
            drop(run_on_main_thread(move || {
                Os::press(opening, node, serial, action, live);
            }));
        },
        move |press| ask(press),
    )
    .into_element()
}

/// Carries out the permissions machine's `effect`; the backend tells `natives`.
fn grant(effect: Effect, natives: &Sender<NativeEvent>, helper: &GrantHelper) {
    let natives = natives.clone();
    let tell = move |report| drop(natives.try_send(NativeEvent::Grant(report)));
    match effect {
        Effect::Read(grant, id) => Os::read(tell, grant, id),
        Effect::Ask(id, grant, how) => Os::ask(tell, id, grant, how),
        Effect::Follow(id) => Os::follow(tell, id),
        Effect::Show(id) => Os::show(id),
        Effect::Release(id, _) => Os::retire(id),
        Effect::Helper(shown) => helper.set(shown),
        // The pump keeps `Say` for the rows view that shows the row.
        Effect::Say(..) => {}
    }
}

/// The backstop's handle for the root, since props take only values the engine can decode.
static BACKSTOP: OnceLock<Backstop> = OnceLock::new();
static GATE_DEADLINE: OnceLock<Instant> = OnceLock::new();

/// When a Gate build's launch asked the typing panel to open, from the root's mount.
static OPEN_TYPING: OnceLock<Duration> = OnceLock::new();

/// The Kumo a Gate build's launch asked the peek to show.
static KUMO: OnceLock<Preset> = OnceLock::new();

/// Set when an admitted launch asked to time a drawing ([`Launch::draw_timing`]).
static DRAW_TIMING: OnceLock<()> = OnceLock::new();

/// The pop-out's key in `NativeShell`'s storage, beside its placement: there while it's open.
const WINDOW_OPEN: &str = "kumochi/window-open";

/// Whether this launch asks the brain's offline replay: `Draw` only for a `--draw-timing` the
/// shell's drawing admission took. The live presenter is the platform's (`drawing::draws`).
pub(crate) fn start_mode() -> constants::StartMode {
    mode_for(DRAW_TIMING.get(), crate::launch::draw_admission)
}

/// The replay `admit` admits a launch to, `flag` set when it took `--draw-timing`; without it,
/// none. A refusal can't come back: the flag is taken only where the admission answers `Draw`.
fn mode_for(
    flag: Option<&()>,
    admit: impl FnOnce(constants::StartMode) -> Result<constants::StartMode, constants::DrawRefusal>,
) -> constants::StartMode {
    flag.map_or(constants::StartMode::Normal, |()| {
        admit(constants::StartMode::Draw).unwrap_or(constants::StartMode::Normal)
    })
}

/// What a draw-timing launch asks; the brain's offline replay answers with its recorded drawing.
const DRAW_FIXTURE: &str = "Draw the timing fixture.";

/// The root's one prop: the milliseconds left of the deadline, if there is one, when the engine
/// mounts the root, since props take numbers, not an `Instant`. The view's timer starts one
/// commit later.
#[derive(Clone, PartialEq, Props)]
struct EmptyAppProps {
    quit_after_ms: Option<u64>,
    live_budget: Option<u32>,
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
        crate::words::select_language();
        let backstop = BACKSTOP
            .get()
            .cloned()
            .expect("`run` keeps the backstop before the app starts");
        // The quit task belongs to the root, not to the handler that asked: a close press runs in
        // an effect whose next run would cancel what it spawned.
        let root = Owner::current();
        let (natives, heard) = async_channel::unbounded();
        let system_dark = Os::system_dark;
        let draws = crate::drawing::draws(Os::REPORT, kumochi_render::HOSTS, start_mode());
        let started = draws.then(|| Drawings::started(system_dark, &natives));
        if matches!(started, Some(Err(_))) {
            refuse(end_process);
            return nsh_core::element::view().into_element();
        }
        let started = started.map(|started| {
            started.map(|(mut drawings, events)| {
                drop(blocking(|| {
                    if system_family().is_none() {
                        tracing::warn!(
                            "the system names no UI font family; every drawn label fails"
                        );
                    }
                }));
                if KUMO.get().is_some_and(|preset| preset.look.is_some()) {
                    drawings.hold_shown_look();
                }
                let stage = shell::Stage {
                    events,
                    timer: timer_until,
                };
                let fixture = (start_mode() == constants::StartMode::Draw).then_some(DRAW_FIXTURE);
                if fixture.is_some() {
                    drawings.stamp_paints();
                }
                shell::Drawing {
                    drawings,
                    stage,
                    fixture,
                }
            })
        });
        let (drawing, link, events) = shell::linked(started, |draws| {
            shell::started(draws.then(text_profiles), props.live_budget)
        });
        let cuts = CutView::default();
        let cleanups = watch_platform(link.clone(), natives.clone(), cuts.clone());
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
        let hold_level = settings.heard;
        let chords = signal(0_u64);
        let pulls = shell::pull::KumoPull::default();
        let facts = displayed_facts(kumo, reveal, preset);
        let mood = bar_status(facts, preset, natives.clone());
        shown_palette(natives.clone());
        shown_motion(natives.clone());
        let chat = shell::chat::Chat::new(super::chat_view::local_day);
        let conversation = super::chat_view::Conversation::new(chat.clone());
        let shared_view = surface_view::ViewState::with_chat(
            conversation,
            link.as_ref().map(LinkHandle::input_fence),
        );
        let panel = panel::Panel::new_with_reveal(
            natives.clone(),
            root,
            reveal,
            mood,
            settings,
            shared_view,
        );
        let spoken = link
            .as_ref()
            .map_or_default(|link| link.output().spoken_level());
        let owner = Rc::new(Quit::new(backstop.clone(), link.clone()));
        let popout = popout::Popout::new(
            root,
            natives.clone(),
            shared_view,
            mood,
            settings,
            HeaderKumo {
                facts,
                spoken: spoken.clone(),
            },
            owner.asked(),
        );
        let quit_question = quit_question::QuitQuestion::new(root, natives.clone());
        let grant_helper = GrantHelper::new(root, natives.clone(), Os::helper_shown);
        let asker = |owner: &Rc<Quit>| {
            let owner = Rc::clone(owner);
            let natives = natives.clone();
            let panel = Rc::clone(&panel);
            let cleanups = cleanups.clone();
            move || ask_quit(&owner, root, &natives, &panel, &cleanups)
        };
        let close = asker(&owner);
        let show = app_shower(
            root,
            natives.clone(),
            settings,
            Rc::clone(&popout),
            quit_question.pending(),
        );
        hear_quits(natives.clone(), asker(&owner));
        Os::on_session_end(Rc::clone(&owner));
        if let Some(left) = props.quit_after_ms {
            let ask = asker(&owner);
            spawn(async move {
                timer(Duration::from_millis(left)).await;
                ask();
            });
        }
        scheduled_typing(&natives);
        if Os::DOCUMENTS {
            let found = natives.clone();
            drop(blocking(move || {
                let shipped = Document::ALL.map(Document::found);
                drop(found.try_send(NativeEvent::Documents(shipped)));
            }));
        }
        let poster = natives.clone();
        let marker = element_ref();
        let copy = global::<shell::PeekCopy>();
        let speech = Os::announce_start(link.clone(), root);
        playback_wakes(link.as_ref(), &natives, root);
        let quit_panel = Rc::clone(&panel);
        let taskbar_quit = Rc::clone(&owner);
        let acts = move |act: Act| match act {
            Act::Opened => backstop.tell(Order::Connected(Instant::now())),
            Act::Reconnecting => backstop.tell(Order::Reconnecting(Instant::now())),
            Act::Quit => ask_quit(&owner, root, &natives, &quit_panel, &cleanups),
            Act::Update => leave(owner.update(), None, root, &natives, &quit_panel, &cleanups),
            Act::TrayQuit(generation) => leave(
                owner.begin(),
                Some(generation),
                root,
                &natives,
                &quit_panel,
                &cleanups,
            ),
            Act::Restart => leave(
                owner.restart(),
                None,
                root,
                &natives,
                &quit_panel,
                &cleanups,
            ),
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
            // The box waits for the person, so the attempt limit does too. Kumochi quits
            // whatever they choose there.
            Act::Repair => {
                backstop.tell(Order::Offered(Instant::now()));
                let sentence = catalog().get(kumochi_shell_core::strings::Text::UpdateRepair);
                let page = constants::UPDATE_SOURCE.map_or(constants::SOURCE_URL, |from| from.page);
                let quit = (Rc::clone(&owner), natives.clone(), Rc::clone(&quit_panel));
                let cleanups = cleanups.clone();
                root.run(|| {
                    drop(spawn(async move {
                        if blocking(move || Os::repair(&sentence))
                            .await
                            .is_ok_and(|ok| ok)
                        {
                            open_url(page).await;
                        }
                        ask_quit(&quit.0, root, &quit.1, &quit.2, &cleanups);
                    }));
                });
            }
            Act::Retry(link) => drop(blocking(move || link.retry())),
            Act::RetryNarration(session, retry) => {
                let report = natives.clone();
                drop(blocking(move || {
                    (retry.0)();
                    drop(report.try_send(NativeEvent::NarrationRetried(session)));
                }));
            }
        };
        spawn(shell::serve(
            link,
            chat,
            cuts,
            pulls.clone(),
            events,
            heard,
            drawing,
            Os::REPORT,
            acts,
            move |next| match next {
                Next::ChatChanged => conversation.changed(),
                Next::Tasks(cards) => shared_view.show_tasks(cards),
                Next::Renamed(thread, notice) => shared_view.renamed(thread, notice),
                Next::Compose(told) => shared_view.told(told),
                Next::Composer(composer) => shared_view.composer(*composer),
                Next::PickImage { id, room } => {
                    let natives = poster.clone();
                    root.run(|| shared_view.pick_image(id, room, natives));
                }
                Next::SealImages(seals) => {
                    let route = poster.clone();
                    drop(blocking(move || {
                        for seal in seals {
                            let (id, sealed) = seal.run();
                            route.try_send(NativeEvent::ImageSealed(id, sealed)).ok();
                        }
                    }));
                }
                Next::DockPlaced(placed) => {
                    geometry.set(placed);
                    panel.placed(placed);
                    drop(run_on_main_thread(move || shell::seat::dock(placed)));
                    hold_peek(placed, &poster);
                }
                Next::Kumo(facts) => kumo.set(facts),
                Next::CapturePull(stamp, link) => {
                    let poster = poster.clone();
                    let abort = move || {
                        drop(poster.try_send(NativeEvent::Pull(
                            stamp,
                            shell::pointer::PullInput::Aborted,
                        )));
                    };
                    let missed = abort.clone();
                    ask(
                        move || {
                            if link.is_quitting() || link.restarting() || !Os::grant_pull(stamp) {
                                abort();
                            }
                            Some(())
                        },
                        None,
                        root,
                        move |delivered| {
                            if delivered != Some(Some(())) {
                                missed();
                            }
                        },
                    );
                }
                Next::Heard(level) => hold_level.set(level),
                Next::ChordDown => chords.update(|count| *count += 1),
                Next::Screen(next) => {
                    picture_screen(&next, conversation);
                    show(*next);
                }
                Next::Connections(next) => {
                    if settings
                        .connections
                        .with_untracked(|old| old.challenge != next.challenge)
                    {
                        settings.copy_failed.set(None);
                    }
                    settings.connections.set(*next);
                }
                Next::CopyConnectionCode(challenge) => clipboard::copy(challenge, settings),
                Next::Microphone(work) if Os::MICROPHONES => Os::microphones(&poster, work),
                Next::Microphone(_) => {}
                Next::Grant(effect) => grant(effect, &poster, &grant_helper),
                Next::GrantAnchor(id, anchor) => grant_helper.anchor(id, anchor),
                Next::GrantPoll(id, grant, read) => {
                    let natives = poster.clone();
                    let tell = move |report| drop(natives.try_send(NativeEvent::Grant(report)));
                    Os::poll(tell, id, grant, read);
                }
                Next::Document(document) => open_document(root, document, &poster),
                Next::Login(change) => {
                    let route = poster.clone();
                    drop(blocking(move || {
                        let refused = change.is_some_and(|to| !Os::set_login(to));
                        route
                            .try_send(NativeEvent::Login(Os::login(), refused))
                            .ok();
                    }));
                }
                Next::Monitors(gesture) => {
                    let route = poster.clone();
                    drop(blocking(move || {
                        let monitors = Os::MONITORS.and_then(|read| read());
                        route
                            .try_send(NativeEvent::Monitors(gesture, monitors))
                            .ok();
                    }));
                }
                Next::ProfileFolder => open_profile_folder(root, &poster),
                Next::Shortcut(next) => {
                    if shortcut::advance(next.route.serial) {
                        Os::route(next.route);
                    }
                    shortcut.set(next);
                }
                Next::Escape(want) => drop(run_on_main_thread(move || <Os as Keys>::escape(want))),
                Next::TalkEscape(gesture) => {
                    drop(run_on_main_thread(move || {
                        <Os as Keys>::release_talk(gesture);
                    }));
                }
                Next::Listen(listen) => root.run(|| hold_source::listen(*listen, &poster)),
                Next::Join(join) => root.run(|| hold_source::join(*join, &poster)),
                Next::Check(ask) => root.run(|| check_source::run(ask, &poster)),
                Next::Drawable(most) => appearance.drawable.set(most),
                Next::Appearance(saved) => appearance.apply(saved, preset.and_then(|p| p.look)),
                Next::Taskbar(attempt, session) => {
                    if !taskbar_quit.begun() {
                        let route = poster.clone();
                        let due = Instant::now() + ANSWER;
                        ask(
                            move || {
                                Some(
                                    Os::SET_TASKBAR
                                        .filter(|_| session.open() && Instant::now() < due)
                                        .map_or(TaskbarApplication::Unconfirmed, |set| {
                                            set(Some(attempt))
                                        }),
                                )
                            },
                            Some(due),
                            root,
                            move |answer| {
                                drop(route.try_send(NativeEvent::Taskbar(
                                    attempt,
                                    answer.flatten().unwrap_or(TaskbarApplication::Unconfirmed),
                                )));
                            },
                        );
                    }
                }
                Next::Announce(said) => drop(speech.try_send((said, Instant::now() + ANSWER))),
                Next::PeekCopy(lines) => copy.set(lines),
                Next::Present(want) => drop(run_on_main_thread(move || Os::present(want))),
                Next::SettleBar(id) => {
                    drop(run_on_main_thread(move || Os::settle(id)));
                }
                Next::Post(next) => post(&next, &poster, root, marker),
                Next::Offer(id) => offer(id, &poster, root),
                Next::Typing(ask) => panel.ask(ask),
                Next::DismissAvailable(available) => panel.dismiss_available.set(available),
                Next::DismissOffer(serial, offer) => panel.dismiss_offer(serial, offer),
                Next::DismissAgain {
                    opening,
                    serial,
                    offer,
                } => panel.dismiss_again(opening, serial, offer),
                Next::DismissEscape(serial) => panel.dismiss_escape(serial),
                Next::TypingPlaced(ask, permit) => panel.ask_placed(ask, Some(permit)),
                Next::Window(ask) => popout.ask(ask),
                Next::ReadKeptWindow => reopen_left_window(&poster),
                Next::KeepWindow(true) => keep_window(),
                Next::KeepWindow(false) => Storage::remove_item(WINDOW_OPEN),
                Next::Tray(shell::tray::Ask::Menu(ticket, at, shows)) => {
                    Os::tray_menu(ticket, at, shows, root, &poster);
                }
                Next::TrayGiveBack => drop(run_on_main_thread(Os::tray_give_back)),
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
        let dock = window()
            .id("main")
            .attributes(dock_window_attributes())
            .on_close_press(move |_| close())
            .content(move || {
                current_window().hide();
                crate::ui::attention::watch_dock();
                let marker = native(DOCK_MARKER).element_ref(&marker);
                dock_view::content(
                    marker,
                    geometry,
                    facts,
                    preset,
                    mood,
                    copy,
                    reveal,
                    (backdrop, appearance.saved),
                    (hold_level, spoken.clone()),
                    chords,
                    pulls.clone(),
                )
            });
        dock.into_element()
    }
}

/// The open app window, under the pump's id for it.
#[derive(PartialEq)]
struct AppWindow {
    id: u64,
    window: WindowRef,
    admitted: Cell<bool>,
}

impl AppWindow {
    fn switchable(&self) -> Option<(WindowState, WindowRef)> {
        let state = self.window.state()?;
        if state.visible || state.minimized {
            self.admitted.set(true);
        }
        self.admitted.get().then(|| (state, self.window.clone()))
    }
}

pub(super) fn picture_screen(screen: &Screen, conversation: Conversation) {
    if <Os as crate::platform::Panels>::OWN_FILE_WINDOW && erase_view::inert(screen.status) {
        drop(run_on_main_thread(
            <Os as crate::platform::Panels>::close_file_window,
        ));
    }
    if screen.link != LinkState::Restarting {
        conversation.erase_status(screen.status);
    }
}

/// What the root does with each screen the pump hands it: shows it in the one app window.
fn app_shower(
    root: Owner,
    natives: Sender<NativeEvent>,
    settings: Settings,
    popout: Rc<popout::Popout>,
    question: impl Fn() -> bool + 'static,
) -> impl Fn(Screen) {
    let screen = settings.screen;
    let app = signal(None::<Rc<AppWindow>>);
    let again = natives.clone();
    let quitting = Rc::clone(&popout.quitting);
    Os::watch_normal_windows(
        move || {
            [
                app.get().and_then(|app| app.switchable()),
                popout.switchable(),
            ]
        },
        move || quitting.get() || question(),
        move || drop(again.try_send(NativeEvent::ReopenApp)),
    );
    let tried = Cell::new(0_u64);
    move |next: Screen| {
        let (page, id) = (next.page, next.window);
        if page == Page::Maintenance
            && screen.with_untracked(|s| s.page != page)
            && let Some(current) = app.get_untracked()
            && current.id == id
        {
            current.window.focus();
        }
        screen.set(next);
        show_app((page, id), root, (app, &tried), settings, &natives);
    }
}

/// Opens the app window for `page` under the pump's `id`, or closes it for
/// `Hidden` or an older id. Each id gets one window: one that isn't open by [`APP_SHOWN_BY`] is
/// reported `Unshown` under its id and never opened again, so the pump can tell it apart.
fn show_app(
    (page, id): (Page, u64),
    root: Owner,
    (app, tried): (Signal<Option<Rc<AppWindow>>>, &Cell<u64>),
    settings: Settings,
    natives: &Sender<NativeEvent>,
) {
    if let Some(current) = app.get_untracked() {
        if current.id == id && page != Page::Hidden {
            return;
        }
        app.set(None);
        current.window.close();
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
            erase_view::content(id, settings, tell.clone(), onboard.clone(), retry.clone())
        });
    let Some(window) = open_window(declared) else {
        unshown();
        return;
    };
    Os::opened();
    app.set(Some(Rc::new(AppWindow {
        id,
        window,
        admitted: Cell::new(false),
    })));
    root.run(|| {
        spawn(async move {
            timer(APP_SHOWN_BY).await;
            if let Some(current) = app.get_untracked()
                && current.id == id
                && current.window.state().is_none()
            {
                app.set(None);
                current.window.close();
                unshown();
            }
        })
    });
}

/// Ends a start whose drawing owner didn't start, though the shell must draw, the moment that is
/// known: before any other root work, and with nothing (a log write, a release, a thread) that
/// could hold the exit back until the backstop's 124, which the brain counts as a crash. `end`
/// exits with `SHELL_EXIT_REFUSED`, whose receipt the brain logs; Windows' release is a no-op and
/// the Mac's first touch hasn't run yet.
fn refuse(end: fn(u8)) {
    end(constants::SHELL_EXIT_REFUSED);
}

/// Ends the process with `code`, not `run_app`'s own.
fn end_process(code: u8) {
    std::process::exit(i32::from(code));
}

fn watch_platform(
    link: Option<LinkHandle>,
    route: Sender<NativeEvent>,
    cuts: CutView,
) -> Receiver<()> {
    if link.is_none() {
        crate::platform::note_failure(|| tracing::error!("can't start the link"));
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
        Os::fullscreen_start(&route);
        // The mouse worker makes its window on its own thread, and a start before that refuses.
        Os::screen_prepare(&route);
        if let Some(link) = link {
            shell::fence_stops(link.input_fence());
            <Os as Keys>::watch(link, route, cuts);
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
    let due = next.due;
    let node = marker.node();
    let route = natives.clone();
    let natives = natives.clone();
    ask(
        move || {
            if let Op::Place(_) = request.op {
                let state = Os::prepare_place(request.surface, move |ready| {
                    let event = if ready {
                        NativeEvent::PlaceReady(request)
                    } else {
                        NativeEvent::Receipt(request.answer(Outcome::Failed(Failure::Os)))
                    };
                    route.try_send(event).ok();
                });
                if state != Poll::Ready(Outcome::Done) {
                    return Some(state.map(|outcome| request.answer(outcome)));
                }
            }
            Os::answer(request, node).map(Poll::Ready)
        },
        due,
        root,
        move |answered| {
            let event = match answered {
                None => NativeEvent::Due,
                Some(Some(Poll::Ready(receipt))) => NativeEvent::Receipt(receipt),
                Some(Some(Poll::Pending)) => {
                    let at = due.expect("a placement has a deadline");
                    spawn(async move {
                        timer_until(at).await;
                        natives.try_send(NativeEvent::Due).ok();
                    });
                    return;
                }
                Some(None) => NativeEvent::Receipt(request.answer(Outcome::Failed(Failure::Lost))),
            };
            // A pump that has ended needs no answer.
            natives.try_send(event).ok();
        },
    );
}

/// Applies one of the capture exclusion's asks on the UI thread and hands the pump its reply, as
/// `Lost` if it never comes back.
fn exclude(asked: Ask, held: Option<Held>, natives: &Sender<NativeEvent>, root: Owner) {
    let natives = natives.clone();
    ask(
        move || Some(Os::exclude(asked.slot, asked.op, held)),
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

/// Brings back the window the last run left open where the system brings an app's windows back.
/// The record is spent here; the window's next open writes it again.
fn reopen_left_window(natives: &Sender<NativeEvent>) {
    if Storage::get_item(WINDOW_OPEN).is_none() {
        return;
    }
    Storage::remove_item(WINDOW_OPEN);
    let natives = natives.clone();
    drop(blocking(move || {
        if <Os as crate::platform::Panels>::popout_reopens() {
            natives.try_send(NativeEvent::ReopenWindow).ok();
        }
    }));
}

/// Keeps that the window is open, for the next start.
fn keep_window() {
    if Storage::set_item(WINDOW_OPEN, "open").is_err() {
        drop(blocking(|| {
            tracing::warn!("the open window wasn't kept for the next start");
        }));
    }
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
    let tick = route.clone();
    let mood = dock_view::mood(facts, preset, move || {
        tick.try_send(NativeEvent::Tick).ok();
    });
    let strings = catalog();
    effect(move || {
        Os::tooltip(strings.dock_tooltip(mood.get().word()), &route);
    });
    mood
}

/// Tells the pump the scene palette of the look as shown, Match system resolved, now and whenever
/// it changes.
fn shown_palette(route: Sender<NativeEvent>) {
    let shown_dark = computed(dark);
    effect(move || {
        let theme = if shown_dark.get() {
            Theme::default()
        } else {
            Theme::light()
        };
        route.try_send(NativeEvent::Palette(Arc::new(theme))).ok();
    });
}

/// Tells the pump how much the system lets drawings move, now and whenever that changes.
fn shown_motion(route: Sender<NativeEvent>) {
    let reduced = computed(reduce_motion);
    effect(move || {
        let motion = if reduced.get() {
            Motion::Reduced
        } else {
            Motion::Full
        };
        route.try_send(NativeEvent::Motion(motion)).ok();
    });
}

/// Whether a Gate launch's preset holds the peek open: any preset that doesn't name the bar.
pub(super) fn holds_peek() -> bool {
    KUMO.get().is_some_and(|preset| !preset.bar)
}

/// Unless it names the bar, a preset holds the peek open at each placement.
fn hold_peek(placed: Option<DockGeometry>, natives: &Sender<NativeEvent>) {
    if placed.is_some() && holds_peek() {
        natives
            .try_send(NativeEvent::Pointer(PeekEvent::HoverEntered))
            .ok();
    }
}

/// Tells the pump `Tick` whenever the output owner changes, so the chat reads the playback
/// frontier the speaker worker published.
fn playback_wakes(link: Option<&LinkHandle>, natives: &Sender<NativeEvent>, root: Owner) {
    let Some(link) = link else { return };
    let (changes, natives) = (link.output().changes(), natives.clone());
    root.run(|| {
        spawn(async move {
            while changes.recv().await.is_ok() {
                natives.try_send(NativeEvent::Tick).ok();
            }
        })
    });
}

/// Sends `NativeEvent::Woke` for `at` when its timer comes, from a task `root` owns.
fn wake(at: Instant, natives: &Sender<NativeEvent>, root: Owner) {
    let natives = natives.clone();
    root.run(|| {
        spawn(async move {
            timer_until(at).await;
            natives.try_send(NativeEvent::Woke(at)).ok();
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
/// until `RETIRE_DEADLINE` from the ask, then for the binding's retire and the backend's release,
/// then calls `quit()`, once, in a task `root` owns.
fn ask_quit(
    owner: &Quit,
    root: Owner,
    natives: &Sender<NativeEvent>,
    panel: &Rc<panel::Panel>,
    cleanups: &Receiver<()>,
) {
    leave(owner.begin(), None, root, natives, panel, cleanups);
}

/// The one way out, quit or restart, once `begun` is the first ask's.
fn leave(
    begun: Option<Begun>,
    tray: Option<u64>,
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
    let taskbar = natives.clone();
    drop(run_on_main_thread(move || {
        Os::cancel_pull();
        shell::seat::quit();
        Os::backdrop_stop();
        if let Some(set) = Os::SET_TASKBAR
            && set(None) != TaskbarApplication::Applied
        {
            drop(taskbar.try_send(NativeEvent::Noted("the taskbar button couldn't be removed")));
        }
    }));
    let asked = Instant::now();
    let (drawn, proved) = async_channel::bounded::<()>(1);
    let told = natives.try_send(NativeEvent::QuitBegun(drawn)).is_ok();
    let natives = natives.clone();
    let cleanups = cleanups.clone();
    root.run(|| {
        spawn(async move {
            let update = matches!(begun, Begun::Update(_));
            // A restart the link decides while the quit is under way still ends as one.
            let restart = match begun {
                Begun::Restart => true,
                Begun::Finish(link) | Begun::Update(link) => {
                    let decided = link.clone();
                    // Quit goes on however the wait ended.
                    let _ended = blocking(move || match GATE_DEADLINE.get() {
                        Some(&limit) => link.finish_gate_quit(tray, asked, limit),
                        None => link.finish_quit(),
                    })
                    .await;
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
            let _released = blocking(Os::release).await;
            if restart {
                // `run_app` ends the process with 0 or 1 on its own, so the restart's code can't
                // wait for it.
                Os::restart();
            } else if update {
                // The install has its own limit, past the quit's grace; then the app opens again.
                let installing = || {
                    if let Some(backstop) = BACKSTOP.get() {
                        backstop.tell(Order::Installing(Instant::now()));
                    }
                };
                if matches!(
                    blocking(move || Os::install_now(installing)).await,
                    Ok(true)
                ) {
                    nsh_core::element::desktop::restart();
                }
            }
            quit();
        })
    });
}

/// Sends every quit request `NativeShell` hears to the pump's Quit, the tray's own: the app menu's,
/// Command-Q, the Dock's, and those the backend asks of the system, so a logout quits as the
/// tray's Quit does. The pump answers with the shell's quit or `Ask::Declined`. With no pump left
/// to decide, `quit` goes on.
pub(crate) fn hear_quits(natives: Sender<NativeEvent>, quit: impl Fn() + 'static) {
    on_quit_request(move || {
        if natives.try_send(NativeEvent::Picked(Pick::Quit)).is_err() {
            quit();
        }
    });
    set_quit_mode(QuitMode::Explicit);
    set_quit_request_options(Os::quit_requests());
}

/// Retires the binding on the UI thread while it still pumps, before the framework quits: the
/// pump asks the retire and drops `told` once nothing is owed, or asked it as it ended; then a
/// barrier sweeps render's host panels and drops the watch sources and the root's cleanup sender
/// on the UI thread, after the retire. The logger ends after the dock's sender drops and its last
/// write finishes. All of this ends by `ANSWER`, and quit goes on either way.
async fn retire(natives: &Sender<NativeEvent>, cleanups: Receiver<()>) {
    let (told, settled) = async_channel::bounded::<()>(1);
    let asked = natives.try_send(NativeEvent::Quitting(told)).is_ok();
    shell::retired(
        asked.then_some(async move { settled.recv().await }),
        || async move {
            let stopped = run_on_main_thread(|| {
                kumochi_render::retire_all();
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

/// Runs the root until the app quits, reading what a Gate launch asked for from `launch`.
pub(crate) fn run(launch: &Launch, deadline: Option<Instant>, backstop: Backstop) -> ExitCode {
    if constants::SCOPED_GATE
        && let Some(limit) = deadline
    {
        GATE_DEADLINE
            .set(limit)
            .expect("a scoped shell starts once");
    }
    BACKSTOP
        .set(backstop)
        .expect("the app runs once in a process");
    if let Some(after) = launch.open_typing_after {
        OPEN_TYPING.set(after).ok();
    }
    if let Some(preset) = launch.kumo {
        KUMO.set(preset).ok();
    }
    if launch.draw_timing {
        DRAW_TIMING.set(()).ok();
    }
    // The engine makes the props as it mounts the root, which can come late: only what's left then,
    // so the quit can trail the deadline by the one commit before the view's timer starts.
    let look = KUMO
        .get()
        .and_then(|preset| preset.look)
        .unwrap_or_default();
    let live_budget = launch.live_budget;
    let root = Root::new::<EmptyApp>(move || EmptyAppProps {
        quit_after_ms: deadline.map(|deadline| {
            let left = deadline.saturating_duration_since(Instant::now());
            u64::try_from(left.as_millis()).unwrap_or(u64::MAX)
        }),
        live_budget,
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
    Os::run(root)
}

#[cfg(test)]
#[path = "app_tests.rs"]
pub(in crate::platform) mod tests;

/// How long the admitted profile folder stays held for an open that hasn't answered, so a file
/// request that never answers can't keep it until the root ends.
const FOLDER_HELD: Duration = Duration::from_secs(5);

/// Opens the profile's folder in the system's file manager, telling `natives` if it wasn't there
/// to open or didn't open. Only the platform's profile folder is ever opened.
fn open_profile_folder(root: Owner, natives: &Sender<NativeEvent>) {
    let failed = natives.clone();
    root.run(|| {
        drop(spawn(async move {
            let opened = match blocking(kumochi_shell_core::platform::profile_folder).await {
                // shortcut: the file manager looks the path up again itself, so the held folder
                // pins only its own name until the open answers; hand it the folder by identity
                // if the platform's file request ever takes one.
                Ok(Some(folder)) => {
                    let open = open_path(folder.path().to_owned());
                    opened_holding(folder, async { open.await.is_ok() }, timer(FOLDER_HELD)).await
                }
                Ok(None) | Err(_) => false,
            };
            if !opened {
                drop(failed.try_send(NativeEvent::ProfileFolderFailed));
            }
        }));
    });
}

/// `open`'s answer, holding `held` until `open` answers or `due` passes, whichever comes first.
async fn opened_holding<T>(
    held: T,
    open: impl Future<Output = bool>,
    due: impl Future<Output = ()>,
) -> bool {
    let mut open = pin!(open);
    let first = before(open.as_mut(), due).await;
    drop(held);
    match first {
        Some(opened) => opened,
        None => open.await,
    }
}

/// Opens a packaged `document` in the system's viewer, telling `natives` if it
/// couldn't. Only a `Document` names what opens.
fn open_document(root: Owner, document: Document, natives: &Sender<NativeEvent>) {
    let failed = natives.clone();
    root.run(|| {
        drop(spawn(async move {
            let opened = match document.path() {
                Some(path) => open_path(path).await.is_ok(),
                None => false,
            };
            if !opened {
                drop(failed.try_send(NativeEvent::DocumentFailed));
            }
        }));
    });
}
