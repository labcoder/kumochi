use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use kumochi_protocol::geometry::PhysicalPoint;
use kumochi_shell_core::presenter::DismissTarget;
use kumochi_shell_core::strings::Text;
use nsh_base::ButtonElement;
use nsh_core::element::{
    Accessible, Element, ElementRef, IntoElement, ParentElement, Styled, View,
    announce_for_accessibility, dynamic, effect, element_ref, layout_rtl, px,
    request_animation_frame, scroll, view, when,
};

use super::Panel;
use crate::drawing::{DismissChoice, DismissName as Name, DismissOffer};
use crate::platform::DISMISS_ESCAPE;
use crate::platform::shell::NativeEvent;
use crate::platform::typing_view::{has_second_row, header_height, header_side};
use crate::ui::button::{Kind, compact, compact_named};
use crate::ui::kumo::HEADER_ROOM;
use crate::ui::text::caption;
use crate::words::catalog;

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
        if self.dismissal.with_untracked(Option::is_some) {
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
        if let (Some(opening), Some(button)) = (self.opening.get(), self.dismiss_button.get()) {
            let panel = Rc::downgrade(self);
            self.root.run(|| {
                drop(request_animation_frame(move |_| {
                    if let Some(focus) = panel
                        .upgrade()
                        .filter(|panel| {
                            panel.opening.get() == Some(opening)
                                && panel.dismissal.try_get() == Some(None)
                        })
                        .and_then(|panel| panel.focus_after_picker(button))
                    {
                        focus.focus();
                    }
                }));
            });
        }
    }

    /// The picker's `button`, or the selected tab where the button's row no longer shows: the panel
    /// can shrink, or leave the conversation, while the picker is open.
    fn focus_after_picker(&self, button: ElementRef) -> Option<ElementRef> {
        match self.header.get() {
            Some(header) if !(has_second_row() && header.converses(self.view.tasks())) => {
                header.selected_tab()
            }
            _ => Some(button),
        }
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

    /// The row over the conversation that opens the picker. Above the header it would push it from
    /// where the overlay draws Kumo.
    pub(super) fn dismiss_row(self: &Rc<Self>, life: u64) -> View {
        let trigger = element_ref();
        self.dismiss_button.set(Some(trigger));
        let admitted = self.header.get().map(|h| h.admitted);
        let arm = Rc::clone(self);
        view()
            .flex_row()
            .flex_shrink_0()
            .justify_end()
            .px(header_side)
            // shortcut: a panel too short for a second row of header has no room for this one, so
            // nothing there dismisses one drawing alone; Esc still clears them all.
            .style_with(|s| if has_second_row() { s } else { s.hidden() })
            .child(
                compact(catalog().get(Text::DismissOne), Kind::Quiet, move || {
                    admitted.is_none_or(|a| !a.get())
                })
                .element_ref(&trigger)
                .on_press(move || arm.arm_dismissal(life)),
            )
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
            .child(scroll().flex_1().min_h(px(0.0)).child(dynamic(move || {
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
            })))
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
/// cut to fit.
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
    compact(name, Kind::Quiet, || false)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Instant;

    use kumochi_protocol::message::SceneId;
    use nsh_core::element::{
        Component, IntoElement, NoEvent, Owner, Runtime, Scope, px, spawn, view,
    };
    use nsh_core::{
        AccessibilityRole, Command, Core, EventKind, EventPayload, MountItem, NodeId, PressEvent,
    };

    use super::{
        DismissChoice, DismissOffer, DismissTarget, NativeEvent, Panel, PhysicalPoint, State, Text,
        catalog,
    };
    use crate::platform::shell::TypingEvent;

    thread_local! {
        static REPORTS: Cell<Option<async_channel::Receiver<NativeEvent>>> = const { Cell::new(None) };
        static AGAIN: Cell<Option<async_channel::Sender<(u64, u64)>>> = const { Cell::new(None) };
    }

    const POINTER: PhysicalPoint = PhysicalPoint([350, 42]);
    struct MountedPicker<const FOUND: bool>;

    impl<const FOUND: bool> Component for MountedPicker<FOUND> {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let (send, reports) = async_channel::unbounded();
            let panel = Panel::new(send, Owner::current());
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
            panel.dismiss_offer(serial, Some(DismissOffer::for_panel_test()));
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
            panel.with_dismissal(panel.dismiss_row(1), || FOUND.then_some(POINTER))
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

    struct TitledPicker;

    impl Component for TitledPicker {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let (send, reports) = async_channel::unbounded();
            let panel = Panel::new(send, Owner::current());
            panel.begin(1, Instant::now());
            panel.window_life.set(Some(1));
            panel.arm_dismissal(1);
            let Ok(NativeEvent::ArmDismissal { serial, .. }) = reports.try_recv() else {
                panic!("picker armed");
            };
            panel.dismiss_offer(serial, Some(DismissOffer::titled_for_panel_test(LONG)));
            REPORTS.set(Some(reports));
            panel.with_dismissal(view(), || None)
        }
    }

    /// The whole docked panel, its header taking input.
    struct WholePanel;

    impl Component for WholePanel {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let (send, reports) = async_channel::unbounded();
            REPORTS.set(Some(reports));
            let panel = Panel::new(send, Owner::current());
            panel.window_life.set(Some(1));
            let field = nsh_core::element::element_ref();
            panel.field.set(Some(field));
            let now = Instant::now();
            let (_arrival, _stopped) = panel.begin(1, now);
            let bodies = panel.bodies(1, field);
            panel.finish(1, TypingEvent::Activated(1), now);
            panel.with_dismissal(bodies, || None)
        }
    }

    /// The overlay draws Kumo in a header at the panel's top. Mutations: stand the button over the
    /// header; give its row other sides than the header's.
    #[test]
    fn dismiss_one_stands_under_the_header_and_in_line_with_its_button() {
        use super::super::tests::{frame_of, mount_scaled};

        let words = catalog();
        for scale in [1.0, 1.5, 2.25] {
            for rtl in [false, true] {
                let items = mount_scaled::<WholePanel>(scale, rtl).1;
                let frame = |label| frame_of(&items, button(&items, &words.get(label)));
                let (dismiss, window) = (frame(Text::DismissOne), frame(Text::OpenAsWindow));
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

    /// Mutations: always return to the button; read the height alone; read the conversation alone.
    #[test]
    fn closing_the_picker_focuses_a_control_that_still_shows() {
        use super::super::tests::{activate_tab, mount_scaled, tab_node};

        let words = catalog();
        for (short, moved) in [(false, false), (true, false), (false, true)] {
            let (mut core, mut items) = mount_scaled::<WholePanel>(1.0, false);
            let _reports = REPORTS.take().expect("mounted panel reports");
            let press = EventPayload::Press(PressEvent::default());
            let opener = button(&items, &words.get(Text::DismissOne));
            let [chat, settings] =
                [Text::PanelChat, Text::Settings].map(|tab| tab_node(&items, &words.get(tab)));
            assert!(core.component_event(opener, EventKind::Press, &press));
            core.run_component_tasks();
            items.extend(core.commit().expect("the picker").items);
            if short {
                core.set_viewport(nsh_core::Size::new(px(520.0), px(184.0)));
            }
            if moved {
                activate_tab(&mut core, settings);
            }
            core.run_component_tasks();
            core.run_frame(Instant::now());
            core.run_component_tasks();
            drop(core.commit());
            let cancel = button(&items, &words.get(Text::DismissCancel));
            assert!(core.component_event(cancel, EventKind::Press, &press));
            core.run_component_tasks();
            let mut closed = core.commit().map_or(Vec::new(), |batch| batch.items);
            core.run_frame(Instant::now());
            core.run_component_tasks();
            closed.extend(core.commit().into_iter().flat_map(|batch| batch.items));
            let focused = closed.iter().rev().find_map(|item| match item {
                MountItem::Command {
                    id,
                    command: Command::Focus,
                } => Some(*id),
                _ => None,
            });
            let expected = match (short, moved) {
                (false, false) => opener,
                (true, _) => chat,
                (false, true) => settings,
            };
            assert_eq!(focused, Some(expected), "short={short} moved={moved}");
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
