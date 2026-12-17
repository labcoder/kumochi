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
    let attributes = attributes();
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
        let wanted = signal(FIRST.take());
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

thread_local! {
    static SHOWN: std::cell::RefCell<Vec<(AttemptId, bool)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// A root that makes the helper, as the app's does, and runs one handoff through it: shown
/// without an anchor, then beside System Settings, then ended. `SHOWN` gets what it says.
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
        helper.set(Some((id, Grant::Keys, Guide::List)));
        helper.anchor(id, Some(SETTINGS));
        helper.set(None);
        view()
    }
}

fn told(os: Option<Os>) -> Vec<(AttemptId, bool)> {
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
    core.commit().expect("the host mounted");
    SHOWN.take()
}

/// A helper with nowhere to show, or whose window the system refused, says it doesn't show, so
/// nothing reads the grant on its behalf; one that opened says it shows; a closed one says nothing
/// more. Mutations: say it shows once placed, whether it opened or not; report for a closed
/// handoff.
#[test]
fn a_helper_that_cannot_show_says_so_for_its_attempt() {
    let id = attempt();
    assert_eq!(told(None), [(id, false), (id, false)], "the open refused");
    assert_eq!(told(Some(Os::MacOs)), [(id, false), (id, true)]);
}
