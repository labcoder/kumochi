//! Settings → General's presses: the names save as Welcome's do, and the bar's position and Quit
//! take the tray's paths. Esc's cancel of a name is in Esc's order (`escape.rs`).

use std::time::Instant;

use kumochi_shell_core::link::Session;
use kumochi_shell_core::settings::{
    AfterSave, Error, Field, Save, Settings, TaskbarApplication, TaskbarChoice,
};
use kumochi_shell_core::strings::Text;

use super::tray::{Decision, Reply};
use super::voice_settings::{Admission, SettingsHost};
use super::{Next, Owed, Page, Pick, Request, Shell};
use crate::platform::settings_view::{
    GeneralPress, HelpInput, LoginBusy, NameInput, TaskbarDisplay, TaskbarSaveNotice, TextField,
};
use crate::platform::{LoginChange, LoginState, SetTaskbar};

pub(super) const FIELDS: [TextField; 3] = [
    TextField::Name(Field::Assistant),
    TextField::Name(Field::User),
    TextField::Help,
];

impl TextField {
    pub(super) fn error(self, prefs: &Settings) -> Option<&Error> {
        match self {
            Self::Name(name) => prefs.field(name).error.as_ref(),
            Self::Help => prefs.help_error(),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Taskbar {
    pub(super) available: bool,
    serial: u64,
    admitted: Option<Admitted>,
    send_error: Option<(u64, TaskbarChoice, Text)>,
}

impl Taskbar {
    pub(super) fn with_setter(set: Option<SetTaskbar>) -> Self {
        Self {
            available: set.is_some(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Admitted {
    Waiting(TaskbarAttempt),
    Settled(TaskbarAttempt),
    Unconfirmed(TaskbarAttempt),
    Unreconciled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TaskbarAttempt {
    serial: u64,
    generation: u64,
    pub(crate) choice: TaskbarChoice,
}

impl TaskbarAttempt {
    pub(crate) const fn new(serial: u64, generation: u64, choice: TaskbarChoice) -> Self {
        Self {
            serial,
            generation,
            choice,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskbarRefresh {
    Restored,
    Refused,
}

impl Shell {
    pub(super) fn save_edited_fields(&mut self, fields: impl IntoIterator<Item = TextField>) {
        if self.page != Page::Hidden || self.inert() || self.quitting_or_restarting() {
            return;
        }
        for field in fields {
            if field.error(&self.prefs).is_some() {
                continue;
            }
            match field {
                TextField::Name(name) if self.prefs.editing(name) => self.save_name(name),
                TextField::Help if self.prefs.help_editing() => self.save_help(),
                _ => {}
            }
        }
    }

    pub(super) fn general_pressed(
        &mut self,
        host: SettingsHost,
        generation: u64,
        press: GeneralPress,
        now: Instant,
    ) -> Option<Request> {
        if !self.settings_admitted(Admission { host, generation }) {
            return None;
        }
        match press {
            GeneralPress::Name(field, NameInput::Change(name)) => {
                if !self.prefs.field(field).saving {
                    self.prefs.change(field, &name);
                }
            }
            GeneralPress::Name(field, NameInput::Save) => self.save_name(field),
            GeneralPress::Help(HelpInput::Change(text)) => {
                if !self.prefs.help_saving() {
                    self.prefs.change_help(&text);
                }
            }
            GeneralPress::Help(HelpInput::Save) => self.save_help(),
            GeneralPress::Position(position) => return self.picked(Pick::Position(position), now),
            GeneralPress::FrameRate(rate) => {
                let pair = self
                    .session
                    .as_ref()
                    .filter(|session| session.open() && session.generation() == generation)
                    .map(|session| (&self.link, session));
                self.prefs.apply_save(Save::FrameRate(rate), pair);
            }
            GeneralPress::Taskbar(choice)
                if self.taskbar.available && !matches!(host, SettingsHost::Welcome(_)) =>
            {
                let pair = self
                    .session
                    .as_ref()
                    .filter(|session| session.open() && session.generation() == generation)
                    .map(|session| (&self.link, session));
                let save = self.prefs.apply_save(Save::Taskbar(choice), pair);
                self.taskbar.send_error = save.result.err().and_then(|error| {
                    self.prefs
                        .taskbar_choice()
                        .map(|displayed| (generation, displayed, error))
                });
                if save.after == Some(AfterSave::SyncTaskbar) {
                    self.sync_taskbar();
                }
            }
            GeneralPress::Taskbar(_) => {}
            GeneralPress::Quit => self.ask_tray_quit(),
            GeneralPress::CancelQuit(ticket) => {
                if self.quitting.is_none() && !self.link.is_quitting() && !self.link.restarting() {
                    return self.tray_reply(Reply::Answer(ticket, Decision::Cancel), now);
                }
            }
            GeneralPress::WarnOnWorkingQuit(on) => {
                let pair = self
                    .session
                    .as_ref()
                    .filter(|session| session.open() && session.generation() == generation)
                    .map(|session| (&self.link, session));
                self.prefs.apply_save(Save::WarnOnWorkingQuit(on), pair);
            }
            GeneralPress::OpenAtLogin(on) => {
                let from = if on { LoginState::Off } else { LoginState::On };
                if self.login.offered && self.login.busy.is_none() && self.login.state == Some(from)
                {
                    self.login.busy = Some(LoginBusy::Changing);
                    self.login.refused = false;
                    let to = if on {
                        LoginChange::On
                    } else {
                        LoginChange::Off
                    };
                    self.owed.push(Owed::Next(Next::Login(Some(to))));
                }
            }
            GeneralPress::ReadLogin => {
                if self.login.offered && self.login.busy.is_none() {
                    self.login.busy = Some(LoginBusy::Reading);
                    self.owed.push(Owed::Next(Next::Login(None)));
                }
            }
            GeneralPress::RestartToUpdate => self.ask_restart_to_update(),
            GeneralPress::AutoUpdate(_) | GeneralPress::CheckForUpdates => {
                let pair = self
                    .session
                    .as_ref()
                    .filter(|session| session.open() && session.generation() == generation)
                    .map(|session| (&self.link, session));
                let save = match press {
                    GeneralPress::AutoUpdate(on) => Save::AutoUpdate(on),
                    _ => Save::CheckForUpdates,
                };
                self.prefs.apply_save(save, pair);
            }
        }
        None
    }

    fn confirmed_taskbar(&self) -> Option<(&Session, TaskbarChoice)> {
        if !self.taskbar.available || self.quit || self.chat.runs().maintenance_connection() {
            return None;
        }
        let session = self.session.as_ref().filter(|session| session.open())?;
        if self.prefs.view_generation() != Some(session.generation()) {
            return None;
        }
        Some((session, self.prefs.saved_taskbar_choice()?))
    }

    fn taskbar_intent(&self) -> Option<(&Session, TaskbarChoice)> {
        if self.inert() {
            return None;
        }
        self.confirmed_taskbar()
    }

    fn owns_taskbar_attempt(&self, attempt: TaskbarAttempt) -> bool {
        self.confirmed_taskbar().is_some_and(|(session, choice)| {
            session.generation() == attempt.generation && choice == attempt.choice
        })
    }

    pub(super) fn sync_taskbar(&mut self) {
        let Some((session, choice)) = self.taskbar_intent() else {
            return;
        };
        let generation = session.generation();
        match self.taskbar.admitted {
            None if choice == TaskbarChoice::Hidden => return,
            Some(Admitted::Waiting(_)) => return,
            Some(Admitted::Settled(last))
                if last.generation == generation && last.choice == choice =>
            {
                return;
            }
            _ => {}
        }
        let session = session.clone();
        self.taskbar.send_error = self.taskbar.send_error.filter(|&(pair, displayed, _)| {
            pair == generation && self.prefs.taskbar_choice() == Some(displayed)
        });
        self.taskbar.serial += 1;
        let attempt = TaskbarAttempt::new(self.taskbar.serial, generation, choice);
        self.taskbar.admitted = Some(Admitted::Waiting(attempt));
        self.prefs.native_taskbar_notice = None;
        self.owed.push(Owed::Next(Next::Taskbar(attempt, session)));
    }

    pub(super) fn taskbar_answered(&mut self, attempt: TaskbarAttempt, result: TaskbarApplication) {
        if self.taskbar.admitted == Some(Admitted::Waiting(attempt)) {
            self.settle_taskbar(attempt, result);
        }
    }

    pub(super) fn taskbar_refreshed(&mut self, attempt: TaskbarAttempt, refresh: TaskbarRefresh) {
        if attempt.choice != TaskbarChoice::Shown
            || !matches!(self.taskbar.admitted, Some(Admitted::Waiting(current) | Admitted::Settled(current) | Admitted::Unconfirmed(current)) if current == attempt)
        {
            return;
        }
        let result = match refresh {
            TaskbarRefresh::Restored => TaskbarApplication::Applied,
            TaskbarRefresh::Refused => TaskbarApplication::Refused,
        };
        self.settle_taskbar(attempt, result);
    }

    fn settle_taskbar(&mut self, attempt: TaskbarAttempt, result: TaskbarApplication) {
        if self.owns_taskbar_attempt(attempt) {
            self.prefs.taskbar_applied(attempt.choice, result);
            if result == TaskbarApplication::Unconfirmed {
                self.taskbar.admitted = Some(Admitted::Unconfirmed(attempt));
                return;
            }
            self.taskbar.admitted = Some(Admitted::Settled(attempt));
        } else {
            self.taskbar.admitted = Some(Admitted::Unreconciled);
        }
        self.sync_taskbar();
    }

    pub(super) fn taskbar_display(&self) -> Option<TaskbarDisplay> {
        if !self.taskbar.available {
            return None;
        }
        let Some((session, _)) = self.taskbar_intent() else {
            return Some(TaskbarDisplay {
                notice: Some(Text::SettingsTaskbarUnavailable),
                ..TaskbarDisplay::default()
            });
        };
        let choice = self.prefs.taskbar_choice();
        let save_notice = self
            .taskbar
            .send_error
            .filter(|&(generation, displayed, _)| {
                generation == session.generation() && choice == Some(displayed)
            })
            .map(|(_, _, text)| TaskbarSaveNotice::Unsent(text))
            .or_else(|| {
                self.prefs
                    .taskbar_save_notice()
                    .cloned()
                    .map(TaskbarSaveNotice::Refused)
            });
        Some(TaskbarDisplay {
            choice,
            saving: self.prefs.taskbar_saving(),
            notice: self.prefs.native_taskbar_notice,
            save_notice,
        })
    }
}
