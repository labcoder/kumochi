use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use nsh_core::access::Access;
use nsh_core::element::{
    Component, NoEvent, ParentElement, Root, Scope, image, video, view, web_view,
};
use nsh_core::{Core, MountItem, NativeProps, Points, Size, WebSource};

use super::*;

#[cfg(target_os = "macos")]
mod mac_switcher {
    use super::*;
    use crate::platform::TextEngine;
    use crate::platform::macos::POLICY_SETTER;
    use kumochi_shell_core::onboarding::Welcome;
    use kumochi_shell_core::presence::wanted::{Effect, Event, Surfaces, Tab};
    use kumochi_shell_core::voice::level::VoiceLevel;
    use nsh_core::desktop::{CloseReason, DesktopCommand, WindowEvent, WindowRequest, WindowState};
    use nsh_core::{Command, EventKind, EventPayload, NodeId};
    use nsh_platform_macos::objc2_app_kit::NSApplicationActivationPolicy as Policy;

    thread_local! {
        static POLICIES: RefCell<Vec<Policy>> = const { RefCell::new(Vec::new()) };
        static REFUSE: Cell<bool> = const { Cell::new(false) };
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
            let show = app_shower(root, natives, settings, Rc::clone(&popout));
            show(Screen {
                page: Page::Welcome(Welcome::Greeting),
                window: 1,
                ..Screen::default()
            });
            spawn(async move {
                while let Ok(event) = reports.recv().await {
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
            !REFUSE.replace(false)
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
            REFUSE.set(true);
            assert_eq!(applied(&mut core), [policy]);
            assert_eq!(applied(&mut core), [policy]);
            assert_eq!(applied(&mut core), Vec::<Policy>::new());
        }
        notify(&mut core, popout, shown);
        REFUSE.set(true);
        assert_eq!(applied(&mut core), [Policy::Regular]);
        notify(&mut core, popout, close);
        assert_eq!(applied(&mut core), [Policy::Accessory]);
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
                verified: true,
                busy: false,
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
        if let MountItem::InputValue { id, text, count } = item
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
            Rc::default(),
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
            let [Effect::Read(Grant::Keys, id)] = grants.refresh()[..] else {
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
                assert!(matches!(input, WelcomeInput::Grant(GrantPress::Check)));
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
            Rc::default(),
        )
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
            &crate::platform::grant_helper::attributes(),
            4
        ),
        Ok(()),
        "the helper beside System Settings has its own slot"
    );
    assert_eq!(
        access.check_window(WindowKind::Dialog, &quit_question::attributes(), 5),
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
