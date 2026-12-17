//! Settings → General's presses: the names save as Welcome's do, and the bar's position and Quit
//! take the tray's paths. Esc's cancel of a name is in Esc's order (`escape.rs`).

use std::time::Instant;

use kumochi_shell_core::settings::Save;

use super::tray::{Decision, Reply};
use super::voice_settings::{Admission, SettingsHost};
use super::{Next, Owed, Pick, Request, Shell};
use crate::platform::settings_view::{GeneralPress, HelpInput, LoginBusy, NameInput};
use crate::platform::{LoginChange, LoginState};

impl Shell {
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
        }
        None
    }
}
