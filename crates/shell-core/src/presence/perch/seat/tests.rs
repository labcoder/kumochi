use super::super::target_fixtures::{HOST, OTHER, facts, watch};
use super::{Answer, Reading, Seat, seat_target};
use crate::platform::host::{Facts, HostChange, HostFacts, HostId, PhysicalRect};
use crate::presence::kumo::Body;

fn at(x: f64, floor: f64, width: f64) -> Body {
    Body {
        floor: [x, floor],
        width,
    }
}

/// Kumo on `facts(HOST, 0)`: on the middle of its top edge.
const SEATED: Body = Body {
    floor: [500.0, 200.0],
    width: 32.0,
};

fn seated() -> Seat {
    Seat::new(HOST, watch(1), SEATED)
}

fn moved(seat: &mut Seat, reading: impl Into<Option<Reading>>) -> Answer {
    let reading = reading.into();
    seat.host_changed(watch(1), HostChange::Moved);
    seat.look(|id| {
        assert_eq!(id, HOST, "only his own window is read");
        reading
    })
}

fn unread(_: HostId) -> Option<Reading> {
    panic!("nothing to read")
}

fn changed(change: impl FnOnce(&mut Facts)) -> HostFacts {
    let mut read = facts(HOST, 0);
    change(&mut read.caption);
    read
}

fn seen(change: impl FnOnce(&mut Facts)) -> Reading {
    Reading::Seen(changed(change))
}

/// Mutations: read without a change; drop the last body, so every read moves him.
#[test]
fn he_moves_with_his_window_and_stays_while_it_does() {
    let mut seat = seated();
    assert_eq!(seat.look(unread), Answer::Stay);
    assert_eq!(moved(&mut seat, seen(|_| ())), Answer::Stay);
    let there = Some(Reading::Seen(facts(HOST, 50)));
    let body = at(550.0, 200.0, 32.0);
    assert_eq!(moved(&mut seat, there), Answer::Move(body));
    assert_eq!(seat.body(), Some(body));
    assert_eq!(seat.look(unread), Answer::Stay);
}

/// Mutations: let the later move clear the ending; read once per change.
#[test]
fn changes_that_arrive_together_get_one_answer_and_a_window_that_went_wins() {
    for order in [
        [HostChange::Moved, HostChange::Gone],
        [HostChange::Gone, HostChange::Moved],
    ] {
        let mut seat = seated();
        for change in order {
            seat.host_changed(watch(1), change);
        }
        assert_eq!(seat.look(unread), Answer::Home, "{order:?}");
        assert_eq!(seat.look(unread), Answer::Home, "it's final");
    }
    let mut seat = seated();
    seat.host_changed(watch(1), HostChange::Moved);
    let there = Some(Reading::Seen(facts(HOST, 50)));
    assert_eq!(
        moved(&mut seat, there),
        Answer::Move(at(550.0, 200.0, 32.0))
    );
    assert_eq!(seat.look(unread), Answer::Stay, "both were answered");
}

/// Mutation: skip the generation check.
#[test]
fn a_stale_generation_changes_nothing() {
    let mut seat = seated();
    seat.host_changed(watch(2), HostChange::Gone);
    seat.host_changed(watch(2), HostChange::Moved);
    assert_eq!(seat.look(unread), Answer::Stay);
}

#[test]
fn covered_he_keeps_his_seat_and_shows_again_where_the_window_is_now() {
    let mut seat = seated();
    assert_eq!(moved(&mut seat, Some(Reading::Covered)), Answer::Covered);
    assert_eq!(seat.body(), None);
    assert_eq!(moved(&mut seat, Some(Reading::Covered)), Answer::Stay);
    assert_eq!(moved(&mut seat, seen(|_| ())), Answer::Move(SEATED));
}

/// Mutation: trust a read of a reused handle.
#[test]
fn a_window_that_can_t_be_read_or_isn_t_his_sends_him_home() {
    let other = Some(Reading::Seen(facts(OTHER, 0)));
    for reading in [None, other] {
        let mut seat = seated();
        assert_eq!(moved(&mut seat, reading), Answer::Home);
        assert_eq!(moved(&mut seat, seen(|_| ())), Answer::Home, "for good");
    }
}

