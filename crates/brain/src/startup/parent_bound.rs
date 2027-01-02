//! The parent-bound start: admission, the stage driver, serving and settlement, through one root
//! that owns the stages, the instance attempt and the process services and settles them in one
//! order, so nothing that started outlives custody. Only a build that supports the mode, macOS,
//! has prerequisites that are ready; every other build refuses at `ready`.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kumochi_protocol::constants::{AUTHORITY_FILE, CONFIG_FILE, STORE_FILE};
use kumochi_protocol::message::{CAPABILITY_LEN, EraseState, Incarnation, IssueSession, Remaining};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::custody::{CustodyError, SessionCustody};
use super::instance::{InstanceAttempt, InstanceStore, OwnedKey};
use super::{Checkpoint, OpenedState, Stages, VaultHeld};
use crate::config::tuning::{OAuthTuning, TokenTuning};
use crate::connections::authority::BoundOpen;
use crate::connections::model::budget::Budget;
use crate::erase::Models;
use crate::platform::credential::CredentialStoreError;
use crate::platform::{self, ContainmentTier, LeafLaunch, Mode, SessionLock, native_workers};
use crate::runtime::{Brain, Ended, Quit, Selected, Shutdown, Stage, Terminal, account::Accounts};
use crate::shell_process::ShellProcess;
use crate::store::StoreError;
use crate::{BrainError, ParentBoundError, StartMode};
use kumochi_protocol::constants::ParentBoundStart;

/// How long admission and the stages have, from before the first bootstrap action. Settlement
/// has no admission deadline.
pub(crate) const ADMISSION: Duration = Duration::from_secs(10);

/// How long helper retirement waits for its reaps from teardown's start, beside the runtime's
/// drains: half a second inside the shell's 3 s grace [guess]. It bounds no runtime wait.
pub const HELPER_TARGET: Duration = Duration::from_millis(2500);

pub(crate) mod gate;
use gate::GATE_RETRY;
pub(crate) use gate::HelpersGate;

/// This build doesn't start parent-bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("parent-bound startup isn't ready")]
pub(in crate::startup) struct NotReady;

pub(crate) type EraseProfile =
    fn(&Arc<SessionLock>, Models, &mut crate::erase::Finalization) -> Result<u32, Remaining>;

const ENABLE_BOUND_ERASE: bool = true;

/// What parent-bound startup takes from outside the shared stages.
pub(in crate::startup) trait Prerequisites {
    /// Probe a committed-on-disk erase under custody before READY starts the socket greeting.
    fn probe_erase(&mut self, _: &SessionCustody) {}
    /// Checks what must hold before any state opens, once the session is committed, asking `live`
    /// before each native call and stopping for good once it says no; a call already made may
    /// finish.
    ///
    /// # Errors
    /// `Busy` when an earlier build's state may be there, otherwise `Refused`.
    fn preflight(&mut self, live: &mut dyn FnMut() -> bool) -> Result<(), ParentBoundError>;
    /// Refuses until every prerequisite is in place, before any process effect.
    fn ready(&self) -> Result<(), NotReady>;
    /// The erase gate for the product folder `custody` holds, before anything is made in it.
    ///
    /// # Errors
    /// A refusal when custody's root has moved, `EraseOwed` when the markers may owe an erase.
    fn clear(&mut self, custody: &SessionCustody) -> Result<(), BrainError>;
    fn erase_profile(&self) -> Option<EraseProfile> {
        None
    }
    /// Starts the process-wide services and makes the log's folder under `custody`, on this
    /// thread, and returns the log's start.
    fn log(&mut self, custody: &SessionCustody) -> Result<LogStart, BrainError>;
    /// Opens the profile under `custody`'s loan. Sets `acquired` once it holds a store, even if
    /// it fails after.
    fn open(
        &mut self,
        custody: &SessionCustody,
        acquired: &mut bool,
    ) -> Result<OpenedState, BrainError>;
    fn accounts(
        &mut self,
        oauth: OAuthTuning,
        tokens: TokenTuning,
        profile: Arc<SessionLock>,
        bound: Option<BoundOpen>,
    ) -> Result<(Accounts, VaultHeld), BrainError>;
    /// The helpers' gate on the edition's helpers lock beside `custody`'s product folder, or None
    /// where the mode's tier doesn't hold Group or the start is a drawing replay; workers that
    /// need it don't start.
    ///
    /// # Errors
    /// When the lock file can't be opened or the gate can't start. A busy lock isn't one.
    fn containment(
        &mut self,
        custody: &SessionCustody,
        launch: LeafLaunch,
    ) -> Result<Option<HelpersGate>, BrainError>;
    fn speech_start(&mut self) -> Option<gate::SpeechStart> {
        None
    }
    fn claude_budget(&self) -> Option<Budget> {
        None
    }
}

