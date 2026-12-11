//! The same shortcut section for Settings and Welcome; neither host owns input policy.

use std::sync::atomic::{AtomicU64, Ordering};

use kumochi_protocol::message::{ShortcutChord, ShortcutView};
use kumochi_shell_core::input::shortcut::{
    Practiced,
    binding::{Action, Binding, Feedback, Listener, Route, Target},
    capture::Outcome,
};
use kumochi_shell_core::link::Session;
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::theme;
use nsh_core::element::desktop::current_window;
use nsh_core::{
    LiveRegion,
    element::{
        AccessibilityRole, Accessible, Element, ElementRef, Interactive, IntoElement,
        ParentElement, Signal, Styled, cleanup, element_ref, px, signal, text, view,
    },
    keyboard::KeyCapture,
    keymap::{Key, Keystroke, Modifiers},
};

use crate::ui::button::{Kind, action_button};
use crate::ui::control::focus_ring;
use crate::ui::setting::title;

pub(crate) static REQUESTED: AtomicU64 = AtomicU64::new(0);
pub(crate) static CLOSED_THROUGH: AtomicU64 = AtomicU64::new(0);
pub(crate) static ACTIVE: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
pub(crate) static TEST_BINDING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// One fresh neutral on a particular installed binding, not just the Settings serial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lease {
    pub(crate) serial: u64,
    pub(crate) epoch: u64,
}

impl Lease {
    pub(crate) fn current(self) -> bool {
        self.epoch != 0
            && ACTIVE.load(Ordering::SeqCst) == self.epoch
            && REQUESTED.load(Ordering::SeqCst) == self.serial
            && CLOSED_THROUGH.load(Ordering::SeqCst) < self.serial
    }

