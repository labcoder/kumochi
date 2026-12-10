//! A hold or a question that cuts queued speech (voice.md "Input that cuts speech"): the input
//! stops the exact run whose speech it cut, the way Esc does, waits until the pair would take
//! it, then goes on as it would have. One stopped run drains at a time, with at most one input
//! waiting on it, the fresher of two. It never revives the run it stopped, stops it twice, or
//! acts on another run. The host gathers each wake's facts into a [`PairRead`] and applies the
//! returned [`BargeStep`]s; timing is pure, from the `now` it passes.

use std::time::{Duration, Instant};

use kumochi_protocol::geometry::PhysicalPoint;
use kumochi_protocol::message::{ControlToBrain, GestureId, RunId};

use super::gates::Gates;
use super::owner::Ctx;
use super::{FailureReason, FailureStage, Offer, Stamp};
use crate::escape::{Interrupt, SpeechEscapeOwner, SpeechPress, SpeechStop};
use crate::link::output::{ActiveRun, Denied, TurnBlock};
use crate::platform::microphone::Generation;
use crate::strings::Text;

/// How long a cutting input waits for the stopped speech's pair to take it [guess].
pub const WAIT: Duration = Duration::from_secs(3);
/// The fallback wake while one waits: a pair's quiet receipt, `RunEnd` and narration handoff
/// don't all wake the host.
pub const RECHECK: Duration = Duration::from_millis(25);

/// The most steps one call returns: a replaced input's drop and the new one's notice.
const STEPS: usize = 2;

/// What a chord read at key-down, kept through recognition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entered {
    /// An ordinary hold.
    Ready,
    /// A hold that cuts the speech its key-down saw.
    Cut(Cut),
}

/// What the raw chord captured at key-down for a hold that cuts speech.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cut {
    /// The run the pair presented at key-down.
    pub run: RunId,
    /// The pair's blockers were read: only that run's speech keeps the hold out.
    pub classified: bool,
    /// The target, pair and choice the chord went down under.
    pub stamp: Stamp,
    /// The offer published when the chord went down.
    pub offer: Option<Offer>,
    /// The input's place among explicit inputs, taken at recognition.
    pub fresh: u64,
}

/// Key-down's read (`entered` None) or recognition's re-read of the chord's own run; None
/// refuses the chord. `presented` is the run the pair presents, else the one it drains;
/// `block` reads the pair once about a run, and `ready` is the ordinary hold readiness.
pub fn enter(
    entered: Option<Entered>,
    stamp: Stamp,
    offer: Option<Offer>,
    presented: Option<RunId>,
    block: impl FnOnce(RunId) -> Result<TurnBlock, Denied>,
    ready: impl FnOnce() -> bool,
) -> Option<Entered> {
    match entered {
        None => match presented.map(|run| (run, block(run))) {
            Some((run, read @ (Ok(TurnBlock::Speech) | Err(_)))) => Some(Entered::Cut(Cut {
                run,
                classified: read.is_ok(),
                stamp,
                offer,
                fresh: 0,
            })),
            Some((_, Ok(TurnBlock::Open))) => Some(Entered::Ready),
            _ => ready().then_some(Entered::Ready),
        },
        Some(Entered::Ready) => ready().then_some(Entered::Ready),
        // `Open` is the pair's readiness, read once by the drain; a busy read stays open.
        Some(Entered::Cut(cut)) if cut.stamp.session == stamp.session => match block(cut.run) {
            Ok(TurnBlock::Speech) => Some(Entered::Cut(Cut {
                classified: true,
                ..cut
            })),
            Ok(TurnBlock::Open) | Err(_) => Some(Entered::Cut(cut)),
            Ok(TurnBlock::Other) => None,
        },
        Some(Entered::Cut(_)) => None,
    }
}

/// The input a drain holds: a recognized hold, or the host's question.
pub enum Input<Q> {
    Hold(HeldHold),
    Typed(Q),
}

/// A recognized hold held back while its run's speech drains. No `Debug`: it carries where the
/// pointer was.
pub struct HeldHold {
    pub gesture: GestureId,
    pub token: Generation,
    pub stamp: Stamp,
    pub qpc: u64,
    pub pointer: Option<PhysicalPoint>,
    pub offer: Option<Offer>,
}

/// One stopped run's drain, owned by the host beside the hold's `State`.
pub struct Barge<Q> {
    waiting: Option<Waiting<Q>>,
}

impl<Q> Default for Barge<Q> {
    fn default() -> Self {
        Self { waiting: None }
    }
}

