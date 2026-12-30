use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use async_channel::{Receiver, Sender};
use kumochi_protocol::message::{
    AccountOp, AccountView, ClaudeCodeView, ConnectionOp, ConnectionsView, ControlToBrain,
    ControlToShell, DockPosition, ErrorKey, GitHubLogin, GitHubOp, GitHubView, Incarnation,
    KeyStageId, KeyStagePlan, KeyView, RepoName, UserCode,
};
use kumochi_scene::text::Bounded;
use kumochi_shell_core::connections::{Connections, Surface};
use kumochi_shell_core::link::{LinkHandle, LinkState};
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::presence::navigation::{Navigation, Section};
use kumochi_shell_core::presence::wanted::Front;
use kumochi_shell_core::runs::{EraseStatus, Models, NotSent};
use nsh_core::clipboard::{ClipboardBackend, MemoryClipboard};
use nsh_core::element::{
    Component, Environment, IntoElement, NoEvent, ParentElement, Root, Scope, Styled, element_ref,
    px, signal, spawn, view,
};
use nsh_core::keymap::{KeyFocus, KeyMatch, Modifiers};
use nsh_core::platform::Os;
use nsh_core::time::{Clock, ClockGuard};
use nsh_core::{
    AccessibilityRole, Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
    Points, PressEvent, ROOT_ID, Size,
};

use super::super::tests::settings_at;
use super::{
    ActionKind, Host, Input, Instant, LinkEvent, Next, Owed, Projection, Session, Shell, Visit,
};
use crate::platform::app::app_capabilities;
use crate::platform::erase::{Page, Press};
use crate::platform::settings_view::{self, Settings};
use crate::platform::shell::{NativeEvent, TypingEvent};
use crate::platform::{TextEngine, clipboard, typing_view};

struct Fixture {
    shell: Shell,
    links: Receiver<LinkEvent>,
    now: Rc<Cell<Instant>>,
}

thread_local! {
    static FIXTURE: RefCell<Option<Fixture>> = const { RefCell::new(None) };
}

/// The activated typing panel the inputs come from, as the pump admits it.
const PANEL: Host = Host::Panel(1);

/// Connection 1 with its typing panel open and activated.
fn with_panel(now: Instant) -> (Shell, Receiver<ControlToBrain>) {
    let (mut shell, controls) = crate::platform::shell::capture_tests::connected(now);
    shell.native(NativeEvent::OpenTyping, now);
    for event in [TypingEvent::Shown(1), TypingEvent::Activated(1)] {
        shell.native(NativeEvent::Typing(event), now);
    }
    assert!(shell.panel().is_some_and(|panel| panel.activated));
    (shell, controls)
}

pub(crate) fn bound_key(
    owner: &Arc<()>,
) -> (
    super::KeyBinding,
    impl Fn(Input) -> Projection + use<>,
    Receiver<ControlToBrain>,
) {
    let now = Instant::now();
    let (mut shell, controls) = with_panel(now);
    let binding = bind_key(&mut shell, owner, now);
    let shell = RefCell::new(shell);
    let send = move |input| {
        let mut shell = shell.borrow_mut();
        let now = Instant::now();
        shell.connections_input(PANEL, input, now);
        shell.connections_settle(now);
        shell.connections.last.clone()
    };
    (binding, send, controls)
}

fn publish(shell: &mut Shell, settings: Settings, now: Instant) {
    shell.connections_settle(now);
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Next(Next::Connections(view)) => settings.connections.set(*view),
            Owed::Next(Next::CopyConnectionCode(code)) => clipboard::copy(code, settings),
            _ => {}
        }
    }
}

struct App;

impl Component for App {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let Fixture { shell, links, now } = FIXTURE.take().expect("one mounted fixture");
        let settings = Settings::new(crate::platform::shortcut_section);
        let shell = Rc::new(RefCell::new(shell));
        let feed = Rc::clone(&shell);
        let clock = Rc::clone(&now);
        let (timers, ticks) = async_channel::unbounded();
        clipboard::watch_expiry(settings, timers);
        let due = Rc::clone(&shell);
        let due_at = Rc::clone(&now);
        spawn(async move {
            while let Ok(event) = ticks.recv().await {
                let mut shell = due.borrow_mut();
                shell.native(event, due_at.get());
                publish(&mut shell, settings, due_at.get());
            }
        });
        spawn(async move {
            while let Ok(event) = links.recv().await {
                let mut shell = feed.borrow_mut();
                shell.apply(event);
                publish(&mut shell, settings, clock.get());
            }
        });
        let section = signal(Section::Appearance);
        view()
            .size_full()
            .child(typing_view::header(
                signal(Navigation::default()),
                signal(true),
                std::array::from_fn(|_| element_ref()),
                || None,
                (move || settings.connections.with(|p| p.needs_you), || 0),
                |_, _| {},
                (
                    view(),
                    view(),
                    None,
                    view(),
                    typing_view::HeaderEnd::mounted(),
                ),
            ))
            .child(settings_view::content(
                settings,
                move || section.get(),
                signal(None),
                (px(160.0), settings_view::section_refs()),
                move |target| section.set(target),
                |_, _| {},
                |_, _| {},
                (
                    || true,
                    move |input| {
                        let mut shell = shell.borrow_mut();
                        shell.native(NativeEvent::Connections(PANEL, input), now.get());
                        publish(&mut shell, settings, now.get());
                    },
                ),
            ))
    }
}

struct Mounted {
    core: Core<TextEngine>,
    clock: Clock,
    _time: ClockGuard,
    links: Sender<LinkEvent>,
    controls: Receiver<ControlToBrain>,
    clipboard: Arc<MemoryClipboard>,
    now: Rc<Cell<Instant>>,
}

impl Mounted {
    fn new() -> (Self, Vec<MountItem>) {
        let start = Instant::now();
        let (shell, controls) = with_panel(start);
        let (links, events) = async_channel::unbounded();
        let now = Rc::new(Cell::new(start));
        FIXTURE.replace(Some(Fixture {
            shell,
            links: events,
            now: Rc::clone(&now),
        }));
        let clipboard = Arc::new(MemoryClipboard::new(Some("keep this".into())));
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let time = clock.enter();
        let mut core = Core::new(
            TextEngine::default(),
            Size::new(Points(640.0), Points(700.0)),
        );
        core.set_environment(Environment {
            os: Os::Windows,
            ..Environment::default()
        });
        core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
        core.set_access(Arc::new(nsh_core::access::Access {
            declared: app_capabilities(),
            granted: None,
        }));
        core.set_clipboard(Some(Arc::<MemoryClipboard>::clone(&clipboard)));
        core.mount_root(&Root::new::<App>(|| ()));
        let mut mounted = Self {
            core,
            clock,
            _time: time,
            links,
            controls,
            clipboard,
            now,
        };
        let first = mounted.flush();
        (mounted, first)
    }

    fn flush(&mut self) -> Vec<MountItem> {
        self.core.run_component_tasks();
        self.core.commit().map_or_default(|batch| batch.items)
    }

    fn event(&mut self, event: LinkEvent) -> Vec<MountItem> {
        self.links.try_send(event).expect("fixture link");
        self.flush()
    }

    fn press(&mut self, node: NodeId) -> Vec<MountItem> {
        assert!(
            self.core.component_event(
                node,
                EventKind::Press,
                &EventPayload::Press(PressEvent::default()),
            ),
            "the mounted control must handle its Press event"
        );
        self.flush()
    }
}

fn named(items: &[MountItem], role: AccessibilityRole, name: &str) -> NodeId {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.role == role
                    && props.accessibility.label.as_deref() == Some(name) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {role:?} {name}"))
}

fn words(items: &[MountItem]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|item| match item {
            MountItem::Text { text, .. } => Some(text.text.as_str()),
            _ => None,
        })
        .collect()
}

fn github(view: GitHubView) -> LinkEvent {
    LinkEvent::GitHub {
        generation: 1,
        view,
        received_at: Instant::now(),
    }
}

