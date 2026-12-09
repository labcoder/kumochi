//! The panel's pure reads, and the delegate readback against a real layer, with no window made.

use objc2::{
    rc::Weak,
    runtime::{AnyObject, NSObject},
};
use objc2_quartz_core::{CALayer, CATransaction};

use super::{adopt, begin, frame, is_no_window, level, no_window, released, stacked};
use crate::stage::Stack;

/// The host and its anchor, numbered as `windowNumbersWithOptions:` would.
const HOST: isize = 40;
const ANCHOR: isize = 30;
/// Another app's window.
const OTHER: isize = 90;

#[test]
fn a_host_reads_behind_only_when_its_anchor_is_right_above_it() {
    let rows: [(&[isize], Option<isize>, Stack, &str); 8] = [
        (
            &[ANCHOR, HOST, OTHER],
            Some(ANCHOR),
            Stack::Behind,
            "anchor right above",
        ),
        (
            &[OTHER, ANCHOR, HOST],
            Some(ANCHOR),
            Stack::Behind,
            "under another app",
        ),
        (
            &[ANCHOR, OTHER, HOST],
            Some(ANCHOR),
            Stack::Wrong,
            "another window between",
        ),
        (
            &[HOST, ANCHOR],
            Some(ANCHOR),
            Stack::Wrong,
            "in front of its anchor",
        ),
        (
            &[HOST, OTHER],
            Some(ANCHOR),
            Stack::Wrong,
            "anchor not listed",
        ),
        (
            &[ANCHOR, OTHER],
            Some(ANCHOR),
            Stack::Wrong,
            "host not listed",
        ),
        (&[OTHER, HOST], None, Stack::Unanchored, "no anchor, listed"),
        (&[], None, Stack::Wrong, "no anchor, not listed"),
    ];
    for (list, behind, stack, row) in rows {
        assert_eq!(stacked(list, HOST, behind), stack, "{row}");
    }
}

#[test]
fn only_the_immortal_no_window_reads_back_as_itself() {
    let other = NSObject::new();
    let other: &AnyObject = other.as_ref();
    let one: &AnyObject = no_window().as_ref();
    assert_eq!(
        [
            is_no_window(Some(one)),
            is_no_window(Some(other)),
            is_no_window(None)
        ],
        [true, false, false]
    );
}

#[test]
fn a_layer_reads_no_window_back_as_its_delegate_after_the_adopt() {
    let layer = CALayer::new();
    begin();
    let adopted = adopt(&layer);
    CATransaction::commit();
    assert!(
        adopted,
        "a weak delegate that never goes reads back as NoWindow"
    );
}

#[test]
fn a_frame_needs_a_size_and_a_positive_scale() {
    let rows = [
        ([2880, 1800], 2.0, Some([1440.0, 900.0])),
        ([1920, 1080], 1.0, Some([1920.0, 1080.0])),
        ([0, 1800], 2.0, None),
        ([2880, 0], 2.0, None),
        ([2880, 1800], 0.0, None),
        ([2880, 1800], -2.0, None),
        ([2880, 1800], f32::NAN, None),
        ([2880, 1800], f32::INFINITY, None),
    ];
    for (size, scale, points) in rows {
        let read = frame(size, scale).map(|rect| [rect.size.width, rect.size.height]);
        assert_eq!(read, points, "{size:?} at {scale}");
    }
}

#[test]
fn an_unanchored_panel_orders_in_at_the_status_level() {
    assert_eq!([level(None), level(Some(3))], [25, 3]);
}

#[test]
fn a_release_is_proved_only_once_nothing_else_holds_the_object() {
    let only = NSObject::new();
    let weak = Weak::from_retained(&only);
    assert!(released(Some(only), &weak), "the last holder let go");
    let shared = NSObject::new();
    let weak = Weak::from_retained(&shared);
    let other = shared.clone();
    assert!(!released(Some(shared), &weak), "another holder keeps it");
    assert!(released(Some(other), &weak), "until it lets go too");
    assert!(released(None, &weak), "a later close reads it again");
}
