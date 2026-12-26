//! The pump hosts shell-core's barge-in drain (voice.md "Input that cuts speech"): a hold the
//! dock's keys recognized over queued speech, or a send over it, stops exactly that run, waits
//! until the pair takes it, then goes on: a hold through the hold owner's ordinary recognition, a
//! send through its box. The pump gathers each wake's reads in one pass and applies the drain's
//! steps; the drain itself is shell-core's.

use std::time::Instant;

use kumochi_protocol::geometry::PhysicalPoint;
use kumochi_protocol::message::{GestureId, RunId};
use kumochi_shell_core::link::Session;
use kumochi_shell_core::link::output::TurnBlock;
use kumochi_shell_core::platform::microphone::{Generation, Mode};
use kumochi_shell_core::presence::typing::{self, Admission};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::barge::{BargeStep, HeldHold, Input, PairRead, Steps};
use kumochi_shell_core::voice::owner::{self, Ctx, Facts};
use kumochi_shell_core::voice::{Offer, Stamp};

use super::super::chat::boxed::DrainSend;
use super::super::escape::Stopped;
use super::Shell;

/// The speech a send cuts: its run, with whether its blockers were read, or none when only the
/// pair's drain keeps text out.
#[derive(Clone, Copy)]
pub(in crate::platform::shell) struct SpeechCut(
    pub(in crate::platform::shell) Option<(RunId, bool)>,
);

impl Shell {
    /// A hold recognized over `run`'s speech, with whether its blockers were read: one gone stale
    /// by the pump's turn ends silently, and any other waits on that run's drain, whose first
    /// read, in the pump's settle this turn, refuses it as an ordinary hold would be before
    /// anything stops.
    pub(super) fn hold_cut(
        &mut self,
        gesture: GestureId,
        token: Generation,
        (run, classified, offer): (RunId, bool, Option<Offer>),
        stamp: Stamp,
        (qpc, pointer): (u64, Option<PhysicalPoint>),
        now: Instant,
    ) {
        let fresh = self.hold.gates.stamp_input();
        // Tracked from recognition, so Esc's raw revoke ends this hold and no other.
        self.link.track_input_on(gesture, stamp.session);
        let held = HeldHold {
            gesture,
            token,
            stamp,
            qpc,
            pointer,
            offer,
        };
        if self.link.is_quitting() || !self.hold_owned(&held, now) {
            return self.drop_held(&held, None, now);
        }
        let (cut, input) = (Some((run, classified)), Input::Hold(held));
        let steps = (self.hold.barge).cut(&self.hold.gates, now, stamp.session, cut, fresh, input);
        self.apply_barge(steps, now);
    }

    /// A send that waits on `run`'s drain, with whether its blockers were read, or on this pair's
    /// drain when `run` is None; false when it can't wait. Its first read is the pump's settle,
    /// in this turn.
    pub(in crate::platform::shell) fn typed_wait(
        &mut self,
        send: DrainSend,
        run: Option<(RunId, bool)>,
        now: Instant,
    ) -> bool {
        let (pair, fresh) = (send.pair(), self.hold.gates.enter());
        let input = Input::Typed(send);
        let steps = (self.hold.barge).cut(&self.hold.gates, now, pair, run, fresh, input);
        let waits = self.hold.barge.typed_waits();
        self.apply_barge(steps, now);
        waits
    }

    /// The speech that keeps text out of `session`; None when nothing speaks over turns.
    pub(in crate::platform::shell) fn speech_cut(&self, session: &Session) -> Option<SpeechCut> {
        // The worker's own presentation, read before anything else can wait on a lock.
        let speaking = session.speaking();
        match speaking.map(|run| (run, self.link.text_block(session, run))) {
            Some((run, Ok(TurnBlock::Speech))) => Some(SpeechCut(Some((run, true)))),
            Some((run, Err(_))) => Some(SpeechCut(Some((run, false)))),
            _ if matches!(
                typing::admit(&self.link, Some(session)),
                Admission::Refused(_)
            ) =>
            {
                Some(SpeechCut(None))
            }
            _ => None,
        }
    }

    /// Whether a drain stands on pair `pair`, which a send may join.
    pub(in crate::platform::shell) fn drains_on(&self, pair: u64) -> bool {
        (self.hold.barge.press()).is_some_and(|press| press.session == pair)
    }