fn listed() -> LinkEvent {
    github(GitHubView::Connected {
        login: GitHubLogin::new("example").expect("fixture login"),
        repos: Bounded::new(vec![
            RepoName::new("example/repository").expect("fixture repository"),
        ])
        .expect("one repository fits"),
        truncated: false,
        default: None,
    })
}

#[test]
fn connections_mount_lists_on_entry_and_settings_marks_failure() {
    let (mut app, first) = Mounted::new();
    let tab = named(&first, AccessibilityRole::Tab, "Settings");
    let section = named(&first, AccessibilityRole::Tab, "Connections");
    let empty = app.press(section);
    let text = words(&empty);
    assert_eq!(
        text.iter().filter(|&&word| word == "Not connected").count(),
        3
    );
    assert!(text.contains(
        &"Kumochi checks the key with Anthropic before saving it and each time Kumochi starts."
    ));
    assert!(text.contains(&"Submit"));
    assert!(!text.contains(&"Paste"));
    for row in [
        "ChatGPT plan",
        "Via Claude Code",
        "Anthropic API key",
        "GitHub",
    ] {
        assert!(text.contains(&row), "missing {row}");
    }
    app.press(named(&first, AccessibilityRole::Tab, "Appearance"));
    app.event(github(GitHubView::ConnectedUnlisted {
        login: GitHubLogin::new("example").expect("fixture login"),
        listing: false,
    }));
    assert!(
        app.controls.is_empty(),
        "Appearance never lists repositories"
    );
    let checking = app.press(section);
    assert_eq!(
        app.controls.try_recv(),
        Ok(ControlToBrain::GitHub(GitHubOp::ListReposIfUnlisted))
    );
    assert!(app.controls.is_empty(), "one list on entry");
    assert!(words(&checking).contains(&"Refreshing repositories…"));
    let connected = app.event(listed());
    assert!(words(&connected).contains(&"Connected"));
    assert!(words(&connected).contains(&"Default repository"));
    assert!(words(&connected).contains(&"Choose a repository"));
    app.press(named(
        &connected,
        AccessibilityRole::Button,
        "GitHub, Refresh",
    ));
    assert_eq!(
        app.controls.try_recv(),
        Ok(ControlToBrain::GitHub(GitHubOp::RefreshRepos))
    );
    let failed = app.event(LinkEvent::GitHubError {
        generation: 1,
        error: ErrorKey::RequestRefused.into(),
    });
    assert!(
        words(&failed)
            .contains(&"GitHub refused that operation. Check the connection and try again.")
    );
    assert_eq!(
        failed
            .iter()
            .filter(|item| matches!(item, MountItem::Frame { frame, .. }
                if frame.size == Size::new(Points(6.0), Points(6.0))))
            .count(),
        1,
        "the attention dot is drawn"
    );
    assert!(failed.iter().any(|item| matches!(
        item, MountItem::AccessibilityLabel { id, label }
        if *id == tab && label.as_deref() == Some("Settings, a connection needs you")
    )));
    let cleared = app.press(named(&failed, AccessibilityRole::Button, "GitHub, Refresh"));
    assert_eq!(
        app.controls.try_recv(),
        Ok(ControlToBrain::GitHub(GitHubOp::RefreshRepos))
    );
    assert!(cleared.iter().any(|item| matches!(
        item, MountItem::AccessibilityLabel { id, label }
        if *id == tab && label.as_deref() == Some("Settings")
    )));
}

/// Only a Settings host shows the GitHub row, so only it starts an automatic listing:
/// in either snapshot order, Welcome alone, and after the last Settings host leaves.
#[test]
fn connections_list_github_only_from_a_settings_host() {
    let now = Instant::now();
    let unlisted = || {
        github(GitHubView::ConnectedUnlisted {
            login: GitHubLogin::new("example").expect("fixture login"),
            listing: false,
        })
    };
    let lists = |controls: &Receiver<ControlToBrain>| {
        sent(controls)
            .into_iter()
            .filter(|message| {
                matches!(
                    message,
                    ControlToBrain::GitHub(GitHubOp::ListReposIfUnlisted)
                )
            })
            .count()
    };

    for (snapshot_first, welcome_first) in
        [(true, true), (true, false), (false, true), (false, false)]
    {
        let (mut shell, controls) = with_panel(now);
        shell.show(Page::Welcome(Welcome::Connect));
        let welcome = Host::Welcome(shell.window);
        if snapshot_first {
            shell.apply(unlisted());
        }
        if welcome_first {
            shell.connections_input(welcome, Input::Enter(Visit::default()), now);
            if snapshot_first {
                assert_eq!(lists(&controls), 0, "Welcome starts no listing");
            }
        }
        shell.connections_input(PANEL, Input::Enter(Visit::default()), now);
        if !welcome_first {
            shell.connections_input(welcome, Input::Enter(Visit::default()), now);
        }
        if !snapshot_first {
            shell.apply(unlisted());
        }
        assert_eq!(
            lists(&controls),
            1,
            "one eligible Settings visit lists once, snapshot first: {snapshot_first}, \
             welcome first: {welcome_first}"
        );
    }

    let (mut shell, controls) = with_panel(now);
    shell.show(Page::Welcome(Welcome::Connect));
    shell.connections_input(
        Host::Welcome(shell.window),
        Input::Enter(Visit::default()),
        now,
    );
    shell.apply(unlisted());
    assert_eq!(lists(&controls), 0, "Welcome shows no GitHub row");

    let (mut shell, controls) = with_panel(now);
    shell.show(Page::Welcome(Welcome::Connect));
    let panel = Visit::default();
    shell.connections_input(PANEL, Input::Enter(panel.clone()), now);
    shell.connections_input(
        Host::Welcome(shell.window),
        Input::Enter(Visit::default()),
        now,
    );
    shell.connections_input(PANEL, Input::Leave(panel), now);
    shell.apply(unlisted());
    assert_eq!(
        lists(&controls),
        0,
        "the last Settings host takes the unsent intent with it"
    );

    // Retiring the Settings host, rather than leaving it, ends the intent too.
    let (mut shell, controls) = with_panel(now);
    shell.show(Page::Welcome(Welcome::Connect));
    shell.connections_input(PANEL, Input::Enter(Visit::default()), now);
    shell.connections_input(
        Host::Welcome(shell.window),
        Input::Enter(Visit::default()),
        now,
    );
    for event in [
        TypingEvent::Deactivated(1, Front::Other),
        TypingEvent::Hidden(1),
    ] {
        shell.native(NativeEvent::Typing(event), now);
    }
    shell.connections_settle(now);
    shell.apply(unlisted());
    assert_eq!(lists(&controls), 0, "a retired Settings host takes it too");
}

const EXPIRED: &str = "This code is no longer available. Cancel and connect again for a new code.";

