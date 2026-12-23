//! One made-up desk for the drawing comparison's decision questions: three buttons, a search
//! field, a panel, three amounts with their total and a curt note, every thing's box known.

use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect};

use super::picture::{Kind, Thing, jpeg, layout, picture, shrink, text_width};
use super::screen_focus::SIZE;
use super::{DISPLAY, overlap, truths};
use crate::screen::{InkBounds, paint_pointer};

/// A thing on the desk, by its place in [`things`].
pub(in crate::connections) const SAVE: usize = 0;
pub(in crate::connections) const EXPORT: usize = 1;
pub(in crate::connections) const SHARE: usize = 2;
pub(in crate::connections) const SEARCH: usize = 3;
pub(in crate::connections) const DESIGN: usize = 5;
pub(in crate::connections) const HOSTING: usize = 6;
pub(in crate::connections) const TRAVEL: usize = 7;
pub(in crate::connections) const TOTAL: usize = 8;
pub(in crate::connections) const NOTE: usize = 9;

/// The lines' height on the display: 14 pixels in the picture, twice a button's label.
const LINE: u32 = 28;

/// What a question's picture of the desk shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::connections) struct Desk {
    /// The total leaves Travel out: 900 where the three amounts make 1240.
    pub(in crate::connections) short: bool,
    /// The thing the pointer went back and forth under.
    pub(in crate::connections) pointed: Option<usize>,
}

fn things(desk: Desk) -> Vec<Thing> {
    let mut things = layout(0);
    let total = if desk.short {
        "TOTAL 900"
    } else {
        "TOTAL 1240"
    };
    let lines = [
        ("DESIGN 400", 300),
        ("HOSTING 500", 360),
        ("TRAVEL 340", 420),
        (total, 500),
        ("SEND IT BY FRIDAY OR ELSE", 640),
    ];
    for (thing, (label, top)) in things[DESIGN..].iter_mut().zip(lines) {
        *thing = Thing {
            kind: Kind::Text(LINE),
            label,
            rect: [600, top, text_width(label, LINE), LINE],
        };
    }
    things
}

/// The desk's picture as the hold would send it, and where the pointer went on it.
pub(in crate::connections) fn desk_screen(desk: Desk) -> Option<(Vec<u8>, Option<InkBounds>)> {
    let things = things(desk);
    let mut rgb = shrink(&picture(0, &things), DISPLAY.size, SIZE);
    let ink = match desk.pointed {
        Some(thing) => {
            let [left, top, width, height] = things[thing]
                .rect
                .map(|part| i32::try_from(part).expect("on the display"));
            let display = PhysicalRect {
                origin: DISPLAY.origin,
                size: DISPLAY.size,
            };
            let under = top + height + 8;
            let path = [
                PhysicalPoint([left, under]),
                PhysicalPoint([left + width, under]),
                PhysicalPoint([left + width / 2, under]),
            ];
            Some(paint_pointer(&mut rgb, SIZE, display, &path)?)
        }
        None => None,
    };
    Some((jpeg(&rgb, SIZE)?, ink))
}

/// A thing's box in the picture's pixels. The total's is the longer of its two, four digits wide.
fn desk_box(thing: usize) -> [f32; 4] {
    let right = Desk {
        short: false,
        pointed: None,
    };
    truths(&[&things(right)[thing]], SIZE).0[0]
}

/// The area two boxes share.
fn shared(a: [f32; 4], b: [f32; 4]) -> f32 {
    let width = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let height = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    width.max(0.0) * height.max(0.0)
}

/// Whether a mark's box touches a thing at all.
pub(in crate::connections) fn touches_desk(mark: [f32; 4], thing: usize) -> bool {
    shared(mark, desk_box(thing)) > 0.0
}

/// Whether a mark's box is on a thing: drawn round it, or at least half inside it with the room
/// an underline or a ring takes, as a mark on one word of a line is.
pub(in crate::connections) fn on_desk(mark: [f32; 4], thing: usize) -> bool {
    const ROOM: f32 = 6.0;
    let [left, top, width, height] = desk_box(thing);
    let roomy = [
        left - ROOM,
        top - ROOM,
        width + 2.0 * ROOM,
        height + 2.0 * ROOM,
    ];
    let area = mark[2] * mark[3];
    overlap(mark, desk_box(thing)) >= 0.5 || (area > 0.0 && shared(mark, roomy) / area >= 0.5)
}
