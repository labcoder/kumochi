//! The draft belongs to the native editor. A mount keeps just its latest observation and one permit.

use std::cell::RefCell;
use std::pin::pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use kumochi_protocol::message::{KeyCheckFailure, KeyCheckOutcome, KeyRejection, KeyView};
use kumochi_shell_core::connections::{
    Action, ActionKind, Provider, Row, Status, Taken, Ticket as CheckTicket,
};
use kumochi_shell_core::key_paste::{PasteFailure, Removal, rejection_reason};
use kumochi_shell_core::platform::clipboard::{
    ClipboardRefusal, KeyClipboardRead, KeyClipboardResult, MAX_KEY_CLIPBOARD_BYTES, entry_line,
};
use kumochi_shell_core::strings::Text;
use nsh_base::theme;
use nsh_core::element::{
    Accessible, Element, ElementRef, Interactive, IntoElement, Memo, Owner, ParentElement,
    SharedString, Signal, Stored, Styled, blocking, cleanup, computed, dynamic, effect,
    element_ref, px, run_on_main_thread, signal, spawn, stored, text, timer, timer_until,
    untracked, view, when,
};
use nsh_core::sensitive::{self, SensitiveState, SensitiveText, Ticket, Took};
use nsh_core::{LiveRegion, PasteBehavior, SubmitBehavior};

use super::{Mode, actions};
use crate::platform::shell::before;
use crate::platform::shell::connections::{
    Admission, Inline, Input, KeyAccess, KeyBinding, Loan, Projection, Visit,
};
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
    send: Stored<Rc<dyn Fn(Input)>>,
    field: ElementRef,
    eye: ElementRef,
    button: ElementRef,
    observed: Signal<Option<SensitiveState>>,
    binding: Stored<Option<KeyBinding>>,
    presented: Stored<Arc<AtomicU64>>,
    paste_request: Stored<Option<async_channel::Receiver<Paste<Stamp>>>>,
    submissions: Stored<Option<async_channel::Receiver<Submission>>>,
    intent: Stored<Option<async_channel::Receiver<Eye>>>,
    pending: Stored<Option<Pending>>,
    ready: Signal<bool>,
    reading: Signal<bool>,
    taking: Signal<bool>,
    checking: Stored<Option<CheckTicket>>,
    busy: Memo<bool>,
    feedback: Feedback,
}

#[derive(Clone, Copy)]
struct Feedback {
    retry: Signal<u64>,
    error: Signal<Option<Text>>,
    attempt: Stored<(u64, bool)>,
}