    /// The send waiting on the drain, and a press waiting for its pair, give their place up,
    /// unsent and quietly: to an accepted send, or to Esc, Stop or a committed main clear, a
    /// cancel the user sees that no send may follow.
    pub(in crate::platform::shell) fn typed_gave_way(&mut self, now: Instant) {
        self.chat.withdraw();
        let steps = self.hold.barge.drop_typed(&self.hold.gates);
        self.apply_barge(steps, now);
    }

    /// The send waiting on the drain on `pair`, by its permit.
    pub(in crate::platform::shell) fn drain_waiting(&self, pair: u64) -> Option<u64> {
        (self.hold.barge.typed())
            .map(DrainSend::press)
            .filter(|(waits_on, _)| *waits_on == pair)
            .and_then(|(_, permit)| permit)
    }

    /// The hold recognized over speech on `pair`, waiting on its drain.
    pub(in crate::platform::shell) fn hold_waiting(&self, pair: u64) -> Option<GestureId> {
        (self.hold.barge.held())
            .filter(|held| held.stamp.session == pair)
            .map(|held| held.gesture)
    }

    /// The box's Stop gives up only the send it was pressed for, waiting on the drain on `pair`
    /// with `permit`: a newer one keeps its place.
    pub(in crate::platform::shell) fn drain_gave_way(
        &mut self,
        pair: u64,
        permit: u64,
        now: Instant,
    ) {
        if self.drain_waiting(pair) == Some(permit) {
            let steps = self.hold.barge.drop_typed(&self.hold.gates);
            self.apply_barge(steps, now);
        }
    }

    /// The box's Stop ends a hold recognized by its press, through `newest`, while it waits on the
    /// drain, so stopping the speech never lets it go on.
    pub(in crate::platform::shell) fn drain_hold_gave_way(
        &mut self,
        pair: u64,
        newest: u64,
        now: Instant,
    ) {
        let held = self.hold_waiting(pair);
        if let Some(gesture) = held.filter(|held| u64::from(held.0) <= newest) {
            let steps = self.hold.barge.drop_hold(&self.hold.gates, Some(gesture));
            self.apply_barge(steps, now);
        }
    }

    /// One wake for the drain, read in one pass right before it decides.
    pub(super) fn hold_resume(&mut self, now: Instant) {
        let Some(press) = self.hold.barge.press() else {
            return;
        };
        let session = (self.session.clone())
            .filter(|session| session.open() && session.generation() == press.session);
        let (held, typed) = (self.hold.barge.held(), self.hold.barge.typed());
        let refusal = match (held, typed) {
            (Some(held), _) if !self.hold_owned(held, now) => Some(Some(Text::HoldCancelled)),
            (Some(_), _) => self.hold_refusal().map(Some),
            (None, Some(typed)) if !self.typed_live(typed) => Some(Some(Text::HoldCancelled)),
            (None, Some(typed)) if typed.consented() => None,
            (None, Some(_)) => self.chat.runs().task_replacement_notice().map(Some),
            (None, None) => None,
        };
        let link = &self.link;
        let block = match (&session, held) {
            (_, Some(_)) => link.hold_block(press.session, press.run),
            (Some(session), None) => link.text_block(session, press.run),
            (None, None) => Ok(TurnBlock::Other),
        };
        let active = link.output().active_run(press.session);
        let moving = self.moving(now);
        let interrupt = press.interrupt(&self.chat.runs(), moving, active.ok().flatten());
        let voice = || link.can_start_voice_gesture(press.session);
        let ready = (session.as_ref()).is_some_and(|session| match (held, typed) {
            (Some(_), _) => voice(),
            (None, Some(_)) => link.try_admits_text(session),
            (None, None) => voice() || link.try_admits_text(session),
        });
        let read = PairRead {
            current: session.is_some()
                && self.hold.gates.draining(press.session) == Some(press.run),
            refusal,
            block,
            active,
            interrupt,
            ready,
        };
        // The keys sent a cut chord no warm, so its gate follows the setting as it goes on.
        (self.hold.gates).follow(self.prefs.hold_to_talk_notice(self.voice_models).is_none());
        let steps = {
            let mut runs = self.chat.runs_mut();
            let cx = Ctx {
                link: &self.link,
                session: self.session.as_ref(),
                runs: &mut runs,
            };
            self.hold.barge.resume(&cx, &self.hold.gates, &read, now)
        };
        self.apply_barge(steps, now);
    }

