//! Each gesture's capture inhibit, from key-down until its retirement is proved (voice.md).
//! The host's dispatcher steps the gates; they say when it must wake next.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use async_channel::{Receiver, Sender};
use kumochi_protocol::message::{GestureId, RunId};

use super::{FailureStage, Offer};
use crate::link::output::{Claim, Denied, InhibitToken, OutputOwner};
use crate::link::{Presentation, Session};
use crate::platform::microphone::Generation;

mod dispatch;
pub use dispatch::After;

/// Rechecks a busy owner gets per operation: an attempt budget, not a latency promise.
pub const RECHECKS: u8 = 3;
/// The fallback wake after a busy owner; any earlier wake retries first.
pub const RECHECK: Duration = Duration::from_millis(10);
/// How long an admitted hold waits for the output to go quiet [guess].
pub const QUIET_WAIT: Duration = Duration::from_secs(2);

enum Authority {
    /// Busy at key-down: the dispatcher acquires.
    Acquiring,
    /// Busy moving a first tap's token here: it stays good until the dispatcher moves it.
    Transferring(InhibitToken),
    Held(InhibitToken),
    /// Refused: nothing to retire.
    None,
}

pub enum Stage {
    /// Key-down: the gesture is engaged and wasn't recognized.
    Native,
    /// Recognized: its deferred delivery, then its hold, carries it.
    Recognized,
    /// Admitted: the quiet deadline until the start is reserved, then the claim its collection
    /// is checked under.
    Admitted {
        deadline: Option<Instant>,
        claim: Option<Claim>,
    },
    /// Over: the dispatcher retires it on its proof.
    Ending,
}

/// One gesture's gate.
pub struct Gate {
    gesture: GestureId,
    /// The link generation and choice revision at key-down.
    session: u64,
    choice: u64,
    /// The offer published at key-down; recognition and release compare it whole with the
    /// offer published then.
    offer: Option<Offer>,
    authority: Authority,
    /// The run to fence, taken once when `Warm` is applied.
    run: Option<(u64, RunId)>,
    /// The generation recognition armed: retirement is proved on it.
    mic: Option<Generation>,
    bound: bool,
    stage: Stage,
    rechecks: u8,
    /// When the dispatcher steps this gate again, unless something wakes it first.
    wake: Option<Instant>,
    /// The session to tell `VoiceHoldStopped` once its unstarted generation is discarded.
    tell: Option<Session>,
    received: bool,
}

impl Gate {
    fn new(
        gesture: GestureId,
        session: u64,
        choice: u64,
        offer: Option<Offer>,
        authority: Authority,
    ) -> Self {
        Self {
            gesture,
            session,
            choice,
            offer,
            authority,
            run: None,
            mic: None,
            bound: false,
            stage: Stage::Native,
            rechecks: RECHECKS,
            wake: None,
            tell: None,
            received: false,
        }
    }

    pub fn holds(&self, mic: &Generation) -> bool {
        self.mic
            .as_ref()
            .is_some_and(|held| held.gesture() == mic.gesture())
    }

    /// Spends one recheck and sets its fallback wake; false once the budget is spent.
    fn recheck(&mut self, now: Instant) -> bool {
        tracing::debug!(stage = ?FailureStage::Inhibit, left = self.rechecks, "held speech input owner busy");
        let Some(left) = self.rechecks.checked_sub(1) else {
            return false;
        };
        self.rechecks = left;
        self.wake = Some(now + RECHECK);
        true
    }
}

/// Every gesture's gate, shared by the native callback and presence on the UI thread.
#[derive(Clone)]
pub struct Gates {
    list: Rc<RefCell<Vec<Gate>>>,
    /// Whether hold-to-talk can take a hold, mirrored from settings.
    on: Rc<Cell<bool>>,
    /// The offer presence published last, and how many changes it has published.
    offer: Rc<Cell<(Option<Offer>, u64)>>,
    /// Undecided Esc deliveries and refused stops' session ends: no gate retires while one is.
    held_back: Rc<Cell<usize>>,
    /// The count of explicit inputs that may cut speech, and the count at the newest accepted
    /// Enter: the fresher of a hold and a question wins.
    inputs: Rc<Cell<(u64, u64)>>,
    cutting: CutView,
    poke: Sender<()>,
    pokes: Receiver<()>,
}

