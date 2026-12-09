use crate::github_connections::GitHubConnections;
use crate::link::Session;
use crate::strings::Text;
use crate::threads::{IssueEntry, Threads};
use kumochi_protocol::message::{
    ActionState, ApprovalRev, ContentHash, Decision, DraftId, GitHubOp, GitHubView, IssueCard,
    IssueOp, IssueSession, StateVersion, ThreadId,
};
use std::cell::{Cell, Ref};
use std::rc::Rc;
use std::sync::Arc;

/// What the consent decisions read: the view's threads and the owner's pair and GitHub, if any.
pub struct Facts<'a> {
    pub model: &'a Threads,
    pub connection: Option<(&'a Session, &'a GitHubConnections)>,
}

/// Whether the view's window is the active one and shown.
pub struct Window {
    pub active: bool,
    pub visible: bool,
}

/// A confirmation that may open: what it rearms and the intent it becomes once a review exists.
pub struct Opening {
    draft: DraftId,
    thread: ThreadId,
    version: StateVersion,
    previous_approval: Option<ApprovalRev>,
    hash: ContentHash,
    scope: u64,
    session: IssueSession,
    generation: u64,
    origin: Arc<()>,
    live: Rc<Cell<bool>>,
}

/// Made only by `Pending::consent`: a confirmed press on a live offer for the exact card shown.
/// It closes the `Reviews` path only; the brain's offer set and the store stay the final gates.
pub struct Confirmed {
    review: u64,
    op: IssueOp,
}

impl Confirmed {
    pub(crate) fn into_parts(self) -> (u64, IssueOp) {
        (self.review, self.op)
    }
}

pub struct Pending<D> {
    opening: Opening,
    review: u64,
    stage: Stage<D>,
}

/// What the view does with a delivered Rearm reply, before the receiver accepts the card.
pub enum ReviewReply {
    Ignore,
    Retire,
    Preview(ReviewOffer),
}

/// The version and approval checked for the preview, not permission to file.
#[derive(Clone, Copy)]
pub struct ReviewOffer {
    version: StateVersion,
    approval: ApprovalRev,
}

enum Stage<D> {
    Awaiting,
    Offered {
        version: StateVersion,
        approval: ApprovalRev,
        dialog: D,
    },
}

impl<D> std::fmt::Debug for Pending<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PendingIssueConfirmation(..)")
    }
}

fn current(model: &Threads, draft: DraftId) -> Option<Ref<'_, IssueCard>> {
    let entry = model.issue(draft)?;
    if entry.loading() || entry.pending_action() || !model.loaded {
        return None;
    }
    let card = entry.card()?;
    if model.open != Some(card.thread) || model.deleting.contains(&card.thread) {
        return None;
    }
    Some(Ref::map(entry, |entry| {
        entry.card().expect("the full card was checked")
    }))
}

fn eligible<'a>(facts: &Facts<'a>, draft: DraftId) -> Option<Ref<'a, IssueCard>> {
    if facts.model.issue(draft)?.review_blocked() {
        return None;
    }
    let card = current(facts.model, draft)?;
    fileable(&card, facts.connection).then_some(card)
}

/// The review button or guidance for an issue card, without authority to open or file it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewControl {
    Hidden,
    Open { disabled: bool },
    Unavailable { listing_hint: Option<Text> },
}

/// Projects review controls for the card displayed by a history surface.
pub fn review_control(
    entry: &IssueEntry,
    connection: Option<(&Session, &GitHubConnections)>,
) -> ReviewControl {
    let Some(card) = entry.card() else {
        return ReviewControl::Hidden;
    };
    if entry.loading() || entry.review_blocked() {
        return ReviewControl::Hidden;
    }
    if fileable(card, connection) {
        return ReviewControl::Open {
            disabled: entry.pending_action(),
        };
    }
    let needs_guidance = match card.state {
        ActionState::Draft | ActionState::Failed(_) => true,
        ActionState::Unknown { .. } => !bound_to_connection(card, connection),
        _ => false,
    };
    if needs_guidance && !entry.pending() && reported(connection) {
        ReviewControl::Unavailable {
            listing_hint: repository_listing_hint(card, connection),
        }
    } else {
        ReviewControl::Hidden
    }
}

