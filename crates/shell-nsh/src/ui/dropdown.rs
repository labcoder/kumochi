//! The app's dropdown: one of a short list, chosen from an outlined trigger that shows the choice,
//! as Paper draws it. Items are named by their place in the list.

use nsh_base::{SelectElement, SelectItem, SelectValue, select, theme};
use nsh_core::element::{
    Accessible, IntoReactive, ParentElement, Prop, SharedString, Styled, Text, px, text, view,
};
use nsh_core::geometry::relative;

use super::control::{clear, pressable_view};
use super::setting::large_text;
use super::theme::{Size, length};

/// A dropdown named `label` over `titles`, showing the `chosen` one and reporting the place of
/// the one a person picks. With none chosen, as when the saved one is gone, it shows
/// `placeholder`, muted, and screen readers hear it as the value. Every title is laid out, for the
/// app's own short lists: one that can grow or names things from outside is a [`fitting_dropdown`].
pub(crate) fn dropdown(
    label: String,
    titles: Vec<String>,
    placeholder: impl Into<Prop<Option<String>>>,
    chosen: impl Fn() -> Option<usize> + Clone + 'static,
    disabled: impl Fn() -> bool + Clone + 'static,
    choose: impl Fn(usize) + 'static,
) -> SelectElement {
    picker(
        label,
        titles,
        placeholder,
        chosen,
        disabled,
        choose,
        ChoiceWidth::Natural,
    )
}

/// A dropdown that is as big as its first title, or as its row makes it, whatever is picked. That
/// title is the app's own words and shows whole; the rest are names from outside, such as a
/// device's, cut short on one line and whole in the list.
pub(crate) fn fitting_dropdown(
    label: String,
    titles: Vec<String>,
    placeholder: impl Into<Prop<Option<String>>>,
    chosen: impl Fn() -> Option<usize> + Clone + 'static,
    disabled: impl Fn() -> bool + Clone + 'static,
    choose: impl Fn(usize) + 'static,
) -> SelectElement {
    picker(
        label,
        titles,
        placeholder,
        chosen,
        disabled,
        choose,
        ChoiceWidth::Fit,
    )
}

#[derive(Clone, Copy)]
enum ChoiceWidth {
    Natural,
    Fit,
}

fn picker(
    label: String,
    titles: Vec<String>,
    placeholder: impl Into<Prop<Option<String>>>,
    chosen: impl Fn() -> Option<usize> + Clone + 'static,
    disabled: impl Fn() -> bool + Clone + 'static,
    choose: impl Fn(usize) + 'static,
    width: ChoiceWidth,
) -> SelectElement {
    let fit = matches!(width, ChoiceWidth::Fit);
    let placeholder = placeholder.into();
    let none = placeholder;
    // As big as its biggest title, or its first where any can come, so a pick never changes the
    // room beside or under it.
    let none = title(move || none.get().unwrap_or_default());
    let sizing = if fit { 1 } else { titles.len() };
    let all = titles.iter().take(sizing).cloned().map(title).chain([none]);
    let others: Vec<_> = all
        .map(|title| title.invisible().accessibility_elements_hidden(true))
        .collect();
    let items: Vec<_> = titles
        .iter()
        .enumerate()
        .map(|(place, title)| SelectItem::new(place.to_string(), title.clone()))
        .collect();
    let (value, shown) = (chosen.clone(), chosen);
    let (dim, dim_edge) = (disabled.clone(), disabled.clone());
    let (empty, first) = (shown.clone(), shown.clone());
    let ink = move || {
        if dim() || empty().is_none() {
            theme().muted_foreground
        } else {
            theme().foreground
        }
    };
    select()
        .style_when(move || fit, |style| style.min_w(px(0.0)))
        .style_when(
            move || fit || large_text(),
            |style| style.max_w(relative(1.0)),
        )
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
        .popup_class(
            "p-1 rounded-md border border-border bg-popover text-popover-foreground shadow-md",
        )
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
                    view()
                        .grid()
                        .grid_cols(1)
                        .items_center()
                        .flex_grow(1.0)
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .children(others)
                        .child(
                            title(move || {
                                shown()
                                    .and_then(|place| titles.get(place).cloned())
                                    .or_else(|| placeholder.get())
                                    .unwrap_or_default()
                            })
                            .style_when(
                                move || fit,
                                |title| title.absolute().left(px(0.0)).right(px(0.0)),
                            )
                            .style_when(move || fit && first() != Some(0), Styled::truncate)
                            .text_color(ink),
                        ),
                )
                .child(
                    text("▾")
                        .flex_shrink_0()
                        .accessibility_elements_hidden(true)
                        .text_size(px(10.0))
                        .text_color(|| theme().muted_foreground),
                ),
        )
}

/// A title, laid over the others.
fn title(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .text_size(|| px(length(Size::TextBody, 14.0)))
        .line_height(|| px(length(Size::LeadingBody, 20.0)))
        .min_w(px(0.0))
        .col_start(1)
        .row_start(1)
}

#[cfg(test)]
mod tests {
    use nsh_core::element::{Component, Environment, IntoElement, JsEvent, NoEvent, Root, Scope};
    use nsh_core::platform::{Idiom, Os};
    use nsh_core::{ApproxTextEngine, Core, MountItem, Points, Size};

    use super::*;
    use crate::ui::theme::{Look, appearance, tokens};

    struct Options;

    impl Component for Options {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            view().p(px(24.0)).child(
                dropdown(
                    "Options".into(),
                    vec!["First".into(), "Second".into()],
                    Some(String::from("Choose")),
                    || None,
                    || false,
                    |_| {},
                )
                .default_open(true)
                .w(px(200.0)),
            )
        }
    }

    #[test]
    fn overlay_dropdown_options_use_the_popover_foreground() {
        for (look, foreground) in [(Look::Day, 0x1B1A_2BFF), (Look::Dusk, 0xF5F3_FFFF)] {
            let window = Size::new(Points(440.0), Points(320.0));
            let mut core = Core::new(ApproxTextEngine, window);
            core.set_environment(Environment {
                window,
                idiom: Idiom::Desktop,
                os: Os::Windows,
                ..Environment::default()
            });
            core.set_tokens(tokens().expect("product theme"));
            core.set_appearance(appearance(look));
            core.mount_root(&Root::new::<Options>(|| ()));
            let mut items = core.commit().expect("the dropdown mounted").items;
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                if let JsEvent::Event(id, kind, payload) = event {
                    core.component_event(id, kind, &payload);
                }
            }
            items.extend(
                core.commit()
                    .expect("the laid-out trigger opens the list")
                    .items,
            );
            for label in ["First", "Second"] {
                let ink = items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::Text { text, .. } if text.text == label => {
                            Some(text.spans[0].style.color.0)
                        }
                        _ => None,
                    })
                    .expect("the dropdown option is rendered");
                assert_eq!(ink, foreground, "{look:?} {label}");
            }
        }
    }
}