#[test]
fn a_github_code_brings_its_copy_and_verification_controls_into_view_without_focusing() {
    for (height, scale) in [(600.0, 1.0), (600.0, 2.25), (480.0, 2.25)] {
        let (mut app, mut items) = Mounted::new();
        let window = Size::new(px(640.0), px(height));
        app.core.set_viewport(window);
        app.core.set_font_scale(scale);
        app.core.set_environment(Environment {
            os: Os::Windows,
            window,
            font_scale: scale,
            ..Environment::default()
        });
        items.extend(app.flush());
        let tab = named(&items, AccessibilityRole::Tab, "Connections");
        items.extend(app.press(tab));
        items.extend(app.event(LinkEvent::Account {
            generation: 1,
            view: AccountView::SignedOut {
                revocation_unconfirmed: false,
            },
        }));
        items.extend(app.event(LinkEvent::Connections {
            generation: 1,
            view: ConnectionsView {
                anthropic: KeyView::Missing,
                anthropic_revision: Some(1),
                claude_code: ClaudeCodeView::NotFound,
            },
        }));
        let code = "ABCD-1234";
        let shown = app.event(github(GitHubView::AwaitingUser {
            user_code: UserCode::new(code).expect("fixture device code"),
            expires_in_s: 60,
        }));
        let copy = named(&shown, AccessibilityRole::Button, "GitHub, Copy code");
        let verify = named(
            &shown,
            AccessibilityRole::Button,
            "Open GitHub verification",
        );
        let code = shown
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == code => Some(*id),
                _ => None,
            })
            .expect("the device code");
        assert!(
            !shown.iter().any(|item| matches!(
                item,
                MountItem::Command {
                    command: Command::Focus,
                    ..
                }
            )),
            "the code must not take the focus at {scale}×"
        );
        let frame = |core: &Core<TextEngine>, id| {
            let measured = core.measure(id).expect("mounted control");
            nsh_core::Bounds::new(measured.page, measured.frame.size)
        };
        let scroll = items
            .iter()
            .chain(&shown)
            .rev()
            .find_map(|item| match item {
                MountItem::ScrollContent { id, .. }
                    if frame(&app.core, *id).left() <= frame(&app.core, copy).left()
                        && frame(&app.core, *id).right() >= frame(&app.core, copy).right() =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .expect("the Settings page's scroll view");
        for item in &shown {
            if let MountItem::Command {
                id,
                command: Command::ScrollTo { x, y, .. },
            } = item
                && *id == scroll
            {
                app.core
                    .set_scroll_offset(scroll, nsh_core::element::point(*x, *y), u32::MAX);
            }
        }
        let clip = frame(&app.core, scroll);
        assert!(
            clip.bottom() <= window.height,
            "the Settings page fits its window"
        );
        for control in [code, copy, verify] {
            let shown = frame(&app.core, control);
            assert!(
                shown.top() >= clip.top() && shown.bottom() <= clip.bottom(),
                "{control} at {scale}× and {height}pt: {shown:?} is not inside {clip:?}"
            );
        }
    }
}

#[test]
fn connections_mount_copies_a_live_code_but_refuses_the_same_button_at_expiry() {
    let (mut app, first) = Mounted::new();
    app.press(named(&first, AccessibilityRole::Tab, "Connections"));
    let code = "ABCD-1234";
    let shown = app.event(github(GitHubView::AwaitingUser {
        user_code: UserCode::new(code).expect("fixture device code"),
        expires_in_s: 60,
    }));
    assert!(words(&shown).contains(&code));
    let verify = named(
        &shown,
        AccessibilityRole::Button,
        "Open GitHub verification",
    );
    let copy = named(&shown, AccessibilityRole::Button, "GitHub, Copy code");
    assert_eq!(
        app.clipboard.text().as_deref(),
        Some("keep this"),
        "no automatic write"
    );
    app.press(copy);
    assert_eq!(app.clipboard.text().as_deref(), Some(code));

    app.clipboard.set_text(Some("clipboard after copy".into()));
    app.now.set(app.now.get() + Duration::from_secs(61));
    let expired = app.press(copy);
    assert_eq!(
        app.clipboard.text().as_deref(),
        Some("clipboard after copy")
    );
    assert!(!app.core.listens(copy, EventKind::Press));
    assert!(!app.core.listens(verify, EventKind::Press));
    assert!(words(&expired).contains(&EXPIRED));
    assert!(app.controls.is_empty(), "Copy sends no IPC");
}

#[test]
fn connections_mount_reports_denied_copy_and_hides_an_expired_code_while_idle() {
    let (mut app, first) = Mounted::new();
    app.press(named(&first, AccessibilityRole::Tab, "Connections"));
    let shown = app.event(github(GitHubView::AwaitingUser {
        user_code: UserCode::new("ABCD-1234").expect("fixture device code"),
        expires_in_s: 60,
    }));
    let copy = named(&shown, AccessibilityRole::Button, "GitHub, Copy code");
    let mut declared = app_capabilities();
    declared.clipboard = false;
    app.core.set_access(Arc::new(nsh_core::access::Access {
        declared,
        granted: None,
    }));
    let mut refused = app.press(copy);
    refused.extend(app.flush());
    assert!(words(&refused).contains(&"Couldn't copy the code. Try again."));
    assert_eq!(app.clipboard.text().as_deref(), Some("keep this"));

    let expired = app.now.get() + Duration::from_secs(61);
    app.now.set(expired);
    app.clock.advance_to(expired);
    let mut removed = app.flush();
    removed.extend(app.flush());
    assert!(
        !app.core.listens(copy, EventKind::Press),
        "timer retires Copy"
    );
    assert!(words(&removed).contains(&EXPIRED));
}

#[test]
fn connections_mount_disconnect_requires_its_own_cancel_first_consent() {
    let (mut app, first) = Mounted::new();
    app.press(named(&first, AccessibilityRole::Tab, "Connections"));
    let rows = app.event(listed());
    let opener = named(&rows, AccessibilityRole::Button, "GitHub, Disconnect");
    let confirmation = app.press(opener);
    assert!(app.controls.is_empty(), "the opener is not consent");
    let cancel = named(&confirmation, AccessibilityRole::Button, "Cancel");
    assert!(confirmation.iter().any(|item| matches!(
        item, MountItem::Command { id, command: Command::Focus } if *id == cancel
    )));
    assert!(app.controls.is_empty());
    app.press(cancel);
    assert!(app.controls.is_empty());

    let confirmation = app.press(opener);
    let stale = named(&confirmation, AccessibilityRole::Button, "Disconnect");
    app.event(listed());
    assert!(
        !app.core.listens(stale, EventKind::Press),
        "new row retires consent"
    );
    assert!(app.controls.is_empty());
    let confirmation = app.press(opener);
    app.press(named(
        &confirmation,
        AccessibilityRole::Button,
        "Disconnect",
    ));
    assert_eq!(
        app.controls.try_recv(),
        Ok(ControlToBrain::GitHub(GitHubOp::SignOut))
    );
    assert!(app.controls.is_empty());
}

/// An open Disconnect question closes, sending nothing, once its connection drops or a new one takes
/// over. Mutation: keep it open once no row offers its action.
#[test]
fn a_lost_or_replaced_connection_closes_the_disconnect_question() {
    for change in [
        LinkEvent::State(LinkState::Reconnecting),
        LinkEvent::Connected(Session::detached(2, Incarnation(2))),
    ] {
        let (mut app, first) = Mounted::new();
        app.press(named(&first, AccessibilityRole::Tab, "Connections"));
        let rows = app.event(listed());
        let question = app.press(named(
            &rows,
            AccessibilityRole::Button,
            "GitHub, Disconnect",
        ));
        let consent = named(&question, AccessibilityRole::Button, "Disconnect");
        assert!(app.core.listens(consent, EventKind::Press), "it is open");
        app.event(change);
        assert!(
            !app.core.listens(consent, EventKind::Press),
            "the question closed"
        );
        assert!(
            !std::iter::from_fn(|| app.controls.try_recv().ok())
                .any(|told| told == ControlToBrain::GitHub(GitHubOp::SignOut)),
            "nothing was disconnected"
        );
    }
}

