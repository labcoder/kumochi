//! Recognition-time admission data; the runtime alone owns the pending hold.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use kumochi_protocol::message::{
    AppName, ConnectionKind, Content, ControlToShell, GestureId, HeldScreen, HoldFailure,
    ModelChoice, ModelSlug, RunOrigin, ScreenClass, ThreadId, WorkingTask,
};

use super::availability::{Arrived, Ready};
use super::{Coordinator, Effect, Input, StoreOp, admission};
use crate::context::{Origin, RunSnapshot, Screen};
use crate::recall::control::{Control, READ_TIME};
use crate::store::{Generation, UnsentScreen};

/// A gesture is unique only within its shell connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoldKey {
    pub(crate) epoch: u64,
    pub(crate) gesture: GestureId,
}

/// A typed turn, unique within its shell connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypedKey {
    pub(crate) epoch: u64,
    pub(crate) turn: u32,
}

/// What a screen capture is for: a hold's gesture or a typed turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureKey {
    /// A screen hold's.
    Hold(HoldKey),
    /// A typed screen turn's.
    Typed(TypedKey),
}

impl CaptureKey {
    pub(crate) fn epoch(self) -> u64 {
        match self {
            Self::Hold(key) => key.epoch,
            Self::Typed(key) => key.epoch,
        }
    }

    /// The input the shell's exclusion lease covers.
    pub(crate) fn capture_for(self) -> kumochi_protocol::message::CaptureFor {
        match self {
            Self::Hold(key) => kumochi_protocol::message::CaptureFor::Gesture(key.gesture),
            Self::Typed(key) => kumochi_protocol::message::CaptureFor::Turn(key.turn),
        }
    }
}

/// Where a run's picture came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PictureOrigin {
    /// A screen hold's, attached automatically.
    Hold(HoldKey),
    /// A typed turn's, which the user chose to include.
    Typed(TypedKey),
    /// A typed turn's file, which the user attached.
    Attached(TypedKey),
}

/// A run's picture with where it came from and the one recipient it may go to, frozen at
/// admission, so no picture exists without either.
#[derive(Debug)]
pub(super) struct RunScreen {
    pub(super) screen: Screen,
    pub(super) origin: PictureOrigin,
    /// The route it may go on, which names the account.
    pub(super) route: crate::context::Route,
    /// The model it may go to. Only a trusted fixture route admits a hold with none, and a
    /// request with no model never carries a picture.
    pub(super) model: Option<ModelSlug>,
    /// The shell was told what the turn carried, which happens once: an image once a granted send
    /// carrying it may have written it, anything else at the run's first request. A granted send
    /// holds it told until it settles.
    pub(super) told: bool,
}

impl RunScreen {
    /// Whether a request on `route` for `choice` goes to the recipient frozen with the picture,
    /// the account included. A hold's always does: its route and model come from what it froze.
    pub(super) fn goes_to(
        &self,
        route: crate::context::Route,
        choice: Option<&ModelChoice>,
    ) -> bool {
        self.route == route && choice.map(|choice| &choice.model) == self.model.as_ref()
    }
}

#[cfg(test)]
impl super::Run {
    /// Puts `screen` on the run as typed turn 1's picture, which a granted send already carried
    /// to `model` on the run's route.
    pub(super) fn sent_screen(&mut self, model: &str, screen: Screen) {
        let recipient = crate::context::PictureRecipient {
            route: self.route.expect("the run has a route"),
            model: ModelSlug::new(model).expect("a slug"),
        };
        let picked = super::Picked::of(&screen);
        let mut screen =
            RunScreen::picked(TypedKey { epoch: 0, turn: 1 }, picked, screen, recipient);
        screen.told = true;
        self.screen = Some(screen);
    }

    /// Replaces the run's picture with `screen`, keeping where it came from and its recipient.
    pub(super) fn put_screen(&mut self, screen: Screen) {
        self.screen.as_mut().expect("the run has a picture").screen = screen;
    }

    pub(super) fn screen_mut(&mut self) -> Option<&mut Screen> {
        self.screen.as_mut().map(|screen| &mut screen.screen)
    }
}

/// One recognition-time read, ordered after previously accepted store writes.
#[derive(Clone, Debug)]
pub struct HoldRead {
    pub(crate) control: Control,
    pub(crate) snapshot: HoldSnapshot,
}

