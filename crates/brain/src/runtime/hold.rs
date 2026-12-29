//! One bounded pre-run voice owner; device debt survives connection loss.

mod attached;
mod audio;
#[cfg(test)]
mod reconnect_tests;
mod screen;
#[cfg(test)]
pub(super) mod tests;
mod typed;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use kumochi_protocol::message::{
    AppName, CaptureFailure, CaptureFor, ConnectionKind, ControlToBrain, ControlToShell,
    DataToShell, ErrorKey, HoldFailure, HoldStatus, MAX_HOLD_CHUNKS, MAX_TRANSCRIPT_BYTES, MicPcm,
    ModelChoice, ModelSlug, NoticeRevision, PartState, ScreenClass, ScreenHolds, ScreenOff,
    ScreenRecipient, SettingsOp, ThreadId, ThreadOp, WorkingTask,
};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::time::Instant;
use zeroize::Zeroize as _;

use super::{Brain, Effect, Full, Input, Link, Origin};
use crate::coordinator::{Availability, CaptureKey, HoldKey, HoldSnapshot};
use crate::screen::HoldClient;
use crate::shell_process::ShellProcess;
use crate::voice::stt::{Decode, SttHandle, SttResult};
pub(super) use attached::Shared as Uploads;
use screen::{Outcome, Publication, ScreenEvent, ScreenPart, capturing};

#[derive(Clone, Copy)]
enum OfferUpdate {
    Changed,
    Requested,
}

#[derive(Debug)]
enum FailureStage {
    Status,
    Admission,
    Preparation,
    ReleaseDebt,
    VoiceAvailability,
    Decode,
}

#[derive(Debug)]
enum Refusal {
    StaleGesture,
    StaleCompletion,
    ReadOrCancellation,
}

/// Why a screen hold's part, or a typed turn's screen, didn't start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoScreen {
    Gate(ScreenOff),
    /// Recognized, or for a screen hold released, longer ago than `LATEST_START`.
    TooLate,
    /// No worker client, or the hold isn't pending or already has a part.
    NotStarted,
    /// A release whose path exceeds `MAX_PATH_POINTS` or whose visible pointer or path sample
    /// lies outside its named display.
    InvalidPath,
    /// A release for no screen hold, for one that isn't armed, or for one whose choice changed.
    NotArmed,
    /// A release whose exclusion stamp is earlier than its own stamp.
    ExcludedEarly,
    /// A release whose exclusion stamp is later than now, or can't be read.
    ExcludedLate,
    /// A hold not under the offer last sent, or under one that no longer holds.
    Unoffered,
    /// Typed screen turns are switched off.
    Dormant,
    /// A typed turn with no words.
    Blank,
    /// A typed turn naming a lease a send already named.
    Stale,
    /// A typed turn naming a lease that lapsed before it came.
    Lapsed,
    /// A typed turn the user stopped before the brain named its run.
    Cancelled,
    /// A typed turn whose thread answers on another model than the offer's, or on none.
    OtherModel,
    /// A typed turn whose thread or sign-in couldn't be read.
    NotRead,
    /// A typed turn whose read or picture came, or a hold whose release came, while Delete
    /// everything was fenced.
    Erasing,
    /// A typed turn while a hold's capture may hold the worker's one frame.
    Busy,
    /// A typed turn whose capture or seal didn't end in a picture in time.
    Uncaptured,
    /// A typed turn whose display changed before the worker had its picture.
    DisplayChanged,
    /// A typed turn whose display is mirrored.
    Mirrored,
    /// A typed turn whose capture the system didn't permit.
    NotPermitted,
}

impl NoScreen {
    /// What the shell can say of a refused typed turn beyond that its screen wasn't included.
    fn reason(self) -> Option<ErrorKey> {
        match self {
            Self::DisplayChanged => Some(ErrorKey::ScreenDisplayChanged),
            Self::Mirrored => Some(ErrorKey::ScreenMirrored),
            Self::NotPermitted => Some(ErrorKey::ScreenNotPermitted),
            _ => None,
        }
    }

    /// What a screen hold's part closes as when its arm is refused or its release starts nothing.
    fn part(self) -> ScreenPart {
        match self {
            Self::Gate(ScreenOff::TurnedOff) => ScreenPart::Discarded,
            Self::Gate(ScreenOff::ModelCantSee) => ScreenPart::Closed(ScreenClass::ModelCantSee),
            _ => ScreenPart::Closed(ScreenClass::NotReady),
        }
    }
}

/// Which hold a recognition admitted: a screen hold's part follows the show-screen setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Voice,
    Screen,
}

#[derive(Debug, Default)]
struct Gate {
    active: AtomicU32,
    overflow: AtomicU32,
    wake: Notify,
}

pub(super) struct Packet(MicPcm);

impl std::fmt::Debug for Packet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        self.0.samples.zeroize();
    }
}

pub(super) struct Ingress {
    send: mpsc::Sender<Packet>,
    gate: Arc<Gate>,
}

impl Ingress {
    pub(super) fn push(&self, chunk: MicPcm) {
        #[cfg(all(windows, debug_assertions, feature = "test-support"))]
        if let Some(probe) = super::audio_fixture::probe() {
            probe.mic_received();
        }
        let packet = Packet(chunk);
        let gesture = packet.0.gesture.0;
        if gesture == 0 || self.gate.active.load(Ordering::SeqCst) != gesture {
            return;
        }
        if self.send.try_send(packet).is_err() {
            self.gate.overflow.store(gesture, Ordering::SeqCst);
            self.gate.wake.notify_one();
        }
    }
}

pub(super) struct Holds {
    high: u32,
    pending: Option<Hold>,
    debt: Option<HoldKey>,
    debt_peer: Option<ShellProcess>,
    /// A stop receipt this connection sent while its shell process couldn't be checked; the
    /// connection's tick checks it again, idle or not.
    unacked: Option<HoldKey>,
    peer: Option<ShellProcess>,
    gate: Arc<Gate>,
    send: mpsc::Sender<Packet>,
    receive: mpsc::Receiver<Packet>,
    /// The screen worker's client; 2c4 gives the brain one.
    screen: Option<Arc<HoldClient>>,
    /// Where a screen worker that starts after the brain was built hands over its client, as the
    /// Mac's does once its helpers' gate opens; none where the worker starts first.
    seated: Option<mpsc::Receiver<Arc<HoldClient>>>,
    /// Whether this platform captures a display for a screen hold; a client alone doesn't say so.
    display_capture: bool,
    /// The gate's state last sent on this connection, unstamped, with the sign-in it spoke for.
    screen_sent: Option<(ScreenHolds, Option<crate::context::ConnectionTag>)>,
    /// The revision of the last offer sent on this connection.
    notice: Option<NoticeRevision>,
    /// The model the shell last asked the offer to speak for on this connection; else the default.
    asked: Option<ScreenRecipient>,
    /// How long ago a shell's input stamp was taken; tests replace the clock.
    stamp_age: fn(u64) -> Option<Duration>,
    /// The worker grant's remaining budget, independently of the brain's wake timer.
    screen_time_left: fn(u64) -> Option<Duration>,
    /// Where each hold's screen task sends its answers.
    screen_events: mpsc::Sender<ScreenEvent>,
    screen_answers: mpsc::Receiver<ScreenEvent>,
    publication: Option<Publication>,
    /// Boxed: inline, it pushes the brain's futures past clippy's `large_futures` bound.
    typed: Box<typed::Typed>,
    /// The pair's attached image, which its data reader fills.
    uploads: attached::Shared,
    /// The one attached turn whose thread is being read; later turns wait behind it. Boxed, as
    /// `typed` is, to keep the brain's futures within clippy's `large_futures` bound.
    attached: Option<
        Box<(
            crate::coordinator::TypedKey,
            crate::coordinator::AttachedTurn,
        )>,
    >,
}

