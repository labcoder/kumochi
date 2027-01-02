use std::io;
use std::sync::{Arc, Weak, mpsc};
use std::time::Duration;

use kumochi_protocol::constants::SESSION_LOCK;
use kumochi_protocol::message::CAPABILITY_LEN;
use tokio::time::timeout;

use super::fixture::{Holding, LoseAt, Script, Scripted, Slot, Start, run_on_fixtures};
use super::*;
use crate::platform::SessionLockError;
use crate::runtime::REFUSE_SPAWN;
use crate::startup::custody::SessionCustody;
use crate::startup::instance::Added;
use crate::test_support::Scratch;

const PATIENCE: Duration = Duration::from_secs(60);

/// An idle attempt settles without an item call, so none is made.
struct NoItem;

impl InstanceStore for NoItem {
    type Error = std::convert::Infallible;
    fn add(&self, _: &[u8; CAPABILITY_LEN]) -> Result<Added, Self::Error> {
        unreachable!("an idle attempt adds no item")
    }
    fn inspect(&self) -> Result<(), Self::Error> {
        unreachable!("an idle attempt inspects no item")
    }
    fn update(&self, _: &[u8; CAPABILITY_LEN]) -> Result<(), Self::Error> {
        unreachable!("an idle attempt updates no item")
    }
    fn read(&self, _: &mut [u8; CAPABILITY_LEN]) -> Result<(), Self::Error> {
        unreachable!("an idle attempt reads no item")
    }
    fn delete(&self) -> Result<(), Self::Error> {
        unreachable!("an idle attempt deletes no item")
    }
}

/// A root whose attempt holds a token custody, and a watch on that custody.
fn root() -> (Root<NoItem>, Weak<()>) {
    let token = Arc::new(());
    let custody = Arc::downgrade(&token);
    let mut root = Root::new();
    root.instance = Some(InstanceAttempt::new(
        SessionCustody::fixture(token),
        Arc::new(NoItem),
    ));
    (root, custody)
}

/// Fails the start at `stop`, if any.
fn fail_at(
    stop: Option<Checkpoint>,
) -> impl FnMut(Checkpoint, &mut Stages) -> Result<(), BrainError> {
    move |point, _| {
        if Some(point) == stop {
            Err(BrainError::Process(io::ErrorKind::Interrupted.into()))
        } else {
            Ok(())
        }
    }
}

const SETTLED: Settled = Settled {
    runtime: Shutdown {
        quit: None,
        store: Stage::Unconfirmed,
        settings: Stage::Confirmed,
        claude: Stage::Confirmed,
        account: Stage::Confirmed,
    },
    helpers: Stage::Confirmed,
    item: Stage::Confirmed,
};

/// Fails a root's start after its accounts started, at `stop` or else in `Brain::new`, and
/// checks that settling waits for the credential thread's release before custody drops.
async fn assert_settles_after_the_release(name: &str, stop: Option<Checkpoint>) {
    let scratch = Scratch::new(name);
    let lock = scratch.dir().join(SESSION_LOCK);
    let (mut root, custody) = root();
    let (mut pre, mut holding) = Scripted::new(&scratch, Start::Held);
    REFUSE_SPAWN.set(stop.is_none());
    let Err(error) = root.start(&mut pre, fail_at(stop)) else {
        panic!("the injected failure must stop the start");
    };
    match stop {
        Some(_) => assert!(
            matches!(&error, BrainError::Process(error) if error.kind() == io::ErrorKind::Interrupted),
            "{error:?}"
        ),
        None => assert!(
            matches!(&error, BrainError::StoreThread(error) if error.kind() == io::ErrorKind::Other),
            "{error:?}"
        ),
    }
    assert!(root.stages.brain.is_none(), "no Brain was built");
    let settle = root.settle(None, ());
    tokio::pin!(settle);
    timeout(PATIENCE, async {
        tokio::select! {
            biased;
            settled = &mut settle => panic!("settled before the credential thread let go: {settled:?}"),
            entered = holding.entered.recv() => entered.expect("the credential thread ends"),
        }
    })
    .await
    .expect("the credential thread reaches its release");
    assert!(
        timeout(Duration::ZERO, &mut settle).await.is_err(),
        "settling waits for the held credential thread"
    );
    assert!(
        matches!(SessionLock::try_acquire(&lock), Err(SessionLockError::Busy)),
        "a contender is refused while the release is held"
    );
    assert!(custody.upgrade().is_some(), "custody outlives the release");
    holding
        .free
        .send(())
        .expect("the credential thread waits for its release");
    let settled = timeout(PATIENCE, settle)
        .await
        .expect("settling ends once the release is free");
    assert_eq!(
        settled, SETTLED,
        "the accounts close in time and the raw store stays unconfirmed"
    );
    assert!(custody.upgrade().is_none(), "custody drops at settlement");
    drop(SessionLock::try_acquire(&lock).expect("the profile is free once settled"));
}

#[tokio::test]
async fn a_failed_accounts_checkpoint_closes_the_accounts_before_custody_drops() {
    Box::pin(assert_settles_after_the_release(
        "root-accounts-checkpoint",
        Some(Checkpoint::Accounts),
    ))
    .await;
}

#[tokio::test]
async fn a_failed_brain_constructor_returns_the_accounts_to_close_before_custody_drops() {
    Box::pin(assert_settles_after_the_release("root-brain-new", None)).await;
}

/// The worker starts and its load fails as `start` makes it; the start returns only once that
/// worker has let go, so nothing it held is left for settlement to miss.
async fn assert_start_waits_for_the_worker(name: &str, start: Start, kind: io::ErrorKind) {
    let scratch = Scratch::new(name);
    let lock = scratch.dir().join(SESSION_LOCK);
    let (mut root, custody) = root();
    let (mut pre, holding) = Scripted::new(&scratch, start);
    let (returned_tx, returned) = mpsc::channel();
    let watcher = std::thread::spawn({
        let Holding { mut entered, free } = holding;
        let lock = lock.clone();
        move || {
            entered.blocking_recv().expect("the credential thread ends");
            assert!(
                matches!(SessionLock::try_acquire(&lock), Err(SessionLockError::Busy)),
                "a contender is refused while the worker is held"
            );
            assert!(custody.upgrade().is_some(), "custody outlives the worker");
            assert_eq!(
                returned.recv_timeout(Duration::from_millis(500)),
                Err(mpsc::RecvTimeoutError::Timeout),
                "the start waits for the held worker"
            );
            free.send(()).expect("the worker waits for its release");
            custody
        }
    });
    let started = root.start(&mut pre, |_, _| Ok(()));
    returned_tx.send(()).ok();
    let Err(error) = started else {
        panic!("a failed load must stop the start");
    };
    assert!(
        matches!(&error, BrainError::Process(error) if error.kind() == kind),
        "{error:?}"
    );
    let custody = watcher.join().expect("the watcher's checks hold");
    let settled = timeout(PATIENCE, Box::pin(root.settle(None, ())))
        .await
        .expect("settling has nothing to wait for");
    assert_eq!(
        settled, SETTLED,
        "no accounts are left to close, and the opened store stays unconfirmed"
    );
    assert!(custody.upgrade().is_none(), "custody drops at settlement");
    drop(SessionLock::try_acquire(&lock).expect("the profile is free once settled"));
}

#[tokio::test]
async fn a_refused_startup_load_returns_only_after_its_worker_let_go() {
    Box::pin(assert_start_waits_for_the_worker(
        "root-unsupported-load",
        Start::Unsupported,
        io::ErrorKind::Unsupported,
    ))
    .await;
}

/// The worker's own unwind drops the vault before the start hears it stopped.
#[tokio::test]
async fn a_panicked_startup_load_returns_only_after_its_worker_let_go() {
    Box::pin(assert_start_waits_for_the_worker(
        "root-panicked-load",
        Start::Panics,
        io::ErrorKind::Other,
    ))
    .await;
}

/// An open refused before it holds a store leaves nothing to confirm.
#[tokio::test]
async fn an_open_refused_before_the_store_settles_it_confirmed() {
    let scratch = Scratch::new("root-open-busy");
    std::fs::create_dir_all(scratch.dir()).expect("scratch folder");
    let held = SessionLock::try_acquire(&scratch.dir().join(SESSION_LOCK)).expect("the lock");
    let (mut root, _) = root();
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    let Err(error) = root.start(&mut pre, fail_at(None)) else {
        panic!("a busy profile must stop the start");
    };
    assert!(matches!(error, BrainError::ProfileBusy), "{error:?}");
    let settled = Box::pin(root.settle(None, ())).await;
    assert_eq!(
        settled.runtime.store,
        Stage::Confirmed,
        "no store was opened: {settled:?}"
    );
    drop(held);
}

#[tokio::test]
async fn a_retired_store_refuses_before_sqlite_and_settles_confirmed() {
    let scratch = Scratch::new("root-open-retired");
    std::fs::create_dir(scratch.dir()).expect("scratch folder");
    let mut old = scratch.db().into_os_string();
    old.push(".purge-old");
    std::fs::write(&old, b"old copy").expect("a purge's old copy");
    let (mut root, _) = root();
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    assert!(matches!(
        root.start(&mut pre, fail_at(None)),
        Err(BrainError::Store(crate::store::StoreError::Retired))
    ));
    let settled = Box::pin(root.settle(None, ())).await;
    assert_eq!(settled.runtime.store, Stage::Confirmed);
    let pair = FakePair::default();
    assert_eq!(
        staged(&pair, &live(), later(), &mut pre).await,
        Err(ParentBoundError::Retired)
    );
    assert_eq!(pair.reached(), 2, "admitted, never served");
    assert!(!scratch.db().exists());
    assert_eq!(std::fs::read(old).unwrap(), b"old copy");
}

#[tokio::test]
async fn a_possible_erase_refuses_after_admission_without_opening_the_store() {
    let scratch = Scratch::new("root-erase-owed");
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    pre.open_error = Some(BrainError::EraseOwed);
    let pair = FakePair::default();
    assert_eq!(
        staged(&pair, &live(), later(), &mut pre).await,
        Err(ParentBoundError::EraseOwed)
    );
    assert_eq!(pair.reached(), 2, "admitted, never served");
    assert!(!scratch.db().exists());
}

/// Only an erase the markers confirm ends the start as owed (80). A read that failed confirms
/// nothing, so it's custody's refusal (76), never owed and never nothing owed. Mutation: map a
/// failed read to owed.
#[test]
fn only_a_confirmed_erase_refuses_as_owed() {
    use crate::platform::Untrusted;

    assert!(matches!(erase_gate(&Ok::<Option<()>, _>(None)), Ok(())));
    assert!(matches!(
        erase_gate(&Ok(Some(()))),
        Err(BrainError::EraseOwed)
    ));
    for error in [
        Untrusted::Missing,
        Untrusted::Reparse,
        Untrusted::Unsafe,
        Untrusted::Io,
    ] {
        assert!(
            matches!(
                erase_gate::<()>(&Err(error)),
                Err(BrainError::Store(StoreError::Folder(refused)))
                    if refused.kind() == io::ErrorKind::AlreadyExists
            ),
            "{error:?}"
        );
    }
}

#[tokio::test]
async fn an_owed_erase_refuses_at_the_gate_before_the_log_or_the_store() {
    let scratch = Scratch::new("root-erase-gate");
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    pre.clear_error = Some(BrainError::EraseOwed);
    let pair = FakePair::default();
    assert_eq!(
        staged(&pair, &live(), later(), &mut pre).await,
        Err(ParentBoundError::EraseOwed)
    );
    assert_eq!(pre.calls, ["clear"]);
    assert_eq!(pair.reached(), 2, "admitted, never served");
    assert!(!scratch.dir().exists(), "no log and no store");
}

#[tokio::test]
async fn a_busy_profile_refuses_before_any_stage_with_nothing_made() {
    let scratch = Scratch::new("root-busy");
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    let pair = FakePair::default();
    let ran = Box::pin(run(
        pair.clone(),
        &live(),
        later(),
        &mut pre,
        || Err(CustodyError::Busy),
        || Ok(Slot::default()),
    ))
    .await;
    assert_eq!(ran, Err(ParentBoundError::Busy));
    assert!(pre.calls.is_empty(), "{:?}", pre.calls);
    assert_eq!(pair.reached(), 0, "no READY");
    assert!(!scratch.dir().exists(), "nothing made");
}

/// This test process isn't signed for the brain's Keychain group, so the platform's own admission
/// refuses it before custody looks up, makes or locks any folder.
#[tokio::test]
async fn a_process_without_the_entitlement_refuses_before_custody() {
    let scratch = Scratch::new("root-unentitled");
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    let pair = FakePair::default();
    let ran = Box::pin(run(
        pair.clone(),
        &live(),
        later(),
        &mut pre,
        || panic!("no folder lookup"),
        crate::platform::InstanceItem::admit,
    ))
    .await;
    assert_eq!(ran, Err(ParentBoundError::Refused));
    assert!(pre.calls.is_empty(), "{:?}", pre.calls);
    assert_eq!(pair.reached(), 0, "no READY");
}

/// A started logger's stand-in: when it's dropped, reports whether that was on the test's own
/// thread and whether custody was still held.
struct Witness {
    test: std::thread::ThreadId,
    custody: Weak<()>,
    dropped: mpsc::Sender<(bool, bool)>,
}

impl Witness {
    fn new(custody: Weak<()>) -> (Self, mpsc::Receiver<(bool, bool)>) {
        let (dropped, seen) = mpsc::channel();
        let test = std::thread::current().id();
        (
            Self {
                test,
                custody,
                dropped,
            },
            seen,
        )
    }
}

impl Drop for Witness {
    fn drop(&mut self) {
        let here = std::thread::current().id() == self.test;
        self.dropped
            .send((here, self.custody.upgrade().is_some()))
            .ok();
    }
}