/// A hold on every retirement: an Esc delivery's until its decision is applied, or a refused
/// stop's until its session end has run.
/// It keeps only the count it adds to and the dispatcher's wake.
pub struct HoldBack {
    held_back: Rc<Cell<usize>>,
    poke: Sender<()>,
}

impl Drop for HoldBack {
    fn drop(&mut self) {
        self.held_back.set(self.held_back.get().saturating_sub(1));
        let _woken = self.poke.try_send(());
    }
}

/// The raw chord reads the presentation, drain and screen offer together without waiting.
/// Only the gates' owner publishes changes. A reader on another pair sees nothing.
#[derive(Clone, Default)]
pub struct CutView(Arc<ArcSwap<Cutting>>);

#[derive(Clone, Default)]
struct Cutting {
    presentation: Option<Presentation>,
    draining: Option<(u64, RunId)>,
    offer: Option<Offer>,
}

impl Cutting {
    fn presenting(&self, session: u64) -> Option<RunId> {
        (self.presentation.as_ref()).and_then(|presentation| presentation.speaking(session))
    }

    fn draining(&self, session: u64) -> Option<RunId> {
        (self.draining)
            .filter(|(pair, _)| *pair == session)
            .map(|(_, run)| run)
    }
}

impl CutView {
    /// The run to cut (presented before draining) and the offer for this key-down only.
    pub fn at_down(&self, session: u64, choice: u64) -> (Option<RunId>, Option<Offer>) {
        let cutting = self.0.load();
        let run = cutting
            .presenting(session)
            .or_else(|| cutting.draining(session));
        let offer = cutting
            .offer
            .filter(|seen| seen.session == session && seen.choice == choice);
        (run, offer)
    }

    /// The owner's change, published whole.
    fn update(&self, change: impl FnOnce(&mut Cutting)) {
        let mut next = Cutting::clone(&self.0.load());
        change(&mut next);
        self.0.store(Arc::new(next));
    }
}

impl Default for Gates {
    fn default() -> Self {
        let (poke, pokes) = async_channel::bounded(1);
        Self {
            list: Rc::default(),
            on: Rc::default(),
            offer: Rc::default(),
            held_back: Rc::default(),
            inputs: Rc::default(),
            cutting: CutView::default(),
            poke,
            pokes,
        }
    }
}

impl Gates {
    /// Gates whose cut reads are `view`, which the raw chord holds on its own thread.
    pub fn sharing(view: CutView) -> Self {
        Self {
            cutting: view,
            ..Self::default()
        }
    }
}