impl PartialEq for HoldRead {
    fn eq(&self, other: &Self) -> bool {
        self.snapshot == other.snapshot
    }
}
impl Eq for HoldRead {}

/// Pinned admission data, without audio or recognized words. Equality excludes cancellation.
#[derive(Clone)]
pub struct HoldSnapshot {
    pub(crate) key: HoldKey,
    pub(crate) thread: Option<ThreadId>,
    working: Option<WorkingTask>,
    pub(crate) selection: u64,
    pub(crate) generation: Option<Generation>,
    pub(crate) defaults: RunSnapshot,
    /// The sign-in each kind had ready when the hold began; the hold answers on its choice's.
    pub(crate) arrived: Arrived,
    pub(crate) cancel: Arc<AtomicBool>,
    /// The app named for the hold's new task as its keys came up.
    pub(crate) app: Option<AppName>,
}

impl HoldSnapshot {
    /// The kind the hold answers on: its choice's, else `ChatGPT`'s.
    pub(crate) fn kind(&self) -> ConnectionKind {
        self.defaults
            .choice
            .as_ref()
            .map_or(ConnectionKind::ChatGpt, |choice| choice.connection)
    }
}

impl fmt::Debug for HoldSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HoldSnapshot")
            .field("key", &self.key)
            .field("thread", &self.thread)
            .field("working", &self.working)
            .field("selection", &self.selection)
            .field("generation", &self.generation)
            .field("connection", &self.defaults.connection)
            .field("arrived", &self.arrived)
            .finish_non_exhaustive()
    }
}

impl PartialEq for HoldSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.thread == other.thread
            && self.working == other.working
            && self.selection == other.selection
            && self.generation == other.generation
            && self.defaults == other.defaults
            && self.arrived == other.arrived
            && self.app == other.app
    }
}
impl Eq for HoldSnapshot {}

impl super::Run {
    /// At the run's first request: tells the shell once what its hold's screen carried, unless it
    /// carried an image, which waits for the grant since none of it leaves before that.
    pub(super) fn tell_screen_unless_image(&mut self, effects: &mut Vec<Effect>) {
        let image = self.screen().map(crate::context::Screen::held);
        if !image.is_some_and(kumochi_protocol::message::HeldScreen::is_picture) {
            self.tell_screen(effects);
        }
    }

    /// The picture still to be told, if this run has a held picture to authorize for a send.
    pub(super) fn carried(&self) -> Option<super::lease::Carried> {
        let screen = self.screen.as_ref().filter(|screen| !screen.told)?;
        let outcome = screen.screen.held();
        if !outcome.is_picture() {
            return None;
        }
        Some(super::lease::Carried {
            run: self.id,
            origin: screen.origin,
            outcome,
            thread: self.thread,
        })
    }

    /// Whether the run holds a typed turn's picture or attached file that no send could have
    /// written yet.
    pub(super) fn unsent_typed_picture(&self) -> bool {
        self.screen.as_ref().is_some_and(|screen| {
            matches!(
                screen.origin,
                PictureOrigin::Typed(_) | PictureOrigin::Attached(_)
            ) && !screen.told
                && screen.screen.is_picture()
        })
    }

    /// Whether a send of the run may have written its picture: a grant took the held image and no
    /// settlement has proved that send unsent.
    pub(super) fn exposed(&self) -> bool {
        self.screen
            .as_ref()
            .is_some_and(|screen| screen.told && screen.screen.is_picture())
    }

    pub(super) fn attached(&self) -> bool {
        self.screen
            .as_ref()
            .is_some_and(|screen| matches!(screen.origin, PictureOrigin::Attached(_)))
    }

    /// Why the run ends when its picture may no longer go before any send could have written it.
    pub(super) fn picture_unavailable(&self) -> kumochi_protocol::message::UserError {
        if self.attached() {
            kumochi_protocol::message::ErrorKey::ImageUnavailable.into()
        } else {
            kumochi_protocol::message::ErrorKey::ScreenUnavailable.into()
        }
    }