#[test]
fn the_dock_opening_calls_him_home_even_while_covered() {
    let mut seat = seated();
    seat.call_home();
    assert_eq!(seat.look(unread), Answer::Home);
    let mut seat = seated();
    moved(&mut seat, Some(Reading::Covered));
    seat.call_home();
    assert_eq!(moved(&mut seat, seen(|_| ())), Answer::Home);
}

/// A window at the top of the screen leaves no room above, so he stands inside its title bar, on
/// its bottom edge. Mutation: stand on the top edge whatever the room.
#[test]
fn maximized_he_stands_in_the_title_bar_and_full_screen_he_goes_home() {
    let screen = PhysicalRect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    let maximized = |facts: &mut Facts| {
        facts.frame = screen;
        facts.bounds = screen;
    };
    let mut seat = seated();
    assert_eq!(
        moved(&mut seat, seen(maximized)),
        Answer::Move(at(960.0, 31.0, 32.0))
    );
    let full = |facts: &mut Facts| {
        maximized(facts);
        facts.captioned = false;
        facts.frame.bottom = 1080;
    };
    assert_eq!(moved(&mut seat, seen(full)), Answer::Home);
}

/// The same window on a display at 150%, left of the first. Mutation: keep the first scale.
#[test]
fn a_display_with_another_scale_resizes_him() {
    let frame = PhysicalRect {
        left: -2000,
        top: 300,
        right: -800,
        bottom: 1200,
    };
    let mut seat = seated();
    let there = seen(|facts| {
        facts.frame = frame;
        facts.bounds = frame;
        facts.work_area = PhysicalRect {
            left: -2560,
            top: 0,
            right: 0,
            bottom: 1392,
        };
        facts.layout_dpi = 144;
        facts.monitor_dpi = 144;
    });
    assert_eq!(
        moved(&mut seat, there),
        Answer::Move(at(-1400.0, 300.0, 48.0))
    );
}

/// The buttons at the right take 108 of the window's points; he needs 41.28 beside them.
#[test]
fn a_window_narrowed_past_him_sends_him_home() {
    let wide = |width| {
        move |facts: &mut Facts| {
            facts.frame.right = facts.frame.left + width;
            facts.bounds = facts.frame;
        }
    };
    let mut seat = seated();
    let Answer::Move(body) = moved(&mut seat, seen(wide(150))) else {
        panic!("42 points beside the buttons hold him");
    };
    assert!((body.floor[0] - 121.36).abs() < 1e-9, "{body:?}");
    assert_eq!(moved(&mut seat, seen(wide(149))), Answer::Home);
}

/// Only its foot is off the screen, so nothing he needs is cut off. Mutation: hide him whenever
/// the window reaches past the screen.
#[test]
fn a_narrow_window_past_the_screen_s_foot_still_sends_him_home() {
    let narrow = |facts: &mut Facts| {
        facts.frame.right = facts.frame.left + 149;
        facts.frame.bottom = 1100;
        facts.bounds = facts.frame;
    };
    assert_eq!(moved(&mut seated(), seen(narrow)), Answer::Home);
}

/// With 11 of its 31 points showing, standing on it would put him in the app's own content.
/// Mutation: push him down until his crown fits.
#[test]
fn a_title_bar_cut_by_the_screen_s_top_hides_him_and_takes_no_drop() {
    let cut = |facts: &mut Facts| {
        facts.frame.top = -20;
        facts.bounds = facts.frame;
    };
    assert_eq!(moved(&mut seated(), seen(cut)), Answer::Covered);
    assert!(seat_target(&changed(cut), [400, 5]).is_none());
}

