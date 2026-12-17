//! The pump's side of the permissions machine: it admits a row's presses against the page that
//! drew them, hands the backend's reports in, and owes the root each read, ask, link and release.
//! How it fits: docs/development/permissions.md.

use kumochi_shell_core::grants::{AttemptId, Effect, End, Grant, Grants, How, Page};
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::presence::role::Report;

use super::voice_settings::Admission;
use super::{Next, Owed, Shell};
use crate::platform::erase::Page as Shown;
use crate::platform::shortcut::keys_wired_for;
use crate::platform::{GrantReport, Grants as _, Os};

/// A press on a permission row, as drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GrantPress {
    /// One of the row's buttons, at the revision it was drawn with.
    Ask {
        grant: Grant,
        revision: u64,
        how: How,
    },
    /// Not now, for the attempt the row drew.
    NotNow(AttemptId),
}

/// The page whose row was pressed, which must still be shown until the attempt's ask goes out.
#[derive(Clone, Copy, Debug)]
pub(super) enum GrantPage {
    /// Settings' Shortcut section, in the dock's panel or the app window.
    Settings(Admission),
    /// Welcome's Shortcut page.
    Welcome { window: u64, generation: u64 },
}

impl Shell {
    /// The rows this build can use: a grant the backend gates, for a feature that's wired.
    pub(super) fn usable_grants(report: Report) -> Grants {
        let usable: Vec<Grant> = Os::GATED
            .iter()
            .copied()
            .filter(|&grant| grant != Grant::Keys || keys_wired_for(report))
            .collect();
        Grants::new(&usable)
    }

    /// `page` is still shown and active, under the same settings view and session, and the shell
    /// neither quits nor erases.
    fn grant_page_admitted(&self, page: GrantPage) -> bool {
        let generation = match page {
            GrantPage::Settings(admission) => {
                if !self.settings_admitted(admission) {
                    return false;
                }
                admission.generation
            }
            GrantPage::Welcome { window, generation } => {
                if self.quit
                    || self.inert()
                    || window != self.window
                    || self.page != Shown::Welcome(Welcome::Shortcut)
                    || self.prefs.view_generation() != Some(generation)
                {
                    return false;
                }
                generation
            }
        };
        self.session
            .as_ref()
            .is_some_and(|session| session.open() && session.generation() == generation)
    }

    /// A press from `page`, taken only while that page is admitted. An attempt it opens keeps the
    /// page, which its check read is admitted against again before anything is asked.
    pub(super) fn grant_pressed(&mut self, page: GrantPage, press: GrantPress) {
        if !self.grant_page_admitted(page) {
            return;
        }
        let effects = match press {
            GrantPress::Ask {
                grant,
                revision,
                how,
            } => self.grants.press(grant, revision, how),
            GrantPress::NotNow(id) => self.grants.end(id, End::NotNow),
        };
        if self.grant_page.is_none()
            && let Some(id) = self.open_attempt()
        {
            self.grant_page = Some((id, page));
        }
        self.grant_effects(effects);
    }

    /// The backend's report. A check read is admitted against the pressing page: the press already
    /// matched the row's revision, and only the machine moves it since.
    pub(super) fn grant_told(&mut self, report: GrantReport) {
        let effects = match report {
            GrantReport::Read(grant, id, seen) => {
                let page = match self.grant_page {
                    Some((_, page)) if !self.grant_page_admitted(page) => Page::Stale,
                    _ => Page::Current,
                };
                self.grants.read(grant, id, seen, page)
            }
            GrantReport::Asked(id, route) => self.grants.asked(id, route),
        };
        self.grant_effects(effects);
    }

    /// The open attempt ends with the shell, so nothing it queued reaches the system.
    pub(super) fn grants_quit(&mut self) {
        if let Some(id) = self.open_attempt() {
            let effects = self.grants.end(id, End::Quit);
            self.grant_effects(effects);
        }
    }

    fn open_attempt(&self) -> Option<AttemptId> {
        Os::GATED
            .iter()
            .find_map(|&grant| self.grants.row(grant)?.open)
            .map(|(id, _)| id)
    }

