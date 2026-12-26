//! First-run onboarding's plain state: which step shows and what it waits for. No GPUI, no
//! transport and no text: the names stay in [`Settings`], so nothing here can log one.

use kumochi_protocol::message::{
    AccountRecovery, AccountView, OnboardingStep, PlanState, SettingsView,
};

use crate::settings::{Error, Field, Settings};

/// The step on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// "Hi, I'm ⟨name⟩", with the assistant's name in an input.
    Welcome,
    /// What the assistant should call the user; optional.
    YourName,
    /// Connect any account, or skip it.
    Accounts,
    /// Double-tap the shortcut to finish into typing, or Finish into the peek.
    Shortcut,
}

impl Step {
    /// The name the step edits, if it has one.
    pub fn field(self) -> Option<Field> {
        match self {
            Self::Welcome => Some(Field::Assistant),
            Self::YourName => Some(Field::User),
            Self::Accounts | Self::Shortcut => None,
        }
    }

    /// The step the brain remembers once this one is completed.
    pub fn recorded(self) -> OnboardingStep {
        match self {
            Self::Welcome => OnboardingStep::Welcome,
            Self::YourName => OnboardingStep::YourName,
            Self::Accounts => OnboardingStep::Accounts,
            Self::Shortcut => OnboardingStep::Shortcut,
        }
    }

    /// Whether leaving this step hands the window's sign-ins over for the window's whole life.
    pub fn hands_over_sign_ins(self) -> bool {
        self == Self::Accounts
    }

    /// Where a launch resumes: the first step not yet completed.
    fn resume(from: OnboardingStep) -> Self {
        match from {
            OnboardingStep::Welcome | OnboardingStep::Language | OnboardingStep::Greeting => {
                Self::Welcome
            }
            OnboardingStep::YourName => Self::YourName,
            OnboardingStep::Accounts => Self::Accounts,
            OnboardingStep::Permissions
            | OnboardingStep::Shortcut
            | OnboardingStep::Voice
            | OnboardingStep::Ready => Self::Shortcut,
        }
    }
}

/// A usable `ChatGPT` account: signed in, with the plan enabled and no sign-in again owed.
pub fn account_complete(view: Option<&AccountView>) -> bool {
    matches!(
        view,
        Some(AccountView::SignedIn {
            plan: PlanState::Enabled,
            recovery,
            ..
        }) if matches!(recovery, None | Some(AccountRecovery::Retry))
    )
}

/// What closing lands on once the brain says onboarding is finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landing {
    /// The finish this window's Finish asked for: the peek opens.
    Peek,
    /// The finish a double-tap asked for: the typing box opens.
    Typing,
    /// Onboarding finished without this window asking: nothing opens.
    Quiet,
}

/// Whether onboarding may still open this run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThisRun {
    #[default]
    Owed,
    /// Finish later was chosen, or the window couldn't open: not again until the next launch.
    PutOff,
}

impl ThisRun {
    fn owes(self, view: &SettingsView) -> bool {
        self == Self::Owed && !view.onboarded
    }
}

/// First-run pages in the `NativeShell` window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Welcome {
    Language,
    Greeting,
    YourName,
    Connect,
    Permissions,
    Voice,
    Shortcut,
    Ready,
}

/// The pages available on this host, independent of the current permission reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WelcomePages {
    #[default]
    WithoutPermissions,
    WithPermissions,
}

impl WelcomePages {
    fn ordered(self) -> impl DoubleEndedIterator<Item = Welcome> {
        use Welcome as W;
        [
            W::Language,
            W::Greeting,
            W::YourName,
            W::Connect,
            W::Permissions,
            W::Voice,
            W::Shortcut,
            W::Ready,
        ]
        .into_iter()
        .filter(move |&page| page != W::Permissions || self == Self::WithPermissions)
    }

    pub fn begin(self, view: &SettingsView, run: ThisRun) -> Option<Welcome> {
        if !run.owes(view) {
            return None;
        }
        self.ordered()
            .find(|page| page.recorded().progress() >= view.onboarding_from.progress())
    }

