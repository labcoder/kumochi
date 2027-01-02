//! Detached startup and the lifetime of its process-wide resources.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::AtomicBool};

use kumochi_protocol::BUILD_ID;
use kumochi_protocol::constants::{
    CREDENTIAL_SERVICE, SCOPED_GATE, SESSION_LOCK, SHELL_EXE, SHELL_UPDATE_NOW, STORE_FILE,
    UNINSTALL_DONE, UNINSTALL_OPEN, UNINSTALL_OTHERS, UNINSTALL_OWED,
};
use kumochi_protocol::message::{
    CAPABILITY_LEN, Capability, Category, EraseState, Incarnation, Remaining, RunId, ThreadId,
};

use crate::config::Config;
use crate::config::tuning::{OAuthTuning, TokenTuning};
use crate::connections::authority::{Authority, BoundOpen};
use crate::connections::model::budget::{Budget, HostedBudgets};
#[cfg(draw_replay)]
use crate::connections::model::text_observation::Observation;
use crate::erase::{self, uninstall::Scope};
use crate::ipc::{self, Identity, Maintained, Pipes};
use crate::platform::{self, Job, Mode, SessionLock, native_workers};
use crate::runtime::{Brain, Quit, Selected, Shutdown, Stage, account::Accounts};
use crate::store::{self, SceneState, Store};
use crate::{
    BrainError, Restart, STARTUP_LOG_TARGET, StartMode, accounts, credential, engine, serve,
    start_screen,
};
pub(crate) mod custody;
pub(crate) mod instance;
pub(crate) mod parent_bound;
#[cfg(test)]
mod shutdown_tests;
#[cfg(all(test, windows))]
mod tests;

type VaultHeld = Arc<AtomicBool>;
type OpenedProfile = (Arc<SessionLock>, Store, Option<BoundOpen>);

struct OpenedState {
    bound: Option<BoundOpen>,
    /// The profile's writer lock, taken before the store opened.
    profile: Arc<SessionLock>,
    store: Store,
    main_thread: ThreadId,
    high_water: (ThreadId, RunId),
    scenes: Vec<SceneState>,
    config: Config,
    replay: Option<Selected>,
    /// The model requests the account engine may send.
    budgets: HostedBudgets,
}

/// What the shared startup stages made so far; every mode's root owns one.
#[derive(Default)]
struct Stages {
    // Before publication, retain the old passive unwind order: Job, Brain, accounts, store, the
    // profile lock. The store and credential workers keep their own references to the lock.
    jobs: Option<Arc<Job>>,
    brain: Option<Brain>,
    /// Started accounts until the Brain takes them, so a failure before it can still close them.
    accounts: Option<Accounts>,
    opened: Option<OpenedState>,
    profile: Option<Arc<SessionLock>>,
    /// A store may have opened for these stages, whether or not one is still here.
    acquired: bool,
    /// The issue sessions reserved so far, which the Brain goes on from.
    epochs: crate::runtime::IssueEpochs,
}

struct Lifecycle {
    stages: Stages,
    exe: PathBuf,
    /// After the stages, so the pipes still go last.
    pipes: Pipes,
    session: u32,
    published: bool,
}

/// How long the restart barrier waits for the shell that asked for the erase to end.
const SHELL_END_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

