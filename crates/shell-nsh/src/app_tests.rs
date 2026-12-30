use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use kumochi_shell_core::onboarding::Welcome;
use nsh_core::access::Access;
use nsh_core::animation::Animator;
use nsh_core::element::{
    Component, NoEvent, ParentElement, Root, Scope, image, video, video_file, view, web_view,
};
use nsh_core::{Core, MountItem, NativeProps, Points, Size, VideoFile, WebSource};

use super::*;

#[cfg(target_os = "macos")]
mod mac_switcher {
    use super::*;
    use crate::platform::Panels;
    use crate::platform::TextEngine;
    use crate::platform::macos::{Mac, POLICY_SETTER, hold_keyboard};
    use crate::platform::shell::TypingAsk;
    use kumochi_shell_core::onboarding::Welcome;
    use kumochi_shell_core::presence::wanted::{Effect, Event, Surfaces, Tab};
    use kumochi_shell_core::voice::level::VoiceLevel;
    use nsh_core::desktop::{CloseReason, DesktopCommand, WindowEvent, WindowRequest, WindowState};
    use nsh_core::{Command, EventKind, EventPayload, NodeId};
    use nsh_platform_macos::objc2_app_kit::NSApplicationActivationPolicy as Policy;

    thread_local! {
        static POLICIES: RefCell<Vec<Policy>> = const { RefCell::new(Vec::new()) };
        static REFUSE: Cell<u8> = const { Cell::new(0) };
        static OPEN_APP: Cell<bool> = const { Cell::new(false) };
    }

    fn applied(core: &mut Core<TextEngine>) -> Vec<Policy> {
        for task in core.take_main_thread_tasks() {
            task.run();
        }
        core.run_component_tasks();
        POLICIES.take()
    }

    struct Setup;

    impl Component for Setup {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let (natives, reports) = async_channel::unbounded();
            let root = Owner::current();
            let settings = Settings::new(shortcut_section);
            let popout = popout::Popout::new(
                root,
                natives.clone(),
                surface_view::ViewState::new(),
                signal(Mood::Ready),
                settings,
                HeaderKumo {
                    facts: computed(|| shell::Told::UNLINKED),
                    spoken: VoiceLevel::default(),
                },
                Rc::default(),
            );
            let show = app_shower(root, natives, settings, Rc::clone(&popout), || false);
            show(Screen {
                page: Page::Welcome(Welcome::Greeting),
                window: 1,
                ..Screen::default()
            });
            spawn(async move {
                while let Ok(event) = reports.recv().await {
                    if matches!(event, NativeEvent::ReopenApp) {
                        OPEN_APP.set(true);
                    }
                    if matches!(event, NativeEvent::Erase(Press::Close { window: 1 })) {
                        show(Screen::default());
                        break;
                    }
                }
            });
            let [
                Some(Effect::ShowWindow {
                    generation,
                    landing,
                }),
                ..,
            ] = Surfaces::default().step(Instant::now(), Event::OpenWindow(Tab::Settings))
            else {
                panic!("Settings requested a pop-out");
            };
            popout.ask(shell::WindowAsk::Show {
                generation,
                landing,
            });
            view()
        }
    }

    fn commands(core: &mut Core<TextEngine>) -> impl Iterator<Item = (NodeId, DesktopCommand)> {
        core.commit()
            .into_iter()
            .flat_map(|batch| batch.items)
            .filter_map(|item| match item {
                MountItem::Command {
                    id,
                    command: Command::Desktop(command),
                } => Some((id, *command)),
                _ => None,
            })
    }

    fn reopen(core: &mut Core<TextEngine>) -> Vec<NodeId> {
        core.reopened();
        commands(core)
            .filter_map(|(id, command)| {
                assert_ne!(
                    command,
                    DesktopCommand::Request(WindowRequest::Focus),
                    "a delayed reopen must never force activation"
                );
                (command == DesktopCommand::Request(WindowRequest::Reopen)).then_some(id)
            })
            .collect()
    }

    fn notify(core: &mut Core<TextEngine>, id: NodeId, event: WindowEvent) {
        core.component_event(
            id,
            EventKind::Window,
            &EventPayload::Window(Box::new(event)),
        );
        core.run_component_tasks();
        let _ = core.commit();
    }

    fn mounted() -> (Core<TextEngine>, NodeId, NodeId) {
        POLICY_SETTER.set(Some(|policy| {
            POLICIES.with_borrow_mut(|policies| policies.push(policy));
            let refusals = REFUSE.get();
            REFUSE.set(refusals.saturating_sub(1));
            refusals == 0
        }));
        let mut core = Core::new(
            TextEngine::default(),
            Size::new(Points(440.0), Points(620.0)),
        );
        core.set_environment(nsh_core::element::Environment {
            os: nsh_core::platform::Os::MacOs,
            ..Default::default()
        });
        core.set_tokens(theme::tokens().expect("the product theme"));
        core.mount_root(&Root::of::<Setup>());
        let opened: std::collections::HashMap<_, _> = commands(&mut core)
            .filter_map(|(id, command)| match command {
                DesktopCommand::OpenWindow(open) => Some((open.options.id, id)),
                _ => None,
            })
            .collect();
        let welcome = opened["welcome"];
        let popout = opened["popout"];
        assert!(reopen(&mut core).is_empty(), "neither window has arrived");
        assert_eq!(applied(&mut core), [Policy::Accessory]);
        (core, welcome, popout)
    }

    #[test]
    fn a_dock_reopen_without_a_normal_window_asks_the_shell_to_open() {
        OPEN_APP.set(false);
        let (mut core, _, _) = mounted();
        core.run_component_tasks();
        assert!(OPEN_APP.take());
    }

    #[test]
    fn a_dock_reopen_reaches_the_minimized_welcome_window_but_prefers_a_shown_popout() {
        let (mut core, welcome, popout) = mounted();
        let mut minimized = WindowState::default();
        minimized.minimized = true;
        let mut shown = WindowState::default();
        shown.visible = true;
        let state = |state| WindowEvent::State(Box::new(state));
        let close = WindowEvent::ClosePress {
            reason: CloseReason::default(),
        };
        notify(&mut core, welcome, state(minimized));
        assert_eq!(applied(&mut core), [Policy::Regular]);
        assert_eq!(reopen(&mut core), [welcome]);
        notify(&mut core, popout, state(shown));
        assert_eq!(reopen(&mut core), [popout]);
        notify(&mut core, welcome, close.clone());
        notify(&mut core, popout, state(minimized));
        assert_eq!(reopen(&mut core), [popout], "Welcome retired");
        notify(&mut core, popout, state(shown));
        assert_eq!(reopen(&mut core), [popout]);
        assert_eq!(applied(&mut core), Vec::<Policy>::new());
        notify(&mut core, popout, close);
        assert_eq!(applied(&mut core), [Policy::Accessory]);
        assert!(
            reopen(&mut core).is_empty(),
            "a hiding pop-out stays retired"
        );
    }

    #[test]
    fn welcome_waits_for_first_show_but_stays_switchable_through_app_hide() {
        let (mut core, welcome, popout) = mounted();
        let state = |state| WindowEvent::State(Box::new(state));
        let hidden = WindowState::default();
        let mut shown = hidden;
        shown.visible = true;
        let mut minimized = hidden;
        minimized.minimized = true;
        let close = WindowEvent::ClosePress {
            reason: CloseReason::default(),
        };
        notify(&mut core, welcome, state(hidden));
        let pending = applied(&mut core);
        notify(&mut core, popout, state(shown));
        notify(&mut core, popout, state(minimized));
        assert_eq!(reopen(&mut core), [popout], "Welcome is still pending");
        assert!(pending.is_empty(), "a pre-frame state must stay accessory");
        assert_eq!(applied(&mut core), [Policy::Regular]);
        notify(&mut core, welcome, state(shown));
        notify(&mut core, welcome, state(hidden));
        notify(&mut core, popout, close.clone());
        assert_eq!(reopen(&mut core), [welcome], "Hide is not retirement");
        assert_eq!(applied(&mut core), Vec::<Policy>::new());
        notify(&mut core, welcome, close);
        assert_eq!(applied(&mut core), [Policy::Accessory]);
        assert_eq!(reopen(&mut core), Vec::<NodeId>::new());
    }

    #[test]
    fn a_refused_policy_gets_one_fresh_turn_unless_superseded() {
        let (mut core, welcome, popout) = mounted();
        let mut state = WindowState::default();
        state.visible = true;
        let shown = WindowEvent::State(Box::new(state));
        let close = WindowEvent::ClosePress {
            reason: CloseReason::default(),
        };
        for (event, policy) in [
            (shown.clone(), Policy::Regular),
            (close.clone(), Policy::Accessory),
        ] {
            notify(&mut core, welcome, event);
            REFUSE.set(1);
            assert_eq!(applied(&mut core), [policy]);
            assert_eq!(applied(&mut core), [policy]);
            assert_eq!(applied(&mut core), Vec::<Policy>::new());
        }
        notify(&mut core, popout, shown);
        REFUSE.set(1);
        assert_eq!(applied(&mut core), [Policy::Regular]);
        notify(&mut core, popout, close);
        assert_eq!(applied(&mut core), [Policy::Accessory]);
    }

    /// The typing panel lets go of the keyboard `opening` held; what the policy requests then
    /// ask `AppKit` until they settle.
    fn released(core: &mut Core<TextEngine>, opening: u64) -> Vec<Policy> {
        let hide = TypingAsk::Hide {
            opening,
            restore: true,
        };
        assert_eq!(<Mac as Panels>::hide(&hide), Some(true));
        (0..4).flat_map(|_| applied(core)).collect()
    }

    /// The Accessory drop that waited for the typing panel (OSC-1874) gets the same one fresh turn
    /// as any refused policy once the panel lets go, with no other opening; a second refusal ends
    /// it with the immediate path's warning.
    #[test]
    fn a_policy_waiting_for_the_panel_gets_one_fresh_turn_when_released() {
        let (mut core, welcome, popout) = mounted();
        let mut state = WindowState::default();
        state.visible = true;
        let shown = WindowEvent::State(Box::new(state));
        let close = WindowEvent::ClosePress {
            reason: CloseReason::default(),
        };
        for (opening, window, refusals) in [(1, welcome, 1), (2, popout, 2)] {
            notify(&mut core, window, shown.clone());
            assert_eq!(applied(&mut core), [Policy::Regular]);
            hold_keyboard(opening);
            notify(&mut core, window, close.clone());
            assert_eq!(applied(&mut core), Vec::<Policy>::new());
            REFUSE.set(refusals);
            assert_eq!(
                released(&mut core, opening),
                [Policy::Accessory, Policy::Accessory]
            );
            assert_eq!(REFUSE.get(), 0);
        }
    }

    /// A newer request retires the one waiting for the panel, even when the panel lets go before
    /// the newer one reaches the main thread.
    #[test]
    fn a_newer_policy_wins_over_one_waiting_for_the_panel() {
        let (mut core, welcome, popout) = mounted();
        let mut state = WindowState::default();
        state.visible = true;
        let shown = WindowEvent::State(Box::new(state));
        notify(&mut core, welcome, shown.clone());
        assert_eq!(applied(&mut core), [Policy::Regular]);
        hold_keyboard(1);
        notify(
            &mut core,
            welcome,
            WindowEvent::ClosePress {
                reason: CloseReason::default(),
            },
        );
        assert_eq!(applied(&mut core), Vec::<Policy>::new());
        notify(&mut core, popout, shown);
        assert_eq!(released(&mut core, 1), [Policy::Regular]);
    }
}

/// The replay follows each system's shell rows: a Windows Gate shell and Mac first light's Dev
/// debug shell replay only with the flag, and a Windows release shell never. The live presenter
/// follows a stage that hosts, so a release shell's normal app draws too, and a stage that
/// doesn't host draws only for the replay.
#[test]
fn the_launch_s_mode_follows_each_system_s_shell_rows() {
    use constants::{ProductIdentity, Side, StartMode, draw_admission};
    use kumochi_protocol::platform::Os;
    use kumochi_shell_core::presence::role::{Report, Role};

    let windows_gate = |asked| {
        draw_admission(
            Side::Shell,
            Os::Windows,
            ProductIdentity::GATE,
            false,
            false,
            false,
            asked,
        )
    };
    let mac_first_light = |asked| {
        draw_admission(
            Side::Shell,
            Os::MacOs,
            ProductIdentity::DEV,
            true,
            false,
            true,
            asked,
        )
    };
    let windows_release = |asked| {
        draw_admission(
            Side::Shell,
            Os::Windows,
            ProductIdentity::RELEASE,
            false,
            false,
            false,
            asked,
        )
    };
    assert_eq!(mode_for(Some(&()), windows_gate), StartMode::Draw);
    assert_eq!(mode_for(None, windows_gate), StartMode::Normal);
    assert_eq!(mode_for(Some(&()), mac_first_light), StartMode::Draw);
    assert_eq!(mode_for(None, mac_first_light), StartMode::Normal);
    assert_eq!(mode_for(Some(&()), windows_release), StartMode::Normal);
    assert_eq!(
        mode_for(None, windows_release),
        StartMode::Normal,
        "no replay"
    );
    let windows = Report::wired(&[Role::Drawing]);
    let mac = Report::wired(&[Role::Surfaces, Role::Escape, Role::Drawing]);
    assert!(
        crate::drawing::draws(windows, true, mode_for(None, windows_release)),
        "the normal app gets a presenter"
    );
    assert!(
        !crate::drawing::draws(mac, false, mode_for(None, mac_first_light)),
        "a stage that doesn't host gets none"
    );
    assert!(
        crate::drawing::draws(mac, false, mode_for(Some(&()), mac_first_light)),
        "first light's replay does"
    );
}

/// The events logged while [`Logged`] is the default, and how many there were when the refusal
/// ended the process.
static LOGGED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ENDED: std::sync::Mutex<Vec<(u8, usize)>> = std::sync::Mutex::new(Vec::new());

/// Counts every event in [`LOGGED`].
struct Logged;

impl tracing::Subscriber for Logged {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        LOGGED.fetch_add(1, Ordering::SeqCst);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// A refused start ends with the code the brain reads as no crash before it does anything else,
/// a log write included, which could stall until the backstop's 124.
#[test]
fn a_refused_start_ends_with_the_refusal_code_before_anything_else() {
    fn end(code: u8) {
        let logged = LOGGED.load(Ordering::SeqCst);
        ENDED.lock().expect("unpoisoned").push((code, logged));
    }
    tracing::subscriber::with_default(Logged, || {
        tracing::info!("the subscriber counts");
        assert_eq!(LOGGED.load(Ordering::SeqCst), 1);
        refuse(end);
    });
    assert_eq!(
        *ENDED.lock().expect("unpoisoned"),
        [(constants::SHELL_EXIT_REFUSED, 1)],
        "nothing logged before the exit"
    );
}

#[test]
fn the_dock_window_is_a_click_through_overlay_that_never_takes_focus() {
    let a = dock_window_attributes();
    assert_eq!(
        (
            a.close_on_press,
            a.frame,
            a.level,
            a.pointer_events,
            a.transparent,
            a.workspaces
        ),
        (
            Some(false),
            Some(WindowFrameStyle::None),
            Some(WindowLevel::AboveDock),
            Some(WindowPointerEvents::None),
            Some(true),
            Some(Workspaces::All)
        )
    );
    assert_eq!(
        [
            a.resizable,
            a.movable,
            a.minimizable,
            a.maximizable,
            a.focusable,
            a.activate,
            a.taskbar,
            a.shadow
        ],
        [Some(false); 8]
    );
    assert_eq!(
        a.closable, None,
        "the quit's close route is the framework's own"
    );
}

const REMOTE: &str = "https://example.invalid/kumo";

struct Remote;

impl Component for Remote {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        view()
            .child(image(REMOTE))
            .child(video(REMOTE.to_owned()))
            .child(web_view(REMOTE.to_owned()))
    }
}

/// The sources a remote image, video and web view mount with under `access`.
fn remote_sources(access: Access) -> Vec<Option<String>> {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        Size::new(Points(440.0), Points(500.0)),
    );
    core.set_access(Arc::new(access));
    core.mount_root(&Root::new::<Remote>(|| ()));
    core.commit()
        .expect("mounted")
        .items
        .iter()
        .filter_map(|item| match item {
            MountItem::Image { source, .. } => {
                Some(source.as_ref().map(|source| source.uri.to_string()))
            }
            MountItem::NativeProps {
                props: NativeProps::Video(props),
                ..
            } => Some(props.source.as_deref().map(str::to_owned)),
            MountItem::NativeProps {
                props: NativeProps::WebView(props),
                ..
            } => Some(match &props.source {
                WebSource::Uri(uri) => Some(uri.to_string()),
                _ => None,
            }),
            _ => None,
        })
        .collect()
}

#[test]
fn the_roots_capabilities_refuse_every_remote_source() {
    // As the engine builds a Rust app's access from its root's declared capabilities.
    let access = Access {
        declared: app_capabilities(),
        granted: None,
    };
    assert_eq!(remote_sources(access), [None, None, None]);
}

#[test]
fn a_root_that_declares_nothing_would_load_every_remote_source() {
    assert_eq!(
        remote_sources(Access::all()),
        [
            Some(REMOTE.to_owned()),
            Some(REMOTE.to_owned()),
            Some(REMOTE.to_owned())
        ]
    );
}

thread_local! {
    static OPENED: RefCell<Option<VideoFile>> = const { RefCell::new(None) };
}

struct OpenVideo;

impl Component for OpenVideo {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        view()
            .child(video_file(OPENED.take().expect("an open file")))
            .child(video("/clips/other.mp4".to_owned()))
            .child(video("file:///clips/other.mp4".to_owned()))
    }
}

#[test]
fn a_video_plays_the_open_file_it_is_given_and_no_path() {
    let path = std::env::temp_dir().join(format!("kumochi-open-video-{}", std::process::id()));
    std::fs::write(&path, b"\0\0\0\x08ftyp").expect("a scratch file");
    let file = std::fs::File::open(&path).expect("the scratch file");
    let file = VideoFile::mp4(file).expect("readable").expect("an MP4");
    std::fs::remove_file(&path).ok();

    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        Size::new(Points(440.0), Points(500.0)),
    );
    core.set_access(Arc::new(Access {
        declared: app_capabilities(),
        granted: None,
    }));
    OPENED.set(Some(file.clone()));
    core.mount_root(&Root::new::<OpenVideo>(|| ()));
    let batch = core.commit().expect("mounted");
    let videos: Vec<_> = batch
        .items
        .iter()
        .filter_map(|item| match item {
            MountItem::NativeProps {
                props: NativeProps::Video(props),
                ..
            } => Some((props.source.as_deref(), props.file.as_ref())),
            _ => None,
        })
        .collect();
    assert_eq!(videos, [(None, Some(&file)), (None, None), (None, None)]);
}

struct WelcomeConnect;

impl Component for WelcomeConnect {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::shell::connections::{Inline, Projection};
        use kumochi_shell_core::onboarding::Welcome;

        let settings = Settings::new(shortcut_section);
        let page = Page::Welcome(Welcome::Connect);
        settings.screen.set(Screen {
            window: 1,
            page,
            ..Screen::default()
        });
        settings.connections.set(Projection {
            inline: Some(Inline {
                access: crate::platform::shell::connections::KeyAccess::Editable,
                removal: kumochi_shell_core::key_paste::Removal::None,
                failure: None,
                view: kumochi_protocol::message::KeyView::Ready,
                revision: Some(1),
                attempt: None,
            }),
            ..Projection::default()
        });
        show_app(
            (page, 1),
            Owner::current(),
            (signal(None), &Cell::new(0)),
            settings,
            &async_channel::unbounded().0,
        );
        view()
    }
}