fn fileable(card: &IssueCard, connection: Option<(&Session, &GitHubConnections)>) -> bool {
    matches!(card.state, ActionState::Draft | ActionState::Failed(_))
        && bound_to_connection(card, connection)
}

fn bound_to_connection(
    card: &IssueCard,
    connection: Option<(&Session, &GitHubConnections)>,
) -> bool {
    let Some((session, github)) = connection else {
        return false;
    };
    let generation = session.generation();
    github.generation == Some(generation)
        && github.error.is_none()
        && github.allows(Some(generation), &GitHubOp::RefreshRepos)
        && matches!(github.view.as_ref(), Some(GitHubView::Connected { login, repos, .. })
            if card.account.as_ref() == Some(login)
                && card.repo.as_ref().is_some_and(|repo| repos.contains(repo)))
}

/// Whether the pair's brain has said what GitHub's state is: until it has, no guidance shows,
/// since an unknown state isn't a disconnected one.
fn reported(connection: Option<(&Session, &GitHubConnections)>) -> bool {
    connection.is_none_or(|(_, github)| github.view.is_some())
}

/// The guidance for a bound card the connection can't file: connect GitHub when no account is
/// verified, sign in again when its saved sign-in can't be used, or refresh the repository listing.
fn repository_listing_hint(
    card: &IssueCard,
    connection: Option<(&Session, &GitHubConnections)>,
) -> Option<Text> {
    let (session, github) = connection?;
    let account = card.account.as_ref().filter(|_| card.repo.is_some())?;
    let Some(login) = github.login() else {
        return Some(Text::IssueConnectGitHub);
    };
    if github.generation != Some(session.generation()) || account != login {
        return None;
    }
    match github.view.as_ref()? {
        GitHubView::ConnectedUnlisted { listing: true, .. } => Some(Text::GitHubRefreshing),
        GitHubView::ConnectedUnlisted { .. } => Some(Text::IssueListRepositories),
        GitHubView::NeedsSignIn { .. }
        | GitHubView::NotVerified { .. }
        | GitHubView::NotInstalled { .. } => Some(Text::IssueSignInGitHub),
        _ => None,
    }
}

/// Discard and check again apply only to a current card in a state that offers them.
pub fn action_allowed(op: &IssueOp, window: &Window, model: &Threads) -> bool {
    if !window.active || !window.visible {
        return false;
    }
    let draft = match op {
        IssueOp::Discard { draft } | IssueOp::CheckAgain { draft } => *draft,
        IssueOp::Consent { .. } | IssueOp::Rearm { .. } | IssueOp::CancelReview { .. } => {
            return false;
        }
    };
    let Some(card) = current(model, draft) else {
        return false;
    };
    matches!(
        card.state,
        ActionState::Draft | ActionState::Failed(_) | ActionState::Unknown { .. }
    ) && (!matches!(op, IssueOp::CheckAgain { .. })
        || matches!(card.state, ActionState::Unknown { .. }))
}

impl Opening {
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the window reports an open dialog as a boolean"
    )]
    pub fn new<D>(
        pending: Option<&Pending<D>>,
        draft: DraftId,
        window: &Window,
        dialog_open: bool,
        facts: &Facts<'_>,
    ) -> Option<Self> {
        if pending.is_some() || !window.active || !window.visible || dialog_open {
            return None;
        }
        let card = eligible(facts, draft)?;
        let (session, github) = facts.connection.expect("eligibility checked the session");
        Some(Self {
            draft,
            thread: card.thread,
            version: card.version,
            previous_approval: card.approval,
            hash: card.hash,
            scope: facts.model.issue_scope(),
            session: session.issue_session(),
            generation: session.generation(),
            origin: Arc::clone(&github.origin),
            live: Rc::new(Cell::new(true)),
        })
    }

    pub fn rearm(&self) -> IssueOp {
        IssueOp::Rearm {
            draft: self.draft,
            version: self.version,
            hash: self.hash,
        }
    }

    pub fn live(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.live)
    }

    pub fn pending<D>(self, review: u64) -> Pending<D> {
        Pending {
            opening: self,
            review,
            stage: Stage::Awaiting,
        }
    }
}

impl<D> Pending<D> {
    pub fn review(&self) -> u64 {
        self.review
    }

