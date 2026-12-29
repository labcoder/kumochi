//! The pump's side of the permissions machine: it admits a row's presses against the page that
//! drew them, hands the backend's reports in, and owes the root each read, ask, link and release.
//! How it fits: docs/development/permissions.md.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kumochi_protocol::message::CaptureFailure;
use kumochi_shell_core::grants::{
    Access, AttemptId, Effect, End, Grant, Grants, How, Open, Page, Witness,
};
use kumochi_shell_core::link::{LinkEvent, Session};
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::platform::microphone::MicOwner;
use kumochi_shell_core::presence::role::{Capability, Reason, Report};

use super::voice_settings::{Admission, SettingsHost};
use super::{KeysLoss, KeysState, Next, Owed, Shell};
use crate::platform::erase::Page as Shown;
use crate::platform::grants_view::{GrantRow, GrantsDisplay, SETTINGS, WELCOME};
use crate::platform::shortcut::keys_wired_for;
use crate::platform::{GrantReport, Grants as _, Os};

/// A mounted shortcut section's lease on the presses it sends: the section revokes it when it
/// unmounts or its window loses focus, on the UI thread, whatever its host still passes on.
#[derive(Clone, Debug)]
pub(crate) struct Visit {
    id: u64,
    lease: Arc<AtomicU64>,
}

impl Visit {
    pub(crate) fn new(id: u64) -> Self {
        Self {
            id,
            lease: Arc::default(),
        }
    }

    /// Ends every claim taken so far; a press after it, from a refocused window, takes a new one.
    pub(crate) fn revoke(&self) {
        self.lease.fetch_add(1, Ordering::Release);
    }

    /// The claim a press sends now.
    pub(crate) fn claim(&self) -> Claim {
        Claim {
            id: self.id,
            lease: Arc::clone(&self.lease),
            at: self.lease.load(Ordering::Acquire),
        }
    }
}

/// A press's claim on its section's visit, live until the section revokes it.
#[derive(Clone, Debug)]
pub(crate) struct Claim {
    id: u64,
    lease: Arc<AtomicU64>,
    at: u64,
}

impl Claim {
    pub(crate) fn live(&self) -> bool {
        self.lease.load(Ordering::Acquire) == self.at
    }
}

impl PartialEq for Claim {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.at == other.at && Arc::ptr_eq(&self.lease, &other.lease)
    }
}

impl Eq for Claim {}

/// A press on a permission row, or the end of the section that drew it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GrantPress {
    /// One of the row's buttons, with the revision it was drawn at and its section's claim.
    Ask {
        grant: Grant,
        revision: u64,
        how: How,
        visit: Claim,
    },
    /// Not now, for the attempt the row drew.
    NotNow(AttemptId),
    /// The section's `visit` unmounted or its window lost focus.
    Left(u64),
    /// The person picked another Settings section in the host that sent it.
    Dismissed,
    /// A page showed or its window took focus again, or Check again: read the rows it draws.
    Check(&'static [Grant]),
}

/// The page whose row was pressed, which must still be shown until the attempt's ask goes out.
#[derive(Clone, Copy, Debug)]
pub(super) enum GrantPage {
    /// Settings' Shortcut section, in the dock's panel or the app window.
    Settings(Admission),
    /// A Welcome page that draws permissions.
    Welcome {
        window: u64,
        generation: u64,
        step: Welcome,
    },
}

pub(super) fn grants_in_welcome(step: Welcome) -> bool {
    matches!(step, Welcome::Permissions | Welcome::Shortcut)
}

/// The open attempt's press: its row, the page and the mounted section's claim that drew it.
#[derive(Clone, Debug)]
pub(super) struct Pressed {
    attempt: AttemptId,
    grant: Grant,
    page: GrantPage,
    visit: Claim,
}

/// Whether this build captures displays, which Screen Recording's row waits on.
pub(super) const DISPLAYS: Capability = if kumochi_shell_core::platform::CAPTURES_DISPLAYS {
    Capability::Available
} else {
    Capability::Unavailable(Reason::NoBackend)
};

impl Shell {
    /// The rows this build can use: a grant the backend gates, for a feature that's wired, as
    /// `report` says of the keys and `displays` of capturing them.
    pub(in crate::platform) fn usable_grants(
        gated: &[Grant],
        report: Report,
        displays: Capability,
    ) -> Grants {
        let usable: Vec<Grant> = gated
            .iter()
            .copied()
            .filter(|grant| match grant {
                Grant::Keys => keys_wired_for(report),
                // Nothing uses it yet: the row is the feature.
                Grant::Control => true,
                Grant::Screen => displays == Capability::Available,
                Grant::Microphone => MicOwner::CAPTURES,
            })
            .collect();
        Grants::new(&usable)
    }

