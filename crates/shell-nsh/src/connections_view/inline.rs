//! The key row is the system's own password field. What the person types waits in a wiped
//! buffer until Submit moves it into the brain's loan, and a field that held a key is replaced
//! by a fresh one, so nothing is left in it to undo.

use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use kumochi_protocol::message::{KeyCheckFailure, KeyCheckOutcome, KeyRejection, KeyView};
use kumochi_shell_core::connections::{
    Action, ActionKind, Draft, Provider, Row, Status, Ticket as CheckTicket,
};
use kumochi_shell_core::key_paste::{PasteFailure, Removal, rejection_reason};
use kumochi_shell_core::platform::clipboard::MAX_KEY_CLIPBOARD_BYTES;
use kumochi_shell_core::strings::Text;
use nsh_base::theme;
use nsh_core::element::desktop::current_window;
use nsh_core::element::{
    Accessible, Element, ElementRef, Interactive, IntoElement, KeyOptions, Memo, Owner,
    ParentElement, SharedString, Signal, Stored, Styled, cleanup, computed, dynamic, effect,
    element_ref, on_key_with, px, signal, spawn, stored, text, timer, untracked, view, when,
};
use nsh_core::keymap::When;
use nsh_core::{LiveRegion, SubmitBehavior};

use super::{Mode, actions};
use crate::platform::shell::before;
use crate::platform::shell::connections::{
    Admission, Inline, Input, KeyAccess, KeyBinding, Loan, Projection, Visit,
};
use crate::ui::button::{Kind, action};
use crate::ui::control::focus_ring;
use crate::ui::setting::{field_height, large_text, large_text_label_min};
use crate::ui::text::{body, muted};
use crate::ui::theme::{Size, length, secret_input};
use crate::words::catalog;

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
struct Editor {
    /// The row's owner. A Submit's wait runs under it, not under the field that heard Enter, so
    /// replacing that field can't end the wait and strand the loan.
    owner: Owner,
    send: Stored<Rc<dyn Fn(Input)>>,
    field: ElementRef,
    eye: ElementRef,
    button: ElementRef,
    draft: Stored<Draft>,
    filled: Signal<bool>,
    shown: Signal<bool>,
    /// Counts the native fields this row has mounted.
    fresh: Signal<u64>,
    focused: Signal<bool>,
    refocus: Stored<bool>,
    life: Stored<Option<std::sync::Weak<()>>>,
    binding: Stored<Option<KeyBinding>>,
    asked: Stored<bool>,
    ready: Signal<bool>,
    taking: Signal<bool>,
    checking: Stored<Option<CheckTicket>>,
    busy: Memo<bool>,
    feedback: Feedback,
}

#[derive(Clone, Copy)]
struct Feedback {
    error: Signal<Option<Text>>,
    attempt: Stored<(u64, bool)>,
}

impl Feedback {
    fn new() -> Self {
        Self {
            error: signal(None),
            attempt: stored((0, true)),
        }
    }

    fn outcome(self, attempt: Option<(u64, KeyCheckOutcome)>) {
        use KeyCheckOutcome::{Checked, Failed, ReadyToSubmit, Rejected, Unverified};
        let Some((id, outcome)) = attempt else { return };
        let (last, retired) = self.attempt.get();
        if id < last || (id == last && retired) {
            return;
        }
        let pending = matches!(
            outcome,
            ReadyToSubmit | Checked | Failed(KeyCheckFailure::Unknown)
        );
        self.attempt.replace((id, !pending));
        self.error.set(match outcome {
            Rejected(KeyRejection::Credit | KeyRejection::RateLimited)
            | Unverified
            | Failed(KeyCheckFailure::Changed | KeyCheckFailure::Unavailable) => {
                Some(Text::AnthropicTryAgain)
            }
            Rejected(reason) => Some(rejection_reason(reason)),
            _ => None,
        });
    }
}

impl Editor {
    fn new(busy: Memo<bool>, feedback: Feedback, send: impl Fn(Input) + 'static) -> Self {
        Self {
            owner: Owner::current(),
            send: stored(Rc::new(send)),
            field: element_ref(),
            eye: element_ref(),
            button: element_ref(),
            draft: stored(Draft::default()),
            filled: signal(false),
            shown: signal(false),
            fresh: signal(0),
            focused: signal(false),
            refocus: stored(false),
            life: stored(None),
            binding: stored(None),
            asked: stored(false),
            ready: signal(false),
            taking: signal(false),
            checking: stored(None),
            busy,
            feedback,
        }
    }

