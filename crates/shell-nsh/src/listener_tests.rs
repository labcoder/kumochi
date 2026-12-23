use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use async_channel::Receiver;
use kumochi_protocol::message::ShortcutChord;
use kumochi_shell_core::input::shortcut::{
    self as keys, Practiced,
    binding::{Action, Listener, Route, Target},
    capture::Outcome,
};
use nsh_core::NodeId;

use super::{Continuity, Editor, Listen, Router};
use crate::platform::keys::Legacy;
use crate::platform::shell::NativeEvent;
use crate::platform::shortcut::tests::Ratchet;
use crate::platform::shortcut::{CLOSED_THROUGH, Event, advance};

/// The editor's window, the one in front.
const FRONT: NodeId = 7;

/// What a focused scope tells.
type Tell = Box<dyn Fn(keys::Event, Instant) -> Option<Instant>>;

/// Keys that log what the router asks of them and keep the focused scope's `tell`.
#[derive(Default)]
struct Keys {
    neutral: Cell<bool>,
    /// Refuse a saved custom chord.
    deaf: Cell<bool>,
    can_focus: Cell<bool>,
    asked: RefCell<Vec<String>>,
    focused: RefCell<Option<Tell>>,
}

impl Keys {
    fn asked(&self) -> Vec<String> {
        self.asked.take()
    }

    /// Hands `event` to the focused scope, which must exist.
    fn observe(&self, event: keys::Event) {
        let _deadline = self.observe_at(event, Instant::now());
    }

    fn observe_at(&self, event: keys::Event, at: Instant) -> Option<Instant> {
        let focused = self.focused.borrow();
        (focused.as_ref().expect("a focused scope"))(event, at)
    }
}

/// A system whose only window in front is `FRONT`.
struct Fake;

impl Listen for Fake {
    type Keys = Keys;
    type Proxy = ();
    type Window = NodeId;

    fn fronted(node: NodeId) -> Option<NodeId> {
        (node == FRONT).then_some(node)
    }

    fn reset(keys: &Keys, (): ()) {
        keys.focused.take();
        keys.asked.borrow_mut().push("reset".into());
    }

    fn neutral(keys: &Keys) -> bool {
        keys.neutral.get()
    }

    fn listen(keys: &Rc<Keys>, (): (), chord: ShortcutChord) -> bool {
        keys.asked.borrow_mut().push(format!("listen {chord:?}"));
        !keys.deaf.get()
    }

    fn focus(
        keys: &Keys,
        window: &NodeId,
        _: Option<ShortcutChord>,
        tell: impl Fn(keys::Event, Instant) -> Option<Instant> + 'static,
    ) -> bool {
        keys.asked.borrow_mut().push(format!("focus {window}"));
        let can = keys.can_focus.get();
        if can {
            keys.focused.replace(Some(Box::new(tell)));
        }
        can
    }

    fn can_focus(keys: &Keys, window: &NodeId) -> bool {
        keys.asked.borrow_mut().push(format!("can focus {window}"));
        keys.can_focus.get()
    }
}

/// What the pump heard from the router, in order.
fn heard(told: &Receiver<NativeEvent>) -> Vec<Event> {
    std::iter::from_fn(|| told.try_recv().ok())
        .filter_map(|event| match event {
            NativeEvent::Shortcut(event) => Some(event),
            _ => None,
        })
        .collect()
}

/// A wired router on the ratchet at `serial`, and what the pump hears from it.
fn wired(serial: u64) -> (Ratchet, Router<Fake>, Receiver<NativeEvent>) {
    let ratchet = Ratchet::at(serial, 0);
    CLOSED_THROUGH.store(0, Ordering::SeqCst);
    let router = Router::new();
    let (tell, told) = async_channel::unbounded();
    router.wire(tell);
    (ratchet, router, told)
}

fn live() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(true))
}

fn act(owner: u64, serial: u64, action: Action) -> Event {
    Event::Act {
        owner,
        serial,
        action,
    }
}

