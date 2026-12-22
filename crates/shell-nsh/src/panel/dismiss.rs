use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use kumochi_protocol::geometry::PhysicalPoint;
use kumochi_shell_core::presenter::DismissTarget;
use kumochi_shell_core::strings::Text;
use nsh_core::element::{
    Accessible, Element, IntoElement, ParentElement, Styled, announce_for_accessibility, dynamic,
    effect, element_ref, px, request_animation_frame, scroll, view, when,
};

use super::Panel;
use crate::drawing::{DismissChoice, DismissOffer};
use crate::platform::DISMISS_ESCAPE;
use crate::platform::shell::NativeEvent;
use crate::ui::button::{Kind, compact};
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
        if let (Some(opening), Some(focus)) = (self.opening.get(), self.dismiss_button.get()) {
            let panel = Rc::downgrade(self);
            self.root.run(|| {
                drop(request_animation_frame(move |_| {
                    if panel.upgrade().is_some_and(|panel| {
                        panel.opening.get() == Some(opening)
                            && panel.dismissal.try_get() == Some(None)
                    }) {
                        focus.focus();
                    }
                }));
            });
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

    pub(super) fn with_dismissal<T: IntoElement>(
        self: &Rc<Self>,
        life: u64,
        bodies: T,
        cursor: fn() -> Option<PhysicalPoint>,
    ) -> impl IntoElement + use<T> {
        let trigger = element_ref();
        self.dismiss_button.set(Some(trigger));
        let shown = self.dismissal;
        let picking = move || shown.with(Option::is_some);
        let admitted = self.header.get().map(|h| h.admitted);
        let (arm, panel) = (Rc::clone(self), Rc::clone(self));
        view()
            .size_full()
            .relative()
            .child(
                view()
                    .size_full()
                    .flex_col()
                    .style_with(move |s| if picking() { s.hidden() } else { s })
                    .accessibility_elements_hidden(picking)
                    .child(
                        view().flex_row().justify_end().px(px(12.0)).child(
                            compact(catalog().get(Text::DismissOne), Kind::Quiet, move || {
                                admitted.is_none_or(|a| !a.get())
                            })
                            .element_ref(&trigger)
                            .on_press(move || arm.arm_dismissal(life)),
                        ),
                    )
                    .child(view().flex_1().min_h(px(0.0)).child(bodies)),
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
            .p_3()
            .gap_2()
            .child(caption(words.get(Text::DismissInstructions)))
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
                scroll()
                    .keep_content_mounted()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(dynamic(move || {
                        let words = catalog();
                        shown.with(|p| match p.as_ref().map(|p| &p.state) {
                            Some(State::Ready(offer)) => view().flex_col().gap_1().children(
                                offer
                                    .targets
                                    .iter()
                                    .copied()
                                    .enumerate()
                                    .map(|(index, (target, position))| {
                                        let label = match target {
                                            DismissTarget::Card(_) => Text::DismissCard,
                                            DismissTarget::Mark(..) => Text::DismissMark,
                                        };
                                        let choose = Rc::clone(&choose);
                                        let row = compact(
                                            words.dismiss_target(label, index + 1, position),
                                            Kind::Quiet,
                                            || false,
                                        )
                                        .on_press(move || {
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
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Instant;

    use nsh_core::element::{
        Component, IntoElement, NoEvent, Owner, Root, Runtime, Scope, spawn, view,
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
    struct MountedPicker<const FOUND: bool, const MARKS: usize = 0>;

    impl<const FOUND: bool, const MARKS: usize> Component for MountedPicker<FOUND, MARKS> {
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
            let mut offer = DismissOffer::for_panel_test();
            offer.targets.extend((0..MARKS).map(|index| {
                (
                    DismissTarget::Mark(
                        kumochi_protocol::message::SceneId(2),
                        kumochi_scene::Handle::new(1, index).expect("test mark"),
                    ),
                    Some(Text::Center),
                )
            }));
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
            panel.with_dismissal(1, view(), || FOUND.then_some(POINTER))
        }
    }

    #[test]
    fn tab_reaches_offscreen_drawing_dismissal_choices() {
        use nsh_core::{Points, Size, element::Environment};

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
        let label = catalog().dismiss_target(Text::DismissCard, 1, Some(Text::Center));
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
