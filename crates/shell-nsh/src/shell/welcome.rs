use std::time::Instant;

use kumochi_protocol::message::ControlToBrain;
use kumochi_shell_core::onboarding::{Exit, Landing, Leave, ThisRun, Welcome};
use kumochi_shell_core::presence::wanted::{Event, PeekEvent};
use kumochi_shell_core::settings::Field;

use super::{Owed, Shell};
use crate::platform::erase::Page;
use crate::platform::welcome_view::WelcomeInput;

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
            let close = self.close_panel();
            self.owed.extend(close.map(Owed::Next));
            self.surface(Event::Peek(PeekEvent::HoverLeft), now);
            self.show(Page::Welcome(step));
        }
    }

    pub(super) fn welcome_pressed(&mut self, window: u64, generation: u64, input: WelcomeInput) {
        let Page::Welcome(step) = self.page else {
            return;
        };
        if self.quit || window != self.window || self.prefs.view_generation() != Some(generation) {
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
                    } else {
                        self.save_welcome_name(Field::Assistant);
                        self.prefs.cancel(Field::Assistant);
                    }
                    self.show(Page::Welcome(next));
                }
            }
            WelcomeInput::Name(name) if step == Welcome::Greeting => {
                self.prefs.change(Field::Assistant, &name);
            }
            WelcomeInput::SaveName if step == Welcome::Greeting => {
                self.save_welcome_name(Field::Assistant);
            }
            _ => {}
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
        for action in step.leave(exit, &self.prefs) {
            match action {
                Leave::Save(field) => self.save_welcome_name(field),
                Leave::CancelEdit => self.prefs.cancel(Field::Assistant),
                Leave::PutOff => self.onboarding_run = ThisRun::PutOff,
                Leave::Close => self.show(Page::Hidden),
                Leave::CancelSignIns | Leave::HandOverSignIns | Leave::Land(_) => {}
            }
        }
    }

    fn save_welcome_name(&mut self, field: Field) {
        let (link, session) = (&self.link, &self.session);
        self.prefs.save(field, |op| {
            session
                .as_ref()
                .is_some_and(|session| link.send_control(session, ControlToBrain::Settings(op)))
        });
    }
}
