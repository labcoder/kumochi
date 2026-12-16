use super::super::replacement::{Attempt, Outcome};
use super::*;
use crate::connections::authority::{Authority, Missing};
use crate::connections::vault::fake::Fault;
use crate::connections::vault::replacement::{Failure, Target};
use crate::platform::SessionLock;
use crate::platform::credential::PasteStage;
use kumochi_protocol::message::KeyRejection;
use tokio::io::AsyncWriteExt;
use tokio::time::Instant;

const NEW: &[u8] = b"sk-ant-api-synthetic-replacement";
const CATALOG: &str = r#"{"data":[{"type":"model","id":"claude-sonnet-5-5","display_name":"Checked model","capabilities":{"image_input":{"supported":true}}}],"has_more":false}"#;
const ID: Attempt = Attempt {
    epoch: 1,
    request: 1,
};

fn bytes() -> SecretBytes {
    Secret::new(Zeroizing::new(NEW.to_vec()))
}

async fn seeded(scratch: &Scratch) -> (Accounts, FakeStore, FakeStore) {
    let private = FakeStore::default();
    let stage = FakeStore::default();
    let lock =
        Arc::new(SessionLock::try_acquire(&scratch.db().with_file_name("key-test.lock")).unwrap());
    let authority = Authority::open_with_inline_custody(&lock, Missing::Create, 1, 7).unwrap();
    let mut vault = Vault::from_admitted(
        private.clone(),
        PasteStage::Own(Box::new(stage.clone())),
        lock,
        authority,
    );
    vault
        .save_anthropic_key(b"sk-ant-api-fake-saved-value")
        .unwrap();
    let mut held = Some(vault);
    let worker = Worker::new(
        Box::new(move || Ok(held.take().expect("opens once"))),
        Arc::new(FixedClock(0)),
    );
    let mut account = with_transport(
        Accounts::spawn_unconfigured(worker, test_support::net()).expect("worker"),
        peer(KEPT_CATALOG),
        1,
    );
    settle(&mut account).await;
    account.connections.stage_session(Some(1));
    assert_eq!(account.connections.anthropic(), KeyView::Ready);
    (account, private, stage)
}

fn submit(account: &mut Accounts) {
    account
        .submit_key(ID, Instant::now(), Target::Revision(1), bytes())
        .unwrap();
}

fn request(n: u64) -> Attempt {
    Attempt { request: n, ..ID }
}

async fn checked(account: &mut Accounts, body: &str) -> Scripted {
    let script = peer(body);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 2, 0));
    submit(account);
    assert_eq!(
        account.next_replacement().await,
        Some((ID, Outcome::Checked))
    );
    script
}

fn checked_get(script: &Scripted) {
    let script = script.0.lock().unwrap();
    assert_eq!(script.connected, 1);
    let [request] = script.requests.as_slice() else {
        panic!("expected one check")
    };
    assert!(request.starts_with(b"GET /v1/models?limit=65 HTTP/1.1\r\n"));
    let mut auth = request.split(|b| *b == b'\n').filter_map(|line| {
        line.strip_prefix(b"Authorization: Bearer ")?
            .strip_suffix(b"\r")
    });
    assert!(auth.next() == Some(NEW) && auth.next().is_none());
}

fn held_peer() -> (Scripted, Arc<Notify>, tokio::io::DuplexStream) {
    let entered = Arc::new(Notify::new());
    let (reader, writer) = tokio::io::duplex(1024);
    let peer = Scripted(Arc::new(std::sync::Mutex::new(Script {
        reader: Some(Box::new(reader)),
        entered: Some(Arc::clone(&entered)),
        ..Script::default()
    })));
    (peer, entered, writer)
}

async fn hold(account: &mut Accounts, entered: &Notify) {
    tokio::select! {
        () = entered.notified() => {}
        _ = account.next_replacement() => panic!("premature completion"),
        () = tokio::time::sleep(Duration::from_secs(5)) => panic!("not held"),
    }
}

