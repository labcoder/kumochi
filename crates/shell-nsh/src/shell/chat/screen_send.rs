//! A typed send that asks for the screen (OSC-1105): numbered under the pictured limit and
//! stamped at the press, covered as a hold's release is, and written once, only after its last
//! exclude and the screen watch's start. Its custody permit rides the cover, so the box's words
//! are claimed once written and come home by custody's rules otherwise; an end before the write
//! writes nothing and gives the permit back. The pump owns the check; the box ticks only the offer
//! it drew and presses with the check it showed.

use std::time::Instant;

use kumochi_protocol::constants::TYPED_SCREEN;
use kumochi_protocol::geometry::{DisplayId, ReleasePointer};
use kumochi_protocol::message::{CaptureFor, LeaseGeneration, RunOrigin, ThreadId};
use kumochi_shell_core::custody::{EditorId, SlotKey, Source};
use kumochi_shell_core::grants::{Access, Grant};
use kumochi_shell_core::link::Outgoing;
use kumochi_shell_core::platform::screen_watch::Changed;
use kumochi_shell_core::presence::typing::{Decision, ScreenCheck, Ticked, Unpictured};
use kumochi_shell_core::runs::{Claimed, ScreenNotice};
use kumochi_shell_core::strings::Text;

use super::super::{Admission, KeysLoss, KeysState, Shell};
use super::attach::Seen;
use super::boxed::{BoxTold, Covering, OwedPermit, Route, refusal};
use super::{Model, Visit};

/// Whether this build's box ever offers the screen.
const SHIPPED: bool = TYPED_SCREEN && kumochi_shell_core::platform::CAPTURES_DISPLAYS;

/// What the box asks about including the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScreenInput {
    /// The screen button, under the offer it was drawn for.
    Include(ScreenCheck),
    /// The button again, or the chip's remove button.
    Remove,
}

/// Why the next message can't include the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScreenWhy {
    /// The target's model takes no screenshot, or no offer covers it.
    Model,
    NotReady,
    /// The show-screen switch reads as off without being known to be saved off.
    Setting,
    /// Chat is open as a window, which no capture covers yet.
    Window,
    /// The message has an image, or one is being chosen, and carries at most one picture.
    Image,
    /// As `Image`, for several.
    Images,
    /// The system's Screen Recording permission read as off.
    Recording,
    /// The keys are lost for want of Input Monitoring, and no screen watch starts without them.
    Keys,
    /// As `Keys`, where Input Monitoring's row already reads on: only a reopen brings them back.
    Reopen,
}

impl ScreenWhy {
    pub(crate) fn text(self) -> Text {
        match self {
            Self::Model => Text::TypedScreenModel,
            Self::NotReady => Text::TypedScreenNotReady,
            Self::Setting => Text::TypedScreenSetting,
            Self::Window => Text::TypedScreenWindow,
            Self::Image => Text::TypedScreenImage,
            Self::Images => Text::TypedScreenImages,
            Self::Recording => Text::TypedScreenRecording,
            Self::Keys => Text::TypedScreenKeys,
            Self::Reopen => Text::TypedScreenReopen,
        }
    }
}

/// The box's screen button and its chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScreenShown {
    /// What a press of the button ticks, or why it is off.
    pub(crate) offer: Result<ScreenCheck, ScreenWhy>,
    /// The check the next message, or the one being covered, includes the screen under.
    pub(crate) included: Option<ScreenCheck>,
    /// The screen this conversation's message included was dropped.
    pub(crate) gone: Option<Text>,
    /// The system refused the last screenshot, as [`Shell::screen_drawn`] found: the button says
    /// so and a press still ticks it, since only a send finds out whether one goes now.
    pub(crate) refused: bool,
}

/// What a pictured press pointed at. No `Debug`: it carries where the pointer was.
pub(super) struct Aim {
    /// Set once the displays change: the pointer's place may then be another one's.
    displays: Changed,
    t_qpc: u64,
    pointer: ReleasePointer,
    /// The display the pointer was on, where the system names one.
    display: Option<DisplayId>,
}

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
    aim: Aim,
    /// The input counter after the last exclude, once covered.
    excluded_qpc: Option<u64>,
}

/// A pictured send written on `pair` as `turn` from `editor`'s box, under the check it used.
pub(super) struct Pictured {
    pub(super) pair: u64,
    pub(super) turn: u32,
    pub(super) editor: EditorId,
    pub(super) check: ScreenCheck,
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

    pub(super) fn check(&self) -> ScreenCheck {
        self.check
    }
}

