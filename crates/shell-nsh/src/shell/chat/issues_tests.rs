//! Saved issue cards in Kumo's conversation: what each row shows and offers, and what it sends.

use kumochi_protocol::message::{
    ActionState, ContentHash, DataToBrain, DraftId, EventId, FailReason, GitHubLogin, IssueBody,
    IssueCard, IssueCardsStatus, IssueOp, IssueRefused, IssueTitle, IssueUrl, LookupResult,
    PageEvent, PageEventKind, PageOf, RepoName, StateVersion,
};
use kumochi_shell_core::strings::{Strings, Text};

use super::*;
use crate::platform::shell::chat::issues::IssueRow;
use crate::platform::shell::chat::{Host, Input, Visit};

const DRAFT: DraftId = DraftId(7);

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

/// Kumo's conversation showing draft 7's card in `state`, with what was sent so far drained.
fn shown(state: ActionState) -> (Shell, Visit, Receiver<ControlToBrain>) {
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
            id: EventId(4),
            created_ms: 0,
            run: None,
            kind: PageEventKind::Issue { draft: DRAFT },
            text: "Crash on resume".into(),
            cut: false,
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
    let _ = shell.apply(data(DataToShell::IssueCardRead {
        request: cards,
        card: card(state),
    }));
    let _ = shell.apply(data(DataToShell::IssueCardsDone {
        request: cards,
        status: IssueCardsStatus::Complete,
    }));
    shell.connections_settle(Instant::now());
    drop(controls(&heard));
    (shell, visit, heard)
}

fn row(shell: &Shell) -> IssueRow {
    shell.chat.issue_row(DRAFT, "fallback", &Strings::english())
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
    let (shell, _, heard) = shown(ActionState::Draft);
    let row = row(&shell);
    let strings = Strings::english();
    assert_eq!(row.text.status, "Draft");
    assert_eq!(row.text.title, strings.issue_title("Crash on resume"));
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
fn a_refused_file_keeps_the_draft() {
    let (mut shell, visit, heard) = shown(ActionState::Draft);
    press(&mut shell, &visit, Input::IssueDismiss(DRAFT));
    assert_eq!(
        controls(&heard),
        [issue(1, IssueOp::Discard { draft: DRAFT })]
    );
    assert_eq!(
        row(&shell).text.feedback.as_deref(),
        Some("Waiting for this action's result…")
    );
    let _ = shell.apply(LinkEvent::IssueRefused {
        generation: 1,
        request: 1,
        draft: DRAFT,
        version: StateVersion(6),
        approval: None,
        reason: IssueRefused::StaleApproval,
    });
    let row = row(&shell);
    assert_eq!(row.text.status, "Draft");
    assert_eq!(
        row.text.feedback.as_deref(),
        Some("The approval changed. Review the current saved details before trying again.")
    );
    assert!(row.dismiss, "the kept draft can be dismissed again");
}

#[test]
fn outcomes_offer_only_their_controls() {
    let url = IssueUrl::new("https://github.com/o/r/issues/128").expect("fixture url");
    let (shell, _, _) = shown(ActionState::Filed {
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

    let (shell, _, _) = shown(ActionState::Failed(FailReason::Network));
    let not_filed = row(&shell);
    assert_eq!(
        not_filed.text.status,
        "Not filed. No issue was created by this attempt.\nThe connection failed before sending."
    );
    assert_eq!((not_filed.check_again, not_filed.dismiss), (false, true));

    let (mut shell, visit, heard) = shown(ActionState::Unknown {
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
    let (shell, visit, _) = shown(ActionState::Draft);
    assert!(
        row(&shell).text.details.contains(MARKER),
        "the card is shown"
    );
    let printed = [
        format!("{:?}", shell.chat),
        format!("{:?}", NativeEvent::Chat(visit, Input::IssueDismiss(DRAFT))),
    ];
    for printed in printed {
        assert!(!printed.contains(MARKER));
        assert!(!printed.contains("Crash on resume"));
        assert!(
            !printed
                .as_bytes()
                .windows(MARKER.len())
                .any(|window| window == MARKER.as_bytes())
        );
    }
}
