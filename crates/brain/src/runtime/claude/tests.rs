use std::sync::Arc;
use std::time::Duration;
#[cfg(windows)]
use std::{
    io,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

use kumochi_protocol::message::KeyView;
use tokio::time::timeout;

use super::*;
use crate::connections::account::Worker;
use crate::connections::clock::FixedClock;
use crate::connections::vault::{Vault, fake::FakeStore};
#[cfg(windows)]
use crate::coordinator::{Coordinator, Input};
#[cfg(windows)]
use crate::engines::claude_code::lane::LANE_QUEUE;
use crate::engines::claude_code::lane::TEST_VERSION as V;
#[cfg(windows)]
use crate::engines::claude_code::lane::tests::{
    Base, NEWER, host, host_finding, locked, marked, soon, started,
};
#[cfg(windows)]
use crate::platform::Job;
use crate::runtime::account::Accounts;
use crate::runtime::connections::{ConnectionEvent, with_empty_catalog};
use crate::test_support::{self, Scratch};

pub(in crate::runtime) const READY: ClaudeCodeView = ClaudeCodeView::Ready { version: V };

#[tokio::test]
async fn a_claude_generation_change_after_the_picture_commit_rebuilds_without_the_picture() {
    use kumochi_protocol::message::HeldScreen;

    use crate::context::Screen;
    use crate::coordinator::Effect;
    use crate::engines::{Answer, SendGate};

    let scratch = Scratch::new("claude-generation-during-picture-authorization");
    let mut brain = test_support::brain(&scratch, "");
    let slug = ModelSlug::new("haiku").unwrap();
    let ready = Ready {
        connection: ConnectionTag(9),
        models: vec![ModelInfo {
            slug: slug.clone(),
            display_name: ModelName::new("Haiku").unwrap(),
            supported_efforts: EffortSet::new([Effort::Low]),
        }],
        images: Some(vec![slug]),
        trusted_draw: false,
    };
    let picture = Screen::Picture(
        crate::context::Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap(),
        None,
        crate::context::Geometry::FIXTURE,
    );
    let (coordinator, effects) =
        crate::coordinator::pictured_claude_run(Availability::Ready(ready), picture);
    *brain.coordinator = coordinator;
    let Some(Effect::StartEngine { request }) = effects.last() else {
        panic!("pictured request")
    };
    let SendKey::Build(key) = request.key else {
        panic!("build send")
    };
    assert!(brain.store.as_ref().unwrap().send(StoreOp::BeginTurn {
        thread: request.thread,
        title: None,
        app: None,
        run: key.run,
        text: "words".into(),
        written: true,
        screen: Some(HeldScreen::Attached),
        local_default: crate::config::DefaultIntent::Other(None),
        local: Err(kumochi_protocol::message::ErrorKey::LocalOff.into()),
        audience: crate::coordinator::Audience::Any,
        replaced: None,
        generation: None,
    }));
    brain.claude.asked = Some((key, brain.claude.generation));
    let gate = SendGate::new(
        request.key,
        Arc::clone(&brain.asks),
        brain.inputs_tx.clone(),
    );
    let transport = tokio::spawn(async move { gate.ask_held(Duration::from_secs(30)).await });
    let ack = timeout(Duration::from_secs(15), async {
        loop {
            let input = brain.inputs.recv().await.unwrap();
            if matches!(input, Input::ScreenGrantStored { result: Ok(()), .. }) {
                break input;
            }
            brain.offline(input);
        }
    })
    .await
    .expect("the writer committed before the launch changed");
    brain.claude.generation += 1;
    let rebuilt = brain
        .handle(ack)
        .expect("the exact authorization is still owed");
    assert!(rebuilt.contains(&Effect::Rebuild(request.key)));
    assert!(rebuilt.contains(&Effect::Store(StoreOp::CantSeeScreen { run: key.run })));
    assert!(rebuilt.iter().any(|effect| matches!(effect, Effect::Store(StoreOp::BuildContext(build)) if build.key.run == key.run)));
    assert!(
        !rebuilt
            .iter()
            .any(|effect| matches!(effect, Effect::Grant(_)))
    );
    assert_eq!(brain.coordinator.current_run(), Some(key.run));
    brain.apply(rebuilt, None).unwrap();
    assert!(matches!(transport.await.unwrap(), Answer::Rebuild));
    brain.close().await;
}

/// Runs the lane's results through the connection until no job is out.
#[cfg(windows)]
async fn settle(claude: &mut Claude) {
    timeout(Duration::from_secs(30), async {
        while claude.out.is_some() {
            let wake = claude.next().await;
            claude.wake(wake);
        }
    })
    .await
    .expect("discovery settles");
}

/// What discovery shows for the fake in `mode` under `sign_in`.
#[cfg(windows)]
async fn found(name: &str, mode: &str, sign_in: SignInStore) -> ClaudeCodeView {
    let base = Base::new(name);
    let (host, _switches) = host(&base, mode);
    let mut claude = Claude::start(Lane::start(host).expect("lane"), sign_in);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    claude.view()
}

#[cfg(windows)]
#[tokio::test]
async fn a_found_install_shows_by_its_sign_in_and_the_store() {
    assert_eq!(
        found("view-undecided", "out", SignInStore::Undecided).await,
        ClaudeCodeView::Unsupported(Unsupported::SignInStore)
    );
    assert_eq!(
        found("view-shipped", "out", SIGN_IN).await,
        ClaudeCodeView::SignedOut { version: V }
    );
    assert_eq!(found("view-in", "in", SIGN_IN).await, READY);
}

#[test]
fn warming_without_a_lane_refuses() {
    let mut claude = Claude {
        view: READY,
        ..Claude::default()
    };
    let snapshot = claude
        .snapshot(ThreadId(1), "claude-test".to_owned(), None, Offer::Nothing)
        .expect("ready view");
    assert_eq!(
        claude.warm(snapshot),
        Err(LaunchRefused::NotReady),
        "a ready view does not supply a native lane"
    );
    assert!(claude.warm.is_none(), "no attempt was cached");
}

#[test]
fn finding_without_a_lane_keeps_not_found() {
    let mut claude = Claude::default();
    claude.op(ConnectionOp::FindClaudeCode);
    assert_eq!(claude.view(), ClaudeCodeView::NotFound);
}

#[cfg(windows)]
#[tokio::test]
async fn finding_preserves_ready_and_blocks_connect_until_discovery_settles() {
    let base = Base::new("finding-view");
    let (host, _switches) = host(&base, "out");
    let mut claude = Claude::start(Lane::start(host).expect("lane"), SIGN_IN);
    assert_eq!(claude.view(), ClaudeCodeView::Finding);
    claude.op(ConnectionOp::ConnectClaudeCode);
    assert_eq!(claude.out, Some(Work::Version));
    claude.op(ConnectionOp::FindClaudeCode);
    let done = claude.next().await;
    assert!(!claude.wake(done));
    assert_eq!(claude.view(), ClaudeCodeView::Finding);
    let done = claude.next().await;
    assert!(claude.wake(done));
    assert_eq!(claude.view(), ClaudeCodeView::Finding);
    settle(&mut claude).await;
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    claude.op(ConnectionOp::FindClaudeCode);
    assert_eq!(claude.view(), ClaudeCodeView::Finding);
    settle(&mut claude).await;
    claude.view = READY;
    claude.op(ConnectionOp::FindClaudeCode);
    assert_eq!(claude.view(), READY);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert!(base.calls().iter().all(|call| call != "auth login"));
}

#[cfg(windows)]
#[tokio::test]
async fn finds_asked_for_while_one_runs_coalesce_into_one_more() {
    let base = Base::new("coalesce");
    let (host, _switches) = host(&base, "out");
    let mut claude = Claude::start(Lane::start(host).expect("lane"), SIGN_IN);
    claude.op(ConnectionOp::FindClaudeCode);
    claude.op(ConnectionOp::FindClaudeCode);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(
        base.calls(),
        [
            "--version",
            "auth status --json",
            "--version",
            "auth status --json"
        ]
    );
}

#[cfg(windows)]
#[tokio::test]
async fn under_the_undecided_gate_connect_has_no_effect() {
    let scratch = Scratch::new("claude-connect");
    let mut brain = test_support::brain(&scratch, "");
    let base = Base::new("connect");
    let finds = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&finds);
    let (host, _switches) = host_finding(
        &base,
        Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Err(FindError::NotFound)
        }),
    );
    let lane = Lane::start(host).expect("lane");
    brain.attach_claude(Claude::new(
        Some(lane),
        SignInStore::Undecided,
        ClaudeCodeView::NotFound,
    ));
    let before = brain.connections_frame();
    for op in [
        ConnectionOp::ConnectClaudeCode,
        ConnectionOp::CancelClaudeSignIn,
        ConnectionOp::DisconnectClaudeCode,
    ] {
        for _ in 0..2 {
            brain.claude_op(op, None).expect("no link");
        }
    }
    assert_eq!(brain.connections_frame(), before);
    brain
        .claude_op(ConnectionOp::FindClaudeCode, None)
        .expect("no link");
    settle(&mut brain.claude).await;
    assert!(brain.claude.close(soon()).await);
    assert_eq!(
        finds.load(Ordering::SeqCst),
        1,
        "only the Find ran: the lane is in order, so a job from Connect would have run first"
    );
    assert!(!base.owned().exists(), "no folder was made");
    assert!(!base.marker().exists(), "nothing was marked for deletion");
    assert_eq!(brain.connections_frame(), before);
}

