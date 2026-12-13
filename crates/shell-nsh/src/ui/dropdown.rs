//! The app's dropdown: one of a short list, chosen from an outlined trigger that shows the choice,
//! as Paper draws it. Items are named by their place in the list.

use nsh_base::{SelectElement, SelectItem, SelectValue, select, theme};
use nsh_core::element::{Accessible, ParentElement, Prop, SharedString, Styled, px, text, view};

use super::control::{clear, pressable_view};
use super::theme::{Size, length};

/// A dropdown named `label` over `titles`, showing the `chosen` one and reporting the place of
/// the one a person picks. With none chosen, as when the saved one is gone, it shows
/// `placeholder`, muted, and screen readers hear it as the value.
pub(crate) fn dropdown(
    label: String,
    titles: Vec<String>,
    placeholder: impl Into<Prop<Option<String>>>,
    chosen: impl Fn() -> Option<usize> + Clone + 'static,
    disabled: impl Fn() -> bool + Clone + 'static,
    choose: impl Fn(usize) + 'static,
) -> SelectElement {
    let placeholder = placeholder.into();
    let items: Vec<_> = titles
        .iter()
        .enumerate()
        .map(|(place, title)| SelectItem::new(place.to_string(), title.clone()))
        .collect();
    let (value, shown) = (chosen.clone(), chosen);
    let (dim, dim_edge) = (disabled.clone(), disabled.clone());
    let empty = shown.clone();
    let ink = move || {
        if dim() || empty().is_none() {
            theme().muted_foreground
        } else {
            theme().foreground
        }
    };
    select()
        .items(items)
        .value(move || {
            SelectValue::from(value().map(|place| SharedString::from(place.to_string())))
        })
        .disabled(disabled)
        .placeholder(move || placeholder.get().map(SharedString::from))
        .accessibility_label(label)
        .on_change(move |value: &Option<SharedString>| {
            if let Some(Ok(place)) = value.as_deref().map(str::parse) {
                choose(place);
            }
        })
        .offset(px(4.0))
        .popup_class("p-1 rounded-md border border-border bg-popover shadow-md")
        .item_class("px-2 py-1.5 rounded-md focus:bg-accent selected:font-medium")
        .trigger(
            pressable_view(view(), clear, || theme().foreground)
                .min_h(px(32.0))
                .px(px(12.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .rounded(|| px(length(Size::RadiusSm, 8.0)))
                .border_1()
                .border_color(move || {
                    if dim_edge() {
                        theme().border
                    } else {
                        theme().input
                    }
                })
                .child(
                    text(move || {
                        shown()
                            .and_then(|place| titles.get(place).cloned())
                            .or_else(|| placeholder.get())
                            .unwrap_or_default()
                    })
                    .text_size(|| px(length(Size::TextBody, 14.0)))
                    .line_height(|| px(length(Size::LeadingBody, 20.0)))
                    .text_color(ink),
                )
                .child(
                    text("▾")
                        .accessibility_elements_hidden(true)
                        .text_size(px(10.0))
                        .text_color(|| theme().muted_foreground),
                ),
        )
}