impl Gates {
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the setting it mirrors is one bool"
    )]
    pub fn follow(&self, on: bool) {
        self.on.set(on);
    }

    /// Publishes `offer`, whose epoch is ignored, for the next key-down, and returns it as
    /// published: unchanged, it keeps its epoch; changed, it takes the next one.
    pub fn publish(&self, offer: Option<Offer>) -> Option<Offer> {
        let (last, epoch) = self.offer.get();
        let same = |offer: Offer| Offer { epoch: 0, ..offer };
        if last.map(same) == offer.map(same) {
            return last;
        }
        let epoch = epoch + 1;
        let offer = offer.map(|offer| Offer { epoch, ..offer });
        self.offer.set((offer, epoch));
        self.cutting.update(|cutting| cutting.offer = offer);
        offer
    }

    /// The offer `gesture`'s newest key-down was seen under, if any.
    pub fn offer_of(&self, gesture: GestureId) -> Option<Offer> {
        self.list
            .borrow()
            .iter()
            .rev()
            .find(|gate| gate.gesture == gesture)
            .and_then(|gate| gate.offer)
    }

    /// Holds every retirement until the returned hold is dropped.
    pub fn hold_back(&self) -> Rc<HoldBack> {
        self.held_back.set(self.held_back.get() + 1);
        Rc::new(HoldBack {
            held_back: Rc::clone(&self.held_back),
            poke: self.poke.clone(),
        })
    }

    /// Wakes the dispatcher; a full channel already holds a wake.
    pub fn poke(&self) {
        let _woken = self.poke.try_send(());
    }

    /// The offer published now.
    pub fn offer_now(&self) -> Option<Offer> {
        self.offer.get().0
    }

    /// Counts a recognized hold that cuts speech, and returns its place.
    pub fn stamp_input(&self) -> u64 {
        let (count, entered) = self.inputs.get();
        let count = count.wrapping_add(1);
        self.inputs.set((count, entered));
        count
    }

    /// Counts an accepted Enter, which no hold recognized before it may overtake.
    pub fn enter(&self) -> u64 {
        let count = self.inputs.get().0.wrapping_add(1);
        self.inputs.set((count, count));
        count
    }

    /// Whether a hold that cuts speech was recognized since the newest accepted Enter.
    pub fn held_since_enter(&self) -> bool {
        let (count, entered) = self.inputs.get();
        count != entered
    }

    /// Whether an input at `fresh` came after the newest accepted Enter.
    pub fn after_enter(&self, fresh: u64) -> bool {
        fresh > self.inputs.get().1
    }

    /// The run whose stopped speech `session`'s waiting input waits on.
    pub fn draining(&self, session: u64) -> Option<RunId> {
        self.cutting.0.load().draining(session)
    }

    pub fn drain(&self, draining: Option<(u64, RunId)>) {
        self.cutting.update(|cutting| cutting.draining = draining);
    }

    pub fn present(&self, presentation: Option<Presentation>) {
        self.cutting
            .update(|cutting| cutting.presentation = presentation);
    }

    /// The run whose audio pair `session` presents now, from its worker's own evidence.
    pub fn presenting(&self, session: u64) -> Option<RunId> {
        self.cutting.0.load().presenting(session)
    }

    /// The dispatcher's wakes: every poke asks it to step each gate once.
    pub fn pokes(&self) -> Receiver<()> {
        self.pokes.clone()
    }

    /// A sender that wakes the dispatcher, for a host task that pokes later.
    pub fn poker(&self) -> Sender<()> {
        self.poke.clone()
    }

    /// Whether hold-to-talk can take a hold.
    pub fn on(&self) -> bool {
        self.on.get()
    }

    /// Whether an Esc delivery or a refused stop's session end holds every retirement back.
    pub fn held_back(&self) -> bool {
        self.held_back.get() > 0
    }

    /// Steps every gate, keeping those `step` returns true for. The list stays borrowed, so
    /// `step` must not call a method that reads or changes it: that would panic.
    fn retain(&self, step: impl FnMut(&mut Gate) -> bool) {
        self.list.borrow_mut().retain_mut(step);
    }

    /// The first wake after `now`, of a recheck or a quiet deadline; one due at `now` was due
    /// for the step that read it.
    pub fn deadline(&self, now: Instant) -> Option<Instant> {
        self.list
            .borrow()
            .iter()
            .flat_map(|gate| {
                let quiet = match gate.stage {
                    Stage::Admitted { deadline, .. } => deadline,
                    _ => None,
                };
                [gate.wake, quiet]
            })
            .flatten()
            .filter(|at| !due(*at, now))
            .min()
    }

    /// Key-down, in the native callback: moves a first tap's token here or takes the inhibit.
    pub fn warm(&self, output: &OutputOwner, gesture: GestureId, session: u64, choice: u64) {
        self.warm_with(output, gesture, session, choice, self.offer.get().0);
    }

    /// [`Self::warm`] under `offer`, the one published at the gesture's key-down.
    pub fn warm_with(
        &self,
        output: &OutputOwner,
        gesture: GestureId,
        session: u64,
        choice: u64,
        offer: Option<Offer>,
    ) {
        if !self.on.get() {
            return;
        }
        let mut gates = self.list.borrow_mut();
        let native = gates.iter().position(|gate| {
            matches!(gate.stage, Stage::Native)
                && matches!(
                    gate.authority,
                    Authority::Held(_) | Authority::Transferring(_)
                )
        });
        for gate in gates.iter_mut() {
            if matches!(gate.stage, Stage::Native) {
                gate.stage = Stage::Ending;
            }
        }
        let moving = native.map(|at| {
            (
                at,
                std::mem::replace(&mut gates[at].authority, Authority::None),
            )
        });
        let authority = match moving {
            Some((at, Authority::Held(token) | Authority::Transferring(token))) => {
                match output.transfer(&token, gesture) {
                    Ok(moved) => {
                        gates.remove(at);
                        Authority::Held(moved)
                    }
                    Err(Denied::Busy) => {
                        gates.remove(at);
                        Authority::Transferring(token)
                    }
                    // The old gate keeps its token and retires it; this press gets nothing.
                    Err(_) => {
                        gates[at].authority = Authority::Held(token);
                        Authority::None
                    }
                }
            }
            // Inhibited: an older gate still holds it, and the dispatcher retires that first.
            _ => match output.acquire(gesture) {
                Ok(token) => Authority::Held(token),
                Err(Denied::Busy | Denied::Inhibited) => Authority::Acquiring,
                Err(_) => Authority::None,
            },
        };
        gates.push(Gate::new(gesture, session, choice, offer, authority));
        drop(gates);
        self.poke();
    }

    /// After a native reduction that left no gesture engaged: its native gate ends.
    pub fn disengaged(&self) {
        let mut ended = false;
        for gate in self.list.borrow_mut().iter_mut() {
            if matches!(gate.stage, Stage::Native) {
                gate.stage = Stage::Ending;
                ended = true;
            }
        }
        if ended {
            self.poke();
        }
    }

    /// The native callback recognized `gesture`'s hold, with an armed generation or not.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether the native gate armed a generation"
    )]
    pub fn recognized(&self, gesture: GestureId, armed: bool) {
        for gate in self.list.borrow_mut().iter_mut() {
            if gate.gesture == gesture && matches!(gate.stage, Stage::Native) {
                gate.stage = if armed {
                    Stage::Recognized
                } else {
                    Stage::Ending
                };
            }
        }
        self.poke();
    }

    /// Accounts for a skipped recognition without touching a gate that already owns its mic.
    pub fn skip_recognition(&self, mic: Generation) -> bool {
        let mut gates = self.list.borrow_mut();
        match gates.iter_mut().find(|gate| gate.gesture == mic.gesture()) {
            Some(gate) if gate.mic.is_some() => false,
            Some(gate) if matches!(gate.stage, Stage::Recognized | Stage::Ending) => {
                gate.mic = Some(mic);
                gate.stage = Stage::Ending;
                drop(gates);
                self.poke();
                true
            }
            _ => {
                drop(gates);
                mic.discard_unstarted().is_ok()
            }
        }
    }

    /// `gesture`'s `Warm` was applied with `run` speaking: what its recognition fences.
    pub fn capture(&self, gesture: GestureId, run: Option<(u64, RunId)>) {
        for gate in self.list.borrow_mut().iter_mut() {
            if gate.gesture == gesture && gate.mic.is_none() {
                gate.run = run;
            }
        }
    }

    /// Esc: no gate fences a run any more.
    pub fn forget_runs(&self) {
        for gate in self.list.borrow_mut().iter_mut() {
            gate.run = None;
        }
    }

    /// Binds `mic` to the gesture's token, now or in the dispatcher, and hands back its run.
    ///
    /// # Errors
    /// No token, or a refused bind: the gate ends, and the caller discards `mic`.
    pub fn recognize(
        &self,
        output: &OutputOwner,
        gesture: GestureId,
        mic: &Generation,
    ) -> Result<Option<(u64, RunId)>, Denied> {
        let mut gates = self.list.borrow_mut();
        let gate = gates
            .iter_mut()
            .find(|gate| {
                gate.gesture == gesture
                    && matches!(gate.stage, Stage::Recognized)
                    && gate.mic.is_none()
            })
            .ok_or(Denied::Stale)?;
        gate.rechecks = RECHECKS;
        let bound = match &gate.authority {
            Authority::Held(token) => output.bind_mic(token, mic),
            // Authority still coming: the dispatcher binds once it has it.
            Authority::Acquiring | Authority::Transferring(_) => Err(Denied::Busy),
            Authority::None => Err(Denied::Stale),
        };
        match bound {
            Ok(()) => gate.bound = true,
            Err(Denied::Busy) => {}
            Err(denied) => {
                gate.stage = Stage::Ending;
                drop(gates);
                self.poke();
                return Err(denied);
            }
        }
        gate.mic = Some(mic.clone());
        let run = gate.run.take();
        drop(gates);
        self.poke();
        Ok(run)
    }

    /// The brain admitted `gesture`'s hold: its quiet deadline is set, once.
    pub fn admit(&self, gesture: GestureId, now: Instant) -> bool {
        let mut gates = self.list.borrow_mut();
        let Some(gate) = gates.iter_mut().find(|gate| {
            gate.gesture == gesture && matches!(gate.stage, Stage::Recognized) && gate.mic.is_some()
        }) else {
            return false;
        };
        gate.stage = Stage::Admitted {
            deadline: Some(now + QUIET_WAIT),
            claim: None,
        };
        true
    }

    /// Runs one owner call under `gesture`'s claim: the receipt's acceptance or its copies.
    ///
    /// # Errors
    /// `Busy` while a recheck is left: offer the same receipt again after [`RECHECK`]. Any other
    /// refusal, or a busy owner with no recheck left, is final.
    pub fn claimed(
        &self,
        gesture: GestureId,
        call: impl FnOnce(&Claim) -> Result<(), Denied>,
    ) -> Result<(), Denied> {
        let mut gates = self.list.borrow_mut();
        let Some(gate) = gates.iter_mut().find(|gate| gate.gesture == gesture) else {
            return Err(Denied::Stale);
        };
        let Stage::Admitted {
            claim: Some(claim), ..
        } = &gate.stage
        else {
            return Err(Denied::Stale);
        };
        match call(claim) {
            Err(Denied::Busy) => {
                tracing::debug!(stage = ?FailureStage::Inhibit, left = gate.rechecks, "held speech input owner busy");
                gate.rechecks = gate.rechecks.checked_sub(1).ok_or(Denied::Overflow)?;
                Err(Denied::Busy)
            }
            collected => collected,
        }
    }

    /// Ends `mic`'s gate unstarted; false when no gate holds it, so the caller discards it.
    pub fn unused(&self, mic: &Generation, tell: Option<&Session>) -> bool {
        let mut found = false;
        for gate in self
            .list
            .borrow_mut()
            .iter_mut()
            .filter(|gate| gate.holds(mic))
        {
            gate.stage = Stage::Ending;
            gate.tell = tell.cloned();
            found = true;
        }
        if found {
            self.poke();
        }
        found
    }

    /// The physical receipt of `mic`'s worker came, whether or not its hold is still there.
    pub fn received(&self, mic: &Generation) {
        for gate in self
            .list
            .borrow_mut()
            .iter_mut()
            .filter(|gate| gate.holds(mic))
        {
            gate.stage = Stage::Ending;
            gate.received = true;
        }
        self.poke();
    }
}

