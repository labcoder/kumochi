//! The pump's admission for the tray's native menu and the working-task quit question.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{ControlToBrain, DEFAULT_WARN_ON_WORKING_QUIT, UpdateView};
use kumochi_shell_core::escape::{Escape, Panel};
use kumochi_shell_core::presence::wanted::Event as SurfaceEvent;
use kumochi_shell_core::settings::{QuitWarningAnswer, Save};

use super::{Act, Next, Offer, Owed, Pick, Request, Shell, WindowAsk};
use crate::platform::TrayAnchor;
use crate::platform::erase::Page;

const SAVE_BY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ticket(u64);

impl Ticket {
    pub(crate) fn new(serial: u64) -> Self {
        Self(serial)
    }

    pub(crate) fn serial(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Cancel,
    Quit { suppress: bool },
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum QuitAction {
    #[default]
    Quit,
    Cancel(Ticket),
    Pending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    MenuClosed(Ticket, Option<Pick>),
    Answer(Ticket, Decision),
    QuestionClosed(Ticket),
    QuestionUnproved(Ticket),
}

/// What the tray's menu shows only for now, as the pump knows it when it asks for the menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MenuShows {
    /// The peek's Esc control to mirror, while it shows.
    pub(crate) escape: Option<(Escape, u64)>,
    /// Restart to update, while a newer version can be installed.
    pub(crate) update: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    /// The menu at the clicked anchor, mirroring the peek's Esc control while it shows.
    Menu(Ticket, TrayAnchor, MenuShows),
    Question(Ticket),
    /// Restart to update's question, always asked, and whether a task works as it is.
    UpdateQuestion(Ticket, bool),
    Saving(Ticket),
    SaveFailed(Ticket),
    Dismiss(Ticket),
    /// Quit was declined: `NativeShell`'s pending quit request, and whoever waits on it, is refused.
    Declined,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Question {
    Waiting,
    Open,
    Saving { generation: u64, until: Instant },
    SaveFailed,
    Closing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    WaitingForMenu(TrayAnchor),
    Menu,
    QuitAfterMenu,
    Quit(Question),
}

#[derive(Debug, Default)]
pub(super) struct Tray {
    serial: u64,
    pending: Option<(Ticket, Flow)>,
    unproved: bool,
    /// The quit being asked for is Restart to update.
    update: bool,
}

impl Tray {
    fn start(&mut self, flow: Flow) -> bool {
        if self.pending.is_some() {
            return false;
        }
        let Some(serial) = self.serial.checked_add(1) else {
            return false;
        };
        self.serial = serial;
        self.pending = Some((Ticket::new(serial), flow));
        true
    }

    pub(super) fn blocks_capture(&self) -> bool {
        self.pending.is_some() || self.unproved
    }

    pub(super) fn quit_action(&self) -> QuitAction {
        match self.pending {
            Some((
                ticket,
                Flow::Quit(Question::Open | Question::Saving { .. } | Question::SaveFailed),
            )) => QuitAction::Cancel(ticket),
            Some((_, Flow::QuitAfterMenu | Flow::Quit(Question::Waiting | Question::Closing))) => {
                QuitAction::Pending
            }
            Some((_, Flow::WaitingForMenu(_) | Flow::Menu)) | None => QuitAction::Quit,
        }
    }
}

impl Shell {
    pub(super) fn ask_tray_menu(&mut self, at: TrayAnchor) {
        if !self.quit && self.tray.start(Flow::WaitingForMenu(at)) {
            self.capture.revoke();
        }
    }

    pub(super) fn ask_tray_quit(&mut self) {
        if self.quitting_or_restarting() {
            return;
        }
        match self.tray.pending {
            Some((ticket, Flow::Menu)) => {
                self.tray.pending = Some((ticket, Flow::QuitAfterMenu));
                return;
            }
            Some((_, Flow::Quit(Question::Closing))) => {
                // Its Cancel already won; a quit asked for meanwhile is declined with it.
                self.owed.push(Owed::Next(Next::Tray(Ask::Declined)));
                return;
            }
            Some((_, Flow::QuitAfterMenu | Flow::Quit(_))) => return,
            Some((_, Flow::WaitingForMenu(_))) => self.tray.pending = None,
            None => {}
        }
        self.tray.update = false;
        if self.attention.working().is_some() && self.warn_on_working_quit() {
            if self.tray.start(Flow::Quit(Question::Waiting)) {
                self.capture.revoke();
            }
        } else {
            self.accept_tray_quit();
        }
    }

    /// About's Restart to update: the Quit that ends with the brain starting a fresh shell,
    /// which installs first. Its question is always asked, whatever Quit's own warning is set
    /// to, and nothing happens while the tray's menu or a question is up.
    pub(super) fn ask_restart_to_update(&mut self) {
        if !self.quitting_or_restarting() && self.tray.start(Flow::Quit(Question::Waiting)) {
            self.tray.update = true;
            self.capture.revoke();
        }
    }

    pub(super) fn tray_reply(&mut self, reply: Reply, now: Instant) -> Option<Request> {
        self.tray_reply_for::<{ kumochi_protocol::constants::SCOPED_GATE }>(reply, now)
    }

    pub(super) fn tray_reply_for<const SCOPED: bool>(
        &mut self,
        reply: Reply,
        now: Instant,
    ) -> Option<Request> {
        let (current, flow) = self.tray.pending?;
        match (reply, flow) {
            (Reply::MenuClosed(ticket, _), Flow::QuitAfterMenu) if current == ticket => {
                self.tray.pending = None;
                self.picked_from_menu(Some(Pick::Quit), now)
            }
            (Reply::MenuClosed(ticket, pick), Flow::Menu) if current == ticket => {
                self.tray.pending = None;
                if SCOPED
                    && pick == Some(Pick::Quit)
                    && !self.quitting_or_restarting()
                    && self.attention.working().is_none()
                    && let Some(session) = self.session.as_ref().filter(|s| s.open())
                {
                    let act = self.end(super::Act::TrayQuit(session.generation()));
                    self.owed.push(Owed::Next(Next::TrayGiveBack));
                    self.owed.extend(act.map(Owed::Act));
                    return None;
                }
                self.picked_from_menu(pick, now)
            }
            (Reply::QuestionClosed(ticket), Flow::Quit(question)) if current == ticket => {
                self.tray.pending = None;
                self.closed_undecided(question);
                None
            }
            (Reply::QuestionUnproved(ticket), Flow::Quit(question)) if current == ticket => {
                self.tray.pending = None;
                self.tray.unproved = true;
                self.closed_undecided(question);
                None
            }
            (Reply::Answer(ticket, Decision::Cancel), _)
                if self.tray.quit_action() == QuitAction::Cancel(ticket) =>
            {
                self.tray.pending = Some((ticket, Flow::Quit(Question::Closing)));
                self.owed.extend([
                    Owed::Next(Next::Tray(Ask::Dismiss(ticket))),
                    Owed::Next(Next::Tray(Ask::Declined)),
                ]);
                None
            }
            (
                Reply::Answer(ticket, Decision::Quit { suppress: true }),
                Flow::Quit(Question::Open),
            ) if current == ticket => {
                self.save_quit_choice(ticket, now);
                None
            }
            (
                Reply::Answer(ticket, Decision::Quit { suppress: false }),
                Flow::Quit(Question::Open | Question::SaveFailed),
            ) if current == ticket => {
                self.accept_tray_quit();
                None
            }
            _ => None,
        }
    }

    fn save_quit_choice(&mut self, ticket: Ticket, now: Instant) {
        let pair = self.session.as_ref().filter(|session| session.open());
        let sent = pair.filter(|session| {
            self.prefs
                .apply_save(
                    Save::SuppressQuitWarning(ticket.0),
                    Some((&self.link, session)),
                )
                .result
                == Ok(true)
        });
        if let Some(session) = sent {
            let until = now + SAVE_BY;
            self.tray.pending = Some((
                ticket,
                Flow::Quit(Question::Saving {
                    generation: session.generation(),
                    until,
                }),
            ));
            self.owed.extend([
                Owed::Next(Next::Tray(Ask::Saving(ticket))),
                Owed::Next(Next::Wake(until)),
            ]);
        } else {
            self.quit_save_failed(ticket);
        }
    }

    /// A question that closed before anyone answered it declined the quit; Cancel's own close
    /// already did.
    fn closed_undecided(&mut self, question: Question) {
        if question != Question::Closing {
            self.owed.push(Owed::Next(Next::Tray(Ask::Declined)));
        }
    }

    fn quit_save_failed(&mut self, ticket: Ticket) {
        self.tray.pending = Some((ticket, Flow::Quit(Question::SaveFailed)));
        self.owed
            .push(Owed::Next(Next::Tray(Ask::SaveFailed(ticket))));
    }

    pub(super) fn quit_warning_answered(
        &mut self,
        generation: u64,
        answer: QuitWarningAnswer,
        now: Instant,
    ) {
        if let Some((
            ticket,
            Flow::Quit(Question::Saving {
                generation: current,
                until,
            }),
        )) = self.tray.pending
            && ticket.0 == answer.request
            && current == generation
            && now < until
        {
            if answer.saved {
                self.accept_tray_quit();
            } else {
                self.quit_save_failed(ticket);
            }
        }
    }

    /// Carries the menu's foreground handoff to the exact window ask. If nothing was asked for
    /// and Quit's question did not start, the foreground goes back first.
    fn picked_from_menu(&mut self, pick: Option<Pick>, now: Instant) -> Option<Request> {
        let from = self.owed.len();
        let request = pick.and_then(|pick| self.picked(pick, now));
        for owed in &mut self.owed[from..] {
            if let Owed::Next(Next::Window(ask)) = owed
                && let WindowAsk::Show {
                    generation,
                    landing,
                } = *ask
            {
                if matches!(pick, Some(Pick::Window(_) | Pick::Settings(_))) {
                    *ask = WindowAsk::ShowFromMenu {
                        generation,
                        landing,
                    };
                }
                return request;
            }
        }
        if !matches!(self.tray.pending, Some((_, Flow::Quit(_)))) {
            self.owed.insert(from, Owed::Next(Next::TrayGiveBack));
        }
        request
    }

    fn warn_on_working_quit(&self) -> bool {
        self.session
            .as_ref()
            .filter(|session| {
                session.open() && Some(session.generation()) == self.prefs.view_generation()
            })
            .and_then(|_| self.prefs.view())
            .map_or(DEFAULT_WARN_ON_WORKING_QUIT, |view| {
                view.warn_on_working_quit
            })
    }

    pub(super) fn advance_tray(&mut self, now: Instant) {
        let Some((ticket, flow)) = self.tray.pending else {
            return;
        };
        if self.quitting_or_restarting() {
            if flow == Flow::Quit(Question::Waiting) {
                self.tray.pending = None;
            }
            return;
        }
        match flow {
            Flow::Quit(Question::Saving { generation, until })
                if now >= until
                    || !self
                        .session
                        .as_ref()
                        .is_some_and(|s| s.generation() == generation && s.open()) =>
            {
                self.quit_save_failed(ticket);
            }
            _ if self.capture.has_published_capture(now) => {}
            Flow::WaitingForMenu(at) => {
                self.tray.pending = Some((ticket, Flow::Menu));
                let shows = MenuShows {
                    escape: self.escape_control(now),
                    update: self.prefs.update().is_some_and(UpdateView::installs),
                };
                self.owed
                    .push(Owed::Next(Next::Tray(Ask::Menu(ticket, at, shows))));
            }
            Flow::Quit(Question::Waiting) => {
                let working = self.attention.working().is_some();
                if working || self.tray.update {
                    self.tray.pending = Some((ticket, Flow::Quit(Question::Open)));
                    let ask = if self.tray.update {
                        Ask::UpdateQuestion(ticket, working)
                    } else {
                        Ask::Question(ticket)
                    };
                    self.owed.push(Owed::Next(Next::Tray(ask)));
                } else {
                    self.accept_tray_quit();
                }
            }
            _ => {}
        }
    }

    fn accept_tray_quit(&mut self) {
        if let Some((
            ticket,
            Flow::Quit(Question::Open | Question::Saving { .. } | Question::SaveFailed),
        )) = self.tray.pending.take()
        {
            self.owed.push(Owed::Next(Next::Tray(Ask::Dismiss(ticket))));
        }
        // Restart to update is a Quit only once the brain was told: an untold brain would
        // just quit, and nothing would open again.
        let update = std::mem::take(&mut self.tray.update);
        let told = !update
            || self.session.as_ref().is_some_and(|session| {
                session.open()
                    && self
                        .link
                        .send_control(session, ControlToBrain::RestartToUpdate)
            });
        if self.quitting_or_restarting() {
            return;
        }
        if told {
            let act = self.end(if update { Act::Update } else { Act::Quit });
            self.owed.extend(act.map(Owed::Act));
        } else {
            // A Quit that joined the question is declined with it, or the system would wait on
            // it and hear no later one.
            self.owed.push(Owed::Next(Next::Tray(Ask::Declined)));
        }
    }

    /// A tray pick: a position is saved and wanted, a Retry counts only while the tray shows it,
    /// once, and nothing counts after the quit.
    pub(super) fn picked(&mut self, pick: Pick, now: Instant) -> Option<Request> {
        if self.quit {
            return None;
        }
        match pick {
            Pick::Position(_) if self.inert() => None,
            Pick::Open => {
                if !self.inert() && !matches!(self.page, Page::Welcome(_)) {
                    self.surface(SurfaceEvent::TrayOpen, now);
                }
                None
            }
            Pick::Window(tab) => {
                if !self.inert() && !matches!(self.page, Page::Welcome(_)) {
                    self.surface(SurfaceEvent::OpenWindow(tab), now);
                }
                None
            }
            Pick::Settings(target) => {
                if !self.inert() && !matches!(self.page, Page::Welcome(_)) {
                    self.surface(SurfaceEvent::OpenSettings(target), now);
                }
                None
            }
            Pick::Position(position) => {
                let pair = self.session.as_ref().map(|session| (&self.link, session));
                self.prefs.apply_save(Save::DockPosition(position), pair);
                let choice = self.prefs.dock_position_choice()?;
                self.placing.pick(choice.into(), &mut self.dock, now)
            }
            Pick::Retry(id) if self.offer == Offer::Shown(id) => {
                self.offer = Offer::Retrying;
                self.owed.extend([
                    Owed::Act(Act::Retry(self.link.clone())),
                    Owed::Act(Act::Reconnecting),
                    Owed::Next(Next::Offer(None)),
                ]);
                None
            }
            // What an earlier connection's Stop was for went with it. A drawing to Clear didn't.
            Pick::Escape(Escape::Stop, pair) if pair != self.pair() => None,
            Pick::Escape(shown, _) => {
                // A hold the press ended goes first, since it would take the Esc.
                if shown == Escape::Stop {
                    self.drain_hold_gave_way(now);
                    let held = self.hold.state.escape_owner();
                    if let Some(held) = held.filter(|held| self.link.hold_stopped(*held)) {
                        let question = self.question_waits();
                        self.retire_selected_hold(held);
                        // The Stop shown was that question's, so what else moves stays.
                        if question {
                            return None;
                        }
                    }
                }
                if (self.escape_control(now)).is_some_and(|(control, _)| control == shown) {
                    self.escape(Panel::Closed, now);
                }
                None
            }
            Pick::Retry(_) => None,
            Pick::Update => {
                // Asked again here: the menu may have stayed open past the last try.
                if self.prefs.update().is_some_and(UpdateView::installs) {
                    self.ask_restart_to_update();
                }
                None
            }
            Pick::Quit => {
                self.ask_tray_quit();
                None
            }
        }
    }
}