/// The log's start: production's blocking work, which the root runs off the dispatcher, or a
/// fixture's, already done on its own thread.
pub(in crate::startup) enum LogStart {
    Run(platform::LogInstall),
    #[cfg_attr(
        not(any(test, all(debug_assertions, feature = "test-support"))),
        expect(dead_code, reason = "only the fixtures start their log in place")
    )]
    Done(ProcessInit),
}

/// What `log` started, held until the root has settled.
#[derive(Default)]
pub(in crate::startup) struct ProcessInit {
    /// The started logger, closed after custody by dropping it off the dispatcher.
    log: Option<Box<dyn Send>>,
    /// A test's thread-scoped subscriber, which drops on the thread that installed it.
    #[cfg(test)]
    pub(in crate::startup) _scoped: Option<tracing::subscriber::DefaultGuard>,
}

impl ProcessInit {
    fn logged(log: Box<dyn Send>) -> Self {
        Self {
            log: Some(log),
            #[cfg(test)]
            _scoped: None,
        }
    }
}

/// The parent-bound prerequisites: ready only where parent-bound is supported, the macOS build.
/// No name an earlier build wrote may be in the Keychain. The root is the
/// one custody holds, an earlier run's or a new one; the store, the authority and the settings
/// judge what's in it. The log is in its `logs`; the helpers' gate starts enabled workers.
pub(in crate::startup) struct Ordinary {
    /// The run's model requests; OAuth and catalog traffic never draw on it.
    budget: Budget,
    /// The drawing replay, which only the macOS `first-light` debug build opens.
    mode: StartMode,
    /// Set by the first `open`: the profile opens once per process.
    opened: bool,
    /// The latched legacy check: the platform's, or a test's.
    legacy: fn(&mut dyn FnMut() -> bool) -> Result<(), CredentialStoreError>,
    erase_probe: Option<Result<(), BrainError>>,
}

impl Ordinary {
    /// The one voice start. English spoken replies run in the brain, so a normal start offers it
    /// even when `mode` has no speech worker.
    fn speech(&self, mode: platform::SpeechMode) -> Option<gate::SpeechStart> {
        if self.mode != StartMode::Normal {
            return None;
        }
        Some(match mode {
            platform::SpeechMode::Off => Box::new(|_| {
                (
                    crate::runtime::voice::absent(),
                    crate::runtime::voice::absent(),
                )
            }),
            platform::SpeechMode::Replies | platform::SpeechMode::Leaf => {
                Box::new(move |job| native_workers::late_speech(mode, job))
            }
        })
    }

    /// Opens the profile custody lent, once its root passed the checks, with this start's replay.
    fn open_lent(
        &self,
        profile: Arc<SessionLock>,
        acquired: &mut bool,
    ) -> Result<OpenedState, BrainError> {
        if self.mode == StartMode::Draw && !untouched(profile.data_dir()) {
            return Err(root_refusal());
        }
        let replay = replay(self.mode)?;
        super::open_state_held(profile, replay, self.budget.clone(), acquired)
    }

    /// A parent-bound start uses only its explicit cap; the detached route reads the environment.
    pub(in crate::startup) fn production(start: ParentBoundStart) -> Self {
        Self {
            mode: start.mode,
            ..Self::new(Budget::limited(start.live_budget))
        }
    }

    /// A normal start whose model requests draw on `budget`; production reaches it only through
    /// [`Ordinary::production`].
    fn new(budget: Budget) -> Self {
        Self {
            budget,
            mode: StartMode::Normal,
            opened: false,
            legacy: platform::credential::legacy_preflight,
            erase_probe: None,
        }
    }
}

fn root_refusal() -> BrainError {
    BrainError::Store(StoreError::Folder(io::ErrorKind::AlreadyExists.into()))
}

/// A token custody lends nothing, so nothing is read or made under it.
fn no_lock() -> BrainError {
    BrainError::ProfileLock(io::ErrorKind::NotFound.into())
}

