use kumochi_shell_core::grants::{Grants, How};
use nsh_core::desktop::{Display, DisplayId, WindowState};
use nsh_core::element::{Component, Environment, NoEvent, Owner, Root, Scope};
use nsh_core::geometry::Bounds;
use nsh_core::platform::Os;
use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, MountItem, Points, Size};

use super::*;

const SETTINGS: Area = Area {
    x: 500.0,
    y: 200.0,
    width: 715.0,
    height: 600.0,
};
/// A 1512 × 982 display's visible area under a 25-point menu bar, with the Dock hidden.
const DISPLAY: Area = Area {
    x: 0.0,
    y: 25.0,
    width: 1512.0,
    height: 957.0,
};

fn attempt() -> AttemptId {
    let mut grants = Grants::new(&[Grant::Keys]);
    let revision = grants.row(Grant::Keys).expect("the row").revision;
    grants.press(Grant::Keys, revision, How::Main);
    grants.open().expect("an attempt")
}

fn wanted(anchor: Option<Area>) -> Wanted {
    Wanted {
        attempt: attempt(),
        grant: Grant::Keys,
        guide: Guide::List,
        anchor,
    }
}

/// The helper shows under a still window, right edges aligned, hides while it has nowhere to
/// show, and closes with the handoff. Mutations: show with no anchor; keep showing with no room;
/// keep it after the handoff.
#[test]
fn the_helper_shows_under_the_window_hides_without_one_and_closes_with_the_handoff() {
    let under = [500.0 + 715.0 - 340.0, 200.0 + 600.0 + 8.0];
    assert_eq!(
        target(Some(wanted(Some(SETTINGS))), &[DISPLAY]),
        Target::At(under)
    );
    assert_eq!(target(Some(wanted(None)), &[DISPLAY]), Target::Hidden);
    let filling = Area {
        y: 25.0,
        height: 957.0,
        ..SETTINGS
    };
    assert_eq!(
        target(Some(wanted(Some(filling))), &[DISPLAY]),
        Target::Hidden,
        "no room under or over"
    );
    assert_eq!(target(None, &[DISPLAY]), Target::Closed);
}

/// The panel never takes the keyboard or brings Kumochi forward, and floats on System Settings'
/// Space only. Mutation: leave it focusable, as `NativeShell`'s panels are by default.
#[test]
fn the_helper_never_takes_the_keyboard_and_floats_on_one_space() {
    let attributes = attributes(Grant::Keys);
    assert_eq!(attributes.focusable, Some(false));
    assert_eq!(attributes.activate, Some(false));
    assert_eq!(attributes.level, Some(WindowLevel::Floating));
    assert_eq!(attributes.workspaces, Some(Workspaces::Current));
}

thread_local! {
    static FIRST: std::cell::Cell<Option<Wanted>> = const { std::cell::Cell::new(None) };
    static NATIVES: std::cell::RefCell<Option<Sender<NativeEvent>>> =
        const { std::cell::RefCell::new(None) };
}

struct Panel;

impl Component for Panel {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let wanted = FIRST.take().expect("the shown helper");
        let natives = NATIVES.take().expect("the pump's route");
        content(wanted, natives)
    }
}

fn texts(items: &[MountItem]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            MountItem::Text { text, .. } => Some(text.text.clone()),
            _ => None,
        })
        .collect()
}

/// The helper says what to do in a list pane, and its Not now ends the attempt it shows for.
/// Mutations: say the switch line in a list pane; send Not now for no attempt.
#[test]
fn the_helper_says_what_to_do_and_not_now_ends_its_attempt() {
    let shown = wanted(Some(SETTINGS));
    FIRST.set(Some(shown));
    let (natives, told) = async_channel::unbounded();
    NATIVES.set(Some(natives));
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(340.0), Points(116.0)));
    let mut state = WindowState::default();
    state.visible = true;
    core.set_environment(Environment {
        window_state: Some(state),
        ..Environment::default()
    });
    core.mount_root(&Root::new::<Panel>(|| ()));
    let items = core.commit().expect("the helper mounted").items;
    let texts = texts(&items);
    assert!(!items.iter().any(
        |item| matches!(item, MountItem::Component { name, .. } if name.as_ref() == GRANT_TILE)
    ));
    assert!(
        texts
            .iter()
            .any(|text| text == "Turn on Kumochi in the list. If it isn't there, add it with +."),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text == "macOS may ask for Touch ID or your password.")
    );
    let not_now = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == "Not now" => Some(*id),
            _ => None,
        })
        .and_then(|text| {
            items.iter().find_map(|item| match item {
                MountItem::Insert { parent, child, .. } if *child == text => Some(*parent),
                _ => None,
            })
        })
        .expect("Not now");
    assert!(core.component_event(not_now, EventKind::Press, &EventPayload::None));
    assert!(matches!(
        told.try_recv(),
        Ok(NativeEvent::GrantNotNow(id)) if id == shown.attempt
    ));
}

