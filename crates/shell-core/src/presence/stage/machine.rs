use kumochi_scene::geom::{Rect, Vec2};

/// Clearance from the work-area edges and the occupied dock/panel footprint.
const MARGIN: f32 = 32.0;
/// Smallest usable drawing band after clearance, in logical pixels.
const MIN_STAGE_SIZE: Vec2 = Vec2::new(240.0, 160.0);
/// Retain a usable band within 1% of the largest raw area.
const NEAR_TIE_RATIO: f32 = 0.99;
/// Slack for one edge reached by two `f32` paths at fractional scales, in logical pixels.
const EDGE_SLACK: f32 = 0.01;

/// The stage drawings were given and the physical geometry it was chosen from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    area: [i32; 4],
    dock: [[i32; 4]; 2],
    overlay: [i32; 4],
    scale: f32,
    stage: Rect,
    band: Option<usize>,
}

impl Placed {
    pub fn stage(&self) -> Rect {
        self.stage
    }
}

/// Keep a usable side through near-ties. At unchanged display and dock geometry, also keep an
/// already placed stage that the new stage or its own side still holds, so a panel closing
/// needn't move the drawing even when it frees a larger side. `dock` is the rectangles it
/// occupies, its status peek's room included. `overlay` is the window it's drawn in: drawings
/// may lie under it, but a change to it is a change of dock geometry.
pub fn settle(
    shown: Option<Placed>,
    area: [i32; 4],
    dock: [[i32; 4]; 2],
    overlay: [i32; 4],
    scale: f32,
    panel: Option<[i32; 4]>,
) -> Placed {
    let shown =
        shown.filter(|kept| kept.scale.to_bits() == scale.to_bits() && kept.area[..2] == area[..2]);
    let (stage, band) = pick_stage(area, dock, scale, panel, shown.and_then(|kept| kept.band));
    let kept = shown.filter(|kept| {
        kept.area == area
            && kept.dock == dock
            && kept.overlay == overlay
            && (contains(stage, kept.stage)
                || kept.band.is_some_and(|side| {
                    let bands = free_bands(logical(area, scale), occupied(dock, scale, panel));
                    contains(inset(bands[side]), kept.stage)
                }))
    });
    Placed {
        area,
        dock,
        overlay,
        scale,
        stage: kept.map_or(stage, |kept| kept.stage),
        band: kept.map_or(band, |kept| kept.band),
    }
}

/// The dock and any open panel, in logical pixels.
fn occupied([a, b]: [[i32; 4]; 2], scale: f32, panel: Option<[i32; 4]>) -> Rect {
    let dock = logical(a, scale).union(logical(b, scale));
    panel.map_or(dock, |panel| dock.union(logical(panel, scale)))
}

fn contains(outer: Rect, inner: Rect) -> bool {
    outer.origin.x <= inner.origin.x + EDGE_SLACK
        && outer.origin.y <= inner.origin.y + EDGE_SLACK
        && inner.max().x <= outer.max().x + EDGE_SLACK
        && inner.max().y <= outer.max().y + EDGE_SLACK
}

#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "desktop pixel coordinates fit f32 precision"
)]
pub fn logical([x, y, w, h]: [i32; 4], scale: f32) -> Rect {
    Rect {
        origin: Vec2::new(x as f32 / scale, y as f32 / scale),
        size: Vec2::new(w as f32 / scale, h as f32 / scale),
    }
}

// shortcut: work-area-only changes wait for the next placement; add a work-area notification through the presence adapter.
fn pick_stage(
    area: [i32; 4],
    dock: [[i32; 4]; 2],
    scale: f32,
    panel: Option<[i32; 4]>,
    preferred: Option<usize>,
) -> (Rect, Option<usize>) {
    let area_rect = logical(area, scale);
    if let Some((stage, band)) = free_stage(area_rect, occupied(dock, scale, panel), preferred) {
        return (stage, Some(band));
    }
    // shortcut: on a display too small for both, an open panel can cover a drawing and its entrance can play unseen; hold the entrance until a usable stage exists.
    if panel.is_some()
        && let Some((stage, band)) = free_stage(area_rect, occupied(dock, scale, None), preferred)
    {
        return (stage, Some(band));
    }
    (inset(area_rect), None)
}