/// The parent is lost while the log starts: the fence after the log refuses, nothing opens, and
/// the finished logger closes at settlement, after custody and off the dispatcher. Mutations: no
/// fence after the log; close the logger in place.
#[tokio::test]
async fn a_loss_during_a_slow_log_start_opens_nothing_and_closes_the_logger() {
    let scratch = Scratch::new("root-slow-log");
    let shell = live();
    let token = Arc::new(());
    let (witness, seen) = Witness::new(Arc::downgrade(&token));
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    let lost = shell.clone();
    pre.log_start = Some(Box::new(move || {
        assert!(!lost.publish(1), "the claim came first");
        let started: Box<dyn Send> = Box::new(witness);
        Ok(started)
    }));
    let pair = FakePair::default();
    let ran = Box::pin(run(
        pair.clone(),
        &shell,
        later(),
        &mut pre,
        || Ok(SessionCustody::fixture(token)),
        || Ok(Slot::default()),
    ))
    .await;
    assert_eq!(ran, Err(ParentBoundError::Refused));
    assert_eq!(pre.calls, ["clear", "log"]);
    assert_eq!(pair.reached(), 2, "admitted, never served");
    assert!(!scratch.db().exists(), "no store opened");
    assert_eq!(
        seen.try_recv(),
        Ok((false, false)),
        "closed off the dispatcher, after custody"
    );
}

/// The pair's legs close as the log starts: the stage fence refuses before the start, so no jobs
/// open. Mutation: check the legs only at admission.
#[tokio::test]
async fn a_pair_closed_during_the_log_start_refuses_before_the_start() {
    let scratch = Scratch::new("root-leg-closed");
    let shell = live();
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    let pair = FakePair::default();
    let closed = Arc::clone(&pair.closed);
    pre.log_start = Some(Box::new(move || {
        closed.store(true, std::sync::atomic::Ordering::SeqCst);
        let started: Box<dyn Send> = Box::new(());
        Ok(started)
    }));
    let ran = Box::pin(run(
        pair.clone(),
        &shell,
        later(),
        &mut pre,
        || Ok(SessionCustody::fixture(Arc::new(()))),
        || Ok(Slot::default()),
    ))
    .await;
    assert_eq!(ran, Err(ParentBoundError::Refused));
    assert_eq!(pre.calls, ["clear", "log"], "the start never ran");
    assert_eq!(pair.reached(), 2, "admitted, never served");
}

/// The pair's legs close during the erase check: the fence after the clear refuses before the
/// log, so nothing starts. Mutation: start the log with no fence after the clear.
#[tokio::test]
async fn a_pair_closed_during_the_erase_check_refuses_before_the_log() {
    let scratch = Scratch::new("root-leg-closed-clear");
    let shell = live();
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    let pair = FakePair::default();
    let closed = Arc::clone(&pair.closed);
    pre.clear_run = Some(Box::new(move || {
        closed.store(true, std::sync::atomic::Ordering::SeqCst);
    }));
    let ran = Box::pin(run(
        pair.clone(),
        &shell,
        later(),
        &mut pre,
        || Ok(SessionCustody::fixture(Arc::new(()))),
        || Ok(Slot::default()),
    ))
    .await;
    assert_eq!(ran, Err(ParentBoundError::Refused));
    assert_eq!(pre.calls, ["clear"], "the log never ran");
    assert_eq!(pair.reached(), 2, "admitted, never served");
}

/// A raw leg close while the parent still lives refuses before custody or the store opens. The
/// fixture is the shell's own pair, SIGPIPE suppression included.
#[cfg(unix)]
#[tokio::test]
async fn a_closed_pair_refuses_before_custody() {
    let scratch = Scratch::new("root-pair-closed");
    let shell = live();
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    let (pair, [control, data]) = crate::platform::inherited();
    drop(control);
    drop(data);
    let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let witnessed = Arc::clone(&opened);
    let ran = Box::pin(run(
        pair,
        &shell,
        later(),
        &mut pre,
        move || {
            witnessed.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(SessionCustody::fixture(Arc::new(())))
        },
        || Ok(Slot::default()),
    ))
    .await;
    assert_eq!(ran, Err(ParentBoundError::Refused));
    assert!(
        !opened.load(std::sync::atomic::Ordering::SeqCst),
        "custody never ran"
    );
    assert!(pre.calls.is_empty(), "no stage ran");
}

/// A start whose await is dropped before its logger is ready still closes that logger, on the
/// blocking thread. Mutation: run the start on the dispatcher.
#[tokio::test]
async fn an_abandoned_log_start_closes_its_logger_off_the_dispatcher() {
    let scratch = Scratch::new("root-abandoned-log");
    let (witness, seen) = Witness::new(Weak::new());
    let (entered_tx, entered) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    pre.log_start = Some(Box::new(move || {
        entered_tx.send(()).ok();
        released.recv_timeout(PATIENCE).ok();
        let started: Box<dyn Send> = Box::new(witness);
        Ok(started)
    }));
    let (pair, shell) = (FakePair::default(), live());
    let mut running = Box::pin(staged(&pair, &shell, later(), &mut pre));
    let waiting = tokio::task::spawn_blocking(move || entered.recv_timeout(PATIENCE));
    timeout(PATIENCE, async {
        tokio::select! {
            ran = &mut running => panic!("the log start is held: {ran:?}"),
            heard = waiting => heard.expect("the listener").expect("the start entered"),
        }
    })
    .await
    .expect("the start enters in time");
    drop(running);
    release.send(()).expect("the start waits");
    assert_eq!(
        seen.recv_timeout(PATIENCE),
        Ok((false, false)),
        "closed on the blocking thread"
    );
}

/// A logger already handed over when its wait is dropped closes on a blocking thread, not on the
/// dispatcher that dropped the wait. Mutation: `Claim` drops nothing itself.
#[tokio::test]
async fn a_logger_sent_to_a_dropped_wait_closes_off_the_dispatcher() {
    let (witness, seen) = Witness::new(Weak::new());
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let started: Box<dyn Send> = Box::new(witness);
    assert!(sender.send(Ok(started)).is_ok(), "the wait is open");
    drop(Claim(receiver));
    assert_eq!(
        seen.recv_timeout(PATIENCE),
        Ok((false, false)),
        "closed on a blocking thread"
    );
}

/// History another connection holds is a busy profile, which the shell shows as such.
#[tokio::test]
async fn a_shared_store_refuses_as_busy_after_admission() {
    let scratch = Scratch::new("root-store-shared");
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    pre.open_error = Some(BrainError::ProfileBusy);
    let pair = FakePair::default();
    assert_eq!(
        staged(&pair, &live(), later(), &mut pre).await,
        Err(ParentBoundError::Busy)
    );
    assert_eq!(pair.reached(), 2, "admitted, never served");
}

/// An open that fails after SQLite opened has dropped a raw store, which nothing confirms.
#[tokio::test]
async fn an_open_failed_after_the_store_settles_it_unconfirmed() {
    let scratch = Scratch::new("root-open-recovery");
    std::fs::create_dir_all(scratch.dir()).expect("scratch folder");
    drop(crate::store::Store::open(&scratch.db()).expect("a first open"));
    rusqlite::Connection::open(scratch.db())
        .expect("raw open")
        .execute_batch("DROP TABLE threads;")
        .expect("recovery's table goes");
    let (mut root, _) = root();
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    let Err(error) = root.start(&mut pre, fail_at(None)) else {
        panic!("a failed recovery must stop the start");
    };
    assert!(matches!(error, BrainError::Store(_)), "{error:?}");
    let settled = Box::pin(root.settle(None, ())).await;
    assert_eq!(
        settled.runtime.store,
        Stage::Unconfirmed,
        "the store opened before recovery failed: {settled:?}"
    );
}

/// A store SQLite opened but whose schema is newer than this build's is still a raw store.
#[tokio::test]
async fn an_open_refused_during_the_stores_setup_settles_it_unconfirmed() {
    let scratch = Scratch::new("root-open-schema");
    std::fs::create_dir_all(scratch.dir()).expect("scratch folder");
    drop(crate::store::Store::open(&scratch.db()).expect("a first open"));
    rusqlite::Connection::open(scratch.db())
        .expect("raw open")
        .execute_batch("PRAGMA user_version = 999;")
        .expect("a newer build's schema");
    let (mut root, _) = root();
    let (mut pre, _holding) = Scripted::new(&scratch, Start::Held);
    let Err(error) = root.start(&mut pre, fail_at(None)) else {
        panic!("a newer schema must stop the start");
    };
    assert!(matches!(error, BrainError::Store(_)), "{error:?}");
    let settled = Box::pin(root.settle(None, ())).await;
    assert_eq!(
        settled.runtime.store,
        Stage::Unconfirmed,
        "SQLite opened before the setup failed: {settled:?}"
    );
}

#[test]
fn ordinary_is_ready_only_where_parent_bound_is_supported() {
    let expected = if platform::supports(Mode::ParentBound) {
        Ok(())
    } else {
        Err(NotReady)
    };
    assert_eq!(
        Ordinary::production(StartMode::Normal.into()).ready(),
        expected
    );
}

/// Production's budget with no live-budget variable, as the Mac shell starts the brain: run in a
/// child without the runner's variable. Mutation: leave the cap in.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn an_ordinary_start_allows_every_model_request_of_one_run() {
    if crate::test_support::ran_in_child(
        "startup::parent_bound::tests::an_ordinary_start_allows_every_model_request_of_one_run",
    ) {
        return;
    }
    let ordinary = Ordinary::production(StartMode::Normal.into());
    let shared = ordinary.budget.clone();
    // OSC-1795's shape: the drawing round, then the round carrying its tool result.
    assert!(ordinary.budget.reserve(), "the drawing round");
    assert!(shared.reserve(), "the round carrying the tool result");
    for round in 3..=10 {
        assert!(shared.reserve(), "round {round}");
    }
}

/// A pair that records how far it was driven: 1 once keyed, 2 once greeted, 3 once served, when
/// serving ends as `ends`; `end` sets its session cell, as a live session does when it ends.
#[derive(Clone)]
struct FakePair {
    reached: Arc<std::sync::atomic::AtomicU8>,
    ends: Ended,
    cell: Arc<watch::Sender<bool>>,
    /// Whether the pair's legs are closed, as the stage test sets it.
    closed: Arc<std::sync::atomic::AtomicBool>,
}

impl Default for FakePair {
    fn default() -> Self {
        Self::ending(Ended::Lost)
    }
}

impl FakePair {
    fn ending(ends: Ended) -> Self {
        Self {
            reached: Arc::default(),
            ends,
            cell: Arc::new(watch::channel(false).0),
            closed: Arc::default(),
        }
    }

    fn end(&self) {
        self.cell.send_replace(true);
    }

    fn reached(&self) -> u8 {
        self.reached.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn reach(&self, step: u8) {
        self.reached
            .store(step, std::sync::atomic::Ordering::SeqCst);
    }
}

impl AdmissionPair for FakePair {
    type Keyed = Self;
    type Greeted = Self;

    fn key(self, _: &[u8; CAPABILITY_LEN]) -> Option<Self> {
        self.reach(1);
        Some(self)
    }

    fn admit(
        keyed: Self,
        _: &ShellProcess,
        _: Instant,
        reserve: impl FnOnce() -> IssueSession,
    ) -> impl Future<Output = Option<Self>> {
        reserve();
        keyed.reach(2);
        std::future::ready(Some(keyed))
    }

    /// This fake's inherited pair is always open; only the greeted one can close.
    fn closed(_: &Self) -> bool {
        false
    }

