use std::time::{Duration, Instant};

use super::*;

const SETTINGS: Area = Area {
    x: 500.0,
    y: 200.0,
    width: 715.0,
    height: 600.0,
};
const MOVED: Area = Area {
    x: 560.0,
    y: 240.0,
    width: 715.0,
    height: 600.0,
};

fn window(id: u32, bounds: Area) -> Window {
    Window {
        id,
        layer: 0,
        bounds,
        on_screen: true,
    }
}

fn ms(start: Instant, after: u64) -> Instant {
    start + Duration::from_millis(after)
}

/// Following window 7, found at `start` and shown once settled, at `start` + 132 ms.
fn shown(start: Instant) -> Follow {
    let mut follow = Follow::new(start);
    assert_eq!(follow.scanned(start, Some(&[window(7, SETTINGS)])), None);
    for after in [33, 66, 99] {
        assert_eq!(
            follow.looked(ms(start, after), Some(&[window(7, SETTINGS)])),
            None
        );
    }
    assert_eq!(
        follow.looked(ms(start, 132), Some(&[window(7, SETTINGS)])),
        Some(Told::Anchor(Some(SETTINGS)))
    );
    follow
}

/// Mutations: take the first window, or a window at another layer or ordered out.
#[test]
fn the_window_is_the_largest_ordered_in_one_at_the_normal_layer() {
    let start = Instant::now();
    let mut follow = Follow::new(start);
    assert_eq!(follow.next(), Some((start, Look::Scan)));
    // Beside the window: one lying over it hides the helper, which has its own test.
    let small = Area {
        x: 100.0,
        width: 200.0,
        height: 100.0,
        ..SETTINGS
    };
    let huge = Area {
        width: 1700.0,
        height: 1000.0,
        ..SETTINGS
    };
    let windows = [
        window(1, small),
        window(2, SETTINGS),
        Window {
            layer: 3,
            ..window(3, huge)
        },
        Window {
            on_screen: false,
            ..window(4, huge)
        },
    ];
    assert_eq!(follow.scanned(start, Some(&windows)), None);
    assert_eq!(follow.next(), Some((ms(start, 33), Look::Window(2))));
}

/// Mutations: show before the frame settles, tell an unchanged frame again, or keep looking
/// quickly once it's still.
#[test]
fn the_helper_shows_once_the_frame_is_still_and_looks_slow_down_after_it() {
    let start = Instant::now();
    let mut follow = shown(start);
    assert_eq!(follow.next(), Some((ms(start, 165), Look::Window(7))));
    assert_eq!(
        follow.looked(ms(start, 165), Some(&[window(7, SETTINGS)])),
        None
    );
    assert_eq!(
        follow.looked(ms(start, 300), Some(&[window(7, SETTINGS)])),
        None
    );
    assert_eq!(follow.next(), Some((ms(start, 500), Look::Window(7))));
}

/// Mutations: wait to settle again after a move, or keep the slow rate while moving.
#[test]
fn a_moving_window_is_told_at_each_change_and_looked_at_quickly() {
    let start = Instant::now();
    let mut follow = shown(start);
    follow.looked(ms(start, 400), Some(&[window(7, SETTINGS)]));
    assert_eq!(
        follow.looked(ms(start, 600), Some(&[window(7, MOVED)])),
        Some(Told::Anchor(Some(MOVED)))
    );
    assert_eq!(follow.next(), Some((ms(start, 633), Look::Window(7))));
    assert_eq!(
        follow.looked(ms(start, 633), Some(&[window(7, MOVED)])),
        None
    );
    assert_eq!(
        follow.looked(ms(start, 900), Some(&[window(7, MOVED)])),
        None
    );
    assert_eq!(follow.next(), Some((ms(start, 1100), Look::Window(7))));
}

