//! First-run onboarding's plain state: which step shows and what it waits for. No window, no
//! transport and no text: the names stay in [`Settings`], so nothing here can log one.

use kumochi_protocol::message::{OnboardingStep, SettingsView};

use crate::settings::{Error, Field, Settings};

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

/// How the window goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// Finish later, Esc at the top level or the native close: not again this run.
    Dismiss,
    /// The brain says onboarding is finished: close, landing here.
    Close(Landing),
}

/// One thing the shell does as the window goes, in the order [`Welcome::leave`] gives.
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
mod tests;