    fn closed_greeted(greeted: &Self) -> bool {
        greeted.closed.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn cell(greeted: &Self) -> watch::Receiver<bool> {
        greeted.cell.subscribe()
    }

    fn serve(
        greeted: &mut Self,
        _: &mut Brain,
        _: Terminal,
        _: &ShellProcess,
        _: Instant,
    ) -> impl Future<Output = Ended> {
        greeted.reach(3);
        std::future::ready(greeted.ends)
    }
}

fn live() -> ShellProcess {
    ShellProcess::fixture(1, Arc::new(std::sync::atomic::AtomicU8::new(0)))
}

fn later() -> Instant {
    Instant::now() + PATIENCE
}

#[tokio::test]
async fn admission_fences_again_after_custody_before_the_item() {
    let shell = live();
    let token = Arc::new(());
    let custody = Arc::downgrade(&token);
    let pair = FakePair::default();
    let mut root = Root::<Slot>::new();
    let admitted = Box::pin(root.admit(
        pair.clone(),
        &shell,
        later(),
        || {
            assert!(shell.publish(1), "the loss lands while custody is taken");
            Ok(SessionCustody::fixture(token))
        },
        || Ok(Slot::default()),
    ))
    .await;
    assert!(matches!(admitted, Err(ParentBoundError::Refused)));
    assert_eq!(pair.reached(), 0, "no READY");
    assert!(custody.upgrade().is_none(), "the unused custody is let go");
    assert_eq!(Box::pin(root.settle(None, ())).await.item, Stage::Confirmed);
}

#[tokio::test]
async fn a_second_admission_after_a_refusal_refuses_without_running_anything() {
    let lost = live();
    assert!(lost.publish(1));
    let mut root = Root::<Slot>::new();
    let first = Box::pin(root.admit(
        FakePair::default(),
        &lost,
        later(),
        || panic!("no custody after a loss"),
        || panic!("no item after a loss"),
    ))
    .await;
    assert!(matches!(first, Err(ParentBoundError::Refused)));
    let pair = FakePair::default();
    let second = Box::pin(root.admit(
        pair.clone(),
        &live(),
        later(),
        || panic!("a second admission takes no custody"),
        || panic!("a second admission makes no item"),
    ))
    .await;
    assert!(matches!(second, Err(ParentBoundError::Refused)));
    assert_eq!(pair.reached(), 0);
    assert_eq!(Box::pin(root.settle(None, ())).await.item, Stage::Confirmed);
}

/// Starts an admission whose add the slot holds, waits for that add to enter, then drops it.
async fn dropped_mid_publish(
    root: &mut Root<Slot>,
    slot: &Slot,
    token: Arc<()>,
) -> mpsc::Sender<()> {
    let (entered, release) = slot.hold_add();
    let shell = live();
    let mut admitting = Box::pin(root.admit(
        FakePair::default(),
        &shell,
        later(),
        || Ok(SessionCustody::fixture(token)),
        || Ok(slot.clone()),
    ));
    let waiting = tokio::task::spawn_blocking(move || entered.recv_timeout(PATIENCE));
    timeout(PATIENCE, async {
        tokio::select! {
            _ = &mut admitting => panic!("the add is held"),
            heard = waiting => heard.expect("the listener").expect("the add entered"),
        }
    })
    .await
    .expect("the add enters in time");
    release
}

#[tokio::test]
async fn custody_outlives_an_admission_dropped_during_publish_until_settlement() {
    let slot = Slot::default();
    let token = Arc::new(());
    let custody = Arc::downgrade(&token);
    let mut root = Root::new();
    let release = dropped_mid_publish(&mut root, &slot, token).await;
    assert!(
        custody.upgrade().is_some(),
        "custody is held while the add is out"
    );
    release.send(()).expect("the add waits");
    assert_eq!(Box::pin(root.settle(None, ())).await.item, Stage::Confirmed);
    assert!(!slot.present(), "settlement deleted what the add wrote");
    assert!(custody.upgrade().is_none(), "settlement let custody go");
}

#[tokio::test]
async fn a_second_admission_after_a_cancelled_one_leaves_its_attempt_alone() {
    let slot = Slot::default();
    let token = Arc::new(());
    let custody = Arc::downgrade(&token);
    let mut root = Root::new();
    let release = dropped_mid_publish(&mut root, &slot, token).await;
    let pair = FakePair::default();
    let second = Box::pin(root.admit(
        pair.clone(),
        &live(),
        later(),
        || panic!("a second admission takes no custody"),
        || panic!("a second admission makes no item"),
    ))
    .await;
    assert!(matches!(second, Err(ParentBoundError::Refused)));
    assert_eq!(pair.reached(), 0);
    assert!(
        custody.upgrade().is_some(),
        "the first attempt still holds custody"
    );
    release.send(()).expect("the add waits");
    assert_eq!(Box::pin(root.settle(None, ())).await.item, Stage::Confirmed);
    assert!(!slot.present());
    assert!(custody.upgrade().is_none());
}

/// What a full run on the fixtures left: its result, the stages it ran, the item and custody.
struct Ran {
    result: Result<(), ParentBoundError>,
    calls: Vec<&'static str>,
    pair: FakePair,
    item: Slot,
    custody: Weak<()>,
}

/// Admits a fake pair on a live shell, runs the scripted stages, serves until `ends`, then settles.
async fn run_to(name: &str, ends: Ended, lose: Option<LoseAt>) -> Ran {
    let scratch = Scratch::new(name);
    let shell = live();
    let item = Slot::default();
    let token = Arc::new(());
    let custody = Arc::downgrade(&token);
    let pair = FakePair::ending(ends);
    let (result, calls) = timeout(
        PATIENCE,
        run_on_fixtures(
            &scratch,
            pair.clone(),
            &shell,
            later(),
            item.clone(),
            SessionCustody::fixture(token),
            Script {
                lose,
                ..Script::default()
            },
        ),
    )
    .await
    .expect("the run settles");
    Ran {
        result,
        calls,
        pair,
        item,
        custody,
    }
}

const STAGES: [&str; 5] = ["clear", "log", "open", "accounts", "containment"];

#[tokio::test]
#[cfg(target_os = "macos")]
async fn the_mac_switch_stops_attachment_before_a_scripted_start_hands_claude_its_budget() {
    assert_eq!(platform::claude_mode(), None);
    let scratch = Scratch::new("pb-claude-disabled");
    let (mut pre, holding) = Scripted::new(&scratch, Start::Held);
    drop(holding);
    pre.helpers = Some(HelpersGate::open(Box::new(|| None), Duration::from_millis(5)).unwrap());
    pre.claude_budget.set(Some(Budget::limited(Some(1))));
    let pair = FakePair::ending(Ended::Quit { deadline: later() });
    assert_eq!(staged(&pair, &live(), later(), &mut pre).await, Ok(()));
    assert_eq!(pair.reached(), 3);
    assert_eq!(pre.calls, STAGES);
    assert!(pre.helpers.is_none());
    assert!(pre.claude_budget.take().is_some());
}

#[tokio::test]
async fn the_started_root_passes_on_the_account_workers_live_vault_flag() {
    let scratch = Scratch::new("pb-claude-vault");
    let (mut root, _) = root();
    let (mut pre, holding) = Scripted::new(&scratch, Start::Held);
    drop(holding);
    let held = root.start(&mut pre, fail_at(None)).unwrap();
    assert!(Arc::ptr_eq(&held.expect("a vault"), &pre.vault_held));
    let settled = Box::pin(root.settle(None, ())).await;
    assert_eq!(settled.runtime.account, Stage::Confirmed);
}

/// A profile opened for history alone never holds its vault, yet the root passed on a flag that
/// stays false, and Claude Code's lane read it as another session holding Claude Code.
#[tokio::test]
async fn a_root_opened_for_history_alone_passes_on_no_vault_flag() {
    let scratch = Scratch::new("pb-claude-history-only");
    let (mut root, _) = root();
    let (mut pre, holding) = Scripted::new(&scratch, Start::Held);
    drop(holding);
    pre.history_only = true;
    assert!(root.start(&mut pre, fail_at(None)).unwrap().is_none());
    let settled = Box::pin(root.settle(None, ())).await;
    assert_eq!(settled.runtime.account, Stage::Confirmed);
}

#[tokio::test]
async fn a_served_quit_settles_every_stage_and_exits_cleanly() {
    let ran = run_to("pb-quit", Ended::Quit { deadline: later() }, None).await;
    assert_eq!(ran.result, Ok(()));
    assert_eq!(ran.calls, STAGES);
    assert_eq!(ran.pair.reached(), 3, "served");
    assert!(!ran.item.present(), "settlement deleted the item");
    assert!(ran.custody.upgrade().is_none(), "settlement let custody go");
}

#[tokio::test]
async fn a_lost_shell_is_refused_even_after_a_clean_close() {
    let ran = run_to("pb-lost", Ended::Lost, None).await;
    assert_eq!(ran.result, Err(ParentBoundError::Refused));
    assert_eq!(ran.calls, STAGES);
    assert_eq!(ran.pair.reached(), 3, "served");
    assert!(!ran.item.present());
    assert!(ran.custody.upgrade().is_none());
}

#[tokio::test]
async fn a_loss_once_ready_stops_before_any_stage_starts() {
    let ran = run_to("pb-lose-ready", Ended::Lost, Some(LoseAt::Ready)).await;
    assert_eq!(ran.result, Err(ParentBoundError::Refused));
    assert!(ran.calls.is_empty(), "{:?}", ran.calls);
    assert_eq!(ran.pair.reached(), 2, "admitted, never served");
    assert!(!ran.item.present());
    assert!(ran.custody.upgrade().is_none());
}

/// The open store is dropped unconfirmed, which outranks the refusal.
#[tokio::test]
async fn a_loss_after_the_claim_stops_at_the_next_checkpoint() {
    let ran = run_to("pb-lose-open", Ended::Lost, Some(LoseAt::Open)).await;
    assert_eq!(ran.result, Err(ParentBoundError::Incomplete));
    assert_eq!(ran.calls, ["clear", "log", "open"]);
    assert_eq!(ran.pair.reached(), 2, "admitted, never served");
    assert!(!ran.item.present());
    assert!(ran.custody.upgrade().is_none());
}

/// Prerequisites none of whose stages may run: `ready` refuses, or fails the test when even asking
/// is too early, and every later stage fails the test.
struct Unready {
    ask: bool,
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "a stage that runs before readiness fails the test"
)]
impl Prerequisites for Unready {
    fn preflight(&mut self, _: &mut dyn FnMut() -> bool) -> Result<(), ParentBoundError> {
        Ok(())
    }

    fn ready(&self) -> Result<(), NotReady> {
        assert!(self.ask, "readiness is asked only after the entry fence");
        Err(NotReady)
    }

    fn clear(&mut self, _: &SessionCustody) -> Result<(), BrainError> {
        panic!("the erase gate runs only once ready")
    }

    fn log(&mut self, _: &SessionCustody) -> Result<LogStart, BrainError> {
        panic!("the log starts only once ready")
    }

    fn open(&mut self, _: &SessionCustody, _: &mut bool) -> Result<OpenedState, BrainError> {
        panic!("open runs only once ready")
    }

    fn accounts(
        &mut self,
        _: OAuthTuning,
        _: TokenTuning,
        _: Arc<SessionLock>,
        _: Option<BoundOpen>,
    ) -> Result<(Accounts, VaultHeld), BrainError> {
        panic!("accounts start only once ready")
    }

    fn containment(
        &mut self,
        _: &SessionCustody,
        _: LeafLaunch,
    ) -> Result<Option<HelpersGate>, BrainError> {
        panic!("containment is asked only once ready")
    }
}

/// A preflight over `calls` native calls that fires `during` once `after` of them were made, or
/// before it answers when it makes none, as a latched answer does; it refuses the way first
/// light does once `live` says no. `log` records that the stages started, and refuses.
struct Checking<F> {
    calls: usize,
    after: usize,
    during: F,
    made: usize,
    started: bool,
    erase_owed: bool,
}

impl<F: FnMut()> Checking<F> {
    fn new(calls: usize, after: usize, during: F) -> Self {
        Self {
            calls,
            after,
            during,
            made: 0,
            started: false,
            erase_owed: false,
        }
    }
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "a stage past a refused log start fails the test"
)]
impl<F: FnMut()> Prerequisites for Checking<F> {
    fn preflight(&mut self, live: &mut dyn FnMut() -> bool) -> Result<(), ParentBoundError> {
        if self.calls == 0 {
            (self.during)();
        }
        for call in 1..=self.calls {
            if !live() {
                return Err(ParentBoundError::Busy);
            }
            self.made = call;
            if call == self.after {
                (self.during)();
            }
        }
        Ok(())
    }

    fn ready(&self) -> Result<(), NotReady> {
        Ok(())
    }

    fn clear(&mut self, _: &SessionCustody) -> Result<(), BrainError> {
        if self.erase_owed {
            Err(BrainError::EraseOwed)
        } else {
            Ok(())
        }
    }

    fn log(&mut self, _: &SessionCustody) -> Result<LogStart, BrainError> {
        self.started = true;
        Err(BrainError::Process(io::ErrorKind::Interrupted.into()))
    }

    fn open(&mut self, _: &SessionCustody, _: &mut bool) -> Result<OpenedState, BrainError> {
        panic!("nothing opens once the log refused")
    }

    fn accounts(
        &mut self,
        _: OAuthTuning,
        _: TokenTuning,
        _: Arc<SessionLock>,
        _: Option<BoundOpen>,
    ) -> Result<(Accounts, VaultHeld), BrainError> {
        panic!("no accounts start once the log refused")
    }

    fn containment(
        &mut self,
        _: &SessionCustody,
        _: LeafLaunch,
    ) -> Result<Option<HelpersGate>, BrainError> {
        panic!("no containment once the log refused")
    }
}

/// Runs a full admission on a fake pair and a token custody, then the stages under `pre`.
async fn staged(
    pair: &FakePair,
    shell: &ShellProcess,
    by: Instant,
    pre: &mut impl Prerequisites,
) -> Result<(), ParentBoundError> {
    Box::pin(run(
        pair.clone(),
        shell,
        by,
        pre,
        || Ok(SessionCustody::fixture(Arc::new(()))),
        || Ok(Slot::default()),
    ))
    .await
}

/// The parent lost, the session ended or the deadline passed while the first call or the last
/// was in flight, or while a latched answer made none: no further call is made, no stage
/// starts, and the start is Refused whatever the preflight answered.
#[tokio::test]
async fn a_preflight_stops_at_a_lost_parent_an_ended_session_or_the_deadline() {
    for (calls, after, made) in [(3, 1, 1), (3, 3, 3), (0, 0, 0)] {
        for signal in ["parent", "session", "deadline"] {
            let shell = live();
            let pair = FakePair::default();
            let soon = Instant::now() + Duration::from_millis(200);
            let by = if signal == "deadline" { soon } else { later() };
            let mut pre = Checking::new(calls, after, || match signal {
                "parent" => assert!(!shell.publish(1), "the claim came first"),
                "session" => pair.end(),
                _ => std::thread::sleep(
                    soon.into_std()
                        .saturating_duration_since(std::time::Instant::now()),
                ),
            });
            let ran = staged(&pair, &shell, by, &mut pre).await;
            let case = format!("{signal} after {after} of {calls}");
            assert_eq!(ran, Err(ParentBoundError::Refused), "{case}");
            assert_eq!(pre.made, made, "{case}: no call after the one in flight");
            assert!(!pre.started, "{case}: no stage started");
            assert_eq!(pair.reached(), 2, "{case}: admitted, never served");
        }
    }
}

#[tokio::test]
async fn an_owed_erase_skips_the_ordinary_keychain_preflight_and_log() {
    let pair = FakePair::default();
    let mut pre = Checking::new(3, 1, || {
        panic!("maintenance must not run ordinary preflight")
    });
    pre.erase_owed = true;
    assert_eq!(
        staged(&pair, &live(), later(), &mut pre).await,
        Err(ParentBoundError::EraseOwed),
        "this fixture cannot serve maintenance"
    );
    assert!(!pre.started, "no log opened");
}

/// With nothing fired the same preflight makes every call, after admission, and the stages go
/// on to start.
#[tokio::test]
async fn a_preflight_that_stays_live_makes_every_call_before_the_stages() {
    let pair = FakePair::default();
    let mut pre = Checking::new(3, 3, || {});
    let ran = staged(&pair, &live(), later(), &mut pre).await;
    assert_eq!(ran, Err(ParentBoundError::Refused), "the log start refused");
    assert_eq!(pre.made, 3);
    assert!(pre.started, "the stages came after the preflight");
    assert_eq!(pair.reached(), 2);
}

#[tokio::test]
async fn unready_prerequisites_refuse_after_a_full_admission_before_any_stage() {
    let item = Slot::default();
    let token = Arc::new(());
    let custody = Arc::downgrade(&token);
    let pair = FakePair::default();
    let result = Box::pin(run(
        pair.clone(),
        &live(),
        later(),
        &mut Unready { ask: true },
        || Ok(SessionCustody::fixture(token)),
        || Ok(item.clone()),
    ))
    .await;
    assert_eq!(result, Err(ParentBoundError::Unsupported));
    assert_eq!(pair.reached(), 2, "admitted, never served");
    assert!(!item.present());
    assert!(custody.upgrade().is_none());
}