/// Mutations: scan without a bound, or a scan short of it.
#[test]
fn finding_stops_after_thirty_scans_a_tenth_of_a_second_apart() {
    let start = Instant::now();
    let mut follow = Follow::new(start);
    for scan in 0..29_u64 {
        let now = ms(start, scan * 100);
        let list: Option<&[Window]> = if scan % 2 == 0 { None } else { Some(&[]) };
        assert_eq!(follow.scanned(now, list), None);
        assert_eq!(
            follow.next(),
            Some((ms(start, scan * 100 + 100), Look::Scan))
        );
    }
    assert_eq!(follow.scanned(ms(start, 2900), None), None);
    assert_eq!(follow.next(), None);
    assert_eq!(follow.front(ms(start, 3000)), None);
    assert_eq!(follow.next(), None, "abandoned stays quiet");
}

/// A red-button close leaves System Settings running and its window unlisted. Mutations: end on
/// the first miss, scan for a replacement forever, or tell Gone twice.
#[test]
fn a_lost_window_is_replaced_within_three_scans_or_gone_once() {
    let start = Instant::now();
    let mut follow = shown(start);
    assert_eq!(
        follow.looked(ms(start, 200), None),
        Some(Told::Anchor(None))
    );
    assert_eq!(follow.next(), Some((ms(start, 200), Look::Scan)));
    assert_eq!(follow.scanned(ms(start, 200), Some(&[])), None);
    assert_eq!(follow.next(), Some((ms(start, 700), Look::Scan)));
    assert_eq!(follow.scanned(ms(start, 700), None), None);
    assert_eq!(follow.scanned(ms(start, 1200), Some(&[])), Some(Told::Gone));
    assert_eq!(follow.next(), None);
    assert_eq!(
        follow.scanned(ms(start, 1300), Some(&[window(9, SETTINGS)])),
        None
    );
    assert_eq!(follow.front(ms(start, 1400)), None);
}

/// Mutation: keep following the old id.
#[test]
fn a_replacement_window_is_followed_by_its_own_id() {
    let start = Instant::now();
    let mut follow = shown(start);
    follow.looked(
        ms(start, 200),
        Some(&[Window {
            id: 8,
            ..window(7, SETTINGS)
        }]),
    );
    assert_eq!(follow.next(), Some((ms(start, 200), Look::Scan)));
    assert_eq!(
        follow.scanned(ms(start, 200), Some(&[window(9, MOVED)])),
        None
    );
    assert_eq!(follow.next(), Some((ms(start, 233), Look::Window(9))));
    assert_eq!(
        follow.looked(ms(start, 320), Some(&[window(9, MOVED)])),
        Some(Told::Anchor(Some(MOVED)))
    );
}

/// Mutations: keep polling while the window is ordered out or the app is behind, or show again
/// without a fresh, settled look. Behind, the window is looked at once more, and no more.
#[test]
fn ordered_out_or_behind_hides_stops_looking_and_settles_again_on_return() {
    let start = Instant::now();
    let mut follow = shown(start);
    let minimized = Window {
        on_screen: false,
        ..window(7, SETTINGS)
    };
    assert_eq!(
        follow.looked(ms(start, 200), Some(&[minimized])),
        Some(Told::Anchor(None))
    );
    assert_eq!(follow.next(), None);
    assert_eq!(follow.front(ms(start, 1000)), None);
    assert_eq!(follow.next(), Some((ms(start, 1000), Look::Window(7))));
    assert_eq!(
        follow.looked(ms(start, 1000), Some(&[window(7, SETTINGS)])),
        None
    );
    assert_eq!(
        follow.looked(ms(start, 1120), Some(&[window(7, SETTINGS)])),
        Some(Told::Anchor(Some(SETTINGS)))
    );
    assert_eq!(follow.behind(ms(start, 1200)), Some(Told::Anchor(None)));
    assert_eq!(follow.next(), Some((ms(start, 1200), Look::Window(7))));
    assert_eq!(
        follow.looked(ms(start, 1200), Some(&[window(7, SETTINGS)])),
        None
    );
    assert_eq!(follow.next(), None);
    assert_eq!(follow.behind(ms(start, 1300)), None, "told once");
}