#[test]
fn the_list_tile_keeps_the_add_alternative_and_reports_only_its_drag_ending() {
    let shown = Wanted {
        guide: Guide::Tile,
        ..wanted(Some(SETTINGS))
    };
    FIRST.set(Some(shown));
    let (natives, told) = async_channel::unbounded();
    NATIVES.set(Some(natives));
    let [width, height] = shown.size();
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(width), Points(height)));
    core.mount_root(&Root::new::<Panel>(|| ()));
    let items = core.commit().expect("the helper mounted").items;
    let labels = texts(&items);
    assert!(labels.iter().any(|label| label == "Drag Kumochi"));
    assert!(labels.iter().any(|label| label
        == "Turn on Kumochi in the list. If it isn't there, drag it in or add it with +."));
    let tile = items
        .iter()
        .find_map(|item| match item {
            MountItem::Component { id, name } if name.as_ref() == GRANT_TILE => Some(*id),
            _ => None,
        })
        .expect("native drag tile");
    assert!(items.iter().any(|item| {
        matches!(item, MountItem::Frame { id, frame } if *id == tile && frame.size.width.0 >= 100.0 && frame.size.height.0 >= 28.0)
    }), "the native drag surface covers the tile");
    let event = |name: &str| EventPayload::Native {
        name: name.into(),
        data: nsh_core::JsonValue::Null,
    };
    core.component_event(tile, EventKind::NativeEvent, &event("unrelated"));
    assert!(matches!(
        told.try_recv(),
        Err(async_channel::TryRecvError::Empty)
    ));
    assert!(core.component_event(tile, EventKind::NativeEvent, &event(GRANT_TILE_ENDED)));
    assert!(matches!(
        told.try_recv(),
        Ok(NativeEvent::Grant(GrantReport::Dropped(id))) if id == shown.attempt
    ));
}

thread_local! {
    static SHOWN: std::cell::RefCell<Vec<(AttemptId, bool)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// The row the host's handoff was pressed on.
    static PRESSED: std::cell::Cell<Grant> = const { std::cell::Cell::new(Grant::Keys) };
    /// Ends the host's handoff, in the engine's turn.
    static ENDS: std::cell::RefCell<Option<async_channel::Sender<()>>> =
        const { std::cell::RefCell::new(None) };
}

/// A root that makes the helper, as the app's does, and starts one handoff through it: shown
/// without an anchor, then beside System Settings, until `ENDS` ends it. `SHOWN` gets what it
/// says.
struct Host;

impl Component for Host {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (natives, _) = async_channel::unbounded();
        let helper = Helper::new(Owner::current(), natives, |id, shows| {
            SHOWN.with_borrow_mut(|shown| shown.push((id, shows)));
        });
        let id = attempt();
        helper.set(Some((id, PRESSED.get(), Guide::List)));
        helper.anchor(id, Some(SETTINGS));
        let (end, ends) = async_channel::unbounded();
        ENDS.set(Some(end));
        drop(nsh_core::element::spawn(async move {
            if ends.recv().await.is_ok() {
                helper.set(None);
            }
        }));
        view()
    }
}

