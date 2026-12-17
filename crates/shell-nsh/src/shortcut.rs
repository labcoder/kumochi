//! The same shortcut section for Settings and Welcome; neither host owns input policy.

use std::sync::atomic::{AtomicU64, Ordering};

use kumochi_protocol::message::{ShortcutChord, ShortcutView};
use kumochi_shell_core::grants::{Grant, How, Open, RowState};
use kumochi_shell_core::input::shortcut::{
    self as keys, Practiced,
    binding::{Action, Binding, Feedback, Listener, Route, Target},
    capture::Outcome,
};
use kumochi_shell_core::link::Session;
use kumochi_shell_core::presence::role::{Capability, Report, Role};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::theme;
use nsh_core::element::desktop::current_window;
use nsh_core::{
    LiveRegion,
    element::{
        AccessibilityRole, Accessible, Element, ElementRef, If, Interactive, IntoElement,
        ParentElement, Signal, Styled, cleanup, element_ref, global, px, signal, text, view, when,
    },
    keyboard::KeyCapture,
    keymap::{Key, Keystroke, Modifiers},
};

use crate::platform::shell::{GrantPress, KeysLoss, KeysState};
use crate::platform::{Host as _, Os};
use crate::ui::button::{Kind, action_button};
use crate::ui::control::focus_ring;
use crate::ui::setting::title;

pub(crate) fn keys_wired() -> bool {
    keys_wired_for(Os::REPORT)
}

pub(super) fn keys_wired_for(report: Report) -> bool {
    report.get(Role::Keys) == Capability::Available
}

#[cfg(test)]
/// Puts the entered runtime's section in the state `report` gives it before any loss: armed
/// where it wires `Keys`, unwired where it doesn't. Tests state their host instead of inheriting
/// the one they run on.
pub(crate) fn report_keys(report: Report) {
    let role = if keys_wired_for(report) {
        KeysState::Armed
    } else {
        KeysState::Unwired
    };
    global::<Section>().set(Section::project(&Binding::default(), role));
}

#[cfg(test)]
/// Arms the entered runtime's keys, as a host whose report wires them does, so a loss fixture
/// states the keys it loses.
pub(crate) fn arm_keys() {
    report_keys(Report::wired(&[Role::Keys]));
}

/// Whether the dock's keys are heard now, as the pump last published them: a binding that reads
/// it follows a later loss, so a hint names the chord only while holding it works.
pub(crate) fn keys_heard() -> bool {
    global::<Section>().get().can_listen()
}

#[cfg(test)]
thread_local! {
    static LOSING: std::cell::RefCell<Option<async_channel::Sender<()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Readies the entered runtime to lose its keys on [`lose_keys_now`], as a `KeysLost` after
/// mounting does.
#[cfg(test)]
pub(crate) fn lose_keys_later() {
    let (lose, losing) = async_channel::bounded(1);
    LOSING.set(Some(lose));
    drop(nsh_core::element::spawn(async move {
        if losing.recv().await.is_ok() {
            let gone = KeysState::Lost(KeysLoss::Failed);
            global::<Section>().set(Section::project(&Binding::default(), gone));
        }
    }));
}

/// Loses the keys of the runtime readied last, once its tasks run.
#[cfg(test)]
pub(crate) fn lose_keys_now() {
    LOSING
        .take()
        .expect("a readied runtime")
        .try_send(())
        .expect("its task waits");
}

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

/// Advances the lease ratchet to `serial` if it is newer than every route before it, so no earlier
/// lease stays current; only then does a backend install the route.
pub(crate) fn advance(serial: u64) -> bool {
    let newer = REQUESTED.fetch_max(serial, Ordering::SeqCst) < serial;
    if newer {
        ACTIVE.store(0, Ordering::SeqCst);
    }
    newer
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
#[cfg_attr(
    not(any(windows, target_os = "macos", test)),
    expect(
        dead_code,
        reason = "only Windows and the Mac capture and rehearse a shortcut outside tests"
    )
)]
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
    role: KeysState,
    /// `VoiceOver` is running, as the Mac reports it; never elsewhere.
    voice_over: bool,
    /// Input Monitoring's row, where the system gates the keys behind it.
    grant: Option<RowState>,
}

impl Default for Section {
    fn default() -> Self {
        let role = if keys_wired() {
            KeysState::Armed
        } else {
            KeysState::Unwired
        };
        Self::project(&Binding::default(), role)
    }
}