/// NaN bounds used to keep a follow looking 30 times a second forever. Mutations: pick a window
/// whose bounds aren't numbers, or keep tracking one.
#[test]
fn a_window_whose_bounds_arent_numbers_is_never_followed() {
    let start = Instant::now();
    let broken = window(
        7,
        Area {
            x: f32::NAN,
            ..SETTINGS
        },
    );
    let mut finding = Follow::new(start);
    assert_eq!(finding.scanned(start, Some(&[broken])), None);
    assert_eq!(finding.next(), Some((ms(start, 100), Look::Scan)));
    let mut follow = shown(start);
    assert_eq!(
        follow.looked(ms(start, 200), Some(&[broken])),
        Some(Told::Anchor(None))
    );
    assert_eq!(follow.next(), Some((ms(start, 200), Look::Scan)));
    for after in [200, 700] {
        assert_eq!(follow.scanned(ms(start, after), Some(&[broken])), None);
    }
    assert_eq!(
        follow.scanned(ms(start, 1200), Some(&[broken])),
        Some(Told::Gone)
    );
    assert_eq!(follow.next(), None);
}

/// The grant is read only while the helper shows, at most twice a second, and not once it hides.
/// Mutations: read while hidden; read at every look.
#[test]
fn the_grant_is_due_a_read_twice_a_second_only_while_the_helper_shows() {
    let start = Instant::now();
    let mut follow = Follow::new(start);
    follow.scanned(start, Some(&[window(7, SETTINGS)]));
    assert!(!follow.due(start), "not shown yet");
    let mut follow = shown(start);
    follow.visible(true);
    let due: Vec<u64> = (0..=10)
        .map(|tick| 1000 + tick * 200)
        .filter(|&after| follow.due(ms(start, after)))
        .collect();
    assert_eq!(due, [1000, 1600, 2200, 2800]);
    follow.behind(ms(start, 3000));
    assert!(!follow.due(ms(start, 3600)), "hidden");
}

/// Show System Settings looks again for a window never found, and changes nothing for one whose
/// helper shows. Mutations: never look again; restart a window whose helper shows.
#[test]
fn show_looks_again_for_a_window_never_found() {
    let start = Instant::now();
    let mut follow = Follow::new(start);
    for scan in 0..30 {
        follow.scanned(ms(start, scan * 100), Some(&[]));
    }
    assert_eq!(follow.next(), None, "abandoned");
    assert_eq!(follow.show(ms(start, 5000), true), None);
    assert_eq!(follow.next(), Some((ms(start, 5000), Look::Scan)));
    let mut tracked = shown(start);
    tracked.visible(true);
    let before = tracked.next();
    assert_eq!(tracked.show(ms(start, 5000), true), None);
    assert_eq!(tracked.next(), before);
}

/// Show offers a refused place again: the follow takes the window up afresh and tells the same
/// place once it's still; a place refused again is due no read, and one that shows on the next
/// Show makes the grant due. Mutation: keep what was told across a Show, so a still window's
/// refused place is never offered again.
#[test]
fn show_offers_a_refused_place_again() {
    let start = Instant::now();
    let mut follow = shown(start);
    follow.visible(false);
    for (at, shows) in [(1000, false), (2000, true)] {
        assert_eq!(follow.show(ms(start, at), true), Some(Told::Anchor(None)));
        assert_eq!(
            follow.looked(ms(start, at), Some(&[window(7, SETTINGS)])),
            None
        );
        assert_eq!(
            follow.looked(ms(start, at + 120), Some(&[window(7, SETTINGS)])),
            Some(Told::Anchor(Some(SETTINGS)))
        );
        follow.visible(shows);
        assert_eq!(follow.due(ms(start, at + 130)), shows);
    }
}

