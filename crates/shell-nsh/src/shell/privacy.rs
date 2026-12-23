//! Settings → Privacy's presses, and what a Clear of Kumo's chat came to.

use std::time::Instant;

use kumochi_protocol::message::{ClearChatOutcome, ThreadId};
use kumochi_shell_core::runs::{ClearChatUpdate, Refused};
use kumochi_shell_core::settings::Save;
use kumochi_shell_core::strings::Text;

use super::voice_settings::{Admission, SettingsHost};
use super::{Next, Owed, Shell};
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
        match press {
            PrivacyPress::ShowScreen(on) => {
                // shortcut: no notice shows here, and the marks clear only once the brain's
                // `ScreenHolds::Off(TurnedOff)` arrives; a hold's `Begin` and release read the
                // choice in flight, so the save's revoke and refresh steps aren't run; run them
                // once this shell shows the notice.
                let pair = self.session.as_ref().map(|session| (&self.link, session));
                self.prefs.apply_save(Save::ShowScreen(on), pair);
            }
            PrivacyPress::ClearChat { opening } => self.confirm_clear(opening),
            PrivacyPress::OpenFolder => {
                self.folder_failed = false;
                self.owed.push(Owed::Next(Next::ProfileFolder));
            }
        }
    }

    /// Clear's final press, only under the opening its question was asked in.
    fn confirm_clear(&mut self, opening: u64) {
        if self.opening != Some(opening) {
            return;
        }
        let Self {
            chat,
            link,
            session,
            ..
        } = self;
        let sent = chat.runs_mut().confirm_clear_main_chat(|message| {
            session
                .as_ref()
                .is_some_and(|s| link.send_control(s, message))
        });
        self.issue_opening();
        self.clear_said = match sent {
            Ok(()) => None,
            Err(Refused::Busy) => Some(Text::ClearChatBusy),
            Err(_) => Some(Text::ClearChatFailed),
        };
    }

    pub(super) fn main_chat_cleared(
        &mut self,
        generation: u64,
        request: u32,
        thread: ThreadId,
        outcome: ClearChatOutcome,
    ) {
        let update = self.chat.runs_mut().apply_main_chat_clear(
            &mut self.hold.state,
            generation,
            request,
            thread,
            outcome,
        );
        self.clear_said = match update {
            None | Some(ClearChatUpdate::Complete) => return,
            Some(ClearChatUpdate::Busy) => Some(Text::ClearChatBusy),
            Some(ClearChatUpdate::Failed) => Some(Text::ClearChatFailed),
            Some(ClearChatUpdate::CleanupUnsupported) => Some(Text::ClearChatRemnantsStay),
            Some(ClearChatUpdate::CleanupPending { thread, credit }) => {
                if credit != 0
                    && let Some(session) = &self.session
                {
                    session.grant(credit);
                }
                self.screen_cleared(thread);
                self.chat.main_cleared(thread);
                self.send_preview_cancels();
                self.typed_gave_way(Instant::now());
                Some(Text::ClearChatDone)
            }
        };
    }
}
