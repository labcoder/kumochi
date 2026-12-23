//! Another app's window on the Mac, from what the system's window list says of it: which window
//! is under a point, the facts the perch reads of it, and what a watch tells as it follows one.
//! Pure, with no system calls, so every system's tests run it; `platform/macos/host.rs` reads the
//! list and the screens and hands them here. How it fits: docs/development/kumo.md, "The carry".

use std::time::{Duration, Instant};

use super::host::{Facts, HostChange, PhysicalRect};
use crate::presence::desktop::Desktop;

/// A standard title bar's height, in points.
// shortcut: the list says nothing of a window's own title bar, so an app that draws a taller,
// shorter or no title bar is read as a standard one; reading the real bar needs Accessibility.
const TITLE_BAR: i32 = 28;
/// One of the close, minimize and zoom buttons with its gap, in points.
const BUTTON: i32 = 20;
/// The three buttons' strip from the window's left edge, in points, with the margin before the
/// first and after the last.
const BUTTONS: i32 = 80;
/// The DPI of one physical pixel per point.
const POINT_DPI: u32 = 96;
/// How long a window that is listed but left the screen may wait for the notice that the Space
/// changed, before it's taken as gone. On macOS 26.5 the notice comes in the same millisecond.
const SPACE_GRACE: Duration = Duration::from_millis(750);

/// One window as the list gives it, and nothing else of it: no title, no owner's name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Listed {
    pub(crate) number: u32,
    pub(crate) owner: i32,
    /// Ordinary windows are on layer 0; the menu bar, the Dock and overlays are above it.
    pub(crate) layer: i32,
    /// `[x, y, width, height]` in desktop points, y growing down.
    pub(crate) bounds: [f64; 4],
    pub(crate) on_screen: bool,
}

/// The frontmost ordinary window of another process under `point` (desktop points), in a list
/// that runs front to back. Our own windows are passed over rather than stopped at.
// shortcut: a window on a higher layer is passed over too, since the list can't tell a banner that
// hides the title bar from a clear overlay that covers the screen; so a drop can be offered on a
// title bar under a system banner.
pub(crate) fn under(list: &[Listed], own: i32, point: [f64; 2]) -> Option<Listed> {
    list.iter().copied().find(|window| {
        let [x, y, width, height] = window.bounds;
        window.layer == 0
            && window.on_screen
            && window.owner != own
            && (x..x + width).contains(&point[0])
            && (y..y + height).contains(&point[1])
    })
}

/// The nearest ordinary window of process `own` in front of window `number`, in a list that
/// runs front to back; none when no window of ours is in front of it or it isn't listed. A
/// window of ours placed above a host is seen here until the host comes forward over it,
/// whatever stands between the two: a window the system keeps directly above a host, as it
/// does while the host is recorded or shared, comes forward with it and says nothing.
pub(crate) fn ours_above(list: &[Listed], number: u32, own: i32) -> Option<u32> {
    let at = list.iter().position(|window| window.number == number)?;
    list[..at]
        .iter()
        .rev()
        .find(|window| window.layer == 0 && window.on_screen && window.owner == own)
        .map(|window| window.number)
}