/// The erase gate on custody's held product folder: a root moved from custody's chain refuses
/// before anything reads it, then the markers' read decides.
pub(in crate::startup) fn clear_held(lock: &platform::InstanceLock) -> Result<(), BrainError> {
    if !lock.intact() {
        return Err(root_refusal());
    }
    erase_gate(&crate::erase::owed_held(lock))
}

/// What the erase markers' read means for a start: an erase they confirm is owed refuses as owed
/// (80). A read that failed, or markers that contradict each other, confirm nothing either way,
/// so they refuse as custody's root does (76), never as owed and never as nothing owed.
pub(in crate::startup) fn erase_gate<T>(
    read: &Result<Option<T>, platform::Untrusted>,
) -> Result<(), BrainError> {
    match read {
        Ok(None) => Ok(()),
        Ok(Some(_)) => Err(BrainError::EraseOwed),
        Err(_) => Err(root_refusal()),
    }
}

/// Even a newly created root must still have no files the replay could open or replace.
fn untouched(folder: &Path) -> bool {
    let databases = [STORE_FILE, AUTHORITY_FILE].into_iter().flat_map(|db| {
        ["", "-wal", "-shm", "-journal"].map(|suffix| folder.join(format!("{db}{suffix}")))
    });
    let store = folder.join(STORE_FILE);
    databases
        .chain([
            folder.join(CONFIG_FILE),
            folder.join(format!("{CONFIG_FILE}.tmp")),
        ])
        .chain(crate::store::purge_files(&store))
        .all(|path| {
            std::fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        })
}

impl Prerequisites for Ordinary {
    fn claude_budget(&self) -> Option<Budget> {
        (self.mode == StartMode::Normal).then(|| self.budget.clone())
    }

    fn speech_start(&mut self) -> Option<gate::SpeechStart> {
        self.speech(platform::speech_mode())
    }

    fn probe_erase(&mut self, custody: &SessionCustody) {
        self.erase_probe = Some(custody.lock().ok_or_else(no_lock).and_then(clear_held));
    }

    fn preflight(&mut self, live: &mut dyn FnMut() -> bool) -> Result<(), ParentBoundError> {
        (self.legacy)(live).map_err(|error| match error {
            CredentialStoreError::Legacy => ParentBoundError::Busy,
            _ => ParentBoundError::Refused,
        })
    }

    fn ready(&self) -> Result<(), NotReady> {
        if platform::supports(Mode::ParentBound) {
            Ok(())
        } else {
            Err(NotReady)
        }
    }

    fn clear(&mut self, custody: &SessionCustody) -> Result<(), BrainError> {
        let lock = custody.lock().ok_or_else(no_lock)?;
        if !lock.intact() {
            return Err(root_refusal());
        }
        self.erase_probe.take().unwrap_or_else(|| clear_held(lock))
    }

    fn erase_profile(&self) -> Option<EraseProfile> {
        (ENABLE_BOUND_ERASE
            && self.mode == StartMode::Normal
            && !kumochi_protocol::constants::SCOPED_GATE)
            .then_some(super::erase_profile)
    }

    fn log(&mut self, custody: &SessionCustody) -> Result<LogStart, BrainError> {
        crate::logging::install_panic_hook();
        kumochi_scene::deferred::start()?;
        platform::brain_log(custody.lock().ok_or_else(no_lock)?, self.budget.limit())
            .map(LogStart::Run)
    }

    fn open(
        &mut self,
        custody: &SessionCustody,
        acquired: &mut bool,
    ) -> Result<OpenedState, BrainError> {
        if std::mem::replace(&mut self.opened, true) {
            return Err(root_refusal());
        }
        let profile = custody.lend().ok_or_else(no_lock)?;
        let lock = custody.lock().ok_or_else(no_lock)?;
        // A root moved from custody's held chain opens nothing, and the store is held in the folder
        // custody holds before SQLite's first call, so a later move or a new folder at its name
        // can't redirect it.
        if !custody.intact() {
            return Err(root_refusal());
        }
        let store = profile.data_dir().join(STORE_FILE);
        if !lock.hold_store(&crate::store::held_names(&store, profile.authority_path())) {
            return Err(root_refusal());
        }
        let opened = self.open_lent(profile, acquired)?;
        // The hooks must be seen serving the store's first open; on refusal that open closes.
        if !lock.store_observed(&store) {
            tracing::warn!("the store's first open didn't go through custody's folder");
            return Err(root_refusal());
        }
        tracing::info!("the store's first open went through custody's folder");
        Ok(opened)
    }

