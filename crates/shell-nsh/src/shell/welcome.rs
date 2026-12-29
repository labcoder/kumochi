use std::time::{Duration, Instant};

use kumochi_protocol::message::{ControlToBrain, SettingsOp};
use kumochi_shell_core::onboarding::{Exit, Landing, Leave, ThisRun, Welcome, WelcomePages};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::wanted::{Event, PeekEvent};
use kumochi_shell_core::settings::Field;
use kumochi_shell_core::threads::chat::Connected;

use super::{Next, Owed, Shell};
use crate::platform::erase::Page;
use crate::platform::welcome_view::{Detail, WelcomeInput};

/// How long Kumo takes to leave Welcome before its window closes.
pub(super) const DEPARTURE: Duration = Duration::from_millis(280);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FinishOffer {
    Idle,
    Unsent,
    /// This window's finish is queued. A link drop keeps it, so a finish the brain took before
    /// the drop still lands.
    Asked,
    /// The brain finished what this window asked: Kumo leaves until `until`, then the window
    /// closes and the peek opens.
    Leaving {
        until: Instant,
    },
}

impl Shell {
    fn welcome_pages(&self) -> WelcomePages {
        if self.grants_for_welcome() {
            WelcomePages::WithPermissions
        } else {
            WelcomePages::WithoutPermissions
        }
    }

    pub(super) fn welcome_detail(&self) -> (Detail, &str) {
        let Page::Welcome(step) = self.page else {
            return (Detail::default(), "");
        };
        let mut detail = Detail {
            generation: self.prefs.view_generation(),
            pages: self.welcome_pages(),
            ..Detail::default()
        };
        if step == Welcome::Language {
            detail.notice = self.chat.runs().erase_notice();
        }
        if step == Welcome::Ready {
            detail.needs_model = self.chat.connected() == Connected::Nothing;
            let leaving = matches!(self.welcome_finish, FinishOffer::Leaving { .. });
            detail.saving = self.prefs.finishing() || leaving;
            detail.leaving = leaving.then(|| {
                let saved = self.prefs.dock_position_choice().map(Position::from);
                saved.unwrap_or_default().toward()
            });
            detail.finish_error =
                self.welcome_finish == FinishOffer::Unsent || self.prefs.finish_refusal().is_some();
        }
        let name = step.field().map_or("", |field| {
            let name = self.prefs.field(field);
            detail.saving = name.saving;
            detail.error.clone_from(&name.error);
            self.prefs.value(field)
        });
        (detail, name)
    }

    pub(super) fn sync_welcome(&mut self, now: Instant) {
        let Some(view) = self.prefs.view() else {
            return;
        };
        if let Page::Welcome(step) = self.page {
            if matches!(self.welcome_finish, FinishOffer::Leaving { .. }) {
                // Kumo is leaving: the wake closes the window.
            } else if view.onboarded {
                match self.welcome_finish {
                    FinishOffer::Asked if step == Welcome::Ready => {
                        let until = now + DEPARTURE;
                        self.welcome_finish = FinishOffer::Leaving { until };
                        self.owed.push(Owed::Next(Next::Wake(until)));
                    }
                    _ => self.leave_welcome(Exit::Close(Landing::Quiet), now),
                }
            } else if self.welcome_name_advance.settled(&self.prefs) {
                self.advance_welcome(step);
            }
        } else if !self.inert()
            && let Some(step) = self.welcome_pages().begin(view, self.onboarding_run)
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
            || matches!(self.welcome_finish, FinishOffer::Leaving { .. })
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
            WelcomeInput::Continue => {
                let field = step.field();
                if let Some(field) = field {
                    self.save_name(field);
                }
                if self.welcome_name_advance.requested(field, &self.prefs) {
                    self.advance_welcome(step);
                }
            }
            WelcomeInput::Back => {
                if let Some(next) = self.welcome_pages().previous(step) {
                    if let Some(field) = step.field() {
                        self.save_name(field);
                        self.prefs.cancel(field);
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
                    self.save_name(field);
                }
            }
            WelcomeInput::Finish if step == Welcome::Ready => {
                if let Some(send) = sender(&self.link, self.session.as_ref()) {
                    self.welcome_finish = if self.prefs.finish_onboarding(send) {
                        FinishOffer::Asked
                    } else {
                        FinishOffer::Unsent
                    };
                }
            }
            WelcomeInput::Finish => {}
            WelcomeInput::Grant(press) => {
                self.grant_pressed(
                    super::grants::GrantPage::Welcome {
                        window,
                        generation,
                        step,
                    },
                    press,
                );
            }
        }
    }

