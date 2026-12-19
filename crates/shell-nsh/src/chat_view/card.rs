//! The card above the box that says why Kumo can't answer now, with the move that fixes it.

use kumochi_protocol::message::MANAGE_USAGE_URL;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::threads::chat::Card;
use nsh_base::theme;
use nsh_core::LiveRegion;
use nsh_core::element::{
    Accessible, FontWeight, Memo, ParentElement, Styled, View, open_url, px, signal, spawn, view,
    when,
};

use super::row::caption;
use super::{Input, List};
use crate::ui::button::{Kind, compact};
use crate::ui::text::{body, muted};

/// Open Connections goes to Settings; Pick another model opens the box's own picker, whose pick
/// lands as this chat's model change; Manage usage opens one browser tab until it answers.
pub(super) fn card(list: List, card: Card, manage_usage: Memo<bool>) -> View {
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
                .on_press(move || {
                    if list.accepts(visit) {
                        list.connections();
                    }
                }),
            ],
        ),
        Card::PlanUsedUp { pick } => {
            let blocked = move || inactive() || !manage_usage.get();
            let usage = compact(strings.get(Text::AccountManageUsage), Kind::Link, blocked)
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
                compact(
                    strings.get(Text::ChatPickAnotherModel),
                    Kind::Link,
                    inactive,
                )
                .on_press(move || {
                    if list.accepts(visit) {
                        list.send(Input::PickModel);
                        list.field.focus();
                    }
                })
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
        .p(px(16.0))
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
