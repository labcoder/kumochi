//! Draw calls: complete-only arguments, closed records and each run's budgets. Every record
//! takes the same path, one at a time, through the call's guard, admission and the store.

use std::mem;
use std::sync::Arc;

use kumochi_protocol::message::{
    DataToShell, MAX_DRAW_STEPS_PER_RUN, RunId, SceneHeader, SceneId, ThreadId,
};
use kumochi_scene::{
    Admission, Begin, Budget, CallState, DrawRecord, End, ErrorCode, FieldPath, Record, SceneState,
    Step, StepError, TokenError, Tokenizer, WireId, check_overlay_draw_record, parse_draw_input,
};

use kumochi_scene::record::Surface;
use kumochi_scene::screen::{drop_authored_style, without_boxes};

use super::io::{Target, Write};
use super::{
    Drawing, Fit, Job, LAYOUT_VERSION, Output, Pend, PrivateScene, RedrawPolicy, StepWait, Wait,
    small,
};
use crate::coordinator::{BuildKey, Effect, Stale};
use crate::dispatch::DrawRecords;
use crate::engines::CallId;

pub(super) enum CompleteArgs<'a> {
    Raw(&'a [u8]),
    Checked(DrawRecords, RedrawPolicy),
    Small {
        build: BuildKey,
        targets: Vec<PrivateScene>,
        args: Vec<u8>,
    },
}

#[derive(Clone, Copy)]
enum RecordSurface {
    OverlayOnly,
    ScreenOffered,
}

/// Hard call ceiling used to size the queue even when the configured limit is lower.
pub(super) const MAX_CALLS_PER_RUN: usize = 16;
/// Records one call may make: a `begin`, the run's whole step budget and an `end`. The next
/// one ends the call as exhausted, after the records before it.
pub(super) const MAX_CALL_RECORDS: usize = MAX_DRAW_STEPS_PER_RUN + 2;
/// Follows a model error while a corrected call can still draw.
const RETRY_HINT: &str = "; drawn lists what this call added, and earlier steps stay as they were; correct this and call draw again";
/// Follows a model error after the call drew steps, so a correction doesn't redraw them.
const DRAWN_RETRY_HINT: &str = "; the steps in drawn are on screen, and earlier steps stay as they were; correct this by drawing only what is missing, with new step and object ids, and call draw again";
/// Follows a complete call whose arguments went on after its records array.
const AFTER_RECORDS_NOTE: &str = "; text after the records array was ignored";
/// Follows a call that drew all its records, so step ids aren't read as the only parts drawn
/// and the step says aren't repeated as a recap.
const COMPLETE_NOTE: &str = "; every object those steps put was accepted for drawing; don't add an unsolicited recap of the drawing, and still answer anything else the user asked";
/// Follows a model error once the run drew its whole step budget but still takes calls.
const FULL_HINT: &str = "; no further step can be drawn in this turn";
/// What everything on screen together can paint, in shapes a model can plan with. The draw
/// prompt says the same, and `the_paint_budget_matches_the_prompt_and_the_paint_caps` ties both
/// numbers to the paint caps.
macro_rules! paint_budget {
    () => {
        "everything on screen can hold about 40 filled circles or ellipses, or a diagram of about 30 boxes with labelled arrows"
    };
}
#[cfg(test)]
pub(super) const PAINT_BUDGET: &str = paint_budget!();
/// Follows a step too large to paint while the run can still draw and earlier steps stay shown.
const PAINT_HINT: &str = concat!(
    "; the picture stays at its last shown step; ",
    paint_budget!(),
    "; use fewer or simpler shapes and call draw again"
);
/// Follows a step too large to paint that left its scene with nothing shown, so it was removed.
const CLEARED_HINT: &str = concat!(
    "; nothing of this scene was shown, so it was removed; ",
    paint_budget!(),
    "; begin a new scene with a new name and fewer or simpler shapes"
);
/// Follows a step whose picture's labels together don't fit the shell's label page.
const LABEL_HINT: &str = "; the picture stays at its last shown step; its labels together are more text than one picture can hold; shorten or drop labels and call draw again";
/// Follows such a step that left its scene with nothing shown, so it was removed.
const LABEL_CLEARED_HINT: &str = "; nothing of this scene was shown, so it was removed; its labels together are more text than one picture can hold; begin a new scene with a new name and shorter or fewer labels";
/// Follows any early stop once the run accepts no further draw call.
const SPENT_HINT: &str = "; no further draw call will be accepted in this turn";
/// Follows each refusal of a screen scene, which no correction of the call can draw.
const NO_PICTURE_NOTE: &str = "; no picture of the user's screen was sent in this turn, so the screen can't be marked; explain in words or draw a card";
const OTHER_DISPLAY_NOTE: &str =
    "; the picture shows a display that can't be marked; explain in words or draw a card";
const SCREEN_OFF_NOTE: &str =
    "; the user turned off sharing the screen; explain in words or draw a card";
const SCREEN_CHANGED_NOTE: &str = "; only the marks were skipped, because the screen may have changed. You still have this turn's screenshot: answer from it in words. Don't mark again this turn and don't ask for an upload. The user can ask again with the screen included, without clicking or typing until the mark appears.";
/// Ends every result of a call in a screen scene, whose boxes are never stored.
const NOT_KEPT_NOTE: &str = "; the marks' positions are not kept after this turn";

/// Why a call ended incomplete. `Display` carries no drawing content or model id.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// A record was rejected; its own step id goes only into the tool result.
    #[error(transparent)]
    Step(StepError),
    /// The arguments weren't one well-formed envelope.
    #[error(transparent)]
    Token(TokenError),
    /// A store operation failed; the steps before it stay.
    #[error("drawing.StoreFailed")]
    Store,
    /// The run's rejected records, its repair round or its calls are spent.
    #[error("drawing.BudgetSpent")]
    Exhausted,
    /// The shell couldn't prepare a step of the call's scene.
    #[error("drawing.PreparationFailed")]
    Failed,
    /// The owner stopped; submitted writes still settle without accepting queued records.
    #[error("drawing.Interrupted")]
    Interrupted,
    /// The shell couldn't paint a step of the call's scene: it held too many shapes.
    #[error("drawing.TooMuchToPaint")]
    TooMuchToPaint {
        /// Nothing of the scene was shown, so it was removed.
        cleared: bool,
    },
    /// The shell couldn't draw a step of the call's scene: its picture's labels together don't
    /// fit the shell's label page.
    #[error("drawing.TooMuchLabelText")]
    TooMuchLabelText {
        /// Nothing of the scene was shown, so it was removed.
        cleared: bool,
    },
    /// A screen scene, but no picture of the user's screen went with the run.
    #[error("drawing.NoScreenPicture")]
    NoScreenPicture,
    /// A screen scene, but the run's picture shows a display the overlay doesn't cover.
    #[error("drawing.OtherDisplay")]
    OtherDisplay,
    /// A screen scene, but the user turned off sharing the screen.
    #[error("drawing.ScreenOff")]
    ScreenOff,
    /// A screen scene the shell skipped, since the user's screen may have changed after the
    /// picture.
    #[error("drawing.ScreenChanged")]
    ScreenChanged,
    /// A refusal from the local create/add vocabulary.
    #[error(transparent)]
    Small(Box<small::SmallError>),
}

