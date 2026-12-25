//! Saved issue cards in Kumo's conversation: what each row shows and offers, and what it sends.

use kumochi_protocol::message::{
    ActionState, ApprovalRev, ContentHash, DataToBrain, Decision, DraftId, EventId, FailReason,
    GitHubLogin, GitHubView, IssueBody, IssueCard, IssueCardsStatus, IssueOp, IssueRefused,
    IssueTitle, IssueUnavailableKind, IssueUrl, LookupResult, PageEvent, PageEventKind, PageOf,
    RepoName, StateVersion,
};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::Open;

use super::*;
use crate::platform::shell::chat::issues::{IssueRow, Ticket};
use crate::platform::shell::chat::{Host, Input, TasksInput, Visit};
use crate::words::catalog;

const DRAFT: DraftId = DraftId(7);
const EVENT: EventId = EventId(4);

fn reads(sent: &Receiver<DataToBrain>) -> Vec<DataToBrain> {
    std::iter::from_fn(|| sent.try_recv().ok()).collect()
}

fn data(message: DataToShell) -> LinkEvent {
    LinkEvent::Data {
        generation: 1,
        message,
        bytes: 10,
    }
}

const MARKER: &str = "private-issue-marker";

fn card(state: ActionState) -> IssueCard {
    IssueCard {
        draft: DRAFT,
        thread: ThreadId(1),
        repo: Some(RepoName::new("o/r").expect("fixture repository")),
        account: Some(GitHubLogin::new("octo").expect("fixture login")),
        title: IssueTitle::new("Crash on resume").expect("fixture title"),
        body: IssueBody::new(MARKER).expect("fixture body"),
        hash: ContentHash([3; 32]),
        approval: None,
        version: StateVersion(6),
        state,
    }
}

struct Shown {
    shell: Shell,
    visit: Visit,
    sent: Receiver<DataToBrain>,
    heard: Receiver<ControlToBrain>,
}

/// Kumo's conversation showing draft 7's event before its card is read, titled in full or with
/// `cut_title`; returns the card read's request id.
fn listed(cut_title: Option<&str>) -> (Shown, u32) {
    listed_page(vec![PageEvent {
        id: EVENT,
        created_ms: 0,
        run: None,
        kind: PageEventKind::Issue { draft: DRAFT },
        text: cut_title.unwrap_or("Crash on resume").into(),
        written: false,
        cut: cut_title.is_some(),
    }])
}

/// Kumo's conversation showing `events`; returns their cards' read request id.
fn listed_page(events: Vec<PageEvent>) -> (Shown, u32) {
    let drafts = events
        .iter()
        .filter_map(|event| match event.kind {
            PageEventKind::Issue { draft } => Some(draft),
            _ => None,
        })
        .collect();
    let (mut link, sent) = LinkHandle::recording();
    let heard = link.record_controls();
    let (mut shell, _) = placed(link, Instant::now());
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    let visit = Visit::new(Host::Panel(1));
    let _ = shell.native(
        NativeEvent::Chat(visit.clone(), Input::Enter),
        Instant::now(),
    );
    shell.chat_settle(Instant::now());
    assert_eq!(
        controls(&heard),
        [ControlToBrain::ReadModel {
            request: 1,
            thread: ThreadId(1)
        }],
        "Kumo's model choice is read"
    );
    let page = reads(&sent)
        .into_iter()
        .find_map(|read| match read {
            DataToBrain::PageRequest {
                request,
                page:
                    PageOf::Events {
                        thread: ThreadId(1),
                        before: None,
                    },
            } => Some(request),
            _ => None,
        })
        .expect("Kumo's conversation reads its newest page");
    let _ = shell.apply(data(DataToShell::Page {
        request: page,
        thread: ThreadId(1),
        events,
        next: None,
    }));
    shell.chat_settle(Instant::now());
    let cards = page + 1;
    assert_eq!(
        reads(&sent),
        [DataToBrain::IssueCardsRequest {
            request: cards,
            drafts: Bounded::new(drafts).expect("a page's cards"),
        }],
        "the pump reads the displayed cards"
    );
    (
        Shown {
            shell,
            visit,
            sent,
            heard,
        },
        cards,
    )
}

