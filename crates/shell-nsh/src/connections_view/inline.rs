//! The draft belongs to the native editor. A mount keeps just its latest observation and one permit.

use std::cell::RefCell;
use std::pin::pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use kumochi_shell_core::connections::{Action, ActionKind, Provider, Row, Status};
use kumochi_shell_core::platform::clipboard::{
    KeyClipboardRead, MAX_KEY_CLIPBOARD_BYTES, key_paste_admitted,
};
use kumochi_shell_core::strings::Text;
use nsh_base::theme;
use nsh_core::element::{
    Accessible, Element, ElementRef, Interactive, IntoElement, Memo, Owner, ParentElement, Signal,
    Stored, Styled, blocking, cleanup, computed, dynamic, effect, element_ref, px,
    run_on_main_thread, signal, spawn, stored, timer, timer_until, view, when,
};
use nsh_core::sensitive::{self, SensitiveState, SensitiveText, Ticket};
use nsh_core::{LiveRegion, PasteBehavior, SubmitBehavior};

use super::{Mode, actions};
use crate::platform::shell::before;
use crate::platform::shell::connections::{Admission, Input, KeyBinding, Projection, Visit};
use crate::platform::{Os, Panels};
use crate::ui::button::{Kind, action};
use crate::ui::control::focus_ring;
use crate::ui::setting::{field_height, large_text, large_text_label_min};
use crate::ui::text::{body, muted};
use crate::ui::theme::{Size, length, text_input};
use crate::words::catalog;

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
struct Editor {
    field: ElementRef,
    eye: ElementRef,
    button: ElementRef,
    observed: Signal<Option<SensitiveState>>,
    binding: Stored<Option<KeyBinding>>,
    presented: Stored<Arc<AtomicU64>>,
    paste_request: Stored<Option<async_channel::Receiver<Paste<KeyClipboardRead>>>>,
    submissions: Stored<Option<async_channel::Receiver<Submission>>>,
    intent: Stored<Option<async_channel::Receiver<Eye>>>,
    pending: Stored<Option<Pending>>,
    ready: Signal<bool>,
    reading: Signal<bool>,
    busy: Memo<bool>,
    error: Signal<Option<u64>>,
}

struct Paste<T> {
    epoch: u64,
    deadline: Instant,
    selection: Weak<()>,
    pending: Arc<()>,
    stamp: T,
}

impl<T> Paste<T> {
    fn capture(
        epoch: u64,
        selection: Weak<()>,
        now: Instant,
        capture: impl FnOnce() -> Option<T>,
    ) -> Option<Self> {
        let deadline = now + TIMEOUT;
        if selection.strong_count() == 0 || Instant::now() >= deadline {
            return None;
        }
        let stamp = capture()?;
        (selection.strong_count() != 0 && Instant::now() < deadline).then_some(Self {
            epoch,
            deadline,
            selection,
            pending: Arc::new(()),
            stamp,
        })
    }

    fn start(self, editor: Editor) -> Option<(Request, T)> {
        if editor.observed.get_untracked()?.epoch != self.epoch
            || self.selection.strong_count() == 0
            || Instant::now() >= self.deadline
        {
            return None;
        }
        let mut request = editor.reserve(self.pending, self.epoch, None)?;
        request.lease = Some(self.selection);
        request.deadline = self.deadline;
        editor.reading.set(true);
        Some((request, self.stamp))
    }
}

struct Submission {
    ticket: Ticket,
    pending: Arc<()>,
}

struct Eye {
    state: SensitiveState,
    show: Option<Weak<()>>,
}

struct Pending {
    permit: Arc<()>,
    show: Option<Weak<()>>,
}

impl Pending {
    fn blocks(&self) -> bool {
        self.show
            .as_ref()
            .is_none_or(|lease| lease.strong_count() != 0)
    }
}

