//! The label page's packing, shared by the shell's renderer, which rasters one picture's labels
//! into the page, and preparation, which admits a picture only when its labels all fit there.

use std::fmt;

use super::Prim;
use crate::limits::{LABEL_PAGE, MAX_PAGE_LABELS};

/// Pixels a label's halo reaches past its ink.
pub const LABEL_HALO: u16 = 2;

/// A label's cell on the page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LabelCell {
    /// `[width, height]`, its margins included.
    pub size: [u16; 2],
    /// Its margin left of its ink and above it, `[columns, rows]`; the same lies right and below.
    pub inset: [u16; 2],
}

/// A cell's size tells a label's: nothing.
impl fmt::Debug for LabelCell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LabelCell")
    }
}

/// The cell a label measured at `size` logical pixels takes: rounded up to whole pixels with a
/// pixel of margin on every side, and up to `halo` more, [`LABEL_HALO`] for a haloed label, as
/// much as the page leaves, so a halo never narrows what a label may be. None when it can't be
/// a page's cell.
#[must_use]
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a whole value, checked to be in range first"
)]
pub fn label_cell(size: [f32; 2], halo: u16) -> Option<LabelCell> {
    let axis = |value: f32, page: u16| {
        let ink = value.ceil();
        if !(0.0..=f32::from(u16::MAX - 2)).contains(&ink) {
            return None;
        }
        let ink = ink as u16;
        let spare = page.saturating_sub(ink + 2) / 2;
        let inset = 1 + spare.min(halo);
        Some((ink + 2 * inset, inset))
    };
    let (width, left) = axis(size[0], LABEL_PAGE[0])?;
    let (height, top) = axis(size[1], LABEL_PAGE[1])?;
    Some(LabelCell {
        size: [width, height],
        inset: [left, top],
    })
}

/// Whether an item's own fill backs its labels, so its halo, which is for ink with no backing,
/// leaves them alone.
#[must_use]
pub fn backs_its_labels(primitives: &[Prim]) -> bool {
    primitives
        .iter()
        .any(|prim| matches!(prim, Prim::Fill { .. } | Prim::Rect { fill: Some(_), .. }))
}

/// Whether an item paints the ground its own words read on: a fill of at least half opacity. A
/// weaker one is a tint, such as an emphasised row's, whose words read on what is under the item.
#[must_use]
pub fn grounds_its_labels(primitives: &[Prim]) -> bool {
    primitives.iter().any(|prim| match prim {
        Prim::Fill { color, .. }
        | Prim::Rect {
            fill: Some(color), ..
        } => color.opacity >= 0.5,
        _ => false,
    })
}

/// The page's rows: cells pack left to right, and a cell that doesn't fit its row starts the
/// next one, below that row's tallest cell.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Shelf {
    at: [u16; 2],
    row: u16,
    labels: usize,
}

impl Shelf {
    /// A page with nothing on it.
    pub const EMPTY: Self = Self {
        at: [0, 0],
        row: 0,
        labels: 0,
    };

    /// Where a cell of `size` goes, or none past [`MAX_PAGE_LABELS`] cells or when the page
    /// can't take it; a refusal moves nothing.
    pub fn place(&mut self, [width, height]: [u16; 2]) -> Option<[u16; 2]> {
        let (at, row) = if width <= LABEL_PAGE[0].saturating_sub(self.at[0]) {
            (self.at, self.row)
        } else {
            ([0, self.at[1].saturating_add(self.row)], 0)
        };
        if self.labels >= MAX_PAGE_LABELS
            || width > LABEL_PAGE[0]
            || height > LABEL_PAGE[1].saturating_sub(at[1])
        {
            return None;
        }
        self.at = [at[0] + width, at[1]];
        self.row = row.max(height);
        self.labels += 1;
        Some(at)
    }
}

/// Where cells sit tells a label's size: the count only.
impl fmt::Debug for Shelf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shelf")
            .field("labels", &self.labels)
            .finish_non_exhaustive()
    }
}

