//! The pump's side of the permissions machine: it admits a row's presses against the page that
//! drew them, hands the backend's reports in, and owes the root each read, ask, link and release.
//! How it fits: docs/development/permissions.md.

use kumochi_shell_core::grants::{AttemptId, Effect, End, Grant, Grants, How, Open, Page};
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::presence::role::Report;

use super::voice_settings::Admission;
use super::{Next, Owed, Shell};
use crate::platform::erase::Page as Shown;
use crate::platform::shortcut::keys_wired_for;
use crate::platform::{GrantReport, Grants as _, Os};

/// A press on a permission row, or the end of the section that drew it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GrantPress {
    /// One of the row's buttons, with the revision it was drawn at, from the section's `visit`.
    Ask {
        grant: Grant,
        revision: u64,
        how: How,
        visit: u64,
    },
    /// Not now, for the attempt the row drew.
    NotNow(AttemptId),
    /// The section's `visit` unmounted or its window lost focus.
    Left(u64),
}

/// The page whose row was pressed, which must still be shown until the attempt's ask goes out.
#[derive(Clone, Copy, Debug)]
pub(super) enum GrantPage {
    /// Settings' Shortcut section, in the dock's panel or the app window.
    Settings(Admission),
    /// Welcome's Shortcut page.
    Welcome { window: u64, generation: u64 },
}