/// Show and the workspace's word that System Settings came forward may arrive in either order:
/// the follow is in front once either saw it there, and a later word that another app came
/// forward still hides the helper. Mutations: let Show keep the front it had; drop the word
/// after a Show.
#[test]
fn show_and_the_workspace_agree_on_the_front_in_either_order() {
    for show_first in [true, false] {
        let start = Instant::now();
        let mut follow = shown(start);
        assert_eq!(
            follow.seen(ms(start, 200), false, false),
            Some(Told::Anchor(None))
        );
        if show_first {
            assert_eq!(follow.show(ms(start, 300), true), None);
            assert_eq!(
                follow.looked(ms(start, 300), Some(&[window(7, SETTINGS)])),
                None
            );
            assert_eq!(
                follow.next(),
                Some((ms(start, 333), Look::Window(7))),
                "looking in front before the word"
            );
            assert_eq!(follow.seen(ms(start, 310), true, false), None);
        } else {
            assert_eq!(follow.seen(ms(start, 300), true, false), None);
            assert_eq!(follow.show(ms(start, 310), true), None);
        }
        assert_eq!(
            follow.looked(ms(start, 400), Some(&[window(7, SETTINGS)])),
            None
        );
        assert_eq!(
            follow.looked(ms(start, 520), Some(&[window(7, SETTINGS)])),
            Some(Told::Anchor(Some(SETTINGS))),
            "show first: {show_first}"
        );
        assert_eq!(
            follow.seen(ms(start, 600), false, false),
            Some(Told::Anchor(None))
        );
    }
}

/// The helper may be told where to go and still not show: no room over the window, or its open
/// refused. Only its own word that it shows makes the grant due, and each new place waits for it
/// again. Mutations: read on the anchor alone; keep the helper's word across a move.
#[test]
fn the_grant_is_due_a_read_only_once_the_helper_says_it_shows() {
    let start = Instant::now();
    let mut follow = shown(start);
    assert!(!follow.due(ms(start, 200)), "told, but not shown");
    follow.visible(false);
    assert!(!follow.due(ms(start, 300)), "no room or refused");
    follow.visible(true);
    assert!(follow.due(ms(start, 400)));
    assert_eq!(
        follow.looked(ms(start, 1000), Some(&[window(7, MOVED)])),
        Some(Told::Anchor(Some(MOVED)))
    );
    assert!(!follow.due(ms(start, 1000)), "moved, not shown there yet");
    follow.visible(true);
    assert!(follow.due(ms(start, 1033)));
    follow.behind(ms(start, 1100));
    follow.visible(true);
    assert!(!follow.due(ms(start, 1700)), "nothing to show over");
}

/// With Reduce Motion the helper doesn't move with the window: it hides at the first move and
/// comes back over the window once it's still. Mutation: follow the move as without it.
#[test]
fn with_reduce_motion_the_helper_hides_while_the_window_moves() {
    let start = Instant::now();
    let mut follow = shown(start);
    follow.reduce_motion(true);
    assert_eq!(
        follow.looked(ms(start, 200), Some(&[window(7, SETTINGS)])),
        None
    );
    assert_eq!(
        follow.looked(ms(start, 400), Some(&[window(7, MOVED)])),
        Some(Told::Anchor(None))
    );
    assert_eq!(
        follow.looked(ms(start, 433), Some(&[window(7, MOVED)])),
        None
    );
    assert_eq!(
        follow.looked(ms(start, 520), Some(&[window(7, MOVED)])),
        Some(Told::Anchor(Some(MOVED)))
    );
}

