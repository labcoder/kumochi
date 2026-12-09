//! Settings → General's presses: the names save as Welcome's do, and the bar's position and Quit
//! take the tray's paths.

use std::time::Instant;

use super::voice_settings::{Admission, SettingsHost};
use super::{Pick, Request, Shell};
use crate::platform::settings_view::{GeneralPress, NameInput};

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
            GeneralPress::Name(field, NameInput::Cancel) => self.prefs.cancel(field),
            GeneralPress::Position(position) => return self.picked(Pick::Position(position), now),
            GeneralPress::Quit => self.ask_tray_quit(),
        }
        None
    }
}