/// Kumo's conversation showing draft 7's card in `state`, with what was sent so far drained.
fn shown(state: ActionState) -> Shown {
    shown_card(card(state))
}

fn shown_card(card: IssueCard) -> Shown {
    let (mut s, cards) = listed(None);
    let _ = s.shell.apply(data(DataToShell::IssueCardRead {
        request: cards,
        card,
    }));
    let _ = s.shell.apply(data(DataToShell::IssueCardsDone {
        request: cards,
        status: IssueCardsStatus::Complete,
    }));
    s.shell.connections_settle(Instant::now());
    drop(controls(&s.heard));
    s
}

fn row(shell: &Shell) -> IssueRow {
    shell.chat.issue_row(EVENT, DRAFT, &catalog())
}

fn press(shell: &mut Shell, visit: &Visit, input: Input) {
    let _ = shell.native(NativeEvent::Chat(visit.clone(), input), Instant::now());
}

fn issue(request: u64, op: IssueOp) -> ControlToBrain {
    ControlToBrain::Issue {
        session: session(1).issue_session(),
        request,
        op: Box::new(op),
    }
}

#[test]
fn no_connection_keeps_the_draft_with_a_connect_hint() {
    let Shown {
        mut shell, heard, ..
    } = shown(ActionState::Draft);
    told(
        &mut shell,
        1,
        GitHubView::SignedOut { cleanup: None },
        &heard,
    );
    let row = row(&shell);
    let strings = catalog();
    assert_eq!(row.text.status, "Draft");
    assert_eq!(row.text.title, "Issue: Crash on resume");
    assert_eq!(
        row.guidance,
        Some((strings.get(Text::IssueConnectGitHub), true)),
        "the guidance leads to Connections"
    );
    assert!(row.dismiss);
    assert!(!row.check_again);
    assert_eq!(row.review, None, "nothing can file it");
    assert_eq!(controls(&heard), [], "showing the card sends nothing");
}

#[test]
fn a_refused_dismiss_keeps_the_draft() {
    let Shown {
        mut shell,
        visit,
        heard,
        ..
    } = shown(ActionState::Draft);
    press(&mut shell, &visit, Input::IssueDismiss(DRAFT));
    assert_eq!(
        controls(&heard),
        [issue(1, IssueOp::Discard { draft: DRAFT })]
    );
    assert_eq!(
        row(&shell).text.feedback.as_deref(),
        Some("Waiting for this action's result…")
    );
    let _ = shell.apply(refused(1));
    let row = row(&shell);
    assert_eq!(row.text.status, "Draft");
    assert_eq!(
        row.text.feedback.as_deref(),
        Some("The approval changed. Review the current saved details before trying again.")
    );
    assert!(row.dismiss, "the kept draft can be dismissed again");
}

fn refused(generation: u64) -> LinkEvent {
    LinkEvent::IssueRefused {
        generation,
        request: 1,
        draft: DRAFT,
        version: StateVersion(6),
        approval: None,
        reason: IssueRefused::StaleApproval,
    }
}

fn unavailable(generation: u64) -> LinkEvent {
    LinkEvent::IssueUnavailable {
        generation,
        request: 1,
        draft: DRAFT,
        kind: IssueUnavailableKind::Action,
    }
}

fn sending(generation: u64) -> LinkEvent {
    LinkEvent::ActionState {
        generation,
        request: None,
        draft: DRAFT,
        version: StateVersion(7),
        state: ActionState::Sending,
        approval: None,
    }
}