impl Feedback {
    fn new() -> Self {
        Self {
            retry: signal(0),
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

type Stamp = Result<KeyClipboardRead, ClipboardRefusal>;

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
    fn new(busy: Memo<bool>, feedback: Feedback, send: impl Fn(Input) + 'static) -> Self {
        Self {
            send: stored(Rc::new(send)),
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
            taking: signal(false),
            checking: stored(None),
            busy,
            feedback,
        }
    }

    fn bind(self, visit: Visit, generation: Admission, owner: Stored<Option<Arc<()>>>) {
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
                || !visit.live()
                || mount.strong_count() == 0
                || generation.0.strong_count() == 0
            {
                return;
            }
            let (answer, receive) = async_channel::bounded(1);
            self.send.get()(Input::BindKey(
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
                            gestures.capture(epoch, lease, || {
                                Some(KeyClipboardRead::capture_for_entry())
                            })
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
        let old = self.observed.get_untracked();
        if state.epoch == 0 || old.is_some_and(|s| s.epoch >= state.epoch) {
            return;
        }
        let replaced = old.is_some_and(|s| s.visit != state.visit);
        if self.reading.get_untracked() || state.filled || replaced {
            self.reading.set(false);
            self.pending.replace(None);
        }
        if state.filled || replaced {
            self.feedback.attempt.with(|(_, retired)| *retired = true);
            self.feedback.error.set(None);
        }
        if replaced && !state.filled {
            self.ready.set(false);
            if self.binding.get().is_none_or(|b| b.live()) {
                if old.is_some_and(|s| s.filled) {
                    self.feedback.error.set(Some(Text::AnthropicTryAgain));
                }
                self.feedback.retry.set(state.visit);
            }
            return;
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
        let work =
            blocking(move || paste_line(stamp.and_then(|s| s.read(read.deadline, || read.live()))));
        drop(spawn(async move {
            let result = match before(pin!(work), timer_until(request.deadline)).await {
                Some(Ok(Ok(text))) if request.live() => {
                    let fill = request.guarded().fill(text, request.deadline);
                    match before(pin!(fill), timer_until(request.deadline)).await {
                        Some(Ok(Ok(state))) => Ok(state),
                        Some(Ok(Err(sensitive::Refused::TooLong))) => {
                            Err(Text::AnthropicClipboardTooLong)
                        }
                        _ => Err(Text::AnthropicClipboardInvalid),
                    }
                }
                Some(Ok(Err(reason))) => Err(reason),
                _ => Err(Text::AnthropicClipboardInvalid),
            };
            if self.finish(&request, result.ok())
                && request
                    .lease
                    .as_ref()
                    .is_none_or(|lease| lease.strong_count() != 0)
                && let Err(reason) = result
            {
                self.feedback.error.set(Some(reason));
            }
        }));
    }

    fn refused(self, request: &Request, state: Option<SensitiveState>, reason: Text) -> bool {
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
            let clear = sensitive::clear(request.ticket);
            drop(spawn(async move {
                if let Some(Ok(Ok(empty))) = before(pin!(clear), timer(TIMEOUT)).await {
                    self.observe(empty);
                }
            }));
        }
        if !self.checking.get().is_some_and(|t| t.live()) {
            self.feedback.error.set(Some(reason));
        }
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
        self.feedback.error.set(None);
        self.checking.replace(None);
        self.taking.set(true);
        let (reply, receive) = async_channel::bounded(1);
        let send = self.send.get();
        send(Input::LendKey(request.binding.clone(), reply));
        drop(spawn(async move {
            let Some(Ok(Loan {
                ticket,
                frame,
                answer,
            })) = before(pin!(receive.recv()), timer_until(request.deadline)).await
            else {
                self.taking.set(false);
                self.refused(&request, None, Text::AnthropicTryAgain);
                return;
            };
            self.checking.replace(Some(ticket.clone()));
            let guard = request.clone();
            let take = sensitive::guarded(request.ticket, move || guard.live() && ticket.live())
                .take_into(frame);
            let result = before(pin!(take), timer_until(request.deadline)).await;
            let (taken, state) = match result {
                Some(Ok((frame, Ok((Took::Draft { len }, state))))) => {
                    (Taken::Draft(frame, len), Some(state))
                }
                Some(Ok((frame, Ok((Took::TooLong, state))))) => {
                    (Taken::TooLong(frame), Some(state))
                }
                Some(Ok((frame, Err(_)))) => (Taken::Refused(frame), None),
                _ => (Taken::Lost, None),
            };
            let current = match state {
                Some(_) => self.finish(&request, state),
                None if self.checking.get().is_some_and(|t| !t.live()) => {
                    self.finish(&request, None)
                }
                None => self.refused(&request, None, Text::AnthropicTryAgain),
            };
            if current {
                self.taking.set(false);
            }
            if answer.try_send(current.then_some(taken)).is_ok() {
                send(Input::KeyReturned);
            }
        }));
    }
}

fn paste_line(read: KeyClipboardResult) -> Result<SensitiveText, Text> {
    let mut text = read.and_then(entry_line).map_err(|failure| match failure {
        ClipboardRefusal::TooLong => Text::AnthropicClipboardTooLong,
        _ => Text::AnthropicClipboardInvalid,
    })?;
    Ok(SensitiveText::new(std::mem::take(&mut *text)))
}

#[cfg(test)]
#[test]
fn paste_is_one_whole_bounded_line_before_the_native_splice() {
    let paste = |s: &str| paste_line(Ok(s.to_owned().into()));
    for ending in ["\r\n", "\n", "\r", "\u{85}", "\u{2028}", "\u{2029}"] {
        assert_eq!(paste(&format!("key{ending}")).unwrap().as_str(), "key");
    }
    assert!(paste(&"é".repeat(1024)).is_ok());
    assert_eq!(
        paste(&format!("{}a", "é".repeat(1024))).err(),
        Some(Text::AnthropicClipboardTooLong)
    );
    assert_eq!(
        paste_line(Err(ClipboardRefusal::TooLong)).err(),
        Some(Text::AnthropicClipboardTooLong)
    );
    assert_eq!(
        paste_line(Err(ClipboardRefusal::Invalid)).err(),
        Some(Text::AnthropicClipboardInvalid)
    );
    for invalid in [
        "",
        "\0",
        "a\rb",
        "a\nb",
        "a\u{85}b",
        "\r\n",
        "\u{2028}a",
        "a\u{2029}b",
    ] {
        assert_eq!(paste(invalid).err(), Some(Text::AnthropicClipboardInvalid));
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
                    let session = admission.get();
                    let visit = visit.clone();
                    let send = send.clone();
                    dynamic(move || {
                        feedback.retry.get();
                        entry(
                            status,
                            feedback,
                            visit.clone(),
                            session.clone(),
                            owner,
                            send.clone(),
                        )
                    })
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
        editor.bind(visit, admission, owner);
    }
    let filled = move || editor.observed.get().is_some_and(|s| s.filled);
    let standing = move || !filled() && feedback.error.get().is_none();
    let dots = computed(move || standing() && status.get().is_some_and(|s| s.dots));
    let verified = computed(move || standing() && status.get().is_some_and(|s| s.verified));
    let controls = controls(editor, dots, verified, filled);
    view()
        .key(sensitive::next_epoch().to_string())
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

fn controls(
    editor: Editor,
    dots: Memo<bool>,
    verified: Memo<bool>,
    filled: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let placeholder = computed(move || {
        if dots.get() {
            "••••••••".to_owned()
        } else {
            catalog().get(Text::AnthropicPlaceholder)
        }
    });
    let disabled = move || !editor.ready.get() || editor.busy.get();
    let field = text_input()
        .sensitive()
        .label(strings.get(Text::AnthropicTitle))
        .element_ref(&editor.field)
        .readonly(move || {
            disabled() && !(editor.taking.get() && editor.checking.get().is_none_or(|t| t.live()))
        })
        .max_length(u32::try_from(MAX_KEY_CLIPBOARD_BYTES).expect("key bound fits u32"))
        .paste_behavior(PasteBehavior::Request)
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
        .on_sensitive_change(move |state: &SensitiveState| editor.observe(*state))
        .on_key_press(move |key: &str| {
            if key == "Escape"
                && let Some(ticket) = editor.checking.get().filter(CheckTicket::live)
            {
                editor.send.get()(Input::CancelKey(ticket));
            }
        })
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
            if editor.feedback.error.get().is_some() {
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
        .child(submit_button(editor, verified, move || {
            disabled() || !filled() || editor.reading.get()
        }))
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
