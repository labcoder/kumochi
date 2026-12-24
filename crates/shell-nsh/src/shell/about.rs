//! Settings → About's presses: a document the platform found opens in the system's viewer.

use super::voice_settings::{Admission, SettingsHost};
use super::{Next, Owed, Shell};
use crate::platform::settings_view::Document;

impl Shell {
    pub(super) fn open_document(
        &mut self,
        host: SettingsHost,
        generation: u64,
        document: Document,
    ) {
        if !self.settings_admitted(Admission { host, generation }) || !self.about.offers(document) {
            return;
        }
        self.about.failed = false;
        self.owed.push(Owed::Next(Next::Document(document)));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::super::general_tests::active_panel;
    use super::super::{NativeEvent, Next, Owed, SettingsPress, Shell, TypingEvent};
    use crate::platform::settings_view::Document;

    fn press(shell: &mut Shell, generation: u64, document: Document, now: Instant) -> bool {
        shell.owed.clear();
        let press = SettingsPress::OpenDocument {
            generation,
            document,
        };
        shell.native(NativeEvent::Typing(TypingEvent::Settings(1, press)), now);
        shell.erase_screen();
        shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Document(d)) if *d == document))
    }

    /// A document opens only once the platform found it, from the settings view it was pressed
    /// on. A failure shows until the next press or Settings visit.
    #[test]
    fn a_document_opens_only_once_found_and_a_failure_shows_until_the_next_try() {
        let now = Instant::now();
        let (mut shell, _heard) = active_panel(now);
        assert!(
            !press(&mut shell, 1, Document::License, now),
            "nothing found yet"
        );

        shell.native(
            NativeEvent::Documents([true, false, false, false, false, false]),
            now,
        );
        shell.erase_screen();
        assert_eq!(
            shell.screen.about.shipped,
            [true, false, false, false, false, false]
        );
        assert!(
            !press(&mut shell, 2, Document::License, now),
            "another settings view"
        );
        assert!(!press(&mut shell, 1, Document::Notices, now), "not found");
        assert!(press(&mut shell, 1, Document::License, now));

        shell.native(NativeEvent::DocumentFailed, now);
        shell.erase_screen();
        assert!(shell.screen.about.failed);
        assert!(press(&mut shell, 1, Document::License, now));
        assert!(!shell.screen.about.failed, "a new try");

        shell.native(NativeEvent::DocumentFailed, now);
        shell.issue_opening();
        shell.erase_screen();
        assert!(!shell.screen.about.failed, "a new visit");
    }
}