/// An editor's press passes from the current route, a window in front and a live press only, and
/// retires the default's lease; a save or leave passes only from the editor that started the
/// attempt, and a leave ends it. Mutations: drop the serial check; drop the front check; drop the
/// live check; let a save through from any editor.
#[test]
fn a_press_passes_from_the_current_route_an_editor_in_front_and_a_live_press() {
    let (_ratchet, router, told) = wired(4);
    router.install(Route {
        serial: 4,
        target: Target::Default,
    });
    let dead = Some(Arc::new(AtomicBool::new(false)));
    router.press(1, Some(FRONT), 3, Action::Capture, Some(live()));
    router.press(1, Some(FRONT + 1), 4, Action::Capture, Some(live()));
    router.press(1, None, 4, Action::Try, Some(live()));
    router.press(1, Some(FRONT), 4, Action::Capture, dead);
    assert_eq!(heard(&told), []);
    assert!(CLOSED_THROUGH.load(Ordering::SeqCst) < 4, "nothing retired");

    router.press(1, Some(FRONT), 4, Action::Capture, Some(live()));
    assert_eq!(
        CLOSED_THROUGH.load(Ordering::SeqCst),
        4,
        "the lease retired"
    );
    router.press(2, None, 4, Action::Save, None);
    router.press(2, None, 0, Action::Leave, None);
    router.press(1, None, 4, Action::Save, None);
    router.press(1, None, 0, Action::Leave, None);
    router.press(1, None, 4, Action::Save, None);
    assert_eq!(
        heard(&told),
        [
            act(1, 4, Action::Capture),
            act(1, 4, Action::Save),
            act(1, 0, Action::Leave),
        ]
    );
}

/// A route for the editor that pressed focuses the keys on its window and is ready; one for
/// another editor, or with no keys, is unavailable without focusing. Capture hears the focused
/// keys. Mutations: ignore whose route it is; answer ready whatever the keys say.
#[test]
fn a_route_for_the_pressing_editor_focuses_its_window_and_feeds_capture() {
    let (_ratchet, router, told) = wired(5);
    let keys = Rc::new(Keys::default());
    keys.can_focus.set(true);
    router.install(Route {
        serial: 5,
        target: Target::Capture(1),
    });
    router.armed(&keys, ());
    router.press(1, Some(FRONT), 5, Action::Capture, Some(live()));
    assert_eq!(
        heard(&told),
        [
            Event::Checked(5, Listener::Unavailable),
            Event::Checked(5, Listener::Unavailable),
            act(1, 5, Action::Capture),
        ],
        "no editor had pressed yet"
    );
    keys.asked();

    assert!(advance(6));
    router.install(Route {
        serial: 6,
        target: Target::Capture(2),
    });
    assert!(advance(7));
    router.install(Route {
        serial: 7,
        target: Target::Capture(1),
    });
    keys.observe(keys::Event::Uncertain);
    assert_eq!(keys.asked(), ["reset", "reset", "focus 7"]);
    assert_eq!(
        heard(&told),
        [
            Event::Checked(6, Listener::Unavailable),
            Event::Checked(7, Listener::Ready),
            Event::Captured(7, Outcome::Cancelled),
        ]
    );

    keys.can_focus.set(false);
    assert!(advance(8));
    router.install(Route {
        serial: 8,
        target: Target::Check(1, keys::DEFAULT),
    });
    assert_eq!(keys.asked(), ["reset", "can focus 7"]);
    router.disarm();
    assert!(advance(9));
    router.install(Route {
        serial: 9,
        target: Target::Practice(1, keys::DEFAULT),
    });
    assert!(keys.asked().is_empty(), "disarmed keys are left alone");
    assert_eq!(
        heard(&told),
        [
            Event::Checked(8, Listener::Unavailable),
            Event::Checked(9, Listener::Unavailable),
        ]
    );
}

/// A practice whose press was superseded hears only `Uncertain`, so it cancels. Mutation: pass
/// the keys' events whatever `live` says.
#[test]
fn a_superseded_press_cancels_its_practice() {
    let (_ratchet, router, told) = wired(5);
    let keys = Rc::new(Keys::default());
    keys.can_focus.set(true);
    router.armed(&keys, ());
    router.install(Route {
        serial: 5,
        target: Target::Default,
    });
    let pressed = Arc::new(AtomicBool::new(true));
    router.press(1, Some(FRONT), 5, Action::Try, Some(Arc::clone(&pressed)));
    assert!(advance(6));
    router.install(Route {
        serial: 6,
        target: Target::Practice(1, keys::DEFAULT),
    });
    pressed.store(false, Ordering::Release);
    keys.observe(keys::Event::Neutral);
    assert_eq!(
        heard(&told),
        [
            act(1, 5, Action::Try),
            Event::Checked(6, Listener::Ready),
            Event::Practiced(6, Practiced::Cancelled),
        ]
    );
}