#[tokio::test]
async fn held_then_rejected_replacement_keeps_the_active_authority() {
    let scratch = Scratch::new("verify-first-refused");
    let (mut account, private, stage) = seeded(&scratch).await;
    let old = account.connections.verified.clone().unwrap();
    let models = account.connections.models.clone();
    let before = private.snapshot();
    let activity = (private.activity(), stage.activity());
    let (refused, entered, mut release) = held_peer();
    account
        .connections
        .use_test_transport(Transport::offline(refused.clone(), 2, 0));
    submit(&mut account);
    hold(&mut account, &entered).await;
    checked_get(&refused);
    let preserved = |account: &Accounts| {
        assert_eq!((private.activity(), stage.activity()), activity);
        let unchanged = private.snapshot() == before;
        assert!(unchanged);
        assert_eq!(account.connections.anthropic_revision(), Some(old.revision));
        assert!(Arc::ptr_eq(
            account.connections.verified.as_ref().unwrap(),
            &old
        ));
        assert!(old.fence.open() && account.connections.fresh && account.connections.granted());
        assert_eq!(account.connections.anthropic(), KeyView::Ready);
        assert_eq!(account.connections.models, models);
    };
    preserved(&account);
    assert!(account.commit_key(ID).is_err());
    release.write_all(&wire(401, "")).await.unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((ID, Outcome::Rejected(KeyRejection::Refused)))
    );
    assert!(account.commit_key(ID).is_err());
    preserved(&account);
    assert_eq!(starts(&refused), 1);
    checked_get(&refused);
    account.close(Instant::now(), Instant::now()).await;
}

async fn progress_now(account: &mut Accounts) -> Option<(Attempt, Outcome)> {
    tokio::select! {
        biased;
        result = account.next_replacement() => result,
        () = std::future::ready(()) => None,
    }
}