#[test]
fn a_newer_state_shows_at_once_and_its_card_is_read_again() {
    let Shown {
        mut shell, sent, ..
    } = shown(ActionState::Draft);
    let _ = shell.apply(sending(1));
    assert_eq!(row(&shell).text.status, "Preparing or sending");
    shell.chat_settle(Instant::now());
    assert_eq!(
        reads(&sent),
        [DataToBrain::IssueCardsRequest {
            request: 3,
            drafts: Bounded::new(vec![DRAFT]).expect("one card"),
        }]
    );
}

#[test]
fn an_unavailable_action_says_so_and_ends_its_wait() {
    let Shown {
        mut shell,
        visit,
        heard,
        ..
    } = shown(ActionState::Draft);
    press(&mut shell, &visit, Input::IssueDismiss(DRAFT));
    assert_eq!(controls(&heard).len(), 1);
    let _ = shell.apply(unavailable(1));
    let row = row(&shell);
    assert_eq!(
        row.text.feedback.as_deref(),
        Some("This action couldn't be completed. Review the saved details before trying again.")
    );
    assert!(row.dismiss, "the wait ended");
}

#[test]
fn replies_for_another_pair_change_nothing() {
    let Shown {
        mut shell,
        visit,
        heard,
        ..
    } = shown(ActionState::Draft);
    press(&mut shell, &visit, Input::IssueDismiss(DRAFT));
    assert_eq!(controls(&heard).len(), 1);
    for stale in [sending(2), refused(2), unavailable(2)] {
        let _ = shell.apply(stale);
        let row = row(&shell);
        assert_eq!(row.text.status, "Draft");
        assert_eq!(
            row.text.feedback.as_deref(),
            Some("Waiting for this action's result…")
        );
    }
}

#[test]
fn a_press_from_a_visit_that_isnt_current_sends_nothing() {
    let Shown {
        mut shell,
        visit,
        heard,
        ..
    } = shown(ActionState::Draft);
    press(
        &mut shell,
        &Visit::new(Host::Panel(1)),
        Input::IssueDismiss(DRAFT),
    );
    assert_eq!(controls(&heard), [], "another visit of the same panel");
    press(&mut shell, &visit, Input::Leave);
    press(&mut shell, &visit, Input::IssueDismiss(DRAFT));
    assert_eq!(controls(&heard), [], "the visit left");
    assert!(row(&shell).dismiss, "the card still offers it");
}

#[test]
fn a_press_after_the_panel_hides_sends_nothing() {
    let Shown {
        mut shell,
        visit,
        heard,
        ..
    } = shown(ActionState::Draft);
    let _ = shell.native(
        NativeEvent::Typing(TypingEvent::Deactivated(
            1,
            kumochi_shell_core::presence::wanted::Front::Other,
        )),
        Instant::now(),
    );
    press(&mut shell, &visit, Input::IssueDismiss(DRAFT));
    assert_eq!(controls(&heard), []);
}

#[test]
fn a_cut_title_says_so_until_its_card_is_read() {
    let (Shown { shell, .. }, _) = listed(Some("Crash on res"));
    let row = row(&shell);
    assert_eq!(row.text.title, "Issue: Crash on res");
    assert_eq!(row.text.cut.as_deref(), Some("This message was shortened."));
}

#[test]
fn outcomes_offer_only_their_controls() {
    let url = IssueUrl::new("https://github.com/o/r/issues/128").expect("fixture url");
    let Shown { shell, .. } = shown(ActionState::Filed {
        number: 128,
        url,
        confirmed_by_user: false,
        maybe_duplicate: false,
    });
    let filed = row(&shell);
    assert_eq!(
        filed.text.status,
        "Filed #128\nConfirmed by GitHub.\nhttps://github.com/o/r/issues/128"
    );
    assert_eq!(
        (filed.check_again, filed.dismiss, filed.guidance),
        (false, false, None)
    );

    let Shown { shell, .. } = shown(ActionState::Failed(FailReason::Network));
    let not_filed = row(&shell);
    assert_eq!(
        not_filed.text.status,
        "Not filed. No issue was created by this attempt.\nThe connection failed before sending."
    );
    assert_eq!((not_filed.check_again, not_filed.dismiss), (false, true));

    let Shown {
        mut shell,
        visit,
        heard,
        ..
    } = shown(ActionState::Unknown {
        lookup: LookupResult::None,
        maybe_duplicate: true,
    });
    let unknown = row(&shell);
    assert_eq!(
        unknown.text.warning.as_deref(),
        Some("More than one issue may exist on GitHub.")
    );
    assert_eq!((unknown.check_again, unknown.dismiss), (true, true));
    press(&mut shell, &visit, Input::IssueCheckAgain(DRAFT));
    assert_eq!(
        controls(&heard),
        [issue(1, IssueOp::CheckAgain { draft: DRAFT })]
    );
}