#[cfg(windows)]
#[tokio::test]
async fn a_recorded_erase_cancels_queued_claude_login_before_quit() {
    use kumochi_protocol::message::EraseState;
    use tokio::sync::oneshot;

    use crate::coordinator::{Effect as CoreEffect, EraseKey};
    use crate::engines::claude_code::lane::tests::result_or_stop;
    use crate::erase::Models;

    let scratch = Scratch::trusted("erase-queued-claude-login");
    let mut brain = test_support::brain(&scratch, "");
    let base = Base::new("erase-queued-login");
    let (host, _switches) = host(&base, "out");
    brain.attach_claude(Claude::start(Lane::start(host).expect("lane"), SIGN_IN));
    settle(&mut brain.claude).await;
    assert_eq!(
        brain.claude.view(),
        ClaudeCodeView::SignedOut { version: V }
    );

    let wait = Duration::from_secs(10);
    let (paused, entered) = oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let leftover = base.owned().join("config").join("sessions").join("held");
    std::fs::create_dir_all(&leftover).expect("a leftover session");
    crate::platform::pause_after_check(
        leftover,
        Box::new(move || {
            paused.send(()).expect("the test is waiting for the worker");
            held.recv_timeout(wait)
                .expect("the test releases the worker");
        }),
    );
    let lane = brain.claude.lane.as_ref().expect("lane");
    assert!(
        lane.submit(brain.claude.generation, Work::Status),
        "the queued status will hold the worker at its sweep"
    );
    timeout(wait, entered)
        .await
        .expect("worker reached sweep")
        .unwrap();
    brain
        .claude_op(ConnectionOp::ConnectClaudeCode, None)
        .expect("no link");
    assert_eq!(brain.claude.view(), ClaudeCodeView::SigningIn);

    assert!(
        brain.account.fence_issuing(),
        "a queued login has no permit"
    );
    assert_eq!(
        brain.record_erase_by(
            EraseKey {
                epoch: 0,
                request: 1,
                models: Models::Remove,
            },
            crate::erase::mark_profile,
        ),
        [CoreEffect::Control(ControlToShell::ProfileErase {
            request: Some(1),
            state: EraseState::Restarting,
        })]
    );
    release.send(()).expect("the queue is held");
    let lane = brain.claude.lane.as_mut().expect("lane");
    assert!(
        timeout(wait, result_or_stop(lane))
            .await
            .expect("the lane should stop before Quit")
            .is_none(),
        "the queued login must never run"
    );
    assert_eq!(base.calls(), ["--version", "auth status --json"]);
    assert_eq!(brain.close().await.claude, crate::runtime::Stage::Confirmed);
}

/// Claude Code is reported when it's attached, before any shell connects, so a turn never meets
/// the coordinator's start placeholder: with no lane it reads not found at once.
#[test]
fn attaching_claude_code_reports_it_at_once() {
    let scratch = Scratch::new("claude-attach");
    let mut brain = test_support::brain(&scratch, "");
    brain.attach_claude(Claude::default());
    assert_eq!(
        brain.coordinator.claude_code(),
        &Availability::Unavailable(
            kumochi_protocol::message::UserError::new(
                ErrorKey::ClaudeCodeNotFound,
                Vec::new(),
                vec![kumochi_protocol::message::Action::OpenSettings],
            )
            .expect("one action")
        )
    );
}

/// A brain with a saved Anthropic key, so `CheckAnthropicKey` takes it to Ready.
pub(in crate::runtime) fn brain_with_a_saved_key(scratch: &Scratch) -> Brain {
    let store = FakeStore::default();
    let lock = scratch.db().with_file_name("key-test.lock");
    Vault::with_service(store.clone(), "key-test", &lock)
        .expect("seed vault")
        .save_anthropic_key(b"sk-ant-api-fake-saved-value")
        .expect("saved key");
    let worker = Worker::new(
        Box::new(move || Vault::with_service(store.clone(), "key-test", &lock)),
        Arc::new(FixedClock(0)),
    );
    let accounts = with_empty_catalog(
        Accounts::spawn_unconfigured(worker, test_support::net()).expect("account worker"),
    );
    test_support::brain_with(scratch, "", accounts)
}

/// Takes the key to Ready through A1's own events, and returns the frames its last one sent.
async fn key_ready(brain: &mut Brain) -> Vec<ControlToShell> {
    brain
        .account
        .connection_event(ConnectionEvent::Op(ConnectionOp::CheckAnthropicKey));
    timeout(Duration::from_secs(10), async {
        loop {
            let event = brain.account.next().await;
            let frames = brain.account.handle(event);
            if brain.account.connections.anthropic() == KeyView::Ready {
                return frames;
            }
        }
    })
    .await
    .expect("the key checks out")
}

/// Claude Code with a Status out under generation 1, which `release` answers signed in.
fn status_out() -> Claude {
    let mut claude = Claude::new(None, SignInStore::FileWithDacl, ClaudeCodeView::NotFound);
    claude.generation = 1;
    claude.out = Some(Work::Status);
    claude
}

fn release(brain: &mut Brain) {
    let done = Done {
        generation: 1,
        result: Ok(Outcome::Status {
            version: V,
            signed_in: true,
        }),
    };
    brain.claude_done(Wake::Lane(done), None).expect("no link");
}

#[tokio::test]
async fn a_folder_refused_on_recheck_keeps_the_provider_error_for_the_turn() {
    recheck_keeps_the_provider_error(Failure::Folders, ClaudeCodeView::FolderUnavailable).await;
}

/// A sign-in Kumochi can't find said only that Claude Code didn't start correctly.
#[tokio::test]
async fn a_sign_in_kumochi_cant_find_on_recheck_says_so() {
    let view = ClaudeCodeView::Unsupported(Unsupported::SignInStore);
    recheck_keeps_the_provider_error(Failure::SignInStore, view).await;
}

#[tokio::test]
async fn a_changed_install_on_recheck_does_not_claim_sign_out_or_hide_the_provider_error() {
    recheck_keeps_the_provider_error(Failure::Changed, ClaudeCodeView::Failed).await;
}

async fn recheck_keeps_the_provider_error(refusal: Failure, expected: ClaudeCodeView) {
    use crate::coordinator::Effect;
    use crate::store::{Failure as RunFailure, RunEnd};
    use kumochi_protocol::message::{HistoryFailure, HistoryFailureCause};

    let scratch = Scratch::new("claude-recheck-folder");
    let mut brain = test_support::brain(&scratch, "");
    let (coordinator, key) = crate::coordinator::Coordinator::sent_claude_turn();
    *brain.coordinator = coordinator;
    brain.claude = status_out();
    brain.claude.view = READY;
    brain
        .claude_done(Wake::Note(Note::ProviderObserved(key)), None)
        .unwrap();
    let (signed_out, mut answer) = oneshot::channel();
    brain.claude.recheck = Some(StatusRecheck {
        key: SendKey::Build(key),
        guard: Recheck {
            control: brain
                .coordinator
                .claude_recheck_control(SendKey::Build(key))
                .unwrap(),
            clock: Clock::default(),
        },
        signed_out,
    });
    brain
        .claude_done(
            Wake::Lane(Done {
                generation: 1,
                result: Err(refusal),
            }),
            None,
        )
        .unwrap();
    assert_eq!(brain.claude.view(), expected);
    assert_eq!(answer.try_recv(), Err(oneshot::error::TryRecvError::Closed));
    assert_eq!(brain.coordinator.current_run(), Some(key.run));
    let effects = brain
        .handle(Input::Engine {
            key,
            event: TurnEvent::Finished(Finish::Failed(EngineFailure::ClaudeProvider(
                ErrorKey::ClaudeCodeBilling,
            ))),
        })
        .unwrap();
    assert!(effects.iter().any(|effect| matches!(effect,
        Effect::Store(StoreOp::EndRun {
            run, end: RunEnd::Failed(RunFailure::Connection(HistoryFailure {
                cause: HistoryFailureCause::ClaudeCodeBilling, ..
            })), ..
        }) if *run == key.run
    )));
    assert!(effects.iter().any(|effect| matches!(effect,
        Effect::Control(ControlToShell::RunState { run, error: Some(error), .. })
            if *run == key.run && error.key() == ErrorKey::ClaudeCodeBilling
    )));
    brain.handle(Input::RunStored { run: key.run }).unwrap();
    brain.close().await;
}

/// With no vault to hold, the parent-bound host starts no lane and says Claude Code is
/// unavailable: not "not found", which nothing looked for, and not "in use" by another session.
#[tokio::test]
async fn a_parent_bound_host_without_a_vault_is_unavailable_and_starts_no_lane() {
    let scratch = Scratch::new("claude-history-only");
    let mut brain = test_support::brain(&scratch, "");
    brain.attach_parent_claude(None, Budget::default());
    assert!(brain.claude.lane.is_none());
    assert_eq!(brain.claude.view(), ClaudeCodeView::Unavailable);
    brain.claude.op(ConnectionOp::FindClaudeCode);
    assert_eq!(brain.claude.view(), ClaudeCodeView::Unavailable);
    brain.close().await;
}