    /// Why the run ends when its picture may no longer go after a send may have written it.
    pub(super) fn picture_stopped(&self) -> kumochi_protocol::message::UserError {
        use kumochi_protocol::message::ErrorKey;
        match (self.screen_lost, self.attached()) {
            (Some(super::Lost::Generation), attached) => kumochi_protocol::message::UserError::new(
                if attached {
                    ErrorKey::ImageStopped
                } else {
                    ErrorKey::ScreenConnectionChanged
                },
                Vec::new(),
                vec![kumochi_protocol::message::Action::OpenSettings],
            )
            .expect("one action is within the limit"),
            (_, true) => ErrorKey::ImageStopped.into(),
            (_, false) => ErrorKey::ScreenPictureStopped.into(),
        }
    }

    /// The run's picture may no longer go to its model. Before any send could have written it,
    /// the request goes without it, and the model, the shell and history get the existing
    /// `ModelCantSee` lines, never `Withdrawn`, which says the user turned sharing off. Once one
    /// may have, the picture stays, so the run's next build fails closed.
    pub(super) fn picture_lost(&mut self, effects: &mut Vec<Effect>) {
        let Some(screen) = self.screen.as_mut().filter(|screen| !screen.told) else {
            return;
        };
        if !screen.screen.is_picture() {
            return;
        }
        screen.screen = Screen::PictureNotIncluded(ScreenClass::ModelCantSee);
        self.progress.unsent_screen = Some(UnsentScreen::ModelCantSee);
        match &mut self.begin {
            Some(StoreOp::BeginTurn { screen, .. }) => {
                *screen = Some(HeldScreen::NotIncluded(ScreenClass::ModelCantSee));
            }
            _ => effects.push(Effect::Store(StoreOp::CantSeeScreen { run: self.id })),
        }
        self.tell_screen(effects);
    }

    /// Tells the shell what its hold's screen carried, once. A typed turn's picture is only
    /// marked told: its stored row is what the user sees.
    pub(super) fn tell_screen(&mut self, effects: &mut Vec<Effect>) {
        let Some(screen) = self.screen.as_mut().filter(|screen| !screen.told) else {
            return;
        };
        screen.told = true;
        if let PictureOrigin::Hold(hold) = screen.origin {
            effects.push(Effect::Control(ControlToShell::HoldScreen {
                gesture: hold.gesture,
                outcome: screen.screen.held(),
            }));
        }
    }

    /// The run's picture, or why it has none.
    pub(super) fn screen(&self) -> Option<&Screen> {
        self.screen.as_ref().map(|screen| &screen.screen)
    }
}

impl Coordinator {
    /// Withdraws every run's screen picture, because the user turned showing the screen off: the
    /// run's own copy drops at once, and the bytes are zeroed when the last copy drops. The run's next build fails, and a request that has started
    /// keeps its copy until its round ends but is refused at the send. A turn whose image no
    /// granted send has carried yet is recorded as withdrawn; once one has, the turn keeps what it
    /// carried, unless that send wrote none of it.
    pub(super) fn pictures_off(&mut self, effects: &mut Vec<Effect>) {
        for run in self.ending.iter_mut().chain(self.current.owned_mut()) {
            let Some(screen) = run
                .screen
                .as_mut()
                .filter(|screen| matches!(screen.screen, Screen::Picture(..)))
            else {
                continue;
            };
            screen.screen = Screen::Withdrawn;
            if std::mem::replace(&mut screen.told, true) {
                continue;
            }
            run.progress.unsent_screen = Some(UnsentScreen::Withdrawn);
            match &mut run.begin {
                Some(StoreOp::BeginTurn { screen, .. }) => {
                    *screen = Some(kumochi_protocol::message::HeldScreen::Withdrawn);
                }
                _ => effects.push(Effect::Store(StoreOp::WithdrawScreen { run: run.id })),
            }
        }
        self.revoke_pictures();
        // A Claude Code launch resends its written digest on every native turn, so it ends too.
        if let Some(run) = self.current.live().filter(|run| {
            (matches!(run.screen(), Some(Screen::Withdrawn))
                && (run.key_granted || self.code_picture_grants(run.id).next().is_some()))
                || self.code_digest_grant(run.id)
        }) {
            let reason = if run.attached() && run.exposed() {
                kumochi_protocol::message::ErrorKey::ImageScreenOff
            } else {
                kumochi_protocol::message::ErrorKey::ScreenUnavailable
            };
            self.fail_with(
                run.id,
                crate::store::Failure::Engine,
                reason.into(),
                effects,
            )
            .expect("the run is current");
        }
    }