/// The perch's facts for a window with these `bounds` (desktop points), on physical pixels.
/// `visible` holds every screen's `visibleFrame` (`[x, y, width, height]` in bottom-left
/// points); the work area and scale are those of the display under the title bar. A window that
/// fills its display is full screen and has no caption. None when the title bar is on no
/// display, the window is too small to hold a standard bar's buttons, or an edge doesn't fit a
/// pixel.
pub(crate) fn facts(bounds: [f64; 4], desktop: &Desktop, visible: &[[f64; 4]]) -> Option<Facts> {
    let [x, y, width, height] = bounds;
    if !holds_a_bar(bounds) {
        return None;
    }
    // The title bar's middle, else the corner that's still on a display.
    let (display, _) = [x + width / 2.0, x, x + width - 1.0]
        .into_iter()
        .find_map(|x| desktop.physical([x, y]))?;
    let scale = f64::from(display.scale);
    let factor = i32::try_from(display.scale).ok()?;
    let screen = PhysicalRect {
        left: display.bounds.origin[0],
        top: display.bounds.origin[1],
        right: display.bounds.origin[0].checked_add(i32::try_from(display.bounds.size[0]).ok()?)?,
        bottom: display.bounds.origin[1]
            .checked_add(i32::try_from(display.bounds.size[1]).ok()?)?,
    };
    let primary = f64::from(desktop.primary().points[1]);
    let work_area = visible.iter().find_map(|&[x, bottom, width, height]| {
        let top = primary - (bottom + height);
        let area = PhysicalRect {
            left: pixel((x * scale).ceil())?,
            top: pixel((top * scale).ceil())?,
            right: pixel(((x + width) * scale).floor())?,
            bottom: pixel(((top + height) * scale).floor())?,
        };
        (area.usable() && screen.contains(area)).then_some(area)
    })?;
    let frame = PhysicalRect {
        left: pixel((x * scale).round())?,
        top: pixel((y * scale).round())?,
        right: pixel(((x + width) * scale).round())?,
        bottom: pixel(((y + height) * scale).round())?,
    };
    if !frame.usable() {
        return None;
    }
    let captioned = frame != screen;
    let bar = TITLE_BAR.checked_mul(factor)?;
    let strip = |right: i32| PhysicalRect {
        left: 0,
        top: 0,
        right,
        bottom: bar,
    };
    let dpi = POINT_DPI.checked_mul(display.scale)?;
    Some(Facts {
        per_monitor_v2: true,
        captioned,
        bounds: frame,
        frame,
        work_area,
        layout_dpi: dpi,
        monitor_dpi: dpi,
        title_bar: captioned.then(|| {
            strip(frame.right - frame.left)
                .offset([frame.left, frame.top])
                .intersect(frame)
        }),
        buttons: captioned.then(|| strip(BUTTONS.saturating_mul(factor))),
        top_inset: bar,
        button_width: BUTTON.checked_mul(factor)?,
    })
}

/// Whether a window of these bounds can hold a standard title bar and its buttons. One that
/// can't has no such bar to sit on: a badge, not a window.
fn holds_a_bar([_, _, width, height]: [f64; 4]) -> bool {
    width >= f64::from(BUTTONS) && height >= f64::from(TITLE_BAR)
}

/// A fresh read of a listed window that can hold a bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Shown {
    /// On screen and readable: its facts.
    Seen(Facts),
    /// Still that window, but nothing of him should show: it's off screen, its title bar is on
    /// no display, as it is while its Space slides away, or the displays are changing under
    /// it. Each ends with a change its watch tells: of its bounds, of its being on screen, or
    /// of the displays.
    Covered,
}

/// What a fresh read of a listed window says. None for one too small to hold a bar: that is
/// the window's own size, not something in its way, so it's no host any more wherever it is.
pub(crate) fn shown(window: &Listed, desktop: &Desktop, visible: &[[f64; 4]]) -> Option<Shown> {
    holds_a_bar(window.bounds).then(|| {
        window
            .on_screen
            .then(|| facts(window.bounds, desktop, visible))
            .flatten()
            .map_or(Shown::Covered, Shown::Seen)
    })
}

/// A whole pixel coordinate; not a number has none.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::float_cmp,
    reason = "only a whole value inside i32's range is converted, so nothing is lost"
)]
fn pixel(value: f64) -> Option<i32> {
    (value.trunc() == value && value >= f64::from(i32::MIN) && value <= f64::from(i32::MAX))
        .then_some(value as i32)
}

/// How long a watch keeps looking at the display's rate after the last sign that its window may
/// change.
const LIVELY: Duration = Duration::from_millis(500);

/// What a watch last saw of its window.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sight {
    /// On screen, at these bounds.
    On([f64; 4]),
    /// Listed but off screen since `since`; `excused` once a Space change explains it.
    Off { since: Instant, excused: bool },
    /// Told as gone; nothing more is told.
    Gone,
}

