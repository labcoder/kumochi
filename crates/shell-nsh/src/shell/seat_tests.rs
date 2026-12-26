use std::rc::Rc;
use std::time::Duration;

use kumochi_shell_core::presence::perch::target_fixtures::{HOST, facts};

use super::super::perch::tests::{AWAY, BAR, Fake, Own, System as Windows};
use super::*;

/// What the pump hears, for comparing.
#[derive(Debug, PartialEq)]
enum Told {
    Pull(PullInput),
    Offer(Option<WatchGen>),
    Seat(Option<Perched>),
    /// The peek's click, which opens typing.
    Typing,
}

struct Rig {
    windows: Rc<Windows>,
    desk: Desk<Fake>,
    now: Instant,
}

fn sheet() -> Sheet {
    let home = Body {
        floor: [720.0, 70.0],
        width: 64.0,
    };
    Sheet::new(home, 1.0, 1.0, 1.0)
}

fn body(x: f64) -> Body {
    Body {
        floor: [x, 200.0],
        width: 32.0,
    }
}

impl Rig {
    fn new() -> Self {
        let windows = Rc::new(Windows::default());
        windows.windows.replace(vec![facts(HOST, 0)]);
        windows.reading.set(Some(Reading::Seen(facts(HOST, 0))));
        let desk = Desk::new(Fake(Rc::clone(&windows)), windows.notices.clone());
        Self {
            windows,
            desk,
            now: now(),
        }
    }

    fn ask(&mut self, ask: Ask) -> Vec<Told> {
        said(self.desk.answer(ask, self.now))
    }

    fn pose(&mut self, body: Body, seat: Option<u64>) -> Vec<Own> {
        let (told, there) = async_channel::unbounded();
        self.ask(Ask::Pose(Pose {
            sheet: sheet(),
            scale: 1.0,
            body,
            seat,
            still: false,
            told,
        }));
        let own = self.windows.own.take();
        let moved = own.iter().any(|own| matches!(own, Own::Place(_)));
        assert_eq!(
            there.try_recv().ok(),
            moved.then_some(true),
            "the view hears of a move that was made, and of no other"
        );
        own
    }

    /// Carries him over `HOST` in the pull 7, with its label on screen, and lets go.
    fn let_go(&mut self) -> (WatchGen, Vec<Told>) {
        assert_eq!(self.pose(body(300.0), None).len(), 1, "in the hand");
        let told = self.ask(Ask::Step(7, PullInput::Move(BAR)));
        let [Told::Pull(PullInput::Move(BAR)), Told::Offer(Some(watch))] = told[..] else {
            panic!("the move, then its offer: {told:?}");
        };
        self.ask(Ask::Shown(watch));
        (watch, self.ask(Ask::Step(7, PullInput::Up(BAR))))
    }

    /// Seats him on `HOST`.
    fn seated(&mut self) -> (WatchGen, Perched) {
        let (watch, told) = self.let_go();
        let [Told::Pull(PullInput::Landed(seat))] = told[..] else {
            panic!("he landed: {told:?}");
        };
        assert_eq!(seat.body, body(500.0));
        assert_eq!(self.windows.own.take(), [Own::Stand(Some(HOST))]);
        (watch, seat)
    }

    /// His host changes and reads as `reading`: what the pump hears.
    fn changed(&mut self, watch: WatchGen, reading: Option<Reading>) -> Vec<Told> {
        self.windows.reading.set(reading);
        self.windows.notices.tell(watch, HostChange::Moved);
        said(self.desk.look(self.now))
    }
}

fn said(told: [Option<NativeEvent>; 2]) -> Vec<Told> {
    let told = told.into_iter().flatten().map(|event| match event {
        NativeEvent::Pull(7, input) => Told::Pull(input),
        NativeEvent::KumoOffer(7, offer) => Told::Offer(offer.map(|offer| offer.watch)),
        NativeEvent::Perched(seat) => Told::Seat(seat),
        NativeEvent::PeekClicked => Told::Typing,
        _ => panic!("only the pull and the seat are told"),
    });
    told.collect()
}