    fn grant_effects(&mut self, effects: Vec<Effect>) {
        if self
            .grant_page
            .is_some_and(|(id, _)| self.open_attempt() != Some(id))
        {
            self.grant_page = None;
        }
        self.owed.extend(
            effects
                .into_iter()
                .map(|effect| Owed::Next(Next::Grant(effect))),
        );
        self.publish_shortcut();
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{DockPosition, Incarnation};
    use kumochi_shell_core::grants::{Access, Guide, Offer, Open, Route, Seen};
    use kumochi_shell_core::link::{LinkEvent, LinkHandle, Session};

    use super::super::tests::settings_at;
    use super::*;

    const OFF: Seen = Seen {
        access: Access::Off,
        offer: Offer::Prompt,
    };

    /// A shell on Welcome's Shortcut page under session and settings view 1, whose build gates
    /// Input Monitoring whatever system runs the test.
    fn shell() -> (Shell, GrantPage) {
        let mut shell = Shell::new(LinkHandle::detached());
        shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
        shell.apply(settings_at(1, DockPosition::Center));
        shell.page = Shown::Welcome(Welcome::Shortcut);
        shell.grants = Grants::new(&[Grant::Keys]);
        shell.owed.clear();
        let page = GrantPage::Welcome {
            window: shell.window,
            generation: 1,
        };
        (shell, page)
    }

    fn effects(shell: &mut Shell) -> Vec<Effect> {
        shell
            .owed
            .drain(..)
            .filter_map(|owed| match owed {
                Owed::Next(Next::Grant(effect)) => Some(effect),
                _ => None,
            })
            .collect()
    }

    fn press(shell: &mut Shell, page: GrantPage, how: How) -> Vec<Effect> {
        let revision = shell.grants.row(Grant::Keys).expect("the row").revision;
        shell.grant_pressed(
            page,
            GrantPress::Ask {
                grant: Grant::Keys,
                revision,
                how,
            },
        );
        effects(shell)
    }

    fn open(shell: &Shell) -> Option<(AttemptId, Open)> {
        shell.grants.row(Grant::Keys).and_then(|row| row.open)
    }

    /// A press reads first, its read asks, and the shortcut section draws the opened handoff.
    /// Mutations: ask without the read; owe nothing; leave the section's row stale.
    #[test]
    fn a_press_reads_then_asks_and_the_section_draws_the_handoff() {
        let (mut shell, page) = shell();
        let [Effect::Read(Grant::Keys, read)] = press(&mut shell, page, How::Main)[..] else {
            panic!("one read");
        };
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        let [Effect::Ask(attempt, Grant::Keys, How::Main)] = effects(&mut shell)[..] else {
            panic!("one ask");
        };
        shell.grant_told(GrantReport::Asked(
            attempt,
            Ok(Route::Settings(Guide::List)),
        ));
        assert_eq!(
            effects(&mut shell),
            [
                Effect::Follow(attempt),
                Effect::Helper(Some((attempt, Grant::Keys, Guide::List)))
            ]
        );
        assert_eq!(open(&shell), Some((attempt, Open::Settings(Guide::List))));
        let row = shell.grants.row(Grant::Keys);
        assert_eq!(shell.shortcut, shell.shortcut.granting(row));
        assert_eq!(
            press(&mut shell, page, How::Settings),
            [Effect::Show(attempt)]
        );
        shell.grant_pressed(page, GrantPress::NotNow(attempt));
        assert_eq!(
            effects(&mut shell),
            [Effect::Helper(None), Effect::Release(attempt, End::NotNow)]
        );
    }

    /// A press from a page that isn't shown, or from another settings view, starts nothing.
    /// Mutation: take a press without checking its page.
    #[test]
    fn a_press_from_a_page_no_longer_shown_starts_nothing() {
        let (mut shell, page) = shell();
        let stale = GrantPage::Welcome {
            window: shell.window,
            generation: 2,
        };
        assert_eq!(press(&mut shell, stale, How::Main), []);
        shell.page = Shown::Welcome(Welcome::Voice);
        assert_eq!(press(&mut shell, page, How::Main), []);
        assert_eq!(open(&shell), None);
    }

    /// The page closing between the press and its check read ends the attempt before it asks.
    /// Mutation: admit the check read against the shell alone.
    #[test]
    fn a_page_closed_before_the_check_read_asks_nothing() {
        let (mut shell, page) = shell();
        let [Effect::Read(Grant::Keys, read)] = press(&mut shell, page, How::Main)[..] else {
            panic!("one read");
        };
        let (attempt, _) = open(&shell).expect("an open attempt");
        shell.page = Shown::Welcome(Welcome::Voice);
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        assert_eq!(
            effects(&mut shell),
            [Effect::Release(attempt, End::Invalid)]
        );
    }

    /// A new session between the press and its check read ends the attempt before it asks.
    /// Mutation: leave the session out of the page's admission.
    #[test]
    fn a_new_session_before_the_check_read_asks_nothing() {
        let (mut shell, page) = shell();
        let [Effect::Read(Grant::Keys, read)] = press(&mut shell, page, How::Main)[..] else {
            panic!("one read");
        };
        let (attempt, _) = open(&shell).expect("an open attempt");
        shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
        shell.page = Shown::Welcome(Welcome::Shortcut);
        shell
            .owed
            .retain(|owed| matches!(owed, Owed::Next(Next::Grant(_))));
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        assert_eq!(
            effects(&mut shell),
            [Effect::Release(attempt, End::Invalid)]
        );
    }

    /// The quit ends the open attempt, so its check read asks nothing, and no later press starts
    /// one. Mutations: keep the attempt through the quit; admit a press while quitting.
    #[test]
    fn the_quit_ends_the_attempt_and_nothing_is_asked_after() {
        let (mut shell, page) = shell();
        let [Effect::Read(Grant::Keys, read)] = press(&mut shell, page, How::Main)[..] else {
            panic!("one read");
        };
        let (attempt, _) = open(&shell).expect("an open attempt");
        drop(shell.ask_quit());
        assert_eq!(effects(&mut shell), [Effect::Release(attempt, End::Quit)]);
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        assert_eq!(effects(&mut shell), []);
        assert_eq!(press(&mut shell, page, How::Main), []);
    }
}
