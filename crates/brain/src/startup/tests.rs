use std::io;
use std::sync::atomic::AtomicU8;
use std::time::Duration;

use super::*;
use crate::engines::fixture::Fixture;
use kumochi_protocol::constants::SESSION_LOCK;

use crate::platform::SessionLockError;
use crate::runtime::Quit;
use crate::shell_process::ShellProcess;
use crate::test_support::{Scratch, held_accounts};

const POINTS: [Checkpoint; 4] = [
    Checkpoint::Open,
    Checkpoint::Accounts,
    Checkpoint::Brain,
    Checkpoint::Helpers,
];

#[tokio::test]
async fn an_error_after_open_state_drops_the_store_and_pipes() {
    assert_unwind(Checkpoint::Open, 0).await;
}

#[tokio::test]
async fn an_error_after_start_accounts_releases_the_credential_worker_and_pipes() {
    assert_unwind(Checkpoint::Accounts, 3).await;
}

#[tokio::test]
async fn an_error_after_build_brain_releases_the_writer_and_pipes() {
    assert_unwind(Checkpoint::Brain, 1).await;
}

#[tokio::test]
async fn an_error_after_start_helpers_drops_the_job_without_shutting_it_down() {
    assert_unwind(Checkpoint::Helpers, 2).await;
}

/// A failed parent fence, mapped to the error the injected unwinds use.
fn refused(shell: &ShellProcess) -> Result<(), BrainError> {
    shell
        .fence()
        .map_err(|_| BrainError::Process(io::ErrorKind::Interrupted.into()))
}

fn lifecycle(slot: u32) -> Lifecycle {
    Lifecycle {
        stages: Stages::default(),
        exe: std::env::current_exe().expect("current test executable"),
        pipes: Pipes::create_for_startup_test(slot).expect("own test pipes"),
        session: 0,
        published: false,
    }
}

fn replay() -> Selected {
    Selected::Fixture(Box::new(Fixture::parse("").expect("empty fixture")))
}

async fn assert_unwind(stop: Checkpoint, slot: u32) {
    unwind(stop, slot, None).await;
}

/// Stops startup at `stop`: an injected error, or with a claimed `shell`, a loss published there
/// and refused by that point's fence after every earlier fence admitted its unit.
async fn unwind(stop: Checkpoint, slot: u32, shell: Option<&ShellProcess>) {
    let scratch = Scratch::new("startup-unwind");
    let lifecycle = lifecycle(slot);
    let opened = OpenedState::load(
        &scratch.db(),
        || Some(scratch.dir().to_owned()),
        Some(replay()),
    )
    .expect("open and recover the test store");
    let side = Arc::downgrade(&opened.store.side());
    let mut writer = None;
    let mut vault = None;
    let mut job = None;
    let mut fenced = Vec::new();
    let Err(error) = lifecycle.start(
        Mode::Detached,
        opened,
        |_, _, profile| {
            let mut account = held_accounts(profile);
            vault = account.take_release_receipt();
            Ok((account, Arc::default()))
        },
        |point, state| {
            if point == stop {
                if let Some(brain) = state.brain.as_mut() {
                    writer = Some(brain.take_store_close_receipt());
                }
                job.clone_from(&state.jobs);
            }
            let Some(shell) = shell else {
                return if point == stop {
                    Err(BrainError::Process(io::ErrorKind::Interrupted.into()))
                } else {
                    Ok(())
                };
            };
            if point == stop {
                shell.publish(1);
            }
            fenced.push(point);
            refused(shell)
        },
    ) else {
        panic!("the injected failure must stop the startup");
    };
    assert!(
        matches!(error, BrainError::Process(error) if error.kind() == io::ErrorKind::Interrupted),
        "the startup must return the injected error unchanged"
    );
    let _pipes =
        Pipes::create_for_startup_test(slot).expect("both pipe names are reusable after refusal");
    if shell.is_some() {
        let reached = POINTS
            .iter()
            .position(|point| *point == stop)
            .expect("a point")
            + 1;
        assert_eq!(
            fenced,
            POINTS[..reached],
            "each earlier fence admitted one unit"
        );
    }
    if stop == Checkpoint::Open {
        assert!(
            writer.is_none() && vault.is_none(),
            "account and writer were not started"
        );
    } else {
        if stop == Checkpoint::Accounts {
            assert!(writer.is_none(), "the Brain was not built");
        } else {
            tokio::time::timeout(Duration::from_secs(5), writer.expect("writer started"))
                .await
                .expect("the disconnected writer finishes")
                .expect("the writer really closed the store");
        }
        tokio::time::timeout(Duration::from_secs(5), vault.expect("account started"))
            .await
            .expect("the disconnected credential worker finishes")
            .expect("the credential worker released its session");
    }
    assert!(
        side.upgrade().is_none(),
        "no owner retains the opened store"
    );
    assert_profile_free(&scratch).await;
    if stop == Checkpoint::Helpers {
        let mut job = job.expect("helper Job started");
        let job = Arc::get_mut(&mut job).expect("startup released its Job reference");
        assert!(
            !job.is_shut_down(),
            "partial startup does not explicitly shut down the Job"
        );
    } else {
        assert!(job.is_none(), "helper Job was not started");
    }
}