/// A committed start whose parent is already lost, or whose clock already ran out, refuses on
/// entry, before it asks whether it's ready.
#[tokio::test]
async fn the_stage_driver_fences_on_entry_before_asking_whether_its_ready() {
    for lost in [true, false] {
        let shell = live();
        let committed = shell.claim_commit().expect("the one claim");
        let by = if lost {
            assert!(!shell.publish(1), "the claim came first");
            later()
        } else {
            Instant::now()
        };
        let (_session, cell) = watch::channel(false);
        let mut root = Root::<NoItem>::new();
        assert_eq!(
            Box::pin(root.stage(
                &mut Unready { ask: false },
                &shell,
                by,
                &cell,
                || false,
                LeafLaunch::committed(committed, Incarnation(42))
            ))
            .await,
            Err(ParentBoundError::Refused),
            "lost: {lost}"
        );
    }
}

/// Records which thread drops it.
struct DroppedOn(mpsc::Sender<std::thread::ThreadId>);

impl Drop for DroppedOn {
    fn drop(&mut self) {
        self.0.send(std::thread::current().id()).ok();
    }
}

/// Teardown leaves an unclaimed start's captures to the gate's thread, so a slow destructor can't
/// hold up the dispatcher. Mutation: stop drops the unclaimed starts itself.
#[test]
fn a_stop_drops_no_unclaimed_start_on_its_own_thread() {
    let admit: gate::Admit = Box::new(|| None);
    let gate = HelpersGate::open(admit, Duration::from_millis(5)).expect("the gate");
    let (sent, dropped) = mpsc::channel();
    let capture = DroppedOn(sent);
    gate.when_open(Box::new(move |_| drop(capture)));
    assert!(gate.stop().is_none(), "no job was made");
    let here = std::thread::current().id();
    let on = dropped.recv_timeout(Duration::from_secs(10));
    assert!(
        matches!(on, Ok(thread) if thread != here),
        "dropped unrun on the gate's thread: {on:?}"
    );
}

/// A job that can't be made ends the gate for this start: starts already registered are dropped
/// unrun, and a later one is refused. Mutation: a failed admission leaves the gate open.
#[test]
fn a_failed_admission_drops_every_start_and_takes_no_more() {
    let (release, released) = mpsc::channel::<()>();
    let admit: gate::Admit = Box::new(move || {
        released.recv_timeout(Duration::from_secs(10)).ok();
        Some(Err(io::ErrorKind::PermissionDenied.into()))
    });
    let gate = HelpersGate::open(admit, Duration::from_millis(5)).expect("the gate");
    let (sent, first) = mpsc::channel::<()>();
    gate.when_open(Box::new(move |_| sent.send(()).expect("sent")));
    release.send(()).expect("the admission waits");
    assert_eq!(
        first.recv_timeout(Duration::from_secs(10)),
        Err(mpsc::RecvTimeoutError::Disconnected),
        "a registered start is dropped unrun"
    );
    let (sent, later) = mpsc::channel::<()>();
    gate.when_open(Box::new(move |_| sent.send(()).expect("sent")));
    assert_eq!(
        later.try_recv(),
        Err(mpsc::TryRecvError::Disconnected),
        "a later start is refused at once"
    );
    assert!(gate.stop().is_none(), "no job was made");
}

/// A gate whose lock stays busy keeps retrying, runs no start, and stops retrying at teardown with
/// no job. Mutations: a busy gate never retries; stop leaves the retries running.
#[test]
fn a_busy_gate_retries_until_teardown_and_runs_no_start() {
    let tries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&tries);
    let admit: gate::Admit = Box::new(move || {
        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        None
    });
    let count = || tries.load(std::sync::atomic::Ordering::SeqCst);
    let gate = HelpersGate::open(admit, Duration::from_millis(5)).expect("the gate");
    let (sent, ran) = mpsc::channel();
    gate.when_open(Box::new(move |_| sent.send(()).expect("sent")));
    let by = std::time::Instant::now() + Duration::from_secs(10);
    while count() < 3 && std::time::Instant::now() < by {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(count() >= 3, "a busy lock is tried again");
    assert!(gate.stop().is_none(), "no job was made");
    std::thread::sleep(Duration::from_millis(50));
    let stopped = count();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(count(), stopped, "no try after teardown");
    assert!(ran.try_recv().is_err(), "no start ran");
}

#[test]
fn the_exit_follows_the_served_end_unless_a_stage_is_short_of_confirmed() {
    let clean = Settled {
        runtime: Shutdown {
            quit: None,
            store: Stage::Confirmed,
            settings: Stage::Confirmed,
            claude: Stage::Confirmed,
            account: Stage::Confirmed,
        },
        helpers: Stage::Confirmed,
        item: Stage::Confirmed,
    };
    let quit = |quit| Settled {
        runtime: Shutdown {
            quit: Some(quit),
            ..clean.runtime
        },
        ..clean
    };
    let quitting = Ok(Served::Ordinary(Ended::Quit { deadline: later() }));
    assert_eq!(exit(&quitting, quit(Quit::Complete)), Ok(()));
    assert_eq!(exit(&Ok(Served::Maintained), clean), Ok(()));
    assert_eq!(
        exit(
            &Ok(Served::Maintained),
            Settled {
                item: Stage::Failed,
                ..clean
            }
        ),
        Err(ParentBoundError::Incomplete)
    );
    assert_eq!(
        exit(&quitting, quit(Quit::Incomplete)),
        Err(ParentBoundError::Incomplete)
    );
    let unconfirmed = Settled {
        item: Stage::Unconfirmed,
        ..quit(Quit::Complete)
    };
    assert_eq!(
        exit(&quitting, unconfirmed),
        Err(ParentBoundError::Incomplete)
    );
    let unreaped = Settled {
        helpers: Stage::Failed,
        ..quit(Quit::Complete)
    };
    assert_eq!(
        exit(&quitting, unreaped),
        Err(ParentBoundError::Incomplete),
        "a helper unreaped at the join keeps a Quit from exiting 0"
    );
    for ended in [
        Ended::Lost,
        Ended::Fatal(crate::runtime::Fatal::Refused),
        Ended::Broken("broken"),
        Ended::Unavailable,
    ] {
        assert_eq!(
            exit(&Ok(Served::Ordinary(ended)), clean),
            Err(ParentBoundError::Refused),
            "{ended:?}"
        );
    }
    for refused in [
        ParentBoundError::Unsupported,
        ParentBoundError::Busy,
        ParentBoundError::Retired,
        ParentBoundError::EraseOwed,
        ParentBoundError::Refused,
    ] {
        assert_eq!(exit(&Err(refused), clean), Err(refused));
        let short = Settled {
            runtime: Shutdown {
                store: Stage::Unconfirmed,
                ..clean.runtime
            },
            ..clean
        };
        assert_eq!(
            exit(&Err(refused), short),
            Err(ParentBoundError::Incomplete),
            "{refused:?}"
        );
        let failed = Settled {
            item: Stage::Failed,
            ..clean
        };
        assert_eq!(
            exit(&Err(refused), failed),
            Err(ParentBoundError::Incomplete)
        );
    }
}

#[test]
fn a_drawing_replay_never_offers_a_late_speech_start() {
    use platform::SpeechMode::{Leaf, Off, Replies};

    let mut draw = Ordinary::production(StartMode::Draw.into());
    let mut normal = Ordinary::production(StartMode::Normal.into());
    assert!(draw.speech_start().is_none());
    assert!(draw.speech(Off).is_none());
    for on in [Replies, Leaf] {
        assert!(draw.speech(on).is_none());
        assert!(normal.speech(on).is_some());
    }
    assert!(normal.speech_start().is_some());
}

#[test]
fn production_maintenance_requires_a_normal_unscoped_start() {
    let normal = Ordinary::production(StartMode::Normal.into()).erase_profile();
    assert_eq!(normal.is_some(), !kumochi_protocol::constants::SCOPED_GATE);
    assert!(
        Ordinary::production(StartMode::Draw.into())
            .erase_profile()
            .is_none()
    );
}

#[test]
fn the_ordinary_open_erase_recheck_still_refuses_an_owed_marker() {
    assert!(matches!(
        erase_gate::<()>(&Ok(Some(()))),
        Err(BrainError::EraseOwed)
    ));
}

/// Every build but the macOS `first-light` debug one refuses the draw mode before anything opens.
#[cfg(not(all(target_os = "macos", draw_replay)))]
#[test]
fn only_a_mac_first_light_debug_build_opens_the_draw_replay() {
    assert!(matches!(replay(StartMode::Normal), Ok(None)));
    assert!(matches!(
        replay(StartMode::Draw),
        Err(BrainError::Fixture(error)) if error.to_string() == "drawing replay is not compiled in"
    ));
}

/// The ordinary prerequisites on scratch custody: only a macOS build has them.
#[cfg(target_os = "macos")]
mod ordinary {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use std::sync::OnceLock;

    use kumochi_protocol::constants::{
        AUTHORITY_FILE, CONFIG_FILE, DATA_DIR, FIXTURE_ENV, LOGS_DIR, SHELL_LOCK, STORE_FILE,
    };
    #[cfg(draw_replay)]
    use kumochi_protocol::constants::{LEGACY_STORE_FILE, STORE_STAGE_FILE};
    use objc2_security::{errSecInteractionNotAllowed, errSecItemNotFound, errSecSuccess};

    use super::*;
    use crate::fixture_support::held_accounts_until;
    use crate::platform::credential::legacy_absent;
    use crate::platform::{instance_fixture, instance_fixture_clean};
    use crate::store::StoreError;

    type Legacy = fn(&mut dyn FnMut() -> bool) -> Result<(), CredentialStoreError>;

    /// Custody's bootstrap under a test's own Support folder.
    fn custody_at(support: &Path) -> Result<SessionCustody, CustodyError> {
        SessionCustody::bootstrap_at(support)
    }

    #[test]
    fn live_erase_markers_never_land_in_a_replacement_product() {
        use std::os::unix::fs::DirBuilderExt as _;

        use crate::erase::{self, Models};

        let scratch = Scratch::trusted("erase-marker-custody");
        let support = scratch.dir();
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(support)
            .expect("a private Support fixture");
        let custody = custody_at(support).expect("fixture custody");
        let profile = custody.lend().expect("its profile");
        let local = profile.data_dir();
        erase::mark_profile(&profile, Models::Keep).expect("record consent in the held profile");
        assert!(
            matches!(erase::owed_profile(&profile), Ok(Some(owed)) if owed.models == Models::Keep)
        );

        let moved = support.join("moved");
        std::fs::rename(local, &moved).expect("move the held profile");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(local)
            .expect("a private replacement");
        std::fs::write(local.join("sentinel"), b"replacement").expect("replacement only");

        assert!(erase::mark_profile(&profile, Models::Remove).is_err());
        assert!(erase::owed_profile(&profile).is_err());
        assert_eq!(
            std::fs::read_dir(local)
                .expect("replacement entries")
                .count(),
            1
        );
        assert_eq!(
            std::fs::read(local.join("sentinel")).expect("replacement left alone"),
            b"replacement"
        );
        assert!(matches!(erase::owed(&moved), Ok(Some(owed)) if owed.models == Models::Keep));
    }

    #[test]
    fn moving_the_product_after_the_marker_read_does_not_sweep_its_replacement() {
        use std::os::unix::fs::DirBuilderExt as _;

        use crate::connections::vault::fake::FakeStore;
        use crate::erase::{self, Finalization, Models, Profile, Settings};
        use crate::platform::credential::PasteStage;

        let scratch = Scratch::trusted("erase-sweep-custody");
        let support = scratch.dir();
        let private = |path: &Path| std::fs::DirBuilder::new().mode(0o700).create(path);
        private(support).expect("a private Support fixture");
        let custody = custody_at(support).expect("fixture custody");
        let profile = custody.lend().expect("its profile");
        let local = profile.data_dir();
        erase::mark_profile(&profile, Models::Remove).expect("an owed erase");
        let moved = support.join("moved");
        let result = erase::run(
            &Arc::clone(&profile).for_erase().unwrap(),
            &Profile {
                settings: Settings::Local,
                claude: local.to_owned(),
                home: Ok(None),
                keychain: None,
            },
            Models::Keep,
            FakeStore::default(),
            PasteStage::Shared,
            "erase-sweep-custody",
            || {
                std::fs::rename(local, &moved)?;
                private(local)?;
                std::fs::write(local.join("sentinel"), b"replacement")
            },
            &mut Finalization::default(),
        );
        assert!(
            result.is_err(),
            "a moved product cannot complete the handover"
        );
        assert_eq!(
            std::fs::read_dir(local)
                .expect("replacement entries")
                .count(),
            1
        );
        assert_eq!(
            std::fs::read(local.join("sentinel")).expect("replacement left alone"),
            b"replacement"
        );
        assert!(matches!(erase::owed(&moved), Ok(Some(owed)) if owed.models == Models::Remove));
    }

    #[test]
    fn maintenance_proves_credentials_through_the_custody_bound_authority() {
        use std::os::unix::fs::DirBuilderExt as _;

        use crate::connections::authority::Missing;
        use crate::connections::vault::{Vault, fake::FakeStore};
        use crate::erase::{self, Finalization, Models, Profile, Settings};
        use crate::platform::credential::PasteStage;

        if crate::test_support::ran_in_child(
            "startup::parent_bound::tests::ordinary::maintenance_proves_credentials_through_the_custody_bound_authority",
        ) {
            return;
        }
        let scratch = Scratch::trusted("erase-held-authority");
        let support = scratch.dir();
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(support)
            .expect("a private Support fixture");
        let custody = custody_at(support).expect("fixture custody");
        let profile = custody.lend().expect("its profile");
        let store = FakeStore::default();
        let service = "erase-held-authority";
        let mut vault = Vault::with_lock(
            store.clone(),
            PasteStage::Shared,
            service,
            Arc::clone(&profile),
            Missing::Create,
        )
        .expect("fixture authority");
        vault.save_anthropic_key(b"fixture").expect("fixture key");
        drop(vault);
        assert_eq!(store.names().len(), 1);
        erase::mark_profile(&profile, Models::Remove).expect("an owed erase");
        assert_eq!(
            erase::run(
                &Arc::clone(&profile).for_erase().unwrap(),
                &Profile {
                    settings: Settings::Local,
                    claude: profile.data_dir().to_owned(),
                    home: Ok(None),
                    keychain: None,
                },
                Models::Keep,
                store.clone(),
                PasteStage::Shared,
                service,
                || Ok(()),
                &mut Finalization::default(),
            ),
            Ok(0)
        );
        assert_eq!(store.names().len(), 0);
        assert!(!profile.authority_path().exists());
        assert!(matches!(erase::owed_profile(&profile), Ok(None)));
    }