/// A call that ended: the steps it drew and, unless it completed, why the rest didn't.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallEnd {
    /// The run.
    pub run: RunId,
    /// The provider's call id.
    pub call: CallId,
    /// The scene it drew in, once it had one.
    pub scene: Option<SceneId>,
    /// The step ids it committed, in order.
    pub drawn: Vec<WireId>,
    /// The step ids it committed whose labels the shell cuts to fit its label page, in order.
    pub shortened: Vec<WireId>,
    pub(super) anonymous: Vec<(WireId, u32)>,
    /// Why it stopped early.
    pub error: Option<CallError>,
    /// What the run still accepts.
    pub remaining: Remaining,
    /// Text after its closed records array was ignored.
    pub after_records: bool,
    /// The shell prepared the last step it committed before its result went.
    pub confirmed: bool,
    /// The picture's size, when the call began a screen scene on it.
    pub picture: Option<[u32; 2]>,
    pub(super) small: Option<Vec<&'static str>>,
}

/// What a run still accepts once one of its calls ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remaining {
    /// Calls that may draw new steps.
    Steps,
    /// Calls, but no new step: the run drew its whole step budget.
    Calls,
    /// No further draw call: the run closed or spent its rejected records, repair round or calls.
    Nothing,
}

impl CallEnd {
    pub(crate) fn omit_live_screen_note(output: &mut String) {
        if output.starts_with("drawn: [")
            && let Some(at) = output.find(SCREEN_CHANGED_NOTE)
            && output[..at].ends_with("; stopped: surface: drawing.ScreenChanged")
        {
            output.replace_range(at..at + SCREEN_CHANGED_NOTE.len(), "");
        }
    }

    /// Every record committed and the call ended properly.
    pub fn complete(&self) -> bool {
        self.error.is_none()
    }

    /// The tool result for the model: step ids, a field path, a code and any known constraint,
    /// never rejected field values.
    /// It carries the model's ids, so it's never logged.
    pub fn tool_text(&self) -> String {
        let name = |id: &WireId| {
            self.anonymous
                .iter()
                .find(|(drawn, _)| drawn == id)
                .map_or_else(
                    || id.as_str().to_owned(),
                    |(_, position)| format!("step {position} of this call"),
                )
        };
        let drawn: Vec<_> = self.drawn.iter().map(name).collect();
        let mut text = format!("drawn: [{}]", drawn.join(", "));
        if !self.shortened.is_empty() {
            let shortened: Vec<_> = self.shortened.iter().map(name).collect();
            text.push_str("; labels cut to fit: [");
            text.push_str(&shortened.join(", "));
            text.push(']');
        }
        if self.after_records {
            text.push_str(AFTER_RECORDS_NOTE);
        }
        if let Some(error) = &self.error {
            let cleared =
                matches!(error, CallError::Step(step) if step.code == ErrorCode::SceneCleared);
            text.push_str("; stopped: ");
            if matches!(
                error,
                CallError::NoScreenPicture
                    | CallError::OtherDisplay
                    | CallError::ScreenOff
                    | CallError::ScreenChanged
            ) {
                text.push_str("surface: ");
            }
            text.push_str(&match error {
                CallError::Step(error) => error.tool_text(),
                CallError::Small(error) => error.tool_text(),
                error => error.to_string(),
            });
            text.push_str(match error {
                CallError::NoScreenPicture => NO_PICTURE_NOTE,
                CallError::OtherDisplay => OTHER_DISPLAY_NOTE,
                CallError::ScreenOff => SCREEN_OFF_NOTE,
                CallError::ScreenChanged => SCREEN_CHANGED_NOTE,
                _ => "",
            });
            if let (Some([width, height]), CallError::Step(step)) = (self.picture, error)
                && step.code == ErrorCode::SizeNotPicture
            {
                text = format!("{text}; the picture is {width} by {height} pixels");
            }
            text.push_str(match (self.remaining, error) {
                (_, CallError::Step(step))
                    if self.small.is_some()
                        && step.code == ErrorCode::OverBudget(Budget::VisibleScenes) =>
                {
                    "; Ask the user to close a drawing to make room."
                }
                (Remaining::Nothing, _) => SPENT_HINT,
                (
                    Remaining::Calls,
                    CallError::Step(_)
                    | CallError::Token(_)
                    | CallError::TooMuchToPaint { .. }
                    | CallError::TooMuchLabelText { .. },
                ) => FULL_HINT,
                (Remaining::Steps, CallError::Step(_) | CallError::Token(_))
                    if self.drawn.is_empty() || cleared =>
                {
                    RETRY_HINT
                }
                (Remaining::Steps, CallError::Step(_) | CallError::Token(_)) => DRAWN_RETRY_HINT,
                (Remaining::Steps, CallError::TooMuchToPaint { cleared: false }) => PAINT_HINT,
                (Remaining::Steps, CallError::TooMuchToPaint { cleared: true }) => CLEARED_HINT,
                (Remaining::Steps, CallError::TooMuchLabelText { cleared: false }) => LABEL_HINT,
                (Remaining::Steps, CallError::TooMuchLabelText { cleared: true }) => {
                    LABEL_CLEARED_HINT
                }
                _ => "",
            });
        } else if self.small.is_none() || !self.drawn.is_empty() {
            text.push_str(if self.anonymous.is_empty() {
                "; complete: drawn lists step ids, not object ids"
            } else {
                "; complete: drawn identifies steps, not objects"
            });
            text.push_str(COMPLETE_NOTE);
        }
        if self.picture.is_some() {
            text.push_str(NOT_KEPT_NOTE);
        }
        if let Some(notes) = &self.small {
            for note in notes {
                text.push_str("; ");
                text.push_str(note);
            }
            text.push_str("; This tool cannot remove existing boxes or arrows.");
        }
        text
    }
}

/// One draw call of an open run.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is its own fact about the call, not one state spread over flags"
)]
pub(super) struct Call {
    pub(super) run: RunId,
    pub(super) id: CallId,
    pub(super) redraw: Option<RedrawPolicy>,
    /// The build whose round made this compact call.
    build: Option<BuildKey>,
    thread: ThreadId,
    guard: CallState,
    scene: Bound,
    /// Records taken, so a repeated or skipped record is refused.
    records: u32,
    drawn: Vec<WireId>,
    /// The drawn steps whose labels the shell cuts to fit its label page.
    shortened: Vec<WireId>,
    anonymous: Vec<(WireId, u32)>,
    /// It started after a failed call of its run: the run's one repair round.
    repair: bool,
    /// A record didn't parse or was past [`MAX_CALL_RECORDS`]: later ones are skipped unparsed.
    refused: bool,
    /// It ended; kept so a repeat of it changes nothing.
    pub(super) done: bool,
    /// The picture's size once its `begin` was a screen scene's: its scene is a screen scene.
    pub(super) picture: Option<[u32; 2]>,
    /// The lifetime index of the newest step it committed in its scene.
    pub(super) last: Option<u32>,
    /// It finished and waits for the shell to answer for this step of its scene.
    pub(super) awaits: Option<u32>,
    /// The newest step of its scene the shell prepared or showed while it was open.
    pub(super) answered: Option<u32>,
    /// The shell answered for its scene since the last ready-wait tick.
    pub(super) heard: bool,
    /// Text after its records array was ignored, told with its result.
    pub(super) after_records: bool,
    /// The shell refused one of its steps before the queued cut reached it.
    pub(super) refusal: Option<CallError>,
    pub(super) small: Option<Vec<&'static str>>,
}