struct Hold {
    key: HoldKey,
    kind: Kind,
    thread: Option<ThreadId>,
    cancel: Arc<AtomicBool>,
    snapshot: Option<HoldSnapshot>,
    audio: Option<audio::Audio>,
    ask: Option<u64>,
    /// It records from before `ChatGPT`'s model list was read, so whatever the list says, only a
    /// cancel, its thread's delete or a change of sign-in ends it before its words are back.
    early: bool,
    released: bool,
    deadline: Instant,
    decode: Option<oneshot::Receiver<SttResult>>,
    terminal: Option<HoldStatus>,
    screen: ScreenPart,
    screen_recipient: Option<(ConnectionKind, ModelSlug)>,
    /// The offer revision an armed screen part was armed under; its release must carry it.
    armed_notice: Option<NoticeRevision>,
    /// The transcript, while it waits for a screen hold's picture or `ChatGPT`'s model list.
    words: Option<String>,
    /// The app named for its new task, which can come before its snapshot does.
    app: Option<AppName>,
}

impl Hold {
    fn matches_screen_recipient(&self, choice: Option<&ModelChoice>) -> bool {
        self.screen_recipient
            .as_ref()
            .zip(choice)
            .is_some_and(|((connection, model), choice)| {
                *connection == choice.connection && *model == choice.model
            })
    }
}

impl std::fmt::Debug for Holds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Holds")
            .field("pending", &self.pending)
            .field("debt", &self.debt)
            .finish_non_exhaustive()
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        debug_assert!(
            std::thread::panicking()
                || !(capturing(&self.screen) || matches!(self.screen, ScreenPart::Ready(_))),
            "a hold ended past both of its screen part's closers"
        );
    }
}

impl std::fmt::Debug for Hold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hold")
            .field("key", &self.key)
            .field("terminal", &self.terminal)
            .finish_non_exhaustive()
    }
}

impl Default for Holds {
    fn default() -> Self {
        let (send, receive) = mpsc::channel(8);
        let (screen_events, screen_answers) = mpsc::channel(8);
        Self {
            high: 0,
            pending: None,
            debt: None,
            debt_peer: None,
            unacked: None,
            peer: None,
            gate: Arc::default(),
            send,
            receive,
            screen: None,
            seated: None,
            display_capture: crate::platform::DISPLAY_CAPTURE,
            screen_sent: None,
            notice: None,
            asked: None,
            stamp_age: crate::platform::qpc_age,
            #[cfg(not(test))]
            screen_time_left: crate::platform::qpc_left,
            #[cfg(test)]
            screen_time_left: |_| Some(crate::screen::MAX_TTL),
            screen_events,
            screen_answers,
            publication: None,
            typed: Box::default(),
            uploads: attached::Shared::default(),
            attached: None,
        }
    }
}

impl Holds {
    /// What a handled hold control left: a pending hold, a debt, a screen part under way.
    #[cfg(test)]
    pub(super) fn left(&self) -> super::Seen {
        super::Seen::HoldsLeft {
            pending: self.pending.is_some(),
            debt: self.debt.is_some(),
            capturing: self
                .pending
                .as_ref()
                .is_some_and(|hold| !matches!(hold.screen, ScreenPart::None)),
        }
    }

    /// Whether this platform can capture a display and the screen worker started.
    pub(super) fn can_capture_display(&self) -> bool {
        self.display_capture && self.screen.is_some()
    }

    fn connected(&mut self, peer: ShellProcess) {
        self.retire_exited_peer();
        self.unacked = None;
        self.peer = Some(peer);
    }

    fn retire_exited_peer(&mut self) {
        if self
            .debt_peer
            .as_ref()
            .is_some_and(|peer| matches!(peer.exited(), Ok(true)))
        {
            self.debt = None;
            self.debt_peer = None;
        }
    }

    pub(super) fn ingress(&self) -> Ingress {
        Ingress {
            send: self.send.clone(),
            gate: Arc::clone(&self.gate),
        }
    }

    pub(super) fn invalidate(&mut self, status: HoldStatus) {
        if let Some(hold) = &mut self.pending {
            hold.cancel.store(true, Ordering::SeqCst);
            hold.terminal.get_or_insert(status);
        }
        self.close_screen();
        self.gate.active.store(0, Ordering::SeqCst);
    }

    pub(super) fn lost(&mut self) {
        self.publication = None;
        self.invalidate(HoldStatus::Cancelled);
        drop(self.take());
        self.typed_lost();
        self.uploads.lock().opened();
        self.attached = None;
    }

    fn take(&mut self) -> Option<Hold> {
        self.close_screen();
        self.gate.active.store(0, Ordering::SeqCst);
        while self.receive.try_recv().is_ok() {}
        self.pending.take()
    }

    pub(super) fn opened(&mut self) {
        self.high = 0;
        self.publication = None;
        self.screen_sent = None;
        self.notice = None;
        self.asked = None;
        self.typed.opened();
        self.uploads.lock().opened();
        self.attached = None;
    }

    /// The pair's attached image, for its data reader.
    pub(super) fn uploads(&self) -> attached::Shared {
        self.uploads.clone()
    }

    /// What wakes the core when an image upload opens.
    pub(super) fn upload_opened(&self) -> Arc<Notify> {
        self.uploads.lock().woken()
    }

    /// When the arriving image upload runs out of time.
    pub(super) fn upload_deadline(&self) -> Option<Instant> {
        self.uploads.lock().deadline()
    }

    /// Zeroes the arriving image upload once its time is up.
    pub(super) fn expire_upload(&mut self) {
        self.uploads.lock().expire(Instant::now());
    }

    /// Lets this brain take attached images, whatever `ATTACH_IMAGES` says.
    #[cfg(test)]
    pub(super) fn attach_images(&mut self) {
        self.uploads.lock().on = Some(true);
    }

    /// Makes this brain refuse attached images, as it does with `ATTACH_IMAGES` off.
    #[cfg(test)]
    pub(super) fn refuse_images(&mut self) {
        self.uploads.lock().on = Some(false);
    }

    /// Makes this brain refuse typed screen turns, as it does with `TYPED_SCREEN` off.
    #[cfg(test)]
    pub(super) fn refuse_typed_screens(&mut self) {
        self.typed.on = Some(false);
    }

    /// Whether a typed screen or attached turn waits for its read, so later turns wait behind it.
    pub(super) fn typed_waiting(&self) -> bool {
        self.typed.waiting() || self.attached.is_some()
    }