#[tokio::test]
async fn refusal_folded_before_held_progress_terminates_only_the_live_request() {
    let scratch = Scratch::new("verify-first-early-refusal");
    let (mut account, private, stage) = seeded(&scratch).await;
    let old = account.connections.verified.clone().unwrap();
    let before = private.activity();
    let (script, entered, mut writer) = held_peer();
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    submit(&mut account);
    hold(&mut account, &entered).await;
    old.fence.revoke();
    account.connection_event(ConnectionEvent::Refused {
        tag: old.tag,
        attempt: None,
    });
    assert!(writer.write_all(&wire(200, CATALOG)).await.is_err());
    assert_eq!(
        progress_now(&mut account).await,
        Some((ID, Outcome::Unverified))
    );
    assert_eq!(progress_now(&mut account).await, None);
    assert!(account.commit_key(ID).is_err());
    assert_eq!(private.activity(), before);
    assert_eq!(stage.activity(), (0, 0));
    checked_get(&script);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn superseded_reconcile_stays_unknown_even_after_an_explicit_check_succeeds() {
    let scratch = Scratch::new("verify-first-overtaken-read");
    let (mut account, _, _) = seeded(&scratch).await;
    let script = peer(KEPT_CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 2, 0));
    account.reconcile_key(ID).unwrap();
    account.connection_event(ConnectionEvent::Op(ConnectionOp::CheckAnthropicKey));
    settle(&mut account).await;
    assert_eq!(account.connections.anthropic(), KeyView::Ready);
    assert_eq!(
        progress_now(&mut account).await,
        Some((ID, Outcome::Reconciled(None)))
    );
    assert_eq!(progress_now(&mut account).await, None);
    assert_eq!(
        account.submit_key(request(2), Instant::now(), Target::Revision(1), bytes()),
        Err(Outcome::Unverified)
    );
    account.reconcile_key(request(3)).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((
            request(3),
            Outcome::Reconciled(Some(KeyRecoveryRead::Present {
                revision: 1,
                rejection: None
            }))
        ))
    );
    account
        .submit_key(request(4), Instant::now(), Target::Revision(1), bytes())
        .unwrap();
    account.connections.replacement.cancel(request(4));
    assert_eq!(starts(&script), 1);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn a_remove_cannot_overwrite_the_notice_owed_before_a_local_read() {
    let scratch = Scratch::new("verify-first-overtaken-twice");
    let (mut account, _, _) = seeded(&scratch).await;
    let script = checked(&mut account, CATALOG).await;
    account.reconcile_key(request(2)).unwrap();
    account.connection_event(ConnectionEvent::Op(ConnectionOp::RemoveAnthropicKey {
        revision: 1,
        request: 7,
    }));
    expect_removal_receipt(&mut account, 7, KeyView::Missing, Ok(())).await;
    assert_eq!(
        progress_now(&mut account).await,
        Some((ID, Outcome::Unverified))
    );
    assert_eq!(
        progress_now(&mut account).await,
        Some((request(2), Outcome::Reconciled(None)))
    );
    assert_eq!(progress_now(&mut account).await, None);
    assert_eq!(
        account.submit_key(request(3), Instant::now(), Target::Missing, bytes()),
        Err(Outcome::Unverified)
    );
    account.reconcile_key(request(4)).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((
            request(4),
            Outcome::Reconciled(Some(KeyRecoveryRead::Missing))
        ))
    );
    checked_get(&script);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn remove_supersedes_a_checked_slot_but_its_notice_never_crosses_links() {
    let scratch = Scratch::new("verify-first-discard-notice");
    let (mut account, _, _) = seeded(&scratch).await;
    let script = checked(&mut account, CATALOG).await;
    account.connection_event(ConnectionEvent::Op(ConnectionOp::RemoveAnthropicKey {
        revision: 1,
        request: 7,
    }));
    account.connections.stage_session(None);
    account.connections.stage_session(Some(2));
    settle(&mut account).await;
    assert_eq!(account.connections.anthropic(), KeyView::Missing);
    assert_eq!(progress_now(&mut account).await, None);
    assert!(account.commit_key(ID).is_err());
    checked_get(&script);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn reconnect_cannot_turn_a_stale_remove_or_reconcile_into_a_catalog_check() {
    let scratch = Scratch::new("verify-first-stale-remove");
    let (mut account, private, _) = seeded(&scratch).await;
    let script = checked(&mut account, CATALOG).await;
    account.commit_key(ID).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((ID, Outcome::Committed(2)))
    );
    let saved = private.snapshot();
    account.connections.stage_session(None);
    account.connections.stage_session(Some(2));
    account.connection_event(ConnectionEvent::Op(ConnectionOp::RemoveAnthropicKey {
        revision: 1,
        request: 7,
    }));
    let event = timeout(Duration::from_secs(5), account.next())
        .await
        .unwrap();
    let frames = account.handle(event);
    assert!(frames.contains(&ControlToShell::AnthropicKeyRemoved {
        request: 7,
        result: Err(KeyRemovalFailure::Changed)
    }));
    settle(&mut account).await;
    let unchanged = private.snapshot() == saved;
    assert!(unchanged);
    assert_eq!(starts(&script), 1);
    assert_eq!(account.connections.anthropic(), KeyView::Unconfirmed);
    let frames =
        account.connection_event(ConnectionEvent::Op(ConnectionOp::ReconcileAnthropicKey {
            request: 8,
        }));
    assert_eq!(
        frames,
        [ControlToShell::AnthropicKeyReconciled {
            request: 8,
            read: None
        }]
    );
    let next = Attempt {
        epoch: 2,
        request: 1,
    };
    account.reconcile_key(next).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((
            next,
            Outcome::Reconciled(Some(KeyRecoveryRead::Present {
                revision: 2,
                rejection: None
            }))
        ))
    );
    checked_get(&script);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn only_the_checked_key_and_its_catalog_publish_after_activation() {
    let scratch = Scratch::new("verify-first-success");
    let (mut account, private, stage) = seeded(&scratch).await;
    let old = account.connections.verified.clone().unwrap();
    let before = private.snapshot();
    let script = checked(&mut account, CATALOG).await;
    assert!(private.snapshot() == before && old.fence.open());
    assert!(account.commit_key(request(2)).is_err());
    assert!(account.commit_key(Attempt { epoch: 2, ..ID }).is_err());
    assert!(
        account
            .submit_key(request(2), Instant::now(), Target::Revision(1), bytes())
            .is_err()
    );
    assert!(old.fence.open());
    account.commit_key(ID).unwrap();
    assert!(!old.fence.open() && !account.connections.granted());
    assert_eq!(account.connections.anthropic(), KeyView::Checking);
    assert_eq!(account.connections.models, []);
    assert!(account.commit_key(ID).is_err());
    assert!(!account.fence_issuing());
    assert_eq!(
        account.next_replacement().await,
        Some((ID, Outcome::Committed(2)))
    );
    let c = &account.connections;
    let installed = c.verified.as_ref().unwrap();
    assert_ne!(installed.tag, old.tag);
    assert!(installed.test_key().as_bytes() == NEW);
    assert!(c.granted() && c.fresh);
    assert_eq!(
        (installed.revision, c.anthropic_revision(), c.anthropic()),
        (2, Some(2), KeyView::Ready)
    );
    assert_eq!(c.models.len(), 1);
    let model = &c.models[0];
    assert!(
        model.info.slug.as_str() == "claude-sonnet-5-5"
            && model.info.display_name.as_str() == "Checked model"
    );
    assert!(
        model.capabilities.images
            && model.capabilities.pdfs
            && model.capabilities.tool_argument_streaming
    );
    assert!(
        private
            .snapshot()
            .values()
            .any(|raw| raw.expose().as_slice() == NEW)
    );
    assert_eq!(stage.activity(), (0, 0));
    checked_get(&script);
    assert!(account.fence_issuing());
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn closed_fifo_or_old_fence_denies_the_checked_slot_without_mutation() {
    use crate::connections::anthropic::{messages::MessagesBody, route::Offer, sse_map::Capture};
    use crate::connections::model::{budget::Budget, sse::SseEvent};
    for denied in [false, true] {
        let scratch = Scratch::new("verify-first-admission");
        let (mut account, private, stage) = seeded(&scratch).await;
        let old = account.connections.verified.clone().unwrap();
        let before = private.activity();
        checked(&mut account, EMPTY_CATALOG).await;
        if denied {
            let denied = Scripted(Arc::new(std::sync::Mutex::new(Script {
                responses: [wire(401, "")].into(),
                ..Script::default()
            })));
            let transport = Transport::offline(denied, 0, 1);
            let body = MessagesBody::new(&serde_json::json!({
                "model":"claude-sonnet-5-5", "max_tokens":8192, "stream":true,
                "messages":[{"role":"user","content":"synthetic"}],
                "system":[{"type":"text","text":"synthetic","cache_control":{"type":"ephemeral"}}]
            }))
            .unwrap();
            let result = transport
                .messages(
                    &old,
                    Offer {
                        tag: old.tag,
                        body: &body,
                        fence: &Fence::default(),
                        budget: &Budget::limited(Some(1)),
                    },
                    std::future::ready(Some(())),
                    Capture::Nothing,
                    |_: &SseEvent| {},
                )
                .await;
            assert!(
                matches!(result, Err(crate::connections::anthropic::error::Failure::Provider(e)) if e.status() == 401)
            );
            assert!(!old.fence.open());
        } else {
            let (sender, dead) = std::sync::mpsc::channel();
            drop(dead);
            account.jobs = Some(sender);
        }
        assert_eq!(account.commit_key(ID), Err(Outcome::Unverified));
        assert_eq!(old.fence.open(), !denied);
        assert!(Arc::ptr_eq(
            &old,
            account.connections.verified.as_ref().unwrap()
        ));
        assert_eq!(private.activity(), before);
        assert_eq!(stage.activity(), (0, 0));
        assert!(account.fence_issuing());
        account.close(Instant::now(), Instant::now()).await;
    }
}

#[tokio::test]
async fn deadline_loss_cancel_and_winning_erase_retire_only_the_pending_slot() {
    let scratch = Scratch::new("verify-first-cancel");
    let (mut account, private, stage) = seeded(&scratch).await;
    let old = account.connections.verified.clone().unwrap();
    let before = private.activity();
    let script = peer(EMPTY_CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 4, 0));
    let start = Instant::now();
    account
        .submit_key(ID, start, Target::Revision(1), bytes())
        .unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((ID, Outcome::Checked))
    );
    tokio::time::pause();
    tokio::time::advance(start + Duration::from_secs(30) - Instant::now()).await;
    assert_eq!(Instant::now(), start + Duration::from_secs(30));
    assert_eq!(account.commit_key(ID), Err(Outcome::Unverified));
    tokio::time::resume();
    assert!(
        account
            .submit_key(ID, Instant::now(), Target::Revision(1), bytes())
            .is_err()
    );
    for n in 2..=4 {
        let id = request(n);
        account
            .submit_key(id, Instant::now(), Target::Revision(1), bytes())
            .unwrap();
        account.connections.replacement.cancel(ID);
        assert_eq!(
            account.next_replacement().await,
            Some((id, Outcome::Checked))
        );
        match n {
            2 => account.connections.replacement.cancel(id),
            3 => {
                assert!(account.fence_issuing());
                account.release_issuing();
                assert_eq!(
                    progress_now(&mut account).await,
                    Some((id, Outcome::Unverified))
                );
                assert_eq!(progress_now(&mut account).await, None);
            }
            _ => account.connections.replacement.session(None),
        }
        assert!(account.commit_key(id).is_err());
    }
    assert!(
        account
            .submit_key(request(5), Instant::now(), Target::Revision(1), bytes())
            .is_err()
    );
    assert!(old.fence.open() && account.connections.granted());
    assert_eq!(private.activity(), before);
    assert_eq!(stage.activity(), (0, 0));
    assert_eq!(starts(&script), 4);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn refused_erase_terminates_the_local_read_without_settling_unknown() {
    let scratch = Scratch::new("verify-first-erase-read");
    let (mut account, private, _) = seeded(&scratch).await;
    let before = private.activity().1;
    let script = peer(KEPT_CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    account.reconcile_key(ID).unwrap();
    assert!(account.fence_issuing());
    account.release_issuing();
    assert_eq!(
        progress_now(&mut account).await,
        Some((ID, Outcome::Reconciled(None)))
    );
    assert_eq!(progress_now(&mut account).await, None);
    assert_eq!(
        account.submit_key(request(2), Instant::now(), Target::Revision(1), bytes()),
        Err(Outcome::Unverified)
    );
    account.reconcile_key(request(3)).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((
            request(3),
            Outcome::Reconciled(Some(KeyRecoveryRead::Present {
                revision: 1,
                rejection: None
            }))
        ))
    );
    account
        .submit_key(request(4), Instant::now(), Target::Revision(1), bytes())
        .unwrap();
    assert!(account.fence_issuing());
    account.connections.stage_session(None);
    account.release_issuing();
    account.connections.stage_session(Some(2));
    assert_eq!(progress_now(&mut account).await, None);
    assert_eq!(private.activity().1, before);
    assert_eq!(starts(&script), 0);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn preflight_precedes_the_shared_budget_and_no_failure_retries() {
    let scratch = Scratch::new("verify-first-budget");
    let (mut account, private, _) = seeded(&scratch).await;
    let before = private.activity();
    let (script, entered, mut release) = held_peer();
    let transport = Transport::offline(script.clone(), 1, 0);
    account.connections.use_test_transport(transport.clone());
    authority_sql(
        &scratch.db(),
        "UPDATE heads SET revision=2 WHERE kind='anthropic'",
    );
    submit(&mut account);
    assert_eq!(
        account.next_replacement().await,
        Some((ID, Outcome::Failed(Failure::Changed)))
    );
    authority_sql(
        &scratch.db(),
        "UPDATE heads SET revision=1 WHERE kind='anthropic'",
    );
    assert_eq!(starts(&script), 0);
    for n in 2..=3 {
        account
            .submit_key(request(n), Instant::now(), Target::Revision(1), bytes())
            .unwrap();
        if n == 2 {
            hold(&mut account, &entered).await;
            release.write_all(&wire(429, "")).await.unwrap();
        }
        assert_eq!(
            account.next_replacement().await,
            Some((request(n), Outcome::Unverified))
        );
        assert_eq!(starts(&script), 1);
        assert!(account.connections.granted());
    }
    assert_eq!(
        transport.catalog(&Fence::default(), &key()).await,
        Err(CheckError::Unconfirmed)
    );
    checked_get(&script);
    assert_eq!(private.activity(), before);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn lost_commit_receipt_stays_busy_until_the_worker_is_gone() {
    let scratch = Scratch::new("verify-first-lost-reply");
    let (mut account, _, _) = seeded(&scratch).await;
    checked(&mut account, EMPTY_CATALOG).await;
    let (jobs, queue) = std::sync::mpsc::channel();
    let worker = account.jobs.replace(jobs).unwrap();
    account.commit_key(ID).unwrap();
    let work = queue.try_recv().unwrap();
    let debug = format!("{work:?}");
    assert!(
        !debug.contains(std::str::from_utf8(NEW).unwrap()) && !debug.contains(&format!("{NEW:?}"))
    );
    drop(work);
    tokio::select! {
        biased;
        _ = account.next_replacement() => panic!("receipt loss is not termination"),
        () = std::future::ready(()) => {}
    }
    assert!(!account.fence_issuing());
    drop(worker);
    assert_eq!(
        timeout(Duration::from_secs(5), account.next_replacement())
            .await
            .unwrap(),
        Some((ID, Outcome::Failed(Failure::Unknown)))
    );
    assert!(account.jobs.is_none() && account.fence_issuing());
    assert_eq!(account.connections.anthropic(), KeyView::Unconfirmed);
    let by = Instant::now() + Duration::from_secs(5);
    assert_eq!(
        account.close(by, by).await,
        crate::runtime::Stage::Confirmed
    );
}

#[tokio::test]
async fn unknown_activation_requires_a_successful_local_read_on_the_same_link() {
    let scratch = Scratch::new("verify-first-read-back");
    let (mut account, private, _) = seeded(&scratch).await;
    let script = checked(&mut account, CATALOG).await;
    let path = scratch.db();
    private.0.lock().unwrap().before_mutation = Some(Box::new(move || {
        authority_sql(&path, "ALTER TABLE heads RENAME TO hidden");
    }));
    account.commit_key(ID).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((ID, Outcome::Failed(Failure::Unknown)))
    );
    assert_eq!(account.connections.anthropic(), KeyView::Unconfirmed);
    account.reconcile_key(request(2)).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((request(2), Outcome::Reconciled(None)))
    );
    authority_sql(&scratch.db(), "ALTER TABLE hidden RENAME TO heads");
    account.reconcile_key(request(3)).unwrap();
    account.connections.stage_session(None);
    account.connections.stage_session(Some(2));
    let new = |request| Attempt { epoch: 2, request };
    assert!(account.reconcile_key(request(4)).is_err());
    assert!(
        account
            .submit_key(new(1), Instant::now(), Target::Revision(1), bytes())
            .is_err()
    );
    account.reconcile_key(new(2)).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((
            new(2),
            Outcome::Reconciled(Some(KeyRecoveryRead::Present {
                revision: 1,
                rejection: None
            }))
        ))
    );
    assert_eq!(account.connections.anthropic(), KeyView::Unconfirmed);
    assert_eq!(account.connections.anthropic_revision(), Some(1));
    assert!(!account.connections.granted() && account.connections.read.is_none());
    account
        .submit_key(new(3), Instant::now(), Target::Revision(1), bytes())
        .unwrap();
    account.connections.replacement.cancel(new(3));
    checked_get(&script);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn newer_check_or_exact_remove_wins_publication_but_not_the_receipt() {
    for remove in [false, true] {
        let scratch = Scratch::new("verify-first-order");
        let (mut account, _, _) = seeded(&scratch).await;
        let script = checked(&mut account, CATALOG).await;
        script
            .0
            .lock()
            .unwrap()
            .responses
            .push_front(wire(200, KEPT_CATALOG));
        account.commit_key(ID).unwrap();
        let op = if remove {
            ConnectionOp::RemoveAnthropicKey {
                revision: 1,
                request: 7,
            }
        } else {
            ConnectionOp::CheckAnthropicKey
        };
        account.connection_event(ConnectionEvent::Op(op));
        if remove {
            expect_removal_receipt(
                &mut account,
                7,
                KeyView::Unconfirmed,
                Err(KeyRemovalFailure::Changed),
            )
            .await;
        } else {
            settle(&mut account).await;
        }
        assert!(!account.fence_issuing());
        assert_eq!(
            account.next_replacement().await,
            Some((ID, Outcome::Committed(2)))
        );
        if remove {
            assert_eq!(account.connections.anthropic(), KeyView::Unconfirmed);
            assert!(!account.connections.granted() && account.connections.read.is_none());
            account.reconcile_key(request(2)).unwrap();
            assert_eq!(
                account.next_replacement().await,
                Some((
                    request(2),
                    Outcome::Reconciled(Some(KeyRecoveryRead::Present {
                        revision: 2,
                        rejection: None
                    }))
                ))
            );
            checked_get(&script);
        } else {
            assert_eq!(account.connections.anthropic(), KeyView::Ready);
            assert_eq!(account.connections.anthropic_revision(), Some(2));
            assert_eq!(
                account.connections.models[0].info.display_name.as_str(),
                "Kept model"
            );
            assert!(retained_key(&account.connections).is_some_and(|key| key.as_bytes() == NEW));
            assert_eq!(starts(&script), 2);
        }
        account.close(Instant::now(), Instant::now()).await;
    }
}

