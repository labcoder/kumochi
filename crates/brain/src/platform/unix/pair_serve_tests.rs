//! Parent-bound serving on the inherited pair, driven through the root on the fixture stages:
//! `ShellTuning`, the text-metrics hand-over, holds without voice or screen, the parent's exit and
//! the order the legs close in.

use std::io::{self, Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream as StdStream;
use std::sync::atomic::AtomicU8;
use std::sync::{Arc, mpsc};
use std::task::Poll;
use std::time::Duration;

use kumochi_protocol::message::{
    CAPABILITY_LEN, ControlToBrain, ControlToShell, DataToBrain, IssueSession, RunId, ScreenChoice,
    TaskCounts,
};
use kumochi_scene::display::TextMetricsV1;
use tokio::sync::{mpsc as async_mpsc, watch};
use tokio::time::Instant;

use super::admit_tests::{Item, inherited, parent};
use super::serve;
use super::tests::{SHORT, bounded, by, hello};
use crate::ParentBoundError;
use crate::runtime::{Brain, Ended, Fatal, Seen, Terminal};
use crate::shell_process::ShellProcess;
#[cfg(target_os = "macos")]
use crate::shell_process::Verdict;
use crate::startup::custody::SessionCustody;
#[cfg(target_os = "macos")]
use crate::startup::parent_bound::HelpersGate;
use crate::startup::parent_bound::fixture::{Holding, Script, run_on_fixtures};
#[cfg(target_os = "macos")]
use crate::startup::parent_bound::gate::admitting;
use crate::startup::parent_bound::{AdmissionPair, Root};
use crate::test_support::Scratch;

/// A pair that hands the test its Brain's observer just before serving, and is otherwise `P`.
pub(crate) struct Observed<P> {
    pub(crate) pair: P,
    pub(crate) seen: mpsc::Sender<async_mpsc::UnboundedReceiver<Seen>>,
}

impl<P: AdmissionPair> AdmissionPair for Observed<P> {
    type Keyed = (P::Keyed, mpsc::Sender<async_mpsc::UnboundedReceiver<Seen>>);
    type Greeted = (
        P::Greeted,
        Option<mpsc::Sender<async_mpsc::UnboundedReceiver<Seen>>>,
    );

    fn key(self, key: &[u8; CAPABILITY_LEN]) -> Option<Self::Keyed> {
        Some((self.pair.key(key)?, self.seen))
    }

    async fn admit(
        (keyed, seen): Self::Keyed,
        shell: &ShellProcess,
        by: Instant,
        reserve: impl FnOnce() -> IssueSession,
    ) -> Option<Self::Greeted> {
        Some((P::admit(keyed, shell, by, reserve).await?, Some(seen)))
    }

    fn closed(observed: &Self) -> bool {
        P::closed(&observed.pair)
    }

    fn closed_greeted((greeted, _): &Self::Greeted) -> bool {
        P::closed_greeted(greeted)
    }

    fn cell((greeted, _): &Self::Greeted) -> watch::Receiver<bool> {
        P::cell(greeted)
    }

    fn serve(
        (greeted, seen): &mut Self::Greeted,
        brain: &mut Brain,
        terminal: Terminal,
        shell: &ShellProcess,
        by: Instant,
    ) -> impl Future<Output = Ended> {
        if let Some(seen) = seen.take() {
            seen.send(brain.observe()).expect("the test listens");
        }
        P::serve(greeted, brain, terminal, shell, by)
    }
}

const STAGES: [&str; 5] = ["clear", "log", "open", "accounts", "containment"];

/// A valid profile no default matches, so only a hand-over of this exact value passes.
const PROFILE: TextMetricsV1 = TextMetricsV1 {
    advances: [700; 95],
    line_height: 1200,
    range_maxima: [1100, 1600, 2100],
};

fn fixture() -> ShellProcess {
    ShellProcess::fixture(1, Arc::new(AtomicU8::new(0)))
}

fn custody() -> SessionCustody {
    SessionCustody::fixture(Arc::new(()))
}

fn scenes(frame: &ControlToShell) -> bool {
    matches!(frame, ControlToShell::Scenes { .. })
}

/// The served control leg opens with Welcome, then exactly one `ShellTuning` for Welcome's
/// session, then Settings.
fn assert_tuned_first(served: &[ControlToShell]) {
    let [
        ControlToShell::Welcome {
            incarnation,
            issue_epoch,
        },
        ControlToShell::ShellTuning { session, .. },
        ControlToShell::Settings { .. },
        ..,
    ] = served
    else {
        panic!("Welcome, ShellTuning and Settings come first: {served:?}");
    };
    assert_eq!(
        *session,
        IssueSession {
            incarnation: *incarnation,
            epoch: *issue_epoch,
        }
    );
    let tunings = served
        .iter()
        .filter(|frame| matches!(frame, ControlToShell::ShellTuning { .. }))
        .count();
    assert_eq!(tunings, 1);
}

/// Everything the Brain reported, once it has gone.
fn reported(seen: &mpsc::Receiver<async_mpsc::UnboundedReceiver<Seen>>) -> Vec<Seen> {
    let mut seen = seen.try_recv().expect("the Brain's observer");
    let mut reported = Vec::new();
    while let Ok(event) = seen.try_recv() {
        reported.push(event);
    }
    reported
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one authenticated exchange observes both sides of the startup and close barriers"
)]
async fn maintenance_reports_erasing_on_the_pair_while_the_first_attempt_is_blocked() {
    use kumochi_protocol::message::{EraseState, ShellTuning};
    use tokio::sync::oneshot;

    use crate::erase::Models;

    let (pair, ends) = inherited();
    let shell = fixture();
    let item = Item::default();
    let (finish, blocked) = oneshot::channel();
    let (erased, erased_result) = oneshot::channel();
    let (retiring, mut retired) = oneshot::channel();
    let complete = EraseState::Complete {
        remote_confirmed: false,
        others: 2,
    };
    let mut blocked = Some(blocked);
    let mut erased = Some(erased);
    let deadline = by();
    let (settled, ()) = bounded(Box::pin(async {
        tokio::join!(
            async {
                let mut root = Root::<Item>::new();
                let (mut greeted, _committed) = root
                    .admit(
                        pair,
                        &shell,
                        deadline,
                        || Ok(custody()),
                        || Ok(item.clone()),
                    )
                    .await
                    .expect("a committed pair");
                super::InheritedPair::maintain(&mut greeted, &shell, deadline, |models| {
                    assert_eq!(models, Models::Keep, "the recorded choice goes first");
                    let blocked = blocked.take().expect("one attempt");
                    let erased = erased.take().expect("one result");
                    tokio::spawn(async move {
                        blocked.await.expect("the shell saw Erasing");
                        erased
                            .send(())
                            .expect("the shell observes the worker result");
                        complete
                    })
                })
                .await
                .expect("maintenance finished on the pair");
                retiring
                    .send(())
                    .expect("the shell observes child retirement");
                Box::pin(root.settle(None, greeted)).await
            },
            async {
                let mut greeter = parent(ends, &item).await;
                let welcome = greeter.hellos().await;
                let ControlToShell::Welcome {
                    incarnation,
                    issue_epoch,
                } = welcome
                else {
                    panic!("the greeting didn't answer Welcome");
                };
                greeter.metrics().await;
                let first = tokio::time::timeout(
                    Duration::from_secs(5),
                    greeter.control_until(|frame| {
                        matches!(frame, ControlToShell::ProfileErase { .. })
                    }),
                )
                .await
                .expect("the pair's first-frame deadline");
                assert_eq!(
                    first,
                    [
                        ControlToShell::ShellTuning {
                            session: IssueSession {
                                incarnation,
                                epoch: issue_epoch
                            },
                            tuning: ShellTuning::default(),
                        },
                        ControlToShell::ProfileErase {
                            request: None,
                            state: EraseState::Erasing
                        },
                    ]
                );
                finish.send(()).expect("the attempt is still held");
                erased_result.await.expect("the worker can now complete");
                assert!(
                    tokio::time::timeout(SHORT, &mut retired).await.is_err(),
                    "with the control reader delayed, the child can't close data or reap first"
                );
                let last = greeter.control_until(|_| true).await;
                assert_eq!(
                    last,
                    [ControlToShell::ProfileErase {
                        request: None,
                        state: complete
                    }]
                );
                drop(greeter);
                retired
                    .await
                    .expect("the shell closed after consuming Complete");
            },
        )
    }))
    .await;
    assert_eq!(settled.item, crate::runtime::Stage::Confirmed);
}