/// Mutations: tell an offer before its move, or on every move; keep the watch of a pull let go; hold
/// back what a still pointer finds.
#[test]
fn the_pump_hears_each_step_then_a_change_of_what_the_label_names() {
    let Rig {
        windows,
        mut desk,
        mut now,
    } = Rig::new();
    let mut ask = |ask| {
        now += Duration::from_millis(60);
        said(desk.answer(ask, now))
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

/// Mutations: tell the release beside the landing; keep a seat his window can't stand on.
#[test]
fn a_release_is_told_once_as_a_landing_only_where_his_window_can_stand() {
    Rig::new().seated();

    let mut rig = Rig::new();
    rig.windows.stuck.set(true);
    let (_, told) = rig.let_go();
    assert_eq!(told, [Told::Pull(PullInput::Up(BAR))], "home");
    assert_eq!(rig.windows.watches.get(), 0);
}

/// Mutations: open typing for a click on a seated Kumo, for a drop, or before the pull is over; keep
/// the watch his few pixels of travel began.
#[test]
fn a_click_on_kumo_in_the_peek_opens_typing_and_one_on_his_seat_doesn_t() {
    let click = Told::Pull(PullInput::Clicked);
    let mut rig = Rig::new();
    assert_eq!(rig.ask(Ask::Step(7, PullInput::Move(BAR))).len(), 2);
    let told = rig.ask(Ask::Step(7, PullInput::Clicked));
    assert_eq!(told, [click, Told::Typing]);
    assert_eq!(rig.windows.watches.get(), 0);

    let mut rig = Rig::new();
    let (_, seat) = rig.seated();
    assert!(rig.desk.perch.lift(7, seat.revision));
    let told = rig.ask(Ask::Step(7, PullInput::Clicked));
    assert!(
        matches!(told[..], [Told::Seat(Some(_)), Told::Pull(_)]),
        "{told:?}"
    );
}

/// Mutation: seat him under a panel that opened while he was in the hand.
#[test]
fn a_drop_with_the_panel_open_sends_him_home() {
    let mut rig = Rig::new();
    assert_eq!(rig.ask(Ask::Dock([false, true])), []);
    let (_, told) = rig.let_go();
    assert_eq!(told, [Told::Pull(PullInput::Up(BAR))]);
    assert_eq!(rig.windows.watches.get(), 0);
}

/// Mutations: ask as the label shows, or where he can't stand; ask for another seat's revision.
#[test]
fn the_app_he_lands_on_is_looked_up_for_that_seat() {
    let mut rig = Rig::new();
    let (_, seat) = rig.seated();
    assert_eq!(rig.desk.unnamed, Some((HOST, seat.revision)));

    let mut rig = Rig::new();
    rig.windows.stuck.set(true);
    rig.let_go();
    assert_eq!(rig.desk.unnamed, None);
}

/// Mutations: leave his window to the pump; skip the stacking; follow a pose worked out before the
/// host moved, even back to the same place.
#[test]
fn his_window_goes_with_his_host_and_no_late_pose_takes_it_back() {
    let mut rig = Rig::new();
    let (watch, first) = rig.seated();
    assert_eq!(rig.pose(body(400.0), None), [], "from before he landed");
    let settling = sheet().frame(body(480.0));
    let pose = rig.pose(body(480.0), Some(first.revision));
    assert_eq!(pose, [Own::Place(settling)]);

    let mut last = first.revision;
    for (shift, x) in [(50, 550.0), (0, 500.0)] {
        let told = rig.changed(watch, Some(Reading::Seen(facts(HOST, shift))));
        let [Told::Seat(Some(seat))] = told[..] else {
            panic!("the pump hears where he is: {told:?}");
        };
        assert_eq!(seat.body, body(x));
        assert!(seat.revision > last);
        let moved = [Own::Place(sheet().frame(body(x))), Own::Stand(Some(HOST))];
        assert_eq!(rig.windows.own.take(), moved);
        assert_eq!(rig.pose(body(480.0), Some(last)), [], "a late one");
        last = seat.revision;
    }

    assert_eq!(rig.changed(watch, Some(Reading::Seen(facts(HOST, 0)))), []);
    assert_eq!(rig.windows.own.take(), [Own::Stand(Some(HOST))], "raised");
}

/// Mutations: show him over whatever covers his host; leave him hidden, or low among other
/// windows, on the way home.
#[test]
fn he_hides_with_his_host_and_flies_home_above_everything() {
    let mut rig = Rig::new();
    let (watch, seat) = rig.seated();
    assert_eq!(rig.changed(watch, Some(Reading::Covered)), []);
    assert_eq!(rig.windows.own.take(), [Own::Hide]);
    assert_eq!(rig.pose(body(500.0), Some(seat.revision)), []);
    let told = rig.changed(watch, Some(Reading::Seen(facts(HOST, 0))));
    assert!(matches!(told[..], [Told::Seat(Some(_))]), "{told:?}");
    let shown = Own::Place(sheet().frame(body(500.0)));
    assert_eq!(rig.windows.own.take(), [shown, Own::Stand(Some(HOST))]);

    rig.changed(watch, Some(Reading::Covered));
    rig.windows.own.take();
    assert_eq!(rig.changed(watch, None), [Told::Seat(None)]);
    let flying = Own::Place(sheet().frame(body(480.0)));
    assert_eq!(rig.pose(body(480.0), None), [Own::Stand(None), flying]);
    assert_eq!(rig.pose(body(480.0), None), [flying], "raised once");
}

/// Mutations: leave him hidden once a capture is over, seated or on the way home, or low when the
/// system wouldn't raise him then; show him while his host is covered.
#[test]
fn he_stands_where_he_belongs_once_a_capture_is_over() {
    let mut rig = Rig::new();
    let (watch, _) = rig.seated();
    assert_eq!(rig.ask(Ask::Uncovered), []);
    assert_eq!(rig.windows.own.take(), [Own::Stand(Some(HOST))]);

    rig.changed(watch, Some(Reading::Covered));
    rig.windows.own.take();
    assert_eq!(rig.ask(Ask::Uncovered), []);
    assert_eq!(rig.windows.own.take(), [], "hidden with his host");

    assert_eq!(rig.changed(watch, None), [Told::Seat(None)]);
    let flying = Own::Place(sheet().frame(body(480.0)));
    assert_eq!(rig.pose(body(480.0), None), [Own::Stand(None), flying]);
    rig.windows.stuck.set(true);
    assert_eq!(rig.ask(Ask::Uncovered), []);
    assert_eq!(rig.windows.own.take(), [Own::Stand(None)]);
    rig.windows.stuck.set(false);
    assert_eq!(rig.pose(body(480.0), None), [Own::Stand(None), flying]);
    assert_eq!(rig.pose(body(480.0), None), [flying], "raised once");
}

/// Mutations: end the seat at the first refusal; leave him showing where the host was.
#[test]
fn a_host_that_slides_away_as_he_follows_keeps_his_seat() {
    let mut rig = Rig::new();
    let (watch, _) = rig.seated();
    rig.windows.slides.set(true);
    let moved = Some(Reading::Seen(facts(HOST, 50)));
    assert_eq!(rig.changed(watch, moved), []);
    assert_eq!(rig.windows.own.take().last(), Some(&Own::Hide));
    assert_eq!(rig.windows.watches.get(), 1);
    let back = rig.changed(watch, moved);
    assert!(matches!(back[..], [Told::Seat(Some(seat))] if seat.body == body(550.0)));
}

/// Mutations: keep him on a host he can't be put above; send him home for the peek he left open;
/// keep him when the dock opens.
#[test]
fn a_refused_place_and_an_opening_dock_send_him_home() {
    let mut rig = Rig::new();
    let (watch, _) = rig.seated();
    rig.windows.stuck.set(true);
    let raised = Some(Reading::Seen(facts(HOST, 0)));
    assert_eq!(rig.changed(watch, raised), [Told::Seat(None)]);
    assert_eq!(rig.windows.watches.get(), 0);

    for opened in [[true, false], [false, true]] {
        let mut rig = Rig::new();
        assert_eq!(rig.ask(Ask::Dock([true, false])), []);
        rig.seated();
        assert_eq!(rig.ask(Ask::Dock([true, false])), [], "still open");
        assert_eq!(rig.ask(Ask::Dock([false; 2])), []);
        assert_eq!(rig.ask(Ask::Dock(opened)), [Told::Seat(None)]);
        assert_eq!(rig.windows.watches.get(), 0);
    }
}

/// Mutations: say he is where his window didn't go; end the seat at the first refused move; put him
/// above his host where the host was.
#[test]
fn a_move_the_system_refuses_is_made_again_or_ends_the_seat() {
    let there = Own::Place(sheet().frame(body(550.0)));
    let moved = Some(Reading::Seen(facts(HOST, 50)));
    let mut rig = Rig::new();
    let (watch, _) = rig.seated();
    rig.windows.unmoved.set(1);
    let told = rig.changed(watch, moved);
    assert!(matches!(told[..], [Told::Seat(Some(seat))] if seat.body == body(550.0)));
    let own = rig.windows.own.take();
    assert_eq!(own, [there, there, Own::Stand(Some(HOST))]);

    let mut rig = Rig::new();
    let (watch, _) = rig.seated();
    rig.windows.unmoved.set(u32::MAX);
    assert_eq!(rig.changed(watch, moved), [Told::Seat(None)]);
    assert_eq!(rig.windows.own.take(), [there, there], "shown nowhere else");
    assert_eq!(rig.windows.watches.get(), 0);
}

/// Mutation: leave him where the last pose that worked took him.
#[test]
fn a_refused_pose_on_the_way_to_his_seat_takes_him_there_or_home() {
    for (refused, seated) in [(1, true), (u32::MAX, false)] {
        for x in [480.0, 500.0] {
            let mut rig = Rig::new();
            let (_, seat) = rig.seated();
            rig.windows.unmoved.set(refused);
            let (told, there) = async_channel::unbounded();
            let heard = rig.ask(Ask::Pose(Pose {
                sheet: sheet(),
                scale: 1.0,
                body: body(x),
                seat: Some(seat.revision),
                still: false,
                told,
            }));
            assert_eq!(there.try_recv(), Ok(false));
            assert_eq!(heard, [Told::Seat(seated.then_some(seat))]);
            assert_eq!(rig.windows.watches.get(), usize::from(seated));
            let last = if seated {
                Own::Stand(Some(HOST))
            } else {
                Own::Place(sheet().frame(body(500.0)))
            };
            assert_eq!(rig.windows.own.take().last(), Some(&last));
        }
    }
}

/// Mutations: follow the host in units his window doesn't have; end the seat for the scale it has.
#[test]
fn a_dock_of_another_scale_ends_the_seat() {
    let mut rig = Rig::new();
    assert_eq!(rig.ask(Ask::Scale(2.0)), [], "nobody sits");
    rig.seated();
    assert_eq!(rig.ask(Ask::Scale(1.0)), []);
    assert_eq!(rig.ask(Ask::Scale(2.0)), [Told::Seat(None)]);
    assert_eq!(rig.windows.watches.get(), 0);
}

/// Mutations: lift him for a press made before his host moved; keep following his host in the hand;
/// settle him under other windows, or by hand; give back a seat whose window went; forget a dock
/// that opened meanwhile; keep the seat after a miss; end the pull before its seat is told.
#[test]
fn a_pull_off_his_seat_gives_it_back_or_ends_it_before_the_pull_is_told() {
    let lifted = || {
        let mut rig = Rig::new();
        let (watch, seat) = rig.seated();
        assert!(!rig.desk.perch.lift(7, seat.revision - 1), "an older press");
        assert!(rig.desk.perch.lift(7, seat.revision));
        assert!(!rig.desk.perch.lift(8, seat.revision + 1), "in the hand");
        let held = sheet().frame(body(400.0));
        let pose = rig.pose(body(400.0), None);
        assert_eq!(pose, [Own::Stand(None), Own::Place(held)], "above all");
        let moved = Some(Reading::Seen(facts(HOST, 50)));
        assert_eq!(rig.changed(watch, moved), [], "he is in the hand");
        assert_eq!(rig.windows.own.take(), []);
        (rig, watch, seat)
    };
    let escaped = Told::Pull(PullInput::Escaped);
    let gone = || vec![Told::Seat(None), Told::Pull(PullInput::Escaped)];

    let (mut rig, _, first) = lifted();
    let told = rig.ask(Ask::Step(7, PullInput::Escaped));
    let [Told::Seat(Some(seat)), Told::Pull(PullInput::Escaped)] = told[..] else {
        panic!("his seat, then the end: {told:?}");
    };
    assert_eq!(seat.body, body(550.0), "where it is now");
    assert!(seat.revision > first.revision);
    assert_eq!(rig.windows.own.take(), [Own::Stand(Some(HOST))]);
    let settling = Own::Place(sheet().frame(body(560.0)));
    assert_eq!(rig.pose(body(560.0), Some(seat.revision)), [settling]);

    let (mut rig, _, _) = lifted();
    let told = rig.ask(Ask::Step(7, PullInput::Clicked));
    let [Told::Seat(Some(_)), Told::Pull(PullInput::Clicked)] = told[..] else {
        panic!("a click leaves him seated: {told:?}");
    };

    // A click let go before its grant never took him, and one let go inside the grant did.
    let aborted = Told::Pull(PullInput::Aborted);
    let mut rig = Rig::new();
    let (_, seat) = rig.seated();
    assert_eq!(rig.ask(Ask::Step(7, PullInput::Aborted)), [aborted]);
    assert_eq!(rig.desk.perch.body(), Some(seat.body), "he never left");
    assert!(rig.desk.perch.lift(8, seat.revision));
    let (mut rig, _, _) = lifted();
    let told = rig.ask(Ask::Step(7, PullInput::Aborted));
    assert!(
        matches!(
            told[..],
            [Told::Seat(Some(_)), Told::Pull(PullInput::Aborted)]
        ),
        "{told:?}"
    );

    let (mut rig, watch, _) = lifted();
    assert_eq!(rig.changed(watch, Some(Reading::Covered)), []);
    assert_eq!(rig.ask(Ask::Step(7, PullInput::Escaped)), [escaped]);
    assert_eq!(rig.windows.own.take(), [Own::Hide], "with his host");
    let back = rig.changed(watch, Some(Reading::Seen(facts(HOST, 0))));
    assert!(matches!(back[..], [Told::Seat(Some(_))]), "{back:?}");

    let (mut rig, watch, _) = lifted();
    assert_eq!(rig.changed(watch, None), []);
    assert_eq!(rig.ask(Ask::Step(7, PullInput::Escaped)), gone());
    assert_eq!(rig.windows.watches.get(), 0);

    let (mut rig, _, _) = lifted();
    assert_eq!(rig.ask(Ask::Dock([true, false])), []);
    assert_eq!(rig.ask(Ask::Step(7, PullInput::Escaped)), gone());

    let (mut rig, _, _) = lifted();
    assert_eq!(rig.ask(Ask::Scale(2.0)), [Told::Seat(None)]);
    assert_eq!(rig.ask(Ask::Step(7, PullInput::Escaped)), gone());

    let (mut rig, _, _) = lifted();
    rig.windows.windows.take();
    let up = PullInput::Up(AWAY);
    let told = rig.ask(Ask::Step(7, up));
    assert_eq!(told, [Told::Seat(None), Told::Pull(up)], "a miss");
    assert_eq!(rig.windows.watches.get(), 0);
}

/// The pose that has him at rest waits for its frame. Mutations: serve it with whatever is asked
/// meanwhile; let a press take him before a dock that opened meanwhile has ended the seat; hold back
/// a dock or a window's notice with no pose waiting, or a moving pose.
#[test]
fn what_is_asked_while_his_still_pose_waits_for_its_frame_waits_behind_it() {
    let landed = || {
        let mut rig = Rig::new();
        let (watch, perched) = rig.seated();
        (rig.windows, Seat::new(rig.desk), watch, perched)
    };
    let pose = |seat: &Seat<Fake>, still, body, revision| {
        let framed = Cell::new(0);
        let pose = Pose {
            sheet: sheet(),
            scale: 1.0,
            body,
            seat: Some(revision),
            still,
            told: async_channel::unbounded().0,
        };
        seat.pose(pose, || framed.set(framed.get() + 1));
        framed.get()
    };

    let (windows, seat, watch, perched) = landed();
    let revision = perched.revision;
    assert_eq!(pose(&seat, false, body(480.0), revision), 0);
    assert_eq!(windows.own.take().len(), 1, "moved at once");
    assert_eq!(pose(&seat, true, perched.body, revision), 1);
    seat.ask(Ask::Shown(watch));
    seat.heard(&windows.notices, watch, HostChange::Moved);
    assert_eq!((windows.own.take(), windows.grip.get()), (vec![], None));
    seat.framed();
    assert_eq!(windows.grip.get(), Some((HOST, perched)));
    assert!(seat.lift(7, revision));

    let (windows, seat, _, perched) = landed();
    pose(&seat, true, perched.body, perched.revision);
    seat.ask(Ask::Dock([true, false]));
    assert!(!seat.lift(7, perched.revision), "the dock opened first");
    seat.framed();
    assert_eq!((windows.watches.get(), windows.grip.get()), (0, None));

    let (windows, seat, _, perched) = landed();
    seat.ask(Ask::Dock([true, false]));
    assert_eq!(windows.watches.get(), 0, "at once");
    assert!(!seat.lift(7, perched.revision));

    let (windows, seat, watch, _) = landed();
    windows.reading.set(None);
    seat.heard(&windows.notices, watch, HostChange::Gone);
    assert_eq!(windows.watches.get(), 0, "a window's end, at once too");
}

/// Mutations: let a press take him as he settles; leave the grip on him in the hand, hidden, on the
/// way home, or once a pull ended before the view moved him; count him raised, or the grip gone, when that failed; grip him as he sat before; keep a seat whose window the grip has under its host's.
#[test]
fn a_press_can_take_him_only_as_he_sits_still_where_he_is() {
    let mut rig = Rig::new();
    let (watch, seat) = rig.seated();
    let grip = |rig: &Rig| rig.windows.grip.get();
    assert_eq!(grip(&rig), None, "landed, not there yet");
    rig.pose(body(480.0), Some(seat.revision));
    assert_eq!(grip(&rig), None, "settling");
    rig.pose(seat.body, Some(seat.revision));
    assert_eq!(grip(&rig), Some((HOST, seat)));

    let told = rig.changed(watch, Some(Reading::Seen(facts(HOST, 50))));
    let [Told::Seat(Some(moved))] = told[..] else {
        panic!("the pump hears where he is: {told:?}");
    };
    assert_eq!(grip(&rig), Some((HOST, moved)));
    rig.windows.clings.set(true);
    rig.changed(watch, Some(Reading::Covered));
    assert!(!rig.windows.clings.get(), "asked at once");
    assert!(grip(&rig).is_some(), "the system kept it");
    rig.ask(Ask::Still);
    assert_eq!(grip(&rig), None, "hidden");
    assert_eq!(rig.ask(Ask::Uncovered), []);
    assert_eq!(grip(&rig), None, "still hidden");
    rig.changed(watch, Some(Reading::Seen(facts(HOST, 50))));
    let (_, seat) = grip(&rig).expect("back");

    assert!(rig.desk.perch.lift(7, seat.revision));
    assert!(grip(&rig).is_some(), "until its own press is held");
    rig.ask(Ask::Step(7, PullInput::Move(BAR)));
    assert_eq!(grip(&rig), None, "in the hand");
    rig.pose(body(600.0), None);
    rig.ask(Ask::Step(7, PullInput::Escaped));
    assert_eq!(grip(&rig), None, "not back yet");
    let revision = rig.desk.perch.revision();
    rig.pose(seat.body, Some(revision));
    assert!(grip(&rig).is_some());
    rig.windows.grip.set(None);
    assert_eq!(rig.ask(Ask::Uncovered), []);
    assert!(grip(&rig).is_some(), "once a capture is over");
    rig.ask(Ask::Dock([true, false]));
    assert_eq!(grip(&rig), None, "on the way home");

    let mut rig = Rig::new();
    let (_, seat) = rig.seated();
    assert!(rig.desk.perch.lift(7, seat.revision));
    rig.windows.stuck.set(true);
    let raises = |rig: &mut Rig| {
        rig.ask(Ask::Step(7, PullInput::Move(BAR)));
        rig.windows.own.take()
    };
    assert_eq!(raises(&mut rig), [Own::Stand(None)], "with no pose yet");
    rig.windows.stuck.set(false);
    assert_eq!(raises(&mut rig), [Own::Stand(None)], "tried again");
    assert_eq!(raises(&mut rig), [], "above every window");

    for ending in [PullInput::Up(AWAY), PullInput::Escaped, PullInput::Lost] {
        let mut rig = Rig::new();
        let (watch, seat) = rig.seated();
        rig.pose(seat.body, Some(seat.revision));
        assert!(rig.desk.perch.lift(7, seat.revision));
        rig.windows.windows.take();
        rig.windows.reading.set(None);
        rig.windows.notices.tell(watch, HostChange::Gone);
        rig.ask(Ask::Step(7, ending));
        assert_eq!(grip(&rig), None, "over with no pose: {ending:?}");
    }

    let mut rig = Rig::new();
    let (_, seat) = rig.seated();
    rig.windows.buried.set(true);
    let own = rig.pose(seat.body, Some(seat.revision));
    assert_eq!(
        own.last(),
        Some(&Own::Stand(Some(HOST))),
        "put back: {own:?}"
    );
    assert!(grip(&rig).is_some());

    let mut rig = Rig::new();
    let (watch, _) = rig.seated();
    rig.windows.buried.set(true);
    let told = rig.changed(watch, Some(Reading::Seen(facts(HOST, 50))));
    assert!(matches!(told[..], [Told::Seat(Some(seat))] if seat.body == body(550.0)));
    let again = [
        Own::Place(sheet().frame(body(550.0))),
        Own::Stand(Some(HOST)),
    ];
    assert_eq!(
        rig.windows.own.take(),
        [again, again].concat(),
        "looked at again"
    );
    assert!(grip(&rig).is_some());
}
