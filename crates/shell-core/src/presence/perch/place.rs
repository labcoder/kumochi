//! Where a perched Kumo sits on its host, and the no-room check. Every size converts at the
//! host monitor's scale. `place` fits the body with its card and checks the whole straight settle
//! from the drop; `stand` fits the body alone.

use super::caption::{WindowTarget, geometry};
use crate::platform::host::{Facts, HostFacts, PhysicalRect};
use crate::presence::kumo::{Body, PERCH_WIDTH};

/// Logical pixels nothing of Kumo's comes nearer an exclusion than, and the card's gap.
const CLEARANCE: i32 = 4;

/// What placement fits, in logical pixels: the input bounds, which hold the painted ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extents {
    /// The body's side.
    pub body: i32,
    /// The task card's width and height.
    pub card: [i32; 2],
}

/// Where the body and the card end up, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub(crate) body: PhysicalRect,
    pub(crate) card: PhysicalRect,
    /// Above the title bar, rather than just below the caption.
    pub(crate) above: bool,
}

/// Centred above the title bar if there's room, else just below the caption inside the frame,
/// with the card right of the body, else left of it. `from` is the body's top-left at the drop;
/// body and card move together in a straight line from there. `None` is a no-room rejection:
/// no choice keeps them inside the work area and at least the clearance from every exclusion
/// along the whole way.
pub(crate) fn place(target: &WindowTarget, from: [i32; 2], extents: Extents) -> Option<Placement> {
    let physical = |value: i32| {
        let scaled = (i64::from(value) * i64::from(target.monitor_dpi) + 95) / 96;
        i32::try_from(scaled).unwrap_or(i32::MAX)
    };
    let body = physical(extents.body);
    let [card_width, card_height] = extents.card.map(physical);
    let clearance = physical(CLEARANCE);
    let caption = target.caption.rect;
    let left = (caption.left + caption.right - body).div_euclid(2);
    [
        (caption.top - body, true),
        (caption.bottom + clearance, false),
    ]
    .into_iter()
    .filter_map(|(top, above)| {
        let body = sized(left, top, body, body);
        (above || target.frame.contains(body)).then_some((body, above))
    })
    .flat_map(|(body, above)| {
        [body.right + clearance, body.left - clearance - card_width].map(|card_left| Placement {
            body,
            card: sized(card_left, body.top, card_width, card_height),
            above,
        })
    })
    .find(|placement| clear(target, *placement, from, clearance))
}

/// What the drawn cloud reaches from its floor's centre in any pose, in widths: half across, and up.
const REACH: [f64; 2] = [0.52, 0.68];

/// Where a card-less Kumo stands on a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Spot {
    At(Body),
    /// The screen cuts off the part of its title bar he needs.
    OffScreen,
    /// It has no place for him: full screen, no caption, or a title bar too small for him.
    Nowhere,
}

/// Stands Kumo on the window's top edge, or on its title bar's bottom edge when the screen has no
/// room above. He keeps to the window's middle as far as its buttons and the screen's sides let
/// him, at its display's scale.
// shortcut: a borderless window filling the work area reads as full screen, so one maximized
// without a caption gets no Kumo; a full-screen fact from the platform is the upgrade.
pub(crate) fn stand(facts: &HostFacts) -> Spot {
    let raw = &facts.caption;
    let (frame, work_area) = (raw.frame, raw.work_area);
    if !raw.captioned && frame.contains(work_area) {
        return Spot::Nowhere;
    }
    let uncut = Facts {
        work_area: frame,
        ..*raw
    };
    let Some(bar) = geometry(&uncut).map(|geometry| geometry.caption.rect) else {
        return Spot::Nowhere;
    };
    let scale = f64::from(raw.monitor_dpi) / 96.0;
    let width = PERCH_WIDTH * scale;
    let side = REACH[0] * width + f64::from(CLEARANCE) * scale;
    let across = |bar: PhysicalRect| [f64::from(bar.left) + side, f64::from(bar.right) - side];
    let [low, high] = across(bar);
    if low > high {
        return Spot::Nowhere;
    }
    let seen = bar.intersect(work_area);
    let [low, high] = across(seen);
    if !seen.usable() || low > high {
        return Spot::OffScreen;
    }
    let highest = f64::from(work_area.top) + REACH[1] * width;
    let edges = [frame.top, seen.bottom].map(f64::from);
    let Some(floor) = edges.into_iter().find(|&edge| edge >= highest) else {
        return if seen == bar {
            Spot::Nowhere
        } else {
            Spot::OffScreen
        };
    };
    let middle = f64::midpoint(f64::from(frame.left), f64::from(frame.right));
    Spot::At(Body {
        floor: [middle.clamp(low, high), floor],
        width,
    })
}