#[tokio::test]
#[cfg(target_os = "macos")]
async fn an_owed_erase_on_a_committed_pair_uses_the_custody_loan_and_skips_ordinary_stages() {
    use kumochi_protocol::constants::DATA_DIR;
    use kumochi_protocol::message::EraseState;
    use std::os::unix::fs::DirBuilderExt as _;

    use crate::erase::{Finalization, Models};
    use crate::platform::SessionLock;

    let scratch = Scratch::trusted("pair-owed-erase");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(scratch.dir())
        .expect("a private Support fixture");
    let custody = SessionCustody::bootstrap_at(scratch.dir()).expect("real fixture custody");
    let product = scratch.dir().join(DATA_DIR);
    crate::erase::mark(&product, Models::Remove).expect("a pending erase in the held product");
    std::fs::write(product.join("sentinel"), b"held fixture").expect("the held product");
    let item = Item::default();
    let shell = fixture();
    let (pair, ends) = inherited();
    let ((result, stages), frames) = bounded(Box::pin(async {
        tokio::join!(
            run_on_fixtures(
                &scratch,
                pair,
                &shell,
                by(),
                item.clone(),
                custody,
                Script {
                    erase: Some(|profile: &Arc<SessionLock>, choice, _: &mut Finalization| {
                        assert_eq!(
                            choice,
                            Models::Keep,
                            "the worker consults the recorded choice"
                        );
                        assert!(
                            profile.custody().is_some(),
                            "a loan from the committed pair"
                        );
                        assert_eq!(
                            std::fs::read(profile.data_dir().join("sentinel"))
                                .expect("the loan's root"),
                            b"held fixture"
                        );
                        Ok(7)
                    }),
                    ..Script::default()
                },
            ),
            async {
                let mut greeter = parent(ends, &item).await;
                assert!(matches!(
                    greeter.hellos().await,
                    ControlToShell::Welcome { .. }
                ));
                greeter.metrics().await;
                greeter
                    .control_until(|frame| {
                        matches!(
                            frame,
                            ControlToShell::ProfileErase {
                                state: EraseState::Complete { .. },
                                ..
                            }
                        )
                    })
                    .await
            },
        )
    }))
    .await;
    assert_eq!(result, Ok(()));
    assert_eq!(stages, ["clear"]);
    assert!(matches!(
        frames.as_slice(),
        [
            ControlToShell::ShellTuning { .. },
            ControlToShell::ProfileErase {
                request: None,
                state: EraseState::Erasing
            },
            ControlToShell::ProfileErase {
                request: None,
                state: EraseState::Complete {
                    remote_confirmed: false,
                    others: 7
                },
            }
        ]
    ));
}