#[tokio::test]
async fn a_loss_after_the_claim_fails_the_next_fence_and_unwinds_like_an_error() {
    for stop in POINTS {
        let shell = ShellProcess::fixture(9, Arc::new(AtomicU8::new(0)));
        assert!(shell.claim_commit().is_some());
        unwind(stop, 4, Some(&shell)).await;
    }
}

#[tokio::test]
async fn a_loss_while_the_state_opens_lets_it_finish_and_refuses_the_accounts() {
    let scratch = Scratch::new("startup-loss-open");
    let shell = ShellProcess::fixture(9, Arc::new(AtomicU8::new(0)));
    assert!(shell.claim_commit().is_some());
    let opened = OpenedState::load(
        &scratch.db(),
        || {
            shell.publish(1);
            Some(scratch.dir().to_owned())
        },
        Some(replay()),
    )
    .expect("the admitted unit recovers the store and loads the settings after the loss");
    let side = Arc::downgrade(&opened.store.side());
    let mut accounts = false;
    let mut fenced = Vec::new();
    let Err(error) = lifecycle(5).start(
        Mode::Detached,
        opened,
        |_, _, _| {
            accounts = true;
            Err(BrainError::Process(io::ErrorKind::Other.into()))
        },
        |point, _| {
            fenced.push(point);
            refused(&shell)
        },
    ) else {
        panic!("the fence after the unit must refuse");
    };
    assert!(
        matches!(error, BrainError::Process(error) if error.kind() == io::ErrorKind::Interrupted)
    );
    assert_eq!(fenced, [Checkpoint::Open]);
    assert!(!accounts, "no accounts worker starts");
    assert!(
        side.upgrade().is_none(),
        "no owner retains the opened store"
    );
    assert_profile_free(&scratch).await;
}

#[tokio::test]
async fn a_loss_while_the_accounts_start_refuses_the_brain() {
    let scratch = Scratch::new("startup-loss-accounts");
    let shell = ShellProcess::fixture(9, Arc::new(AtomicU8::new(0)));
    assert!(shell.claim_commit().is_some());
    let opened = OpenedState::load(
        &scratch.db(),
        || Some(scratch.dir().to_owned()),
        Some(replay()),
    )
    .expect("open and recover the test store");
    let mut vault = None;
    let mut brain = false;
    let mut fenced = Vec::new();
    let Err(error) = lifecycle(6).start(
        Mode::Detached,
        opened,
        |_, _, profile| {
            let mut account = held_accounts(profile);
            vault = account.take_release_receipt();
            shell.publish(1);
            Ok((account, Arc::default()))
        },
        |point, state| {
            brain |= state.brain.is_some();
            fenced.push(point);
            refused(&shell)
        },
    ) else {
        panic!("the fence after the accounts must refuse");
    };
    assert!(
        matches!(error, BrainError::Process(error) if error.kind() == io::ErrorKind::Interrupted)
    );
    assert_eq!(fenced, [Checkpoint::Open, Checkpoint::Accounts]);
    assert!(!brain, "no Brain is built");
    tokio::time::timeout(Duration::from_secs(5), vault.expect("account started"))
        .await
        .expect("the disconnected credential worker finishes")
        .expect("the credential worker released its session");
    assert_profile_free(&scratch).await;
}