pub(super) async fn run_admitted(
    admission: Result<StartMode, BrainError>,
    start_logging: impl FnOnce() -> bool,
    #[cfg(test)] starting: impl FnOnce(),
) -> Result<Option<Restart>, BrainError> {
    let mode = admission?;
    #[cfg(test)]
    starting();
    let peer = platform::gate_shell();
    if SCOPED_GATE && peer.is_none() {
        return Err(BrainError::GateIncomplete);
    }
    check_initiator(peer)?;
    let mut lifecycle = Lifecycle::acquire(platform::session_id()?)?;
    let store = store::default_path()?;
    // Nothing is logged until the profile is known to owe no erase, so an erase writes no log.
    let profile = super::profile_lock(&store.with_file_name(SESSION_LOCK))?;
    let receipt = match erase::owed(profile.data_dir()) {
        Ok(None) => None,
        Ok(Some(_)) if SCOPED_GATE => return Err(BrainError::EraseOwed),
        Ok(Some(_)) => {
            let maintained = lifecycle
                .maintain(
                    &profile,
                    erase_profile,
                    credential::store,
                    credential::delete,
                )
                .await;
            let Some(complete) = maintained? else {
                return Ok(None);
            };
            Some(complete)
        }
        Err(_) => return Err(gate_refusal(profile.data_dir())),
    };
    if !start_logging() {
        return Err(BrainError::Logging);
    }
    let opened = open_state(mode, &lifecycle.exe, profile, &store, &mut false)?;
    let mut lifecycle = lifecycle.start(Mode::Detached, opened, accounts, |_, _| {
        check_initiator(peer)
    })?;
    if let Some(receipt) = receipt {
        let brain = lifecycle.stages.brain.as_mut().expect("started brain");
        brain.owe_erase_receipt(receipt);
    }
    let identity = lifecycle.publish_to(peer, credential::store)?;
    tracing::info!(target: STARTUP_LOG_TARGET, incarnation = ?identity.incarnation, build = BUILD_ID, "listening");
    let brain = lifecycle.stages.brain.as_mut().expect("started brain");
    let ended = serve(&mut lifecycle.pipes, &identity, brain).await;
    let erased = brain.erase_ended();
    // Restart to update counts only when its Quit came, and never beside an erase.
    let update = brain.restarts_to_update() && matches!(ended, Ok(Some(_))) && erased.is_none();
    let settlement = Box::pin(lifecycle.settle(&ended, Job::shut_down, credential::delete)).await;
    if SCOPED_GATE {
        scoped_exit(ended, settlement, erased)?;
        return Ok(None);
    }
    detached_exit(ended, settlement)?;
    let shell = lifecycle.pipes.served().cloned();
    let args: &[&str] = if update { &[SHELL_UPDATE_NOW] } else { &[] };
    Ok(
        ((erased.is_some() || update) && Box::pin(lifecycle.restarts(settlement, shell)).await)
            .then_some(Restart(identity.shell_image, args)),
    )
}

/// Why the start gate couldn't read the markers in `local`. A folder chain that refuses is named
/// apart, because the shell can say which folder it is; any other failure is the markers' own.
fn gate_refusal(local: &Path) -> BrainError {
    // The gate's own walk doesn't say which part refused, so the chain is asked once more.
    match platform::hold_chain(local) {
        Ok(_) | Err(platform::Untrusted::Missing) => BrainError::EraseOwed,
        Err(_) => BrainError::FolderUntrusted,
    }
}

/// What each lifecycle stage was seen to do after serving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Settlement {
    runtime: Shutdown,
    /// Ending the helpers' Job, which has no deadline of its own.
    helpers: Stage,
    /// Deleting the published capability, which has none either; Confirmed when nothing was
    /// published.
    item: Stage,
}

fn check_initiator(peer: Option<&crate::shell_process::ShellProcess>) -> Result<(), BrainError> {
    if peer.is_some_and(|shell| !matches!(shell.exited(), Ok(false))) {
        return Err(BrainError::GateIncomplete);
    }
    Ok(())
}

impl Settlement {
    fn stages(self) -> [Stage; 6] {
        let Shutdown {
            store,
            settings,
            claude,
            account,
            quit: _,
        } = self.runtime;
        [store, settings, claude, account, self.helpers, self.item]
    }
}

fn scoped_exit(
    ended: Result<Option<tokio::time::Instant>, ipc::IpcError>,
    settlement: Settlement,
    erased: Option<tokio::time::Instant>,
) -> Result<(), BrainError> {
    if ended?.is_none()
        || erased.is_some()
        || settlement.runtime.quit != Some(Quit::Complete)
        || settlement.stages() != [Stage::Confirmed; 6]
    {
        return Err(BrainError::GateIncomplete);
    }
    tracing::info!(target: STARTUP_LOG_TARGET, "scoped gate brain settled");
    Ok(())
}

/// Detached keeps the result of serving, whatever settled after it.
fn detached_exit(
    ended: Result<Option<tokio::time::Instant>, ipc::IpcError>,
    settlement: Settlement,
) -> Result<(), BrainError> {
    match (ended, settlement.runtime.quit) {
        (Ok(_), None | Some(Quit::Complete | Quit::Incomplete)) => Ok(()),
        (Err(error), _) => Err(error.into()),
    }
}

