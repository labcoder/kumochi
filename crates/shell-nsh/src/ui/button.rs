//! The app's button, Buttons v2: five kinds in two sizes, drawn from `kumochi_shell_core::button`,
//! the tokens the GPUI shell's button reads too.
//!
//! The button is a group: its face, a layer under the label, takes the group's hover and press,
//! and the button itself sinks on a press and springs back on release; a link, text alone, takes
//! them on its label and doesn't sink. The platform runs each
//! change natively; nothing runs at rest, and Enter or Space press without any motion.

pub(crate) use kumochi_shell_core::button::Kind;
use kumochi_shell_core::button::{
    self as tokens, DAY, DUSK, Face, Faces, Metrics, Rgba, Shadow, Size, motion,
};
use nsh_base::{ButtonElement, button};
use nsh_core::canvas::{LineCap, LineJoin};
use nsh_core::color::{Hsla, Rgba as Channels};
use nsh_core::element::{
    Accessible, AdaptiveColor, BoxShadow, ComponentBuilder, FontWeight, IntoReactive, Listener,
    Painter, ParentElement, Percentage, SharedString, Spring, StyleRefinement, Styled, Text,
    canvas, color, dark, font_scale, px, reduce_motion, stored, text, view, when, window,
};
use nsh_core::geometry::{Points, auto, relative};
use nsh_core::{EllipsizeMode, EventKind, EventPayload, PointerEvents};

use super::control::focus_ring;
use super::setting::large_text;
use super::text::{caption, tooltip};
use super::theme::{self, length};

/// A button that never submits anything but its own press.
pub(crate) fn action(
    label: String,
    kind: Kind,
    disabled: impl Fn() -> bool + Clone + 'static,
    pressed: impl Fn() + 'static,
) -> ButtonElement {
    action_button(label, kind, disabled).on_press(pressed)
}

/// Reports whether the button held focus at the press, even before the next commit.
pub(crate) fn action_with_focus(
    label: String,
    kind: Kind,
    pressed: impl Fn(bool) + 'static,
) -> ButtonElement {
    let focused = stored(false);
    let report = move |value| {
        Listener::from(move |_: &EventPayload| {
            focused.replace(value);
        })
    };
    action(label, kind, || false, move || pressed(focused.get()))
        .__listen(EventKind::Focus, report(true))
        .__listen(EventKind::Blur, report(false))
}

/// A default-size button of `kind` reading `label`, which grows to hold it at larger text.
pub(crate) fn action_button(
    label: impl IntoReactive<SharedString>,
    kind: Kind,
    disabled: impl Fn() -> bool + Clone + 'static,
) -> ButtonElement {
    growing(
        sized(label, kind, Size::Default.metrics(), disabled),
        Size::Default,
    )
}

/// A compact button, for headers, rows and the message box.
pub(crate) fn compact(
    label: impl IntoReactive<SharedString>,
    kind: Kind,
    disabled: impl Fn() -> bool + Clone + 'static,
) -> ButtonElement {
    sized(label, kind, Size::Compact.metrics(), disabled)
}

/// A compact quiet button in a list, named `name` and then `detail`. A name too long for its row is
/// cut, never the detail, and a screen reader hears `whole` of both.
pub(crate) fn compact_named(
    name: String,
    detail: Option<String>,
    whole: impl FnOnce(&str, &str) -> String,
) -> ButtonElement {
    let kind = Kind::Quiet;
    let said = detail
        .as_deref()
        .map_or_else(|| name.clone(), |detail| whole(&name, detail));
    frame(kind, Size::Compact.metrics(), || false)
        .accessibility_label(said)
        .flex_row()
        .justify_between()
        .gap_1()
        .child(
            button_label(name, kind, || false)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .truncate(),
        )
        .children(detail.map(|detail| button_label(detail, kind, || false).flex_shrink(0.0)))
}

