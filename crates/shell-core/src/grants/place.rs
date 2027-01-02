//! Where a helper goes over another app's window: inside its bottom right corner, on the display
//! that holds most of the window, or nowhere. Desktop points with the origin at the primary
//! display's top left and y growing down, as `NativeShell`'s `displays()` and the system's window
//! list give them.

/// A rectangle in desktop points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    fn right(self) -> f32 {
        self.x + self.width
    }

    fn bottom(self) -> f32 {
        self.y + self.height
    }

    /// Every edge is a number: a sampler's NaN or infinity is never placed against or followed.
    pub(super) fn is_finite(self) -> bool {
        [self.x, self.y, self.width, self.height]
            .into_iter()
            .all(f32::is_finite)
    }

    /// How much of `self` lies in `other`; zero when they don't meet.
    pub(super) fn overlap(self, other: Self) -> f32 {
        let width = (self.right().min(other.right()) - self.x.max(other.x)).max(0.0);
        let height = (self.bottom().min(other.bottom()) - self.y.max(other.y)).max(0.0);
        width * height
    }
}

/// Between the helper and the window's edges, and the edges of the display's visible area.
pub const INSET: f32 = 8.0;
/// How much of the window stays clear above the helper: a pane's title, its description and the
/// first rows of its list.
pub const CLEAR: f32 = 240.0;

