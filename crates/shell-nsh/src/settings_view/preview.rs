//! The pictures on the Theme, Backdrop and width cards, the first two as Paper draws them: a small
//! panel over a sky for each look, over a blur or stripes for each backdrop, and as wide as each
//! width. They are pictures only; the radio around each one is the control.

use kumochi_protocol::message::{Backdrop, DockWidth, Look};
use kumochi_shell_core::presence::geometry::peek::Widths;
use nsh_base::theme;
use nsh_core::element::{AdaptiveColor, ParentElement, Percentage, Styled, View, px, view};
use nsh_core::geometry::relative;

use crate::ui::theme::{Size, Tone, length};

/// How many stripes Solid's picture draws. They widen together to fill a wide card.
const STRIPES: usize = 24;

/// Theme `look`'s picture: Match system is Dusk beside Day.
pub(super) fn look(look: Look) -> View {
    match look {
        Look::MatchSystem => view()
            .flex_row()
            .h_full()
            .child(sky(Look::Dusk).flex_1())
            .child(sky(Look::Day).flex_1()),
        Look::Dusk | Look::Day => sky(look).h_full(),
    }
}

/// Backdrop `backdrop`'s picture: the panel in this look over what is behind it, blurred through
/// the `glass` tint, through Glass's `glass-thin` tint, or covered by the opaque
/// `background`.
pub(super) fn backdrop(backdrop: Backdrop) -> View {
    let behind = |tint: Tone| behind().child(panel(tone(tint), theme().foreground));
    match backdrop {
        Backdrop::Glass => behind(Tone::GlassThin),
        Backdrop::Blurred => behind(Tone::Glass),
        Backdrop::Solid => ground()
            .child(
                view()
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .size_full()
                    .flex_row()
                    .children((0..STRIPES).map(|i| {
                        let stripe = if i % 2 == 0 {
                            Tone::PreviewStripe
                        } else {
                            Tone::PreviewStripeAlt
                        };
                        view().flex_1().min_w(px(10.0)).h_full().bg(tone(stripe))
                    })),
            )
            .child(panel(theme().background, theme().foreground)),
    }
}

/// Width `width`'s picture: the panel over what is behind it, the three widths to one scale.
pub(super) fn width(width: DockWidth) -> View {
    let panel_width = |choice| f32::from(Widths::from(choice).panel);
    let across = panel_width(width) / panel_width(DockWidth::Large);
    behind().child(
        view()
            .self_center()
            .w(relative(across))
            .child(panel(theme().background, theme().foreground)),
    )
}

fn ground() -> View {
    view().h_full().justify_center().px(px(15.0))
}

/// What a small panel stands over.
fn behind() -> View {
    ground()
        .bg(tone(Tone::PreviewBehind))
        .bg_linear_to_r()
        .gradient_from(tone(Tone::PreviewBehind))
        .gradient_to(tone(Tone::PreviewBehindEnd))
}

/// `look`'s sky with its panel, Day's or Dusk's whatever the look shows now.
fn sky(look: Look) -> View {
    let day = look == Look::Day;
    let (top, mid, low, glow) = if day {
        (
            Tone::PreviewDaySky,
            Tone::PreviewDaySkyMid,
            Tone::PreviewDaySkyLow,
            Tone::PreviewDayGlow,
        )
    } else {
        (
            Tone::PreviewDuskSky,
            Tone::PreviewDuskSkyMid,
            Tone::PreviewDuskSkyLow,
            Tone::PreviewDuskGlow,
        )
    };
    let fixed = |color: AdaptiveColor| {
        let one = if day { color.light } else { color.dark };
        AdaptiveColor::new(one, one)
    };
    let glow = tone(glow);
    view()
        .justify_center()
        .px(px(15.0))
        .bg(tone(top))
        .bg_linear_to_b()
        .gradient_from(tone(top))
        .gradient_via(tone(mid))
        .gradient_via_position(Percentage(55.0))
        .gradient_to(tone(low))
        .child(
            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .w_full()
                .h_full()
                .bg_linear_to_br()
                .gradient_from(glow.opacity(0.0))
                .gradient_from_position(Percentage(55.0))
                .gradient_to(glow),
        )
        .child(panel(fixed(theme().background), fixed(theme().foreground)))
}

/// A small panel in `fill` holding two lines of `ink`, the second at half strength.
fn panel(fill: AdaptiveColor, ink: AdaptiveColor) -> View {
    let line =
        |width: f32, ink: AdaptiveColor| view().w(px(width)).h(px(4.0)).rounded_full().bg(ink);
    view()
        .h(px(30.0))
        .rounded(px(length(Size::RadiusSm, 8.0)))
        .bg(fill)
        .gap(px(4.0))
        .pl(px(9.0))
        .pt(px(10.0))
        .child(line(28.0, ink))
        .child(line(16.0, ink.opacity(0.5)))
}

/// The theme's colour for `tone`, or transparent while the file lacks it.
fn tone(tone: Tone) -> AdaptiveColor {
    theme().color(tone.token()).unwrap_or_default()
}