impl Lifecycle {
    fn acquire(session: u32) -> Result<Self, BrainError> {
        // The pipes come first: a second brain fails here, before it touches anything else.
        let pipes = Pipes::create(session)?;
        let exe = std::env::current_exe()?;
        Ok(Self {
            stages: Stages::default(),
            exe,
            pipes,
            session,
            published: false,
        })
    }

    /// Each checkpoint admits the work up to the next one; Detached passes a no-op.
    fn start(
        mut self,
        mode: Mode,
        opened: OpenedState,
        accounts: impl FnOnce(
            OAuthTuning,
            TokenTuning,
            Arc<SessionLock>,
        ) -> Result<(Accounts, VaultHeld), BrainError>,
        mut checkpoint: impl FnMut(Checkpoint, &mut Stages) -> Result<(), BrainError>,
    ) -> Result<Self, BrainError> {
        let mut claude_setting = None;
        let vault_held =
            self.stages
                .start(opened, accounts, &mut |point, stages: &mut Stages| {
                    checkpoint(point, stages)?;
                    if point == Checkpoint::Open {
                        let opened = stages.opened.as_ref().expect("opened state");
                        claude_setting = Some(native_workers::claude_setting(&opened.config, mode));
                    }
                    Ok(())
                })?;
        let stages = &mut self.stages;
        if SCOPED_GATE {
            native_workers::contained(mode, crate::platform::ContainmentTier::Kernel)?;
            stages.jobs = Some(Arc::new(Job::new().map_err(BrainError::Helpers)?));
            checkpoint(Checkpoint::Helpers, stages)?;
            return Ok(self);
        }
        let claude_setting = claude_setting.expect("read after the opened state");
        // shortcut: a parent loss during the removal pass doesn't stop the Job from starting; fence
        // the Job's creation when containment lands.
        let (jobs, workers) = native_workers::prepare(
            stages.brain.as_mut().expect("built brain"),
            claude_setting,
            mode,
        )?;
        stages.jobs = Some(jobs);
        checkpoint(Checkpoint::Helpers, stages)?;
        // shortcut: a parent loss after voice starts doesn't stop the Claude lane or the screen
        // worker; fence each start when containment lands.
        let brain = self.stages.brain.as_mut().expect("built brain");
        let jobs = self.stages.jobs.as_ref().expect("started helpers");
        native_workers::start(workers, brain, vault_held, &self.exe, jobs);
        start_screen(brain, self.exe.clone(), Ok(Arc::clone(jobs)));
        Ok(self)
    }

    fn publish_to(
        &mut self,
        peer: Option<&crate::shell_process::ShellProcess>,
        store: impl FnOnce(u32, &Capability) -> Result<(), credential::CredentialError>,
    ) -> Result<Identity, BrainError> {
        let mut bytes = [0; CAPABILITY_LEN];
        getrandom::fill(&mut bytes)?;
        let identity = Identity {
            capability: Capability::new(bytes),
            incarnation: Incarnation(getrandom::u64()?),
            shell_image: self.exe.with_file_name(SHELL_EXE),
        };
        check_initiator(peer)?;
        store(self.session, &identity.capability).map_err(BrainError::publish_refused)?;
        self.published = true;
        Ok(identity)
    }

    /// Serves a start that owes an erase until it's complete or the shell quits: the `Complete` it
    /// reached, or none. It runs before logging and before anything else of the profile opens.
    /// `erase` erases the profile, removing the models when Try again asks, `store` publishes the
    /// capability and `delete` retracts it.
    /// Whichever way maintenance ends, it asks `delete` to retract the capability it published; the
    /// ordinary start publishes anew.
    async fn maintain(
        &mut self,
        profile: &Arc<SessionLock>,
        erase: impl Fn(
            &Arc<SessionLock>,
            erase::Models,
            &mut erase::Finalization,
        ) -> Result<u32, Remaining>
        + Clone
        + Send
        + 'static,
        store: impl FnOnce(u32, &Capability) -> Result<(), credential::CredentialError>,
        delete: impl FnOnce(u32) -> Result<(), credential::CredentialError>,
    ) -> Result<Option<EraseState>, BrainError> {
        let maintained = self.serve_erase(profile, erase, store).await;
        self.retract_capability(delete);
        maintained
    }

