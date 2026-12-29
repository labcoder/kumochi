//! Physical work-area geometry shared by the dock, its overlay and its panel.

use kumochi_protocol::message::{DockEdge, DockPosition, Permille};

pub mod peek;

/// A named work-area anchor or a point along one edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Position {
    TopLeft,
    #[default]
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
    Along {
        edge: DockEdge,
        permille: Permille,
    },
}

impl Position {
    pub const ALL: [Self; 9] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::MiddleLeft,
        Self::Center,
        Self::MiddleRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];

    fn standard_axes(self) -> (i32, i32) {
        match self {
            Self::TopLeft => (0, 0),
            Self::TopCenter => (1, 0),
            Self::TopRight => (2, 0),
            Self::MiddleLeft => (0, 1),
            Self::Center => (1, 1),
            Self::MiddleRight => (2, 1),
            Self::BottomLeft => (0, 2),
            Self::BottomCenter => (1, 2),
            Self::BottomRight => (2, 2),
            Self::Along { edge, permille } => {
                let column = match permille.get() {
                    0..=250 => 0,
                    251..=750 => 1,
                    _ => 2,
                };
                match edge {
                    DockEdge::Top => (column, 0),
                    DockEdge::Bottom => (column, 2),
                    DockEdge::Left => (0, 1),
                    DockEdge::Right => (2, 1),
                }
            }
        }
    }

    /// Which way the dock lies from the middle of its work area: across then down, each -1, 0
    /// or 1. `Center` is `[0, 0]`.
    pub fn toward(self) -> [i8; 2] {
        let sign = |axis: i32| i8::try_from(axis - 1).unwrap_or(0);
        let (column, row) = self.standard_axes();
        [sign(column), sign(row)]
    }

    /// The nearest named position on the same edge, with ties toward the lower permille.
    pub fn standard_index(self) -> usize {
        let (column, row) = self.standard_axes();
        usize::try_from(row * 3 + column).expect("the position grid has nine nonnegative indexes")
    }
}

impl Position {
    /// What a drag released with the bar's centre at `centre` saves. `centre` is in physical
    /// screen pixels along `edge`. It is clamped to the edge's usable span first; then the nearest
    /// named place within 24 logical pixels wins, a tie going to the lower permille; otherwise
    /// the point itself is kept. Distances are measured to the places' exact centres; only
    /// painting rounds. An empty edge or an unusable scale saves nothing.
    pub fn snapped(
        edge: DockEdge,
        centre: i32,
        area: [i32; 4],
        scale: f32,
    ) -> Option<DockPosition> {
        const END: Permille = Permille::MAX;
        let [x, y, width, height] = area;
        let (origin, span, named): (i32, i32, &[(Permille, DockPosition)]) = match edge {
            DockEdge::Top => (
                x,
                width,
                &[
                    (Permille::ZERO, DockPosition::TopLeft),
                    (Permille::MID, DockPosition::TopCenter),
                    (END, DockPosition::TopRight),
                ],
            ),
            DockEdge::Bottom => (
                x,
                width,
                &[
                    (Permille::ZERO, DockPosition::BottomLeft),
                    (Permille::MID, DockPosition::BottomCenter),
                    (END, DockPosition::BottomRight),
                ],
            ),
            DockEdge::Left => (y, height, &[(Permille::MID, DockPosition::MiddleLeft)]),
            DockEdge::Right => (y, height, &[(Permille::MID, DockPosition::MiddleRight)]),
        };
        if span <= 0 || !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        let scale = f64::from(scale);
        let place = |permille| along_exact(span, scale, permille);
        let along =
            (f64::from(centre) - f64::from(origin)).clamp(place(Permille::ZERO), place(END));
        let nearest = named
            .iter()
            .map(|&(permille, named)| ((along - place(permille)).abs(), named))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((distance, named)) = nearest
            && distance <= 24.0 * scale
        {
            return Some(named);
        }
        Some(DockPosition::Along {
            edge,
            permille: permille(along, span, scale),
        })
    }
}

