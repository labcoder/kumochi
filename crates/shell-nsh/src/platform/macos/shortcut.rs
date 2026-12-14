//! The shortcut editor's listener on the Mac. The dock's keys hear the default chord unchecked
//! (`Legacy::Unwired`), and nothing here captures, rehearses or checks a chord in a focused editor
//! yet, so a route that needs one is answered `Unavailable` and the editor says so, as Windows' does
//! when its listener can't focus. A press reaches the pump only from the route that rendered it.
// shortcut: no focused listener on the Mac, so Press to set, Try it here and Restore default end
// "unavailable"; feed the event tap's keys to `Capture` and `Practice` when one is built.

use std::cell::RefCell;
use std::sync::atomic::Ordering;

use async_channel::Sender;
use kumochi_shell_core::input::shortcut::binding::{Action, Listener, Route, Target};
use nsh_core::element::run_on_main_thread;

use crate::platform::shell::NativeEvent;
use crate::platform::shortcut::{Event, REQUESTED};

thread_local! {
    /// Where the listener reports, on the UI thread.
    static TELL: RefCell<Option<Sender<NativeEvent>>> = const { RefCell::new(None) };
}

pub(super) fn wire(tell: Sender<NativeEvent>) {
    TELL.replace(Some(tell));
}

/// Answers `to` on the UI thread, unless a newer route came first.
pub(super) fn route(to: Route) {
    drop(run_on_main_thread(move || answer(to)));
}

fn answer(route: Route) {
    if REQUESTED.load(Ordering::SeqCst) != route.serial {
        return;
    }
    if let Target::Capture(_) | Target::Practice(..) | Target::Check(..) = route.target {
        tell(Event::Checked(route.serial, Listener::Unavailable));
    }
}

/// Hands an editor's `action` on the route `serial` to the pump. A leave goes from any route: the
/// pump ends only the attempt `opening` started.
pub(super) fn press(opening: u64, serial: u64, action: Action) {
    if action == Action::Leave || REQUESTED.load(Ordering::SeqCst) == serial {
        tell(Event::Act {
            owner: opening,
            serial,
            action,
        });
    }
}

fn tell(event: Event) {
    TELL.with_borrow(|tell| {
        if let Some(tell) = tell {
            tell.try_send(NativeEvent::Shortcut(event)).ok();
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use async_channel::Receiver;
    use kumochi_protocol::message::ShortcutChord;
    use kumochi_shell_core::input::shortcut::binding::{Action, Listener, Route, Target};

    use super::{answer, press, wire};
    use crate::platform::shell::NativeEvent;
    use crate::platform::shortcut::{Event, REQUESTED, TEST_BINDING};

    /// What the pump heard from the listener, in order.
    fn heard(heard: &Receiver<NativeEvent>) -> Vec<Event> {
        std::iter::from_fn(|| heard.try_recv().ok())
            .filter_map(|event| match event {
                NativeEvent::Shortcut(event) => Some(event),
                _ => None,
            })
            .collect()
    }

    /// Runs `then` with the ratchet at `serial` and the listener wired, and gives the ratchet back.
    fn at(serial: u64, then: impl FnOnce(&Receiver<NativeEvent>)) {
        let _binding = TEST_BINDING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (tell, told) = async_channel::unbounded();
        wire(tell);
        let before = REQUESTED.swap(serial, Ordering::SeqCst);
        then(&told);
        REQUESTED.store(before, Ordering::SeqCst);
    }

    /// Capture, practice and the save or restore check need a focused listener, which the Mac
    /// lacks; the default route and Off need none, and a stale route is not answered. Mutations:
    /// answer every target; drop the serial check.
    #[test]
    fn only_a_current_route_needing_a_focused_listener_is_answered_unavailable() {
        at(4, |told| {
            let chord = ShortcutChord::DEFAULT;
            for target in [
                Target::Off,
                Target::Default,
                Target::Capture(1),
                Target::Practice(1, chord),
                Target::Check(1, chord),
            ] {
                answer(Route { serial: 4, target });
            }
            answer(Route {
                serial: 3,
                target: Target::Capture(1),
            });
            assert_eq!(heard(told), [Event::Checked(4, Listener::Unavailable); 3]);
        });
    }

    /// A press from the current route reaches the pump, one from an older route doesn't, and a
    /// leave always does. Mutation: forward every press.
    #[test]
    fn a_press_reaches_the_pump_from_the_current_route_and_a_leave_from_any() {
        at(5, |told| {
            press(1, 5, Action::Capture);
            press(1, 4, Action::Try);
            press(2, 0, Action::Leave);
            assert_eq!(
                heard(told),
                [
                    Event::Act {
                        owner: 1,
                        serial: 5,
                        action: Action::Capture
                    },
                    Event::Act {
                        owner: 2,
                        serial: 0,
                        action: Action::Leave
                    },
                ]
            );
        });
    }
}