#[test]
#[cfg(target_os = "macos")]
fn an_updated_install_gets_one_new_discovery_not_a_replayed_question() {
    use crate::engines::claude_code::lane::macos_tests::host;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let scratch = Scratch::trusted("claude-update");
    crate::platform::owner_only_dir(scratch.dir()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let mut host = host(&scratch, &runtime);
    let finds = Arc::new(AtomicUsize::new(0));
    let found = Arc::clone(&finds);
    host.find = Box::new(move || {
        found.fetch_add(1, Ordering::Relaxed);
        Err(FindError::Untrusted)
    });
    let mut claude = status_out();
    claude.lane = Some(Lane::start(host).unwrap());
    claude.view = READY;
    claude.out = None;
    let question = || supervisor::tests::question(MAX_LAUNCH);
    let (start, launch) = supervisor::admit(question()).unwrap();
    claude.launches.push(Held {
        thread: ThreadId(1),
        id: launch.id(),
        control: start.control(),
        generation: 1,
        due: true,
        replaced: false,
        bound: false,
    });
    assert!(claude.ended(launch.id(), launch::Outcome::Changed));
    assert_eq!(claude.view(), ClaudeCodeView::Finding);
    assert_eq!(claude.out, Some(Work::Version));
    assert!(matches!(
        claude.launch(question()),
        Err(LaunchRefused::NotReady)
    ));
    assert!(
        matches!(claude.availability(), Availability::Unavailable(reason)
        if reason.key() == ErrorKey::ClaudeCodeFailed && reason.actions() == [Action::Retry])
    );
    assert!(!claude.ended(launch.id(), launch::Outcome::Changed));
    runtime.block_on(async {
        let by = tokio::time::Instant::now() + Duration::from_secs(5);
        let wake = tokio::time::timeout_at(by, claude.next()).await.unwrap();
        assert!(claude.wake(wake));
        assert_eq!(claude.view(), ClaudeCodeView::Failed);
        assert_eq!(claude.out, None);
        assert!(claude.close(by).await);
    });
    assert_eq!(finds.load(Ordering::Relaxed), 1);
}

#[test]
#[cfg(target_os = "macos")]
fn a_cancel_defers_cleanup_across_a_refused_check_until_status_can_decide() {
    use crate::engines::claude_code::lane::macos_tests::host;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    for refusal in [
        Failure::Changed,
        Failure::Find(FindError::Untrusted),
        Failure::Busy,
        Failure::Refused,
    ] {
        for signed_in in [false, true] {
            let scratch = Scratch::trusted("claude-cancel-deferred");
            crate::platform::owner_only_dir(scratch.dir()).unwrap();
            let mut host = host(&scratch, &runtime);
            host.find = Box::new(|| Err(FindError::Untrusted));
            let mut claude = status_out();
            claude.lane = Some(Lane::start(host).unwrap());
            claude.view = ClaudeCodeView::SigningIn;
            claude.out = Some(Work::Login);
            claude.op(ConnectionOp::CancelClaudeSignIn);
            let deliver = |claude: &mut Claude, result| {
                claude.done(Done {
                    generation: claude.generation,
                    result,
                });
            };
            for error in [Failure::Changed, refusal] {
                assert_eq!(claude.out, Some(Work::Version));
                runtime.block_on(async {
                    assert!(matches!(
                        timeout(Duration::from_secs(5), claude.next())
                            .await
                            .unwrap(),
                        Wake::Lane(_)
                    ));
                });
                deliver(&mut claude, Err(error));
            }
            assert_eq!(
                claude.out, None,
                "no deletion or further automatic check after {refusal:?}"
            );
            claude.op(ConnectionOp::FindClaudeCode);
            deliver(&mut claude, Ok(Outcome::Version(V)));
            assert_eq!(claude.out, Some(Work::Status));
            deliver(
                &mut claude,
                Ok(Outcome::Status {
                    version: V,
                    signed_in,
                }),
            );
            if signed_in {
                assert_eq!(claude.view(), READY);
                assert_eq!(claude.out, None);
            } else {
                assert_eq!(claude.out, Some(Work::Disconnect), "{refusal:?}");
                assert_eq!(claude.view(), ClaudeCodeView::CleanupPending);
            }
            runtime.block_on(async {
                assert!(
                    claude
                        .close(tokio::time::Instant::now() + Duration::from_secs(5))
                        .await
                );
            });
        }
    }
}

#[test]
#[cfg(target_os = "macos")]
fn a_new_sign_in_cannot_inherit_an_old_cancels_cleanup_on_a_failed_status() {
    use crate::engines::claude_code::lane::macos_tests::host;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let scratch = Scratch::trusted("claude-cancel-new-login");
    crate::platform::owner_only_dir(scratch.dir()).unwrap();
    let mut host = host(&scratch, &runtime);
    host.find = Box::new(|| Err(FindError::Untrusted));
    let mut claude = status_out();
    claude.lane = Some(Lane::start(host).unwrap());
    claude.view = ClaudeCodeView::SigningIn;
    claude.out = Some(Work::Login);
    claude.op(ConnectionOp::CancelClaudeSignIn);
    runtime.block_on(async {
        let wake = timeout(Duration::from_secs(5), claude.next())
            .await
            .unwrap();
        claude.wake(wake);
    });
    assert_eq!(claude.view(), ClaudeCodeView::Failed);
    assert!(claude.cancelled);
    // Model a future path back to SignedOut without settling the refused check first.
    claude.view = ClaudeCodeView::SignedOut { version: V };
    claude.op(ConnectionOp::ConnectClaudeCode);
    assert_eq!(claude.out, Some(Work::Login));
    let generation = claude.generation;
    claude.done(Done {
        generation,
        result: Ok(Outcome::LoginEnded),
    });
    assert_eq!(claude.out, Some(Work::Status));
    claude.done(Done {
        generation,
        result: Err(Failure::Deadline),
    });
    assert_eq!(claude.out, None, "the new sign-in must not be deleted");
    assert_eq!(claude.view(), ClaudeCodeView::Failed);
    runtime.block_on(async {
        assert!(
            claude
                .close(tokio::time::Instant::now() + Duration::from_secs(5))
                .await
        );
    });
}

/// A connection found signed out on a lane that finds nothing, and what keeps the lane alive.
/// Each test answers for the lane itself and queues no more jobs than the lane holds.
#[cfg(target_os = "macos")]
fn signed_out_on_a_lane(name: &str) -> (tokio::runtime::Runtime, Scratch, Claude) {
    use crate::engines::claude_code::lane::macos_tests::host;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let scratch = Scratch::trusted(name);
    crate::platform::owner_only_dir(scratch.dir()).unwrap();
    let mut host = host(&scratch, &runtime);
    host.find = Box::new(|| Err(FindError::NotFound));
    let mut claude = status_out();
    claude.lane = Some(Lane::start(host).unwrap());
    claude.out = None;
    claude.view = ClaudeCodeView::SignedOut { version: V };
    (runtime, scratch, claude)
}

#[cfg(target_os = "macos")]
fn answer(claude: &mut Claude, result: Result<Outcome, Failure>) {
    let generation = claude.generation;
    claude.done(Done { generation, result });
}

#[cfg(target_os = "macos")]
const STATUS_OUT: Result<Outcome, Failure> = Ok(Outcome::Status {
    version: V,
    signed_in: false,
});

/// The Status that follows a sign-in's own end says it didn't finish, Connect is offered again
/// from there, and the next look says plainly signed out.
#[test]
#[cfg(target_os = "macos")]
fn a_sign_in_that_ends_signed_out_says_it_didnt_finish_until_the_next_look() {
    let (runtime, _scratch, mut claude) = signed_out_on_a_lane("claude-sign-in-unfinished");
    claude.view = ClaudeCodeView::SigningIn;
    claude.out = Some(Work::Login);
    answer(&mut claude, Ok(Outcome::LoginEnded));
    assert_eq!(claude.out, Some(Work::Status));
    answer(&mut claude, STATUS_OUT);
    let unfinished = ClaudeCodeView::SignInUnfinished { version: V };
    assert_eq!(claude.view(), unfinished);
    assert_eq!(claude.reason().key(), ErrorKey::ClaudeCodeSignedOut);

    claude.op(ConnectionOp::FindClaudeCode);
    assert_eq!(claude.out, Some(Work::Version));
    answer(&mut claude, Ok(Outcome::Version(V)));
    answer(&mut claude, STATUS_OUT);
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });

    claude.view = unfinished;
    claude.op(ConnectionOp::ConnectClaudeCode);
    assert_eq!(claude.out, Some(Work::Login));
    assert_eq!(claude.view(), ClaudeCodeView::SigningIn);
    runtime.block_on(async {
        assert!(
            claude
                .close(tokio::time::Instant::now() + Duration::from_secs(5))
                .await
        );
    });
}

/// A Disconnect pressed while the sign-in's own Status is out starts a new generation, and the
/// Status its find asks for owes no such line.
#[test]
#[cfg(target_os = "macos")]
fn a_status_a_newer_generation_asked_for_doesnt_say_the_sign_in_didnt_finish() {
    let (runtime, _scratch, mut claude) = signed_out_on_a_lane("claude-sign-in-superseded");
    claude.view = ClaudeCodeView::SigningIn;
    claude.out = Some(Work::Status);
    claude.sign_in_ended = true;
    claude.op(ConnectionOp::DisconnectClaudeCode);
    assert_eq!(claude.out, Some(Work::Disconnect));
    answer(&mut claude, Ok(Outcome::Removed));
    assert_eq!(claude.out, Some(Work::Version));
    answer(&mut claude, Ok(Outcome::Version(V)));
    answer(&mut claude, STATUS_OUT);
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    runtime.block_on(async {
        assert!(
            claude
                .close(tokio::time::Instant::now() + Duration::from_secs(5))
                .await
        );
    });
}

/// A failed question's check asks for a Status under the same generation, so a sign-in that
/// finished must leave nothing set: a session that ends later never says "didn't finish".
#[test]
#[cfg(target_os = "macos")]
fn a_sign_in_that_finished_leaves_nothing_for_a_later_status_to_say() {
    let (runtime, _scratch, mut claude) = signed_out_on_a_lane("claude-sign-in-finished");
    claude.view = ClaudeCodeView::SigningIn;
    claude.out = Some(Work::Login);
    answer(&mut claude, Ok(Outcome::LoginEnded));
    assert!(claude.sign_in_ended);
    let signed_in = Outcome::Status {
        version: V,
        signed_in: true,
    };
    answer(&mut claude, Ok(signed_in));
    assert_eq!(claude.view(), ClaudeCodeView::Ready { version: V });
    assert!(!claude.sign_in_ended);
    runtime.block_on(async {
        assert!(
            claude
                .close(tokio::time::Instant::now() + Duration::from_secs(5))
                .await
        );
    });
}

