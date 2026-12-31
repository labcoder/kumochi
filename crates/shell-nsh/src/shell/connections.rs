//! The two Settings hosts and Welcome share one portable model. Each host's visit retires
//! its own presses, and only Settings hosts keep GitHub's automatic listing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use kumochi_protocol::message::{KeyCheckOutcome, KeyView, RepoName, UserCode};
use kumochi_shell_core::connections::{
    Action, ActionKind, Connections, Lent, RepoChoices, Row, Surface, Taken, Ticket,
};
use kumochi_shell_core::key_paste::{KeyPaste, PasteFailure, Removal, SavedKey};
use kumochi_shell_core::link::{LinkEvent, Session};
use kumochi_shell_core::onboarding::{Leave, Welcome};

use super::{Next, Owed, Shell};
use crate::platform::erase::Page;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Host {
    Panel(u64),
    Window(kumochi_shell_core::presence::wanted::Generation),
    Welcome(u64),
}

impl Host {
    fn index(self) -> usize {
        match self {
            Self::Welcome(_) => 0,
            Self::Panel(_) => 1,
            Self::Window(_) => 2,
        }
    }

    fn surface(self) -> Surface {
        if matches!(self, Self::Welcome(_)) {
            Surface::Welcome
        } else {
            Surface::Settings
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Visit(Arc<AtomicBool>);

impl Visit {
    pub(crate) fn live(&self) -> bool {
        !self.0.load(Ordering::Acquire)
    }

    pub(crate) fn retire(&self) {
        self.0.store(true, Ordering::Release);
    }
}

impl PartialEq for Visit {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Visit {}

#[derive(Debug)]
pub(crate) enum Input {
    Enter(Visit),
    Leave(Visit),
    BindKey(
        Visit,
        Admission,
        std::sync::Weak<()>,
        async_channel::Sender<KeyBinding>,
    ),
    LendKey(KeyBinding, async_channel::Sender<Loan>),
    KeyReturned,
    CancelKey(Ticket),
    Press(Visit, Action),
    ConfirmDisconnect(Visit, Action),
    ChooseRepository(Visit, RepoChoices, RepoName),
}

pub(crate) struct Loan {
    pub(crate) ticket: Ticket,
    pub(crate) frame: Lent,
    pub(crate) answer: async_channel::Sender<Option<Taken>>,
}

struct Submission {
    host: Host,
    binding: KeyBinding,
    ticket: Ticket,
    answer: Option<async_channel::Receiver<Option<Taken>>>,
}

#[derive(Clone)]
pub(crate) struct KeyBinding {
    visit: Visit,
    session: Session,
    generation: Admission,
    mount: std::sync::Weak<()>,
}

impl std::fmt::Debug for KeyBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyBinding")
    }
}

impl KeyBinding {
    pub(crate) fn live(&self) -> bool {
        self.mount.strong_count() != 0
            && self.generation.0.strong_count() != 0
            && self.visit.live()
            && self.session.open()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Admission(pub(crate) std::sync::Weak<()>);

impl PartialEq for Admission {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Eq for Admission {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Challenge {
    pub(crate) code: UserCode,
    pub(crate) expires: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Projection {
    pub(crate) rows: [Row; 4],
    pub(crate) inline: Option<Inline>,
    pub(crate) admission: Option<Admission>,
    pub(crate) needs_you: bool,
    pub(crate) can_manage_usage: bool,
    pub(crate) repo_choices: Option<RepoChoices>,
    pub(crate) challenge: Option<Challenge>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Inline {
    pub(crate) access: KeyAccess,
    pub(crate) view: KeyView,
    pub(crate) revision: Option<u64>,
    pub(crate) removal: Removal,
    pub(crate) failure: Option<PasteFailure>,
    pub(crate) attempt: Option<(u64, KeyCheckOutcome)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyAccess {
    Editable,
    Checking,
    Locked,
    Unavailable,
}

impl Projection {
    fn read(model: &Connections, now: Instant) -> Self {
        let entry = model.key_entry();
        let key = model.key_paste();
        let saved = model.saved_key();
        Self {
            rows: model.rows(now),
            inline: entry.enabled.then(|| Inline {
                access: if entry.deadline.is_some() {
                    KeyAccess::Checking
                } else if !entry.available {
                    KeyAccess::Unavailable
                } else if !key.can_paste() || saved == SavedKey::Unknown {
                    KeyAccess::Locked
                } else {
                    KeyAccess::Editable
                },
                view: key.view().unwrap_or(KeyView::Missing),
                revision: match saved {
                    SavedKey::At(n) => Some(n),
                    SavedKey::Missing | SavedKey::Unknown => None,
                },
                removal: key.removal(),
                failure: entry.failure,
                attempt: entry.outcome,
            }),
            admission: None,
            needs_you: model.needs_you(now),
            can_manage_usage: model.can_manage_usage(),
            repo_choices: model.repo_choices(),
            challenge: model
                .device_challenge(now)
                .map(|(code, expires)| Challenge {
                    code: code.clone(),
                    expires,
                }),
        }
    }
}

impl Default for Projection {
    fn default() -> Self {
        Self::read(&Connections::default(), Instant::now())
    }
}

#[derive(Default)]
pub(super) struct Mounted {
    model: Connections,
    visits: [Option<(Host, Visit)>; 3],
    last: Projection,
    session: Option<u64>,
    #[cfg(debug_assertions)]
    fixture_engine: bool,
    key_generation: Option<Arc<()>>,
    key_deadline: Option<Instant>,
    submission: Option<Submission>,
    dirty: bool,
}

impl std::fmt::Debug for Mounted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mounted Connections")
    }
}

/// The GitHub entry intent belongs to the Settings hosts that show its row: the last one
/// leaving ends it, even while Welcome still shows the section.
fn sync_github_intent(model: &mut Connections, visits: &[Option<(Host, Visit)>; 3]) {
    if visits.iter().all(Option::is_none) {
        model.close();
    } else if visits
        .iter()
        .flatten()
        .all(|(host, _)| host.surface() != Surface::Settings)
    {
        model.github_hidden();
    }
}

impl Shell {
    fn admits_connections(&self, host: Host) -> bool {
        !kumochi_protocol::constants::SCOPED_GATE
            && !self.quit
            && !self.inert()
            && match host {
                Host::Welcome(window) => {
                    self.page == Page::Welcome(Welcome::Connect) && self.window == window
                }
                Host::Panel(opening) => self
                    .panel()
                    .is_some_and(|p| p.activated && p.opening.id() == opening),
                Host::Window(generation) => self.window_admitted(generation),
            }
    }

    /// Whether every engine's state has arrived and none is set up.
    pub(super) fn no_engine(&self) -> bool {
        #[cfg(debug_assertions)]
        if self.connections.fixture_engine {
            return false;
        }
        self.connections.model.no_engine(Instant::now())
    }

    pub(super) fn accounts(&self) -> &Connections {
        &self.connections.model
    }

    /// The accounts, for a test to submit a replacement key.
    #[cfg(test)]
    pub(super) fn connections_for_tests(&mut self) -> &mut Connections {
        &mut self.connections.model
    }

    pub(super) fn connections_heard(&mut self, event: &LinkEvent) {
        let session = match event {
            LinkEvent::Connected(session) => Some(session),
            LinkEvent::State(_) => None,
            _ => self.session.as_ref(),
        }
        .filter(|s| s.open());
        let mounted = &mut self.connections;
        mounted.set_session(session.map(Session::generation));
        #[cfg(debug_assertions)]
        if let LinkEvent::FixtureEngineActive { generation } = event
            && mounted.session == Some(*generation)
        {
            mounted.fixture_engine = true;
        }
        mounted.retire_departed();
        if matches!(
            event,
            LinkEvent::Connected(_)
                | LinkEvent::Account { .. }
                | LinkEvent::Error { .. }
                | LinkEvent::Connections { .. }
                | LinkEvent::KeyStage { .. }
                | LinkEvent::GitHub { .. }
                | LinkEvent::GitHubError { .. }
        ) {
            drop(mounted.model.receive(event, Instant::now(), |message| {
                session.is_some_and(|s| self.link.send_control(s, message))
            }));
            mounted.dirty = true;
        }
    }

    pub(super) fn connections_input(&mut self, host: Host, input: Input, now: Instant) {
        if !self.admits_connections(host) {
            return;
        }
        let visit = &mut self.connections.visits[host.index()];
        let current = |token: &Visit| {
            visit
                .as_ref()
                .is_some_and(|(active, actual)| *active == host && actual == token)
        };
        let session = self.session.as_ref().filter(|s| s.open());
        let send = |message| session.is_some_and(|s| self.link.send_control(s, message));
        let model = &mut self.connections.model;
        self.connections.dirty = true;
        match input {
            Input::Enter(token) if token.live() && !current(&token) => {
                if let Some((_, old)) = visit.replace((host, token)) {
                    old.retire();
                }
                model.open(host.surface(), send);
            }
            Input::Leave(token) if current(&token) => {
                token.retire();
                *visit = None;
                sync_github_intent(model, &self.connections.visits);
            }
            Input::BindKey(token, generation, mount, reply) if token.live() && current(&token) => {
                if model.key_entry().available
                    && let Some(session) = session
                    && self.connections.session == Some(session.generation())
                    && self.connections.admission().as_ref() == Some(&generation)
                    && self.connections.last.admission.as_ref() == Some(&generation)
                {
                    drop(reply.try_send(KeyBinding {
                        visit: token,
                        session: session.clone(),
                        generation,
                        mount,
                    }));
                }
            }
            Input::LendKey(binding, reply) if current(&binding.visit) && binding.live() => {
                self.lend_key(host, binding, &reply, now);
            }
            Input::CancelKey(ticket)
                if self
                    .connections
                    .submission
                    .as_ref()
                    .is_some_and(|s| s.host == host) =>
            {
                model.cancel_key(&ticket);
            }
            Input::Press(token, action) if current(&token) && session.is_some() => {
                match action.kind() {
                    ActionKind::Check => {
                        model.check(&action, send);
                    }
                    ActionKind::CopyCode => {
                        if let Some(code) = model.copy_code(&action, now)
                            && let Some((_, expires)) = model.device_challenge(now)
                        {
                            self.owed
                                .push(Owed::Next(Next::CopyConnectionCode(Challenge {
                                    code: code.clone(),
                                    expires,
                                })));
                        }
                    }
                    ActionKind::SignIn | ActionKind::CancelSignIn => {
                        model.sign_in(&action, host.surface(), send);
                    }
                    ActionKind::Disconnect | ActionKind::PasteKey => {}
                }
            }
            Input::ConfirmDisconnect(token, action)
                if !matches!(host, Host::Welcome(_)) && current(&token) && session.is_some() =>
            {
                model.disconnect_confirmed(&action, send);
            }
            Input::ChooseRepository(token, choices, repo)
                if !matches!(host, Host::Welcome(_)) && current(&token) && session.is_some() =>
            {
                model.choose_repository(&choices, &repo, send);
            }
            _ => {}
        }
    }

    fn lend_key(
        &mut self,
        host: Host,
        binding: KeyBinding,
        reply: &async_channel::Sender<Loan>,
        now: Instant,
    ) {
        let Some(session) = self
            .session
            .as_ref()
            .filter(|s| s.open() && s.generation() == binding.session.generation())
        else {
            return;
        };
        let model = &mut self.connections.model;
        let Some((ticket, frame)) = model.lend_key(
            &self.link,
            session,
            std::sync::Weak::clone(&binding.mount),
            now,
        ) else {
            return;
        };
        let (answer, receive) = async_channel::bounded(1);
        let loan = Loan {
            ticket: ticket.clone(),
            frame,
            answer,
        };
        if reply.try_send(loan).is_ok() {
            self.connections.submission = Some(Submission {
                host,
                binding,
                ticket,
                answer: Some(receive),
            });
        } else {
            model.key_returned(&ticket, Taken::Lost, now);
        }
    }

    /// Welcome's dismissal cancels the sign-ins it asked for; leaving Connect otherwise hands them over.
    pub(super) fn connections_welcome(&mut self, leave: Leave) {
        let session = self.session.as_ref().filter(|s| s.open());
        let model = &mut self.connections.model;
        match leave {
            Leave::CancelSignIns => model.welcome_dismissed(|message| {
                session.is_some_and(|s| self.link.send_control(s, message))
            }),
            Leave::HandOverSignIns => model.welcome_handed_over(),
            _ => return,
        }
        self.connections.dirty = true;
    }

    pub(super) fn connections_settle(&mut self, now: Instant) {
        let mut left = false;
        for index in 0..self.connections.visits.len() {
            if let Some((host, visit)) = &self.connections.visits[index]
                && !self.admits_connections(*host)
            {
                visit.retire();
                self.connections.visits[index] = None;
                self.connections.dirty = true;
                left = true;
            }
        }
        if left {
            sync_github_intent(&mut self.connections.model, &self.connections.visits);
        }
        let mounted = &mut self.connections;
        mounted.set_session(
            self.session
                .as_ref()
                .filter(|s| s.open())
                .map(Session::generation),
        );
        mounted.retire_departed();
        mounted.dirty |= mounted.model.expire_key(now);
        if let Some(submission) = &mut mounted.submission
            && let Some(answer) = &submission.answer
        {
            let returned = answer.try_recv();
            if !matches!(returned, Err(async_channel::TryRecvError::Empty)) {
                submission.answer = None;
                if let Some(taken) = returned.unwrap_or(Some(Taken::Lost)) {
                    mounted.model.key_returned(&submission.ticket, taken, now);
                } else {
                    mounted.model.cancel_key(&submission.ticket);
                }
                mounted.dirty = true;
            }
        }
        let entry = mounted.model.key_entry();
        if !entry.cancellable {
            mounted.submission = None;
        }
        if mounted.key_deadline != entry.deadline {
            mounted.key_deadline = entry.deadline;
            if let Some(deadline) = entry.deadline {
                self.owed.push(Owed::Next(Next::Wake(deadline)));
            }
            mounted.dirty = true;
        }
        let expired = mounted
            .last
            .challenge
            .as_ref()
            .is_some_and(|challenge| now >= challenge.expires);
        if !std::mem::take(&mut mounted.dirty) && !expired {
            return;
        }
        self.chat.set_github(
            self.session.as_ref().filter(|s| s.open()),
            mounted.model.github(),
        );
        let mut next = Projection::read(&mounted.model, now);
        if entry.available {
            next.admission = mounted.admission();
        }
        if next != mounted.last {
            self.owed
                .push(Owed::Next(Next::Connections(Box::new(next.clone()))));
            mounted.last = next;
        }
    }
}

impl Mounted {
    pub(super) fn panel_blurred(&mut self, id: u64) {
        if let Some(submission) = self
            .submission
            .as_ref()
            .filter(|s| s.host == Host::Panel(id))
        {
            self.model.interrupt_key(&submission.ticket);
        }
    }

    fn retire_departed(&mut self) {
        if let Some(submission) = self.submission.take_if(|s| !s.binding.live()) {
            self.model.cancel_key(&submission.ticket);
            self.dirty = true;
        }
    }

    pub(super) fn checking_from(&self, panel: kumochi_shell_core::escape::Panel) -> bool {
        use kumochi_shell_core::escape::Panel;
        self.submission.as_ref().is_some_and(|s| {
            s.ticket.live()
                && self.model.key_entry().cancellable
                && matches!(
                    (s.host, panel),
                    (Host::Welcome(_), Panel::Onboarding)
                        | (Host::Panel(_), Panel::Open)
                        | (Host::Window(_), Panel::Closed)
                )
        })
    }

    pub(super) fn retire_key(&mut self) {
        self.submission = None;
        self.model.retire_key();
        self.dirty = true;
    }

    /// Connections' own GitHub, which a filing decision reads at press time.
    pub(super) fn github(&self) -> &kumochi_shell_core::github_connections::GitHubConnections {
        self.model.github()
    }

    /// The key row's live paste, which the erase reads for a write holding its permit.
    pub(super) fn key_paste(&self) -> &KeyPaste {
        self.model.key_paste()
    }

    fn admission(&self) -> Option<Admission> {
        self.key_generation
            .as_ref()
            .map(|owner| Admission(Arc::downgrade(owner)))
    }

    fn set_session(&mut self, session: Option<u64>) {
        if self.session != session {
            #[cfg(debug_assertions)]
            {
                self.fixture_engine = false;
            }
            self.key_generation = session.map(|_| Arc::new(()));
            self.session = session;
            self.model.set_session(session);
            self.dirty = true;
        }
    }
}

#[cfg(test)]
#[path = "connections_tests.rs"]
pub(crate) mod tests;
