use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use kumochi_protocol::geometry::PhysicalPoint;
use kumochi_shell_core::button::Size as ButtonSize;
use kumochi_shell_core::presenter::DismissTarget;
use kumochi_shell_core::strings::Text;
use nsh_base::ButtonElement;
use nsh_core::element::{
    Accessible, Element, ElementRef, IntoElement, ParentElement, StyleRefinement, Styled, View,
    announce_for_accessibility, dynamic, effect, element_ref, layout_rtl, px,
    request_animation_frame, scroll, view, when,
};

use super::{Header, Panel};
use crate::drawing::{DismissChoice, DismissName as Name, DismissOffer};
use crate::platform::DISMISS_ESCAPE;
use crate::platform::shell::NativeEvent;
use crate::platform::typing_view::{EndShows, HeaderEnd, header_height, header_side};
use crate::ui::button::{Kind, compact, compact_icon, compact_named, growing};
use crate::ui::control::RING_REACH;
use crate::ui::focus::keep_focus;
use crate::ui::kumo::HEADER_ROOM;
use crate::ui::text::caption;
use crate::words::catalog;

/// Two cards, the front one crossed out.
const ONE_OF_TWO: &str = "M4.5 6.5 H11.5 A2 2 0 0 1 13.5 8.5 V15.5 A2 2 0 0 1 11.5 17.5 H4.5 \
    A2 2 0 0 1 2.5 15.5 V8.5 A2 2 0 0 1 4.5 6.5 Z M6.5 3 H15 A2 2 0 0 1 17 5 V13.5 \
    M6 10 L10 14 M10 10 L6 14";

static SERIAL: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, PartialEq)]
pub(super) struct Picker {
    pub(super) serial: u64,
    opening: u64,
    state: State,
}

impl Picker {
    fn notice(&self) -> Option<Text> {
        match &self.state {
            State::Ready(offer) => offer.notice(),
            State::Checking | State::Unavailable => None,
        }
    }
}

#[derive(Clone, PartialEq)]
enum State {
    Checking,
    Unavailable,
    Ready(Arc<DismissOffer>),
}

impl Panel {
    fn arm_dismissal(&self, life: u64) {
        let Some(opening) = self
            .opening
            .get()
            .filter(|_| self.window_life.get() == Some(life))
        else {
            return;
        };
        if !self.dismiss_available.get_untracked() || self.dismissal.with_untracked(Option::is_some)
        {
            return;
        }
        let serial = SERIAL.fetch_add(1, Relaxed);
        if self
            .natives
            .try_send(NativeEvent::ArmDismissal { opening, serial })
            .is_ok()
        {
            DISMISS_ESCAPE.store(serial, Relaxed);
            self.dismissal.set(Some(Picker {
                serial,
                opening,
                state: State::Checking,
            }));
        }
    }

    pub(in crate::platform) fn dismiss_offer(&self, serial: u64, offer: Option<DismissOffer>) {
        self.dismissal.update(|picker| {
            if let Some(picker) = picker.as_mut().filter(|p| p.serial == serial) {
                picker.state =
                    offer.map_or(State::Unavailable, |offer| State::Ready(Arc::new(offer)));
            }
        });
    }

    /// Opens the picker a refused choice closed, unless the panel or another picker moved on.
    pub(in crate::platform) fn dismiss_again(
        &self,
        opening: u64,
        serial: u64,
        offer: Option<DismissOffer>,
    ) {
        if self.opening.get() != Some(opening) || self.dismissal.with_untracked(Option::is_some) {
            return;
        }
        DISMISS_ESCAPE.store(serial, Relaxed);
        self.dismissal.set(Some(Picker {
            serial,
            opening,
            state: offer.map_or(State::Unavailable, |offer| State::Ready(Arc::new(offer))),
        }));
    }

    pub(in crate::platform) fn dismiss_escape(self: &Rc<Self>, serial: u64) {
        if self
            .dismissal
            .with_untracked(|p| p.as_ref().is_some_and(|p| p.serial == serial))
        {
            self.close_and_refocus();
        }
    }

    pub(super) fn close_dismissal(&self) {
        if let Some(serial) = self
            .dismissal
            .with_untracked(|p| p.as_ref().map(|p| p.serial))
        {
            DISMISS_ESCAPE
                .compare_exchange(serial, 0, Relaxed, Relaxed)
                .ok();
            self.dismissal.set(None);
        }
    }

    fn close_and_refocus(self: &Rc<Self>) {
        self.close_dismissal();
        if let Some(opening) = self.opening.get()
            && self.dismiss_button.get().is_some()
        {
            let panel = Rc::downgrade(self);
            self.root.run(|| {
                drop(request_animation_frame(move |_| {
                    if let Some(focus) = panel
                        .upgrade()
                        .filter(|panel| {
                            panel.opening.get() == Some(opening)
                                && panel.dismissal.try_get() == Some(None)
                        })
                        .and_then(|panel| panel.dismissal_focus())
                    {
                        focus.focus();
                    }
                }));
            });
        }
    }

    /// The current opener, or the selected tab when neither place shows it.
    fn dismissal_focus(&self) -> Option<ElementRef> {
        let header = self.header.get();
        if self.dismiss_available.get_untracked()
            && header.is_none_or(|header| header.converses(self.view.tasks()))
            && let Some(button) = self
                .dismiss_button
                .get()
                .filter(|button| button.node().is_some())
        {
            return Some(button);
        }
        header.and_then(Header::selected_tab)
    }

    fn choose_dismissal(
        self: &Rc<Self>,
        serial: u64,
        choice: impl FnOnce() -> Option<DismissChoice>,
    ) {
        let chosen = self.dismissal.with_untracked(|picker| {
            let picker = picker
                .as_ref()
                .filter(|p| p.serial == serial && self.opening.get() == Some(p.opening))?;
            let State::Ready(offer) = &picker.state else {
                return None;
            };
            Some((picker.opening, Arc::clone(offer)))
        });
        if let Some((opening, offer)) = chosen {
            self.close_and_refocus();
            if let Some(choice) = choice() {
                drop(self.natives.try_send(NativeEvent::ConfirmDismissal {
                    opening,
                    serial,
                    offer,
                    choice,
                }));
            }
        }
    }