/// The top left of a helper `[width, height]` inside `window`'s bottom right corner, inset from
/// both edges, then clamped on both axes into the inset visible area of the one of `displays` that
/// holds most of the window. None when the window is on no display, the helper is wider than the
/// window or the area, or less than [`CLEAR`] of the window would show above it.
pub fn place(window: Area, [width, height]: [f32; 2], displays: &[Area]) -> Option<[f32; 2]> {
    if !(window.is_finite() && width.is_finite() && height.is_finite()) {
        return None;
    }
    let display = displays
        .iter()
        .filter(|display| display.is_finite())
        .map(|&display| (window.overlap(display), display))
        .filter(|(shared, _)| *shared > 0.0)
        .max_by(|(a, _), (b, _)| a.total_cmp(b))?
        .1;
    let room = Area {
        x: display.x + INSET,
        y: display.y + INSET,
        width: display.width - 2.0 * INSET,
        height: display.height - 2.0 * INSET,
    };
    if width > room.width.min(window.width - 2.0 * INSET) || height > room.height {
        return None;
    }
    let x = (window.right() - INSET - width).clamp(room.x, room.right() - width);
    let y = (window.bottom() - INSET - height).clamp(room.y, room.bottom() - height);
    (y - window.y >= CLEAR).then_some([x, y])
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn area(x: f32, y: f32, width: f32, height: f32) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    /// Shelby's built-in display, under the menu bar.
    const BUILT_IN: Area = area(0.0, 33.0, 1728.0, 1084.0);
    const HELPER: [f32; 2] = [484.0, 112.0];

    /// Mutations: put it under the window as it was, align left edges, or drop an inset.
    #[test]
    fn the_helper_lies_inside_the_window_s_bottom_right_corner() {
        let window = area(500.0, 200.0, 715.0, 600.0);
        assert_eq!(place(window, HELPER, &[BUILT_IN]), Some([723.0, 680.0]));
    }

    /// A window whose bottom hangs under the display keeps its helper on the display, higher over
    /// the pane, until too little of the pane would stay clear above it; a short window is the
    /// same. Mutations: leave the helper off the display, or cover the top of the pane.
    #[test]
    fn the_helper_rides_up_a_window_that_leaves_the_display_until_the_pane_would_be_covered() {
        let bottom = 33.0 + 1084.0 - 8.0;
        let low = area(500.0, 700.0, 715.0, 600.0);
        assert_eq!(
            place(low, HELPER, &[BUILT_IN]),
            Some([723.0, bottom - 112.0])
        );
        let exactly = area(500.0, bottom - 112.0 - CLEAR, 715.0, 600.0);
        assert!(place(exactly, HELPER, &[BUILT_IN]).is_some());
        let lower = area(500.0, bottom - 112.0 - CLEAR + 1.0, 715.0, 600.0);
        assert_eq!(place(lower, HELPER, &[BUILT_IN]), None);
        let short = area(500.0, 200.0, 715.0, CLEAR + 112.0 + 8.0 - 1.0);
        assert_eq!(place(short, HELPER, &[BUILT_IN]), None);
    }

    /// Mutation: clamp before the inset, or on one axis only.
    #[test]
    fn a_window_past_the_left_edge_keeps_the_helper_inside_the_inset() {
        let window = area(-600.0, 200.0, 715.0, 600.0);
        assert_eq!(place(window, HELPER, &[BUILT_IN]), Some([8.0, 680.0]));
    }

    /// Mutation: pick the first display the window touches, or compare widths only.
    #[test]
    fn the_display_holding_most_of_the_window_wins_with_negative_origins() {
        let left = area(-1920.0, -200.0, 1920.0, 1080.0);
        let window = area(-900.0, 100.0, 1000.0, 500.0);
        assert_eq!(
            place(window, HELPER, &[BUILT_IN, left]),
            Some([-492.0, 480.0])
        );
        let mostly_right = area(-400.0, 100.0, 1000.0, 500.0);
        assert_eq!(
            place(mostly_right, HELPER, &[left, BUILT_IN]),
            Some([108.0, 480.0])
        );
    }

    /// A display stacked above the primary: wider than tall overlap must not decide alone.
    /// Mutation: compare widths instead of areas.
    #[test]
    fn stacked_displays_choose_by_area_not_width() {
        let above = area(0.0, -1080.0, 1920.0, 1080.0);
        let window = area(400.0, -100.0, 800.0, 700.0);
        assert_eq!(
            place(window, HELPER, &[BUILT_IN, above]),
            Some([708.0, 480.0])
        );
    }

    /// Mutation: drop either fit check.
    #[test]
    fn a_window_or_a_work_area_narrower_than_the_helper_gets_none() {
        let narrow = area(500.0, 200.0, 484.0 + 15.0, 600.0);
        assert_eq!(place(narrow, HELPER, &[BUILT_IN]), None);
        let small = area(0.0, 0.0, 480.0, 900.0);
        assert_eq!(place(area(0.0, 0.0, 715.0, 600.0), HELPER, &[small]), None);
    }

    #[test]
    fn off_every_display_or_unmeasured_gets_none() {
        assert_eq!(
            place(area(5000.0, 0.0, 715.0, 600.0), HELPER, &[BUILT_IN]),
            None
        );
        assert_eq!(place(area(10.0, 50.0, 715.0, 600.0), HELPER, &[]), None);
        assert_eq!(
            place(
                area(10.0, 50.0, 715.0, 600.0),
                [f32::NAN, 112.0],
                &[BUILT_IN]
            ),
            None
        );
    }

    /// A NaN origin used to panic in `clamp`. Mutations: take a display or a window that isn't all
    /// numbers.
    #[test]
    fn bounds_that_arent_numbers_are_never_placed_against() {
        let window = area(500.0, 200.0, 715.0, 600.0);
        let broken = area(f32::NAN, 33.0, 1728.0, 1084.0);
        assert_eq!(place(window, HELPER, &[broken]), None);
        assert_eq!(
            place(window, HELPER, &[broken, BUILT_IN]),
            Some([723.0, 680.0])
        );
        assert_eq!(
            place(area(0.0, 33.0, f32::INFINITY, 1084.0), HELPER, &[BUILT_IN]),
            None
        );
        assert_eq!(
            place(area(f32::NAN, 200.0, 715.0, 600.0), HELPER, &[BUILT_IN]),
            None
        );
        assert_eq!(place(window, [f32::NEG_INFINITY, 112.0], &[BUILT_IN]), None);
    }
}