    /// Captures the sign-in each kind has ready, without allocating a run or a new thread. With none
    /// ready, a hold that may be for a local model still reads whose it is, to say what's wrong.
    pub(crate) fn prepare_hold(
        &self,
        key: HoldKey,
        thread: Option<ThreadId>,
        selection: u64,
        mut defaults: RunSnapshot,
        cancel: Arc<AtomicBool>,
    ) -> Result<StoreOp, HoldFailure> {
        let arrived = self.arrived_now();
        let stale = cancel.load(Ordering::SeqCst)
            || thread.is_some_and(|thread| self.deleting_thread(thread));
        let local = defaults.choice.as_ref();
        let local = local.is_some_and(|choice| choice.connection == ConnectionKind::LocalChat);
        if stale || (arrived.is_empty() && thread.is_none() && !local) {
            cancel.store(true, Ordering::SeqCst);
            return Err(if stale {
                HoldFailure::ChoiceChanged
            } else {
                HoldFailure::NoConnection
            });
        }
        // This read would overtake the change and send the words to the model it replaces.
        if thread.is_some_and(|thread| self.model_waits(thread)) {
            cancel.store(true, Ordering::SeqCst);
            return Err(HoldFailure::Busy);
        }
        // The store sets it again once a pinned choice resolves; native items replay under it.
        defaults.connection = arrived.replay(defaults.choice.as_ref());
        defaults.origin = thread.map_or(Origin::Kumo, |thread| {
            admission::origin(thread, self.main_thread)
        });
        Ok(StoreOp::ReadHold(HoldRead {
            control: Control::new(Instant::now() + READ_TIME).observe(Arc::clone(&cancel)),
            snapshot: HoldSnapshot {
                key,
                thread,
                working: self.replacement_for(thread),
                selection,
                generation: None,
                defaults,
                arrived,
                cancel,
                app: None,
            },
        }))
    }

    /// Consumes the runtime's single held admission without advancing typed/Ask watermarks.
    pub(crate) fn submit_hold(
        &mut self,
        snapshot: HoldSnapshot,
        text: Content,
        screen: Option<crate::context::Screen>,
    ) -> Result<Vec<Effect>, ()> {
        if text.trim().is_empty()
            || !self.admits_hold(&snapshot)
            || self.replacement_for(snapshot.thread) != snapshot.working
        {
            snapshot.cancel.store(true, Ordering::SeqCst);
            return Err(());
        }
        let screen = if let Some(screen) = screen {
            let choice = snapshot.defaults.choice.as_ref();
            // An admitted hold whose model was out when it began has no route, now or later: it
            // moves without its picture, or ends.
            let route = self
                .route_for(&snapshot.arrived, choice)
                .unwrap_or_else(|_| crate::context::Route {
                    kind: snapshot.kind(),
                    tag: snapshot.arrived.replay(choice),
                });
            Some(RunScreen {
                screen,
                origin: PictureOrigin::Hold(snapshot.key),
                route,
                model: snapshot
                    .defaults
                    .choice
                    .as_ref()
                    .map(|choice| choice.model.clone()),
                told: false,
            })
        } else {
            None
        };
        let mut effects = Vec::new();
        self.start_turn(
            RunOrigin::Hold {
                gesture: snapshot.key.gesture,
            },
            snapshot.thread,
            super::Words::Typed(text),
            super::Start {
                choice: snapshot.defaults.choice.clone(),
                hold: Some(snapshot),
                screen,
                typed: None,
                audience: crate::coordinator::Audience::Any,
            },
            &mut effects,
        );
        // shortcut: resent text can't be told from a fresh turn, so the shell offers no Retry for
        // a held run; one that does must name its run and fail with ScreenUnavailable when that
        // run carried a screen.
        self.drawing_settle(&mut effects);
        self.retry_with(&mut effects);
        self.arm_retry(&mut effects);
        Ok(effects)
    }