    fn accounts(
        &mut self,
        oauth: OAuthTuning,
        tokens: TokenTuning,
        profile: Arc<SessionLock>,
        bound: Option<BoundOpen>,
    ) -> Result<(Accounts, VaultHeld), BrainError> {
        let net = crate::account_net();
        match bound.ok_or(BrainError::Authority)? {
            BoundOpen::HistoryOnly => Accounts::history_only(net, oauth, tokens)
                .map(|accounts| (accounts, Arc::default())),
            BoundOpen::Ready(authority) => {
                let worker = crate::connections::account::Worker::admitted(
                    Arc::clone(&net.clock),
                    profile,
                    *authority,
                );
                let held = worker.held();
                Accounts::spawn(worker, net, oauth, tokens).map(|accounts| (accounts, held))
            }
        }
        .map_err(BrainError::Accounts)
    }

    fn containment(
        &mut self,
        custody: &SessionCustody,
        launch: LeafLaunch,
    ) -> Result<Option<HelpersGate>, BrainError> {
        // The drawing replay has no helper: its picture is generated, and a screen worker under
        // it would capture the real screen.
        if self.mode == StartMode::Draw
            || native_workers::contained(Mode::ParentBound, ContainmentTier::Group).is_err()
        {
            return Ok(None);
        }
        let file = custody
            .lock()
            .ok_or_else(no_lock)?
            .helpers_lock()
            .map_err(BrainError::Helpers)?;
        let image = std::env::current_exe().map_err(BrainError::Helpers)?;
        HelpersGate::open(gate::admitting(file, image, launch), GATE_RETRY)
            .map(Some)
            .map_err(BrainError::Helpers)
    }
}

/// What a parent-bound start serves in `mode`: the configured engines, or the drawing replay on
/// its own receipt, which only the macOS `first-light` debug build compiles in.
pub(crate) fn replay(mode: StartMode) -> Result<Option<Selected>, BrainError> {
    match mode {
        StartMode::Normal => Ok(None),
        #[cfg(all(target_os = "macos", draw_replay))]
        StartMode::Draw => {
            crate::connections::model::text_observation::Observation::prepare_draw();
            crate::replay_engine(StartMode::Draw)
        }
        #[cfg(not(all(target_os = "macos", draw_replay)))]
        StartMode::Draw => Err(BrainError::Fixture(io::Error::other(
            "drawing replay is not compiled in",
        ))),
    }
}

/// What each stage was seen to do when the root settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Settled {
    pub(in crate::startup) runtime: Shutdown,
    /// Confirmed when, at the join, every helper the gate's job registered was seen reaped, or
    /// there was no job; Failed otherwise.
    pub(crate) helpers: Stage,
    /// The instance attempt's settlement, Failed once the root its custody holds stops passing;
    /// Confirmed when there was none.
    pub(crate) item: Stage,
}

/// The inherited pair as admission drives it: the platform's own, or a test's.
pub(crate) trait AdmissionPair {
    type Keyed;
    type Greeted;
    /// Keys the responder from `key`; the caller wipes its own copy right after.
    fn key(self, key: &[u8; CAPABILITY_LEN]) -> Option<Self::Keyed>;
    /// READY, the handshake and the greeting by `by`; `reserve` reserves Welcome's session.
    fn admit(
        keyed: Self::Keyed,
        shell: &ShellProcess,
        by: Instant,
        reserve: impl FnOnce() -> IssueSession,
    ) -> impl Future<Output = Option<Self::Greeted>>;
    /// Whether the shell closed either leg of the pair, seen without reading it.
    fn closed(pair: &Self) -> bool;
    /// The same once greeted, when the legs are served through their record adapters.
    fn closed_greeted(greeted: &Self::Greeted) -> bool;
    /// The greeted pair's cell, set once either leg refuses.
    fn cell(greeted: &Self::Greeted) -> watch::Receiver<bool>;
    /// `ShellTuning` by `by`, written only while the parent and the clock both still pass, then
    /// the runtime on both legs, lent by `greeted`, with `terminal`, until it ends. The legs stay
    /// open until the root drops `greeted`.
    fn serve(
        greeted: &mut Self::Greeted,
        brain: &mut Brain,
        terminal: Terminal,
        shell: &ShellProcess,
        by: Instant,
    ) -> impl Future<Output = Ended>;
    /// Serves only the owed erase on the committed pair, without opening the profile.
    fn maintain(
        _: &mut Self::Greeted,
        _: &ShellProcess,
        _: Instant,
        _: impl FnMut(Models) -> JoinHandle<EraseState>,
    ) -> impl Future<Output = Result<(), ParentBoundError>> {
        std::future::ready(Err(ParentBoundError::EraseOwed))
    }
}

