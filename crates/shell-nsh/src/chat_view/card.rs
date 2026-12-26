//! The card above the box that says why Kumo can't answer now, with the move that fixes it.

use kumochi_protocol::message::MANAGE_USAGE_URL;
use kumochi_shell_core::button::Size;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::threads::chat::Card;
use nsh_base::theme;
use nsh_core::element::{
    Accessible, Element, FontWeight, ParentElement, StyleRefinement, Styled, View, element_ref,
    open_url, px, request_animation_frame, signal, spawn, view, when,
};
use nsh_core::{LiveRegion, RevealOptions};

use super::List;
use super::row::caption;
use crate::platform::typing_view::Room;
use crate::ui::button::{Kind, compact, compact_height, wrap_label};
use crate::ui::text::{body, muted};

const PAD: f32 = 16.0;

fn action_style(style: StyleRefinement) -> StyleRefinement {
    wrap_label(style, Size::Compact).min_h(compact_height)
}

/// Open Connections goes to Settings; Pick another model opens the box's own picker, whose pick
/// lands as this chat's model change; Manage usage opens one browser tab until it answers.
pub(super) fn card(list: List, card: Card, room: Room) -> View {
    let shares_footer = move || room.shares_footer();
    let strings = list
        .conversation
        .strings
        .with(|strings| std::rc::Rc::clone(strings));
    let visit = list.visit.get();
    let inactive = move || !list.active.get();
    let (failed, opening, said) = (signal(false), signal(false), element_ref());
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
                            // The message can leave the card no room, which would take it out of view.
                            if !opened {
                                drop(request_animation_frame(move |_| {
                                    said.reveal(RevealOptions::default().animated(false));
                                }));
                            }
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
        .child(
            view()
                .element_ref(&room.moves)
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .children(moves),
        )
        .child(when(
            move || failed.get(),
            move || caption(open_failed.clone()).element_ref(&said),
        ))
}