    /// The first attempt runs before the capability is published, since the erase removes the
    /// instance capability it finds; a publication that fails then ends only the serving.
    async fn serve_erase(
        &mut self,
        profile: &Arc<SessionLock>,
        erase_profile: impl Fn(
            &Arc<SessionLock>,
            erase::Models,
            &mut erase::Finalization,
        ) -> Result<u32, Remaining>
        + Clone
        + Send
        + 'static,
        store: impl FnOnce(u32, &Capability) -> Result<(), credential::CredentialError>,
    ) -> Result<Option<EraseState>, BrainError> {
        let mut erase = attempts(profile, erase_profile);
        // The first attempt keeps the recorded choice; only a Try again may change it.
        let first = ipc::attempt(erase(erase::Models::Keep)).await;
        if matches!(first, EraseState::Complete { .. }) {
            return Ok(Some(first));
        }
        let identity = self.publish_to(None, store)?;
        let epochs = &mut self.stages.epochs;
        let incarnation = identity.incarnation;
        let maintained = self
            .pipes
            .maintain(&identity, || epochs.reserve(incarnation), first, erase)
            .await?;
        Ok(match maintained {
            Maintained::Complete(complete) => Some(complete),
            Maintained::Quit => None,
        })
    }

    /// The restart barrier after an erase that may be recorded (design v4, amendment 3), and after
    /// Restart to update's Quit: the shell that asked for it has ended, every stage settled and the capability went, then the pipes
    /// and the profile lock let go. True only when all of it is shown, so a fresh shell can start;
    /// otherwise nothing starts, and the next launch runs the erase.
    async fn restarts(
        mut self,
        settlement: Settlement,
        shell: Option<crate::shell_process::ShellProcess>,
    ) -> bool {
        let settled = settlement
            .stages()
            .iter()
            .all(|stage| *stage <= Stage::Late);
        let ended = match shell {
            None => true,
            Some(shell) => {
                tokio::time::timeout(SHELL_END_WAIT, ipc::ended(Some(&shell)))
                    .await
                    .is_ok()
                    && matches!(shell.exited(), Ok(true))
            }
        };
        let profile = self.stages.profile.take();
        drop(self);
        let released = profile.and_then(Arc::into_inner).is_some();
        settled && ended && released
    }

    /// Deletes the capability this lifecycle published, the item its session names, with `delete`.
    fn retract_capability(
        &mut self,
        delete: impl FnOnce(u32) -> Result<(), credential::CredentialError>,
    ) {
        if self.published && delete(self.session).is_ok() {
            self.published = false;
        }
    }

    /// Quits or closes the Brain, ends the helpers with `shut_down` and deletes a published
    /// capability with `delete`; tests pass failing ones.
    async fn settle(
        &mut self,
        ended: &Result<Option<tokio::time::Instant>, ipc::IpcError>,
        shut_down: impl FnOnce(&Job) -> std::io::Result<()> + Send + 'static,
        delete: impl FnOnce(u32) -> Result<(), credential::CredentialError>,
    ) -> Settlement {
        let brain = self.stages.brain.take().expect("serving brain");
        let runtime = if let Ok(Some(deadline)) = ended {
            brain.quit(*deadline).await
        } else {
            brain.close().await
        };
        // Ending the job waits on the processes, so it runs off the async thread.
        let jobs = self.stages.jobs.take().expect("serving helpers");
        let helpers = helper_shutdown(tokio::task::spawn_blocking(move || shut_down(&jobs)).await);
        let item = match std::mem::take(&mut self.published).then(|| delete(self.session)) {
            None if SCOPED_GATE => Stage::Unconfirmed,
            None | Some(Ok(())) => Stage::Confirmed,
            Some(Err(error)) => {
                tracing::warn!(target: STARTUP_LOG_TARGET, %error, "couldn't delete the instance capability");
                Stage::Failed
            }
        };
        Settlement {
            runtime,
            helpers,
            item,
        }
    }
}

