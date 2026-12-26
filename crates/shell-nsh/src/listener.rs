//! Routes the one armed key listener to a focused shortcut editor or to the live chord, the
//! default or a saved custom one, on the UI thread, for every system. A press reaches the pump only
//! from the route that rendered it and an editor whose window is in front; Capture, Practice and
//! the save check focus the keys on that window, and a live route leases its chord once the keys
//! prove neutral. What differs by system comes through [`Listen`]. How it fits:
//! docs/development/input.md.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::message::ShortcutChord;
use kumochi_shell_core::input::shortcut::{
    self as keys, Practice,
    binding::{Action, Listener, Route, Target},
    capture::Capture,
};
use nsh_core::NodeId;

use crate::platform::keys::Legacy;
use crate::platform::shell::NativeEvent;
use crate::platform::shortcut::{ACTIVE, CLOSED_THROUGH, Event, Lease, REQUESTED, Section};

static NEXT_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Whether the keys' input stayed continuous through what they last heard. A system says so from
/// its own evidence: Windows from its keys' shortcut epoch, the Mac from the event its tap
/// delivered, both by `input::Event::breaks_continuity`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Continuity {
    Kept,
    Broke,
}

/// What a system lends the router: its armed keys and its windows, on the UI thread.
pub(crate) trait Listen: 'static {
    /// The armed keys, which the router holds weakly.
    type Keys;
    /// What a reset of the keys names besides them.
    type Proxy: Copy;
    /// The window a shortcut editor sits in.
    type Window: Clone + PartialEq + 'static;

    /// `node`'s window, only while it's ours and in front.
    fn fronted(node: NodeId) -> Option<Self::Window>;
    /// Ends any focused scope and resets the keys' shortcut state.
    fn reset(keys: &Self::Keys, proxy: Self::Proxy);
    /// Whether every key is proved up now.
    fn neutral(keys: &Self::Keys) -> bool;
    /// Hears the saved custom `chord` from any window, until the next reset; false if the keys
    /// can't.
    fn listen(keys: &Rc<Self::Keys>, proxy: Self::Proxy, chord: ShortcutChord) -> bool;
    /// Focuses the keys on `window`, for the practised `chord` if there is one. The callback
    /// returns the next requested deadline, which must be delivered with fresh held-key proof;
    /// false if the keys can't focus.
    fn focus(
        keys: &Self::Keys,
        window: &Self::Window,
        chord: Option<ShortcutChord>,
        tell: impl Fn(keys::Event, Instant) -> Option<Instant> + 'static,
    ) -> bool;
    /// Whether the keys could focus on `window` now; observes nothing.
    fn can_focus(keys: &Self::Keys, window: &Self::Window) -> bool;
}

/// The router's state, once wired.
struct Wired<L: Listen> {
    tell: Sender<NativeEvent>,
    route: Route,
    listener: Option<(Weak<L::Keys>, L::Proxy)>,
    editor: Option<Editor<L::Window>>,
}

/// The editor whose press was let through last, while `live` says it's still the newest.
#[derive(Clone)]
struct Editor<W> {
    opening: u64,
    window: W,
    live: Arc<AtomicBool>,
}

impl<W> Editor<W> {
    fn event(&self, event: keys::Event) -> keys::Event {
        if self.live.load(Ordering::Acquire) {
            event
        } else {
            keys::Event::Uncertain
        }
    }
}

/// One system's router, kept in its UI thread's `thread_local`.
pub(crate) struct Router<L: Listen> {
    wired: RefCell<Option<Wired<L>>>,
}

impl<L: Listen> Router<L> {
    pub(crate) const fn new() -> Self {
        Self {
            wired: RefCell::new(None),
        }
    }

    /// Keeps where the router reports, on the default section's route.
    pub(crate) fn wire(&self, tell: Sender<NativeEvent>) {
        self.wired.replace(Some(Wired {
            tell,
            route: Section::default().route,
            listener: None,
            editor: None,
        }));
    }