#[test]
fn a_shown_card_carries_no_title_or_body_into_debug() {
    let Shown { shell, .. } = shown(ActionState::Draft);
    assert!(
        row(&shell).text.details.contains(MARKER),
        "the card is shown"
    );
    let printed = format!("{:?}", shell.chat);
    assert!(!printed.contains(MARKER));
    assert!(!printed.contains("Crash on resume"));
    assert!(
        !printed
            .as_bytes()
            .windows(MARKER.len())
            .any(|window| window == MARKER.as_bytes())
    );
}

/// The brain's word on GitHub for pair `generation`, as Connections settles it.
fn told(shell: &mut Shell, generation: u64, view: GitHubView, heard: &Receiver<ControlToBrain>) {
    let _ = shell.apply(LinkEvent::GitHub {
        generation,
        view,
        received_at: Instant::now(),
    });
    shell.connections_settle(Instant::now());
    assert_eq!(controls(heard), [], "GitHub's view sends nothing");
}

fn octo() -> GitHubLogin {
    GitHubLogin::new("octo").expect("fixture login")
}

fn listing() -> GitHubView {
    GitHubView::Connected {
        login: octo(),
        repos: Bounded::new(vec![RepoName::new("o/r").expect("fixture repository")])
            .expect("one repository"),
        truncated: false,
        default: None,
    }
}

const SAVED: ApprovalRev = ApprovalRev(1);
const HASH: ContentHash = ContentHash([3; 32]);

fn consent(request: u64, approval: ApprovalRev) -> ControlToBrain {
    issue(
        request,
        IssueOp::Consent {
            draft: DRAFT,
            hash: HASH,
            approval,
            decision: Decision::File,
        },
    )
}

fn cancel_review(request: u64, review: u64) -> ControlToBrain {
    issue(
        request,
        IssueOp::CancelReview {
            draft: DRAFT,
            review,
        },
    )
}

/// Draft 7 with the saved approval, its account's listing connected: Review to file is offered.
fn fileable() -> Shown {
    let mut s = shown_card(IssueCard {
        approval: Some(SAVED),
        ..card(ActionState::Draft)
    });
    told(&mut s.shell, 1, listing(), &s.heard);
    assert_eq!(row(&s.shell).review, Some(false));
    s
}

/// Review to file pressed on the shown card: it rearms the card as shown.
fn review(s: &mut Shown, request: u64, version: u64) {
    press(&mut s.shell, &s.visit, Input::IssueReview(DRAFT));
    assert_eq!(
        controls(&s.heard),
        [issue(
            request,
            IssueOp::Rearm {
                draft: DRAFT,
                version: StateVersion(version),
                hash: HASH,
            }
        )]
    );
}

/// The brain's fresh review of `request`, at `version` with `approval`; returns the question.
fn reviewed(s: &mut Shown, request: u64, version: u64, approval: ApprovalRev) -> Ticket {
    let _ = s.shell.apply(data(DataToShell::IssueReview {
        request,
        card: IssueCard {
            approval: Some(approval),
            version: StateVersion(version),
            ..card(ActionState::Draft)
        },
    }));
    question(s).expect("the reviewed card is asked about").0
}