pub(super) fn permille(along: f64, span: i32, scale: f64) -> Permille {
    let margin = end_margin(span, scale);
    let usable = f64::from(span) - 2.0 * margin;
    let fraction = if usable > 0.0 {
        ((along - margin) / usable).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let thousandths = u16::try_from(rounded(fraction * f64::from(Permille::MAX.get())))
        .expect("a clamped permille fits u16");
    Permille::new(thousandths).expect("a clamped permille is within the span")
}

impl From<DockPosition> for Position {
    fn from(position: DockPosition) -> Self {
        match position {
            DockPosition::TopLeft => Self::TopLeft,
            DockPosition::TopCenter => Self::TopCenter,
            DockPosition::TopRight => Self::TopRight,
            DockPosition::MiddleLeft => Self::MiddleLeft,
            DockPosition::Center => Self::Center,
            DockPosition::MiddleRight => Self::MiddleRight,
            DockPosition::BottomLeft => Self::BottomLeft,
            DockPosition::BottomCenter => Self::BottomCenter,
            DockPosition::BottomRight => Self::BottomRight,
            DockPosition::Along { edge, permille } => Self::Along { edge, permille },
        }
    }
}

/// The bar's centre stays 76 logical pixels from each end of its edge, or at the middle of an
/// edge too short for both.
fn end_margin(span: i32, scale: f64) -> f64 {
    (76.0 * scale).min(f64::from(span) / 2.0)
}

/// Where a place's centre falls along its edge, in unrounded physical pixels.
fn along_exact(span: i32, scale: f64, permille: Permille) -> f64 {
    let end_margin = end_margin(span, scale);
    let along = f64::from(permille.get()) / f64::from(Permille::MAX.get());
    end_margin + along * (f64::from(span) - 2.0 * end_margin)
}

fn along_center(span: i32, scale: f64, permille: Permille) -> i32 {
    rounded(along_exact(span, scale, permille))
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "physical coordinates are rounded to whole pixels; oversize dimensions saturate before fitting"
)]
fn rounded(value: f64) -> i32 {
    value.round() as i32
}

#[cfg(test)]
mod tests {
    use super::{DockEdge, Permille, Position};

    #[test]
    fn toward_names_the_dock_s_side_of_its_work_area() {
        let right = Position::Along {
            edge: DockEdge::Right,
            permille: Permille::ZERO,
        };
        assert_eq!(Position::TopCenter.toward(), [0, -1]);
        assert_eq!(Position::BottomLeft.toward(), [-1, 1]);
        assert_eq!(Position::Center.toward(), [0, 0]);
        assert_eq!(right.toward(), [1, 0]);
    }

    #[test]
    fn every_saved_position_maps_to_its_tray_and_geometry_entry() {
        use crate::strings::Text;
        use kumochi_protocol::message::DockPosition;

        let labels = [
            Text::TopLeft,
            Text::TopCenter,
            Text::TopRight,
            Text::MiddleLeft,
            Text::Center,
            Text::MiddleRight,
            Text::BottomLeft,
            Text::BottomCenter,
            Text::BottomRight,
        ];
        for (index, label) in labels.into_iter().enumerate() {
            let position = Position::from(DockPosition::ALL[index]);
            assert_eq!(position, Position::ALL[index]);
            assert_eq!(position.standard_index(), index);
            assert_eq!(Text::POSITIONS[index], label);
        }
    }