#[tokio::test]
async fn text_metrics_are_handed_over_once_and_the_frame_buffered_after_them_is_served() {
    let scratch = Scratch::new("pair-handover");
    let item = Item::default();
    let shell = fixture();
    let (pair, ends) = inherited();
    let (seen, observer) = mpsc::channel();
    let ((ran, stages), (served, after)) = bounded(async {
        tokio::join!(
            run_on_fixtures(
                &scratch,
                Observed { pair, seen },
                &shell,
                by(),
                item.clone(),
                custody(),
                Script::default(),
            ),
            async {
                let mut greeter = parent(ends, &item).await;
                let submit = DataToBrain::TextSubmit {
                    turn: 1,
                    thread: None,
                    screen: ScreenChoice::None,
                    text: "go".into(),
                };
                for message in [
                    DataToBrain::Hello(hello()),
                    DataToBrain::TextMetrics(Some(PROFILE)),
                    submit,
                ] {
                    greeter.send_data(&message).await;
                }
                greeter.send_control(&ControlToBrain::Hello(hello())).await;
                let served = greeter
                    .control_until(|frame| {
                        matches!(frame, ControlToShell::RunState { run: RunId(1), .. })
                    })
                    .await;
                (served, greeter.quit().await)
            },
        )
    })
    .await;
    assert_eq!(ran, Ok(()), "served {served:?}, then {after:?}");
    assert_eq!(stages, STAGES);
    assert_tuned_first(&served);
    assert!(matches!(
        served.first(),
        Some(ControlToShell::Welcome { issue_epoch: 1, .. })
    ));
    let handed: Vec<_> = reported(&observer)
        .into_iter()
        .filter(|event| matches!(event, Seen::TextMetrics(_)))
        .collect();
    assert_eq!(handed, [Seen::TextMetrics(Some(PROFILE))]);
    assert!(item.get().is_none(), "settlement deleted the item");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn late_speech_updates_the_same_pair_that_served_chat_while_helpers_were_busy() {
    use kumochi_protocol::message::PartState;

    let scratch = Scratch::trusted("pair-late-speech");
    drop(crate::platform::create_model_dir(&scratch.dir().join("models")).unwrap());
    let item = Item::default();
    let shell = fixture();
    let (pair, ends) = inherited();
    let (ready, wait) = mpsc::channel();
    let (seen, busy) = tokio::sync::oneshot::channel();
    let mut seen = Some(seen);
    let gate = HelpersGate::open(
        Box::new(move || {
            if wait.try_recv().is_ok() {
                return Some(crate::platform::HelpersJob::new());
            }
            if let Some(seen) = seen.take() {
                seen.send(()).unwrap();
            }
            None
        }),
        SHORT,
    )
    .unwrap();
    let (_release, held) = mpsc::channel();
    let script = Script {
        no_settings: true,
        helpers: Some(gate),
        speech: Some(Box::new(move |_| crate::runtime::test_speech(held))),
        ..Script::default()
    };
    let voice = |frame: &ControlToShell| matches!(frame, ControlToShell::Voice(_));
    let ((ran, stages), ()) = bounded(async {
        tokio::join!(
            run_on_fixtures(&scratch, pair, &shell, by(), item.clone(), custody(), script),
            async {
                busy.await.unwrap();
                let mut greeter = parent(ends, &item).await;
                greeter.hellos().await;
                greeter.metrics().await;
                greeter
                    .send_data(&DataToBrain::TextSubmit {
                        turn: 1,
                        thread: None,
                        screen: ScreenChoice::None,
                        text: "go".into(),
                    })
                    .await;
                let served = greeter
                    .control_until(|frame| {
                        matches!(frame, ControlToShell::RunState { run: RunId(1), .. })
                    })
                    .await;
                assert!(!served.iter().any(voice));
                ready.send(()).unwrap();
                let updated = greeter.control_until(voice).await;
                assert!(matches!(
                    updated.last(),
                    Some(ControlToShell::Voice(view)) if view.speech_input == PartState::NotInstalled
                ));
                assert!(!greeter.quit().await.iter().any(voice));
            }
        )
    })
    .await;
    assert_eq!(ran, Ok(()));
    assert_eq!(stages, STAGES);
    assert!(item.get().is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn a_running_sweep_holds_the_lent_profile_past_pair_eof() {
    use std::os::unix::fs::DirBuilderExt as _;

    use kumochi_protocol::constants::CONFIG_FILE;
    use kumochi_protocol::voice::{MODELS_DIR, VoicePart};

    use crate::startup::custody::CustodyError;

    let scratch = Scratch::trusted("pair-running-sweep");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(scratch.dir())
        .unwrap();
    let start = || SessionCustody::bootstrap_at(scratch.dir());
    let custody = start().unwrap();
    let profile = custody.lend_fixture().unwrap();
    let models = profile.data_dir().join(MODELS_DIR);
    let part = models.join(VoicePart::SpeechInput.dir());
    drop(crate::platform::create_model_dir(&part).unwrap());
    profile
        .write_settings(
            &profile.data_dir().join(CONFIG_FILE),
            b"[voice]\nremoving = [\"speech-input\"]\n",
        )
        .unwrap();
    drop(profile);
    let (entered, sweeping) = tokio::sync::oneshot::channel();
    let (release, wait) = mpsc::channel();
    crate::platform::pause_after_check(
        models,
        Box::new(move || {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(15)).unwrap();
        }),
    );
    let (_release, held) = mpsc::channel();
    let script = Script {
        helpers: Some(
            HelpersGate::open(Box::new(|| Some(crate::platform::HelpersJob::new())), SHORT)
                .unwrap(),
        ),
        speech: Some(Box::new(move |_| crate::runtime::test_speech(held))),
        ..Script::default()
    };
    let item = Item::default();
    let shell = fixture();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let ((ran, _), ()) = runtime.block_on(bounded(async {
        let (pair, ends) = inherited();
        tokio::join!(
            run_on_fixtures(&scratch, pair, &shell, by(), item.clone(), custody, script),
            async {
                let mut greeter = parent(ends, &item).await;
                greeter.hellos().await;
                greeter.metrics().await;
                greeter.control_until(scenes).await;
                sweeping.await.unwrap();
                greeter.send_control(&ControlToBrain::Quitting).await;
                greeter.read_to_end().await;
            }
        )
    }));
    assert_eq!(ran, Ok(()));
    assert!(part.is_dir());
    assert!(matches!(start(), Err(CustodyError::Busy)));
    release.send(()).unwrap();
    runtime.shutdown_timeout(Duration::from_secs(10));
    assert!(!part.exists());
    drop(start().unwrap());
}

/// The root starts the screen worker through the helpers' gate once the edition's lock frees, and
/// the pair that was served meanwhile hears the screen holds answered again; until then they are
/// unsupported. A Quit ends the worker. Mutation: the root starts no screen worker.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_screen_worker_the_root_starts_late_is_offered_on_the_pair_and_ends_at_quit() {
    use kumochi_protocol::message::{ScreenHolds, ScreenOff};

    use super::super::process::helpers_tests::{ADMIT, fixture as leaf};

    let (scratch, lock, image) = leaf("pair-late-screen", &format!("{ADMIT}exec /bin/sleep 30\n"));
    let open = || {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
            .expect("the lock file")
    };
    let busy = open();
    busy.try_lock().expect("a free lock");
    let launch = crate::platform::LeafLaunch::fixture();
    let gate = HelpersGate::open(admitting(open(), image, launch), SHORT).expect("the gate");
    let item = Item::default();
    let shell = fixture();
    let (pair, ends) = inherited();
    let script = Script {
        helpers: Some(gate),
        ..Script::default()
    };
    let holds = |frame: &ControlToShell| matches!(frame, ControlToShell::ScreenHolds(_));
    let ((ran, stages), (before, after)) = bounded(async {
        tokio::join!(
            run_on_fixtures(
                &scratch,
                pair,
                &shell,
                by(),
                item.clone(),
                custody(),
                script
            ),
            async {
                let mut greeter = parent(ends, &item).await;
                greeter.hellos().await;
                greeter.metrics().await;
                let before = greeter.control_until(scenes).await;
                busy.unlock().expect("the lock frees");
                let after = greeter.control_until(holds).await;
                greeter.quit().await;
                (before, after)
            }
        )
    })
    .await;
    let unsupported = ControlToShell::ScreenHolds(ScreenHolds::Off(ScreenOff::Unsupported));
    let before: Vec<_> = before.into_iter().filter(holds).collect();
    assert_eq!(
        before.as_slice(),
        std::slice::from_ref(&unsupported),
        "no worker while the lock is busy"
    );
    assert!(after.last().is_some_and(|frame| *frame != unsupported));
    assert_eq!(ran, Ok(()));
    assert_eq!(stages, STAGES);
}

#[tokio::test]
async fn holds_without_voice_or_screen_fail_not_loaded_and_a_quit_exits_cleanly() {
    use kumochi_protocol::message::{
        CaptureFailure, CaptureFor, GestureId, HoldFailure, HoldStatus,
    };

    let scratch = Scratch::new("pair-holds");
    let item = Item::default();
    let shell = fixture();
    let (pair, ends) = inherited();
    let holds = holds();
    let (seen, observer) = mpsc::channel();
    let ((ran, stages), (started, answers, after)) = bounded(async {
        tokio::join!(
            run_on_fixtures(
                &scratch,
                Observed { pair, seen },
                &shell,
                by(),
                item.clone(),
                custody(),
                Script::default(),
            ),
            async {
                let mut greeter = parent(ends, &item).await;
                greeter.hellos().await;
                greeter.metrics().await;
                let started = greeter.control_until(scenes).await;
                assert_eq!(
                    greeter
                        .control_until(|frame| matches!(frame, ControlToShell::TaskCounts(_)))
                        .await,
                    [
                        ControlToShell::HistoryCleanupPending(false),
                        ControlToShell::TaskAttention {
                            task: None,
                            completed: None
                        },
                        ControlToShell::TaskCounts(TaskCounts::default()),
                    ]
                );
                let mut answers = Vec::new();
                for hold in &holds {
                    greeter.send_control(hold).await;
                    let last = match hold {
                        ControlToBrain::HoldRecognized { .. } => capture_failed,
                        _ => voice_status,
                    };
                    answers.push(greeter.control_until(last).await);
                }
                (started, answers, greeter.quit().await)
            },
        )
    })
    .await;
    assert!(
        started.iter().any(|frame| matches!(
            frame,
            ControlToShell::Settings { view, .. } if view.hold_to_talk
        )),
        "hold-to-talk is on, so the holds reach the hold path"
    );
    let not_loaded = |gesture| ControlToShell::VoiceHoldStatus {
        gesture: GestureId(gesture),
        status: HoldStatus::Failed(HoldFailure::NotLoaded),
    };
    assert_eq!(
        answers,
        [
            vec![not_loaded(1)],
            vec![
                not_loaded(2),
                ControlToShell::CaptureFailed {
                    capture_for: CaptureFor::Gesture(GestureId(2)),
                    reason: CaptureFailure::Unavailable,
                },
            ],
            vec![not_loaded(3)],
        ]
    );
    assert_eq!(after, [], "nothing was pending at the Quit");
    let left: Vec<_> = reported(&observer)
        .into_iter()
        .filter(|event| matches!(event, Seen::HoldsLeft { .. }))
        .collect();
    let nothing = Seen::HoldsLeft {
        pending: false,
        debt: false,
        capturing: false,
    };
    assert_eq!(
        left,
        [nothing.clone(), nothing.clone(), nothing],
        "each hold left nothing behind"
    );
    assert_eq!(ran, Ok(()));
    assert_eq!(stages, STAGES);
    assert!(item.get().is_none(), "settlement deleted the item");
}

/// A voice hold, a capture hold and a screen hold, one gesture each.
fn holds() -> [ControlToBrain; 3] {
    use kumochi_protocol::geometry::PhysicalPoint;
    use kumochi_protocol::message::{GestureId, LeaseGeneration};

    [
        ControlToBrain::VoiceHoldRecognized {
            gesture: GestureId(1),
            thread: None,
            selection: 1,
        },
        ControlToBrain::HoldRecognized {
            gesture: GestureId(2),
            thread: None,
            selection: 1,
            pointer: PhysicalPoint([0, 0]),
            lease: LeaseGeneration(1),
            t_qpc: 1,
            notice: None,
        },
        ControlToBrain::ScreenHoldRecognized {
            gesture: GestureId(3),
            thread: None,
            selection: 1,
            t_qpc: 2,
            notice: None,
        },
    ]
}

fn voice_status(frame: &ControlToShell) -> bool {
    matches!(frame, ControlToShell::VoiceHoldStatus { .. })
}

fn capture_failed(frame: &ControlToShell) -> bool {
    matches!(frame, ControlToShell::CaptureFailed { .. })
}

async fn greeted_pair(
    root: &mut Root<Item>,
    shell: &ShellProcess,
) -> (
    super::Greeted,
    crate::platform::LeafLaunch,
    super::admit_tests::Greeter,
) {
    let item = Item::default();
    let (pair, ends) = inherited();
    let (admitted, greeter) = bounded(async {
        tokio::join!(
            Box::pin(root.admit(pair, shell, by(), || Ok(custody()), || Ok(item.clone()))),
            async {
                let mut greeter = parent(ends, &item).await;
                greeter.hellos().await;
                greeter.metrics().await;
                greeter
            },
        )
    })
    .await;
    let (bound, committed) = admitted.expect("admitted");
    (bound, committed, greeter)
}

#[tokio::test]
async fn only_a_submission_build_binds_the_greeted_pairs_key_slot() {
    use kumochi_protocol::constants::ProductIdentity;
    use kumochi_protocol::message::{ConnectionOp, KeyCheckOutcome};

    if ProductIdentity::ACTIVE == ProductIdentity::GATE {
        let (pair, _ends) = inherited();
        assert!(matches!(
            pair.keyed(&super::tests::SECRET),
            Err(super::PairError::Edition)
        ));
        return;
    }
    let scratch = Scratch::new("pair-key-slot");
    let shell = fixture();
    let mut root = Root::new();
    let (mut bound, _committed, mut greeter) = greeted_pair(&mut root, &shell).await;
    let (mut brain, frame) =
        Brain::verified_submission_for_test(&scratch, bound.admitted.session).await;
    let terminal = Terminal::new(bound.pair.pair.subscribe(), None);
    let client = async {
        greeter
            .send_control(&ControlToBrain::Connection(
                ConnectionOp::BeginAnthropicKeyCheck {
                    request: 1,
                    target: Some(1),
                },
            ))
            .await;
        let reply = |frame: &ControlToShell| {
            matches!(frame, ControlToShell::AnthropicKeyCheck { request: 1, .. })
        };
        let outcome = |outcome| {
            Some(ControlToShell::AnthropicKeyCheck {
                request: 1,
                outcome,
            })
        };
        let mut replies = greeter.control_until(reply).await;
        if cfg!(target_os = "macos")
            && cfg!(debug_assertions)
            && cfg!(feature = "first-light")
            && cfg!(feature = "key-submission-acceptance")
            && ProductIdentity::ACTIVE == ProductIdentity::DEV
        {
            assert_eq!(replies.pop(), outcome(KeyCheckOutcome::ReadyToSubmit));
            greeter
                .send_control(&ControlToBrain::Connection(
                    ConnectionOp::SubmitAnthropicKey { request: 1 },
                ))
                .await;
            greeter.send_frame(&frame).await;
            assert_eq!(
                greeter.control_until(reply).await.pop(),
                outcome(KeyCheckOutcome::Checked)
            );
        } else {
            assert_eq!(replies.pop(), outcome(KeyCheckOutcome::PairUnsupported));
        }
        greeter.send_control(&ControlToBrain::Quitting).await;
    };
    let (ended, ()) = bounded(async {
        tokio::join!(
            Box::pin(serve(&mut bound, &mut brain, terminal, &shell, by())),
            client
        )
    })
    .await;
    assert!(matches!(ended, Ended::Quit { .. }), "{ended:?}");
    drop(bound);
    brain.close().await;
    Box::pin(root.settle(None, ())).await;
}

#[tokio::test]
async fn a_tuning_whose_deadline_passed_is_never_written_even_to_a_writable_pair() {
    let scratch = Scratch::new("pair-late-tuning");
    let shell = fixture();
    let mut root = Root::new();
    let (mut bound, _committed, mut greeter) = greeted_pair(&mut root, &shell).await;
    let mut brain = crate::test_support::brain(&scratch, "");
    let terminal = Terminal::new(bound.pair.pair.subscribe(), None);
    let ended = serve(&mut bound, &mut brain, terminal, &shell, Instant::now()).await;
    assert_eq!(ended, Ended::Lost);
    drop(bound);
    assert!(
        bounded(greeter.closed()).await,
        "EOF, and no tuning before it"
    );
    brain.close().await;
    Box::pin(root.settle(None, ())).await;
}

/// Writes until the end's buffer is full; returns how many bytes that took.
fn fill(end: &StdStream) -> usize {
    let mut written = 0;
    for chunk in [&[0; 4096][..], &[0]] {
        loop {
            match (&*end).write(chunk) {
                Ok(n) => written += n,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("the fill failed: {error}"),
            }
        }
    }
    written
}

/// Reads what the end has buffered; true as well once it reached EOF.
fn drain(end: &StdStream) -> (usize, bool) {
    let mut buffer = [0; 4096];
    let mut read = 0;
    loop {
        match (&*end).read(&mut buffer) {
            Ok(0) => return (read, true),
            Ok(n) => read += n,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return (read, false),
            Err(error) => panic!("the drain failed: {error}"),
        }
    }
}

/// The writer is full at first and gets room only after `by` passed, while the timer, rounded up
/// to the next millisecond, hasn't fired: the tuning still never goes out.
#[tokio::test]
async fn a_writer_that_gets_room_after_the_deadline_writes_no_tuning() {
    let scratch = Scratch::new("pair-late-room");
    let item = Item::default();
    let shell = fixture();
    let (pair, ends) = inherited();
    let brain_control = pair.control.try_clone().expect("the brain's control end");
    let shell_control = StdStream::from(
        ends[0]
            .as_fd()
            .try_clone_to_owned()
            .expect("the shell's control end"),
    );
    let mut root = Root::new();
    let (admitted, greeter) = bounded(async {
        tokio::join!(
            Box::pin(root.admit(pair, &shell, by(), || Ok(custody()), || Ok(item.clone()))),
            async {
                let mut greeter = parent(ends, &item).await;
                greeter.hellos().await;
                greeter.metrics().await;
                greeter
            },
        )
    })
    .await;
    let (mut bound, _committed) = admitted.expect("admitted");
    let mut brain = crate::test_support::brain(&scratch, "");
    let terminal = Terminal::new(bound.pair.pair.subscribe(), None);
    assert_eq!(drain(&shell_control), (0, false), "the greeting was read");
    let filled = fill(&brain_control);
    tokio::time::pause();
    let late = Instant::now() + Duration::from_micros(1);
    let ended = {
        let mut serving = std::pin::pin!(serve(&mut bound, &mut brain, terminal, &shell, late));
        let first = std::future::poll_fn(|cx| Poll::Ready(serving.as_mut().poll(cx))).await;
        assert_eq!(first, Poll::Pending, "the tuning waits for room");
        tokio::time::advance(Duration::from_micros(2)).await;
        assert_eq!(
            drain(&shell_control),
            (filled, false),
            "room after the deadline"
        );
        serving.await
    };
    assert_eq!(
        ended,
        Ended::Fatal(Fatal::Refused),
        "the cancelled write refused the pair"
    );
    assert_eq!(drain(&shell_control), (0, false), "no tuning");
    drop((bound, brain_control, greeter));
    brain.close().await;
    Box::pin(root.settle(None, ())).await;
}

// The parent watch and the isolated child this needs are the Mac's.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_parent_exit_during_a_pending_tuning_ends_fatal_with_nothing_written() {
    let scratch = Scratch::new("pair-tuning-exit");
    let item = Item::default();
    let (shell, verdict) = ShellProcess::watched(1);
    let (pair, ends) = inherited();
    let brain_control = pair.control.try_clone().expect("the brain's control end");
    let shell_control = StdStream::from(
        ends[0]
            .as_fd()
            .try_clone_to_owned()
            .expect("the shell's control end"),
    );
    let mut root = Root::new();
    let (admitted, greeter) = bounded(async {
        tokio::join!(
            Box::pin(root.admit(pair, &shell, by(), || Ok(custody()), || Ok(item.clone()))),
            async {
                let mut greeter = parent(ends, &item).await;
                greeter.hellos().await;
                greeter.metrics().await;
                greeter
            },
        )
    })
    .await;
    let (mut bound, _committed) = admitted.expect("admitted");
    let mut brain = crate::test_support::brain(&scratch, "");
    let terminal = Terminal::new(bound.pair.pair.subscribe(), shell.loss());
    assert_eq!(drain(&shell_control), (0, false), "the greeting was read");
    let filled = fill(&brain_control);
    let ended = {
        let mut serving = std::pin::pin!(serve(&mut bound, &mut brain, terminal, &shell, by()));
        let first = std::future::poll_fn(|cx| Poll::Ready(serving.as_mut().poll(cx))).await;
        assert_eq!(first, Poll::Pending, "the tuning waits for room");
        assert!(
            !shell.publish_watched(&verdict, Verdict::Exited),
            "the claim came first"
        );
        bounded(serving).await
    };
    assert_eq!(ended, Ended::Fatal(Fatal::ParentExited));
    assert_eq!(
        drain(&shell_control),
        (filled, false),
        "no tuning after the fill"
    );
    drop((bound, brain_control, greeter));
    brain.close().await;
    Box::pin(root.settle(None, ())).await;
}