fn question(s: &Shown) -> Option<(Ticket, String, String)> {
    s.shell
        .chat
        .issue_question(&s.visit, &catalog())
        .map(|q| (q.ticket, q.title, q.details))
}

const OFFERED: ApprovalRev = ApprovalRev(2);

/// The File issue question open on draft 7, reviewed by request 1 at version 7.
fn offered() -> (Shown, Ticket) {
    let mut s = fileable();
    review(&mut s, 1, 6);
    let ticket = reviewed(&mut s, 1, 7, OFFERED);
    drop(owed(&mut s.shell));
    (s, ticket)
}

#[test]
fn file_issue_sends_one_consent_with_the_offered_approval() {
    let (mut s, ticket) = offered();
    let (_, title, details) = question(&s).expect("the question shows");
    assert_eq!(title, "Issue: Crash on resume");
    assert!(details.contains(MARKER), "the exact body is shown");
    press(&mut s.shell, &s.visit, Input::IssueFile(ticket));
    assert_eq!(controls(&s.heard), [consent(2, OFFERED)]);
    assert!(question(&s).is_none(), "the question closes");
    press(&mut s.shell, &s.visit, Input::IssueFile(ticket));
    assert_eq!(controls(&s.heard), [], "a second press finds nothing");
}

#[test]
fn the_file_issue_confirmation_can_scroll_to_its_consequence() {
    use crate::platform::chat_view::{Conversation, Moves, content};
    use nsh_core::element::{
        Component, Environment, IntoElement, NoEvent, ParentElement, Root, Scope, Styled, computed,
        element_ref, signal, view,
    };
    use nsh_core::geometry::{point, px, size};
    use nsh_core::platform::{Idiom, Os};
    use nsh_core::{Core, MountItem};
    use std::cell::RefCell;

    thread_local! {
        static OFFER: RefCell<Option<Shown>> = const { RefCell::new(None) };
    }
    struct FileIssue;
    impl Component for FileIssue {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let offer = OFFER.take().expect("the issue offer");
            let (history, recovery) = content(
                Conversation::new(offer.shell.chat.clone()),
                element_ref(),
                || true,
                signal(Some(offer.visit)),
                |_, _| panic!("reading the confirmation sends nothing"),
                || panic!("reading the confirmation opens nothing"),
                (
                    Moves {
                        manage_usage: computed(|| false),
                        pick_model: computed(|| false),
                    },
                    crate::platform::typing_view::Room::fixture(),
                    crate::platform::surface_view::HostKind::Panel,
                ),
            );
            view().size_full().child(history).child(recovery)
        }
    }
    let (offer, _) = offered();
    OFFER.set(Some(offer));
    let window = size(px(520.0), px(360.0));
    let mut core = Core::new(crate::platform::TextEngine::default(), window);
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    core.set_font_scale(2.25);
    core.set_environment(Environment {
        window,
        font_scale: 2.25,
        idiom: Idiom::Desktop,
        os: Os::Windows,
        ..Environment::default()
    });
    core.mount_root(&Root::new::<FileIssue>(|| ()));
    let items = core.commit().expect("file issue question").items;
    let label = catalog().get(Text::IssueConsentTitle);
    let viewport = items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.role == nsh_core::AccessibilityRole::Group
                    && props.accessibility.label.as_deref() == Some(label.as_str())
                    && props.focus_stop(false) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("the review copy takes keyboard focus");
    let clip = core.measure(viewport).expect("the question's viewport");
    let tail = catalog().get(Text::IssueConsentConsequence);
    let tail = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == tail => Some(*id),
            _ => None,
        })
        .expect("the consequence stays mounted");
    let bottom = |core: &Core<_>| {
        let text = core.measure(tail).expect("mounted consequence");
        text.page.y + text.frame.size.height
    };
    let (end, boundary) = (
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ScrollContent { id, size } if *id == viewport => {
                    Some(size.height - clip.frame.size.height)
                }
                _ => None,
            })
            .expect("the review copy scrolls"),
        clip.page.y + clip.frame.size.height,
    );
    assert!(bottom(&core) > boundary);
    core.set_scroll_offset(viewport, point(px(0.0), end), 0);
    assert!(bottom(&core) <= boundary + px(0.5));
}

