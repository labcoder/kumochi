//! What a typed send may do, and what its answer means, without a window or input widget.

use kumochi_protocol::geometry::{DisplayId, ReleasePointer};
use kumochi_protocol::message::{LeaseGeneration, NoticeRevision, TypedRelease};

use crate::link::{LinkHandle, SendDenied, Session};
use crate::runs::{Refused, Runs, TaskReplacement};
use crate::strings::Text;

/// What pressing Enter can do before the caller cancels voice or reads the draft.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    /// The caller can cancel voice and attempt the submit.
    Proceed,
    /// No eligible session or notice.
    Ignore,
    /// The pair opens to turns at its [`crate::link::LinkEvent::TextReady`]; keep the draft and
    /// submit then.
    Wait,
    /// The session cannot accept a draft now.
    Refused(Text),
}

/// Checks the current session without dismissing voice or touching the draft.
pub fn admit(link: &LinkHandle, session: Option<&Session>) -> Admission {
    // Waiting is read first: an acknowledgement landing between the reads then still admits.
    if session.is_some_and(|session| link.awaits_text_ready(session)) {
        Admission::Wait
    } else if link.admits_text(session) {
        Admission::Proceed
    } else if session.is_some() {
        Admission::Refused(Text::TurnBusy)
    } else {
        Admission::Ignore
    }
}

/// The notice changes from a typed submission or retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submission {
    /// The draft was queued; prior notices can be cleared.
    Sent,
    /// No draft was sent; prior notices stay.
    Blank,
    /// Show the local refusal without replacing the shared error.
    Refused(Text),
}

impl From<Result<(), Refused>> for Submission {
    fn from(result: Result<(), Refused>) -> Self {
        match result {
            Ok(()) => Self::Sent,
            Err(Refused::Blank) => Self::Blank,
            Err(Refused::Busy) => Self::Refused(Text::TurnBusy),
            Err(Refused::Offline) => Self::Refused(Text::TurnOffline),
            Err(Refused::TooLong) => Self::Refused(Text::TurnTooLong),
        }
    }
}

/// What one press of Send does, decided once over the pair, the target and the working task, so
/// Kumo's chat and a task's box ask the same question.
#[derive(Debug)]
pub enum Decision {
    /// Send it now with [`submit`].
    Now,
    /// Sending stops this working task: ask first, naming [`TaskReplacement::working`]. Only
    /// [`Runs::confirm_task_replacement`] sends it, and the question closes, stopping nothing,
    /// once [`Runs::replacement_stands`] is false.
    Ask(TaskReplacement),
    /// The pair opens to turns at its [`crate::link::LinkEvent::TextReady`]: decide again then.
    Wait,
    /// Keep the draft and show this.
    Refused(Text),
    /// Nothing to send, or nowhere to send it: nothing changes.
    Ignore,
}

/// Decides a send of `draft` from the pair's [`admit`] and the runs, changing nothing.
pub fn decide(runs: &Runs, admission: Admission, draft: &str) -> Decision {
    match (admission, runs.offer_task_replacement(draft)) {
        (_, Err(Refused::Blank)) | (Admission::Ignore, _) => Decision::Ignore,
        (Admission::Refused(text), _) => Decision::Refused(text),
        (_, Err(refused)) => match Submission::from(Err(refused)) {
            Submission::Refused(text) => Decision::Refused(text),
            Submission::Sent | Submission::Blank => Decision::Ignore,
        },
        (Admission::Wait, _) => Decision::Wait,
        (Admission::Proceed, Ok(None)) => Decision::Now,
        (Admission::Proceed, Ok(Some(offer))) => Decision::Ask(offer),
    }
}

/// A typed send's one-shot screen check, ticked for one target on one pair, under one link
/// choice and the screen offer of `notice`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenCheck {
    /// [`Runs::revision`] when ticked.
    pub target: u64,
    /// [`Runs::chat_clears`] when ticked.
    pub clears: u64,
    /// The pair's [`Session::generation`].
    pub pair: u64,
    /// [`LinkHandle::choice_revision`].
    pub choice: u64,
    /// The offer the check was ticked under.
    pub notice: NoticeRevision,
}

impl ScreenCheck {
    /// Whether the check still stands at `now`: another target, pair or link choice, or its chat
    /// cleared, clears it. A moved offer doesn't; it refuses the send instead.
    pub fn stands(self, now: Self) -> bool {
        Self {
            notice: now.notice,
            ..self
        } == now
    }

    /// The check's one use, at a send decided in context `now`. `Now` takes it under the offer
    /// it was ticked under, in the context it was ticked in. A send that would go now or later is
    /// refused otherwise, so a plain send never follows a ticked check: `Ask` because a
    /// replacement carries no screen, and any of the three in a moved context. In its own context
    /// `Ask`, `Wait` and `Ignore` keep it; `Refused`, or `Ignore` in another context, clears it.
    pub fn take(
        check: &mut Option<Self>,
        now: Self,
        decision: &Decision,
    ) -> Option<Result<Ticked, Unpictured>> {
        let ticked = (*check)?;
        let stands = ticked.stands(now);
        let taken = match decision {
            Decision::Now if stands && ticked.notice == now.notice => {
                Some(Ok(Ticked(ticked.notice)))
            }
            Decision::Wait | Decision::Ignore if stands => return None,
            Decision::Ask(_) if stands => return Some(Err(Unpictured::Working)),
            Decision::Now | Decision::Wait | Decision::Ask(_) => Some(Err(Unpictured::Moved)),
            Decision::Refused(_) | Decision::Ignore => None,
        };
        *check = None;
        taken
    }
}

/// Why a send decided with the check ticked can't ask for the screen: refuse it locally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unpictured {
    /// The screen offer, or the target, pair or link choice, moved since the check was ticked.
    Moved,
    /// It would replace a working task, and a replacement carries no screen.
    Working,
}

/// A `Now` send's used-up check, under the offer it was ticked under.
#[derive(Debug, PartialEq, Eq)]
pub struct Ticked(NoticeRevision);

impl Ticked {
    /// The release [`Runs::submit_claimed`] sends pictured once the screen is covered.
    pub fn release(
        self,
        lease: LeaseGeneration,
        t_qpc: u64,
        excluded_qpc: u64,
        pointer: ReleasePointer,
        display: Option<DisplayId>,
    ) -> Pictured {
        Pictured(TypedRelease {
            lease,
            t_qpc,
            excluded_qpc,
            pointer,
            display,
            notice: self.0,
        })
    }
}

/// A covered screen's release under a used-up check; only [`Ticked::release`] builds one.
#[derive(Debug, PartialEq, Eq)]
pub struct Pictured(pub(crate) TypedRelease);

/// Submits through the same pair used for admission. Only `Sent` lets the caller clear the draft.
pub fn submit(
    runs: &mut Runs,
    link: &LinkHandle,
    session: Option<&Session>,
    draft: &str,
) -> Submission {
    runs.submit_with_audio(draft, link.audio_session(), |turn| {
        session.map_or(Err(SendDenied::Offline), |session| {
            link.send_data(session, turn)
        })
    })
    .into()
}

#[cfg(test)]
mod tests;
