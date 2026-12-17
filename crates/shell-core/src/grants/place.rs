//! Where a helper goes beside another app's window: under it with right edges aligned, else over
//! it, else nowhere, on the display that holds most of the window. Desktop points with the origin
//! at the primary display's top left and y growing down, as `NativeShell`'s `displays()` and the
//! system's window list give them.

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
    fn overlap(self, other: Self) -> f32 {
        let width = (self.right().min(other.right()) - self.x.max(other.x)).max(0.0);
        let height = (self.bottom().min(other.bottom()) - self.y.max(other.y)).max(0.0);
        width * height
    }
}

/// Between the helper and the window it sits beside.
pub const GAP: f32 = 8.0;
/// Between the helper and the edge of the display's visible area.
pub const INSET: f32 = 8.0;

/// The top left of a helper `[width, height]` beside `window`, inside the visible area of the one
/// of `displays` that holds most of the window, inset first and then clamped on both axes. None
/// when the window is on no display, or the helper fits neither under nor over it.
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
    let fits = width <= room.width && height <= room.height;
    if !fits {
        return None;
    }
    let under = window.bottom() + GAP;
    let over = window.y - GAP - height;
    let y = if under + height <= room.bottom() {
        under
    } else if over >= room.y {
        over
    } else {
        return None;
    };
    Some([
        (window.right() - width).clamp(room.x, room.right() - width),
        y.clamp(room.y, room.bottom() - height),
    ])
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
    const HELPER: [f32; 2] = [320.0, 96.0];

    /// Mutations: align left edges, or drop the gap.
    #[test]
    fn the_helper_goes_under_the_window_with_right_edges_aligned() {
        let window = area(500.0, 200.0, 715.0, 600.0);
        assert_eq!(place(window, HELPER, &[BUILT_IN]), Some([895.0, 808.0]));
    }

    /// Mutations: allow the helper into the inset, or try over before under.
    #[test]
    fn with_no_room_under_it_goes_over_the_window() {
        let window = area(500.0, 450.0, 715.0, 600.0);
        assert_eq!(place(window, HELPER, &[BUILT_IN]), Some([895.0, 346.0]));
        let exactly = area(
            500.0,
            33.0 + 1084.0 - 8.0 - 96.0 - 8.0 - 600.0,
            715.0,
            600.0,
        );
        assert_eq!(
            place(exactly, HELPER, &[BUILT_IN]),
            Some([895.0, 33.0 + 1084.0 - 8.0 - 96.0]),
            "under fits to the point"
        );
    }

    /// Mutation: cover the window when neither side fits.
    #[test]
    fn a_window_too_tall_for_either_side_gets_no_helper() {
        let window = area(500.0, 120.0, 715.0, 900.0);
        assert_eq!(place(window, HELPER, &[BUILT_IN]), None);
    }

    /// Mutation: clamp before the inset, or on one axis only.
    #[test]
    fn a_window_at_the_left_edge_keeps_the_helper_inside_the_inset() {
        let window = area(-100.0, 200.0, 300.0, 400.0);
        assert_eq!(place(window, HELPER, &[BUILT_IN]), Some([8.0, 608.0]));
    }

    /// Mutation: pick the first display the window touches, or compare widths only.
    #[test]
    fn the_display_holding_most_of_the_window_wins_with_negative_origins() {
        let left = area(-1920.0, -200.0, 1920.0, 1080.0);
        let window = area(-400.0, 100.0, 700.0, 300.0);
        assert_eq!(
            place(window, HELPER, &[BUILT_IN, left]),
            Some([-328.0, 408.0])
        );
        let mostly_right = area(-200.0, 100.0, 700.0, 300.0);
        assert_eq!(
            place(mostly_right, HELPER, &[left, BUILT_IN]),
            Some([180.0, 408.0])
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
            Some([880.0, 608.0])
        );
    }

    /// Mutation: drop the fit check.
    #[test]
    fn a_work_area_smaller_than_the_helper_gets_none() {
        let small = area(0.0, 0.0, 300.0, 600.0);
        assert_eq!(place(area(0.0, 0.0, 100.0, 100.0), HELPER, &[small]), None);
    }

    #[test]
    fn off_every_display_or_unmeasured_gets_none() {
        assert_eq!(
            place(area(5000.0, 0.0, 100.0, 100.0), HELPER, &[BUILT_IN]),
            None
        );
        assert_eq!(place(area(10.0, 50.0, 100.0, 100.0), HELPER, &[]), None);
        assert_eq!(
            place(
                area(10.0, 50.0, 100.0, 100.0),
                [f32::NAN, 96.0],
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
            Some([895.0, 808.0])
        );
        assert_eq!(
            place(area(0.0, 33.0, f32::INFINITY, 1084.0), HELPER, &[BUILT_IN]),
            None
        );
        assert_eq!(
            place(area(f32::NAN, 200.0, 715.0, 600.0), HELPER, &[BUILT_IN]),
            None
        );
        assert_eq!(place(window, [f32::NEG_INFINITY, 96.0], &[BUILT_IN]), None);
    }
}
