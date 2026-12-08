//! The app's switch: a setting that is on or off and takes effect at once, as Paper draws it. The
//! track fills with `primary` and the thumb slides to the end while it is on. The track takes the
//! shared hover and press states, inked in the thumb's colour while it is on.

use nsh_base::{SwitchElement, switch as base, theme};
use nsh_core::element::{ComponentBuilder, Styled, px, reduce_motion};

use super::control::{SETTLE_MS, clear, focus_ring, hovered, pressed};

/// The track's length and height, and the thumb's size inside it, in points.
const TRACK: (f32, f32) = (36.0, 20.0);
const THUMB: f32 = 16.0;

/// A switch named `label` for screen readers; the row beside it shows the label.
pub(crate) fn switch(
    label: String,
    on: impl Fn() -> bool + Copy + 'static,
    disabled: impl Fn() -> bool + Copy + 'static,
    set: impl Fn(bool) + 'static,
) -> SwitchElement {
    let inset = (TRACK.1 - THUMB) / 2.0;
    let settle = || if reduce_motion() { 0.0 } else { SETTLE_MS };
    let fill = move || if on() { theme().primary } else { theme().input };
    let ink = move || match (disabled(), on()) {
        (true, _) => clear(),
        (false, true) => theme().primary_foreground,
        (false, false) => theme().foreground,
    };
    base()
        .checked(on)
        .disabled(disabled)
        .accessibility_label(Some(label.into()))
        .on_change(move |next: &bool| set(*next))
        .flex_shrink_0()
        .rounded_full()
        .group()
        .focus_visible(focus_ring)
        .disabled_style(|s| s.opacity(0.5))
        .track_style(move |s| {
            s.w(px(TRACK.0))
                .h(px(TRACK.1))
                .p(px(inset))
                .rounded_full()
                .bg(fill)
                .transition_colors()
                .duration(settle)
                .group_hover(hovered(fill, ink))
                .group_active(pressed(fill, ink))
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
