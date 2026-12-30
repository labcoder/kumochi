//! The same shortcut section for Settings and Welcome; neither host owns input policy.

use std::sync::atomic::{AtomicU64, Ordering};

use kumochi_protocol::message::{ShortcutChord, ShortcutView};
use kumochi_shell_core::grants::{Access, Grant, How, Open, RowState};
use kumochi_shell_core::input::shortcut::{
    self as keys, Practiced,
    binding::{Action, Binding, Feedback, Listener, Route, Target},
    capture::Outcome,
};
use kumochi_shell_core::link::Session;
use kumochi_shell_core::platform::SYSTEM_ESCAPE;
use kumochi_shell_core::presence::role::{Capability, Report, Role};
use kumochi_shell_core::strings::{Strings, Text};
use nsh_base::theme;
use nsh_core::element::desktop::current_window;
use nsh_core::{
    LiveRegion,
    element::{
        AccessibilityRole, Accessible, Element, ElementRef, Interactive, IntoElement,
        ParentElement, Signal, Styled, cleanup, computed, dynamic, element_ref, global, px, signal,
        text, view, when,
    },
    keyboard::KeyCapture,
    keymap::{Key, Keystroke, Modifiers},
};

use crate::platform::shell::{GrantPress, KeysLoss, KeysState, Visit};
use crate::platform::{Host as _, Os};
use crate::ui::button::{Kind, action_button};
use crate::ui::control::focus_ring;
use crate::ui::setting::title;
use crate::ui::theme::{Size, length};
use crate::words::catalog;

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
    global::<Section>().set(Section::project(&Binding::default(), role).talking(None));
}

#[cfg(test)]
/// Arms the entered runtime's keys, as a host whose report wires them does, so a loss fixture
/// states the keys it loses.
pub(crate) fn arm_keys() {
    report_keys(Report::wired(&[Role::Keys]));
}

/// The live chord while the dock's keys are heard, as the pump last published them: a hint names
/// it only while holding it works, and follows a later loss or a newly saved chord.
pub(crate) fn heard_chord() -> Option<ShortcutChord> {
    let section = global::<Section>().get();
    section.named.filter(|_| section.can_listen())
}

/// [`heard_chord`] while holding it would also talk: what a hint to speak names.
pub(crate) fn talk_chord() -> Option<ShortcutChord> {
    heard_chord().filter(|_| global::<Section>().get().talks)
}

#[cfg(test)]
thread_local! {
    static LOSING: std::cell::RefCell<Option<async_channel::Sender<Section>>> =
        const { std::cell::RefCell::new(None) };
}

/// Readies the entered runtime to lose its keys on [`lose_keys_now`], as a `KeysLost` after
/// mounting does, or to follow a chord on [`save_chord_now`].
#[cfg(test)]
pub(crate) fn lose_keys_later() {
    let (lose, losing) = async_channel::bounded(1);
    LOSING.set(Some(lose));
    drop(nsh_core::element::spawn(async move {
        while let Ok(section) = losing.recv().await {
            global::<Section>().set(section);
        }
    }));
}

/// Loses the keys of the runtime readied last, once its tasks run.
#[cfg(test)]
pub(crate) fn lose_keys_now() {
    let gone = KeysState::Lost(KeysLoss::Failed);
    publish_now(Section::project(&Binding::default(), gone));
}

/// Publishes `chord` as the saved one in the runtime readied last, once its tasks run.
#[cfg(test)]
pub(crate) fn save_chord_now(chord: ShortcutChord) {
    let mut binding = Binding::default();
    binding.authoritative(1, ShortcutView::Custom(chord));
    publish_now(Section::project(&binding, KeysState::Armed).talking(None));
}

#[cfg(test)]
fn publish_now(section: Section) {
    LOSING.with_borrow(|losing| {
        (losing.as_ref().expect("a readied runtime"))
            .try_send(section)
            .expect("its task waits");
    });
}

/// Declares the lease ratchet's numbers: one of each in the process, or in a test build one for each
/// thread, since tests run side by side and any shell in one can retire a route.
macro_rules! ratchet {
    ($($name:ident)*) => {$(
        #[cfg(not(test))]
        pub(crate) static $name: AtomicU64 = AtomicU64::new(0);
        #[cfg(test)]
        pub(crate) static $name: tests::PerThread = {
            thread_local! { static OWN: AtomicU64 = const { AtomicU64::new(0) } }
            tests::PerThread(&OWN)
        };
    )*};
}
ratchet!(REQUESTED CLOSED_THROUGH ACTIVE);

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
    /// The chord that talks and opens Chat, which the hints name; none while none can be heard.
    named: Option<ShortcutChord>,
    saved: Option<ShortcutView>,
    candidate: Option<ShortcutChord>,
    saving: bool,
    feedback: Option<Feedback>,
    role: KeysState,
    /// `VoiceOver` is running, as the Mac reports it; never elsewhere.
    voice_over: bool,
    /// Holding the keys would talk now: voice is on and its speech input is ready.
    talks: bool,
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
    (area, visit): (ElementRef, Visit),
    press: impl Fn(u64, Action) + Clone + 'static,
    ask: impl Fn(GrantPress) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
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
        .child(pad_view(model, pad, invoker, press, label))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .children(invokers)
                .children(writes),
        )
        .child(under_buttons(model))
        .child(when(
            move || model.get().can_listen(),
            move || text(pass_through.clone()).text_color(|| theme().muted_foreground),
        ))
        .child(allow(model, &strings, visit, ask))
}

