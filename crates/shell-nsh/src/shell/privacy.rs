//! Settings → Privacy's presses.

use kumochi_shell_core::settings::Save;

use super::Shell;
use super::voice_settings::{Admission, SettingsHost};
use crate::platform::settings_view::PrivacyPress;

impl Shell {
    pub(super) fn privacy_pressed(
        &mut self,
        host: SettingsHost,
        generation: u64,
        press: PrivacyPress,
    ) {
        if !self.settings_admitted(Admission { host, generation }) {
            return;
        }
        let save = match press {
            PrivacyPress::ShowScreen(on) => Save::ShowScreen(on),
        };
        // shortcut: this shell publishes no screen offer yet, so the save's before and after
        // steps have none to revoke or refresh; run them once screen holds land (OSC-953).
        let pair = self.session.as_ref().map(|session| (&self.link, session));
        self.prefs.apply_save(save, pair);
    }
}