    /// Asks the pump to admit this mount. A refusal is silent, so the field asks again when it
    /// takes the keyboard.
    fn bind(self, visit: Visit, generation: Admission) {
        let Some(mount) = self.life.get() else { return };
        if self.ready.get_untracked() || self.asked.replace(true) {
            return;
        }
        let (answer, receive) = async_channel::bounded(1);
        self.send.get()(Input::BindKey(visit, generation, mount, answer));
        drop(spawn(async move {
            let bound = receive.recv().await;
            self.asked.replace(false);
            if let Ok(binding) = bound
                && binding.live()
            {
                self.binding.replace(Some(binding));
                self.ready.set(true);
            }
        }));
    }

    fn edited(self, text: &str) {
        // A Submit press froze the draft: an edit still queued behind it changes nothing.
        if self.taking.get_untracked() {
            return;
        }
        self.draft.with(|draft| draft.set(text));
        self.filled.set(!text.is_empty());
        if text.is_empty() {
            self.shown.set(false);
        } else {
            self.feedback.attempt.with(|(_, retired)| *retired = true);
            self.feedback.error.set(None);
        }
    }

    /// Wipes the draft and mounts a new field in place of the one that held it. The keyboard
    /// leaves with the old field.
    fn clear(self) {
        self.draft.with(|draft| *draft = Draft::default());
        self.filled.set(false);
        self.shown.set(false);
        self.focused.set(false);
        self.fresh.update(|n| *n += 1);
    }

    /// [`Self::clear`] after a Submit: the new field takes the keyboard if the old one had it.
    fn clear_in_place(self) {
        self.refocus.replace(self.focused.get_untracked());
        self.clear();
    }

    /// The eye: hides a shown draft, or shows one and puts the keyboard in the field.
    fn toggle(self) {
        if self.shown.get_untracked() {
            self.shown.set(false);
        } else if self.filled.get_untracked() && !self.unavailable() {
            self.shown.set(true);
            self.field.focus();
        }
    }

    fn unavailable(self) -> bool {
        !self.ready.get_untracked() || self.busy.get_untracked() || self.taking.get_untracked()
    }

    /// Cancels a check, and otherwise clears the draft and leaves the field, as Escape leaves any
    /// field. A Submit whose loan is still on its way ends here too: `clear` retires that press.
    fn escape(self) {
        if let Some(ticket) = self.checking.get().filter(CheckTicket::live) {
            self.send.get()(Input::CancelKey(ticket));
        } else if self.filled.get_untracked() {
            self.taking.set(false);
            self.clear();
        }
    }

    fn submit(self) {
        let Some(binding) = self.binding.get().filter(KeyBinding::live) else {
            return;
        };
        if self.unavailable() || !self.filled.get_untracked() {
            return;
        }
        self.feedback.error.set(None);
        self.checking.replace(None);
        self.shown.set(false);
        self.taking.set(true);
        let press = self.fresh.get_untracked();
        let (reply, receive) = async_channel::bounded(1);
        let send = self.send.get();
        send(Input::LendKey(binding.clone(), reply));
        let wait = async move {
            let loan = before(pin!(receive.recv()), timer(TIMEOUT)).await;
            // Escape cleared the draft this press froze and mounted a new field.
            let cancelled = self.fresh.get_untracked() != press;
            if !cancelled {
                self.taking.set(false);
            }
            let Some(Ok(Loan {
                ticket,
                frame,
                answer,
            })) = loan
            else {
                if !cancelled {
                    self.clear_in_place();
                    self.feedback.error.set(Some(Text::AnthropicTryAgain));
                }
                return;
            };
            // A loan that was cancelled, or whose visit or check ended while it travelled, goes
            // back unfilled.
            let taken = (!cancelled && binding.live() && ticket.live())
                .then(|| self.draft.with(|draft| draft.take_into(frame)));
            if !cancelled {
                self.checking.replace(Some(ticket));
                self.clear_in_place();
            }
            if answer.try_send(taken).is_ok() {
                send(Input::KeyReturned);
            }
        };
        self.owner.run(|| drop(spawn(wait)));
    }
}