    /// None when the shell process could not be checked, so the receipt stays unacknowledged
    /// until its connection's tick checks it again.
    pub(super) fn stopped(&mut self, key: HoldKey) -> Option<bool> {
        let Some(debt) = self.debt.filter(|debt| debt.gesture == key.gesture) else {
            return Some(false);
        };
        if debt != key {
            let (Some(old), Some(current)) = (&self.debt_peer, &self.peer) else {
                return Some(false);
            };
            if !old.same_live_process(current).ok()? {
                return Some(false);
            }
        }
        self.debt = None;
        self.debt_peer = None;
        Some(true)
    }
}

impl Drop for Holds {
    fn drop(&mut self) {
        self.lost();
    }
}

pub(super) enum Event {
    Packet(Packet),
    Overflow(u32),
    Decoded(HoldKey, SttResult),
    Deadline,
    PublicationDue,
    Screen(ScreenEvent),
    /// A typed capture's answer, or `None` when a closer ended it and its refusal is due.
    Typed(Option<ScreenEvent>),
    /// The screen worker started late: its client.
    Seated(Arc<HoldClient>),
}

pub(super) async fn next(holds: &mut Holds) -> Event {
    if holds.typed.due() {
        return Event::Typed(None);
    }
    let voice_deadline = holds.pending.as_ref().map(|hold| hold.deadline);
    let publication_deadline = holds
        .publication_deadline()
        .filter(|publication| voice_deadline.is_none_or(|voice| *publication <= voice));
    let deadline = publication_deadline.or(voice_deadline);
    let key = holds.pending.as_ref().map(|hold| hold.key);
    let decode = holds.pending.as_mut().map(|hold| &mut hold.decode);
    tokio::select! {
        biased;
        () = super::sleep_until(deadline) => if publication_deadline.is_some() {
            Event::PublicationDue
        } else {
            Event::Deadline
        },
        () = holds.gate.wake.notified() => Event::Overflow(holds.gate.overflow.swap(0, Ordering::SeqCst)),
        Some(packet) = holds.receive.recv() => Event::Packet(packet),
        Some(event) = holds.screen_answers.recv() => match event.key {
            CaptureKey::Hold(_) => Event::Screen(event),
            CaptureKey::Typed(_) => Event::Typed(Some(event)),
        },
        Some(client) = async {
            match holds.seated.as_mut() {
                Some(seated) => seated.recv().await,
                None => std::future::pending().await,
            }
        } => Event::Seated(client),
        result = async {
            let Some(slot) = decode else { return std::future::pending().await };
            let Some(receive) = slot.as_mut() else { return std::future::pending().await };
            let result = receive.await.unwrap_or(SttResult::Failed(crate::speech::SpeechError::WorkerLost));
            // An answered receiver panics if polled again, and a screen hold's words keep it pending.
            *slot = None;
            result
        } => Event::Decoded(key.expect("a decode owns its hold key"), result),
    }
}

impl Brain {
    pub(crate) fn connected_shell(&mut self, peer: ShellProcess) {
        self.connected_shell_with(peer, ShellProcess::key_opener);
    }

    pub(crate) fn connected_shell_with(
        &mut self,
        peer: ShellProcess,
        admit: impl FnOnce(&ShellProcess) -> Option<super::key_intercept::KeyOpener>,
    ) {
        self.key_opener = if self.account.connections.replacement.local_recovery()
            && !kumochi_protocol::constants::SCOPED_GATE
        {
            admit(&peer)
        } else {
            None
        };
        self.holds.connected(peer);
    }

    /// Whether a stop receipt of this connection waits for its shell process to be checked again.
    pub(super) fn owes_stop(&self) -> bool {
        self.holds
            .unacked
            .is_some_and(|stop| stop.epoch == self.epoch)
    }

    /// Checks again a stop receipt whose shell process couldn't be checked when it came, and
    /// answers it once the check gives an answer, as its own arrival would have.
    pub(super) fn retry_stop(&mut self, link: &mut Link<'_, '_>) -> Result<(), Full> {
        let Some(stop) = self.holds.unacked.filter(|stop| stop.epoch == self.epoch) else {
            return Ok(());
        };
        if self.holds.stopped(stop).is_none() {
            return Ok(());
        }
        self.holds.unacked = None;
        link.control(&ControlToShell::VoiceHoldStopAccepted {
            gesture: stop.gesture,
        })
    }

    /// Gives screen holds the client of the brain's one screen worker.
    pub(crate) fn attach_screen(&mut self, client: Arc<HoldClient>) {
        self.holds.screen = Some(client);
    }

    /// The seat for a screen worker that starts after the brain was built. The client sent here
    /// is attached when the connection's loop next turns, and the shell hears the offer again.
    pub(crate) fn screen_seat(&mut self) -> mpsc::Sender<Arc<HoldClient>> {
        let (seat, seated) = mpsc::channel(1);
        self.holds.seated = Some(seated);
        seat
    }

    fn hold_status(key: HoldKey, status: HoldStatus, link: &mut Link<'_, '_>) -> Result<(), Full> {
        if let HoldStatus::Failed(reason) = status {
            tracing::warn!(stage = ?FailureStage::Status, ?reason, "held speech input failed");
        } else {
            tracing::debug!(stage = ?FailureStage::Status, reason = ?status, "held speech input boundary");
        }
        link.control(&ControlToShell::VoiceHoldStatus {
            gesture: key.gesture,
            status,
        })
    }

    pub(super) fn hold_end(
        &mut self,
        status: HoldStatus,
        link: &mut Link<'_, '_>,
    ) -> Result<(), Full> {
        self.holds.invalidate(status);
        let Some(hold) = self.holds.take() else {
            return Ok(());
        };
        Self::hold_status(hold.key, hold.terminal.unwrap_or(status), link)?;
        self.hold_publication_due(link)
    }

    pub(super) fn hold_fence(&mut self, input: &Input) {
        let Some(hold) = &self.holds.pending else {
            return;
        };
        let status = match input {
            Input::ShellLost => Some(HoldStatus::Cancelled),
            Input::Delete { thread, .. } | Input::ThreadOp(ThreadOp::SetModel { thread, .. })
                if hold.thread == Some(*thread) =>
            {
                Some(HoldStatus::Failed(HoldFailure::ChoiceChanged))
            }
            Input::Engines(kind, now)
                if match &hold.snapshot {
                    Some(snapshot) if hold.early => snapshot.sign_in_moves(*kind, now),
                    snapshot => {
                        self.coordinator
                            .hold_availability_changes(*kind, now, snapshot.as_ref())
                    }
                } =>
            {
                Some(HoldStatus::Failed(HoldFailure::ChoiceChanged))
            }
            _ => None,
        };
        if let Some(status) = status {
            self.holds.invalidate(status);
        }
    }