#[derive(Clone, Copy)]
enum Served {
    Ordinary(Ended),
    Maintained,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Staged {
    Ordinary,
    EraseOwed,
}

/// Starts a parent-bound brain on `pair` with the ordinary prerequisites, which refuse at
/// `ready` on every build that doesn't support the mode.
pub(crate) async fn run_production(
    pair: platform::InheritedPair,
    shell: &ShellProcess,
    by: Instant,
    start: ParentBoundStart,
) -> Result<(), ParentBoundError> {
    Box::pin(run::<platform::InstanceItem, _>(
        pair,
        shell,
        by,
        &mut Ordinary::production(start),
        || SessionCustody::bootstrap(start.mode),
        platform::InstanceItem::admit,
    ))
    .await
}

/// Admits, stages and serves on one root, then settles it whatever happened, and maps the two.
async fn run<S: InstanceStore, P: AdmissionPair>(
    pair: P,
    shell: &ShellProcess,
    by: Instant,
    pre: &mut impl Prerequisites,
    custody: impl FnOnce() -> Result<SessionCustody, CustodyError>,
    store: impl FnOnce() -> Result<S, S::Error>,
) -> Result<(), ParentBoundError> {
    let mut root = Root::<S>::new();
    let (served, greeted) = root.serve(pair, shell, by, pre, custody, store).await;
    let quit = match served {
        Ok(Served::Ordinary(Ended::Quit { deadline })) => Some(deadline),
        _ => None,
    };
    exit(&served, root.settle(quit, greeted).await)
}

/// 0 for completed maintenance or an authenticated Quit, with every stage Confirmed. Any stage
/// short of Confirmed, or an incomplete Quit, is Incomplete over every other result.
fn exit(
    served: &Result<Served, ParentBoundError>,
    settled: Settled,
) -> Result<(), ParentBoundError> {
    let Shutdown {
        quit,
        store,
        settings,
        claude,
        account,
    } = settled.runtime;
    let confirmed = [
        store,
        settings,
        claude,
        account,
        settled.helpers,
        settled.item,
    ]
    .iter()
    .all(|stage| *stage == Stage::Confirmed);
    if !confirmed || quit == Some(Quit::Incomplete) {
        return Err(ParentBoundError::Incomplete);
    }
    match served {
        Ok(Served::Ordinary(Ended::Quit { .. })) if quit == Some(Quit::Complete) => Ok(()),
        Ok(Served::Maintained) => Ok(()),
        Ok(_) => Err(ParentBoundError::Refused),
        Err(refused) => Err(*refused),
    }
}

/// Owns everything a parent-bound start makes, from its first stage to its settlement.
pub(crate) struct Root<S: InstanceStore> {
    /// Set by the first `admit`, before anything else it does, so admission runs once.
    admitting: bool,
    stages: Stages,
    /// The attempt and the custody it holds, set before its first publish.
    instance: Option<InstanceAttempt<S>>,
    /// The helpers' gate, from the stages until teardown.
    helpers: Option<HelpersGate>,
    init: Option<ProcessInit>,
}

impl<S: InstanceStore> Root<S> {
    pub(crate) fn new() -> Self {
        Self {
            admitting: false,
            stages: Stages::default(),
            instance: None,
            helpers: None,
            init: None,
        }
    }

    /// Opens the profile, then starts the shared stages, passing `checkpoint` after each, and
    /// returns the account worker's vault flag: none for a profile opened for history alone,
    /// whose vault is never held. Whatever started stays here on an error, for `settle`.
    pub(in crate::startup) fn start(
        &mut self,
        pre: &mut impl Prerequisites,
        mut checkpoint: impl FnMut(Checkpoint, &mut Stages) -> Result<(), BrainError>,
    ) -> Result<Option<VaultHeld>, BrainError> {
        let custody = self
            .instance
            .as_ref()
            .expect("admission holds the attempt before any stage starts")
            .custody();
        let mut opened = pre.open(custody, &mut self.stages.acquired)?;
        let bound = opened.bound.take();
        let history_only = matches!(bound, Some(BoundOpen::HistoryOnly));
        self.stages
            .start(
                opened,
                |oauth, tokens, profile| pre.accounts(oauth, tokens, profile, bound),
                &mut checkpoint,
            )
            .map(|held| (!history_only).then_some(held))
    }