/// One watch's memory of its window between polls. The list has no notices, so the watch polls
/// it. A closed window leaves the list, and on macOS 26.5 so do a minimized one and a hidden
/// app's (measured). A window still listed but off screen is on another Space there, and the
/// Space's notice comes with it. The list alone doesn't promise that, so a window that leaves the
/// screen with no Space change inside [`SPACE_GRACE`] is taken as gone.
// shortcut: a Space change inside the grace for any other reason keeps the window too; the list
// can't tell the two apart, and nothing that could needs no permission.
///
/// A perch can last hours, so a still window is looked at only [`REST`] apart. The watch looks
/// at the display's rate for [`LIVELY`] after a press, a new front app, a Space change or a
/// change it told, and while a mouse button stays down.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Follow {
    sight: Sight,
    /// The nearest window of ours in front of it when last seen on screen.
    above: Option<u32>,
    space: Option<Instant>,
    lively: Option<Instant>,
}

/// Between two looks at a still window.
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only the Mac's timer waits it")
)]
pub(crate) const REST: Duration = Duration::from_millis(250);

impl Follow {
    /// A watch that starts on a listed window, as first seen, with the nearest window of ours
    /// `above` it. One already off screen has had no Space notice yet, and gets the same grace
    /// for it as one that leaves.
    pub(crate) fn new(first: &Listed, above: Option<u32>, now: Instant) -> Self {
        Self {
            sight: if first.on_screen {
                Sight::On(first.bounds)
            } else {
                Sight::Off {
                    since: now,
                    excused: false,
                }
            },
            above,
            space: None,
            lively: None,
        }
    }

    /// The window may be about to change: a mouse button went down or the front app changed.
    pub(crate) fn stir(&mut self, now: Instant) {
        self.lively = Some(now + LIVELY);
    }

    /// Whether the next look comes at the display's rate rather than after [`REST`]. A held
    /// mouse button, which is how a window is dragged, asks for that rate too; the watch reads it.
    pub(crate) fn lively(&self, now: Instant) -> bool {
        self.lively.is_some_and(|until| now < until)
    }

    /// The active Space changed. It explains a window that left the screen only inside the
    /// grace, whether or not a look has come since the grace ended.
    pub(crate) fn space_changed(&mut self, now: Instant) {
        self.stir(now);
        self.space = Some(now);
        if let Sight::Off { since, excused } = &mut self.sight {
            *excused |= now.saturating_duration_since(*since) < SPACE_GRACE;
        }
    }

    /// The displays changed, so the same window may read as other facts now: told as a move,
    /// since a look compares only the window. Nothing once it's gone.
    pub(crate) fn displays_changed(&mut self, now: Instant) -> Option<HostChange> {
        (self.sight != Sight::Gone).then(|| {
            self.stir(now);
            HostChange::Moved
        })
    }