/// The open attempt's press: its row, the page and the mounted section that drew it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pressed {
    attempt: AttemptId,
    grant: Grant,
    page: GrantPage,
    visit: u64,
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
    /// page and the section's visit; the check read is admitted against the page again, and the
    /// visit ending first ends the attempt, before anything is asked.
    pub(super) fn grant_pressed(&mut self, page: GrantPage, press: GrantPress) {
        if let GrantPress::Left(visit) = press {
            self.grant_left(|pressed| pressed.visit == visit);
            return;
        }
        if !self.grant_page_admitted(page) {
            return;
        }
        let (effects, drawn) = match press {
            GrantPress::Ask {
                grant,
                revision,
                how,
                visit,
            } => (
                self.grants.press(grant, revision, how),
                Some((grant, visit)),
            ),
            GrantPress::NotNow(id) => (self.grants.end(id, End::NotNow), None),
            GrantPress::Left(_) => return,
        };
        if self.pressed.is_none()
            && let (Some(attempt), Some((grant, visit))) = (self.grants.open(), drawn)
        {
            self.pressed = Some(Pressed {
                attempt,
                grant,
                page,
                visit,
            });
        }
        self.grant_effects(effects);
    }

    /// Welcome's Shortcut page left: an attempt it pressed for that hasn't asked yet ends, so a
    /// return to the page can't revive it.
    pub(super) fn grant_welcome_left(&mut self) {
        self.grant_left(|pressed| matches!(pressed.page, GrantPage::Welcome { .. }));
    }

    /// Ends the open attempt `left` names, while it still checks: once its ask is out, the handoff
    /// outlives the page, whose window System Settings may have just taken focus from.
    fn grant_left(&mut self, left: impl FnOnce(&Pressed) -> bool) {
        let Some(pressed) = self.pressed.filter(left) else {
            return;
        };
        let checking = self
            .grants
            .row(pressed.grant)
            .and_then(|row| row.open)
            .is_some_and(|open| open == (pressed.attempt, Open::Checking));
        if checking {
            let effects = self.grants.end(pressed.attempt, End::Invalid);
            self.grant_effects(effects);
        }
    }

    /// The backend's report. A check read is admitted against the pressing page: the press already
    /// matched the row's revision, and only the machine moves it since.
    pub(super) fn grant_told(&mut self, report: GrantReport) {
        let effects = match report {
            GrantReport::Read(grant, id, seen) => {
                let page = match self.pressed {
                    Some(pressed) if !self.grant_page_admitted(pressed.page) => Page::Stale,
                    _ => Page::Current,
                };
                self.grants.read(grant, id, seen, page)
            }
            GrantReport::Asked(id, route) => self.grants.asked(id, route),
        };
        self.grant_effects(effects);
    }

    /// The open attempt ends with the shell, and its effects go straight to the root, since the
    /// pump settles nothing after the link's end.
    pub(super) fn grants_quit(&mut self) -> Vec<Effect> {
        self.pressed = None;
        self.grants
            .open()
            .map_or_else(Vec::new, |id| self.grants.end(id, End::Quit))
    }

    fn grant_effects(&mut self, effects: Vec<Effect>) {
        if self
            .pressed
            .is_some_and(|pressed| self.grants.open() != Some(pressed.attempt))
        {
            self.pressed = None;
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

    /// The mounted shortcut section every press in these tests comes from.
    const VISIT: u64 = 7;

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
                visit: VISIT,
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

    /// Leaving Welcome's Shortcut page and coming back before the check read lands ends the
    /// attempt: the page that drew the press is gone, though the window and view are the same.
    /// Mutation: admit the check read by window, page and view alone.
    #[test]
    fn leaving_welcome_s_shortcut_page_and_returning_asks_nothing() {
        let (mut shell, page) = shell();
        let [Effect::Read(Grant::Keys, read)] = press(&mut shell, page, How::Main)[..] else {
            panic!("one read");
        };
        let (attempt, _) = open(&shell).expect("an open attempt");
        shell.show(Shown::Welcome(Welcome::Voice));
        shell.show(Shown::Welcome(Welcome::Shortcut));
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        assert_eq!(
            effects(&mut shell),
            [Effect::Release(attempt, End::Invalid)]
        );
    }

    /// The section that drew the press ending before the check read lands ends the attempt; any
    /// other section's end, or one after the ask went out, leaves it. Mutations: end on any
    /// section's end; end a handoff the ask already opened.
    #[test]
    fn the_drawing_section_ending_before_the_check_read_asks_nothing() {
        let (mut shell, page) = shell();
        let [Effect::Read(Grant::Keys, read)] = press(&mut shell, page, How::Main)[..] else {
            panic!("one read");
        };
        let (attempt, _) = open(&shell).expect("an open attempt");
        shell.grant_pressed(page, GrantPress::Left(VISIT + 1));
        assert_eq!(effects(&mut shell), []);
        shell.grant_pressed(page, GrantPress::Left(VISIT));
        assert_eq!(
            effects(&mut shell),
            [Effect::Release(attempt, End::Invalid)]
        );
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        assert_eq!(effects(&mut shell), []);

        let [Effect::Read(Grant::Keys, read)] = press(&mut shell, page, How::Main)[..] else {
            panic!("one read");
        };
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        let [Effect::Ask(attempt, ..)] = effects(&mut shell)[..] else {
            panic!("one ask");
        };
        shell.grant_pressed(page, GrantPress::Left(VISIT));
        assert_eq!(effects(&mut shell), []);
        assert_eq!(open(&shell).map(|(id, _)| id), Some(attempt));
    }

    /// The link's end, the pump's last event, still hands the root the open attempt's release, so
    /// the backend stops serving it. Mutation: leave the release owed when the pump returns.
    #[test]
    fn the_link_s_end_hands_the_root_the_attempt_s_release() {
        use std::pin::pin;
        use std::task::{Context, Poll, Waker};

        use kumochi_shell_core::presence::role::Role;

        let (mut shell, page) = shell();
        press(&mut shell, page, How::Main);
        let (attempt, _) = open(&shell).expect("an open attempt");
        let (links, links_out) = async_channel::unbounded();
        let (natives, natives_out) = async_channel::unbounded();
        drop((links, natives));
        let mut posts = Vec::new();
        {
            let running = pin!(super::super::run(
                shell,
                links_out,
                natives_out,
                None::<super::super::NoStage>,
                Report::wired(&[Role::Keys]),
                drop,
                |next| {
                    if let Next::Grant(effect) = next {
                        posts.push(effect);
                    }
                },
            ));
            assert_eq!(
                running.poll(&mut Context::from_waker(Waker::noop())),
                Poll::Ready(())
            );
        }
        assert_eq!(posts, [Effect::Release(attempt, End::Quit)]);
    }
}
