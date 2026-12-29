//! Turns sent from a box under input custody, which holds their words until its own rules settle
//! them. `Runs` keeps only what Retry needs.

use std::fmt;

use kumochi_protocol::message::{
    AudioSession, ConnectionKind, DataToBrain, Phase, RepeatHow, RunId, RunOrigin, ScreenChoice,
    ScreenRecipient, ThreadId, ThreadRow, UserError, WorkingTask,
};

use super::{
    ATTACHED_OVERHEAD, CarryOn, Refused, RepeatDecision, RepeatRefusal, Runs, TaskReplacement,
    UNPROVEN,
};
use crate::custody::{Audience, End, Facts, Heard, Kind, Reader};
use crate::link::SendDenied;
use crate::presence::typing::{Admission, Pictured};
use crate::threads::chat::Connected;

/// The frame a claimed turn goes as.
pub enum Claimed {
    Plain,
    /// The replacement the user confirmed.
    Replacing(TaskReplacement),
    /// With the screen its cover released.
    Pictured(Pictured),
    /// With the image the link uploads before it, for the model it was attached for.
    Attached(ScreenRecipient),
    /// The stopped task's Carry on, as `task` showed it, with the replacement confirmed if it
    /// stops another task.
    CarryOn {
        task: ThreadRow,
        action: CarryOn,
        consent: Option<TaskReplacement>,
    },
    /// The asked repeat, as its page offers it now, with the working task it stops confirmed.
    Repeat {
        offered: Option<RepeatHow>,
        confirmed: Option<WorkingTask>,
    },
}

impl fmt::Debug for Claimed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Plain => "Plain",
            Self::Replacing(_) => "Replacing",
            Self::Pictured(_) => "Pictured",
            Self::Attached(_) => "Attached",
            Self::CarryOn { .. } => "CarryOn",
            Self::Repeat { .. } => "Repeat",
        })
    }
}

/// `message`, a turn's words, as only the model on this computer or the one they were `sent_on`
/// to may have them. A picture's choice says it already, and the brain knows whose a stored turn's
/// were.
fn for_local(message: DataToBrain, sent_on: Option<ScreenRecipient>) -> DataToBrain {
    match message {
        DataToBrain::TextSubmit {
            turn,
            screen: ScreenChoice::None,
            thread,
            text,
        } => DataToBrain::LocalText {
            turn,
            thread,
            working: None,
            sent_on,
            text,
        },
        DataToBrain::ReplaceTask {
            turn,
            target,
            working,
            text,
        } => DataToBrain::LocalText {
            turn,
            thread: target,
            working: Some(working),
            sent_on,
            text,
        },
        DataToBrain::Repeat {
            turn,
            thread,
            event,
            how,
            working,
        } if let Some(sent_on) = sent_on => DataToBrain::RepeatSentOn {
            turn,
            thread,
            event,
            how,
            working,
            sent_on,
        },
        other => other,
    }
}