#[test]
fn verified_entry_projects_the_authoritative_key_and_blocks_actions_while_saving() {
    use kumochi_protocol::message::KeyCheckOutcome;
    use kumochi_shell_core::connections::Taken;

    let now = Instant::now();
    let (mut shell, controls) = with_panel(now);
    shell.connections_input(PANEL, Input::Enter(Visit::default()), now);
    shell.apply(LinkEvent::Connections {
        generation: 1,
        view: ConnectionsView {
            anthropic: KeyView::Ready,
            anthropic_revision: Some(1),
            claude_code: ClaudeCodeView::NotFound,
        },
    });
    shell.connections_settle(now);
    let saved = shell.connections.last.inline.expect("inline entry");
    assert_eq!(saved.view, KeyView::Ready);
    assert_eq!(saved.revision, Some(1));
    assert!(shell.connections.last.admission.is_some());
    let host = Arc::new(());
    let (ticket, mut frame) = shell
        .connections
        .model
        .lend_key(
            &shell.link,
            shell.session.as_ref().unwrap(),
            Arc::downgrade(&host),
            now,
        )
        .unwrap();
    frame.as_mut()[..MARKER.len()].copy_from_slice(MARKER.as_bytes());
    shell
        .connections
        .model
        .key_returned(&ticket, Taken::Draft(frame, MARKER.len()), now);
    for outcome in [KeyCheckOutcome::ReadyToSubmit, KeyCheckOutcome::Checked] {
        shell.apply(LinkEvent::KeyStage {
            generation: 1,
            reply: ControlToShell::AnthropicKeyCheck {
                request: 1,
                outcome,
            },
        });
    }
    shell.connections_settle(now);
    assert_eq!(
        shell.connections.last.inline.unwrap().attempt,
        Some((1, KeyCheckOutcome::Checked))
    );
    assert_eq!(shell.connections.last.rows[2].actions, []);
    assert!(
        !shell
            .accounts()
            .settled(kumochi_protocol::message::ConnectionKind::AnthropicKey)
    );
    assert!(matches!(
        sent(&controls).last(),
        Some(ControlToBrain::Connection(
            ConnectionOp::CommitAnthropicKey { request: 1 }
        ))
    ));
}

fn bind_key(shell: &mut Shell, owner: &Arc<()>, now: Instant) -> super::KeyBinding {
    let visit = Visit::default();
    shell.connections_input(PANEL, Input::Enter(visit.clone()), now);
    shell.apply(key_row(KeyView::Missing));
    shell.connections_settle(now);
    let (tx, rx) = async_channel::bounded(1);
    shell.connections_input(
        PANEL,
        Input::BindKey(
            visit,
            shell.connections.last.admission.clone().unwrap(),
            Arc::downgrade(owner),
            tx,
        ),
        now,
    );
    let (_, binding) = rx.try_recv().unwrap();
    binding
}

fn lend(shell: &mut Shell, owner: &Arc<()>, now: Instant) -> super::Loan {
    let binding = bind_key(shell, owner, now);
    shell.owed.clear();
    let (tx, rx) = async_channel::bounded(1);
    shell.connections_input(PANEL, Input::LendKey(binding, tx), now);
    shell.connections_settle(now);
    rx.try_recv().unwrap()
}

#[test]
fn inline_binding_requires_a_current_visit_and_ends_at_coverage() {
    use std::sync::Arc;

    let now = Instant::now();
    let (mut shell, _controls) = with_panel(now);
    let visit = Visit::default();
    shell.connections_input(PANEL, Input::Enter(visit.clone()), now);
    let mount = Arc::new(());
    let ask = |shell: &mut Shell, visit: Visit| {
        let (tx, rx) = async_channel::bounded(1);
        shell.connections_input(
            PANEL,
            Input::BindKey(
                visit,
                shell.connections.admission().unwrap(),
                Arc::downgrade(&mount),
                tx,
            ),
            now,
        );
        rx.try_recv().ok()
    };
    shell.connections.set_session(None);
    shell.connections.set_session(Some(1));
    shell.connections_settle(now);
    assert!(ask(&mut shell, visit.clone()).is_none());
    shell.connections.model.admit_key_entry_for_test();
    shell.apply(key_row(KeyView::Missing));
    shell.connections_settle(now);
    assert!(ask(&mut shell, Visit::default()).is_none());
    let (host, binding) = ask(&mut shell, visit.clone()).expect("current host");
    assert_eq!(host, PANEL);
    assert!(binding.live());
    let original = shell.connections.admission().unwrap();
    shell.connections.set_session(None);
    assert!(!binding.live());
    shell.connections.set_session(Some(1));
    shell.connections.model.admit_key_entry_for_test();
    shell.connections_settle(now);
    let (tx, rx) = async_channel::bounded(1);
    shell.connections_input(
        PANEL,
        Input::BindKey(visit.clone(), original, Arc::downgrade(&mount), tx),
        now,
    );
    assert!(rx.is_closed());
    let (_, fresh) = ask(&mut shell, visit.clone()).expect("fresh grant");
    assert!(!binding.live());
    assert!(fresh.live());
    drop(mount);
    assert!(!fresh.live());
    assert!(visit.live());
}

#[test]
fn replacing_and_leaving_a_visit_revoke_only_its_native_authority() {
    let now = Instant::now();
    let (mut shell, _) = with_panel(now);
    let old = Visit::default();
    let new = Visit::default();
    shell.connections_input(PANEL, Input::Enter(old.clone()), now);
    shell.connections_input(PANEL, Input::Enter(new.clone()), now);
    assert!(!old.live());
    shell.connections_input(PANEL, Input::Leave(old), now);
    assert!(new.live());
    shell.connections_input(PANEL, Input::Leave(new.clone()), now);
    assert!(!new.live());
}

#[test]
fn connections_mount_rejects_a_press_from_a_replaced_visit_even_if_the_row_is_current() {
    let now = Instant::now();
    let (mut shell, controls) = with_panel(now);
    shell.apply(listed());
    let host = PANEL;
    let retired = Visit::default();
    shell.connections_input(host, Input::Enter(retired.clone()), now);
    let action = shell.connections.model.rows(now)[3]
        .actions
        .iter()
        .find(|action| action.kind() == ActionKind::Disconnect)
        .expect("GitHub disconnect")
        .clone();
    let current = Visit::default();
    shell.connections_input(host, Input::Enter(current.clone()), now);
    shell.connections_input(host, Input::ConfirmDisconnect(retired, action.clone()), now);
    assert!(controls.is_empty());
    shell.connections_input(host, Input::ConfirmDisconnect(current, action), now);
    assert_eq!(
        controls.try_recv(),
        Ok(ControlToBrain::GitHub(GitHubOp::SignOut))
    );
}

#[test]
fn welcome_connections_cannot_confirm_disconnect_even_with_a_current_action() {
    let mut link = LinkHandle::detached();
    let controls = link.record_controls();
    let mut shell = Shell::new(link);
    shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    shell.show(Page::Welcome(
        kumochi_shell_core::onboarding::Welcome::Connect,
    ));
    shell.apply(listed());
    let now = Instant::now();
    let host = Host::Welcome(shell.window);
    let visit = Visit::default();
    shell.connections_input(host, Input::Enter(visit.clone()), now);
    let row = &shell.connections.model.rows(now)[3];
    let action = |kind| {
        row.actions
            .iter()
            .find(|action| action.kind() == kind)
            .expect("fixture action")
            .clone()
    };
    shell.connections_input(
        host,
        Input::ConfirmDisconnect(visit.clone(), action(ActionKind::Disconnect)),
        now,
    );
    assert!(controls.is_empty(), "Welcome cannot disconnect");
    shell.connections_input(host, Input::Press(visit, action(ActionKind::Check)), now);
    assert_eq!(
        controls.try_recv(),
        Ok(ControlToBrain::GitHub(GitHubOp::RefreshRepos))
    );
}

const PLAN: KeyStageId = KeyStageId([17; 16]);
const MARKER: &str = "sk-ant-api-SENTINEL";

fn key_row(view: KeyView) -> LinkEvent {
    LinkEvent::Connections {
        generation: 1,
        view: ConnectionsView {
            anthropic: view,
            anthropic_revision: None,
            claude_code: ClaudeCodeView::NotFound,
        },
    }
}

fn paste_kinds(model: &Connections, now: Instant) -> Vec<ActionKind> {
    model.rows(now)[2]
        .actions
        .iter()
        .map(kumochi_shell_core::connections::Action::kind)
        .collect()
}

/// The marker key, as the pasteboard would give it: 100 bytes.
fn marked() -> String {
    format!("{MARKER}{}", "x".repeat(100 - MARKER.len()))
}

fn assert_unmarked(debug: &str) {
    assert!(!debug.contains(MARKER), "{debug}");
    assert!(
        !debug.contains(&format!("{:?}", MARKER.as_bytes())),
        "{debug}"
    );
    assert!(
        !debug.contains(&format!("{:?}", marked().as_bytes())),
        "{debug}"
    );
}