const PATIENCE: Duration = Duration::from_secs(60);

const CONFIRMED: Settlement = Settlement {
    runtime: Shutdown {
        quit: Some(Quit::Complete),
        store: Stage::Confirmed,
        settings: Stage::Confirmed,
        claude: Stage::Confirmed,
        account: Stage::Confirmed,
    },
    helpers: Stage::Confirmed,
    item: Stage::Confirmed,
};

#[tokio::test]
async fn scoped_gate_refuses_publication_after_peer_loss() {
    let state = Arc::new(AtomicU8::new(0));
    let peer = ShellProcess::fixture(7, Arc::clone(&state));
    assert!(matches!(check_initiator(Some(&peer)), Ok(())));
    for lost in [1, 2] {
        state.store(lost, std::sync::atomic::Ordering::Release);
        let mut startup = lifecycle(84);
        assert!(matches!(
            startup.publish_to(Some(&peer), |_, _| panic!("published after loss")),
            Err(BrainError::GateIncomplete)
        ));
        assert!(!startup.published);
    }
}

#[test]
fn scoped_gate_seed_has_no_installed_parts_or_claude_lane_to_start() {
    let seed = gate_seed(ThreadId(1));
    let settings = seed.view();
    assert!(settings.onboarded);
    assert!(!seed.claude_code_enabled());
    assert!(!settings.talk_back && !settings.show_screen && !settings.screen_holds);
    assert!(seed.installed().is_empty() && seed.removing().is_empty());
    assert!(seed.default_choice().display().unwrap().is_none());
}

#[test]
fn scoped_gate_requires_a_served_quit_and_every_settlement_receipt() {
    let ended = || Ok(Some(tokio::time::Instant::now() + PATIENCE));
    assert!(matches!(scoped_exit(ended(), CONFIRMED, None), Ok(())));
    assert!(matches!(
        scoped_exit(Ok(None), CONFIRMED, None),
        Err(BrainError::GateIncomplete)
    ));
    assert!(matches!(
        scoped_exit(ended(), CONFIRMED, Some(tokio::time::Instant::now())),
        Err(BrainError::GateIncomplete)
    ));
    for quit in [None, Some(Quit::Incomplete)] {
        let mut settled = CONFIRMED;
        settled.runtime.quit = quit;
        assert!(matches!(
            scoped_exit(ended(), settled, None),
            Err(BrainError::GateIncomplete)
        ));
    }
    let stages: [fn(&mut Settlement) -> &mut Stage; 6] = [
        |s| &mut s.runtime.store,
        |s| &mut s.runtime.settings,
        |s| &mut s.runtime.claude,
        |s| &mut s.runtime.account,
        |s| &mut s.helpers,
        |s| &mut s.item,
    ];
    for value in [
        Stage::Late,
        Stage::Unconfirmed,
        Stage::Failed,
        Stage::Outstanding,
    ] {
        for stage in stages {
            let mut settled = CONFIRMED;
            *stage(&mut settled) = value;
            assert!(
                matches!(
                    scoped_exit(ended(), settled, None),
                    Err(BrainError::GateIncomplete)
                ),
                "{settled:?}"
            );
        }
    }
}

/// A fresh shell starts only once the old one ended, every stage settled and the profile lock
/// was the last one held.
#[tokio::test(start_paused = true)]
async fn a_fresh_shell_starts_only_once_the_whole_restart_barrier_is_shown() {
    let scratch = Scratch::new("startup-restart");
    let mut unsettled = CONFIRMED;
    unsettled.runtime.settings = Stage::Outstanding;
    for (slot, settlement, state, shared, expected, why) in [
        (
            40,
            CONFIRMED,
            ShellProcess::RESTART,
            false,
            true,
            "all of it shown",
        ),
        (41, CONFIRMED, 0, false, false, "the old shell still runs"),
        (
            42,
            unsettled,
            ShellProcess::RESTART,
            false,
            false,
            "a settings write still out",
        ),
        (
            43,
            CONFIRMED,
            ShellProcess::RESTART,
            true,
            false,
            "the profile lock still held",
        ),
    ] {
        let lock = Arc::new(
            SessionLock::try_acquire(&scratch.dir().join(format!("restart-{slot}.lock")))
                .expect("profile lock"),
        );
        let held = shared.then(|| Arc::clone(&lock));
        let mut lifecycle = lifecycle(slot);
        lifecycle.stages.profile = Some(lock);
        let shell = ShellProcess::fixture(7, Arc::new(AtomicU8::new(state)));
        assert_eq!(
            Box::pin(lifecycle.restarts(settlement, Some(shell))).await,
            expected,
            "{why}"
        );
        drop(held);
    }
}