struct Waiting<Q> {
    session: u64,
    run: RunId,
    until: Instant,
    /// The pair's blockers were read: only this run's speech keeps the input out. Until then
    /// nothing is stopped, and a busy pair is read again about this run alone.
    classified: bool,
    /// The stop is decided once and never sent again.
    stopped: bool,
    fresh: u64,
    /// None once its input gave way: a later input may still take the drain.
    next: Option<Input<Q>>,
}

/// One wake's facts about the drain's pair and input, gathered by the host in one pass; no read
/// waits.
pub struct PairRead {
    /// The pair is open, the drain's generation, and still draining the run.
    pub current: bool,
    /// The waiting input's ordinary eligibility: None while it stands, `Some(notice)` drops it.
    pub refusal: Option<Option<Text>>,
    /// `hold_block` for a hold, `text_block` for a question, about the drain's run.
    pub block: Result<TurnBlock, Denied>,
    pub active: Result<Option<ActiveRun>, Denied>,
    /// [`Barge::press`]'s `interrupt` over the runs, the moving run and `active`.
    pub interrupt: Interrupt,
    /// The pair would take the waiting input now (either kind when none waits).
    pub ready: bool,
}

/// One wake's decision, in `resume`'s order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Wait,
    /// The drain ends, and its input with this notice.
    End(Option<Text>),
    /// The input gives way with this notice; the drain stays when its stop went out.
    DropInput(Option<Text>, bool),
    /// The pair read only the run's speech: decide again.
    Classified,
    /// Stop the run, once.
    Stop(SpeechStop),
    /// The drain ends and its input goes on.
    GoOn,
}

/// What the host does, in order.
pub enum BargeStep<Q> {
    /// The input waits on the speech it cut.
    Notice(Text),
    /// Stop exactly this run by this route, and call [`Barge::stop_failed`] when it
    /// came back stale or refused.
    Stop(SpeechPress, SpeechStop),
    /// A hold goes through the ordinary recognition, its `KeyDown` and inhibit already done; a
    /// question goes through the ordinary send.
    GoOn(Input<Q>),
    /// A hold's unstarted generation is discarded and its input cleared, with the notice shown;
    /// a question stays in the composer.
    Drop(Input<Q>, Option<Text>),
}

/// One call's steps, with no allocation.
#[must_use]
pub struct Steps<Q> {
    steps: [Option<BargeStep<Q>>; STEPS],
    len: usize,
}

impl<Q> Default for Steps<Q> {
    fn default() -> Self {
        Self {
            steps: [None, None],
            len: 0,
        }
    }
}

impl<Q> Steps<Q> {
    fn push(&mut self, step: BargeStep<Q>) {
        let Some(slot) = self.steps.get_mut(self.len) else {
            debug_assert!(false, "barge step cap");
            tracing::error!("barge step cap exceeded");
            return;
        };
        *slot = Some(step);
        self.len += 1;
    }
}

impl<Q> Extend<BargeStep<Q>> for Steps<Q> {
    fn extend<I: IntoIterator<Item = BargeStep<Q>>>(&mut self, steps: I) {
        for step in steps {
            self.push(step);
        }
    }
}

impl<Q> IntoIterator for Steps<Q> {
    type Item = BargeStep<Q>;
    type IntoIter = std::iter::Flatten<std::array::IntoIter<Option<BargeStep<Q>>, STEPS>>;

    fn into_iter(self) -> Self::IntoIter {
        self.steps.into_iter().flatten()
    }
}

/// When a drain started at `started` gives up.
pub fn deadline(started: Instant) -> Instant {
    started + WAIT
}

impl<Q> Barge<Q> {
    /// Makes `input` the waiting input on `session`'s `run` (with whether its blockers were
    /// read), or on the drain already there when `run` is None, unless a fresher one waits.
    pub fn cut(
        &mut self,
        gates: &Gates,
        now: Instant,
        session: u64,
        run: Option<(RunId, bool)>,
        fresh: u64,
        input: Input<Q>,
    ) -> Steps<Q> {
        let mut steps = Steps::default();
        if self.waiting.as_ref().is_some_and(|w| w.fresh > fresh) {
            steps.push(BargeStep::Drop(input, None));
            return steps;
        }
        let hold = matches!(input, Input::Hold(_));
        let older = match &mut self.waiting {
            // The same speech: no second stop and no new deadline.
            Some(w) if w.session == session && run.is_none_or(|(run, _)| run == w.run) => {
                w.classified |= run.is_some_and(|(_, classified)| classified);
                w.fresh = fresh;
                w.next.replace(input)
            }
            _ => {
                let Some((run, classified)) = run else {
                    steps.push(BargeStep::Drop(input, None));
                    return steps;
                };
                gates.drain(Some((session, run)));
                let waiting = Waiting {
                    session,
                    run,
                    until: deadline(now),
                    classified,
                    stopped: false,
                    fresh,
                    next: Some(input),
                };
                self.waiting.replace(waiting).and_then(|older| older.next)
            }
        };
        if let Some(older) = older {
            steps.push(BargeStep::Drop(older, Some(Text::HoldCancelled)));
        }
        if hold {
            steps.push(BargeStep::Notice(Text::HoldPreparing));
        }
        steps
    }