impl Call {
    /// The visible scene it drew steps in.
    pub(super) fn drew_in(&self) -> Option<SceneId> {
        match self.scene {
            Bound::Held(scene) if !self.drawn.is_empty() => Some(scene),
            Bound::None | Bound::New(_) | Bound::Held(_) => None,
        }
    }
}

/// The scene a call draws in.
enum Bound {
    /// No `begin` yet.
    None,
    /// A new scene, until its first step is written.
    New(Box<SceneState>),
    /// A visible scene.
    Held(SceneId),
}

/// One open run's draw budgets.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent latches: repair, exhaustion, a told loss and a shell refusal"
)]
pub(super) struct RunLedger {
    pub(super) run: RunId,
    calls: usize,
    pub(super) steps: usize,
    /// Committed steps a failed cut then dropped; `steps` keeps them, so no budget comes back.
    refused: usize,
    rejected: u8,
    /// A call failed, so the next calls are the repair round.
    failed: bool,
    exhausted: bool,
    /// The round whose compact call was refused for marks on one spot. A later one's are drawn.
    same_spot: Option<u32>,
    /// The shell refused a step it committed, or the scene holding one.
    pub(super) shell_refused: bool,
    /// A replacement it drew failed before anything of it was shown, so this thread's earlier
    /// drawings are gone; told once the run can't repair it, and dropped when the user ended it.
    pub(super) loss: Option<ThreadId>,
    pub(super) loss_told: bool,
    /// What its screen scenes may be drawn on; `None` while `draw` can't mark the screen.
    pub(super) canvas: Option<Result<crate::context::Geometry, crate::context::NoCanvas>>,
    pub(super) author: super::Author,
}

impl RunLedger {
    // shortcut: a step refused after its run closed finds no ledger and adds no notice; carry
    // the count past the run's end if a late refusal shows up in practice.
    pub(super) fn drew_nothing(&self) -> bool {
        self.calls > 0 && self.steps == self.refused
    }

    /// Its requests carried protected material for `recipient`; the first one stays.
    pub(super) fn keep_for(&mut self, recipient: &crate::context::PictureRecipient) {
        if matches!(self.author, super::Author::Public | super::Author::Local(_)) {
            let held = std::mem::replace(&mut self.author, super::Author::Unknown);
            self.author = held.and(super::Author::Private(recipient.clone()));
        }
    }

    pub(super) const fn untouched(&self) -> bool {
        self.calls == 0 && self.steps == 0
    }

    pub(super) fn refuse_step(&mut self) {
        self.refused = (self.refused + 1).min(self.steps);
    }
}

impl Drawing {
    pub(super) fn rejected_call(
        &mut self,
        thread: ThreadId,
        run: RunId,
        id: &CallId,
        error: CallError,
        out: &mut Output,
    ) -> Result<(), Stale> {
        if let Some(at) = self.call_at(thread, run, id, out)? {
            self.fail(at, error, out);
        }
        Ok(())
    }

    /// A complete-only call: nothing runs unless the whole envelope is well formed, then its
    /// records take the streamed path in order.
    pub(super) fn complete_call(
        &mut self,
        thread: ThreadId,
        run: RunId,
        id: CallId,
        args: CompleteArgs<'_>,
        out: &mut Output,
    ) -> Result<(), Stale> {
        if self
            .calls
            .iter()
            .any(|call| call.run == run && call.id == id)
        {
            return Err(Stale);
        }
        let Some(at) = self.call_at(thread, run, &id, out)? else {
            return Ok(());
        };
        let after_records = match args {
            CompleteArgs::Raw(args) => {
                let (records, after_records) = match envelope(args) {
                    Ok(envelope) => envelope,
                    Err(error) => {
                        self.fail(at, CallError::Token(error), out);
                        return Ok(());
                    }
                };
                for bytes in records {
                    self.intake(
                        at,
                        |surface, index| parse_intake(&bytes, surface, index),
                        out,
                    );
                }
                after_records
            }
            CompleteArgs::Checked(args, redraw) => {
                self.calls[at].redraw.get_or_insert(redraw);
                self.intake_checked(at, args, out)
            }
            CompleteArgs::Small {
                build,
                targets,
                args,
            } => {
                let after_its_round = self
                    .calls
                    .iter()
                    .any(|call| call.build == Some(build) && !call.done);
                self.calls[at].build = Some(build);
                self.calls[at].small = Some(Vec::new());
                let cut_owed = self.cut_pending()
                    || self.clearing
                    || self
                        .queue
                        .iter()
                        .any(|job| matches!(job, Job::Cut { .. } | Job::Unseen { .. }));
                let can_wait = (cut_owed || after_its_round)
                    && args.len() <= crate::dispatch::MAX_ARGS
                    && !self.queue.iter().any(
                        |job| matches!(job, Job::Small { build: owner, .. } if *owner != build),
                    );
                if self.settled() && !self.clearing || can_wait {
                    self.enqueue(
                        Job::Small {
                            build,
                            call: id,
                            targets,
                            args,
                        },
                        out,
                    );
                } else {
                    self.end(at, Some(small::SmallError::Busy.call_error()), out);
                }
                return Ok(());
            }
        };
        self.enqueue(
            Job::Finish {
                run,
                call: id,
                error: after_records.then_some(CallError::Token(TokenError::AfterRecords)),
            },
            out,
        );
        Ok(())
    }

    pub(super) fn intake_small(
        &mut self,
        at: usize,
        targets: &[PrivateScene],
        args: &[u8],
        out: &mut Output,
    ) {
        let Some(records) = self.small_records(at, targets, args, out) else {
            return;
        };
        let run = self.calls[at].run;
        let call = self.calls[at].id.clone();
        let queued = self.queue.len();
        let after_records = self.intake_checked(at, records, out);
        self.enqueue(
            Job::Finish {
                run,
                call,
                error: after_records.then_some(CallError::Token(TokenError::AfterRecords)),
            },
            out,
        );
        let added = self.queue.len() - queued;
        self.queue.rotate_right(added);
    }

    fn intake_checked(&mut self, at: usize, args: DrawRecords, out: &mut Output) -> bool {
        let (records, after_records) = args.into_parts();
        for record in records {
            self.intake(
                at,
                |surface, _| {
                    if matches!(surface, RecordSurface::OverlayOnly) {
                        check_overlay_draw_record(&record.record)
                            .map_err(|error| error.for_draw_step(record.step_position))?;
                    }
                    Ok(record)
                },
                out,
            );
        }
        after_records
    }

