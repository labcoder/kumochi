//! Saved issue cards in the conversation: what each row shows and offers, its Dismiss and Check
//! again, Review to file and the File issue question, and the brain's replies about them.

use kumochi_protocol::message::{DraftId, EventId, IssueCard, IssueOp};
use kumochi_shell_core::github_connections::GitHubConnections;
use kumochi_shell_core::link::{LinkEvent, Session};
use kumochi_shell_core::presence::issue_review::machine::{Effect, Reviews, Route};
use kumochi_shell_core::presence::messages::consent::machine::{
    Facts, Opening, Pending, ReviewControl, ReviewReply, Window, action_allowed, review_control,
};
use kumochi_shell_core::strings::{IssueRowText, Strings, Text};

use super::{Chat, Input, Model, Shell, Visit};

/// The app's one issue route and request ids, the one confirmation it may hold, and the pair and
/// GitHub its rows are guided by.
#[derive(Default)]
pub(super) struct Issues {
    route: Option<Route<Visit>>,
    request: u64,
    /// As Connections last projected them; a filing decision reads Connections itself.
    connection: Option<(Session, GitHubConnections)>,
    /// Bound to the visit and the surface that showed the card, as well as what `Opening` records.
    pending: Option<(Visit, Surface, Pending<Ticket>)>,
    tickets: u64,
}

/// Which of the conversation's histories a confirmation was opened from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Surface {
    Chat,
    Task,
}

/// One File issue question's identity; never reused, so a press from a closed one confirms nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ticket(pub(in crate::platform::shell) u64);

/// What a saved issue's row shows and offers. Its text holds the card's title and body: no Debug.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct IssueRow {
    pub(crate) text: IssueRowText,
    pub(crate) check_again: bool,
    pub(crate) dismiss: bool,
    /// Review to file…, and whether it waits for an action.
    pub(crate) review: Option<bool>,
    /// Cancel, while a fresh review is being saved.
    pub(crate) cancel_review: bool,
    /// The line saying what would let the card be filed, and whether Connections mends it.
    pub(crate) guidance: Option<(String, bool)>,
}

/// The File issue question: the exact card it would file. It holds the title and body: no Debug.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct IssueQuestion {
    pub(crate) ticket: Ticket,
    pub(crate) title: String,
    pub(crate) details: String,
}

impl Issues {
    /// The pair and GitHub that guide the rows: a snapshot, never a filing decision.
    fn guide(&self) -> Option<(&Session, &GitHubConnections)> {
        self.connection
            .as_ref()
            .map(|(pair, github)| (pair, github))
    }
}

impl Model {
    fn surface(&self) -> Surface {
        if self.on_task() {
            Surface::Task
        } else {
            Surface::Chat
        }
    }

    fn history(&self, surface: Surface) -> &kumochi_shell_core::threads::Threads {
        match surface {
            Surface::Chat => &self.threads,
            Surface::Task => &self.browse,
        }
    }
}

impl Chat {
    /// The row of `draft` saved by `event` in the conversation's history, titled by the event
    /// until its card is read.
    pub(crate) fn issue_row(&self, event: EventId, draft: DraftId, strings: &Strings) -> IssueRow {
        let m = self.0.borrow();
        let threads = m.member().0;
        let event = threads.events.iter().find(|e| e.id == event);
        let entry = threads.issue(draft);
        let shown = Window {
            active: true,
            visible: true,
        };
        let offers = |op| action_allowed(&op, &shown, threads);
        let control = entry
            .as_deref()
            .map(|entry| review_control(entry, m.issues.guide()));
        let guidance = control.and_then(|control| match control {
            ReviewControl::Unavailable {
                listing_hint: Some(hint),
            } => Some((strings.get(hint), true)),
            ReviewControl::Unavailable { listing_hint: None } => {
                Some((strings.get(Text::IssueReplacement), false))
            }
            ReviewControl::Hidden | ReviewControl::Open { .. } => None,
        });
        IssueRow {
            text: strings.issue_row(entry.as_deref(), event),
            check_again: offers(IssueOp::CheckAgain { draft }),
            dismiss: offers(IssueOp::Discard { draft }),
            review: match control {
                Some(ReviewControl::Open { disabled }) => Some(disabled),
                _ => None,
            },
            cancel_review: entry.is_some_and(|entry| entry.pending_review_request().is_some()),
            guidance,
        }
    }

    /// The File issue question `visit` shows: the reviewed card, while its offer still stands.
    pub(crate) fn issue_question(&self, visit: &Visit, strings: &Strings) -> Option<IssueQuestion> {
        let m = self.0.borrow();
        let (bound, surface, pending) = m.issues.pending.as_ref()?;
        let ticket = *pending.dialog()?;
        let facts = Facts {
            model: m.history(*surface),
            connection: m.issues.guide(),
        };
        if bound != visit || *surface != m.surface() || pending.stale(&facts, |_| true) {
            return None;
        }
        let entry = facts.model.issue(pending.draft())?;
        let card = entry.card()?;
        Some(IssueQuestion {
            ticket,
            title: strings.issue_title(card.title.as_str()),
            details: strings.issue_details(card),
        })
    }