/// The Mac's standard button strip is taller than this window. Mutation: drop a strip that
/// doesn't fit in the frame.
#[test]
fn buttons_taller_than_the_window_still_keep_him_off() {
    let small = changed(|facts| {
        facts.frame = PhysicalRect {
            left: 100,
            top: 200,
            right: 260,
            bottom: 220,
        };
        facts.bounds = facts.frame;
        facts.title_bar = Some(facts.frame);
        facts.buttons = Some(PhysicalRect {
            left: 0,
            top: 0,
            right: 80,
            bottom: 28,
        });
    });
    assert!(seat_target(&small, [110, 210]).is_none(), "on the buttons");
    assert!(seat_target(&small, [200, 210]).is_some());
    let Answer::Move(body) = moved(&mut seated(), Reading::Seen(small)) else {
        panic!("he fits right of the buttons");
    };
    assert!((body.floor[0] - 200.64).abs() < 1e-9, "{body:?}");
}

/// Mutation: send him home whenever he has no place.
#[test]
fn a_title_bar_dragged_off_the_screen_hides_him_until_it_s_back() {
    let mut seat = seated();
    let off = |facts: &mut Facts| {
        facts.frame = PhysicalRect {
            left: 1900,
            top: 200,
            right: 2700,
            bottom: 800,
        };
        facts.bounds = facts.frame;
    };
    assert_eq!(moved(&mut seat, seen(off)), Answer::Covered);
    assert_eq!(moved(&mut seat, seen(|_| ())), Answer::Move(SEATED));
}

/// Mac buttons sit at the left, and a window under the menu bar has no room above.
#[test]
fn left_hand_buttons_push_him_right_only_when_they_must() {
    let narrow = |top: i32| {
        move |facts: &mut Facts| {
            facts.frame = PhysicalRect {
                left: 100,
                top,
                right: 230,
                bottom: 600,
            };
            facts.bounds = facts.frame;
            facts.work_area.top = 25;
            facts.title_bar = Some(PhysicalRect {
                bottom: top + 28,
                ..facts.frame
            });
            facts.buttons = Some(PhysicalRect {
                left: 8,
                top: 7,
                right: 68,
                bottom: 21,
            });
        }
    };
    for (top, floor) in [(25, 53.0), (300, 300.0)] {
        let mut seat = seated();
        let Answer::Move(body) = moved(&mut seat, seen(narrow(top))) else {
            panic!("he fits beside the buttons");
        };
        assert!((body.floor[0] - 188.64).abs() < 1e-9, "{body:?}");
        assert!((body.floor[1] - floor).abs() < 1e-9, "{body:?}");
    }
}

/// Mutation: offer every caption.
#[test]
fn only_a_window_he_can_stand_on_is_offered() {
    let offered = |facts: &HostFacts, point| seat_target(facts, point).map(|target| target.id);
    let plain = facts(HOST, 0);
    assert_eq!(offered(&plain, [400, 210]), Some(HOST));
    assert_eq!(offered(&plain, [400, 500]), None, "below its title bar");
    assert_eq!(offered(&plain, [850, 210]), None, "on its buttons");
    let narrow = changed(|facts| {
        facts.frame.right = facts.frame.left + 149;
        facts.bounds = facts.frame;
    });
    assert_eq!(offered(&narrow, [110, 210]), None);
}

/// A Mac window across two displays, whose reported title bar isn't cut to the one it is on.
/// Mutation: offer all of its title bar.
#[test]
fn a_window_across_two_displays_is_offered_only_on_its_own() {
    let across = changed(|facts| {
        facts.frame = PhysicalRect {
            left: 1500,
            top: 200,
            right: 2700,
            bottom: 900,
        };
        facts.bounds = facts.frame;
        facts.work_area = PhysicalRect {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1080,
        };
        facts.title_bar = Some(PhysicalRect {
            bottom: 228,
            ..facts.frame
        });
        facts.buttons = Some(PhysicalRect {
            left: 8,
            top: 7,
            right: 68,
            bottom: 21,
        });
    });
    for (x, offered) in [(1700, false), (1919, false), (1920, true), (2200, true)] {
        assert_eq!(seat_target(&across, [x, 210]).is_some(), offered, "{x}");
    }
}