struct Gestures<T> {
    authority: KeyBinding,
    paste: async_channel::Sender<Paste<T>>,
    intent: async_channel::Sender<Eye>,
    shows: RefCell<Arc<()>>,
    submit: async_channel::Sender<Submission>,
    pending: RefCell<Weak<()>>,
}

impl<T> Gestures<T> {
    fn available(&self) -> bool {
        self.authority.live() && self.pending.borrow().strong_count() == 0
    }

    fn submit(&self, ticket: Ticket) -> bool {
        if !self.available() {
            return false;
        }
        let pending = Arc::new(());
        self.pending.replace(Arc::downgrade(&pending));
        if self
            .submit
            .try_send(Submission { ticket, pending })
            .is_err()
        {
            return false;
        }
        self.shows.take();
        true
    }

    fn capture(
        &self,
        epoch: u64,
        lease: Weak<()>,
        capture: impl FnOnce() -> Option<T>,
    ) -> Option<Weak<()>> {
        if !self.available() || self.paste.is_full() {
            return None;
        }
        let capturing = Arc::new(());
        self.pending.replace(Arc::downgrade(&capturing));
        let receipt = Paste::capture(epoch, lease, Instant::now(), capture)?;
        let permit = Arc::downgrade(&receipt.pending);
        if !self.authority.live() || self.paste.try_send(receipt).is_err() {
            return None;
        }
        self.pending.replace(Weak::clone(&permit));
        Some(permit)
    }

    fn eye(&self, state: SensitiveState) -> bool {
        if !state.shown && !self.available() {
            return false;
        }
        let show = (!state.shown).then(|| Arc::downgrade(&self.shows.borrow()));
        self.intent.try_send(Eye { state, show }).is_ok()
    }
}

fn initialize(
    observation: Signal<Option<SensitiveState>>,
    start: impl Fn(Signal<Option<u64>>) + 'static,
) {
    let owner = Owner::current();
    let after = signal(Some(0));
    effect(move || {
        if let Some(epoch) = after.get()
            && observation
                .get()
                .is_some_and(|s| !s.filled && !s.shown && s.epoch > epoch)
        {
            after.set(None);
            owner.run(|| start(after));
        }
    });
}

#[derive(Clone)]
struct Request {
    ticket: Ticket,
    binding: KeyBinding,
    current: Weak<()>,
    lease: Option<Weak<()>>,
    deadline: Instant,
}

impl Request {
    fn live(&self) -> bool {
        self.current.strong_count() != 0
            && self.binding.live()
            && self.lease.as_ref().is_none_or(|s| s.strong_count() != 0)
            && Instant::now() < self.deadline
    }

    fn guarded(&self) -> sensitive::Guarded<impl Fn() -> bool + Send + 'static> {
        let request = self.clone();
        sensitive::guarded(self.ticket, move || request.live())
    }

    async fn reply<T>(
        &self,
        work: nsh_core::main_thread::OnMainThread<Result<T, sensitive::Refused>>,
    ) -> Option<T> {
        before(pin!(work), timer_until(self.deadline))
            .await?
            .ok()?
            .ok()
    }
}

impl Editor {
    fn new(busy: Memo<bool>) -> Self {
        Self {
            field: element_ref(),
            eye: element_ref(),
            button: element_ref(),
            observed: signal(None),
            binding: stored(None),
            presented: stored(Arc::default()),
            paste_request: stored(None),
            submissions: stored(None),
            intent: stored(None),
            pending: stored(None),
            ready: signal(false),
            reading: signal(false),
            busy,
            error: signal(None),
        }
    }

