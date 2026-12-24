//! The card above the box that says why Kumo can't answer now, with the move that fixes it.

use kumochi_protocol::message::MANAGE_USAGE_URL;
use kumochi_shell_core::button::Size;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::threads::chat::Card;
use nsh_base::theme;
use nsh_core::LiveRegion;
use nsh_core::element::{
    Accessible, FontWeight, ParentElement, Points, StyleRefinement, Styled, View, font_scale,
    open_url, px, signal, spawn, view, when,
};

use super::List;
use super::row::caption;
use crate::ui::button::{COMPACT_ICON, FLOATING_HEIGHT, Kind, compact, wrap_label};
use crate::ui::text::{body, muted};
use crate::ui::theme::{self, length};

const PAD: f32 = 16.0;

fn action_height() -> Points {
    px(COMPACT_ICON.max(17.0 * font_scale()))
}

/// Latest's slot, the card's padding and its title line.
pub(crate) fn recovery_viewport_min() -> Points {
    px(FLOATING_HEIGHT + PAD + length(theme::Size::LeadingBody, 20.0) * font_scale())
}

fn action_style(style: StyleRefinement) -> StyleRefinement {
    wrap_label(style, Size::Compact).min_h(action_height)
}

/// Open Connections goes to Settings; Pick another model opens the box's own picker, whose pick
/// lands as this chat's model change; Manage usage opens one browser tab until it answers.
pub(super) fn card(
    list: List,
    card: Card,
    shares_footer: impl Fn() -> bool + Copy + 'static,
) -> View {
    let strings = list
        .conversation
        .strings
        .with(|strings| std::rc::Rc::clone(strings));
    let visit = list.visit.get();
    let inactive = move || !list.active.get();
    let (failed, opening) = (signal(false), signal(false));
    let (title, about, moves) = match card {
        Card::NoModel => (
            Text::ChatNoModelTitle,
            Text::ChatNoModelBody,
            vec![
                compact(
                    strings.get(Text::ChatOpenConnections),
                    Kind::Primary,
                    inactive,
                )
                .style_when(shares_footer, action_style)
                .on_press(move || {
                    if list.accepts(visit) {
                        list.connections();
                    }
                }),
            ],
        ),
        Card::PlanUsedUp { pick } => {
            let manage_usage = list.moves.get().manage_usage;
            let blocked = move || inactive() || !manage_usage.get();
            let usage = compact(strings.get(Text::AccountManageUsage), Kind::Link, blocked)
                .style_when(shares_footer, action_style)
                .on_press(move || {
                    if list.accepts(visit)
                        && manage_usage.get_untracked()
                        && !opening.get_untracked()
                    {
                        opening.set(true);
                        failed.set(false);
                        let opened = open_url(MANAGE_USAGE_URL);
                        drop(spawn(async move {
                            let opened = opened.await;
                            opening.set(false);
                            failed.set(!opened);
                        }));
                    }
                });
            let another = pick.then(|| {
                list.pick_model(visit)
                    .style_when(shares_footer, action_style)
            });
            (
                Text::ChatPlanUsedUpTitle,
                Text::ChatPlanUsedUpBody,
                std::iter::once(usage).chain(another).collect(),
            )
        }
    };
    let open_failed = strings.get(Text::ChatOpenFailed);
    view()
        .mx(px(16.0))
        .mb(px(12.0))
        .p(px(PAD))
        .flex_col()
        .gap(px(8.0))
        .rounded(px(16.0))
        .bg(|| theme().card)
        .accessibility_live_region(|| LiveRegion::Polite)
        .child(body(strings.get(title)).font_weight(FontWeight::SEMIBOLD))
        .child(muted(strings.get(about)))
        .child(view().flex_row().flex_wrap().gap(px(8.0)).children(moves))
        .child(when(
            move || failed.get(),
            move || caption(open_failed.clone()),
        ))
}