    fn small_records(
        &mut self,
        at: usize,
        targets: &[PrivateScene],
        args: &[u8],
        out: &mut Output,
    ) -> Option<DrawRecords> {
        let call = &self.calls[at];
        let Some(tag) = self.author_of(call.run).tag() else {
            self.end(at, Some(small::SmallError::Busy.call_error()), out);
            return None;
        };
        let name = WireId::try_from(format!("small-{}-{}", call.run.0, call.id.as_str()))
            .expect("the run and host draw call form a bounded scene id");
        let current = if self.small_targets(call.thread, tag) == targets {
            targets
                .iter()
                .map(|target| {
                    self.live(target.scene).map(|index| {
                        let held = &self.scenes[index];
                        small::Diagram {
                            state: &held.state,
                            started_here: held.committers.first() == Some(&Some(call.run)),
                        }
                    })
                })
                .collect::<Option<Vec<_>>>()
                .ok_or(small::SmallError::StaleTarget)
        } else {
            Err(small::SmallError::StaleTarget)
        };
        let (run, round) = (call.run, call.build.map(|build| build.round));
        let told = self
            .runs
            .iter()
            .find(|ledger| ledger.run == run)
            .and_then(|ledger| ledger.same_spot);
        // A round's calls were written together, so only a later round has read the refusal.
        let same_spot = if told.is_none() || told >= round {
            small::SameSpot::Refused
        } else {
            small::SameSpot::Drawn
        };
        match small::create_or_add(args, &name, current, same_spot) {
            Ok(small::Expansion { plan, notes }) => {
                self.calls[at].small = Some(notes);
                match plan {
                    small::Plan::Draw(records) => Some(records),
                    small::Plan::Unchanged => {
                        self.end(at, None, out);
                        None
                    }
                    #[cfg(test)]
                    small::Plan::Replace(_) => {
                        self.end(
                            at,
                            Some(small::SmallError::RedrawUnavailable.call_error()),
                            out,
                        );
                        None
                    }
                }
            }
            Err(error) => {
                if matches!(error, small::SmallError::SameSpot) {
                    self.ledger(run).same_spot = round;
                }
                self.end(at, Some(error.call_error()), out);
                None
            }
        }
    }

    /// One closed record of a streamed call.
    pub(super) fn closed_record(
        &mut self,
        thread: ThreadId,
        run: RunId,
        id: &CallId,
        (index, bytes): (u32, &[u8]),
        redraw: RedrawPolicy,
        out: &mut Output,
    ) -> Result<(), Stale> {
        let taken = self
            .calls
            .iter()
            .find(|call| call.run == run && call.id == *id)
            .map_or(0, |call| call.records);
        if index != taken || self.finishing(run, id) {
            return Err(Stale);
        }
        if let Some(at) = self.call_at(thread, run, id, out)? {
            self.calls[at].redraw.get_or_insert(redraw);
            self.intake(
                at,
                |surface, index| parse_intake(bytes, surface, index),
                out,
            );
        }
        Ok(())
    }

    /// A streamed call's arguments ended.
    pub(super) fn call_finished(
        &mut self,
        thread: ThreadId,
        run: RunId,
        id: CallId,
        error: Option<CallError>,
        out: &mut Output,
    ) -> Result<(), Stale> {
        if matches!(error, Some(CallError::Interrupted)) {
            if !self
                .calls
                .iter()
                .any(|call| call.run == run && call.id == id)
                && self.call_at(thread, run, &id, out)?.is_none()
            {
                return Ok(());
            }
            self.interrupt(run, &id, out);
            return Ok(());
        }
        if self.finishing(run, &id) {
            return Err(Stale);
        }
        if self.call_at(thread, run, &id, out)?.is_some() {
            let job = Job::Finish {
                run,
                call: id,
                error,
            };
            self.enqueue(job, out);
        }
        Ok(())
    }

    /// The open call `id`, started if it's new. `None` when a new call is refused for its run's
    /// budget, which ends it at once. A call whose arguments ended and whose result waits for
    /// the shell takes no more of them.
    fn call_at(
        &mut self,
        thread: ThreadId,
        run: RunId,
        id: &CallId,
        out: &mut Output,
    ) -> Result<Option<usize>, Stale> {
        if run <= self.closed {
            return Err(Stale);
        }
        if let Some(at) = self
            .calls
            .iter()
            .position(|call| call.run == run && call.id == *id)
        {
            return if self.calls[at].done || self.calls[at].awaits.is_some() {
                Err(Stale)
            } else {
                Ok(Some(at))
            };
        }
        let limit = self.tuning.calls;
        let ledger = self.ledger(run);
        if ledger.calls > limit {
            return Err(Stale);
        }
        ledger.calls += 1;
        let (repair, exhausted) = (ledger.failed, ledger.exhausted);
        if ledger.calls > limit {
            // Told once; the run's later calls are stale.
            out.calls.push(CallEnd {
                run,
                call: id.clone(),
                scene: None,
                drawn: Vec::new(),
                shortened: Vec::new(),
                anonymous: Vec::new(),
                error: Some(CallError::Exhausted),
                remaining: Remaining::Nothing,
                after_records: false,
                confirmed: false,
                picture: None,
                small: None,
            });
            return Ok(None);
        }
        self.calls.push(Call {
            run,
            id: id.clone(),
            redraw: None,
            build: None,
            thread,
            guard: CallState::default(),
            scene: Bound::None,
            records: 0,
            drawn: Vec::new(),
            shortened: Vec::new(),
            anonymous: Vec::new(),
            repair,
            refused: false,
            done: false,
            picture: None,
            last: None,
            awaits: None,
            answered: None,
            heard: false,
            after_records: false,
            refusal: None,
            small: None,
        });
        let at = self.calls.len() - 1;
        if exhausted {
            self.end(at, Some(CallError::Exhausted), out);
            return Ok(None);
        }
        Ok(Some(at))
    }

    /// The call's arguments already ended and wait in the queue, so nothing more of it counts.
    fn finishing(&self, run: RunId, id: &CallId) -> bool {
        self.pending.as_ref().is_some_and(|pending| matches!(&pending.wait,
            Wait::Step(write) | Wait::Prepare { step: write, .. }
                if write.run == run && write.call == *id && write.interrupted.is_some()
        )) || self.queue.iter().any(|job| {
            matches!(job, Job::Finish { run: owner, call, .. } if *owner == run && call == id)
        })
    }

    /// Applies the ingress limits and queues a record behind any pending write.
    fn intake(
        &mut self,
        at: usize,
        record: impl FnOnce(RecordSurface, u32) -> Result<DrawRecord, StepError>,
        out: &mut Output,
    ) {
        let run = self.calls[at].run;
        let surface = if self
            .runs
            .iter()
            .any(|ledger| ledger.run == run && ledger.canvas.is_some())
        {
            RecordSurface::ScreenOffered
        } else {
            RecordSurface::OverlayOnly
        };
        let call = &mut self.calls[at];
        call.records += 1;
        if call.refused {
            return;
        }
        let (run, id) = (call.run, call.id.clone());
        if usize::try_from(call.records).unwrap_or(usize::MAX) > MAX_CALL_RECORDS {
            call.refused = true;
            let job = Job::Reject {
                run,
                call: id,
                error: CallError::Exhausted,
            };
            self.enqueue(job, out);
            return;
        }
        let job = match record(surface, call.records - 1) {
            Ok(mut record) => Job::Record {
                run,
                step_position: record.step_position,
                hints: mem::take(&mut record.target_text),
                record: Box::new(record.for_call(run.0, id.as_str())),
                call: id,
                wait_for_clear: false,
            },
            Err(error) => {
                call.refused = true;
                Job::Reject {
                    run,
                    call: id,
                    error: CallError::Step(error),
                }
            }
        };
        self.enqueue(job, out);
    }