    fn bind(
        self,
        visit: Visit,
        generation: Admission,
        owner: Stored<Option<Arc<()>>>,
        send: impl Fn(Input) + 'static,
    ) {
        let life = Arc::new(());
        let mount = Arc::downgrade(&life);
        owner.replace(Some(life));
        let closing = Weak::clone(&mount);
        cleanup(move || {
            if closing.strong_count() != 0 {
                owner.replace(None);
            }
            self.pending.replace(None);
        });
        initialize(self.observed, move |after| {
            if !sensitive::supported()
                || !key_paste_admitted()
                || !visit.live()
                || mount.strong_count() == 0
                || generation.0.strong_count() == 0
            {
                return;
            }
            let (answer, receive) = async_channel::bounded(1);
            send(Input::BindKey(
                visit.clone(),
                generation.clone(),
                Weak::clone(&mount),
                answer,
            ));
            drop(spawn(async move {
                let Ok((host, binding)) = receive.recv().await else {
                    return;
                };
                if !binding.live() {
                    return;
                }
                let (Some(node), Some(eye), Some(button), Some(state)) = (
                    self.field.node(),
                    self.eye.node(),
                    self.button.node(),
                    self.observed.get_untracked(),
                ) else {
                    return;
                };
                let ticket = Ticket {
                    node,
                    epoch: state.epoch,
                };
                let native = binding.clone();
                let (paste, requests) = async_channel::bounded(1);
                let (intent, presses) = async_channel::bounded(1);
                let (submit, submissions) = async_channel::bounded(1);
                let presented = self.presented.get();
                let authority = binding.clone();
                let bound = run_on_main_thread(move || {
                    let gestures = Rc::new(Gestures {
                        authority,
                        paste,
                        intent,
                        shows: RefCell::default(),
                        submit,
                        pending: RefCell::default(),
                    });
                    let press = Rc::clone(&gestures);
                    let check = Rc::clone(&gestures);
                    let accept = Rc::clone(&gestures);
                    Os::bind_key(
                        host,
                        native,
                        ticket,
                        (eye, presented),
                        (
                            button,
                            move || check.available(),
                            move |ticket| accept.submit(ticket),
                        ),
                        move |epoch, lease| {
                            gestures.capture(epoch, lease, || KeyClipboardRead::capture().ok())
                        },
                        move |state| press.eye(state),
                    )
                })
                .await;
                if !binding.live() {
                    return;
                }
                if bound == Ok(true) {
                    self.paste_request.replace(Some(requests));
                    self.submissions.replace(Some(submissions));
                    self.intent.replace(Some(presses));
                    self.binding.replace(Some(binding));
                    self.ready.set(true);
                } else if bound == Ok(false) {
                    after.set(Some(ticket.epoch));
                }
            }));
        });
    }

    fn observe(self, state: SensitiveState) {
        if state.epoch == 0
            || self
                .observed
                .get_untracked()
                .is_some_and(|s| s.epoch >= state.epoch)
        {
            return;
        }
        if self.reading.get_untracked() || state.filled {
            self.reading.set(false);
            self.pending.replace(None);
        }
        if state.filled {
            self.error.set(None);
        }
        self.observed.set(Some(state));
        let presented = self.presented.get();
        drop(run_on_main_thread(move || {
            presented.store(state.epoch, Ordering::Release);
        }));
    }

    fn begin(self, show: Option<Weak<()>>) -> Option<Request> {
        self.reserve(Arc::new(()), self.observed.get_untracked()?.epoch, show)
    }

    fn reserve(self, permit: Arc<()>, epoch: u64, show: Option<Weak<()>>) -> Option<Request> {
        let binding = self.binding.get()?;
        if self.observed.get_untracked()?.epoch != epoch
            || !binding.live()
            || self.busy.get_untracked()
            || show.as_ref().is_some_and(|lease| lease.strong_count() == 0)
            || self
                .pending
                .with(|p| p.as_ref().is_some_and(Pending::blocks))
        {
            return None;
        }
        let node = self.field.node()?;
        let current = Arc::downgrade(&permit);
        self.pending.replace(Some(Pending {
            permit,
            show: show.clone(),
        }));
        Some(Request {
            ticket: Ticket { node, epoch },
            binding,
            current,
            lease: show,
            deadline: Instant::now() + TIMEOUT,
        })
    }