fn helper_shutdown(result: Result<io::Result<()>, tokio::task::JoinError>) -> Stage {
    match result {
        Ok(Ok(())) => Stage::Confirmed,
        Ok(Err(error)) => {
            let kind = if error.kind() == io::ErrorKind::TimedOut {
                "timeout"
            } else {
                "io"
            };
            tracing::warn!(
                target: STARTUP_LOG_TARGET,
                kind,
                os_code = error.raw_os_error(),
                "couldn't end the helpers; closing the job ends them"
            );
            Stage::Failed
        }
        Err(error) => {
            if error.is_panic() {
                tracing::warn!(target: STARTUP_LOG_TARGET, kind = "panic", "ending the helpers panicked");
            } else {
                tracing::warn!(target: STARTUP_LOG_TARGET, kind = "cancelled", "ending the helpers was cancelled");
            }
            Stage::Failed
        }
    }
}

impl Stages {
    /// Opens, starts the accounts and builds the Brain, passing `checkpoint` after each unit.
    /// Whatever started stays here on an error, for its owner to drop or close. Returns the flag
    /// the helpers read while the vault is held.
    fn start(
        &mut self,
        opened: OpenedState,
        accounts: impl FnOnce(
            OAuthTuning,
            TokenTuning,
            Arc<SessionLock>,
        ) -> Result<(Accounts, VaultHeld), BrainError>,
        checkpoint: &mut impl FnMut(Checkpoint, &mut Self) -> Result<(), BrainError>,
    ) -> Result<VaultHeld, BrainError> {
        self.acquired = true;
        self.profile = Some(Arc::clone(&opened.profile));
        self.opened = Some(opened);
        checkpoint(Checkpoint::Open, self)?;
        let (account, vault_held) =
            start_accounts(self.opened.as_mut().expect("opened state"), accounts)?;
        self.accounts = Some(account);
        checkpoint(Checkpoint::Accounts, self)?;
        self.build_brain()?;
        checkpoint(Checkpoint::Brain, self)?;
        Ok(vault_held)
    }

    /// Takes the opened state and the accounts only once nothing before `Brain::new` can fail,
    /// and takes the accounts back when it does.
    fn build_brain(&mut self) -> Result<(), BrainError> {
        let opened = self.opened.as_mut().expect("opened state");
        let engine = match opened.replay.take() {
            Some(replay) => replay,
            None => engine(
                opened.config.model_tuning(),
                std::mem::take(&mut opened.budgets.responses),
            )?,
        };
        let OpenedState {
            bound: _,
            profile,
            store,
            main_thread,
            high_water,
            scenes,
            config,
            replay: _,
            budgets: HostedBudgets { messages, .. },
        } = self.opened.take().expect("opened state");
        match Brain::new(
            store,
            profile,
            main_thread,
            high_water,
            scenes,
            engine,
            config,
            self.accounts.take().expect("started accounts"),
            messages,
            std::mem::take(&mut self.epochs),
        ) {
            Ok(brain) => {
                self.brain = Some(brain);
                Ok(())
            }
            Err((error, accounts)) => {
                self.accounts = Some(*accounts);
                Err(BrainError::StoreThread(error))
            }
        }
    }

    /// Settles what started when no Brain was built: closes the accounts, which waits for the
    /// credential thread to let the vault go, then drops a raw store. No receipt confirms that
    /// drop, so an opened store is Unconfirmed, even one a failed open or `Brain::new` dropped.
    async fn close_unbuilt(&mut self) -> Shutdown {
        let account = match self.accounts.take() {
            Some(accounts) => crate::runtime::close_unbuilt(accounts).await,
            None => Stage::Confirmed,
        };
        drop(self.opened.take());
        let store = if self.acquired {
            Stage::Unconfirmed
        } else {
            Stage::Confirmed
        };
        Shutdown {
            quit: None,
            store,
            settings: Stage::Confirmed,
            claude: Stage::Confirmed,
            account,
        }
    }
}

/// A boundary between startup units, named for the unit before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Checkpoint {
    Open,
    Accounts,
    Brain,
    Helpers,
}