    /// Handles `input`, then cancels a pending hold if a turn took the owner since `owner`
    /// (even one later refused) or if the choice it was pinned to moved to another run. A run
    /// that merely ends, a deadline, a stall or a Stop leaves it pending, and `submit_hold`
    /// answers a pin that moved before it can start. Returns the effects, and whether the
    /// hold's answer couldn't be queued.
    pub(super) fn handle_held(
        &mut self,
        input: Input,
        owner: u64,
        link: &mut Link<'_, '_>,
    ) -> (Option<Vec<Effect>>, bool) {
        let direct = matches!(
            input,
            Input::Turn { .. }
                | Input::TypedPicture(_)
                | Input::ReplaceTask { .. }
                | Input::LocalTurn { .. }
                | Input::Repeat { .. }
                | Input::Ask { .. }
        );
        let handled = self.handle(input);
        let moved = self
            .holds
            .pending
            .as_ref()
            .is_some_and(|hold| self.coordinator.hold_pin_moved(hold.snapshot.as_ref()));
        let took_owner = direct && self.coordinator.owner_generation() != owner;
        let failed = (moved || took_owner) && self.hold_end(HoldStatus::Cancelled, link).is_err();
        (handled, failed)
    }

    /// Stops typed turns through `through`, with a shell or after it's gone: their captures and
    /// uploads close, and a run their picture started, which the shell didn't know yet, stops
    /// before a grant can take that picture. The stop's effects, to apply.
    pub(super) fn cancel_pictured(&mut self, through: u32) -> Option<Vec<Effect>> {
        self.holds.typed_control(None, Some(through));
        self.holds.uploads.lock().stop(through);
        let run = self.coordinator.typed_picture_run(self.epoch, through)?;
        self.handle(Input::Stop {
            run,
            revealed: Vec::new(),
        })
    }