    pub(crate) fn retire(serial: u64) {
        if REQUESTED.load(Ordering::SeqCst) == serial {
            CLOSED_THROUGH.fetch_max(serial, Ordering::SeqCst);
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PairedLease(pub(crate) Lease, pub(crate) Session);

impl PairedLease {
    pub(crate) fn current(&self) -> bool {
        self.0.current() && self.1.open()
    }
}

impl PartialEq for PairedLease {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && self.1.generation() == other.1.generation()
    }
}

impl Eq for PairedLease {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Act {
        owner: u64,
        serial: u64,
        action: Action,
    },
    Checked(u64, Listener),
    Captured(u64, Outcome),
    Practiced(u64, Practiced),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Section {
    pub(crate) route: Route,
    saved: Option<ShortcutView>,
    candidate: Option<ShortcutChord>,
    saving: bool,
    feedback: Option<Feedback>,
    /// The build has no shortcut listener yet, so a missing one isn't a failure.
    unwired: bool,
}

impl Default for Section {
    fn default() -> Self {
        Self::from(&Binding::default())
    }
}

impl From<&Binding> for Section {
    fn from(binding: &Binding) -> Self {
        Self {
            route: binding.route(),
            saved: binding.stored(),
            candidate: binding.candidate(),
            saving: binding.saving(),
            feedback: binding.feedback(),
            unwired: false,
        }
    }
}

pub(crate) fn section(
    model: Signal<Section>,
    area: ElementRef,
    press: impl Fn(u64, Action) + Clone + 'static,
) -> impl IntoElement {
    let strings = Strings::english();
    let label = strings.get(Text::ShortcutSection);
    let pad = element_ref();
    let capture = element_ref();
    let practice = element_ref();
    let invoker = signal(None);
    let invokers = [
        (Text::ShortcutCapture, Action::Capture, capture),
        (Text::ShortcutTry, Action::Try, practice),
    ]
    .map(|(label, action, trigger)| {
        let press = press.clone();
        action_button(strings.get(label), Kind::Secondary, move || {
            !model.get().can_press(action)
        })
        .element_ref(&trigger)
        .on_press(move || {
            if matches!(
                model.get().route.target,
                Target::Capture(_) | Target::Practice(..)
            ) {
                return;
            }
            invoker.set(Some(trigger));
            pad.focus();
            press(model.get().route.serial, action);
        })
    });
    let writes = [
        (Text::ShortcutSave, Kind::Primary, Action::Save),
        (Text::ShortcutRestore, Kind::Secondary, Action::Restore),
    ]
    .map(|(label, kind, action)| {
        let press = press.clone();
        action_button(strings.get(label), kind, move || {
            !model.get().can_press(action)
        })
        .on_press(move || press(model.get().route.serial, action))
    });
    let leave = press.clone();
    area.on_focus_out(move || {
        invoker.set(None);
        leave(model.get().route.serial, Action::Leave);
    });
    let leave = press.clone();
    current_window().on_focus_change(move |focused| {
        if !focused {
            invoker.set(None);
            leave(model.get().route.serial, Action::Leave);
        }
    });
    let leave = press.clone();
    cleanup(move || leave(0, Action::Leave));
    let leave = press.clone();
    pad.on_focus_out(move || {
        let route = model.get().route;
        if invoker.get_untracked().is_some()
            || matches!(route.target, Target::Capture(_) | Target::Practice(..))
        {
            invoker.set(None);
            leave(route.serial, Action::Leave);
        }
    });
    let escape = press;
    nsh_core::element::effect(move || {
        let section = model.get();
        if section.candidate.is_some()
            || matches!(
                section.feedback,
                Some(
                    Feedback::Refused
                        | Feedback::ListenerUnavailable
                        | Feedback::SaveFailed
                        | Feedback::Cancelled
                        | Feedback::Practiced(_)
                )
            )
        {
            invoker.set(None);
        }
    });
    view()
        .element_ref(&area)
        .gap(px(8.0))
        .text_color(|| theme().foreground)
        .child(title(label.clone()))
        .child(pad_view(model, pad, invoker, escape, label))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .children(invokers)
                .children(writes),
        )
        .child(text(strings.get(Text::ShortcutPassThrough)).text_color(|| theme().muted_foreground))
}

fn pad_view(
    model: Signal<Section>,
    pad: ElementRef,
    invoker: Signal<Option<ElementRef>>,
    escape: impl Fn(u64, Action) + 'static,
    label: String,
) -> impl IntoElement {
    view()
        .element_ref(&pad)
        .role(AccessibilityRole::Group)
        .label(label)
        .focusable(true)
        .focus_visible(focus_ring)
        .capture_keys(move || {
            if invoker.get().is_some() {
                KeyCapture::keys([Keystroke {
                    key: Key::Escape,
                    modifiers: Modifiers::default(),
                }])
            } else {
                KeyCapture::None
            }
        })
        .on_key_down(move |event: &nsh_core::keyboard::KeyEvent| {
            if event.key.as_ref() == "Escape"
                && !event.repeat
                && event.default_prevented
                && event.modifiers == Modifiers::default()
                && let Some(trigger) = invoker.get()
            {
                invoker.set(None);
                escape(model.get().route.serial, Action::Leave);
                trigger.focus();
            }
        })
        .child(
            text(move || model.get().description())
                .accessibility_live_region(|| LiveRegion::Polite),
        )
}

impl Section {
    /// Marks the section's lost listener as one this build never had.
    pub(crate) fn unwired(self, unwired: bool) -> Self {
        Self {
            unwired: unwired && self.feedback == Some(Feedback::ListenerUnavailable),
            ..self
        }
    }

    #[cfg(test)]
    pub(crate) fn is_unwired(self) -> bool {
        self.unwired
    }

    fn can_press(self, action: Action) -> bool {
        if self.saving {
            return false;
        }
        match action {
            Action::Capture | Action::Try => {
                self.saved
                    .is_some_and(|view| view != ShortcutView::Unverified)
                    && (action != Action::Try || self.candidate.is_none())
            }
            Action::Save => self.candidate.is_some(),
            Action::Restore => {
                !matches!(self.route.target, Target::Capture(_) | Target::Practice(..))
                    && matches!(
                        self.saved,
                        Some(ShortcutView::Custom(_) | ShortcutView::Invalid)
                    )
            }
            Action::Leave => true,
        }
    }

    fn description(self) -> String {
        let strings = Strings::english();
        let chord = match self.saved {
            Some(ShortcutView::Default | ShortcutView::Invalid) => Some(ShortcutChord::DEFAULT),
            Some(ShortcutView::Custom(chord)) => Some(chord),
            _ => None,
        };
        let mut line = chord.map_or_else(
            || strings.get(Text::ShortcutUnverified),
            |chord| shortcut_name(&strings, chord),
        );
        if let Some(candidate) = self.candidate {
            line.push('\n');
            line.push_str(&strings.get(Text::ShortcutUnsaved));
            line.push(' ');
            line.push_str(&shortcut_name(&strings, candidate));
        }
        let detail = if self.saving {
            Some(Text::ShortcutSaving)
        } else {
            match (self.route.target, self.feedback) {
                (Target::Capture(_), _) => Some(Text::ShortcutInstructions),
                (Target::Practice(..), _) => Some(Text::ShortcutPractice),
                (_, Some(Feedback::Cancelled | Feedback::Practiced(Practiced::Cancelled))) => {
                    Some(Text::ShortcutCancelled)
                }
                (_, Some(Feedback::Refused)) => Some(Text::ShortcutRefused),
                (_, Some(Feedback::ListenerUnavailable)) if self.unwired => {
                    Some(Text::ShortcutUnwired)
                }
                (_, Some(Feedback::ListenerUnavailable)) => Some(Text::ShortcutUnavailable),
                (_, Some(Feedback::SaveFailed)) => Some(Text::ShortcutNotSaved),
                (_, Some(Feedback::Practiced(Practiced::Held))) => Some(Text::ShortcutHeld),
                (_, Some(Feedback::Practiced(Practiced::DoubleTap))) => {
                    Some(Text::ShortcutDoubleTap)
                }
                _ => None,
            }
        };
        if let Some(detail) = detail {
            line.push('\n');
            line.push_str(&if detail == Text::ShortcutUnwired {
                strings.with_app(detail)
            } else {
                strings.get(detail)
            });
        }
        if let Some(note) = match self.saved {
            Some(ShortcutView::Custom(_)) => Some(Text::ShortcutGlobalUnavailable),
            Some(ShortcutView::Invalid) => Some(Text::ShortcutOldValue),
            _ => None,
        } {
            line.push('\n');
            line.push_str(&strings.get(note));
        }
        line
    }
}

fn shortcut_name(strings: &Strings, chord: ShortcutChord) -> String {
    let modifiers = [
        (1, Text::ShortcutLeftCtrl),
        (2, Text::ShortcutRightCtrl),
        (4, Text::ShortcutLeftAlt),
        (16, Text::ShortcutLeftShift),
        (32, Text::ShortcutRightShift),
        (64, Text::ShortcutLeftWin),
        (128, Text::ShortcutRightWin),
    ];
    let mut keys: Vec<_> = modifiers
        .into_iter()
        .filter(|(bit, _)| chord.modifiers() & bit != 0)
        .map(|(_, label)| strings.get(label))
        .collect();
    if let Some(function) = chord.function() {
        keys.push(format!("F{function}"));
    }
    keys.join(" + ")
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use nsh_core::element::{Component, NoEvent, Root, Scope};
    use nsh_core::tailwind::state::FOCUSED;
    use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, MountItem, Points, Size};

    use super::*;

    thread_local! {
        static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
    }

    #[test]
    fn a_build_without_a_listener_says_so_where_a_lost_one_says_unavailable() {
        let listener_gone = Section {
            feedback: Some(Feedback::ListenerUnavailable),
            ..Section::default()
        };
        assert!(
            listener_gone
                .description()
                .ends_with("\nThe shortcut listener is unavailable.")
        );
        assert!(
            listener_gone
                .unwired(true)
                .description()
                .ends_with(&format!(
                    "\nThis build of {} doesn’t listen for a shortcut yet.",
                    kumochi_protocol::constants::DISPLAY_NAME
                ))
        );
    }

    struct PendingPractice;

    impl Component for PendingPractice {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            section(
                signal(Section {
                    saved: Some(ShortcutView::Default),
                    ..Section::default()
                }),
                element_ref(),
                |_, action| ACTIONS.with_borrow_mut(|actions| actions.push(action)),
            )
        }
    }

