use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use kumochi_shell_core::presenter::DismissTarget;
use kumochi_shell_core::strings::Text;
use nsh_core::KeyCapture;
use nsh_core::element::{
    Accessible, Element, ElementRef, Interactive, IntoElement, ParentElement, Styled, dynamic,
    effect, element_ref, px, request_animation_frame, scroll, view, when,
};
use nsh_core::keymap::{Key, Keystroke, Modifiers};

use super::Panel;
use crate::drawing::{DismissChoice, DismissOffer};
use crate::platform::shell::NativeEvent;
use crate::platform::{Os, Watch};
use crate::ui::button::{Kind, compact};
use crate::ui::text::caption;
use crate::words::catalog;

static SERIAL: AtomicU64 = AtomicU64::new(1);
static ESCAPE: AtomicU64 = AtomicU64::new(0);

#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn dismiss_escape_owner() -> Option<u64> {
    let serial = ESCAPE.load(Relaxed);
    (serial != 0).then_some(serial)
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Picker {
    pub(super) serial: u64,
    opening: u64,
    state: State,
}

#[derive(Clone, PartialEq, Eq)]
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
            ESCAPE.store(serial, Relaxed);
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

    pub(in crate::platform) fn dismiss_escape(&self, serial: u64) {
        if self
            .dismissal
            .with_untracked(|p| p.as_ref().is_some_and(|p| p.serial == serial))
        {
            self.close_dismissal(self.dismiss_button.get());
        }
    }

    pub(super) fn close_dismissal(&self, focus: Option<ElementRef>) {
        let mut closed = None;
        self.dismissal.update(|picker| closed = picker.take());
        if let Some(picker) = closed {
            ESCAPE
                .compare_exchange(picker.serial, 0, Relaxed, Relaxed)
                .ok();
            if let Some(focus) = focus {
                let dismissal = self.dismissal;
                drop(request_animation_frame(move |_| {
                    if dismissal.try_get() == Some(None) {
                        focus.focus();
                    }
                }));
            }
        }
    }

    fn choose_dismissal(&self, serial: u64, choice: DismissChoice) {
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
            self.close_dismissal(self.dismiss_button.get());
            drop(self.natives.try_send(NativeEvent::ConfirmDismissal {
                opening,
                offer,
                choice,
            }));
        }
    }

    pub(super) fn with_dismissal<T: IntoElement>(
        self: &Rc<Self>,
        life: u64,
        bodies: T,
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
            .child(when(picking, move || panel.dismissal_view()))
    }

    fn dismissal_view(self: &Rc<Self>) -> impl IntoElement + use<> {
        let shown = self.dismissal;
        let serial = shown.with_untracked(|p| p.as_ref().map_or(0, |p| p.serial));
        let (point, cancel_button) = (element_ref(), element_ref());
        let ready = move || {
            shown.with(|p| {
                p.as_ref()
                    .is_some_and(|p| matches!(p.state, State::Ready(_)))
            })
        };
        effect(move || {
            let target = if ready() { point } else { cancel_button };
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
                        view()
                            .capture_keys(KeyCapture::keys([Keystroke {
                                key: Key::Enter,
                                modifiers: Modifiers::default(),
                            }]))
                            .on_key_down({
                                let choose = Rc::clone(&choose);
                                move |key: &nsh_core::KeyEvent| {
                                    if key.default_prevented
                                        && &*key.key == "Enter"
                                        && !key.repeat
                                        && let Some(point) = Os::cursor()
                                    {
                                        choose
                                            .choose_dismissal(serial, DismissChoice::Point(point));
                                    }
                                }
                            })
                            .child(
                                compact(
                                    words.get(Text::DismissPoint),
                                    Kind::Secondary,
                                    move || !ready(),
                                )
                                .element_ref(&point),
                            ),
                    )
                    .child(
                        compact(words.get(Text::DismissCancel), Kind::Quiet, || false)
                            .element_ref(&cancel_button)
                            .on_press(move || cancel.dismiss_escape(serial)),
                    ),
            )
            .child(scroll().flex_1().min_h(px(0.0)).child(dynamic(move || {
                let words = catalog();
                shown.with(|p| match p.as_ref().map(|p| &p.state) {
                    Some(State::Ready(offer)) => view().flex_col().gap_1().children(
                        offer
                            .targets
                            .iter()
                            .copied()
                            .enumerate()
                            .map(|(index, target)| {
                                let label = match target {
                                    DismissTarget::Card(_) => Text::DismissCard,
                                    DismissTarget::Mark(..) => Text::DismissMark,
                                };
                                let choose = Rc::clone(&choose);
                                compact(
                                    words.with_words(label, &(index + 1).to_string()),
                                    Kind::Quiet,
                                    || false,
                                )
                                .on_press(move || {
                                    choose.choose_dismissal(serial, DismissChoice::Listed(target));
                                })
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