#[test]
fn the_practice_route_schedules_a_hold_without_arming_the_live_shortcut() {
    use kumochi_protocol::message::ShortcutChord;
    use kumochi_shell_core::input::{Edge, PhysicalKey, TalkHeld};
    use std::time::Duration;

    let (_ratchet, router, told) = wired(5);
    let keys = Rc::new(Keys::default());
    keys.can_focus.set(true);
    router.armed(&keys, ());
    router.install(Route {
        serial: 5,
        target: Target::Default,
    });
    let live = Arc::new(AtomicBool::new(true));
    router.press(1, Some(FRONT), 5, Action::Try, Some(Arc::clone(&live)));
    assert!(advance(6));
    router.install(Route {
        serial: 6,
        target: Target::Practice(1, ShortcutChord::new(1, Some(6)).unwrap()),
    });
    let t = Instant::now();
    let due = t + Duration::from_millis(300);
    let ctrl = PhysicalKey::new(1).unwrap();
    let f6 = PhysicalKey::new(2).unwrap();
    let held = TalkHeld([Some(ctrl), Some(f6), None, None]);
    assert_eq!(keys.observe_at(keys::Event::Neutral, t), None);
    assert_eq!(
        keys.observe_at(
            keys::Event::Key {
                id: ctrl,
                key: keys::Key::Modifier(keys::Modifier::LeftControl),
                edge: Edge::Down,
                held: TalkHeld([Some(ctrl), None, None, None]),
            },
            t
        ),
        None
    );
    assert_eq!(
        keys.observe_at(
            keys::Event::Key {
                id: f6,
                key: keys::Key::Function(6),
                edge: Edge::Down,
                held
            },
            t
        ),
        Some(due)
    );
    assert_eq!(
        keys.observe_at(keys::Event::Deadline { due, held }, due),
        None
    );
    assert!(matches!(router.legacy(), Legacy::Suspended));
    assert_eq!(
        heard(&told),
        [
            act(1, 5, Action::Try),
            Event::Checked(6, Listener::Ready),
            Event::Practiced(6, Practiced::HoldDetected),
        ]
    );
    live.store(false, Ordering::Release);
    assert_eq!(keys.observe_at(keys::Event::Neutral, due), None);
    assert_eq!(heard(&told), [Event::Practiced(6, Practiced::Cancelled)]);
}

/// The default route leases the chord once the keys prove neutral, and once only; any other
/// route suspends it, and an unwired router leaves it unchecked. Mutations: lease without
/// neutral; lease again while one holds.
#[test]
fn the_default_route_leases_the_chord_once_on_neutral() {
    assert!(matches!(Router::<Fake>::new().legacy(), Legacy::Unwired));
    let (_ratchet, router, told) = wired(5);
    let keys = Rc::new(Keys::default());
    router.armed(&keys, ());
    router.install(Route {
        serial: 5,
        target: Target::Default,
    });
    assert!(matches!(router.legacy(), Legacy::Suspended));
    keys.neutral.set(true);
    router.observe_neutral(&keys);
    router.observe_neutral(&keys);
    assert!(matches!(router.legacy(), Legacy::Active(lease) if lease.serial == 5));
    assert_eq!(heard(&told), [Event::Checked(5, Listener::Ready)]);

    assert!(advance(6));
    router.install(Route {
        serial: 6,
        target: Target::Capture(1),
    });
    router.observe_neutral(&keys);
    assert!(matches!(router.legacy(), Legacy::Suspended));
    assert_eq!(heard(&told), [Event::Checked(6, Listener::Unavailable)]);
}

/// Broken continuity ends the default's lease, and only the next neutral proof takes a new one;
/// kept continuity leaves it. Mutations: keep the lease when continuity broke; end it when it
/// was kept.
#[test]
fn broken_continuity_ends_the_lease_until_the_next_neutral() {
    let (_ratchet, router, told) = wired(5);
    let keys = Rc::new(Keys::default());
    keys.neutral.set(true);
    router.armed(&keys, ());
    router.install(Route {
        serial: 5,
        target: Target::Default,
    });
    assert!(matches!(router.legacy(), Legacy::Active(_)));
    keys.neutral.set(false);
    router.heard(Continuity::Kept, &keys);
    assert!(matches!(router.legacy(), Legacy::Active(_)));
    router.heard(Continuity::Broke, &keys);
    assert!(matches!(router.legacy(), Legacy::Suspended));
    router.heard(Continuity::Kept, &keys);
    assert!(matches!(router.legacy(), Legacy::Suspended));
    keys.neutral.set(true);
    router.heard(Continuity::Kept, &keys);
    assert!(matches!(router.legacy(), Legacy::Active(_)));
    assert_eq!(heard(&told), [Event::Checked(5, Listener::Ready); 2]);
}