    /// Whether `held` is still the hold its chord went down for, and unstarted.
    fn hold_owned(&self, held: &HeldHold, now: Instant) -> bool {
        let runs = self.chat.runs();
        let target = (runs.thread(), runs.revision());
        let session = self.session.as_ref();
        self.link.input_is(held.gesture)
            && held
                .stamp
                .current(target, self.link.choice_revision(), session)
            && session.is_some_and(|session| {
                held.token.mode(&session.alive(), now) == Ok(Mode::Preparing)
            })
    }

    /// What an ordinary hold would be refused for now beside its pair: hold-to-talk off or its
    /// model unavailable, no box to go to, a task it would replace, or a screen change or voice
    /// stop still owed.
    fn hold_refusal(&self) -> Option<Text> {
        (self.prefs.hold_to_talk_notice(self.voice_models))
            .or_else(|| self.chat.hold_nowhere().then_some(Text::HoldFailed))
            .or_else(|| self.chat.runs().task_replacement_notice())
            .or_else(|| {
                (self.prefs.show_screen_pending() || self.link.voice_stop_pending())
                    .then_some(Text::TurnBusy)
            })
    }

    /// Applies the drain's steps in order; a stop that came back stale or refused ends it first.
    pub(in crate::platform::shell) fn apply_barge(
        &mut self,
        steps: Steps<DrainSend>,
        now: Instant,
    ) {
        for step in steps {
            match step {
                BargeStep::Notice(text) => {
                    let step = self.owner(|mut owner, _| owner.notice(text));
                    self.apply_hold([step], now);
                }
                BargeStep::Stop(press, stop) => {
                    let stop = if self.hold.barge.gesture().is_some() {
                        stop.sparing_the_drawing()
                    } else {
                        stop
                    };
                    let stopped = self.stop_speech_as(press, stop, now);
                    if matches!(stopped, Stopped::Stale | Stopped::Refused) {
                        let failed = self.hold.barge.stop_failed(&self.hold.gates);
                        self.apply_barge(failed, now);
                    }
                    // Offered in this turn, not the next: a wake's read follows the stops' turn.
                    self.drain_stops(now);
                }
                // The drain sent its `KeyDown` and took its inhibit: the owner hears the
                // recognition the keys held back, once.
                BargeStep::GoOn(Input::Hold(held)) => {
                    let facts = Facts {
                        hold_to_talk: self.prefs.hold_to_talk_notice(self.voice_models),
                        view: self.prefs.view().is_some(),
                        show_pending: self.prefs.show_screen_pending(),
                        warns: true,
                    };
                    let HeldHold {
                        gesture,
                        token,
                        stamp,
                        qpc,
                        pointer,
                        ..
                    } = held;
                    let steps = self.owner(|mut owner, cx| {
                        owner.recognized(cx, facts, gesture, Ok(token), stamp, qpc, pointer)
                    });
                    self.apply_hold(steps, now);
                }
                BargeStep::Drop(Input::Hold(held), notice) => self.drop_held(&held, notice, now),
                BargeStep::GoOn(Input::Typed(send)) => self.drained(send, now),
                BargeStep::Drop(Input::Typed(send), notice) => {
                    self.drain_dropped(send, notice);
                }
            }
        }
    }

    /// A hold that won't go on: its generation is discarded and its input cleared, and its
    /// notice shows while no other hold owns the status; with none, its Esc goes back.
    fn drop_held(&mut self, held: &HeldHold, notice: Option<Text>, now: Instant) {
        owner::unused(&self.hold.gates, &self.link, &held.token, None);
        self.link.clear_input(held.gesture);
        if self.hold.state.pending.is_some() {
            return;
        }
        match notice {
            Some(text) => {
                let step = self.owner(|mut owner, _| owner.notice(text));
                self.apply_hold([step], now);
            }
            None if self.hold.barge.gesture().is_none() => self.release_talk(),
            None => {}
        }
    }

    /// Quitting: a waiting hold's generation goes, with no notice.
    pub(super) fn barge_quit(&mut self) {
        for step in self.hold.barge.drop_hold(&self.hold.gates, None) {
            if let BargeStep::Drop(Input::Hold(held), _) = step {
                owner::unused(&self.hold.gates, &self.link, &held.token, None);
                self.link.clear_input(held.gesture);
            }
        }
    }
}

#[cfg(test)]
#[path = "barge_tests.rs"]
mod tests;