#[tokio::test]
async fn the_legs_stay_open_until_the_brain_settles_and_close_before_the_item() {
    let scratch = Scratch::new("pair-close-order");
    let item = Item::default();
    let (deleting, release) = item.hold_delete();
    let shell = fixture();
    let (pair, ends) = inherited();
    let (give, holding) = mpsc::channel();
    let ((ran, _), ()) = bounded(async {
        tokio::join!(
            run_on_fixtures(
                &scratch,
                pair,
                &shell,
                by(),
                item.clone(),
                custody(),
                Script {
                    hold: Some(give),
                    ..Script::default()
                },
            ),
            async {
                let mut greeter = parent(ends, &item).await;
                let Holding { mut entered, free } = holding.try_recv().expect("the accounts' hold");
                greeter.hellos().await;
                greeter.metrics().await;
                greeter.control_until(scenes).await;
                greeter.send_control(&ControlToBrain::Quitting).await;
                entered
                    .recv()
                    .await
                    .expect("the accounts wait for their release");
                assert!(
                    greeter.open_for(SHORT).await,
                    "both legs stay open while the Brain settles"
                );
                free.send(()).expect("the release waits");
                let entered_delete =
                    tokio::task::spawn_blocking(move || deleting.recv_timeout(SHORT * 100))
                        .await
                        .expect("the wait ends");
                assert_eq!(entered_delete, Ok(()), "settlement deletes the item");
                assert_eq!(
                    tokio::time::timeout(SHORT * 10, greeter.read_to_end()).await,
                    Ok(()),
                    "both legs reached EOF before the item settled"
                );
                release.send(()).expect("the delete waits");
            },
        )
    })
    .await;
    assert_eq!(ran, Ok(()));
    assert!(item.get().is_none(), "settlement deleted the item");
}