    /// Admits the parent shell on `pair` by `by`: a fence, this process as the item's writer,
    /// custody, a fence again, the item, the key, READY, the handshake and the greeting, then the
    /// commit claim. `store` comes before `custody` in every mode, so a process that isn't
    /// entitled to the item looks up, makes and locks no folder. It runs once: a later call
    /// refuses without touching the root. The attempt is in the root before its first
    /// item call, so settlement finds whatever a refusal or a dropped call left.
    ///
    /// # Errors
    /// `Busy` when another session holds custody, `Untrusted` when custody's admission refused the
    /// data folder, a folder above it or its lock, otherwise `Refused`.
    pub(crate) async fn admit<P: AdmissionPair>(
        &mut self,
        pair: P,
        shell: &ShellProcess,
        by: Instant,
        custody: impl FnOnce() -> Result<SessionCustody, CustodyError>,
        store: impl FnOnce() -> Result<S, S::Error>,
    ) -> Result<(P::Greeted, LeafLaunch), ParentBoundError> {
        if std::mem::replace(&mut self.admitting, true) {
            return Err(ParentBoundError::Refused);
        }
        let fence = || -> Result<(), ParentBoundError> {
            shell.fence().map_err(|_| ParentBoundError::Refused)?;
            if Instant::now() >= by {
                return Err(ParentBoundError::Refused);
            }
            Ok(())
        };
        fence()?;
        if P::closed(&pair) {
            return Err(ParentBoundError::Refused);
        }
        let store = Arc::new(store().map_err(|_| ParentBoundError::Refused)?);
        let custody = custody().map_err(|error| match error {
            CustodyError::Busy => ParentBoundError::Busy,
            CustodyError::Untrusted => ParentBoundError::Untrusted,
            _ => ParentBoundError::Refused,
        })?;
        fence()?;
        let attempt = self.instance.insert(InstanceAttempt::new(custody, store));
        let key = OwnedKey::generate().map_err(|_| ParentBoundError::Refused)?;
        attempt
            .publish(key.key(), by.into_std(), shell)
            .await
            .map_err(|_| ParentBoundError::Refused)?;
        let keyed = pair.key(key.key()).ok_or(ParentBoundError::Refused)?;
        drop(key);
        let incarnation = Incarnation(getrandom::u64().map_err(|_| ParentBoundError::Refused)?);
        let epochs = &mut self.stages.epochs;
        let greeted = P::admit(keyed, shell, by, || epochs.reserve(incarnation))
            .await
            .ok_or(ParentBoundError::Refused)?;
        // No await from here to the claim, so a loss either lands before it or loses to it.
        fence()?;
        if P::closed_greeted(&greeted) {
            return Err(ParentBoundError::Refused);
        }
        #[cfg(test)]
        if let Some(hook) = BEFORE_CLAIM.take() {
            hook();
        }
        let committed = shell.claim_commit().ok_or(ParentBoundError::Refused)?;
        Ok((greeted, LeafLaunch::committed(committed, incarnation)))
    }

    /// Admits, then runs the stages, then serves until the runtime ends. Returns the greeted pair
    /// too, once there is one, so its legs close only at settlement; a fatal end drops it here,
    /// so the shell sees EOF before any cleanup is awaited.
    async fn serve<P: AdmissionPair>(
        &mut self,
        pair: P,
        shell: &ShellProcess,
        by: Instant,
        pre: &mut impl Prerequisites,
        custody: impl FnOnce() -> Result<SessionCustody, CustodyError>,
        store: impl FnOnce() -> Result<S, S::Error>,
    ) -> (Result<Served, ParentBoundError>, Option<P::Greeted>) {
        let custody = || {
            let held = custody()?;
            pre.probe_erase(&held);
            Ok(held)
        };
        let (mut greeted, launch) = match self.admit(pair, shell, by, custody, store).await {
            Ok(admitted) => admitted,
            Err(refused) => return (Err(refused), None),
        };
        match self
            .stage(
                pre,
                shell,
                by,
                &P::cell(&greeted),
                || P::closed_greeted(&greeted),
                launch,
            )
            .await
        {
            Err(refused) => return (Err(refused), Some(greeted)),
            Ok(Staged::EraseOwed) => {
                let (Some(erase), Some(profile)) = (
                    pre.erase_profile(),
                    self.instance
                        .as_ref()
                        .and_then(|attempt| attempt.custody().lend()),
                ) else {
                    return (Err(ParentBoundError::EraseOwed), Some(greeted));
                };
                let maintained =
                    P::maintain(&mut greeted, shell, by, super::attempts(&profile, erase)).await;
                return (maintained.map(|()| Served::Maintained), Some(greeted));
            }
            Ok(Staged::Ordinary) => {}
        }
        let terminal = Terminal::new(P::cell(&greeted), shell.loss());
        let brain = self
            .stages
            .brain
            .as_mut()
            .expect("the stages built the brain");
        if let Some(gate) = &self.helpers
            && let Some(start) = pre.speech_start()
            && let Some(send) = brain.expect_speech()
        {
            gate.when_open(Box::new(move |job| {
                if !send.is_closed() {
                    drop(send.send(start(job)));
                }
            }));
        }
        let ended = P::serve(&mut greeted, brain, terminal, shell, by).await;
        let kept = (!matches!(ended, Ended::Fatal(_))).then_some(greeted);
        (Ok(Served::Ordinary(ended)), kept)
    }