impl Model {
    /// What the box shows of the screen while its settled context offers `offered`.
    pub(super) fn screen_shown(
        &self,
        offered: Option<Result<ScreenCheck, ScreenWhy>>,
    ) -> Option<ScreenShown> {
        let slot = self.compose.boxes.custody.box_slot();
        let image = self.compose.imaged(slot);
        offered.map(|offer| ScreenShown {
            offer: offer.and_then(|check| {
                if image {
                    let several =
                        slot.is_some_and(|slot| self.compose.attached.shown(slot).len() > 1);
                    Err(if several {
                        ScreenWhy::Images
                    } else {
                        ScreenWhy::Image
                    })
                } else {
                    Ok(check)
                }
            }),
            included: self.compose.included(),
            gone: slot
                .is_some_and(|slot| self.compose.screen_gone.contains(&slot))
                .then_some(Text::TypedScreenRemoved),
            refused: false,
        })
    }
}

impl Model {
    /// The words of a pictured send the person stopped came home: once they are the untouched draft
    /// again its check is back with them and nothing is said, as Esc before the write leaves both.
    /// Words that wait behind Restore, or beside an image or a check ticked elsewhere, lose it and
    /// say so.
    fn stopped_settle(&mut self) {
        let compose = &mut self.compose;
        let custody = &mut compose.boxes.custody;
        let settled = |stopped: &mut (SlotKey, ScreenCheck)| !custody.carrying(stopped.0);
        let Some((slot, check)) = compose.stopped.take_if(settled) else {
            return;
        };
        // shortcut: a hold's words coming home here in the same gap would get the check too, shown
        // before anything is sent; have `box_heard` name the words that came if that's ever seen.
        let back = custody.given_back(slot).is_some();
        custody.end_given_back(slot);
        let waits = custody.held(slot).is_some();
        let image = compose.imaged(Some(slot));
        if back && !image && compose.screen.is_none() {
            compose.screen = Some(check);
            compose.screen_at = Some(slot);
        } else if (back || waits) && (compose.screen.is_none() || compose.screen_at != Some(slot)) {
            compose.screen_gone.push(slot);
        }
    }
}

impl Shell {
    /// What `m`'s box draws of the screen: [`Model::screen_shown`], and whether the system refused
    /// the last screenshot.
    pub(super) fn screen_drawn(
        &self,
        m: &Model,
        offered: Option<Result<ScreenCheck, ScreenWhy>>,
    ) -> Option<ScreenShown> {
        let refused = self.recording_refused();
        (m.screen_shown(offered)).map(|shown| ScreenShown { refused, ..shown })
    }

    /// The check the box's context would be ticked as now; none while no screen is offered.
    pub(super) fn screen_now(&self) -> Option<ScreenCheck> {
        self.typed_offer().map(|offer| ScreenCheck {
            target: offer.target.1,
            clears: self.chat.runs().chat_clears(),
            pair: offer.session,
            choice: offer.choice,
            notice: offer.revision,
        })
    }

    /// What the box can tick now, its image aside, or why not; none where typed messages never
    /// include the screen.
    pub(in crate::platform::shell) fn screen_offered(
        &self,
    ) -> Option<Result<ScreenCheck, ScreenWhy>> {
        #[cfg(test)]
        let on = (self.chat.0.borrow().compose.typed_screen).unwrap_or(SHIPPED);
        #[cfg(not(test))]
        let on = SHIPPED;
        if !on {
            return None;
        }
        // `takes`: the model takes pictures and the setting is saved.
        let (why, takes) = match self.chat.screen_runs() {
            None => (ScreenWhy::NotReady, false),
            Some(runs) => match runs.typed_screen_notice(runs.screen_target(&self.prefs)) {
                ScreenNotice::Hidden => return None,
                ScreenNotice::ModelCantSee(_) | ScreenNotice::OwnModel => (ScreenWhy::Model, false),
                ScreenNotice::TurnedOff => (ScreenWhy::Setting, false),
                ScreenNotice::On(_) => (ScreenWhy::NotReady, true),
                ScreenNotice::NotReady => (ScreenWhy::NotReady, false),
            },
        };
        if self.popout().is_some() {
            return Some(Err(ScreenWhy::Window));
        }
        // A permission is named only where granting it would help, and only by a read that said
        // off: unread or failed, the worker's own check decides at the send.
        if takes {
            if self.recording_off() {
                return Some(Err(ScreenWhy::Recording));
            }
            if self.keys.state == KeysState::Lost(KeysLoss::NotGranted) {
                let allowed = self.grants.row(Grant::Keys);
                let allowed = allowed.is_some_and(|row| row.seen.access == Access::On);
                return Some(Err(if allowed {
                    ScreenWhy::Reopen
                } else {
                    ScreenWhy::Keys
                }));
            }
        }
        Some(self.screen_now().ok_or(why))
    }