    /// The press that stops the drain's run, for the host's `interrupt` read and its stop.
    pub fn press(&self) -> Option<SpeechPress> {
        self.waiting.as_ref().map(press)
    }

    /// One wake's decision from `read` at `now`: the pair, the input's eligibility, the
    /// deadline, the pair's blockers, the queue's active run, the stop, then readiness.
    pub fn decide(&self, read: &PairRead, now: Instant) -> Decision {
        let Some(w) = &self.waiting else {
            return Decision::Wait;
        };
        if !read.current {
            return Decision::End(Some(Text::HoldCancelled));
        }
        // An input is still the ordinary input it would be at every wake, so a stop it defers
        // is never sent for one that was turned off, revoked or changed meanwhile.
        if w.next.is_some()
            && let Some(notice) = read.refusal
        {
            return Decision::DropInput(notice, w.stopped);
        }
        if now >= w.until {
            return Decision::End(Some(Text::TurnBusy));
        }
        let hold = matches!(w.next, Some(Input::Hold(_)));
        // A hold reads its pair every wake: `Open` is the readiness it goes on with.
        if !w.classified || hold {
            match read.block {
                Ok(TurnBlock::Speech) if !w.classified => return Decision::Classified,
                Ok(TurnBlock::Speech) => {}
                Ok(TurnBlock::Open) => return Decision::GoOn,
                // A stopped hold's drain waits for its quiet or deadline; before the stop, any
                // other blocker ends the input, whatever an earlier read said.
                Ok(TurnBlock::Other) if hold && w.stopped => {}
                Ok(TurnBlock::Other) => return Decision::End(Some(Text::HoldFailed)),
                Err(_) => return Decision::Wait,
            }
        }
        // A busy owner is no answer: a later wake decides.
        let Ok(active) = read.active else {
            return Decision::Wait;
        };
        // A successor's speech is never this input's to stop or to follow.
        if active.is_some_and(|active| active.run() != w.run) {
            return Decision::End(Some(Text::HoldFailed));
        }
        if !w.stopped {
            if !w.classified {
                return Decision::End(Some(Text::HoldFailed));
            }
            return match read.interrupt {
                Interrupt::Wait => Decision::Wait,
                Interrupt::Gone => Decision::End(Some(Text::HoldFailed)),
                Interrupt::Stop(stop) => Decision::Stop(stop),
            };
        }
        if read.ready {
            Decision::GoOn
        } else {
            Decision::Wait
        }
    }

    /// One wake for the drain: applies [`Self::decide`] until it waits or acts. A hold that goes
    /// on sends its held-back `KeyDown` and takes its inhibit here, in the ordinary order.
    pub fn resume(
        &mut self,
        cx: &Ctx<'_>,
        gates: &Gates,
        read: &PairRead,
        now: Instant,
    ) -> Steps<Q> {
        let mut steps = Steps::default();
        loop {
            let decision = self.decide(read, now);
            let Some(w) = &mut self.waiting else {
                return steps;
            };
            let step = match decision {
                Decision::Wait => None,
                Decision::Classified => {
                    w.classified = true;
                    continue;
                }
                Decision::DropInput(notice, keep) => {
                    if let Some(input) = w.next.take() {
                        steps.push(BargeStep::Drop(input, notice));
                    }
                    if keep {
                        continue;
                    }
                    self.end(gates);
                    None
                }
                Decision::End(notice) => self.end_with(gates, notice),
                Decision::Stop(stop) => {
                    w.stopped = true;
                    Some(BargeStep::Stop(press(w), stop))
                }
                Decision::GoOn => self.go_on(cx, gates),
            };
            steps.extend(step);
            return steps;
        }
    }