    /// Run `run`'s picture may no longer go, before any send could write it: a hold's goes on as
    /// not included, and a typed turn's, sent for its picture, fails its run (D1). Whether the run
    /// goes on.
    #[must_use]
    pub(super) fn picture_gone(
        &mut self,
        run: kumochi_protocol::message::RunId,
        effects: &mut Vec<Effect>,
    ) -> bool {
        let Some(current) = self.current.live_mut().filter(|current| current.id == run) else {
            return false;
        };
        if current.unsent_typed_picture() {
            let reason = current.picture_unavailable();
            self.fail_with(run, crate::store::Failure::Engine, reason, effects)
                .expect("the run is current");
            return false;
        }
        current.picture_lost(effects);
        true
    }

    /// The current run when it carries the picture of a typed turn of connection `epoch` at or
    /// below `through`, which the user stopped before they knew its run.
    pub(crate) fn typed_picture_run(
        &self,
        epoch: u64,
        through: u32,
    ) -> Option<kumochi_protocol::message::RunId> {
        let run = self.current.live()?;
        matches!(
            run.screen.as_ref()?.origin,
            PictureOrigin::Typed(key) | PictureOrigin::Attached(key)
                if key.epoch == epoch && key.turn <= through
        )
        .then_some(run.id)
    }

    /// The current run's screen, for tests outside the coordinator.
    #[cfg(test)]
    pub(crate) fn current_screen(&self) -> Option<&crate::context::Screen> {
        self.current.live().and_then(super::Run::screen)
    }

    /// Starts typed turn `turn` carrying `screen` for `recipient`, as a typed screen turn will.
    #[cfg(test)]
    pub(super) fn submit_typed_picture(
        &mut self,
        turn: u32,
        thread: Option<ThreadId>,
        screen: Screen,
        recipient: crate::context::PictureRecipient,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let picked = super::Picked::of(&screen);
        let screen = RunScreen::picked(TypedKey { epoch: 0, turn }, picked, screen, recipient);
        self.start_turn(
            RunOrigin::Typed { turn },
            thread,
            super::Words::Typed("words".into()),
            super::Start {
                screen: Some(screen),
                ..super::Start::default()
            },
            &mut effects,
        );
        effects
    }

    /// Whether the choice a pending hold was pinned to moved under it: a repeat is admitting
    /// (which refuses the hold anyway) or another run took the slot it would replace. A run
    /// that merely ends leaves the pin empty, and `submit_hold` answers that case itself.
    pub(crate) fn hold_pin_moved(&self, snapshot: Option<&HoldSnapshot>) -> bool {
        if self.current.repeat().is_some() {
            return true;
        }
        let Some(snapshot) = snapshot else {
            return false;
        };
        matches!(
            self.replacement_for(snapshot.thread),
            Some(working) if Some(working) != snapshot.working
        )
    }

    pub(crate) fn admits_hold(&self, snapshot: &HoldSnapshot) -> bool {
        self.stands(snapshot) && self.answers(snapshot)
    }

    /// Whether a pending hold may start recording: it can answer, or `ChatGPT`'s model list hasn't
    /// said yet whether it has the hold's model.
    pub(crate) fn keeps_hold(&self, snapshot: &HoldSnapshot) -> bool {
        self.admits_hold(snapshot)
            || self.stands(snapshot) && self.hold_sign_in(snapshot).is_some_and(Ready::unread)
    }

    /// Whether a hold that records goes on. A `ChatGPT` list without its model lets it finish, so
    /// what was said comes back as words.
    pub(crate) fn keeps_recording(&self, snapshot: &HoldSnapshot) -> bool {
        self.admits_hold(snapshot) || self.stands(snapshot) && self.hold_sign_in(snapshot).is_some()
    }

    /// The `ChatGPT` sign-in `hold` began on, while it's still the one that is ready.
    fn hold_sign_in(&self, hold: &HoldSnapshot) -> Option<&Ready> {
        let chatgpt = ConnectionKind::ChatGpt;
        match self.availability_of(chatgpt) {
            super::Availability::Ready(ready)
                if hold.kind() == chatgpt
                    && hold.arrived.get(chatgpt) == Some(ready.connection) =>
            {
                Some(ready)
            }
            _ => None,
        }
    }

    /// Whether nothing ended `snapshot`'s hold: a cancel, its thread's delete or a repeat.
    fn stands(&self, snapshot: &HoldSnapshot) -> bool {
        !(snapshot.cancel.load(Ordering::SeqCst)
            || snapshot.thread.is_some() != snapshot.generation.is_some()
            || snapshot
                .thread
                .is_some_and(|thread| self.deleting_thread(thread))
            || self.current.repeat().is_some())
    }