    fn finish(self, request: &Request, result: Option<SensitiveState>) -> bool {
        let released = self.pending.try_with(|pending| {
            pending
                .take_if(|p| request.current.ptr_eq(&Arc::downgrade(&p.permit)))
                .is_some()
        });
        if released != Some(true) {
            return false;
        }
        self.reading.set(false);
        if !request.binding.live() || self.field.node() != Some(request.ticket.node) {
            return false;
        }
        if let Some(state) = result {
            self.observe(state);
        }
        true
    }

    fn reveal(self, intent: Eye) {
        let original = intent.state;
        if !original.filled || self.observed.get_untracked() != Some(original) {
            return;
        }
        if original.shown && self.reading.get_untracked() {
            self.pending.replace(None);
            self.reading.set(false);
        }
        let Some(request) = self.begin(intent.show) else {
            return;
        };
        drop(spawn(async move {
            let reply = request.reply(request.guarded().show(!original.shown)).await;
            self.finish(&request, reply);
        }));
    }

    fn paste(self) {
        let Some(receipt) = self
            .paste_request
            .with(|slot| slot.as_ref()?.try_recv().ok())
        else {
            return;
        };
        let Some((request, stamp)) = receipt.start(self) else {
            return;
        };
        let read = request.clone();
        let work = blocking(move || {
            let mut text = stamp.read(read.deadline, || read.live()).ok()?;
            let text = SensitiveText::new(std::mem::take(&mut *text));
            valid_paste(text.as_str()).then_some(text)
        });
        drop(spawn(async move {
            let text = before(pin!(work), timer_until(request.deadline)).await;
            let Some(Ok(Some(text))) = text.filter(|_| request.live()) else {
                self.finish(&request, None);
                return;
            };
            let reply = request
                .reply(request.guarded().fill(text, request.deadline))
                .await;
            self.finish(&request, reply);
        }));
    }

    fn refused(self, request: &Request, state: Option<SensitiveState>) -> bool {
        let observed = self.observed.get_untracked();
        let original = observed.is_some_and(|s| s.epoch == request.ticket.epoch);
        let current = state.map_or(original, |empty| {
            !empty.filled
                && !empty.shown
                && empty.epoch > request.ticket.epoch
                && (original || observed == Some(empty))
        });
        if !self.finish(request, state.filter(|_| current)) || !current {
            return false;
        }
        if state.is_none() {
            drop(sensitive::clear(request.ticket));
        }
        self.error.set(Some(request.ticket.epoch));
        true
    }

    fn accept_submit(self) -> Option<Request> {
        let submission = self
            .submissions
            .with(|slot| slot.as_ref()?.try_recv().ok())?;
        if self.field.node()? != submission.ticket.node || !self.observed.get_untracked()?.filled {
            return None;
        }
        self.reserve(submission.pending, submission.ticket.epoch, None)
    }

    fn submit(self) {
        let Some(request) = self.accept_submit() else {
            return;
        };
        drop(spawn(async move {
            let state = request
                .reply(request.guarded().take())
                .await
                .map(|(_, state)| state);
            if !self.refused(&request, state) {
                return;
            }
            timer(Duration::from_secs(3)).await;
            if self.error.get_untracked() == Some(request.ticket.epoch) {
                self.error.set(None);
            }
        }));
    }
}

fn valid_paste(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_KEY_CLIPBOARD_BYTES
        && !text.contains(['\0', '\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
}

#[cfg(test)]
#[test]
fn paste_is_one_whole_bounded_line_before_the_native_splice() {
    assert!(valid_paste(&"é".repeat(1024)));
    assert!(!valid_paste(&format!("{}a", "é".repeat(1024))));
    for invalid in [
        "",
        "\0",
        "a\rb",
        "a\nb",
        "a\u{85}",
        "\u{2028}a",
        "a\u{2029}b",
    ] {
        assert!(!valid_paste(invalid));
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
    let admission = computed(move || projection.with(|p| p.admission.clone()));
    let notice = computed(move || row.with(|row| row.notice));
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
                Text::AnthropicSavedKeyDisclosure,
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
                        projection,
                        visit.clone(),
                        admission.get(),
                        owner,
                        send.clone(),
                    )
                })
            },
        ))
        .child(
            view()
                .child(dynamic(move || {
                    view().children(notice.get().map(|n| muted(catalog().get(n))))
                }))
                .child(actions(Provider::ClaudeKey, offered, press)),
        )
}