    /// Runs one record of an open call.
    pub(super) fn record(
        &mut self,
        run: RunId,
        id: &CallId,
        record: Record,
        step_position: Option<u32>,
        out: &mut Output,
    ) {
        let Some(at) = self.open_call(run, id) else {
            return;
        };
        if self.unavailable {
            self.end(at, Some(CallError::Store), out);
            return;
        }
        if self.exhausted(run) {
            self.end(at, Some(CallError::Exhausted), out);
            return;
        }
        let record = match record {
            Record::Begin(begin) if begin.surface == Surface::Screen => {
                match self.stamped(at, begin) {
                    Ok(begin) => Record::Begin(begin),
                    Err(error) => return self.fail(at, error, out),
                }
            }
            record => record,
        };
        if let Err(error) = self.apply(at, record, step_position, out) {
            self.fail(at, CallError::Step(error.for_draw_step(step_position)), out);
        }
    }

    fn apply(
        &mut self,
        at: usize,
        record: Record,
        step_position: Option<u32>,
        out: &mut Output,
    ) -> Result<(), StepError> {
        if let Record::Begin(begin) = record {
            if matches!(self.calls[at].scene, Bound::None) {
                return self.begin(at, begin, out);
            }
            return self.guard(at, &Record::Begin(begin));
        }
        self.guard(at, &record)?;
        match record {
            Record::Step(step) => self.step(at, step, step_position, out),
            Record::Begin(_) | Record::End(_) => Ok(()),
        }
    }

    /// Checks the record's place in the call against the scene's header.
    fn guard(&mut self, at: usize, record: &Record) -> Result<(), StepError> {
        let call = &mut self.calls[at];
        let header = match &call.scene {
            Bound::None => None,
            Bound::New(state) => Some(state.header()),
            Bound::Held(scene) => self
                .scenes
                .iter()
                .find(|held| held.scene == *scene && !held.gone)
                .map(|held| held.state.header()),
        };
        let Some(header) = header else {
            let code = if matches!(call.scene, Bound::None) {
                ErrorCode::BeforeBegin
            } else {
                ErrorCode::SceneCleared
            };
            let mut error = StepError::new(code);
            if let Record::Step(step) = record {
                error.step = Some(step.id.clone());
            }
            return Err(error);
        };
        call.guard.accept(record, header)
    }

    /// A call's `begin`: a held scene with this name on this surface continues with a typed-equal
    /// header; any other name is new only if the store never began it on that surface.
    fn begin(&mut self, at: usize, begin: Begin, out: &mut Output) -> Result<(), StepError> {
        let (run, thread) = (self.calls[at].run, self.calls[at].thread);
        let named = self.scenes.iter().find(|held| {
            !held.gone
                && held.thread == thread
                && held.state.header().surface == begin.surface
                && held.state.header().scene == begin.scene
        });
        if let Some(held) = named {
            if held.author.hides_from(&self.author_of(run)) {
                return Err(StepError::new(ErrorCode::SceneCleared));
            }
            let call = &mut self.calls[at];
            call.guard
                .accept(&Record::Begin(begin), held.state.header())?;
            call.scene = Bound::Held(held.scene);
            return Ok(());
        }
        let name = begin.scene.clone();
        let surface = begin.surface;
        let wait = Wait::Lookup {
            run,
            call: self.calls[at].id.clone(),
            begin: Box::new(begin),
        };
        self.write(
            wait,
            Write::Lookup {
                thread,
                surface,
                name,
            },
            out,
        );
        Ok(())
    }

    /// The store said whether the new name was ever used on this thread and surface.
    pub(super) fn looked_up(
        &mut self,
        run: RunId,
        id: &CallId,
        begin: Begin,
        found: Option<SceneId>,
        out: &mut Output,
    ) {
        let Some(at) = self.open_call(run, id) else {
            return;
        };
        let started = if found.is_some() {
            Err(StepError::new(ErrorCode::SceneCleared))
        } else {
            self.new_scene(at, begin)
        };
        if let Err(error) = started {
            self.fail(at, CallError::Step(error), out);
        }
    }

    fn new_scene(&mut self, at: usize, begin: Begin) -> Result<(), StepError> {
        let record = Record::Begin(begin.clone());
        let state = SceneState::begin(begin)?;
        let call = &mut self.calls[at];
        call.guard.accept(&record, state.header())?;
        call.scene = Bound::New(Box::new(state));
        Ok(())
    }