    pub fn next(self, step: Welcome) -> Option<Welcome> {
        self.ordered().skip_while(|&page| page != step).nth(1)
    }

    pub fn previous(self, step: Welcome) -> Option<Welcome> {
        self.ordered().rev().skip_while(|&page| page != step).nth(1)
    }

    /// The page's one-based position and the total that the progress indicator reads.
    pub fn progress(self, step: Welcome) -> Option<(u8, u8)> {
        let current = self.ordered().position(|page| page == step)? + 1;
        let count = self.ordered().count();
        Some((u8::try_from(current).ok()?, u8::try_from(count).ok()?))
    }
}

impl Welcome {
    pub fn recorded(self) -> OnboardingStep {
        match self {
            Self::Language => OnboardingStep::Language,
            Self::Greeting => OnboardingStep::Greeting,
            Self::YourName => OnboardingStep::YourName,
            Self::Connect => OnboardingStep::Accounts,
            Self::Permissions => OnboardingStep::Permissions,
            Self::Voice => OnboardingStep::Voice,
            Self::Shortcut => OnboardingStep::Shortcut,
            Self::Ready => OnboardingStep::Ready,
        }
    }

    pub fn field(self) -> Option<Field> {
        match self {
            Self::Greeting => Some(Field::Assistant),
            Self::YourName => Some(Field::User),
            _ => None,
        }
    }

    pub fn leave(self, exit: Exit, settings: &Settings) -> Vec<Leave> {
        leave(self.field(), exit, settings)
    }
}

/// What the window does after a submit or a settings change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Nothing beyond redrawing.
    Stay,
    /// The next step shows; its input takes focus.
    Moved,
    /// The last step went on: send `FinishOnboarding`, landing here once it's answered.
    Finish(Landing),
    /// The brain says onboarding is finished: close, landing here.
    Close(Landing),
}

/// How the window goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// Finish later, Esc at the top level or the native close: not again this run.
    Dismiss,
    /// The brain says onboarding is finished: close, landing here.
    Close(Landing),
}

/// One thing the shell does as the window goes, in the order [`Onboarding::leave`] gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    /// Save the name still being edited, as closing Settings saves one.
    Save(Field),
    /// Drop the step's draft, so no draft or notice outlives the window.
    CancelEdit,
    /// Cancel a sign-in this window asked for that hasn't ended, or the cancel stays owed.
    CancelSignIns,
    /// Hand this window's sign-ins over, so closing doesn't cancel them.
    HandOverSignIns,
    /// Not again until the next launch.
    PutOff,
    /// Remove the window.
    Close,
    /// Open what the finish asked for.
    Land(Landing),
}

/// Forward navigation through an optional name waits for the field's save.
#[derive(Debug, Default)]
pub struct NameAdvance(Option<Field>);

impl NameAdvance {
    pub fn requested(&mut self, field: Option<Field>, settings: &Settings) -> bool {
        let Some(field) = field else {
            return true;
        };
        let state = settings.field(field);
        if state.saving {
            self.0 = Some(field);
            return false;
        }
        !matches!(state.error, Some(Error::Validation(_) | Error::Offline))
    }

    pub fn settled(&mut self, settings: &Settings) -> bool {
        let Some(field) = self.0 else {
            return false;
        };
        let state = settings.field(field);
        if state.saving {
            return false;
        }
        self.0 = None;
        state.error.is_none()
    }
}

#[derive(Debug)]
pub struct Onboarding {
    step: Step,
    awaiting: NameAdvance,
    /// `FinishOnboarding` is queued and unanswered, and where to land when it's answered.
    finishing: Option<Landing>,
    /// The last finish couldn't be sent.
    unsent: bool,
}

impl Onboarding {
    /// What a settings view opens, at the first step not yet completed: none once the brain says
    /// onboarding isn't owed, or once it was put off this run.
    pub fn begin(view: &SettingsView, run: ThisRun) -> Option<Self> {
        run.owes(view).then_some(Self {
            step: Step::resume(view.onboarding_from),
            awaiting: NameAdvance::default(),
            finishing: None,
            unsent: false,
        })
    }

