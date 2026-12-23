//! The UI thread's one [`Perch`] over the real windows. Every step of a pull passes it on the way
//! to the pump, which then hears what the label should name. How it works:
//! docs/development/kumo.md, "The label".

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Instant;

use kumochi_shell_core::platform::host::{self, HostFacts, HostId, HostWatch, WatchGen};
use nsh_core::time::now;

use super::NativeEvent;
use super::perch::{Hosts, Notices, Perch};
use super::pointer::PullInput;
use crate::platform::{Dock as _, Os};

#[derive(Clone, Copy)]
enum Ask {
    Step(u64, PullInput),
    /// The held button's own check, with the pointer still.
    Still,
    Quit,
}

/// Does what `ask` says; what to tell the pump, in order.
fn answer<H: Hosts>(perch: &mut Perch<H>, ask: Ask, now: Instant) -> [Option<NativeEvent>; 2] {
    match ask {
        Ask::Step(stamp, input) => {
            let offer = if let PullInput::Move(at) = input {
                let changed = perch.moved(stamp, at, now);
                changed.then(|| NativeEvent::KumoOffer(stamp, perch.offer()))
            } else {
                perch.ended(stamp);
                None
            };
            [Some(NativeEvent::Pull(stamp, input)), offer]
        }
        Ask::Still => [sample(perch, now), None],
        Ask::Quit => {
            perch.quit();
            [None, None]
        }
    }
}

fn sample<H: Hosts>(perch: &mut Perch<H>, now: Instant) -> Option<NativeEvent> {
    let stamp = perch.carried();
    let changed = perch.sample(now);
    stamp
        .filter(|_| changed)
        .map(|stamp| NativeEvent::KumoOffer(stamp, perch.offer()))
}

#[derive(Clone)]
struct System;

impl Hosts for System {
    type Watch = HostWatch;

    fn at(&self, point: [i32; 2]) -> Option<HostFacts> {
        // A test's pointer is over nothing, and reads nothing of this desktop.
        if cfg!(test) {
            return None;
        }
        host::host_at(point)
    }

    fn watch(&self, id: HostId, w: WatchGen, heard: &Notices) -> Option<HostWatch> {
        let heard = heard.clone();
        let heard = move |watch, change| {
            heard.tell(watch, change);
            settle();
        };
        host::watch_host(id, w, heard).ok()
    }
}

thread_local! {
    static PERCH: RefCell<Perch<System>> = RefCell::new(Perch::new(System, Notices::default()));
    /// What was asked and nobody has served yet: a native call can hear more from inside itself.
    static ASKED: RefCell<VecDeque<Ask>> = const { RefCell::new(VecDeque::new()) };
}

/// Tells the pump `event`; a pull's step goes by the perch first. With the pointer rules let go:
/// this reads other windows.
pub(crate) fn tell(event: NativeEvent) {
    if let NativeEvent::Pull(stamp, input) = event {
        ask(Ask::Step(stamp, input));
    } else {
        Os::tell(event);
    }
}

/// The held button's own check, which reads what a still pointer is over.
pub(crate) fn still() {
    ask(Ask::Still);
}

/// Kumochi is going: nothing is watched any more.
pub(crate) fn quit() {
    ask(Ask::Quit);
}

fn ask(ask: Ask) {
    ASKED.with_borrow_mut(|asked| asked.push_back(ask));
    settle();
}

/// Serves all that was asked and told, unless a call further up this thread's stack is at it and
/// will get to it.
fn settle() {
    PERCH.with(|perch| {
        loop {
            let Ok(mut perch) = perch.try_borrow_mut() else {
                return;
            };
            let next = ASKED.with_borrow_mut(VecDeque::pop_front);
            let told = match next {
                Some(ask) => answer(&mut perch, ask, now()),
                None if perch.waiting() => [sample(&mut perch, now()), None],
                None => return,
            };
            drop(perch);
            for event in told.into_iter().flatten() {
                Os::tell(event);
            }
        }
    });
}

#[cfg(test)]
#[path = "seat_tests.rs"]
mod tests;