/// A button of `size` reading a name, `cut` with "…" where its row is short of room. A screen reader
/// hears the whole name.
pub(crate) fn cut_to_fit(
    name: impl Fn() -> SharedString + Clone + 'static,
    kind: Kind,
    size: Size,
    cut: EllipsizeMode,
    disabled: impl Fn() -> bool + Clone + 'static,
) -> ButtonElement {
    let said = name.clone();
    frame(kind, size.metrics(), disabled.clone())
        .accessibility_label(move || Some(said()))
        .flex_row()
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .max_w(relative(1.0))
        .child(
            button_label(name, kind, disabled)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .truncate()
                .text_overflow(cut),
        )
}

/// A compact button's height, for a row or a slot that holds one.
pub(crate) fn compact_height() -> Points {
    height(Size::Compact.metrics())
}

/// The least room above and below a label together, in a window tall enough to spare it.
const LABEL_ROOM: f32 = 4.0;
/// The body lines a window holds from which its buttons take that room. A shorter one gives it to
/// the words between them.
const ROOMY_LINES: f32 = 14.0;

/// The height of a button of `metrics` that keeps one line: its label's with a little room, at
/// larger text, in whole points as the layout rounds it.
fn height(metrics: Metrics) -> Points {
    let scale = font_scale();
    // Segoe UI's line, the taller of the two systems' fonts.
    let line = (1.33 * tokens::LABEL_SIZE * scale).ceil();
    let roomy = window().height.0 >= ROOMY_LINES * length(theme::Size::LeadingBody, 20.0) * scale;
    px(metrics
        .height
        .max(line + if roomy { LABEL_ROOM } else { 0.0 }))
}

/// Lets a button of `size` grow around its label at larger text, and wrap the label where the
/// button would be wider than its place.
pub(crate) fn growing(button: ButtonElement, size: Size) -> ButtonElement {
    button.style_when(large_text, move |style| wrap_label(style, size))
}

/// The style of a button that grows around its label.
pub(crate) fn wrap_label(style: StyleRefinement, size: Size) -> StyleRefinement {
    style
        .h(auto())
        .min_h(px(size.metrics().height))
        .min_w(px(0.0))
        .max_w(relative(1.0))
}

pub(crate) fn key_eye(
    label: String,
    shown: impl Fn() -> bool + Copy + 'static,
    disabled: impl Fn() -> bool + 'static,
) -> nsh_base::ToggleElement {
    use super::control::{Pressable, clear};
    use nsh_core::element::{ImageSrc, svg};

    let outline = ImageSrc::svg_markup(
        r#"<svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7"><path d="M1 10 Q10 -3 19 10 Q10 23 1 10 Z"/><circle cx="10" cy="10" r="3"/></svg>"#,
    );
    let hidden = ImageSrc::svg_markup(
        r#"<svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7"><path d="M1 10 Q10 -3 19 10 Q10 23 1 10 Z M2 2 L18 18"/><circle cx="10" cy="10" r="3"/></svg>"#,
    );
    nsh_base::toggle()
        .accessibility_label(label)
        .pressed(shown)
        .disabled(disabled)
        .size(px(34.0))
        .rounded_md()
        .border_1()
        .border_color(|| nsh_base::theme().input)
        .items_center()
        .justify_center()
        .pressable(clear, || nsh_base::theme().foreground)
        .child(
            svg(move || {
                if shown() {
                    hidden.clone()
                } else {
                    outline.clone()
                }
            })
            .size(px(18.0))
            .text_color(|| nsh_base::theme().foreground),
        )
}

/// A compact Link whose confirmation keeps the original button's layout and interaction.
pub(crate) fn compact_link_with_confirmation(
    label: impl IntoReactive<SharedString>,
    confirmed: impl Fn() -> bool + Copy + 'static,
    confirmation: SharedString,
) -> ButtonElement {
    let kind = Kind::Link;
    let metrics = Size::Compact.metrics();
    frame(kind, metrics, || false)
        .child(
            button_label(label, kind, || false)
                .style_when(confirmed, Styled::invisible)
                .accessibility_elements_hidden(confirmed),
        )
        .child(when(confirmed, move || {
            view()
                .absolute()
                .inset_0()
                .px(px(kind.padding_x(metrics)))
                .justify_center()
                .pointer_events(PointerEvents::None)
                .accessibility_elements_hidden(true)
                .child(caption(confirmation.clone()))
        }))
}