    /// The host's stop came back stale or refused: the drain ends.
    pub fn stop_failed(&mut self, gates: &Gates) -> Steps<Q> {
        let mut steps = Steps::default();
        steps.extend(self.end_with(gates, Some(Text::HoldFailed)));
        steps
    }

    /// Keys up, Esc or a cancel end the waiting hold, or with `gesture` only that one.
    pub fn drop_hold(&mut self, gates: &Gates, gesture: Option<GestureId>) -> Steps<Q> {
        let mut steps = Steps::default();
        if self
            .gesture()
            .is_some_and(|held| gesture.is_none_or(|gesture| gesture == held))
        {
            steps.extend(self.end_next(gates, Some(Text::HoldCancelled)));
        }
        steps
    }

    /// The waiting question gives way, unsent: its draft was edited, or a newer send accepted.
    pub fn drop_typed(&mut self, gates: &Gates) -> Steps<Q> {
        let mut steps = Steps::default();
        if self.typed_waits() {
            steps.extend(self.end_next(gates, None));
        }
        steps
    }

    /// The gesture of the hold waiting on stopped speech: Esc ends that hold and nothing else.
    pub fn gesture(&self) -> Option<GestureId> {
        self.held().map(|hold| hold.gesture)
    }

    /// The hold waiting on stopped speech, for the host's eligibility read.
    pub fn held(&self) -> Option<&HeldHold> {
        match self.waiting.as_ref().and_then(|w| w.next.as_ref()) {
            Some(Input::Hold(hold)) => Some(hold),
            _ => None,
        }
    }

    /// Whether a question waits on speech it cut.
    pub fn typed_waits(&self) -> bool {
        self.typed().is_some()
    }

    /// The question waiting on speech it cut, for the host's eligibility read.
    pub fn typed(&self) -> Option<&Q> {
        match self.waiting.as_ref().and_then(|w| w.next.as_ref()) {
            Some(Input::Typed(typed)) => Some(typed),
            _ => None,
        }
    }

    /// The next wake the drain needs: the recheck, or its deadline when sooner.
    pub fn wake(&self, now: Instant) -> Option<Instant> {
        self.waiting.as_ref().map(|w| (now + RECHECK).min(w.until))
    }

    /// Ends the waiting input. A drain whose stop went out keeps its run and deadline for a
    /// later input; one whose stop wasn't decided ends with it, stopping nothing.
    fn end_next(&mut self, gates: &Gates, notice: Option<Text>) -> Option<BargeStep<Q>> {
        let w = self.waiting.as_mut()?;
        let next = w.next.take();
        if !w.stopped {
            self.end(gates);
        }
        next.map(|input| BargeStep::Drop(input, notice))
    }

    fn end_with(&mut self, gates: &Gates, notice: Option<Text>) -> Option<BargeStep<Q>> {
        let input = self.end(gates)?.next?;
        Some(BargeStep::Drop(input, notice))
    }

    fn end(&mut self, gates: &Gates) -> Option<Waiting<Q>> {
        gates.drain(None);
        self.waiting.take()
    }

    /// Ends the drain; its input goes on. A hold's key-down warm hint, held back while the pair
    /// spoke, goes first, and a hold whose hint is refused goes no further.
    fn go_on(&mut self, cx: &Ctx<'_>, gates: &Gates) -> Option<BargeStep<Q>> {
        let input = self.end(gates)?.next?;
        if let Input::Hold(hold) = &input {
            let sent = cx
                .session
                .filter(|session| session.generation() == hold.stamp.session)
                .is_some_and(|session| {
                    cx.link.send_control(
                        session,
                        ControlToBrain::KeyDown {
                            gesture: hold.gesture,
                            t_qpc: hold.qpc,
                        },
                    )
                });
            if !sent {
                tracing::debug!(stage = ?FailureStage::Admission, reason = ?FailureReason::WarmSend, "held speech input refused");
                return Some(BargeStep::Drop(input, Some(Text::HoldFailed)));
            }
            gates.warm_with(
                cx.link.output(),
                hold.gesture,
                hold.stamp.session,
                hold.stamp.choice,
                hold.offer,
            );
            gates.recognized(hold.gesture, true);
        }
        Some(BargeStep::GoOn(input))
    }
}

fn press<Q>(w: &Waiting<Q>) -> SpeechPress {
    SpeechPress {
        session: w.session,
        run: w.run,
        owner: SpeechEscapeOwner::Outside,
    }
}

#[cfg(test)]
#[path = "barge_tests.rs"]
mod tests;