fn fresh_welcome_editor(items: &[MountItem]) -> nsh_core::NodeId {
    let node = items
        .iter()
        .find_map(|item| match item {
            MountItem::Input { id, config } if config.sensitive => {
                assert!(config.secure && !config.editable);
                assert_eq!(config.placeholder, "••••••••");
                Some(*id)
            }
            _ => None,
        })
        .expect("fresh read-only editor");
    assert!(items.iter().any(|item| matches!(
        item, MountItem::Create {id, kind: nsh_core::ViewKind::Input} if *id == node
    )));
    for item in items {
        if let MountItem::InputValue {
            id, text, count, ..
        } = item
            && *id == node
        {
            assert!(text.is_empty() && *count == 0);
        }
    }
    node
}

#[test]
fn restoring_welcome_connect_remounts_only_a_fresh_empty_editor() {
    use nsh_core::desktop::{DesktopCommand, WindowEvent};
    use nsh_core::sensitive::SensitiveState;
    use nsh_core::{Command, EventKind, EventPayload};

    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        Size::new(Points(440.), Points(620.)),
    );
    core.set_environment(nsh_core::element::Environment {
        os: nsh_core::platform::Os::Windows,
        ..Default::default()
    });
    core.set_tokens(theme::tokens().unwrap());
    core.mount_root(&Root::new::<WelcomeConnect>(|| ()));
    let mut items = core.commit().unwrap().items;
    let window = items
        .iter()
        .find_map(|item| {
            if let MountItem::Command {
                id,
                command: Command::Desktop(command),
            } = item
                && let DesktopCommand::OpenWindow(open) = command.as_ref()
                && open.options.id == "welcome"
            {
                return Some(*id);
            }
            None
        })
        .expect("the retained Welcome window");
    assert!(
        !items
            .iter()
            .any(|item| matches!(item, MountItem::Input { config, .. } if config.sensitive))
    );
    let report = |core: &mut Core<crate::platform::TextEngine>, state| {
        assert!(core.component_event(
            window,
            EventKind::Window,
            &EventPayload::Window(Box::new(WindowEvent::State(Box::new(state))))
        ));
    };
    let mut shown = WindowState::default();
    shown.visible = true;
    report(&mut core, shown);
    items.extend(core.commit().map_or_default(|batch| batch.items));
    let mut old = fresh_welcome_editor(&items);
    let mut focused = shown;
    focused.focused = true;
    report(&mut core, focused);
    let _ = core.commit();
    assert!(core.listens(old, EventKind::SubmitEditing));
    let mut minimized = WindowState::default();
    minimized.minimized = true;
    for hidden in [minimized, WindowState::default(), minimized] {
        let state = SensitiveState {
            visit: nsh_core::sensitive::next_epoch(),
            filled: true,
            shown: true,
            epoch: nsh_core::sensitive::next_epoch(),
        }
        .to_payload();
        assert!(core.component_event(old, EventKind::SensitiveChange, &state));
        let _ = core.commit();
        report(&mut core, hidden);
        let _ = core.commit();
        assert!(!core.listens(old, EventKind::SubmitEditing));
        assert!(!core.listens(old, EventKind::PasteRequest));
        assert!(!core.component_event(old, EventKind::SensitiveChange, &state));
        report(&mut core, shown);
        let next = core.commit().unwrap().items;
        let new = fresh_welcome_editor(&next);
        assert_ne!(old, new);
        assert!(core.listens(new, EventKind::SensitiveChange));
        assert!(!core.listens(old, EventKind::SubmitEditing));
        assert!(core.listens(window, EventKind::Window));
        old = new;
    }
    report(&mut core, minimized);
    report(&mut core, shown);
    let next = core.commit().unwrap().items;
    assert_ne!(fresh_welcome_editor(&next), old);
    assert!(!core.listens(old, EventKind::SubmitEditing));
}

thread_local! {
    static SHORTCUT_SCREENS: std::cell::RefCell<Option<async_channel::Receiver<Screen>>> = const { std::cell::RefCell::new(None) };
    static SHORTCUT_MOUNTS: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 0)) };
}

/// A stand-in shortcut section that counts its mounts and unmounts.
fn counted_section(_: Rc<dyn Fn(GrantPress)>) -> AnyElement {
    let (mounted, ended) = SHORTCUT_MOUNTS.get();
    SHORTCUT_MOUNTS.set((mounted + 1, ended));
    nsh_core::element::cleanup(|| {
        let (mounted, ended) = SHORTCUT_MOUNTS.get();
        SHORTCUT_MOUNTS.set((mounted, ended + 1));
    });
    view().into_element()
}

fn shortcut_screen(generation: u64, assistant: &str) -> Screen {
    Screen {
        page: Page::Welcome(kumochi_shell_core::onboarding::Welcome::Shortcut),
        assistant: assistant.to_owned(),
        welcome: super::super::welcome_view::Detail {
            generation: Some(generation),
            ..Default::default()
        },
        ..Screen::default()
    }
}

struct ShortcutPage;

impl Component for ShortcutPage {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use kumochi_shell_core::onboarding::Welcome;

        let screen = signal(shortcut_screen(1, ""));
        if let Some(screens) = SHORTCUT_SCREENS.take() {
            nsh_core::element::spawn(async move {
                while let Ok(next) = screens.recv().await {
                    screen.set(next);
                }
            });
        }
        super::super::welcome_view::welcome(
            Welcome::Shortcut,
            0,
            Settings {
                screen,
                ..Settings::new(counted_section)
            },
            |_| {},
            |_, _, _, _| {},
        )
    }
}

/// Welcome's shortcut section stays mounted through a screen change that keeps the page's
/// generation, so a capture, practice or check in progress isn't ended, and mounts afresh for a new
/// generation, whose presses it then carries. Mutation: read the generation inside the section's
/// dynamic, which tracks the whole screen.
#[test]
fn welcome_s_shortcut_section_remounts_only_for_a_new_generation() {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        Size::new(Points(440.0), Points(620.0)),
    );
    core.set_tokens(theme::tokens().expect("the product theme"));
    let (post, screens) = async_channel::bounded(1);
    SHORTCUT_SCREENS.set(Some(screens));
    core.mount_root(&Root::new::<ShortcutPage>(|| ()));
    drop(core.commit().expect("the page mounted"));
    assert_eq!(SHORTCUT_MOUNTS.get(), (1, 0));
    let mut show = |screen| {
        post.try_send(screen).expect("room for one screen");
        core.run_component_tasks();
        drop(core.commit());
        SHORTCUT_MOUNTS.get()
    };
    assert_eq!(
        show(shortcut_screen(1, "Kumo")),
        (1, 0),
        "the same generation"
    );
    assert_eq!(show(shortcut_screen(2, "Kumo")), (2, 1), "a new generation");
}

thread_local! {
    static PERMISSION_REPORTS: std::cell::RefCell<Option<async_channel::Receiver<kumochi_shell_core::grants::Access>>> = const { std::cell::RefCell::new(None) };
    static PERMISSION_CHECKS: Cell<usize> = const { Cell::new(0) };
    static PERMISSION_HANDOFF: Cell<Option<kumochi_shell_core::grants::Offer>> = const { Cell::new(None) };
}

struct PermissionsPage;

impl Component for PermissionsPage {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::grants_view::{GrantRow, GrantsDisplay};
        use crate::platform::welcome_view::{Detail, WelcomeInput};
        use kumochi_shell_core::grants::{
            Access, Effect, Grant, Grants, Guide, How, Offer, Page as Reading, Route, Seen,
        };
        use kumochi_shell_core::onboarding::{Welcome, WelcomePages};

        let handoff = PERMISSION_HANDOFF.take();
        let project = move |access| {
            let mut grants = Grants::new(&[Grant::Keys]);
            let [Effect::Read(Grant::Keys, id)] = grants.refresh(&[Grant::Keys])[..] else {
                panic!("one requested grant");
            };
            let seen = Some(Seen {
                access,
                offer: handoff.unwrap_or(Offer::Prompt),
            });
            grants.read(Grant::Keys, id, seen, Reading::Current);
            if handoff.is_some() {
                let revision = grants.row(Grant::Keys).expect("the row").revision;
                let [Effect::Read(Grant::Keys, id)] =
                    grants.press(Grant::Keys, revision, How::Settings)[..]
                else {
                    panic!("the Settings handoff checks first");
                };
                let [Effect::Ask(attempt, Grant::Keys, How::Settings)] =
                    grants.read(Grant::Keys, id, seen, Reading::Current)[..]
                else {
                    panic!("the read admits the handoff");
                };
                grants.asked(attempt, Ok(Route::Settings(Guide::List)));
            }
            Screen {
                page: Page::Welcome(Welcome::Permissions),
                welcome: Detail {
                    generation: Some(1),
                    pages: WelcomePages::WithPermissions,
                    ..Detail::default()
                },
                grants: Arc::new(GrantsDisplay {
                    rows: vec![GrantRow {
                        grant: Grant::Keys,
                        state: grants.row(Grant::Keys).expect("the row"),
                        reopen: false,
                    }],
                    ..GrantsDisplay::default()
                }),
                ..Screen::default()
            }
        };
        let screen = signal(project(Access::Off));
        if let Some(reports) = PERMISSION_REPORTS.take() {
            spawn(async move {
                while let Ok(access) = reports.recv().await {
                    screen.set(project(access));
                }
            });
        }
        erase_view::content(
            0,
            Settings {
                screen,
                ..Settings::new(super::super::shortcut_section)
            },
            |_| {},
            |window, generation, step, input| {
                assert_eq!((window, generation, step), (0, 1, Welcome::Permissions));
                assert!(matches!(input, WelcomeInput::Grant(GrantPress::Check(_))));
                PERMISSION_CHECKS.set(PERMISSION_CHECKS.get() + 1);
            },
            |_| {},
        )
    }
}

#[test]
fn welcome_permissions_mounts_the_shared_live_rows_once_per_visit() {
    use nsh_core::desktop::WindowState;
    use nsh_core::element::Environment;

    let (post, reports) = async_channel::bounded(1);
    PERMISSION_REPORTS.set(Some(reports));
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        Size::new(Points(440.0), Points(620.0)),
    );
    core.set_tokens(theme::tokens().expect("the product theme"));
    let mut focused = WindowState::default();
    focused.visible = true;
    focused.focused = true;
    core.set_environment(Environment {
        window_state: Some(focused),
        ..Environment::default()
    });
    core.mount_root(&Root::new::<PermissionsPage>(|| ()));
    let shows = |items: &[MountItem], label: &str| {
        items
            .iter()
            .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == label))
    };
    let first = core.commit().expect("the Permissions page");
    for label in [
        "Permissions",
        "Input Monitoring",
        "Off",
        "Allow",
        "Continue",
    ] {
        assert!(shows(&first.items, label), "missing {label}");
    }
    assert_eq!(PERMISSION_CHECKS.get(), 1);
    post.try_send(kumochi_shell_core::grants::Access::On)
        .expect("room for one report");
    core.run_component_tasks();
    let next = core.commit().expect("the grant changed");
    assert!(shows(&next.items, "Allowed"));
    assert_eq!(
        PERMISSION_CHECKS.get(),
        1,
        "a status update doesn't remount the visit"
    );
}

fn welcome_frame_in_window(
    items: &[MountItem],
    node: nsh_core::NodeId,
) -> nsh_core::Bounds<Points> {
    let frame = |node| {
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Frame { id, frame } if *id == node => Some(*frame),
                _ => None,
            })
            .expect("the node is laid out")
    };
    let parent = |node| {
        items.iter().find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == node => Some(*parent),
            _ => None,
        })
    };
    let mut bounds = frame(node);
    for ancestor in std::iter::successors(parent(node), |&id| parent(id))
        .take_while(|&id| id != nsh_core::ROOT_ID)
    {
        let origin = frame(ancestor).origin;
        bounds.origin.x += origin.x;
        bounds.origin.y += origin.y;
    }
    bounds
}

#[test]
fn welcome_permission_handoff_keeps_its_text_and_actions_inside_the_window() {
    use kumochi_shell_core::grants::Offer;
    use nsh_core::element::Environment;

    for (width, scale, offer) in [
        (360.0, 1.0, Offer::Settings),
        (440.0, 1.0, Offer::Settings),
        (360.0, 1.4, Offer::Prompt),
    ] {
        let mut core = Core::new(
            crate::platform::TextEngine::default(),
            Size::new(Points(width), Points(620.0)),
        );
        core.set_tokens(theme::tokens().expect("the product theme"));
        core.set_font_scale(scale);
        core.set_environment(Environment {
            font_scale: scale,
            ..Environment::default()
        });
        PERMISSION_HANDOFF.set(Some(offer));
        core.mount_root(&Root::new::<PermissionsPage>(|| ()));
        let items = core.commit().expect("the padded Welcome page").items;
        let in_window = |node| welcome_frame_in_window(&items, node);
        let bounds = |prefix: &str| {
            let node = items
                .iter()
                .find_map(|item| match item {
                    MountItem::Text { id, text, .. } if text.text.starts_with(prefix) => Some(*id),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {prefix}"));
            in_window(node)
        };
        let path = bounds("It's in System Settings");
        for label in [
            "Input Monitoring",
            "Lets Kumochi",
            "Finish in System Settings",
            "It's in System Settings",
        ] {
            let text = bounds(label);
            assert!(
                text.size.width >= Points(100.0)
                    && text.origin.x >= Points(28.0)
                    && text.right() <= Points(width - 28.0),
                "{label} at {width}pt, {scale}×: {text:?}"
            );
        }
        let continues = bounds("Continue");
        let (viewport, content) = items
            .iter()
            .find_map(|item| match item {
                MountItem::ScrollContent { id, size } => Some((in_window(*id), *size)),
                _ => None,
            })
            .expect("the row is in Welcome's scroll area");
        assert!(viewport.bottom() < continues.origin.y);
        let reachable_bottom = if scale > 1.0 {
            viewport.origin.y + content.height
        } else {
            viewport.bottom()
        };
        for label in ["Show System Settings", "Not now"]
            .into_iter()
            .chain((offer == Offer::Prompt).then_some("Ask macOS instead"))
        {
            let action = bounds(label);
            assert!(
                action.origin.x >= Points(28.0)
                    && action.right() <= Points(width - 28.0)
                    && action.origin.y >= path.bottom()
                    && action.bottom() <= reachable_bottom
                    && action.size.height <= viewport.size.height,
                "{label} at {width}pt, {scale}×: {action:?}, path {path:?}, viewport {viewport:?}, content {content:?}"
            );
        }
    }
}

struct WelcomeArtPage;

thread_local! {
    static WELCOME_ART_STEP: Cell<Welcome> = const { Cell::new(Welcome::Language) };
    static WELCOME_ART_PAGES: Cell<Option<async_channel::Receiver<Welcome>>> = const { Cell::new(None) };
    /// Whether Connect shows its key field.
    static WELCOME_KEY_FIELD: Cell<bool> = const { Cell::new(false) };
}

impl Component for WelcomeArtPage {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::grants_view::{GrantRow, GrantsDisplay};
        use crate::platform::shortcut::Section;
        use crate::platform::welcome_view::Detail;
        use kumochi_protocol::message::ShortcutView;
        use kumochi_shell_core::grants::{Access, Grant, Offer, RowState, Seen, Witness};
        use kumochi_shell_core::input::shortcut::binding::Binding;
        use kumochi_shell_core::onboarding::WelcomePages;

        let step = WELCOME_ART_STEP.get();
        if step == Welcome::Shortcut {
            let mut binding = Binding::default();
            binding.authoritative(1, ShortcutView::Default);
            nsh_core::element::global::<Section>().set(Section::project(
                &binding,
                crate::platform::shell::KeysState::Armed,
            ));
        }
        let grants = if step == Welcome::Permissions {
            GrantsDisplay {
                rows: vec![GrantRow {
                    grant: Grant::Keys,
                    state: RowState {
                        seen: Seen {
                            access: Access::Off,
                            offer: Offer::Settings,
                        },
                        failed: false,
                        witness: Witness::None,
                        unopened: false,
                        prompt: false,
                        open: None,
                        revision: 1,
                    },
                    reopen: false,
                }],
                ..GrantsDisplay::default()
            }
        } else {
            GrantsDisplay::default()
        };
        let settings = Settings::new(super::super::shortcut_section);
        if step == Welcome::Connect {
            use crate::platform::shell::connections::{Inline, KeyAccess, Projection};
            use kumochi_protocol::message::{AccountView, KeyView};
            use kumochi_shell_core::connections::{Connections, Surface};
            use kumochi_shell_core::key_paste::Removal;
            use kumochi_shell_core::link::LinkEvent;

            let now = std::time::Instant::now();
            let mut model = Connections::default();
            model.set_session(Some(1));
            model.open(Surface::Welcome, |_| false);
            model.receive(
                &LinkEvent::Account {
                    generation: 1,
                    view: AccountView::SignedOut {
                        revocation_unconfirmed: false,
                    },
                },
                now,
                |_| false,
            );
            settings.connections.set(Projection {
                rows: model.rows(now),
                inline: WELCOME_KEY_FIELD.take().then_some(Inline {
                    access: KeyAccess::Editable,
                    view: KeyView::Ready,
                    revision: None,
                    removal: Removal::None,
                    failure: None,
                    attempt: None,
                }),
                ..Projection::default()
            });
        }
        settings.screen.set(Screen {
            assistant: "Kumo".to_owned(),
            page: Page::Welcome(step),
            grants: Arc::new(grants),
            voice: (step == Welcome::Voice).then(|| {
                Arc::new(crate::platform::settings_view::VoiceDisplay::not_installed(
                    [0, 0],
                ))
            }),
            welcome: Detail {
                generation: Some(1),
                pages: WelcomePages::WithPermissions,
                ..Detail::default()
            },
            ..Screen::default()
        });
        if let Some(updates) = WELCOME_ART_PAGES.take() {
            spawn(async move {
                while let Ok(step) = updates.recv().await {
                    settings.screen.update(|screen| {
                        screen.page = Page::Welcome(step);
                        screen.welcome_name = match step {
                            Welcome::Greeting => screen.assistant.clone(),
                            Welcome::YourName => "Zoë🌙".to_owned(),
                            _ => String::new(),
                        };
                    });
                }
            });
        }
        erase_view::content(0, settings, |_| {}, |_, _, _, _| {}, |_| {})
    }
}

fn welcome_art(items: &[MountItem]) -> Option<nsh_core::NodeId> {
    items.iter().find_map(|item| match item {
        MountItem::Frame { id, frame }
            if (Points(64.0)..=Points(96.0)).contains(&frame.size.height)
                && frame.size.width <= Points(176.0)
                && frame.origin.x > Points(0.0)
                && frame.origin.y == Points(0.0) =>
        {
            Some(*id)
        }
        _ => None,
    })
}

#[test]
fn welcome_kumo_grows_with_available_height_and_preserves_the_compact_row() {
    use nsh_core::desktop::{WindowPlacement, WindowState};
    use nsh_core::element::Environment;
    use nsh_core::platform::{Idiom, Os};

    for (width, height, font_scale) in [
        (360.0, 320.0, 1.0),
        (360.0, 400.0, 1.0),
        (360.0, 410.0, 1.0),
        (360.0, 620.0, 1.0),
        (440.0, 620.0, 1.0),
        (360.0, 320.0, 1.5),
        (360.0, 320.0, 2.25),
        (440.0, 620.0, 2.25),
    ] {
        let tall = height >= 620.0 && font_scale <= 1.0;
        let hero_width = if tall { 176.0 } else { 116.0 };
        let guide_width = if tall { 112.0 } else { 96.0 };
        let size = Size::new(Points(width), Points(height));
        let bounds = nsh_core::Bounds::new(nsh_core::Point::default(), size);
        for (step, art_width) in [
            (Welcome::Language, None),
            (Welcome::Greeting, Some(hero_width)),
            (Welcome::YourName, Some(guide_width)),
            (Welcome::Connect, Some(guide_width)),
            (Welcome::Permissions, Some(guide_width)),
            (Welcome::Voice, Some(80.0)),
            (Welcome::Shortcut, Some(guide_width)),
            (Welcome::Ready, Some(guide_width)),
        ] {
            let mut core = Core::new(crate::platform::TextEngine::default(), size);
            core.set_tokens(theme::tokens().expect("the product theme"));
            core.set_environment(Environment {
                reduce_motion: true,
                shaders: false,
                font_scale,
                os: Os::Windows,
                idiom: Idiom::Desktop,
                window_state: Some(WindowState::new(bounds, WindowPlacement::default())),
                ..Environment::default()
            });
            WELCOME_ART_STEP.set(step);
            core.mount_root(&Root::new::<WelcomeArtPage>(|| ()));
            let items = core.commit().expect("the Welcome page").items;
            let art = welcome_art(&items).map(|id| welcome_frame_in_window(&items, id));
            let body = items
                .iter()
                .find_map(|item| match item {
                    MountItem::ScrollContent { id, size } => {
                        Some((welcome_frame_in_window(&items, *id), size.height))
                    }
                    _ => None,
                })
                .expect("the page's scroll viewport");
            if font_scale <= 1.0 {
                assert!(body.0.size.height > Points(0.0));
                assert_welcome_footer(&items, step, size, body.0.bottom());
                if step == Welcome::Greeting && size.height == Points(410.0) {
                    assert!(
                        body.1 <= body.0.size.height,
                        "Greeting fits without scrolling"
                    );
                }
            }
            assert_eq!(
                art.map(|bounds| (bounds.origin.x, bounds.size.width)),
                art_width.map(|w| (Points((width - w) / 2.0), Points(w))),
                "{step:?} at {width}×{height}"
            );
            if let Some(art) = art {
                assert_eq!(art.origin.y, Points(54.0));
                assert!(art.bottom() < body.0.origin.y);
                assert_eq!(
                    art.size.height,
                    Points(if tall && step == Welcome::Greeting {
                        96.0
                    } else {
                        64.0
                    })
                );
                if step == Welcome::Greeting {
                    assert_welcome_silhouette(&items, art, Points(if tall { 141.0 } else { 93.0 }));
                }
            }
        }
    }
}

fn assert_welcome_footer(
    items: &[MountItem],
    step: Welcome,
    size: Size<Points>,
    above_footer: Points,
) {
    let next = if step == Welcome::Ready {
        "Finish"
    } else {
        "Continue"
    };
    for label in ["Finish later", next]
        .into_iter()
        .chain((step != Welcome::Language).then_some("Back"))
    {
        let footer = items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == label => {
                    Some(welcome_frame_in_window(items, *id))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label} at {step:?}"));
        assert!(above_footer < footer.origin.y);
        assert!(footer.origin.x >= Points(28.0) && footer.right() <= size.width - Points(28.0));
        assert!(footer.bottom() <= size.height - Points(28.0));
    }
}

fn assert_welcome_silhouette(
    items: &[MountItem],
    art: nsh_core::Bounds<Points>,
    expected_width: Points,
) {
    let slot = welcome_art(items).expect("the Greeting slot");
    let pieces = items.iter().filter_map(|item| match item {
        MountItem::ViewStyle { id, style }
            if welcome_art_contains(items, slot, *id)
                && style.effects.as_ref().is_some_and(|effects| {
                    effects
                        .background_images
                        .iter()
                        .any(|image| matches!(image.kind, nsh_core::GradientKind::Linear { .. }))
                }) =>
        {
            Some(welcome_frame_in_window(items, *id))
        }
        _ => None,
    });
    let (mut left, mut right, mut count) = (f32::INFINITY, f32::NEG_INFINITY, 0);
    for piece in pieces {
        count += 1;
        assert!(piece.origin.y >= art.origin.y + Points(3.0));
        assert!(piece.bottom() <= art.bottom());
        left = left.min(piece.origin.x.0);
        right = right.max(piece.right().0);
    }
    assert_eq!(count, 4);
    assert_eq!(Points(right - left), expected_width);
}

#[test]
fn welcome_kumo_settles_once_per_visit_and_reduced_motion_finishes_it() {
    use nsh_core::element::Environment;

    let (pages, updates) = async_channel::bounded(1);
    let mut core = Core::new(
        nsh_core::ApproxTextEngine,
        Size::new(Points(360.0), Points(320.0)),
    );
    let tokens = theme::tokens().expect("the product theme");
    let day_ground = tokens
        .color("background")
        .expect("the Day background")
        .light;
    core.set_tokens(tokens);
    core.set_appearance(theme::appearance(theme::Look::Day));
    WELCOME_ART_PAGES.set(Some(updates));
    WELCOME_ART_STEP.set(Welcome::Greeting);
    core.mount_root(&Root::new::<WelcomeArtPage>(|| ()));
    let mut animator = Animator::default();
    let art = |items: &[MountItem]| welcome_art(items).expect("the Welcome art is laid out");
    let commit = welcome_commit;
    let scale = welcome_scale;
    let greeting = commit(&mut core, &mut animator);
    let first = art(&greeting);
    assert!(greeting.iter().any(|item| matches!(item,
        MountItem::ViewStyle { style, .. } if style.background_color == day_ground.into()
    )));
    assert_greeting_body_contrast(&greeting, first, day_ground);
    animator.tick(0.0);
    assert!(animator.animating(), "Greeting has one arrival");
    assert_eq!(scale(&mut animator, first).to_bits(), 0.9_f32.to_bits());
    assert!(animator.tick(0.12));
    assert!((0.9..1.0).contains(&scale(&mut animator, first)));
    animator.tick(0.37);
    assert!(!animator.animating());
    assert_eq!(scale(&mut animator, first).to_bits(), 1.0_f32.to_bits());
    assert!(
        !animator.tick(2.0),
        "no continuous frames after Greeting settles"
    );

    pages.try_send(Welcome::YourName).expect("next page");
    core.run_component_tasks();
    let second = art(&commit(&mut core, &mut animator));
    assert_ne!(first, second);
    animator.tick(2.05);
    assert!(animator.animating(), "the new visit settles once");

    let environment = |reduce_motion| Environment {
        reduce_motion,
        ..Environment::default()
    };
    core.set_environment(environment(true));
    commit(&mut core, &mut animator);
    assert!(
        !animator.animating(),
        "reduced motion ends a running settle"
    );
    assert_eq!(scale(&mut animator, second).to_bits(), 1.0_f32.to_bits());
    pages.try_send(Welcome::Greeting).expect("back");
    core.run_component_tasks();
    let back = art(&commit(&mut core, &mut animator));
    assert!(!animator.animating(), "no settle on a reduced-motion mount");
    assert_eq!(scale(&mut animator, back).to_bits(), 1.0_f32.to_bits());
    core.set_environment(environment(false));
    commit(&mut core, &mut animator);
    assert!(!animator.animating(), "don't replay on preference changes");
}

thread_local! {
    static MOTION_ROUTE: Cell<Option<Sender<NativeEvent>>> = const { Cell::new(None) };
}

struct MotionRoute;

impl Component for MotionRoute {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        shown_motion(MOTION_ROUTE.take().expect("the pump's route"));
        view()
    }
}