    /// One poll: `seen` is the window's entry now, none once it's unlisted or another process's,
    /// and `above` the nearest window of ours in front of it. A change of either is told as a
    /// move: the host came forward over ours, or ours is in front of it again.
    #[expect(
        clippy::float_cmp,
        reason = "both are the list's own numbers, so any difference is a move"
    )]
    pub(crate) fn poll(
        &mut self,
        seen: Option<&Listed>,
        above: Option<u32>,
        now: Instant,
    ) -> Option<HostChange> {
        let restacked = std::mem::replace(&mut self.above, above) != above;
        let (sight, told) = match (self.sight, seen) {
            (Sight::Gone, _) => return None,
            (_, None) => (Sight::Gone, Some(HostChange::Gone)),
            (Sight::On(before), Some(window)) if window.on_screen => (
                Sight::On(window.bounds),
                (restacked || before != window.bounds).then_some(HostChange::Moved),
            ),
            (Sight::Off { .. }, Some(window)) if window.on_screen => {
                (Sight::On(window.bounds), Some(HostChange::Moved))
            }
            (Sight::On(_), Some(_)) => (
                Sight::Off {
                    since: now,
                    excused: self
                        .space
                        .is_some_and(|at| now.saturating_duration_since(at) < SPACE_GRACE),
                },
                Some(HostChange::Moved),
            ),
            (Sight::Off { since, excused }, Some(_)) => {
                if !excused && now.saturating_duration_since(since) >= SPACE_GRACE {
                    (Sight::Gone, Some(HostChange::Gone))
                } else {
                    (self.sight, None)
                }
            }
        };
        self.sight = sight;
        if told.is_some() {
            self.stir(now);
        }
        told
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Follow, LIVELY, Listed, SPACE_GRACE, Shown, facts, ours_above, shown, under};
    use crate::platform::host::{Facts, HostChange, PhysicalRect};
    use crate::presence::desktop::{Desktop, Screen};

    fn window(number: u32, owner: i32, layer: i32, bounds: [f64; 4]) -> Listed {
        Listed {
            number,
            owner,
            layer,
            bounds,
            on_screen: true,
        }
    }

    fn screen(id: u32, origin: [f64; 2], points: [f64; 2], scale: usize) -> Screen {
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "whole test sizes"
        )]
        let pixels = points.map(|side| side as usize * scale);
        Screen {
            id,
            origin,
            points,
            pixels,
            mirrored: false,
        }
    }

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> PhysicalRect {
        PhysicalRect {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Front to back: our own window, a banner on a higher layer, a window that's off screen,
    /// then two apps' windows. Mutations: stop at our own window; take the banner; take the
    /// window that's off screen; take the one behind.
    #[test]
    fn the_frontmost_ordinary_window_of_another_app_is_under_the_point() {
        let list = [
            window(1, 7, 0, [0.0, 0.0, 500.0, 500.0]),
            window(2, 8, 25, [0.0, 0.0, 500.0, 500.0]),
            Listed {
                on_screen: false,
                ..window(3, 9, 0, [0.0, 0.0, 500.0, 500.0])
            },
            window(4, 9, 0, [100.0, 100.0, 200.0, 200.0]),
            window(5, 10, 0, [0.0, 0.0, 500.0, 500.0]),
        ];
        let at = |point| under(&list, 7, point).map(|window| window.number);
        assert_eq!(at([100.0, 100.0]), Some(4), "its first point");
        assert_eq!(at([299.5, 299.5]), Some(4), "its last");
        assert_eq!(at([300.0, 150.0]), Some(5), "one past its right edge");
        assert_eq!(at([150.0, 300.0]), Some(5), "one past its bottom edge");
        assert_eq!(at([500.0, 100.0]), None, "past every window");
        assert_eq!(under(&[], 7, [1.0, 1.0]), None);
        assert_eq!(
            under(&list, 9, [150.0, 150.0]).map(|window| window.number),
            Some(1),
            "to process 9 its own windows are the ones passed over"
        );
    }

    /// A 2× display with a 25-point menu bar and a 70-point Dock at the bottom. A window too
    /// small to hold a standard bar's buttons has no facts, so the bar and the buttons told are
    /// always inside the frame. Mutations: read a short window, clipping its bar; read a narrow
    /// one; refuse the smallest that fits.
    #[test]
    fn a_window_reads_as_a_standard_title_bar_on_its_displays_pixels() {
        let desktop = Desktop::map(&[screen(1, [0.0, 0.0], [1440.0, 900.0], 2)]).expect("maps");
        let visible = [[0.0, 70.0, 1440.0, 805.0]];
        assert_eq!(
            facts([200.0, 100.0, 420.0, 260.0], &desktop, &visible),
            Some(Facts {
                per_monitor_v2: true,
                captioned: true,
                bounds: rect(400, 200, 1240, 720),
                frame: rect(400, 200, 1240, 720),
                work_area: rect(0, 50, 2880, 1660),
                layout_dpi: 192,
                monitor_dpi: 192,
                title_bar: Some(rect(400, 200, 1240, 256)),
                buttons: Some(rect(0, 0, 160, 56)),
                top_inset: 56,
                button_width: 40,
            })
        );
        let least = facts([200.0, 100.0, 80.0, 28.0], &desktop, &visible).expect("reads");
        assert_eq!(least.title_bar, Some(rect(400, 200, 560, 256)));
        assert_eq!(least.buttons, Some(rect(0, 0, 160, 56)));
        assert_eq!(
            facts([200.0, 100.0, 420.0, 27.0], &desktop, &visible),
            None,
            "shorter than a title bar, so it has none"
        );
        assert_eq!(
            facts([200.0, 100.0, 79.0, 260.0], &desktop, &visible),
            None,
            "narrower than the buttons"
        );
        assert_eq!(facts([200.0, 100.0, 0.0, 260.0], &desktop, &visible), None);
        assert_eq!(
            facts([200.0, 100.0, f64::NAN, 260.0], &desktop, &visible),
            None
        );
        assert_eq!(
            facts([200.0, 100.0, 420.0, 260.0], &desktop, &[]),
            None,
            "no screen's visible frame, so no work area"
        );
    }

    /// A window that fills its display is full screen. Mutation: compare with the work area.
    #[test]
    fn a_window_that_fills_its_display_has_no_caption() {
        let desktop = Desktop::map(&[screen(1, [0.0, 0.0], [1440.0, 900.0], 2)]).expect("maps");
        // Under a 25-point menu bar; a zoomed window fills exactly this.
        let visible = [[0.0, 0.0, 1440.0, 875.0]];
        let full = facts([0.0, 0.0, 1440.0, 900.0], &desktop, &visible).expect("reads");
        assert!(!full.captioned);
        assert_eq!((full.title_bar, full.buttons), (None, None));
        assert_eq!(full.frame, rect(0, 0, 2880, 1800));
        let zoomed = facts([0.0, 25.0, 1440.0, 875.0], &desktop, &visible).expect("reads");
        assert_eq!(zoomed.frame, zoomed.work_area);
        assert!(zoomed.captioned, "under the menu bar it's only zoomed");
    }

    /// One display above the other, the window across both with most of it on the lower one:
    /// the work area is the upper one's, where its title bar is. Mutation: pick the display by
    /// the window's middle.
    #[test]
    fn the_work_area_is_the_title_bars_display() {
        let desktop = Desktop::map(&[
            screen(1, [0.0, 0.0], [1000.0, 800.0], 1),
            screen(2, [0.0, -600.0], [1000.0, 600.0], 1),
        ])
        .expect("maps");
        // AppKit's y grows up from the primary's bottom: the upper screen starts at 800.
        let visible = [[0.0, 0.0, 1000.0, 775.0], [0.0, 800.0, 1000.0, 600.0]];
        let across = facts([100.0, -100.0, 400.0, 700.0], &desktop, &visible).expect("reads");
        assert_eq!(across.work_area, rect(0, -600, 1000, 0));
        let lower = facts([100.0, 100.0, 400.0, 300.0], &desktop, &visible).expect("reads");
        assert_eq!(lower.work_area, rect(0, 25, 1000, 800));
        let hanging = facts([-300.0, 100.0, 400.0, 300.0], &desktop, &visible).expect("reads");
        assert_eq!(
            hanging.frame,
            rect(-300, 100, 100, 400),
            "a title bar whose middle is off every display is read by the corner that's on one"
        );
        assert_eq!(
            facts([100.0, 900.0, 400.0, 300.0], &desktop, &visible),
            None,
            "a title bar on no display"
        );
    }

    /// Front to back: a banner of ours on a higher layer, another app's window, two of ours, one
    /// of ours that's off screen, a small window the host's app keeps over the host, and the
    /// host. Mutations: take the window directly above whoever owns it; take the banner; take
    /// the off-screen window; take the farthest of ours; take one behind.
    #[test]
    fn the_nearest_window_of_ours_in_front_is_found_past_what_stands_between() {
        let list = [
            window(1, 7, 25, AT),
            window(2, 10, 0, AT),
            window(3, 7, 0, AT),
            window(4, 7, 0, AT),
            Listed {
                on_screen: false,
                ..window(5, 7, 0, AT)
            },
            window(6, 9, 0, AT),
            window(7, 9, 0, AT),
            window(8, 7, 0, AT),
        ];
        assert_eq!(ours_above(&list, 7, 7), Some(4));
        assert_eq!(ours_above(&list, 2, 7), None, "only the banner is in front");
        assert_eq!(ours_above(&list, 7, 11), None, "nothing of that app's");
        assert_eq!(ours_above(&list, 99, 7), None, "not listed");
        assert_eq!(ours_above(&[], 7, 7), None);
    }

    /// A recorded host has a small window of its own app directly above it, which comes
    /// forward with it. The raise is still told, since ours is no longer in front, and so is
    /// ours going back in front. Mutation: watch the window directly above the host.
    #[test]
    fn a_host_coming_forward_with_its_own_window_over_it_is_told() {
        let start = Instant::now();
        let (host, button, ours, other) = (
            window(4, 9, 0, AT),
            window(5, 9, 0, AT),
            window(2, 7, 0, AT),
            window(6, 10, 0, AT),
        );
        let placed = [other, ours, button, host];
        let raised = [button, host, other, ours];
        let covered = [other, button, host, ours];
        let mut follow = Follow::new(&host, ours_above(&placed, 4, 7), start);
        let mut look = |list: &[Listed]| follow.poll(Some(&host), ours_above(list, 4, 7), start);
        assert_eq!(look(&placed), None);
        assert_eq!(look(&raised), Some(HostChange::Moved), "ours is under it");
        assert_eq!(look(&raised), None, "told once");
        assert_eq!(look(&covered), None, "another window came over both");
        assert_eq!(look(&placed), Some(HostChange::Moved), "ours is in front");
        assert_eq!(look(&placed), None);
    }

    /// What is in front of the host changes while the host stays still: each change is told
    /// once. Mutation: tell only a change of bounds.
    #[test]
    fn a_watch_tells_a_change_of_what_is_in_front() {
        let start = Instant::now();
        let still = window(4, 9, 0, AT);
        let mut follow = Follow::new(&still, Some(2), start);
        assert_eq!(follow.poll(Some(&still), Some(2), start), None);
        assert_eq!(
            follow.poll(Some(&still), None, start),
            Some(HostChange::Moved),
            "the host came forward"
        );
        assert_eq!(follow.poll(Some(&still), None, start), None, "told once");
        assert_eq!(
            follow.poll(Some(&still), Some(2), start),
            Some(HostChange::Moved),
            "ours is back above it"
        );
        assert_eq!(
            follow.poll(Some(&still), Some(5), start),
            Some(HostChange::Moved),
            "another window of ours is the nearest now"
        );
        assert_eq!(follow.poll(Some(&still), Some(5), start), None);
    }

    /// A window sliding off with its Space is still listed and on screen for a moment, with its
    /// title bar on no display: nothing of him shows, and it isn't gone. Mutations: read an
    /// off-screen window's facts; take a window off every display as readable.
    #[test]
    fn a_window_off_screen_or_off_every_display_shows_nothing() {
        let desktop = Desktop::map(&[screen(1, [0.0, 0.0], [1440.0, 900.0], 2)]).expect("maps");
        let visible = [[0.0, 0.0, 1440.0, 875.0]];
        let here = window(4, 9, 0, [200.0, 100.0, 420.0, 260.0]);
        assert_eq!(
            shown(&here, &desktop, &visible),
            facts(here.bounds, &desktop, &visible).map(Shown::Seen)
        );
        assert!(matches!(
            shown(&here, &desktop, &visible),
            Some(Shown::Seen(facts)) if facts.frame == rect(400, 200, 1240, 720)
        ));
        let off = Listed {
            on_screen: false,
            ..here
        };
        assert_eq!(shown(&off, &desktop, &visible), Some(Shown::Covered));
        let sliding = window(4, 9, 0, [-500.0, 100.0, 420.0, 260.0]);
        assert_eq!(shown(&sliding, &desktop, &visible), Some(Shown::Covered));
    }

    /// A seated window resized too small to hold a bar is no host any more, on screen or off:
    /// it reads as gone, not as covered, so he goes home instead of waiting on it.
    /// Mutations: read it as covered; read one off screen as covered; refuse the smallest that
    /// holds a bar.
    #[test]
    fn a_window_too_small_for_a_bar_reads_as_gone() {
        let desktop = Desktop::map(&[screen(1, [0.0, 0.0], [1440.0, 900.0], 2)]).expect("maps");
        let visible = [[0.0, 0.0, 1440.0, 875.0]];
        let sized = |width, height| window(4, 9, 0, [200.0, 100.0, width, height]);
        assert!(matches!(
            shown(&sized(80.0, 28.0), &desktop, &visible),
            Some(Shown::Seen(_))
        ));
        assert_eq!(shown(&sized(79.0, 200.0), &desktop, &visible), None);
        assert_eq!(shown(&sized(200.0, 27.0), &desktop, &visible), None);
        let away = Listed {
            on_screen: false,
            ..sized(79.0, 200.0)
        };
        assert_eq!(shown(&away, &desktop, &visible), None);
    }

    const AT: [f64; 4] = [10.0, 20.0, 300.0, 200.0];

    fn follow(start: Instant) -> Follow {
        Follow::new(&window(4, 9, 0, AT), None, start)
    }

    #[test]
    fn a_watch_tells_a_move_once_and_a_close_once() {
        let start = Instant::now();
        let mut follow = follow(start);
        let still = window(4, 9, 0, AT);
        let moved = window(4, 9, 0, [11.0, 20.0, 300.0, 200.0]);
        assert_eq!(follow.poll(Some(&still), None, start), None);
        assert_eq!(
            follow.poll(Some(&moved), None, start),
            Some(HostChange::Moved)
        );
        assert_eq!(follow.poll(Some(&moved), None, start), None, "told once");
        assert_eq!(follow.poll(None, None, start), Some(HostChange::Gone));
        assert_eq!(follow.poll(None, None, start), None, "told once");
        assert_eq!(
            follow.poll(Some(&still), None, start),
            None,
            "a number seen again after it was gone is another window"
        );
    }

    /// A still window is looked at slowly; a press, a Space change or a told move brings the
    /// display's rate for half a second.
    /// Mutations: always lively; never; a told change doesn't stir; lively one tick too long.
    #[test]
    fn a_watch_looks_fast_only_while_its_window_may_change() {
        let start = Instant::now();
        let last = start + LIVELY.saturating_sub(Duration::from_millis(1));
        let mut follow = follow(start);
        assert!(!follow.lively(start), "at rest");
        follow.stir(start);
        assert!(follow.lively(last));
        assert!(!follow.lively(start + LIVELY), "half a second on");
        let mut spaced = self::follow(start);
        spaced.space_changed(start);
        assert!(spaced.lively(last));
        let mut moving = self::follow(start);
        assert_eq!(moving.poll(Some(&window(4, 9, 0, AT)), None, start), None);
        assert!(!moving.lively(start), "a look that saw nothing");
        let moved = window(4, 9, 0, [11.0, 20.0, 300.0, 200.0]);
        assert_eq!(
            moving.poll(Some(&moved), None, start),
            Some(HostChange::Moved)
        );
        assert!(moving.lively(last));
        assert!(!moving.lively(start + LIVELY));
    }

    /// Off screen with no Space change: hidden at once, and gone when the grace ends.
    /// Mutations: tell Gone at once; never tell it; tell it one tick early.
    #[test]
    fn a_window_that_leaves_the_screen_on_its_own_is_gone_after_the_grace() {
        let start = Instant::now();
        let mut follow = follow(start);
        let off = Listed {
            on_screen: false,
            ..window(4, 9, 0, AT)
        };
        assert_eq!(
            follow.poll(Some(&off), None, start),
            Some(HostChange::Moved)
        );
        let before = start + SPACE_GRACE.saturating_sub(Duration::from_millis(1));
        assert_eq!(follow.poll(Some(&off), None, before), None);
        assert_eq!(
            follow.poll(Some(&off), None, start + SPACE_GRACE),
            Some(HostChange::Gone)
        );
        assert_eq!(follow.poll(Some(&off), None, start + SPACE_GRACE * 2), None);
    }

    /// A Space change heard just before or just after the window left keeps the watch: it's
    /// on another Space, and tells a move when it's back. Mutation: ignore either order.
    #[test]
    fn a_window_left_on_another_space_is_kept_and_seen_again() {
        let start = Instant::now();
        let off = Listed {
            on_screen: false,
            ..window(4, 9, 0, AT)
        };
        let later = start + SPACE_GRACE * 4;
        for notice_first in [true, false] {
            let mut follow = follow(start);
            if notice_first {
                follow.space_changed(start);
            }
            assert_eq!(
                follow.poll(Some(&off), None, start),
                Some(HostChange::Moved)
            );
            if !notice_first {
                follow.space_changed(start + SPACE_GRACE / 2);
            }
            assert_eq!(follow.poll(Some(&off), None, later), None, "{notice_first}");
            assert_eq!(
                follow.poll(Some(&window(4, 9, 0, AT)), None, later),
                Some(HostChange::Moved),
                "{notice_first}"
            );
        }
        let mut stale = follow(start);
        stale.space_changed(start);
        let left = start + SPACE_GRACE;
        assert_eq!(stale.poll(Some(&off), None, left), Some(HostChange::Moved));
        assert_eq!(
            stale.poll(Some(&off), None, left + SPACE_GRACE),
            Some(HostChange::Gone),
            "a Space change a whole grace earlier explains nothing"
        );
    }

    /// The same window can read as other facts once the displays change, so each change is told
    /// and looked at closely, until the window is gone. Mutations: tell nothing; tell it of a
    /// window that's gone; don't look fast after it.
    #[test]
    fn a_change_of_displays_is_told_as_a_move_until_the_window_is_gone() {
        let start = Instant::now();
        let mut follow = follow(start);
        assert_eq!(follow.displays_changed(start), Some(HostChange::Moved));
        assert!(follow.lively(start + LIVELY.saturating_sub(Duration::from_millis(1))));
        assert_eq!(
            follow.displays_changed(start),
            Some(HostChange::Moved),
            "each change is told"
        );
        assert_eq!(follow.poll(None, None, start), Some(HostChange::Gone));
        assert_eq!(follow.displays_changed(start), None);
    }

    /// The grace ends whichever comes first after it, the look or a late Space notice, and a
    /// watch that starts on a window already off screen has heard no notice for it.
    /// Mutations: excuse a notice that comes after the grace; excuse one at its very end;
    /// start an off-screen window excused.
    #[test]
    fn a_space_change_after_the_grace_explains_nothing() {
        let start = Instant::now();
        let off = Listed {
            on_screen: false,
            ..window(4, 9, 0, AT)
        };
        let end = start + SPACE_GRACE;
        let tick = Duration::from_millis(1);
        let before = start + SPACE_GRACE.saturating_sub(tick);
        let left = |start| {
            let mut follow = follow(start);
            assert_eq!(
                follow.poll(Some(&off), None, start),
                Some(HostChange::Moved)
            );
            follow
        };
        let mut late = left(start);
        assert_eq!(late.poll(Some(&off), None, before), None);
        late.space_changed(end + tick * 50);
        assert_eq!(
            late.poll(Some(&off), None, end + tick * 250),
            Some(HostChange::Gone),
            "no look came between the grace's end and the notice"
        );
        let mut edge = left(start);
        edge.space_changed(end);
        assert_eq!(edge.poll(Some(&off), None, end), Some(HostChange::Gone));
        let mut inside = left(start);
        inside.space_changed(before);
        assert_eq!(
            inside.poll(Some(&off), None, end + SPACE_GRACE * 4),
            None,
            "heard in time"
        );
        let mut armed = Follow::new(&off, None, start);
        assert_eq!(armed.poll(Some(&off), None, before), None);
        assert_eq!(armed.poll(Some(&off), None, end), Some(HostChange::Gone));
        let mut explained = Follow::new(&off, None, start);
        explained.space_changed(start + tick);
        assert_eq!(explained.poll(Some(&off), None, end + SPACE_GRACE), None);
    }
}