#[test]
fn only_windows_and_the_mac_acceptance_build_offer_paste_by_default() {
    let now = Instant::now();
    let mut model = Connections::default();
    model.set_session(Some(1));
    model.open(Surface::Settings, |_| false);
    model.receive(&key_row(KeyView::Missing), now, |_| false);
    let admitted = cfg!(any(
        windows,
        all(
            target_os = "macos",
            feature = "first-light",
            feature = "key-paste-acceptance"
        )
    ));
    assert_eq!(
        paste_kinds(&model, now),
        if admitted {
            vec![ActionKind::PasteKey]
        } else {
            vec![]
        }
    );
}

#[test]
fn the_chat_asks_for_a_model_only_once_every_engine_reads_not_set_up() {
    use kumochi_protocol::message::AccountView;
    use kumochi_shell_core::threads::chat::Card;

    let (mut shell, _controls) = with_panel(Instant::now());
    shell.apply(LinkEvent::Account {
        generation: 1,
        view: AccountView::SignedOut {
            revocation_unconfirmed: false,
        },
    });
    assert_eq!(
        shell.chat.card(),
        None,
        "Claude Code and the key not heard yet"
    );
    shell.apply(key_row(KeyView::Missing));
    assert_eq!(shell.chat.card(), Some(Card::NoModel));
    shell.apply(key_row(KeyView::Ready));
    assert_eq!(shell.chat.card(), None, "a key that works can answer");
}

/// A saved local model is all someone needs: once its list arrives nothing asks for a model, and the
/// chip has its name, whether or not its server has answered.
#[test]
fn a_listed_local_model_is_a_model_to_think_with_and_names_the_chip() {
    use kumochi_protocol::message::{
        ConnectionKind, DataToShell, Effort, ModelChoice, ModelInfo, ModelName, ModelSlug,
    };
    use kumochi_shell_core::picker::{Chip, chip};
    use kumochi_shell_core::threads::chat::Card;

    let (mut shell, _controls) = with_panel(Instant::now());
    let choice = ModelChoice {
        model: ModelSlug::new("local-0000000000000007").expect("slug"),
        effort: Effort::Low,
        connection: ConnectionKind::LocalChat,
    };
    let list = |models| LinkEvent::Data {
        generation: 1,
        message: DataToShell::Models {
            connection: ConnectionKind::LocalChat,
            models,
            images: None,
        },
        bytes: 20,
    };
    shell.apply(LinkEvent::Account {
        generation: 1,
        view: AccountView::SignedOut {
            revocation_unconfirmed: false,
        },
    });
    shell.apply(key_row(KeyView::Missing));
    assert_eq!(shell.chat.card(), Some(Card::NoModel));

    let name = ModelName::new("qwen3:4b").expect("name");
    shell.apply(list(vec![ModelInfo {
        slug: choice.model.clone(),
        display_name: name.clone(),
        supported_efforts: None,
    }]));
    assert_eq!(shell.chat.card(), None);
    let named = Chip::Model {
        name: &name,
        effort: None,
    };
    assert_eq!(chip(&shell.prefs, Some(&choice)), named);

    shell.apply(list(Vec::new()));
    assert_eq!(shell.chat.card(), Some(Card::NoModel), "it was removed");
}

#[test]
fn a_paste_press_owes_a_read_and_wake_then_each_reply_sends_its_op() {
    use kumochi_protocol::message::KeyCheckOutcome;
    use kumochi_shell_core::connections::Taken;

    let now = Instant::now();
    let (mut shell, controls) = with_panel(now);
    let owner = Arc::new(());
    let mut loan = lend(&mut shell, &owner, now);
    assert!(shell.owed.iter().any(
        |owed| matches!(owed, Owed::Next(Next::Wake(by)) if *by == now + Duration::from_secs(30))
    ));
    assert_eq!(
        shell.connections.last.inline.unwrap().access,
        super::KeyAccess::Checking
    );
    loan.frame.as_mut()[..100].copy_from_slice(marked().as_bytes());
    let taken = Taken::Draft(loan.frame, 100);
    assert_unmarked(&format!("{taken:?}"));
    loan.answer.try_send(Some(taken)).unwrap();
    let submit = now + Duration::from_millis(5);
    shell.connections_input(PANEL, Input::KeyReturned, submit);
    shell.connections_settle(submit);
    assert!(shell.owed.iter().any(
        |owed| matches!(owed, Owed::Next(Next::Wake(by)) if *by == submit + Duration::from_secs(30))
    ));
    assert!(matches!(
        sent(&controls).as_slice(),
        [ControlToBrain::Connection(
            ConnectionOp::BeginAnthropicKeyCheck { request: 1, .. }
        )]
    ));
    let reply = |outcome| LinkEvent::KeyStage {
        generation: 1,
        reply: ControlToShell::AnthropicKeyCheck {
            request: 1,
            outcome,
        },
    };
    shell.apply(reply(KeyCheckOutcome::ReadyToSubmit));
    assert_eq!(
        sent(&controls),
        [ControlToBrain::Connection(
            ConnectionOp::SubmitAnthropicKey { request: 1 }
        )]
    );
    shell.apply(reply(KeyCheckOutcome::Checked));
    shell.apply(reply(KeyCheckOutcome::Checked));
    assert_eq!(
        sent(&controls),
        [ControlToBrain::Connection(
            ConnectionOp::CommitAnthropicKey { request: 1 }
        )]
    );
    shell.apply(reply(KeyCheckOutcome::Committed(1)));
    shell.connections_settle(submit);
    assert_eq!(shell.connections.last.inline.unwrap().revision, None);
    shell.apply(LinkEvent::Connections {
        generation: 1,
        view: ConnectionsView {
            anthropic: KeyView::Ready,
            anthropic_revision: Some(1),
            claude_code: ClaudeCodeView::NotFound,
        },
    });
    shell.connections_settle(submit);
    let key = shell.connections.last.inline.unwrap();
    assert_eq!((key.revision, key.attempt), (Some(1), None));
    assert_unmarked(&format!("{:?}", shell.owed));
    assert!(controls.is_empty());
}

#[test]
fn a_lost_or_stale_loan_cannot_supply_the_next_draft() {
    use kumochi_protocol::message::KeyCheckOutcome;
    let now = Instant::now();
    let (mut shell, controls) = with_panel(now);
    let owner = Arc::new(());
    let binding = bind_key(&mut shell, &owner, now);
    let ask = |shell: &mut Shell| {
        let (tx, rx) = async_channel::bounded(1);
        shell.connections_input(PANEL, Input::LendKey(binding.clone(), tx), now);
        shell.connections_settle(now);
        rx.try_recv().ok()
    };
    let first = ask(&mut shell).unwrap();
    assert!(ask(&mut shell).is_none());
    drop(first);
    shell.connections_settle(now);
    assert_eq!(
        shell.connections.last.inline.unwrap().attempt,
        Some((1, KeyCheckOutcome::Unverified))
    );
    let next = ask(&mut shell).unwrap();
    shell.connections_input(PANEL, Input::Enter(Visit::default()), now);
    shell.connections_settle(now);
    assert!(!next.ticket.live());
    assert!(ask(&mut shell).is_none());
    assert!(controls.is_empty());
}