/// The one permission row this section draws, which its showing reads.
pub(crate) const ROW: &[Grant] = &[Grant::Keys];

/// Input Monitoring's row for keys lost for want of it, shown only then and drawn afresh from each
/// row: Allow while unread or while a prompt may still be possible. A failed read offers
/// Open Settings and Check again, even when the last good read said access was on.
/// Checking and launching disable the action; a handoff offers Show System Settings and the
/// system's prompt while it is still available.
/// Not now is offered throughout the attempt. Each press carries the revision and attempt it was
/// drawn with, and its section's claim.
fn allow(
    model: Signal<Section>,
    strings: &Strings,
    visit: Visit,
    ask: impl Fn(GrantPress) + Clone + 'static,
) -> impl IntoElement {
    let row = computed(move || {
        let section = model.get();
        (section.role == KeysState::Lost(KeysLoss::NotGranted))
            .then_some(section.grant)
            .flatten()
    });
    let labels = [
        Text::ShortcutAllow,
        Text::GrantOpenSettings,
        Text::GrantCheckAgain,
        Text::ShortcutShowSettings,
        Text::GrantAskMacos,
        Text::ShortcutNotNow,
    ]
    .map(|text| strings.get(text));
    dynamic(move || {
        let Some(row) = row.get() else {
            return view().into_element();
        };
        let [allow, settings, check, show, ask_macos, not_now] = labels.clone();
        let pressed = |how| {
            let ask = ask.clone();
            let visit = visit.clone();
            move || {
                ask(GrantPress::Ask {
                    grant: Grant::Keys,
                    revision: row.revision,
                    how,
                    visit: visit.claim(),
                });
            }
        };
        let open = row.open;
        let in_settings = matches!(open, Some((_, Open::Settings(_))));
        let primary = match open {
            None if row.failed => Some((settings, How::Settings, false)),
            None if row.seen.access == Access::On => None,
            None if row.seen.access == Access::Off && (!row.prompt || row.unopened) => {
                Some((settings, How::Settings, false))
            }
            None => Some((allow, How::Main, false)),
            Some((_, Open::Checking | Open::Launching)) => Some((allow, How::Main, true)),
            Some(_) => None,
        };
        let dismiss = ask.clone();
        let retry = ask.clone();
        view()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0))
            .children(primary.map(|(label, how, disabled)| {
                action_button(label, Kind::Primary, move || disabled).on_press(pressed(how))
            }))
            .children((open.is_none() && row.failed).then(|| {
                action_button(check, Kind::Secondary, || false)
                    .on_press(move || retry(GrantPress::Check(ROW)))
            }))
            .children(in_settings.then(|| {
                action_button(show, Kind::Primary, || false).on_press(pressed(How::Settings))
            }))
            .children(((in_settings || row.unopened) && row.prompt).then(|| {
                action_button(ask_macos, Kind::Secondary, || false).on_press(pressed(How::Request))
            }))
            .children(open.map(|(id, _)| {
                action_button(not_now, Kind::Secondary, || false)
                    .on_press(move || dismiss(GrantPress::NotNow(id)))
            }))
            .into_element()
    })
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
            // One element, always here, so a screen reader hears a change to either as one line.
            // The texts it draws are hidden from it: a change to one would be announced too.
            view()
                .accessible(true)
                .label(move || model.get().description())
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(when(
                    move || model.get().chord().is_some(),
                    move || {
                        text(move || {
                            let chord = model.get().chord();
                            chord.map_or_else(String::new, |chord| catalog().shortcut_name(chord))
                        })
                        .text_size(|| px(length(Size::TextDisplay, 28.0)))
                        .line_height(|| px(length(Size::LeadingDisplay, 34.0)))
                        // Stops growing before the rest of the text, as the section's title does.
                        .max_font_size_multiplier(1.75)
                        .accessibility_elements_hidden(true)
                    },
                ))
                .child(when(
                    move || model.get().chord().is_none(),
                    move || text(move || model.get().split().0).accessibility_elements_hidden(true),
                )),
        )
        .child(when(
            move || model.get().can_listen() && model.get().chord().is_some(),
            move || {
                view()
                    .pt(px(4.0))
                    .child(gesture(Text::HoldToTalk, move || {
                        matches!(
                            model.get().feedback,
                            Some(Feedback::Practiced(
                                Practiced::HoldDetected | Practiced::Held
                            ))
                        )
                    }))
                    .child(gesture(Text::ShortcutTapToType, move || {
                        model.get().feedback == Some(Feedback::Practiced(Practiced::DoubleTap))
                    }))
            },
        ))
}