/// Settles a served brain and a real Job, with nothing published.
async fn settled(
    slot: u32,
    ended: Result<Option<tokio::time::Instant>, ipc::IpcError>,
) -> (Settlement, Result<(), BrainError>) {
    let scratch = Scratch::new("startup-settle");
    let mut lifecycle = lifecycle(slot);
    lifecycle.stages.brain = Some(crate::test_support::brain(&scratch, ""));
    lifecycle.stages.jobs = Some(Arc::new(Job::new().expect("helper Job")));
    // Boxed, because the future holds the whole brain. Nothing was published, so a delete
    // would be a bug.
    let settlement =
        Box::pin(lifecycle.settle(&ended, Job::shut_down, |_| panic!("nothing was published")))
            .await;
    (settlement, detached_exit(ended, settlement))
}

/// The helpers' shutdown and the capability's delete fail; neither touches Credential Manager.
#[tokio::test]
async fn a_failed_helper_shutdown_and_delete_are_failed_and_detached_still_exits_0() {
    let scratch = Scratch::new("startup-settle-failed");
    let mut lifecycle = lifecycle(9);
    lifecycle.stages.brain = Some(crate::test_support::brain(&scratch, ""));
    lifecycle.stages.jobs = Some(Arc::new(Job::new().expect("helper Job")));
    lifecycle.published = true;
    let ended = Ok(Some(tokio::time::Instant::now() + PATIENCE));
    let mut deleted = None;
    let settlement = Box::pin(lifecycle.settle(
        &ended,
        |_| Err(io::ErrorKind::TimedOut.into()),
        |session| {
            deleted = Some(session);
            Err(keyring::Error::NoEntry.into())
        },
    ))
    .await;
    assert_eq!(
        settlement,
        Settlement {
            helpers: Stage::Failed,
            item: Stage::Failed,
            ..CONFIRMED
        }
    );
    assert_eq!(deleted, Some(0), "the published session's delete was tried");
    assert!(!lifecycle.published, "a failed delete still unpublishes");
    let exit = detached_exit(ended, settlement);
    assert!(matches!(exit, Ok(())), "{exit:?}");
}

#[tokio::test]
async fn settling_a_quit_reports_each_stage_and_exits_0() {
    let (settlement, exit) = settled(7, Ok(Some(tokio::time::Instant::now() + PATIENCE))).await;
    assert_eq!(settlement, CONFIRMED);
    assert!(matches!(exit, Ok(())), "{exit:?}");
}

#[tokio::test]
async fn settling_a_lost_shell_closes_with_no_quit_and_exits_0() {
    let (settlement, exit) = settled(8, Ok(None)).await;
    assert_eq!(
        settlement,
        Settlement {
            runtime: Shutdown {
                quit: None,
                ..CONFIRMED.runtime
            },
            ..CONFIRMED
        }
    );
    assert!(matches!(exit, Ok(())), "{exit:?}");
}

/// Detached reads none of the stages: an incomplete Quit, a failed helper shutdown or any other
/// stage short of Confirmed still exits 0, and a serving error is still the exit.
#[test]
fn detached_exits_with_the_result_of_serving_whatever_settled() {
    let ended = || Ok(Some(tokio::time::Instant::now()));
    let mut settlements = vec![
        Settlement {
            runtime: Shutdown {
                quit: Some(Quit::Incomplete),
                ..CONFIRMED.runtime
            },
            ..CONFIRMED
        },
        Settlement {
            runtime: Shutdown {
                quit: None,
                ..CONFIRMED.runtime
            },
            ..CONFIRMED
        },
    ];
    let stages: [fn(&mut Settlement) -> &mut Stage; 6] = [
        |settled| &mut settled.runtime.store,
        |settled| &mut settled.runtime.settings,
        |settled| &mut settled.runtime.claude,
        |settled| &mut settled.runtime.account,
        |settled| &mut settled.helpers,
        |settled| &mut settled.item,
    ];
    for value in [Stage::Late, Stage::Failed, Stage::Outstanding] {
        for stage in stages {
            let mut settlement = CONFIRMED;
            *stage(&mut settlement) = value;
            settlements.push(settlement);
        }
    }
    for settlement in settlements {
        assert!(
            matches!(detached_exit(ended(), settlement), Ok(())),
            "{settlement:?}"
        );
        let refused = ipc::IpcError::Accept(io::ErrorKind::BrokenPipe.into());
        assert!(
            matches!(
                detached_exit(Err(refused), settlement),
                Err(BrainError::Ipc(ipc::IpcError::Accept(error))) if error.kind() == io::ErrorKind::BrokenPipe
            ),
            "{settlement:?}"
        );
    }
}