#[test]
fn the_pump_hears_reduce_motion_at_start_and_when_it_changes() {
    use nsh_core::element::Environment;

    let (route, heard) = async_channel::unbounded();
    MOTION_ROUTE.set(Some(route));
    let size = Size::new(Points(360.0), Points(320.0));
    let mut core = Core::new(nsh_core::ApproxTextEngine, size);
    let environment = |reduce_motion, font_scale| Environment {
        reduce_motion,
        font_scale,
        ..Environment::default()
    };
    core.set_environment(environment(true, 1.0));
    core.mount_root(&Root::new::<MotionRoute>(|| ()));
    let mut told = |on, scale| {
        core.set_environment(environment(on, scale));
        drop(core.commit());
        core.run_component_tasks();
        std::iter::from_fn(|| heard.try_recv().ok())
            .map(|event| match event {
                NativeEvent::Motion(motion) => motion,
                other => panic!("{other:?}"),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(told(true, 1.0), [Motion::Reduced], "at launch");
    assert!(told(true, 1.5).is_empty(), "another setting");
    assert_eq!(told(false, 1.5), [Motion::Full]);
}

#[test]
fn welcome_greeting_material_keeps_a_clear_day_edge() {
    use nsh_core::element::Environment;

    let mut core = Core::new(
        nsh_core::ApproxTextEngine,
        Size::new(Points(360.0), Points(320.0)),
    );
    let tokens = theme::tokens().expect("the product theme");
    let day_ground = tokens
        .color("background")
        .expect("the Day background")
        .light;
    core.set_tokens(tokens);
    core.set_appearance(theme::appearance(theme::Look::Day));
    core.set_environment(Environment {
        reduce_motion: true,
        shaders: false,
        ..Environment::default()
    });
    WELCOME_ART_STEP.set(Welcome::Greeting);
    core.mount_root(&Root::new::<PlainWelcomeArt>(|| ()));
    let items = core.commit().expect("the isolated Greeting art").items;
    let art = welcome_art(&items).expect("the Greeting art slot");
    assert_greeting_body_contrast(&items, art, day_ground);
}

fn assert_greeting_body_contrast(
    items: &[MountItem],
    art: nsh_core::NodeId,
    day_ground: nsh_core::color::Hsla,
) {
    use nsh_core::color::Hsla;

    let mut paints = 0;
    for item in items {
        if let MountItem::ViewStyle { id, style } = item
            && let Some(effects) = &style.effects
            && welcome_art_contains(items, art, *id)
        {
            for image in &effects.background_images {
                if matches!(image.kind, nsh_core::GradientKind::Radial { .. }) {
                    continue;
                }
                paints += 1;
                for stop in &image.stops {
                    let color = Hsla::from(stop.color);
                    assert!(
                        color.is_opaque(),
                        "the Day body paint is opaque at each stop"
                    );
                    let contrast = color.contrast_ratio(day_ground);
                    assert!(
                        contrast >= 1.65,
                        "Day body paint against its ground: {contrast}"
                    );
                }
            }
        }
    }
    assert_eq!(paints, 4, "one material fill for each Greeting body piece");
}

#[test]
fn welcome_greeting_lifts_both_eyes_then_returns_to_attention() {
    use nsh_core::element::Environment;

    for (width, height, reduced, interrupt) in [(360.0, 320.0), (440.0, 620.0)]
        .into_iter()
        .flat_map(|(w, h)| {
            [(false, false), (false, true), (true, false)]
                .map(|(reduced, interrupt)| (w, h, reduced, interrupt))
        })
    {
        let mut core = Core::new(
            nsh_core::ApproxTextEngine,
            Size::new(Points(width), Points(height)),
        );
        core.set_tokens(theme::tokens().expect("the product theme"));
        core.set_environment(Environment {
            reduce_motion: reduced,
            ..Environment::default()
        });
        WELCOME_ART_STEP.set(Welcome::Greeting);
        core.mount_root(&Root::new::<PlainWelcomeArt>(|| ()));
        let mut animator = Animator::default();
        let mut items = welcome_commit(&mut core, &mut animator);
        let art = welcome_art(&items).expect("the Greeting art");
        let settled = |animator: &mut Animator, at: &str| {
            assert!(!animator.animating(), "{at}: no active Greeting animation");
            assert_eq!(
                welcome_scale(animator, art).to_bits(),
                1.0_f32.to_bits(),
                "{at}: the Greeting is at full size"
            );
        };
        if reduced {
            settled(&mut animator, "fresh reduced visit");
        } else {
            animator.tick(0.0);
        }
        let light = |items: &[MountItem], animator: &mut Animator| {
            welcome_greeting_light(items, animator).to_bits()
        };
        assert_eq!(light(&items, &mut animator), 0.0_f32.to_bits());
        let open = welcome_greeting_open_eyes(&items, &mut animator);
        assert_eq!(open.len(), 2, "two open eyes");
        assert_eq!(
            (f64::from_bits(open[1][0]) - f64::from_bits(open[0][0])).to_bits(),
            21.0_f64.to_bits(),
            "two separated eyes"
        );
        if reduced {
            core.set_environment(Environment::default());
            items.extend(welcome_commit(&mut core, &mut animator));
            settled(&mut animator, "restoring motion after a reduced visit");
            assert_eq!(light(&items, &mut animator), 0.0_f32.to_bits());
            continue;
        }
        assert!(animator.tick(0.1));
        assert_eq!(light(&items, &mut animator), 0.60_f32.to_bits());
        let strokes = welcome_greeting_strokes(&items, &mut animator);
        assert_eq!(strokes.len(), 4, "two strokes per eye");
        for (index, (center, opacity, [dx, dy])) in strokes.into_iter().enumerate() {
            let [x, y] = open[index / 2].map(f64::from_bits);
            let inward = if index % 2 == 0 { 1.0_f64 } else { -1.0 };
            assert_eq!(opacity.to_bits(), 1.0_f32.to_bits(), "both strokes visible");
            assert_eq!(
                [(center[0] - x).to_bits(), (center[1] - y).to_bits()],
                [(-inward * 2.5).to_bits(), (-4.0_f64).to_bits()],
                "a raised pair centered above each open eye"
            );
            assert!((0.8..0.9).contains(&dx.abs()), "each stroke is tilted");
            let inner_y = if dx * inward > 0.0 { dy } else { -dy };
            assert!(
                inner_y < 0.0,
                "the inner end of each stroke must be higher than the outer end"
            );
        }
        if interrupt {
            core.set_environment(Environment {
                reduce_motion: true,
                ..Environment::default()
            });
            items.extend(welcome_commit(&mut core, &mut animator));
            assert!(!animator.animating());
            assert_eq!(welcome_greeting_open_eyes(&items, &mut animator), open);
            assert_eq!(light(&items, &mut animator), 0.0_f32.to_bits());
            core.set_environment(Environment::default());
            items.extend(welcome_commit(&mut core, &mut animator));
        } else {
            assert!(animator.tick(0.22));
            let fading = welcome_greeting_light(&items, &mut animator);
            assert!(fading > 0.0 && fading < 0.60);
            animator.tick(0.25);
        }
        settled(&mut animator, "after settling or interruption");
        assert_eq!(light(&items, &mut animator), 0.0_f32.to_bits());
        assert!(!animator.tick(1.0), "no replay");
        assert_eq!(
            welcome_greeting_open_eyes(&items, &mut animator),
            open,
            "the quiet eyes are the same after settling or interruption"
        );
    }
}

struct WelcomeWindowArt;

#[derive(Clone, PartialEq, nsh_core::element::Props)]
struct WelcomeWindowArtProps {
    greeting: bool,
}

impl Component for WelcomeWindowArt {
    type Props = WelcomeWindowArtProps;
    type Event = NoEvent;

    fn view(
        WelcomeWindowArtProps { greeting }: WelcomeWindowArtProps,
        _: Scope<NoEvent>,
    ) -> impl IntoElement {
        use crate::ui::kumo::view::welcome_face;
        use nsh_core::element::{Styled, dynamic};

        let selected = if greeting {
            Welcome::Greeting
        } else {
            Welcome::YourName
        };
        let visits = WELCOME_ART_PAGES.take().expect("the test's visit channel");
        window()
            .id("welcome")
            .kind(WindowKind::Normal)
            .content(move || {
                let active = signal(true);
                let visits = visits.clone();
                spawn(async move {
                    while let Ok(step) = visits.recv().await {
                        active.set(step == selected);
                    }
                });
                view().size_full().child(dynamic(move || {
                    active.get().then(|| {
                        view()
                            .key(selected.recorded().progress().to_string())
                            .child(welcome_face(selected))
                    })
                }))
            })
    }
}

#[test]
fn plain_greeting_waits_for_its_own_window_once_per_visit() {
    for step in [Welcome::Greeting, Welcome::YourName] {
        assert_plain_welcome_first_show(step);
    }
}

fn assert_plain_welcome_first_show(selected: Welcome) {
    use nsh_core::desktop::{WindowEvent, WindowState};
    use nsh_core::element::{EdgeInsets, Environment};
    use nsh_core::platform::{Idiom, Os};
    use nsh_core::{EventKind, EventPayload};

    let hidden = WindowState::default();
    let mut shown = hidden;
    shown.visible = true;
    let environment = |reduce_motion| Environment {
        os: Os::Windows,
        idiom: Idiom::Desktop,
        window_state: Some(shown),
        reduce_motion,
        ..Environment::default()
    };
    let greeting = selected == Welcome::Greeting;
    let size = if greeting {
        Size::new(Points(440.0), Points(620.0))
    } else {
        Size::new(Points(160.0), Points(64.0))
    };
    let mut core = Core::new(nsh_core::ApproxTextEngine, size);
    core.set_tokens(theme::tokens().expect("the product theme"));
    core.set_environment(environment(false));
    let (visits, updates) = async_channel::unbounded();
    WELCOME_ART_PAGES.set(Some(updates));
    core.mount_root(&Root::new::<WelcomeWindowArt>(move || {
        WelcomeWindowArtProps { greeting }
    }));
    let mut animator = Animator::default();
    let mut items = welcome_commit(&mut core, &mut animator);
    let window_id = welcome_art_window(&items);
    core.set_root_size(window_id, size, EdgeInsets::default());
    items.extend(welcome_commit(&mut core, &mut animator));
    let first = welcome_art(&items).expect("the plain art");
    let report = |core: &mut Core<_>, animator: &mut Animator, state| {
        let event = EventPayload::Window(Box::new(WindowEvent::State(Box::new(state))));
        assert!(core.component_event(window_id, EventKind::Window, &event));
        welcome_commit(core, animator)
    };
    let remount = |core: &mut Core<_>, animator: &mut Animator| {
        for step in [Welcome::Language, selected] {
            visits.try_send(step).expect("the visit update");
            core.run_component_tasks();
            let items = welcome_commit(core, animator);
            if step == selected {
                return welcome_art(&items).expect("fresh plain art");
            }
            assert!(!animator.animating(), "the old visit no longer owns motion");
        }
        unreachable!()
    };
    assert_plain_welcome_hidden_arrival(
        selected,
        &items,
        &mut animator,
        first,
        shown,
        |animator, state| report(&mut core, animator, state),
    );

    let next = remount(&mut core, &mut animator);
    assert_ne!(next, first);
    assert!(animator.animating(), "start in an already shown window");
    animator.tick(3.0);
    assert_eq!(
        welcome_scale(&mut animator, next).to_bits(),
        0.9_f32.to_bits()
    );
    animator.tick(3.1);
    report(&mut core, &mut animator, hidden);
    assert_welcome_idle(&mut animator, next, 1.0, "hiding ends the arrival");
    core.set_environment(environment(true));
    welcome_commit(&mut core, &mut animator);
    assert_welcome_idle(&mut animator, next, 1.0, "interrupted while hidden");
    report(&mut core, &mut animator, shown);
    assert_welcome_idle(&mut animator, next, 1.0, "restored after interruption");
    animator.tick(3.24);
    assert_welcome_idle(&mut animator, next, 1.0, "interrupted deadline stays idle");

    for reduced_before_mount in [true, false] {
        report(&mut core, &mut animator, hidden);
        core.set_environment(environment(reduced_before_mount));
        let reduced = remount(&mut core, &mut animator);
        if !reduced_before_mount {
            assert_welcome_idle(&mut animator, reduced, 0.9, "pending visit");
            core.set_environment(environment(true));
            welcome_commit(&mut core, &mut animator);
        }
        assert_welcome_idle(&mut animator, reduced, 1.0, "reduced while hidden");
        report(&mut core, &mut animator, shown);
        core.set_environment(environment(false));
        welcome_commit(&mut core, &mut animator);
        assert_welcome_idle(&mut animator, reduced, 1.0, "no replay after reduced show");
    }
}

fn assert_plain_welcome_hidden_arrival(
    selected: Welcome,
    items: &[MountItem],
    animator: &mut Animator,
    art: nsh_core::NodeId,
    shown: nsh_core::desktop::WindowState,
    mut report: impl FnMut(&mut Animator, nsh_core::desktop::WindowState) -> Vec<MountItem>,
) {
    let hidden = nsh_core::desktop::WindowState::default();
    let mut minimized = shown;
    minimized.minimized = true;
    let greeting = selected == Welcome::Greeting;
    let size = welcome_frame_in_window(items, art).size;
    assert_eq!(
        size,
        Size::new(Points(if greeting { 116.0 } else { 96.0 }), Points(64.0))
    );
    let small_eyes = (!greeting).then(|| plain_welcome_eyes(items, None));
    let waiting = |animator: &mut Animator| {
        !animator.animating() && welcome_scale(animator, art).to_bits() == 0.9_f32.to_bits()
    };
    let assert_unlit = |animator: &mut Animator, phase| {
        if greeting {
            assert_eq!(
                welcome_greeting_light(items, animator).to_bits(),
                0.0_f32.to_bits(),
                "{phase}: the interior light is off"
            );
        }
    };
    let waiting_before_report = waiting(animator);
    assert_unlit(animator, "no own-window report");
    animator.tick(0.0);
    report(animator, hidden);
    animator.tick(0.1);
    assert_unlit(animator, "hidden");
    report(animator, minimized);
    animator.tick(0.5);
    let waiting_while_minimized = waiting(animator);
    assert_unlit(animator, "still minimized");
    report(animator, shown);
    let mut restore = |animator: &mut Animator| {
        report(animator, hidden);
        report(animator, shown);
    };
    if let Some(eyes) = &small_eyes {
        assert_small_welcome_arrival(eyes, animator, art, &mut restore);
    } else {
        assert_greeting_arrival(items, animator, art, &mut restore);
    }
    assert!(waiting_before_report, "no own-window report");
    assert!(waiting_while_minimized, "still minimized");

    let mut focused = shown;
    focused.focused = true;
    for state in [hidden, shown, focused] {
        let changes = report(animator, state);
        assert_welcome_idle(animator, art, 1.0, "no replay after settling");
        assert_unlit(animator, "no light replay after settling");
        assert!(!changes.iter().any(|item| matches!(item, MountItem::Frame { id, frame } if *id == art && frame.size != size)));
        if let Some(eyes) = &small_eyes {
            assert_eq!(
                plain_welcome_eye_offsets(animator, eyes),
                [[0.0, 0.0, 1.0]; 2]
            );
        }
    }
}

fn assert_welcome_idle(animator: &mut Animator, art: nsh_core::NodeId, scale: f32, phase: &str) {
    assert!(!animator.animating(), "{phase}");
    let mut mounted = None;
    animator.write(
        |view| (view == art).then_some(()),
        |(), style, _| mounted = style.transform[0],
    );
    assert_eq!(mounted.map(f32::to_bits), Some(scale.to_bits()), "{phase}");
}

fn welcome_art_window(items: &[MountItem]) -> nsh_core::NodeId {
    use nsh_core::Command;
    use nsh_core::desktop::DesktopCommand;

    items.iter().find_map(|item| match item {
        MountItem::Command { id, command: Command::Desktop(command) }
            if matches!(command.as_ref(), DesktopCommand::OpenWindow(open) if open.options.id == "welcome") =>
        {
            Some(*id)
        }
        _ => None,
    }).expect("the art's own Welcome window")
}

fn assert_greeting_arrival(
    items: &[MountItem],
    animator: &mut Animator,
    art: nsh_core::NodeId,
    restore: impl FnOnce(&mut Animator),
) {
    let eyes = |animator: &mut Animator| {
        welcome_greeting_strokes(items, animator)
            .into_iter()
            .filter(|(_, opacity, _)| *opacity > 0.0)
            .collect::<Vec<_>>()
    };
    animator.tick(1.0);
    assert_eq!(
        welcome_scale(animator, art).to_bits(),
        0.9_f32.to_bits(),
        "first visible frame must start at the beginning even after a long hidden wait"
    );
    let attentive = eyes(animator);
    assert_eq!(attentive.len(), 2, "starts with two open eyes");
    let light = |animator: &mut Animator| welcome_greeting_light(items, animator);
    assert_eq!(
        light(animator).to_bits(),
        0.0_f32.to_bits(),
        "the first visible frame starts unlit"
    );
    animator.tick(1.1);
    let arch = eyes(animator);
    assert_eq!(arch.len(), 4, "both arches have two strokes");
    assert!(
        arch.iter()
            .enumerate()
            .all(|(i, (center, _, _))| center[1].to_bits()
                == (attentive[i / 2].0[1] - 4.0).to_bits())
    );
    assert_eq!(
        light(animator).to_bits(),
        0.60_f32.to_bits(),
        "the light crests with both raised eyes"
    );
    animator.tick(1.239);
    assert!(animator.animating());
    let fading = light(animator);
    assert!(
        fading > 0.0 && fading < 0.60,
        "the light is still fading just before the deadline"
    );
    restore(animator);
    assert_welcome_idle(
        animator,
        art,
        1.0,
        "hiding settles the cue, and restoring does not replay it",
    );
    assert_eq!(eyes(animator), attentive);
    assert_eq!(
        light(animator).to_bits(),
        0.0_f32.to_bits(),
        "the light clears at the original deadline"
    );
}

fn assert_small_welcome_arrival(
    eyes: &[(nsh_core::NodeId, &nsh_core::ViewStyle); 2],
    animator: &mut Animator,
    art: nsh_core::NodeId,
    restore: impl FnOnce(&mut Animator),
) {
    let open = [[0.0, 0.0, 1.0]; 2];
    animator.tick(1.0);
    assert_eq!(
        welcome_scale(animator, art).to_bits(),
        0.9_f32.to_bits(),
        "first visible small art must start at the beginning after a long hidden wait"
    );
    assert_eq!(plain_welcome_eye_offsets(animator, eyes), open);
    animator.tick(1.1);
    assert_eq!(
        plain_welcome_eye_offsets(animator, eyes),
        open,
        "settle before looking"
    );
    restore(animator);
    assert_welcome_idle(
        animator,
        art,
        1.0,
        "hiding settles the cue, and restoring does not replay it",
    );
    assert_eq!(plain_welcome_eye_offsets(animator, eyes), open);
}

fn welcome_greeting_open_eyes(items: &[MountItem], animator: &mut Animator) -> Vec<[u64; 2]> {
    welcome_greeting_strokes(items, animator)
        .into_iter()
        .filter(|(_, opacity, _)| *opacity > 0.0)
        .map(|(center, opacity, [dx, _])| {
            assert_eq!(opacity.to_bits(), 1.0_f32.to_bits(), "opaque open eye");
            assert_eq!(dx.abs().to_bits(), 0.0_f64.to_bits(), "upright eye");
            center.map(f64::to_bits)
        })
        .collect()
}

fn welcome_greeting_light(items: &[MountItem], animator: &mut Animator) -> f32 {
    use nsh_core::color::Hsla;

    let art = welcome_art(items).expect("the Greeting art slot");
    let (light, mut opacity) = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewStyle { id, style } if welcome_art_contains(items, art, *id) => {
                let radial = style
                    .effects
                    .as_ref()?
                    .background_images
                    .iter()
                    .find(|image| matches!(image.kind, nsh_core::GradientKind::Radial { .. }))?;
                let [center, .., outer] = radial.stops.as_slice() else {
                    panic!("the interior light needs a center and an outer stop");
                };
                assert!(
                    Hsla::from(center.color).is_opaque(),
                    "the interior light center is opaque"
                );
                assert!(
                    Hsla::from(outer.color).is_transparent(),
                    "the interior light fades to transparent"
                );
                assert!(!style.hidden, "the interior paint can draw");
                Some((*id, style.opacity))
            }
            _ => None,
        })
        .expect("the Greeting has an interior radial paint");
    animator.write(
        |id| (id == light).then_some(()),
        |(), values, _| opacity = values.opacity.unwrap_or(opacity),
    );
    opacity
}

fn welcome_art_contains(
    items: &[MountItem],
    art: nsh_core::NodeId,
    node: nsh_core::NodeId,
) -> bool {
    let parent = |node| {
        items.iter().find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *child == node => Some(*parent),
            _ => None,
        })
    };
    std::iter::successors(parent(node), |&id| parent(id)).any(|id| id == art)
}