/// A compact link that only looks disabled while `off`, for one that has to keep the focus: the system
/// takes it from a disabled control.
pub(crate) fn compact_link(
    label: impl IntoReactive<SharedString>,
    off: impl Fn() -> bool + 'static,
) -> ButtonElement {
    frame(Kind::Link, Size::Compact.metrics(), || false).child(button_label(label, Kind::Link, off))
}

/// The side of a [`compact_icon`] button, the same at every text size.
pub(crate) const COMPACT_ICON: f32 = Size::Compact.metrics().height;

/// A compact button showing only `icon`, the lines of SVG path data in a 20 by 20 box: this build of
/// NSH draws no SVG images. `name` is what a screen reader hears and what its tooltip reads.
pub(crate) fn compact_icon(
    name: String,
    icon: &'static str,
    kind: Kind,
    disabled: impl Fn() -> bool + Clone + 'static,
) -> ButtonElement {
    let off = disabled.clone();
    frame(kind, Size::Compact.metrics(), disabled)
        .w(px(COMPACT_ICON))
        // Bound, since a plain height yields to the frame's.
        .h(|| px(COMPACT_ICON))
        .px(px(0.0))
        .accessibility_label(name.clone())
        .tooltip(tooltip(name))
        .child(
            canvas(move || {
                let ink = if off() {
                    palette().disabled
                } else {
                    palette().faces(kind).rest.label
                };
                Painter::new()
                    .scale(0.8, 0.8)
                    .stroke_style(color(solid(ink)))
                    .line_width(1.7)
                    .line_cap(LineCap::Round)
                    .line_join(LineJoin::Round)
                    .stroke_svg(icon)
            })
            .size(px(16.0)),
        )
}

/// How far a compact link's words sit inside its press area, for one lined up with text.
pub(crate) const COMPACT_LINK_INSET: f32 = Kind::Link.padding_x(Size::Compact.metrics());

/// A compact pill set apart from the content, like Latest.
pub(crate) fn floating(label: impl IntoReactive<SharedString>, kind: Kind) -> ButtonElement {
    let round = Metrics {
        // Past half of any height, which the platforms draw as a pill.
        radius: 9999.0,
        ..Size::Compact.metrics()
    };
    sized(label, kind, round, || false)
}

/// A button of `kind` and `metrics` reading `label`.
fn sized(
    label: impl IntoReactive<SharedString>,
    kind: Kind,
    metrics: Metrics,
    disabled: impl Fn() -> bool + Clone + 'static,
) -> ButtonElement {
    frame(kind, metrics, disabled.clone()).child(button_label(label, kind, disabled))
}

fn frame(
    kind: Kind,
    metrics: Metrics,
    disabled: impl Fn() -> bool + Clone + 'static,
) -> ButtonElement {
    let face_off = disabled.clone();
    let [x1, y1, x2, y2] = motion::EASE_OUT;
    button()
        .disabled(disabled)
        .group()
        .h(move || height(metrics))
        .px(px(kind.padding_x(metrics)))
        .rounded(px(metrics.radius))
        .items_center()
        .justify_center()
        .transition_transform()
        .ease_spring(Spring {
            stiffness: motion::RELEASE_SPRING.0,
            damping: motion::RELEASE_SPRING.1,
            ..Spring::default()
        })
        .active(|s| {
            s.scale(move || {
                if reduce_motion() || !kind.sinks() {
                    1.0
                } else {
                    motion::PRESS_SCALE
                }
            })
            .ease_bezier(x1, y1, x2, y2)
            .duration(motion::PRESS_MS)
        })
        .disabled_style(|s| s.scale(1.0))
        .focus_visible(focus_ring)
        .child(
            view()
                .absolute()
                .inset_0()
                .rounded(px(metrics.radius))
                .border_1()
                .transition()
                .ease_bezier(x1, y1, x2, y2)
                .style_with(move |s| {
                    if face_off() {
                        disabled_face(s, kind)
                    } else {
                        face(s, kind)
                    }
                }),
        )
}