    /// Whether `hold` can still answer: its kind's sign-in from when it began is still ready, and
    /// that kind's catalog lists its choice. A `ChatGPT` hold also replays under that sign-in. One
    /// whose model is known to be out answers on this computer instead, when it may.
    fn answers(&self, hold: &HoldSnapshot) -> bool {
        self.answers_on(&hold.arrived, &hold.defaults)
            || self.hold_moves(hold, self.availability_of(hold.kind()))
    }

    /// Whether a read that took `arrived` and `defaults` still answers on its sign-in now.
    pub(super) fn answers_on(&self, arrived: &Arrived, defaults: &RunSnapshot) -> bool {
        let choice = defaults.choice.as_ref();
        self.route_for(arrived, choice).is_ok_and(|route| {
            (route.kind != ConnectionKind::ChatGpt || route.tag == defaults.connection)
                && self.refusal(route).is_none()
                && self.unlisted(route.kind, choice).is_none()
        })
    }

    pub(crate) fn cancel_current_hold(&mut self) -> Vec<Effect> {
        let key = self
            .current
            .live()
            .and_then(|run| run.hold.as_ref())
            .map(|hold| hold.key);
        key.map_or_else(Vec::new, |key| self.cancel_hold(key))
    }

    /// Whether `kind` becoming `now` fails a pending hold: a real change to the hold's own kind, or
    /// to any kind while its read, and so its kind, is still out. A model going out doesn't when the
    /// hold may be answered on this computer, nor does the first model list of the same sign-in.
    pub(crate) fn hold_availability_changes(
        &self,
        kind: ConnectionKind,
        now: &super::Availability,
        hold: Option<&HoldSnapshot>,
    ) -> bool {
        let before = self.availability_of(kind);
        let listed = matches!((before, now),
            (super::Availability::Ready(before), super::Availability::Ready(now))
                if before.unread() && before.connection == now.connection);
        !listed
            && now.differs_beyond_pictures(before)
            && hold.is_none_or(|hold| hold.kind() == kind && !self.hold_moves(hold, now))
    }

    /// Cancels only the real run transferred from this exact hold.
    pub(crate) fn cancel_hold(&mut self, key: HoldKey) -> Vec<Effect> {
        let Some(current) = self
            .current
            .live()
            .filter(|run| run.hold.as_ref().is_some_and(|hold| hold.key == key))
        else {
            return Vec::new();
        };
        current
            .hold
            .as_ref()
            .expect("matched hold")
            .cancel
            .store(true, Ordering::SeqCst);
        self.handle(Input::Stop {
            run: current.id,
            revealed: Vec::new(),
        })
        .expect("the matched run is current")
    }

    pub(super) fn hold_valid(&self) -> bool {
        self.current.live().is_none_or(|run| {
            run.hold.as_ref().is_none_or(|hold| {
                !hold.cancel.load(Ordering::SeqCst)
                    && !self.deleting_thread(run.thread)
                    && run.snapshot.as_ref() == Some(&hold.defaults)
                    && run.route.is_none_or(|route| {
                        route.kind == hold.kind()
                            && hold.arrived.get(route.kind) == Some(route.tag)
                            && (route.kind != ConnectionKind::ChatGpt
                                || route.tag == hold.defaults.connection)
                    })
            })
        })
    }

    pub(super) fn fence_hold_input(&self, input: &Input) {
        let Some(run) = self.current.live() else {
            return;
        };
        let Some(hold) = &run.hold else { return };
        let invalid = match input {
            Input::Delete { thread, .. }
            | Input::ThreadOp(kumochi_protocol::message::ThreadOp::SetModel { thread, .. }) => {
                *thread == run.thread
            }
            Input::Engines(kind, super::Availability::Ready(ready)) => {
                *kind == hold.kind() && hold.arrived.get(*kind) != Some(ready.connection)
            }
            Input::Engines(
                kind,
                now @ (super::Availability::Unavailable(_) | super::Availability::Finding),
            ) => *kind == hold.kind() && !self.hold_moves(hold, now),
            Input::ShellLost => true,
            _ => false,
        };
        if invalid {
            hold.cancel.store(true, Ordering::SeqCst);
        }
    }
}