/// Show System Settings brings back a minimized window while System Settings stays in front, with
/// no workspace notice: the follow looks again at once. Mutation: rearm only an abandoned follow.
#[test]
fn show_looks_again_at_a_window_no_longer_looked_at() {
    let start = Instant::now();
    let mut follow = shown(start);
    let minimized = Window {
        on_screen: false,
        ..window(7, SETTINGS)
    };
    follow.looked(ms(start, 200), Some(&[minimized]));
    assert_eq!(follow.next(), None);
    assert_eq!(follow.show(ms(start, 900), true), None);
    assert_eq!(follow.next(), Some((ms(start, 900), Look::Window(7))));
    assert_eq!(
        follow.looked(ms(start, 900), Some(&[window(7, SETTINGS)])),
        None
    );
    assert_eq!(
        follow.looked(ms(start, 1020), Some(&[window(7, SETTINGS)])),
        Some(Told::Anchor(Some(SETTINGS)))
    );
}

/// System Settings quitting ends the follow wherever it was, paused behind another app included,
/// and says so once. Mutations: ignore the quit while paused; tell Gone twice.
#[test]
fn system_settings_quitting_ends_the_follow_once() {
    let start = Instant::now();
    let mut follow = shown(start);
    follow.behind(ms(start, 200));
    assert_eq!(follow.ended(), Some(Told::Gone));
    assert_eq!(follow.next(), None);
    assert_eq!(follow.ended(), None);
    assert_eq!(follow.front(ms(start, 300)), None);
    let mut abandoned = Follow::new(start);
    for scan in 0..30 {
        abandoned.scanned(ms(start, scan * 100), Some(&[]));
    }
    assert_eq!(abandoned.ended(), Some(Told::Gone));
}

/// A window lost just as another app comes forward still ends within its bounded scans.
/// Mutation: pause the replacement scans behind another app.
#[test]
fn a_lost_window_ends_even_behind_another_app() {
    let start = Instant::now();
    let mut follow = shown(start);
    follow.looked(ms(start, 200), None);
    assert_eq!(follow.behind(ms(start, 210)), None, "already hidden");
    assert_eq!(follow.next(), Some((ms(start, 200), Look::Scan)));
    assert_eq!(follow.scanned(ms(start, 200), Some(&[])), None);
    assert_eq!(follow.scanned(ms(start, 700), Some(&[])), None);
    assert_eq!(follow.scanned(ms(start, 1200), Some(&[])), Some(Told::Gone));
}

/// A window closed just before another app came forward is still found lost: the look behind
/// finds it gone and its bounded scans end the follow. Mutation: stop looking at once behind.
#[test]
fn a_window_closed_just_before_another_app_came_forward_is_still_found_lost() {
    let start = Instant::now();
    let mut follow = shown(start);
    assert_eq!(follow.behind(ms(start, 150)), Some(Told::Anchor(None)));
    assert_eq!(follow.next(), Some((ms(start, 150), Look::Window(7))));
    assert_eq!(follow.looked(ms(start, 150), None), None);
    assert_eq!(follow.next(), Some((ms(start, 150), Look::Scan)));
    assert_eq!(follow.scanned(ms(start, 150), Some(&[])), None);
    assert_eq!(follow.scanned(ms(start, 650), Some(&[])), None);
    assert_eq!(follow.scanned(ms(start, 1150), Some(&[])), Some(Told::Gone));
}

/// A replacement found while another app is in front is kept but never shown over that app; it's
/// shown once System Settings comes forward and the window is still. Mutation: show it behind.
#[test]
fn a_replacement_found_behind_another_app_waits_for_the_front() {
    let start = Instant::now();
    let mut follow = shown(start);
    assert_eq!(
        follow.looked(ms(start, 200), None),
        Some(Told::Anchor(None))
    );
    assert_eq!(follow.behind(ms(start, 210)), None);
    for after in [210, 700, 1100] {
        assert_eq!(
            follow.scanned(ms(start, after), Some(&[window(9, MOVED)])),
            None
        );
        assert_eq!(
            follow.looked(ms(start, after), Some(&[window(9, MOVED)])),
            None
        );
    }
    assert_eq!(follow.next(), None, "kept, not looked at");
    assert_eq!(follow.front(ms(start, 2000)), None);
    assert_eq!(follow.next(), Some((ms(start, 2000), Look::Window(9))));
    assert_eq!(
        follow.looked(ms(start, 2000), Some(&[window(9, MOVED)])),
        None
    );
    assert_eq!(
        follow.looked(ms(start, 2120), Some(&[window(9, MOVED)])),
        Some(Told::Anchor(Some(MOVED)))
    );
}