#[test]
fn only_the_submitting_host_can_cancel_and_quit_retires_before_a_late_check() {
    use kumochi_protocol::message::KeyCheckOutcome;
    use kumochi_shell_core::connections::Taken;
    use kumochi_shell_core::escape::Panel;
    let now = Instant::now();
    for end in ["escape", "field", "visit", "quit", "unmount"] {
        let (mut shell, controls) = with_panel(now);
        let owner = Arc::new(());
        let mut loan = lend(&mut shell, &owner, now);
        loan.frame.as_mut()[..MARKER.len()].copy_from_slice(MARKER.as_bytes());
        loan.answer
            .try_send(Some(Taken::Draft(loan.frame, MARKER.len())))
            .unwrap();
        shell.connections_settle(now);
        let reply = |outcome| LinkEvent::KeyStage {
            generation: 1,
            reply: ControlToShell::AnthropicKeyCheck {
                request: 1,
                outcome,
            },
        };
        shell.apply(reply(KeyCheckOutcome::ReadyToSubmit));
        assert_eq!(sent(&controls).len(), 2);
        shell.escape(Panel::Closed, now);
        assert!(loan.ticket.live());
        match end {
            "escape" => assert!(!shell.escape(Panel::Open, now)),
            "field" => shell.connections_input(PANEL, Input::CancelKey(loan.ticket.clone()), now),
            "visit" => shell.connections_input(PANEL, Input::Enter(Visit::default()), now),
            "quit" => {
                shell.ask_quit();
            }
            _ => drop(owner),
        }
        shell.apply(reply(KeyCheckOutcome::Checked));
        assert!(!loan.ticket.live(), "{end}");
        assert_eq!(
            sent(&controls),
            [ControlToBrain::Connection(
                ConnectionOp::CancelAnthropicKeyCheck { request: 1 }
            )],
            "{end}"
        );
    }
}

#[test]
fn only_a_check_cancelled_by_another_app_is_reported_when_the_panel_reopens() {
    use kumochi_protocol::message::KeyCheckOutcome;
    use kumochi_shell_core::connections::Taken;
    let now = Instant::now();
    for end in ["blur", "escape", "close", "committed"] {
        let (mut shell, controls) = with_panel(now);
        let owner = Arc::new(());
        let mut loan = lend(&mut shell, &owner, now);
        loan.frame.as_mut()[..MARKER.len()].copy_from_slice(MARKER.as_bytes());
        loan.answer
            .try_send(Some(Taken::Draft(loan.frame, MARKER.len())))
            .unwrap();
        shell.connections_settle(now);
        let reply = |outcome| LinkEvent::KeyStage {
            generation: 1,
            reply: ControlToShell::AnthropicKeyCheck {
                request: 1,
                outcome,
            },
        };
        shell.apply(reply(KeyCheckOutcome::ReadyToSubmit));
        if end == "committed" {
            shell.apply(reply(KeyCheckOutcome::Checked));
        } else if end == "escape" {
            shell.native(NativeEvent::Typing(TypingEvent::Escape(1)), now);
        } else if end == "close" {
            shell.connections_input(
                PANEL,
                Input::Leave(
                    shell.connections.visits[PANEL.index()]
                        .as_ref()
                        .unwrap()
                        .1
                        .clone(),
                ),
                now,
            );
        }
        shell.native(
            NativeEvent::Typing(TypingEvent::Deactivated(1, Front::Other)),
            now,
        );
        shell.connections_settle(now);
        drop(owner);
        assert_eq!(
            sent(&controls)
                .iter()
                .filter(|op| matches!(
                    op,
                    ControlToBrain::Connection(ConnectionOp::CancelAnthropicKeyCheck { .. })
                ))
                .count(),
            usize::from(end != "committed")
        );
        shell.native(NativeEvent::Typing(TypingEvent::Hidden(1)), now);
        shell.native(NativeEvent::OpenTyping, now);
        for event in [TypingEvent::Shown(2), TypingEvent::Activated(2)] {
            shell.native(NativeEvent::Typing(event), now);
        }
        let visit = Visit::default();
        shell.connections_input(Host::Panel(2), Input::Enter(visit.clone()), now);
        shell.connections_settle(now);
        let attempt = shell.connections.last.inline.unwrap().attempt;
        assert_eq!(
            attempt,
            match end {
                "blur" => Some((1, KeyCheckOutcome::Unverified)),
                "committed" => Some((1, KeyCheckOutcome::Checked)),
                _ => None,
            },
            "{end}"
        );
        if end == "blur" {
            shell.connections_input(Host::Panel(2), Input::Leave(visit), now);
            shell.connections_input(Host::Panel(2), Input::Enter(Visit::default()), now);
            shell.connections_settle(now);
            assert_eq!(shell.connections.last.inline.unwrap().attempt, None);
        }
    }
}

#[test]
fn settle_expires_a_paste_at_its_deadline() {
    let now = Instant::now();
    let (mut shell, controls) = with_panel(now);
    let owner = Arc::new(());
    let loan = lend(&mut shell, &owner, now);
    let deadline = now + Duration::from_secs(30);
    shell.connections_settle(
        deadline
            .checked_sub(Duration::from_nanos(1))
            .expect("just before the deadline"),
    );
    assert!(loan.ticket.live());
    assert_eq!(
        shell.connections.last.inline.unwrap().access,
        super::KeyAccess::Checking
    );
    shell.connections_settle(deadline);
    assert!(!loan.ticket.live());
    let key = shell.connections.last.inline.unwrap();
    assert_eq!(key.access, super::KeyAccess::Editable);
    assert_eq!(
        key.attempt,
        Some((1, kumochi_protocol::message::KeyCheckOutcome::Unverified))
    );
    assert!(controls.is_empty(), "an expired read sends nothing");
}

#[test]
fn a_refused_erase_cannot_revive_a_checked_draft() {
    use kumochi_protocol::message::{EraseState, KeyCheckOutcome};
    use kumochi_shell_core::connections::Taken;

    let now = Instant::now();
    let (mut shell, controls) = with_panel(now);
    shell.apply(settings_at(1, DockPosition::Center));
    shell.apply(key_row(KeyView::Missing));
    shell.connections_input(PANEL, Input::Enter(Visit::default()), now);
    let model = &mut shell.connections.model;
    model.admit_key_entry_for_test();
    let host = Arc::new(());
    let (ticket, mut frame) = model
        .lend_key(
            &shell.link,
            shell.session.as_ref().unwrap(),
            Arc::downgrade(&host),
            now,
        )
        .unwrap();
    frame.as_mut()[..MARKER.len()].copy_from_slice(MARKER.as_bytes());
    model.key_returned(&ticket, Taken::Draft(frame, MARKER.len()), now);
    let reply = |outcome| LinkEvent::KeyStage {
        generation: 1,
        reply: ControlToShell::AnthropicKeyCheck {
            request: 1,
            outcome,
        },
    };
    shell.apply(reply(KeyCheckOutcome::ReadyToSubmit));
    assert!(matches!(
        sent(&controls).last(),
        Some(ControlToBrain::Connection(
            ConnectionOp::SubmitAnthropicKey { request: 1 }
        ))
    ));
    shell.confirm_erase(shell.opening.unwrap(), Models::Keep);
    let queued = sent(&controls);
    shell.apply(LinkEvent::ProfileErase {
        generation: 1,
        request: Some(1),
        state: EraseState::Busy,
        maintenance: false,
    });
    assert_eq!(
        shell.erase_status(),
        EraseStatus::Refused(kumochi_shell_core::runs::Refusal::Busy)
    );
    shell.apply(reply(KeyCheckOutcome::Checked));
    assert_eq!(sent(&controls), []);
    assert_eq!(
        queued,
        [
            ControlToBrain::Connection(ConnectionOp::CancelAnthropicKeyCheck { request: 1 }),
            ControlToBrain::EraseProfile {
                request: 1,
                remove_models: false
            },
        ]
    );
}

