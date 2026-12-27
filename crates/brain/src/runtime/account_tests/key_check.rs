//! A typed Anthropic key over the pipes: checked with the provider before it is saved.

use kumochi_protocol::key_submission::{Binding, FRAME_LEN, draft_region};
use kumochi_protocol::message::{
    ConnectionOp, Incarnation, IssueSession, KeyCheckFailure, KeyCheckOutcome, KeyRecoveryRead,
    KeyRejection, KeyView,
};
use tokio::io::{AsyncWriteExt as _, DuplexStream};
use tokio::sync::Notify;

use super::*;
use crate::connections::anthropic::tls::Scripted;
use crate::runtime::Brain;
use crate::runtime::connections::replacement::KeyEntryMode;
use crate::runtime::connections::{TYPED_KEY, verified_accounts};
use crate::runtime::key_intercept::KeyOpener;

#[cfg(unix)]
impl Brain {
    pub(crate) async fn verified_submission_for_test(
        scratch: &Scratch,
        wire: IssueSession,
    ) -> (Self, [u8; FRAME_LEN]) {
        let (accounts, _, _) = verified_accounts(scratch).await;
        (
            test_support::brain_with(scratch, "", accounts),
            typed_frame(wire),
        )
    }
}

#[tokio::test]
async fn only_a_verified_pair_with_an_opener_binds_the_key_slot() {
    let unavailable = KeyCheckOutcome::Failed(KeyCheckFailure::Unavailable);
    for (mode, opener, begun, again) in [
        (KeyEntryMode::Legacy, true, unavailable, Some(unavailable)),
        (
            KeyEntryMode::Verified,
            false,
            KeyCheckOutcome::PairUnsupported,
            Some(KeyCheckOutcome::PairUnsupported),
        ),
        (
            KeyEntryMode::Verified,
            true,
            KeyCheckOutcome::Unverified,
            None,
        ),
    ] {
        let scratch = Scratch::new("key-entry-mode");
        let mut brain = test_support::brain(&scratch, "");
        brain.account.connections.replacement.mode = mode;
        brain.prepare_issue_session(Incarnation(5));
        brain.key_opener = opener.then_some(KeyOpener::Plain);
        let ((control, data), mut shell) = duplex();
        let mut tap = Tap::from_env();
        let client = async {
            // Steps for no attempt are answered by nothing, so the first answer is Begin's.
            for op in [
                ConnectionOp::CommitAnthropicKey { request: 9 },
                ConnectionOp::CancelAnthropicKeyCheck { request: 9 },
                ConnectionOp::BeginAnthropicKeyCheck {
                    request: 1,
                    target: None,
                },
                ConnectionOp::ReconcileAnthropicKey { request: 2 },
            ] {
                shell.send(&ControlToBrain::Connection(op)).await;
            }
            let mut answers = Vec::new();
            let expected = if again.is_some() { 3 } else { 2 };
            let mut asked = false;
            while answers.len() < expected {
                if answers.len() == 2 && !asked {
                    asked = true;
                    // A Reconcile that allocated the slot doesn't let a pair without an opener in.
                    shell
                        .send(&ControlToBrain::Connection(
                            ConnectionOp::BeginAnthropicKeyCheck {
                                request: 3,
                                target: None,
                            },
                        ))
                        .await;
                }
                match shell.frame().await {
                    ControlToShell::AnthropicKeyCheck { request, outcome } => {
                        answers.push(format!("{request} {outcome:?}"));
                    }
                    ControlToShell::AnthropicKeyReconciled { request, read } => {
                        answers.push(format!("{request} {read:?}"));
                    }
                    _ => {}
                }
            }
            drop(shell);
            answers
        };
        let (ended, answers) = tokio::join!(brain.serve(control, data, &mut tap), client);
        assert_eq!(ended, Ended::Lost);
        let mut expected = vec![
            format!("1 {begun:?}"),
            format!("2 {:?}", Some(KeyRecoveryRead::Missing)),
        ];
        expected.extend(again.map(|outcome| format!("3 {outcome:?}")));
        assert_eq!(answers, expected, "{mode:?} {opener}");
        let verified = mode == KeyEntryMode::Verified;
        assert_eq!(
            brain.account.connections.replacement.local_recovery(),
            verified
        );
        brain.close().await;
    }
}
/// A brain on a key saved and checked at revision 1, whose next pair can open a typed one's frame;
/// with that pair's wire session, the key's store and the provider.
async fn verified_brain(scratch: &Scratch) -> (Brain, IssueSession, FakeStore, Scripted) {
    let (accounts, private, script) = verified_accounts(scratch).await;
    let mut brain = test_support::brain_with(scratch, "", accounts);
    let wire = brain.prepare_issue_session(Incarnation(5));
    brain.key_opener = Some(KeyOpener::Plain);
    (brain, wire, private, script)
}

async fn op(shell: &mut Shell<DuplexStream>, op: ConnectionOp) {
    shell.send(&ControlToBrain::Connection(op)).await;
}