fn welcome_greeting_strokes(
    items: &[MountItem],
    animator: &mut Animator,
) -> Vec<([f64; 2], f32, [f64; 2])> {
    use nsh_core::TransformKind;

    let art = welcome_art(items).expect("the Greeting art slot");
    let mut strokes = Vec::new();
    animator.write(
        |node| {
            if !welcome_art_contains(items, art, node) {
                return None;
            }
            let style = items.iter().rev().find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == node => Some(style.as_ref()),
                _ => None,
            })?;
            if style.effects.as_ref().is_some_and(|effects| {
                effects
                    .background_images
                    .iter()
                    .any(|image| matches!(image.kind, nsh_core::GradientKind::Radial { .. }))
            }) || !style
                .transform
                .ops()
                .iter()
                .any(|op| op.kind == TransformKind::Rotate)
            {
                return None;
            }
            assert!(!style.hidden, "the eye stroke must be drawable");
            assert!(!style.background_color.is_transparent(), "the eye has ink");
            Some((welcome_frame_in_window(items, node), style))
        },
        |(bounds, style), values, _| {
            let m = style.transform.matrix(|i| values.transform[i]).0;
            assert_eq!(style.transform_origin, nsh_core::TransformOrigin::CENTER);
            let center = [
                f64::from(bounds.origin.x.0 + bounds.size.width.0 * 0.5) + m[12],
                f64::from(bounds.origin.y.0 + bounds.size.height.0 * 0.5) + m[13],
            ];
            strokes.push((
                center,
                values.opacity.unwrap_or(style.opacity),
                [m[4], m[5]],
            ));
        },
    );
    strokes.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
    strokes
}

fn welcome_commit(
    core: &mut Core<nsh_core::ApproxTextEngine>,
    animator: &mut Animator,
) -> Vec<MountItem> {
    let items = core.commit().map_or_default(|batch| batch.items);
    for item in &items {
        animator.apply(item);
    }
    items
}

fn welcome_scale(animator: &mut Animator, id: nsh_core::NodeId) -> f32 {
    let mut value = None;
    animator.write(
        |view| (view == id).then_some(()),
        |(), style, _| value = style.transform[0],
    );
    value.unwrap_or(1.0)
}

struct PlainWelcomeArt;

impl Component for PlainWelcomeArt {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        crate::ui::kumo::view::welcome_face(WELCOME_ART_STEP.get())
    }
}

fn assert_small_welcome_slot(items: &[MountItem]) -> nsh_core::NodeId {
    let slot = welcome_art(items).expect("the isolated art slot");
    assert_eq!(
        welcome_frame_in_window(items, slot),
        nsh_core::Bounds::new(
            nsh_core::Point::new(Points(32.0), Points(0.0)),
            Size::new(Points(96.0), Points(64.0))
        ),
    );
    slot
}

#[test]
fn welcome_plain_art_looks_toward_continue_without_blinking_on_arrival() {
    use std::time::SystemTime;

    use nsh_core::element::Environment;
    use nsh_core::time::Clock;

    for (look, (reduced, interrupt)) in [theme::Look::Day, theme::Look::Dusk]
        .into_iter()
        .flat_map(|look| [(false, false), (false, true), (true, false)].map(|pair| (look, pair)))
    {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let start = clock.now();
        let mut core = Core::new(
            nsh_core::ApproxTextEngine,
            Size::new(Points(160.0), Points(64.0)),
        );
        core.set_tokens(theme::tokens().expect("the product theme"));
        core.set_appearance(theme::appearance(look));
        let environment = |reduce_motion| Environment {
            reduce_motion,
            pixel_ratio: 1.0,
            shaders: false,
            ..Environment::default()
        };
        core.set_environment(environment(reduced));
        WELCOME_ART_STEP.set(Welcome::Connect);
        core.mount_root(&Root::new::<PlainWelcomeArt>(|| ()));
        let mut animator = Animator::default();
        let items = welcome_commit(&mut core, &mut animator);
        let slot = assert_small_welcome_slot(&items);
        let eyes = plain_welcome_eyes(&items, Some(look));
        let assert_open = |animator: &mut Animator| {
            assert_eq!(
                plain_welcome_eye_offsets(animator, &eyes),
                [[0.0, 0.0, 1.0]; 2]
            );
        };
        let scale = |animator: &mut Animator| welcome_scale(animator, slot);
        let assert_settled = |animator: &mut Animator| {
            assert_eq!(scale(animator).to_bits(), 1.0_f32.to_bits());
            assert_open(animator);
        };
        animator.tick(0.0);
        assert_open(&mut animator);
        assert_eq!(
            scale(&mut animator).to_bits(),
            (if reduced { 1.0_f32 } else { 0.9 }).to_bits()
        );
        assert_eq!(animator.animating(), !reduced);

        if !reduced {
            animator.tick(0.25);
            assert_settled(&mut animator);
            assert!(
                !animator.animating(),
                "the art rests between settling and looking"
            );
            clock.advance_to(start + Duration::from_millis(280));
            core.run_component_tasks();
            welcome_commit(&mut core, &mut animator);
            animator.tick(0.28);
            animator.tick(0.45);
            assert_eq!(
                plain_welcome_eye_offsets(&mut animator, &eyes),
                [[2.5, 3.0, 1.0]; 2],
                "only the eyes look down and right toward the primary button"
            );
            clock.advance_to(start + Duration::from_millis(950));
            core.run_component_tasks();
            assert!(!animator.tick(0.95));
            assert_eq!(
                plain_welcome_eye_offsets(&mut animator, &eyes),
                [[2.5, 3.0, 1.0]; 2]
            );
            assert!(
                !core.wants_frame() && core.commit().is_none(),
                "no component frame work"
            );
            if interrupt {
                core.set_environment(environment(true));
                welcome_commit(&mut core, &mut animator);
            } else {
                clock.advance_to(start + Duration::from_millis(1120));
                core.run_component_tasks();
                welcome_commit(&mut core, &mut animator);
                animator.tick(1.12);
                animator.tick(1.25);
            }
        }

        assert_settled(&mut animator);
        core.set_environment(environment(false));
        welcome_commit(&mut core, &mut animator);
        animator.tick(1.30);
        assert_settled(&mut animator);
    }
}

/// The guide's eyes as mounted now: each one's height and whether anything still moves it.
fn guide_eyes(items: &[MountItem]) -> Vec<(f32, bool)> {
    let art = welcome_art(items).expect("the guide's slot");
    let mut eyes = std::collections::BTreeMap::new();
    for item in items {
        match item {
            MountItem::ViewStyle { id, style }
                if style.background_color.0 == 0x1B2B_39FF
                    && welcome_art_contains(items, art, *id) =>
            {
                let height = welcome_frame_in_window(items, *id).size.height.0;
                eyes.entry(*id).or_insert((height, false));
            }
            MountItem::AnimationBindings { id, bindings } => {
                if let Some((_, moves)) = eyes.get_mut(id) {
                    *moves = !bindings.is_empty();
                }
            }
            MountItem::Delete { id } => {
                eyes.remove(id);
            }
            _ => {}
        }
    }
    eyes.into_values().collect()
}

/// The small guide above a key field covers his eyes while someone types in it, as he does
/// everywhere else. Mutation: leave the guide out of the window's attention.
#[test]
fn the_welcome_guide_closes_his_eyes_while_the_key_field_has_focus() {
    use nsh_core::element::Environment;
    use nsh_core::{EventKind, EventPayload};

    for reduce_motion in [false, true] {
        let size = Size::new(Points(440.0), Points(620.0));
        let mut core = Core::new(nsh_core::ApproxTextEngine, size);
        core.set_tokens(theme::tokens().expect("the product theme"));
        let mut window = nsh_core::desktop::WindowState::new(
            nsh_core::Bounds::new(nsh_core::Point::default(), size),
            nsh_core::desktop::WindowPlacement::default(),
        );
        window.focused = true;
        core.set_environment(Environment {
            reduce_motion,
            window_state: Some(window),
            ..Environment::default()
        });
        WELCOME_ART_STEP.set(Welcome::Connect);
        WELCOME_KEY_FIELD.set(true);
        core.mount_root(&Root::new::<WelcomeArtPage>(|| ()));
        let mut items = core.commit().expect("Connect").items;
        let field = items
            .iter()
            .find_map(|item| match item {
                MountItem::Input { id, config } if config.sensitive => Some(*id),
                _ => None,
            })
            .expect("the key field");
        let open = guide_eyes(&items);
        assert!(
            matches!(open[..], [(left, true), (right, true)] if left > 6.0 && right > 6.0),
            "{open:?}"
        );
        for (kind, closed) in [(EventKind::Focus, true), (EventKind::Blur, false)] {
            assert!(core.component_event(field, kind, &EventPayload::None));
            core.run_component_tasks();
            items.extend(core.commit().map_or_default(|batch| batch.items));
            let eyes = guide_eyes(&items);
            if closed {
                assert!(
                    matches!(eyes[..], [(left, false), (right, false)] if left < 3.0 && right < 3.0),
                    "closed, with no blink or glance: {eyes:?}"
                );
            } else {
                assert_eq!(eyes, open);
            }
        }
    }
}