/// A press retired the default's lease, and the keys coming back on the same route cannot arm it
/// again; only a newer route takes a fresh lease, and the retired one cannot displace it.
/// Mutations: lease again on the retired route; let the late route displace the newer lease.
#[test]
fn a_retired_default_cannot_rearm_on_neutral_before_route_replacement() {
    let (_ratchet, router, told) = wired(5);
    let keys = Rc::new(Keys::default());
    keys.neutral.set(true);
    router.armed(&keys, ());
    router.install(Route {
        serial: 5,
        target: Target::Default,
    });
    assert!(matches!(router.legacy(), Legacy::Active(lease) if lease.serial == 5));
    assert_eq!(heard(&told), [Event::Checked(5, Listener::Ready)]);

    router.press(1, Some(FRONT), 5, Action::Capture, Some(live()));
    assert!(
        matches!(router.legacy(), Legacy::Suspended),
        "the press retired it"
    );
    router.disarm();
    router.armed(&keys, ());
    assert!(
        matches!(router.legacy(), Legacy::Suspended),
        "a resumed listener cannot re-arm the route it retired"
    );
    router.observe_neutral(&keys);
    assert_eq!(
        heard(&told),
        [act(1, 5, Action::Capture)],
        "no second Ready"
    );

    assert!(advance(6));
    router.install(Route {
        serial: 6,
        target: Target::Default,
    });
    assert!(matches!(router.legacy(), Legacy::Active(lease) if lease.serial == 6));
    router.install(Route {
        serial: 5,
        target: Target::Default,
    });
    assert!(
        matches!(router.legacy(), Legacy::Active(lease) if lease.serial == 6),
        "a late route cannot displace the newer lease"
    );
    assert_eq!(heard(&told), [Event::Checked(6, Listener::Ready)]);
}

#[test]
fn a_mounted_editor_permit_works_without_an_nsh_task_and_revokes_on_blur() {
    let live = Arc::new(AtomicBool::new(true));
    let editor = Editor {
        opening: 1,
        window: (),
        live: Arc::clone(&live),
    };
    let before_blur = editor.event(keys::Event::Neutral);
    live.store(false, Ordering::Release);
    assert_eq!(before_blur, keys::Event::Neutral);
    assert_eq!(editor.event(keys::Event::Neutral), keys::Event::Uncertain);
}

/// A saved custom chord's route resets the keys, then hears that chord and leases it once neutral,
/// as its own and never the default's; the next route retires it. Mutations: skip the listen;
/// lease it as the default's; lease it before neutral.
#[test]
fn a_custom_route_hears_its_chord_and_leases_it_on_neutral() {
    let chord = ShortcutChord::new(1, Some(6)).unwrap();
    let (_ratchet, router, told) = wired(5);
    let keys = Rc::new(Keys::default());
    router.install(Route {
        serial: 5,
        target: Target::Custom(chord),
    });
    router.armed(&keys, ());
    assert_eq!(
        keys.asked(),
        ["reset".to_owned(), format!("listen {chord:?}")]
    );
    assert!(matches!(router.legacy(), Legacy::Suspended));
    assert_eq!(heard(&told), []);
    keys.neutral.set(true);
    router.heard(Continuity::Kept, &keys);
    assert!(matches!(router.legacy(), Legacy::Custom(lease) if lease.serial == 5));
    assert_eq!(heard(&told), [Event::Checked(5, Listener::Ready)]);

    router.press(1, Some(FRONT), 5, Action::Restore, Some(live()));
    assert!(matches!(router.legacy(), Legacy::Suspended));
}

/// Keys that can't hear a custom chord say so and lease nothing. Mutation: lease it anyway.
#[test]
fn a_custom_route_the_keys_refuse_is_unavailable() {
    let (_ratchet, router, told) = wired(5);
    let keys = Rc::new(Keys::default());
    keys.neutral.set(true);
    keys.deaf.set(true);
    router.install(Route {
        serial: 5,
        target: Target::Custom(ShortcutChord::new(1, Some(6)).unwrap()),
    });
    router.armed(&keys, ());
    assert_eq!(heard(&told), [Event::Checked(5, Listener::Unavailable)]);
    assert!(matches!(router.legacy(), Legacy::Suspended));
}