pub(super) fn row(
    projection: Signal<Projection>,
    row: Memo<Row>,
    visit: Visit,
    mode: Mode,
    mount: (Stored<Option<Arc<()>>>, Memo<bool>),
    send: impl Fn(Input) + Clone + 'static,
    press: impl Fn(Provider, Action) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let (owner, exposed) = mount;
    let feedback = Feedback::new();
    let inline = computed(move || projection.with(|p| p.inline));
    let status = computed(move || inline.get().map(indication));
    effect(move || {
        if let (Some(key), Some(status)) = (inline.get(), status.get()) {
            if !status.disabled || !matches!(key.attempt, Some((_, KeyCheckOutcome::Unverified))) {
                feedback.outcome(key.attempt);
            }
            if status.disabled && status.note.is_some()
                || matches!(
                    key.failure,
                    Some(PasteFailure::Offline | PasteFailure::RemovalChanged)
                )
            {
                feedback.error.set(None);
            }
        }
    });
    let admission = computed(move || projection.with(|p| p.admission.clone()));
    let offered = move || {
        let (mut offered, recovery) =
            row.with(|row| (row.actions.clone(), row.status == Status::Failed));
        offered.retain(|a| match a.kind() {
            ActionKind::Disconnect => mode == Mode::Settings,
            ActionKind::Check => recovery,
            _ => false,
        });
        offered
    };
    view()
        .gap(|| px(length(Size::GapCard, 6.0)))
        .p(px(8.0))
        .border_b_1()
        .border_color(|| theme().border)
        .child(body(strings.get(Text::AnthropicTitle)))
        .children(
            [
                Text::AnthropicInlineIntro,
                Text::AnthropicBilling,
                Text::AnthropicVerifyFirst,
            ]
            .map(|t| muted(strings.get(t))),
        )
        .child(when(
            move || exposed.get(),
            move || {
                let visit = visit.clone();
                let send = send.clone();
                dynamic(move || {
                    entry(
                        status,
                        feedback,
                        visit.clone(),
                        admission.get(),
                        owner,
                        send.clone(),
                    )
                })
            },
        ))
        .child(when(
            move || {
                mode == Mode::Welcome
                    && projection
                        .with(|p| p.inline.is_some_and(|key| key.removal == Removal::Retry))
            },
            || muted(catalog().get(Text::AnthropicDisconnectInSettings)),
        ))
        .child(actions(Provider::ClaudeKey, offered, press))
        .child(announcement(inline, status, feedback))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Indication {
    dots: bool,
    verified: bool,
    note: Option<Text>,
    disabled: bool,
}

fn indication(key: Inline) -> Indication {
    use KeyCheckOutcome::{Checked, Committed, Failed, PairUnsupported, ReadyToSubmit};
    let outcome = key.attempt.map(|(_, outcome)| outcome);
    let pending = match key.removal {
        Removal::Waiting => Some(Text::AnthropicRemoving),
        Removal::Retry => Some(Text::AnthropicDisconnectUnconfirmed),
        Removal::None => match outcome {
            Some(ReadyToSubmit | Checked) => Some(Text::AnthropicChecking),
            Some(Failed(KeyCheckFailure::Unknown)) => Some(Text::AnthropicCheckingSaved),
            Some(Committed(revision)) if key.revision != Some(revision) => {
                Some(Text::AnthropicCheckingSaved)
            }
            _ if key.access == KeyAccess::Checking => Some(Text::AnthropicChecking),
            _ => None,
        },
    };
    let unavailable = outcome == Some(PairUnsupported)
        || key.view == KeyView::UnsupportedPlatform
        || key.access == KeyAccess::Unavailable;
    let dots = pending.is_none()
        && key.failure != Some(PasteFailure::Unconfirmed)
        && matches!(key.revision, Some(1..))
        && key.view != KeyView::Missing;
    let note = match key.failure {
        Some(PasteFailure::RemovalChanged) => Some(Text::AnthropicRemoveChanged),
        Some(PasteFailure::Offline) => Some(Text::AccountSendFailed),
        Some(PasteFailure::Unconfirmed) => Some(Text::AnthropicUnconfirmed),
        _ => match key.view {
            _ if unavailable => Some(Text::AnthropicEntryUnavailable),
            KeyView::Checking => Some(Text::AnthropicChecking),
            KeyView::Unconfirmed => Some(Text::AnthropicUnconfirmed),
            KeyView::Rejected(reason) => Some(rejection_reason(reason)),
            _ => None,
        },
    };
    Indication {
        dots,
        verified: dots && key.view == KeyView::Ready && !unavailable,
        note: pending.or(note),
        disabled: pending.is_some()
            || unavailable
            || key.access != KeyAccess::Editable
            || key.view == KeyView::Checking,
    }
}

fn announcement(
    inline: Memo<Option<Inline>>,
    status: Memo<Option<Indication>>,
    feedback: Feedback,
) -> impl IntoElement {
    let previous = stored(None::<Inline>);
    let words = computed(move || {
        let key = inline.get()?;
        let old = previous.replace(Some(key));
        let status = status.get()?;
        let checked = old.is_some_and(|old| {
            old.view == KeyView::Checking
                || old.access == KeyAccess::Checking && key.revision > old.revision
                || matches!(old.attempt, Some((_, KeyCheckOutcome::Checked)))
                    && key.attempt.is_none()
        });
        feedback
            .error
            .get()
            .or(status.note)
            .or((status.verified && checked).then_some(Text::AnthropicVerified))
    });
    view().absolute().h(px(0.0)).overflow_hidden().child(
        text(move || SharedString::from(words.get().map_or_default(|word| catalog().get(word))))
            .accessibility_live_region(|| LiveRegion::Polite),
    )
}

fn entry(
    status: Memo<Option<Indication>>,
    feedback: Feedback,
    visit: Visit,
    admission: Option<Admission>,
    owner: Stored<Option<Arc<()>>>,
    send: impl Fn(Input) + 'static,
) -> impl IntoElement {
    let editor = Editor::new(
        computed(move || status.get().is_none_or(|s| s.disabled)),
        feedback,
        send,
    );
    if let Some(admission) = admission {
        let life = Arc::new(());
        let mount = Arc::downgrade(&life);
        editor.life.replace(Some(std::sync::Weak::clone(&mount)));
        owner.replace(Some(life));
        cleanup(move || {
            if mount.strong_count() != 0 {
                owner.replace(None);
            }
        });
        let bind = move || editor.bind(visit.clone(), admission.clone());
        bind();
        editor.field.on_focus_in(bind);
    }
    let filled = move || editor.filled.get();
    let standing = move || !filled() && feedback.error.get().is_none();
    let dots = computed(move || standing() && status.get().is_some_and(|s| s.dots));
    let verified = computed(move || standing() && status.get().is_some_and(|s| s.verified));
    let controls = controls(editor, dots, verified);
    view()
        .gap(|| px(length(Size::GapCard, 6.0)))
        .child(controls)
        .child(dynamic(move || {
            if let Some(reason) = feedback.error.get() {
                return muted(catalog().get(reason))
                    .text_color(|| theme().destructive)
                    .into_element();
            }
            let note = status.get().and_then(|s| s.note);
            let checking = matches!(
                note,
                Some(Text::AnthropicChecking | Text::AnthropicCheckingSaved)
            );
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .children(checking.then(crate::ui::glyph::spinner))
                .children(note.map(|n| muted(catalog().get(n)).flex_shrink(1.0)))
                .into_element()
        }))
}

#[cfg(test)]
#[path = "inline/tests.rs"]
mod tests;

/// Show lasts only while the person is at the field: it ends when the keyboard is on neither the
/// field nor its eye, and when the window loses the keyboard, hides or is minimized. Leaving the
/// page unmounts the row.
fn hide_when_left(editor: Editor) {
    let window = current_window();
    effect(move || {
        if editor.shown.get()
            && !window
                .state()
                .is_some_and(|s| s.focused && s.visible && !s.minimized)
        {
            editor.shown.set(false);
        }
    });
    let on_eye = stored(false);
    let left = move || {
        // Tab passes between the field and its eye, and the Mac swaps its native field to show
        // or hide the text, giving the keyboard up and taking it back: only a keyboard that
        // stayed away ends Show.
        drop(spawn(async move {
            timer(Duration::ZERO).await;
            if !editor.focused.get_untracked() && !on_eye.get() {
                editor.shown.set(false);
            }
        }));
    };
    editor.field.on_focus_in(move || editor.focused.set(true));
    editor.field.on_focus_out(move || {
        editor.focused.set(false);
        left();
    });
    editor.eye.on_focus_in(move || {
        on_eye.replace(true);
    });
    editor.eye.on_focus_out(move || {
        on_eye.replace(false);
        left();
    });
}

fn controls(editor: Editor, dots: Memo<bool>, verified: Memo<bool>) -> impl IntoElement {
    let strings = catalog();
    let filled = move || editor.filled.get();
    let disabled = move || !editor.ready.get() || editor.busy.get() || editor.taking.get();
    hide_when_left(editor);
    let field = dynamic(move || {
        // The key makes each one a new native field, not the old one given new props.
        let mount = editor.fresh.get();
        let placeholder = computed(move || {
            if dots.get() {
                "••••••••".to_owned()
            } else {
                catalog().get(Text::AnthropicPlaceholder)
            }
        });
        secret_input(move || !editor.shown.get())
            .key(mount.to_string())
            .label(catalog().get(Text::AnthropicTitle))
            .element_ref(&editor.field)
            .auto_focus(editor.refocus.replace(false))
            .readonly(disabled)
            .max_length(u32::try_from(MAX_KEY_CLIPBOARD_BYTES).expect("key bound fits u32"))
            .submit_behavior(SubmitBehavior::Submit)
            .placeholder(move || placeholder.get())
            .optional_hint(move || {
                (!filled()).then(|| {
                    if dots.get() {
                        catalog().get(Text::AnthropicSaved).into()
                    } else {
                        placeholder.get().into()
                    }
                })
            })
            .on_change(move |text: &str| editor.edited(text))
            .on_submit(move |_: &str| editor.submit())
            .flex_1()
            .basis(large_text_label_min)
            .min_w(px(0.0))
            .h(|| field_height() - px(2.0))
            .px(px(10.0))
            .rounded_md()
            .border_1()
            .border_color(move || {
                if editor.feedback.error.get().is_some() {
                    theme().destructive
                } else {
                    theme().input
                }
            })
            .focus_visible(focus_ring)
    });
    let shown = move || editor.shown.get();
    let eye = crate::ui::button::key_eye(strings.get(Text::AnthropicShowKey), shown, move || {
        disabled() || !filled()
    })
    .element_ref(&editor.eye)
    .on_change(move |_: &bool| editor.toggle());
    view()
        .flex_row()
        .style_when(large_text, Styled::flex_wrap)
        .items_center()
        .gap(px(8.0))
        .child(field)
        .child(
            view()
                .focusable(false)
                .style_with(move |s| if filled() { s } else { s.hidden() })
                .child(eye),
        )
        .child(when(
            move || verified.get(),
            || muted(catalog().get(Text::AnthropicVerified)),
        ))
        .child(submit_button(editor, verified, move || {
            disabled() || !filled()
        }))
        .child(when(
            move || editor.focused.get() && (filled() || editor.busy.get()),
            move || field_escape(editor),
        ))
}

/// Esc in the field while it has something to end. The field hears no keys of its own: a key
/// event carries what was typed or pasted, and the engine would take the focus at Esc and tell
/// nobody. A window's bound key comes first. No composition is watched, because its events carry
/// the text being composed.
// shortcut: the window learns of the binding a turn of the UI after the field takes the keyboard or
// gets its first character, and an Esc within that turn only leaves the field. The engine would
// have to offer a field an Escape-only key event.
fn field_escape(editor: Editor) -> impl IntoElement {
    let options = KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
    };
    on_key_with("escape", options, move |_| editor.escape());
    view().absolute()
}

fn submit_button(
    editor: Editor,
    verified: Memo<bool>,
    unavailable: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let held = signal(false);
    editor.button.on_focus_in(move || held.set(true));
    editor.button.on_focus_out(move || held.set(false));
    let dim = move || held.get() && unavailable();
    let submit = action(
        catalog().get(Text::AnthropicSubmit),
        Kind::Primary,
        move || !held.get() && unavailable(),
        move || {
            if !untracked(unavailable) {
                editor.submit();
            }
        },
    )
    .opacity(move || if dim() { 0.5_f32 } else { 1.0 })
    .accessibility_label(move || {
        let name = catalog().get(Text::AnthropicSubmit);
        let label = if dim() {
            catalog().with_model(Text::LocalUnavailable, &name)
        } else {
            name
        };
        Some(label.into())
    })
    .element_ref(&editor.button);
    view()
        .focusable(false)
        .style_with(move |s| {
            if verified.get() && !held.get() {
                s.hidden()
            } else {
                s
            }
        })
        .child(submit)
}