fn button_label(
    label: impl IntoReactive<SharedString>,
    kind: Kind,
    disabled: impl Fn() -> bool + 'static,
) -> Text {
    let [x1, y1, x2, y2] = motion::EASE_OUT;
    text(label)
        .text_size(px(tokens::LABEL_SIZE))
        .transition()
        .ease_bezier(x1, y1, x2, y2)
        .style_with(move |s| {
            if disabled() {
                s.text_color(solid(palette().disabled))
                    .font_weight(FontWeight(tokens::DISABLED_WEIGHT))
                    .duration(motion::STATE_MS)
            } else {
                label_style(s, kind)
            }
        })
}

fn palette() -> &'static tokens::Palette {
    if dark() { &DUSK } else { &DAY }
}

/// The disabled face in the look now: no fill, no depth, a dashed edge (none on a link); it
/// ignores the pointer.
fn disabled_face(s: StyleRefinement, kind: Kind) -> StyleRefinement {
    let edge = if kind == Kind::Link {
        Rgba::CLEAR
    } else {
        palette().disabled
    };
    s.border_dashed()
        .border_color(solid(edge))
        .bg(solid(Rgba::CLEAR))
        .bg_gradient_none()
        .shadow([])
        .duration(motion::STATE_MS)
}

/// The face's styles in the look now: at rest, under the group's pointer and pressed.
fn face(s: StyleRefinement, kind: Kind) -> StyleRefinement {
    let Faces {
        rest,
        hover,
        pressed,
    } = palette().faces(kind);
    painted(s, rest)
        .duration(motion::HOVER_OUT_MS)
        .group_hover(|s| painted(s, hover).duration(motion::HOVER_IN_MS))
        .group_active(|s| painted(s, pressed).duration(press_ms()))
}

/// How long a press takes to land: at once with Reduce motion.
fn press_ms() -> f32 {
    if reduce_motion() {
        0.0
    } else {
        motion::PRESS_MS
    }
}

/// The label's styles in the look now. A link's deepens under the pointer and again pressed, and
/// the pointer underlines it.
fn label_style(s: StyleRefinement, kind: Kind) -> StyleRefinement {
    let Faces {
        rest,
        hover,
        pressed,
    } = palette().faces(kind);
    let s = s
        .font_weight(FontWeight(tokens::LABEL_WEIGHT))
        .text_color(solid(rest.label))
        .duration(motion::HOVER_OUT_MS);
    if kind == Kind::Link {
        s.group_hover(|s| {
            s.text_color(solid(hover.label))
                .underline()
                .duration(motion::HOVER_IN_MS)
        })
        .group_active(|s| {
            s.text_color(solid(pressed.label))
                .underline()
                .duration(press_ms())
        })
    } else {
        s
    }
}

fn painted(s: StyleRefinement, face: Face) -> StyleRefinement {
    s.border_solid()
        .border_color(solid(face.edge))
        .bg(solid(face.fill))
        .bg_linear_to_b()
        .gradient_from(solid(face.light))
        .gradient_to(solid(face.light.faded()))
        .gradient_to_position(Percentage(tokens::LIGHT_STOP))
        .shadow([
            layer(face.shadow),
            BoxShadow {
                inset: true,
                ..layer(face.inset)
            },
        ])
}

fn layer(shadow: Shadow) -> BoxShadow {
    BoxShadow {
        offset_y: px(shadow.y),
        blur: px(shadow.blur),
        color: hsla(shadow.color).into(),
        ..BoxShadow::default()
    }
}

fn solid(color: Rgba) -> AdaptiveColor {
    let color = hsla(color);
    AdaptiveColor {
        light: color,
        dark: color,
    }
}

pub(super) fn hsla(color: Rgba) -> Hsla {
    let [r, g, b, a] = color.channels();
    Channels { r, g, b, a }.into()
}
