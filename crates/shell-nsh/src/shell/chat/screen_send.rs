//! A typed send that asks for the screen (OSC-1105): numbered under the pictured limit and
//! stamped at the press, covered as a hold's release is, and written once, only after its last
//! exclude and the screen watch's start. Its custody permit rides the cover, so the box's words
//! are claimed once written and come home by custody's rules otherwise; an end before the write
//! writes nothing and gives the permit back. Dormant: no view ticks the check while
//! `TYPED_SCREEN` is off.

use std::time::Instant;

use kumochi_protocol::geometry::ReleasePointer;
use kumochi_protocol::message::{CaptureFor, LeaseGeneration, RunOrigin};
use kumochi_shell_core::custody::Source;
use kumochi_shell_core::link::Outgoing;
use kumochi_shell_core::presence::typing::{Decision, ScreenCheck, Ticked, Unpictured};
use kumochi_shell_core::runs::Claimed;
use kumochi_shell_core::strings::Text;

use super::super::{Admission, Scenes, Shell};
use super::Visit;
use super::boxed::{BoxTold, Covering, OwedPermit, Route, refusal};

/// A pictured send from `visit`'s box on `pair`, waiting for its cover and the watch's start.
/// No `Debug`: it carries the words and where the pointer was.
pub(super) struct ScreenSend {
    visit: Visit,
    pair: u64,
    turn: u32,
    words: String,
    /// Where the box pressed: the write's clear goes there.
    source: Source,
    owed: OwedPermit,
    ticked: Ticked,
    /// The check it used: the write goes only while it stands, and Esc gives it back.
    check: ScreenCheck,
    t_qpc: u64,
    pointer: ReleasePointer,
    /// The input counter after the last exclude, once covered.
    excluded_qpc: Option<u64>,
}

/// The box's check at a decided send: `Ok` asks for the screen, `Err` refuses the send, and none
/// leaves it plain. With no offer now a ticked check is spent, and a send that would go refused.
pub(super) fn taken(
    check: &mut Option<ScreenCheck>,
    now: Option<ScreenCheck>,
    decision: &Decision,
) -> Option<Result<(Ticked, ScreenCheck), Unpictured>> {
    let ticked = (*check)?;
    let Some(now) = now else {
        *check = None;
        return matches!(decision, Decision::Now | Decision::Wait | Decision::Ask(_))
            .then_some(Err(Unpictured::Moved));
    };
    ScreenCheck::take(check, now, decision)
        .map(|taken| taken.map(|ticked_now| (ticked_now, ticked)))
}

impl ScreenSend {
    /// Its press, by its pair and permit.
    pub(super) fn press(&self) -> (u64, Option<u64>) {
        (self.pair, self.owed.id())
    }
}

impl Shell {
    /// The check the box's context would be ticked as now; none while no screen is offered.
    pub(super) fn screen_now(&self) -> Option<ScreenCheck> {
        self.typed_offer().map(|offer| ScreenCheck {
            target: offer.target.1,
            pair: offer.session,
            choice: offer.choice,
            notice: offer.revision,
        })
    }