async fn begin(shell: &mut Shell<DuplexStream>, revision: u64) {
    let (request, target) = (1, Some(revision));
    op(
        shell,
        ConnectionOp::BeginAnthropicKeyCheck { request, target },
    )
    .await;
}

fn typed_frame(wire: IssueSession) -> [u8; FRAME_LEN] {
    let mut frame = [0; FRAME_LEN];
    draft_region(&mut frame)[..TYPED_KEY.len()].copy_from_slice(TYPED_KEY);
    Binding::new(wire, 1, Some(1))
        .unwrap()
        .pack_draft(&mut frame, TYPED_KEY.len())
        .unwrap();
    frame
}

/// Sends `request`'s marker, and straight after it the frame request 1 types against revision 1.
async fn submit(shell: &mut Shell<DuplexStream>, request: u64, wire: IssueSession) {
    let frame = typed_frame(wire);
    op(shell, ConnectionOp::SubmitAnthropicKey { request }).await;
    shell.control_out.write_all(&frame).await.unwrap();
}

/// What request 1 hears next; `None` once the brain hangs up.
async fn heard(shell: &mut Shell<DuplexStream>) -> Option<KeyCheckOutcome> {
    loop {
        if let ControlToShell::AnthropicKeyCheck { request, outcome } = shell.control().await? {
            assert_eq!(request, 1);
            return Some(outcome);
        }
    }
}

/// The revision the key is ready at, which no check's outcome may come before.
async fn ready(shell: &mut Shell<DuplexStream>) -> Option<u64> {
    loop {
        match timeout(PATIENCE, shell.next_control())
            .await
            .expect("in time")
            .expect("readable")
            .expect("open")
        {
            ControlToShell::Connections(view) if view.anthropic == KeyView::Ready => {
                return view.anthropic_revision;
            }
            ControlToShell::AnthropicKeyCheck { .. } => panic!("an outcome nobody here asked for"),
            _ => {}
        }
    }
}

/// The key's model lists the shell hears, in order, through the first that is `last` alone.
async fn models_until(shell: &mut Shell<DuplexStream>, last: &str) -> Vec<Vec<String>> {
    let mut lists: Vec<Vec<String>> = Vec::new();
    while lists.last().is_none_or(|list| list != &[last]) {
        if let DataToShell::Models {
            connection: ConnectionKind::AnthropicKey,
            models,
            ..
        } = shell.data().await
        {
            lists.push(slugs(&models));
        }
    }
    lists
}

fn slugs(models: &[ModelInfo]) -> Vec<String> {
    models
        .iter()
        .map(|model| model.slug.as_str().to_owned())
        .collect()
}

/// The coordinator sends on the key's own connection, to `model` alone.
fn assert_routed(brain: &Brain, tag: Option<ConnectionTag>, model: &str) {
    match brain
        .coordinator
        .availability_of(ConnectionKind::AnthropicKey)
    {
        Availability::Ready(ready) => {
            assert_eq!(Some(ready.connection), tag);
            assert_eq!(slugs(&ready.models), [model]);
        }
        other => panic!("the coordinator routes no key: {other:?}"),
    }
}

/// `ReadyToSubmit` reaches the shell only once its frame can be taken, so nothing here arms by
/// hand. The key is saved by the Commit after `Checked` and by nothing before it.
#[tokio::test]
async fn a_typed_key_sent_after_ready_is_checked_saved_and_published() {
    let scratch = Scratch::new("key-entry-serve");
    let (mut brain, wire, private, _) = verified_brain(&scratch).await;
    let before = private.snapshot();
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        begin(&mut shell, 1).await;
        assert_eq!(
            heard(&mut shell).await,
            Some(KeyCheckOutcome::ReadyToSubmit)
        );
        op(&mut shell, ConnectionOp::CommitAnthropicKey { request: 1 }).await;
        submit(&mut shell, 1, wire).await;
        assert_eq!(heard(&mut shell).await, Some(KeyCheckOutcome::Checked));
        assert!(private.snapshot() == before, "nothing is saved yet");
        op(&mut shell, ConnectionOp::CommitAnthropicKey { request: 1 }).await;
        assert_eq!(heard(&mut shell).await, Some(KeyCheckOutcome::Committed(2)));
        assert_eq!(ready(&mut shell).await, Some(2));
        let lists = models_until(&mut shell, "claude-sonnet-5-5").await;
        drop(shell);
        lists
    };
    let (ended, lists) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    // The kept key's list from the pair start, the cleared one at Commit, then the checked key's.
    let (start, [cleared, _]) = lists.split_last_chunk().expect("two lists after Commit");
    assert!(!start.is_empty() && start.iter().all(|list| list == &["claude-haiku-5-5"]));
    assert_eq!(cleared.as_slice(), <[String; 0]>::default());
    assert!(
        private
            .snapshot()
            .values()
            .any(|raw| raw.expose().as_slice() == TYPED_KEY)
    );
    assert_routed(&brain, brain.account.connections.tag(), "claude-sonnet-5-5");
    brain.close().await;
}