/// Each erase attempt maintenance runs, off the runtime, with Try again's models choice.
pub(crate) fn attempts(
    profile: &Arc<SessionLock>,
    erase_profile: impl Fn(
        &Arc<SessionLock>,
        erase::Models,
        &mut erase::Finalization,
    ) -> Result<u32, Remaining>
    + Clone
    + Send
    + 'static,
) -> impl FnMut(erase::Models) -> tokio::task::JoinHandle<EraseState> {
    let finalization = Arc::new(std::sync::Mutex::new(erase::Finalization::default()));
    let lock = Arc::clone(profile);
    move |models| {
        let lock = Arc::clone(&lock);
        let erase_profile = erase_profile.clone();
        let finalization = Arc::clone(&finalization);
        tokio::task::spawn_blocking(move || {
            let Ok(lock) = lock.for_erase() else {
                let mut remaining = Remaining::default();
                remaining.add(Category::Other);
                if models == erase::Models::Remove {
                    remaining.add(Category::Models);
                }
                return EraseState::Incomplete { remaining };
            };
            let mut finalization = finalization
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match erase_profile(&lock, models, &mut finalization) {
                Ok(others) => EraseState::Complete {
                    remote_confirmed: false,
                    others,
                },
                Err(remaining) => EraseState::Incomplete { remaining },
            }
        })
    }
}

/// Erases the profile `lock` holds, with the platform's credential store, folders and container,
/// removing the models when `models` is `Remove`.
fn erase_profile(
    lock: &Arc<SessionLock>,
    models: erase::Models,
    finalization: &mut erase::Finalization,
) -> Result<u32, Remaining> {
    if let Some(result) = finalization.resume(lock, models) {
        return result;
    }
    let credentials = platform::credential::admitted_store();
    match (erase_roots(lock.data_dir()), credentials) {
        (Ok(profile), Ok(credentials)) => {
            let stage = platform::credential::admitted_stage();
            erase::run(
                lock,
                &profile,
                models,
                credentials,
                stage,
                CREDENTIAL_SERVICE,
                || erase::forget_containers(platform::Container::delete),
                finalization,
            )
        }
        (roots, credentials) => {
            let mut remaining = Remaining::default();
            if let Err(category) = roots {
                remaining.add(category);
            }
            if credentials.is_err() {
                remaining.add(Category::Connections);
            }
            Err(remaining)
        }
    }
}

/// Uninstalls the profile at its own place: the exit code for how that ended, or none when what the
/// profile holds isn't known.
pub(crate) fn uninstall(scope: Scope) -> Option<i32> {
    use erase::uninstall::{Stopped, run};

    if SCOPED_GATE {
        return None;
    }
    // Every folder is settled before the lock's file is made in one of them.
    let store = store::default_path().ok()?;
    let profile = uninstall_profile(
        store.parent()?,
        scope,
        native_workers::claude_base()?,
        platform::account_config_dir(),
    )?;
    let ran = super::profile_lock(&store.with_file_name(SESSION_LOCK))
        .map_err(|error| match error {
            BrainError::ProfileBusy => Stopped::Open,
            _ => Stopped::Unknown,
        })
        .and_then(|lock| {
            run(
                &lock,
                &profile,
                scope,
                || {
                    let store = platform::credential::admitted_store()?;
                    Ok((store, platform::credential::admitted_stage()))
                },
                CREDENTIAL_SERVICE,
                || erase::forget_containers(platform::Container::delete),
            )
        });
    uninstall_code(ran)
}

/// Starts the installer for the newer version the profile holds, as the shell's first act at a
/// start or after Restart to update: true once it runs, and the shell then ends so both
/// programs can be replaced. Nothing is installed in a copy that doesn't update itself, or
/// while a brain has the profile.
pub(crate) fn install_update(asked: kumochi_protocol::update::Install) -> bool {
    if SCOPED_GATE || crate::update::Source::compiled().is_none() {
        return false;
    }
    // First, before anything is decided: the Mac's brain notes which app it would replace.
    let run = platform::installer();
    // The profile's lock is custody's where a brain serves only its parent, as on the Mac, and
    // the lock file beside the store elsewhere. The Mac's brain installs by itself, so its log
    // opens too, for the step a refused install stopped at: not while an erase is owed, when
    // nothing is installed and nothing may be written into what is to be deleted.
    let (profile, _log) =
        if platform::admits_parent_bound(kumochi_protocol::constants::ProductIdentity::ACTIVE) {
            let Ok(custody) = custody::SessionCustody::bootstrap(StartMode::Normal) else {
                return false;
            };
            let free = |lock: &&platform::InstanceLock| matches!(erase::owed_held(lock), Ok(None));
            let log = custody.lock().filter(free);
            let log = log.map(|lock| platform::brain_log(lock, None));
            let log = log.and_then(Result::ok).and_then(|start| start().ok());
            (custody.lend(), log)
        } else {
            let lock = store::default_path().map(|store| store.with_file_name(SESSION_LOCK));
            (
                lock.ok().and_then(|lock| super::profile_lock(&lock).ok()),
                None,
            )
        };
    let Some(profile) = profile else {
        return false;
    };
    // Only `[update]` and the switch are read, so the thread the settings view names is none.
    let config = Config::load(platform::config_dir(), ThreadId(0));
    crate::update::install(&config, &profile, asked, run)
}

