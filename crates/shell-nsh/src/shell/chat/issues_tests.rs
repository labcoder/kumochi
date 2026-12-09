//! Saved issue cards in Kumo's conversation: what each row shows and offers, and what it sends.

use kumochi_protocol::message::{
    ActionState, ContentHash, DataToBrain, DraftId, EventId, FailReason, GitHubLogin, IssueBody,
    IssueCard, IssueCardsStatus, IssueOp, IssueRefused, IssueTitle, IssueUnavailableKind, IssueUrl,
    LookupResult, PageEvent, PageEventKind, PageOf, RepoName, StateVersion,
};
use kumochi_shell_core::strings::{Strings, Text};

use super::*;
use crate::platform::shell::chat::issues::IssueRow;
use crate::platform::shell::chat::{Host, Input, Visit};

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
        events: vec![PageEvent {
            id: EVENT,
            created_ms: 0,
            run: None,
            kind: PageEventKind::Issue { draft: DRAFT },
            text: cut_title.unwrap_or("Crash on resume").into(),
            cut: cut_title.is_some(),
        }],
        next: None,
    }));
    shell.chat_settle(Instant::now());
    let cards = page + 1;
    assert_eq!(
        reads(&sent),
        [DataToBrain::IssueCardsRequest {
            request: cards,
            drafts: Bounded::new(vec![DRAFT]).expect("one card"),
        }],
        "the pump reads the displayed card"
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
    let (mut s, cards) = listed(None);
    let _ = s.shell.apply(data(DataToShell::IssueCardRead {
        request: cards,
        card: card(state),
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
    shell.chat.issue_row(EVENT, DRAFT, &Strings::english())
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
    let Shown { shell, heard, .. } = shown(ActionState::Draft);
    let row = row(&shell);
    let strings = Strings::english();
    assert_eq!(row.text.status, "Draft");
    assert_eq!(row.text.title, "Issue: Crash on resume");
    assert_eq!(
        row.guidance,
        Some((strings.get(Text::IssueConnectGitHub), true)),
        "the guidance leads to Connections"
    );
    assert!(row.dismiss);
    assert!(!row.check_again);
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