    #[test]
    fn a_release_is_clamped_then_snaps_within_24_and_keeps_the_point_one_past() {
        use kumochi_protocol::message::DockPosition::{
            self, BottomCenter, BottomLeft, BottomRight, MiddleLeft, MiddleRight, TopCenter,
            TopLeft, TopRight,
        };

        let along = |edge, permille| DockPosition::Along {
            edge,
            permille: Permille::new(permille).expect("a test permille is within the span"),
        };
        let (top, bottom, left, right) = (
            DockEdge::Top,
            DockEdge::Bottom,
            DockEdge::Left,
            DockEdge::Right,
        );
        // Centres at 100%: 76, 720 and 1364 across, 450 down; 24 is the reach.
        let desk = [0, 0, 1440, 900];
        // At 150% from a negative origin: -2046, -1080 and -114 across, -675 down; 36 is the reach.
        let above_left = [-2160, -1350, 2160, 1350];
        for (edge, area, scale, centre, expected) in [
            (top, desk, 1.0, -500, TopLeft),
            (top, desk, 1.0, 100, TopLeft),
            (top, desk, 1.0, 101, along(top, 19)),
            (top, desk, 1.0, 696, TopCenter),
            (top, desk, 1.0, 695, along(top, 481)),
            (top, desk, 1.0, 744, TopCenter),
            (top, desk, 1.0, 745, along(top, 519)),
            (top, desk, 1.0, 1340, TopRight),
            (top, desk, 1.0, 1339, along(top, 981)),
            (bottom, desk, 1.0, 100, BottomLeft),
            (bottom, desk, 1.0, 101, along(bottom, 19)),
            (bottom, desk, 1.0, 696, BottomCenter),
            (bottom, desk, 1.0, 695, along(bottom, 481)),
            (bottom, desk, 1.0, 1340, BottomRight),
            (bottom, desk, 1.0, 1339, along(bottom, 981)),
            (bottom, desk, 1.0, 5000, BottomRight),
            (left, desk, 1.0, 426, MiddleLeft),
            (left, desk, 1.0, 425, along(left, 467)),
            (left, desk, 1.0, 474, MiddleLeft),
            (left, desk, 1.0, 475, along(left, 533)),
            (right, desk, 1.0, 474, MiddleRight),
            (right, desk, 1.0, 475, along(right, 533)),
            (right, desk, 1.0, 0, along(right, 0)),
            (top, above_left, 1.5, -2010, TopLeft),
            (top, above_left, 1.5, -2009, along(top, 19)),
            (top, above_left, 1.5, -1116, TopCenter),
            (top, above_left, 1.5, -1117, along(top, 481)),
            (bottom, above_left, 1.5, -1044, BottomCenter),
            (bottom, above_left, 1.5, -1043, along(bottom, 519)),
            (bottom, above_left, 1.5, -150, BottomRight),
            (bottom, above_left, 1.5, -151, along(bottom, 981)),
            (left, above_left, 1.5, -711, MiddleLeft),
            (left, above_left, 1.5, -712, along(left, 467)),
            (right, above_left, 1.5, -639, MiddleRight),
            (right, above_left, 1.5, -638, along(right, 533)),
        ] {
            assert_eq!(
                Position::snapped(edge, centre, area, scale),
                Some(expected),
                "{edge:?} at {centre}, {scale}"
            );
        }
    }

    #[test]
    fn only_an_edge_of_248_or_less_puts_two_places_in_reach_and_the_lower_wins() {
        use kumochi_protocol::message::DockPosition::{MiddleLeft, TopCenter, TopLeft, TopRight};

        let snap =
            |centre, width| Position::snapped(DockEdge::Top, centre, [0, 0, width, 900], 1.0);
        // Neighbours are (248 - 152) / 2 = 48 apart, so their midpoint is 24 from both.
        assert_eq!(snap(100, 248), Some(TopLeft));
        assert_eq!(snap(148, 248), Some(TopCenter));
        // At 249 the centres are 76, 124.5 and 173: no release is within 24 of two of them.
        assert_eq!(snap(100, 249), Some(TopLeft));
        assert_eq!(snap(101, 249), Some(TopCenter));
        assert_eq!(snap(148, 249), Some(TopCenter));
        assert_eq!(snap(149, 249), Some(TopRight));
        // Too short for both margins: every place is the middle, so the lowest wins.
        assert_eq!(snap(149, 150), Some(TopLeft));
        assert_eq!(
            Position::snapped(DockEdge::Left, 0, [0, 0, 1440, 150], 1.0),
            Some(MiddleLeft)
        );
    }

    #[test]
    fn an_empty_edge_or_an_unusable_scale_saves_nothing() {
        for (area, scale) in [
            ([0, 0, 0, 900], 1.0),
            ([0, 0, -10, 900], 1.0),
            ([0, 0, 1440, 900], 0.0),
            ([0, 0, 1440, 900], -30_000_000.0),
            ([0, 0, 1440, 900], f32::NAN),
            ([0, 0, 1440, 900], f32::INFINITY),
        ] {
            assert_eq!(
                Position::snapped(DockEdge::Top, 0, area, scale),
                None,
                "{area:?} at {scale}"
            );
        }
        assert_eq!(
            Position::snapped(DockEdge::Top, i32::MIN, [i32::MAX - 1, 0, 1, 900], 1.0),
            Some(kumochi_protocol::message::DockPosition::TopLeft)
        );
    }
}