/// The folders an uninstall of `local` may touch. Only deleting the rest needs the settings folder,
/// so only that is refused without this account's own.
fn uninstall_profile(
    local: &Path,
    scope: Scope,
    claude: PathBuf,
    settings: Option<PathBuf>,
) -> Option<erase::Profile> {
    let settings = match scope {
        Scope::Connections => erase::Settings::Local,
        Scope::Everything => erase::Settings::of(settings?, local),
    };
    let profile = erase::Profile {
        settings,
        claude,
        home: platform::log_home(),
        keychain: platform::claude::keychain(),
    };
    profile.fits(local).then_some(profile)
}

fn uninstall_code(ran: Result<erase::uninstall::Left, erase::uninstall::Stopped>) -> Option<i32> {
    use erase::uninstall::Stopped;

    let left = match ran {
        Ok(left) => left,
        Err(Stopped::Open) => return Some(UNINSTALL_OPEN),
        Err(Stopped::Unknown) => return None,
    };
    let mut code = UNINSTALL_DONE;
    for (nth, category) in Category::ALL.into_iter().enumerate() {
        if left.remaining.contains(category) {
            code |= 1 << nth;
        }
    }
    if left.others > 0 {
        code |= UNINSTALL_OTHERS;
    }
    if left.owed {
        code |= UNINSTALL_OWED;
    }
    Some(code)
}

/// The folders an erase of `local` empties besides it, the one check a live request and a
/// maintenance start share: Claude Code's base must be `local`, and the settings folder `local`
/// itself or apart from it, as `erase::run` requires. Otherwise what's left: a folder that's missing or misplaced.
pub(crate) fn erase_roots(local: &Path) -> Result<erase::Profile, Category> {
    if SCOPED_GATE {
        return Err(Category::Other);
    }
    let settings = platform::config_dir().ok_or(Category::Settings)?;
    let claude = native_workers::claude_base().ok_or(Category::ClaudeSignIn)?;
    let profile = erase::Profile {
        settings: erase::Settings::of(settings, local),
        claude,
        home: platform::log_home(),
        keychain: platform::claude::keychain(),
    };
    if !profile.fits(local) {
        return Err(Category::Other);
    }
    Ok(profile)
}

fn open_state(
    mode: StartMode,
    exe: &Path,
    profile: Arc<SessionLock>,
    store: &Path,
    acquired: &mut bool,
) -> Result<OpenedState, BrainError> {
    #[cfg(draw_replay)]
    Observation::prepare(exe);
    #[cfg(draw_replay)]
    let replay = super::replay_engine(mode)?;
    #[cfg(not(draw_replay))]
    let replay = {
        let _ = (mode, exe);
        None
    };
    OpenedState::open_marking(
        || super::open_held(profile, store).map(|(profile, store)| (profile, store, None)),
        platform::config_dir,
        replay,
        HostedBudgets::detached(),
        acquired,
    )
}

/// Opens the profile under `profile`, custody's loan, with no second lock: the store, the
/// settings and the authority all come from the folder the loan was taken in. The engine sends
/// within `budget`.
fn open_state_held(
    profile: Arc<SessionLock>,
    replay: Option<Selected>,
    budget: Budget,
    acquired: &mut bool,
) -> Result<OpenedState, BrainError> {
    let folder = profile.data_dir().to_owned();
    // The ordinary open rechecks for an erase recorded after the startup gate. Custody reads
    // through its held chain; a test's own lock reads its folder by pathname.
    parent_bound::erase_gate(
        &profile
            .custody()
            .map_or_else(|| erase::owed(&folder), erase::owed_held),
    )?;
    let store = folder.join(STORE_FILE);
    OpenedState::open_marking(
        || {
            store::protect_restore(&store)?;
            let (store, missing) = super::open_history(&profile, &store)?;
            let bound = Authority::open_parent_bound(&profile, missing)
                .map_err(|_| BrainError::Authority)?;
            Ok((profile, store, Some(bound)))
        },
        || Some(folder),
        replay,
        HostedBudgets::shared(budget),
        acquired,
    )
}