/// While a pasted key's write holds its permit, Delete everything reads in use and its final
/// button sends nothing; once the write returns, fresh consent sends the erase.
#[test]
fn a_key_write_in_flight_holds_delete_everything() {
    let now = Instant::now();
    let (mut shell, controls) = with_panel(now);
    shell.connections.model.admit_key_paste();
    shell.apply(settings_at(1, DockPosition::Center));
    shell.apply(key_row(KeyView::Missing));
    let visit = Visit::default();
    shell.connections_input(PANEL, Input::Enter(visit), now);
    let paste = shell.connections.model.rows(now)[2].actions[0].clone();
    assert_eq!(paste.kind(), ActionKind::PasteKey);
    shell.owed.clear();
    let model = &mut shell.connections.model;
    let read = model.paste(&paste, now).expect("the press owes a read");
    model.key_clipboard_read(read.attempt(), Ok(marked().into()), now, |_| true);
    let job = model
        .receive(
            &LinkEvent::KeyStage {
                generation: 1,
                reply: ControlToShell::AnthropicKeyStage {
                    request: 1,
                    result: Ok(KeyStagePlan { id: PLAN, len: 100 }),
                },
            },
            now,
            |_| true,
        )
        .expect("the plan owes a write");
    sent(&controls);

    assert_eq!(shell.erase_status(), EraseStatus::InUse);
    let opening = shell.opening.expect("the open profile's opening");
    shell.confirm_erase(opening, Models::Remove);
    assert_eq!(
        sent(&controls),
        [],
        "nothing is sent while the key is written"
    );

    shell
        .connections
        .model
        .key_written(&job.simulate_write(now), now, |message| {
            shell
                .link
                .send_control(shell.session.as_ref().unwrap(), message)
        });
    assert_eq!(
        sent(&controls),
        [ControlToBrain::Connection(
            ConnectionOp::AnthropicKeyStaged { plan: PLAN }
        )]
    );
    assert_eq!(
        shell.erase_status(),
        EraseStatus::NotSent(NotSent::Busy),
        "the refusal is told, and admission stays open for fresh consent"
    );
    let opening = shell.opening.expect("a new opening after the press");
    shell.confirm_erase(opening, Models::Remove);
    assert_eq!(
        sent(&controls),
        [ControlToBrain::EraseProfile {
            request: 1,
            remove_models: true
        }]
    );
}

fn chatgpt(view: AccountView) -> LinkEvent {
    LinkEvent::Account {
        generation: 1,
        view,
    }
}

const SIGNED_OUT: AccountView = AccountView::SignedOut {
    revocation_unconfirmed: false,
};

fn chatgpt_kinds(shell: &Shell, now: Instant) -> Vec<ActionKind> {
    shell.connections.model.rows(now)[0]
        .actions
        .iter()
        .map(kumochi_shell_core::connections::Action::kind)
        .collect()
}

/// Enter `host`'s visit and press its first row's current `kind`.
fn press_chatgpt(shell: &mut Shell, host: Host, kind: ActionKind, now: Instant) {
    let visit = Visit::default();
    shell.connections_input(host, Input::Enter(visit.clone()), now);
    let action = shell.connections.model.rows(now)[0]
        .actions
        .iter()
        .find(|action| action.kind() == kind)
        .expect("the ChatGPT control")
        .clone();
    shell.connections_input(host, Input::Press(visit, action), now);
}

fn sent(controls: &Receiver<ControlToBrain>) -> Vec<ControlToBrain> {
    std::iter::from_fn(|| controls.try_recv().ok()).collect()
}

#[test]
fn manage_usage_waits_for_the_current_chatgpt_reply_even_before_repaint() {
    use crate::platform::surface_view::manage_usage;
    use nsh_core::element::{Runtime, create_root};

    let now = Instant::now();
    let (mut shell, controls) = with_panel(now);
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (root, (settings, usage)) = create_root(|| {
        let settings = Settings::new(crate::platform::shortcut_section);
        assert!(!manage_usage(None).get(), "no live Settings owner");
        (settings, manage_usage(Some(settings)))
    });
    shell.apply(chatgpt(SIGNED_OUT));
    publish(&mut shell, settings, now);
    assert!(usage.get());
    press_chatgpt(&mut shell, PANEL, ActionKind::SignIn, now);
    assert_eq!(
        sent(&controls),
        [ControlToBrain::AccountOp(AccountOp::SignIn)]
    );
    publish(&mut shell, settings, now);
    assert!(!usage.get_untracked(), "a press from the previous paint");
    shell.apply(LinkEvent::Account {
        generation: 2,
        view: AccountView::SigningIn,
    });
    publish(&mut shell, settings, now);
    assert!(!usage.get());
    shell.apply(chatgpt(AccountView::SigningIn));
    publish(&mut shell, settings, now);
    assert!(usage.get_untracked(), "the request was answered");
    root.dispose();
}

#[test]
fn connections_mount_presses_continue_with_chatgpt_and_cancel() {
    let (mut app, first) = Mounted::new();
    app.press(named(&first, AccessibilityRole::Tab, "Connections"));
    let signed_out = app.event(chatgpt(SIGNED_OUT));
    assert!(words(&signed_out).contains(&"Use your ChatGPT plan"));
    app.press(named(
        &signed_out,
        AccessibilityRole::Button,
        "ChatGPT plan, Continue with ChatGPT",
    ));
    assert_eq!(
        sent(&app.controls),
        [ControlToBrain::AccountOp(AccountOp::SignIn)]
    );
    let signing_in = app.event(chatgpt(AccountView::SigningIn));
    assert!(words(&signing_in).contains(&"Finish signing in with your browser"));
    named(
        &signing_in,
        AccessibilityRole::Button,
        "ChatGPT plan, Open again",
    );
    app.press(named(
        &signing_in,
        AccessibilityRole::Button,
        "ChatGPT plan, Cancel",
    ));
    assert_eq!(
        sent(&app.controls),
        [ControlToBrain::AccountOp(AccountOp::CancelSignIn)]
    );
}

/// Welcome's Esc cancels the sign-in Welcome started. The panel's own focus-loss hide doesn't
/// cancel one started there, and the reopened panel still offers Cancel.
#[test]
fn welcome_escape_cancels_its_sign_in_but_panel_hide_does_not() {
    let now = Instant::now();
    let mut link = LinkHandle::detached();
    let controls = link.record_controls();
    let mut shell = Shell::new(link);
    shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    shell.show(Page::Welcome(Welcome::Connect));
    shell.apply(chatgpt(SIGNED_OUT));
    let host = Host::Welcome(shell.window);
    press_chatgpt(&mut shell, host, ActionKind::SignIn, now);
    shell.apply(chatgpt(AccountView::SigningIn));
    assert_eq!(
        sent(&controls),
        [ControlToBrain::AccountOp(AccountOp::SignIn)]
    );
    let window = shell.window;
    shell.native(NativeEvent::Erase(Press::WelcomeEscape { window }), now);
    assert_eq!(shell.page, Page::Hidden);
    assert_eq!(
        sent(&controls),
        [ControlToBrain::AccountOp(AccountOp::CancelSignIn)]
    );

    let (mut shell, controls) = with_panel(now);
    shell.apply(chatgpt(SIGNED_OUT));
    press_chatgpt(&mut shell, PANEL, ActionKind::SignIn, now);
    shell.apply(chatgpt(AccountView::SigningIn));
    assert_eq!(
        sent(&controls),
        [ControlToBrain::AccountOp(AccountOp::SignIn)]
    );
    for event in [
        TypingEvent::Deactivated(1, Front::Other),
        TypingEvent::Hidden(1),
    ] {
        shell.native(NativeEvent::Typing(event), now);
    }
    assert!(shell.panel().is_none(), "the browser's focus hid the panel");
    shell.connections_settle(now);
    assert_eq!(chatgpt_kinds(&shell, now), [], "the section closed");
    shell.native(NativeEvent::OpenTyping, now);
    for event in [TypingEvent::Shown(2), TypingEvent::Activated(2)] {
        shell.native(NativeEvent::Typing(event), now);
    }
    shell.connections_input(Host::Panel(2), Input::Enter(Visit::default()), now);
    assert_eq!(
        chatgpt_kinds(&shell, now),
        [ActionKind::CancelSignIn, ActionKind::SignIn]
    );
    assert_eq!(sent(&controls), []);
}