    #[expect(clippy::too_many_lines, reason = "one bounded hold control router")]
    pub(super) fn hold_control(
        &mut self,
        message: &ControlToBrain,
        link: &mut Link<'_, '_>,
    ) -> Result<bool, Full> {
        let epoch = self.epoch;
        let key = |gesture| HoldKey { epoch, gesture };
        // The retired window hold, which no shell of this build sends: it goes on as voice, and
        // its lease ends.
        if let ControlToBrain::HoldRecognized {
            gesture,
            thread,
            selection,
            ..
        } = message
        {
            if self.admit_hold(key(*gesture), *thread, *selection, Kind::Voice, None, link)? {
                tracing::info!(hold = "voice", "hold taken");
            }
            link.control(&ControlToShell::CaptureFailed {
                capture_for: CaptureFor::Gesture(*gesture),
                reason: CaptureFailure::Unavailable,
            })?;
            return Ok(true);
        }
        match message {
            ControlToBrain::VoiceHoldRecognized {
                gesture,
                thread,
                selection,
            } => {
                if self.admit_hold(key(*gesture), *thread, *selection, Kind::Voice, None, link)? {
                    tracing::info!(hold = "voice", "hold taken");
                }
            }
            ControlToBrain::ScreenHoldRecognized {
                gesture,
                thread,
                selection,
                notice,
                ..
            } => {
                let held = key(*gesture);
                if self.admit_hold(held, *thread, *selection, Kind::Screen, None, link)? {
                    let screen = self.hold_arm(held, *notice);
                    tracing::info!(hold = "screen", ?screen, "hold taken");
                }
            }
            ControlToBrain::TaskHoldRecognized {
                gesture,
                thread,
                selection,
                working,
                screen,
            } => {
                let held = key(*gesture);
                let kind = if screen.is_some() {
                    Kind::Screen
                } else {
                    Kind::Voice
                };
                if self.admit_hold(held, *thread, *selection, kind, Some(*working), link)? {
                    if let Some((_, notice)) = screen.as_deref() {
                        let screen = self.hold_arm(held, *notice);
                        tracing::info!(hold = "screen", ?screen, "hold taken");
                    } else {
                        tracing::info!(hold = "voice", "hold taken");
                    }
                }
            }
            ControlToBrain::ScreenRelease { gesture, .. }
            | ControlToBrain::ScreenReleaseVisible { gesture, .. } => {
                self.screen_release(key(*gesture), message, link)?;
            }
            ControlToBrain::HoldApp { gesture, app } => {
                let held = self.holds.pending.as_mut();
                if let Some(hold) = held.filter(|hold| hold.key == key(*gesture)) {
                    hold.app = Some(app.clone());
                }
            }
            ControlToBrain::ScreenOfferFor(asked) => {
                self.holds.asked.clone_from(asked);
                self.send_screen_holds(OfferUpdate::Requested, link)?;
            }
            ControlToBrain::GestureCancel { gesture } => {
                self.holds.high = self.holds.high.max(gesture.0);
                let key = key(*gesture);
                if self
                    .holds
                    .pending
                    .as_ref()
                    .is_some_and(|hold| hold.key == key)
                {
                    self.hold_end(HoldStatus::Cancelled, link)?;
                }
                let effects = self.coordinator.cancel_hold(key);
                self.apply(effects, Some(link)).map_err(|_| Full)?;
            }
            ControlToBrain::KeyUp { gesture, .. }
            | ControlToBrain::VoiceHoldStopped { gesture } => {
                self.holds.high = self.holds.high.max(gesture.0);
                let key = key(*gesture);
                if matches!(message, ControlToBrain::VoiceHoldStopped { .. }) {
                    let Some(accepted) = self.holds.stopped(key) else {
                        self.holds.unacked = Some(key);
                        return Ok(true);
                    };
                    if self.holds.unacked == Some(key) {
                        self.holds.unacked = None;
                    }
                    link.control(&ControlToShell::VoiceHoldStopAccepted { gesture: *gesture })?;
                    if !accepted
                        && self
                            .holds
                            .pending
                            .as_ref()
                            .is_none_or(|hold| hold.key != key || hold.ask.is_some())
                    {
                        return Ok(true);
                    }
                }
                let Some(hold) = self.holds.pending.as_mut().filter(|hold| hold.key == key) else {
                    return Ok(true);
                };
                if Instant::now() >= hold.deadline {
                    self.hold_end(HoldStatus::Failed(HoldFailure::TimedOut), link)?;
                    return Ok(true);
                }
                let Some(audio) = &mut hold.audio else {
                    let status = if hold.ask.is_some() {
                        HoldStatus::Failed(HoldFailure::InvalidAudio)
                    } else {
                        HoldStatus::Cancelled
                    };
                    self.hold_end(status, link)?;
                    return Ok(true);
                };
                let result = if let ControlToBrain::KeyUp { chunks, .. } = message {
                    hold.released = true;
                    audio.end(*chunks)
                } else {
                    audio.stopped()
                };
                if let Err(failure) = result {
                    self.hold_end(HoldStatus::Failed(failure), link)?;
                } else {
                    if hold.released && self.holds.debt.is_none() {
                        hold.deadline = Instant::now() + self.config.shell_tuning().drain();
                    }
                    self.hold_decode(link)?;
                }
            }
            ControlToBrain::ExclusionLapsed { lease } => {
                if self.holds.lease_lapsed(*lease) {
                    self.hold_words_settled(link)?;
                    self.hold_publication_due(link)?;
                    return Ok(true);
                }
                self.holds.typed_control(Some(*lease), None);
                return Ok(false);
            }
            ControlToBrain::CancelPictured { through } => {
                if let Some(effects) = self.cancel_pictured(*through) {
                    self.apply(effects, Some(link)).map_err(|_| Full)?;
                }
                return Ok(false);
            }
            ControlToBrain::WithdrawAttached { turn } => {
                self.holds.uploads.lock().withdraw(*turn);
                return Ok(false);
            }
            ControlToBrain::Settings(op)
                if link.registration.is_some() && op.changes_hold_consent() =>
            {
                self.hold_end(HoldStatus::Failed(HoldFailure::ChoiceChanged), link)?;
                return Ok(false);
            }
            ControlToBrain::AccountOp(op) if !op.changes_hold_route() => return Ok(false),
            ControlToBrain::Connection(op) if !op.changes_hold_route() => return Ok(false),
            ControlToBrain::Settings(SettingsOp::SetDefaultModel(_))
            | ControlToBrain::AccountOp(_)
            | ControlToBrain::Connection(_) => {
                self.hold_end(HoldStatus::Failed(HoldFailure::ChoiceChanged), link)?;
                let effects = self.coordinator.cancel_current_hold();
                self.apply(effects, Some(link)).map_err(|_| Full)?;
                return Ok(false);
            }
            ControlToBrain::Settings(
                SettingsOp::RemoveVoice(kumochi_protocol::voice::VoicePart::SpeechInput)
                | SettingsOp::SetHoldToTalk(false),
            ) => {
                self.hold_end(HoldStatus::Failed(HoldFailure::NotLoaded), link)?;
                return Ok(false);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Admits the hold `key` as the pending one, or answers why not. True when it's admitted.
    fn admit_hold(
        &mut self,
        key: HoldKey,
        thread: Option<ThreadId>,
        selection: u64,
        kind: Kind,
        working: Option<WorkingTask>,
        link: &mut Link<'_, '_>,
    ) -> Result<bool, Full> {
        if key.gesture.0 <= self.holds.high {
            tracing::debug!(stage = ?FailureStage::Admission, reason = ?Refusal::StaleGesture, "held speech input refused");
            return Ok(false);
        }
        self.holds.high = key.gesture.0;
        if self.coordinator.owner_admitting() {
            Self::hold_status(key, HoldStatus::Failed(HoldFailure::Busy), link)?;
            return Ok(false);
        }
        if !self.hold_pair_supported(link) || self.coordinator.replacement_for(thread) != working {
            Self::hold_status(key, HoldStatus::Failed(HoldFailure::ChoiceChanged), link)?;
            return Ok(false);
        }
        if !self.hold_to_talk_enabled() {
            Self::hold_status(key, HoldStatus::Failed(HoldFailure::NotLoaded), link)?;
            return Ok(false);
        }
        self.holds.retire_exited_peer();
        if self.holds.debt.is_some_and(|debt| debt.epoch != self.epoch) {
            tracing::warn!(stage = ?FailureStage::ReleaseDebt, reason = ?HoldFailure::Unavailable, "held speech input failed");
            Self::hold_status(key, HoldStatus::Failed(HoldFailure::Unavailable), link)?;
            return Ok(false);
        }
        if self.holds.pending.is_some() || self.holds.debt.is_some() || self.changing_model() {
            Self::hold_status(key, HoldStatus::Failed(HoldFailure::Busy), link)?;
            return Ok(false);
        }
        let (state, _) = self.hold_voice();
        if !matches!(state, PartState::Ready | PartState::Loading) {
            tracing::warn!(stage = ?FailureStage::VoiceAvailability, reason = ?state, "held speech input failed");
            let failure = if state == PartState::Unavailable {
                HoldFailure::Unavailable
            } else {
                HoldFailure::NotLoaded
            };
            Self::hold_status(key, HoldStatus::Failed(failure), link)?;
            return Ok(false);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let prepared = self.coordinator.prepare_hold(
            key,
            thread,
            selection,
            self.snapshot(Origin::Kumo),
            Arc::clone(&cancel),
        );
        let op = match prepared {
            Ok(op) => op,
            Err(failure) => {
                Self::hold_status(key, HoldStatus::Failed(failure), link)?;
                return Ok(false);
            }
        };
        self.holds.pending = Some(Hold {
            key,
            kind,
            thread,
            cancel,
            snapshot: None,
            audio: None,
            ask: None,
            early: false,
            released: false,
            deadline: Instant::now() + crate::recall::control::READ_TIME,
            decode: None,
            terminal: None,
            screen: ScreenPart::None,
            screen_recipient: None,
            armed_notice: None,
            words: None,
            app: None,
        });
        if state == PartState::Loading {
            Self::hold_status(key, HoldStatus::Loading, link)?;
        }
        self.apply(vec![Effect::Store(op)], Some(link))
            .map_err(|_| Full)?;
        Ok(true)
    }

    pub(super) fn hold_prepared(
        &mut self,
        key: HoldKey,
        result: Result<HoldSnapshot, ()>,
        link: &mut Link<'_, '_>,
    ) -> Result<(), Full> {
        let Some(hold) = self.holds.pending.as_mut().filter(|hold| hold.key == key) else {
            tracing::debug!(stage = ?FailureStage::Preparation, reason = ?Refusal::StaleCompletion, "held speech input refused");
            return Ok(());
        };
        if Instant::now() >= hold.deadline {
            return self.hold_end(HoldStatus::Failed(HoldFailure::TimedOut), link);
        }
        match result {
            Ok(snapshot) if !hold.cancel.load(Ordering::SeqCst) => hold.snapshot = Some(snapshot),
            _ => {
                tracing::debug!(stage = ?FailureStage::Preparation, reason = ?Refusal::ReadOrCancellation, "held speech input refused");
                return self.hold_end(HoldStatus::Failed(HoldFailure::ChoiceChanged), link);
            }
        }
        hold.deadline = Instant::now() + crate::speech::DEADLINES.load;
        let choice = hold
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.defaults.choice.clone());
        // Armed for the offer's model; release and hand-over refuse any other too (defence in depth).
        let other_model = matches!(hold.screen, ScreenPart::Armed)
            && !hold.matches_screen_recipient(choice.as_ref());
        let gate = self.display_gate(
            choice
                .as_ref()
                .map(|choice| (choice.connection, &choice.model)),
        );
        // A hold that began as voice has no part to close, so only a model that can't see leaves it one.
        match gate.for_hold() {
            Ok(_) if other_model => {
                self.holds.close_screen_as(Some(ScreenClass::NotReady));
            }
            Ok(_) => {}
            // Switched off by the user, so the hold goes on as voice with no line.
            Err(ScreenOff::TurnedOff) => self.holds.close_screen_as(None),
            Err(ScreenOff::ModelCantSee) => self.holds.model_cant_see(),
            Err(ScreenOff::NotReady | ScreenOff::Unsupported) => {
                self.holds.close_screen_as(Some(ScreenClass::NotReady));
            }
        }
        self.hold_voice_changed(link)
    }

    pub(super) fn hold_voice_changed(&mut self, link: &mut Link<'_, '_>) -> Result<(), Full> {
        let Some(hold) = &self.holds.pending else {
            return Ok(());
        };
        if hold.cancel.load(Ordering::SeqCst) {
            return self.hold_end(HoldStatus::Failed(HoldFailure::ChoiceChanged), link);
        }
        // Its words are in, so the voice part no longer matters; the run's admission still does.
        if hold.words.is_some() {
            return self.hold_words_settled(link);
        }
        if Instant::now() >= hold.deadline {
            return self.hold_end(HoldStatus::Failed(HoldFailure::TimedOut), link);
        }
        if let Some(snapshot) = &hold.snapshot
            && !(self.coordinator.keeps_hold(snapshot)
                || hold.early && self.coordinator.stands(snapshot))
        {
            let choice = snapshot.defaults.choice.as_ref();
            let local = snapshot.kind() == ConnectionKind::LocalChat;
            let saved = local && choice.map(|choice| &choice.model) == self.local.slug.as_ref();
            let failure = match self.coordinator.availability_of(ConnectionKind::LocalChat) {
                _ if !local && snapshot.arrived.is_empty() => HoldFailure::NoConnection,
                _ if !local => HoldFailure::ChoiceChanged,
                _ if !saved => HoldFailure::LocalUnavailable,
                Availability::Finding => HoldFailure::LocalNotAnswering,
                Availability::Unavailable(reason)
                    if reason.key() == ErrorKey::LocalNotAnswering =>
                {
                    HoldFailure::LocalNotAnswering
                }
                Availability::Unavailable(_) => HoldFailure::LocalUnavailable,
                Availability::Ready(_) => HoldFailure::ChoiceChanged,
            };
            self.hold_end(HoldStatus::Failed(failure), link)?;
            return if saved {
                self.look_for_server(link)
            } else {
                Ok(())
            };
        }
        let (state, stt) = self.hold_voice();
        if state == PartState::Loading && hold.ask.is_none() {
            return Ok(());
        }
        if state != PartState::Ready {
            tracing::warn!(stage = ?FailureStage::VoiceAvailability, reason = ?state, "held speech input failed");
            let failure = if state == PartState::Unavailable {
                HoldFailure::Unavailable
            } else {
                HoldFailure::NotLoaded
            };
            return self.hold_end(HoldStatus::Failed(failure), link);
        }
        if let Some(ask) = hold.ask {
            if stt.is_none_or(|stt| !stt.current_use(ask)) {
                return self.hold_end(HoldStatus::Failed(HoldFailure::NotLoaded), link);
            }
            return Ok(());
        }
        if hold.snapshot.is_none() {
            return Ok(());
        }
        if !self.admits_turn(link) {
            return self.hold_end(HoldStatus::Failed(HoldFailure::Busy), link);
        }
        let admitted = stt
            .ok_or(HoldFailure::NotLoaded)
            .and_then(SttHandle::admit_use);
        let (ask, admitted_at) = match admitted {
            Ok(admitted) => admitted,
            Err(failure) => return self.hold_end(HoldStatus::Failed(failure), link),
        };
        self.hold_admitted(ask, admitted_at, link)
    }

    fn hold_admitted(
        &mut self,
        ask: u64,
        admitted_at: Instant,
        link: &mut Link<'_, '_>,
    ) -> Result<(), Full> {
        let deadline = admitted_at
            + self.config.shell_tuning().start()
            + Duration::from_millis(u64::from(MAX_HOLD_CHUNKS) * 20);
        #[cfg(draw_replay)]
        let audio = if self.marks {
            audio::Audio::heard()
        } else {
            audio::Audio::new()
        };
        #[cfg(not(draw_replay))]
        let audio = audio::Audio::new();
        if Instant::now() >= deadline {
            return self.hold_end(HoldStatus::Failed(HoldFailure::TimedOut), link);
        }
        let hold = self.holds.pending.as_mut().expect("pending admission");
        hold.ask = Some(ask);
        hold.early =
            (hold.snapshot.as_ref()).is_some_and(|hold| !self.coordinator.admits_hold(hold));
        hold.audio = Some(audio);
        hold.deadline = deadline;
        self.holds.debt = Some(hold.key);
        self.holds.debt_peer = self.holds.peer.clone();
        self.holds.gate.overflow.store(0, Ordering::SeqCst);
        self.holds
            .gate
            .active
            .store(hold.key.gesture.0, Ordering::SeqCst);
        Self::hold_status(hold.key, HoldStatus::Admitted, link)
    }

    fn hold_decode(&mut self, link: &mut Link<'_, '_>) -> Result<(), Full> {
        let Some(hold) = &mut self.holds.pending else {
            return Ok(());
        };
        #[cfg(test)]
        if hold.audio.as_ref().is_some_and(audio::Audio::has_samples) {
            self.observer.send(super::Seen::HoldPcmBuffered).ok();
        }
        if self.holds.gate.overflow.load(Ordering::SeqCst) == hold.key.gesture.0 {
            return self.hold_end(HoldStatus::Failed(HoldFailure::InvalidAudio), link);
        }
        if !self.holds.receive.is_empty() {
            return Ok(());
        }
        if hold.decode.is_some() {
            return Ok(());
        }
        let Some(samples) = hold.audio.as_mut().and_then(audio::Audio::take) else {
            return Ok(());
        };
        hold.audio = None;
        if samples.is_empty() {
            return self.hold_end(HoldStatus::Empty, link);
        }
        let audio = Duration::from_millis(
            u64::try_from(samples.len()).expect("bounded PCM") * 1000 / u64::from(audio::RATE),
        );
        hold.deadline = Instant::now()
            + crate::speech::DEADLINES.decode
            + audio * crate::speech::DEADLINES.decode_per_mille / 1000;
        let (reply, receive) = oneshot::channel();
        let ask = hold.ask.expect("admitted audio");
        let key = hold.key;
        let decode = Decode {
            rate: audio::RATE,
            samples,
            reply,
        };
        if let Err(failure) = self.hold_transcribe(ask, decode) {
            return self.hold_end(HoldStatus::Failed(failure), link);
        }
        self.holds.pending.as_mut().expect("pending decode").decode = Some(receive);
        Self::hold_status(key, HoldStatus::Transcribing, link)
    }

    /// Hands the hold's audio to the speech model. The screen marks replay answers with its fixed
    /// words instead, whatever was said, so an unattended lane's hold with no words still starts
    /// a run.
    fn hold_transcribe(&self, ask: u64, decode: Decode) -> Result<(), HoldFailure> {
        #[cfg(draw_replay)]
        if self.marks {
            let words = crate::engines::responses::replay::MARKS_WORDS.to_owned();
            decode.answer(SttResult::Text(words));
            return Ok(());
        }
        if let Some(stt) = self.hold_voice().1 {
            stt.decode_for(ask, decode)
        } else {
            decode.discard();
            Err(HoldFailure::NotLoaded)
        }
    }

    pub(super) fn hold_event(&mut self, event: Event, link: &mut Link<'_, '_>) -> Result<(), Full> {
        if let Event::Decoded(key, _) = &event
            && self
                .holds
                .pending
                .as_ref()
                .is_none_or(|hold| hold.key != *key)
        {
            tracing::debug!(stage = ?FailureStage::Decode, reason = ?Refusal::StaleCompletion, "held speech input refused");
            return Ok(());
        }
        // A screen answer can settle its publication after the voice hold has ended, and the
        // worker's seat is the brain's, whatever a hold does.
        if !matches!(
            event,
            Event::Screen(_) | Event::PublicationDue | Event::Seated(_)
        ) && let Some(hold) = self.holds.pending.as_mut()
        {
            if hold.cancel.load(Ordering::SeqCst) {
                return self.hold_end(HoldStatus::Failed(HoldFailure::ChoiceChanged), link);
            }
            if Instant::now() >= hold.deadline {
                return if let Some(text) = hold.words.take() {
                    self.hold_submit(text, link)
                } else {
                    self.hold_end(HoldStatus::Failed(HoldFailure::TimedOut), link)
                };
            }
        }
        match event {
            Event::Seated(client) => {
                self.holds.screen = Some(client);
                self.holds.seated = None;
                self.screen_holds_changed(link)
            }
            Event::Deadline => self.hold_end(HoldStatus::Failed(HoldFailure::TimedOut), link),
            Event::Overflow(gesture) => {
                if self
                    .holds
                    .pending
                    .as_ref()
                    .is_some_and(|hold| hold.key.gesture.0 == gesture)
                {
                    self.hold_end(HoldStatus::Failed(HoldFailure::InvalidAudio), link)?;
                }
                Ok(())
            }
            Event::Packet(packet) => {
                let Some(hold) = self
                    .holds
                    .pending
                    .as_mut()
                    .filter(|hold| hold.key.gesture == packet.0.gesture)
                else {
                    return Ok(());
                };
                let Some(audio) = &mut hold.audio else {
                    return self.hold_end(HoldStatus::Failed(HoldFailure::InvalidAudio), link);
                };
                if let Err(failure) = audio.push(&packet.0) {
                    return self.hold_end(HoldStatus::Failed(failure), link);
                }
                self.hold_decode(link)
            }
            Event::Decoded(_, SttResult::Text(text)) => {
                if text.trim().is_empty() {
                    return self.hold_end(HoldStatus::Empty, link);
                }
                // The shell keeps a copy until the turn is stored; longer words aren't kept.
                if text.len() <= MAX_TRANSCRIPT_BYTES
                    && let Some(hold) = &self.holds.pending
                {
                    link.data(&DataToShell::HoldWords {
                        gesture: hold.key.gesture,
                        words: text.as_str().into(),
                    })?;
                }
                self.hold_transcribed(text, link)
            }
            Event::Decoded(_, SttResult::NotLoaded | SttResult::Stale) => {
                self.hold_end(HoldStatus::Failed(HoldFailure::NotLoaded), link)
            }
            Event::Decoded(_, SttResult::Failed(reason)) => {
                tracing::warn!(stage = ?FailureStage::Decode, ?reason, "held speech input failed");
                self.hold_end(HoldStatus::Failed(HoldFailure::DecodeFailed), link)
            }
            Event::Screen(event) => self.hold_screen_event(event, link),
            Event::PublicationDue => {
                self.hold_publication_due(link)?;
                self.hold_words_settled(link)
            }
            // The loop hands a typed capture's events to `typed_event`.
            Event::Typed(_) => Ok(()),
        }
    }

    /// Submits the pending hold's words, or keeps them: for the picture a screen hold is still
    /// capturing, until the ticket's deadline, or for `ChatGPT`'s model list.
    fn hold_transcribed(&mut self, text: String, link: &mut Link<'_, '_>) -> Result<(), Full> {
        let list = (self.hold_awaits_list())
            .then(|| Instant::now() + self.coordinator.tuning.finding_wait);
        if let Some(hold) = self.holds.pending.as_mut()
            && let Some(until) = match hold.screen {
                ScreenPart::Capturing { until, .. } => Some(until),
                _ => list,
            }
        {
            hold.deadline = until;
            hold.words = Some(text);
            #[cfg(test)]
            self.observer.send(super::Seen::WordsWaiting).ok();
            return Ok(());
        }
        self.hold_submit(text, link)
    }

    /// `ChatGPT`'s model list is still being read, and the pending hold can't answer before it.
    fn hold_awaits_list(&self) -> bool {
        self.account.catalog_read_pending()
            && (self.holds.pending.as_ref())
                .and_then(|hold| hold.snapshot.as_ref())
                .is_some_and(|snapshot| {
                    self.coordinator.keeps_hold(snapshot) && !self.coordinator.admits_hold(snapshot)
                })
    }

    /// Hands the pending hold's transcript and screen to its run.
    fn hold_submit(&mut self, text: String, link: &mut Link<'_, '_>) -> Result<(), Full> {
        if !self.hold_pair_supported(link) {
            return self.hold_end(HoldStatus::Failed(HoldFailure::ChoiceChanged), link);
        }
        // shortcut: busy transfer discards the hold; retain its bounded cancellable owner until admission opens when queued voice is needed.
        if !self.admits_turn(link) {
            return self.hold_end(HoldStatus::Failed(HoldFailure::Busy), link);
        }
        let screen = self.holds.submit_screen();
        let Some(mut hold) = self.holds.take() else {
            return Ok(());
        };
        let mut snapshot = hold.snapshot.take().expect("decode has a pinned snapshot");
        snapshot.app = hold.app.take();
        if let Ok(effects) = self.coordinator.submit_hold(snapshot, text.into(), screen) {
            self.apply(effects, Some(link)).map_err(|_| Full)
        } else {
            let failure = if self.coordinator.owner_admitting() {
                HoldFailure::Busy
            } else {
                HoldFailure::ChoiceChanged
            };
            Self::hold_status(hold.key, HoldStatus::Failed(failure), link)
        }
    }

    /// The user turned showing the screen off: a pending screen hold goes on as voice with no
    /// line, and every run's screen picture is withdrawn.
    pub(super) fn show_screen_off(
        &mut self,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), super::Ended> {
        if self
            .holds
            .pending
            .as_ref()
            .is_some_and(|hold| hold.kind == Kind::Screen)
        {
            self.holds.close_screen_as(None);
        }
        self.holds
            .close_typed(NoScreen::Gate(ScreenOff::TurnedOff), |_| true);
        if let Some(effects) = self.handle(Input::ShowScreenOff) {
            self.apply(effects, link)?;
        }
        Ok(())
    }

    /// Claude Code's generation moved: every picture held for it that wasn't granted is lost, so
    /// the pending hold's closes and the current run's never goes. Text goes on.
    pub(super) fn claude_generation_moved(&mut self) {
        if !self.claude.take_picture_loss() {
            return;
        }
        if self.holds.pending.as_ref().is_some_and(|hold| {
            !matches!(
                hold.screen,
                ScreenPart::None | ScreenPart::Closed(_) | ScreenPart::Discarded
            ) && hold
                .screen_recipient
                .as_ref()
                .is_some_and(|(kind, _)| *kind == ConnectionKind::ClaudeCode)
        }) {
            self.holds.close_screen_as(Some(ScreenClass::ModelCantSee));
        }
        self.holds
            .close_typed(NoScreen::Gate(ScreenOff::ModelCantSee), |capture| {
                capture.recipient().route.kind == ConnectionKind::ClaudeCode
            });
        self.coordinator
            .lose_pictures(Some(ConnectionKind::ClaudeCode));
        if self.holds.screen_sent.as_ref().is_some_and(|(state, _)| {
            state
                .for_typed()
                .is_ok_and(|offer| offer.connection == ConnectionKind::ClaudeCode)
        }) {
            self.holds.screen_sent = None;
        }
    }

    /// Sends the gate's state for the model asked about, else the default, once per connection,
    /// then whenever it changes. It speaks for the screen's picture at release.
    pub(super) fn screen_holds_changed(&mut self, link: &mut Link<'_, '_>) -> Result<(), Full> {
        self.send_screen_holds(OfferUpdate::Changed, link)
    }

    /// A requested offer is sent even when nothing changed.
    fn send_screen_holds(
        &mut self,
        update: OfferUpdate,
        link: &mut Link<'_, '_>,
    ) -> Result<(), Full> {
        // A pending hold's picture closes once its own recipient stops taking pictures, so the
        // same capture can't regain permission if the fact comes back; the voice turn goes on.
        if self.holds.pending.as_ref().is_some_and(|hold| {
            !matches!(
                hold.screen,
                ScreenPart::None | ScreenPart::Closed(_) | ScreenPart::Discarded
            ) && hold
                .screen_recipient
                .as_ref()
                .is_some_and(|(kind, model)| !self.coordinator.takes_pictures(*kind, model))
        }) {
            self.holds.close_screen_as(Some(ScreenClass::ModelCantSee));
        }
        let coordinator = &self.coordinator;
        self.holds
            .close_typed(NoScreen::Gate(ScreenOff::ModelCantSee), |capture| {
                let recipient = capture.recipient();
                !coordinator.takes_pictures(recipient.route.kind, &recipient.model)
            });
        let (state, tag) = self.offered();
        // What an offer authorizes: its model, and whether holds may use it too.
        let offer = |state: &ScreenHolds| {
            let offer = state.for_typed().ok()?;
            let holds = state.for_hold().is_ok();
            Some((offer.connection, offer.slug.clone(), holds))
        };
        let sent = self.holds.screen_sent.as_ref();
        if matches!(update, OfferUpdate::Changed)
            && sent.is_some_and(|sent| sent.0 == state && sent.1 == tag)
        {
            return Ok(());
        }
        // Only a change in what the offer authorizes counts the revision up; a new label doesn't.
        let same = sent.is_some_and(|sent| sent.1 == tag && offer(&sent.0) == offer(&state));
        let notice = match self.holds.notice {
            Some(notice) if same => notice,
            last => last.map_or(NoticeRevision::FIRST, NoticeRevision::next),
        };
        self.holds.notice = Some(notice);
        let mut stamped = state.clone();
        if let ScreenHolds::On { revision, .. } | ScreenHolds::TypedOnly { revision, .. } =
            &mut stamped
        {
            *revision = notice;
        }
        link.control(&match update {
            OfferUpdate::Changed => ControlToShell::ScreenHolds(stamped),
            OfferUpdate::Requested => ControlToShell::ScreenOfferAnswered(stamped),
        })?;
        self.holds.screen_sent = Some((state, tag));
        Ok(())
    }

    /// The offer for the model asked about, else the default, now, and the sign-in of its route.
    fn offered(&self) -> (ScreenHolds, Option<crate::context::ConnectionTag>) {
        let default = self.default_choice().display().ok().flatten();
        let recipient = match &self.holds.asked {
            Some(asked) => Some((asked.connection, &asked.slug)),
            None => default
                .as_ref()
                .map(|choice| (choice.connection, &choice.model)),
        };
        let state = self.display_gate(recipient);
        let tag = recipient.and_then(|(connection, _)| {
            match self.coordinator.availability_of(connection) {
                crate::coordinator::Availability::Ready(ready) => Some(ready.connection),
                _ => None,
            }
        });
        (state, tag)
    }

    /// The model `notice`, the offer a hold's first input was seen under, named: only while it is
    /// the `On` last sent and still says what the brain would send now. None, an older revision or
    /// a moved authority never is, though the offer may look the same again.
    pub(super) fn offer_named(
        &self,
        notice: Option<NoticeRevision>,
    ) -> Option<(ConnectionKind, &ModelSlug)> {
        let offer = self.offer_standing(notice)?.for_hold().ok()?;
        Some((offer.connection, offer.slug))
    }

    /// The state last sent, while `notice` names it and it still says what the brain would send
    /// now.
    fn offer_standing(&self, notice: Option<NoticeRevision>) -> Option<&ScreenHolds> {
        let sent = self.holds.screen_sent.as_ref().filter(|sent| {
            notice.is_some() && notice == self.holds.notice && **sent == self.offered()
        })?;
        Some(&sent.0)
    }

    /// Takes a screen task's answer. The capture's end, either way, releases the shell's
    /// exclusion lease for that hold on this connection, and words waiting for its picture go on.
    fn hold_screen_event(
        &mut self,
        event: ScreenEvent,
        link: &mut Link<'_, '_>,
    ) -> Result<(), Full> {
        let current_epoch = event.key.epoch() == self.epoch;
        let unsupported = matches!(event.outcome, Outcome::Unsupported);
        // Only ever cleared, so nothing later in the session offers screen holds again.
        if unsupported {
            self.holds.display_capture = false;
        }
        let (accepted, terminal) = self.holds.screen_answer(event);
        #[cfg(not(test))]
        let _ = accepted;
        #[cfg(test)]
        if matches!(accepted, screen::ScreenAcceptance::Sealed) {
            self.observer.send(super::Seen::PictureSealed).ok();
        }
        if current_epoch && let Some(message) = terminal {
            link.control(&message)?;
        }
        if unsupported {
            self.screen_holds_changed(link)?;
        }
        self.hold_words_settled(link)
    }

    fn hold_publication_due(&mut self, link: &mut Link<'_, '_>) -> Result<(), Full> {
        if let Some(message) = self.holds.publication_due() {
            link.control(&message)?;
        }
        Ok(())
    }

    /// Words that wait for nothing any more go on: their picture is settled, and so is the list.
    fn hold_words_settled(&mut self, link: &mut Link<'_, '_>) -> Result<(), Full> {
        if self.hold_awaits_list() {
            return Ok(());
        }
        let waited = self
            .holds
            .pending
            .as_mut()
            .filter(|hold| !capturing(&hold.screen))
            .and_then(|hold| {
                let cancelled = hold.cancel.load(Ordering::SeqCst);
                hold.words.take().map(|text| (text, cancelled))
            });
        match waited {
            None => Ok(()),
            Some((_, true)) => self.hold_end(HoldStatus::Failed(HoldFailure::ChoiceChanged), link),
            Some((text, false)) => self.hold_submit(text, link),
        }
    }
}