// The parent watch and the isolated child this needs are the Mac's.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_parent_exit_while_serving_refuses_and_settles_with_both_peer_ends_open() {
    let scratch = Scratch::new("pair-parent-exit");
    let item = Item::default();
    let (shell, verdict) = ShellProcess::watched(1);
    let token = Arc::new(());
    let held = Arc::downgrade(&token);
    let (pair, ends) = inherited();
    let ((ran, stages), _greeter) = bounded(async {
        tokio::join!(
            run_on_fixtures(
                &scratch,
                pair,
                &shell,
                by(),
                item.clone(),
                SessionCustody::fixture(token),
                Script::default(),
            ),
            async {
                let mut greeter = parent(ends, &item).await;
                greeter.hellos().await;
                greeter.metrics().await;
                greeter.control_until(scenes).await;
                assert!(
                    !shell.publish_watched(&verdict, Verdict::Exited),
                    "the claim came first"
                );
                greeter
            },
        )
    })
    .await;
    assert_eq!(ran, Err(ParentBoundError::Refused));
    assert_eq!(stages, STAGES);
    assert!(item.get().is_none(), "settlement deleted the item");
    assert!(held.upgrade().is_none(), "settlement let custody go");
}

#[tokio::test]
async fn a_fatal_refusal_closes_both_legs_while_the_brain_still_settles() {
    let scratch = Scratch::new("pair-fatal-close");
    let item = Item::default();
    let shell = fixture();
    let token = Arc::new(());
    let held = Arc::downgrade(&token);
    let (pair, ends) = inherited();
    let (give, holding) = mpsc::channel();
    let ((ran, stages), ()) = bounded(async {
        tokio::join!(
            run_on_fixtures(
                &scratch,
                pair,
                &shell,
                by(),
                item.clone(),
                SessionCustody::fixture(token),
                Script {
                    hold: Some(give),
                    ..Script::default()
                },
            ),
            async {
                let mut greeter = parent(ends, &item).await;
                let Holding { mut entered, free } = holding.try_recv().expect("the accounts' hold");
                greeter.hellos().await;
                greeter.metrics().await;
                greeter.control_until(scenes).await;
                greeter.forge_data();
                entered
                    .recv()
                    .await
                    .expect("the accounts wait for their release");
                assert_eq!(
                    tokio::time::timeout(SHORT * 10, greeter.read_to_end()).await,
                    Ok(()),
                    "both legs reach EOF while the account close is held"
                );
                free.send(()).expect("the release waits");
            },
        )
    })
    .await;
    assert_eq!(ran, Err(ParentBoundError::Refused));
    assert_eq!(stages, STAGES);
    assert!(item.get().is_none(), "settlement deleted the item");
    assert!(held.upgrade().is_none(), "settlement let custody go");
}

