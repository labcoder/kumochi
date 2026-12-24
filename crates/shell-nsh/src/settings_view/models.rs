//! Settings › Models: a row per job, each a button that opens the message box's picker. Chat is
//! Kumo's default, the value the chip in Kumo's chat writes too.

use kumochi_shell_core::strings::Text;
use nsh_core::element::{IntoElement, ParentElement, Signal, computed, view, when};
use nsh_core::overlay::Placement;

use super::super::erase::Screen;
use super::PreferencePress;
use crate::ui::picker::{ChipHeight, model_chip};
use crate::ui::setting::{row, title};
use crate::ui::text::caption;
use crate::words::catalog;

// shortcut: Chat is the only job; Drawing's row waits on its own setting (OSC-1539).
pub(super) fn content(
    screen: Signal<Screen>,
    visible: impl Fn() -> bool + Copy + 'static,
    generation: Option<u64>,
    preference: impl Fn(u64, PreferencePress) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let local = preference.clone();
    let local = move |press| {
        if let Some(generation) = generation {
            local(generation, PreferencePress::Local(press));
        }
    };
    let offered = computed(move || screen.with(|s| s.local.is_some()));
    let pick = move |input| {
        if let Some(generation) = generation {
            preference(generation, PreferencePress::Pick(input));
        }
    };
    let chip = computed(move || screen.with(|s| (*s.models).clone()));
    view()
        .child(title(strings.get(Text::Models)))
        .child(caption(strings.get(Text::ModelsNote)))
        .child(row(
            strings.get(Text::ModelsChat),
            caption(strings.get(Text::ModelsChatHelp)),
            move |_| {
                model_chip(
                    chip,
                    move || visible() && screen.with(|s| s.appearance_generation.is_some()),
                    Placement::Bottom,
                    ChipHeight::Label,
                    pick,
                )
            },
        ))
        .child(when(
            move || offered.get(),
            move || super::local::section(screen, visible, local.clone()),
        ))
}
