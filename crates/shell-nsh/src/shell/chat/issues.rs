//! Saved issue cards in the conversation: what each row shows and offers, its Dismiss and Check
//! again, and the brain's replies about them.

use kumochi_protocol::message::{DraftId, EventId, IssueOp};
use kumochi_shell_core::github_connections::GitHubConnections;
use kumochi_shell_core::link::{LinkEvent, Session};
use kumochi_shell_core::presence::issue_review::machine::{Effect, Reviews, Route};
use kumochi_shell_core::presence::messages::consent::machine::{
    ReviewControl, Window, action_allowed, review_control,
};
use kumochi_shell_core::strings::{IssueRowText, Strings, Text};

use super::{Chat, Shell, Visit};

/// The app's one issue route and request ids, and the pair and GitHub its cards are bound against.
#[derive(Default)]
pub(super) struct Issues {
    route: Option<Route<Visit>>,
    request: u64,
    /// As Connections last projected them.
    connection: Option<(Session, GitHubConnections)>,
}

/// What a saved issue's row shows and offers. Its text holds the card's title and body: no Debug.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct IssueRow {
    pub(crate) text: IssueRowText,
    pub(crate) check_again: bool,
    pub(crate) dismiss: bool,
    /// The line saying what would let the card be filed, and whether Connections mends it.
    pub(crate) guidance: Option<(String, bool)>,
}

impl Chat {
    /// The row of `draft` saved by `event` in the conversation's history, titled by the event
    /// until its card is read.
    pub(crate) fn issue_row(&self, event: EventId, draft: DraftId, strings: &Strings) -> IssueRow {
        let m = self.0.borrow();
        let threads = m.member().0;
        let (title, cut) = threads
            .events
            .iter()
            .find(|e| e.id == event)
            .filter(|e| !e.text.is_empty())
            .map_or_else(
                || (strings.get(Text::ChatIssue), false),
                |e| (e.text.clone(), e.cut),
            );
        let entry = threads.issue(draft);
        let shown = Window {
            active: true,
            visible: true,
        };
        let offers = |op| action_allowed(&op, &shown, threads);
        let connection = m
            .issues
            .connection
            .as_ref()
            .map(|(pair, github)| (pair, github));
        let guidance = entry
            .as_deref()
            .and_then(|entry| match review_control(entry, connection) {
                ReviewControl::Unavailable {
                    listing_hint: Some(hint),
                } => Some((strings.get(hint), true)),
                ReviewControl::Unavailable { listing_hint: None } => {
                    Some((strings.get(Text::IssueReplacement), false))
                }
                ReviewControl::Hidden | ReviewControl::Open { .. } => None,
            });
        IssueRow {
            text: strings.issue_row(entry.as_deref(), &title, cut),
            check_again: offers(IssueOp::CheckAgain { draft }),
            dismiss: offers(IssueOp::Discard { draft }),
            guidance,
        }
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
    /// One decision on the app's issue route; its card updates reach both histories' cache.
    fn reviews<R>(&self, decide: impl FnOnce(&mut Reviews<'_, Visit>) -> R) -> R {
        let mut model = self.chat.0.borrow_mut();
        let m = &mut *model;
        let threads = &mut m.threads;
        let decided = decide(&mut Reviews {
            route: &mut m.issues.route,
            request: &mut m.issues.request,
            session: self.session.as_ref(),
            link: &self.link,
            apply: &mut |effect| match effect {
                Effect::Threads(update) => update.apply(threads),
                // No consent dialog opens here yet, so there is none to retire.
                Effect::RetireView(..) => {}
            },
        });
        m.refresh();
        decided
    }

    /// Dismiss or Check again from `visit`'s row, if the card it shows still offers it.
    pub(super) fn issue_action(&self, visit: &Visit, op: IssueOp) {
        let shown = self.admits_chat(visit.host());
        let window = Window {
            active: shown,
            visible: shown,
        };
        let allowed = {
            let m = self.chat.0.borrow();
            m.visit.as_ref() == Some(visit) && action_allowed(&op, &window, m.member().0)
        };
        if allowed {
            self.reviews(|reviews| reviews.send(op));
        }
    }

    /// The brain's word on a saved issue: its state, or an action it refused or couldn't take.
    pub(super) fn issue_heard(&self, event: &LinkEvent) {
        let current = |generation| {
            self.session
                .as_ref()
                .is_some_and(|session| session.generation() == generation)
        };
        match *event {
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
