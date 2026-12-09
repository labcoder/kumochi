//! The panel's pure reads, and the delegate readback against a real layer, with no window made.

use objc2::runtime::{AnyObject, NSObject};
use objc2_quartz_core::{CALayer, CATransaction};

use super::{adopt, begin, is_no_window, no_window, stacked};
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
    let read = layer.delegate();
    assert!(adopted, "the readback is NoWindow");
    assert!(
        is_no_window(read.as_deref().map(AsRef::as_ref)),
        "a weak delegate that never goes still reads back"
    );
}