fn free_stage(area: Rect, occupied: Rect, preferred: Option<usize>) -> Option<(Rect, usize)> {
    let mut best: Option<(f32, Rect, usize)> = None;
    let mut kept = None;
    for (index, band) in free_bands(area, occupied).into_iter().enumerate() {
        let stage = inset(band);
        if !(stage.size.x >= MIN_STAGE_SIZE.x && stage.size.y >= MIN_STAGE_SIZE.y) {
            continue;
        }
        let band_area = band.size.x * band.size.y;
        let candidate = (band_area, stage, index);
        if preferred == Some(index) {
            kept = Some(candidate);
        }
        if best.is_none_or(|(best_area, _, _)| band_area > best_area) {
            best = Some(candidate);
        }
    }
    let best = best?;
    let (_, stage, band) = kept
        .filter(|(area, _, _)| *area >= NEAR_TIE_RATIO * best.0)
        .unwrap_or(best);
    Some((stage, band))
}

pub(crate) fn free_bands(area: Rect, occupied: Rect) -> [Rect; 4] {
    let a = area.origin;
    let b = area.max();
    let left = occupied.origin.x.clamp(a.x, b.x);
    let top = occupied.origin.y.clamp(a.y, b.y);
    let right = occupied.max().x.clamp(a.x, b.x);
    let bottom = occupied.max().y.clamp(a.y, b.y);
    [
        Rect {
            origin: Vec2::new(a.x, bottom),
            size: Vec2::new(area.size.x, b.y - bottom),
        },
        Rect {
            origin: a,
            size: Vec2::new(area.size.x, top - a.y),
        },
        Rect {
            origin: a,
            size: Vec2::new(left - a.x, area.size.y),
        },
        Rect {
            origin: Vec2::new(right, a.y),
            size: Vec2::new(b.x - right, area.size.y),
        },
    ]
}