impl Runs {
    /// Sends `text` as `frame` says, and returns its turn. Custody holds the words from here: a
    /// refusal or an unkept end gives nothing back through [`Runs::refused`] or
    /// `Applied::restore`. Words for the model on this computer go with their `audience`, so the
    /// brain never gives them to another cloud model picked before it takes them.
    ///
    /// # Errors
    /// [`Refused`] says why the turn wasn't sent.
    pub fn submit_claimed(
        &mut self,
        text: &str,
        audio: AudioSession,
        frame: Claimed,
        audience: &Audience,
        send: impl FnOnce(DataToBrain) -> Result<(), SendDenied>,
    ) -> Result<u32, Refused> {
        let send = |message| {
            send(match audience {
                Audience::Any => message,
                Audience::Local => for_local(message, None),
                Audience::SentOn(to) => for_local(message, Some(to.clone())),
            })
        };
        match frame {
            Claimed::Plain => self.submit_with_audio(text, audio, send)?,
            Claimed::Replacing(offer) => self.confirm_task_replacement(offer, text, audio, send)?,
            Claimed::Pictured(Pictured(release)) => {
                let release = Box::new(release);
                let screen = match audience {
                    Audience::SentOn(to) => ScreenChoice::ScreenSentOn(release, to.clone()),
                    Audience::Any | Audience::Local => ScreenChoice::Screen(release),
                };
                self.submit_typed(text, audio, screen, send)?;
            }
            Claimed::Attached(to) => {
                let screen = match audience {
                    Audience::SentOn(agreed) if *agreed == to => ScreenChoice::AttachedSentOn(to),
                    Audience::Any => ScreenChoice::Attached(to),
                    Audience::Local if to.connection == ConnectionKind::LocalChat => {
                        ScreenChoice::Attached(to)
                    }
                    // The words may not go where the image does.
                    Audience::Local | Audience::SentOn(_) => return Err(Refused::Busy),
                };
                self.submit_typed(text, audio, screen, send)?;
            }
            Claimed::CarryOn {
                task,
                action,
                consent,
            } => self.carry_on(&task, action, text, consent, audio, send)?,
            Claimed::Repeat { offered, confirmed } => {
                let decided = self.decide_repeat(Admission::Proceed, |_| offered, confirmed, send);
                if decided != RepeatDecision::Sent {
                    // Its row says why; one still asked was taken by a working task meanwhile.
                    self.refuse_asked_repeat(RepeatRefusal::Busy);
                    return Err(Refused::Busy);
                }
            }
        }
        if let Some(sent) = self.submitted.back_mut() {
            sent.claimed = true;
        }
        Ok(self.turns_sent)
    }

    /// Whether [`Runs::submit_claimed`] would send `text` now as a `kind` press's frame, or as the
    /// replacement `consent` confirms when given, changing nothing. Read before a send cuts
    /// speech, so a refused one stops none.
    ///
    /// # Errors
    /// [`Refused`] says why the turn wouldn't be sent.
    pub fn check_claimed(
        &self,
        text: &str,
        kind: Kind,
        consent: Option<&TaskReplacement>,
    ) -> Result<(), Refused> {
        let Some(offer) = consent else {
            return match kind {
                Kind::Pictured => self.pictured_turn(text).map(drop),
                Kind::Attached => self.unasked_turn(text, ATTACHED_OVERHEAD).map(drop),
                Kind::Plain | Kind::Canned => self.check_draft(text),
            };
        };
        if !self.replacement_matches(offer)
            || offer.draft.as_str() != text
            || self.next_turn(text)? != offer.turn
        {
            return Err(Refused::Busy);
        }
        Ok(())
    }

    /// What a box press reads from `Runs` now, beside the pair's `admission` and the tasks whose
    /// card needs the user.
    pub fn facts<'a>(
        &self,
        admission: Admission,
        needs_you: &'a [ThreadId],
        to: Reader,
        connected: Connected,
    ) -> Facts<'a> {
        Facts {
            pair: self.connection,
            admission,
            main: self.main,
            turn: self.turns_sent.saturating_add(1),
            working: self.hold_warning(),
            needs_you,
            to,
            connected,
        }
    }

    /// `pair`'s run state as custody hears it. Only the brain's word that it never kept the turn
    /// makes a failure bring a claimed turn's words home; the error alone can't say it, since a kept
    /// turn's answer may fail with the same one.
    pub fn heard(
        &self,
        pair: u64,
        run: RunId,
        thread: ThreadId,
        phase: Phase,
        error: Option<&UserError>,
        origin: Option<RunOrigin>,
    ) -> Option<Heard> {
        let end = match phase {
            Phase::Thinking => {
                let Some(RunOrigin::Typed { turn }) = origin else {
                    return None;
                };
                return Some(Heard::Named {
                    pair,
                    turn,
                    run,
                    thread,
                });
            }
            Phase::Answering => return Some(Heard::Answering { pair, run, thread }),
            Phase::Listening | Phase::Transcribing => return None,
            Phase::Done => End::Done,
            Phase::Interrupted => End::Other,
            Phase::Failed if self.unkept != Some(run) => End::Other,
            Phase::Failed if error.is_some_and(|error| UNPROVEN.contains(&error.key())) => {
                End::UnkeptLocal
            }
            Phase::Failed => End::Unkept,
        };
        Some(Heard::Ended {
            pair,
            run,
            thread,
            end,
        })
    }
}
