//! The states every pressable control shares, set here once: under the pointer the control's ink,
//! the colour of its label, fades in over its fill, a press deepens it and settles the control a
//! touch, and a keyboard focus shows the ring. The platform animates each change; nothing here
//! runs per frame.

use nsh_base::theme;
use nsh_core::color::{Hsla, Rgba};
use nsh_core::element::{
    AdaptiveColor, ComponentBuilder, StyleRefinement, Styled, px, reduce_motion,
};

/// How much of the ink lies over the fill under the pointer.
const HOVER: f32 = 0.06;
/// How much while pressed.
const PRESS: f32 = 0.12;
/// How far a press settles the control.
const PRESS_SCALE: f32 = 0.98;
/// How long a state takes to settle, in milliseconds.
pub(super) const SETTLE_MS: f32 = 120.0;

/// The shared hover, press and focus states, for any pressable control.
pub(crate) trait Pressable: ComponentBuilder + Styled + Sized {
    /// Rests the control on `fill`, with the shared states laid over it in `ink`, its label's
    /// colour. A clear ink leaves the control at rest, as a selected tab does. A disabled control
    /// keeps its fill.
    fn pressable(
        self,
        fill: impl Fn() -> AdaptiveColor + Clone + 'static,
        ink: impl Fn() -> AdaptiveColor + Clone + 'static,
    ) -> Self {
        let (hover, press, disabled) = (fill.clone(), fill.clone(), fill.clone());
        let pressed_ink = ink.clone();
        self.bg(fill)
            .transition()
            .duration(SETTLE_MS)
            .ease_out()
            .hover(move |s| s.bg(move || inked(hover(), ink(), HOVER)))
            .active(move |s| {
                s.bg(move || inked(press(), pressed_ink(), PRESS))
                    .scale(|| if reduce_motion() { 1.0 } else { PRESS_SCALE })
            })
            .focus_visible(focus_ring)
            .disabled_style(move |s| s.bg(disabled).scale(1.0))
    }
}

impl<C: ComponentBuilder + Styled> Pressable for C {}

/// No fill: the control shows only while hovered or pressed.
pub(crate) fn clear() -> AdaptiveColor {
    AdaptiveColor::TRANSPARENT
}

/// The keyboard focus ring, drawn outside the control.
pub(crate) fn focus_ring(style: StyleRefinement) -> StyleRefinement {
    style
        .ring(px(2.0))
        .ring_color(|| theme().ring)
        .ring_offset(px(2.0))
}

/// `fill` with `ink` laid over it at `amount`, in each look.
fn inked(fill: AdaptiveColor, ink: AdaptiveColor, amount: f32) -> AdaptiveColor {
    AdaptiveColor {
        light: over(ink.light, fill.light, amount),
        dark: over(ink.dark, fill.dark, amount),
    }
}

/// `ink` at `amount` composited over `under`, as the screen would show the two layers.
fn over(ink: Hsla, under: Hsla, amount: f32) -> Hsla {
    let (top, base) = (Rgba::from(ink), Rgba::from(under));
    let top_a = top.a * amount;
    let a = top_a + base.a * (1.0 - top_a);
    if a <= 0.0 {
        return under;
    }
    let mix = |t: f32, b: f32| (t * top_a + b * base.a * (1.0 - top_a)) / a;
    Rgba {
        r: mix(top.r, base.r),
        g: mix(top.g, base.g),
        b: mix(top.b, base.b),
        a,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(r: f32, g: f32, b: f32, a: f32) -> Hsla {
        Rgba { r, g, b, a }.into()
    }

    fn close(left: Hsla, right: Rgba) {
        let left = Rgba::from(left);
        for (l, r) in [
            (left.r, right.r),
            (left.g, right.g),
            (left.b, right.b),
            (left.a, right.a),
        ] {
            assert!((l - r).abs() < 1e-3, "{left:?} != {right:?}");
        }
    }

    #[test]
    fn ink_over_nothing_is_the_ink_at_its_amount() {
        close(
            over(rgba(1.0, 1.0, 1.0, 1.0), rgba(0.0, 0.0, 0.0, 0.0), 0.06),
            Rgba {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.06,
            },
        );
    }

    #[test]
    fn ink_over_a_solid_fill_mixes_toward_the_ink_and_stays_opaque() {
        close(
            over(rgba(1.0, 1.0, 1.0, 1.0), rgba(0.2, 0.4, 0.6, 1.0), 0.12),
            Rgba {
                r: 0.296,
                g: 0.472,
                b: 0.648,
                a: 1.0,
            },
        );
    }

    #[test]
    fn each_look_takes_its_own_ink_and_a_clear_ink_leaves_the_fill() {
        let white = rgba(1.0, 1.0, 1.0, 1.0);
        let black = rgba(0.0, 0.0, 0.0, 1.0);
        let grey = rgba(0.5, 0.5, 0.5, 1.0);
        let pressed = inked(
            AdaptiveColor {
                light: grey,
                dark: grey,
            },
            AdaptiveColor {
                light: black,
                dark: white,
            },
            0.5,
        );
        close(
            pressed.light,
            Rgba {
                r: 0.25,
                g: 0.25,
                b: 0.25,
                a: 1.0,
            },
        );
        close(
            pressed.dark,
            Rgba {
                r: 0.75,
                g: 0.75,
                b: 0.75,
                a: 1.0,
            },
        );
        let rest = inked(
            AdaptiveColor {
                light: grey,
                dark: grey,
            },
            clear(),
            0.5,
        );
        close(
            rest.light,
            Rgba {
                r: 0.5,
                g: 0.5,
                b: 0.5,
                a: 1.0,
            },
        );
        close(
            rest.dark,
            Rgba {
                r: 0.5,
                g: 0.5,
                b: 0.5,
                a: 1.0,
            },
        );
    }

    #[test]
    fn ink_over_its_own_tint_deepens_the_tint() {
        close(
            over(rgba(0.1, 0.1, 0.2, 1.0), rgba(0.1, 0.1, 0.2, 0.10), 0.06),
            Rgba {
                r: 0.1,
                g: 0.1,
                b: 0.2,
                a: 0.154,
            },
        );
    }
}