    /// Hands an editor's `action` on the route `serial` to the pump. Capture, Try and Restore
    /// pass only from the current route, an editor in front and a `live` press, which retires the
    /// live chord's lease; a leave or save passes only from the editor that started the attempt.
    pub(crate) fn press(
        &self,
        opening: u64,
        node: Option<NodeId>,
        serial: u64,
        action: Action,
        live: Option<Arc<AtomicBool>>,
    ) {
        let mut wired = self.wired.borrow_mut();
        let Some(wired) = wired.as_mut() else {
            return;
        };
        if action != Action::Leave
            && (wired.route.serial != serial || REQUESTED.load(Ordering::SeqCst) != serial)
        {
            return;
        }
        match action {
            Action::Capture | Action::Try | Action::Restore => {
                let Some(window) = node.and_then(L::fronted) else {
                    return;
                };
                let Some(live) = live.filter(|live| live.load(Ordering::Acquire)) else {
                    return;
                };
                Lease::retire(serial);
                wired.editor = Some(Editor {
                    opening,
                    window,
                    live,
                });
            }
            Action::Leave
                if wired
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.opening == opening) =>
            {
                wired.editor = None;
            }
            Action::Leave | Action::Save
                if wired
                    .editor
                    .as_ref()
                    .is_none_or(|editor| editor.opening != opening) =>
            {
                return;
            }
            Action::Leave | Action::Save => {}
        }
        tell(
            &wired.tell,
            Event::Act {
                owner: opening,
                serial,
                action,
            },
        );
    }

    /// Installs `route` unless a newer one came first: the keys reset, then focus on the editor
    /// it names, hear a custom chord, or watch for a live chord's neutral, and the pump hears
    /// whether they could.
    pub(crate) fn install(&self, route: Route) {
        if REQUESTED.load(Ordering::SeqCst) != route.serial {
            return;
        }
        invalidate();
        let Some((tell_route, listener, editor)) = ({
            let mut wired = self.wired.borrow_mut();
            wired.as_mut().map(|wired| {
                wired.route = route;
                (
                    wired.tell.clone(),
                    wired
                        .listener
                        .as_ref()
                        .and_then(|(keys, proxy)| Some((keys.upgrade()?, *proxy))),
                    wired.editor.clone(),
                )
            })
        }) else {
            return;
        };
        if let Some((keys, proxy)) = &listener {
            L::reset(keys, *proxy);
        }
        if matches!(route.target, Target::Off) {
            return;
        }
        if route.target.live() {
            let Some((keys, proxy)) = listener else {
                return;
            };
            if let Target::Custom(chord) = route.target
                && !L::listen(&keys, proxy, chord)
            {
                tell(
                    &tell_route,
                    Event::Checked(route.serial, Listener::Unavailable),
                );
                return;
            }
            self.observe_neutral(&keys);
            return;
        }
        let available = listener.is_some_and(|(keys, _)| {
            let Some(editor) = editor.filter(|e| e.live.load(Ordering::Acquire)) else {
                return false;
            };
            let (opening, window) = (editor.opening, editor.window.clone());
            match route.target {
                Target::Capture(owner) if opening == owner => {
                    let capture = RefCell::new(Capture::default());
                    let output = tell_route.clone();
                    L::focus(&keys, &window, None, move |event, _| {
                        let event = editor.event(event);
                        if let Some(outcome) = capture.borrow_mut().observe(event) {
                            tell(&output, Event::Captured(route.serial, outcome));
                        }
                        None
                    })
                }
                Target::Practice(owner, chord) if opening == owner => {
                    let practice = RefCell::new(Practice::new(chord));
                    let output = tell_route.clone();
                    L::focus(&keys, &window, Some(chord), move |event, at| {
                        let event = editor.event(event);
                        let mut practice = practice.borrow_mut();
                        if let Some(outcome) = practice.observe(event, at) {
                            tell(&output, Event::Practiced(route.serial, outcome));
                        }
                        practice.deadline()
                    })
                }
                Target::Check(owner, _) if opening == owner => L::can_focus(&keys, &window),
                _ => false,
            }
        });
        let listener = if available {
            Listener::Ready
        } else {
            Listener::Unavailable
        };
        tell(&tell_route, Event::Checked(route.serial, listener));
    }

    /// The keys armed: the route installs on them.
    pub(crate) fn armed(&self, keys: &Rc<L::Keys>, proxy: L::Proxy) {
        let route = self.wired.borrow_mut().as_mut().map(|wired| {
            wired.listener = Some((Rc::downgrade(keys), proxy));
            wired.route
        });
        if let Some(route) = route {
            self.install(route);
        }
    }

    /// The keys are gone: no lease stays current and nothing focuses on them.
    pub(crate) fn disarm(&self) {
        invalidate();
        if let Some(wired) = self.wired.borrow_mut().as_mut() {
            wired.listener = None;
        }
    }

    /// Leases the live chord to a new epoch once `keys` prove neutral on the current live route
    /// that no lease holds yet, and tells the pump it's ready.
    fn observe_neutral(&self, keys: &L::Keys) {
        let wired = self.wired.borrow();
        let Some(wired) = wired.as_ref() else {
            return;
        };
        let route = wired.route;
        if route.target.live()
            && REQUESTED.load(Ordering::SeqCst) == route.serial
            && CLOSED_THROUGH.load(Ordering::SeqCst) < route.serial
            && ACTIVE.load(Ordering::SeqCst) == 0
            && L::neutral(keys)
        {
            let epoch = NEXT_EPOCH.fetch_add(1, Ordering::SeqCst) + 1;
            ACTIVE.store(epoch, Ordering::SeqCst);
            tell(&wired.tell, Event::Checked(route.serial, Listener::Ready));
        }
    }

    /// The keys heard something, after it was delivered: a broken `continuity` ends the
    /// live chord's lease, and only a new neutral proof takes one again.
    pub(crate) fn heard(&self, continuity: Continuity, keys: &L::Keys) {
        if continuity == Continuity::Broke {
            invalidate();
        }
        self.observe_neutral(keys);
    }

    /// The live route's talk chord as the keys see an event.
    pub(crate) fn legacy(&self) -> Legacy {
        match self.wired.borrow().as_ref() {
            None => Legacy::Unwired,
            Some(wired) if wired.route.target.live() => {
                let lease = Lease {
                    serial: wired.route.serial,
                    epoch: ACTIVE.load(Ordering::SeqCst),
                };
                match wired.route.target {
                    _ if !lease.current() => Legacy::Suspended,
                    Target::Custom(_) => Legacy::Custom(lease),
                    _ => Legacy::Active(lease),
                }
            }
            Some(_) => Legacy::Suspended,
        }
    }
}

/// Ends the live chord's lease, if any.
pub(crate) fn invalidate() {
    ACTIVE.store(0, Ordering::SeqCst);
}

fn tell(route: &Sender<NativeEvent>, event: Event) {
    if route.try_send(NativeEvent::Shortcut(event)).is_err() {
        invalidate();
    }
}

#[cfg(test)]
#[path = "listener_tests.rs"]
mod tests;