#[test]
#[cfg(target_os = "macos")]
fn a_full_lane_defers_the_replacement_status_without_repeating_version_or_losing_retry() {
    use crate::engines::claude_code::lane::{LANE_QUEUE, macos_tests::host};
    use std::sync::mpsc;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let scratch = Scratch::trusted("claude-replacement-full");
    crate::platform::owner_only_dir(scratch.dir()).unwrap();
    let mut host = host(&scratch, &runtime);
    let (entered, waiting) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let wait = Duration::from_secs(5);
    host.find = Box::new(move || {
        entered.send(()).unwrap();
        blocked.recv_timeout(wait).unwrap();
        Err(FindError::NotFound)
    });
    let lane = Lane::start(host).unwrap();
    assert!(lane.submit(0, Work::Version));
    waiting.recv_timeout(wait).unwrap();
    lane.fence(1);
    for _ in 0..LANE_QUEUE {
        assert!(lane.submit(0, Work::Version));
    }
    let mut claude = status_out();
    claude.lane = Some(lane);
    claude.out = Some(Work::Version);
    claude.rediscovering = true;
    claude.done(Done {
        generation: 1,
        result: Ok(Outcome::Version(V)),
    });
    assert_eq!(claude.view(), ClaudeCodeView::Busy);
    release.send(()).unwrap();
    runtime.block_on(async {
        timeout(wait, async {
            while claude.out.is_none() {
                let wake = claude.next().await;
                claude.wake(wake);
            }
        })
        .await
        .unwrap();
        assert_eq!(claude.out, Some(Work::Status));
        assert!(
            matches!(claude.availability(), Availability::Unavailable(reason)
            if reason.actions() == [Action::Retry])
        );
        assert!(claude.close(tokio::time::Instant::now() + wait).await);
    });
}

#[test]
#[cfg(target_os = "macos")]
fn a_pin_change_in_the_replacement_check_cannot_start_a_loop() {
    use crate::engines::claude_code::lane::macos_tests::host;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    for (first, result, expected) in [
        (Work::Login, Err(Failure::Changed), ClaudeCodeView::Failed),
        (Work::Version, Err(Failure::Changed), ClaudeCodeView::Failed),
        (Work::Status, Err(Failure::Changed), ClaudeCodeView::Failed),
        (
            Work::Status,
            Ok(Outcome::Status {
                version: V,
                signed_in: true,
            }),
            READY,
        ),
    ] {
        let scratch = Scratch::trusted("claude-update-again");
        crate::platform::owner_only_dir(scratch.dir()).unwrap();
        let mut host = host(&scratch, &runtime);
        host.find = Box::new(|| Err(FindError::NotFound));
        let mut claude = status_out();
        claude.lane = Some(Lane::start(host).unwrap());
        claude.out = Some(first);
        claude.done(Done {
            generation: 1,
            result: Err(Failure::Changed),
        });
        assert_eq!(claude.out, Some(Work::Version));
        assert_eq!(claude.view(), ClaudeCodeView::Finding);
        claude.done(Done {
            generation: 2,
            result: Ok(Outcome::Version(V)),
        });
        assert_eq!(claude.out, Some(Work::Status));
        claude.done(Done {
            generation: 2,
            result,
        });
        assert_eq!(claude.out, None);
        assert_eq!(claude.view(), expected);
        runtime.block_on(async {
            assert!(
                claude
                    .close(tokio::time::Instant::now() + Duration::from_secs(5))
                    .await
            );
        });
    }
}

#[cfg(windows)]
#[tokio::test]
async fn a_changed_pin_checks_the_replacement_once_and_recovers_without_a_click() {
    let base = Base::new("claude-replacement");
    let (host, _switches) = host(&base, "in");
    let mut claude = status_out();
    claude.lane = Some(Lane::start(host).unwrap());
    claude.done(Done {
        generation: 1,
        result: Err(Failure::Changed),
    });
    settle(&mut claude).await;
    assert_eq!(claude.view(), READY);
    assert_eq!(base.calls(), ["--version", "auth status --json"]);
    assert!(claude.close(soon()).await);
}

#[test]
fn only_a_current_changed_install_withdraws_ready_and_offers_settings() {
    for generation in [0, 1] {
        let mut claude = status_out();
        claude.done(Done {
            generation: 1,
            result: Ok(Outcome::Status {
                version: V,
                signed_in: true,
            }),
        });
        let (start, launch) = supervisor::admit(supervisor::tests::question(MAX_LAUNCH)).unwrap();
        claude.launches.push(Held {
            thread: ThreadId(1),
            id: launch.id(),
            control: start.control(),
            generation,
            due: true,
            replaced: false,
            bound: false,
        });
        assert_eq!(
            claude.wake(Wake::Note(Note::Ended {
                id: launch.id(),
                outcome: launch::Outcome::Changed,
            })),
            generation == 1
        );
        if generation == 1 {
            assert_eq!(claude.view(), ClaudeCodeView::Failed);
            assert_eq!(claude.reason(), open_settings(ErrorKey::ClaudeCodeFailed));
        } else {
            assert_eq!(claude.view(), READY);
        }
    }
}

#[test]
fn a_superseded_launch_cannot_replace_a_new_finds_ready_view() {
    let scratch = Scratch::new("claude-old-folder-report");
    let mut brain = test_support::brain(&scratch, "");
    brain.claude = status_out();
    let (start, launch) = supervisor::admit(supervisor::tests::question(MAX_LAUNCH)).unwrap();
    brain.claude.launches.push(Held {
        thread: ThreadId(1),
        id: launch.id(),
        control: start.control(),
        generation: 0,
        due: true,
        replaced: false,
        bound: false,
    });
    release(&mut brain);
    assert_eq!(brain.claude.view(), READY);
    assert!(!brain.claude.wake(Wake::Note(Note::Ended {
        id: launch.id(),
        outcome: launch::Outcome::Folders,
    })));
    assert_eq!(brain.claude.view(), READY);
}

const BOTH_READY: ControlToShell = ControlToShell::Connections(ConnectionsView {
    anthropic: KeyView::Ready,
    anthropic_revision: Some(1),
    claude_code: READY,
});

#[tokio::test]
async fn claudes_frame_carries_the_key_that_moved_while_its_status_was_out() {
    let scratch = Scratch::new("claude-compose-key-first");
    let mut brain = brain_with_a_saved_key(&scratch);
    brain.attach_claude(status_out());
    key_ready(&mut brain).await;
    release(&mut brain);
    assert_eq!(brain.connections_frame(), BOTH_READY);
}

#[tokio::test]
async fn the_keys_frame_carries_claude_codes_view() {
    let scratch = Scratch::new("claude-compose-claude-first");
    let mut brain = brain_with_a_saved_key(&scratch);
    brain.attach_claude(status_out());
    release(&mut brain);
    let frames = key_ready(&mut brain).await;
    let sent: Vec<ControlToShell> = frames.iter().map(|frame| brain.composed(frame)).collect();
    assert_eq!(sent, [BOTH_READY]);
}

/// A connection that may sign in, on the fake in `mode`, found signed out.
#[cfg(windows)]
async fn signed_out(base: &Base, mode: &str) -> Claude {
    let (host, _switches) = host(base, mode);
    let mut claude = Claude::start(Lane::start(host).expect("lane"), SignInStore::FileWithDacl);
    settle(&mut claude).await;
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    claude
}

#[cfg(windows)]
const FOUND: [&str; 2] = ["--version", "auth status --json"];

#[cfg(windows)]
#[tokio::test]
async fn copied_claude_disconnect_is_local_only() {
    let source = Base::new("claude-source");
    let mut claude = signed_out(&source, "out").await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    settle(&mut claude).await;
    assert_eq!(claude.view(), READY);
    assert!(claude.close(soon()).await);
    let credential = source.owned().join("config").join(".credentials.json");

    let copy = Base::new("claude-copied");
    let config = copy.owned().join("config");
    {
        let _base = crate::platform::hold_chain(copy.0.path()).unwrap();
        let _root = crate::platform::owner_only_dir(&copy.owned()).unwrap();
        let _config = crate::platform::owner_only_dir(&config).unwrap();
        std::fs::copy(&credential, config.join(".credentials.json")).unwrap();
    }
    let (host, _) = host(&copy, "out");
    let mut claude = Claude::start(Lane::start(host).unwrap(), SignInStore::FileWithDacl);
    settle(&mut claude).await;
    assert_eq!(claude.view(), READY);
    claude.op(ConnectionOp::DisconnectClaudeCode);
    settle(&mut claude).await;
    assert!(!config.join(".credentials.json").exists());
    assert_eq!(
        copy.calls(),
        [FOUND[0], FOUND[1], FOUND[0], FOUND[1]],
        "the copy never calls the provider logout"
    );
    assert!(credential.exists());
    assert!(claude.close(soon()).await);
}

/// A refused deletion marker keeps cleanup pending even after an earlier Disconnect.
#[cfg(windows)]
#[tokio::test]
async fn a_disconnect_with_an_invalid_deletion_marker_stays_pending() {
    let base = Base::new("erase-deletion-fails");
    let mut claude = signed_out(&base, "out").await;
    claude.op(ConnectionOp::DisconnectClaudeCode);
    settle(&mut claude).await;
    std::fs::create_dir(base.marker()).expect("a folder where the marker goes");
    claude.op(ConnectionOp::DisconnectClaudeCode);
    settle(&mut claude).await;
    assert_eq!(claude.view(), ClaudeCodeView::CleanupPending);
    assert!(claude.close(soon()).await);
}

/// Disconnect deletes an Anthropic profile held in Kumochi's pinned store.
#[cfg(windows)]
#[tokio::test]
async fn disconnect_removes_a_profile_only_sign_in() {
    let base = Base::new("erase-profile-sign-in");
    let mut claude = signed_out(&base, "profile").await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    settle(&mut claude).await;
    assert_eq!(claude.view(), READY);
    let store = base.owned().join("appdata").join("Anthropic");
    assert!(store.join("credentials").join("default.json").exists());
    assert!(
        !base
            .owned()
            .join("config")
            .join(".credentials.json")
            .exists()
    );
    claude.op(ConnectionOp::DisconnectClaudeCode);
    settle(&mut claude).await;
    assert!(!store.exists());
    assert!(claude.close(soon()).await);
}

/// Disconnect also removes a sign-in Claude Code kept only in the pinned `.claude.json`.
#[cfg(windows)]
#[tokio::test]
async fn disconnect_removes_the_owned_claude_json() {
    let base = Base::new("erase-hidden-sign-in");
    let mut claude = signed_out(&base, "hidden").await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    settle(&mut claude).await;
    assert_eq!(claude.view(), READY);
    let sign_in = base.owned().join("config/.claude.json");
    assert!(sign_in.exists());
    claude.op(ConnectionOp::DisconnectClaudeCode);
    settle(&mut claude).await;
    assert!(!sign_in.exists());
    assert!(claude.close(soon()).await);
}