/// A core on one display, the helper's host mounted, and what that mount committed.
fn hosted(os: Option<Os>) -> (Core<ApproxTextEngine>, Vec<MountItem>) {
    let mut core = Core::new(ApproxTextEngine, Size::new(Points(340.0), Points(116.0)));
    if let Some(os) = os {
        core.set_environment(Environment {
            os,
            ..Environment::default()
        });
    }
    let mut display = Display::default();
    display.id = DisplayId::from_name(b"primary");
    display.primary = true;
    display.visible_bounds = Bounds::new(
        point(px(DISPLAY.x), px(DISPLAY.y)),
        size(px(DISPLAY.width), px(DISPLAY.height)),
    );
    display.bounds = display.visible_bounds;
    core.set_displays(vec![display].into());
    core.mount_root(&Root::new::<Host>(|| ()));
    let items = core.commit().expect("the host mounted").items;
    (core, items)
}

/// The helper's window is titled with the name of the row that was pressed. Mutation: title
/// every helper Input Monitoring.
#[test]
fn the_helper_s_window_is_named_for_the_pressed_row() {
    use nsh_core::Command;
    use nsh_core::desktop::DesktopCommand;

    for (grant, name) in [
        (Grant::Keys, "Input Monitoring"),
        (Grant::Control, "Other apps"),
    ] {
        PRESSED.set(grant);
        let (_core, items) = hosted(Some(Os::MacOs));
        PRESSED.set(Grant::Keys);
        SHOWN.take();
        let title = items
            .iter()
            .find_map(|item| match item {
                MountItem::Command {
                    command: Command::Desktop(command),
                    ..
                } => match command.as_ref() {
                    DesktopCommand::OpenWindow(open) if open.options.id == "grant-helper" => {
                        Some(open.options.attributes.title.clone())
                    }
                    _ => None,
                },
                _ => None,
            })
            .expect("the helper's window");
        assert_eq!(title.as_deref(), Some(name), "{grant:?}");
    }
}

/// A helper with nowhere to show, or whose window the system refused, says it doesn't show, so
/// nothing reads the grant on its behalf: once with no anchor, then at each refused open, the
/// displays' first look placing it again. Mutation: say it shows once placed, whether it opened
/// or not.
#[test]
fn a_helper_that_cannot_show_says_so_for_its_attempt() {
    let id = attempt();
    drop(hosted(None));
    assert_eq!(SHOWN.take(), [(id, false); 3], "the open refused");
}

/// A helper asked to show says it shows only once the system reports its window on screen, and
/// says it doesn't once the system minimizes or hides it; after the handoff ends it says nothing
/// more, a late report from its old window included. Mutations: say it shows once asked to;
/// ignore the system hiding it; report for an ended handoff.
#[test]
fn the_helper_shows_only_while_the_system_reports_its_window_on_screen() {
    use nsh_core::desktop::{DesktopCommand, WindowEvent};
    use nsh_core::{Command, NodeId};

    let id = attempt();
    let (mut core, items) = hosted(Some(Os::MacOs));
    assert_eq!(
        SHOWN.take(),
        [(id, false), (id, false)],
        "no anchor yet, then asked to show but not on screen"
    );
    let window = items
        .iter()
        .find_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Desktop(command),
            } if matches!(command.as_ref(), DesktopCommand::OpenWindow(open) if open.options.id == "grant-helper") => {
                Some(*id)
            }
            _ => None,
        })
        .expect("the helper's window");
    let report = |core: &mut Core<ApproxTextEngine>, window: NodeId, state| {
        core.component_event(
            window,
            EventKind::Window,
            &EventPayload::Window(Box::new(WindowEvent::State(Box::new(state)))),
        );
        drop(core.commit());
        SHOWN.take()
    };
    let mut on_screen = WindowState::default();
    on_screen.visible = true;
    let mut minimized = WindowState::default();
    minimized.minimized = true;
    assert_eq!(report(&mut core, window, on_screen), [(id, true)]);
    assert_eq!(report(&mut core, window, minimized), [(id, false)]);
    assert_eq!(report(&mut core, window, on_screen), [(id, true)]);
    assert_eq!(
        report(&mut core, window, WindowState::default()),
        [(id, false)],
        "hidden"
    );
    let end = ENDS.take().expect("the host's handoff");
    assert!(end.try_send(()).is_ok());
    core.run_component_tasks();
    drop(core.commit());
    assert_eq!(SHOWN.take(), [], "the handoff ended");
    assert_eq!(report(&mut core, window, on_screen), [], "a late report");
}
