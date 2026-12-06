//! Routes a single armed dock listener to the focused section or the legacy default.

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use async_channel::Sender;
use kumochi_shell_core::{
    input::shortcut::{
        Practice,
        binding::{Action, Listener, Route, Target},
        capture::Capture,
    },
    platform::{keys::dispatch::Keys, presence::focus},
};
use nsh_core::{
    NodeId,
    element::{IntoElement, element_ref, global, run_on_main_thread},
};
use nsh_platform_windows::element_bounds;
use windows::Win32::Foundation::HWND;

use crate::platform::{
    shell::NativeEvent,
    shortcut::{self, ACTIVE, CLOSED_THROUGH, Event, Lease, REQUESTED, Section},
};

const DEFAULT: Target = Target::Default;
static NEXT_EPOCH: AtomicU64 = AtomicU64::new(0);
static NEXT_OPENING: AtomicU64 = AtomicU64::new(0);

struct Wired {
    tell: Sender<NativeEvent>,
    route: Route,
    listener: Option<(Weak<Keys>, HWND)>,
    editor: Option<Editor>,
}

#[derive(Clone)]
struct Editor {
    opening: u64,
    window: HWND,
    live: Arc<AtomicBool>,
}

impl Editor {
    fn event(
        &self,
        event: kumochi_shell_core::input::shortcut::Event,
    ) -> kumochi_shell_core::input::shortcut::Event {
        if self.live.load(Ordering::Acquire) {
            event
        } else {
            kumochi_shell_core::input::shortcut::Event::Uncertain
        }
    }
}

thread_local! {
    static WIRED: RefCell<Option<Wired>> = const { RefCell::new(None) };
}

pub(super) fn wire(tell: Sender<NativeEvent>) {
    WIRED.replace(Some(Wired {
        tell,
        route: Section::default().route,
        listener: None,
        editor: None,
    }));
}

/// Each mounted section owns an opening, including a revisit in the same window.
pub(crate) fn section() -> impl IntoElement {
    let opening = NEXT_OPENING.fetch_add(1, Ordering::Relaxed) + 1;
    let model = global::<Section>();
    let window = nsh_core::element::desktop::current_window();
    let area = element_ref();
    let current = Rc::new(RefCell::new(None::<Arc<AtomicBool>>));
    shortcut::section(model, area, move |serial, action| {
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
            press(opening, node, serial, action, live);
        }));
    })
}