    /// Opens the picker while a conversation shows: a row over it, or an icon in the header of a
    /// panel too short for the row. Only one is mounted. Above the header the row would push it from
    /// where the overlay draws Kumo.
    pub(super) fn dismiss_one(
        self: &Rc<Self>,
        life: u64,
        header: Header,
        end: HeaderEnd,
    ) -> [View; 2] {
        let trigger = element_ref();
        self.dismiss_button.set(Some(trigger));
        let available = self.dismiss_available;
        let panel = Rc::downgrade(self);
        keep_focus(
            trigger,
            move || available.get(),
            move || {
                if let Some(focus) = panel
                    .upgrade()
                    .filter(|panel| {
                        panel.window_life.get() == Some(life)
                            && header.admitted.get_untracked()
                            && panel.dismissal.try_get() == Some(None)
                    })
                    .and_then(|panel| panel.dismissal_focus())
                {
                    focus.focus();
                }
            },
        );
        let off = move || !header.admitted.get();
        let (in_row, in_header) = (Rc::clone(self), Rc::clone(self));
        let tasks = self.view.tasks();
        let row = view()
            .flex_row()
            .flex_shrink_0()
            .justify_end()
            .px(header_side)
            .child(when(
                move || end.shows.get() == EndShows::Words && available.get(),
                move || {
                    let arm = Rc::clone(&in_row);
                    compact(catalog().get(Text::DismissOne), Kind::Quiet, off)
                        .element_ref(&trigger)
                        .on_press(move || arm.arm_dismissal(life))
                },
            ));
        // It takes no gap in a header that has its words.
        let words = move |s: StyleRefinement| {
            if end.shows.get() == EndShows::Words {
                s.hidden()
            } else {
                s
            }
        };
        let icon = view().style_with(words).child(when(
            move || {
                matches!(end.shows.get(), EndShows::BothIcons | EndShows::DismissIcon)
                    && available.get()
                    && header.converses(tasks)
            },
            move || {
                let arm = Rc::clone(&in_header);
                compact_icon(
                    catalog().get(Text::DismissOne),
                    ONE_OF_TWO,
                    Kind::Quiet,
                    off,
                )
                .element_ref(&trigger)
                .on_press(move || arm.arm_dismissal(life))
            },
        ));
        [row, icon]
    }

    pub(super) fn with_dismissal<T: IntoElement>(
        self: &Rc<Self>,
        bodies: T,
        cursor: fn() -> Option<PhysicalPoint>,
    ) -> impl IntoElement + use<T> {
        let shown = self.dismissal;
        let picking = move || shown.with(Option::is_some);
        let panel = Rc::clone(self);
        view()
            .size_full()
            .relative()
            .child(
                view()
                    .size_full()
                    .style_with(move |s| if picking() { s.hidden() } else { s })
                    .accessibility_elements_hidden(picking)
                    .child(bodies),
            )
            .child(when(picking, move || panel.dismissal_view(cursor)))
    }

    fn dismissal_view(
        self: &Rc<Self>,
        cursor: fn() -> Option<PhysicalPoint>,
    ) -> impl IntoElement + use<> {
        let shown = self.dismissal;
        let serial = shown.with_untracked(|p| p.as_ref().map_or(0, |p| p.serial));
        let (point, first, cancel_button) = (element_ref(), element_ref(), element_ref());
        let ready = move || {
            shown.with(|p| {
                p.as_ref()
                    .is_some_and(|p| matches!(p.state, State::Ready(_)))
            })
        };
        let notice = move || shown.with(|p| p.as_ref().and_then(Picker::notice));
        effect(move || {
            let target = match (ready(), notice()) {
                (false, _) => cancel_button,
                (true, None) => point,
                (true, Some(notice)) => {
                    announce_for_accessibility(catalog().get(notice));
                    first
                }
            };
            drop(request_animation_frame(move |_| target.focus()));
        });
        let (choose, cancel) = (Rc::clone(self), Rc::clone(self));
        let words = catalog();
        let choices = scroll()
            .keep_content_mounted()
            .flex_1()
            .min_h(px(0.0))
            .m(px(-RING_REACH));
        view()
            .absolute()
            .inset_0()
            .flex_col()
            .px_3()
            .pb_3()
            .gap_2()
            .child(instructions())
            .child(
                view()
                    .flex_row()
                    .gap_2()
                    .child(
                        compact(words.get(Text::DismissPoint), Kind::Secondary, move || {
                            !ready()
                        })
                        .element_ref(&point)
                        .on_press({
                            let choose = Rc::clone(&choose);
                            move || {
                                choose.choose_dismissal(serial, || {
                                    cursor().map(DismissChoice::Point)
                                });
                            }
                        }),
                    )
                    .child(
                        compact(words.get(Text::DismissCancel), Kind::Quiet, || false)
                            .element_ref(&cancel_button)
                            .on_press(move || cancel.dismiss_escape(serial)),
                    ),
            )
            .child(dynamic(move || {
                view().children(notice().map(|notice| caption(catalog().get(notice))))
            }))
            .child(
                choices.child(view().p(px(RING_REACH)).child(dynamic(move || {
                    let words = catalog();
                    shown.with(|p| match p.as_ref().map(|p| &p.state) {
                        Some(State::Ready(offer)) => view().flex_col().gap_1().children(
                            offer
                                .targets
                                .iter()
                                .enumerate()
                                .map(|(index, &(target, _))| {
                                    let choose = Rc::clone(&choose);
                                    let row = listed(offer, index).on_press(move || {
                                        choose.choose_dismissal(serial, || {
                                            Some(DismissChoice::Listed(target))
                                        });
                                    });
                                    if index == 0 {
                                        row.element_ref(&first)
                                    } else {
                                        row
                                    }
                                })
                                .collect::<Vec<_>>(),
                        ),
                        Some(State::Checking) => {
                            view().child(caption(words.get(Text::DismissChecking)))
                        }
                        _ => view().child(caption(words.get(Text::DismissUnavailable))),
                    })
                }))),
            )
    }
}

/// What to do, beside Kumo: the overlay draws him over the panel at the side the layout starts at.
fn instructions() -> impl IntoElement {
    view()
        .flex_shrink_0()
        .min_h(header_height)
        .justify_center()
        .py_1()
        .style_with(|s| {
            let room = px(HEADER_ROOM - 12.0);
            if layout_rtl() { s.pr(room) } else { s.pl(room) }
        })
        .child(caption(catalog().get(Text::DismissInstructions)))
}