    #[tokio::test]
    async fn an_erase_attempt_refuses_a_replacement_before_starting_the_worker() {
        use std::os::unix::fs::DirBuilderExt as _;

        use kumochi_protocol::message::{Category, EraseState};

        let scratch = Scratch::trusted("erase-moved-before-attempt");
        let support = scratch.dir();
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(support)
            .expect("a private Support fixture");
        let custody = custody_at(support).expect("fixture custody");
        let lock = custody.lend().expect("a custody loan");
        let local = lock.data_dir();
        std::fs::rename(local, support.join("moved")).expect("the held root was moved");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(local)
            .expect("a private replacement");
        let sentinel = local.join("sentinel");
        std::fs::write(&sentinel, b"replacement").expect("replacement only");
        let mut erase = crate::startup::attempts(&lock, |_, _, _| Ok(7));
        let mut remaining = Remaining::default();
        remaining.add(Category::Other);
        assert_eq!(
            crate::ipc::attempt(erase(Models::Keep)).await,
            EraseState::Incomplete { remaining }
        );
        assert_eq!(
            std::fs::read(&sentinel).expect("replacement left alone"),
            b"replacement"
        );
    }

    /// The legacy check on status answers that find every name absent.
    fn absent(live: &mut dyn FnMut() -> bool) -> Result<(), CredentialStoreError> {
        legacy_absent(&OnceLock::new(), live, |_| Ok(errSecItemNotFound))
    }

    /// The ordinary preflight, ready, erase gate, open and containment, with the legacy check on
    /// fake status answers, offline accounts on a fake vault and no process-wide services; with
    /// `logs` it makes the log's folder as production does, and installs no logger. It records
    /// whether the authority was there before the accounts, and whether `open` was asked.
    struct Offline {
        inner: Ordinary,
        logs: bool,
        authority: Option<bool>,
        opened: bool,
    }

    impl Offline {
        fn new() -> Self {
            Self::with(absent)
        }

        fn with(legacy: Legacy) -> Self {
            Self {
                inner: Ordinary {
                    legacy,
                    ..Ordinary::new(counted())
                },
                logs: false,
                authority: None,
                opened: false,
            }
        }
    }

    impl Prerequisites for Offline {
        fn preflight(&mut self, live: &mut dyn FnMut() -> bool) -> Result<(), ParentBoundError> {
            self.inner.preflight(live)
        }

        fn ready(&self) -> Result<(), NotReady> {
            self.inner.ready()
        }

        fn clear(&mut self, custody: &SessionCustody) -> Result<(), BrainError> {
            if custody.lock().is_some() {
                self.inner.clear(custody)
            } else {
                Ok(())
            }
        }

        fn log(&mut self, custody: &SessionCustody) -> Result<LogStart, BrainError> {
            if self.logs {
                let lock = custody.lock().expect("real custody");
                drop(platform::brain_log(lock, None)?);
            }
            Ok(LogStart::Done(ProcessInit::default()))
        }

        fn open(
            &mut self,
            custody: &SessionCustody,
            acquired: &mut bool,
        ) -> Result<OpenedState, BrainError> {
            self.opened = true;
            self.inner.open(custody, acquired)
        }

        fn accounts(
            &mut self,
            _: OAuthTuning,
            _: TokenTuning,
            profile: Arc<SessionLock>,
            bound: Option<BoundOpen>,
        ) -> Result<(Accounts, VaultHeld), BrainError> {
            self.authority = Some(profile.authority_path().is_file());
            Ok((held_accounts_until(profile, (), bound), Arc::default()))
        }

        fn containment(
            &mut self,
            custody: &SessionCustody,
            launch: LeafLaunch,
        ) -> Result<Option<HelpersGate>, BrainError> {
            self.inner.containment(custody, launch)
        }
    }

    /// The fixture item, which moves custody's root aside for an empty stand-in at its first
    /// delete: in settlement, after the store closed and before custody's last check.
    struct Swapping {
        slot: Slot,
        support: PathBuf,
        swapped: std::sync::atomic::AtomicBool,
    }

    impl InstanceStore for Swapping {
        type Error = ();

        fn add(&self, key: &[u8; CAPABILITY_LEN]) -> Result<Added, ()> {
            self.slot.add(key)
        }

        fn inspect(&self) -> Result<(), ()> {
            self.slot.inspect()
        }

        fn update(&self, key: &[u8; CAPABILITY_LEN]) -> Result<(), ()> {
            self.slot.update(key)
        }

        fn read(&self, into: &mut [u8; CAPABILITY_LEN]) -> Result<(), ()> {
            self.slot.read(into)
        }