#[test]
fn leaving_welcome_connect_forward_hands_over_its_sign_in() {
    let now = Instant::now();
    let mut link = LinkHandle::detached();
    let controls = link.record_controls();
    let mut shell = Shell::new(link);
    shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    shell.show(Page::Welcome(Welcome::Connect));
    shell.apply(chatgpt(SIGNED_OUT));
    let host = Host::Welcome(shell.window);
    press_chatgpt(&mut shell, host, ActionKind::SignIn, now);
    shell.apply(chatgpt(AccountView::SigningIn));
    assert_eq!(
        sent(&controls),
        [ControlToBrain::AccountOp(AccountOp::SignIn)]
    );
    shell.show(Page::Welcome(Welcome::Voice));
    let window = shell.window;
    shell.native(NativeEvent::Erase(Press::FinishLater { window }), now);
    assert_eq!(shell.page, Page::Hidden);
    assert_eq!(sent(&controls), []);
}

fn github_kinds(shell: &Shell, now: Instant) -> Vec<ActionKind> {
    shell.connections.model.rows(now)[3]
        .actions
        .iter()
        .map(kumochi_shell_core::connections::Action::kind)
        .collect()
}

/// The browser takes the foreground to enter the code, which hides the panel: the device flow and
/// its code outlive that visit.
#[test]
fn panel_hide_keeps_a_device_flow_and_its_code() {
    let now = Instant::now();
    let (mut shell, controls) = with_panel(now);
    shell.apply(github(GitHubView::SignedOut { cleanup: None }));
    let visit = Visit::default();
    shell.connections_input(PANEL, Input::Enter(visit.clone()), now);
    let connect = shell.connections.model.rows(now)[3]
        .actions
        .iter()
        .find(|action| action.kind() == ActionKind::SignIn)
        .expect("GitHub Connect")
        .clone();
    shell.connections_input(PANEL, Input::Press(visit, connect), now);
    assert_eq!(sent(&controls), [ControlToBrain::GitHub(GitHubOp::Connect)]);
    shell.apply(github(GitHubView::Requesting));
    shell.apply(github(GitHubView::AwaitingUser {
        user_code: UserCode::new("ABCD-1234").expect("fixture device code"),
        expires_in_s: 60,
    }));
    let challenge = |shell: &Shell| {
        shell
            .connections
            .model
            .device_challenge(now)
            .map(|(code, until)| (code.as_str().to_owned(), until))
    };
    let shown = challenge(&shell).expect("the live code");
    for event in [
        TypingEvent::Deactivated(1, Front::Other),
        TypingEvent::Hidden(1),
    ] {
        shell.native(NativeEvent::Typing(event), now);
    }
    shell.connections_settle(now);
    assert_eq!(challenge(&shell), None, "the section closed");
    shell.native(NativeEvent::OpenTyping, now);
    for event in [TypingEvent::Shown(2), TypingEvent::Activated(2)] {
        shell.native(NativeEvent::Typing(event), now);
    }
    shell.connections_input(Host::Panel(2), Input::Enter(Visit::default()), now);
    assert_eq!(challenge(&shell), Some(shown));
    assert_eq!(
        github_kinds(&shell, now),
        [ActionKind::CancelSignIn, ActionKind::CopyCode]
    );
    assert_eq!(sent(&controls), []);
}

#[test]
fn welcome_chooses_no_repository() {
    let mut link = LinkHandle::detached();
    let controls = link.record_controls();
    let mut shell = Shell::new(link);
    shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    shell.show(Page::Welcome(Welcome::Connect));
    shell.apply(listed());
    let now = Instant::now();
    let host = Host::Welcome(shell.window);
    let visit = Visit::default();
    shell.connections_input(host, Input::Enter(visit.clone()), now);
    let choices = shell
        .connections
        .model
        .repo_choices()
        .expect("a complete listing");
    let repo = RepoName::new("example/repository").expect("fixture repository");
    shell.connections_input(host, Input::ChooseRepository(visit, choices, repo), now);
    assert_eq!(sent(&controls), []);
}

struct WelcomeApp;

thread_local! {
    static WELCOME: RefCell<Option<Projection>> = const { RefCell::new(None) };
}

impl Component for WelcomeApp {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let settings = Settings::new(crate::platform::shortcut_section);
        settings
            .connections
            .set(WELCOME.take().expect("one projection"));
        settings_view::welcome_connections(settings, || true, |_| {})
    }
}

#[test]
fn welcome_shows_no_github_row() {
    let now = Instant::now();
    let mut model = Connections::default();
    model.set_session(Some(1));
    model.open(Surface::Welcome, |_| true);
    WELCOME.replace(Some(Projection::read(&model, now)));
    let mut core = Core::new(
        TextEngine::default(),
        Size::new(Points(640.0), Points(700.0)),
    );
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    core.mount_root(&Root::new::<WelcomeApp>(|| ()));
    core.run_component_tasks();
    let items = core.commit().map_or_default(|batch| batch.items);
    let text = words(&items);
    for row in ["ChatGPT plan", "Via Claude Code", "Anthropic API key"] {
        assert!(text.contains(&row), "missing {row}");
    }
    assert!(!text.contains(&"GitHub"));
}

#[test]
fn a_repository_choice_from_a_replaced_visit_sends_nothing() {
    let now = Instant::now();
    let (mut shell, controls) = with_panel(now);
    shell.apply(listed());
    let retired = Visit::default();
    shell.connections_input(PANEL, Input::Enter(retired.clone()), now);
    let choices = shell
        .connections
        .model
        .repo_choices()
        .expect("a complete listing");
    let repo = RepoName::new("example/repository").expect("fixture repository");
    let current = Visit::default();
    shell.connections_input(PANEL, Input::Enter(current.clone()), now);
    let choose = |visit| Input::ChooseRepository(visit, choices.clone(), repo.clone());
    shell.connections_input(PANEL, choose(retired), now);
    assert_eq!(sent(&controls), []);
    shell.connections_input(PANEL, choose(current), now);
    assert_eq!(
        sent(&controls),
        [ControlToBrain::GitHub(GitHubOp::SetDefaultRepo(repo))]
    );
}

/// The default-repository dropdown's trigger and whether it is disabled, as last committed.
fn repository_dropdown(items: &[MountItem]) -> (NodeId, bool) {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some("Default repository") =>
            {
                Some((*id, props.accessibility.state.disabled))
            }
            _ => None,
        })
        .expect("the default-repository dropdown")
}

#[test]
fn connections_mount_saves_the_repository_picked_in_its_dropdown() {
    let (mut app, first) = Mounted::new();
    app.press(named(&first, AccessibilityRole::Tab, "Connections"));
    let repo = |name| RepoName::new(name).expect("fixture repository");
    let mut items = app.event(github(GitHubView::Connected {
        login: GitHubLogin::new("example").expect("fixture login"),
        repos: Bounded::new(vec![repo("alpha/one"), repo("beta/two")])
            .expect("two repositories fit"),
        truncated: false,
        default: Some(repo("alpha/one")),
    }));
    let (trigger, disabled) = repository_dropdown(&items);
    assert!(!disabled);
    assert!(
        app.core
            .component_event(trigger, EventKind::Focus, &EventPayload::None)
    );
    items.extend(app.flush());
    let binding = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::Keymap(map) => match map.find_typed(
                ROOT_ID,
                "b",
                Modifiers::default(),
                KeyFocus::default(),
                false,
                false,
            ) {
                KeyMatch::Fire(id) => Some(id),
                _ => None,
            },
            _ => None,
        })
        .expect("the focused trigger takes typeahead");
    assert!(app.core.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Map(vec![
            ("id", PayloadValue::Number(f64::from(binding))),
            ("text", PayloadValue::Str("b".into())),
        ])
    ));
    let mut saving = app.flush();
    saving.extend(app.flush());
    assert!(
        repository_dropdown(&saving).1,
        "no second choice while the save waits"
    );
    assert_eq!(
        sent(&app.controls),
        [ControlToBrain::GitHub(GitHubOp::SetDefaultRepo(repo(
            "beta/two"
        )))]
    );
    assert!(words(&saving).contains(&"Saving the default repository…"));
}
