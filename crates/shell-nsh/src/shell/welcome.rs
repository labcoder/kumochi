use std::time::Instant;

use kumochi_protocol::message::{ControlToBrain, SettingsOp};
use kumochi_shell_core::onboarding::{Exit, Landing, Leave, ThisRun, Welcome};
use kumochi_shell_core::settings::Field;

use super::Shell;
use crate::platform::erase::Page;
use crate::platform::welcome_view::WelcomeInput;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FinishOffer {
    Idle,
    Unsent,
}

impl Shell {
    pub(super) fn sync_welcome(&mut self, now: Instant) {
        let Some(view) = self.prefs.view() else {
            return;
        };
        if matches!(self.page, Page::Welcome(_)) {
            if view.onboarded {
                self.leave_welcome(Exit::Close(Landing::Quiet));
            }
        } else if !self.inert()
            && let Some(step) = Welcome::begin(view, self.onboarding_run)
        {
            self.show(Page::Welcome(step));
            self.withdraw_profile_surfaces(now);
        }
    }

    pub(super) fn welcome_pressed(
        &mut self,
        window: u64,
        generation: u64,
        step: Welcome,
        input: WelcomeInput,
    ) {
        if self.quit
            || window != self.window
            || self.page != Page::Welcome(step)
            || self.prefs.view_generation() != Some(generation)
            || self.prefs.finishing()
        {
            return;
        }
        if !self
            .session
            .as_ref()
            .is_some_and(|session| session.open() && session.generation() == generation)
        {
            return;
        }
        match input {
            WelcomeInput::Continue | WelcomeInput::Back => {
                let next = if matches!(input, WelcomeInput::Continue) {
                    step.next()
                } else {
                    step.previous()
                };
                if let Some(next) = next {
                    if step == Welcome::Language {
                        self.runs.left_welcome();
                    }
                    if let Some(field) = step.field() {
                        self.save_welcome_name(field);
                        self.prefs.cancel(field);
                    }
                    if matches!(input, WelcomeInput::Continue)
                        && let Some(send) = sender(&self.link, self.session.as_ref())
                    {
                        self.prefs.complete_onboarding_step(step.recorded(), send);
                    }
                    self.show(Page::Welcome(next));
                }
            }
            WelcomeInput::Name(name) => {
                if let Some(field) = step.field()
                    && !self.prefs.field(field).saving
                {
                    self.prefs.change(field, &name);
                }
            }
            WelcomeInput::SaveName => {
                if let Some(field) = step.field() {
                    self.save_welcome_name(field);
                }
            }
            WelcomeInput::Finish if step == Welcome::Ready => {
                if let Some(send) = sender(&self.link, self.session.as_ref()) {
                    self.welcome_finish = if self.prefs.finish_onboarding(send) {
                        FinishOffer::Idle
                    } else {
                        FinishOffer::Unsent
                    };
                }
            }
            WelcomeInput::Finish => {}
        }
    }

    pub(super) fn dismiss_welcome(&mut self) {
        self.leave_welcome(Exit::Dismiss);
    }

    fn leave_welcome(&mut self, exit: Exit) {
        let Page::Welcome(step) = self.page else {
            return;
        };
        if step == Welcome::Language {
            self.runs.left_welcome();
        }
        self.welcome_finish = FinishOffer::Idle;
        for action in step.leave(exit, &self.prefs) {
            match action {
                Leave::Save(field) => self.save_welcome_name(field),
                Leave::CancelEdit => {
                    if let Some(field) = step.field() {
                        self.prefs.cancel(field);
                    }
                }
                Leave::PutOff => self.onboarding_run = ThisRun::PutOff,
                Leave::Close => self.show(Page::Hidden),
                Leave::CancelSignIns | Leave::HandOverSignIns | Leave::Land(_) => {}
            }
        }
    }

    fn save_welcome_name(&mut self, field: Field) {
        let send = sender(&self.link, self.session.as_ref());
        self.prefs
            .save(field, |op| send.is_some_and(|send| send(op)));
    }
}

fn sender<'a>(
    link: &'a kumochi_shell_core::link::LinkHandle,
    session: Option<&'a kumochi_shell_core::link::Session>,
) -> Option<impl FnOnce(SettingsOp) -> bool + 'a> {
    session.map(|session| move |op| link.send_control(session, ControlToBrain::Settings(op)))
}