/// A type-bypass regression: only the offered question's own press can file.
#[test]
fn a_file_press_before_the_offer_files_nothing() {
    let mut s = fileable();
    review(&mut s, 1, 6);
    press(&mut s.shell, &s.visit, Input::IssueFile(Ticket(1)));
    assert_eq!(controls(&s.heard), [], "no question was offered");
    let ticket = reviewed(&mut s, 1, 7, OFFERED);
    assert_eq!(ticket, Ticket(1));
    press(&mut s.shell, &s.visit, Input::IssueFile(ticket));
    assert_eq!(controls(&s.heard), [consent(2, OFFERED)]);
}

#[test]
fn a_press_from_a_closed_dialog_cannot_confirm_its_successor() {
    let (mut s, first) = offered();
    assert_eq!(
        typed(&mut s.shell, [TypingEvent::Escape(1)]),
        Vec::<String>::new()
    );
    assert_eq!(controls(&s.heard), [cancel_review(2, 1)]);
    review(&mut s, 3, 7);
    let second = reviewed(&mut s, 3, 8, ApprovalRev(3));
    assert_ne!(first, second);
    press(&mut s.shell, &s.visit, Input::IssueFile(first));
    assert_eq!(
        controls(&s.heard),
        [],
        "the closed question confirms nothing"
    );
    press(&mut s.shell, &s.visit, Input::IssueFile(second));
    assert_eq!(controls(&s.heard), [consent(4, ApprovalRev(3))]);
}

#[test]
fn a_card_that_changes_under_the_dialog_files_nothing() {
    let (mut s, ticket) = offered();
    let _ = s.shell.apply(LinkEvent::ActionState {
        generation: 1,
        request: None,
        draft: DRAFT,
        version: StateVersion(8),
        state: ActionState::Draft,
        approval: Some(ApprovalRev(9)),
    });
    press(&mut s.shell, &s.visit, Input::IssueFile(ticket));
    s.shell.chat_settle(Instant::now());
    assert_eq!(controls(&s.heard), [cancel_review(2, 1)]);
    assert!(question(&s).is_none());
}

#[test]
fn hiding_the_panel_cancels_the_review_and_files_nothing() {
    let (mut s, ticket) = offered();
    let _ = s.shell.native(
        NativeEvent::Typing(TypingEvent::Deactivated(
            1,
            kumochi_shell_core::presence::wanted::Front::Other,
        )),
        Instant::now(),
    );
    s.shell.chat_settle(Instant::now());
    assert_eq!(controls(&s.heard), [cancel_review(2, 1)]);
    press(&mut s.shell, &s.visit, Input::IssueFile(ticket));
    assert_eq!(controls(&s.heard), []);
}

#[test]
fn escape_cancels_the_consent_without_dismissing_the_panel() {
    let (mut s, ticket) = offered();
    assert_eq!(
        typed(&mut s.shell, [TypingEvent::Escape(1)]),
        Vec::<String>::new(),
        "the panel stays"
    );
    assert_eq!(controls(&s.heard), [cancel_review(2, 1)]);
    press(&mut s.shell, &s.visit, Input::IssueFile(ticket));
    assert_eq!(controls(&s.heard), []);
}

/// Any one guard suffices: the route retires with the pair, the caches clear, and the pending
/// confirmation's pair, issue session and GitHub origin no longer match. The brain's offers die
/// with the old pair too.
#[test]
fn reconnect_leaves_no_route_able_to_file() {
    let (mut s, ticket) = offered();
    let _ = s.shell.apply(LinkEvent::Connected(session(2)));
    let _ = s.shell.apply(LinkEvent::GitHub {
        generation: 2,
        view: listing(),
        received_at: Instant::now(),
    });
    press(&mut s.shell, &s.visit, Input::IssueFile(ticket));
    assert_eq!(controls(&s.heard), [], "nothing on either pair");
}