async fn assert_profile_free(scratch: &Scratch) {
    let lock = scratch.dir().join(SESSION_LOCK);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match SessionLock::try_acquire(&lock) {
            Ok(_) => break,
            Err(SessionLockError::Busy) if std::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(error) => panic!("the unwind kept the profile lock: {error}"),
        }
    }
}

#[test]
fn an_unversioned_profile_keeps_its_settings_and_accepts_an_appearance_save() {
    use kumochi_protocol::constants::CONFIG_FILE;
    use kumochi_protocol::message::{AppearanceSettings, Backdrop, KumoRate, Look, SettingsOp};

    let scratch = Scratch::trusted("startup-unversioned-appearance");
    let path = scratch.dir().join(CONFIG_FILE);
    let original = "assistant_name = 'Aster'\nonboarded = true\n";
    let store_path = scratch.dir().join(STORE_FILE);
    let original_thread = {
        let (_profile, mut store) =
            crate::open_profile(&store_path).expect("existing profile store");
        store.recover().expect("prepare the existing store");
        store.main_thread().expect("existing main thread")
    };
    std::fs::write(&path, original).expect("write the existing settings");
    let open = || {
        let lock = Arc::new(
            SessionLock::try_acquire(&scratch.dir().join(SESSION_LOCK)).expect("profile lock"),
        );
        open_state_held(lock, None, Budget::default(), &mut false)
            .expect("open the unversioned profile")
    };
    {
        let mut opened = open();
        assert_eq!(opened.main_thread, original_thread);
        assert_eq!(
            opened.config.view().appearance,
            AppearanceSettings::default()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        let pending = opened
            .config
            .stage(SettingsOp::SetLook(Look::Day))
            .expect("stage Look");
        pending.write().expect("save Look");
        opened.config.commit(pending);
    }

    let reopened = open();
    assert_eq!(reopened.main_thread, original_thread);
    let view = reopened.config.view();
    assert_eq!(view.assistant_name.as_str(), "Aster");
    assert!(view.onboarded);
    assert_eq!(
        view.appearance,
        AppearanceSettings {
            look: Look::Day,
            backdrop: Backdrop::Glass,
            kumo_rate: KumoRate::Balanced,
            dock_width: kumochi_protocol::message::DockWidth::Medium,
        }
    );
}

#[test]
fn an_owed_erase_keeps_the_profile_closed() {
    let scratch = Scratch::trusted("startup-erase-owed");
    let lock = Arc::new(
        crate::platform::SessionLock::try_acquire(&scratch.dir().join(SESSION_LOCK))
            .expect("profile lock"),
    );
    erase::mark(scratch.dir(), erase::Models::Remove).expect("owed");
    let mut acquired = false;

    let opened = open_state_held(lock, None, Budget::default(), &mut acquired);

    assert!(matches!(opened, Err(BrainError::EraseOwed)));
    assert!(!acquired);
    assert!(
        !scratch.dir().join(STORE_FILE).exists(),
        "the store is never made while the erase is owed"
    );
}

/// Each attempt's models choice, in order.
type Attempts = Arc<std::sync::Mutex<Vec<erase::Models>>>;

fn attempted(runs: &Attempts) -> Vec<erase::Models> {
    runs.lock().expect("the attempts").clone()
}

/// A fake erase that records each attempt's models choice before reporting its result.
fn counted_erase(
    runs: &Attempts,
    left: Option<Category>,
) -> impl Fn(&Arc<SessionLock>, erase::Models, &mut erase::Finalization) -> Result<u32, Remaining>
+ Clone
+ Send
+ 'static {
    let counted = Arc::clone(runs);
    move |_: &Arc<SessionLock>, models, _: &mut erase::Finalization| {
        counted.lock().expect("the attempts").push(models);
        let Some(category) = left else {
            return Ok(3);
        };
        let mut remaining = Remaining::default();
        remaining.add(category);
        Err(remaining)
    }
}