fn plain_welcome_eyes(
    items: &[MountItem],
    look: Option<theme::Look>,
) -> [(nsh_core::NodeId, &nsh_core::ViewStyle); 2] {
    use nsh_core::canvas::{CanvasGradient, GradientShape};

    let dusk_edge = (look == Some(theme::Look::Dusk)).then(|| {
        let tokens = theme::tokens().expect("the product theme");
        let ground = tokens.color("background").expect("the Dusk ground").dark;
        let flat = crate::ui::kumo::palette::SKYLIGHT.flat.adaptive().dark;
        (ground, 0.75 * flat.contrast_ratio(ground))
    });
    let art = welcome_art(items).expect("the small plain art slot");
    let mut pieces = 0;
    let eyes: Vec<_> = items
        .iter()
        .filter_map(|item| {
            let MountItem::ViewStyle { id, style } = item else {
                return None;
            };
            if !welcome_art_contains(items, art, *id) {
                return None;
            }
            let gradients = style
                .effects
                .as_ref()
                .map_or(&[][..], |effects| &effects.background_images);
            if style.background_color.is_transparent() && gradients.is_empty() {
                return None;
            }
            pieces += 1;
            assert!(!style.hidden);
            let frame = welcome_frame_in_window(items, *id);
            if frame.size.width < Points(6.0) {
                assert!(gradients.is_empty(), "eyes have no gradient");
                assert_eq!(style.background_color.0 & 0xff, 0xff, "opaque eye ink");
                return Some((*id, style.as_ref(), frame));
            }
            let [gradient] = gradients else {
                panic!("each Welcome body piece has one shaded fill");
            };
            assert!(!gradient.repeating && style.background_color.is_transparent());
            let paint = CanvasGradient::from_css(gradient, frame).expect("resolved body paint");
            let GradientShape::Linear { start, end } = paint.shape else {
                panic!("the small guide has diagonal body paint, not a radial light");
            };
            assert!(
                end.x > start.x && end.y > start.y,
                "body light runs from upper left to lower right"
            );
            let [(_, crown), .., (_, floor)] = paint.stops.as_slice() else {
                panic!("body paint has both crown and floor colors");
            };
            assert_ne!(crown, floor, "the body paint is not flat");
            assert!(paint.stops.iter().all(|(_, ink)| ink.0 & 0xff == 0xff));
            if let Some((ground, minimum)) = dusk_edge {
                let contrast = nsh_core::color::Hsla::from(*floor).contrast_ratio(ground);
                assert!(
                    contrast >= minimum,
                    "Dusk small-guide foot keeps most of the flat rim's contrast: {contrast} < {minimum}"
                );
            }
            None
        })
        .collect();
    assert_eq!(pieces, 6, "four body pieces and two eyes");
    let [left, right] = eyes.as_slice() else {
        panic!("two painted eyes");
    };
    assert!(left.2.right() < right.2.origin.x);
    assert_eq!(left.2.origin.y, right.2.origin.y);
    assert_eq!(left.2.size, right.2.size);
    [left, right].map(|&(id, style, frame)| {
        assert!(frame.size.width > Points(0.0) && frame.size.height > frame.size.width);
        assert_eq!(style.opacity.to_bits(), 1.0_f32.to_bits());
        (id, style)
    })
}

fn plain_welcome_eye_offsets(
    animator: &mut Animator,
    eyes: &[(nsh_core::NodeId, &nsh_core::ViewStyle); 2],
) -> [[f64; 3]; 2] {
    let mut offsets = [[0.0, 0.0, 1.0]; 2];
    animator.write(
        |node| eyes.iter().position(|(id, _)| *id == node),
        |i, values, _| {
            let (_, style) = eyes[i];
            assert_eq!(style.transform_origin, nsh_core::TransformOrigin::CENTER);
            let m = style.transform.matrix(|op| values.transform[op]).0;
            assert_eq!(
                [m[0], m[1], m[4]].map(f64::to_bits),
                [1.0_f64, 0.0, 0.0].map(f64::to_bits),
                "eyes do not widen or rotate"
            );
            assert_eq!(
                values.opacity.unwrap_or(style.opacity).to_bits(),
                1.0_f32.to_bits()
            );
            offsets[i] = [m[12], m[13], m[5]];
        },
    );
    offsets
}

#[test]
fn welcome_kumo_idle_blinks_and_floats_only_while_visible_with_full_motion() {
    use std::time::SystemTime;

    use nsh_core::desktop::{WindowPlacement, WindowState};
    use nsh_core::element::Environment;
    use nsh_core::platform::{Idiom, Os};
    use nsh_core::time::Clock;

    for step in [Welcome::Greeting, Welcome::YourName] {
        let size = Size::new(Points(440.0), Points(620.0));
        let bounds = nsh_core::Bounds::new(nsh_core::Point::default(), size);
        let shown = WindowState::new(bounds, WindowPlacement::default());
        let environment = |window_state, reduce_motion| Environment {
            window_state: Some(window_state),
            reduce_motion,
            os: Os::Windows,
            idiom: Idiom::Desktop,
            ..Environment::default()
        };
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let start = clock.now();
        let mut core = Core::new(nsh_core::ApproxTextEngine, size);
        core.set_tokens(theme::tokens().expect("the product theme"));
        core.set_environment(environment(shown, false));
        WELCOME_ART_STEP.set(step);
        core.mount_root(&Root::new::<PlainWelcomeArt>(|| ()));
        let mut animator = Animator::default();
        let items = welcome_commit(&mut core, &mut animator);
        let art = welcome_art(&items).expect("the ambient art slot");
        observe_welcome_idle(&mut core, &mut animator, &items, art, &clock);

        let mut hidden = shown;
        hidden.visible = false;
        let mut minimized = shown;
        minimized.minimized = true;
        for state in [
            environment(hidden, false),
            environment(minimized, false),
            environment(shown, true),
        ] {
            core.set_environment(state);
            core.run_component_tasks();
            welcome_commit(&mut core, &mut animator);
            assert!(
                !animator.animating(),
                "suspending ends animated frames immediately"
            );
            assert_eq!(
                core.next_task_timer(),
                None,
                "suspending cancels the pending wake"
            );
            assert_eq!(
                welcome_idle_pose(&items, art, &mut animator),
                (0.0, [1.0; 2], [0.0; 2])
            );
            clock.advance_to(clock.now() + Duration::from_secs(7));
            core.run_component_tasks();
            assert!(welcome_commit(&mut core, &mut animator).is_empty());
            assert!(!core.wants_frame());
            assert!(!animator.tick(clock.now().duration_since(start).as_secs_f64()));
            core.set_environment(environment(shown, false));
            core.run_component_tasks();
            welcome_commit(&mut core, &mut animator);
            assert!(!animator.animating(), "restoring does not replay arrival");
            let next = core
                .next_task_timer()
                .expect("restoring restarts the idle schedule");
            clock.advance_to(next);
            core.run_component_tasks();
            welcome_commit(&mut core, &mut animator);
            animator.tick(next.duration_since(start).as_secs_f64());
            clock.advance_to(next + Duration::from_millis(280));
            assert!(animator.tick(clock.now().duration_since(start).as_secs_f64()));
            assert!(welcome_idle_pose(&items, art, &mut animator).0 < -1.0);
        }
    }
}

fn observe_welcome_idle(
    core: &mut Core<nsh_core::ApproxTextEngine>,
    animator: &mut Animator,
    items: &[MountItem],
    art: nsh_core::NodeId,
    clock: &nsh_core::time::Clock,
) {
    let start = clock.now();
    let (mut previous_blink, mut blinks, mut previous_gap) = (0_u32, 0, 0);
    let (mut dipped, mut floated, mut slept) = (false, false, false);
    for at in (0_u32..19_100).step_by(16) {
        clock.advance_to(start + Duration::from_millis(u64::from(at)));
        core.run_component_tasks();
        welcome_commit(core, animator);
        animator.tick(f64::from(at) / 1000.0);
        assert!(
            !core.wants_frame(),
            "idle uses native bindings, not component frames"
        );

        let (rise, eyelids, look) = welcome_idle_pose(items, art, animator);
        if (520..=1050).contains(&at) {
            assert_eq!(
                look, [3.0; 2],
                "both eyes hold a downward look after settling"
            );
        }
        assert!((-3.0..=0.0).contains(&rise), "a small upward float");
        floated |= rise < -2.0;
        slept |= at > 2000 && !animator.animating() && core.next_task_timer().is_some();
        let both_dipped = eyelids.into_iter().all(|scale| scale < 0.55);
        if both_dipped && !dipped {
            let gap = at - previous_blink;
            assert!((2950..=6100).contains(&gap));
            if blinks > 0 {
                assert!(gap.abs_diff(previous_gap) >= 250, "blink gaps must vary");
            }
            previous_gap = gap;
            previous_blink = at;
            blinks += 1;
        }
        dipped = both_dipped;
        let since_blink = at - previous_blink;
        if (1..=2).contains(&blinks) && (450..=900).contains(&since_blink) {
            assert_eq!(
                look, [0.0; 2],
                "the first two idle cues only blink and float"
            );
        }
        if blinks == 3 && (450..=850).contains(&since_blink) {
            assert_eq!(look, [3.0; 2], "the third idle cue holds the glance");
            if since_blink >= 830 {
                break;
            }
        }
    }
    assert_eq!(blinks, 3, "three distinct blinks");
    assert!(floated && slept, "float in bursts, not on a frame loop");
}

fn welcome_idle_pose(
    items: &[MountItem],
    art: nsh_core::NodeId,
    animator: &mut Animator,
) -> (f32, [f32; 2], [f32; 2]) {
    use nsh_core::TransformKind;

    let mut rise = 0.0;
    let mut lids = [1.0_f32; 4];
    let mut look = [0.0_f32; 4];
    let mut eyes = 0;
    animator.write(
        |node| {
            items.iter().find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == node => Some((node, style)),
                _ => None,
            })
        },
        |(node, style), animated, _| {
            if node == art {
                for (index, op) in style.transform.ops().iter().enumerate() {
                    if op.kind == TransformKind::TranslateY {
                        rise = animated.transform[index].expect("the float binding");
                    }
                }
            } else if welcome_art_contains(items, art, node)
                && animated.opacity.unwrap_or(style.opacity) > 0.0
            {
                for (index, op) in style.transform.ops().iter().enumerate() {
                    match op.kind {
                        TransformKind::TranslateY => {
                            look[eyes] = animated.transform[index].expect("the glance binding");
                        }
                        TransformKind::ScaleY => {
                            lids[eyes] = animated.transform[index].expect("the eyelid binding");
                            eyes += 1;
                        }
                        _ => {}
                    }
                }
            }
        },
    );
    (rise, [lids[0], lids[1]], [look[0], look[1]])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VoiceArt {
    Ready(u64),
    Refused,
    Timeout,
    Plain,
    NoCompiler,
    ReducedWhileWaiting,
}

/// The plain body's pieces, its eyes, and the still drawings.
fn voice_fallback(items: &[MountItem]) -> (usize, usize, usize) {
    let count = |color| {
        items.iter().filter(|item| {
            matches!(item, MountItem::ViewStyle { style, .. } if style.background_color.0 == color)
        }).count()
    };
    let still = items.iter().filter(
        |item| matches!(item, MountItem::Canvas { drawing, .. } if !drawing.ops.is_empty()),
    );
    (count(0xBAD8_EDFF), count(0x1B2B_39FF), still.count())
}

fn voice_first_frame(
    core: &mut Core<nsh_core::ApproxTextEngine>,
    (id, rev): (nsh_core::NodeId, u64),
) {
    let payload = core
        .shader_first_frame(id, rev)
        .expect("the first shaded frame");
    assert!(core.component_event(id, nsh_core::EventKind::Ready, &payload));
}

fn compiler_voice_art(expected: VoiceArt) -> VoiceArt {
    use nsh_core::shader::Shader;

    match Shader::compile("fn shade(uv: vec2f) -> vec4f { return vec4f(0.0); }") {
        Ok(_) => expected,
        Err(error) => {
            assert!(error.to_string().contains("no shader compiler"), "{error}");
            VoiceArt::NoCompiler
        }
    }
}

fn reveal_voice_art(
    core: &mut Core<nsh_core::ApproxTextEngine>,
    animator: &mut Animator,
    clock: &nsh_core::time::Clock,
    first_art: VoiceArt,
    (id, revision): (nsh_core::NodeId, u64),
    wait_ms: u64,
) {
    use nsh_core::EventKind;
    use nsh_core::element::Environment;

    for ms in (16..wait_ms).step_by(16) {
        animator.tick(Duration::from_millis(ms).as_secs_f64());
    }
    if first_art == VoiceArt::ReducedWhileWaiting {
        core.set_environment(Environment {
            reduce_motion: true,
            ..Environment::default()
        });
        welcome_commit(core, animator);
    }
    clock.advance_to(clock.now() + Duration::from_millis(wait_ms));
    if first_art == VoiceArt::Refused {
        let payload = core
            .shader_pipeline_refused(id, revision)
            .expect("a shader refusal");
        assert!(core.component_event(id, EventKind::Error, &payload));
    } else if first_art != VoiceArt::Timeout {
        voice_first_frame(core, (id, revision));
    }
    core.run_component_tasks();
    let arrived = welcome_commit(core, animator);
    let expected = match first_art {
        VoiceArt::Timeout => (4, 2, 0),
        VoiceArt::Refused => (0, 0, 1),
        _ => (0, 0, 0),
    };
    assert_eq!(voice_fallback(&arrived), expected, "{first_art:?}");
}

fn replace_voice_fallback(
    core: &mut Core<nsh_core::ApproxTextEngine>,
    animator: &mut Animator,
    art: nsh_core::NodeId,
    layer: (nsh_core::NodeId, u64),
) {
    let before = welcome_scale(animator, art);
    voice_first_frame(core, layer);
    let replaced = welcome_commit(core, animator);
    assert_eq!(
        replaced
            .iter()
            .filter(|item| matches!(item, MountItem::Delete { .. }))
            .count(),
        7
    );
    assert_eq!(
        welcome_scale(animator, art).to_bits(),
        before.to_bits(),
        "the shaded replacement does not retarget the in-flight cue"
    );
}

/// Moves the pointer to a still point below and beside him.
fn voice_pointer(core: &mut Core<nsh_core::ApproxTextEngine>, mounted: &[MountItem]) {
    use nsh_core::{EventKind, EventPayload, MouseEvent};

    let root = mounted
        .iter()
        .find_map(|item| match item {
            MountItem::Events { id, events } if events.contains(EventKind::MouseMove) => Some(*id),
            _ => None,
        })
        .expect("the window hears movement");
    let mut mouse = MouseEvent::default();
    mouse.page_position = nsh_core::Point::new(Points(400.0), Points(500.0));
    assert!(core.component_event(root, EventKind::MouseMove, &EventPayload::Mouse(mouse)));
}

/// Where he looks in each picture sent over the next second: his gaze's offset, then the sines of
/// his turn.
fn voice_looks(
    core: &mut Core<nsh_core::ApproxTextEngine>,
    animator: &mut Animator,
    clock: &nsh_core::time::Clock,
) -> Vec<[f32; 4]> {
    let mut looks = Vec::new();
    for _ in 0..60 {
        clock.advance_to(clock.now() + Duration::from_millis(16));
        if core.wants_frame() {
            core.run_frame(clock.now());
        }
        core.run_component_tasks();
        looks.extend(
            welcome_commit(core, animator)
                .iter()
                .filter_map(|item| match item {
                    MountItem::Shader {
                        layer: Some(layer), ..
                    } => Some([4, 5, 36, 37].map(|word| f32::from_bits(layer.uniforms[word]))),
                    _ => None,
                }),
        );
    }
    looks
}

fn check_welcome_voice_arrival(first_art: VoiceArt) {
    use std::time::SystemTime;

    use nsh_core::element::Environment;
    use nsh_core::time::Clock;

    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _time = clock.enter();
    let start = clock.now();
    let mut core = Core::new(
        nsh_core::ApproxTextEngine,
        Size::new(Points(440.0), Points(620.0)),
    );
    core.set_tokens(theme::tokens().expect("the product theme"));
    core.set_appearance(theme::appearance(theme::Look::Day));
    let window = (first_art == VoiceArt::Timeout).then(|| {
        let bounds = nsh_core::Bounds::new(
            nsh_core::Point::default(),
            Size::new(Points(440.0), Points(620.0)),
        );
        let mut window = nsh_core::desktop::WindowState::new(
            bounds,
            nsh_core::desktop::WindowPlacement::default(),
        );
        window.focused = true;
        window
    });
    core.set_environment(Environment {
        shaders: first_art != VoiceArt::Plain,
        window_state: window,
        ..Environment::default()
    });
    WELCOME_ART_STEP.set(Welcome::Voice);
    core.mount_root(&Root::new::<WelcomeArtPage>(|| ()));
    let mut animator = Animator::default();
    let first = welcome_commit(&mut core, &mut animator);
    let art = welcome_art(&first).expect("the Voice art slot is laid out");
    let layers = first
        .iter()
        .filter_map(|item| match item {
            MountItem::Shader {
                id,
                layer: Some(layer),
            } => Some((*id, layer.source_revision)),
            _ => None,
        })
        .collect::<Vec<_>>();
    animator.tick(0.0);
    core.run_component_tasks();
    let at_ms = match first_art {
        VoiceArt::Ready(ms) => ms,
        VoiceArt::Refused | VoiceArt::ReducedWhileWaiting => 300,
        VoiceArt::Timeout => 500,
        VoiceArt::Plain | VoiceArt::NoCompiler => 0,
    };
    let at = Duration::from_millis(at_ms).as_secs_f64();
    let plain = matches!(first_art, VoiceArt::Plain | VoiceArt::NoCompiler);
    let animated_before_art = !plain && animator.animating();
    if plain {
        let no_layers: [(nsh_core::NodeId, u64); 0] = [];
        assert_eq!(layers, no_layers);
        assert_eq!(voice_fallback(&first), (0, 0, 1));
    } else {
        let [layer] = layers[..] else {
            panic!("one shader layer in {first_art:?}");
        };
        assert_eq!(
            voice_fallback(&first),
            (0, 0, 0),
            "do not flash an underlay on mount"
        );
        reveal_voice_art(&mut core, &mut animator, &clock, first_art, layer, at_ms);
    }

    animator.tick(at);
    if first_art == VoiceArt::ReducedWhileWaiting {
        assert!(!animator.animating());
        assert_eq!(
            welcome_scale(&mut animator, art).to_bits(),
            1.0_f32.to_bits()
        );
        core.set_environment(Environment::default());
        welcome_commit(&mut core, &mut animator);
        assert!(
            !animator.animating(),
            "turning motion back on cannot replay this visit"
        );
        return;
    }
    assert_eq!(
        welcome_scale(&mut animator, art).to_bits(),
        0.9_f32.to_bits(),
        "{first_art:?}: the first art starts the cue"
    );
    assert!(
        !animated_before_art,
        "nothing animates before the first art"
    );
    animator.tick(at + 0.12);
    assert!((0.9..1.0).contains(&welcome_scale(&mut animator, art)));
    if first_art == VoiceArt::Timeout {
        clock.advance_to(start + Duration::from_millis(at_ms + 120));
        voice_pointer(&mut core, &first);
        let waiting = voice_looks(&mut core, &mut animator, &clock);
        assert!(!waiting.is_empty(), "he drifts while he waits");
        assert!(
            waiting.iter().flatten().all(|word| word.abs() < 1e-6),
            "he faces front until his first shaded frame: {:?}",
            waiting.last()
        );
        replace_voice_fallback(&mut core, &mut animator, art, layers[0]);
        let looks = voice_looks(&mut core, &mut animator, &clock);
        let turns: Vec<_> = looks.iter().map(|[.., down]| *down).collect();
        let [first, .., last] = turns[..] else {
            panic!("he turns once he is shaded");
        };
        assert!(
            first < 0.5 * last && last > 0.2,
            "he eases to it: {turns:?}"
        );
        assert!(turns.is_sorted(), "{turns:?}");
    }
    animator.tick(at + 0.239);
    assert!(animator.animating());
    animator.tick(at + 0.241);
    assert_eq!(
        welcome_scale(&mut animator, art).to_bits(),
        1.0_f32.to_bits()
    );
    assert!(!animator.animating());
    assert!(
        !core.wants_frame(),
        "{first_art:?}: Ready doesn't request frames at rest"
    );
}

#[test]
fn welcome_voice_arrives_when_the_first_shaded_frame_is_reported() {
    check_welcome_voice_arrival(compiler_voice_art(VoiceArt::Ready(300)));
    check_welcome_voice_arrival(compiler_voice_art(VoiceArt::Ready(0)));
}

#[test]
fn welcome_voice_arrives_with_the_first_plain_fallback() {
    check_welcome_voice_arrival(compiler_voice_art(VoiceArt::Timeout));
    check_welcome_voice_arrival(compiler_voice_art(VoiceArt::Refused));
    check_welcome_voice_arrival(VoiceArt::Plain);
}