    thread_local! {
        static START: RefCell<Option<Section>> = const { RefCell::new(None) };
        static PRESSES: RefCell<Vec<(u64, Action)>> = const { RefCell::new(Vec::new()) };
    }

    struct Writes;

    impl Component for Writes {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let start = START.take().expect("a starting section");
            let model = signal(start);
            section(model, element_ref(), move |serial, action| {
                PRESSES.with_borrow_mut(|presses| presses.push((serial, action)));
                // The binding's answer to a write: its Check route, saving.
                if matches!(action, Action::Save | Action::Restore) {
                    model.set(Section {
                        route: Route {
                            serial: start.route.serial + 1,
                            target: Target::Check(1, ShortcutChord::DEFAULT),
                        },
                        candidate: None,
                        saving: true,
                        ..start
                    });
                }
            })
        }
    }

    /// Focuses the control labelled `label`, presses it and lets the binding answer.
    fn press_focused(start: Section, label: &str) -> Vec<(u64, Action)> {
        START.set(Some(start));
        PRESSES.take();
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(440.0), Points(500.0)));
        core.mount_root(&Root::new::<Writes>(|| ()));
        let mounted = core.commit().expect("section mounted");
        let text = mounted
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == label => Some(*id),
                _ => None,
            })
            .expect("control label");
        let control = mounted
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Insert { parent, child, .. } if *child == text => Some(*parent),
                _ => None,
            })
            .expect("control");
        core.set_states(control, FOCUSED);
        core.commit();
        assert!(core.component_event(control, EventKind::Press, &EventPayload::None));
        core.commit();
        PRESSES.take()
    }

    #[test]
    fn a_focused_write_neither_leaves_the_section_nor_loses_its_route() {
        let candidate = Section {
            route: Route {
                serial: 5,
                target: Target::Off,
            },
            saved: Some(ShortcutView::Default),
            candidate: Some(ShortcutChord::DEFAULT),
            saving: false,
            feedback: None,
            unwired: false,
        };
        assert_eq!(
            press_focused(candidate, "Save shortcut"),
            [(5, Action::Save)]
        );
        let custom = Section {
            saved: Some(ShortcutView::Custom(ShortcutChord::DEFAULT)),
            candidate: None,
            ..candidate
        };
        assert_eq!(
            press_focused(custom, "Restore default"),
            [(5, Action::Restore)]
        );
    }

    #[test]
    fn leaving_the_pad_retires_practice_before_the_route_is_published() {
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(440.0), Points(500.0)));
        core.mount_root(&Root::new::<PendingPractice>(|| ()));
        let mounted = core.commit().expect("editor mounted");
        let pad = mounted
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.role == AccessibilityRole::Group =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .expect("practice pad mounted");
        let label = mounted
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == "Try it here" => Some(*id),
                _ => None,
            })
            .expect("practice control label");
        let trigger = mounted
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Insert { parent, child, .. } if *child == label => Some(*parent),
                _ => None,
            })
            .expect("practice control");
        assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
        ACTIONS.with_borrow(|actions| assert_eq!(*actions, [Action::Try]));
        core.set_states(pad, FOCUSED);
        core.commit();
        core.set_states(trigger, FOCUSED);
        core.set_states(pad, 0);
        core.commit();
        assert_eq!(ACTIONS.take(), [Action::Try, Action::Leave]);
    }
}