fn maintained_profile(scratch: &Scratch) -> Arc<SessionLock> {
    Arc::new(SessionLock::try_acquire(&scratch.dir().join(SESSION_LOCK)).expect("profile lock"))
}

/// Each attempt runs the erase with its own models choice: Try again's reaches it.
#[tokio::test]
async fn each_attempt_runs_the_erase_with_its_models_choice() {
    let scratch = Scratch::trusted("startup-attempt-choice");
    let profile = maintained_profile(&scratch);
    let runs = Attempts::default();
    let erase = counted_erase(&runs, None);
    let mut erase = attempts(&profile, erase);
    assert_eq!(
        ipc::attempt(erase(erase::Models::Remove)).await,
        EraseState::Complete {
            remote_confirmed: false,
            others: 3
        }
    );
    assert_eq!(attempted(&runs), [erase::Models::Remove]);
}

/// A first attempt that leaves nothing goes straight on: no capability is ever published.
#[tokio::test(start_paused = true)]
async fn a_complete_first_attempt_publishes_no_capability() {
    let scratch = Scratch::trusted("startup-maintain-complete");
    let profile = maintained_profile(&scratch);
    let mut lifecycle = lifecycle(60);
    let runs = Attempts::default();
    let erase = counted_erase(&runs, None);
    let maintained = lifecycle
        .maintain(
            &profile,
            erase,
            |_, _| panic!("a complete first attempt publishes nothing"),
            |_| panic!("nothing was published to retract"),
        )
        .await;
    assert!(
        matches!(
            maintained,
            Ok(Some(EraseState::Complete {
                remote_confirmed: false,
                others: 3
            }))
        ),
        "{maintained:?}"
    );
    assert_eq!(
        attempted(&runs),
        [erase::Models::Keep],
        "the first attempt keeps the recorded choice"
    );
    assert!(!lifecycle.published);
}

/// Maintenance publishes only after its first attempt, waits out the no-shell timeout for a shell
/// to ask for Try again, and then retracts exactly that session's capability.
#[tokio::test(start_paused = true)]
async fn maintenance_publishes_after_its_first_attempt_and_retracts_it_when_it_ends() {
    let scratch = Scratch::trusted("startup-maintain-quit");
    let profile = maintained_profile(&scratch);
    let mut lifecycle = lifecycle(61);
    lifecycle.session = 7;
    let runs = Attempts::default();
    let erase = counted_erase(&runs, Some(Category::Logs));
    let published = std::cell::Cell::new(None);
    let deleted = std::cell::Cell::new(None);
    let maintained = tokio::time::timeout(
        Duration::from_secs(60),
        lifecycle.maintain(
            &profile,
            erase,
            |session, _| {
                published.set(Some((
                    session,
                    attempted(&runs).len(),
                    tokio::time::Instant::now(),
                )));
                Ok(())
            },
            |session| {
                deleted.set(Some((session, tokio::time::Instant::now())));
                Ok(())
            },
        ),
    )
    .await
    .expect("maintenance with no shell ends");
    assert!(matches!(maintained, Ok(None)), "{maintained:?}");
    let (session, attempts, at) = published.get().expect("published");
    assert_eq!(
        (session, attempts),
        (7, 1),
        "published for its session after the first attempt"
    );
    let (gone, until) = deleted.get().expect("retracted");
    assert_eq!(gone, 7, "the same session's item is retracted");
    assert_eq!(
        until - at,
        Duration::from_secs(30),
        "a slow shell gets the whole no-shell wait to ask for Try again"
    );
    assert!(!lifecycle.published);
    assert_eq!(
        attempted(&runs),
        [erase::Models::Keep],
        "no shell asked for Try again"
    );
}