/// Whether a wake or deadline at `at` has come by `now`.
fn due(at: Instant, now: Instant) -> bool {
    now >= at
}

/// What a test reads of a gate.
#[cfg(any(test, feature = "test-support"))]
pub struct GateView<'a> {
    pub stage: &'a Stage,
    pub mic: Option<&'a Generation>,
    pub bound: bool,
    pub rechecks: u8,
}

#[cfg(any(test, feature = "test-support"))]
impl Gates {
    fn find<R>(&self, gesture: GestureId, read: impl FnOnce(&Gate) -> R) -> Option<R> {
        self.list
            .borrow()
            .iter()
            .find(|gate| gate.gesture == gesture)
            .map(read)
    }

    /// Reads `gesture`'s gate, if it has one.
    pub fn gate<R>(&self, gesture: GestureId, read: impl FnOnce(&GateView<'_>) -> R) -> Option<R> {
        self.find(gesture, |gate| {
            read(&GateView {
                stage: &gate.stage,
                mic: gate.mic.as_ref(),
                bound: gate.bound,
                rechecks: gate.rechecks,
            })
        })
    }

    /// Whether `gesture` has a gate, and whether it holds a token.
    pub fn held(&self, gesture: GestureId) -> Option<bool> {
        self.find(gesture, |gate| matches!(gate.authority, Authority::Held(_)))
    }

    /// The rechecks `gesture`'s gate has left.
    pub fn rechecks(&self, gesture: GestureId) -> Option<u8> {
        self.find(gesture, |gate| gate.rechecks)
    }

    /// The run `gesture`'s gate fences.
    pub fn run(&self, gesture: GestureId) -> Option<(u64, RunId)> {
        self.find(gesture, |gate| gate.run).flatten()
    }
}

#[cfg(test)]
#[path = "gates_tests.rs"]
mod tests;