/// A sheet over System Settings' window, as macOS's password sheet is, hides the helper, which
/// returns once the sheet is gone and the frame is still. The list gives no window's kind, only
/// where it lies, so the process's second window beside the followed one hides nothing, nor does
/// one that isn't ordered in or sits at another layer. Mutations: show over a sheet; stop the
/// looks while it's up; hide for any second window.
#[test]
fn a_window_of_the_process_over_the_followed_one_hides_the_helper_until_it_s_gone() {
    // 260 by 306, in the middle of the window, as the sheet was seen.
    const SHEET: Area = Area {
        x: 727.5,
        y: 347.0,
        width: 260.0,
        height: 306.0,
    };
    let start = Instant::now();
    let mut follow = shown(start);
    let main = window(7, SETTINGS);
    let beside = window(
        8,
        Area {
            x: SETTINGS.x + SETTINGS.width + 20.0,
            ..SETTINGS
        },
    );
    let ordered_out = Window {
        on_screen: false,
        ..window(9, SHEET)
    };
    let above = Window {
        layer: 3,
        ..window(10, SHEET)
    };
    assert_eq!(
        follow.looked(ms(start, 200), Some(&[above, main, beside, ordered_out])),
        None,
        "nothing lies over it"
    );
    let sheet = window(11, SHEET);
    assert_eq!(
        follow.looked(ms(start, 400), Some(&[sheet, main])),
        Some(Told::Anchor(None))
    );
    assert_eq!(
        follow.next(),
        Some((ms(start, 600), Look::Window(7))),
        "looked at still, for the sheet going"
    );
    assert_eq!(follow.looked(ms(start, 600), Some(&[sheet, main])), None);
    assert_eq!(follow.looked(ms(start, 800), Some(&[main])), None);
    assert_eq!(
        follow.looked(ms(start, 920), Some(&[main])),
        Some(Told::Anchor(Some(SETTINGS)))
    );
}

/// A window pulled down until the helper has no room over it, then back up, gets its helper
/// back: the looks go on while the helper can't show, slowly while the window is still, so the
/// frame with room is told. Mutation: stop the looks at the helper's word that it doesn't show.
#[test]
fn a_window_that_loses_the_helper_s_room_and_regains_it_is_told_again() {
    use crate::grants::place::place;

    const DISPLAY: Area = Area {
        x: 0.0,
        y: 0.0,
        width: 1728.0,
        height: 1084.0,
    };
    const HELPER: [f32; 2] = [484.0, 112.0];
    let low = Area {
        y: 800.0,
        ..SETTINGS
    };
    let start = Instant::now();
    let mut follow = shown(start);
    follow.visible(true);
    assert_eq!(
        follow.looked(ms(start, 200), Some(&[window(7, low)])),
        Some(Told::Anchor(Some(low)))
    );
    assert_eq!(place(low, HELPER, &[DISPLAY]), None, "no room");
    follow.visible(false);
    assert_eq!(follow.next(), Some((ms(start, 233), Look::Window(7))));
    assert_eq!(follow.looked(ms(start, 600), Some(&[window(7, low)])), None);
    assert_eq!(
        follow.next(),
        Some((ms(start, 800), Look::Window(7))),
        "slowly while it's still"
    );
    assert_eq!(
        follow.looked(ms(start, 800), Some(&[window(7, SETTINGS)])),
        Some(Told::Anchor(Some(SETTINGS)))
    );
    assert!(place(SETTINGS, HELPER, &[DISPLAY]).is_some(), "room again");
}