/// Disconnect does not end a sign-in outside the local folder. The fake always reports signed in.
#[cfg(windows)]
#[tokio::test]
async fn disconnect_does_not_end_an_external_sign_in() {
    let base = Base::new("erase-found-sign-in");
    let (host, _switches) = host(&base, "in");
    let mut claude = Claude::start(Lane::start(host).expect("lane"), SignInStore::FileWithDacl);
    settle(&mut claude).await;
    assert_eq!(claude.view(), READY);
    claude.op(ConnectionOp::DisconnectClaudeCode);
    settle(&mut claude).await;
    assert_eq!(claude.view(), READY);
    assert_eq!(base.calls(), [FOUND[0], FOUND[1], FOUND[0], FOUND[1]]);
    assert!(claude.close(soon()).await);
}

/// Disconnect removes a copied profile store even if this profile never asked to sign in.
#[cfg(windows)]
#[tokio::test]
async fn disconnect_removes_a_copied_profile_store() {
    let base = Base::new("erase-copied-profile-store");
    {
        let _base = crate::platform::hold_chain(base.0.path()).unwrap();
        let _root = crate::platform::owner_only_dir(&base.owned()).unwrap();
        let _appdata = crate::platform::owner_only_dir(&base.owned().join("appdata")).unwrap();
    }
    let credentials = base
        .owned()
        .join("appdata")
        .join("Anthropic")
        .join("credentials");
    std::fs::create_dir_all(&credentials).expect("a copied profile store");
    let mut claude = signed_out(&base, "out").await;
    claude.op(ConnectionOp::DisconnectClaudeCode);
    settle(&mut claude).await;
    assert!(!credentials.exists());
    assert!(claude.close(soon()).await);
}

/// A user can sign in again after a local Disconnect.
#[cfg(windows)]
#[tokio::test]
async fn a_sign_in_after_disconnect_is_ready() {
    let base = Base::new("sign-in-after-disconnect");
    let mut claude = signed_out(&base, "out").await;
    claude.op(ConnectionOp::DisconnectClaudeCode);
    settle(&mut claude).await;
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    claude.op(ConnectionOp::ConnectClaudeCode);
    settle(&mut claude).await;
    assert_eq!(claude.view(), READY);
    assert!(claude.close(soon()).await);
}

#[cfg(windows)]
#[tokio::test]
async fn connect_signs_in_once_however_often_it_is_asked() {
    let base = Base::new("connect-once");
    let mut claude = signed_out(&base, "out").await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    assert_eq!(claude.view(), ClaudeCodeView::SigningIn);
    claude.op(ConnectionOp::ConnectClaudeCode);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(claude.view(), READY);
    assert_eq!(base.calls(), [FOUND[0], FOUND[1], "auth login", FOUND[1]]);
}