fn entry(
    projection: Signal<Projection>,
    visit: Visit,
    admission: Option<Admission>,
    owner: Stored<Option<Arc<()>>>,
    send: impl Fn(Input) + 'static,
) -> impl IntoElement {
    let editor = Editor::new(computed(move || {
        projection.with(|p| p.inline.is_none_or(|k| k.busy))
    }));
    if let Some(admission) = admission {
        editor.bind(visit, admission, owner, send);
    }
    let filled = move || editor.observed.get().is_some_and(|s| s.filled);
    let verified = computed(move || {
        !filled()
            && editor.error.get().is_none()
            && !editor.busy.get()
            && projection.with(|p| p.inline.is_some_and(|k| k.verified))
    });
    let controls = controls(editor, verified, filled);
    view()
        .key(sensitive::next_epoch().to_string())
        .gap(|| px(length(Size::GapCard, 6.0)))
        .child(controls)
        .child(
            view()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(when(
                    move || editor.error.get().is_some(),
                    || {
                        muted(catalog().get(Text::AnthropicTryAgain))
                            .text_color(|| theme().destructive)
                    },
                )),
        )
}

#[cfg(test)]
#[path = "inline/tests.rs"]
mod tests;

fn controls(
    editor: Editor,
    verified: Memo<bool>,
    filled: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let placeholder = strings.get(Text::AnthropicPlaceholder);
    let disabled = move || !editor.ready.get() || editor.busy.get();
    let field = text_input()
        .sensitive()
        .label(strings.get(Text::AnthropicTitle))
        .element_ref(&editor.field)
        .readonly(disabled)
        .max_length(u32::try_from(MAX_KEY_CLIPBOARD_BYTES).expect("key bound fits u32"))
        .paste_behavior(PasteBehavior::Request)
        .submit_behavior(SubmitBehavior::Submit)
        .placeholder(move || {
            if verified.get() {
                "••••••••".to_owned()
            } else {
                placeholder.clone()
            }
        })
        .on_sensitive_change(move |state: &SensitiveState| editor.observe(*state))
        .on_paste_request(move || editor.paste())
        .on_submit(move |_: &str| editor.submit())
        .flex_1()
        .basis(large_text_label_min)
        .min_w(px(0.0))
        .h(|| field_height() - px(2.0))
        .px(px(10.0))
        .rounded_md()
        .border_1()
        .border_color(move || {
            if editor.error.get().is_some() {
                theme().destructive
            } else {
                theme().input
            }
        })
        .focus_visible(focus_ring);
    let shown = move || editor.observed.get().is_some_and(|s| s.shown);
    let blocked = move || editor.reading.get() && !shown();
    let eye = crate::ui::button::key_eye(strings.get(Text::AnthropicShowKey), shown, move || {
        disabled() || !filled() || blocked()
    })
    .opacity(move || if blocked() { 0.5_f32 } else { 1.0 })
    .element_ref(&editor.eye)
    .on_change(move |_: &bool| {
        if let Some(original) = editor.intent.with(|slot| slot.as_ref()?.try_recv().ok()) {
            editor.reveal(original);
        }
    });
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
        .child(
            view()
                .focusable(false)
                .style_with(move |s| if verified.get() { s.hidden() } else { s })
                .child(
                    action(
                        catalog().get(Text::AnthropicSubmit),
                        Kind::Primary,
                        move || disabled() || !filled() || editor.reading.get(),
                        move || editor.submit(),
                    )
                    .element_ref(&editor.button),
                ),
        )
}