/// A leaf the helpers' gate started from an admitted job on a lock in `scratch`, with its gate.
#[cfg(target_os = "macos")]
fn leaf_gate(
    scratch: &Scratch,
) -> (
    HelpersGate,
    (crate::platform::Helper, crate::platform::ChildPipes),
) {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::create_dir_all(scratch.dir()).expect("scratch");
    let image = scratch.dir().join("leaf");
    std::fs::write(&image, "#!/bin/sh\nexec /bin/sleep 30\n").expect("the leaf image");
    std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o700)).expect("executable");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(scratch.dir().join("edition.helpers.lock"))
        .expect("the lock file");
    let gate = HelpersGate::open(
        admitting(lock, image.clone(), crate::platform::LeafLaunch::fixture()),
        Duration::from_millis(20),
    )
    .expect("the gate");
    let (sent, started) = mpsc::channel();
    gate.when_open(Box::new(move |job| {
        sent.send(crate::platform::Job::spawn_piped(
            &image,
            crate::SPEECH_WORKER,
            &[&job],
        ))
        .expect("sent");
    }));
    let leaf = started
        .recv_timeout(Duration::from_secs(10))
        .expect("the gate opens on a free lock")
        .expect("a leaf");
    (gate, leaf)
}

/// Holds the process-wide spawn lock on a thread of its own, as a slow launch would, until it
/// drops.
#[cfg(target_os = "macos")]
struct Launching(
    Option<mpsc::Sender<()>>,
    Option<std::thread::JoinHandle<()>>,
);