impl OpenedState {
    #[cfg(all(test, windows))]
    fn load(
        path: &Path,
        config_dir: impl FnOnce() -> Option<PathBuf>,
        replay: Option<Selected>,
    ) -> Result<Self, BrainError> {
        Self::load_marking(path, config_dir, replay, &mut false)
    }

    /// Sets `acquired` once a store may be open, so its owner can tell a failure after that from
    /// one before.
    #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
    fn load_marking(
        path: &Path,
        config_dir: impl FnOnce() -> Option<PathBuf>,
        replay: Option<Selected>,
        acquired: &mut bool,
    ) -> Result<Self, BrainError> {
        // Every writer of the store and the credential authority holds this lock for its whole run,
        // so a brain of this user in another session stops here. Before any shell is served, so no
        // run starts ahead of the recovery scan. Blocking is fine: nothing else runs on the runtime yet.
        Self::open_marking(
            || super::open_profile(path).map(|(profile, store)| (profile, store, None)),
            config_dir,
            replay,
            HostedBudgets::detached(),
            acquired,
        )
    }

    /// `load_marking` with the profile and store from `open`, and the engine's replay or budget.
    fn open_marking(
        open: impl FnOnce() -> Result<OpenedProfile, BrainError>,
        config_dir: impl FnOnce() -> Option<PathBuf>,
        replay: Option<Selected>,
        budgets: HostedBudgets,
        acquired: &mut bool,
    ) -> Result<Self, BrainError> {
        let (profile, mut store, bound) = open().inspect_err(|error| {
            // Retired refuses before SQLite, and a busy store closes its connections before it
            // refuses; other store errors can follow a successful open.
            *acquired = !matches!(
                error,
                BrainError::ProfileBusy
                    | BrainError::ProfileLock(_)
                    | BrainError::Store(store::StoreError::Retired)
            );
        })?;
        *acquired = true;
        let recovered = store.recover()?;
        tracing::info!(
            target: STARTUP_LOG_TARGET,
            crashed_runs = recovered.crashed_runs,
            finished_deletions = recovered.finished_deletions,
            purge_pending = recovered.purge_pending,
            failed_deletions = recovered.failed_deletions,
            failed_sends = recovered.failed_sends,
            unknown_sends = recovered.unknown_sends,
            "store recovered"
        );
        // Recovery created it if it was missing, so its id is below the high water.
        let main_thread = store.main_thread()?;
        let high_water = store.high_water()?;
        let scenes = store.scenes()?;
        let config = if SCOPED_GATE {
            gate_seed(main_thread)
        } else {
            Config::load(config_dir(), main_thread)
        };
        #[cfg(all(windows, feature = "gate-draw-replay", not(debug_assertions)))]
        super::require_draw_model(&config)?;
        Ok(Self {
            bound,
            profile,
            store,
            main_thread,
            high_water,
            scenes,
            config,
            replay,
            budgets,
        })
    }
}

fn gate_seed(main_thread: ThreadId) -> Config {
    Config::parse(
        "onboarded = true\n[claude_code]\nenabled = false\n[voice]\ntalk_back = false\nscreen_holds = false\nshow_screen = false",
        main_thread,
    ).expect("the scoped Gate seed is a fixed table")
}

fn start_accounts(
    opened: &mut OpenedState,
    accounts: impl FnOnce(
        OAuthTuning,
        TokenTuning,
        Arc<SessionLock>,
    ) -> Result<(Accounts, VaultHeld), BrainError>,
) -> Result<(Accounts, VaultHeld), BrainError> {
    // Before the capability is stored, so its write never overlaps the vault's first reads.
    let (account, vault_held) = accounts(
        opened.config.oauth_tuning(),
        opened.config.token_tuning(),
        Arc::clone(&opened.profile),
    )?;
    opened
        .config
        .count_in_use(&account.view(), opened.high_water.1, &opened.profile);
    Ok((account, vault_held))
}