fn press(
    opening: u64,
    node: Option<NodeId>,
    serial: u64,
    action: Action,
    live: Option<Arc<AtomicBool>>,
) {
    WIRED.with_borrow_mut(|wired| {
        let Some(wired) = wired else {
            return;
        };
        if action != Action::Leave
            && (wired.route.serial != serial || REQUESTED.load(Ordering::SeqCst) != serial)
        {
            return;
        }
        match action {
            Action::Capture | Action::Try | Action::Restore => {
                let Some(node) = node else {
                    return;
                };
                let Some(window) = element_bounds(node).map(|bounds| bounds.window) else {
                    return;
                };
                if window != focus::foreground() {
                    return;
                }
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
    });
}

pub(super) fn request(route: Route) {
    if REQUESTED.fetch_max(route.serial, Ordering::SeqCst) < route.serial {
        invalidate();
        drop(run_on_main_thread(move || install(route)));
    }
}

fn install(route: Route) {
    if REQUESTED.load(Ordering::SeqCst) != route.serial {
        return;
    }
    invalidate();
    let Some((tell_route, listener, editor)) = WIRED.with_borrow_mut(|wired| {
        let wired = wired.as_mut()?;
        wired.route = route;
        Some((
            wired.tell.clone(),
            wired
                .listener
                .as_ref()
                .and_then(|(keys, proxy)| Some((keys.upgrade()?, *proxy))),
            wired.editor.clone(),
        ))
    }) else {
        return;
    };
    if let Some((keys, proxy)) = &listener {
        keys.reset_shortcut(*proxy);
    }
    if matches!(route.target, Target::Off) {
        return;
    }
    if route.target == DEFAULT {
        if let Some((keys, _)) = listener {
            observe_neutral(&keys);
        }
        return;
    }
    let available = listener.is_some_and(|(keys, _)| {
        let Some(editor) = editor.filter(|e| e.live.load(Ordering::Acquire)) else {
            return false;
        };
        let Editor {
            opening, window, ..
        } = editor;
        match route.target {
            Target::Capture(owner) if opening == owner => {
                let capture = RefCell::new(Capture::default());
                let output = tell_route.clone();
                keys.focus_shortcut(window, move |event, _| {
                    let event = editor.event(event);
                    if let Some(outcome) = capture.borrow_mut().observe(event) {
                        tell(&output, Event::Captured(route.serial, outcome));
                    }
                })
            }
            Target::Practice(owner, chord) if opening == owner => {
                let practice = RefCell::new(Practice::new(chord));
                let output = tell_route.clone();
                keys.focus_shortcut(window, move |event, at| {
                    let event = editor.event(event);
                    if let Some(outcome) = practice.borrow_mut().observe(event, at) {
                        tell(&output, Event::Practiced(route.serial, outcome));
                    }
                })
            }
            Target::Check(owner, _) if opening == owner => keys.can_focus_shortcut(window),
            // Global custom recognition remains off until the attended AltGr proof.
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

pub(super) fn armed(keys: &Rc<Keys>, proxy: HWND) {
    let route = WIRED.with_borrow_mut(|wired| {
        let wired = wired.as_mut()?;
        wired.listener = Some((Rc::downgrade(keys), proxy));
        Some(wired.route)
    });
    if let Some(route) = route {
        install(route);
    }
}

pub(super) fn disarm() {
    invalidate();
    WIRED.with_borrow_mut(|wired| {
        if let Some(wired) = wired {
            wired.listener = None;
        }
    });
}

pub(super) fn observe_neutral(keys: &Keys) {
    WIRED.with_borrow(|wired| {
        let Some(wired) = wired else {
            return;
        };
        let route = wired.route;
        if route.target == DEFAULT
            && REQUESTED.load(Ordering::SeqCst) == route.serial
            && CLOSED_THROUGH.load(Ordering::SeqCst) < route.serial
            && ACTIVE.load(Ordering::SeqCst) == 0
            && keys.shortcut_neutral()
        {
            let epoch = NEXT_EPOCH.fetch_add(1, Ordering::SeqCst) + 1;
            ACTIVE.store(epoch, Ordering::SeqCst);
            tell(&wired.tell, Event::Checked(route.serial, Listener::Ready));
        }
    });
}

pub(super) fn invalidate() {
    ACTIVE.store(0, Ordering::SeqCst);
}

pub(super) enum Legacy {
    Unwired,
    Suspended,
    Active(Lease),
}

pub(super) fn legacy() -> Legacy {
    WIRED.with_borrow(|wired| match wired {
        None => Legacy::Unwired,
        Some(wired) if wired.route.target == DEFAULT => {
            let lease = Lease {
                serial: wired.route.serial,
                epoch: ACTIVE.load(Ordering::SeqCst),
            };
            if lease.current() {
                Legacy::Active(lease)
            } else {
                Legacy::Suspended
            }
        }
        Some(_) => Legacy::Suspended,
    })
}

fn tell(route: &Sender<NativeEvent>, event: Event) {
    if route.try_send(NativeEvent::Shortcut(event)).is_err() {
        invalidate();
    }
}

#[cfg(test)]
#[test]
fn a_mounted_editor_permit_works_without_an_nsh_task_and_revokes_on_blur() {
    use kumochi_shell_core::input::shortcut::Event;

    let live = Arc::new(AtomicBool::new(true));
    let editor = Editor {
        opening: 1,
        window: HWND::default(),
        live: Arc::clone(&live),
    };
    let before_blur = editor.event(Event::Neutral);
    live.store(false, Ordering::Release);
    assert_eq!(before_blur, Event::Neutral);
    assert_eq!(editor.event(Event::Neutral), Event::Uncertain);
}