#[cfg(target_os = "macos")]
impl Launching {
    fn hold() -> Self {
        let (taken, held) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _spawning = crate::platform::spawn_lock();
            taken.send(()).expect("sent");
            released.recv().ok();
        });
        held.recv().expect("the launch holds the spawn lock");
        Self(Some(release), Some(holder))
    }
}

#[cfg(target_os = "macos")]
impl Drop for Launching {
    fn drop(&mut self) {
        drop(self.0.take());
        if let Some(holder) = self.1.take() {
            holder.join().ok();
        }
    }
}

/// Teardown retires the helpers beside the runtime's drains while a launch holds the spawn lock
/// throughout: the leaf is ended while the accounts' release still holds the runtime, and the Quit
/// settles clean; a leaf that can't be ended makes it Incomplete. Mutations: the retirement starts
/// after the runtime closes; refusing takes the spawn lock; the join counts a running leaf as
/// ended.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_quit_retires_the_helpers_while_the_runtime_drains() {
    for (name, ends) in [("pair-helpers", true), ("pair-helpers-unreaped", false)] {
        let scratch = Scratch::new(name);
        let (gate, (leaf, pipes)) = leaf_gate(&scratch);
        let refused = (!ends).then(|| crate::platform::KillRefused::new(leaf.pid()));
        let item = Item::default();
        let shell = fixture();
        let (pair, legs) = inherited();
        let (give, holding) = mpsc::channel();
        let launching = Launching::hold();
        let ((ran, stages), (leaf, retired)) = bounded(async {
            tokio::join!(
                run_on_fixtures(
                    &scratch,
                    pair,
                    &shell,
                    by(),
                    item.clone(),
                    custody(),
                    Script {
                        hold: Some(give),
                        helpers: Some(gate),
                        ..Script::default()
                    },
                ),
                async {
                    let mut greeter = parent(legs, &item).await;
                    let Holding { mut entered, free } =
                        holding.try_recv().expect("the accounts' hold");
                    greeter.hellos().await;
                    greeter.metrics().await;
                    greeter.control_until(scenes).await;
                    greeter.send_control(&ControlToBrain::Quitting).await;
                    entered
                        .recv()
                        .await
                        .expect("the accounts wait for their release");
                    let wait = if ends { SHORT * 100 } else { SHORT * 5 };
                    let (leaf, retired) = tokio::task::spawn_blocking(move || {
                        let exited = leaf.exits_within(wait).expect("the wait");
                        (leaf, exited)
                    })
                    .await
                    .expect("the wait ends");
                    free.send(()).expect("the release waits");
                    greeter.read_to_end().await;
                    (leaf, retired)
                },
            )
        })
        .await;
        drop(launching);
        drop(refused);
        leaf.terminate().ok();
        drop(pipes);
        assert_eq!(retired, ends, "{name}: ended while the runtime drained");
        let expected = if ends {
            Ok(())
        } else {
            Err(ParentBoundError::Incomplete)
        };
        assert_eq!(ran, expected, "{name}");
        assert_eq!(stages, STAGES);
    }
}