#[cfg(windows)]
#[tokio::test]
async fn cancel_ends_the_sign_in_and_shows_it_signed_out() {
    let base = Base::new("cancel");
    let mut claude = signed_out(&base, "loginhang").await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    started(&base, "auth login").await;
    let asked = Instant::now();
    claude.op(ConnectionOp::CancelClaudeSignIn);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert!(
        asked.elapsed() < Duration::from_secs(10),
        "not the fake's 60 s"
    );
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    assert_eq!(
        base.calls(),
        [
            FOUND[0],
            FOUND[1],
            "auth login",
            FOUND[0],
            FOUND[1],
            FOUND[0],
            FOUND[1]
        ],
        "the Status, then the find after the folder's removal"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn disconnect_while_signing_in_drops_the_sign_in_and_cleans_up_once() {
    let base = Base::new("disconnect-signing-in");
    let mut claude = signed_out(&base, "loginhang").await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    started(&base, "auth login").await;
    claude.op(ConnectionOp::DisconnectClaudeCode);
    claude.op(ConnectionOp::DisconnectClaudeCode);
    assert_eq!(claude.view(), ClaudeCodeView::CleanupPending);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    assert_eq!(
        base.calls(),
        [FOUND[0], FOUND[1], "auth login", FOUND[0], FOUND[1]]
    );
    assert!(!base.marker().exists());
}

#[cfg(windows)]
#[tokio::test]
async fn a_status_from_before_a_disconnect_cant_show_it_ready() {
    let base = Base::new("stale-after-disconnect");
    let (host, _switches) = host(&base, "in");
    let mut claude = Claude::start(Lane::start(host).expect("lane"), SignInStore::FileWithDacl);
    settle(&mut claude).await;
    assert_eq!(claude.view(), READY);
    let before = claude.generation;
    claude.op(ConnectionOp::DisconnectClaudeCode);
    let late = Done {
        generation: before,
        result: Ok(Outcome::Status {
            version: V,
            signed_in: true,
        }),
    };
    assert_eq!(
        claude.done(late),
        (false, None),
        "dropped by its generation"
    );
    assert_eq!(claude.view(), ClaudeCodeView::CleanupPending);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
}

#[cfg(windows)]
#[tokio::test]
async fn while_cleanup_is_pending_find_and_connect_start_nothing() {
    let base = Base::new("cleanup-pending");
    let mut claude = signed_out(&base, "out").await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    settle(&mut claude).await;
    assert_eq!(claude.view(), READY);
    let busy = base.owned().join("config").join("busy.json");
    std::fs::write(&busy, b"{}").expect("a file Claude Code keeps open");
    let held = locked(&busy);
    claude.op(ConnectionOp::DisconnectClaudeCode);
    settle(&mut claude).await;
    assert_eq!(claude.view(), ClaudeCodeView::CleanupPending);
    let calls = base.calls();
    for op in [
        ConnectionOp::FindClaudeCode,
        ConnectionOp::ConnectClaudeCode,
        ConnectionOp::DisconnectClaudeCode,
    ] {
        claude.op(op);
        settle(&mut claude).await;
        assert_eq!(claude.view(), ClaudeCodeView::CleanupPending, "{op:?}");
    }
    assert_eq!(base.calls(), calls, "nothing started");
    assert!(base.marker().exists());
    drop(held);
    claude.op(ConnectionOp::FindClaudeCode);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(
        claude.view(),
        ClaudeCodeView::SignedOut { version: V },
        "the sign-in went with the folder"
    );
    assert_eq!(
        base.calls()
            .iter()
            .filter(|call| *call == "auth logout")
            .count(),
        0
    );
    assert!(!base.marker().exists());
}

#[cfg(windows)]
#[tokio::test]
async fn with_the_off_switch_only_a_marked_deletion_runs() {
    let base = Base::new("off-cleans");
    let left = marked(&base);
    let (host, _switches) = host(&base, "in");
    let mut claude = Claude::turned_off(Some(Lane::start(host).expect("lane")));
    settle(&mut claude).await;
    claude.op(ConnectionOp::FindClaudeCode);
    claude.op(ConnectionOp::ConnectClaudeCode);
    claude.op(ConnectionOp::DisconnectClaudeCode);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(claude.view(), ClaudeCodeView::TurnedOff);
    assert!(!left.exists());
    assert!(!base.marker().exists());
    assert_eq!(base.calls(), Vec::<String>::new());
}

#[cfg(windows)]
#[tokio::test]
async fn another_kumochi_holding_claude_code_shows_it_in_use() {
    let base = Base::new("in-use");
    let (host, switches) = host(&base, "in");
    switches.vault_held.store(false, Ordering::SeqCst);
    let mut claude = Claude::start(Lane::start(host).expect("lane"), SIGN_IN);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(claude.view(), ClaudeCodeView::InUse);
    assert_eq!(base.calls(), Vec::<String>::new());
}

/// Held by a test while its lane's worker must wait to end a call's processes.
#[cfg(windows)]
static ENDING: Mutex<()> = Mutex::new(());

#[cfg(windows)]
fn end_once_let_go(job: &Job) -> io::Result<()> {
    drop(ENDING.lock().unwrap_or_else(PoisonError::into_inner));
    Job::terminate(job)
}

#[cfg(windows)]
#[tokio::test]
async fn cancel_pressed_past_the_queue_then_disconnect_still_signs_out_and_cleans_up() {
    let base = Base::new("cancel-burst");
    let (mut host, _switches) = host(&base, "loginhang");
    host.terminate = end_once_let_go;
    let mut claude = Claude::start(Lane::start(host).expect("lane"), SignInStore::FileWithDacl);
    settle(&mut claude).await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    started(&base, "auth login").await;
    {
        let _ending = ENDING.lock().unwrap_or_else(PoisonError::into_inner);
        for _ in 0..=LANE_QUEUE + 1 {
            claude.op(ConnectionOp::CancelClaudeSignIn);
        }
        assert_eq!(claude.view(), ClaudeCodeView::SigningIn);
        claude.op(ConnectionOp::DisconnectClaudeCode);
        assert_eq!(claude.view(), ClaudeCodeView::CleanupPending);
    }
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    assert_eq!(
        base.calls(),
        [FOUND[0], FOUND[1], "auth login", FOUND[0], FOUND[1]]
    );
    assert!(!base.marker().exists());
}

#[cfg(windows)]
#[tokio::test]
async fn a_disconnect_the_lane_cant_take_marks_nothing_and_can_be_asked_again() {
    let base = Base::new("disconnect-refused");
    let (mut host, _switches) = host(&base, "loginhang");
    host.terminate = end_once_let_go;
    let mut claude = Claude::start(Lane::start(host).expect("lane"), SignInStore::FileWithDacl);
    settle(&mut claude).await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    started(&base, "auth login").await;
    {
        let _ending = ENDING.lock().unwrap_or_else(PoisonError::into_inner);
        let lane = claude.lane.as_ref().expect("a lane");
        for _ in 0..LANE_QUEUE {
            assert!(lane.submit(0, Work::Version), "an old job fills a slot");
        }
        claude.op(ConnectionOp::DisconnectClaudeCode);
        assert_eq!(claude.view(), ClaudeCodeView::Busy);
        assert!(!claude.cleaning, "nothing to finish");
        assert_eq!(claude.out, None);
        // M1: a full queue drains by itself, so it's Busy with Retry, never the stuck lane's
        // restart, for the view and for a question refused meanwhile.
        let busy = kumochi_protocol::message::UserError::new(
            ErrorKey::ClaudeCodeBusy,
            Vec::new(),
            vec![kumochi_protocol::message::Action::Retry],
        )
        .expect("one action");
        assert_eq!(
            claude.availability(),
            Availability::Unavailable(busy.clone())
        );
        assert_eq!(
            claude.refused(LaunchRefused::NotReady),
            crate::engines::EngineFailure::Claude(busy)
        );
    }
    assert!(!base.marker().exists(), "nothing was marked");
    timeout(Duration::from_secs(10), async {
        while !claude.cleaning {
            tokio::time::sleep(Duration::from_millis(10)).await;
            claude.op(ConnectionOp::DisconnectClaudeCode);
        }
    })
    .await
    .expect("taken once the old jobs are gone");
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    assert_eq!(
        base.calls()
            .iter()
            .filter(|call| *call == "auth logout")
            .count(),
        0
    );
    assert!(!base.marker().exists());
}

/// Leaves every teardown unconfirmed once set; only the test below sets it.
#[cfg(windows)]
static STUCK_AFTER_FULL: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn end_once_let_go_unless_stuck(job: &Job) -> io::Result<()> {
    drop(ENDING.lock().unwrap_or_else(PoisonError::into_inner));
    if STUCK_AFTER_FULL.load(Ordering::SeqCst) {
        return Err(io::ErrorKind::Other.into());
    }
    Job::terminate(job)
}

/// L3: a full queue reads Busy only until the lane takes a job, so a lane that's stuck after it
/// says to restart.
#[cfg(windows)]
#[tokio::test]
async fn a_full_queue_reads_busy_only_until_the_lane_takes_a_job() {
    let base = Base::new("full-then-stuck");
    let (mut host, _switches) = host(&base, "loginhang");
    host.terminate = end_once_let_go_unless_stuck;
    let mut claude = Claude::start(Lane::start(host).expect("lane"), SignInStore::FileWithDacl);
    settle(&mut claude).await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    started(&base, "auth login").await;
    let reason = |key, action| {
        kumochi_protocol::message::UserError::new(key, Vec::new(), vec![action])
            .expect("one action")
    };
    {
        let _ending = ENDING.lock().unwrap_or_else(PoisonError::into_inner);
        let lane = claude.lane.as_ref().expect("a lane");
        for _ in 0..LANE_QUEUE {
            assert!(lane.submit(0, Work::Version), "an old job fills a slot");
        }
        claude.op(ConnectionOp::DisconnectClaudeCode);
        assert_eq!(claude.view(), ClaudeCodeView::Busy);
        assert_eq!(
            claude.availability(),
            Availability::Unavailable(reason(
                ErrorKey::ClaudeCodeBusy,
                kumochi_protocol::message::Action::Retry
            ))
        );
        STUCK_AFTER_FULL.store(true, Ordering::SeqCst);
    }
    timeout(Duration::from_secs(10), async {
        while !claude.cleaning {
            tokio::time::sleep(Duration::from_millis(10)).await;
            claude.op(ConnectionOp::DisconnectClaudeCode);
        }
    })
    .await
    .expect("taken once the old jobs are gone");
    settle(&mut claude).await;
    assert_eq!(claude.view(), ClaudeCodeView::Unavailable);
    assert_eq!(
        claude.availability(),
        Availability::Unavailable(reason(
            ErrorKey::ClaudeCodeUnavailable,
            kumochi_protocol::message::Action::OpenSettings
        ))
    );
    // shortcut: the kept lock lives until the test process ends, leaving this scratch folder.
    assert!(!claude.close(soon()).await, "a stuck lane keeps its lock");
}

/// L2: an op the drained queue takes that isn't a Version find reads `Finding` until it settles,
/// never the stuck lane's `Unavailable`.
#[cfg(windows)]
#[tokio::test]
async fn an_op_the_drained_queue_takes_reads_finding_not_unavailable() {
    let base = Base::new("drained-cleanup");
    let (mut host, _switches) = host(&base, "loginhang");
    host.terminate = end_once_let_go;
    let mut claude = Claude::start(Lane::start(host).expect("lane"), SignInStore::FileWithDacl);
    settle(&mut claude).await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    started(&base, "auth login").await;
    {
        let _ending = ENDING.lock().unwrap_or_else(PoisonError::into_inner);
        let lane = claude.lane.as_ref().expect("a lane");
        for _ in 0..LANE_QUEUE {
            assert!(lane.submit(0, Work::Version), "an old job fills a slot");
        }
        claude.op(ConnectionOp::DisconnectClaudeCode);
        assert_eq!(claude.view(), ClaudeCodeView::Busy);
        claude.finds = false;
    }
    timeout(Duration::from_secs(10), async {
        while claude.out.is_none() {
            let wake = claude.next().await;
            claude.wake(wake);
        }
    })
    .await
    .expect("taken once the queue drains");
    assert_eq!(claude.out, Some(Work::Cleanup));
    assert_eq!(claude.view(), ClaudeCodeView::Finding);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
}

/// Makes every call's processes unconfirmed once set; only the test below sets it.
#[cfg(windows)]
static UNCONFIRMED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn end_unless_unconfirmed(job: &Job) -> io::Result<()> {
    if UNCONFIRMED.load(Ordering::SeqCst) {
        return Err(io::ErrorKind::Other.into());
    }
    Job::terminate(job)
}

/// A lane on the fake in `mode`, found and settled, whose later calls can't be confirmed ended
/// once [`UNCONFIRMED`] is set.
#[cfg(windows)]
async fn unconfirmable(base: &Base, mode: &str) -> Claude {
    let (mut host, _switches) = host(base, mode);
    host.terminate = end_unless_unconfirmed;
    let mut claude = Claude::start(Lane::start(host).expect("lane"), SignInStore::FileWithDacl);
    settle(&mut claude).await;
    claude
}

#[cfg(windows)]
#[tokio::test]
async fn a_stuck_lane_shows_unavailable_never_signing_in_or_ready() {
    let signing = Base::new("stuck-signing-in");
    let ready = Base::new("stuck-ready");
    let mut signing_in = unconfirmable(&signing, "out").await;
    let mut found = unconfirmable(&ready, "in").await;
    assert_eq!(found.view(), READY);
    UNCONFIRMED.store(true, Ordering::SeqCst);

    signing_in.op(ConnectionOp::ConnectClaudeCode);
    assert_eq!(signing_in.view(), ClaudeCodeView::SigningIn);
    settle(&mut signing_in).await;
    assert_eq!(signing_in.view(), ClaudeCodeView::Unavailable);
    found.op(ConnectionOp::FindClaudeCode);
    settle(&mut found).await;
    assert_eq!(found.view(), ClaudeCodeView::Unavailable);

    for (claude, base, calls) in [
        (
            &mut signing_in,
            &signing,
            vec![FOUND[0], FOUND[1], "auth login"],
        ),
        (&mut found, &ready, vec![FOUND[0], FOUND[1], FOUND[0]]),
    ] {
        claude.op(ConnectionOp::FindClaudeCode);
        settle(claude).await;
        assert_eq!(claude.view(), ClaudeCodeView::Unavailable, "still");
        assert_eq!(base.calls(), calls, "nothing started after");
        // shortcut: the kept lock lives until the test process ends, leaving this scratch folder.
        assert!(!claude.close(soon()).await, "close can't confirm it");
    }
}

/// Question launches through the core: who may launch, the core's bounds, and the revocations.
#[cfg(windows)]
mod launches {
    use std::time::Duration;

    use kumochi_protocol::message::ThreadId;

    use super::*;
    use crate::coordinator::{Effect, StoreOp};
    use crate::engines::claude_code::supervisor::tests::{
        end, failed, pipes, question, questions, until,
    };
    use crate::engines::claude_code::supervisor::{
        LaunchFailed, LaunchRefused, MAX_LAUNCH, Question, Teardown,
    };

    fn on(thread: u64) -> Question {
        Question {
            thread: ThreadId(thread),
            ..question(Duration::from_secs(20))
        }
    }

    /// Ready on the fake in `mode`: found signed out, then signed in through Connect.
    async fn ready(base: &Base, mode: &str) -> Claude {
        let (host, _switches) = host(base, mode);
        let mut claude = Claude::start(Lane::start(host).expect("lane"), SIGN_IN);
        settle(&mut claude).await;
        claude.op(ConnectionOp::ConnectClaudeCode);
        settle(&mut claude).await;
        assert_eq!(claude.view(), READY);
        claude
    }

    fn control_of(claude: &Claude, at: usize) -> Arc<supervisor::Control> {
        Arc::clone(&claude.launches[at].control)
    }

    /// S11.
    #[tokio::test]
    async fn launches_need_ready_and_the_decided_store() {
        let base = Base::new("launch-signed-out");
        let (signed_out, _switches) = host(&base, "deaf");
        let mut claude = Claude::start(Lane::start(signed_out).expect("lane"), SIGN_IN);
        settle(&mut claude).await;
        assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
        assert_eq!(claude.launch(on(1)).err(), Some(LaunchRefused::NotReady));
        assert!(claude.close(soon()).await);

        let undecided_base = Base::new("launch-undecided");
        let (undecided, _switches) = host(&undecided_base, "deaf");
        let lane = Lane::start(undecided).expect("lane");
        let mut claude = Claude::new(Some(lane), SignInStore::Undecided, READY);
        assert_eq!(claude.launch(on(1)).err(), Some(LaunchRefused::NotReady));
        claude.sign_in = SIGN_IN;
        claude.finds = false;
        assert_eq!(claude.launch(on(1)).err(), Some(LaunchRefused::NotReady));
        claude.finds = true;
        claude.cleaning = true;
        assert_eq!(claude.launch(on(1)).err(), Some(LaunchRefused::NotReady));
        assert!(claude.close(soon()).await);
        assert_eq!(questions(&undecided_base), 0);

        assert_eq!(
            Claude::default().launch(on(1)).err(),
            Some(LaunchRefused::NotReady),
            "no lane"
        );
    }

    /// The core's bounds: the lifetime and the lane's room. Nothing refused is queued.
    #[tokio::test]
    async fn the_core_admits_launches_by_lifetime_and_room() {
        let base = Base::new("launch-core-bounds");
        let mut claude = ready(&base, "deaf").await;
        let over = Question {
            lifetime: MAX_LAUNCH + Duration::from_millis(1),
            ..on(1)
        };
        assert_eq!(claude.launch(over).err(), Some(LaunchRefused::Lifetime));
        let longest = Question {
            lifetime: MAX_LAUNCH,
            ..on(1)
        };
        let mut first = claude.launch(longest).expect("admitted");
        let _pipes = pipes(&mut first).await;
        until("the first runs", || questions(&base) == 1).await;
        let mut waiting = Vec::new();
        for _ in 0..LANE_QUEUE {
            waiting.push(claude.launch(on(1)).expect("queued"));
        }
        assert_eq!(claude.launch(on(1)).err(), Some(LaunchRefused::Busy));
        assert_eq!(claude.launches.len(), 1 + LANE_QUEUE);
        drop(waiting);
        assert_eq!(end(first).await, Teardown::Done);
        assert!(claude.close(soon()).await);
        assert_eq!(questions(&base), 1);
    }

    /// S9.
    #[tokio::test]
    async fn disconnect_ends_the_launch_and_removes_the_local_sign_in() {
        let base = Base::new("launch-disconnect");
        let mut claude = ready(&base, "deaf").await;
        let mut launch = claude.launch(on(1)).expect("admitted");
        let control = control_of(&claude, 0);
        let _pipes = pipes(&mut launch).await;
        until("it runs", || questions(&base) == 1).await;
        claude.op(ConnectionOp::DisconnectClaudeCode);
        until("the Disconnect ended the launch", || control.is_ended()).await;
        settle(&mut claude).await;
        let calls = base.calls();
        assert!(!calls.iter().any(|call| call == "auth logout"), "{calls:?}");
        assert_eq!(end(launch).await, Teardown::Done);
        assert!(!base.marker().exists());
        assert!(
            !base
                .owned()
                .join("config")
                .join(".credentials.json")
                .exists()
        );
        assert!(claude.close(soon()).await);
    }

    /// S10: deleting a thread revokes its launches and no other.
    #[tokio::test]
    async fn deleting_a_thread_revokes_only_its_launch() {
        let scratch = Scratch::new("claude-delete-launch");
        let mut brain = test_support::brain(&scratch, "");
        let base = Base::new("launch-delete");
        brain.attach_claude(ready(&base, "deaf").await);
        let mut kept = brain.claude.launch(on(1)).expect("admitted");
        let kept_control = control_of(&brain.claude, 0);
        let mut deleted = brain.claude.launch(on(2)).expect("queued");
        let _pipes = pipes(&mut kept).await;
        until("it runs", || questions(&base) == 1).await;
        let delete = |thread| {
            vec![Effect::Store(StoreOp::Delete {
                thread: ThreadId(thread),
            })]
        };
        assert!(brain.apply(delete(2), None).is_ok());
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!kept_control.is_ended(), "the other thread's launch lives");
        assert!(brain.apply(delete(1), None).is_ok());
        until("its own deletion ends it", || kept_control.is_ended()).await;
        assert_eq!(failed(&mut deleted).await, LaunchFailed::Revoked);
        assert_eq!(end(kept).await, Teardown::Done);
        assert!(brain.claude.close(soon()).await);
        assert_eq!(questions(&base), 1);
    }

    /// S21: finding again and a round still in progress leave a launch alone; a settled view
    /// that isn't Ready ends it.
    #[tokio::test]
    async fn finding_and_rounds_in_progress_never_revoke() {
        let base = Base::new("launch-finding");
        let mut claude = ready(&base, "deaf").await;
        let mut launch = claude.launch(on(1)).expect("admitted");
        let control = control_of(&claude, 0);
        let _pipes = pipes(&mut launch).await;
        claude.op(ConnectionOp::FindClaudeCode);
        let generation = claude.generation;
        assert_eq!(
            claude.done(Done {
                generation,
                result: Ok(Outcome::Version(V)),
            }),
            (false, None)
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!control.is_ended(), "a Version and a Status in progress");
        assert_eq!(claude.view(), READY);
        assert_eq!(
            claude.done(Done {
                generation,
                result: Ok(Outcome::Status {
                    version: V,
                    signed_in: false,
                }),
            }),
            (true, None)
        );
        until("signed out ends it", || control.is_ended()).await;
        assert_eq!(end(launch).await, Teardown::Done);
        assert!(claude.close(soon()).await);
    }
}

/// A file Claude Code may leave in its config folder when it's ended part way through a save.
#[cfg(windows)]
fn partial(base: &Base) -> std::path::PathBuf {
    base.owned().join("config").join("partial")
}

/// A cancel that doesn't end signed in removes Kumochi's Claude Code folder, without a logout,
/// so no sign-in file outlives a view that says signed out.
#[cfg(windows)]
#[tokio::test]
async fn a_cancel_that_ends_signed_out_removes_claude_codes_folder() {
    let base = Base::new("cancel-removes");
    let mut claude = signed_out(&base, "loginhang").await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    started(&base, "auth login").await;
    std::fs::write(partial(&base), b"").expect("a partial save");
    claude.op(ConnectionOp::CancelClaudeSignIn);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    assert!(!partial(&base).exists());
    assert!(!base.marker().exists());
    assert_eq!(
        base.calls(),
        [
            FOUND[0],
            FOUND[1],
            "auth login",
            FOUND[0],
            FOUND[1],
            FOUND[0],
            FOUND[1]
        ]
    );
}

#[cfg(windows)]
#[tokio::test]
async fn a_cancel_whose_status_fails_removes_claude_codes_folder() {
    let base = Base::new("cancel-status-fails");
    let mut claude = signed_out(&base, "loginhang").await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    started(&base, "auth login").await;
    std::fs::write(partial(&base), b"").expect("a partial save");
    claude.op(ConnectionOp::CancelClaudeSignIn);
    timeout(Duration::from_secs(30), async {
        loop {
            let wake = claude.next().await;
            if let Wake::Lane(Done {
                generation,
                result: Ok(Outcome::Status { .. }),
            }) = wake
            {
                claude.wake(Wake::Lane(Done {
                    generation,
                    result: Err(Failure::Deadline),
                }));
                return;
            }
            claude.wake(wake);
        }
    })
    .await
    .expect("the cancel's Status");
    assert_eq!(claude.view(), ClaudeCodeView::CleanupPending);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    assert!(!partial(&base).exists());
}

/// Claude Code finished saving before the cancel landed: the sign-in stands, as Cancel says.
#[cfg(windows)]
#[tokio::test]
async fn a_cancel_that_ends_signed_in_keeps_the_sign_in() {
    let base = Base::new("cancel-keeps");
    let mut claude = signed_out(&base, "loginhang").await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    started(&base, "auth login").await;
    let token = base.owned().join("config").join(".credentials.json");
    std::fs::write(&token, b"").expect("a finished save");
    claude.op(ConnectionOp::CancelClaudeSignIn);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(claude.view(), READY);
    assert!(token.exists());
    assert_eq!(
        base.calls(),
        [FOUND[0], FOUND[1], "auth login", FOUND[0], FOUND[1]]
    );
}

/// Once Status confirmed the save after Cancel, a later signed-out find must not delete it.
#[cfg(windows)]
#[tokio::test]
async fn a_job_after_a_cancel_starts_without_its_cleanup() {
    let base = Base::new("cancel-then-find");
    let mut claude = signed_out(&base, "out").await;
    claude.cancelled = true;
    claude.out = Some(Work::Status);
    claude.done(Done {
        generation: claude.generation,
        result: Ok(Outcome::Status {
            version: V,
            signed_in: true,
        }),
    });
    assert_eq!(claude.view(), READY);
    claude.op(ConnectionOp::FindClaudeCode);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    assert_eq!(base.calls(), [FOUND[0], FOUND[1], FOUND[0], FOUND[1]]);
}

#[cfg(windows)]
#[tokio::test]
async fn a_cancel_whose_version_fails_removes_claude_codes_folder() {
    let base = Base::new("cancel-version-fails");
    let mut claude = signed_out(&base, "loginhang").await;
    claude.op(ConnectionOp::ConnectClaudeCode);
    started(&base, "auth login").await;
    std::fs::write(partial(&base), b"").expect("a partial save");
    claude.op(ConnectionOp::CancelClaudeSignIn);
    timeout(Duration::from_secs(30), async {
        loop {
            let wake = claude.next().await;
            if let Wake::Lane(Done {
                generation,
                result: Ok(Outcome::Version(_)),
            }) = wake
                && generation == claude.generation
            {
                claude.wake(Wake::Lane(Done {
                    generation,
                    result: Err(Failure::Deadline),
                }));
                return;
            }
            claude.wake(wake);
        }
    })
    .await
    .expect("the cancel's Version");
    assert_eq!(claude.view(), ClaudeCodeView::CleanupPending);
    settle(&mut claude).await;
    assert!(claude.close(soon()).await);
    assert_eq!(claude.view(), ClaudeCodeView::SignedOut { version: V });
    assert!(!partial(&base).exists());
}

/// The pipe a test shell reads: control frames go unread, data frames wait in the queue.
#[cfg(windows)]
pub(super) struct Pipe {
    out: tokio::sync::mpsc::Sender<Vec<u8>>,
    pub(super) control: tokio::sync::mpsc::Receiver<Vec<u8>>,
    queue: std::cell::RefCell<crate::runtime::data::DataQueue>,
    ready: tokio::sync::Notify,
    tap: crate::tap::Tap,
}

#[cfg(windows)]
impl Pipe {
    pub(super) fn new() -> Self {
        let (out, control) = tokio::sync::mpsc::channel(256);
        Self {
            out,
            control,
            queue: std::cell::RefCell::new(crate::runtime::data::DataQueue::new(
                crate::runtime::window(),
            )),
            ready: tokio::sync::Notify::new(),
            tap: crate::tap::Tap::from_env(),
        }
    }

    pub(super) fn link(&mut self) -> Link<'_, '_> {
        Link::new(&self.out, &self.queue, &self.ready, &mut self.tap)
    }

    /// Claude Code's model lists the shell heard since the last look, oldest first.
    pub(super) fn heard(&self) -> Vec<Vec<ModelInfo>> {
        let mut queue = self.queue.borrow_mut();
        queue.grant(u32::MAX);
        std::iter::from_fn(|| queue.pop(Instant::now()))
            .filter_map(|bytes| {
                match kumochi_protocol::frame::decode(&bytes[kumochi_protocol::frame::HEADER_LEN..])
                    .expect("a data frame")
                {
                    kumochi_protocol::message::DataToShell::Models {
                        connection: ConnectionKind::ClaudeCode,
                        models,
                        ..
                    } => Some(models),
                    _ => None,
                }
            })
            .collect()
    }
}

/// Claude Code's models, in their order, as the picker shows them.
#[cfg(windows)]
pub(super) fn row() -> Vec<ModelInfo> {
    [
        ("sonnet", "Sonnet"),
        ("opus", "Opus"),
        ("haiku", "Haiku"),
        ("fable", "Fable"),
    ]
    .into_iter()
    .map(|(slug, name)| ModelInfo {
        slug: ModelSlug::new(slug).expect("valid"),
        display_name: ModelName::new(name).expect("valid"),
        supported_efforts: EffortSet::new([
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::XHigh,
            Effort::Max,
        ]),
    })
    .collect()
}

#[cfg(windows)]
const NOTHING: [Vec<ModelInfo>; 0] = [];

/// A brain whose Claude Code is finding the lane's fake, signed in; nothing is reported yet.
#[cfg(windows)]
fn finding(scratch: &Scratch, base: &Base) -> Brain {
    let mut brain = test_support::brain(scratch, "");
    let (host, _switches) = host(base, "in");
    brain.attach_claude(Claude::start(
        Lane::start(host).expect("lane"),
        SignInStore::FileWithDacl,
    ));
    brain
}

/// Runs the lane's results through the brain with a shell connected, as the runtime does.
#[cfg(windows)]
async fn reported(brain: &mut Brain, pipe: &mut Pipe) {
    timeout(Duration::from_secs(30), async {
        while brain.claude.out.is_some() {
            let wake = brain.claude.next().await;
            brain
                .claude_done(wake, Some(&mut pipe.link()))
                .expect("room");
        }
    })
    .await
    .expect("the lane settles");
}

/// A version no build has seen reaches Ready, and the picker hears every model.
#[cfg(windows)]
#[tokio::test]
async fn a_version_no_build_has_seen_is_ready_with_every_model() {
    let scratch = Scratch::new("claude-models-newer");
    let base = Base::new("claude-models-newer");
    let mut brain = test_support::brain(&scratch, "");
    let (host, _switches) = host(&base, "newer");
    brain.attach_claude(Claude::start(
        Lane::start(host).expect("lane"),
        SignInStore::FileWithDacl,
    ));
    let mut pipe = Pipe::new();
    reported(&mut brain, &mut pipe).await;
    assert_eq!(
        brain.claude.view(),
        ClaudeCodeView::Ready { version: NEWER }
    );
    assert_eq!(pipe.heard(), [row()]);
    assert!(brain.claude.close(soon()).await);
}

/// The routes every build ships let each of Claude Code's models take a picture; only the
/// model, consent and screen-grant checks decide one.
#[cfg(windows)]
#[tokio::test]
async fn every_claude_code_model_takes_pictures_in_a_shipped_build() {
    let scratch = Scratch::new("claude-models-pictures");
    let base = Base::new("claude-models-pictures");
    let mut brain = finding(&scratch, &base);
    let mut pipe = Pipe::new();
    reported(&mut brain, &mut pipe).await;
    let mut core = Coordinator::new(
        ThreadId(1),
        ThreadId(3),
        kumochi_protocol::message::RunId(9),
        Vec::new(),
    );
    core.handle(Input::Engines(
        ConnectionKind::ClaudeCode,
        brain.claude.availability(),
    ))
    .expect("never stale");
    for model in row() {
        assert!(
            core.takes_pictures(ConnectionKind::ClaudeCode, &model.slug),
            "{}",
            model.slug.as_str()
        );
    }
    assert!(brain.claude.close(soon()).await);
}

/// The picker's catalog: every model goes out, in order, once Claude Code can answer, and not
/// while it's still being found.
#[cfg(windows)]
#[tokio::test]
async fn claude_codes_models_go_out_in_order_once_it_can_answer() {
    let scratch = Scratch::new("claude-models-ready");
    let base = Base::new("claude-models-ready");
    let mut brain = finding(&scratch, &base);
    let mut pipe = Pipe::new();
    reported(&mut brain, &mut pipe).await;
    assert_eq!(brain.claude.view(), READY);
    assert_eq!(pipe.heard(), [row()]);
    assert!(brain.claude.close(soon()).await);
}

/// A report that leaves the list as it was sends nothing.
#[cfg(windows)]
#[tokio::test]
async fn a_report_that_changes_nothing_sends_claude_codes_models_no_more() {
    let scratch = Scratch::new("claude-models-repeat");
    let base = Base::new("claude-models-repeat");
    let mut brain = finding(&scratch, &base);
    let mut pipe = Pipe::new();
    reported(&mut brain, &mut pipe).await;
    assert_eq!(pipe.heard(), [row()]);
    brain
        .claude_op(ConnectionOp::FindClaudeCode, Some(&mut pipe.link()))
        .expect("room");
    reported(&mut brain, &mut pipe).await;
    assert_eq!(base.calls(), [FOUND[0], FOUND[1], FOUND[0], FOUND[1]]);
    assert_eq!(brain.claude.view(), READY);
    assert_eq!(pipe.heard(), NOTHING);
    assert!(brain.claude.close(soon()).await);
}

/// Once a launch wouldn't be admitted, the shell hears an empty list, which takes Claude Code off
/// the picker.
#[cfg(windows)]
#[tokio::test]
async fn a_disconnect_sends_claude_codes_models_empty() {
    let scratch = Scratch::new("claude-models-disconnect");
    let base = Base::new("claude-models-disconnect");
    let mut brain = finding(&scratch, &base);
    let mut pipe = Pipe::new();
    reported(&mut brain, &mut pipe).await;
    assert_eq!(pipe.heard(), [row()]);
    brain
        .claude_op(ConnectionOp::DisconnectClaudeCode, Some(&mut pipe.link()))
        .expect("room");
    assert_eq!(brain.claude.view(), ClaudeCodeView::CleanupPending);
    assert!(matches!(
        brain.connections_frame(),
        ControlToShell::Connections(ConnectionsView {
            claude_code: ClaudeCodeView::Disconnecting,
            ..
        })
    ));
    assert_eq!(pipe.heard(), [Vec::new()]);
    assert!(brain.claude.close(soon()).await);
}

/// A shell that connects hears the models on offer, whatever an earlier shell heard.
#[cfg(windows)]
#[tokio::test]
async fn a_new_shell_hears_claude_codes_models_again() {
    let scratch = Scratch::new("claude-models-reconnect");
    let base = Base::new("claude-models-reconnect");
    let mut brain = finding(&scratch, &base);
    let mut pipe = Pipe::new();
    reported(&mut brain, &mut pipe).await;
    assert_eq!(pipe.heard(), [row()]);
    let mut next = Pipe::new();
    brain.open(&mut next.link()).expect("room");
    assert_eq!(next.heard(), [row()]);
    assert!(brain.claude.close(soon()).await);
}

/// Changes while no shell is linked: a shell that connects hears only the list on offer then, and
/// nothing once a launch wouldn't be admitted.
#[cfg(windows)]
#[tokio::test]
async fn a_shell_that_connects_hears_only_the_models_on_offer_now() {
    let scratch = Scratch::new("claude-models-unlinked");
    let base = Base::new("claude-models-unlinked");
    let mut brain = finding(&scratch, &base);
    timeout(Duration::from_secs(30), async {
        while brain.claude.out.is_some() {
            let wake = brain.claude.next().await;
            brain.claude_done(wake, None).expect("no link");
        }
    })
    .await
    .expect("the lane settles");
    assert_eq!(brain.claude.view(), READY);
    let mut first = Pipe::new();
    brain.open(&mut first.link()).expect("room");
    assert_eq!(first.heard(), [row()]);
    brain
        .claude_op(ConnectionOp::DisconnectClaudeCode, None)
        .expect("no link");
    assert_eq!(brain.claude.view(), ClaudeCodeView::CleanupPending);
    let mut second = Pipe::new();
    brain.open(&mut second.link()).expect("room");
    assert_eq!(second.heard(), NOTHING);
    assert!(brain.claude.close(soon()).await);
}

/// A shell that connects before Claude Code's first report hears nothing of its models until
/// that report.
#[cfg(windows)]
#[tokio::test]
async fn a_shell_hears_nothing_of_claude_codes_models_before_its_first_report() {
    let scratch = Scratch::new("claude-models-early");
    let base = Base::new("claude-models-early");
    let mut brain = finding(&scratch, &base);
    let mut pipe = Pipe::new();
    brain.open(&mut pipe.link()).expect("room");
    assert_eq!(pipe.heard(), NOTHING);
    reported(&mut brain, &mut pipe).await;
    assert_eq!(pipe.heard(), [row()]);
    assert!(brain.claude.close(soon()).await);
}