#[test]
fn switching_to_a_task_cancels_the_review() {
    let (mut s, ticket) = offered();
    let tasks = Visit::new(Host::Panel(1));
    for input in [
        TasksInput::Enter(String::new()),
        TasksInput::Open(Open::New),
    ] {
        let _ = s
            .shell
            .native(NativeEvent::Tasks(tasks.clone(), input), Instant::now());
    }
    s.shell.chat_settle(Instant::now());
    assert_eq!(controls(&s.heard), [cancel_review(2, 1)]);
    press(&mut s.shell, &s.visit, Input::IssueFile(ticket));
    assert_eq!(controls(&s.heard), []);
}

#[test]
fn cancel_while_the_review_is_saved_ends_it() {
    let mut s = fileable();
    review(&mut s, 1, 6);
    assert!(row(&s.shell).cancel_review);
    press(&mut s.shell, &s.visit, Input::IssueCancelReview(DRAFT));
    assert_eq!(controls(&s.heard), [cancel_review(2, 1)]);
    let _ = s.shell.apply(data(DataToShell::IssueReview {
        request: 1,
        card: IssueCard {
            approval: Some(OFFERED),
            version: StateVersion(7),
            ..card(ActionState::Draft)
        },
    }));
    assert!(question(&s).is_none(), "a late review opens nothing");
    assert_eq!(controls(&s.heard), []);
}

#[test]
fn github_not_yet_reported_shows_no_guidance() {
    let Shown { shell, .. } = shown(ActionState::Draft);
    let row = row(&shell);
    assert_eq!((row.guidance, row.review), (None, None));
}

#[test]
fn a_saved_sign_in_github_wont_use_offers_connections() {
    for view in [
        GitHubView::NeedsSignIn { login: octo() },
        GitHubView::NotVerified { login: octo() },
        GitHubView::NotInstalled { login: octo() },
    ] {
        let Shown {
            mut shell, heard, ..
        } = shown(ActionState::Draft);
        told(&mut shell, 1, view, &heard);
        assert_eq!(
            row(&shell).guidance,
            Some((catalog().get(Text::IssueSignInGitHub), true))
        );
    }
}

#[test]
fn an_open_question_carries_no_title_or_body_into_debug() {
    let (s, _) = offered();
    let printed = format!("{:?}", s.shell);
    assert!(!printed.contains(MARKER));
    assert!(!printed.contains("Crash on resume"));
    for secret in [MARKER, "Crash on resume"] {
        assert!(
            !printed
                .as_bytes()
                .windows(secret.len())
                .any(|window| window == secret.as_bytes())
        );
    }
}

#[test]
fn review_to_file_rearms_the_pressed_card_of_two() {
    let other = DraftId(9);
    let event = |id, draft| PageEvent {
        id: EventId(id),
        created_ms: 0,
        run: None,
        kind: PageEventKind::Issue { draft },
        text: "Saved".into(),
        cut: false,
        written: false,
    };
    let (mut s, cards) = listed_page(vec![event(4, DRAFT), event(5, other)]);
    for (draft, version, hash) in [(DRAFT, 6, HASH), (other, 3, ContentHash([9; 32]))] {
        let _ = s.shell.apply(data(DataToShell::IssueCardRead {
            request: cards,
            card: IssueCard {
                draft,
                hash,
                version: StateVersion(version),
                ..card(ActionState::Draft)
            },
        }));
    }
    let _ = s.shell.apply(data(DataToShell::IssueCardsDone {
        request: cards,
        status: IssueCardsStatus::Complete,
    }));
    told(&mut s.shell, 1, listing(), &s.heard);
    review(&mut s, 1, 6);
}