    /// `page` is still shown and active, under the same settings view and session, and the shell
    /// neither quits nor erases.
    fn grant_page_admitted(&self, page: GrantPage) -> bool {
        if self.link.is_quitting() {
            return false;
        }
        let generation = match page {
            GrantPage::Settings(admission) => {
                if !self.settings_admitted(admission) {
                    return false;
                }
                admission.generation
            }
            GrantPage::Welcome {
                window,
                generation,
                step,
            } => {
                if self.quit
                    || self.inert()
                    || window != self.window
                    || !grants_in_welcome(step)
                    || self.page != Shown::Welcome(step)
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

    /// A press from `page`, taken only while that page is admitted and its section's claim holds.
    /// An attempt it opens keeps both, also one that ended another row's attempt to open; the
    /// check read is admitted against them again, and the section's end, if it reaches the pump
    /// first, ends the attempt before anything is asked.
    pub(super) fn grant_pressed(&mut self, page: GrantPage, press: GrantPress) {
        match press {
            GrantPress::Left(visit) => {
                self.grant_left(|pressed| pressed.visit.id == visit);
                return;
            }
            GrantPress::Dismissed => {
                if let GrantPage::Settings(admission) = page {
                    self.grant_host_dismissed(admission.host);
                }
                return;
            }
            _ => {}
        }
        if !self.grant_page_admitted(page)
            || matches!(&press, GrantPress::Ask { visit, .. } if !visit.live())
        {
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
            GrantPress::Check(drawn) => (self.grants.refresh(drawn), None),
            GrantPress::Left(_) | GrantPress::Dismissed => return,
        };
        // A press that took the attempt from another row owns it from here, with its own page.
        if let (Some(attempt), Some((grant, visit))) = (self.grants.open(), drawn)
            && self
                .pressed
                .as_ref()
                .is_none_or(|pressed| pressed.attempt != attempt)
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

    /// A Welcome page with grants left, by Continue, Back or closing Welcome: the attempt it pressed
    /// for ends, handed off or not, so neither a return to the page nor its helper outlives it.
    pub(super) fn grant_welcome_left(&mut self) {
        let welcome = |pressed: &Pressed| matches!(pressed.page, GrantPage::Welcome { .. });
        self.grant_left(welcome);
        if self.pressed.as_ref().is_some_and(welcome) {
            self.grant_end_open(End::Dismissed);
        }
    }

    /// The pressing Settings host was dismissed: Esc, Back to the dock, its window closed, or
    /// another of its sections picked. The attempt it pressed for ends, handed off or not. A panel
    /// that only lost the keyboard to System Settings isn't dismissed and never comes here.
    pub(super) fn grant_host_dismissed(&mut self, host: SettingsHost) {
        let pressed_here = self
            .pressed
            .as_ref()
            .is_some_and(|pressed| match pressed.page {
                GrantPage::Settings(admission) => match (admission.host, host) {
                    (SettingsHost::Panel(pressed), SettingsHost::Panel(dismissed)) => {
                        pressed == dismissed
                    }
                    (SettingsHost::Window(pressed), SettingsHost::Window(dismissed)) => {
                        pressed == dismissed
                    }
                    _ => false,
                },
                GrantPage::Welcome { .. } => false,
            });
        if pressed_here {
            self.grant_end_open(End::Dismissed);
        }
    }

    /// Ends the open attempt, whatever page pressed it: the session it was admitted under went,
    /// or the profile is being erased.
    pub(super) fn grant_end_open(&mut self, why: End) {
        if let Some(id) = self.grants.open() {
            let effects = self.grants.end(id, why);
            self.grant_effects(effects);
        }
    }

    /// Ends the open attempt `left` names, while it still checks: once its ask is out, the handoff
    /// outlives the page, whose window System Settings may have just taken focus from.
    fn grant_left(&mut self, left: impl FnOnce(&Pressed) -> bool) {
        let Some((attempt, grant)) = self
            .pressed
            .as_ref()
            .filter(|pressed| left(pressed))
            .map(|pressed| (pressed.attempt, pressed.grant))
        else {
            return;
        };
        let checking = self
            .grants
            .row(grant)
            .and_then(|row| row.open)
            .is_some_and(|open| open == (attempt, Open::Checking));
        if checking {
            let effects = self.grants.end(attempt, End::Invalid);
            self.grant_effects(effects);
        }
    }

    /// Whether Screen Recording's row read off; unread or failed doesn't count.
    pub(super) fn recording_off(&self) -> bool {
        (self.grants.row(Grant::Screen))
            .is_some_and(|row| !row.failed && row.seen.access == Access::Off)
    }

    /// What a capture's end on the open connection says of Screen Recording, whose read can go
    /// on saying on after the switch went off: the system's refusal marks its row, and a capture
    /// that finished clears the mark. Nothing else does either, so the two can't cross.
    pub(super) fn capture_heard(&mut self, event: &LinkEvent) {
        if event.stale(self.session.as_ref().map(Session::generation)) {
            return;
        }
        let effects = match event {
            LinkEvent::CaptureFailed {
                reason: CaptureFailure::NotPermitted,
                ..
            } => self.grants.refused(Grant::Screen),
            LinkEvent::CaptureDone { .. } => self.grants.used(Grant::Screen),
            _ => return,
        };
        self.grant_effects(effects);
    }

    /// Whether the system refused the last screenshot.
    pub(super) fn recording_refused(&self) -> bool {
        (self.grants.row(Grant::Screen)).is_some_and(|row| row.witness == Witness::Refused)
    }

    /// The box started to show its screen button, or that button's window took focus: reads
    /// Screen Recording, which the button waits on, while typed messages offer the screen. While
    /// the keys are lost for want of Input Monitoring it reads that next, since the button's
    /// reason then depends on that row and Chat draws no row that would read it. A read never
    /// asks.
    pub(super) fn screen_looked(&mut self) {
        if self.screen_offered().is_some() {
            let mut effects = self.grants.refresh(&[Grant::Screen]);
            if self.keys.state == KeysState::Lost(KeysLoss::NotGranted) {
                effects.extend(self.grants.refresh(&[Grant::Keys]));
            }
            self.grant_effects(effects);
        }
    }

    /// The backend's report. A check read is admitted against the pressing page and its section's
    /// claim: the press already matched the row's revision, and only the machine moves it since.
    pub(super) fn grant_told(&mut self, report: GrantReport) {
        let effects = match report {
            GrantReport::Read(grant, id, seen) => {
                let page = match &self.pressed {
                    Some(pressed)
                        if !pressed.visit.live() || !self.grant_page_admitted(pressed.page) =>
                    {
                        Page::Stale
                    }
                    _ => Page::Current,
                };
                self.grants.read(grant, id, seen, page)
            }
            GrantReport::Asked(id, route) => self.grants.asked(id, route),
            GrantReport::MicrophoneAnswered(id, access) => {
                if self.grants.open() == Some(id) {
                    self.grants.answered(id, access)
                } else {
                    self.grants.refresh(&[Grant::Microphone])
                }
            }
            GrantReport::Anchor(id, anchor) => {
                if self.grants.open() == Some(id) {
                    self.owed.push(Owed::Next(Next::GrantAnchor(id, anchor)));
                }
                return;
            }
            GrantReport::Gone(id) => self.grants.end(id, End::Gone),
            GrantReport::Due(id) => {
                for effect in self.grants.due(id) {
                    if let Effect::Read(grant, read) = effect {
                        self.owed.push(Owed::Next(Next::GrantPoll(id, grant, read)));
                    }
                }
                self.publish_shortcut();
                return;
            }
            GrantReport::Dropped(id) => self.grants.dropped(id),
            GrantReport::Unread(grant, read) => self.grants.unread(grant, read),
        };
        self.grant_effects(effects);
    }

    /// Not now on the helper: it ends the attempt it was shown for, wherever its row is.
    pub(super) fn grant_helper_dismissed(&mut self, id: AttemptId) {
        let effects = self.grants.end(id, End::NotNow);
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
            .as_ref()
            .is_some_and(|pressed| self.grants.open() != Some(pressed.attempt))
        {
            self.pressed = None;
        }
        for effect in effects {
            if let Effect::Say(grant) = effect {
                self.allowed = (self.allowed.0 + 1, Some(grant));
            } else {
                self.owed.push(Owed::Next(Next::Grant(effect)));
            }
        }
        self.publish_shortcut();
    }

    /// The rows every page with rows draws, each with the feature's own fact its words need.
    pub(super) fn grants_display(&self) -> GrantsDisplay {
        let reopen = self.keys.state == KeysState::Lost(KeysLoss::NotGranted);
        GrantsDisplay {
            rows: SETTINGS
                .iter()
                .filter_map(|&grant| {
                    Some(GrantRow {
                        grant,
                        state: self.grants.row(grant)?,
                        reopen: grant == Grant::Keys && reopen,
                    })
                })
                .collect(),
            allowed: self.allowed,
            pane: Os::control_pane(),
        }
    }

    /// Whether Welcome has a permission row to draw.
    pub(super) fn grants_for_welcome(&self) -> bool {
        WELCOME
            .iter()
            .any(|&grant| self.grants.row(grant).is_some())
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{DockPosition, Incarnation};
    use kumochi_shell_core::grants::place::Area;
    use kumochi_shell_core::grants::{Access, Guide, Offer, Open, Route, Seen};
    use kumochi_shell_core::link::{LinkEvent, LinkHandle, Session};

    use super::super::tests::settings_at;
    use super::*;

    const OFF: Seen = Seen {
        access: Access::Off,
        offer: Offer::Prompt,
    };

    /// The mounted shortcut section's id every press in these tests comes from.
    const VISIT: u64 = 7;

    thread_local! {
        static SECTION: Visit = Visit::new(VISIT);
    }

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
            step: Welcome::Shortcut,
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
                visit: SECTION.with(Visit::claim),
            },
        );
        effects(shell)
    }

    fn open(shell: &Shell) -> Option<(AttemptId, Open)> {
        shell.grants.row(Grant::Keys).and_then(|row| row.open)
    }

    #[test]
    fn welcome_permissions_refreshes_then_hands_off_and_leaving_retires_the_helper() {
        use crate::platform::welcome_view::WelcomeInput;

        let (mut shell, _) = shell();
        let step = Welcome::Permissions;
        shell.show(Shown::Welcome(step));
        let window = shell.window;
        let tell = |shell: &mut Shell, press| {
            shell.welcome_pressed(window, 1, step, WelcomeInput::Grant(press));
            effects(shell)
        };
        let [Effect::Read(Grant::Keys, read)] = tell(&mut shell, GrantPress::Check(WELCOME))[..]
        else {
            panic!("show reads the row before any press");
        };
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        assert_eq!(effects(&mut shell), []);
        let state = shell.grants_display().rows[0].state;
        assert_eq!(state.seen, OFF);
        let visit = Visit::new(10);
        let ask = GrantPress::Ask {
            grant: Grant::Keys,
            revision: state.revision,
            how: How::Settings,
            visit: visit.claim(),
        };
        let [Effect::Read(Grant::Keys, read)] = tell(&mut shell, ask.clone())[..] else {
            panic!("the button checks again before asking");
        };
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        let [Effect::Ask(id, Grant::Keys, How::Settings)] = effects(&mut shell)[..] else {
            panic!("the fresh read permits the handoff");
        };
        shell.grant_told(GrantReport::Asked(id, Ok(Route::Settings(Guide::List))));
        assert_eq!(
            effects(&mut shell),
            [
                Effect::Follow(id),
                Effect::Helper(Some((id, Grant::Keys, Guide::List)))
            ]
        );
        shell.welcome_pressed(window, 1, step, WelcomeInput::Continue);
        assert_eq!(shell.page, Shown::Welcome(Welcome::Voice));
        assert_eq!(
            effects(&mut shell),
            [Effect::Helper(None), Effect::Release(id, End::Dismissed)]
        );
        assert_eq!(tell(&mut shell, ask), []);
    }

    #[test]
    fn microphone_answers_only_finish_the_live_question_and_never_open_settings() {
        use crate::platform::welcome_view::WelcomeInput;

        for (end, access) in [
            (None, Access::Off),
            (None, Access::On),
            (Some(End::Dismissed), Access::On),
            (Some(End::NotNow), Access::Off),
        ] {
            let (mut shell, _) = shell();
            shell.grants = Grants::new(&[Grant::Microphone]);
            let step = Welcome::Permissions;
            shell.show(Shown::Welcome(step));
            let window = shell.window;
            let page = GrantPage::Welcome {
                window,
                generation: 1,
                step,
            };
            let revision = shell.grants.row(Grant::Microphone).unwrap().revision;
            let ask = GrantPress::Ask {
                grant: Grant::Microphone,
                revision,
                how: How::Main,
                visit: Visit::new(10).claim(),
            };
            shell.grant_pressed(page, ask.clone());
            shell.grant_pressed(page, ask);
            let [Effect::Read(Grant::Microphone, read)] = effects(&mut shell)[..] else {
                panic!("only one check");
            };
            shell.grant_told(GrantReport::Read(Grant::Microphone, read, Some(OFF)));
            let [Effect::Ask(id, Grant::Microphone, How::Main)] = effects(&mut shell)[..] else {
                panic!("only one ask");
            };
            shell.grant_told(GrantReport::Asked(id, Ok(Route::Prompt)));
            assert_eq!(
                shell.grants.row(Grant::Microphone).unwrap().open,
                Some((id, Open::Question))
            );
            if let Some(end) = end {
                if end == End::Dismissed {
                    shell.welcome_pressed(window, 1, step, WelcomeInput::Continue);
                } else {
                    shell.grant_pressed(page, GrantPress::NotNow(id));
                }
                assert_eq!(effects(&mut shell), [Effect::Release(id, end)]);
            }
            let before = shell.grants_display();
            shell.grant_told(GrantReport::MicrophoneAnswered(id, access));
            if end.is_some() {
                assert_eq!(shell.grants_display(), before);
                let [Effect::Read(Grant::Microphone, fresh)] = effects(&mut shell)[..] else {
                    panic!("only a fresh read after the question ended");
                };
                assert_ne!(fresh, read);
                let now = Seen {
                    access: Access::On,
                    offer: Offer::Settings,
                };
                shell.grant_told(GrantReport::Read(Grant::Microphone, fresh, Some(now)));
                assert_eq!(shell.grants.row(Grant::Microphone).unwrap().seen, now);
                assert_eq!(shell.allowed.1, None);
                assert_eq!(effects(&mut shell), []);
            } else {
                let end = if access == Access::On {
                    End::Allowed
                } else {
                    End::Answered
                };
                assert_eq!(effects(&mut shell), [Effect::Release(id, end)]);
                assert_eq!(
                    shell.grants.row(Grant::Microphone).unwrap().seen,
                    Seen {
                        access,
                        offer: Offer::Settings
                    }
                );
                assert_eq!(
                    shell.allowed.1,
                    (access == Access::On).then_some(Grant::Microphone)
                );
            }
        }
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
        let handoff = effects(&mut shell);
        assert_eq!(handoff.len(), 2);
        assert!(handoff.contains(&Effect::Follow(attempt)));
        assert!(handoff.contains(&Effect::Helper(Some((attempt, Grant::Keys, Guide::List)))));
        assert_eq!(open(&shell), Some((attempt, Open::Settings(Guide::List))));
        let row = shell.grants.row(Grant::Keys);
        assert_eq!(shell.shortcut, shell.shortcut.granting(row));
        assert_eq!(
            press(&mut shell, page, How::Settings),
            [Effect::Show(attempt)]
        );
        shell.grant_pressed(page, GrantPress::NotNow(attempt));
        let ended = effects(&mut shell);
        assert_eq!(ended.len(), 2);
        assert!(ended.contains(&Effect::Helper(None)));
        assert!(ended.contains(&Effect::Release(attempt, End::NotNow)));
    }

    #[test]
    fn only_gated_grants_with_wired_features_have_rows() {
        use kumochi_shell_core::presence::role::Role;

        let gated = [
            Grant::Microphone,
            Grant::Keys,
            Grant::Screen,
            Grant::Control,
        ];
        let (on, off) = (
            Capability::Available,
            Capability::Unavailable(Reason::NoBackend),
        );
        let rows = |gated_by_platform: &[Grant], report, displays| {
            let grants = Shell::usable_grants(gated_by_platform, report, displays);
            gated.map(|grant| grants.row(grant).is_some())
        };
        assert_eq!(
            rows(&gated, Report::wired(&[Role::Keys]), off),
            [MicOwner::CAPTURES, true, false, true]
        );
        assert_eq!(
            rows(&gated, Report::wired(&[]), on),
            [MicOwner::CAPTURES, false, true, true],
            "Screen Recording's row waits on the capture, the other apps' on no feature"
        );
        assert_eq!(rows(&[], Report::wired(&[Role::Keys]), on), [false; 4]);
    }

    /// Mutation: open Welcome's Permissions page for a row Welcome doesn't draw.
    #[test]
    fn welcome_has_a_permissions_page_only_for_a_row_it_draws() {
        let (mut shell, _) = shell();
        assert!(shell.grants_for_welcome());
        shell.grants = Grants::new(&[Grant::Control]);
        assert!(!shell.grants_for_welcome());
        assert_eq!(
            shell.grants_display().rows.len(),
            1,
            "Settings still draws it"
        );
    }

    /// An attempt handed to System Settings, with the helper it opened.
    fn handed(shell: &mut Shell, page: GrantPage) -> AttemptId {
        let [Effect::Read(Grant::Keys, read)] = press(shell, page, How::Main)[..] else {
            panic!("one read");
        };
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        let [Effect::Ask(attempt, ..)] = effects(shell)[..] else {
            panic!("one ask");
        };
        shell.grant_told(GrantReport::Asked(
            attempt,
            Ok(Route::Settings(Guide::List)),
        ));
        effects(shell);
        attempt
    }

    /// Where System Settings' window is goes to the root for the open attempt's helper only, and a
    /// due read polls the attempt's row only while that attempt is open, one poll at a time, and a
    /// poll that didn't run frees the row. Mutations: pass on a stale attempt's anchor; read for a
    /// stale attempt; read due as a plain read; leave the row reading after an unread poll.
    #[test]
    fn the_follow_s_reports_reach_the_helper_and_rows_only_for_the_open_attempt() {
        let (mut shell, page) = shell();
        let attempt = handed(&mut shell, page);
        let window = Area {
            x: 500.0,
            y: 200.0,
            width: 715.0,
            height: 600.0,
        };
        shell.grant_told(GrantReport::Anchor(attempt, Some(window)));
        let anchors: Vec<_> = shell
            .owed
            .drain(..)
            .filter_map(|owed| match owed {
                Owed::Next(Next::GrantAnchor(id, anchor)) => Some((id, anchor)),
                _ => None,
            })
            .collect();
        assert_eq!(anchors, [(attempt, Some(window))]);
        let polls = |shell: &mut Shell| -> Vec<_> {
            std::mem::take(&mut shell.owed)
                .into_iter()
                .filter_map(|owed| match owed {
                    Owed::Next(Next::GrantPoll(id, grant, read)) => Some((id, grant, read)),
                    _ => None,
                })
                .collect()
        };
        shell.grant_told(GrantReport::Due(attempt));
        let [(id, Grant::Keys, read)] = polls(&mut shell)[..] else {
            panic!("one poll");
        };
        assert_eq!(id, attempt);
        shell.grant_told(GrantReport::Due(attempt));
        assert_eq!(polls(&mut shell), [], "one poll at a time");
        shell.grant_told(GrantReport::Unread(Grant::Keys, read));
        assert_eq!(polls(&mut shell), [], "an unread poll queues none");
        shell.grant_told(GrantReport::Due(attempt));
        assert!(
            matches!(polls(&mut shell)[..], [(id, Grant::Keys, next)] if id == attempt && next != read),
            "the unread poll freed the row"
        );

        shell.grant_helper_dismissed(attempt);
        assert_eq!(
            effects(&mut shell),
            [Effect::Helper(None), Effect::Release(attempt, End::NotNow)],
            "Not now on the helper ends its attempt"
        );
        shell.grant_told(GrantReport::Anchor(attempt, Some(window)));
        shell.grant_told(GrantReport::Due(attempt));
        assert!(
            shell.owed.is_empty(),
            "a stale attempt's reports change nothing"
        );
    }

    #[test]
    fn a_tile_end_refreshes_only_its_handoff_and_is_not_permission() {
        let (mut shell, page) = shell();
        let attempt = handed(&mut shell, page);
        shell.grant_told(GrantReport::Dropped(attempt));
        let [Effect::Read(Grant::Keys, read)] = effects(&mut shell)[..] else {
            panic!("one read for this handoff");
        };
        assert_eq!(open(&shell), Some((attempt, Open::Settings(Guide::List))));
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        assert_eq!(effects(&mut shell), []);
        assert_eq!(open(&shell), Some((attempt, Open::Settings(Guide::List))));
        shell.grant_helper_dismissed(attempt);
        effects(&mut shell);
        shell.grant_told(GrantReport::Dropped(attempt));
        assert_eq!(effects(&mut shell), []);
        assert_eq!(open(&shell), None);
    }

    /// Other apps' pane was opened from a panel that has since gone, and the person presses Allow
    /// in the Shortcut section of a new host. That press ends the old handoff as Not now does and
    /// is its own press on its own page: the old attempt's release doesn't leave it without one,
    /// and what the old attempt or its panel still say changes nothing. Mutations: drop a press
    /// on another row; leave the new attempt with the old page, or with none.
    #[test]
    fn a_press_on_another_row_takes_the_attempt_and_its_page() {
        let (mut shell, page) = shell();
        shell.grants = Grants::new(&[Grant::Keys, Grant::Control]);
        shell.grant_pressed(page, GrantPress::Check(SETTINGS));
        for effect in effects(&mut shell) {
            let Effect::Read(grant, read) = effect else {
                panic!("only reads");
            };
            shell.grant_told(GrantReport::Read(grant, read, Some(OFF)));
        }
        let revision = shell.grants.row(Grant::Control).expect("the row").revision;
        shell.grant_pressed(
            page,
            GrantPress::Ask {
                grant: Grant::Control,
                revision,
                how: How::Settings,
                visit: SECTION.with(Visit::claim),
            },
        );
        let [Effect::Read(Grant::Control, read)] = effects(&mut shell)[..] else {
            panic!("one read");
        };
        shell.grant_told(GrantReport::Read(Grant::Control, read, Some(OFF)));
        let [Effect::Ask(old, ..)] = effects(&mut shell)[..] else {
            panic!("one ask");
        };
        shell.grant_told(GrantReport::Asked(old, Ok(Route::Settings(Guide::Choose))));
        effects(&mut shell);
        shell.pressed.as_mut().expect("the press").page = GrantPage::Settings(Admission {
            host: SettingsHost::Panel(3),
            generation: 1,
        });

        let taken = press(&mut shell, page, How::Main);
        let [
            Effect::Helper(None),
            Effect::Release(ended, End::NotNow),
            Effect::Read(Grant::Keys, read),
        ] = taken[..]
        else {
            panic!("the old handoff ends, then the new check reads: {taken:?}");
        };
        assert_eq!(ended, old);
        let (new, _) = open(&shell).expect("the keys' attempt");
        let owner = shell.pressed.as_ref().map(|pressed| {
            let here = matches!(pressed.page, GrantPage::Welcome { .. });
            (pressed.attempt, pressed.grant, here)
        });
        assert_eq!(owner, Some((new, Grant::Keys, true)));
        shell.grant_told(GrantReport::Asked(old, Ok(Route::Handed)));
        shell.grant_host_dismissed(SettingsHost::Panel(3));
        assert_eq!(effects(&mut shell), [], "nothing more from the old one");
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        assert_eq!(
            effects(&mut shell),
            [Effect::Ask(new, Grant::Keys, How::Main)],
            "Allow is usable"
        );
    }

    /// A handoff ends when the page that pressed it is dismissed, another of its host's sections
    /// is picked, or its session goes, never only because System Settings took the keyboard.
    /// Mutations: end only a checking attempt on Welcome's exit; end on any host's dismissal; keep
    /// a handoff across a section change, a new session or a lost link.
    #[test]
    fn a_dismissed_page_or_a_lost_session_ends_the_handoff() {
        let ended = |shell: &mut Shell, attempt, why| {
            let effects = effects(shell);
            assert_eq!(
                effects,
                [Effect::Helper(None), Effect::Release(attempt, why)]
            );
            assert_eq!(shell.grants.open(), None);
        };
        let (mut shell, page) = shell();
        let attempt = handed(&mut shell, page);
        shell.show(Shown::Welcome(Welcome::Voice));
        ended(&mut shell, attempt, End::Dismissed);

        let (mut shell, page) = self::shell();
        let attempt = handed(&mut shell, page);
        if let Some(pressed) = &mut shell.pressed {
            pressed.page = GrantPage::Settings(Admission {
                host: SettingsHost::Panel(3),
                generation: 1,
            });
        }
        shell.grant_host_dismissed(SettingsHost::Panel(4));
        assert_eq!(effects(&mut shell), [], "another panel");
        shell.grant_host_dismissed(SettingsHost::Panel(3));
        ended(&mut shell, attempt, End::Dismissed);

        let (mut shell, page) = self::shell();
        let attempt = handed(&mut shell, page);
        let at = |panel| {
            GrantPage::Settings(Admission {
                host: SettingsHost::Panel(panel),
                generation: 1,
            })
        };
        let visit = shell.pressed.as_mut().map(|pressed| {
            pressed.page = at(3);
            pressed.visit.id
        });
        shell.grant_pressed(at(3), GrantPress::Left(visit.expect("pressed")));
        assert_eq!(
            effects(&mut shell),
            [],
            "only the keyboard went to System Settings"
        );
        shell.grant_pressed(at(4), GrantPress::Dismissed);
        assert_eq!(effects(&mut shell), [], "another panel's section change");
        shell.grant_pressed(at(3), GrantPress::Dismissed);
        ended(&mut shell, attempt, End::Dismissed);

        let (mut shell, page) = self::shell();
        let attempt = handed(&mut shell, page);
        shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
        ended(&mut shell, attempt, End::Invalid);

        let (mut shell, page) = self::shell();
        let attempt = handed(&mut shell, page);
        shell.apply(LinkEvent::State(
            kumochi_shell_core::link::LinkState::Connecting,
        ));
        ended(&mut shell, attempt, End::Invalid);
    }

    /// The system's quit ends a handoff as it begins, so the follow's late reports and a late
    /// answer change nothing while the link takes its time to close, and no press starts one.
    /// Mutations: keep the handoff until the link's end; admit a press while quitting.
    #[test]
    fn a_begun_quit_ends_the_handoff_and_late_reports_change_nothing() {
        let (mut shell, page) = shell();
        let attempt = handed(&mut shell, page);
        assert!(
            shell.link.begin_quit(),
            "as `Quit::begin` does before the quit begins"
        );
        let (proved, _proof) = async_channel::bounded(1);
        shell.native(
            super::super::NativeEvent::QuitBegun(proved),
            std::time::Instant::now(),
        );
        assert_eq!(
            effects(&mut shell),
            [Effect::Helper(None), Effect::Release(attempt, End::Quit)]
        );
        shell.grant_told(GrantReport::Anchor(attempt, None));
        shell.grant_told(GrantReport::Due(attempt));
        shell.grant_told(GrantReport::Asked(
            attempt,
            Ok(Route::Settings(Guide::List)),
        ));
        assert!(
            shell.owed.iter().all(|owed| !matches!(
                owed,
                Owed::Next(Next::Grant(_) | Next::GrantAnchor(..) | Next::GrantPoll(..))
            )),
            "nothing follows a quit"
        );
        assert_eq!(press(&mut shell, page, How::Main), []);
    }

    /// System Settings' window gone ends the handoff and reads the row once more: a closed window
    /// is never taken as allowed. Mutation: leave the attempt open.
    #[test]
    fn a_gone_window_ends_the_handoff_and_reads_once_more() {
        let (mut shell, page) = shell();
        let attempt = handed(&mut shell, page);
        shell.grant_told(GrantReport::Gone(attempt));
        assert!(matches!(
            effects(&mut shell)[..],
            [
                Effect::Helper(None),
                Effect::Release(id, End::Gone),
                Effect::Read(Grant::Keys, _),
            ] if id == attempt
        ));
        assert_eq!(shell.grants.open(), None);
    }

    /// A press from a page that isn't shown, or from another settings view, starts nothing.
    /// Mutation: take a press without checking its page.
    #[test]
    fn a_press_from_a_page_no_longer_shown_starts_nothing() {
        let (mut shell, page) = shell();
        let stale = GrantPage::Welcome {
            window: shell.window,
            generation: 2,
            step: Welcome::Shortcut,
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

    /// The section's revoked claim fences its check read even when its end never reaches the pump,
    /// as when the host gates the section's presses by the tab it left; a press under a revoked
    /// claim starts nothing, and one after a new claim does. Mutations: admit the read without the
    /// claim; take a press under a revoked claim.
    #[test]
    fn a_revoked_claim_ends_the_check_with_no_word_from_the_section() {
        let (mut shell, page) = shell();
        let [Effect::Read(Grant::Keys, read)] = press(&mut shell, page, How::Main)[..] else {
            panic!("one read");
        };
        let (attempt, _) = open(&shell).expect("an open attempt");
        SECTION.with(Visit::revoke);
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        assert_eq!(
            effects(&mut shell),
            [Effect::Release(attempt, End::Invalid)]
        );

        let revision = shell.grants.row(Grant::Keys).expect("the row").revision;
        let stale = SECTION.with(Visit::claim);
        SECTION.with(Visit::revoke);
        let ask = |visit| GrantPress::Ask {
            grant: Grant::Keys,
            revision,
            how: How::Main,
            visit,
        };
        shell.grant_pressed(page, ask(stale));
        assert_eq!(effects(&mut shell), []);
        shell.grant_pressed(page, ask(SECTION.with(Visit::claim)));
        assert!(matches!(
            effects(&mut shell)[..],
            [Effect::Read(Grant::Keys, _)]
        ));
    }

    /// The real shortcut section, mounted under a host that, like the pop-out's, passes its
    /// presses on only while its tab is selected: Allow is pressed, then the tab changes before
    /// the check read lands. The section's end is dropped by the host, yet its unmount revokes
    /// the press's claim, so the read asks nothing. Mutation: don't revoke on unmount.
    #[test]
    fn a_section_unmounted_under_a_gated_host_asks_nothing() {
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        use nsh_core::desktop::WindowState;
        use nsh_core::element::{
            Component, Environment, IntoElement, NoEvent, Root, Scope, global, signal, when,
        };
        use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, MountItem, Points, Size};

        use crate::platform::shell::{KeysLoss, KeysState};
        use crate::platform::shortcut::Section;
        use kumochi_shell_core::input::shortcut::binding::Binding;

        thread_local! {
            static ROW: Cell<Option<kumochi_shell_core::grants::RowState>> = const { Cell::new(None) };
            static TABS: RefCell<Option<async_channel::Receiver<bool>>> = const { RefCell::new(None) };
            static SENT: RefCell<Vec<GrantPress>> = const { RefCell::new(Vec::new()) };
        }
        struct Host;
        impl Component for Host {
            type Props = ();
            type Event = NoEvent;

            fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
                global::<Section>().set(
                    Section::project(&Binding::default(), KeysState::Lost(KeysLoss::NotGranted))
                        .granting(ROW.get()),
                );
                let selected = signal(true);
                if let Some(tabs) = TABS.take() {
                    nsh_core::element::spawn(async move {
                        while let Ok(shown) = tabs.recv().await {
                            selected.set(shown);
                        }
                    });
                }
                let ask: Rc<dyn Fn(GrantPress)> = Rc::new(move |press| {
                    if selected.get_untracked() {
                        SENT.with_borrow_mut(|sent| sent.push(press));
                    }
                });
                when(selected, move || {
                    crate::platform::shortcut_section(Rc::clone(&ask))
                })
            }
        }

        let (mut shell, page) = shell();
        ROW.set(shell.grants.row(Grant::Keys));
        let (tab, tabs) = async_channel::bounded(1);
        TABS.set(Some(tabs));
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(440.0), Points(500.0)));
        let mut focused = WindowState::default();
        focused.visible = true;
        focused.focused = true;
        core.set_environment(Environment {
            window_state: Some(focused),
            ..Environment::default()
        });
        core.mount_root(&Root::new::<Host>(|| ()));
        let items = core.commit().expect("the section mounted").items;
        let label = items
            .iter()
            .find_map(|item| match item {
                MountItem::Text { id, text, .. } if text.text == "Allow Input Monitoring…" => {
                    Some(*id)
                }
                _ => None,
            })
            .expect("Allow's label");
        let allow = items
            .iter()
            .find_map(|item| match item {
                MountItem::Insert { parent, child, .. } if *child == label => Some(*parent),
                _ => None,
            })
            .expect("Allow");
        assert_eq!(
            SENT.take(),
            [GrantPress::Check(crate::platform::shortcut::ROW)],
            "showing reads the rows"
        );
        assert!(core.component_event(allow, EventKind::Press, &EventPayload::None));
        let [pressed] = SENT.take().try_into().expect("one press");
        shell.grant_pressed(page, pressed);
        let [Effect::Read(Grant::Keys, read)] = effects(&mut shell)[..] else {
            panic!("one read");
        };
        let (attempt, _) = open(&shell).expect("an open attempt");

        tab.try_send(false).expect("room for the tab change");
        core.run_component_tasks();
        drop(core.commit());
        assert_eq!(SENT.take(), [], "the host dropped the section's end");
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        assert_eq!(
            effects(&mut shell),
            [Effect::Release(attempt, End::Invalid)]
        );
    }

