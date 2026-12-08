//! The app's switch: a setting that is on or off and takes effect at once, as Paper draws it. The
//! track fills with `primary` and the thumb slides to the end while it is on.

use nsh_base::{SwitchElement, switch as base, theme};
use nsh_core::element::{ComponentBuilder, Styled, px, reduce_motion};

use super::control::{SETTLE_MS, focus_ring};

/// The track's length and height, and the thumb's size inside it, in points.
const TRACK: (f32, f32) = (36.0, 20.0);
const THUMB: f32 = 16.0;

/// A switch named `label` for screen readers; the row beside it shows the label.
pub(crate) fn switch(
    label: String,
    on: impl Fn() -> bool + 'static,
    disabled: impl Fn() -> bool + 'static,
    set: impl Fn(bool) + 'static,
) -> SwitchElement {
    let inset = (TRACK.1 - THUMB) / 2.0;
    let settle = || if reduce_motion() { 0.0 } else { SETTLE_MS };
    base()
        .checked(on)
        .disabled(disabled)
        .accessibility_label(Some(label.into()))
        .on_change(move |next: &bool| set(*next))
        .flex_shrink_0()
        .rounded_full()
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.5))
        .track_style(move |s| {
            s.w(px(TRACK.0))
                .h(px(TRACK.1))
                .p(px(inset))
                .rounded_full()
                .bg(|| theme().input)
                .transition_colors()
                .duration(settle)
                .checked(|s| s.bg(|| theme().primary))
        })
        .thumb_style(move |s| {
            s.size(px(THUMB))
                .rounded_full()
                .bg(|| theme().primary_foreground)
                .transition_transform()
                .duration(settle)
                .checked(|s| s.translate_x(px(TRACK.0 - THUMB - 2.0 * inset)))
        })
}