fn inset(band: Rect) -> Rect {
    let inset = Vec2::new(
        MARGIN.min((band.size.x - 1.0).max(0.0) * 0.5),
        MARGIN.min((band.size.y - 1.0).max(0.0) * 0.5),
    );
    Rect {
        origin: band.origin + inset,
        size: band.size - inset * 2.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: [i32; 4] = [0, 0, 2560, 1400];
    /// The dock's slot against an edge of [`AREA`], then its peek's card against the slot.
    const TOP_CENTER: [[i32; 4]; 2] = [[1251, 0, 58, 21], [1090, 21, 380, 124]];
    const TOP_LEFT: [[i32; 4]; 2] = [[0, 0, 58, 21], [0, 21, 380, 124]];
    const TOP_RIGHT: [[i32; 4]; 2] = [[2502, 0, 58, 21], [2180, 21, 380, 124]];
    const BOTTOM_LEFT: [[i32; 4]; 2] = [[0, 1379, 58, 21], [0, 1255, 380, 124]];
    const BOTTOM_RIGHT: [[i32; 4]; 2] = [[2502, 1379, 58, 21], [2180, 1255, 380, 124]];
    const PEEK_STAGE: Rect = rect(32.0, 177.0, 2496.0, 1191.0);
    const TYPING_STAGE: Rect = rect(32.0, 597.0, 2496.0, 771.0);

    const fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            origin: Vec2::new(x, y),
            size: Vec2::new(width, height),
        }
    }

    /// [`super::settle`] with the overlay no larger than the dock's slot.
    fn settle(
        shown: Option<Placed>,
        area: [i32; 4],
        dock: [[i32; 4]; 2],
        scale: f32,
        panel: Option<[i32; 4]>,
    ) -> Placed {
        super::settle(shown, area, dock, dock[0], scale, panel)
    }

    fn stage(area: [i32; 4], dock: [[i32; 4]; 2], scale: f32, panel: Option<[i32; 4]>) -> Rect {
        settle(None, area, dock, scale, panel).stage()
    }

    #[test]
    fn open_panels_fit_the_canvas_below_or_beside_the_occupied_footprint() {
        let canvas = Rect {
            origin: Vec2::new(0.0, 0.0),
            size: Vec2::new(960.0, 600.0),
        };
        for (dock, panel, expected_stage, expected_transform) in [
            (
                TOP_CENTER,
                None,
                Rect {
                    origin: Vec2::new(32.0, 177.0),
                    size: Vec2::new(2496.0, 1191.0),
                },
                [1.918_333, 0.0, 0.0, 1.918_333, 359.2, 197.0],
            ),
            (
                TOP_CENTER,
                Some([1040, 21, 480, 544]),
                Rect {
                    origin: Vec2::new(32.0, 597.0),
                    size: Vec2::new(2496.0, 771.0),
                },
                [1.218_333, 0.0, 0.0, 1.218_333, 695.2, 617.0],
            ),
            (
                TOP_CENTER,
                Some([896, 21, 768, 544]),
                Rect {
                    origin: Vec2::new(32.0, 597.0),
                    size: Vec2::new(2496.0, 771.0),
                },
                [1.218_333, 0.0, 0.0, 1.218_333, 695.2, 617.0],
            ),
            (
                TOP_RIGHT,
                Some([1792, 21, 768, 544]),
                Rect {
                    origin: Vec2::new(32.0, 32.0),
                    size: Vec2::new(1728.0, 1336.0),
                },
                [1.758_333, 0.0, 0.0, 1.758_333, 52.0, 172.5],
            ),
        ] {
            let fitted_stage = stage(AREA, dock, 1.0, panel);
            assert_eq!(fitted_stage, expected_stage);
            let placed = kumochi_scene::layout::place(canvas, fitted_stage, 2.0);
            for (actual, expected) in placed.transform.0.into_iter().zip(expected_transform) {
                assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
            }
            for taken in dock.into_iter().chain(panel) {
                assert!(!placed.card.0.intersects(logical(taken, 1.0)));
            }
        }

        let wider_dock = [[1230, 0, 100, 24], [1090, 24, 380, 124]];
        assert_eq!(
            stage(AREA, wider_dock, 1.0, None),
            Rect {
                origin: Vec2::new(32.0, 180.0),
                size: Vec2::new(2496.0, 1188.0),
            }
        );
    }

    #[test]
    fn stage_is_in_overlay_logical_pixels_at_different_dpi() {
        let bottom_right = [[1730, 1180, 150, 60], [1310, 994, 570, 186]];
        let fitted = stage([80, 40, 1800, 1200], bottom_right, 1.5, None);
        assert_eq!(
            fitted,
            Rect {
                origin: Vec2::new(80.0 / 1.5 + 32.0, 40.0 / 1.5 + 32.0),
                size: Vec2::new(1200.0 - 64.0, 636.0 - 64.0),
            }
        );
        let extent = Rect {
            origin: Vec2::new(0.0, 0.0),
            size: Vec2::new(100.0, 100.0),
        };
        let placed = kumochi_scene::layout::place(extent, fitted, 1.0);
        assert_eq!(placed.card.0.size, Vec2::new(140.0, 140.0));
        assert_eq!(
            placed.transform.bounds(extent).size,
            Vec2::new(100.0, 100.0)
        );
    }

    #[test]
    fn a_full_panel_falls_back_to_the_dock_and_peek_stage() {
        let area = [0, 0, 640, 480];
        let top_center = [[291, 0, 58, 21], [130, 21, 380, 124]];
        assert_eq!(
            stage(area, top_center, 1.0, Some(area)),
            Rect {
                origin: Vec2::new(32.0, 177.0),
                size: Vec2::new(576.0, 271.0),
            }
        );
    }

    #[test]
    fn a_larger_raw_sliver_yields_to_a_usable_side_band() {
        let top_center = [[659, 0, 58, 21], [498, 21, 380, 124]];
        assert_eq!(
            stage(
                [0, 0, 1376, 788],
                top_center,
                1.0,
                Some([304, 21, 768, 544])
            ),
            Rect {
                origin: Vec2::new(32.0, 32.0),
                size: Vec2::new(240.0, 724.0),
            }
        );
    }

    #[test]
    fn the_inset_minimum_is_inclusive_in_both_dimensions() {
        let top_center = [[371, 0, 58, 21], [210, 21, 380, 124]];
        for (area, dock, panel, expected) in [
            (
                [0, 0, 800, 789],
                top_center,
                [16, 21, 768, 544],
                rect(32.0, 597.0, 736.0, 160.0),
            ),
            (
                [0, 0, 800, 788],
                top_center,
                [16, 21, 768, 544],
                rect(32.0, 177.0, 736.0, 579.0),
            ),
            (
                [0, 0, 1072, 640],
                [[1014, 0, 58, 21], [692, 21, 380, 124]],
                [304, 21, 768, 544],
                rect(32.0, 32.0, 240.0, 576.0),
            ),
            (
                [0, 0, 1071, 640],
                [[1013, 0, 58, 21], [691, 21, 380, 124]],
                [303, 21, 768, 544],
                rect(32.0, 177.0, 1007.0, 431.0),
            ),
        ] {
            assert_eq!(stage(area, dock, 1.0, Some(panel)), expected, "{area:?}");
        }
    }

    #[test]
    fn every_anchor_keeps_a_nonempty_stage_clear_of_the_dock() {
        let area = [0, 0, 1200, 800];
        for dock in [
            [[0, 0, 100, 24], [0, 24, 380, 124]],
            [[550, 0, 100, 24], [410, 24, 380, 124]],
            [[1100, 0, 100, 24], [820, 24, 380, 124]],
            [[0, 388, 100, 24], [0, 412, 380, 124]],
            [[550, 388, 100, 24], [410, 412, 380, 124]],
            [[1100, 388, 100, 24], [820, 412, 380, 124]],
            [[0, 776, 100, 24], [0, 652, 380, 124]],
            [[550, 776, 100, 24], [410, 652, 380, 124]],
            [[1100, 776, 100, 24], [820, 652, 380, 124]],
        ] {
            let stage = stage(area, dock, 1.0, None);
            for taken in dock {
                assert!(!stage.intersects(logical(taken, 1.0)));
            }
            assert!(stage.size.x > 0.0 && stage.size.y > 0.0);
            assert!(stage.origin.x >= 32.0 && stage.origin.y >= 32.0);
            assert!(stage.max().x <= 1168.0 && stage.max().y <= 768.0);
        }
    }

    #[test]
    fn tiny_desktops_use_the_documented_last_resort() {
        let area = [0, 0, 20, 10];
        let whole = logical(area, 1.0);
        assert_eq!(free_stage(whole, whole, None), None);
        assert_eq!(
            stage(area, [area, area], 1.0, None),
            Rect {
                origin: Vec2::new(9.5, 4.5),
                size: Vec2::new(1.0, 1.0)
            }
        );
    }

    fn right_of_work_area(shown: Option<Placed>, height: i32, panel: [i32; 4]) -> Placed {
        let top_right = [[1478, 0, 58, 21], [1156, 21, 380, 124]];
        settle(shown, [0, 0, 1536, height], top_right, 1.0, Some(panel))
    }

    #[test]
    fn a_one_pixel_work_area_change_keeps_the_current_band_on_either_side_of_a_tie() {
        let place = |shown, height| right_of_work_area(shown, height, [768, 21, 768, 544]);
        let mut below = place(None, 1130);
        assert_eq!(below.stage(), rect(32.0, 597.0, 1472.0, 501.0));
        let mut left = place(None, 1129);
        assert_eq!(left.stage(), rect(32.0, 32.0, 704.0, 1065.0));
        assert_eq!(place(None, 1131).stage(), rect(32.0, 597.0, 1472.0, 502.0));

        for (offset, height) in [(-1.0, 1129), (0.0, 1130), (1.0, 1131)] {
            below = place(Some(below), height);
            left = place(Some(left), height);
            assert_eq!(below.stage(), rect(32.0, 597.0, 1472.0, 501.0 + offset),);
            assert_eq!(left.stage(), rect(32.0, 32.0, 704.0, 1066.0 + offset),);
        }
    }

    #[test]
    fn a_later_dock_reanchor_keeps_the_side_chosen_during_the_resize() {
        let original = [0, 0, 1536, 1130];
        let resized = [0, 0, 1536, 1129];
        let old = [[1478, 1109, 58, 21], [1156, 985, 380, 124]];
        let old_panel = Some([768, 565, 768, 544]);
        let shown = settle(None, original, old, 1.0, old_panel);
        let above = rect(32.0, 32.0, 1472.0, 501.0);
        assert_eq!(shown.stage(), above);
        let waiting = settle(Some(shown), resized, old, 1.0, old_panel);
        assert_eq!(waiting.stage(), above);

        let accepted = [[1478, 1108, 58, 21], [1156, 984, 380, 124]];
        let panel = Some([768, 564, 768, 544]);
        assert_eq!(
            settle(Some(waiting), resized, accepted, 1.0, panel).stage(),
            rect(32.0, 32.0, 1472.0, 500.0)
        );
    }

    #[test]
    fn a_meaningfully_larger_band_or_an_unusable_current_band_switches_immediately() {
        let place = |shown, height| right_of_work_area(shown, height, [768, 21, 768, 544]);
        let below = place(None, 1130);
        let below = place(Some(below), 1119);
        assert_eq!(below.stage(), rect(32.0, 597.0, 1472.0, 490.0));
        let left = place(Some(below), 1118);
        assert_eq!(left.stage(), rect(32.0, 32.0, 704.0, 1054.0));
        assert_eq!(
            place(Some(left), 1160).stage(),
            rect(32.0, 597.0, 1472.0, 531.0)
        );

        let place = |shown, height| right_of_work_area(shown, height, [304, 21, 1232, 887]);
        let below = place(None, 1133);
        assert_eq!(below.stage(), rect(32.0, 940.0, 1472.0, 161.0));
        assert_eq!(
            place(Some(below), 1131).stage(),
            rect(32.0, 32.0, 240.0, 1067.0)
        );
    }

    #[test]
    fn a_panel_closing_beside_a_corner_dock_keeps_the_shown_drawing_in_its_band() {
        // At 150% on an offset work area, the kept edge and the freed band's differ by f32 rounding.
        let offset = [64, 0, 2496, 1440];
        let at_150 = [[64, 0, 87, 32], [64, 32, 570, 186]];
        for (area, scale, dock, panel) in [
            (AREA, 1.0, BOTTOM_RIGHT, [2080, 835, 480, 544]),
            (AREA, 1.0, BOTTOM_LEFT, [0, 835, 480, 544]),
            (AREA, 1.0, TOP_RIGHT, [2080, 21, 480, 544]),
            (AREA, 1.0, TOP_LEFT, [0, 21, 480, 544]),
            (offset, 1.5, at_150, [64, 32, 720, 816]),
        ] {
            let panel = Some(panel);
            let open = settle(None, area, dock, scale, panel);
            let closed = settle(Some(open), area, dock, scale, None);
            assert_eq!(closed.stage(), open.stage(), "{dock:?} at {scale}");
            assert_eq!(
                settle(Some(closed), area, dock, scale, panel).stage(),
                open.stage(),
                "{dock:?} at {scale}"
            );
            assert_ne!(
                settle(None, area, dock, scale, None).stage(),
                open.stage(),
                "{dock:?} at {scale}: a fresh placement uses the freed room"
            );
        }
    }

    #[test]
    fn only_a_panel_closing_keeps_the_stage_of_a_shown_drawing() {
        let panel = Some([1040, 21, 480, 544]);
        let open = settle(None, AREA, TOP_CENTER, 1.0, panel);
        assert_eq!(open.stage(), TYPING_STAGE);
        assert_eq!(
            settle(Some(open), AREA, TOP_CENTER, 1.0, None).stage(),
            TYPING_STAGE
        );
        let closed = settle(None, AREA, TOP_CENTER, 1.0, None);
        assert_eq!(closed.stage(), PEEK_STAGE);
        assert_eq!(
            settle(Some(closed), AREA, TOP_CENTER, 1.0, panel).stage(),
            TYPING_STAGE
        );
        assert_eq!(
            settle(Some(open), AREA, TOP_RIGHT, 1.0, None).stage(),
            PEEK_STAGE
        );
        assert_eq!(
            settle(Some(open), AREA, TOP_CENTER, 1.25, None),
            settle(None, AREA, TOP_CENTER, 1.25, None)
        );
        let wider = [0, 0, 3840, 1400];
        let top_center = [[1891, 0, 58, 21], [1730, 21, 380, 124]];
        assert_eq!(
            settle(Some(open), wider, top_center, 1.0, None).stage(),
            rect(32.0, 177.0, 3776.0, 1191.0)
        );
        let grown = [1040, 0, 480, 565];
        assert_eq!(
            super::settle(Some(open), AREA, TOP_CENTER, grown, 1.0, None).stage(),
            PEEK_STAGE,
            "the overlay's size alone is a change of dock geometry"
        );
    }
}