/// The shortcut editor over `model`: `press` hands on an editor action, and `ask` hands on a
/// press on the permission row the keys were lost for, only ever from the user's press.
pub(crate) fn section(
    model: Signal<Section>,
    area: ElementRef,
    press: impl Fn(u64, Action) + Clone + 'static,
    ask: impl Fn(GrantPress) + Clone + 'static,
) -> impl IntoElement {
    let strings = Strings::english();
    let label = strings.get(Text::ShortcutSection);
    let pass_through = strings.get(Text::ShortcutPassThrough);
    let pad = element_ref();
    let invoker = signal(None);
    let invokers = [
        (Text::ShortcutCapture, Action::Capture, element_ref()),
        (Text::ShortcutTry, Action::Try, element_ref()),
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
        if !section.can_listen()
            || section.candidate.is_some()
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
        .child(when(
            move || model.get().can_listen(),
            move || text(pass_through.clone()).text_color(|| theme().muted_foreground),
        ))
        .child(allow(model, &strings, ask))
}

/// Input Monitoring's row for keys lost for want of it, shown only then: Allow while no attempt is
/// open; once System Settings was opened, Show System Settings and Not now. Each press carries the
/// revision it was drawn with.
fn allow(
    model: Signal<Section>,
    strings: &Strings,
    ask: impl Fn(GrantPress) + Clone + 'static,
) -> If {
    let row = move || {
        let section = model.get();
        (section.role == KeysState::Lost(KeysLoss::NotGranted))
            .then_some(section.grant)
            .flatten()
    };
    let labels = [
        Text::ShortcutAllow,
        Text::ShortcutShowSettings,
        Text::ShortcutNotNow,
    ]
    .map(|text| strings.get(text));
    when(
        move || row().is_some(),
        move || {
            let [allow, show, not_now] = labels.clone();
            let opened =
                move || row().is_some_and(|row| matches!(row.open, Some((_, Open::Settings(_)))));
            let dismiss = ask.clone();
            let asks = ask.clone();
            let pressed = move |how| {
                let ask = asks.clone();
                move || {
                    if let Some(row) = row() {
                        ask(GrantPress::Ask {
                            grant: Grant::Keys,
                            revision: row.revision,
                            how,
                        });
                    }
                }
            };
            let (main, settings) = (pressed(How::Main), pressed(How::Settings));
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .child(when(
                    move || !opened(),
                    move || {
                        action_button(allow.clone(), Kind::Primary, move || {
                            row().is_none_or(|row| row.open.is_some())
                        })
                        .on_press(main.clone())
                    },
                ))
                .child(when(opened, move || {
                    action_button(show.clone(), Kind::Primary, || false).on_press(settings.clone())
                }))
                .child(when(opened, move || {
                    let dismiss = dismiss.clone();
                    action_button(not_now.clone(), Kind::Secondary, || false).on_press(move || {
                        if let Some((id, _)) = row().and_then(|row| row.open) {
                            dismiss(GrantPress::NotNow(id));
                        }
                    })
                }))
        },
    )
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
        .focusable(move || model.get().can_listen())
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
    pub(super) fn project(binding: &Binding, role: KeysState) -> Self {
        Self {
            route: binding.route(),
            saved: binding.stored(),
            candidate: binding.candidate(),
            saving: binding.saving(),
            feedback: binding.feedback(),
            role,
            voice_over: false,
            grant: None,
        }
    }

    /// The same section, told whether `VoiceOver` is running.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether `VoiceOver` is running, as the Mac reports it"
    )]
    pub(super) fn voicing(self, voice_over: bool) -> Self {
        Self { voice_over, ..self }
    }

    /// The same section, with Input Monitoring's row as the pump last drew it.
    pub(super) fn granting(self, grant: Option<RowState>) -> Self {
        Self { grant, ..self }
    }

    fn can_listen(self) -> bool {
        self.role == KeysState::Armed
    }

    fn can_press(self, action: Action) -> bool {
        if !self.can_listen() || self.saving {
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

    pub(super) fn description(self) -> String {
        let strings = Strings::english();
        if self.saved.is_none() {
            match self.role {
                KeysState::Unwired => return strings.with_app(Text::ShortcutUnwired),
                KeysState::Lost(loss) => return lost_line(&strings, loss),
                KeysState::Armed => {}
            }
        }
        let chord = match self.saved {
            Some(ShortcutView::Default | ShortcutView::Invalid) => Some(keys::DEFAULT),
            Some(ShortcutView::Custom(chord)) => Some(chord),
            _ => None,
        };
        let mut line = chord.map_or_else(
            || strings.get(Text::ShortcutUnverified),
            |chord| strings.shortcut_name(chord),
        );
        if let Some(candidate) = self.candidate.filter(|_| self.can_listen()) {
            line.push('\n');
            line.push_str(&strings.get(Text::ShortcutUnsaved));
            line.push(' ');
            line.push_str(&strings.shortcut_name(candidate));
            if candidate != keys::DEFAULT {
                line.push('\n');
                line.push_str(&strings.get(Text::ShortcutSavePracticeOnly));
            }
        }
        let detail = if self.role == KeysState::Unwired && chord.is_some() {
            Some(Text::ShortcutUnwired)
        } else if self.saving {
            Some(Text::ShortcutSaving)
        } else if matches!(self.role, KeysState::Lost(_)) {
            (self.feedback == Some(Feedback::SaveFailed)).then_some(Text::ShortcutNotSaved)
        } else {
            match (self.route.target, self.feedback) {
                (Target::Capture(_), _) => Some(Text::ShortcutInstructions),
                (_, Some(Feedback::Practiced(Practiced::HoldDetected | Practiced::Held))) => {
                    Some(Text::ShortcutHeld)
                }
                (Target::Practice(..), _) => Some(Text::ShortcutPractice),
                (_, Some(Feedback::Cancelled | Feedback::Practiced(Practiced::Cancelled))) => {
                    Some(Text::ShortcutCancelled)
                }
                (_, Some(Feedback::Refused)) => Some(Text::ShortcutRefused),
                (_, Some(Feedback::ListenerUnavailable)) => Some(Text::ShortcutUnavailable),
                (_, Some(Feedback::SaveFailed)) => Some(Text::ShortcutNotSaved),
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
        if let KeysState::Lost(loss) = self.role {
            line.push('\n');
            line.push_str(&lost_line(&strings, loss));
        }
        if let Some(note) = match self.saved {
            Some(ShortcutView::Custom(_)) if self.can_listen() => {
                Some(Text::ShortcutGlobalUnavailable)
            }
            Some(ShortcutView::Invalid) => Some(Text::ShortcutOldValue),
            _ => None,
        } {
            line.push('\n');
            line.push_str(&strings.get(note));
        }
        if self.voice_over && chord.is_some_and(voice_over_modifier) {
            line.push('\n');
            line.push_str(&strings.with_keys(Text::ShortcutVoiceOver, keys::DEFAULT));
        }
        line
    }
}

/// Whether `chord` holds `VoiceOver`'s modifier, Control and Option together, on either side
/// Control is: holding it would start `VoiceOver`'s commands too.
fn voice_over_modifier(chord: ShortcutChord) -> bool {
    const CONTROL: u8 = 1 | 2;
    const OPTION: u8 = 4;
    chord.modifiers() & CONTROL != 0 && chord.modifiers() & OPTION != 0
}

/// What a section says of lost keys: the permission to turn on, or that they can't be heard.
fn lost_line(strings: &Strings, loss: KeysLoss) -> String {
    match loss {
        KeysLoss::NotGranted => strings.with_app(Text::ShortcutNotGranted),
        KeysLoss::Failed => strings.get(Text::ShortcutUnavailable),
    }
}

/// This platform's keyboard names as tests expect them, spelled out: the default chord's keycaps,
/// those joined, left Ctrl's sided name and the default chord's.
#[cfg(test)]
pub(crate) mod names {
    const MAC: bool = cfg!(target_os = "macos");
    pub(crate) const CTRL: &str = if MAC { "Control" } else { "Ctrl" };
    pub(crate) const SECOND: &str = if MAC { "Command" } else { "Alt" };
    pub(crate) const TALK: &str = if MAC {
        "Control + Command"
    } else {
        "Ctrl + Alt"
    };
    pub(crate) const LEFT_CTRL: &str = if MAC { "Left Control" } else { "Left Ctrl" };
    pub(crate) const DEFAULT: &str = if MAC {
        "Left Control + Left Command"
    } else {
        "Left Ctrl + Left Alt"
    };
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::RefCell;

    use kumochi_shell_core::grants::{
        Access, Effect, Grants, Guide, Offer, Page, Route as GrantRoute, Seen,
    };
    use nsh_core::element::{Component, NoEvent, Root, Scope};
    use nsh_core::tailwind::state::FOCUSED;
    use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, MountItem, Points, Size};

    use super::names::{DEFAULT, LEFT_CTRL, TALK};
    use super::*;

    thread_local! {
        static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
    }

    /// The ratchet held at a test's values, given back however the test ends.
    pub(crate) struct Ratchet {
        before: (u64, u64, u64),
        _binding: std::sync::MutexGuard<'static, ()>,
    }

    impl Ratchet {
        pub(crate) fn at(requested: u64, active: u64) -> Self {
            let binding = TEST_BINDING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Self {
                before: (
                    REQUESTED.swap(requested, Ordering::SeqCst),
                    ACTIVE.swap(active, Ordering::SeqCst),
                    CLOSED_THROUGH.load(Ordering::SeqCst),
                ),
                _binding: binding,
            }
        }
    }

    impl Drop for Ratchet {
        fn drop(&mut self) {
            REQUESTED.store(self.before.0, Ordering::SeqCst);
            ACTIVE.store(self.before.1, Ordering::SeqCst);
            CLOSED_THROUGH.store(self.before.2, Ordering::SeqCst);
        }
    }

    /// A host's report decides the section's first state, so only wired keys are armed and can
    /// later be lost. Mutations: always armed; always unwired.
    #[test]
    fn a_report_without_keys_starts_unwired_and_one_with_keys_starts_armed() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        for (report, armed) in [
            (Report::wired(&[]), false),
            (Report::wired(&[Role::Keys]), true),
        ] {
            report_keys(report);
            assert_eq!(global::<Section>().get().can_listen(), armed);
        }
    }

    /// Only a route newer than every one before it advances the ratchet, and it ends the current
    /// lease. Mutations: never newer; keep the lease.
    #[test]
    fn only_a_newer_route_advances_the_ratchet_and_ends_the_lease() {
        let _ratchet = Ratchet::at(5, 9);
        let ratchet = || {
            (
                REQUESTED.load(Ordering::SeqCst),
                ACTIVE.load(Ordering::SeqCst),
            )
        };
        assert_eq!([advance(4), advance(5)], [false; 2]);
        assert_eq!(
            ratchet(),
            (5, 9),
            "an old or the same route leaves the lease"
        );
        assert!(advance(6));
        assert_eq!(ratchet(), (6, 0));
    }

    #[test]
    fn the_practice_status_shows_a_hold_without_retiring_its_route() {
        let mut binding = Binding::default();
        binding.authoritative(1, ShortcutView::Default);
        binding.act(1, Action::Try);
        let route = binding.route();
        assert_eq!(binding.checked(route.serial, Listener::Ready), None);
        binding.practiced(route.serial, Practiced::HoldDetected);
        let holding = Section::project(&binding, KeysState::Armed);
        assert_eq!(holding.route, route);
        assert_eq!(holding.description().lines().nth(1), Some("Hold detected."));
        binding.practiced(route.serial, Practiced::Held);
        let released = Section::project(&binding, KeysState::Armed);
        assert_eq!(released.route.target, Target::Default);
        assert_eq!(
            released.description().lines().nth(1),
            Some("Hold detected.")
        );
    }

    #[test]
    fn a_build_without_a_listener_says_so_where_a_lost_one_says_unavailable() {
        let listener_gone = Section {
            saved: Some(ShortcutView::Default),
            feedback: Some(Feedback::ListenerUnavailable),
            ..Section::project(&Binding::default(), KeysState::Lost(KeysLoss::Failed))
        };
        assert!(
            listener_gone
                .description()
                .ends_with("\nThe shortcut listener is unavailable.")
        );
        assert!(
            Section {
                role: KeysState::Unwired,
                ..listener_gone
            }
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
                    ..Section::project(&Binding::default(), KeysState::Armed)
                }),
                element_ref(),
                |_, action| ACTIONS.with_borrow_mut(|actions| actions.push(action)),
                |_| {},
            )
        }
    }

    thread_local! {
        static START: RefCell<Option<Section>> = const { RefCell::new(None) };
        static PRESSES: RefCell<Vec<(u64, Action)>> = const { RefCell::new(Vec::new()) };
        static UPDATES: RefCell<Option<async_channel::Receiver<Section>>> = const { RefCell::new(None) };
        static ASKS: RefCell<Vec<GrantPress>> = const { RefCell::new(Vec::new()) };
    }

    struct Writes;

    impl Component for Writes {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let start = START.take().expect("a starting section");
            let model = signal(start);
            if let Some(updates) = UPDATES.take() {
                nsh_core::element::spawn(async move {
                    while let Ok(next) = updates.recv().await {
                        model.set(next);
                    }
                });
            }
            section(
                model,
                element_ref(),
                move |serial, action| {
                    PRESSES.with_borrow_mut(|presses| presses.push((serial, action)));
                    // The binding's answer to a write: its Check route, saving.
                    if matches!(action, Action::Save | Action::Restore) {
                        model.set(Section {
                            route: Route {
                                serial: start.route.serial + 1,
                                target: Target::Check(1, keys::DEFAULT),
                            },
                            candidate: None,
                            saving: true,
                            ..start
                        });
                    }
                },
                |press| ASKS.with_borrow_mut(|asks| asks.push(press)),
            )
        }
    }

    fn mount(start: Section) -> (Core<ApproxTextEngine>, Vec<MountItem>) {
        START.set(Some(start));
        PRESSES.take();
        ASKS.take();
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(440.0), Points(500.0)));
        core.mount_root(&Root::new::<Writes>(|| ()));
        let items = core.commit().expect("section mounted").items;
        (core, items)
    }

    fn control(items: &[MountItem], label: &str) -> nsh_core::NodeId {
        let text = items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == label => Some(*id),
                _ => None,
            })
            .expect("control label");
        items
            .iter()
            .find_map(|item| match item {
                MountItem::Insert { parent, child, .. } if *child == text => Some(*parent),
                _ => None,
            })
            .expect("control")
    }

    /// Input Monitoring's row read off, and the same row once its attempt opened System Settings.
    fn keys_rows() -> (RowState, RowState) {
        let off = Seen {
            access: Access::Off,
            offer: Offer::Settings,
        };
        let read = |effects: Vec<Effect>| {
            effects
                .into_iter()
                .find_map(|effect| match effect {
                    Effect::Read(_, id) => Some(id),
                    _ => None,
                })
                .expect("a read")
        };
        let mut grants = Grants::new(&[Grant::Keys]);
        let id = read(grants.refresh());
        grants.read(Grant::Keys, id, Some(off), Page::Current);
        let idle = grants.row(Grant::Keys).expect("the row");
        let id = read(grants.press(Grant::Keys, idle.revision, How::Main));
        let attempt = grants
            .read(Grant::Keys, id, Some(off), Page::Current)
            .into_iter()
            .find_map(|effect| match effect {
                Effect::Ask(attempt, ..) => Some(attempt),
                _ => None,
            })
            .expect("an ask");
        grants.asked(attempt, Ok(GrantRoute::Settings(Guide::List)));
        (idle, grants.row(Grant::Keys).expect("the row"))
    }

    fn offers(items: &[MountItem], label: &str) -> bool {
        items
            .iter()
            .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == label))
    }

    /// Only keys lost for want of the grant, with its row, offer Allow, and only its press asks,
    /// once, at the row's revision, with no editor action. Mutations: offer it for any loss or
    /// without a row; ask on mount; send another revision.
    #[test]
    fn only_keys_lost_for_the_grant_offer_allow_and_only_its_press_asks() {
        let allow = "Allow Input Monitoring…";
        let (idle, _) = keys_rows();
        let lost = KeysState::Lost(KeysLoss::NotGranted);
        for (role, grant) in [
            (KeysState::Armed, Some(idle)),
            (KeysState::Unwired, Some(idle)),
            (KeysState::Lost(KeysLoss::Failed), Some(idle)),
            (lost, None),
        ] {
            let (_, items) = mount(Section::project(&Binding::default(), role).granting(grant));
            assert!(!offers(&items, allow), "{role:?} {grant:?}");
            assert_eq!(ASKS.take(), [], "{role:?}");
        }
        let (mut core, items) =
            mount(Section::project(&Binding::default(), lost).granting(Some(idle)));
        assert_eq!(ASKS.take(), [], "mounting asks nothing");
        let button = control(&items, allow);
        assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
        assert_eq!(
            ASKS.take(),
            [GrantPress::Ask {
                grant: Grant::Keys,
                revision: idle.revision,
                how: How::Main,
            }]
        );
        assert_eq!(PRESSES.take(), [], "no editor action");
    }

    /// Once System Settings was opened, the row offers Show System Settings and Not now instead
    /// of Allow, and Not now names the attempt drawn. Mutations: keep Allow; show System Settings
    /// with the main button; end another attempt.
    #[test]
    fn an_opened_handoff_offers_show_and_not_now_for_its_attempt() {
        let (_, opened) = keys_rows();
        let (attempt, _) = opened.open.expect("an open attempt");
        let lost = KeysState::Lost(KeysLoss::NotGranted);
        let (mut core, items) =
            mount(Section::project(&Binding::default(), lost).granting(Some(opened)));
        assert!(!offers(&items, "Allow Input Monitoring…"));
        for label in ["Show System Settings", "Not now"] {
            let button = control(&items, label);
            assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
        }
        assert_eq!(
            ASKS.take(),
            [
                GrantPress::Ask {
                    grant: Grant::Keys,
                    revision: opened.revision,
                    how: How::Settings,
                },
                GrantPress::NotNow(attempt),
            ]
        );
    }

    pub(in crate::platform) fn mounted_practice(
        start: Section,
    ) -> impl FnMut(Option<Section>) -> ([bool; 3], String) {
        let (post, updates) = async_channel::bounded(1);
        UPDATES.set(Some(updates));
        let (mut core, mut items) = mount(start);
        let buttons =
            ["Press to set", "Try it here", "Restore default"].map(|label| control(&items, label));
        let status = items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. }
                    if text.text.starts_with(&format!("{LEFT_CTRL} + F6\n")) =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .expect("saved custom status");
        move |next| {
            if let Some(next) = next {
                post.try_send(next).unwrap();
                core.run_component_tasks();
                if let Some(commit) = core.commit() {
                    items.extend(commit.items);
                }
            }
            let disabled = buttons.map(|button| {
                items
                    .iter()
                    .rev()
                    .find_map(|item| match item {
                        MountItem::ViewProps { id, props } if *id == button => {
                            Some(props.accessibility.state.disabled)
                        }
                        _ => None,
                    })
                    .expect("mounted button state")
            });
            let description = items
                .iter()
                .rev()
                .find_map(|item| match item {
                    MountItem::Text { id, text, .. } if *id == status => Some(text.text.clone()),
                    _ => None,
                })
                .expect("mounted shortcut status");
            (disabled, description)
        }
    }

    #[test]
    fn unwired_shortcut_controls_are_disabled_even_for_a_saved_custom_chord() {
        let custom = ShortcutView::Custom(ShortcutChord::new(1, Some(6)).unwrap());
        for saved in [ShortcutView::Default, custom, ShortcutView::Invalid] {
            let mut binding = Binding::default();
            binding.authoritative(1, saved);
            let wired = Section::project(&binding, KeysState::Armed);
            assert_eq!(
                binding.checked(wired.route.serial, Listener::Unavailable),
                None
            );
            let unwired = Section::project(&binding, KeysState::Unwired);
            for (section, disabled) in [
                (wired, [false, false, true, saved == ShortcutView::Default]),
                (unwired, [true; 4]),
            ] {
                let (_core, items) = mount(section);
                let states = [
                    "Press to set",
                    "Try it here",
                    "Save shortcut",
                    "Restore default",
                ]
                .map(|label| {
                    let button = control(&items, label);
                    items
                        .iter()
                        .rev()
                        .find_map(|item| match item {
                            MountItem::ViewProps { id, props } if *id == button => {
                                Some(props.accessibility.state.disabled)
                            }
                            _ => None,
                        })
                        .expect("button state")
                });
                assert_eq!(states, disabled, "{saved:?}");
            }
        }
    }

    #[test]
    fn an_unwired_custom_shortcut_does_not_advertise_practice() {
        let mut binding = Binding::default();
        binding.authoritative(
            1,
            ShortcutView::Custom(ShortcutChord::new(1, Some(6)).unwrap()),
        );
        let section = Section::project(&binding, KeysState::Armed);
        assert_eq!(
            section.description(),
            format!(
                "{LEFT_CTRL} + F6\nThe custom shortcut is saved, but isn’t active outside this control."
            )
        );
        let (_core, items) = mount(Section::project(&binding, KeysState::Unwired));
        let labels: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { text, .. } => Some(text.text.as_str()),
                _ => None,
            })
            .collect();
        let status =
            format!("{LEFT_CTRL} + F6\nThis build of Kumochi doesn’t listen for a shortcut yet.");
        assert!(labels.contains(&status.as_str()));
        assert!(!labels.contains(&"Other apps can still respond to these keys."));
    }

    #[test]
    fn an_unwired_listener_keeps_the_profile_diagnostics() {
        let mut binding = Binding::default();
        binding.authoritative(1, ShortcutView::Unverified);
        assert_eq!(
            Section::project(&binding, KeysState::Unwired).description(),
            "This profile’s shortcut couldn’t be verified. No shortcut is active."
        );
        binding.authoritative(1, ShortcutView::Invalid);
        let serial = binding.route().serial;
        assert_eq!(binding.checked(serial, Listener::Unavailable), None);
        assert_eq!(
            Section::project(&binding, KeysState::Unwired).description(),
            format!(
                "{DEFAULT}\nThis build of Kumochi doesn’t listen for a shortcut yet.\n\
                 The saved combination isn’t supported. The profile uses the default choice."
            )
        );
    }

    /// Focuses the control labelled `label`, presses it and lets the binding answer.
    fn press_focused(start: Section, label: &str) -> Vec<(u64, Action)> {
        let (mut core, items) = mount(start);
        let control = control(&items, label);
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
            candidate: Some(keys::DEFAULT),
            saving: false,
            feedback: None,
            role: KeysState::Armed,
            voice_over: false,
            grant: None,
        };
        assert_eq!(
            press_focused(candidate, "Save shortcut"),
            [(5, Action::Save)]
        );
        let custom = Section {
            saved: Some(ShortcutView::Custom(keys::DEFAULT)),
            candidate: None,
            ..candidate
        };
        assert_eq!(
            press_focused(custom, "Restore default"),
            [(5, Action::Restore)]
        );
    }

    #[test]
    fn a_non_default_candidate_explains_the_cost_of_saving_before_the_write() {
        let candidate = Section {
            saved: Some(ShortcutView::Default),
            candidate: Some(ShortcutChord::new(1, Some(6)).unwrap()),
            ..Section::project(&Binding::default(), KeysState::Armed)
        };
        assert!(candidate.can_press(Action::Save));
        assert_eq!(
            candidate.description(),
            format!(
                "{DEFAULT}\nNot saved: {LEFT_CTRL} + F6\n\
                 Saving this turns off the default shortcut. The new shortcut is for Try it here only. \
                 Choose Restore default to use the default shortcut again."
            )
        );
        assert_eq!(
            Section {
                candidate: Some(keys::DEFAULT),
                ..candidate
            }
            .description(),
            format!("{DEFAULT}\nNot saved: {DEFAULT}")
        );
    }

    /// The line `VoiceOver` takes while it runs, naming the default chord.
    pub(crate) fn voice_over_line() -> String {
        format!(
            "VoiceOver also uses Control + Option, so these keys start VoiceOver commands while \
             it’s on. Choose Restore default to use {TALK} instead."
        )
    }

    /// The clash is named only while `VoiceOver` runs, and only for a saved chord that holds
    /// Control, on either side, and Option. Mutations: drop the running check; read Option alone;
    /// read left Control alone.
    #[test]
    fn voice_over_s_clash_is_named_only_for_control_and_option_while_it_runs() {
        let strings = Strings::english();
        let described = |modifiers, voice_over| {
            let chord = ShortcutChord::new(modifiers, None).expect("a valid chord");
            let section = Section {
                saved: Some(ShortcutView::Custom(chord)),
                ..Section::project(&Binding::default(), KeysState::Armed)
            };
            let saved = format!(
                "{}\nThe custom shortcut is saved, but isn’t active outside this control.",
                strings.shortcut_name(chord)
            );
            (section.voicing(voice_over).description(), saved)
        };
        for modifiers in [1 | 4, 2 | 4, 1 | 4 | 64] {
            let (running, saved) = described(modifiers, true);
            assert_eq!(running, format!("{saved}\n{}", voice_over_line()));
            assert_eq!(described(modifiers, false).0, saved);
        }
        for modifiers in [1 | 64, 4 | 64, 2 | 128] {
            let (running, saved) = described(modifiers, true);
            assert_eq!(running, saved);
        }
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