#[test]
fn welcome_voice_stays_still_if_motion_is_reduced_before_the_first_art() {
    check_welcome_voice_arrival(compiler_voice_art(VoiceArt::ReducedWhileWaiting));
}

struct Greeting;

#[derive(Clone, PartialEq, nsh_core::element::Props)]
struct GreetingName {
    name: String,
}

impl Component for Greeting {
    type Props = GreetingName;
    type Event = NoEvent;

    fn view(GreetingName { name }: GreetingName, _: Scope<NoEvent>) -> impl IntoElement {
        use kumochi_shell_core::onboarding::Welcome;

        let screen = signal(Screen {
            page: Page::Welcome(Welcome::Greeting),
            assistant: name.clone(),
            welcome_name: name,
            welcome: super::super::welcome_view::Detail {
                generation: Some(1),
                ..Default::default()
            },
            ..Screen::default()
        });
        erase_view::content(
            0,
            Settings {
                screen,
                ..Settings::new(super::super::shortcut_section)
            },
            |_| {},
            move |_, _, _, input| {
                if let super::super::welcome_view::WelcomeInput::Name(name) = input {
                    screen.update(|screen| {
                        screen.assistant.clone_from(&name);
                        screen.welcome_name = name;
                    });
                }
            },
            |_| {},
        )
    }
}

#[test]
fn welcome_selects_the_saved_name_when_going_back_to_either_step() {
    let mut core = Core::new(
        nsh_core::ApproxTextEngine,
        Size::new(Points(440.0), Points(500.0)),
    );
    core.set_tokens(theme::tokens().expect("the product theme"));
    let (pages, updates) = async_channel::bounded(1);
    WELCOME_ART_PAGES.set(Some(updates));
    WELCOME_ART_STEP.set(Welcome::Connect);
    core.mount_root(&Root::new::<WelcomeArtPage>(|| ()));
    core.commit().expect("Connect mounted");
    for (step, units) in [(Welcome::YourName, 5), (Welcome::Greeting, 4)] {
        pages.try_send(step).expect("back");
        core.run_component_tasks();
        let items = core.commit().expect("the name step mounted").items;
        let field = items
            .iter()
            .find_map(|item| match item {
                MountItem::Input { id, config } if config.auto_focus => Some(*id),
                _ => None,
            })
            .expect("the name takes focus");
        assert!(items.iter().any(|item| matches!(item,
            MountItem::Command { id, command: nsh_core::Command::SetSelection { start: 0, end } } if *id == field && *end == units
        )), "{step:?}: typing should replace the whole saved name");
    }
}

#[test]
fn the_greeting_editor_resolves_readable_ink_and_caret_in_each_look() {
    use nsh_core::{Core, MountItem, Points, Size};

    for (look, color) in [
        (theme::Look::Day, 0x1B1A_2BFF),
        (theme::Look::Dusk, 0xF5F3_FFFF),
    ] {
        let mut core = Core::new(
            crate::platform::TextEngine::default(),
            Size::new(Points(440.0), Points(500.0)),
        );
        core.set_tokens(theme::tokens().expect("the product theme"));
        core.set_appearance(theme::appearance(look));
        core.mount_root(&Root::new::<Greeting>(|| GreetingName {
            name: "Kumo".to_owned(),
        }));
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
fn welcome_greeting_keeps_name_and_continue_reachable() {
    use nsh_core::element::Environment;

    for rtl in [false, true] {
        for (width, height) in [(360.0, 320.0), (440.0, 620.0)] {
            for (scale, pixel_ratio) in [(1.0, 1.0), (1.5, 1.0), (2.25, 1.0), (2.25, 1.125)] {
                assert_greeting_reachable(
                    &Environment {
                        window: Size::new(Points(width), Points(height)),
                        font_scale: scale,
                        pixel_ratio,
                        rtl,
                        ..Environment::default()
                    },
                    if height > 320.0 && scale < 1.5 {
                        "Kumo"
                    } else {
                        "WWWWW WWWWW WWWWWW WWWWW"
                    },
                );
            }
        }
    }
}

#[test]
fn welcome_pages_keep_the_body_and_footer_reachable() {
    use nsh_core::element::Environment;

    for step in [
        Welcome::YourName,
        Welcome::Language,
        Welcome::Connect,
        Welcome::Permissions,
        Welcome::Voice,
        Welcome::Shortcut,
        Welcome::Ready,
    ] {
        for (width, height) in [(360.0, 320.0), (440.0, 620.0)] {
            for rtl in [false, true] {
                for font_scale in [2.25, 2.0, 1.75, 1.5, 1.25, 1.0] {
                    assert_welcome_page_reachable(
                        step,
                        &Environment {
                            window: Size::new(Points(width), Points(height)),
                            rtl,
                            font_scale,
                            ..Environment::default()
                        },
                    );
                }
            }
        }
    }
}

#[test]
fn welcome_pages_keep_the_body_and_footer_reachable_in_spanish() {
    crate::words::in_spanish(welcome_pages_keep_the_body_and_footer_reachable);
}

#[test]
fn welcome_tab_walks_body_controls_and_footer_in_reading_order() {
    use nsh_core::element::Environment;
    use nsh_core::platform::{Idiom, Os};

    for os in [Os::Windows, Os::MacOs] {
        for (width, height, font_scale) in [
            (360.0, 320.0, 2.25),
            (440.0, 620.0, 1.0),
            (360.0, 320.0, 1.0),
        ] {
            for step in [
                Welcome::Connect,
                Welcome::Ready,
                Welcome::Language,
                Welcome::Greeting,
                Welcome::YourName,
                Welcome::Permissions,
                Welcome::Shortcut,
                Welcome::Voice,
            ] {
                let window = Size::new(Points(width), Points(height));
                let mut core = Core::new(nsh_core::ApproxTextEngine, window);
                core.set_content_culling(true);
                core.set_tokens(theme::tokens().expect("the product theme"));
                core.set_font_scale(font_scale);
                core.set_environment(Environment {
                    os,
                    idiom: Idiom::Desktop,
                    window,
                    font_scale,
                    ..Environment::default()
                });
                core.set_tree_order_tracking(true);
                WELCOME_ART_STEP.set(step);
                core.mount_root(&Root::new::<WelcomeArtPage>(|| ()));
                let mut items = Vec::new();
                commit_welcome_reveal(&mut core, &mut items, (Points::ZERO, 0));
                let body: &[&str] = match step {
                    Welcome::Connect => &["ChatGPT plan, Continue with ChatGPT"],
                    Welcome::Ready => &["Take a short tour"],
                    Welcome::Language => &[],
                    Welcome::Greeting => &["Assistant's name"],
                    Welcome::YourName => &["Your name"],
                    Welcome::Permissions => &["Input Monitoring, Open Settings"],
                    Welcome::Shortcut => &["Shortcut", "Press to set", "Try it here"],
                    Welcome::Voice => &[
                        "Use voice",
                        "Check microphone",
                        "Speak answers aloud",
                        "Juniper, Play",
                        "Kumo’s voice",
                        "Free memory when idle",
                    ],
                };
                let mut expected = body.to_vec();
                if step != Welcome::Language {
                    expected.push("Back");
                }
                expected.push("Finish later");
                expected.push(if step == Welcome::Ready {
                    "Finish"
                } else {
                    "Continue"
                });
                let case = format!("{os:?} {step:?} {width}x{height} {font_scale}×");
                assert_mounted_tabs(&core, &items, &expected, &case);
                for (control, name) in mounted_tab_order(&core, &items) {
                    let fault = crate::platform::panel::ring_fault(&mut core, control);
                    assert_eq!(fault, None, "{case}: {name}'s focus ring");
                }
            }
        }
    }
}

pub(in crate::platform) fn assert_mounted_tabs(
    core: &Core<impl nsh_core::TextEngine>,
    items: &[MountItem],
    expected: &[&str],
    case: &str,
) {
    let stops = mounted_tab_order(core, items);
    let [forward, backward] = [false, true].map(|back| {
        let mut at = None;
        (0..stops.len())
            .map(|_| {
                at = nsh_core::input::tab_stop(at, stops.len(), back, true);
                stops[at.expect("next Tab stop")].1.as_str()
            })
            .collect::<Vec<_>>()
    });
    let reversed: Vec<_> = expected.iter().copied().rev().collect();
    assert_eq!(
        (forward.as_slice(), backward.as_slice()),
        (expected, reversed.as_slice()),
        "{case}: Tab and Shift+Tab"
    );
}

fn mounted_tab_order(
    core: &Core<impl nsh_core::TextEngine>,
    items: &[MountItem],
) -> Vec<(nsh_core::NodeId, String)> {
    let order = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::TreeOrder(order) => Some(order),
            _ => None,
        })
        .expect("Tab traversal order");
    order
        .iter()
        .filter_map(|&node| {
            let frame = core.measure(node)?.frame;
            if frame.size.width <= Points::ZERO || frame.size.height <= Points::ZERO {
                return None;
            }
            items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if *id == node
                        && props.focus_stop(core.listens(node, nsh_core::EventKind::Press)) =>
                {
                    Some((
                        node,
                        props.accessibility.label.as_deref().map_or_else(
                            || {
                                items
                                    .iter()
                                    .find_map(|item| match item {
                                        MountItem::Text { id, text, .. }
                                            if ready_parent(items, *id) == Some(node) =>
                                        {
                                            Some(text.text.clone())
                                        }
                                        _ => None,
                                    })
                                    .unwrap_or_else(|| "unnamed".to_owned())
                            },
                            str::to_owned,
                        ),
                    ))
                }
                MountItem::Input { id, config } if *id == node && config.editable => {
                    let label = items.iter().rev().find_map(|item| match item {
                        MountItem::ViewProps { id, props } if *id == node => {
                            props.accessibility.label.as_deref()
                        }
                        _ => None,
                    });
                    Some((node, label.unwrap_or("editor").to_owned()))
                }
                _ => None,
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug)]
enum ScrollForm {
    Settings(kumochi_shell_core::presence::navigation::Section),
    EraseQuestion,
    Maintenance,
    EraseRefused,
}

thread_local! {
    static SCROLL_FORM: Cell<ScrollForm> = const { Cell::new(ScrollForm::EraseQuestion) };
}

struct MountedScrollForm;

impl Component for MountedScrollForm {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::grants_view::{GrantRow, GrantsDisplay};
        use crate::platform::settings_view::{self, GeneralDisplay, VoiceDisplay};
        use kumochi_protocol::message::{Category, Remaining};
        use kumochi_shell_core::grants::{Access, Grant, Offer, RowState, Seen, Witness};
        use kumochi_shell_core::link::LinkState;
        use kumochi_shell_core::runs::{EraseStatus, Maintenance, Refusal};
        use nsh_core::element::Styled;

        let form = SCROLL_FORM.get();
        let mut remaining = Remaining::default();
        remaining.add(Category::Connections);
        let (page, status) = match form {
            ScrollForm::Maintenance => (
                Page::Maintenance,
                EraseStatus::Maintenance(Maintenance::Incomplete {
                    remaining,
                    retry: Some(2),
                }),
            ),
            ScrollForm::EraseRefused => (Page::Refused, EraseStatus::Refused(Refusal::TooOld)),
            _ => (Page::Hidden, EraseStatus::Available),
        };
        let grants = GrantsDisplay {
            rows: vec![GrantRow {
                grant: Grant::Keys,
                state: RowState {
                    seen: Seen {
                        access: Access::Off,
                        offer: Offer::Settings,
                    },
                    failed: false,
                    witness: Witness::None,
                    unopened: false,
                    revision: 1,
                    prompt: false,
                    open: None,
                },
                reopen: false,
            }],
            ..GrantsDisplay::default()
        };
        let settings = Settings::new(super::super::shortcut_section);
        settings.screen.set(Screen {
            page,
            status,
            link: LinkState::Connected,
            window: 1,
            opening: Some(1),
            appearance_generation: Some(1),
            assistant: "Kumo".to_owned(),
            general: Arc::new(GeneralDisplay {
                assistant_saved: "Kumo".to_owned(),
                position: Some(0),
                ..GeneralDisplay::default()
            }),
            voice: Some(Arc::new(VoiceDisplay::installed([670_478_772, 65_051_089]))),
            grants: Arc::new(grants),
            ..Screen::default()
        });
        match form {
            ScrollForm::Settings(section) => settings_view::content(
                settings,
                move || section,
                signal(None),
                (px(160.0), settings_view::section_refs()),
                |_| {},
                |_, _| {},
                |_, _| {},
                (|| true, |_| {}),
            )
            .into_element(),
            ScrollForm::EraseQuestion => {
                let (open, question) = erase_view::consent(settings.screen, || true, |_, _| {});
                open();
                view().size_full().child(question).into_element()
            }
            ScrollForm::Maintenance | ScrollForm::EraseRefused => {
                erase_view::content(1, settings, |_| {}, |_, _, _, _| {}, |_| {}).into_element()
            }
        }
    }
}

#[test]
fn settings_and_recovery_tabs_reach_the_bottom_of_the_form() {
    use kumochi_shell_core::presence::navigation::Section;
    use nsh_core::element::Environment;
    use nsh_core::platform::{Idiom, Os};

    for (form, height, expected) in [
        (
            ScrollForm::Settings(Section::General),
            480.0,
            &[
                "General",
                "Kumo’s name",
                "Your name",
                "How Kumo should help",
                "Bar position",
                "Kumo’s frame rate",
                "Max frame rate",
                "Quit Kumochi",
            ][..],
        ),
        (
            ScrollForm::Settings(Section::Voice),
            480.0,
            &[
                "Voice",
                "Use voice",
                "Parakeet TDT 0.6B v3 · int8, Remove",
                "Microphone",
                "Speak answers aloud",
                "Phonon 31M (Q8) · Juniper, Remove",
                "Juniper, Play",
                "Kumo’s voice",
                "Free memory when idle",
            ],
        ),
        (
            ScrollForm::Settings(Section::Privacy),
            480.0,
            &[
                "Privacy",
                "Input Monitoring, Open Settings",
                "Clear Kumo’s chat, Clear…",
                "Delete everything, Delete…",
                "Your files, Open folder",
            ],
        ),
        (
            ScrollForm::EraseQuestion,
            320.0,
            &[
                &catalog().get(kumochi_shell_core::strings::Text::EraseConfirmTitle),
                "Also remove downloaded voice models",
                "Cancel",
            ],
        ),
        (
            ScrollForm::Maintenance,
            480.0,
            &[
                "Try again",
                "What to do about remaining sign-ins (opens in browser)",
            ],
        ),
        (
            ScrollForm::EraseRefused,
            96.0,
            &["How to start a fresh profile (opens in browser)", "Close"],
        ),
    ] {
        let window = Size::new(Points(520.0), Points(height));
        let mut core = Core::new(nsh_core::ApproxTextEngine, window);
        core.set_content_culling(true);
        core.set_tokens(theme::tokens().expect("theme"));
        core.set_font_scale(2.25);
        core.set_environment(Environment {
            window,
            font_scale: 2.25,
            os: Os::Windows,
            idiom: Idiom::Desktop,
            ..Environment::default()
        });
        core.set_tree_order_tracking(true);
        SCROLL_FORM.set(form);
        core.mount_root(&Root::new::<MountedScrollForm>(|| ()));
        let mut items = Vec::new();
        welcome_settled(&mut core, &mut items);
        assert_mounted_tabs(&core, &items, expected, &format!("{form:?}"));
    }
}

fn assert_welcome_page_reachable(step: Welcome, environment: &nsh_core::element::Environment) {
    use kumochi_shell_core::strings::Text;
    use nsh_core::AccessibilityRole;

    let size = environment.window;
    let mut core = Core::new(nsh_core::ApproxTextEngine, size);
    core.set_tokens(theme::tokens().expect("the product theme"));
    core.set_font_scale(environment.font_scale);
    core.set_environment(*environment);
    core.set_tree_order_tracking(true);
    WELCOME_ART_STEP.set(step);
    core.mount_root(&Root::new::<WelcomeArtPage>(|| ()));
    let mut items = Vec::new();
    let position = commit_welcome_reveal(&mut core, &mut items, (Points::ZERO, 0));
    let frame = |node| welcome_frame_in_window(&items, node);
    let (scroll, content) = items
        .iter()
        .find_map(|item| match item {
            MountItem::ScrollContent { id, size } => Some((*id, *size)),
            _ => None,
        })
        .expect("the body viewport");
    let viewport = frame(scroll);
    assert!(
        viewport.size.height >= Points(34.0 * environment.font_scale - 1.0),
        "{step:?} body {viewport:?} in {size:?} at {}×, rtl={}",
        environment.font_scale,
        environment.rtl
    );
    assert_eq!(
        content.width, viewport.size.width,
        "{step:?} at {}×, rtl={}",
        environment.font_scale, environment.rtl
    );
    let heading = items
        .iter()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.role == AccessibilityRole::Header =>
            {
                Some(frame(*id))
            }
            _ => None,
        })
        .expect("the heading");
    assert!(heading.origin.y >= viewport.origin.y);
    let ordinary = size.height > Points(320.0) && environment.font_scale < 1.25;
    if ordinary {
        assert_eq!(
            heading.origin.y,
            Points(if step == Welcome::Language {
                54.0
            } else {
                138.0
            })
        );
    }

    assert_fitted_welcome_footer(
        &items,
        step,
        viewport,
        size,
        ordinary.then_some(Points(566.0)),
    );
    if step == Welcome::YourName {
        let editor = items
            .iter()
            .find_map(|item| match item {
                MountItem::Input { id, config } if config.editable && config.auto_focus => {
                    Some(*id)
                }
                _ => None,
            })
            .expect("the editable user name mounts on entry");
        if ordinary {
            assert_eq!(frame(editor).origin.y, Points(220.0));
        }
        let next = ready_button(&items, &catalog().get(Text::OnboardingContinue));
        assert_greeting_tab_stops(&core, &items, editor, next);
        let (_, ring) =
            focus_welcome_control(&mut core, (scroll, editor), position, content.height);
        assert_eq!(ring, Points(4.0));
        assert_welcome_focus_ring(&core, scroll, editor, ring, step);
    } else if environment.font_scale > 2.0
        && matches!(
            step,
            Welcome::Connect
                | Welcome::Permissions
                | Welcome::Voice
                | Welcome::Shortcut
                | Welcome::Ready
        )
    {
        assert_welcome_body_control(&mut core, &items, scroll, position, content.height, step);
    }
}