    /// Runs the stages for a committed admission, each behind a fence and the clock: on entry,
    /// again once the prerequisites are ready, then the erase gate. An ordinary start runs the
    /// preflight only while the parent, the clock and the session's `cell` all pass, and checks
    /// again when it returns. Then the log's blocking start runs off the dispatcher, followed
    /// by another fence so a slow log opens nothing for a shell that's gone.
    /// Speech registers with the gate only after an ordinary start completes.
    ///
    /// # Errors
    /// `Unsupported` when the prerequisites aren't ready, the preflight's own refusal while the
    /// session is live, `EraseOwed`, `Retired` or `Busy` at the open, otherwise `Refused`.
    async fn stage(
        &mut self,
        pre: &mut impl Prerequisites,
        shell: &ShellProcess,
        by: Instant,
        cell: &watch::Receiver<bool>,
        closed: impl Fn() -> bool + Copy,
        launch: LeafLaunch,
    ) -> Result<Staged, ParentBoundError> {
        let fence = || -> Result<(), BrainError> {
            let refused =
                || BrainError::NativeRuntime(std::io::ErrorKind::ConnectionAborted.into());
            shell.fence().map_err(|_| refused())?;
            if Instant::now() >= by || closed() {
                return Err(refused());
            }
            Ok(())
        };
        fence().map_err(|_| ParentBoundError::Refused)?;
        pre.ready().map_err(|_| ParentBoundError::Unsupported)?;
        fence().map_err(|_| ParentBoundError::Refused)?;
        let refusal = |error| match error {
            BrainError::Store(StoreError::Retired) => ParentBoundError::Retired,
            BrainError::EraseOwed => ParentBoundError::EraseOwed,
            BrainError::ProfileBusy => ParentBoundError::Busy,
            _ => ParentBoundError::Refused,
        };
        let custody = self
            .instance
            .as_ref()
            .expect("admission holds the attempt before any stage starts")
            .custody();
        match pre.clear(custody) {
            Ok(()) => {}
            Err(BrainError::EraseOwed) => return Ok(Staged::EraseOwed),
            Err(error) => return Err(refusal(error)),
        }
        let mut live = || fence().is_ok() && cell.has_changed().is_ok() && !*cell.borrow();
        if !live() {
            return Err(ParentBoundError::Refused);
        }
        let checked = pre.preflight(&mut live);
        if !live() {
            return Err(ParentBoundError::Refused);
        }
        checked?;
        let init = match pre.log(custody).map_err(refusal)? {
            LogStart::Done(init) => init,
            LogStart::Run(start) => ProcessInit::logged(started(start).await.map_err(refusal)?),
        };
        self.init = Some(init);
        fence().map_err(|_| ParentBoundError::Refused)?;
        let vault_held = self.start(pre, |_, _| fence()).map_err(refusal)?;
        let custody = self
            .instance
            .as_ref()
            .expect("admission holds the attempt before any stage starts")
            .custody();
        self.helpers = pre
            .containment(custody, launch)
            .map_err(|_| ParentBoundError::Refused)?;
        if platform::DISPLAY_CAPTURE
            && let (Some(gate), Some(brain)) = (&self.helpers, self.stages.brain.as_mut())
        {
            crate::screen::HoldClient::start_when_open(gate, brain.screen_seat());
        }
        fence().map_err(|_| ParentBoundError::Refused)?;
        if platform::claude_mode() == Some(Mode::ParentBound)
            && let Some(budget) = pre.claude_budget()
        {
            self.stages
                .brain
                .as_mut()
                .expect("the stages built the brain")
                .attach_parent_claude(vault_held, budget);
        }
        Ok(Staged::Ordinary)
    }