    /// Admits a step and writes its first-step replacements in the same durable transaction.
    #[expect(
        clippy::too_many_lines,
        reason = "the stored write and its pending settlement share one read of the run's recipient"
    )]
    fn step(
        &mut self,
        at: usize,
        mut step: Step,
        step_position: Option<u32>,
        out: &mut Output,
    ) -> Result<(), StepError> {
        let screen = self.calls[at].picture.is_some();
        if screen {
            drop_authored_style(&mut step);
        }
        let (run, thread) = (self.calls[at].run, self.calls[at].thread);
        let existing = match &self.calls[at].scene {
            Bound::Held(scene) => Some(*scene),
            Bound::None | Bound::New(_) => None,
        };
        let state = match &self.calls[at].scene {
            Bound::Held(scene) => self.live(*scene).map(|held| &self.scenes[held].state),
            Bound::New(state) => Some(&**state),
            Bound::None => None,
        };
        if let Some(rest) = state.and_then(|state| state.without_lone_anims(&step)) {
            step = rest;
        }
        let small = self.calls[at].small.is_some();
        if !small && self.make_room_for_write(existing, out) {
            let call = &mut self.calls[at];
            call.redraw = Some(RedrawPolicy::Legacy);
            self.queue.push_front(Job::Record {
                run,
                hints: Vec::new(),
                call: call.id.clone(),
                record: Box::new(Record::Step(step)),
                step_position,
                wait_for_clear: true,
            });
            return Ok(());
        }
        let ledger = self.ledger(run);
        let full = ledger.steps >= MAX_DRAW_STEPS_PER_RUN;
        let loss_suppressed = ledger.loss_told;
        if existing.is_none() {
            if full {
                return Err(in_step(&step, ErrorCode::OverBudget(Budget::Steps)));
            }
            if self.clearing {
                let job = Job::Record {
                    run,
                    hints: Vec::new(),
                    call: self.calls[at].id.clone(),
                    record: Box::new(Record::Step(step)),
                    step_position,
                    wait_for_clear: false,
                };
                self.queue.push_front(job);
                return Ok(());
            }
        }
        kumochi_scene::refuse_three_dimensional(&step)?;
        let author = self.author_of(run);
        // Refuse a direct reference to a hidden scene before evaluating its budget.
        if let Some(held) = existing.and_then(|scene| self.live(scene))
            && self.scenes[held].author.hides_from(&author)
        {
            return Err(in_step(&step, ErrorCode::SceneCleared));
        }
        if !small && self.crowded_out(at, &step, &author)? {
            let job = Job::Record {
                run,
                hints: Vec::new(),
                call: self.calls[at].id.clone(),
                record: Box::new(Record::Step(step)),
                step_position,
                wait_for_clear: false,
            };
            self.clear_scenes(&self.hidden_from(&author), out);
            self.queue.push_front(job);
            return Ok(());
        }
        let (scene, target, clear, revision, layout_version) = if let Some(scene) = existing {
            let held = &self.scenes[self
                .live(scene)
                .ok_or_else(|| in_step(&step, ErrorCode::SceneCleared))?];
            let Admission::New(admitted) = held.state.admit_checked(&step, &self.global)? else {
                return Ok(());
            };
            if full {
                return Err(in_step(&step, ErrorCode::OverBudget(Budget::Steps)));
            }
            (
                Pend::Held { scene, admitted },
                Target::Existing(scene),
                Vec::new(),
                held.state.revision() + 1,
                held.layout_version,
            )
        } else {
            let Bound::New(state) = mem::replace(&mut self.calls[at].scene, Bound::None) else {
                return Err(in_step(&step, ErrorCode::BeforeBegin));
            };
            let header = SceneHeader {
                begin: state.header().clone(),
                layout_version: LAYOUT_VERSION,
            };
            let victims = if small {
                if self.scenes.iter().filter(|held| !held.gone).count()
                    >= kumochi_protocol::message::MAX_VISIBLE_SCENES
                {
                    return Err(in_step(&step, ErrorCode::OverBudget(Budget::VisibleScenes)));
                }
                Vec::new()
            } else {
                self.replacement_victims(thread, header.begin.others, &author)
            };
            let states: Vec<_> = self
                .scenes
                .iter()
                .filter(|held| victims.contains(&held.scene))
                .map(|held| &held.state)
                .collect();
            let admission =
                kumochi_scene::ReplacementAdmission::checked(*state, &step, &states, &self.global)?;
            (
                Pend::New {
                    admission: Box::new(admission),
                    victims: victims.clone(),
                },
                Target::New(header),
                victims,
                1,
                LAYOUT_VERSION,
            )
        };
        let step = Arc::new(step);
        let stored = if screen {
            Arc::new(without_boxes(&step))
        } else {
            Arc::clone(&step)
        };
        let write = Write::Step {
            thread,
            run,
            target,
            clear,
            revision,
            layout_version,
            step: stored,
            protected: author.is_protected(),
        };
        let wait = StepWait {
            run,
            call: self.calls[at].id.clone(),
            thread,
            scene,
            step,
            step_position,
            fenced: false,
            clear_requested: false,
            loss_suppressed,
            redraw: Vec::new(),
            interrupted: None,
            laid: None,
            fit: Fit::Whole,
            author,
        };
        self.prepare_step(wait, write, out);
        Ok(())
    }

    /// Who reads what `run` draws.
    pub(super) fn author_of(&self, run: RunId) -> super::Author {
        self.runs
            .iter()
            .find(|ledger| ledger.run == run)
            .map_or(super::Author::Public, |ledger| ledger.author.clone())
    }

    /// The visible scenes whose contents are hidden from a run with `author`.
    pub(super) fn hidden_from(&self, author: &super::Author) -> Vec<SceneId> {
        self.scenes
            .iter()
            .filter(|held| !held.gone && held.author.hides_from(author))
            .map(|held| held.scene)
            .collect()
    }

    /// Whether only scenes hidden from `author` keep the call's next step past a budget all
    /// scenes share. They then leave the screen, so the model never hears how much they hold.
    ///
    /// # Errors
    /// What the step would hear were they not there, when it fits no better without them.
    fn crowded_out(
        &self,
        at: usize,
        step: &Step,
        author: &super::Author,
    ) -> Result<bool, StepError> {
        let hidden = self.hidden_from(author);
        let over = |result: Result<(), StepError>| matches!(result, Err(error) if matches!(error.code, ErrorCode::OverBudget(_)));
        if hidden.is_empty() {
            return Ok(false);
        }
        let states = |which: &dyn Fn(SceneId) -> bool| -> Vec<&SceneState> {
            self.scenes
                .iter()
                .filter(|held| which(held.scene))
                .map(|held| &held.state)
                .collect()
        };
        match &self.calls[at].scene {
            Bound::Held(scene) => {
                let Some(held) = self.live(*scene).map(|held| &self.scenes[held]) else {
                    return Ok(false);
                };
                let room = self
                    .global
                    .without_scenes(&states(&|scene| hidden.contains(&scene)));
                if !over(held.state.admit_checked(step, &self.global).map(drop)) {
                    return Ok(false);
                }
                held.state.admit_checked(step, &room)?;
            }
            Bound::New(state) => {
                let victims =
                    self.replacement_victims(self.calls[at].thread, state.header().others, author);
                let checked = |victims: &[&SceneState]| {
                    let state = SceneState::begin(state.header().clone())?;
                    kumochi_scene::ReplacementAdmission::checked(state, step, victims, &self.global)
                        .map(drop)
                };
                if !over(checked(&states(&|scene| victims.contains(&scene)))) {
                    return Ok(false);
                }
                checked(&states(&|scene| {
                    victims.contains(&scene) || hidden.contains(&scene)
                }))?;
            }
            Bound::None => return Ok(false),
        }
        Ok(true)
    }

    /// A step's write committed: the call drew it, in the scene it now holds.
    pub(super) fn drew(
        &mut self,
        run: RunId,
        id: &CallId,
        scene: SceneId,
        step: &Step,
        step_position: Option<u32>,
        fit: Fit,
    ) {
        if let Some(ledger) = self.runs.iter_mut().find(|ledger| ledger.run == run) {
            ledger.steps += 1;
        }
        let last = self
            .live(scene)
            .and_then(|at| self.scenes[at].state.revision().checked_sub(1));
        if let Some(at) = self.open_call(run, id) {
            let call = &mut self.calls[at];
            call.drawn.push(step.id.clone());
            if let Some(position) = step_position {
                call.anonymous.push((step.id.clone(), position));
            }
            if fit == Fit::Cut {
                call.shortened.push(step.id.clone());
            }
            call.scene = Bound::Held(scene);
            call.last = last.or(call.last);
            if let Some(build) = call.build {
                self.retarget(build, scene);
            }
        }
    }

    /// A new scene was stored. The thread's other calls that began its name on the same surface
    /// continue it, as a later call would, or are refused if their header differs.
    pub(super) fn began(&mut self, thread: ThreadId, scene: SceneId, out: &mut Output) {
        let Some((header, author)) = self.live(scene).map(|at| {
            let held = &self.scenes[at];
            (held.state.header().clone(), held.author.clone())
        }) else {
            return;
        };
        let rivals: Vec<usize> = (0..self.calls.len())
            .filter(|&at| {
                let call = &self.calls[at];
                let Bound::New(state) = &call.scene else {
                    return false;
                };
                !call.done
                    && call.thread == thread
                    && state.header().surface == header.surface
                    && state.header().scene == header.scene
            })
            .collect();
        for at in rivals {
            let Bound::New(state) = &self.calls[at].scene else {
                continue;
            };
            if author.hides_from(&self.author_of(self.calls[at].run)) {
                let error = StepError::new(ErrorCode::SceneCleared);
                self.fail(at, CallError::Step(error), out);
            } else if state.header().continues(&header) {
                self.calls[at].scene = Bound::Held(scene);
            } else {
                let error = StepError::new(ErrorCode::HeaderMismatch);
                self.fail(at, CallError::Step(error), out);
            }
        }
    }

    /// The call's arguments ended: complete if its guard saw `end`. A closed records array, with
    /// or without text after it, stands in for a missing `end` once all its records were accepted.
    pub(super) fn finish(
        &mut self,
        run: RunId,
        id: &CallId,
        error: Option<CallError>,
        out: &mut Output,
    ) {
        let Some(at) = self.open_call(run, id) else {
            return;
        };
        let after_records = error == Some(CallError::Token(TokenError::AfterRecords));
        if (error.is_none() || after_records) && self.calls[at].guard.finish().is_err() {
            self.record(run, id, Record::End(End {}), None, out);
        }
        let Some(at) = self.open_call(run, id) else {
            return;
        };
        let ended = match error {
            Some(error) if !after_records => Err(error),
            _ => self.calls[at].guard.finish().map_err(CallError::Step),
        };
        match ended {
            Ok(()) => self.finished(at, after_records, out),
            Err(error) => self.fail(at, error, out),
        }
    }

    /// A pending write of the call failed.
    pub(super) fn store_failed(&mut self, run: RunId, id: &CallId, out: &mut Output) {
        if let Some(at) = self.open_call(run, id) {
            self.fail(at, CallError::Store, out);
        }
    }

    /// Ends a call early. A model error spends the run's rejection budget or its one repair
    /// round after a failed call.
    pub(super) fn fail(&mut self, at: usize, error: CallError, out: &mut Output) {
        let (run, repair) = (self.calls[at].run, self.calls[at].repair);
        // Spent budgets end every later model error as exhausted, whichever call it is in.
        let error = match error {
            CallError::Step(_) | CallError::Token(_) if self.exhausted(run) => CallError::Exhausted,
            error => error,
        };
        if let Some(ledger) = self.runs.iter_mut().find(|ledger| ledger.run == run) {
            if matches!(error, CallError::Step(_)) {
                ledger.rejected = ledger.rejected.saturating_add(1);
            }
            if matches!(error, CallError::Step(_) | CallError::Token(_)) {
                ledger.exhausted |= repair;
                ledger.failed = true;
            }
            ledger.exhausted |= ledger.rejected >= self.tuning.rejected;
        }
        self.end(at, Some(error), out);
    }

    /// Ends a call: its scene hears whether it completed, and the coordinator gets its result.
    pub(super) fn end(&mut self, at: usize, error: Option<CallError>, out: &mut Output) {
        let scene = match self.calls[at].scene {
            Bound::Held(scene) => Some(scene),
            Bound::None | Bound::New(_) => None,
        };
        if error
            .as_ref()
            .is_some_and(|error| *error != CallError::Interrupted)
            && let Some(scene) = scene
        {
            self.replacement_failed(scene, out);
        }
        let call = &self.calls[at];
        if let Some(scene) = scene.filter(|scene| self.live(*scene).is_some()) {
            out.effects.push(Effect::Data(DataToShell::SceneEnd {
                run: call.run,
                scene,
                complete: error.is_none(),
            }));
        }
        self.settle_loss(self.calls[at].run, out);
        let remaining = self.remaining(self.calls[at].run);
        let call = &mut self.calls[at];
        call.done = true;
        out.calls.push(CallEnd {
            run: call.run,
            call: call.id.clone(),
            scene,
            drawn: mem::take(&mut call.drawn),
            shortened: mem::take(&mut call.shortened),
            anonymous: mem::take(&mut call.anonymous),
            error,
            remaining,
            after_records: false,
            confirmed: false,
            picture: call.picture,
            small: call.small.take(),
        });
    }

    /// Ends every open call drawing in `scene`, whose step the shell couldn't prepare.
    pub(super) fn end_calls_in(&mut self, scene: SceneId, error: &CallError, out: &mut Output) {
        for at in self.open_in(scene) {
            self.end(at, Some(error.clone()), out);
        }
    }

    /// The open calls drawing in visible scene `scene`.
    pub(super) fn open_in(&self, scene: SceneId) -> Vec<usize> {
        (0..self.calls.len())
            .filter(|&at| {
                let call = &self.calls[at];
                !call.done && matches!(call.scene, Bound::Held(bound) if bound == scene)
            })
            .collect()
    }

    /// The run ended: its calls and queued records go; this and every earlier run is stale.
    pub(super) fn interrupt(&mut self, run: RunId, id: &CallId, out: &mut Output) {
        let error = self
            .queue
            .iter()
            .find_map(|job| match job {
                Job::Finish {
                    run: owner,
                    call,
                    error: Some(error),
                }
                | Job::Reject {
                    run: owner,
                    call,
                    error,
                } if *owner == run
                    && call == id
                    && *error != CallError::Token(TokenError::AfterRecords) =>
                {
                    Some(error.clone())
                }
                _ => None,
            })
            .unwrap_or(CallError::Interrupted);
        self.end_early(run, id, error, out);
    }

    /// Forgets an unexpanded call from a withdrawn build. It hasn't written a drawing or result.
    pub(crate) fn withdraw_small(&mut self, build: BuildKey) -> Option<CallId> {
        let queued = self
            .queue
            .iter()
            .position(|job| matches!(job, Job::Small { build: owner, .. } if *owner == build))?;
        let Some(Job::Small { call, .. }) = self.queue.remove(queued) else {
            unreachable!("the queued compact call was just found");
        };
        let at = self.open_call(build.run, &call)?;
        self.calls[at].done = true;
        Some(call)
    }

    /// Ends an open call with `error`: its queued records go, and a step of it still being laid
    /// out or written ends it when that settles.
    pub(super) fn end_early(
        &mut self,
        run: RunId,
        id: &CallId,
        error: CallError,
        out: &mut Output,
    ) {
        self.queue.retain(|job| {
            !matches!(job,
                Job::Record { run: owner, call, .. } | Job::Reject { run: owner, call, .. }
                | Job::Finish { run: owner, call, .. }
                | Job::Small { build: BuildKey { run: owner, .. }, call, .. }
                if *owner == run && call == id
            )
        });
        let Some(at) = self.open_call(run, id) else {
            return;
        };
        self.calls[at].refused = true;
        if let Some(super::Pending {
            wait:
                Wait::Locate {
                    run: owner,
                    call,
                    cancel,
                    ..
                },
            ..
        }) = &self.pending
            && *owner == run
            && call == id
        {
            cancel.notify_one();
            self.pending = None;
        }
        self.cancel_preparation(|step| step.run == run && step.call == *id);
        if let Some(super::Pending {
            wait: Wait::Step(write) | Wait::Prepare { step: write, .. },
            ..
        }) = &mut self.pending
            && write.run == run
            && write.call == *id
        {
            if write.interrupted.is_none() {
                write.interrupted = Some(error);
            }
            return;
        }
        self.end(at, Some(error), out);
    }

    pub(super) fn clear_newcomers(&mut self, out: &mut Output) {
        if let Some(super::Pending {
            wait: Wait::Step(write),
            ..
        }) = &mut self.pending
            && matches!(write.scene, Pend::New { .. })
        {
            write.clear_requested = true;
        }
        let calls: Vec<_> = self
            .calls
            .iter()
            .filter(|call| !call.done && !matches!(call.scene, Bound::Held(_)))
            .map(|call| (call.run, call.id.clone()))
            .collect();
        for (run, call) in calls {
            self.interrupt(run, &call, out);
        }
    }

    pub(super) fn close(&mut self, run: RunId, loss: super::Loss, out: &mut Output) {
        if loss == super::Loss::Drop {
            self.cancel_redraw(run, out);
        }
        self.closed = self.closed.max(run);
        let closed = self.closed;
        let mut ended: Vec<RunId> = self
            .runs
            .iter()
            .filter(|ledger| ledger.run <= closed && ledger.loss.is_some())
            .map(|ledger| ledger.run)
            .collect();
        if loss == super::Loss::Drop && !ended.contains(&run) {
            ended.push(run);
        }
        // shortcut: older runs' losses settle with the closing run's flag, which holds while runs
        // are sequential; give each run its own once OSC-56 lets runs overlap.
        for owner in ended {
            self.end_loss(owner, loss, out);
        }
        if loss == super::Loss::Drop
            && let Some(super::Pending {
                wait: Wait::Step(write) | Wait::Prepare { step: write, .. },
                ..
            }) = &mut self.pending
            && write.run <= closed
        {
            write.loss_suppressed = true;
        }
        self.release_closed(closed, out);
        let calls: Vec<_> = self
            .calls
            .iter()
            .filter(|call| call.run <= closed && !call.done)
            .map(|call| (call.run, call.id.clone()))
            .collect();
        for (run, id) in calls {
            self.interrupt(run, &id, out);
        }
        self.calls.retain(|call| call.run > closed || !call.done);
        self.runs.retain(|ledger| ledger.run > closed);
        self.queue.retain(|job| match job {
            Job::ReplyText { key, .. } | Job::Work { key, .. } | Job::Small { build: key, .. } => {
                key.run > closed
            }
            Job::Record { run, .. } | Job::Reject { run, .. } | Job::Finish { run, .. } => {
                *run > closed
            }
            Job::Cut { .. }
            | Job::Shown { .. }
            | Job::Ready { .. }
            | Job::Dismiss { .. }
            | Job::Unseen { .. }
            | Job::ClearVisible => true,
        });
    }

    /// `job` begins a scene or has to wait for the room it just made.
    pub(super) fn waits_for_clear(&self, job: &Job) -> bool {
        if matches!(job, Job::Small { .. }) {
            return true;
        }
        let Job::Record {
            run,
            call,
            record,
            wait_for_clear,
            ..
        } = job
        else {
            return false;
        };
        matches!(**record, Record::Step(_))
            && (*wait_for_clear
                || self
                    .open_call(*run, call)
                    .is_some_and(|at| matches!(self.calls[at].scene, Bound::New(_))))
    }

    /// The run spent its rejected records or its repair round.
    fn exhausted(&self, run: RunId) -> bool {
        self.runs
            .iter()
            .any(|ledger| ledger.run == run && ledger.exhausted)
    }

    /// What the run still accepts from its own budgets and whether it closed.
    // shortcut: the coordinator's round and tool-call budgets aren't seen here, so a refusal in a
    // run's last allowed round still invites a retry; pass them in if that shows up.
    pub(super) fn remaining(&self, run: RunId) -> Remaining {
        let ledger = self.runs.iter().find(|ledger| ledger.run == run);
        if run <= self.closed
            || ledger.is_some_and(|ledger| ledger.exhausted || ledger.calls >= self.tuning.calls)
        {
            Remaining::Nothing
        } else if ledger.is_some_and(|ledger| ledger.steps >= MAX_DRAW_STEPS_PER_RUN) {
            Remaining::Calls
        } else {
            Remaining::Steps
        }
    }

    pub(super) fn open_call(&self, run: RunId, id: &CallId) -> Option<usize> {
        self.calls
            .iter()
            .position(|call| call.run == run && call.id == *id && !call.done)
    }

    pub(super) fn ledger(&mut self, run: RunId) -> &mut RunLedger {
        let at = self
            .runs
            .iter()
            .position(|ledger| ledger.run == run)
            .unwrap_or_else(|| {
                self.runs.push(RunLedger {
                    run,
                    calls: 0,
                    steps: 0,
                    refused: 0,
                    rejected: 0,
                    failed: false,
                    exhausted: false,
                    same_spot: None,
                    shell_refused: false,
                    loss: None,
                    loss_told: false,
                    canvas: None,
                    author: super::Author::Public,
                });
                self.runs.len() - 1
            });
        &mut self.runs[at]
    }

    /// The shell refused a step `run` committed, or a scene holding one, while the run was open.
    pub fn shell_refused(&self, run: RunId) -> bool {
        self.runs
            .iter()
            .any(|ledger| ledger.run == run && ledger.shell_refused)
    }

    /// A call of `run` failed, so its next calls are the repair round.
    pub fn repairing(&self, run: RunId) -> bool {
        self.runs
            .iter()
            .any(|ledger| ledger.run == run && ledger.failed)
    }
}

fn parse_intake(bytes: &[u8], surface: RecordSurface, index: u32) -> Result<DrawRecord, StepError> {
    parse_draw_input(bytes, index).and_then(|record| {
        if matches!(surface, RecordSurface::OverlayOnly) {
            check_overlay_draw_record(&record.record)
                .map_err(|error| error.for_draw_step(record.step_position))?;
        }
        Ok(record)
    })
}

/// The closed records of one whole envelope and whether text followed them, or why it isn't one.
fn envelope(args: &[u8]) -> Result<(Vec<Vec<u8>>, bool), TokenError> {
    let mut tokenizer = Tokenizer::new();
    let mut input = args;
    let mut records = Vec::new();
    loop {
        match tokenizer.next(&mut input) {
            Ok(Some(record)) => records.push(record.bytes.to_vec()),
            Ok(None) => break tokenizer.finish().map(|()| (records, false)),
            Err(TokenError::AfterRecords) => break Ok((records, true)),
            Err(error) => break Err(error),
        }
    }
}

fn in_step(step: &Step, code: ErrorCode) -> StepError {
    StepError::in_step(&step.id, FieldPath::default(), code)
}