/// A refused or expired check, and a frame the brain isn't ready for or that another request
/// announces, leave the saved key and its route as they were.
#[tokio::test]
async fn a_failed_check_keeps_the_saved_key_and_its_route() {
    let rejected = KeyCheckOutcome::Rejected(KeyRejection::Refused);
    for (case, waits, marker, answers, outcome) in [
        ("refused", true, 1, true, Some(rejected)),
        ("expired", true, 1, false, Some(KeyCheckOutcome::Unverified)),
        ("another request's marker", true, 2, true, None),
        ("a marker before ready", false, 1, true, None),
    ] {
        let scratch = Scratch::new("key-entry-failed");
        let (mut brain, wire, private, script) = verified_brain(&scratch).await;
        let entered = Arc::new(Notify::new());
        {
            let mut script = script.0.lock().unwrap();
            script.responses = [b"HTTP/1.1 401 No\r\nContent-Length: 0\r\n\r\n".to_vec()].into();
            script.entered = Some(Arc::clone(&entered));
            script.connect_gate = (!answers).then(|| Arc::new(Notify::new()));
        }
        let (before, tag) = (private.snapshot(), brain.account.connections.tag());
        let ((control, data), mut shell) = duplex();
        let mut tap = Tap::from_env();
        let client = async {
            shell.scenes().await;
            begin(&mut shell, 1).await;
            if waits {
                assert_eq!(
                    heard(&mut shell).await,
                    Some(KeyCheckOutcome::ReadyToSubmit)
                );
            }
            submit(&mut shell, marker, wire).await;
            if !answers {
                entered.notified().await;
                tokio::time::pause();
            }
            assert_eq!(heard(&mut shell).await, outcome, "{case}");
            if !answers {
                tokio::time::resume();
            }
            drop(shell);
        };
        let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
        let (reached, end) = match outcome {
            Some(_) => (1, Ended::Lost),
            None => (0, Ended::Broken("unexpected key submission")),
        };
        assert_eq!(ended, end, "{case}");
        assert_eq!(script.0.lock().unwrap().starts, reached, "{case}");
        assert!(private.snapshot() == before, "{case}");
        let connections = &brain.account.connections;
        assert_eq!(
            (connections.anthropic(), connections.anthropic_revision()),
            (KeyView::Ready, Some(1)),
            "{case}"
        );
        assert_eq!(brain.account.connections.tag(), tag, "{case}");
        assert_routed(&brain, tag, "claude-haiku-5-5");
        brain.close().await;
    }
}

#[tokio::test]
async fn a_checked_key_that_is_cancelled_is_never_saved() {
    let scratch = Scratch::new("key-entry-cancelled");
    let (mut brain, wire, private, _) = verified_brain(&scratch).await;
    let before = private.snapshot();
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        begin(&mut shell, 1).await;
        assert_eq!(
            heard(&mut shell).await,
            Some(KeyCheckOutcome::ReadyToSubmit)
        );
        submit(&mut shell, 1, wire).await;
        assert_eq!(heard(&mut shell).await, Some(KeyCheckOutcome::Checked));
        op(
            &mut shell,
            ConnectionOp::CancelAnthropicKeyCheck { request: 1 },
        )
        .await;
        drop(shell);
    };
    let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
    assert_eq!(private.snapshot(), before);
}

/// A save that settles after its connection left changed the key for the whole brain, so the next
/// connection hears the key and its models, but not the outcome it never asked for, and can check
/// another key at once.
#[tokio::test]
async fn a_save_that_outlives_its_connection_is_published_to_the_next_without_its_outcome() {
    let scratch = Scratch::new("key-entry-reconnect");
    let (mut brain, wire, private, _) = verified_brain(&scratch).await;
    let (started, saving) = oneshot::channel();
    let (release, resume) = std_mpsc::channel();
    private.0.lock().unwrap().before_mutation = Some(Box::new(move || {
        started.send(()).unwrap();
        resume.recv_timeout(PATIENCE).unwrap();
    }));
    let mut tap = Tap::from_env();
    let ((control, data), mut shell) = duplex();
    let client = async {
        begin(&mut shell, 1).await;
        assert_eq!(
            heard(&mut shell).await,
            Some(KeyCheckOutcome::ReadyToSubmit)
        );
        submit(&mut shell, 1, wire).await;
        assert_eq!(heard(&mut shell).await, Some(KeyCheckOutcome::Checked));
        op(&mut shell, ConnectionOp::CommitAnthropicKey { request: 1 }).await;
        saving.await.unwrap();
        drop(shell);
    };
    let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);

    brain.prepare_issue_session(Incarnation(5));
    brain.key_opener = Some(KeyOpener::Plain);
    let ((control, data), mut shell) = duplex();
    let client = async {
        shell.scenes().await;
        release.send(()).unwrap();
        assert_eq!(ready(&mut shell).await, Some(2));
        models_until(&mut shell, "claude-sonnet-5-5").await;
        begin(&mut shell, 2).await;
        assert_eq!(
            heard(&mut shell).await,
            Some(KeyCheckOutcome::ReadyToSubmit)
        );
        drop(shell);
    };
    let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    assert_routed(&brain, brain.account.connections.tag(), "claude-sonnet-5-5");
    brain.close().await;
}