    /// Stops the helpers' gate and starts retiring its job's helpers off the dispatcher, until
    /// [`HELPER_TARGET`] from now; meanwhile quits the Brain by `quit` after an accepted Quit,
    /// closes it otherwise, or closes whatever started without one. Joins both, then drops
    /// `pair`, so the shell sees EOF only after those; then settles the instance attempt under
    /// custody, checks again that the root custody holds is still the one it took, drops custody,
    /// and only then the process services: the logger off the dispatcher, since its close joins a
    /// thread, and a test's subscriber here.
    pub(crate) async fn settle(self, quit: Option<Instant>, pair: impl Sized) -> Settled {
        let Self {
            admitting: _,
            mut stages,
            mut instance,
            helpers,
            mut init,
        } = self;
        let by = std::time::Instant::now() + HELPER_TARGET;
        let retiring = helpers.and_then(HelpersGate::stop).map(|job| {
            let retire = Arc::clone(&job);
            (
                job,
                tokio::task::spawn_blocking(move || retire.retire_by(by)),
            )
        });
        let runtime = match (stages.brain.take(), quit) {
            (Some(brain), Some(deadline)) => brain.quit(deadline).await,
            (Some(brain), None) => brain.close().await,
            (None, _) => stages.close_unbuilt().await,
        };
        drop(stages);
        let helpers = match retiring {
            Some((job, retire)) => joined(job, retire).await,
            None => Stage::Confirmed,
        };
        drop(pair);
        let item = match instance.as_mut() {
            Some(attempt) => {
                let settled = attempt.settle().await;
                if attempt.custody().intact() {
                    settled
                } else {
                    Stage::Failed
                }
            }
            None => Stage::Confirmed,
        };
        drop(instance);
        if let Some(log) = init.as_mut().and_then(|init| init.log.take()) {
            drop(tokio::task::spawn_blocking(move || drop(log)).await);
        }
        drop(init);
        Settled {
            runtime,
            helpers,
            item,
        }
    }
}

/// The helpers' join: their retirement has ended, and one look decides: Confirmed only once every
/// child the job registered has been seen reaped, a late reap included.
pub(crate) async fn joined(
    job: Arc<platform::HelpersJob>,
    retire: tokio::task::JoinHandle<io::Result<()>>,
) -> Stage {
    if let Ok(Err(error)) = retire.await {
        tracing::warn!(kind = ?error.kind(), "the helpers' retirement ended short");
    }
    match tokio::task::spawn_blocking(move || job.all_reaped()).await {
        Ok(Ok(())) => Stage::Confirmed,
        _ => Stage::Failed,
    }
}

/// Runs a log's blocking start off the dispatcher and waits for its logger.
async fn started(start: platform::LogInstall) -> Result<Box<dyn Send>, BrainError> {
    let (sender, receiver) = oneshot::channel();
    // A logger no one waits for any more closes here, on the blocking thread.
    drop(tokio::task::spawn_blocking(move || {
        drop(sender.send(start()));
    }));
    let mut claim = Claim(receiver);
    (&mut claim.0).await.unwrap_or(Err(BrainError::Logging))
}

/// The waiting end of a log's start. Dropped before it took the logger, it closes that logger
/// off the dispatcher, so an abandoned start never joins a thread there.
struct Claim(oneshot::Receiver<Result<Box<dyn Send>, BrainError>>);

impl Drop for Claim {
    fn drop(&mut self) {
        self.0.close();
        if let Ok(Ok(log)) = self.0.try_recv() {
            match tokio::runtime::Handle::try_current() {
                Ok(runtime) => drop(runtime.spawn_blocking(move || drop(log))),
                Err(_) => drop(log),
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Runs once between admission's last fence and its claim, on the test's own thread.
    pub(crate) static BEFORE_CLAIM: std::cell::Cell<Option<Box<dyn FnOnce()>>> =
        std::cell::Cell::new(None);
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(any(test, all(debug_assertions, feature = "test-support")))]
pub(crate) mod fixture;