fn assert_welcome_body_control(
    core: &mut Core<impl nsh_core::TextEngine>,
    items: &[MountItem],
    scroll: nsh_core::NodeId,
    position: (Points, u32),
    content_height: Points,
    step: Welcome,
) {
    use kumochi_shell_core::strings::Text;

    let action = match step {
        Welcome::Connect => Text::AccountContinue,
        Welcome::Permissions => Text::GrantOpenSettings,
        Welcome::Voice => Text::OnboardingVoiceCheck,
        Welcome::Shortcut => Text::ShortcutCapture,
        Welcome::Ready => Text::OnboardingTour,
        _ => unreachable!("this page has no action in the focus matrix"),
    };
    let action = catalog().get(action);
    let (label, control) = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if *text.text == action => ready_parent(items, *id)
                .filter(|&parent| {
                    items.iter().rev().any(|item| {
                        matches!(item, MountItem::ViewProps { id, props }
                            if *id == parent && props.focus_stop(core.listens(parent, nsh_core::EventKind::Press)))
                    })
                })
                .map(|parent| (*id, parent)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{step:?} has a keyboard control for {action}"));
    let label = welcome_frame_in_window(items, label);
    let button = welcome_frame_in_window(items, control);
    assert!(
        label.origin.x >= button.origin.x && label.right() <= button.right(),
        "{step:?}: {label:?} must fit the width of {button:?}"
    );
    let (_, ring) = focus_welcome_control(core, (scroll, control), position, content_height);
    assert_welcome_focus_ring(core, scroll, control, ring, step);
}

fn assert_fitted_welcome_footer(
    items: &[MountItem],
    step: Welcome,
    viewport: nsh_core::Bounds<Points>,
    size: Size<Points>,
    initial_text_y: Option<Points>,
) {
    use kumochi_shell_core::strings::Text;

    let strings = catalog();
    let primary = if step == Welcome::Ready {
        Text::OnboardingFinish
    } else {
        Text::OnboardingContinue
    };
    let frame = |node| welcome_frame_in_window(items, node);
    for label in [Text::OnboardingClose, primary]
        .into_iter()
        .chain((step != Welcome::Language).then_some(Text::OnboardingBack))
    {
        let text = ready_text(items, &strings.get(label)).expect("the footer action label");
        let button = ready_parent(items, text).expect("the footer button");
        for bounds in [frame(button), frame(text)] {
            assert!(
                bounds.origin.x >= Points::ZERO
                    && bounds.right() <= size.width
                    && bounds.origin.y >= viewport.bottom()
                    && bounds.bottom() <= size.height,
                "{step:?} {label:?}: {bounds:?} outside {size:?} below {viewport:?}"
            );
        }
        if let Some(y) = initial_text_y {
            assert_eq!(frame(text).origin.y, y);
        }
    }
}

fn assert_greeting_reachable(environment: &nsh_core::element::Environment, name: &'static str) {
    use kumochi_shell_core::strings::Text;
    use nsh_core::AccessibilityRole;

    let size = environment.window;
    let mut core = Core::new(nsh_core::ApproxTextEngine, size);
    core.set_tokens(theme::tokens().expect("the product theme"));
    core.set_font_scale(environment.font_scale);
    core.set_environment(*environment);
    core.set_tree_order_tracking(true);
    core.mount_root(&Root::new::<Greeting>(move || GreetingName {
        name: name.to_owned(),
    }));
    let mut items = Vec::new();
    let (offset, applied) = commit_welcome_reveal(&mut core, &mut items, (Points::ZERO, 0));
    let (scroll, content) = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ScrollContent { id, size } => Some((*id, *size)),
            _ => None,
        })
        .expect("the body viewport");
    let (editor, config) = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Input { id, config } => Some((*id, config)),
            _ => None,
        })
        .expect("the name field mounts without user scrolling");
    assert!(config.editable && config.auto_focus);
    assert_eq!(config.rtl, environment.rtl);
    assert!(items.iter().any(|item| matches!(item,
        MountItem::InputValue { id, text, .. } if *id == editor && text == name
    )));
    let greeting = catalog().with_names(Text::OnboardingGreeting, name);
    let heading = ready_text(&items, &greeting).expect("the full greeting");
    assert!(items.iter().any(|item| matches!(item,
        MountItem::ViewProps { id, props }
            if *id == heading && props.accessibility.role == AccessibilityRole::Header
    )));
    assert!(items.iter().any(|item| matches!(item,
        MountItem::Text { id, text, .. } if *id == heading && text.max_lines == 0
    )));
    let next_text =
        ready_text(&items, &catalog().get(Text::OnboardingContinue)).expect("the Continue label");
    let next = ready_parent(&items, next_text).expect("the Continue button");
    assert_greeting_tab_stops(&core, &items, editor, next);

    let frame = |id| welcome_frame_in_window(&items, id);
    let viewport = frame(scroll);
    let field = frame(editor);
    let next_bounds = frame(next);
    let heading = frame(heading);
    let next_text = frame(next_text);
    assert!(heading.origin.y >= viewport.origin.y && heading.bottom() <= field.origin.y);
    assert!(next_bounds.origin.y >= viewport.bottom() && next_bounds.bottom() <= size.height);
    assert!(next_bounds.origin.x >= Points::ZERO && next_bounds.right() <= size.width);
    assert!(
        next_text.origin.x >= Points::ZERO
            && next_text.right() <= size.width
            && next_text.origin.y >= viewport.bottom()
            && next_text.bottom() <= size.height,
        "{next_text:?} must fit below {viewport:?} in {size:?}"
    );
    if name == "Kumo" {
        assert_eq!(offset, Points::ZERO);
        assert_eq!(heading.origin.y, Points(138.0));
        assert_eq!(field.origin.y, Points(220.0));
        assert_eq!(next_text.origin.y, Points(566.0));
    }
    let (resting, ring) = focus_welcome_control(
        &mut core,
        (scroll, editor),
        (offset, applied),
        content.height,
    );
    assert_eq!(ring, Points(4.0));
    assert_welcome_focus_ring(&core, scroll, editor, ring, Welcome::Greeting);
    if size.height <= Points(320.0) && environment.font_scale > 2.0 {
        assert_greeting_reflows_but_does_not_follow_scroll(
            &mut core,
            (scroll, editor),
            (resting, applied),
        );
    }
}

fn commit_welcome_reveal(
    core: &mut Core<impl nsh_core::TextEngine>,
    items: &mut Vec<MountItem>,
    (offset, applied): (Points, u32),
) -> (Points, u32) {
    use nsh_core::{Command, Point};

    welcome_settled(core, items);
    let scrolls = ready_scrolls(items);
    match scrolls.as_slice() {
        [] => (offset, applied),
        [
            (
                id,
                Command::ScrollTo {
                    x,
                    y,
                    animated: false,
                },
            ),
        ] => {
            core.set_scroll_offset(*id, Point::new(*x, *y), applied + 1);
            welcome_settled(core, items);
            assert_eq!(ready_scrolls(items), scrolls);
            (*y, applied + 1)
        }
        _ => panic!("expected at most one layout reveal: {scrolls:?}"),
    }
}

fn assert_greeting_tab_stops(
    core: &Core<impl nsh_core::TextEngine>,
    items: &[MountItem],
    editor: nsh_core::NodeId,
    next: nsh_core::NodeId,
) {
    let order = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::TreeOrder(order) => Some(order),
            _ => None,
        })
        .expect("tab traversal order");
    let stops: Vec<_> = order
        .iter()
        .copied()
        .filter(|node| {
            *node == editor
                || items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::ViewProps { id, props } if id == node => {
                            Some(props.focus_stop(core.listens(*node, nsh_core::EventKind::Press)))
                        }
                        _ => None,
                    })
                    .unwrap_or(false)
        })
        .collect();
    assert_eq!(stops.first(), Some(&editor));
    assert_eq!(stops.last(), Some(&next));
}

fn focus_welcome_control(
    core: &mut Core<impl nsh_core::TextEngine>,
    (scroll, control): (nsh_core::NodeId, nsh_core::NodeId),
    (offset, applied): (Points, u32),
    content_height: Points,
) -> (Points, Points) {
    use nsh_core::{EventKind, EventPayload, Point, platform::InputModality};

    let viewport = core.measure(scroll).expect("the body viewport");
    let field = core.measure(control).expect("the control");
    let top = field.page.y - viewport.page.y;
    let height = viewport.frame.size.height;
    let delta = nsh_core::scroll::reveal_focus_delta(top, top + field.frame.size.height, height);
    let resting = Points(
        (offset + delta)
            .0
            .clamp(0.0, (content_height - height).0.max(0.0)),
    );
    core.set_scroll_offset(scroll, Point::new(Points::ZERO, resting), applied);
    core.set_input_modality(InputModality::Keyboard);
    core.set_states(control, nsh_core::tailwind::state::FOCUSED);
    core.component_event(control, EventKind::Focus, &EventPayload::None);
    let mut focused = Vec::new();
    welcome_settled(core, &mut focused);
    assert_eq!(ready_scrolls(&focused).as_slice(), &[]);
    let outline = focused
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewStyle { id, style } if *id == control => Some(style.outline),
            _ => None,
        })
        .expect("keyboard focus style");
    assert!(outline.is_visible());
    (resting, (outline.width + outline.offset).max(Points::ZERO))
}

fn assert_welcome_focus_ring(
    core: &Core<impl nsh_core::TextEngine>,
    scroll: nsh_core::NodeId,
    control: nsh_core::NodeId,
    ring: Points,
    step: Welcome,
) {
    let viewport = core.measure(scroll).expect("the viewport");
    let field = core.measure(control).expect("the focused control");
    let left = field.page.x - viewport.page.x;
    let top = field.page.y - viewport.page.y;
    let gaps = [
        left,
        top,
        viewport.frame.size.width - left - field.frame.size.width,
        viewport.frame.size.height - top - field.frame.size.height,
    ];
    assert!(
        gaps.into_iter().all(|gap| gap >= ring),
        "{step:?}: {gaps:?} must clear the focus ring with {ring:?} outward reach"
    );
}

fn assert_greeting_reflows_but_does_not_follow_scroll(
    core: &mut Core<impl nsh_core::TextEngine>,
    (scroll, editor): (nsh_core::NodeId, nsh_core::NodeId),
    position: (Points, u32),
) {
    use nsh_core::{EventKind, EventPayload, Point};

    core.input_changed(editor, "W", 1);
    assert!(core.component_event(
        editor,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "W".into(),
            count: 1,
            stamp: 0,
            splice: None,
        }
    ));
    let mut edited = Vec::new();
    let (offset, applied) = commit_welcome_reveal(core, &mut edited, position);
    assert!(
        offset < position.0,
        "the shorter heading moves the editor up"
    );
    assert_welcome_focus_ring(core, scroll, editor, Points(4.0), Welcome::Greeting);
    let heading = ready_text(
        &edited,
        &catalog().with_names(kumochi_shell_core::strings::Text::OnboardingGreeting, "W"),
    )
    .expect("the mounted heading updates with the name");

    core.set_scroll_offset(scroll, Point::new(Points::ZERO, Points::ZERO), applied);
    let mut scrolled = Vec::new();
    welcome_settled(core, &mut scrolled);
    assert_eq!(ready_scrolls(&scrolled).as_slice(), &[]);
    let field = core.measure(editor).expect("the same editor");
    let viewport = core.measure(scroll).expect("the viewport");
    assert!(field.page.y >= viewport.page.y + viewport.frame.size.height);
    assert!(
        !scrolled
            .iter()
            .any(|item| matches!(item, MountItem::Delete { id } if *id == heading)),
        "scrolling back to the heading must not remount it"
    );
    let heading = core.measure(heading).expect("the updated heading");
    assert!(heading.frame.size.height > Points::ZERO);
    assert!(heading.page.y < viewport.page.y + viewport.frame.size.height);
    assert!(heading.page.y + heading.frame.size.height > viewport.page.y);
}

#[test]
fn quit_waits_for_the_last_cleanup_write_even_after_it_left_the_queue() {
    let (send, reports) = async_channel::unbounded();
    let (done, logged) = async_channel::bounded(1);
    let (finish_write, writing) = async_channel::bounded::<()>(1);
    let failure = 7_u8;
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
fn the_window_grant_admits_the_dock_its_panel_both_app_windows_the_helper_and_the_quit_question() {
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
        access.check_window(
            WindowKind::Panel,
            &crate::platform::grant_helper::attributes(kumochi_shell_core::grants::Grant::Keys),
            4
        ),
        Ok(()),
        "the helper beside System Settings has its own slot"
    );
    assert_eq!(
        access.check_window(
            WindowKind::Dialog,
            &quit_question::attributes(kumochi_shell_core::strings::Text::QuitQuestion),
            5
        ),
        Ok(()),
        "the quit question opens over every other window"
    );
    assert!(access.allows_application(), "the root owns explicit quit");
}

/// The admitted profile folder is held only until the open answers or its bound passes: an open
/// that never answers can't keep it, and a late answer still counts. Mutation: hold the folder
/// until the open answers.
#[test]
fn the_profile_folder_is_released_at_the_open_s_answer_or_its_bound() {
    struct Held(Rc<std::cell::Cell<bool>>);
    impl Drop for Held {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    let mut cx = Context::from_waker(Waker::noop());
    let released = Rc::new(std::cell::Cell::new(false));
    let (answer, answers) = async_channel::bounded::<bool>(1);
    let open = async move { answers.recv().await.unwrap_or(false) };
    let mut waiting = pin!(opened_holding(
        Held(Rc::clone(&released)),
        open,
        std::future::pending()
    ));
    assert_eq!(waiting.as_mut().poll(&mut cx), Poll::Pending);
    assert!(!released.get(), "held while the open is out");
    answer.try_send(true).expect("room for the answer");
    assert_eq!(waiting.as_mut().poll(&mut cx), Poll::Ready(true));
    assert!(released.get(), "released at the answer");

    let released = Rc::new(std::cell::Cell::new(false));
    let (answer, answers) = async_channel::bounded::<bool>(1);
    let open = async move { answers.recv().await.unwrap_or(false) };
    let mut late = pin!(opened_holding(
        Held(Rc::clone(&released)),
        open,
        std::future::ready(())
    ));
    assert_eq!(late.as_mut().poll(&mut cx), Poll::Pending);
    assert!(released.get(), "released at the bound, the open still out");
    answer.try_send(true).expect("room for the answer");
    assert_eq!(
        late.as_mut().poll(&mut cx),
        Poll::Ready(true),
        "the late answer counts"
    );
}

thread_local! {
    static READY_INPUTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static READY_NEEDS_MODEL: Cell<bool> = const { Cell::new(false) };
}

/// Welcome's Ready page as the app window mounts it; each input it tells the pump lands in
/// `READY_INPUTS` by kind.
struct ReadyPage;

impl Component for ReadyPage {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let screen = signal(Screen {
            page: Page::Welcome(Welcome::Ready),
            assistant: "Kumo".to_owned(),
            welcome: super::super::welcome_view::Detail {
                generation: Some(1),
                needs_model: READY_NEEDS_MODEL.take(),
                ..Default::default()
            },
            ..Screen::default()
        });
        super::super::welcome_view::welcome(
            Welcome::Ready,
            0,
            Settings {
                screen,
                ..Settings::new(super::super::shortcut_section)
            },
            |_| {},
            |_, _, _, input| {
                READY_INPUTS.with_borrow_mut(|inputs| inputs.push(format!("{input:?}")));
            },
        )
    }
}

fn ready_text(items: &[MountItem], label: &str) -> Option<nsh_core::NodeId> {
    items.iter().find_map(|item| match item {
        MountItem::Text { id, text, .. } if &*text.text == label => Some(*id),
        _ => None,
    })
}

fn ready_parent(items: &[MountItem], node: nsh_core::NodeId) -> Option<nsh_core::NodeId> {
    items.iter().find_map(|item| match item {
        MountItem::Insert { parent, child, .. } if *child == node => Some(*parent),
        _ => None,
    })
}

/// Where `tip` and then its region show in the window, once it is known that a screen reader
/// hears it: the press filled a text that the first `idle` items had mounted empty, in a polite
/// region that took no room until then.
fn tip_a_reader_hears(
    items: &[MountItem],
    idle: usize,
    tip: &str,
) -> [nsh_core::Bounds<Points>; 2] {
    let node = ready_text(items, tip).unwrap_or_else(|| panic!("no tip {tip:?}"));
    assert!(
        items[..idle].iter().any(|item| matches!(
            item, MountItem::Text { id, text, .. } if *id == node && text.text.is_empty()
        )),
        "{tip:?} fills a text the reader already knows"
    );
    let polite = |id: &nsh_core::NodeId| {
        items[..idle].iter().any(|item| {
            matches!(
                item, MountItem::ViewProps { id: view, props } if view == id
                    && props.accessibility.live_region == nsh_core::LiveRegion::Polite
            )
        })
    };
    let region = std::iter::successors(ready_parent(items, node), |&id| ready_parent(items, id))
        .find(polite)
        .unwrap_or_else(|| panic!("{tip:?} is in no polite region"));
    let height = |items: &[MountItem]| {
        items.iter().rev().find_map(|item| match item {
            MountItem::Frame { id, frame } if *id == region => Some(frame.size.height),
            _ => None,
        })
    };
    assert_eq!(
        height(&items[..idle]),
        Some(Points(0.0)),
        "its polite region takes no room before the tour"
    );
    assert!(height(items).is_some_and(|height| height > Points(0.0)));
    [node, region].map(|node| welcome_frame_in_window(items, node))
}

/// The Ready page mounted in a window `width` wide, for someone with `environment`'s text size
/// and wish for less motion.
fn ready_mounted(
    width: f32,
    environment: &nsh_core::element::Environment,
) -> (Core<crate::platform::TextEngine>, Vec<MountItem>) {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        Size::new(Points(width), Points(620.0)),
    );
    core.set_tokens(theme::tokens().expect("the product theme"));
    core.set_font_scale(environment.font_scale);
    core.set_environment(*environment);
    READY_INPUTS.take();
    core.mount_root(&Root::new::<ReadyPage>(|| ()));
    let items = core.commit().expect("the Ready page").items;
    (core, items)
}

/// The button of Ready's that reads `label`.
fn ready_button(items: &[MountItem], label: &str) -> nsh_core::NodeId {
    ready_text(items, label)
        .and_then(|text| ready_parent(items, text))
        .unwrap_or_else(|| panic!("no {label}"))
}

fn ready_press(core: &mut Core<crate::platform::TextEngine>, button: nsh_core::NodeId) {
    core.component_event(
        button,
        nsh_core::EventKind::Press,
        &nsh_core::EventPayload::Press(nsh_core::PressEvent::default()),
    );
}

/// Commits until the page is at rest, running what each commit's layout and events owe it, and
/// adds what that mounted to `items`.
fn welcome_settled(core: &mut Core<impl nsh_core::TextEngine>, items: &mut Vec<MountItem>) {
    use nsh_core::element::JsEvent;

    for _ in 0..8 {
        core.run_component_tasks();
        let batch = core.commit();
        let mut events = Vec::new();
        core.take_events(&mut events);
        if batch.is_none() && events.is_empty() {
            return;
        }
        items.extend(batch.into_iter().flat_map(|batch| batch.items));
        for event in events {
            match event {
                JsEvent::Event(id, kind, payload) => {
                    core.component_event(id, kind, &payload);
                }
                JsEvent::LayoutListener {
                    host,
                    id,
                    listener,
                    frame,
                } => core.component_layout(host, id, &listener, frame),
                _ => {}
            }
        }
    }
    panic!("Welcome never came to rest");
}

/// The scrolls `items` ask of the platform, in order: of which view, and where to.
fn ready_scrolls(items: &[MountItem]) -> Vec<(nsh_core::NodeId, nsh_core::Command)> {
    use nsh_core::Command::{ScrollTo, ScrollToEnd};
    items
        .iter()
        .filter_map(|item| match item {
            MountItem::Command { id, command } => Some((*id, command.clone())),
            _ => None,
        })
        .filter(|(_, command)| matches!(command, ScrollTo { .. } | ScrollToEnd { .. }))
        .collect()
}