#[tokio::test]
async fn rejected_write_does_not_reopen_a_cut_tag_or_recheck_the_old_key() {
    let scratch = Scratch::new("verify-first-write");
    let (mut account, private, _) = seeded(&scratch).await;
    let old = account.connections.verified.clone().unwrap();
    let before = private.snapshot();
    let script = checked(&mut account, CATALOG).await;
    private.arm(0, Fault::Refuse);
    account.commit_key(ID).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((ID, Outcome::Failed(Failure::Unavailable)))
    );
    assert_eq!(account.connections.anthropic(), KeyView::Unconfirmed);
    assert_eq!(account.connections.anthropic_revision(), Some(1));
    assert!(private.snapshot() == before && !old.fence.open() && !account.connections.granted());
    assert!(account.connections.read.is_none());
    checked_get(&script);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn losing_the_link_drops_a_held_get_before_the_legacy_session_drains() {
    let scratch = Scratch::new("verify-first-pre-grace");
    let (mut account, private, _) = seeded(&scratch).await;
    let before = private.activity();
    let (script, entered, mut reply) = held_peer();
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    submit(&mut account);
    hold(&mut account, &entered).await;
    account.connections.replacement.session(None);
    assert_eq!(account.connections.stage_link, Some(1));
    assert!(reply.write_all(&wire(200, CATALOG)).await.is_err());
    assert_eq!(script.0.lock().unwrap().drops, 1);
    assert!(account.commit_key(ID).is_err());
    assert!(account.connections.granted() && account.fence_issuing());
    assert_eq!(private.activity(), before);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn admission_survives_link_loss_but_no_receipt_crosses_it() {
    let scratch = Scratch::new("verify-first-disconnect");
    let (mut account, private, _) = seeded(&scratch).await;
    let script = checked(&mut account, EMPTY_CATALOG).await;
    let (started, held) = tokio::sync::oneshot::channel();
    let (release, resume) = std::sync::mpsc::channel();
    private.0.lock().unwrap().before_mutation = Some(Box::new(move || {
        started.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(10)).unwrap();
    }));
    account.commit_key(ID).unwrap();
    timeout(Duration::from_secs(5), held)
        .await
        .unwrap()
        .unwrap();
    account.connections.stage_session(None);
    account.connections.stage_session(Some(2));
    let next = |request| Attempt { epoch: 2, request };
    assert!(!account.fence_issuing());
    assert_eq!(account.reconcile_key(next(1)), Err(Outcome::Unverified));
    release.send(()).unwrap();
    assert_eq!(account.next_replacement().await, None);
    assert_eq!(account.connections.anthropic_revision(), Some(2));
    assert_eq!(account.connections.anthropic(), KeyView::Ready);
    assert_eq!(account.connections.models, []);
    assert!(account.connections.granted());
    let tag = account.connections.verified.as_ref().unwrap().tag;
    assert!(
        account
            .submit_key(next(2), Instant::now(), Target::Revision(2), bytes())
            .is_err()
    );
    account.reconcile_key(next(3)).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((
            next(3),
            Outcome::Reconciled(Some(KeyRecoveryRead::Present {
                revision: 2,
                rejection: None
            }))
        ))
    );
    assert_eq!(account.connections.verified.as_ref().unwrap().tag, tag);
    account
        .submit_key(next(4), Instant::now(), Target::Revision(2), bytes())
        .unwrap();
    assert!(account.fence_issuing());
    checked_get(&script);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn a_first_key_needs_the_clean_missing_base_and_an_explicit_check_cancels_the_slot() {
    let scratch = Scratch::new("verify-first-missing");
    let (mut account, _, stage) = seeded(&scratch).await;
    account.connection_event(ConnectionEvent::Op(ConnectionOp::RemoveAnthropicKey {
        revision: 1,
        request: 7,
    }));
    expect_removal_receipt(&mut account, 7, KeyView::Missing, Ok(())).await;
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    assert_eq!(
        account.submit_key(ID, Instant::now(), Target::Revision(1), bytes()),
        Err(Outcome::Failed(Failure::Changed))
    );
    account
        .submit_key(request(2), Instant::now(), Target::Missing, bytes())
        .unwrap();
    account.connection_event(ConnectionEvent::Op(ConnectionOp::CheckAnthropicKey));
    settle(&mut account).await;
    assert_eq!(
        progress_now(&mut account).await,
        Some((request(2), Outcome::Unverified))
    );
    assert!(account.commit_key(request(2)).is_err());
    assert_eq!(starts(&script), 0);
    account
        .submit_key(request(3), Instant::now(), Target::Missing, bytes())
        .unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((request(3), Outcome::Checked))
    );
    account.commit_key(request(3)).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((request(3), Outcome::Committed(3)))
    );
    assert_eq!(account.connections.anthropic_revision(), Some(3));
    assert_eq!(account.connections.anthropic(), KeyView::Ready);
    assert_eq!(stage.activity(), (0, 0));
    checked_get(&script);
    account.close(Instant::now(), Instant::now()).await;
}