    /// Ticks the check under the current offer, or unticks it. Ticking takes nothing.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether the box ticked the check"
    )]
    pub(super) fn tick_screen(&mut self, on: bool) {
        let now = if on { self.screen_now() } else { None };
        self.chat.0.borrow_mut().compose.screen = now;
    }

    /// Whether a pictured send waits for its cover, which Esc stops.
    pub(in crate::platform::shell) fn covering(&self) -> bool {
        self.chat.0.borrow().compose.covering.is_some()
    }

    /// A send custody let go with the check ticked: refused here, or numbered, stamped and covered.
    pub(super) fn typed_screen_send(&mut self, covering: Covering, now: Instant) {
        let Covering {
            visit,
            source,
            words,
            owed,
            ticked,
            check,
        } = covering;
        let turn = self.chat.runs().pictured_turn(&words);
        let turn = match turn {
            Ok(turn) => turn,
            Err(refused) => {
                let text = refusal(refused);
                return self.chat.0.borrow_mut().unsent(owed, source.editor, text);
            }
        };
        let pair = self.open_session().map(|session| session.generation());
        let t_qpc = self.counter.and_then(|read| u64::try_from(read()).ok());
        let pointer = match &self.scenes {
            Scenes::Drawn(drawings) => (drawings.cursor)().map(|(point, _)| ReleasePointer(point)),
            Scenes::Refused(_) => None,
        };
        let (Some(pair), Some(t_qpc), Some(pointer)) = (pair, t_qpc, pointer) else {
            let text = Some(Text::TypedScreenFailed);
            return self.chat.0.borrow_mut().unsent(owed, source.editor, text);
        };
        self.chat.0.borrow_mut().compose.covering = Some(ScreenSend {
            visit,
            pair,
            turn,
            words,
            source,
            owed,
            ticked,
            check,
            t_qpc,
            pointer,
            excluded_qpc: None,
        });
        if self
            .request_capture(CaptureFor::Turn(turn), Admission::Typed, now)
            .is_err()
        {
            self.typed_uncovered(turn);
        }
    }

    /// Presence is covered for `turn`'s send: the input counter read now, after the last exclude,
    /// stamps it. False, its send refused, when it can't be read; false too once none waits.
    pub(in crate::platform::shell) fn typed_covered(&mut self, turn: u32) -> bool {
        let read = self.counter.and_then(|read| u64::try_from(read()).ok());
        let mut m = self.chat.0.borrow_mut();
        let Some(send) = (m.compose.covering.as_mut()).filter(|send| send.turn == turn) else {
            return false;
        };
        send.excluded_qpc = read;
        drop(m);
        if read.is_none() {
            self.typed_uncovered(turn);
        }
        read.is_some()
    }

    /// The screen watch started for `turn`'s send when `started`: its words go once, as the turn
    /// they were numbered and while its check stands, or it is refused and `lease` goes back.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether the host started the watch"
    )]
    pub(in crate::platform::shell) fn typed_watched(
        &mut self,
        turn: u32,
        lease: LeaseGeneration,
        started: bool,
        now: Instant,
    ) {
        let Some(ScreenSend {
            pair,
            words,
            source,
            owed,
            ticked,
            t_qpc,
            pointer,
            excluded_qpc,
            check,
            ..
        }) = self.take_covering(turn)
        else {
            return;
        };
        let session = (self.open_session()).filter(|session| session.generation() == pair);
        let stands = (self.screen_now()).is_some_and(|now| check.stands(now));
        let (Some(session), Some(excluded_qpc), true, true) =
            (session, excluded_qpc, started, stands)
        else {
            return self.typed_refused(turn, owed, source, lease);
        };
        let release = ticked.release(lease, t_qpc, excluded_qpc, pointer);
        let audio = self.link.audio_session();
        let sent = {
            let mut m = self.chat.0.borrow_mut();
            let to = self.reader(&m, Route::Box);
            let audience = m.compose.boxes.custody.goes(owed.permit(), &to);
            let app = m.compose.boxes.app_with(owed.permit());
            audience.is_some_and(|audience| {
                m.runs.pictured_turn(&words) == Ok(turn)
                    && (m.runs)
                        .submit_claimed(
                            &words,
                            audio,
                            Claimed::Pictured(release),
                            &audience,
                            |message| {
                                (self.link).send_data(&session, Outgoing::linked(message, app))
                            },
                        )
                        .is_ok()
            })
        };
        if !sent {
            return self.typed_refused(turn, owed, source, lease);
        }
        self.capture.publish(lease, pair, CaptureFor::Turn(turn));
        let mut m = self.chat.0.borrow_mut();
        m.compose.pictured = Some((pair, turn, source.editor));
        let clear = m.sent(owed.take(), turn, words.as_str().into()).clear;
        if let Some(write) = clear {
            m.tell(BoxTold::Clear { write, sent: words });
        }
        drop(m);
        self.typed_gave_way(now);
    }

    /// `turn`'s send ended before it went: refused, its words kept. False when none waited.
    pub(in crate::platform::shell) fn typed_uncovered(&mut self, turn: u32) -> bool {
        let Some(send) = self.take_covering(turn) else {
            return false;
        };
        self.drive(|driver| driver.marks_dropped_for(RunOrigin::Typed { turn }));
        let text = Some(Text::TypedScreenFailed);
        self.chat
            .0
            .borrow_mut()
            .unsent(send.owed, send.source.editor, text);
        true
    }

    /// Esc, or an image that came, before a pictured send went: nothing is written, the lease goes
    /// back, and the box keeps its words and its check. False when no send was covering.
    pub(super) fn cancel_cover(&mut self) -> bool {
        let Some(send) = self.chat.0.borrow_mut().compose.covering.take() else {
            return false;
        };
        self.capture.revoke();
        self.drive(|driver| driver.marks_dropped_for(RunOrigin::Typed { turn: send.turn }));
        let mut m = self.chat.0.borrow_mut();
        m.compose.screen = Some(send.check);
        m.unsent(send.owed, send.source.editor, None);
        true
    }

    /// The check stands only under a current offer in the context it was ticked in, and a covering
    /// send only while its visit and pair do and its image doesn't change.
    pub(super) fn screen_settle(&mut self) {
        let m = self.chat.0.borrow();
        if m.compose.screen.is_none() && m.compose.covering.is_none() {
            return;
        }
        let recalled = (m.compose.covering.as_ref()).is_some_and(|send| m.recalled(&send.owed));
        drop(m);
        if recalled {
            self.cancel_cover();
        }
        let now = self.screen_now();
        let pair = self.open_session().map(|session| session.generation());
        let ended = {
            let mut m = self.chat.0.borrow_mut();
            m.compose.screen =
                (m.compose.screen).filter(|check| now.is_some_and(|now| check.stands(now)));
            let visit = m.visit.clone();
            (m.compose.covering.as_ref())
                .filter(|send| visit.as_ref() != Some(&send.visit) || pair != Some(send.pair))
                .map(|send| send.turn)
        };
        if let Some(turn) = ended {
            self.typed_uncovered(turn);
            self.capture.revoke();
        }
    }

    /// Runs `during` with the cover's guard lifted, its send and permit kept aside meanwhile.
    #[cfg(test)]
    pub(in crate::platform::shell) fn without_cover_for_tests(
        &mut self,
        during: impl FnOnce(&mut Self),
    ) {
        let covering = self.chat.0.borrow_mut().compose.covering.take();
        during(self);
        self.chat.0.borrow_mut().compose.covering = covering;
    }

    fn take_covering(&mut self, turn: u32) -> Option<ScreenSend> {
        (self.chat.0.borrow_mut().compose.covering).take_if(|send| send.turn == turn)
    }

    /// A covered send that didn't go: its lease goes back unseen, and its permit to custody.
    fn typed_refused(&mut self, turn: u32, owed: OwedPermit, at: Source, lease: LeaseGeneration) {
        self.capture.revoked(lease);
        self.drive(|driver| driver.marks_dropped_for(RunOrigin::Typed { turn }));
        let text = Some(Text::TypedScreenFailed);
        self.chat.0.borrow_mut().unsent(owed, at.editor, text);
    }
}