    pub fn step(&self) -> Step {
        self.step
    }

    pub fn finishing(&self) -> bool {
        self.finishing.is_some()
    }

    /// The last finish couldn't be sent; the next Continue clears it.
    pub fn unsent(&self) -> bool {
        self.unsent
    }

    /// Continue, Not now or Enter, after `Settings::save` ran for the step's field. What `save`
    /// returned isn't read: false means unchanged, already saving or not sent. The field decides:
    /// saving waits for the answer, a validation or offline error stays, and anything else goes
    /// on, including the brain's error left from a refusal once the draft is back at the saved
    /// name. A step with no field goes on. With no settings view, nothing happens.
    pub fn submit(&mut self, settings: &Settings) -> Next {
        if settings.view().is_none() {
            return Next::Stay;
        }
        self.unsent = false;
        if self.finishing.is_some() {
            return Next::Stay;
        }
        if self.awaiting.requested(self.step.field(), settings) {
            self.go_on()
        } else {
            Next::Stay
        }
    }

    /// A settings view or answer was applied, or the link dropped. An awaited save that settled
    /// goes on when its field has no error. A finish that's no longer queued was refused, so it
    /// can be asked for again.
    pub fn settings_changed(&mut self, settings: &Settings) -> Next {
        let Some(view) = settings.view() else {
            self.disconnected();
            return Next::Stay;
        };
        if view.onboarded {
            return Next::Close(self.finishing.unwrap_or(Landing::Quiet));
        }
        if !settings.finishing() {
            self.finishing = None;
        }
        if self.awaiting.settled(settings) {
            self.go_on()
        } else {
            Next::Stay
        }
    }

    /// A double-tap while the window shows is used up; at the shortcut it asks for the finish that
    /// opens typing. With no settings view, or a finish already queued, nothing happens.
    pub fn double_tap(&self, settings: &Settings) -> Next {
        if self.step == Step::Shortcut && settings.view().is_some() && self.finishing.is_none() {
            Next::Finish(Landing::Typing)
        } else {
            Next::Stay
        }
    }

    /// `FinishOnboarding` was queued; the window closes only when the brain says so.
    pub fn finish_queued(&mut self, landing: Landing) {
        self.finishing = Some(landing);
        self.unsent = false;
    }

    /// `FinishOnboarding` couldn't be sent: the window says so until the next Continue.
    pub fn finish_unsent(&mut self) {
        self.unsent = true;
    }

    /// What the shell does as the window goes, in this order: a name still being edited is saved
    /// before this window's sign-ins are cancelled, and they're handed over before anything opens.
    pub fn leave(&self, exit: Exit, settings: &Settings) -> Vec<Leave> {
        leave(self.step.field(), exit, settings)
    }

    /// The link dropped: no save or finish is awaited any more, and the step stays.
    pub(crate) fn disconnected(&mut self) {
        self.awaiting = NameAdvance::default();
        self.finishing = None;
    }

    fn go_on(&mut self) -> Next {
        match self.step {
            Step::Welcome => {
                self.step = Step::YourName;
                Next::Moved
            }
            Step::YourName => {
                self.step = Step::Accounts;
                Next::Moved
            }
            Step::Accounts => {
                self.step = Step::Shortcut;
                Next::Moved
            }
            Step::Shortcut => Next::Finish(Landing::Peek),
        }
    }
}

fn leave(field: Option<Field>, exit: Exit, settings: &Settings) -> Vec<Leave> {
    match exit {
        Exit::Dismiss => {
            let editing = field.filter(|field| settings.editing(*field));
            editing
                .map(Leave::Save)
                .into_iter()
                .chain(editing.map(|_| Leave::CancelEdit))
                .chain([Leave::CancelSignIns, Leave::PutOff, Leave::Close])
                .collect()
        }
        Exit::Close(landing) => field
            .map(|_| Leave::CancelEdit)
            .into_iter()
            .chain([Leave::HandOverSignIns, Leave::Close, Leave::Land(landing)])
            .collect(),
    }
}

#[cfg(test)]
mod flow_tests;
#[cfg(test)]
mod tests;