        fn delete(&self) -> Result<(), ()> {
            use std::os::unix::fs::DirBuilderExt as _;

            if !self.swapped.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let product = self.support.join(DATA_DIR);
                std::fs::rename(&product, self.support.join("moved")).expect("move the root");
                std::fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&product)
                    .expect("a stand-in root");
            }
            self.slot.delete()
        }
    }

    fn entries(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .expect("the product folder")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    fn sorted(names: &[&str]) -> Vec<String> {
        let mut names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        names.sort();
        names
    }

    /// Removes exactly `expected` once the product folder holds exactly that, then the folders;
    /// anything else is left in place, and the assertion names it.
    fn clean(support: &Path, expected: &[&str]) {
        assert_eq!(
            entries(&support.join(DATA_DIR)),
            sorted(expected),
            "the fixture holds only what the run should make"
        );
        instance_fixture_clean(support, expected);
    }

    fn overridden(read: impl Fn(&str) -> Option<OsString>) -> bool {
        [FIXTURE_ENV, "SSL_CERT_FILE", "SSL_CERT_DIR"]
            .into_iter()
            .any(|key| read(key).is_some())
    }

    fn offline_fixture(label: &str) -> PathBuf {
        assert!(
            !overridden(|key| std::env::var_os(key)),
            "offline startup requires no fixture or TLS overrides"
        );
        instance_fixture(label)
    }

    #[test]
    fn offline_start_refuses_even_empty_or_non_unicode_overrides() {
        use std::os::unix::ffi::OsStringExt as _;

        assert!(!overridden(|_| None));
        for name in [FIXTURE_ENV, "SSL_CERT_FILE", "SSL_CERT_DIR"] {
            for value in [
                OsString::new(),
                OsString::from_vec(vec![0xff]),
                "path".into(),
            ] {
                assert!(overridden(|key| (key == name).then(|| value.clone())));
            }
        }
    }

    /// A Quit run on custody in `support`; `item` makes the instance store.
    async fn run_quit<S: InstanceStore>(
        support: &Path,
        pre: &mut Offline,
        item: impl FnOnce() -> Result<S, S::Error>,
    ) -> Result<(), ParentBoundError> {
        timeout(
            PATIENCE,
            Box::pin(run(
                FakePair::ending(Ended::Quit { deadline: later() }),
                &live(),
                later(),
                pre,
                || custody_at(support),
                item,
            )),
        )
        .await
        .expect("the run settles")
    }

    fn refused_root(result: &Result<OpenedState, BrainError>) -> bool {
        matches!(
            result,
            Err(BrainError::Store(StoreError::Folder(error)))
                if error.kind() == io::ErrorKind::AlreadyExists
        )
    }

    /// A signed-out root with no runs also gets settings at startup to record onboarding owed.
    const RAN: [&str; 4] = [SESSION_LOCK, STORE_FILE, AUTHORITY_FILE, CONFIG_FILE];

    #[tokio::test]
    async fn onboarding_save_never_touches_a_replacement_after_accounts_open() {
        use std::fs;
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

        const TEST: &str = "startup::parent_bound::tests::ordinary::onboarding_save_never_touches_a_replacement_after_accounts_open";
        if crate::test_support::ran_in_child(TEST) {
            return;
        }
        let scratch = Scratch::trusted("onboarding-custody");
        let private = |dir: &Path| fs::DirBuilder::new().mode(0o700).create(dir);
        private(scratch.dir()).expect("private Support fixture");
        let custody = custody_at(scratch.dir()).expect("fixture custody");
        let mut opened = Ordinary::new(counted())
            .open(&custody, &mut false)
            .expect("ordinary profile, before accounts");
        let local = opened.profile.data_dir().to_owned();
        let moved = scratch.dir().join("moved");
        let config = local.join(CONFIG_FILE);
        let stage = local.join(format!("{CONFIG_FILE}.tmp"));
        let bound = opened.bound.take();
        let (accounts, _) = crate::startup::start_accounts(&mut opened, |_, _, profile| {
            let accounts = held_accounts_until(profile, (), bound);
            assert!(matches!(
                accounts.view(),
                kumochi_protocol::message::AccountView::SignedOut { .. }
            ));
            fs::rename(&local, &moved).expect("move the root after accounts opened");
            private(&local).expect("a private replacement");
            for (path, bytes) in [
                (&config, &b"replacement = true\n"[..]),
                (&stage, &b"staged replacement"[..]),
            ] {
                fs::write(path, bytes).expect("replacement bytes");
                fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                    .expect("valid private settings");
            }
            Ok((accounts, Arc::default()))
        })
        .expect("started accounts");
        crate::runtime::close_unbuilt(accounts).await;
        assert_eq!(
            fs::read(&config).expect("config sentinel"),
            b"replacement = true\n"
        );
        assert_eq!(
            fs::read(&stage).expect("stage sentinel"),
            b"staged replacement"
        );
        assert!(
            !moved.join(CONFIG_FILE).exists(),
            "moved custody refused the save"
        );
    }

    /// The files a store and an authority keep, by inode, to tell a reopen from a replacement.
    fn inodes(product: &Path) -> [u64; 2] {
        use std::os::unix::fs::MetadataExt as _;

        [STORE_FILE, AUTHORITY_FILE].map(|name| {
            std::fs::symlink_metadata(product.join(name))
                .expect("a file the run kept")
                .ino()
        })
    }

    /// A root serves a Quit cleanly, and a second run reopens it: the store and authority run 1
    /// left, not new ones. This reverses r3's fresh-only rule on purpose (OSC-1639). Mutation:
    /// custody refuses a product folder already there.
    #[tokio::test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    async fn a_root_serves_a_quit_cleanly_and_a_second_run_reopens_it() {
        if crate::test_support::ran_in_child(
            "startup::parent_bound::tests::ordinary::a_root_serves_a_quit_cleanly_and_a_second_run_reopens_it",
        ) {
            return;
        }
        let support = offline_fixture("fl-reopen");
        let product = support.join(DATA_DIR);
        let mut first = Offline::new();
        let budget = first.inner.budget.clone();
        assert_eq!(
            run_quit(&support, &mut first, || Ok(Slot::default())).await,
            Ok(())
        );
        assert_eq!(
            first.authority,
            Some(true),
            "the open created the authority"
        );
        assert_eq!(entries(&product), sorted(&RAN), "no file log, nothing else");
        let mut beside = vec![
            DATA_DIR.to_owned(),
            format!("{DATA_DIR}.helpers.lock"),
            format!("{DATA_DIR}.instance.lock"),
        ];
        beside.sort();
        assert_eq!(
            entries(&support),
            beside,
            "the edition's locks stay beside the product folder"
        );
        assert_eq!(
            budget.spent(),
            0,
            "admission and serving send no model request"
        );
        let kept = inodes(&product);
        let mut second = Offline::new();
        assert_eq!(
            run_quit(&support, &mut second, || Ok(Slot::default())).await,
            Ok(())
        );
        assert_eq!(second.authority, Some(true), "run 1's authority");
        assert_eq!(inodes(&product), kept, "reopened, not replaced");
        assert_eq!(entries(&product), sorted(&RAN));
        clean(&support, &RAN);
    }

    /// A root an earlier custody made and left empty opens like a new one; this reverses r3's
    /// refusal on purpose (OSC-1639). Mutation: custody refuses a product folder already there.
    #[tokio::test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    async fn an_existing_empty_root_opens() {
        if crate::test_support::ran_in_child(
            "startup::parent_bound::tests::ordinary::an_existing_empty_root_opens",
        ) {
            return;
        }
        let support = offline_fixture("fl-existing");
        drop(SessionCustody::bootstrap_at(&support).expect("an earlier custody made the root"));
        std::fs::remove_file(support.join(DATA_DIR).join(SESSION_LOCK)).unwrap();
        let mut pre = Offline::new();
        assert_eq!(
            run_quit(&support, &mut pre, || Ok(Slot::default())).await,
            Ok(())
        );
        assert_eq!(pre.authority, Some(true));
        clean(&support, &RAN);
    }

    #[tokio::test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    async fn a_moved_in_root_keeps_its_thread_but_quarantines_the_foreign_key() {
        use std::os::unix::fs::DirBuilderExt as _;

        if crate::test_support::ran_in_child(
            "startup::parent_bound::tests::ordinary::a_moved_in_root_keeps_its_thread_but_quarantines_the_foreign_key",
        ) {
            return;
        }
        let support = offline_fixture("fl-stale");
        let stale = support.join("stale");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&stale)
            .unwrap();
        let lock = crate::profile_lock(&stale.join(SESSION_LOCK)).unwrap();
        drop(
            Ordinary::new(counted())
                .open_lent(lock, &mut false)
                .unwrap(),
        );
        std::fs::remove_file(stale.join(SESSION_LOCK)).unwrap();
        rusqlite::Connection::open(stale.join(STORE_FILE))
            .unwrap()
            .execute("UPDATE threads SET title = 'kept'", [])
            .unwrap();
        rusqlite::Connection::open(stale.join(AUTHORITY_FILE))
            .unwrap()
            .execute_batch(
                "UPDATE profile_host SET binding = zeroblob(32);
                 INSERT INTO generations (generation, kind, state, chunks, bytes, custody)
                 VALUES (zeroblob(16), 'anthropic', 'active', 1, 16, zeroblob(32));",
            )
            .unwrap();
        let product = support.join(DATA_DIR);
        std::fs::rename(stale, &product).unwrap();
        assert_eq!(
            run_quit(&support, &mut Offline::new(), || Ok(Slot::default())).await,
            Ok(())
        );
        let title: String = rusqlite::Connection::open(product.join(STORE_FILE))
            .unwrap()
            .query_row("SELECT title FROM threads", [], |row| row.get(0))
            .unwrap();
        assert_eq!(title, "kept");
        let generation: String = rusqlite::Connection::open(product.join(AUTHORITY_FILE))
            .unwrap()
            .query_row(
                "SELECT state FROM generations WHERE kind = 'anthropic'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(generation, "quarantined");
        clean(&support, &RAN);
    }

    /// Custody's root moved away before settlement ended, whether this run made it or reopened
    /// it: the store and the item settle, but the run doesn't settle clean. Mutation: `intact`
    /// answers true.
    #[tokio::test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    async fn a_root_replaced_during_the_run_does_not_settle_clean() {
        for (case, reopened) in [false, true].into_iter().enumerate() {
            if crate::test_support::ran_case_in_child(
                "startup::parent_bound::tests::ordinary::a_root_replaced_during_the_run_does_not_settle_clean",
                case,
            ) {
                continue;
            }
            let support = offline_fixture("fl-swapped");
            let (product, moved) = (support.join(DATA_DIR), support.join("moved"));
            if reopened {
                drop(SessionCustody::bootstrap_at(&support).expect("an earlier custody's root"));
            }
            let item = Swapping {
                slot: Slot::default(),
                support: support.clone(),
                swapped: false.into(),
            };
            assert_eq!(
                run_quit(&support, &mut Offline::new(), || Ok(item)).await,
                Err(ParentBoundError::Incomplete),
                "reopened {reopened}"
            );
            assert!(
                entries(&product).is_empty(),
                "reopened {reopened}: nothing landed in the stand-in"
            );
            std::fs::remove_dir(&product).expect("remove the stand-in");
            std::fs::rename(&moved, &product).expect("restore the root");
            clean(&support, &RAN);
        }
    }

    fn present(live: &mut dyn FnMut() -> bool) -> Result<(), CredentialStoreError> {
        legacy_absent(&OnceLock::new(), live, |_| Ok(errSecSuccess))
    }

    fn unanswered(live: &mut dyn FnMut() -> bool) -> Result<(), CredentialStoreError> {
        legacy_absent(&OnceLock::new(), live, |_| {
            Err(CredentialStoreError::Read(errSecInteractionNotAllowed))
        })
    }

    fn unadmitted(_: &mut dyn FnMut() -> bool) -> Result<(), CredentialStoreError> {
        Err(CredentialStoreError::Unsupported)
    }

    /// An authenticated, committed start on a token custody whose preflight refuses.
    async fn refused_start(legacy: Legacy) -> (Result<(), ParentBoundError>, FakePair, Offline) {
        let pair = FakePair::ending(Ended::Quit { deadline: later() });
        let mut pre = Offline::with(legacy);
        let ran = timeout(
            PATIENCE,
            Box::pin(run(
                pair.clone(),
                &live(),
                later(),
                &mut pre,
                || Ok(SessionCustody::fixture(Arc::new(()))),
                || Ok(Slot::default()),
            )),
        )
        .await
        .expect("the run settles");
        (ran, pair, pre)
    }

    /// The scan runs only once the pair is authenticated and committed, and refuses before
    /// anything opens: no store, no authority, no vault, no serving.
    #[tokio::test]
    async fn a_legacy_name_present_or_unanswered_is_busy_after_admission_before_any_open() {
        let cases: [(Legacy, &str); 2] = [(present, "present"), (unanswered, "an error")];
        for (legacy, label) in cases {
            let (ran, pair, pre) = refused_start(legacy).await;
            assert_eq!(ran, Err(ParentBoundError::Busy), "{label}");
            assert_eq!(pair.reached(), 2, "{label}: admitted, never served");
            assert!(!pre.opened, "{label}: no store opened");
            assert_eq!(pre.authority, None, "{label}: no accounts or vault");
        }
    }

    #[tokio::test]
    async fn an_unadmitted_store_is_refused_after_admission_before_any_open() {
        let (ran, pair, pre) = refused_start(unadmitted).await;
        assert_eq!(ran, Err(ParentBoundError::Refused));
        assert_eq!(pair.reached(), 2);
        assert!(!pre.opened);
        assert_eq!(pre.authority, None);
    }

    /// In a real new root, a legacy refusal leaves custody's lock and nothing else: no store,
    /// authority or settings file; once the name is gone, the next run opens that root.
    #[tokio::test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    async fn a_legacy_refusal_leaves_only_custodys_lock_and_the_next_run_opens_it() {
        if crate::test_support::ran_in_child(
            "startup::parent_bound::tests::ordinary::a_legacy_refusal_leaves_only_custodys_lock_and_the_next_run_opens_it",
        ) {
            return;
        }
        let support = offline_fixture("fl-legacy");
        let mut pre = Offline::with(present);
        assert_eq!(
            run_quit(&support, &mut pre, || Ok(Slot::default())).await,
            Err(ParentBoundError::Busy)
        );
        assert_eq!(pre.authority, None);
        assert_eq!(entries(&support.join(DATA_DIR)), sorted(&[SESSION_LOCK]));
        let mut next = Offline::new();
        assert_eq!(
            run_quit(&support, &mut next, || Ok(Slot::default())).await,
            Ok(())
        );
        clean(&support, &RAN);
    }

    /// A root an earlier run or a crash left opens by what its files say: an empty or shell-only
    /// root, and settings that are garbage or empty, open (settings fall back to defaults); a
    /// store that isn't a database refuses, and its Debug carries none of the file's bytes.
    /// Mutations: custody refuses a folder already there (every open row fails); unreadable
    /// settings refuse the open (the garbage row fails).
    #[test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    fn a_leftover_root_opens_or_refuses_by_what_its_files_say() {
        type Row<'a> = (&'a str, &'a [(&'a str, &'a str)], bool);
        const SENTINEL: &str = "SENTINEL-db-7f3a = [";
        let shell_lock = format!("{SHELL_LOCK}.lock");
        let rows: [Row<'_>; 5] = [
            ("lock only", &[], true),
            ("shell only", &[(shell_lock.as_str(), "")], true),
            ("settings garbage", &[(CONFIG_FILE, SENTINEL)], true),
            ("settings empty", &[(CONFIG_FILE, "")], true),
            ("store garbage", &[(STORE_FILE, SENTINEL)], false),
        ];
        for (case, (row, planted, opens)) in rows.into_iter().enumerate() {
            use std::os::unix::fs::PermissionsExt as _;

            if crate::test_support::ran_case_in_child(
                "startup::parent_bound::tests::ordinary::a_leftover_root_opens_or_refuses_by_what_its_files_say",
                case,
            ) {
                continue;
            }
            let support = instance_fixture("fl-leftover");
            drop(SessionCustody::bootstrap_at(&support).expect("an earlier run's root"));
            let product = support.join(DATA_DIR);
            for (name, text) in planted {
                std::fs::write(product.join(name), text).expect("plant a leftover");
                std::fs::set_permissions(
                    product.join(name),
                    std::fs::Permissions::from_mode(0o600),
                )
                .unwrap();
            }
            let logs = product.join(LOGS_DIR);
            if row == "shell only" {
                std::fs::create_dir(&logs).expect("the shell's logs folder");
            }
            let custody = custody_at(&support).expect("custody reopens the root");
            let mut acquired = false;
            let opened = Ordinary::new(counted()).open(&custody, &mut acquired);
            assert_eq!(opened.is_ok(), opens, "{row}");
            if let Ok(state) = &opened {
                use kumochi_protocol::message::{Look, SettingsOp};
                let change = state.config.stage(SettingsOp::SetLook(Look::Day));
                if row == "settings garbage" {
                    assert!(matches!(
                        change,
                        Err(crate::config::ConfigError::Unreadable)
                    ));
                } else {
                    change.expect("valid or absent settings admit a save");
                }
            }
            if let Err(error) = &opened {
                let shown = format!("{error:?} {error}");
                assert!(!shown.contains("SENTINEL"), "{row}: {shown}");
                assert!(
                    !shown
                        .as_bytes()
                        .windows(SENTINEL.len())
                        .any(|bytes| bytes == SENTINEL.as_bytes()),
                    "{row}"
                );
            }
            drop(opened);
            drop(custody);
            if row == "shell only" {
                std::fs::remove_dir(&logs).expect("remove the logs folder");
            }
            let mut left: Vec<&str> = planted.iter().map(|(name, _)| *name).collect();
            left.push(SESSION_LOCK);
            if opens {
                left.extend([STORE_FILE, AUTHORITY_FILE]);
            }
            left.sort_unstable();
            left.dedup();
            clean(&support, &left);
        }
    }

    #[test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    fn a_root_replaced_after_custody_took_it_opens_nothing() {
        use std::os::unix::fs::DirBuilderExt as _;

        let support = instance_fixture("fl-moved");
        let custody = custody_at(&support).expect("custody");
        let product = support.join(DATA_DIR);
        let moved = support.join("moved");
        std::fs::rename(&product, &moved).expect("move the created root");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&product)
            .expect("a stand-in root");
        let mut acquired = false;
        assert!(refused_root(
            &Ordinary::new(counted()).open(&custody, &mut acquired)
        ));
        assert!(
            entries(&product).is_empty(),
            "nothing opened in the stand-in"
        );
        drop(custody);
        std::fs::remove_dir(&product).expect("remove the stand-in");
        std::fs::rename(&moved, &product).expect("restore the root");
        clean(&support, &[SESSION_LOCK]);
    }

    /// A store whose first open went around the held folder's hook refuses the start, after the
    /// open. Mutation: `open` skips the first-open observation.
    #[test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    fn a_store_opened_around_the_hook_refuses_the_start() {
        if crate::test_support::ran_in_child(
            "startup::parent_bound::tests::ordinary::a_store_opened_around_the_hook_refuses_the_start",
        ) {
            return;
        }
        let support = instance_fixture("fl-around");
        let custody = custody_at(&support).expect("custody");
        let product = support.join(DATA_DIR);
        let names =
            crate::store::held_names(&product.join(STORE_FILE), &product.join(AUTHORITY_FILE));
        assert!(custody.lock().expect("real custody").hold_store(&names));
        platform::unhook_store_open();
        let mut acquired = false;
        let opened = Ordinary::new(counted()).open(&custody, &mut acquired);
        assert!(refused_root(&opened), "{:?}", opened.err());
        assert!(acquired, "the store had opened");
        drop(custody);
        let left = entries(&product);
        instance_fixture_clean(
            &support,
            &left.iter().map(String::as_str).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn a_speech_start_without_an_admitted_image_returns_no_input() {
        use tokio::sync::mpsc::error::TryRecvError::Disconnected;

        let normal = Ordinary::production(StartMode::Normal.into());
        for mode in [platform::SpeechMode::Replies, platform::SpeechMode::Leaf] {
            let start = normal.speech(mode).unwrap();
            let job = Arc::new(platform::HelpersJob::new().unwrap());
            let ((input, mut reports), (voice, mut heard)) = start(Arc::clone(&job));
            assert!(input.is_none() && voice.is_none());
            assert!(matches!(reports.try_recv(), Err(Disconnected)));
            assert!(matches!(heard.try_recv(), Err(Disconnected)));
            job.all_reaped().unwrap();
        }
    }

    /// Runs outside a runtime, so a start that reached for the speech worker would panic.
    #[test]
    fn an_ordinary_start_offers_voice_before_there_is_speech_input() {
        let scratch = Scratch::new("voice-before-input");
        std::fs::create_dir_all(scratch.dir()).unwrap();
        let lock = std::fs::File::create(scratch.dir().join("helpers.lock")).unwrap();
        let claim = live().claim_commit().expect("the one claim");
        let launch = LeafLaunch::committed(claim, Incarnation(42));
        let job = platform::admit_helpers(lock, "/usr/bin/true".into(), launch)
            .unwrap()
            .unwrap();
        let start = Ordinary::production(StartMode::Normal.into())
            .speech(platform::SpeechMode::Off)
            .expect("spoken replies need a late start");
        let ((input, _), (voice, _)) = start(Arc::new(job));
        assert!(input.is_none() && voice.is_none());
    }

    #[test]
    fn a_token_custody_opens_nothing() {
        let mut acquired = false;
        let mut pre = Ordinary::new(counted());
        let custody = SessionCustody::fixture(Arc::new(()));
        let opened = pre.open(&custody, &mut acquired);
        assert!(matches!(
            opened,
            Err(BrainError::ProfileLock(error)) if error.kind() == io::ErrorKind::NotFound
        ));
        assert!(!acquired);
        assert!(refused_root(&pre.open(&custody, &mut acquired)));
        assert!(!acquired);
    }

    /// The drawing replay opens no helpers' gate, so nothing can start a screen worker under it,
    /// while a normal start goes on to ask custody for the helpers lock. Mutation: open the gate
    /// whatever the mode.
    #[test]
    fn a_draw_start_opens_no_helpers_gate() {
        let custody = SessionCustody::fixture(Arc::new(()));
        let claim = live().claim_commit().expect("the one claim");
        let launch = LeafLaunch::committed(claim, Incarnation(42));
        let mut draw = Ordinary {
            mode: StartMode::Draw,
            ..Ordinary::new(counted())
        };
        assert!(matches!(draw.containment(&custody, launch), Ok(None)));
        let mut normal = Ordinary::new(counted());
        assert!(matches!(
            normal.containment(&custody, launch),
            Err(BrainError::ProfileLock(error)) if error.kind() == io::ErrorKind::NotFound
        ));
    }

    /// A draw start on a custody that lends nothing opens no replay and no receipt.
    #[cfg(draw_replay)]
    #[test]
    fn a_draw_start_on_a_token_custody_opens_no_replay() {
        use crate::connections::model::text_observation::Observation;

        let mut acquired = false;
        let opened = Ordinary {
            mode: StartMode::Draw,
            ..Ordinary::new(counted())
        }
        .open(&SessionCustody::fixture(Arc::new(())), &mut acquired);
        assert!(matches!(
            opened,
            Err(BrainError::ProfileLock(error)) if error.kind() == io::ErrorKind::NotFound
        ));
        assert!(!acquired);
        assert!(Observation::current().is_none());
    }

    #[cfg(draw_replay)]
    #[test]
    fn draw_refuses_saved_settings_and_lone_profile_files_before_opening_the_store() {
        use std::os::unix::fs::DirBuilderExt as _;

        let scratch = Scratch::new("fl-draw-leftovers");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(scratch.dir())
            .expect("private scratch folder");
        let dir = scratch.dir().canonicalize().expect("scratch path");
        let profile = crate::profile_lock(&dir.join(SESSION_LOCK)).expect("scratch profile");
        let mut names = vec![
            CONFIG_FILE.to_owned(),
            format!("{CONFIG_FILE}.tmp"),
            format!("{STORE_FILE}.purge-old"),
            format!("{LEGACY_STORE_FILE}.purge-old"),
        ];
        for db in [
            STORE_FILE.to_owned(),
            LEGACY_STORE_FILE.to_owned(),
            STORE_STAGE_FILE.to_owned(),
            AUTHORITY_FILE.to_owned(),
            format!("{STORE_FILE}.purge-snapshot"),
            format!("{STORE_FILE}.purge-clean"),
            format!("{LEGACY_STORE_FILE}.purge-snapshot"),
            format!("{LEGACY_STORE_FILE}.purge-clean"),
        ] {
            names.extend(["", "-wal", "-shm", "-journal"].map(|suffix| format!("{db}{suffix}")));
        }
        let saved =
            r#"default_model = { model = "saved-model", effort = "High", connection = "ChatGpt" }"#;
        for name in names {
            let leftover = dir.join(&name);
            std::fs::write(&leftover, saved).expect("plant one file");
            let mut acquired = false;
            let opened = Ordinary {
                mode: StartMode::Draw,
                ..Ordinary::new(counted())
            }
            .open_lent(Arc::clone(&profile), &mut acquired);
            assert!(!acquired, "{name}: no store may open");
            assert!(refused_root(&opened), "{name}");
            assert_eq!(entries(&dir), sorted(&[SESSION_LOCK, &name]));
            assert_eq!(std::fs::read_to_string(&leftover).unwrap(), saved);
            std::fs::remove_file(leftover).expect("remove the fixture file");
        }
    }

    /// A lent profile serves the drawing replay in draw mode and nothing extra otherwise. Run
    /// alone in a child, since the draw receipt is process-wide.
    #[cfg(draw_replay)]
    #[test]
    fn a_lent_profile_opens_the_replay_only_in_draw_mode() {
        use crate::runtime::Selected;
        use std::os::unix::fs::DirBuilderExt as _;

        if crate::test_support::ran_in_child(
            "startup::parent_bound::tests::ordinary::a_lent_profile_opens_the_replay_only_in_draw_mode",
        ) {
            return;
        }
        for (mode, draws) in [(StartMode::Normal, false), (StartMode::Draw, true)] {
            let scratch = Scratch::new("fl-lent");
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(scratch.dir())
                .expect("a private scratch folder");
            let dir = scratch
                .dir()
                .canonicalize()
                .expect("the scratch folder resolves");
            let profile = crate::profile_lock(&dir.join(SESSION_LOCK)).expect("scratch profile");
            let mut acquired = false;
            let opened = Ordinary {
                mode,
                ..Ordinary::new(counted())
            }
            .open_lent(profile, &mut acquired)
            .expect("a lent profile opens");
            assert!(acquired, "{mode:?}");
            assert_eq!(opened.replay.is_some(), draws, "{mode:?}");
            assert_eq!(
                matches!(opened.replay, Some(Selected::DrawReplay(_))),
                draws,
                "{mode:?}"
            );
        }
    }

    /// The budget a lent profile's opened state sends within is the one injected, so a cap set
    /// there refuses the request after its limit. Mutation: `open_lent` opens with its own budget.
    #[test]
    fn a_lent_profile_sends_within_the_injected_budget() {
        let scratch = Scratch::new("fl-budget");
        let profile = crate::profile_lock(&private_root(&scratch).join(SESSION_LOCK)).unwrap();
        let injected = Budget::limited(Some(2));
        let opened = Ordinary::new(injected.clone())
            .open_lent(profile, &mut false)
            .expect("a lent profile opens");
        assert!(opened.budgets.responses.reserve());
        assert!(opened.budgets.responses.reserve());
        assert!(
            !opened.budgets.responses.reserve(),
            "the third request is past the cap"
        );
        assert_eq!(injected.spent(), 2);
    }

    #[test]
    fn only_normal_shares_its_one_cap_with_claude_code() {
        let draw = Ordinary::production(StartMode::Draw.into());
        assert!(draw.claude_budget().is_none());
        for claude_first in [false, true] {
            let scratch = Scratch::new("claude-parent-budget");
            let profile = crate::profile_lock(&private_root(&scratch).join(SESSION_LOCK)).unwrap();
            let start = Ordinary::production(ParentBoundStart {
                mode: StartMode::Normal,
                live_budget: Some(1),
            });
            let opened = start.open_lent(profile, &mut false).unwrap();
            let claude = start.claude_budget().unwrap();
            if claude_first {
                assert!(claude.reserve());
                assert!(!opened.budgets.responses.reserve());
            } else {
                assert!(opened.budgets.responses.reserve());
                assert!(!claude.reserve());
            }
            assert!(!opened.budgets.messages.reserve());
        }
    }

    #[test]
    fn a_parent_bound_launch_uses_only_its_explicit_request_cap() {
        for (live_budget, expected) in [(None, [true; 3]), (Some(2), [true, true, false])] {
            let scratch = Scratch::new("parent-bound-launch-budget");
            let profile = crate::profile_lock(&private_root(&scratch).join(SESSION_LOCK)).unwrap();
            let opened = Ordinary::production(ParentBoundStart {
                mode: StartMode::Normal,
                live_budget,
            })
            .open_lent(profile, &mut false)
            .expect("a lent profile opens");
            let budgets = opened.budgets;
            assert_eq!(
                [
                    budgets.responses.reserve(),
                    budgets.messages.reserve(),
                    budgets.responses.reserve(),
                ],
                expected
            );
        }
    }

    /// The draw replay's own receipt allows one run, whether the injected budget is unlimited or
    /// spent: the first run's round reaches the send gate, and another run's fails before it. Run
    /// alone in a child, since the draw receipt is process-wide. Mutation: the replay serves every
    /// run.
    #[cfg(draw_replay)]
    #[tokio::test]
    async fn the_draw_replay_serves_one_run_whatever_the_budget() {
        use crate::connections::model::error::Failure;
        use crate::engines::responses::replay::MODEL;
        use crate::engines::{EngineFailure, Finish, RunRequest, SendGate, TurnEvent};
        use crate::runtime::Selected;
        use kumochi_protocol::message::{
            ConnectionKind, Effort, ModelChoice, ModelSlug, RunId, ThreadId,
        };

        if crate::test_support::ran_in_child(
            "startup::parent_bound::tests::ordinary::the_draw_replay_serves_one_run_whatever_the_budget",
        ) {
            return;
        }
        for budget in [Budget::default(), Budget::limited(Some(0))] {
            let scratch = Scratch::new("fl-draw-once");
            let profile = crate::profile_lock(&private_root(&scratch).join(SESSION_LOCK)).unwrap();
            let opened = Ordinary {
                mode: StartMode::Draw,
                ..Ordinary::new(budget)
            }
            .open_lent(profile, &mut false)
            .expect("a lent profile opens");
            let Some(Selected::DrawReplay(replay)) = opened.replay else {
                panic!("draw mode serves the replay");
            };
            for (run, finish) in [
                // The gate answers nobody, so the run it serves asks and is told to rebuild.
                (1, Finish::Failed(EngineFailure::Stream(Failure::Rebuild))),
                (2, Finish::Failed(EngineFailure::Provider)),
            ] {
                let mut request = RunRequest::for_tests(RunId(run), ThreadId(1), "draw");
                request.request.choice = Some(ModelChoice {
                    model: ModelSlug::new(MODEL).unwrap(),
                    effort: Effort::Low,
                    connection: ConnectionKind::ChatGpt,
                });
                let (events, mut finished) = tokio::sync::mpsc::channel(64);
                replay
                    .start(request.clone(), events, SendGate::closed(request.key))
                    .await;
                let mut last = None;
                while let Ok(event) = finished.try_recv() {
                    last = Some(event);
                }
                assert!(
                    matches!(&last, Some(TurnEvent::Finished(end)) if *end == finish),
                    "run {run}: {last:?}"
                );
            }
        }
    }

    /// Counts every model request and refuses none, so a fixture that asserts none were sent
    /// shows it whatever budget production passes.
    fn counted() -> Budget {
        Budget::limited(Some(u32::MAX))
    }

    fn private_root(scratch: &Scratch) -> PathBuf {
        use std::os::unix::fs::DirBuilderExt as _;

        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(scratch.dir())
            .unwrap();
        scratch.dir().canonicalize().unwrap()
    }

    #[test]
    fn a_lent_profile_refuses_a_newer_or_unreadable_authority_before_recovery() {
        let scratch = Scratch::new("fl-invalid-authority");
        let profile = crate::profile_lock(&private_root(&scratch).join(SESSION_LOCK)).unwrap();
        let path = profile.authority_path();
        rusqlite::Connection::open(path)
            .unwrap()
            .pragma_update(None, "user_version", 999)
            .unwrap();
        for corrupt in [false, true] {
            if corrupt {
                std::fs::write(path, b"not sqlite").unwrap();
            }
            let before = std::fs::read(path).unwrap();
            let opened = Ordinary::new(counted()).open_lent(Arc::clone(&profile), &mut false);
            assert!(
                matches!(opened, Err(BrainError::Authority)),
                "{:?}",
                opened.err()
            );
            assert_eq!(std::fs::read(path).unwrap(), before);
        }
    }

    #[test]
    fn an_empty_replacement_beside_a_purge_copy_never_opens() {
        let scratch = Scratch::new("fl-purge-empty");
        let dir = private_root(&scratch);
        let profile = crate::profile_lock(&dir.join(SESSION_LOCK)).unwrap();
        let old = dir.join(format!("{STORE_FILE}.purge-old"));
        let db = dir.join(STORE_FILE);
        std::fs::write(&old, b"old copy").unwrap();
        std::fs::write(&db, b"").unwrap();
        let mut acquired = false;
        assert!(matches!(
            Ordinary::new(counted()).open_lent(profile, &mut acquired),
            Err(BrainError::Store(StoreError::Retired))
        ));
        assert!(!acquired);
        assert_eq!(std::fs::metadata(db).unwrap().len(), 0);
        assert_eq!(std::fs::read(old).unwrap(), b"old copy");
        assert!(!dir.join(AUTHORITY_FILE).exists());
    }

    #[test]
    fn a_linked_authority_never_opens_even_for_history_only() {
        use crate::connections::authority::{Authority, Missing};

        for inline in [false, true] {
            let scratch = Scratch::new("fl-linked-authority");
            let dir = private_root(&scratch);
            let profile = crate::profile_lock(&dir.join(SESSION_LOCK)).unwrap();
            if inline {
                drop(Authority::open(&profile, Missing::Create).unwrap());
            } else {
                drop(Authority::open_legacy_fixture(&profile, Missing::Create).unwrap());
            }
            let path = profile.authority_path();
            let target = dir.join("target");
            std::fs::rename(path, &target).unwrap();
            let before = std::fs::read(&target).unwrap();
            for hard in [false, true] {
                if hard {
                    std::fs::hard_link(&target, path).unwrap();
                } else {
                    std::os::unix::fs::symlink(&target, path).unwrap();
                }
                assert!(matches!(
                    Ordinary::new(counted()).open_lent(Arc::clone(&profile), &mut false),
                    Err(BrainError::Authority)
                ));
                assert_eq!(std::fs::read(&target).unwrap(), before);
                assert_eq!(
                    entries(&dir),
                    sorted(&[SESSION_LOCK, STORE_FILE, AUTHORITY_FILE, "target"]),
                    "adoption removed the empty old file it made"
                );
                std::fs::remove_file(path).unwrap();
            }
        }
    }

    #[test]
    fn a_newer_history_store_never_creates_an_authority() {
        let scratch = Scratch::new("fl-newer-history");
        let dir = private_root(&scratch);
        let profile = crate::profile_lock(&dir.join(SESSION_LOCK)).unwrap();
        rusqlite::Connection::open(dir.join(STORE_FILE))
            .unwrap()
            .pragma_update(None, "user_version", 999)
            .unwrap();
        assert!(matches!(
            Ordinary::new(counted()).open_lent(profile, &mut false),
            Err(BrainError::Store(StoreError::NewerSchema {
                found: 999,
                ..
            }))
        ));
        assert!(!dir.join(AUTHORITY_FILE).exists());
    }

    #[test]
    fn each_lent_open_preserves_history_and_admits_the_same_host_once() {
        let scratch = Scratch::new("fl-history");
        let lock = private_root(&scratch).join(SESSION_LOCK);
        let open = || {
            Ordinary::new(counted())
                .open_lent(crate::profile_lock(&lock).unwrap(), &mut false)
                .unwrap()
        };
        let first = open();
        let thread = first.main_thread;
        let id = i64::try_from(thread.0).unwrap();
        drop(first);
        let db = scratch.dir().join(STORE_FILE);
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute("UPDATE threads SET title = 'kept' WHERE id = ?1", [id])
            .unwrap();
        let identity = || {
            rusqlite::Connection::open(scratch.dir().join(AUTHORITY_FILE))
                .unwrap()
                .query_row(
                    "SELECT lifetime, binding FROM control, profile_host",
                    [],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
                )
                .unwrap()
        };
        let (lifetime, binding) = identity();
        assert_eq!(lifetime, 1);
        let second = open();
        assert_eq!(second.main_thread, thread);
        drop(second);
        let (lifetime, reopened) = identity();
        assert_eq!(lifetime, 2);
        assert!(reopened == binding);
        let title: String = rusqlite::Connection::open(db)
            .unwrap()
            .query_row("SELECT title FROM threads WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(title, "kept");
    }

    const INIT_CHILD: &str = "KUMOCHI_TEST_FIRST_LIGHT_INIT_CHILD";
    const INITIALIZED: i32 = 77;
    const INTERRUPTED: i32 = 91;

    #[test]
    #[ignore = "child of the isolated interrupted-root test only"]
    fn interrupted_child() {
        use crate::connections::authority::Kind;
        use kumochi_protocol::message::RunId;

        if std::env::var(INIT_CHILD).as_deref() != Ok("interrupted_child") {
            return;
        }
        let support = std::env::current_dir().unwrap();
        assert_eq!(std::fs::read_dir(&support).unwrap().count(), 0);
        let custody = custody_at(&support).unwrap();
        let mut opened = Offline::new().open(&custody, &mut false).unwrap();
        opened
            .store
            .begin_turn(opened.main_thread, None, RunId(1), "committed")
            .unwrap();
        let Some(BoundOpen::Ready(authority)) = &mut opened.bound else {
            panic!("fresh authority");
        };
        let _pending = authority.begin(Kind::AnthropicKey, 0, 16).unwrap();
        std::process::exit(INTERRUPTED);
    }

    #[tokio::test]
    #[ignore = "requires a commissioned private APFS parent and no debug fixture (FIXTURE_ENV), \
        SSL_CERT_FILE or SSL_CERT_DIR in the test process (including Cargo config); \
        STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline -p kumochi-brain \
        --lib -- --ignored --exact \
        startup::parent_bound::tests::ordinary::an_interrupted_root_recovers_both_commits \
        --test-threads=1"]
    async fn an_interrupted_root_recovers_both_commits() {
        use rusqlite::{Connection, OpenFlags};

        if crate::test_support::ran_in_child(
            "startup::parent_bound::tests::ordinary::an_interrupted_root_recovers_both_commits",
        ) {
            return;
        }
        let support = offline_fixture("fl-interrupted");
        assert_eq!(
            fixture_exit(&support, "interrupted_child"),
            Some(INTERRUPTED)
        );
        let product = support.join(DATA_DIR);
        let kept = inodes(&product);
        for database in [STORE_FILE, AUTHORITY_FILE] {
            let wal = product.join(format!("{database}-wal"));
            assert!(std::fs::metadata(wal).unwrap().len() > 0);
        }
        let mut pre = Offline::new();
        let slot = Slot::default();
        assert_eq!(
            run_quit(&support, &mut pre, || Ok(slot.clone())).await,
            Ok(())
        );
        assert!(!slot.present());
        assert_eq!(pre.inner.budget.spent(), 0);
        assert_eq!(inodes(&product), kept);
        let read = |name: &str| {
            Connection::open_with_flags(product.join(name), OpenFlags::SQLITE_OPEN_READ_WRITE)
                .unwrap()
        };
        let run: (String, String, i64) = read(STORE_FILE)
            .query_row(
                "SELECT state, reason, (SELECT count(*) FROM events WHERE run = 1
                 AND kind = 'user' AND text = 'committed') FROM runs WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(run, ("failed".to_owned(), "crash".to_owned(), 1));
        let generation: (String, i64) = read(AUTHORITY_FILE)
            .query_row(
                "SELECT state, lifetime FROM generations, control WHERE kind = 'anthropic'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(generation, ("removed".to_owned(), 2));
        clean(&support, &[SESSION_LOCK, STORE_FILE, AUTHORITY_FILE]);
    }

    /// Run only by the test below, as a child in a fixture Support folder: the log installs the
    /// process's logger. The scene service runs before the log's blocking start.
    #[test]
    #[ignore = "subprocess fixture that installs process-wide services"]
    fn init_child() {
        if std::env::var_os(INIT_CHILD).is_none() {
            return;
        }
        let support = std::env::current_dir().unwrap();
        let custody = custody_at(&support).unwrap();
        let mut pre = Ordinary::production(ParentBoundStart {
            mode: StartMode::Normal,
            live_budget: Some(2),
        });
        let cleared = pre.clear(&custody).is_ok();
        let Ok(LogStart::Run(start)) = pre.log(&custody) else {
            std::process::exit(1);
        };
        let scene = kumochi_scene::deferred::running();
        let quiet = !tracing::dispatcher::has_been_set();
        let logger = start();
        let installed = logger.is_ok() && tracing::dispatcher::has_been_set();
        // The writer drops what it hasn't written when the logger closes, so wait for the line.
        let written = written_line(&support.join(DATA_DIR).join(LOGS_DIR));
        drop(logger);
        std::process::exit(if cleared && scene && quiet && installed && written {
            INITIALIZED
        } else {
            1
        });
    }

    /// Whether a whole `brain started` line reaches the one file in `logs` within 10 seconds.
    fn written_line(logs: &Path) -> bool {
        let by = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < by {
            let line = std::fs::read_dir(logs)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
                .any(|text| {
                    text.lines()
                        .next()
                        .is_some_and(|first| first.contains("brain started"))
                        && text.contains('\n')
                });
            if line {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn fixture_exit(dir: &Path, test: &str) -> Option<i32> {
        #[expect(
            clippy::disallowed_methods,
            reason = "this macOS test runs its own fixture child, which inherits no handles"
        )]
        let mut child = Command::new(std::env::current_exe().expect("this test binary"))
            .args(["--ignored", "--exact"])
            .arg(format!("startup::parent_bound::tests::ordinary::{test}"))
            .env_clear()
            .env(INIT_CHILD, test)
            .env("HOME", dir.join("home"))
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("run the fixture child");
        let by = std::time::Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().expect("the child's status") {
                break status;
            }
            if std::time::Instant::now() >= by {
                let stopped =
                    child.kill().is_ok() || child.try_wait().expect("the child's status").is_some();
                assert!(stopped, "couldn't stop the fixture child");
                let reap_by = std::time::Instant::now() + Duration::from_secs(2);
                while child.try_wait().expect("the child's status").is_none() {
                    assert!(
                        std::time::Instant::now() < reap_by,
                        "the fixture child didn't exit"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                panic!("the fixture child didn't end by its deadline");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        status.code()
    }

    /// The one log file in `product`'s `logs`, read and removed with its folder.
    fn take_log(product: &Path) -> (String, Vec<u8>) {
        let logs = product.join(LOGS_DIR);
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&logs).expect("the brain's logs") {
            let path = entry.expect("a log").path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            found.push((name, std::fs::read(&path).expect("read the log")));
            std::fs::remove_file(&path).expect("remove the log");
        }
        std::fs::remove_dir(&logs).expect("remove the logs folder");
        assert_eq!(found.len(), 1, "one file a day");
        found.remove(0)
    }

    /// The ordinary log runs the admitted logger in custody's `logs`: one `kumochi-brain` file
    /// whose first line includes the explicit cap, and no line names the Support folder.
    /// Mutation: the start writes no first line.
    #[test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    fn ordinary_logs_to_custodys_folder_through_the_admitted_logger() {
        use crate::test_support::SENTINEL;
        use kumochi_protocol::constants::{BRAIN_EXE, BRAIN_LOG, EDITION};

        let support = offline_fixture(&format!("fl-init-{SENTINEL}"));
        assert_eq!(fixture_exit(&support, "init_child"), Some(INITIALIZED));
        let product = support.join(DATA_DIR);
        assert_eq!(entries(&product), sorted(&[LOGS_DIR, SESSION_LOCK]));
        let (name, bytes) = take_log(&product);
        clean(&support, &[SESSION_LOCK]);
        assert!(name.starts_with(&format!("{BRAIN_LOG}.")), "{name}");
        let text = String::from_utf8(bytes).expect("text lines");
        let first = text.lines().next().unwrap_or_default();
        let fields = format!(
            " INFO {BRAIN_EXE}: brain started build={:?} identity={DATA_DIR:?} edition={EDITION:?} live_budget=2",
            kumochi_protocol::BUILD_ID
        );
        assert!(first.ends_with(&fields), "{first}");
        assert!(!text.contains(SENTINEL), "no line names the Support folder");
    }

    /// An owed erase refuses after admission with nothing made: no brain log, no store, no
    /// authority; the settlement is clean, so the start ends 80. The held read admits the marker
    /// first, so a read that always failed couldn't pass. Mutation: the gate reads nothing.
    #[tokio::test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    async fn an_owed_erase_refuses_before_the_log_and_the_store() {
        use std::os::unix::fs::OpenOptionsExt as _;

        use crate::erase::{Models, owed_held};

        const MARKER: &str = "erase-keep-models.pending";
        let support = offline_fixture("fl-erase-owed");
        drop(SessionCustody::bootstrap_at(&support).expect("an earlier run's root"));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(support.join(DATA_DIR).join(MARKER))
            .expect("an owed erase");
        let custody = custody_at(&support).expect("custody");
        let lock = custody.lock().expect("real custody");
        assert_eq!(lock.marker_len(MARKER), Ok(Some(0)));
        assert!(matches!(owed_held(lock), Ok(Some(owed)) if owed.models == Models::Keep));
        drop(custody);
        let mut pre = Offline {
            logs: true,
            ..Offline::new()
        };
        assert_eq!(
            run_quit(&support, &mut pre, || Ok(Slot::default())).await,
            Err(ParentBoundError::EraseOwed)
        );
        assert!(!pre.opened, "no store opened");
        clean(&support, &[MARKER, SESSION_LOCK]);
    }

    /// A root moved from custody's chain after custody took it: the erase gate refuses before
    /// anything is read or made (76 at the stage), and settlement fails the instance, so the
    /// process ends 70. Mutation: the gate skips its chain check.
    #[tokio::test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    async fn a_root_moved_before_the_gate_makes_nothing_and_settles_incomplete() {
        use std::os::unix::fs::DirBuilderExt as _;

        let support = offline_fixture("fl-gate-moved");
        let (product, moved) = (support.join(DATA_DIR), support.join("moved"));
        let move_root = || {
            std::fs::rename(&product, &moved).expect("move the root");
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&product)
                .expect("a stand-in root");
        };
        let custody = custody_at(&support).expect("custody");
        move_root();
        assert!(matches!(
            Ordinary::new(counted()).clear(&custody),
            Err(BrainError::Store(StoreError::Folder(error)))
                if error.kind() == io::ErrorKind::AlreadyExists
        ));
        drop(custody);
        let restore = || {
            std::fs::remove_dir(&product).expect("remove the stand-in");
            std::fs::rename(&moved, &product).expect("restore the root");
        };
        restore();
        let mut pre = Offline {
            logs: true,
            ..Offline::new()
        };
        let ran = timeout(
            PATIENCE,
            Box::pin(run(
                FakePair::ending(Ended::Quit { deadline: later() }),
                &live(),
                later(),
                &mut pre,
                || {
                    let custody = custody_at(&support);
                    move_root();
                    custody
                },
                || Ok(Slot::default()),
            )),
        )
        .await
        .expect("the run settles");
        assert_eq!(ran, Err(ParentBoundError::Incomplete));
        assert!(!pre.opened);
        assert!(entries(&product).is_empty(), "nothing in the stand-in");
        restore();
        clean(&support, &[SESSION_LOCK]);
    }

    /// A marker the held read can't admit, a folder at its name, confirms nothing: the start is
    /// custody's refusal (76), never an owed erase (80), and nothing is logged or opened.
    /// Mutation: map a failed read to owed.
    #[tokio::test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    async fn an_unreadable_marker_refuses_as_custody_not_as_owed() {
        use std::os::unix::fs::DirBuilderExt as _;

        const MARKER: &str = "erase-remove-models.pending";
        let support = offline_fixture("fl-erase-unread");
        drop(SessionCustody::bootstrap_at(&support).expect("an earlier run's root"));
        let marker = support.join(DATA_DIR).join(MARKER);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&marker)
            .expect("a folder at the marker's name");
        let custody = custody_at(&support).expect("custody");
        assert_eq!(
            custody.lock().expect("real custody").marker_len(MARKER),
            Err(crate::platform::Untrusted::Unsafe)
        );
        drop(custody);
        let mut pre = Offline {
            logs: true,
            ..Offline::new()
        };
        assert_eq!(
            run_quit(&support, &mut pre, || Ok(Slot::default())).await,
            Err(ParentBoundError::Refused)
        );
        assert!(!pre.opened, "no store opened");
        assert_eq!(
            entries(&support.join(DATA_DIR)),
            sorted(&[MARKER, SESSION_LOCK]),
            "no log"
        );
        std::fs::remove_dir(&marker).expect("remove the marker folder");
        clean(&support, &[SESSION_LOCK]);
    }

    /// A link at `logs` refuses the log (76) and nothing follows it or opens the store.
    #[tokio::test]
    #[ignore = "requires exact-head review and a bounded native fixture-parent commission"]
    async fn a_refused_logs_folder_ends_the_start_before_the_store() {
        use std::os::unix::fs::DirBuilderExt as _;

        let support = offline_fixture("fl-logs-link");
        drop(SessionCustody::bootstrap_at(&support).expect("an earlier run's root"));
        let elsewhere = support.join("elsewhere");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&elsewhere)
            .expect("a link target");
        std::os::unix::fs::symlink(&elsewhere, support.join(DATA_DIR).join(LOGS_DIR))
            .expect("a link at logs");
        let mut pre = Offline {
            logs: true,
            ..Offline::new()
        };
        assert_eq!(
            run_quit(&support, &mut pre, || Ok(Slot::default())).await,
            Err(ParentBoundError::Refused)
        );
        assert!(!pre.opened, "no store opened");
        assert!(entries(&elsewhere).is_empty(), "the link wasn't followed");
        std::fs::remove_dir(&elsewhere).expect("remove the link target");
        clean(&support, &[LOGS_DIR, SESSION_LOCK]);
    }
}