    pub fn draft(&self) -> DraftId {
        self.opening.draft
    }

    pub fn awaiting(&self) -> bool {
        matches!(self.stage, Stage::Awaiting)
    }

    /// The dialog this intent was offered with, once it was.
    pub fn dialog(&self) -> Option<&D> {
        match &self.stage {
            Stage::Offered { dialog, .. } => Some(dialog),
            Stage::Awaiting => None,
        }
    }

    fn matches(&self, facts: &Facts<'_>) -> bool {
        let pending = &self.opening;
        let Some((session, github)) = facts.connection else {
            return false;
        };
        if session.generation() != pending.generation
            || session.issue_session() != pending.session
            || !Arc::ptr_eq(&github.origin, &pending.origin)
            || !github.allows(Some(pending.generation), &GitHubOp::RefreshRepos)
            || github.error.is_some()
        {
            return false;
        }
        let model = facts.model;
        if !model.loaded
            || model.open != Some(pending.thread)
            || model.issue_scope() != pending.scope
            || model.deleting.contains(&pending.thread)
            || model.issue(pending.draft).is_none()
        {
            return false;
        }
        match &self.stage {
            Stage::Awaiting => true,
            Stage::Offered {
                version, approval, ..
            } => eligible(facts, pending.draft).is_some_and(|card| {
                (card.version, card.hash, card.approval)
                    == (*version, pending.hash, Some(*approval))
            }),
        }
    }

    /// No longer live, its dialog gone, or the session, scope or card it was offered for moved on.
    pub fn stale(&self, facts: &Facts<'_>, dialog_live: impl Fn(&D) -> bool) -> bool {
        !self.opening.live.get()
            || matches!(&self.stage, Stage::Offered { dialog, .. } if !dialog_live(dialog))
            || !self.matches(facts)
    }

    /// Ends this intent: the review to cancel and the dialog to dismiss, if one was offered.
    pub fn retire(self) -> (u64, Option<D>) {
        self.opening.live.set(false);
        let dialog = match self.stage {
            Stage::Offered { dialog, .. } => Some(dialog),
            Stage::Awaiting => None,
        };
        (self.review, dialog)
    }

    /// The consent to file for a confirmed, still current offer, which ends this intent.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the confirmation callback supplies a boolean decision"
    )]
    pub fn consent(
        &self,
        confirmed: bool,
        window: &Window,
        facts: &Facts<'_>,
    ) -> Option<Confirmed> {
        let Stage::Offered { approval, .. } = self.stage else {
            return None;
        };
        if !confirmed
            || !self.opening.live.get()
            || !window.active
            || !window.visible
            || !self.matches(facts)
        {
            return None;
        }
        self.opening.live.set(false);
        Some(Confirmed {
            review: self.review,
            op: IssueOp::Consent {
                draft: self.opening.draft,
                hash: self.opening.hash,
                approval,
                decision: Decision::File,
            },
        })
    }

    /// Ignore unrelated or duplicate replies; retire a matching reply that can no longer be
    /// previewed. A preview still requires the receiver to accept the card.
    pub fn review_reply(
        &self,
        request: u64,
        card: &IssueCard,
        window: &Window,
        facts: &Facts<'_>,
    ) -> ReviewReply {
        if self.review != request || !self.awaiting() {
            return ReviewReply::Ignore;
        }
        let Some(approval) = card.approval else {
            return ReviewReply::Retire;
        };
        let pending = &self.opening;
        if !pending.live.get()
            || !window.active
            || !window.visible
            || !self.matches(facts)
            || card.draft != pending.draft
            || card.thread != pending.thread
            || card.hash != pending.hash
            || card.version <= pending.version
            || Some(approval) == pending.previous_approval
            || !fileable(card, facts.connection)
        {
            return ReviewReply::Retire;
        }
        ReviewReply::Preview(ReviewOffer {
            version: card.version,
            approval,
        })
    }

    pub fn offer(&mut self, model: &mut Threads, offer: ReviewOffer, dialog: D) {
        model.begin_issue_confirmation(self.opening.draft, &self.opening.live);
        self.stage = Stage::Offered {
            version: offer.version,
            approval: offer.approval,
            dialog,
        };
    }
}
