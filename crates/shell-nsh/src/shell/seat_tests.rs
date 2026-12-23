use std::rc::Rc;
use std::time::Duration;

use kumochi_shell_core::platform::host::HostChange;
use kumochi_shell_core::presence::perch::target_fixtures::{HOST, facts};

use super::super::perch::tests::{AWAY, BAR, Fake, System as Windows};
use super::*;

/// What the pump hears, for comparing.
#[derive(Debug, PartialEq)]
enum Told {
    Pull(PullInput),
    Offer(Option<WatchGen>),
}

fn said(told: [Option<NativeEvent>; 2]) -> Vec<Told> {
    let told = told.into_iter().flatten().map(|event| match event {
        NativeEvent::Pull(7, input) => Told::Pull(input),
        NativeEvent::KumoOffer(7, offer) => Told::Offer(offer.map(|offer| offer.watch)),
        _ => panic!("only this pull is told"),
    });
    told.collect()
}

/// Mutations: tell an offer before its move, or on every move; keep the watch of a pull let go; hold
/// back what a still pointer finds.
#[test]
fn the_pump_hears_each_step_then_a_change_of_what_the_label_names() {
    let windows = Rc::new(Windows::default());
    windows.windows.replace(vec![facts(HOST, 0)]);
    let mut perch = Perch::new(Fake(Rc::clone(&windows)), windows.notices.clone());
    let mut at = now();
    let mut ask = |ask| {
        at += Duration::from_millis(60);
        said(answer(&mut perch, ask, at))
    };
    let told = ask(Ask::Step(7, PullInput::Move(BAR)));
    let [Told::Pull(PullInput::Move(BAR)), Told::Offer(Some(watch))] = told[..] else {
        panic!("the move, then its offer: {told:?}");
    };
    let moved = |at| Told::Pull(PullInput::Move(at));
    assert_eq!(ask(Ask::Step(7, PullInput::Move(BAR))), [moved(BAR)]);
    windows.windows.take();
    windows.notices.tell(watch, HostChange::Gone);
    assert_eq!(ask(Ask::Still), [Told::Offer(None)]);
    assert_eq!(ask(Ask::Step(7, PullInput::Move(AWAY))), [moved(AWAY)]);

    windows.windows.replace(vec![facts(HOST, 0)]);
    assert_eq!(ask(Ask::Step(7, PullInput::Move(BAR))).len(), 2);
    let up = PullInput::Up(BAR);
    assert_eq!(ask(Ask::Step(7, up)), [Told::Pull(up)]);
    assert_eq!(windows.watches.get(), 0);
    assert_eq!(ask(Ask::Still), []);
}
