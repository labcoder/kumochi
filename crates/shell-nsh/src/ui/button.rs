//! The app's button: one look per kind, with the shared states from `ui::control`.

use nsh_base::{ButtonElement, button, theme};
use nsh_core::element::{IntoReactive, ParentElement, SharedString, Styled, px, text};

use super::control::{Pressable, clear};
use super::theme::{Size, length};

/// How a button looks: a plain button is outlined, the destructive commit is filled red, and its
/// opener (or a removal) only red text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Plain,
    Primary,
    Danger,
    Destructive,
}

/// A button that never submits anything but its own press.
pub(crate) fn action(
    label: String,
    kind: Kind,
    disabled: impl Fn() -> bool + Clone + 'static,
    pressed: impl Fn() + 'static,
) -> ButtonElement {
    action_button(label, kind, disabled).on_press(pressed)
}

pub(crate) fn action_button(
    label: impl IntoReactive<SharedString>,
    kind: Kind,
    disabled: impl Fn() -> bool + Clone + 'static,
) -> ButtonElement {
    let (dim_fill, dim_text, dim_edge) = (disabled.clone(), disabled.clone(), disabled.clone());
    let ink = move || match kind {
        _ if dim_text() => theme().muted_foreground,
        Kind::Primary | Kind::Destructive => theme().primary_foreground,
        Kind::Danger => theme().destructive,
        Kind::Plain => theme().foreground,
    };
    button()
        .disabled(disabled)
        .px(px(13.0))
        .py(px(7.0))
        .rounded(|| px(length(Size::RadiusSm, 8.0)))
        .border_1()
        .border_color(move || match kind {
            Kind::Plain if dim_edge() => theme().border,
            Kind::Plain => theme().input,
            Kind::Primary | Kind::Destructive | Kind::Danger => clear(),
        })
        .pressable(
            move || match kind {
                Kind::Plain | Kind::Danger => clear(),
                _ if dim_fill() => theme().muted,
                Kind::Primary => theme().primary,
                Kind::Destructive => theme().destructive,
            },
            ink.clone(),
        )
        .child(text(label).text_color(ink))
}