    /// A page reads the rows it draws when it shows, only while it's admitted, and never asks. It
    /// never starts the read of a row drawn elsewhere.
    /// Mutations: read for a page no longer shown; ask on a read; read every row for any page.
    #[test]
    fn a_shown_page_reads_its_rows_and_asks_nothing() {
        let (mut shell, page) = shell();
        shell.grants = Grants::new(&[Grant::Keys, Grant::Control]);
        shell.grant_pressed(page, GrantPress::Check(SETTINGS));
        assert_eq!(effects(&mut shell).len(), 2, "Settings draws both");
        shell.grants = Grants::new(&[Grant::Keys, Grant::Control]);
        shell.grant_pressed(page, GrantPress::Check(WELCOME));
        let [Effect::Read(Grant::Keys, read)] = effects(&mut shell)[..] else {
            panic!("one read");
        };
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(OFF)));
        assert_eq!(effects(&mut shell), []);
        assert_eq!(open(&shell), None);

        shell.page = Shown::Hidden;
        shell.grant_pressed(page, GrantPress::Check(WELCOME));
        assert_eq!(effects(&mut shell), []);
    }

    /// An attempt that ends allowed is counted for the rows, which say it, and its `Say` never
    /// reaches the root; the keys lost for want of the grant mark the row for a reopen. Mutations:
    /// hand `Say` to the root; leave the count; mark the row whatever the keys say.
    #[test]
    fn an_allowed_attempt_is_counted_for_the_rows_and_marks_a_needed_reopen() {
        let on = Seen {
            access: Access::On,
            offer: Offer::Settings,
        };
        let (mut shell, page) = shell();
        assert_eq!(shell.grants_display().allowed, (0, None));
        let [Effect::Read(Grant::Keys, read)] = press(&mut shell, page, How::Main)[..] else {
            panic!("one read");
        };
        let (attempt, _) = open(&shell).expect("an open attempt");
        shell.grant_told(GrantReport::Read(Grant::Keys, read, Some(on)));
        assert_eq!(
            effects(&mut shell),
            [Effect::Release(attempt, End::Allowed)]
        );
        let display = shell.grants_display();
        assert_eq!(display.allowed, (1, Some(Grant::Keys)));
        let [row] = display.rows[..] else {
            panic!("one row");
        };
        assert_eq!(
            (row.grant, row.state.seen.access, row.reopen),
            (Grant::Keys, Access::On, false)
        );

        shell.keys.state = KeysState::Lost(KeysLoss::NotGranted);
        assert!(shell.grants_display().rows[0].reopen);
        shell.keys.state = KeysState::Lost(KeysLoss::Failed);
        assert!(!shell.grants_display().rows[0].reopen);
    }
}