/// The press that opened the tour, and mounted `opening`, moved the page `body`, which shows in
/// `shown`, as little as shows the `button` and all the tips in `region`; where they are taller
/// together than what shows, it put the button at the top, the gap above it and so its focus
/// ring in view, and as much of the tips as fits below. It glides unless `environment` asks
/// for less motion. Returns how far down it sent the page.
fn the_page_keeps_the_tour_in_view(
    opening: &[MountItem],
    body: nsh_core::NodeId,
    [button, region, shown]: [nsh_core::Bounds<Points>; 3],
    environment: &nsh_core::element::Environment,
) -> Points {
    let top = button.origin.y.0 - 8.0;
    let owed = if region.bottom() <= shown.bottom() {
        None
    } else if region.bottom().0 - top <= shown.size.height.0 {
        Some(region.bottom().0 - shown.bottom().0)
    } else {
        Some(top - shown.origin.y.0)
    };
    assert_eq!(
        owed.is_some(),
        environment.font_scale > 1.0,
        "the tips open out of view at large text only: {region:?} in {shown:?}"
    );
    let scrolls = ready_scrolls(opening);
    let by = match (owed, &scrolls[..]) {
        (None, []) => 0.0,
        (Some(owed), [(page, nsh_core::Command::ScrollTo { y, animated, .. })])
            if *page == body
                && (y.0 - owed).abs() < 0.01
                && *animated != environment.reduce_motion =>
        {
            y.0
        }
        _ => panic!(
            "the page scrolls {owed:?} to show {button:?} and the tips in {region:?}, gliding \
             unless less motion is asked for ({}), not {scrolls:?}",
            environment.reduce_motion
        ),
    };
    let ring = 2.0 * kumochi_shell_core::button::RING;
    assert!(
        button.origin.y.0 - by >= shown.origin.y.0 + ring
            && button.bottom().0 - by + ring <= shown.bottom().0,
        "the button that keeps the focus, and its ring, stay in view: {button:?} moved up \
         {by} in {shown:?}"
    );
    Points(by)
}

/// Without a model, Ready asks for one instead of inviting a conversation. Mutation: invite one
/// whatever is connected.
#[test]
fn ready_asks_for_a_model_instead_of_a_conversation_while_none_can_answer() {
    READY_NEEDS_MODEL.set(true);
    let (_core, items) = ready_mounted(440.0, &nsh_core::element::Environment::default());
    assert!(
        ready_text(
            &items,
            "Kumo still needs a model before you can chat. Connect a plan or a key, or set up a \
             model on this computer, in Settings. You can change these choices in Settings. Kumo \
             is an AI and can make mistakes."
        )
        .is_some()
    );
}

// One announcement: several polite changes at once would leave a reader only the last.
const READY_TIPS: &str = "I live in the dock, the short line on your screen. Point at it to see me.\n\
                          My card there has Chat, Tasks and Settings.\n\
                          You can check or change your shortcut in Settings.";

/// Requirement 2.6: Ready's short tour fills one text a screen reader already knows with its
/// three tips, a line each, in a polite region that takes no room until then, wrapped inside the
/// page at large text, and its button says whether they show; only Finish finishes. Mutation:
/// show the tips unasked, mount them only on the press, give each its own text, drop the live
/// region or the button's expanded state, reorder the tips, or keep them to one line.
#[test]
fn ready_s_short_tour_shows_its_tips_on_the_page_for_readers_and_large_text() {
    for (width, scale) in [(440.0, 1.0), (360.0, 2.25)] {
        let environment = nsh_core::element::Environment {
            font_scale: scale,
            ..Default::default()
        };
        let (mut core, mut items) = ready_mounted(width, &environment);
        assert!(
            ready_text(
                &items,
                "Open the dock to start a conversation. You can change these choices in Settings. \
                 Kumo is an AI and can make mistakes."
            )
            .is_some(),
            "Ready's help includes the AI notice before any interaction"
        );
        assert_eq!(
            ready_text(&items, READY_TIPS),
            None,
            "no tips before they are asked for"
        );
        let tour = ready_button(&items, "Take a short tour");
        let expanded = |items: &[MountItem]| {
            items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == tour => {
                    Some(props.accessibility.state.expanded)
                }
                _ => None,
            })
        };
        assert_eq!(expanded(&items), Some(Some(false)), "collapsed at first");
        let idle = items.len();
        ready_press(&mut core, tour);
        items.extend(core.commit().expect("the tips redraw the page").items);
        assert_eq!(READY_INPUTS.take(), [""; 0], "the tour finishes nothing");
        assert_eq!(expanded(&items), Some(Some(true)), "expanded with its tips");
        let page = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ScrollContent { id, size } => {
                    let shown = welcome_frame_in_window(&items, *id);
                    Some(nsh_core::Bounds::new(shown.origin, *size))
                }
                _ => None,
            })
            .expect("the page's scroll content");
        let [bounds, _] = tip_a_reader_hears(&items, idle, READY_TIPS);
        assert!(
            bounds.origin.x >= page.origin.x
                && bounds.right() <= page.right()
                && bounds.origin.y >= page.origin.y
                && bounds.bottom() <= page.bottom(),
            "the tips at {width} wide and {scale}x are inside the page: {bounds:?} in {page:?}"
        );
        // One 20-point line is 45 points at 225%, where each tip is wider than the page.
        let lines = if scale > 1.0 { 6.0 } else { 3.0 };
        assert!(
            bounds.size.height >= Points(lines * 20.0 * scale),
            "three tips, wrapped: {bounds:?}"
        );
        ready_press(&mut core, tour);
        items.extend(core.commit().expect("the tips leave the page").items);
        assert_eq!(expanded(&items), Some(Some(false)), "collapsed again");

        ready_press(&mut core, ready_button(&items, "Finish"));
        assert_eq!(READY_INPUTS.take(), ["Finish"]);
    }
}

/// The page's scroll view on Ready.
fn ready_body(items: &[MountItem]) -> nsh_core::NodeId {
    items
        .iter()
        .find_map(|item| match item {
            MountItem::ScrollContent { id, .. } => Some(*id),
            _ => None,
        })
        .expect("the page's scroll view")
}

/// Requirement 2.6 at large text, where the tips open below what shows of the page: the press
/// that opens them scrolls the page to them without losing the button that keeps the focus,
/// and a relayout while they show scrolls nothing. Mutation: reveal nothing, the tips alone or
/// on each layout, always or never glide, or leave no gap above the button.
#[test]
fn ready_s_short_tour_scrolls_to_its_tips_and_keeps_its_button_in_view() {
    // The window as it opens, at default text and at 225%, and a narrow one at 225% for someone
    // who asked for less motion.
    for (width, scale, reduce_motion) in [
        (440.0, 1.0, false),
        (440.0, 2.25, false),
        (360.0, 2.25, true),
    ] {
        let environment = nsh_core::element::Environment {
            font_scale: scale,
            reduce_motion,
            ..Default::default()
        };
        let (mut core, mut items) = ready_mounted(width, &environment);
        welcome_settled(&mut core, &mut items);
        let (tour, body) = (
            ready_button(&items, "Take a short tour"),
            ready_body(&items),
        );
        let idle = items.len();
        ready_press(&mut core, tour);
        welcome_settled(&mut core, &mut items);
        let [_, region] = tip_a_reader_hears(&items, idle, READY_TIPS);
        let [button, shown] = [tour, body].map(|node| welcome_frame_in_window(&items, node));
        the_page_keeps_the_tour_in_view(
            &items[idle..],
            body,
            [button, region, shown],
            &environment,
        );

        // The reader goes back to the page's top; then the window is made narrower and shorter,
        // which lays the tour out again.
        let applied = u32::try_from(ready_scrolls(&items).len()).expect("a scroll at most");
        core.set_scroll_offset(body, nsh_core::geometry::Point::default(), applied);
        let settled = items.len();
        core.set_viewport(Size::new(Points(width - 40.0), Points(520.0)));
        welcome_settled(&mut core, &mut items);
        let [_, region] = tip_a_reader_hears(&items, idle, READY_TIPS);
        let shown = welcome_frame_in_window(&items, body);
        assert_eq!(
            region.bottom() > shown.bottom(),
            scale > 1.0,
            "at large text the tips are out of view from there: {region:?} in {shown:?}"
        );
        assert_eq!(
            ready_scrolls(&items[settled..]),
            [],
            "a relayout is not a press"
        );
    }
}

/// Requirement 2.6, hiding the tips: the page is told to stay where it last said it was,
/// without a glide, so a reveal still on its way stops there and a reader keeps a place the
/// shorter page still has. The word goes out after the page's new size, so a place past its
/// new end is the scroller's to clamp. Mutation: scroll nothing on hiding, glide, go to the
/// page's end or its top, or forget where the reader went.
#[test]
fn hiding_ready_s_short_tour_leaves_the_page_where_it_is() {
    use nsh_core::geometry::point;
    use nsh_core::{EventKind, EventPayload};

    // Narrow, at 225%, and then short enough that the page scrolls 80 points without its tips
    // too, whatever the platform's text measures.
    let environment = nsh_core::element::Environment {
        font_scale: 2.25,
        ..Default::default()
    };
    let (mut core, mut items) = ready_mounted(360.0, &environment);
    welcome_settled(&mut core, &mut items);
    let (tour, body) = (
        ready_button(&items, "Take a short tour"),
        ready_body(&items),
    );
    // How far the page's content runs past what shows of it, as it was last laid out.
    let past = |items: &[MountItem]| {
        let content = items.iter().rev().find_map(|item| match item {
            MountItem::ScrollContent { id, size } if *id == body => Some(size.height),
            _ => None,
        });
        content.expect("the page's content") - welcome_frame_in_window(items, body).size.height
    };
    let height = Points(620.0) + past(&items) - Points(80.0);
    core.set_viewport(Size::new(Points(360.0), height));
    welcome_settled(&mut core, &mut items);
    let short = past(&items);
    assert!(
        short > Points(40.0),
        "the page scrolls without its tips: {short:?}"
    );

    // Hidden before the reveal has reported anything, from a place the shorter page still has,
    // and from the tips' end, which it hasn't.
    for read_to in [None, Some(Points(20.0)), Some(Points(f32::INFINITY))] {
        ready_press(&mut core, tour);
        welcome_settled(&mut core, &mut items);
        let long = past(&items);
        assert!(long > short, "the tips make the page longer: {long:?}");
        let at = read_to.map_or(Points(0.0), |to| Points(to.0.min(long.0)));
        if read_to.is_some() {
            let applied = u32::try_from(ready_scrolls(&items).len()).expect("a few scrolls");
            core.set_scroll_offset(body, point(Points(0.0), at), applied);
            core.component_event(
                body,
                EventKind::Scroll,
                &EventPayload::Scroll(point(Points(0.0), at)),
            );
            welcome_settled(&mut core, &mut items);
        }
        let shown = items.len();
        ready_press(&mut core, tour);
        welcome_settled(&mut core, &mut items);
        let stay = nsh_core::Command::ScrollTo {
            x: Points(0.0),
            y: at,
            animated: false,
        };
        assert_eq!(
            ready_scrolls(&items[shown..]),
            [(body, stay)],
            "hiding the tips leaves the page where it last said it was, {at:?}"
        );
        let hiding = &items[shown..];
        let shrunk = hiding
            .iter()
            .position(|item| matches!(item, MountItem::ScrollContent { id, .. } if *id == body));
        let told = hiding
            .iter()
            .position(|item| matches!(item, MountItem::Command { id, .. } if *id == body));
        assert!(
            shrunk.is_some() && shrunk < told && past(&items) == short,
            "told after the page is its shorter self: {shrunk:?} then {told:?}"
        );
    }
}

thread_local! {
    static READY_LEAVES: Cell<Option<async_channel::Receiver<[i8; 2]>>> = const { Cell::new(None) };
}

/// Ready's Kumo alone, leaving once the test says which way the dock lies.
struct ReadyArt;

impl Component for ReadyArt {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let leaving = signal(None);
        if let Some(leaves) = READY_LEAVES.take() {
            spawn(async move {
                while let Ok(toward) = leaves.recv().await {
                    leaving.set(Some(toward));
                }
            });
        }
        crate::ui::kumo::view::leaving_face(Welcome::Ready, move || leaving.get())
    }
}

/// The one view whose opacity the leave drives: its offset across and down, scale and opacity.
fn ready_departure(animator: &mut Animator) -> [f32; 4] {
    let mut poses = Vec::new();
    animator.write(Some, |_, values, _| {
        if let Some(opacity) = values.opacity {
            let [across, down, scale] = [0, 1, 2].map(|at| values.transform[at]);
            poses.push([across, down, scale, Some(opacity)].map(|value| value.expect("bound")));
        }
    });
    let [pose] = poses[..] else {
        panic!("one leaving slot, not {poses:?}");
    };
    pose
}

/// Kumo leaves Ready on its own slot's native bindings: 28 points toward the dock on each axis,
/// to 60% and clear in 240 ms; reduced motion only fades, in 120 ms; a hidden window animates
/// nothing. Mutation: move under reduced motion, start while hidden, or jump to the end.
#[test]
fn ready_kumo_leaves_toward_the_dock_fades_when_reduced_and_waits_out_a_hidden_window() {
    use std::time::SystemTime;

    use nsh_core::desktop::{WindowPlacement, WindowState};
    use nsh_core::element::Environment;
    use nsh_core::platform::{Idiom, Os};
    use nsh_core::time::Clock;

    const REST: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    let size = Size::new(Points(160.0), Points(64.0));
    let shown = WindowState::new(
        nsh_core::Bounds::new(nsh_core::Point::default(), size),
        WindowPlacement::default(),
    );
    let mut hidden = shown;
    hidden.visible = false;
    for (toward, reduce_motion, window, gone) in [
        ([0, -1], false, shown, [0.0, -28.0, 0.6, 0.0]),
        ([1, 1], false, shown, [28.0, 28.0, 0.6, 0.0]),
        ([-1, 0], true, shown, [0.0, 0.0, 1.0, 0.0]),
        ([0, -1], false, hidden, REST),
    ] {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let mut core = Core::new(nsh_core::ApproxTextEngine, size);
        core.set_tokens(theme::tokens().expect("the product theme"));
        core.set_environment(Environment {
            window_state: Some(window),
            reduce_motion,
            os: Os::Windows,
            idiom: Idiom::Desktop,
            ..Environment::default()
        });
        let (leave, leaves) = async_channel::bounded(1);
        READY_LEAVES.set(Some(leaves));
        core.mount_root(&Root::new::<ReadyArt>(|| ()));
        let mut animator = Animator::default();
        welcome_commit(&mut core, &mut animator);
        // Past the 240 ms arrival, so only the leave can be moving.
        animator.tick(0.0);
        animator.tick(0.5);
        assert_eq!(
            ready_departure(&mut animator),
            REST,
            "at rest before Finish"
        );
        let resting = animator.animating();

        leave.try_send(toward).expect("room for the leave");
        core.run_component_tasks();
        welcome_commit(&mut core, &mut animator);
        animator.tick(1.0);
        if window == hidden {
            assert_eq!(
                animator.animating(),
                resting,
                "a hidden window starts nothing"
            );
        } else {
            animator.tick(1.06);
            let [across, down, scale, opacity] = ready_departure(&mut animator);
            if reduce_motion {
                assert_eq!([across, down, scale], [0.0, 0.0, 1.0]);
                assert!(
                    (opacity - 0.5).abs() < 1e-3,
                    "halfway through a linear fade"
                );
            } else {
                assert!(
                    scale > gone[2] && scale < 1.0 && opacity > 0.0 && opacity < 1.0,
                    "the leave takes its time: {scale} {opacity}"
                );
                assert_eq!(across.signum(), gone[0].signum());
                assert_eq!(down.signum(), gone[1].signum());
            }
        }
        animator.tick(1.25);
        assert_eq!(ready_departure(&mut animator), gone, "toward {toward:?}");
    }
}

struct Shower;

thread_local! {
    static SHOWER: RefCell<Option<(async_channel::Receiver<Screen>, Sender<NativeEvent>)>> = const { RefCell::new(None) };
}

impl Component for Shower {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (screens, natives) = SHOWER.take().expect("one root");
        let root = Owner::current();
        let settings = Settings::new(shortcut_section);
        let popout = popout::Popout::new(
            root,
            natives.clone(),
            surface_view::ViewState::new(),
            signal(Mood::Ready),
            settings,
            HeaderKumo {
                facts: computed(|| shell::Told::UNLINKED),
                spoken: kumochi_shell_core::voice::level::VoiceLevel::default(),
            },
            Rc::default(),
        );
        let show = app_shower(root, natives, settings, popout, || false);
        spawn(async move {
            while let Ok(screen) = screens.recv().await {
                show(screen);
            }
        });
        view()
    }
}

/// Windows can refuse the app window outright, or fail to make one it had accepted and say nothing.
/// Mutations: leave a window that never showed open until the next press, or don't report it, so the
/// next press opens nothing;
/// ask again under an id that was given up; give up one that did show.
#[test]
fn an_app_window_that_never_shows_is_given_up_and_the_next_press_opens_one() {
    use nsh_core::desktop::{DesktopCommand, WindowEvent};
    use nsh_core::time::Clock;
    use nsh_core::{Command, EventKind, EventPayload};

    let access = |declared| {
        Arc::new(Access {
            declared,
            granted: None,
        })
    };
    for refused in [true, false] {
        let clock = Clock::manual(std::time::SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let (ask, screens) = async_channel::unbounded();
        let (natives, reports) = async_channel::unbounded();
        SHOWER.replace(Some((screens, natives)));
        let mut core = Core::new(
            crate::platform::TextEngine::default(),
            Size::new(Points(440.0), Points(620.0)),
        );
        core.set_environment(nsh_core::element::Environment {
            os: nsh_core::platform::Os::Windows,
            ..Default::default()
        });
        core.set_tokens(theme::tokens().expect("the product theme"));
        core.set_access(access(if refused {
            Capabilities::default()
        } else {
            app_capabilities()
        }));
        core.mount_root(&Root::new::<Shower>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
        let press = |core: &mut Core<crate::platform::TextEngine>, window| {
            ask.try_send(Screen {
                page: Page::Welcome(Welcome::Greeting),
                window,
                ..Screen::default()
            })
            .expect("the root listens");
            core.run_component_tasks();
            core.commit()
                .into_iter()
                .flat_map(|batch| batch.items)
                .find_map(|item| match item {
                    MountItem::Command {
                        id,
                        command: Command::Desktop(command),
                    } if matches!(&*command, DesktopCommand::OpenWindow(open) if open.options.id == "welcome") => {
                        Some(id)
                    }
                    _ => None,
                })
        };
        let given_up = || {
            matches!(
                reports.try_recv(),
                Ok(NativeEvent::Erase(Press::Unshown { window: 1 }))
            )
        };

        let closes = |core: &mut Core<crate::platform::TextEngine>, window| {
            core.commit()
                .into_iter()
                .flat_map(|batch| batch.items)
                .any(|item| matches!(item, MountItem::Delete { id } if id == window))
        };

        let started = clock.now();
        let first = press(&mut core, 1);
        assert_eq!(first.is_none(), refused);
        if let Some(first) = first {
            let before = APP_SHOWN_BY.saturating_sub(Duration::from_millis(1));
            clock.advance_to(started + before);
            core.run_component_tasks();
            assert!(reports.is_empty(), "it has its five seconds");
            assert!(!closes(&mut core, first), "nor is it closed before");
            clock.advance_to(started + APP_SHOWN_BY);
            core.run_component_tasks();
            assert!(closes(&mut core, first), "closed at the limit");
        }
        assert!(given_up(), "refused: {refused}");
        core.set_access(access(app_capabilities()));
        assert_eq!(press(&mut core, 1), None, "given up for good");

        let window = press(&mut core, 2).expect("the next press opens one");
        let mut shown = WindowState::default();
        shown.visible = true;
        core.component_event(
            window,
            EventKind::Window,
            &EventPayload::Window(Box::new(WindowEvent::State(Box::new(shown)))),
        );
        clock.advance_to(clock.now() + APP_SHOWN_BY);
        core.run_component_tasks();
        assert!(reports.is_empty(), "a window that showed stays");
        assert!(!closes(&mut core, window), "and stays open");
    }
}
