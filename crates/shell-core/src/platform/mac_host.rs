//! Another app's window on the Mac, from what the system's window list says of it: which window
//! is under a point, the facts the perch reads of it, and what a watch tells as it follows one.
//! Pure, with no system calls, so every system's tests run it; `platform/macos/host.rs` reads the
//! list and the screens and hands them here. How it fits: docs/development/kumo.md, "The carry".

use std::time::{Duration, Instant};

use super::host::{AboveError, Facts, HostChange, PhysicalRect};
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

/// The number of the frontmost ordinary window of another process, in a list of the windows on
/// screen that runs front to back; 0 when there is none. Our own windows are passed over, as
/// [`under`] passes them. None when the system `listed` no window, or one that isn't in `list`
/// because it couldn't be read: that one may be the window in front. The optional on-screen flag
/// isn't asked for, since the list holds no other window.
pub(crate) fn front(list: &[Listed], listed: usize, own: i32) -> Option<u32> {
    (listed != 0 && list.len() == listed).then(|| {
        list.iter()
            .find(|window| window.layer == 0 && window.owner != own)
            .map_or(0, |window| window.number)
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

/// Whether the window numbers `own` of process `process`, front to back, must be ordered above
/// `host`: not while each is already the nearest window of ours in front of the next, and the
/// last of the host. A host that isn't on screen is refused: ordering works on the screen's list,
/// and a reader that last saw it on screen may ask just as its Space slides away.
pub(crate) fn must_order(
    list: &[Listed],
    host: &Listed,
    process: i32,
    own: &[usize],
) -> Result<bool, AboveError> {
    if !host.on_screen {
        return Err(AboveError);
    }
    let mut under = host.number;
    for number in own.iter().rev() {
        match ours_above(list, under, process) {
            Some(above) if usize::try_from(above) == Ok(*number) => under = above,
            _ => return Ok(true),
        }
    }
    Ok(false)
}

/// Whether `own` must be ordered, given which of them our own app says are `up`: the list can go on
/// showing one that was just hidden where it stood.
pub(crate) fn out_of_place(
    list: &[Listed],
    host: &Listed,
    process: i32,
    own: &[usize],
    up: &[bool],
) -> Result<bool, AboveError> {
    Ok(must_order(list, host, process, own)? || up.contains(&false))
}

/// The desktop point a `point` in the Mac dock's units names: desktop points times the
/// primary display's scale on every display, as the Mac dock gives its pointer. [`facts`]
/// answers in the same units, so the two change together.
pub(crate) fn points(desktop: &Desktop, point: [i32; 2]) -> [f64; 2] {
    let scale = f64::from(desktop.primary().scale);
    point.map(|side| f64::from(side) / scale)
}

/// The perch's facts for a window with these `bounds` (desktop points), in the Mac dock's
/// units: desktop points times the primary display's scale, on every display, with both DPIs
/// at that scale. They are the units [`points`] undoes and the Mac seat places in, and on a
/// display of another scale they are not its pixels: never compare them with
/// `Desktop::physical`, the pointer read from it, or the screen worker's pixels.
/// `visible` holds every screen's `visibleFrame` (`[x, y, width, height]` in bottom-left
/// points); the work area is that of the display under the title bar. A window that fills its
/// display is full screen and has no caption. None when the title bar is on no display, the
/// window is too small to hold a standard bar's buttons, or an edge doesn't fit a unit.
pub(crate) fn facts(bounds: [f64; 4], desktop: &Desktop, visible: &[[f64; 4]]) -> Option<Facts> {
    let [x, y, width, _] = bounds;
    if !holds_a_bar(bounds) {
        return None;
    }
    // The title bar's middle, else the corner that's still on a display.
    let (display, _) = [x + width / 2.0, x, x + width - 1.0]
        .into_iter()
        .find_map(|x| desktop.physical([x, y]))?;
    let units = desktop.primary().scale;
    let scale = f64::from(units);
    let factor = i32::try_from(units).ok()?;
    // A display's edges are whole points, so they are whole units at any scale.
    let edge = |points: i64| i32::try_from(points.checked_mul(i64::from(units))?).ok();
    let [left, top] = display.origin.map(i64::from);
    let [wide, tall] = display.points.map(i64::from);
    let screen = PhysicalRect {
        left: edge(left)?,
        top: edge(top)?,
        right: edge(left + wide)?,
        bottom: edge(top + tall)?,
    };
    // An edge between two units, as on a display of a larger scale than the primary's, goes
    // inward, for the window as for the work area: a window inside its work area stays inside.
    let inward = |[x, y, width, height]: [f64; 4]| {
        Some(PhysicalRect {
            left: pixel((x * scale).ceil())?,
            top: pixel((y * scale).ceil())?,
            right: pixel(((x + width) * scale).floor())?,
            bottom: pixel(((y + height) * scale).floor())?,
        })
    };
    let primary = f64::from(desktop.primary().points[1]);
    let work_area = visible.iter().find_map(|&[x, bottom, width, height]| {
        let area = inward([x, primary - (bottom + height), width, height])?;
        (area.usable() && screen.contains(area)).then_some(area)
    })?;
    let frame = inward(bounds)?;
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
    let dpi = POINT_DPI.checked_mul(units)?;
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

/// How long a window's bounds must stay the same before a change of size nobody's hand made is
/// over. The system moves an animating window in steps up to 33 ms apart on macOS 26.5
/// (measured), so two equal looks in a row aren't enough.
const SETTLE: Duration = Duration::from_millis(100);
/// How long a window may keep changing size on its own before it's followed again: no system
/// animation lasts that long, so it's an app resizing itself.
const HOLD_LIMIT: Duration = Duration::from_secs(1);

/// Whether a mouse button is down at a look: a hand may be moving or resizing the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mouse {
    Up,
    Down,
}

/// How a watch treats the changes of a window that stays on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pace {
    /// Each change is told.
    Following,
    /// Its size is changing with no mouse button down, since `since`: the system is animating
    /// it into the Dock, a tile or a zoom. Nothing is told until its bounds have stayed the
    /// same since `still` for [`SETTLE`], so he never rides the animation.
    Holding { since: Instant, still: Instant },
    /// It kept changing for [`HOLD_LIMIT`]: each change is told again, and nothing is held
    /// until its bounds have stayed the same since `still` for [`SETTLE`], whatever the mouse
    /// does meanwhile.
    Restless { still: Instant },
}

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
/// change it told, and while a mouse button stays down or a change of size is held.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Follow {
    sight: Sight,
    pace: Pace,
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
            pace: Pace::Following,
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
        self.pace != Pace::Following || self.lively.is_some_and(|until| now < until)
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

    /// The displays changed, so the same window may read as other facts now, or our own app was shown
    /// again and a window it had hidden before is still hidden: told as a move, since a look compares
    /// only the window. Nothing once it's gone.
    pub(crate) fn displays_changed(&mut self, now: Instant) -> Option<HostChange> {
        (self.sight != Sight::Gone).then(|| {
            self.stir(now);
            HostChange::Moved
        })
    }

    /// One poll: `seen` is the window's entry now, none once it's unlisted or another process's,
    /// `above` the nearest window of ours in front of it, and `mouse` whether a button is down.
    /// A change of its bounds or of `above` is told as a move: it moved, the host came
    /// forward over ours, or ours is in front of it again. A change of size with no button down
    /// is held back until it settles, and one that leaves the list is gone at once.
    pub(crate) fn poll(
        &mut self,
        seen: Option<&Listed>,
        above: Option<u32>,
        mouse: Mouse,
        now: Instant,
    ) -> Option<HostChange> {
        let restacked = std::mem::replace(&mut self.above, above) != above;
        let (sight, told) = match (self.sight, seen) {
            (Sight::Gone, _) => return None,
            (_, None) => (Sight::Gone, Some(HostChange::Gone)),
            (Sight::On(before), Some(window)) if window.on_screen => {
                let moved = self.paced(before, window.bounds, mouse, now);
                // A hold keeps a change of order back too; its end is always told.
                let restacked = restacked && !matches!(self.pace, Pace::Holding { .. });
                (
                    Sight::On(window.bounds),
                    moved.or(restacked.then_some(HostChange::Moved)),
                )
            }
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
        if !matches!((self.sight, sight), (Sight::On(_), Sight::On(_))) {
            self.pace = Pace::Following;
        }
        self.sight = sight;
        if told.is_some() {
            self.stir(now);
        }
        told
    }

    /// What a look tells of a window that stayed on screen, from `before` to `after`. The
    /// system animates a window into the Dock, a tile or a zoom by changing its size with no
    /// button down; following that would carry him along, so it's held until the bounds settle
    /// and then told once. A hand on the mouse resizes it for real, and ends any hold.
    #[expect(
        clippy::float_cmp,
        reason = "both are the list's own numbers, so any difference is a change"
    )]
    fn paced(
        &mut self,
        before: [f64; 4],
        after: [f64; 4],
        mouse: Mouse,
        now: Instant,
    ) -> Option<HostChange> {
        let moved = before != after;
        let pressed = mouse == Mouse::Down;
        let since = |at: Instant| now.saturating_duration_since(at);
        let still_since = |still: Instant| if moved { now } else { still };
        let (pace, told) = match self.pace {
            Pace::Holding { .. } if pressed => (Pace::Following, true),
            Pace::Following if before[2..] != after[2..] && !pressed => (
                Pace::Holding {
                    since: now,
                    still: now,
                },
                false,
            ),
            Pace::Following => (Pace::Following, moved),
            Pace::Holding {
                since: began,
                still,
            } => {
                let still = still_since(still);
                if since(still) >= SETTLE {
                    (Pace::Following, true)
                } else if since(began) >= HOLD_LIMIT {
                    (Pace::Restless { still }, true)
                } else {
                    (
                        Pace::Holding {
                            since: began,
                            still,
                        },
                        false,
                    )
                }
            }
            Pace::Restless { still } => {
                let still = still_since(still);
                let pace = if since(still) >= SETTLE {
                    Pace::Following
                } else {
                    Pace::Restless { still }
                };
                (pace, moved)
            }
        };
        self.pace = pace;
        told.then_some(HostChange::Moved)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    use super::{
        Follow, HOLD_LIMIT, LIVELY, Listed, Mouse, SETTLE, SPACE_GRACE, Shown, facts, front,
        must_order, ours_above, out_of_place, points, shown, under,
    };
    use crate::platform::host::{AboveError, Facts, HostChange, PhysicalRect};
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
    /// window that's off screen; take the one behind; for the window in front, answer from a
    /// list with an entry that couldn't be read, or pass over one without the on-screen flag.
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
        // The window in front is the same wherever the pointer is, which a release reads from a
        // list of the windows on screen: there the flag is optional, so window 3 is in front.
        assert_eq!(front(&list, 5, 7), Some(3));
        assert_eq!(front(&list, 5, 9), Some(1));
        assert_eq!(front(&list[..2], 2, 7), Some(0), "no other app's window");
        assert_eq!(front(&list, 6, 7), None, "an entry that couldn't be read");
        assert_eq!(front(&[], 0, 7), None, "an empty list says nothing");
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

    /// The facts and the pointer are in one space on every display: desktop points times the
    /// primary's scale, as the Mac dock gives its pointer. So a point on a window's bar is
    /// inside the bar's facts, and names that window, on a display of another scale too.
    /// Mutations: scale by the window's own display; move by its display's offset; don't undo
    /// the primary's scale in the pointer; give the DPI of the window's own display.
    #[test]
    fn a_point_on_the_bar_is_inside_the_bars_facts_on_a_display_of_another_scale() {
        // AppKit's y grows up from the primary's bottom; each screen keeps a 25 point menu bar.
        let visible = [[0.0, 0.0, 1000.0, 775.0], [1000.0, 200.0, 800.0, 575.0]];
        let beside = window(4, 9, 0, [1100.0, 100.0, 400.0, 300.0]);
        // The primary's scale, the other display's, and the dock's pointer on the bar.
        for (primary, other, pointer) in [(2, 1, [2600, 220]), (1, 2, [1300, 110])] {
            let desktop = Desktop::map(&[
                screen(1, [0.0, 0.0], [1000.0, 800.0], primary),
                screen(2, [1000.0, 0.0], [800.0, 600.0], other),
            ])
            .expect("maps");
            let units = i32::try_from(primary).expect("fits");
            assert_eq!(
                under(&[beside], 1, points(&desktop, pointer)),
                Some(beside),
                "{primary}x"
            );
            let read = facts(beside.bounds, &desktop, &visible).expect("reads");
            assert_eq!(
                read.frame,
                rect(1100 * units, 100 * units, 1500 * units, 400 * units)
            );
            assert_eq!(
                read.work_area,
                rect(1000 * units, 25 * units, 1800 * units, 600 * units)
            );
            let bar = read.title_bar.expect("a bar");
            assert_eq!(
                bar,
                rect(1100 * units, 100 * units, 1500 * units, 128 * units)
            );
            assert!(
                (bar.left..bar.right).contains(&pointer[0])
                    && (bar.top..bar.bottom).contains(&pointer[1]),
                "{primary}x: {pointer:?} in {bar:?}"
            );
            let dpi = 96 * u32::try_from(primary).expect("fits");
            assert_eq!((read.layout_dpi, read.monitor_dpi), (dpi, dpi));
            let filling = facts([1000.0, 0.0, 800.0, 600.0], &desktop, &visible).expect("reads");
            assert!(!filling.captioned, "{primary}x: it fills the other display");
        }
    }

    /// A 2x display beside a 1x primary has edges at half points, between two of the dock's
    /// units. A window zoomed to its work area there is exactly that work area, not a unit
    /// past it. Mutation: round the window's edges to the nearest unit.
    #[test]
    fn a_window_filling_its_work_area_between_units_stays_inside_it() {
        let desktop = Desktop::map(&[
            screen(1, [0.0, 0.0], [1000.0, 800.0], 1),
            screen(2, [1000.0, 0.0], [800.0, 600.0], 2),
        ])
        .expect("maps");
        // A 24.5 point menu bar and 60.5 points taken on the right of the second screen.
        let visible = [[0.0, 0.0, 1000.0, 775.0], [1000.0, 200.0, 739.5, 575.5]];
        let zoomed = facts([1000.0, 24.5, 739.5, 575.5], &desktop, &visible).expect("reads");
        assert_eq!(zoomed.work_area, rect(1000, 25, 1739, 600));
        assert_eq!(zoomed.frame, zoomed.work_area);
        assert!(zoomed.captioned);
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

    /// Ours is ordered only when it isn't already the nearest of ours in front, and never
    /// against a host that isn't on screen. Mutations: order against an off-screen host; order
    /// when ours is in front; don't order when another of ours is the nearest.
    #[test]
    fn ours_is_ordered_only_above_a_shown_host_it_is_not_already_in_front_of() {
        let host = window(4, 9, 0, AT);
        let [two, three] = [2, 3].map(|number| window(number, 7, 0, AT));
        let order = |list: &[Listed]| must_order(list, &host, 7, &[2]);
        assert_eq!(order(&[host, two]), Ok(true), "under it");
        assert_eq!(order(&[two, host]), Ok(false), "in front");
        assert_eq!(order(&[two, three, host]), Ok(true), "another of ours");
        let away = Listed {
            on_screen: false,
            ..host
        };
        assert_eq!(must_order(&[], &away, 7, &[2]), Err(AboveError));
        assert_eq!(must_order(&[two, away], &away, 7, &[2]), Err(AboveError));
    }

    /// Mutations: go by the list alone, which can still show a window that was just hidden; order
    /// one of ours against a host that isn't on screen.
    #[test]
    fn a_hidden_window_of_ours_is_out_of_place_wherever_the_list_has_it() {
        let host = window(4, 9, 0, AT);
        let two = window(2, 7, 0, AT);
        let three = window(3, 7, 0, AT);
        let away = |list: &[Listed], up: [bool; 2]| out_of_place(list, &host, 7, &[2, 3], &up);
        assert_eq!(away(&[two, three, host], [true, true]), Ok(false));
        for up in [[false, true], [true, false]] {
            assert_eq!(away(&[two, three, host], up), Ok(true), "one hidden");
        }
        assert_eq!(away(&[host, two, three], [true, true]), Ok(true), "under");
        let gone = Listed {
            on_screen: false,
            ..host
        };
        assert_eq!(out_of_place(&[], &gone, 7, &[2], &[false]), Err(AboveError));
    }

    /// Two of ours, front to back, over the host. Mutations: look only at the one nearest the
    /// host; look at each against the host; take them in either order; stop at another app's
    /// window between them.
    #[test]
    fn a_pair_of_ours_is_ordered_unless_both_are_there_in_their_own_order() {
        let host = window(4, 9, 0, AT);
        let [front, back, other] = [2, 3, 5].map(|number| window(number, 7, 0, AT));
        let kept = window(6, 9, 0, AT);
        let order = |list: &[Listed]| must_order(list, &host, 7, &[2, 3]);
        assert_eq!(order(&[front, back, host]), Ok(false), "there");
        assert_eq!(order(&[front, kept, back, kept, host]), Ok(false), "there");
        assert_eq!(order(&[back, front, host]), Ok(true), "the wrong way round");
        assert_eq!(order(&[back, host, front]), Ok(true), "the front one under");
        assert_eq!(order(&[front, host, back]), Ok(true), "the back one under");
        assert_eq!(order(&[front, other, back, host]), Ok(true), "one between");
        assert_eq!(order(&[front, back, other, host]), Ok(true), "one under");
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
        let mut look =
            |list: &[Listed]| follow.poll(Some(&host), ours_above(list, 4, 7), Mouse::Up, start);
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
        assert_eq!(follow.poll(Some(&still), Some(2), Mouse::Up, start), None);
        assert_eq!(
            follow.poll(Some(&still), None, Mouse::Up, start),
            Some(HostChange::Moved),
            "the host came forward"
        );
        assert_eq!(
            follow.poll(Some(&still), None, Mouse::Up, start),
            None,
            "told once"
        );
        assert_eq!(
            follow.poll(Some(&still), Some(2), Mouse::Up, start),
            Some(HostChange::Moved),
            "ours is back above it"
        );
        assert_eq!(
            follow.poll(Some(&still), Some(5), Mouse::Up, start),
            Some(HostChange::Moved),
            "another window of ours is the nearest now"
        );
        assert_eq!(follow.poll(Some(&still), Some(5), Mouse::Up, start), None);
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
        assert_eq!(follow.poll(Some(&still), None, Mouse::Up, start), None);
        assert_eq!(
            follow.poll(Some(&moved), None, Mouse::Up, start),
            Some(HostChange::Moved)
        );
        assert_eq!(
            follow.poll(Some(&moved), None, Mouse::Up, start),
            None,
            "told once"
        );
        assert_eq!(
            follow.poll(None, None, Mouse::Up, start),
            Some(HostChange::Gone)
        );
        assert_eq!(follow.poll(None, None, Mouse::Up, start), None, "told once");
        assert_eq!(
            follow.poll(Some(&still), None, Mouse::Up, start),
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
        assert_eq!(
            moving.poll(Some(&window(4, 9, 0, AT)), None, Mouse::Up, start),
            None
        );
        assert!(!moving.lively(start), "a look that saw nothing");
        let moved = window(4, 9, 0, [11.0, 20.0, 300.0, 200.0]);
        assert_eq!(
            moving.poll(Some(&moved), None, Mouse::Up, start),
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
            follow.poll(Some(&off), None, Mouse::Up, start),
            Some(HostChange::Moved)
        );
        let before = start + SPACE_GRACE.saturating_sub(Duration::from_millis(1));
        assert_eq!(follow.poll(Some(&off), None, Mouse::Up, before), None);
        assert_eq!(
            follow.poll(Some(&off), None, Mouse::Up, start + SPACE_GRACE),
            Some(HostChange::Gone)
        );
        assert_eq!(
            follow.poll(Some(&off), None, Mouse::Up, start + SPACE_GRACE * 2),
            None
        );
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
                follow.poll(Some(&off), None, Mouse::Up, start),
                Some(HostChange::Moved)
            );
            if !notice_first {
                follow.space_changed(start + SPACE_GRACE / 2);
            }
            assert_eq!(
                follow.poll(Some(&off), None, Mouse::Up, later),
                None,
                "{notice_first}"
            );
            assert_eq!(
                follow.poll(Some(&window(4, 9, 0, AT)), None, Mouse::Up, later),
                Some(HostChange::Moved),
                "{notice_first}"
            );
        }
        let mut stale = follow(start);
        stale.space_changed(start);
        let left = start + SPACE_GRACE;
        assert_eq!(
            stale.poll(Some(&off), None, Mouse::Up, left),
            Some(HostChange::Moved)
        );
        assert_eq!(
            stale.poll(Some(&off), None, Mouse::Up, left + SPACE_GRACE),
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
        assert_eq!(
            follow.poll(None, None, Mouse::Up, start),
            Some(HostChange::Gone)
        );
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
                follow.poll(Some(&off), None, Mouse::Up, start),
                Some(HostChange::Moved)
            );
            follow
        };
        let mut late = left(start);
        assert_eq!(late.poll(Some(&off), None, Mouse::Up, before), None);
        late.space_changed(end + tick * 50);
        assert_eq!(
            late.poll(Some(&off), None, Mouse::Up, end + tick * 250),
            Some(HostChange::Gone),
            "no look came between the grace's end and the notice"
        );
        let mut edge = left(start);
        edge.space_changed(end);
        assert_eq!(
            edge.poll(Some(&off), None, Mouse::Up, end),
            Some(HostChange::Gone)
        );
        let mut inside = left(start);
        inside.space_changed(before);
        assert_eq!(
            inside.poll(Some(&off), None, Mouse::Up, end + SPACE_GRACE * 4),
            None,
            "heard in time"
        );
        let mut armed = Follow::new(&off, None, start);
        assert_eq!(armed.poll(Some(&off), None, Mouse::Up, before), None);
        assert_eq!(
            armed.poll(Some(&off), None, Mouse::Up, end),
            Some(HostChange::Gone)
        );
        let mut explained = Follow::new(&off, None, start);
        explained.space_changed(start + tick);
        assert_eq!(
            explained.poll(Some(&off), None, Mouse::Up, end + SPACE_GRACE),
            None
        );
    }

    fn sized(left: f64, width: f64) -> Listed {
        window(4, 9, 0, [left, 20.0, width, 200.0])
    }

    /// A minimize: the window shrinks toward the Dock in steps with no button down, then
    /// leaves the list. Nothing is told while it shrinks, so he doesn't ride it down, the looks
    /// stay fast, and he's sent home the moment it's unlisted.
    /// Mutations: never hold; a hold doesn't keep the looks fast; tell a change of order during
    /// a hold.
    #[test]
    fn a_window_shrinking_into_the_dock_is_held_and_then_gone() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut follow = Follow::new(&sized(10.0, 300.0), None, start);
        for (at, width) in [
            (17, 280.0),
            (46, 240.0),
            (58, 190.0),
            (88, 120.0),
            (300, 40.0),
        ] {
            assert_eq!(
                follow.poll(Some(&sized(10.0, width)), None, Mouse::Up, start + ms(at)),
                None,
                "{at}"
            );
        }
        assert!(follow.lively(start + ms(300)), "held, so still looked at");
        assert_eq!(
            follow.poll(
                Some(&sized(10.0, 40.0)),
                Some(2),
                Mouse::Up,
                start + ms(305)
            ),
            None,
            "a change of order waits for the hold's end too"
        );
        assert_eq!(
            follow.poll(None, None, Mouse::Up, start + ms(310)),
            Some(HostChange::Gone)
        );
    }

    /// A tile or zoom: the window changes size in steps up to 30 ms apart, and looks between
    /// two steps see the same bounds. Nothing is told until the bounds have been the same for
    /// the settle time; then one move is told and the window is followed again.
    /// Mutations: settle on two equal looks; settle one tick early; never settle.
    #[test]
    fn a_window_that_settles_into_a_tile_is_told_once_it_is_still() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut follow = Follow::new(&sized(10.0, 300.0), None, start);
        let mut look = |left, width, at| {
            follow.poll(Some(&sized(left, width)), None, Mouse::Up, start + ms(at))
        };
        assert_eq!(look(10.0, 400.0, 10), None);
        assert_eq!(
            look(10.0, 400.0, 18),
            None,
            "the same bounds between two steps"
        );
        assert_eq!(look(5.0, 500.0, 40), None);
        assert_eq!(look(0.0, 720.0, 70), None, "the last step");
        assert_eq!(look(0.0, 720.0, 78), None);
        let settled = 70 + u64::try_from(SETTLE.as_millis()).expect("fits");
        assert_eq!(look(0.0, 720.0, settled - 1), None);
        assert_eq!(look(0.0, 720.0, settled), Some(HostChange::Moved));
        assert_eq!(look(0.0, 720.0, settled + 8), None, "told once");
        assert_eq!(
            look(40.0, 720.0, settled + 300),
            Some(HostChange::Moved),
            "a move with no change of size is followed as before"
        );
    }

    /// A window that keeps resizing itself isn't held past the limit: it's told then, each
    /// change after it is told, and only once it has been still can a change be held again.
    /// A press doesn't end that: only stillness does.
    /// Mutations: no limit; the limit one tick early; hold again straight after the limit;
    /// let a press end the lockout.
    #[test]
    fn a_window_still_changing_after_the_limit_is_followed_again() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let limit = u64::try_from(HOLD_LIMIT.as_millis()).expect("fits");
        let mut follow = Follow::new(&sized(10.0, 300.0), None, start);
        let mut width = 300.0;
        let mouse = Cell::new(Mouse::Up);
        let mut look = |grow: f64, at| {
            width += grow;
            follow.poll(Some(&sized(10.0, width)), None, mouse.get(), start + ms(at))
        };
        for at in (0..limit).step_by(50) {
            assert_eq!(look(1.0, at), None, "{at}");
        }
        assert_eq!(look(1.0, limit - 1), None);
        assert_eq!(look(1.0, limit), Some(HostChange::Moved), "the limit");
        mouse.set(Mouse::Down);
        assert_eq!(look(1.0, limit + 8), Some(HostChange::Moved), "a press");
        mouse.set(Mouse::Up);
        assert_eq!(
            look(1.0, limit + 16),
            Some(HostChange::Moved),
            "the press didn't let the next change be held"
        );
        assert_eq!(look(1.0, limit + 50), Some(HostChange::Moved));
        assert_eq!(look(0.0, limit + 60), None, "nothing changed");
        assert_eq!(look(1.0, limit + 100), Some(HostChange::Moved));
        let still = limit + 100 + u64::try_from(SETTLE.as_millis()).expect("fits");
        assert_eq!(look(0.0, still), None, "still at last");
        assert_eq!(look(1.0, still + 10), None, "so a new change is held");
    }

    /// A resize by hand has a button down: every step is told, and nothing is held. A press
    /// during a hold ends it at once.
    /// Mutations: hold with a button down; a press doesn't end a hold.
    #[test]
    fn a_resize_by_hand_is_followed_and_a_press_ends_a_hold() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut dragged = Follow::new(&sized(10.0, 300.0), None, start);
        for (at, width) in [(8, 310.0), (16, 330.0), (24, 360.0)] {
            assert_eq!(
                dragged.poll(Some(&sized(10.0, width)), None, Mouse::Down, start + ms(at)),
                Some(HostChange::Moved),
                "{at}"
            );
        }
        let mut held = Follow::new(&sized(10.0, 300.0), None, start);
        let grown = sized(10.0, 400.0);
        assert_eq!(
            held.poll(Some(&grown), None, Mouse::Up, start + ms(8)),
            None
        );
        assert_eq!(
            held.poll(Some(&grown), None, Mouse::Down, start + ms(16)),
            Some(HostChange::Moved),
            "the press"
        );
        assert_eq!(
            held.poll(Some(&sized(10.0, 420.0)), None, Mouse::Down, start + ms(24)),
            Some(HostChange::Moved)
        );
    }
}