    fn advance_welcome(&mut self, step: Welcome) {
        let Some(next) = self.welcome_pages().next(step) else {
            return;
        };
        if step == Welcome::Language {
            self.chat.runs_mut().left_welcome();
        }
        if let Some(send) = sender(&self.link, self.session.as_ref()) {
            self.prefs.complete_onboarding_step(step.recorded(), send);
        }
        self.show(Page::Welcome(next));
    }

    pub(super) fn dismiss_welcome(&mut self, now: Instant) {
        if matches!(self.welcome_finish, FinishOffer::Leaving { .. }) {
            // Onboarding is finished already: closing early only skips the rest of the leave.
            self.land_welcome(now);
        } else {
            self.leave_welcome(Exit::Dismiss, now);
        }
    }

    /// A tick at `now`, from the timer armed for `woke` if it is one: a leave whose time has
    /// come closes Welcome and lands. A wake told before its time is asked for again.
    pub(super) fn welcome_ticked(&mut self, now: Instant, woke: Option<Instant>) {
        if let FinishOffer::Leaving { until } = self.welcome_finish {
            if now >= until {
                self.land_welcome(now);
            } else if woke == Some(until) {
                self.owed.push(Owed::Next(Next::Wake(until)));
            }
        }
    }

    /// Kumo has left: Welcome closes and the peek opens. An erase that took the window since
    /// lands nothing.
    fn land_welcome(&mut self, now: Instant) {
        let leaving = std::mem::replace(&mut self.welcome_finish, FinishOffer::Idle);
        if matches!(leaving, FinishOffer::Leaving { .. }) {
            self.leave_welcome(Exit::Close(Landing::Peek), now);
        }
    }

    fn leave_welcome(&mut self, exit: Exit, now: Instant) {
        let Page::Welcome(step) = self.page else {
            return;
        };
        if step == Welcome::Language {
            self.chat.runs_mut().left_welcome();
        }
        self.welcome_finish = FinishOffer::Idle;
        for action in step.leave(exit, &self.prefs) {
            match action {
                Leave::Save(field) => self.save_name(field),
                Leave::CancelEdit => {
                    if let Some(field) = step.field() {
                        self.prefs.cancel(field);
                    }
                }
                Leave::PutOff => self.onboarding_run = ThisRun::PutOff,
                Leave::Close => self.show(Page::Hidden),
                Leave::CancelSignIns | Leave::HandOverSignIns => self.connections_welcome(action),
                // The landing shows the peek as a tap on the bar does, for as long.
                Leave::Land(Landing::Peek) if !self.inert() => {
                    self.surface(Event::Peek(PeekEvent::BarTapped), now);
                }
                Leave::Land(_) => {}
            }
        }
    }

    pub(super) fn save_name(&mut self, field: Field) {
        let send = sender(&self.link, self.session.as_ref());
        self.prefs
            .save(field, |op| send.is_some_and(|send| send(op)));
    }

    pub(super) fn save_help(&mut self) {
        let send = sender(&self.link, self.session.as_ref());
        self.prefs.save_help(|op| send.is_some_and(|send| send(op)));
    }
}

fn sender<'a>(
    link: &'a kumochi_shell_core::link::LinkHandle,
    session: Option<&'a kumochi_shell_core::link::Session>,
) -> Option<impl FnOnce(SettingsOp) -> bool + 'a> {
    session.map(|session| move |op| link.send_control(session, ControlToBrain::Settings(op)))
}