fn sized(left: i32, top: i32, width: i32, height: i32) -> PhysicalRect {
    PhysicalRect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

/// Body and card stay in the work area at both ends, so all the way, and never come within
/// `clearance` of an exclusion anywhere along the move.
fn clear(target: &WindowTarget, placement: Placement, from: [i32; 2], clearance: i32) -> bool {
    let delta = [from[0] - placement.body.left, from[1] - placement.body.top];
    [placement.body, placement.card].into_iter().all(|end| {
        let start = end.offset(delta);
        target.work_area.contains(start)
            && target.work_area.contains(end)
            && target.exclusions.iter().all(|exclusion| {
                let kept = PhysicalRect {
                    left: exclusion.left - clearance,
                    top: exclusion.top - clearance,
                    right: exclusion.right + clearance,
                    bottom: exclusion.bottom + clearance,
                };
                !sweeps(start, end, kept)
            })
    })
}

/// Whether a rectangle moving in a straight line from `start` to `end` (the same size)
/// overlaps `other` at any point: the segment its top-left travels against `other` grown by
/// its size, with half-open edges.
fn sweeps(start: PhysicalRect, end: PhysicalRect, other: PhysicalRect) -> bool {
    let axis = |from: i32, to: i32, low: i32, high: i32| {
        let (from, to, low, high) = (
            f64::from(from),
            f64::from(to),
            f64::from(low),
            f64::from(high),
        );
        let delta = to - from;
        if delta == 0.0 {
            return if low < from && from < high {
                (f64::NEG_INFINITY, f64::INFINITY)
            } else {
                (f64::INFINITY, f64::NEG_INFINITY)
            };
        }
        let (a, b) = ((low - from) / delta, (high - from) / delta);
        (a.min(b), a.max(b))
    };
    let width = start.right - start.left;
    let height = start.bottom - start.top;
    let (x_in, x_out) = axis(start.left, end.left, other.left - width, other.right);
    let (y_in, y_out) = axis(start.top, end.top, other.top - height, other.bottom);
    let (enter, exit) = (x_in.max(y_in), x_out.min(y_out));
    enter < exit && enter < 1.0 && exit > 0.0
}

#[cfg(test)]
mod tests {
    use super::{Extents, Placement, place};
    use crate::platform::host::{HostId, Label, PhysicalRect};
    use crate::presence::perch::caption::{Caption, Exclusions, Source, WindowTarget};

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> PhysicalRect {
        PhysicalRect {
            left,
            top,
            right,
            bottom,
        }
    }

    /// An 800 × 600 host at 100 % whose caption ends at the inferred strip.
    fn target(work_area: PhysicalRect, frame: PhysicalRect, monitor_dpi: u32) -> WindowTarget {
        let mut exclusions = Exclusions::default();
        exclusions.rects[0] = Some((rect(792, 200, 900, 231), Source::Inferred));
        WindowTarget {
            id: HostId {
                window: 1,
                process: 2,
                thread: 3,
            },
            frame,
            work_area,
            monitor_dpi,
            caption: Caption {
                rect: rect(100, 200, 792, 231),
                source: Source::Inferred,
            },
            exclusions,
            label: Label::new(&[]),
        }
    }

    const KUMO: Extents = Extents {
        body: 56,
        card: [200, 120],
    };
    const SCREEN: PhysicalRect = PhysicalRect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    const FRAME: PhysicalRect = PhysicalRect {
        left: 100,
        top: 200,
        right: 900,
        bottom: 800,
    };

    #[test]
    fn room_above_centres_the_body_on_the_title_bar() {
        assert_eq!(
            place(&target(SCREEN, FRAME, 96), [418, 144], KUMO),
            Some(Placement {
                body: rect(418, 144, 474, 200),
                card: rect(478, 144, 678, 264),
                above: true,
            })
        );
    }

    #[test]
    fn with_no_room_above_it_sits_just_below_the_caption() {
        let work = rect(0, 200, 1920, 1040);
        assert_eq!(
            place(&target(work, FRAME, 96), [418, 235], KUMO),
            Some(Placement {
                body: rect(418, 235, 474, 291),
                card: rect(478, 235, 678, 355),
                above: false,
            })
        );
    }

    #[test]
    fn with_room_nowhere_the_drop_is_refused() {
        let work = rect(0, 200, 1920, 1040);
        let short = rect(100, 200, 900, 260);
        assert_eq!(place(&target(work, short, 96), [418, 235], KUMO), None);
    }

    #[test]
    fn a_settle_that_crosses_the_buttons_isnt_safe_even_when_its_end_is() {
        assert_eq!(
            place(&target(SCREEN, FRAME, 96), [880, 260], KUMO),
            Some(Placement {
                body: rect(418, 235, 474, 291),
                card: rect(478, 235, 678, 355),
                above: false,
            }),
            "the way above passes within 4 px of the strip"
        );
    }

    #[test]
    fn sizes_convert_at_the_monitor_scale() {
        assert_eq!(
            place(&target(SCREEN, FRAME, 144), [404, 116], KUMO),
            Some(Placement {
                body: rect(404, 116, 488, 200),
                card: rect(98, 116, 398, 296),
                above: true,
            }),
            "84 px body, 6 px clearance: a card on the right comes within it of the strip"
        );
    }
}