/// What the section says besides its top line. Under the buttons, so it never moves the one just
/// pressed; the live line at the top says it to a screen reader.
fn under_buttons(model: Signal<Section>) -> impl IntoElement {
    when(
        move || !model.get().split().1.is_empty(),
        move || text(move || model.get().split().1).accessibility_elements_hidden(true),
    )
}

/// What one use of the shortcut does, checked once Try it here has just seen it.
fn gesture(does: Text, seen: impl Fn() -> bool + Clone + 'static) -> impl IntoElement {
    let marked = seen.clone();
    let shown = move || if marked() { 1.0_f32 } else { 0.0 };
    let ink = move || {
        if seen() {
            theme().foreground
        } else {
            theme().muted_foreground
        }
    };
    view()
        .flex_row()
        .gap(px(4.0))
        .child(
            text(catalog().get(does))
                .text_color(ink)
                .flex_shrink(1.0)
                .min_w(px(0.0)),
        )
        // Always takes its room, so the line never wraps because of it.
        .child(text("✓").opacity(shown).accessibility_elements_hidden(true))
}

impl Section {
    pub(super) fn project(binding: &Binding, role: KeysState) -> Self {
        Self {
            route: binding.route(),
            named: binding.named(),
            saved: binding.stored(),
            candidate: binding.candidate(),
            saving: binding.saving(),
            feedback: binding.feedback(),
            role,
            voice_over: false,
            talks: false,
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

    /// The same section, told why a hold would be refused now, if it would.
    pub(super) fn talking(self, refused: Option<Text>) -> Self {
        Self {
            talks: refused.is_none(),
            ..self
        }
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

    /// The saved shortcut, or the default in use where the saved one can't be.
    fn chord(self) -> Option<ShortcutChord> {
        match self.saved? {
            ShortcutView::Default | ShortcutView::Invalid => Some(keys::DEFAULT),
            ShortcutView::Custom(chord) => Some(chord),
            ShortcutView::Unverified => None,
        }
    }

    /// The keys, then what the section says of them.
    pub(super) fn description(self) -> String {
        let keys = self.chord().map(|chord| catalog().shortcut_name(chord));
        let status = Some(self.status()).filter(|status| !status.is_empty());
        keys.into_iter()
            .chain(status)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// [`Self::description`] as drawn: the top line, which is the keys or why there are none, and
    /// the lines under the buttons.
    fn split(self) -> (String, String) {
        let all = self.description();
        let (top, rest) = all.split_once('\n').unwrap_or((&all, ""));
        (top.to_owned(), rest.to_owned())
    }

    /// What the section says besides the keys, a line each.
    fn status(self) -> String {
        let strings = catalog();
        if self.saved.is_none() {
            match self.role {
                KeysState::Unwired => return strings.with_app(Text::ShortcutUnwired),
                KeysState::Lost(loss) => return lost_line(&strings, loss),
                KeysState::Armed => {}
            }
        }
        let chord = self.chord();
        let mut lines = Vec::new();
        if chord.is_none() {
            lines.push(strings.get(Text::ShortcutUnverified));
        }
        if let Some(candidate) = self.candidate.filter(|_| self.can_listen()) {
            lines.push(strings.unsaved_shortcut(candidate));
            if candidate != keys::DEFAULT {
                lines.push(strings.get(Text::ShortcutSaveReplaces));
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
            lines.push(if detail == Text::ShortcutUnwired {
                strings.with_app(detail)
            } else {
                strings.get(detail)
            });
        }
        if let KeysState::Lost(loss) = self.role {
            lines.push(lost_line(&strings, loss));
        }
        if self.saved == Some(ShortcutView::Invalid) {
            lines.push(strings.get(Text::ShortcutOldValue));
        }
        if self.voice_over && chord.is_some_and(voice_over_modifier) {
            lines.push(strings.with_keys(Text::ShortcutVoiceOver, keys::DEFAULT));
        }
        let shown = self.candidate.or(chord).filter(|_| self.can_listen());
        if let Some(opens) = shown.and_then(system_escape) {
            lines.push(strings.get(opens));
        }
        lines.join("\n")
    }
}

/// Whether `chord` holds `VoiceOver`'s modifier, Control and Option together, on either side
/// Control is: holding it would start `VoiceOver`'s commands too.
fn voice_over_modifier(chord: ShortcutChord) -> bool {
    const CONTROL: u8 = 1 | 2;
    const OPTION: u8 = 4;
    chord.modifiers() & CONTROL != 0 && chord.modifiers() & OPTION != 0
}

/// What Esc also opens while `chord` is held, when the system keeps that combination for itself.
fn system_escape(chord: ShortcutChord) -> Option<Text> {
    let (modifiers, opens) = SYSTEM_ESCAPE;
    let sided = chord.modifiers();
    ((sided | sided >> 1) & 0b0101_0101 == modifiers).then_some(opens)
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
        Access, Effect, End, Grants, Guide, Offer, Page, Route as GrantRoute, Seen,
    };
    use nsh_core::element::{Component, NoEvent, Root, Scope};
    use nsh_core::tailwind::state::FOCUSED;
    use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, MountItem, Points, Size};

    use super::names::{DEFAULT, LEFT_CTRL, TALK};
    use super::*;

    thread_local! {
        static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
    }

    /// An [`AtomicU64`] of the calling thread's own.
    pub(crate) struct PerThread(pub(super) &'static std::thread::LocalKey<AtomicU64>);

    impl PerThread {
        pub(crate) fn load(&self, order: Ordering) -> u64 {
            self.0.with(|own| own.load(order))
        }

        pub(crate) fn store(&self, value: u64, order: Ordering) {
            self.0.with(|own| own.store(value, order));
        }

        pub(crate) fn swap(&self, value: u64, order: Ordering) -> u64 {
            self.0.with(|own| own.swap(value, order))
        }

        pub(crate) fn fetch_max(&self, value: u64, order: Ordering) -> u64 {
            self.0.with(|own| own.fetch_max(value, order))
        }
    }

    /// The ratchet held at a test's values, given back however the test ends, for the next test on
    /// its thread.
    pub(crate) struct Ratchet {
        before: (u64, u64, u64),
    }

    impl Ratchet {
        pub(crate) fn at(requested: u64, active: u64) -> Self {
            Self {
                before: (
                    REQUESTED.swap(requested, Ordering::SeqCst),
                    ACTIVE.swap(active, Ordering::SeqCst),
                    CLOSED_THROUGH.load(Ordering::SeqCst),
                ),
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

    /// Tests run side by side and their routes all count up from 1, so one that retires its own must
    /// not end another's lease. Mutation: share the ratchet's numbers.
    #[test]
    fn a_route_retired_in_another_test_leaves_this_ones_lease() {
        let _ratchet = Ratchet::at(1, 9);
        CLOSED_THROUGH.store(0, Ordering::SeqCst);
        let lease = Lease {
            serial: 1,
            epoch: 9,
        };
        let other = std::thread::spawn(|| {
            advance(1);
            Lease::retire(1);
        });
        other.join().expect("the other test");
        assert!(lease.current());
        Lease::retire(1);
        assert!(!lease.current(), "its own does");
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

    fn texts(items: &[MountItem], words: &str) -> Vec<nsh_core::NodeId> {
        let found = items.iter().filter_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == words => Some(*id),
            _ => None,
        });
        found.collect()
    }

    /// The check on the line that says `words`.
    fn check_beside(
        core: &Core<ApproxTextEngine>,
        items: &[MountItem],
        words: &str,
    ) -> nsh_core::NodeId {
        let top = |id| core.measure(id).expect("laid out").page.y;
        let line = top(texts(items, words)[0]);
        let mut checks = texts(items, "✓").into_iter();
        checks.find(|id| top(*id) == line).expect("its check")
    }

    /// Mutations: mark both lines; mark the other one; mark neither.
    #[test]
    fn a_practiced_press_checks_what_it_does() {
        let seen = |practiced| {
            let (core, items) = mount(Section {
                saved: Some(ShortcutView::Default),
                feedback: practiced,
                ..Section::project(&Binding::default(), KeysState::Armed)
            });
            ["Hold to talk", "Double-tap to type"].map(|line| {
                let check = check_beside(&core, &items, line);
                let style = items.iter().rev().find_map(|item| match item {
                    MountItem::ViewStyle { id, style } if *id == check => Some(style.opacity),
                    _ => None,
                });
                // A plain style isn't mounted.
                style.unwrap_or(1.0) > 0.0
            })
        };
        let practiced = |outcome| seen(Some(Feedback::Practiced(outcome)));
        assert_eq!(seen(None), [false, false]);
        assert_eq!(practiced(Practiced::HoldDetected), [true, false]);
        assert_eq!(practiced(Practiced::Held), [true, false]);
        assert_eq!(practiced(Practiced::DoubleTap), [false, true]);
        assert_eq!(practiced(Practiced::Cancelled), [false, false]);
    }

    /// Mutation: let the line keep its full width.
    #[test]
    fn a_wrapped_line_leaves_room_for_its_check() {
        let (mut core, items) = mount(Section {
            saved: Some(ShortcutView::Default),
            feedback: Some(Feedback::Practiced(Practiced::DoubleTap)),
            ..Section::project(&Binding::default(), KeysState::Armed)
        });
        core.set_font_scale(2.25);
        core.set_viewport(Size::new(Points(248.0), Points(900.0)));
        core.commit();
        let words = "Double-tap to type";
        let [line, check] = [texts(&items, words)[0], check_beside(&core, &items, words)]
            .map(|id| core.measure(id).expect("laid out").frame);
        assert_eq!(check.origin.x, line.origin.x + line.size.width + px(4.0));
        assert!(check.origin.x + check.size.width <= px(248.0), "{check:?}");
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
                (element_ref(), SECTION_VISIT.with(Clone::clone)),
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
        static SECTION_VISIT: Visit = Visit::new(1);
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
                (element_ref(), SECTION_VISIT.with(Clone::clone)),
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

    /// Input Monitoring's row in each state the section draws.
    struct Rows {
        /// Read off, macOS's alert still possible.
        idle: RowState,
        /// The same row again after a press that ended: a newer revision.
        later: RowState,
        /// Read on.
        on: RowState,
        /// A press's check read is out.
        checking: RowState,
        /// System Settings was opened at the list.
        opened: RowState,
    }

    fn rows() -> Rows {
        let seen = |access| Seen {
            access,
            offer: Offer::Prompt,
        };
        let read = |grants: &mut Grants, effects: Vec<Effect>, access| {
            let id = effects
                .into_iter()
                .find_map(|effect| match effect {
                    Effect::Read(_, id) => Some(id),
                    _ => None,
                })
                .expect("a read");
            grants.read(Grant::Keys, id, Some(seen(access)), Page::Current)
        };
        let row = |grants: &Grants| grants.row(Grant::Keys).expect("the row");
        let mut grants = Grants::new(&[Grant::Keys]);
        let effects = grants.refresh(ROW);
        read(&mut grants, effects, Access::Off);
        let idle = row(&grants);
        grants.press(Grant::Keys, idle.revision, How::Main);
        let checking = row(&grants);
        let (attempt, _) = checking.open.expect("an attempt");
        grants.end(attempt, End::NotNow);
        let later = row(&grants);
        let effects = grants.press(Grant::Keys, later.revision, How::Main);
        let asked = read(&mut grants, effects, Access::Off);
        let [Effect::Ask(attempt, ..)] = asked[..] else {
            panic!("one ask");
        };
        grants.asked(attempt, Ok(GrantRoute::Settings(Guide::List)));
        let opened = row(&grants);
        let mut on = Grants::new(&[Grant::Keys]);
        let effects = on.refresh(ROW);
        read(&mut on, effects, Access::On);
        Rows {
            idle,
            later,
            on: row(&on),
            checking,
            opened,
        }
    }

    fn lost(grant: RowState) -> Section {
        Section::project(&Binding::default(), KeysState::Lost(KeysLoss::NotGranted))
            .granting(Some(grant))
    }

    /// The buttons a mount shows, by label, each with whether it's disabled.
    fn buttons(items: &[MountItem]) -> Vec<(&'static str, bool)> {
        [
            "Allow Input Monitoring…",
            "Open Settings",
            "Check again",
            "Show System Settings",
            "Ask macOS instead",
            "Not now",
        ]
        .into_iter()
        .filter(|label| {
            items
                .iter()
                .any(|item| matches!(item, MountItem::Text { text, .. } if text.text == *label))
        })
        .map(|label| {
            let button = control(items, label);
            let disabled = items
                .iter()
                .rev()
                .find_map(|item| match item {
                    MountItem::ViewProps { id, props } if *id == button => {
                        Some(props.accessibility.state.disabled)
                    }
                    _ => None,
                })
                .expect("the button's state");
            (label, disabled)
        })
        .collect()
    }

    fn allow(revision: u64) -> GrantPress {
        GrantPress::Ask {
            grant: Grant::Keys,
            revision,
            how: How::Main,
            visit: SECTION_VISIT.with(Visit::claim),
        }
    }

    /// Only keys lost for want of the grant, with its row, offer Allow, and only its press asks,
    /// once, at the row's revision, from the section's visit, with no editor action. Mutations:
    /// offer it for any loss or without a row; ask on mount; send another revision.
    #[test]
    fn only_keys_lost_for_the_grant_offer_allow_and_only_its_press_asks() {
        let Rows { idle, .. } = rows();
        for (role, grant) in [
            (KeysState::Armed, Some(idle)),
            (KeysState::Unwired, Some(idle)),
            (KeysState::Lost(KeysLoss::Failed), Some(idle)),
            (KeysState::Lost(KeysLoss::NotGranted), None),
        ] {
            let (_, items) = mount(Section::project(&Binding::default(), role).granting(grant));
            assert_eq!(buttons(&items), [], "{role:?} {grant:?}");
            assert_eq!(ASKS.take(), [], "{role:?}");
        }
        let (mut core, items) = mount(lost(idle));
        assert_eq!(buttons(&items), [("Allow Input Monitoring…", false)]);
        assert_eq!(ASKS.take(), [], "mounting asks nothing");
        let button = control(&items, "Allow Input Monitoring…");
        assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
        assert_eq!(ASKS.take(), [allow(idle.revision)]);
        assert_eq!(PRESSES.take(), [], "no editor action");
    }

    #[test]
    fn only_settings_left_draws_and_sends_open_settings() {
        let Rows { idle, .. } = rows();
        for row in [
            RowState {
                seen: Seen {
                    offer: Offer::Settings,
                    ..idle.seen
                },
                prompt: false,
                ..idle
            },
            RowState {
                prompt: false,
                ..idle
            },
            RowState {
                failed: true,
                ..idle
            },
            // The link didn't open: macOS's own question stays within reach.
            RowState {
                unopened: true,
                ..idle
            },
        ] {
            let (mut core, items) = mount(lost(row));
            let mut expected = vec![("Open Settings", false)];
            if row.failed {
                expected.push(("Check again", false));
            }
            if row.unopened {
                expected.push(("Ask macOS instead", false));
            }
            assert_eq!(buttons(&items), expected, "{row:?}");
            let button = control(&items, "Open Settings");
            assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
            assert_eq!(
                ASKS.take(),
                [GrantPress::Ask {
                    grant: Grant::Keys,
                    revision: row.revision,
                    how: How::Settings,
                    visit: SECTION_VISIT.with(Visit::claim),
                }]
            );
        }
    }

    #[test]
    fn a_failed_read_after_allowed_can_be_retried_from_shortcut() {
        let mut grants = Grants::new(&[Grant::Keys]);
        let unread = grants.row(Grant::Keys).expect("the unread row");
        assert_eq!(
            buttons(&mount(lost(unread)).1),
            [("Allow Input Monitoring…", false)]
        );
        let [Effect::Read(Grant::Keys, first)] = grants.refresh(ROW)[..] else {
            panic!("the first read");
        };
        grants.read(
            Grant::Keys,
            first,
            Some(Seen {
                access: Access::On,
                offer: Offer::Settings,
            }),
            Page::Current,
        );
        let [Effect::Read(Grant::Keys, second)] = grants.refresh(ROW)[..] else {
            panic!("the next read");
        };
        grants.read(Grant::Keys, second, None, Page::Current);
        let row = grants.row(Grant::Keys).expect("the failed row");
        assert_eq!(
            row.seen.access,
            Access::On,
            "keep the last good observation"
        );
        let (mut core, items) = mount(lost(row));
        assert_eq!(
            buttons(&items),
            [("Open Settings", false), ("Check again", false)]
        );
        assert_eq!(ASKS.take(), []);
        let button = control(&items, "Check again");
        assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
        assert_eq!(ASKS.take(), [GrantPress::Check(ROW)]);
    }

    /// Each state draws its own buttons: none once the read is on, a disabled Allow with Not now
    /// while the check is out, and Show System Settings, Ask macOS instead and Not now once Settings was
    /// opened. Mutations: offer Allow when on; drop Not now before System Settings opens; keep
    /// Allow after.
    #[test]
    fn each_row_state_draws_its_own_buttons() {
        let Rows {
            on,
            checking,
            opened,
            ..
        } = rows();
        assert_eq!(buttons(&mount(lost(on)).1), []);
        assert_eq!(
            buttons(&mount(lost(checking)).1),
            [("Allow Input Monitoring…", true), ("Not now", false)]
        );
        assert_eq!(
            buttons(&mount(lost(opened)).1),
            [
                ("Show System Settings", false),
                ("Ask macOS instead", false),
                ("Not now", false),
            ]
        );
    }

    /// Show System Settings and Not now send what the row drew: its revision and its attempt.
    /// Mutations: show System Settings with the main button; end another attempt.
    #[test]
    fn an_opened_handoff_s_buttons_send_its_revision_and_attempt() {
        let Rows {
            checking, opened, ..
        } = rows();
        let (checked, _) = checking.open.expect("an attempt");
        let (attempt, _) = opened.open.expect("an attempt");
        assert_ne!(checked, attempt);
        let (mut core, items) = mount(lost(opened));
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
                    visit: SECTION_VISIT.with(Visit::claim),
                },
                GrantPress::NotNow(attempt),
            ]
        );
    }

    #[test]
    fn the_shortcuts_handoff_offers_the_prompt_until_it_is_spent() {
        let Rows { opened, .. } = rows();
        let (post, updates) = async_channel::bounded(1);
        UPDATES.set(Some(updates));
        let (mut core, items) = mount(lost(opened));
        let request = control(&items, "Ask macOS instead");
        assert!(core.component_event(request, EventKind::Press, &EventPayload::None));
        assert_eq!(
            ASKS.take(),
            [GrantPress::Ask {
                grant: Grant::Keys,
                revision: opened.revision,
                how: How::Request,
                visit: SECTION_VISIT.with(Visit::claim),
            }]
        );
        let spent = RowState {
            revision: opened.revision + 1,
            prompt: false,
            ..opened
        };
        post.try_send(lost(spent)).expect("room for one");
        core.run_component_tasks();
        let items = core.commit().expect("the spent row").items;
        assert!(!core.component_event(request, EventKind::Press, &EventPayload::None));
        assert!(!items.iter().any(
            |item| matches!(item, MountItem::Text { text, .. } if text.text == "Ask macOS instead")
        ));
        assert_eq!(ASKS.take(), []);
    }

    /// A row drawn again is new buttons: the old Allow is gone, so it can't send the newer row's
    /// revision, and the new one sends its own. Mutation: read the revision when pressed.
    #[test]
    fn a_redrawn_row_s_press_carries_the_revision_it_was_drawn_with() {
        let Rows { idle, later, .. } = rows();
        assert_ne!(idle.revision, later.revision);
        let (post, updates) = async_channel::bounded(1);
        UPDATES.set(Some(updates));
        let (mut core, mut items) = mount(lost(idle));
        let old = control(&items, "Allow Input Monitoring…");
        post.try_send(lost(later)).expect("room for one");
        core.run_component_tasks();
        let commit = core.commit().expect("the row drawn again");
        assert!(!core.component_event(old, EventKind::Press, &EventPayload::None));
        assert_eq!(ASKS.take(), []);
        items = commit.items;
        let new = control(&items, "Allow Input Monitoring…");
        assert!(core.component_event(new, EventKind::Press, &EventPayload::None));
        assert_eq!(ASKS.take(), [allow(later.revision)]);
    }

    /// The one element that says the keys and what the section says of them.
    fn live_line(items: &[MountItem]) -> nsh_core::NodeId {
        items
            .iter()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props }
                    if props.accessibility.live_region == LiveRegion::Polite
                        && props.accessibility.label.is_some() =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .expect("the spoken line")
    }

    /// The newest label `of` was given.
    fn label(items: &[MountItem], of: nsh_core::NodeId) -> String {
        let given = items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == of => props.accessibility.label.clone(),
            MountItem::AccessibilityLabel { id, label } if *id == of => label.clone(),
            _ => None,
        });
        given.expect("a label").to_string()
    }

    /// Whatever a press makes the section say, the buttons stay under the pointer, however the text
    /// wraps. Mutations: draw what it says over them; give the check room only once it shows.
    #[test]
    fn what_the_section_says_never_moves_its_buttons() {
        let chord = ShortcutChord::new(1, Some(6)).expect("allowed");
        for (width, scale) in [(440.0, 1.0), (145.0, 1.0), (248.0, 2.25), (154.0, 2.25)] {
            for saved in [
                ShortcutView::Default,
                ShortcutView::Custom(chord),
                ShortcutView::Invalid,
                ShortcutView::Unverified,
            ] {
                let rest = Section {
                    saved: Some(saved),
                    ..Section::project(&Binding::default(), KeysState::Armed)
                };
                let (post, updates) = async_channel::bounded(1);
                UPDATES.set(Some(updates));
                let (mut core, items) = mount(rest);
                core.set_font_scale(scale);
                core.set_viewport(Size::new(Points(width), Points(3000.0)));
                core.commit();
                let buttons = ["Press to set", "Try it here", "Save shortcut"]
                    .map(|label| control(&items, label));
                let places = |core: &Core<ApproxTextEngine>| {
                    buttons.map(|button| core.measure(button).expect("laid out").page)
                };
                let at_rest = places(&core);
                let says = |feedback| Section {
                    feedback: Some(feedback),
                    ..rest
                };
                let waits = |target| Section {
                    route: Route {
                        target,
                        ..rest.route
                    },
                    ..rest
                };
                for next in [
                    waits(Target::Capture(1)),
                    waits(Target::Practice(1, chord)),
                    says(Feedback::Practiced(Practiced::HoldDetected)),
                    says(Feedback::Practiced(Practiced::DoubleTap)),
                    says(Feedback::Cancelled),
                    says(Feedback::Refused),
                    says(Feedback::SaveFailed),
                    Section {
                        candidate: Some(keys::DEFAULT),
                        ..rest
                    },
                    Section {
                        candidate: Some(chord),
                        saving: true,
                        ..rest
                    },
                ] {
                    post.try_send(next).expect("room for one");
                    core.run_component_tasks();
                    let said = core.commit().expect("a change").items;
                    assert_eq!(texts(&said, &next.split().1).len(), 1);
                    let now = places(&core);
                    assert_eq!(now, at_rest, "{width} {scale} {}", next.description());
                }
            }
        }
    }

    /// Keys known at last, then a practiced press, are changes to the line already there: a new
    /// line isn't announced. The texts drawn in it are hidden, so no change is announced twice.
    /// Mutations: mount the line with its keys; leave out the status; read either text too.
    #[test]
    fn the_keys_and_their_status_are_one_line_that_stays() {
        let shown = |saved, feedback| Section {
            saved: Some(saved),
            feedback,
            ..Section::project(&Binding::default(), KeysState::Armed)
        };
        let (post, updates) = async_channel::bounded(1);
        UPDATES.set(Some(updates));
        let start = shown(ShortcutView::Unverified, None);
        let (mut core, mut items) = mount(start);
        let line = live_line(&items);
        let says = |core: &Core<ApproxTextEngine>, items: &[MountItem], section: Section| {
            assert_eq!(label(items, line), section.description());
            assert!(core.measure(line).expect("still there").frame.size.height > px(0.0));
            let drawn: Vec<_> = items
                .iter()
                .filter_map(|item| match item {
                    MountItem::Insert { parent, child, .. } if *parent == line => Some(*child),
                    _ => None,
                })
                .filter(|child| core.measure(*child).is_some())
                .collect();
            assert_eq!(drawn.len(), 1);
            let hidden = items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == drawn[0] => {
                    Some(props.accessibility.hidden)
                }
                _ => None,
            });
            assert_eq!(hidden, Some(true), "{}", section.description());
        };
        says(&core, &items, start);
        let custom = ShortcutView::Custom(ShortcutChord::new(1, Some(6)).expect("allowed"));
        for next in [
            shown(ShortcutView::Default, None),
            shown(custom, None),
            shown(
                ShortcutView::Default,
                Some(Feedback::Practiced(Practiced::DoubleTap)),
            ),
            shown(ShortcutView::Default, None),
        ] {
            post.try_send(next).expect("room for one");
            core.run_component_tasks();
            items.extend(core.commit().expect("a change").items);
            says(&core, &items, next);
        }
    }

    pub(in crate::platform) fn mounted_practice(
        start: Section,
    ) -> impl FnMut(Option<Section>) -> ([bool; 3], String) {
        let (post, updates) = async_channel::bounded(1);
        UPDATES.set(Some(updates));
        let (mut core, mut items) = mount(start);
        let buttons =
            ["Press to set", "Try it here", "Restore default"].map(|label| control(&items, label));
        let live = live_line(&items);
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
            (disabled, label(&items, live))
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
            format!("{LEFT_CTRL} + F6{}", escape_line(1))
        );
        let (_core, items) = mount(Section::project(&binding, KeysState::Unwired));
        let labels: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                MountItem::Text { text, .. } => Some(text.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&format!("{LEFT_CTRL} + F6").as_str()));
        assert!(labels.contains(&"This build of Kumochi doesn’t listen for a shortcut yet."));
        assert!(!labels.contains(&"Hold to talk"));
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
            named: Some(keys::DEFAULT),
            saved: Some(ShortcutView::Default),
            candidate: Some(keys::DEFAULT),
            saving: false,
            feedback: None,
            role: KeysState::Armed,
            voice_over: false,
            talks: true,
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
                 Once saved, this is your shortcut in every app. Choose Restore default to switch back.{}",
                escape_line(1)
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
        let strings = catalog();
        let described = |modifiers, voice_over| {
            let chord = ShortcutChord::new(modifiers, None).expect("a valid chord");
            let section = Section {
                saved: Some(ShortcutView::Custom(chord)),
                ..Section::project(&Binding::default(), KeysState::Armed)
            };
            let saved = strings.shortcut_name(chord);
            (section.voicing(voice_over).description(), saved)
        };
        for modifiers in [1 | 4, 2 | 4, 1 | 4 | 64] {
            let (running, saved) = described(modifiers, true);
            assert_eq!(running, format!("{saved}\n{}", voice_over_line()));
            assert_eq!(described(modifiers, false).0, saved);
        }
        for modifiers in [1 | 64, 4 | 64, 2 | 128] {
            let (running, saved) = described(modifiers, true);
            assert_eq!(running, format!("{saved}{}", escape_line(modifiers)));
        }
    }

    /// The line, on one of its own, a heard chord takes when this system keeps Esc with its
    /// modifiers.
    pub(crate) fn escape_line(modifiers: u8) -> &'static str {
        match modifiers {
            1..=3 if !cfg!(target_os = "macos") => {
                "\nWith these keys, pressing Esc to cancel can also open Start."
            }
            68 | 132 | 196 if cfg!(target_os = "macos") => {
                "\nWith these keys, pressing Esc to cancel can also open Force Quit."
            }
            _ => "",
        }
    }

    /// Esc's other effect is named while its chord is recorded and once it is saved, on either
    /// side, and for no other chord. Mutations: read left keys alone; match a chord that only
    /// contains the combination; read the saved chord under a recorded one; say it of keys that
    /// aren't heard.
    #[test]
    fn a_chord_whose_escape_the_system_keeps_says_what_it_opens() {
        let strings = catalog();
        for modifiers in 1..=u8::MAX {
            let Ok(chord) = ShortcutChord::new(modifiers, Some(6)) else {
                continue;
            };
            let saved = Section {
                saved: Some(ShortcutView::Custom(chord)),
                ..Section::project(&Binding::default(), KeysState::Armed)
            };
            let (name, line) = (strings.shortcut_name(chord), escape_line(modifiers));
            assert_eq!(saved.description(), format!("{name}{line}"));
            let recorded = |candidate, saved| Section {
                candidate: Some(candidate),
                saved: Some(saved),
                ..Section::project(&Binding::default(), KeysState::Armed)
            };
            let recording = recorded(chord, ShortcutView::Default).description();
            assert!(recording.ends_with(line), "{recording}");
            assert_eq!(recording.contains("pressing Esc"), !line.is_empty());
            let replacing = recorded(keys::DEFAULT, ShortcutView::Custom(chord)).description();
            assert!(!replacing.contains("pressing Esc"), "{replacing}");
            let lost = Section {
                role: KeysState::Lost(KeysLoss::Failed),
                ..saved
            };
            assert!(!lost.description().contains("pressing Esc"));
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