/// A full Credential Manager refuses the capability, not the erase: the first attempt has run,
/// and nothing is left published.
#[tokio::test(start_paused = true)]
async fn a_full_credential_store_refuses_only_after_the_first_attempt() {
    let scratch = Scratch::trusted("startup-maintain-full");
    let profile = maintained_profile(&scratch);
    let mut lifecycle = lifecycle(62);
    let runs = Attempts::default();
    let erase = counted_erase(&runs, Some(Category::Connections));
    let refused_after = std::cell::Cell::new(None);
    let maintained = lifecycle
        .maintain(
            &profile,
            erase,
            |_, _| {
                const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
                refused_after.set(Some(attempted(&runs).len()));
                Err(
                    keyring::Error::PlatformFailure(Box::new(keyring::windows::Error(
                        ERROR_NOT_ENOUGH_MEMORY,
                    )))
                    .into(),
                )
            },
            |_| panic!("nothing was published to retract"),
        )
        .await;
    assert!(
        matches!(maintained, Err(BrainError::CredentialStoreFull)),
        "{maintained:?}"
    );
    assert_eq!(
        refused_after.get(),
        Some(1),
        "the refusal came after the first attempt"
    );
    assert_eq!(attempted(&runs), [erase::Models::Keep]);
    assert!(!lifecycle.published);
}

/// Setup's script reads these numbers: Kumochi open, or done with a bit for each thing left. Done is
/// more than any normal start can end with, and what isn't known has no code of its own.
#[test]
fn an_uninstall_ends_with_the_code_its_script_reads() {
    use crate::erase::uninstall::{Left, Stopped};

    assert_eq!(uninstall_code(Err(Stopped::Open)), Some(3));
    assert_eq!(uninstall_code(Err(Stopped::Unknown)), None);
    let mut left = Left::default();
    assert_eq!(uninstall_code(Ok(left)), Some(1024));
    left.remaining.add(Category::Connections);
    left.remaining.add(Category::Other);
    left.others = 2;
    assert_eq!(uninstall_code(Ok(left)), Some(1024 + 2 + 64 + 128));
    left.owed = true;
    assert_eq!(uninstall_code(Ok(left)), Some(1024 + 2 + 64 + 128 + 256));
}

/// Without this account's own settings folder nothing may delete the rest, and removing the
/// connections doesn't need it. A local folder that isn't the account's is refused for both.
#[test]
fn an_uninstall_refuses_folders_that_are_not_the_accounts() {
    let local = Path::new(r"C:\Users\me\AppData\Local\Kumochi");
    let roaming = || Some(PathBuf::from(r"C:\Users\me\AppData\Roaming\Kumochi"));
    let admitted = |scope, claude: &str, settings| {
        uninstall_profile(local, scope, claude.into(), settings).is_some()
    };
    let own = r"C:\Users\me\AppData\Local\Kumochi";
    assert!(admitted(Scope::Everything, own, roaming()));
    assert!(!admitted(Scope::Everything, own, None));
    assert!(admitted(Scope::Connections, own, None));
    for scope in [Scope::Connections, Scope::Everything] {
        assert!(!admitted(scope, r"D:\Elsewhere\Kumochi", roaming()));
    }
}

/// The start gate names a refused folder chain apart from markers it can't trust, so the shell
/// can say which folder to fix (OSC-2124: both ended the brain with exit 1 and no cause).
/// Mutations: answer `EraseOwed` for a refused chain; answer `FolderUntrusted` for the markers.
#[test]
fn the_start_gate_names_a_refused_chain_apart_from_untrusted_markers() {
    use crate::erase::Models;

    let scratch = Scratch::trusted("gate-refusal");
    let parent = scratch.dir().join("parent");
    let local = parent.join("local");
    std::fs::create_dir_all(&local).expect("a profile folder");
    for models in [Models::Keep, Models::Remove] {
        erase::mark(&local, models).expect("a marker for each choice");
    }
    assert!(erase::owed(&local).is_err(), "both choices are marked");
    assert!(matches!(gate_refusal(&local), BrainError::EraseOwed));

    platform::set_dacl(&parent, |user| {
        format!("D:P(A;OICI;FA;;;{user})(A;;FA;;;WD)")
    });
    let refused = gate_refusal(&local);
    platform::set_dacl(&parent, |user| format!("D:P(A;OICI;FA;;;{user})"));
    assert!(matches!(refused, BrainError::FolderUntrusted));
}