    /// Ticks the check only under the offer the box drew, or drops it, with a send that waits or
    /// covers under it. Ticking takes nothing.
    pub(super) fn screen_input(&mut self, input: ScreenInput) {
        let included = self.chat.0.borrow().compose.included();
        let check = match input {
            ScreenInput::Include(check) => {
                let offered = self.screen_offered();
                let shown = self.chat.0.borrow().screen_shown(offered);
                if included.is_some() || shown.is_none_or(|shown| shown.offer != Ok(check)) {
                    return;
                }
                Some(check)
            }
            ScreenInput::Remove => {
                self.cancel_cover();
                None
            }
        };
        let mut m = self.chat.0.borrow_mut();
        let slot = m.compose.boxes.custody.box_slot();
        m.compose.screen = check;
        m.compose.screen_at = slot;
        m.compose.screen_gone.retain(|gone| Some(*gone) != slot);
        if check != included
            && let Some(slot) = slot
        {
            m.attach_changed(slot);
        }
    }

    /// Whether a pictured send waits for its cover, which Esc stops.
    pub(in crate::platform::shell) fn covering(&self) -> bool {
        self.chat.0.borrow().compose.covering.is_some()
    }

    /// What `seen`'s press pointed at as its box posted it; none when the press couldn't read it.
    /// Only the display marker is read here, the one the pump holds as it takes the press: a
    /// change of displays from when the press was queued has set it, which refuses the send. The
    /// brain refuses a stamp that is too old.
    pub(super) fn aim(&self, seen: Seen) -> Option<Aim> {
        let displays = self.display.clone()?;
        let (t_qpc, pointer, display) = seen.aim?;
        Some(Aim {
            displays,
            t_qpc,
            pointer,
            display,
        })
    }

    /// `aim` as its send goes on after a wait, stamped again and never aimed again.
    pub(super) fn waited(&self, aim: Option<Aim>) -> Option<Aim> {
        let (aim, t_qpc) = aim.zip(self.input_count())?;
        Some(Aim { t_qpc, ..aim })
    }

    fn input_count(&self) -> Option<u64> {
        self.counter.and_then(|read| u64::try_from(read()).ok())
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
            aim,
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
        // From here on the capture's watch hears a change of displays.
        let aim = aim.filter(|aim| !aim.displays.is_set());
        let (Some(pair), Some(aim)) = (pair, aim) else {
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
            aim,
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
        let read = self.input_count();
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
            aim,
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
        let release = ticked.release(lease, aim.t_qpc, excluded_qpc, aim.pointer, aim.display);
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
        m.compose.pictured = Some(Pictured {
            pair,
            turn,
            editor: source.editor,
            check,
        });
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

    /// The brain cleared `thread`: a send being covered for it is taken back. Its check, like any
    /// ticked or drawn before the clear, no longer stands, so the settle drops it and says so.
    pub(in crate::platform::shell) fn screen_cleared(&mut self, thread: ThreadId) {
        if self.chat.runs().thread() == Some(thread) {
            self.cancel_cover();
        }
    }

    /// The check stands only under the very offer it was ticked under, and a covering
    /// send only while its visit and pair do and its image doesn't change.
    pub(super) fn screen_settle(&mut self) {
        self.chat.0.borrow_mut().stopped_settle();
        let m = self.chat.0.borrow();
        if m.compose.screen.is_none() && m.compose.covering.is_none() {
            return;
        }
        let recalled = (m.compose.covering.as_ref()).is_some_and(|send| m.recalled(&send.owed));
        drop(m);
        if recalled {
            self.cancel_cover();
        }
        let offered = self.screen_offered();
        let pair = self.open_session().map(|session| session.generation());
        let ended = {
            let mut m = self.chat.0.borrow_mut();
            let dropped = (m.compose.screen).take_if(|check| offered != Some(Ok(*check)));
            if dropped.is_some() {
                let at = m.compose.screen_at;
                m.compose.screen_gone.extend(at);
            }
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

#[cfg(test)]
use kumochi_shell_core::attach::NoPick;

#[cfg(test)]
impl Shell {
    /// Offers typed messages the screen or not, whatever [`SHIPPED`] says.
    #[expect(clippy::fn_params_excessive_bools, reason = "the switch it stands for")]
    pub(crate) fn offer_typed_screen_for_tests(&self, on: bool) {
        self.chat.0.borrow_mut().compose.typed_screen = Some(on);
    }

    /// The check the box's button would tick now.
    pub(crate) fn screen_now_for_tests(&self) -> Option<ScreenCheck> {
        self.screen_now()
    }

    /// What the last composer shows of the screen, and why its picture button is off.
    pub(crate) fn screen_shown_for_tests(&self) -> (Option<ScreenShown>, Option<NoPick>) {
        let m = self.chat.0.borrow();
        let shown = m.compose.shown.as_ref().expect("the box shows");
        let off = shown.image.as_ref().and_then(|image| image.off);
        (shown.screen, off)
    }
}