/// The button of the target at `index`: its title or its number, then where it is. Only a title is
/// cut to fit; a number wraps, since it tells the rows apart.
fn listed(offer: &DismissOffer, index: usize) -> ButtonElement {
    let words = catalog();
    let (target, position) = offer.targets[index];
    let Name {
        title,
        side,
        numbered,
    } = &offer.names[index];
    let place = words.dismiss_place(position, *side, numbered.then_some(index + 1));
    let whole = |choice: &str, place: &str| words.dismiss_target(choice, place);
    if let Some(title) = title {
        let choice = words.with_words(Text::DismissTitled, title);
        return compact_named(choice, place, whole);
    }
    let label = match target {
        DismissTarget::Card(_) => Text::DismissCard,
        DismissTarget::Mark(..) => Text::DismissMark,
    };
    let choice = words.with_words(label, &(index + 1).to_string());
    let name = place.map_or_else(|| choice.clone(), |place| whole(&choice, &place));
    growing(compact(name, Kind::Quiet, || false), ButtonSize::Compact).items_start()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Instant;

    use kumochi_protocol::message::SceneId;
    use nsh_core::canvas::CanvasOp;
    use nsh_core::desktop::{
        DesktopCommand, WindowEvent, WindowKind, WindowPlacement, WindowState,
    };
    use nsh_core::element::desktop::{open_window, window};
    use nsh_core::element::{
        Component, EdgeInsets, Environment, IntoElement, JsEvent, NoEvent, Owner, Root, Runtime,
        Scope, px, spawn, view,
    };
    use nsh_core::platform::Os;
    use nsh_core::{
        AccessibilityRole, Command, Core, EventKind, EventPayload, MountItem, NodeId, PressEvent,
    };

    use super::super::tests::{activate_tab, frame_of, labelled, path_from_root, tab_node};
    use super::{
        DismissChoice, DismissOffer, DismissTarget, NativeEvent, Panel, PhysicalPoint, State, Text,
        catalog,
    };
    use crate::platform::shell::TypingEvent;
    use crate::platform::{chat_view::Conversation, shell::chat, surface_view::ViewState};

    thread_local! {
        static REPORTS: Cell<Option<async_channel::Receiver<NativeEvent>>> = const { Cell::new(None) };
        static AGAIN: Cell<Option<async_channel::Sender<(u64, u64)>>> = const { Cell::new(None) };
        static DRAWINGS: Cell<Option<async_channel::Sender<bool>>> = const { Cell::new(None) };
        static CHAT: Cell<Option<chat::Chat>> = const { Cell::new(None) };
    }

    const POINTER: PhysicalPoint = PhysicalPoint([350, 42]);
    struct MountedPicker<const FOUND: bool, const MARKS: usize = 0>;

    impl<const FOUND: bool, const MARKS: usize> Component for MountedPicker<FOUND, MARKS> {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let (send, reports) = async_channel::unbounded();
            let panel = Panel::new(send, Owner::current());
            panel.dismiss_available.set(true);
            panel.begin(1, Instant::now());
            panel.window_life.set(Some(1));
            let header = super::super::Header::mounted(
                kumochi_shell_core::presence::navigation::Navigation::default(),
                None,
            );
            header.admitted.set(true);
            panel.header.set(Some(header));
            panel.arm_dismissal(1);
            let Ok(NativeEvent::ArmDismissal { serial, .. }) = reports.try_recv() else {
                panic!("picker armed");
            };
            let offer = DismissOffer::for_panel_test().with_panel_test_marks(MARKS);
            panel.dismiss_offer(serial, Some(offer));
            REPORTS.set(Some(reports));
            let (again, refused) = async_channel::unbounded();
            AGAIN.set(Some(again));
            let refused_panel = Rc::clone(&panel);
            spawn(async move {
                while let Ok((opening, serial)) = refused.recv().await {
                    let offer = DismissOffer::refused_for_panel_test();
                    refused_panel.dismiss_again(opening, serial, Some(offer));
                }
            });
            let end = header.targets.expect("mounted").end;
            let [row, _] = panel.dismiss_one(1, header, end);
            panel.with_dismissal(row, || FOUND.then_some(POINTER))
        }
    }

    #[test]
    fn tab_reaches_offscreen_drawing_dismissal_choices() {
        use nsh_core::{Points, Size};

        let choices: Vec<_> = (2..=12)
            .map(|n| format!("Dismiss screen mark {n} (Center)"))
            .collect();
        let expected: Vec<_> = ["Dismiss at pointer", "Cancel", "Dismiss drawing 1 (Center)"]
            .into_iter()
            .chain(choices.iter().map(String::as_str))
            .collect();
        let window = Size::new(Points(520.0), Points(320.0));
        let mut core = Core::new(nsh_core::ApproxTextEngine, window);
        core.set_content_culling(true);
        core.set_font_scale(2.25);
        core.set_environment(Environment {
            window,
            font_scale: 2.25,
            ..Environment::default()
        });
        core.set_tokens(crate::ui::theme::tokens().expect("the product theme"));
        core.set_tree_order_tracking(true);
        core.mount_root(&Root::new::<MountedPicker<true, 11>>(|| ()));
        let mut items = Vec::new();
        for _ in 0..8 {
            core.run_component_tasks();
            items.extend(core.commit().into_iter().flat_map(|batch| batch.items));
        }
        crate::platform::app::tests::assert_mounted_tabs(
            &core,
            &items,
            &expected,
            "drawing dismissal",
        );
        for name in expected {
            let fault = super::super::ring_fault(&mut core, button(&items, name));
            assert_eq!(fault, None, "{name}'s focus ring");
        }
    }

    #[test]
    fn native_pointer_press_confirms_once_and_returns_focus() {
        press_pointer::<true>();
    }

    #[test]
    fn native_pointer_press_returns_focus_even_when_the_cursor_is_unavailable() {
        press_pointer::<false>();
    }

    fn button(items: &[MountItem], label: &str) -> NodeId {
        let id = items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == label => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("picker label present: {label}"));
        super::super::tests::path_from_root(items, id)
            .into_iter()
            .rev()
            .find(|node| {
                items.iter().any(|item| {
                    matches!(item, MountItem::ViewProps { id, props }
                        if id == node && props.accessibility.role == AccessibilityRole::Button)
                })
            })
            .unwrap_or_else(|| panic!("picker button present: {label}"))
    }

    /// Mutations: leave the picker closed; leave the focus on the pointer's button; open it for
    /// another opening.
    #[test]
    fn a_refused_choice_opens_the_list_again_and_says_why() {
        let (mut core, items) = super::super::tests::mount::<MountedPicker<true>>();
        let reports = REPORTS.take().expect("mounted panel reports");
        let again = AGAIN.take().expect("the mounted panel hears refusals");
        let turn = |core: &mut Core<crate::platform::TextEngine>| {
            core.run_component_tasks();
            let mut items = core.commit().map_or(Vec::new(), |batch| batch.items);
            core.run_frame(Instant::now());
            core.run_component_tasks();
            items.extend(core.commit().into_iter().flat_map(|batch| batch.items));
            items
        };
        turn(&mut core);
        let words = catalog();
        let place = words.dismiss_place(Some(Text::Center), None, None);
        let label = words.dismiss_target(
            &words.with_words(Text::DismissCard, "1"),
            &place.expect("a place"),
        );
        let press = EventPayload::Press(PressEvent::default());
        assert!(core.component_event(button(&items, &label), EventKind::Press, &press));
        let Ok(NativeEvent::ConfirmDismissal {
            opening: 1,
            serial,
            choice: DismissChoice::Listed(_),
            ..
        }) = reports.try_recv()
        else {
            panic!("the list press must confirm");
        };
        let said = catalog().get(Text::DismissMoving);
        let says = |items: &[MountItem]| {
            items
                .iter()
                .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == said))
        };
        turn(&mut core);
        let mut answered = |opening| {
            again.try_send((opening, serial)).expect("mounted");
            (0..3).flat_map(|_| turn(&mut core)).collect::<Vec<_>>()
        };
        assert!(!says(&answered(2)), "another opening's refusal");
        let items = answered(1);
        assert!(says(&items));
        assert!(items.iter().any(|item| matches!(
            item,
            MountItem::Command { command: Command::Announce(spoken), .. } if *spoken == said
        )));
        let first = button(&items, &label);
        let focused = items.iter().rev().find_map(|item| match item {
            MountItem::Command {
                id,
                command: Command::Focus,
            } => Some(*id),
            _ => None,
        });
        assert_eq!(focused, Some(first), "the list is where to choose");
    }

    /// Kumo stands at the side the layout starts at, in points of his own, whatever the text size.
    /// Mutations: no room beside him; room at the left alone; a row that doesn't grow.
    #[test]
    fn nothing_in_the_picker_is_under_kumo_at_any_text_size_or_direction() {
        use super::super::tests::{frame_of, mount_scaled};

        let [across, bottom] = crate::ui::kumo::header_reach();
        for scale in [1.0, 1.25, 1.5, 2.0, 2.25] {
            for rtl in [false, true] {
                let items = mount_scaled::<MountedPicker<true>>(scale, rtl).1;
                let words = [
                    Text::DismissInstructions,
                    Text::DismissPoint,
                    Text::DismissCancel,
                ]
                .map(|text| catalog().get(text));
                let frames = words.each_ref().map(|said| {
                    let id = items
                        .iter()
                        .find_map(|item| match item {
                            MountItem::Text { id, text, .. } if text.text == *said => Some(*id),
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("the picker reads {said}"));
                    frame_of(&items, id)
                });
                let at = format!("{scale}× rtl={rtl}");
                for (said, frame) in words.iter().zip(frames) {
                    let clear = if rtl {
                        520.0 - frame.right().0
                    } else {
                        frame.left().0
                    };
                    assert!(
                        clear >= across || frame.top().0 >= bottom,
                        "{at}: {said:?} at {frame:?} is under Kumo, who reaches {across}, {bottom}"
                    );
                    assert!(
                        frame.left().0 >= 0.0 && frame.right().0 <= 520.0,
                        "{at}: {said:?} at {frame:?} leaves the panel"
                    );
                }
                assert!(
                    frames[1].top() >= frames[0].bottom(),
                    "{at}: the buttons are under the instructions"
                );
            }
        }
    }

    const LONG: &str =
        "How rain comes back from the sea, over the hills and down again, twice a year";

    struct TitledPicker<const MIXED: bool = false>;

    impl<const MIXED: bool> Component for TitledPicker<MIXED> {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let (send, reports) = async_channel::unbounded();
            let panel = Panel::new(send, Owner::current());
            panel.dismiss_available.set(true);
            panel.begin(1, Instant::now());
            panel.window_life.set(Some(1));
            panel.arm_dismissal(1);
            let Ok(NativeEvent::ArmDismissal { serial, .. }) = reports.try_recv() else {
                panic!("picker armed");
            };
            let second = if MIXED { "Blue square" } else { LONG };
            panel.dismiss_offer(
                serial,
                Some(DismissOffer::titled_for_panel_test(LONG, second)),
            );
            REPORTS.set(Some(reports));
            panel.with_dismissal(view(), || None)
        }
    }

    /// The whole docked panel, its header taking input.
    fn whole_panel<const HAS_DRAWING: bool>() -> impl IntoElement {
        let (send, reports) = async_channel::unbounded();
        REPORTS.set(Some(reports));
        let conversation = CHAT.take().map(Conversation::new);
        let panel = Panel::make(
            send,
            Owner::current(),
            None,
            None,
            None,
            conversation.map_or_else(ViewState::new, |chat| ViewState::with_chat(chat, None)),
        );
        panel.dismiss_available.set(HAS_DRAWING);
        let (drawings, changed) = async_channel::unbounded();
        DRAWINGS.set(Some(drawings));
        let panel_updates = Rc::clone(&panel);
        spawn(async move {
            while let Ok(available) = changed.recv().await {
                panel_updates.dismiss_available.set(available);
                if let Some(conversation) = conversation {
                    conversation.changed();
                }
            }
        });
        panel.window_life.set(Some(1));
        let field = nsh_core::element::element_ref();
        panel.field.set(Some(field));
        let now = Instant::now();
        let (_arrival, _stopped) = panel.begin(1, now);
        let bodies = panel.bodies(1, field);
        panel.finish(1, TypingEvent::Activated(1), now);
        panel.with_dismissal(bodies, || None)
    }

    struct WholePanel;

    impl Component for WholePanel {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            whole_panel::<true>()
        }
    }

    /// The whole panel in a window of its own, as the app opens it.
    struct PanelWindow<const HAS_DRAWING: bool>;

    impl<const HAS_DRAWING: bool> Component for PanelWindow<HAS_DRAWING> {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            open_window(
                window()
                    .id("typing")
                    .kind(WindowKind::Panel)
                    .content(whole_panel::<HAS_DRAWING>),
            );
            view()
        }
    }

    /// [`PanelWindow`] mounted, with every item since. The app's own size never changes.
    struct Opened {
        core: Core<crate::platform::TextEngine>,
        items: Vec<MountItem>,
        window: NodeId,
    }

    impl Opened {
        #[expect(
            clippy::fn_params_excessive_bools,
            reason = "the layout's direction, as the platform gives it"
        )]
        fn new(extent: [u16; 2], font_scale: f32, rtl: bool) -> Self {
            Self::mount::<true>(extent, font_scale, rtl)
        }

        #[expect(
            clippy::fn_params_excessive_bools,
            reason = "the layout's direction, as the platform gives it"
        )]
        fn mount<const HAS_DRAWING: bool>(extent: [u16; 2], font_scale: f32, rtl: bool) -> Self {
            let app = nsh_core::Size::new(px(1000.0), px(800.0));
            let mut core = Core::new(crate::platform::TextEngine::default(), app);
            core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
            core.set_font_scale(font_scale);
            core.set_environment(Environment {
                os: Os::Windows,
                window: app,
                font_scale,
                rtl,
                ..Environment::default()
            });
            core.set_tree_order_tracking(true);
            core.mount_root(&Root::new::<PanelWindow<HAS_DRAWING>>(|| ()));
            let items = core.commit().expect("the window opened").items;
            let window = items
                .iter()
                .find_map(|item| match item {
                    MountItem::Command {
                        id,
                        command: Command::Desktop(command),
                    } if matches!(**command, DesktopCommand::OpenWindow(_)) => Some(*id),
                    _ => None,
                })
                .expect("the panel's window");
            let mut opened = Self {
                core,
                items,
                window,
            };
            opened.resize(extent);
            opened
        }

        fn resize(&mut self, extent: [u16; 2]) {
            let [width, height] = extent.map(f32::from);
            let size = nsh_core::Size::new(px(width), px(height));
            let bounds = nsh_core::Bounds::new(nsh_core::Point::new(px(0.0), px(0.0)), size);
            let state = WindowState::new(bounds, WindowPlacement::default());
            self.core.component_event(
                self.window,
                EventKind::Window,
                &EventPayload::Window(Box::new(WindowEvent::State(Box::new(state)))),
            );
            self.core
                .set_root_size(self.window, size, EdgeInsets::default());
            self.settle();
        }

        /// Runs what follows a change, and returns what it mounted.
        fn settle(&mut self) -> Vec<MountItem> {
            let from = self.items.len();
            for _ in 0..4 {
                self.core.run_component_tasks();
                self.items
                    .extend(self.core.commit().into_iter().flat_map(|batch| batch.items));
                // The engine hands a commit's layouts to their listeners.
                let mut events = Vec::new();
                self.core.take_events(&mut events);
                for event in events {
                    if let JsEvent::Event(id, kind, payload) = event {
                        self.core.component_event(id, kind, &payload);
                    }
                }
                self.core.run_frame(Instant::now());
            }
            self.items[from..].to_vec()
        }

        fn press(&mut self, id: NodeId) {
            let press = EventPayload::Press(PressEvent::default());
            assert!(self.core.component_event(id, EventKind::Press, &press));
        }

        /// The mounted buttons named `names`, in Tab order, with their places in it.
        fn buttons(&self, names: &[&str]) -> Vec<(String, NodeId)> {
            let order = self.items.iter().rev().find_map(|item| match item {
                MountItem::TreeOrder(order) => Some(order),
                _ => None,
            });
            let text_in = |node: NodeId| {
                self.items.iter().find_map(|item| match item {
                    MountItem::Text { id, text, .. }
                        if path_from_root(&self.items, *id).contains(&node) =>
                    {
                        Some(text.text.clone())
                    }
                    _ => None,
                })
            };
            let buttons = order.expect("the Tab order").iter().filter_map(|&node| {
                let props = self.items.iter().rev().find_map(|item| match item {
                    MountItem::ViewProps { id, props } if *id == node => Some(props),
                    _ => None,
                })?;
                if props.accessibility.role != AccessibilityRole::Button
                    || !props.focus_stop(self.core.listens(node, EventKind::Press))
                {
                    return None;
                }
                let name = props.accessibility.label.as_ref().map(ToString::to_string);
                Some((name.or_else(|| text_in(node))?, node))
            });
            buttons
                .filter(|(name, _)| names.contains(&name.as_str()))
                .collect()
        }

        /// Whether a canvas in `node` strokes a path. A picture the build can't decode mounts none.
        fn draws(&self, node: NodeId) -> bool {
            self.items.iter().any(|item| {
                matches!(item, MountItem::Canvas { id, drawing }
                    if drawing.ops.iter().any(|op| matches!(op, CanvasOp::Stroke(Some(path)) if !path.is_empty()))
                        && path_from_root(&self.items, *id).contains(&node))
            })
        }

        /// A node's left and right in the window.
        fn sides(&self, node: NodeId) -> [f32; 2] {
            let frame = frame_of(&self.items, node);
            [frame.left().0, frame.right().0]
        }
    }

    #[test]
    fn a_panel_without_drawings_has_no_dismiss_one_button() {
        let panel = Opened::mount::<false>([520, 600], 1.0, false);
        assert_eq!(panel.buttons(&[&catalog().get(Text::DismissOne)]), []);
    }

    fn focused(items: &[MountItem]) -> Vec<NodeId> {
        items
            .iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    id,
                    command: Command::Focus,
                } => Some(*id),
                _ => None,
            })
            .collect()
    }

    fn answering_chat() -> (chat::Chat, kumochi_protocol::message::RunId) {
        use kumochi_protocol::message::{
            DataToBrain, DataToShell, EventId, PageEvent, PageEventKind, PageOf, Phase, RunId,
            ThreadId,
        };

        let chat = chat::Chat::default();
        let main = ThreadId(2);
        let run = RunId(7);
        chat.fixture_update(|threads, runs| {
            runs.settings(main);
            threads.connected();
            threads.show_for(Some(main));
        });
        chat.fixture_input(&chat::Input::Enter);
        chat.fixture_update(|threads, runs| {
            let request = threads
                .requests()
                .into_iter()
                .find_map(|message| match message {
                    DataToBrain::PageRequest {
                        request,
                        page:
                            PageOf::Events {
                                thread,
                                before: None,
                            },
                    } if thread == main => Some(request),
                    _ => None,
                })
                .expect("the first Chat page was requested");
            threads.receive(
                DataToShell::Page {
                    request,
                    thread: main,
                    events: vec![PageEvent {
                        id: EventId(1),
                        created_ms: 0,
                        run: Some(run),
                        kind: PageEventKind::User,
                        text: "What do you see?".into(),
                        cut: false,
                        written: false,
                    }],
                    next: None,
                },
                1,
            );
            runs.apply_state(run, main, Phase::Answering, None);
            runs.apply_data(
                DataToShell::AssistantText {
                    run,
                    delta: "Still".into(),
                },
                1,
            );
        });
        (chat, run)
    }

    #[test]
    fn the_first_and_last_drawing_leave_the_editor_and_live_answer_in_place() {
        let (chat, run) = answering_chat();
        CHAT.set(Some(chat.clone()));
        let mut panel = Opened::mount::<false>([520, 600], 1.0, false);
        let changes = DRAWINGS.take().expect("the drawing's updates");
        let one = catalog().get(Text::DismissOne);
        let field = panel
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Input { id, config } if config.multiline => Some(*id),
                _ => None,
            })
            .expect("the panel's editor");
        let frame = panel.core.measure(field).expect("the editor is laid out");
        let answer_top = |panel: &Opened, words: &str| {
            let answer = panel
                .items
                .iter()
                .rev()
                .find_map(|item| match item {
                    MountItem::Text { id, text, .. }
                        if text.text.strip_suffix('\u{fffc}') == Some(words) =>
                    {
                        Some(*id)
                    }
                    _ => None,
                })
                .expect("the newest message");
            panel
                .core
                .measure(answer)
                .expect("the answer is laid out")
                .page
                .y
        };
        let top = answer_top(&panel, "Still");
        panel
            .core
            .set_states(field, nsh_core::tailwind::state::FOCUSED);
        panel.settle();
        for (available, expected, delta, answer) in [
            (true, 1, " drawing", "Still drawing"),
            (false, 0, " here.", "Still drawing here."),
        ] {
            chat.fixture_update(|_, runs| {
                runs.apply_data(
                    kumochi_protocol::message::DataToShell::AssistantText {
                        run,
                        delta: delta.into(),
                    },
                    1,
                );
            });
            changes.try_send(available).expect("mounted");
            assert_eq!(focused(&panel.settle()), Vec::<NodeId>::new());
            assert_eq!(panel.buttons(&[&one]).len(), expected);
            let current = panel.core.measure(field).expect("the same editor");
            assert_eq!((current.frame, current.page), (frame.frame, frame.page));
            assert_eq!(answer_top(&panel, answer), top);
        }
    }

    #[test]
    fn the_last_drawing_hands_a_focused_dismiss_button_to_the_selected_tab() {
        let words = catalog();
        let one = words.get(Text::DismissOne);
        for extent in [[520, 600], [403, 184]] {
            let mut panel = Opened::new(extent, 1.0, false);
            let changes = DRAWINGS.take().expect("the drawing's updates");
            let [(_, button)] = panel.buttons(&[&one]).try_into().expect("the opener");
            panel
                .core
                .set_states(button, nsh_core::tailwind::state::FOCUSED);
            panel.settle();
            changes.try_send(false).expect("mounted");
            let focused = focused(&panel.settle());
            assert_eq!(panel.buttons(&[&one]), []);
            assert_eq!(
                focused,
                [tab_node(&panel.items, &words.get(Text::PanelChat))]
            );
        }
    }

    #[test]
    fn a_dismiss_button_rebuilt_before_the_next_frame_keeps_keyboard_focus() {
        let one = catalog().get(Text::DismissOne);
        for commit_between in [false, true] {
            let mut panel = Opened::new([520, 600], 1.0, false);
            let changes = DRAWINGS.take().expect("the drawing's updates");
            let [(_, old)] = panel.buttons(&[&one]).try_into().expect("the opener");
            panel
                .core
                .set_states(old, nsh_core::tailwind::state::FOCUSED);
            panel.settle();

            changes.try_send(false).expect("mounted");
            if commit_between {
                panel.core.run_component_tasks();
                panel
                    .items
                    .extend(panel.core.commit().expect("the opener went").items);
                assert_eq!(panel.buttons(&[&one]), []);
            }

            changes.try_send(true).expect("mounted");
            let focused = focused(&panel.settle());
            let [(_, new)] = panel.buttons(&[&one]).try_into().expect("the new opener");
            assert_ne!(old, new);
            assert_eq!(focused, [new], "commit between changes: {commit_between}");
        }
    }

    #[test]
    fn a_picker_cannot_open_when_no_drawing_is_available() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (send, reports) = async_channel::unbounded();
        let panel = Panel::new(send, Owner::detached());
        panel.begin(1, Instant::now());
        panel.window_life.set(Some(1));

        panel.dismiss_available.set(true);
        panel.dismiss_available.set(false);
        panel.arm_dismissal(1);
        assert!(reports.is_empty(), "a stale press must not ask the pump");
        assert!(panel.dismissal.with_untracked(Option::is_none));

        panel.dismiss_available.set(true);
        panel.arm_dismissal(1);
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::ArmDismissal { opening: 1, serial })
                if panel.dismissal.with_untracked(|picker| picker.as_ref().map(|p| p.serial))
                    == Some(serial)
        ));
        panel.close_dismissal();
    }

    #[test]
    fn open_as_window_takes_the_only_icon_place_when_the_last_drawing_goes() {
        let [one, host] = [Text::DismissOne, Text::OpenAsWindow].map(|text| catalog().get(text));
        let mut panel = Opened::new([520, 184], 1.0, false);
        let changes = DRAWINGS.take().expect("the drawing's updates");
        let names = [one.as_str(), host.as_str()];
        let (_, dismiss) = (260..=520)
            .find_map(|width| {
                panel.resize([width, 184]);
                let [(name, id)] = panel.buttons(&names).try_into().ok()?;
                (name == one).then_some((width, id))
            })
            .expect("one icon fits");
        let place = panel.sides(dismiss);
        changes.try_send(false).expect("mounted");
        assert_eq!(focused(&panel.settle()), Vec::<NodeId>::new());
        let [(name, window)] = panel
            .buttons(&names)
            .try_into()
            .expect("one icon still fits");
        assert_eq!(name, host);
        assert_eq!(panel.sides(window), place);
    }

    #[test]
    fn the_last_drawing_leaves_the_picker_open_until_cancel() {
        let words = catalog();
        let one = words.get(Text::DismissOne);
        let mut panel = Opened::new([520, 600], 1.0, false);
        let changes = DRAWINGS.take().expect("the drawing's updates");
        let _reports = REPORTS.take().expect("mounted panel reports");
        let [(_, opener)] = panel.buttons(&[&one]).try_into().expect("the opener");
        panel.press(opener);
        panel.settle();
        let cancel = button(&panel.items, &words.get(Text::DismissCancel));
        changes.try_send(false).expect("mounted");
        assert_eq!(focused(&panel.settle()), Vec::<NodeId>::new());
        panel.press(cancel);
        assert_eq!(
            focused(&panel.settle()),
            [tab_node(&panel.items, &words.get(Text::PanelChat))]
        );
    }

    /// The app's own window stays as it is while the panel's is swept. Mutations: read the app's
    /// height; keep the words; put the host's button first; count one icon's room for two, or none
    /// for one.
    #[test]
    fn a_short_panels_header_holds_the_icons_that_fit_with_dismiss_one_first() {
        let words = catalog();
        let [one, host] = [Text::DismissOne, Text::OpenAsWindow].map(|text| words.get(text));
        let names = [one.as_str(), host.as_str()];
        let listed = |panel: &Opened| -> Vec<String> {
            let buttons = panel.buttons(&names);
            buttons.into_iter().map(|(name, _)| name).collect()
        };
        for rtl in [false, true] {
            for scale in [1.0, 1.25, 1.5, 2.25] {
                // Two rows need more height the larger the text is.
                let tall = if scale > 1.5 {
                    540
                } else if scale > 1.25 {
                    360
                } else if scale > 1.0 {
                    300
                } else {
                    240
                };
                let mut panel = Opened::new([520, tall], scale, rtl);
                assert_eq!(listed(&panel), [host.clone(), one.clone()], "words");
                panel.resize([520, tall - 1]);
                assert!(
                    !listed(&panel).starts_with(std::slice::from_ref(&host)),
                    "icons at {scale}×"
                );
                for width in (260_u16..=520).step_by(13) {
                    panel.resize([width, 184]);
                    let width = f32::from(width);
                    let at = format!("{width} wide at {scale}× rtl={rtl}");
                    let shown = panel.buttons(&names);
                    assert_eq!(listed(&panel), names[..shown.len()], "{at}");
                    // As if laid out left to right.
                    let sides = |node| {
                        let [left, right] = panel.sides(node);
                        if rtl {
                            [width - right, width - left]
                        } else {
                            [left, right]
                        }
                    };
                    let settings = tab_node(&panel.items, &words.get(Text::Settings));
                    let mut end = sides(settings)[1];
                    for &(ref name, node) in &shown {
                        let [left, right] = sides(node);
                        assert!((right - left - 28.0).abs() < 0.5, "{at}: {name} is an icon");
                        assert!(panel.draws(node), "{at}: {name} draws its icon");
                        assert!(
                            left >= end + 8.0 - 0.5,
                            "{at}: {name} at {left} after {end}"
                        );
                        end = right;
                    }
                    assert!(shown.is_empty() || end <= width - 20.0 + 0.5, "{at}: {end}");
                    // The gap beside the tabs is 12 and their switch's own edge 3.
                    let before = if shown.is_empty() { 15.0 } else { 8.0 };
                    let room = width
                        - 20.0
                        - sides(settings)[1]
                        - if shown.is_empty() { 0.0 } else { 15.0 + 28.0 };
                    assert!(
                        shown.len() == 2 || room < before + 28.0 + 0.5,
                        "{at}: {room} left beside {shown:?}"
                    );
                }
                panel.resize([403, 184]);
                if scale <= 1.0 {
                    assert_eq!(listed(&panel), names, "300% on a 1280 by 720 screen");
                }
                panel.resize([520, 600]);
                assert_eq!(listed(&panel), [host.clone(), one.clone()], "words again");
            }
        }
    }

    /// OSC-1775: the panel's own button is the pop-out icon in a tall panel too, inside the header's
    /// sides at every text size. Mutation: keep its words where Dismiss one… has its row.
    #[test]
    fn open_as_window_is_an_icon_in_a_tall_panel_too() {
        let host = catalog().get(Text::OpenAsWindow);
        for rtl in [false, true] {
            for scale in [1.0, 1.5, 2.25] {
                let panel = Opened::new([520, 600], scale, rtl);
                let [(_, button)] = panel
                    .buttons(&[&host])
                    .try_into()
                    .expect("the host's button");
                let [left, right] = panel.sides(button);
                let at = format!("{scale}× rtl={rtl}: {left}..{right}");
                assert!((right - left - 28.0).abs() < 0.5, "{at}: an icon");
                assert!(panel.draws(button), "{at}: it draws its icon");
                assert!(left >= 20.0 - 0.5 && right <= 500.0 + 0.5, "{at}: inside");
            }
        }
    }

    /// A tall panel too narrow for the icon beside the tabs gives it a second row at default text,
    /// whole, in both directions, with a drawing up or none. At its usual width it keeps one row.
    /// Mutations: keep one row at default text; wrap at any width.
    #[test]
    fn a_narrow_tall_panel_keeps_its_icon_whole_at_default_text() {
        let host = catalog().get(Text::OpenAsWindow);
        for (width, rows) in [(520_u16, 1), (336, 2), (280, 2)] {
            for (rtl, drawing) in [(false, false), (false, true), (true, false), (true, true)] {
                let panel = if drawing {
                    Opened::new([width, 600], 1.0, rtl)
                } else {
                    Opened::mount::<false>([width, 600], 1.0, rtl)
                };
                let [(_, button)] = panel
                    .buttons(&[&host])
                    .try_into()
                    .expect("the host's button");
                let icon = frame_of(&panel.items, button);
                let at = format!("{width} wide, rtl={rtl}, drawing={drawing}: {icon:?}");
                assert_eq!(1 + usize::from(icon.top().0 >= 60.0), rows, "{at}");
                assert!((icon.size.width.0 - 28.0).abs() < 0.5, "{at}: whole");
                assert!(
                    icon.left().0 >= 20.0 - 0.5 && icon.right().0 <= f32::from(width) - 20.0 + 0.5,
                    "{at}: inside"
                );
            }
        }
    }

    /// OSC-1775: the header's two icons look alike at rest, under the pointer and pressed.
    /// Mutation: give the host's icon the raised face its words had.
    #[test]
    fn the_header_s_two_icons_share_one_look() {
        use nsh_core::tailwind::state;
        let names = [Text::DismissOne, Text::OpenAsWindow].map(|text| catalog().get(text));
        let mut panel = Opened::new([520, 184], 1.0, false);
        let [(_, one), (_, host)] = panel
            .buttons(&[&names[0], &names[1]])
            .try_into()
            .expect("both icons");
        for states in [0, state::HOVERED, state::HOVERED | state::PRESSED] {
            let [dismiss, window] = [one, host].map(|button| {
                panel.core.set_states(button, states);
                panel.settle();
                // The button's face is its first child.
                let face = panel.items.iter().find_map(|item| match item {
                    MountItem::Insert { parent, child, .. } if *parent == button => Some(*child),
                    _ => None,
                });
                panel.items.iter().rev().find_map(|item| match item {
                    MountItem::ViewStyle { id, style } if Some(*id) == face => Some(style.clone()),
                    _ => None,
                })
            });
            assert!(dismiss.is_some(), "{states:#x}: the face has a style");
            assert_eq!(dismiss, window, "{states:#x}");
        }
    }

    #[test]
    fn a_numbered_target_wraps_inside_the_list_at_any_text_size() {
        use super::super::tests::mount_scaled;

        for scale in [1.0, 1.5, 2.25] {
            for rtl in [false, true] {
                let (_, items) = mount_scaled::<MountedPicker<true, 11>>(scale, rtl);
                let name = "Dismiss screen mark 12 (Center)";
                let row = frame_of(&items, button(&items, name));
                let label = items.iter().find_map(|item| match item {
                    MountItem::Text { id, text, .. } if text.text == name => Some(*id),
                    _ => None,
                });
                let label = frame_of(&items, label.expect("the whole name shows"));
                let at = format!("{scale}× rtl={rtl}: {label:?} in {row:?}");
                assert!(
                    row.left().0 >= 12.0 - 1.0 && row.right().0 <= 508.0 + 1.0,
                    "{at}"
                );
                assert!(
                    label.left() >= row.left() && label.right() <= row.right(),
                    "{at}"
                );
                assert!(
                    label.top() >= row.top() && label.bottom() <= row.bottom(),
                    "{at}"
                );
            }
        }
    }

    /// The overlay draws Kumo in a header at the panel's top. Mutations: stand the button over the
    /// header; give its row other sides than the header's.
    #[test]
    fn dismiss_one_stands_under_the_header_and_in_line_with_its_button() {
        use super::super::tests::mount_scaled;

        let words = catalog();
        for scale in [1.0, 1.5, 2.25] {
            for rtl in [false, true] {
                let items = mount_scaled::<WholePanel>(scale, rtl).1;
                let dismiss = frame_of(&items, button(&items, &words.get(Text::DismissOne)));
                let window = frame_of(&items, labelled(&items, &words.get(Text::OpenAsWindow)));
                let tab = items.iter().find_map(|item| match item {
                    MountItem::Text { id, text, .. } if text.text == words.get(Text::PanelChat) => {
                        Some(frame_of(&items, *id))
                    }
                    _ => None,
                });
                let at = format!("{scale}× rtl={rtl}: {dismiss:?} by {window:?} under {tab:?}");
                let header = 60.0;
                let middle = tab.expect("the Chat tab").center().y.0;
                assert!((middle - header / 2.0).abs() < 1.0, "{at}");
                assert!(dismiss.top().0 >= header.max(window.bottom().0), "{at}");
                let side = |frame: nsh_core::Bounds<_>| -> nsh_core::Points {
                    if rtl { frame.left() } else { frame.right() }
                };
                assert!((side(dismiss).0 - side(window).0).abs() < 1.0, "{at}");
            }
        }
    }

    /// Mutations: always return to the button; never to it; forget that the conversation can go.
    #[test]
    fn closing_the_picker_focuses_a_control_that_still_shows() {
        const TALL: [u16; 2] = [520, 600];
        const SHORT: [u16; 2] = [403, 184];
        const NARROW: [u16; 2] = [280, 184];
        let words = catalog();
        let one = words.get(Text::DismissOne);
        for (from, to, moved) in [
            (TALL, TALL, false),
            (TALL, SHORT, false),
            (TALL, NARROW, false),
            (TALL, TALL, true),
            (SHORT, SHORT, false),
            (SHORT, TALL, false),
            (SHORT, NARROW, false),
            (SHORT, SHORT, true),
        ] {
            let mut panel = Opened::new(from, 1.0, false);
            let _reports = REPORTS.take().expect("mounted panel reports");
            let opener = |panel: &Opened| panel.buttons(&[&one]).first().map(|(_, id)| *id);
            let button_then = opener(&panel).expect("the button");
            panel.press(button_then);
            panel.settle();
            if to != from {
                panel.resize(to);
            }
            let tab = |text| tab_node(&panel.items, &words.get(text));
            let [chat, settings] = [Text::PanelChat, Text::Settings].map(tab);
            if moved {
                activate_tab(&mut panel.core, settings);
                panel.settle();
            }
            let cancel = button(&panel.items, &words.get(Text::DismissCancel));
            panel.press(cancel);
            let closed = panel.settle();
            let focused = closed.iter().rev().find_map(|item| match item {
                MountItem::Command {
                    id,
                    command: Command::Focus,
                } => Some(*id),
                _ => None,
            });
            let expected = if moved {
                Some(settings)
            } else if to == NARROW {
                Some(chat)
            } else {
                opener(&panel)
            };
            let at = format!("{from:?} to {to:?} moved={moved}");
            assert!(focused.is_some(), "{at}");
            assert_eq!(focused, expected, "{at}");
        }
    }

    /// Mutations: cut what a screen reader hears; let a title turn the words beside it; no number;
    /// the row's place in the list for its target.
    #[test]
    fn two_drawings_that_read_alike_have_numbers_and_each_row_dismisses_its_own() {
        let title = format!("Dismiss “\u{2068}{LONG}\u{2069}”");
        for (shown, heard, scene) in [
            (
                "(Bottom center, 1)",
                format!("{title} (Bottom center, 1)"),
                3,
            ),
            (
                "(Bottom center, 2)",
                format!("{title} (Bottom center, 2)"),
                2,
            ),
            (
                "Dismiss drawing 3 (Bottom center)",
                "Dismiss drawing 3 (Bottom center)".to_owned(),
                1,
            ),
        ] {
            let (mut core, items) = super::super::tests::mount::<TitledPicker>();
            let reports = REPORTS.take().expect("mounted panel reports");
            let row = button(&items, shown);
            let said = items.iter().find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == row => {
                    props.accessibility.label.as_ref().map(ToString::to_string)
                }
                _ => None,
            });
            // A button without a spoken name of its own is read by its text.
            assert_eq!(said.as_deref().unwrap_or(shown), heard);
            let press = EventPayload::Press(PressEvent::default());
            assert!(core.component_event(row, EventKind::Press, &press));
            let Ok(NativeEvent::ConfirmDismissal {
                choice: DismissChoice::Listed(target),
                ..
            }) = reports.try_recv()
            else {
                panic!("{shown} must confirm");
            };
            assert_eq!(target, DismissTarget::Card(SceneId(scene)), "{shown}");
        }
    }

    /// Mutations: let the row cut a title's place; stand the place under the title.
    #[test]
    fn a_long_title_leaves_its_place_and_number_whole_at_any_text_size() {
        use super::super::tests::{frame_of, mount_scaled};

        for scale in [1.0, 1.5, 2.25] {
            for rtl in [false, true] {
                let items = mount_scaled::<TitledPicker>(scale, rtl).1;
                let texts = |shown: &str| -> Vec<_> {
                    let ids = items.iter().filter_map(|item| match item {
                        MountItem::Text { id, text, .. } if text.text.starts_with(shown) => {
                            Some(*id)
                        }
                        _ => None,
                    });
                    ids.map(|id| frame_of(&items, id)).collect()
                };
                let titles = texts("Dismiss “");
                let places = texts("(Bottom center, ");
                assert_eq!([titles.len(), places.len()], [2, 2]);
                for (title, place) in titles.iter().zip(&places) {
                    let [first, last] = if rtl { [place, title] } else { [title, place] };
                    assert!(
                        first.left().0 >= 0.0
                            && first.right().0 <= last.left().0
                            && last.right().0 <= 520.0
                            && (title.center().y.0 - place.center().y.0).abs() < 1.0,
                        "{scale}× rtl={rtl}: {title:?} then {place:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn long_and_short_picker_names_share_a_start_and_the_places_share_an_end() {
        for rtl in [false, true] {
            let items = super::super::tests::mount_scaled::<TitledPicker<true>>(1.0, rtl).1;
            let frame = |words: &str| {
                let id = items
                    .iter()
                    .find_map(|item| match item {
                        MountItem::Text { id, text, .. } if text.text.contains(words) => Some(*id),
                        _ => None,
                    })
                    .expect("the row text");
                frame_of(&items, id)
            };
            let start = |words| {
                let at = frame(words);
                if rtl { at.right() } else { at.left() }
            };
            let end = |words| {
                let at = frame(words);
                if rtl { at.left() } else { at.right() }
            };
            assert_eq!(start(LONG), start("Blue square"), "rtl={rtl}");
            assert_eq!(start(LONG), start("Dismiss drawing 3"), "rtl={rtl}");
            assert_eq!(
                end("(Bottom center, 1)"),
                end("(Bottom center, 2)"),
                "rtl={rtl}"
            );
        }
    }

    fn press_pointer<const FOUND: bool>() {
        use super::super::tests::mount;

        let (mut core, items) = mount::<MountedPicker<FOUND>>();
        let reports = REPORTS.take().expect("mounted panel reports");
        let button = |text| button(&items, &catalog().get(text));
        let (trigger, point) = (button(Text::DismissOne), button(Text::DismissPoint));
        core.run_component_tasks();
        core.run_frame(Instant::now());
        core.run_component_tasks();
        drop(core.commit());
        let press = EventPayload::Press(PressEvent::default());
        assert!(core.component_event(point, EventKind::Press, &press));
        if FOUND {
            let Ok(NativeEvent::ConfirmDismissal {
                opening: 1,
                choice: DismissChoice::Point(point),
                ..
            }) = reports.try_recv()
            else {
                panic!("the pointer press must confirm");
            };
            assert_eq!(point, POINTER);
        }
        assert!(reports.is_empty());
        drop(core.commit());
        core.run_component_tasks();
        assert!(
            core.wants_frame(),
            "focus survives removal of the pressed button"
        );
        core.run_frame(Instant::now());
        core.run_component_tasks();
        let next = core.commit().expect("focus return").items;
        assert!(next.iter().any(|item| matches!(
            item,
            MountItem::Command { id, command: Command::Focus } if *id == trigger
        )));
        core.component_event(point, EventKind::Press, &press);
        assert!(reports.is_empty(), "a duplicate cannot confirm");
    }

    #[test]
    fn an_earlier_pickers_reply_and_escape_cannot_cancel_a_reopened_panel() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let (send, reports) = async_channel::unbounded();
        let panel = Panel::new(send, Owner::detached());
        panel.dismiss_available.set(true);
        let now = Instant::now();

        let arm = |opening| {
            panel.begin(opening, now);
            panel.window_life.set(Some(opening));
            panel.arm_dismissal(opening);
            match reports.try_recv() {
                Ok(NativeEvent::ArmDismissal {
                    opening: found,
                    serial,
                }) if found == opening => serial,
                _ => panic!("expected the panel's picker request"),
            }
        };
        let old = arm(1);
        let current = arm(2);
        panel.admission.set(super::super::Admission::Confirming);
        panel.dismiss_offer(old, None);
        panel.dismiss_escape(old);
        assert_eq!(
            panel.dismissal.with_untracked(|p| {
                p.as_ref()
                    .map(|p| (p.serial, matches!(p.state, State::Checking)))
            }),
            Some((current, true))
        );
        panel.escape(2);
        assert!(panel.dismissal.get_untracked().is_none());
        assert!(
            reports.is_empty(),
            "the picker did not send an ordinary Esc"
        );
        panel.escape(2);
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Typing(TypingEvent::Escape(2)))
        ));
    }
}
