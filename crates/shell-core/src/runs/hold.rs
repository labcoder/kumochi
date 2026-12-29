use kumochi_protocol::geometry::{
    DisplayId, PhysicalPoint, PointerPath, ReleasePointer, VisibleTrail,
};
use kumochi_protocol::message::{
    ConnectionKind, ControlToBrain, GestureId, HeldScreen, LeaseGeneration, ModelChoice, ModelName,
    ModelSlug, NoticeRevision, Phase, RunId, RunOrigin, SavedChoice, ScreenClass, ScreenHolds,
    ScreenOff, ScreenOffer, ThreadId, WorkingTask,
};

use super::offer::Offer;
use super::{Choice, Refused, RunDisposition, Runs, Target};
use crate::settings::Settings;
use crate::strings::Text;

/// What this run state did to the hold owned by `Runs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldState {
    Adopted(GestureId),
    /// The run took over, possibly on its first state.
    Ended(GestureId),
    Refused(GestureId),
}

/// What the shell took when the keys of a hold that shows the screen at release came up: the
/// pointer, its path over the hold, the exclusion lease, when the keys were released and when
/// the lease's last window was excluded. It has no `Debug`, so neither the pointer nor the
/// path is printed.
pub struct HoldRelease {
    pub pointer: PhysicalPoint,
    pub ink: HoldInk,
    pub lease: LeaseGeneration,
    pub t_qpc: u64,
    pub excluded_qpc: u64,
}

pub enum HoldInk {
    Opaque(PointerPath),
    /// The visible trail, and the display the release names.
    Visible(VisibleTrail, Option<DisplayId>),
}

/// What a screen hold's own line says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenLine {
    NotIncluded(ScreenClass),
    /// The user turned the setting off while the keys were down.
    TurnedOff,
}

/// The standing notice: what a hold on the current target does with the screen, and the only
/// model it may name. A hold shows the screen only while this is `On`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenNotice<'a> {
    /// This system can't capture.
    Hidden,
    /// A hold sends this model the screen's picture.
    On(&'a ModelName),
    /// The offered model, named here, can't be sent images.
    ModelCantSee(&'a ModelName),
    NotReady,
    TurnedOff,
    /// The standing offer doesn't cover this choice, or no request can name it.
    OwnModel,
}

/// What the current target runs on, as far as a hold's screen is concerned. The nsh shell reads it
/// from [`Runs::screen_target`], the chat's committed answer; only the frozen GPUI shell builds
/// it from the thread list's row, through [`ScreenTarget::from_list_row`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenTarget<'a> {
    /// The recipient, and its catalog name for `ModelCantSee`. `own` means the chat's
    /// committed model differs from the newest default.
    Model {
        connection: ConnectionKind,
        slug: &'a ModelSlug,
        name: Option<&'a ModelName>,
        own: bool,
    },
    /// Another model under a standing offer, or an unlisted or unavailable choice.
    OwnModel,
    /// No committed answer for this target on this pair, a write unanswered, a missing chat, or
    /// no default yet: a hold is voice only and the notice names no model.
    Unsettled,
}

#[derive(Clone, Copy)]
enum TargetUse {
    Hold,
    Request,
}

impl<'a> ScreenTarget<'a> {
    fn default_model(settings: &'a Settings, choice: &'a ModelChoice) -> Self {
        Self::Model {
            connection: choice.connection,
            slug: &choice.model,
            name: settings.default_model_name(),
            own: false,
        }
    }

    /// The frozen GPUI shell's target, from the thread list's row: `row` is the row's choice,
    /// none for a new target or a row not read on this connection, which counts as the default.
    // shortcut: the list row isn't the committed answer, so GPUI can name the default for a
    // target on another model; the brain refuses that capture (#484). Goes with GPUI (OSC-874).
    pub fn from_list_row(settings: &'a Settings, row: Option<&ModelChoice>) -> Self {
        match settings.default_model_choice() {
            _ if settings.own_model(row) => Self::OwnModel,
            Some(choice) => Self::default_model(settings, choice),
            None => Self::Unsettled,
        }
    }
}