    /// Connections' pair or GitHub changed, so each card's guidance may have.
    pub(in crate::platform::shell) fn set_github(
        &self,
        pair: Option<&Session>,
        github: &GitHubConnections,
    ) {
        let mut m = self.0.borrow_mut();
        m.issues.connection = pair.map(|pair| (pair.clone(), github.clone()));
        m.version = m.version.wrapping_add(1);
        m.changed |= m.visit.is_some();
    }
}

impl Shell {
    /// One decision on the app's issue route; its card updates reach both histories' cache, and a
    /// retired route retires the confirmation it was opened for.
    fn reviews<R>(&self, decide: impl FnOnce(&mut Reviews<'_, Visit>) -> R) -> R {
        let mut model = self.chat.0.borrow_mut();
        let m = &mut *model;
        let threads = &mut m.threads;
        let Issues {
            route,
            request,
            pending,
            ..
        } = &mut m.issues;
        let decided = decide(&mut Reviews {
            route,
            request,
            session: self.session.as_ref(),
            link: &self.link,
            apply: &mut |effect| match effect {
                Effect::Threads(update) => update.apply(threads),
                Effect::RetireView(_, review) => {
                    if let Some((.., retired)) =
                        pending.take_if(|(.., pending)| pending.review() == review)
                    {
                        retired.retire();
                    }
                }
            },
        });
        m.refresh();
        decided
    }

    /// The pair and GitHub a filing decision reads: the open pair and Connections' own GitHub.
    fn issue_facts<'a>(&'a self, m: &'a Model, surface: Surface) -> Facts<'a> {
        Facts {
            model: m.history(surface),
            connection: self
                .session
                .as_ref()
                .filter(|pair| pair.open())
                .map(|pair| (pair, self.connections.github())),
        }
    }

    fn issue_window(&self, visit: &Visit) -> Window {
        let shown = self.admits_chat(visit.host());
        Window {
            active: shown,
            visible: shown,
        }
    }

    /// Whether `visit` is still the chat's and shows the history the confirmation came from.
    fn issue_bound(m: &Model, visit: &Visit, surface: Surface) -> bool {
        m.visit.as_ref() == Some(visit) && m.surface() == surface
    }

    pub(super) fn issue_input(&self, visit: &Visit, input: &Input) -> bool {
        match input {
            Input::IssueDismiss(draft) => {
                self.issue_action(visit, IssueOp::Discard { draft: *draft });
            }
            Input::IssueCheckAgain(draft) => {
                self.issue_action(visit, IssueOp::CheckAgain { draft: *draft });
            }
            Input::IssueReview(draft) => self.issue_review(visit, *draft),
            Input::IssueFile(ticket) => self.issue_file(visit, *ticket),
            Input::IssueCancel(ticket) => {
                if self.issue_question_is(*ticket) {
                    self.issue_cancel();
                }
            }
            Input::IssueCancelReview(draft) => {
                let review = self
                    .chat
                    .0
                    .borrow()
                    .member()
                    .0
                    .issue(*draft)
                    .and_then(|entry| entry.pending_review_request());
                if let Some(review) = review {
                    self.reviews(|reviews| reviews.cancel_review(review));
                }
            }
            _ => return false,
        }
        true
    }

    fn issue_question_is(&self, ticket: Ticket) -> bool {
        self.chat
            .0
            .borrow()
            .issues
            .pending
            .as_ref()
            .is_some_and(|(.., pending)| pending.dialog() == Some(&ticket))
    }

    /// Review to file…: rearms the pressed card, if it can be filed from this visit.
    fn issue_review(&self, visit: &Visit, draft: DraftId) {
        self.issues_settle();
        let window = self.issue_window(visit);
        let opening = {
            let m = self.chat.0.borrow();
            let surface = m.surface();
            let pending = m.issues.pending.as_ref().map(|(.., pending)| pending);
            (m.visit.as_ref() == Some(visit))
                .then(|| {
                    Opening::new(
                        pending,
                        draft,
                        &window,
                        false,
                        &self.issue_facts(&m, surface),
                    )
                })
                .flatten()
                .map(|opening| (opening, surface))
        };
        let Some((opening, surface)) = opening else {
            return;
        };
        if let Some(review) =
            self.reviews(|reviews| reviews.begin(opening.rearm(), visit.clone(), opening.live()))
        {
            self.chat.0.borrow_mut().issues.pending =
                Some((visit.clone(), surface, opening.pending(review)));
        }
    }

    /// The brain's fresh review: offered as the File issue question while its card still matches
    /// what was pressed, else cancelled.
    pub(super) fn issue_review_data(&self, request: u64, card: IssueCard) {
        let Some((visit, ..)) = self.reviews(|reviews| reviews.deliver(request, card.draft)) else {
            return;
        };
        let window = self.issue_window(&visit);
        let reply = {
            let m = self.chat.0.borrow();
            match &m.issues.pending {
                Some((bound, surface, pending))
                    if *bound == visit && Self::issue_bound(&m, bound, *surface) =>
                {
                    pending.review_reply(request, &card, &window, &self.issue_facts(&m, *surface))
                }
                _ => ReviewReply::Retire,
            }
        };
        let offered = match reply {
            ReviewReply::Ignore => return,
            ReviewReply::Retire => false,
            ReviewReply::Preview(offer) => {
                self.reviews(|reviews| reviews.accepts(request)) && {
                    let mut model = self.chat.0.borrow_mut();
                    let m = &mut *model;
                    let accepted = m.threads.issue_review(request, card);
                    if accepted && let Some((_, surface, pending)) = &mut m.issues.pending {
                        m.issues.tickets = m.issues.tickets.wrapping_add(1);
                        let history = match surface {
                            Surface::Chat => &mut m.threads,
                            Surface::Task => &mut m.browse,
                        };
                        pending.offer(history, offer, Ticket(m.issues.tickets));
                    }
                    m.refresh();
                    accepted
                }
            }
        };
        if !offered {
            self.issue_cancel();
            self.reviews(|reviews| reviews.cancel_review(request));
        }
    }

    /// File issue: the one `Consent` for the question `ticket` names, if it still stands.
    fn issue_file(&self, visit: &Visit, ticket: Ticket) {
        let window = self.issue_window(visit);
        let confirmed = {
            let mut model = self.chat.0.borrow_mut();
            let m = &mut *model;
            let Some((bound, surface, pending)) = m
                .issues
                .pending
                .take_if(|(bound, _, pending)| bound == visit && pending.dialog() == Some(&ticket))
            else {
                return;
            };
            let confirmed = Self::issue_bound(m, &bound, surface)
                .then(|| pending.consent(true, &window, &self.issue_facts(m, surface)))
                .flatten();
            if confirmed.is_none() {
                m.issues.pending = Some((bound, surface, pending));
            }
            confirmed
        };
        match confirmed {
            Some(confirmed) => self.reviews(|reviews| {
                if !reviews.confirm(confirmed) {
                    reviews.retire();
                }
            }),
            None => self.issue_cancel(),
        }
    }

    /// Whether the File issue question shows, so Esc goes to it first.
    pub(in crate::platform::shell) fn issue_consent_open(&self) -> bool {
        self.chat
            .0
            .borrow()
            .issues
            .pending
            .as_ref()
            .is_some_and(|(.., pending)| pending.dialog().is_some())
    }

    /// Ends the confirmation, before or after its offer, and cancels its review on the same pair.
    pub(in crate::platform::shell) fn issue_cancel(&self) {
        let review = self
            .chat
            .0
            .borrow_mut()
            .issues
            .pending
            .take()
            .map(|(.., pending)| pending.retire().0);
        if let Some(review) = review {
            self.reviews(|reviews| reviews.cancel_review(review));
        }
    }

    /// Cancels a confirmation whose host stopped showing it, whose visit or surface changed, or
    /// whose card, pair or GitHub moved on.
    pub(super) fn issues_settle(&self) {
        let stale = {
            let m = self.chat.0.borrow();
            m.issues
                .pending
                .as_ref()
                .is_some_and(|(visit, surface, pending)| {
                    !self.admits_chat(visit.host())
                        || !Self::issue_bound(&m, visit, *surface)
                        || pending.stale(&self.issue_facts(&m, *surface), |_| true)
                })
        };
        if stale {
            self.issue_cancel();
        }
    }

    /// Dismiss or Check again from `visit`'s row, if the card it shows still offers it.
    fn issue_action(&self, visit: &Visit, op: IssueOp) {
        let window = self.issue_window(visit);
        let allowed = {
            let m = self.chat.0.borrow();
            m.visit.as_ref() == Some(visit) && action_allowed(&op, &window, m.member().0)
        };
        if allowed {
            self.reviews(|reviews| reviews.send(op));
        }
    }

    /// The brain's word on a saved issue: its state, or an action it refused or couldn't take; or
    /// the pair changed.
    pub(super) fn issue_heard(&self, event: &LinkEvent) {
        let current = |generation| {
            self.session
                .as_ref()
                .is_some_and(|session| session.generation() == generation)
        };
        match *event {
            // The old pair's offers died with it: retire the route and send nothing.
            LinkEvent::Connected(_) | LinkEvent::State(_) => self.reviews(|reviews| {
                reviews.session = None;
                reviews.retire();
            }),
            LinkEvent::ActionState {
                generation,
                request,
                draft,
                version,
                ref state,
                approval,
            } if current(generation) => {
                let mut m = self.chat.0.borrow_mut();
                m.threads
                    .action_state(draft, version, state.clone(), approval, request);
                m.refresh();
            }
            LinkEvent::IssueRefused {
                generation,
                request,
                draft,
                version,
                approval,
                reason,
            } if current(generation) => {
                self.chat
                    .0
                    .borrow_mut()
                    .threads
                    .issue_refused(request, draft, version, approval, reason);
                self.reviews(|reviews| reviews.fail(request, draft));
            }
            LinkEvent::IssueUnavailable {
                generation,
                request,
                draft,
                kind,
            } if current(generation) => {
                self.reviews(|reviews| reviews.unavailable(request, draft, kind));
            }
            _ => {}
        }
    }
}