impl Default for Shelf {
    fn default() -> Self {
        Self::EMPTY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_rounds_up_and_adds_its_margin() {
        let size = |size, halo| label_cell(size, halo).map(|cell| cell.size);
        assert_eq!(size([0.0, 0.0], 0), Some([2, 2]));
        assert_eq!(size([10.2, 19.0], 0), Some([13, 21]));
        assert_eq!(size([2046.0, 318.0], 0), Some([2048, 320]));
        assert_eq!(size([65_533.0, 1.0], 0), Some([65_535, 3]));
        for halo in [0, LABEL_HALO] {
            assert_eq!(size([f32::NAN, 1.0], halo), None);
            assert_eq!(size([1.0, f32::INFINITY], halo), None);
            assert_eq!(size([-3.5, 1.0], halo), None);
            assert_eq!(size([65_534.0, 1.0], halo), None);
        }
    }

    #[test]
    fn a_halo_widens_the_margin_by_two_as_far_as_the_page_leaves() {
        let cell = |size| label_cell(size, LABEL_HALO).map(|cell| (cell.size, cell.inset));
        assert_eq!(cell([10.2, 19.0]), Some(([17, 25], [3, 3])));
        assert_eq!(cell([2042.0, 314.0]), Some(([2048, 320], [3, 3])));
        assert_eq!(
            cell([2043.0, 315.0]),
            Some(([2047, 319], [2, 2])),
            "a pixel each side is all the page leaves"
        );
        assert_eq!(cell([2046.0, 318.0]), Some(([2048, 320], [1, 1])));
        assert_eq!(
            cell([3000.0, 400.0]),
            Some(([3002, 402], [1, 1])),
            "past the page, as without a halo"
        );
        assert_eq!(
            label_cell([10.2, 19.0], 0).map(|cell| cell.inset),
            Some([1, 1])
        );
    }

    #[test]
    fn a_fill_or_a_filled_rect_backs_an_item_s_labels_and_a_border_or_a_line_does_not() {
        let paint = crate::display::Paint::from(crate::theme::Theme::light().fg);
        let rect = |fill| Prim::Rect {
            rect: crate::geom::Rect::default(),
            radius: 0.0,
            fill,
            border: Some((paint, 1.0)),
        };
        assert!(!backs_its_labels(&[]));
        assert!(!backs_its_labels(&[rect(None)]));
        assert!(backs_its_labels(&[rect(Some(paint))]));
        assert!(backs_its_labels(&[Prim::Fill {
            points: std::sync::Arc::from([]),
            color: paint,
        }]));
    }

    #[test]
    fn debug_prints_the_count_not_where_cells_sit() {
        let mut shelf = Shelf::EMPTY;
        assert_eq!(shelf.place([1234, 56]), Some([0, 0]));
        assert_eq!(format!("{shelf:?}"), "Shelf { labels: 1, .. }");
    }

    #[test]
    fn a_row_takes_the_page_width_exactly_and_a_pixel_more_starts_the_next() {
        let mut shelf = Shelf::EMPTY;
        assert_eq!(shelf.place([1024, 10]), Some([0, 0]));
        assert_eq!(shelf.place([1024, 20]), Some([1024, 0]));
        assert_eq!(
            shelf.place([1, 5]),
            Some([0, 20]),
            "below the row's tallest cell"
        );
        assert_eq!(shelf.place([2048, 5]), Some([0, 25]));
    }

    #[test]
    fn the_page_takes_its_last_row_exactly_and_refuses_one_past_it_moving_nothing() {
        let mut shelf = Shelf::EMPTY;
        assert_eq!(shelf.place([2048, 300]), Some([0, 0]));
        assert_eq!(shelf.place([10, 21]), None, "a pixel past the bottom");
        assert_eq!(shelf.place([2049, 1]), None, "wider than the page");
        assert_eq!(
            shelf.place([10, 20]),
            Some([0, 300]),
            "the refusals moved nothing"
        );
        assert_eq!(shelf.place([2, 2]), Some([10, 300]));
        assert_eq!(shelf.place([2048, 1]), None, "nothing below the last row");
    }

    #[test]
    fn many_tiny_cells_stop_at_the_reservation_while_the_page_has_room() {
        let mut shelf = Shelf::EMPTY;
        let placed: Vec<_> = (0..MAX_PAGE_LABELS).map(|_| shelf.place([2, 2])).collect();
        assert!(placed.iter().all(Option::is_some));
        assert_eq!(
            placed.last(),
            Some(&Some([2046, 6])),
            "four full rows of 1,024"
        );
        assert_eq!(shelf.place([2, 2]), None, "one past the reservation");
    }
}