impl ScreenLine {
    /// The line's words, with "too large" and "changed" as a hold that shows the screen at
    /// release says them.
    const fn text(self) -> Text {
        match self {
            Self::TurnedOff => Text::ScreenNotIncludedTurnedOff,
            Self::NotIncluded(ScreenClass::TooLarge) => Text::ScreenNotIncludedPictureTooLarge,
            Self::NotIncluded(ScreenClass::Changed) => Text::ShowScreenChanged,
            Self::NotIncluded(class) => Text::screen_not_included(class),
        }
    }
}

impl ScreenNotice<'_> {
    /// What a hold's line says when this notice refuses its release; none while it is `On`,
    /// and none where this system can't capture.
    const fn refusal(self) -> Option<ScreenLine> {
        match self {
            Self::On(_) | Self::Hidden => None,
            Self::TurnedOff => Some(ScreenLine::TurnedOff),
            Self::ModelCantSee(_) => Some(ScreenLine::NotIncluded(ScreenClass::ModelCantSee)),
            Self::NotReady | Self::OwnModel => Some(ScreenLine::NotIncluded(ScreenClass::NotReady)),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Hold {
    pub(super) gesture: GestureId,
    pub(super) revision: u64,
    pub(super) thread: Option<ThreadId>,
    working: Option<WorkingTask>,
    pub(super) run: Option<RunId>,
    /// Set for a hold whose screen was refused or not included. Never the pointer: `Runs`
    /// prints this.
    pub(super) screen: Option<ScreenLine>,
    /// A hold that began as one that shows the screen at release. It keeps that kind for life.
    pub(super) at_release: bool,
    /// A hold that shows the screen once it's released, until its `ScreenRelease` is built or
    /// refused.
    pub(super) release_due: bool,
    /// The brain's word about this hold's screen has landed; a second one doesn't.
    pub(super) told: bool,
    /// The offer its first input was seen under, for a hold that shows the screen at release.
    pub(super) offer: Option<NoticeRevision>,
}

impl Runs {
    /// This connection's standing or answered gate. While waiting, only a global refusal
    /// can be used; a broadcast cannot supply an offer.
    pub fn screen_holds(&self) -> Option<&ScreenHolds> {
        self.screen_holds.as_ref()
    }

    /// Whether the user's switch refuses holds the screen.
    pub fn holds_turned_off(&self) -> bool {
        self.screen_holds()
            .is_some_and(|state| state.for_hold() == Err(ScreenOff::TurnedOff))
    }

    /// What the target runs on for a hold's screen, from the brain's committed answer about the
    /// target's choice and the newest default in `settings`. The same model at another effort is
    /// the same recipient.
    pub fn screen_target<'a>(&self, settings: &'a Settings) -> ScreenTarget<'a> {
        self.resolve_screen_target(settings, TargetUse::Hold)
    }

    /// The target for observing changes, asking and applying replies. The first ask needs
    /// the exact recipient even while a hold can only use the standing default.
    pub fn screen_request_target<'a>(&self, settings: &'a Settings) -> ScreenTarget<'a> {
        self.resolve_screen_target(settings, TargetUse::Request)
    }

    fn resolve_screen_target<'a>(
        &self,
        settings: &'a Settings,
        purpose: TargetUse,
    ) -> ScreenTarget<'a> {
        let Some(choice) = settings.default_model_choice() else {
            return ScreenTarget::Unsettled;
        };
        match self.model_choice() {
            Choice::Found {
                choice: SavedChoice::Chosen(own) | SavedChoice::Kept(own),
                ..
            } if settings.own_model(Some(&own)) => {
                if matches!(
                    (purpose, &self.screen_offer),
                    (TargetUse::Hold, Offer::Standing)
                ) {
                    return ScreenTarget::OwnModel;
                }
                let Some((connection, model)) = settings
                    .model_choices()
                    .find(|(route, model)| *route == own.connection && model.slug == own.model)
                else {
                    return ScreenTarget::OwnModel;
                };
                ScreenTarget::Model {
                    connection,
                    slug: &model.slug,
                    name: Some(&model.display_name),
                    own: true,
                }
            }
            Choice::Found {
                choice: SavedChoice::Unavailable,
                ..
            } => ScreenTarget::OwnModel,
            Choice::NoThread | Choice::Found { .. } => {
                if settings.model_saving() && !matches!(self.screen_offer, Offer::Standing) {
                    ScreenTarget::Unsettled
                } else {
                    ScreenTarget::default_model(settings, choice)
                }
            }
            Choice::Unknown | Choice::Missing => ScreenTarget::Unsettled,
        }
    }

    /// The default has a standing offer until the first ask. Thereafter only a current
    /// answer can name a model, even when an old offer has the same route and slug.
    pub fn screen_notice<'a>(&'a self, target: ScreenTarget<'a>) -> ScreenNotice<'a> {
        self.notice(target, self.screen_holds().map(ScreenHolds::for_hold))
    }

    /// [`Self::screen_notice`] for a typed message that asks for the screen, which the user's
    /// switch doesn't refuse.
    pub fn typed_screen_notice<'a>(&'a self, target: ScreenTarget<'a>) -> ScreenNotice<'a> {
        self.notice(target, self.screen_holds().map(ScreenHolds::for_typed))
    }

    fn notice<'a>(
        &self,
        target: ScreenTarget<'a>,
        offer: Option<Result<ScreenOffer<'a>, ScreenOff>>,
    ) -> ScreenNotice<'a> {
        match (offer, target) {
            (Some(Err(ScreenOff::Unsupported)), _) => ScreenNotice::Hidden,
            (Some(Err(ScreenOff::TurnedOff)), _) => ScreenNotice::TurnedOff,
            (_, ScreenTarget::OwnModel) => ScreenNotice::OwnModel,
            _ if !self.screen_offer.answers(target) => ScreenNotice::NotReady,
            (
                Some(Ok(offer)),
                ScreenTarget::Model {
                    connection, slug, ..
                },
            ) if connection == offer.connection && slug == offer.slug => {
                ScreenNotice::On(offer.model)
            }
            (Some(Err(ScreenOff::ModelCantSee)), ScreenTarget::Model { name, .. }) => {
                name.map_or(ScreenNotice::NotReady, ScreenNotice::ModelCantSee)
            }
            (_, ScreenTarget::Unsettled | ScreenTarget::Model { .. }) => ScreenNotice::NotReady,
        }
    }

    /// The current hold's line, with "too large" and "changed" in the words of a hold that shows
    /// the screen at release.
    pub fn hold_screen_text(&self) -> Option<Text> {
        Some(self.hold?.screen?.text())
    }

    /// Why the screen was left out of the hold that `run` answers, and that hold: the line
    /// outlives the hold, which ends as its answer starts.
    pub fn answer_screen_reason(&self, run: RunId) -> Option<(GestureId, Text)> {
        let (_, hold, line) = self.answered_line.filter(|(answer, ..)| *answer == run)?;
        Some((hold, line.text()))
    }

    /// [`Self::hold_screen_text`] and the hold it's of.
    pub fn hold_screen_reason(&self) -> Option<(GestureId, Text)> {
        Some((self.hold?.gesture, self.hold_screen_text()?))
    }

    /// The current hold's line about the screen; it goes when the hold does.
    pub fn hold_screen_line(&self) -> Option<ScreenLine> {
        self.hold.and_then(|hold| hold.screen)
    }

    /// The brain said what `gesture`'s hold carried into its turn. False, and nothing changes,
    /// unless that is the current hold, it shows the screen at release and it has no line yet.
    pub fn hold_screen(&mut self, gesture: GestureId, outcome: HeldScreen) -> bool {
        let Some(hold) = self.hold.as_mut().filter(|hold| {
            hold.gesture == gesture && hold.screen.is_none() && hold.at_release && !hold.told
        }) else {
            return false;
        };
        hold.told = true;
        hold.screen = match outcome {
            HeldScreen::NotIncluded(class) => Some(ScreenLine::NotIncluded(class)),
            // History carries these.
            HeldScreen::Attached
            | HeldScreen::Withdrawn
            | HeldScreen::Screen
            | HeldScreen::Unsent
            | HeldScreen::Image => None,
        };
        true
    }

    /// The current hold was to show the screen and couldn't take what its capture needs (the
    /// lease, or the pointer at release), so it went on voice only: its line says the screen
    /// wasn't ready, as a lease that lapses before its frame does.
    pub fn hold_screen_refused(&mut self, gesture: GestureId) {
        if let Some(hold) = self.hold.as_mut().filter(|hold| hold.gesture == gesture) {
            hold.screen = Some(ScreenLine::NotIncluded(ScreenClass::NotReady));
            hold.release_due = false;
        }
    }

    /// The current hold was to show the screen and the user has switched that off, though the
    /// brain hasn't answered yet: it goes on voice only, and its line says so.
    pub fn hold_screen_turned_off(&mut self) {
        if let Some(hold) = &mut self.hold {
            hold.screen = Some(ScreenLine::TurnedOff);
        }
    }

    /// Admits a hold and makes it the current one: a voice-only hold until its caller says
    /// otherwise.
    fn admit_hold(
        &mut self,
        gesture: GestureId,
        working: Option<WorkingTask>,
    ) -> Result<&mut Hold, Refused> {
        if gesture.0 <= self.hold_high {
            return Err(Refused::Busy);
        }
        self.hold_high = gesture.0;
        if self.connection.is_none() || self.main.is_none() {
            return Err(Refused::Offline);
        }
        if self.write_blocked() {
            return Err(Refused::Busy);
        }
        if self.hold_warning() != working
            || self.hold.is_some()
            || self.hold_cancel.is_some()
            || (self.target == Target::New
                && self.submitted.iter().any(|s| s.revision == self.revision))
        {
            return Err(Refused::Busy);
        }
        self.forget_texts(|_| true);
        let thread = self.thread();
        Ok(self.hold.insert(Hold {
            gesture,
            revision: self.revision,
            thread,
            working,
            run: None,
            screen: None,
            at_release: false,
            release_due: false,
            told: false,
            offer: None,
        }))
    }

    /// Starts a hold that shows the model the screen once it's released, while the standing
    /// notice is `On`; else a voice-only one. The notice is [`Self::screen_notice`]'s, read here
    /// for `target`, and `offer` is the one its first input was seen under: without one it's
    /// voice only. Nothing of the screen is taken now, and the hold has no line of its own yet,
    /// unless the model can't be sent images.
    pub fn begin_screen_hold(
        &mut self,
        gesture: GestureId,
        t_qpc: u64,
        target: ScreenTarget<'_>,
        offer: Option<NoticeRevision>,
    ) -> Result<ControlToBrain, Refused> {
        self.begin_hold(gesture, t_qpc, target, offer, None)
    }

    /// Starts a hold after the host warned about the exact working task. A changed warning or
    /// target that no longer replaces that task cannot authorize speech input. It shows the
    /// screen by the rule of [`Self::begin_screen_hold`].
    ///
    /// # Errors
    /// Returns the reason a hold couldn't be started, including `Busy` for a stale warning.
    pub fn begin_warned_screen_hold(
        &mut self,
        gesture: GestureId,
        t_qpc: u64,
        target: ScreenTarget<'_>,
        offer: Option<NoticeRevision>,
        working: WorkingTask,
    ) -> Result<ControlToBrain, Refused> {
        self.begin_hold(gesture, t_qpc, target, offer, Some(working))
    }

    fn begin_hold(
        &mut self,
        gesture: GestureId,
        t_qpc: u64,
        target: ScreenTarget<'_>,
        offer: Option<NoticeRevision>,
        working: Option<WorkingTask>,
    ) -> Result<ControlToBrain, Refused> {
        let notice = self.screen_notice(target);
        let on = self.screen_offer.accepts(offer, self.screen_holds())
            && matches!(notice, ScreenNotice::On(_));
        // The other refusals can pass before the words go, so only this one is known now.
        let screen = notice
            .refusal()
            .filter(|_| matches!(notice, ScreenNotice::ModelCantSee(_)));
        let hold = self.admit_hold(gesture, working)?;
        hold.screen = screen;
        hold.at_release = on;
        hold.release_due = on;
        hold.offer = offer.filter(|_| on);
        let (thread, selection) = (hold.thread, hold.revision);
        Ok(if let Some(working) = working {
            ControlToBrain::TaskHoldRecognized {
                gesture,
                thread,
                selection,
                working,
                screen: on.then(|| Box::new((t_qpc, offer))),
            }
        } else if on {
            ControlToBrain::ScreenHoldRecognized {
                gesture,
                thread,
                selection,
                t_qpc,
                notice: offer,
            }
        } else {
            ControlToBrain::VoiceHoldRecognized {
                gesture,
                thread,
                selection,
            }
        })
    }

    /// The warning kept in the peek until this hold has transferred to a run or ended.
    pub fn hold_replacement(&self) -> Option<WorkingTask> {
        self.hold.filter(|hold| hold.run.is_none())?.working
    }

    /// Whether `gesture`'s release shows the screen: it is the current hold, it began as one
    /// that shows the screen at release, no `ScreenRelease` was built or refused for it, and the
    /// standing notice, read now as [`Self::screen_notice`] reads it, is still `On`. A no for
    /// the current hold is final: nothing builds its release later, whatever the notice says
    /// then, and the hold's line says why the notice refused it. A cancelled hold is no longer
    /// current, and a release before the hold is listening cancels it. The shell asks before it
    /// takes the lease.
    pub fn releases_screen(&mut self, gesture: GestureId, target: ScreenTarget<'_>) -> bool {
        let notice = self.screen_notice(target);
        let (on, refusal) = (matches!(notice, ScreenNotice::On(_)), notice.refusal());
        let Some(hold) = self.hold.as_mut().filter(|hold| hold.gesture == gesture) else {
            return false;
        };
        if hold.release_due && !on {
            hold.screen = refusal;
        }
        hold.release_due &= on;
        hold.release_due
    }

    /// Builds the one `ScreenRelease` of `gesture`'s hold, by the rule of
    /// [`Self::releases_screen`], which it asks again. None leaves the lease unused.
    pub fn screen_release(
        &mut self,
        gesture: GestureId,
        target: ScreenTarget<'_>,
        release: HoldRelease,
    ) -> Option<ControlToBrain> {
        if !self.releases_screen(gesture, target) {
            return None;
        }
        let notice = self.hold.as_mut().and_then(|hold| {
            hold.release_due = false;
            hold.offer
        });
        let HoldRelease {
            pointer,
            ink,
            lease,
            t_qpc,
            excluded_qpc,
        } = release;
        Some(match ink {
            HoldInk::Opaque(path) => ControlToBrain::ScreenRelease {
                gesture,
                lease,
                t_qpc,
                excluded_qpc,
                pointer: ReleasePointer(pointer),
                path,
                notice,
            },
            HoldInk::Visible(ink, display) => ControlToBrain::ScreenReleaseVisible {
                gesture,
                lease,
                t_qpc,
                excluded_qpc,
                pointer: ReleasePointer(pointer),
                display,
                ink: Box::new(ink),
                notice,
            },
        })
    }

    /// Removes an offer the caller staged but couldn't queue, without making a wire cancel.
    pub fn discard_unpublished_hold(&mut self, gesture: GestureId) {
        let _discarded = self
            .hold
            .take_if(|hold| hold.gesture == gesture && hold.run.is_none());
    }

    pub fn cancel_hold(&mut self) {
        if let Some(hold) = self.hold.take() {
            self.hold_cancel = Some(hold.gesture);
            self.fence = self.fence.max(hold.run.unwrap_or_default());
        }
    }

    /// [`Self::cancel_hold`] only while the hold is `gesture`'s.
    pub fn cancel_hold_of(&mut self, gesture: GestureId) {
        if self.hold.is_some_and(|hold| hold.gesture == gesture) {
            self.cancel_hold();
        }
    }

    /// The cancel `gesture`'s hold owes, and no other hold's.
    pub fn take_hold_cancel_of(&mut self, gesture: GestureId) -> Option<ControlToBrain> {
        self.hold_cancel
            .take_if(|owed| *owed == gesture)
            .map(|gesture| ControlToBrain::GestureCancel { gesture })
    }

    pub fn take_hold_cancel(&mut self) -> Option<ControlToBrain> {
        self.hold_cancel
            .take()
            .map(|gesture| ControlToBrain::GestureCancel { gesture })
    }

    /// The gesture a selection retired whose cancel isn't drained yet, without consuming it.
    pub fn pending_hold_cancel(&self) -> Option<GestureId> {
        self.hold_cancel
    }

    /// `hold` ended as `run`, which answers it and keeps its line about the screen if that came
    /// at its release or later, or said the setting was turned off under it. A line that stood
    /// from the hold's start, as a voice hold's "model can't see" does, could be read by now.
    fn hold_answered(&mut self, run: RunId, hold: Hold) -> HoldState {
        let late = |line: &ScreenLine| hold.at_release || *line == ScreenLine::TurnedOff;
        self.answered_line = (hold.screen.filter(late)).map(|line| (run, hold.gesture, line));
        HoldState::Ended(hold.gesture)
    }

    pub(super) fn apply_hold_state(
        &mut self,
        run: RunId,
        thread: ThreadId,
        phase: Phase,
        origin: Option<RunOrigin>,
        disposition: RunDisposition,
        stop: &mut Option<ControlToBrain>,
    ) -> Option<HoldState> {
        let ends = matches!(
            phase,
            Phase::Answering | Phase::Done | Phase::Interrupted | Phase::Failed
        );
        if self.hold.is_some_and(|hold| hold.run == Some(run)) {
            return if ends {
                self.hold.take().map(|hold| self.hold_answered(run, hold))
            } else {
                None
            };
        }
        let Some(RunOrigin::Hold { gesture }) = origin else {
            return None;
        };
        if self.hold_high == 0 || self.live.is_some_and(|live| live.run == run) {
            return None;
        }
        let above_fence = run > self.fence;
        let matches = self.hold.is_some_and(|hold| {
            hold.gesture == gesture
                && hold.run.is_none()
                && run > self.answered
                && above_fence
                && hold.revision == self.revision
                && hold.thread == self.thread()
                && hold.thread.is_none_or(|id| id == thread)
        }) && !self.holds(thread);
        if matches && disposition == RunDisposition::Live {
            if self.target == Target::New {
                self.target = if Some(thread) == self.main {
                    Target::Kumo
                } else {
                    Target::Task(thread)
                };
                self.selection_moved();
            }
            if let Some(working) = self.hold.and_then(|hold| hold.working) {
                self.stopped_by = Some((working.run, self.addressed(thread)));
            }
            if ends {
                return self.hold.take().map(|hold| self.hold_answered(run, hold));
            }
            if let Some(hold) = &mut self.hold {
                hold.run = Some(run);
            }
            return Some(HoldState::Adopted(gesture));
        }
        if above_fence && disposition == RunDisposition::Live {
            self.fence = run;
            *stop = Some(ControlToBrain::Stop {
                run,
                revealed: Vec::new(),
            });
        }
        if self
            .hold
            .is_some_and(|hold| hold.gesture == gesture && (above_fence || hold.run.is_none()))
        {
            self.cancel_hold();
            return Some(HoldState::Refused(gesture));
        }
        None
    }
}
