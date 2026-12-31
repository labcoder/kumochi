//! Kumochi's brain: runs, tools, connections, the store and the helpers' Job Object.
//!
//! The library holds everything; `main.rs` only starts it, so integration tests can reach the
//! platform code.

pub mod bridge;
mod config;
pub mod connections;
mod context;
pub mod coordinator;
pub mod credential;
pub mod dispatch;
pub mod drawing;
pub mod engines;
mod erase;
#[cfg(any(test, all(debug_assertions, feature = "test-support")))]
mod fixture_support;
pub mod ipc;
pub mod issues;
mod jobs;
mod json;
mod link_preview;
pub mod logging;
pub mod platform;
mod recall;
mod relaunch;
mod runtime;
#[cfg(any(test, all(debug_assertions, feature = "test-support")))]
#[expect(
    clippy::print_stderr,
    reason = "the shared fixture reports cleanup failures during unwind"
)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;
pub mod screen;
mod shell_process;
pub mod speech;
mod startup;
pub mod store;
mod supervise;
mod tap;
#[cfg(test)]
mod test_support;
mod update;
pub use erase::uninstall::Scope;
pub use kumochi_protocol::update::Install;
pub use startup::parent_bound::HELPER_TARGET;
#[cfg(all(debug_assertions, feature = "test-support"))]
pub use startup::parent_bound::fixture::serve_pair_credit_fixture;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "PR 5 wires speech input; PR 7 wires spoken replies; PR 8 wires voice installation"
    )
)]
mod voice;
pub mod voice_gpu;

use std::io;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::task::JoinSet;

use crate::connections::model::budget::Budget;
use crate::connections::model::conn::{ModelClient, Tls};
#[cfg(draw_replay)]
use crate::connections::model::text_observation::Observation;
#[cfg(debug_assertions)]
use crate::engines::fixture::Fixture;
use crate::engines::responses::{AccessHandle, Responses};
use crate::ipc::{Identity, Pipes, Session};
use crate::platform::Job;
use crate::runtime::{Brain, Selected};
use crate::startup::run_admitted;

// Pins build.rs's alias to its rule, so a wrong alias can't change what Windows compiles.
const _: () = assert!(
    cfg!(draw_replay)
        == cfg!(any(
            all(windows, any(debug_assertions, feature = "gate-draw-replay")),
            all(
                target_os = "macos",
                feature = "first-light",
                debug_assertions
            )
        )),
    "build.rs's draw_replay alias disagrees with its rule"
);

#[cfg(feature = "gate-fixture")]
const _: () = assert!(
    kumochi_protocol::constants::GATE_IDENTITY,
    "gate-fixture builds only with kumochi-protocol/gate-identity, never into a Dev or release product"
);

const STARTUP_LOG_TARGET: &str = module_path!();

const _: () = assert!(
    !kumochi_protocol::constants::SCOPED_GATE
        || !cfg!(any(feature = "gate-fixture", feature = "gate-draw-replay")),
    "a scoped Gate pair admits no fixture engines"
);

/// How long a relaunched shell the brain can't watch gets to connect: past the shell's own
/// 10 s connect deadline, and short enough that three such losses plus the backoff still fit
/// in the one-minute crash window [guess].
const UNWATCHED_GRACE: Duration = Duration::from_secs(15);

/// The argument that starts `kumochid` as the screen worker.
pub const SCREEN_WORKER: &str = "--screen";
/// The argument that starts the screen worker for the screen marks replay: it makes each hold's
/// picture and never captures. Only the brain that selected that replay passes it.
#[cfg(draw_replay)]
pub const SCREEN_MARKS_WORKER: &str = "--screen-marks";
/// The argument that starts `kumochid` as the speech worker.
pub const SPEECH_WORKER: &str = "--speech";
/// The argument that starts `kumochid` as the GPU voice worker.
pub const VOICE_WORKER: &str = "--voice";

/// The argument that starts `kumochid` as Claude Code's MCP bridge, before the launch value.
pub const MCP_BRIDGE: &str = "--mcp-bridge";
/// The argument that starts the one-shot Claude Code group guard.
pub const CLAUDE_GUARD: &str = "--claude-guard";

pub use kumochi_protocol::constants::PARENT_BOUND;

/// Why the brain stopped with an error.
#[derive(Debug, thiserror::Error)]
pub enum BrainError {
    /// This build has no native runtime adapter.
    #[error("native brain startup is unsupported")]
    NativeRuntime(#[source] io::Error),
    /// The session id or the executable's path couldn't be read.
    #[error("can't read this process's own details")]
    Process(#[from] io::Error),
    /// The pipes couldn't be created, usually because another brain holds them.
    #[error(transparent)]
    Ipc(#[from] ipc::IpcError),
    /// The OS random source failed.
    #[error("no randomness for the capability")]
    Random(#[from] getrandom::Error),
    /// Credential Manager refused the capability.
    #[error(transparent)]
    Credential(#[from] credential::CredentialError),
    /// Credential Manager refused the capability because the user's store is full.
    #[error("Credential Manager is full")]
    CredentialStoreFull,
    /// Another brain of this user, in another session, holds the profile's writer lock.
    #[error("another session is using this profile")]
    ProfileBusy,
    /// The profile's writer lock couldn't be created or taken.
    #[error("can't take the profile's writer lock")]
    ProfileLock(#[source] io::Error),
    /// The profile's missing credential authority couldn't be created.
    #[error("can't create the credential authority")]
    Authority,
    /// The store couldn't be opened or recovered.
    #[error("can't open the store")]
    Store(#[from] store::StoreError),
    /// The fixture script a dev build was pointed at doesn't load or parse.
    #[error("can't load the fixture script")]
    Fixture(#[source] io::Error),
    /// The store's thread couldn't be started.
    #[error("can't start the store's thread")]
    StoreThread(#[source] io::Error),
    /// The helpers' Job Object couldn't be created.
    #[error("can't start the helpers")]
    Helpers(#[source] io::Error),
    /// The account's credential thread couldn't be started.
    #[error("can't start the credential thread")]
    Accounts(#[source] io::Error),
    /// The model connection's TLS setup failed.
    #[error("can't set up the model connection")]
    Model(#[source] connections::http_client::HttpError),

    /// The profile's erase markers can't be read or trusted, so nothing may open.
    #[error("can't tell whether the profile owes an erase")]
    EraseOwed,
    /// The profile's folder, or one above it, is a link or one that someone other than this user
    /// and the system can change, so nothing in it may be read.
    #[error("the profile's folder chain isn't trusted")]
    FolderUntrusted,

    /// The brain's log or the scene thread couldn't start.
    #[error("can't start logging")]
    Logging,
    /// A disposable Gate pair ended without a confirmed Quit.
    #[error("scoped Gate Quit was not confirmed")]
    GateIncomplete,
}

impl BrainError {
    /// Returns the fixed startup diagnostic kind and any raw OS code without formatting the error.
    #[doc(hidden)]
    #[must_use]
    pub fn diagnostic(&self) -> (&'static str, Option<i64>) {
        use ipc::IpcError;
        use store::StoreError;

        let raw = |error: &io::Error| error.raw_os_error().map(i64::from);
        match self {
            Self::NativeRuntime(error) => ("native_runtime", raw(error)),
            Self::Process(error) => ("process", raw(error)),
            Self::Ipc(IpcError::Create { source, .. }) => ("ipc_create", raw(source)),
            Self::Ipc(IpcError::Accept(error)) => ("ipc_accept", raw(error)),
            Self::Random(error) => ("random", error.raw_os_error().map(i64::from)),
            Self::Credential(error) => ("credential", error.raw_os_error().map(i64::from)),
            Self::CredentialStoreFull => ("credential_store_full", None),
            Self::ProfileBusy => ("profile_busy", None),
            Self::ProfileLock(error) => ("profile_lock", raw(error)),
            Self::Authority => ("authority", None),
            Self::Store(StoreError::Folder(error) | StoreError::Purge(error)) => {
                ("store", raw(error))
            }
            Self::Store(_) => ("store", None),
            Self::Fixture(error) => ("fixture", raw(error)),
            Self::StoreThread(error) => ("store_thread", raw(error)),
            Self::Helpers(error) => ("helpers", raw(error)),
            Self::Accounts(error) => ("accounts", raw(error)),
            Self::Model(_) => ("model", None),
            Self::EraseOwed => ("erase_owed", None),
            Self::FolderUntrusted => ("folder_untrusted", None),
            Self::Logging => ("logging", None),
            Self::GateIncomplete => ("gate_incomplete", None),
        }
    }

    /// The error a refused capability publish ends startup with. `CredWriteW` refuses a write to
    /// a full store with `ERROR_NOT_ENOUGH_MEMORY` (observed, not documented), which is
    /// [`Self::CredentialStoreFull`]; any other refusal stays [`Self::Credential`].
    #[must_use]
    pub fn publish_refused(error: credential::CredentialError) -> Self {
        const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
        if error.raw_os_error() == Some(ERROR_NOT_ENOUGH_MEMORY) {
            Self::CredentialStoreFull
        } else {
            Self::Credential(error)
        }
    }
}

/// Deletes this edition's worker containers, for the uninstaller. They hold no user data, and a
/// worker's next start makes its own again.
///
/// # Errors
/// The first failure; each is deleted even when another fails.
pub fn forget_containers() -> std::io::Result<()> {
    erase::forget_containers(platform::Container::delete)
}

/// Starts the installer for the newer version the profile holds, for the shell's start: true
/// once it runs. The caller then ends, and so does the shell that asked.
#[must_use]
pub fn install_update(asked: Install) -> bool {
    startup::install_update(asked)
}

/// Whether this brain can open this computer's profile, for Setup to ask of a staged brain
/// before it replaces the installed one. It changes nothing.
#[must_use]
pub fn check() -> bool {
    store::default_path().is_ok_and(|store| store::fits(&store))
}

/// How long an uninstall may take before it counts as not finished [guess]. It can be run again.
const UNINSTALL_LIMIT: Duration = Duration::from_secs(60);

/// Removes what `scope` names from the profile: the exit code the uninstaller reads,
/// or `None` when it couldn't tell or didn't finish in time. The caller then ends the process.
#[must_use]
pub fn uninstall(scope: Scope) -> Option<i32> {
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(startup::uninstall(scope)));
    ended.recv_timeout(UNINSTALL_LIMIT).ok().flatten()
}

/// Ends the runtime [`run`] ran on without waiting for blocking work. Quit and close already
/// waited for a settings write up to their deadline; one still stuck on a slow disk ends with the
/// process, and `config.toml` stays whole because it's replaced, never written in place.
pub fn shut_down(runtime: tokio::runtime::Runtime) {
    end_runtime(
        runtime,
        #[cfg(draw_replay)]
        Observation::current().map(AsRef::as_ref),
    );
}

fn end_runtime(
    runtime: tokio::runtime::Runtime,
    #[cfg(draw_replay)] observation: Option<&Observation>,
) {
    runtime.shutdown_timeout(Duration::ZERO);
    #[cfg(draw_replay)]
    if let Some(observation) = observation {
        observation.finish();
    }
}

/// Runs the brain until the shell quits or turns out to be from another build; after an erase
/// that may be recorded it returns the fresh shell owed, once its barrier passed.
///
/// # Errors
/// Fails when the pipes can't be created (another brain holds them), the capability can't be
/// made or stored, the helpers can't start, a pipe fails outright, or this build has no native
/// runtime adapter.
pub fn run(
    start_logging: impl FnOnce() -> bool,
) -> impl Future<Output = Result<Option<Restart>, BrainError>> {
    use kumochi_protocol::constants::{LIVE_CHATGPT_TEXT_ENV, ProductIdentity};

    let admission = platform::require_mode(platform::Mode::Detached)
        .map_err(BrainError::NativeRuntime)
        .and_then(|()| {
            let mode = std::env::var(LIVE_CHATGPT_TEXT_ENV).ok();
            draw_admission(mode.as_deref(), ProductIdentity::ACTIVE)
        });
    run_admitted(
        admission,
        start_logging,
        #[cfg(test)]
        || {},
    )
}

/// Why parent-bound startup ended without a clean quit. The executable maps each to an exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ParentBoundError {
    /// This build, mode or identity doesn't start parent-bound, or its prerequisites aren't ready.
    #[error("parent-bound startup is unsupported")]
    Unsupported,
    /// Another session holds the instance.
    #[error("another session holds the instance")]
    Busy,
    /// Custody's admission refused the data folder, a folder above it or its lock: not this user's,
    /// not private, a link or not a plain folder.
    #[error("the data folder isn't private to this user")]
    Untrusted,
    /// The store is missing or empty and a purge's old copy may remain.
    #[error("the store is missing or empty after a purge")]
    Retired,
    /// This build cannot rule out a pending erase or finish one.
    #[error("a profile erase may be pending")]
    EraseOwed,
    /// The parent, the inherited pair, the greeting or the commit claim refused.
    #[error("parent-bound startup was refused")]
    Refused,
    /// Settlement couldn't confirm every stage.
    #[error("parent-bound settlement is incomplete")]
    Incomplete,
}

/// Starts a brain under its shell's lifetime, on the pair the executable took from descriptors 3
/// and 4: one admission clock from here, the process hardened, the pair adopted and the parent
/// watched, then admission, the stages and serving on a current-thread runtime. The parent watch
/// drops last, after that runtime.
///
/// # Errors
/// `Unsupported` before it reads `fds` unless this is a supporting build of an edition the Mac
/// admits: Dev or Release, never Gate.
pub fn run_parent_bound(
    fds: platform::InheritedFds,
    start: kumochi_protocol::constants::ParentBoundStart,
) -> Result<(), ParentBoundError> {
    use kumochi_protocol::constants::ProductIdentity;

    if !platform::admits_parent_bound(ProductIdentity::ACTIVE) {
        return Err(ParentBoundError::Unsupported);
    }
    let by = tokio::time::Instant::now() + startup::parent_bound::ADMISSION;
    platform::harden().map_err(|_| ParentBoundError::Refused)?;
    let pair = fds.adopt().map_err(|_| ParentBoundError::Refused)?;
    let shell = shell_process::ShellProcess::arm_parent().map_err(|_| ParentBoundError::Refused)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ParentBoundError::Refused)?;
    let ended = runtime.block_on(startup::parent_bound::run_production(
        pair, &shell, by, start,
    ));
    drop(runtime);
    drop(shell);
    ended
}

pub use kumochi_protocol::constants::StartMode;

/// What this build serves as `identity` when a start asks for `asked`: the shared predicate's
/// brain rows, given this build's switches.
///
/// # Errors
/// The predicate's refusal.
pub fn draw_replay(
    asked: StartMode,
    identity: kumochi_protocol::constants::ProductIdentity,
) -> Result<StartMode, kumochi_protocol::constants::DrawRefusal> {
    kumochi_protocol::constants::draw_admission(
        kumochi_protocol::constants::Side::Brain,
        kumochi_protocol::platform::Os::CURRENT,
        identity,
        cfg!(debug_assertions),
        cfg!(feature = "gate-draw-replay"),
        cfg!(feature = "first-light"),
        asked,
    )
}

fn draw_admission(
    mode: Option<&str>,
    identity: kumochi_protocol::constants::ProductIdentity,
) -> Result<StartMode, BrainError> {
    let asked = if mode == Some("draw") {
        StartMode::Draw
    } else {
        StartMode::Normal
    };
    draw_replay(asked, identity).map_err(|refusal| BrainError::Fixture(io::Error::other(refusal)))
}

/// Gives screen holds the brain's one screen worker. One that can't start leaves screen holds
/// `Unsupported` for the session, the way a voice part that can't start is unavailable.
fn start_screen(brain: &mut Brain, exe: PathBuf, jobs: io::Result<std::sync::Arc<Job>>) {
    #[cfg(draw_replay)]
    let start = if brain.marks {
        screen::HoldClient::start_marks
    } else {
        screen::HoldClient::start
    };
    #[cfg(not(draw_replay))]
    let start = screen::HoldClient::start;
    match jobs.and_then(|jobs| start(exe, jobs)) {
        Ok(client) => brain.attach_screen(std::sync::Arc::new(client)),
        Err(error) => tracing::warn!(kind = ?error.kind(), "the screen worker can't start"),
    }
}

/// Takes the profile's writer lock beside the store at `path`, then opens the store, so a brain
/// refused the lock never opens or creates it.
#[cfg(any(test, all(debug_assertions, feature = "test-support")))]
fn open_profile(
    path: &std::path::Path,
) -> Result<(std::sync::Arc<platform::SessionLock>, store::Store), BrainError> {
    let profile = profile_lock(&path.with_file_name(kumochi_protocol::constants::SESSION_LOCK))?;
    open_held(profile, path)
}

/// Opens the store at `path` under `profile`, which is already held, and creates the authority
/// `profile` names when it's missing.
fn open_held(
    profile: std::sync::Arc<platform::SessionLock>,
    path: &std::path::Path,
) -> Result<(std::sync::Arc<platform::SessionLock>, store::Store), BrainError> {
    use connections::authority::{Authority, Missing};

    let (store, missing) = open_history(&profile, path)?;
    if missing == Missing::Create {
        Authority::open(&profile, missing).map_err(|_| BrainError::Authority)?;
    }
    Ok((profile, store))
}

fn open_history(
    profile: &platform::SessionLock,
    path: &std::path::Path,
) -> Result<(store::Store, connections::authority::Missing), BrainError> {
    use connections::authority::Missing;

    let authority = profile.authority_path();
    // Under the writer lock, so no cooperating writer creates or removes either file meanwhile.
    let present = |path: &std::path::Path| match platform::entry_is_file(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(BrainError::Store(store::StoreError::Folder(error))),
    };
    let has_authority = present(authority)?;
    // A missing store is copied from its old name or created, unless a purge's old copy shows it's
    // mid-swap (`Retired`).
    let store = if present(path)? {
        store::Store::open_existing(path)
    } else {
        store::Store::open(path)
    }
    .map_err(|error| match error {
        // Another session still holds the history, as a build from before this lock can.
        store::StoreError::Shared => BrainError::ProfileBusy,
        error => BrainError::Store(error),
    })?;
    // Builds before the authority left history without one, so a missing authority starts fresh
    // and signed out; it shares no ids with the store.
    let missing = if has_authority {
        Missing::Refuse
    } else {
        Missing::Create
    };
    Ok((store, missing))
}

/// Takes the profile's writer lock at `path` without waiting. Only contention is
/// [`BrainError::ProfileBusy`].
fn profile_lock(
    path: &std::path::Path,
) -> Result<std::sync::Arc<platform::SessionLock>, BrainError> {
    platform::SessionLock::try_acquire(path)
        .map(std::sync::Arc::new)
        .map_err(|error| match error {
            platform::SessionLockError::Busy => BrainError::ProfileBusy,
            platform::SessionLockError::Io(error) => BrainError::ProfileLock(error),
        })
}

/// The account system on the real credential store, browser, clock and network, and the fact that
/// its worker holds the session lock.
fn accounts(
    oauth: config::tuning::OAuthTuning,
    tokens: config::tuning::TokenTuning,
    profile: std::sync::Arc<platform::SessionLock>,
) -> Result<
    (
        runtime::account::Accounts,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
    ),
    BrainError,
> {
    use std::sync::Arc;

    let net = account_net();
    if kumochi_protocol::constants::SCOPED_GATE {
        return runtime::account::Accounts::history_only(net, oauth, tokens)
            .map(|accounts| (accounts, Arc::default()))
            .map_err(BrainError::Accounts);
    }
    let worker = connections::account::Worker::system(Arc::clone(&net.clock), profile);
    let held = worker.held();
    let accounts = runtime::account::Accounts::spawn(worker, net, oauth, tokens)
        .map_err(BrainError::Accounts)?;
    Ok((accounts, held))
}

fn account_net() -> runtime::account::Net {
    use connections::clock::SystemClock;
    use connections::http_client::{self, SharedHttp};
    use connections::oauth::SystemBrowser;
    use std::sync::Arc;

    runtime::account::Net {
        http: Arc::new(|| http_client::build().map(SharedHttp::new)),
        launcher: Arc::new(SystemBrowser),
        clock: Arc::new(SystemClock),
    }
}

#[cfg(all(
    windows,
    any(
        all(test, debug_assertions),
        all(feature = "gate-draw-replay", not(debug_assertions))
    )
))]
fn require_draw_model(config: &config::Config) -> Result<(), BrainError> {
    if !config
        .default_choice()
        .display()
        .ok()
        .flatten()
        .is_some_and(|choice| {
            choice.connection == kumochi_protocol::message::ConnectionKind::ChatGpt
                && choice.model.as_str() == engines::responses::replay::MODEL
                && choice.effort == kumochi_protocol::message::Effort::Low
        })
    {
        return Err(BrainError::Fixture(io::Error::other(
            "release drawing replay needs its fixed model",
        )));
    }
    Ok(())
}

#[cfg(all(test, windows, debug_assertions))]
#[test]
fn draw_opt_in_refuses_a_different_model() {
    use kumochi_protocol::{constants::CONFIG_FILE, message::ThreadId};

    let scratch = crate::test_support::Scratch::new("draw-fixed-model");
    std::fs::create_dir(scratch.dir()).unwrap();
    for (model, effort, connection, accepted) in [
        ("draw-replay", "Low", "ChatGpt", true),
        ("other-model", "Low", "ChatGpt", false),
        ("draw-replay", "High", "ChatGpt", false),
        ("draw-replay", "Low", "AnthropicKey", false),
    ] {
        std::fs::write(
            scratch.dir().join(CONFIG_FILE),
            format!(r#"default_model = {{ model = "{model}", effort = "{effort}", connection = "{connection}" }}"#),
        ).unwrap();
        let config = config::Config::load(Some(scratch.dir().to_owned()), ThreadId(1));
        assert_eq!(require_draw_model(&config).is_ok(), accepted);
    }
}

/// The drawing replay a start serves.
#[cfg(draw_replay)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recipe {
    Plain,
    Spoken,
    Marks(engines::responses::replay::Marks),
}

/// Which drawing replay a start in `mode` serves, from its narrated and marks switches. Only `1`
/// turns either on; the marks switch also takes `overlap` for the overlapping marks. A normal
/// start serves none and refuses the marks switch, so the brain is the one owner of marks mode
/// and no screen worker makes a picture outside the fixture.
#[cfg(draw_replay)]
fn recipe(
    mode: StartMode,
    narrated: Option<&std::ffi::OsStr>,
    marks: Option<&std::ffi::OsStr>,
) -> Result<Option<Recipe>, &'static str> {
    use engines::responses::replay::Marks;

    if mode == StartMode::Normal {
        return marks.map_or(Ok(None), |_| {
            Err("the screen marks replay needs the drawing replay")
        });
    }
    let spoken = match narrated {
        None => false,
        Some(value) if value == "1" => true,
        Some(_) => return Err("the narrated drawing replay accepts only 1"),
    };
    let marks = match marks {
        None => None,
        Some(value) if value == "1" => Some(Marks::Apart),
        Some(value) if value == "overlap" => Some(Marks::Overlap),
        Some(_) => return Err("the screen marks replay accepts only 1 or overlap"),
    };
    match (spoken, marks) {
        (false, None) => Ok(Some(Recipe::Plain)),
        (true, None) => Ok(Some(Recipe::Spoken)),
        (true, Some(_)) => Err("the screen marks replay isn't narrated"),
        (false, Some(_)) if !platform::MARKS_PICTURE => {
            Err("this platform's screen worker can't make the marks picture")
        }
        (false, Some(marks)) => Ok(Some(Recipe::Marks(marks))),
    }
}

/// The drawing replay a start in `mode` serves, from the environment's switches, or none.
#[cfg(draw_replay)]
fn replay_engine(mode: StartMode) -> Result<Option<Selected>, BrainError> {
    use kumochi_protocol::constants::{DRAW_MARKS_ENV, DRAW_NARRATED_ENV};

    let narrated = std::env::var_os(DRAW_NARRATED_ENV);
    let marks = std::env::var_os(DRAW_MARKS_ENV);
    let Some(recipe) = recipe(mode, narrated.as_deref(), marks.as_deref())
        .map_err(|refusal| BrainError::Fixture(io::Error::other(refusal)))?
    else {
        return Ok(None);
    };
    let observation = Observation::drawing().ok_or_else(|| {
        BrainError::Fixture(io::Error::other(
            "drawing replay needs a fresh drawing receipt",
        ))
    })?;
    let replay = match recipe {
        Recipe::Plain => engines::responses::replay::Replay::new(observation),
        Recipe::Spoken => engines::responses::replay::Replay::spoken(observation),
        Recipe::Marks(marks) => {
            return engines::responses::replay::Replay::marks(observation, marks)
                .map(|replay| Some(Selected::DrawMarks(Box::new(replay))))
                .map_err(BrainError::Fixture);
        }
    }
    .map_err(BrainError::Fixture)?;
    Ok(Some(Selected::DrawReplay(Box::new(replay))))
}

/// Each switch value in each mode, against the recipe it gives or its refusal.
#[cfg(draw_replay)]
#[test]
fn only_a_draw_start_with_one_switch_set_to_1_picks_a_recipe() {
    use std::ffi::OsStr;

    use engines::responses::replay::Marks;

    let one = Some(OsStr::new("1"));
    let overlap = Some(OsStr::new("overlap"));
    let marks = |marks| {
        if platform::MARKS_PICTURE {
            Ok(Some(Recipe::Marks(marks)))
        } else {
            Err("this platform's screen worker can't make the marks picture")
        }
    };
    for (mode, narrated, switch, expected) in [
        (StartMode::Normal, None, None, Ok(None)),
        (StartMode::Normal, one, None, Ok(None)),
        (
            StartMode::Normal,
            None,
            one,
            Err("the screen marks replay needs the drawing replay"),
        ),
        (
            StartMode::Normal,
            None,
            Some(OsStr::new("0")),
            Err("the screen marks replay needs the drawing replay"),
        ),
        (StartMode::Draw, None, None, Ok(Some(Recipe::Plain))),
        (StartMode::Draw, one, None, Ok(Some(Recipe::Spoken))),
        (StartMode::Draw, None, one, marks(Marks::Apart)),
        (StartMode::Draw, None, overlap, marks(Marks::Overlap)),
        (
            StartMode::Normal,
            None,
            overlap,
            Err("the screen marks replay needs the drawing replay"),
        ),
        (
            StartMode::Draw,
            one,
            overlap,
            Err("the screen marks replay isn't narrated"),
        ),
        (
            StartMode::Draw,
            overlap,
            None,
            Err("the narrated drawing replay accepts only 1"),
        ),
        (
            StartMode::Draw,
            None,
            Some(OsStr::new("Overlap")),
            Err("the screen marks replay accepts only 1 or overlap"),
        ),
        (
            StartMode::Draw,
            one,
            one,
            Err("the screen marks replay isn't narrated"),
        ),
        (
            StartMode::Draw,
            None,
            Some(OsStr::new("")),
            Err("the screen marks replay accepts only 1 or overlap"),
        ),
        (
            StartMode::Draw,
            None,
            Some(OsStr::new("true")),
            Err("the screen marks replay accepts only 1 or overlap"),
        ),
        (
            StartMode::Draw,
            Some(OsStr::new("2")),
            None,
            Err("the narrated drawing replay accepts only 1"),
        ),
    ] {
        assert_eq!(
            recipe(mode, narrated, switch),
            expected,
            "{mode:?} {narrated:?} {switch:?}"
        );
    }
}

#[test]
fn a_profile_another_brain_holds_is_busy_and_any_other_failure_is_not() {
    let scratch = test_support::Scratch::new("profile-lock");
    std::fs::create_dir_all(scratch.dir()).expect("scratch folder");
    let path = scratch
        .dir()
        .join(kumochi_protocol::constants::SESSION_LOCK);
    let first = profile_lock(&path).expect("the first brain takes the profile");
    assert!(matches!(profile_lock(&path), Err(BrainError::ProfileBusy)));
    drop(first);
    drop(profile_lock(&path).expect("released when the first brain ends"));
    assert!(matches!(
        profile_lock(scratch.dir()),
        Err(BrainError::ProfileLock(_))
    ));
}

/// A store whose presence can't be checked refuses with that error: it's neither opened as there
/// nor adopted or created as missing. Mutation: an unchecked store counts as missing.
#[test]
fn a_store_whose_presence_cant_be_checked_refuses_and_makes_nothing() {
    let scratch = test_support::Scratch::new("store-presence");
    std::fs::create_dir_all(scratch.dir()).expect("scratch folder");
    let profile = profile_lock(
        &scratch
            .db()
            .with_file_name(kumochi_protocol::constants::SESSION_LOCK),
    )
    .expect("the profile");
    let unchecked = scratch.dir().join("history\0.db");
    assert!(matches!(
        open_history(&profile, &unchecked),
        Err(BrainError::Store(store::StoreError::Folder(error)))
            if error.kind() == io::ErrorKind::InvalidInput
    ));
    let mut made: Vec<_> = std::fs::read_dir(scratch.dir())
        .expect("the scratch folder")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    made.sort();
    assert_eq!(made, [kumochi_protocol::constants::SESSION_LOCK]);
}

/// A link at the store's name whose target is missing is there, not absent: the start opens it
/// without creating anything and refuses, so no empty store opens and the purge's copy, the only
/// history, stays. A dangling link at the authority's name keeps the authority from being created
/// over it. Mutation: the presence check follows the link.
#[cfg(unix)]
#[test]
fn a_dangling_link_at_the_store_or_authority_counts_as_there() {
    use kumochi_protocol::constants::{AUTHORITY_FILE, SESSION_LOCK, STORE_FILE};

    let scratch = test_support::Scratch::new("store-dangling");
    std::fs::create_dir_all(scratch.dir()).expect("scratch folder");
    let profile = profile_lock(&scratch.dir().join(SESSION_LOCK)).expect("the profile");
    let db = scratch.dir().join(STORE_FILE);
    let target = scratch.dir().join("gone.db");
    std::os::unix::fs::symlink(&target, &db).expect("a dangling store link");
    let old = scratch.dir().join(format!("{STORE_FILE}.purge-old"));
    std::fs::write(&old, b"the only history").expect("the purge's copy");
    assert!(matches!(
        open_history(&profile, &db),
        Err(BrainError::Store(store::StoreError::Sql(error)))
            if error.sqlite_error_code() == Some(rusqlite::ErrorCode::CannotOpen)
    ));
    assert!(!target.exists(), "nothing was created through the link");
    assert_eq!(std::fs::read_link(&db).expect("the link stays"), target);
    assert_eq!(
        std::fs::read(&old).expect("the copy stays"),
        b"the only history"
    );

    std::fs::remove_file(&db).expect("remove the store link");
    std::fs::remove_file(&old).expect("remove the purge's copy");
    let authority = scratch.dir().join(AUTHORITY_FILE);
    std::os::unix::fs::symlink(scratch.dir().join("gone-credentials.db"), &authority)
        .expect("a dangling authority link");
    let (_, missing) = open_history(&profile, &db).expect("a fresh store opens");
    assert_eq!(missing, connections::authority::Missing::Refuse);
}

#[test]
fn a_brain_refused_the_profile_never_opens_the_store() {
    let scratch = test_support::Scratch::new("profile-store");
    std::fs::create_dir_all(scratch.dir()).expect("scratch folder");
    let held = profile_lock(
        &scratch
            .db()
            .with_file_name(kumochi_protocol::constants::SESSION_LOCK),
    )
    .expect("another brain holds the profile");
    assert!(matches!(
        open_profile(&scratch.db()),
        Err(BrainError::ProfileBusy)
    ));
    assert!(!scratch.db().exists(), "a refused brain created the store");
    drop(held);
    let (_profile, _store) = open_profile(&scratch.db()).expect("opens once the profile is free");
    assert!(scratch.db().exists());
}

#[cfg(test)]
mod profile_files {
    use std::path::Path;

    use kumochi_protocol::constants::{AUTHORITY_FILE, LEGACY_STORE_FILE};
    use rusqlite::Connection;

    use super::{BrainError, open_profile, store};
    use crate::platform::host_machine;
    use crate::test_support::{Scratch, files};

    const FRESH_AUTHORITY_VERSION: i64 = if host_machine::SUPPORTED { 6 } else { 5 };

    fn version(db: &Path) -> i64 {
        Connection::open(db)
            .expect("raw open")
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("the version")
    }

    /// The generations a fresh authority would hold none of: every account, host and key.
    fn generations(authority: &Path) -> i64 {
        Connection::open(authority)
            .expect("raw open")
            .query_row("SELECT count(*) FROM generations", [], |row| row.get(0))
            .expect("the generations")
    }

    #[test]
    fn a_first_start_creates_both_databases() {
        let scratch = Scratch::new("profile-first-start");
        std::fs::create_dir_all(scratch.dir()).expect("scratch folder");
        let authority = scratch.db().with_file_name(AUTHORITY_FILE);
        drop(open_profile(&scratch.db()).expect("a first start"));
        assert_eq!(version(&scratch.db()), 23);
        assert_eq!(version(&authority), FRESH_AUTHORITY_VERSION);
        drop(open_profile(&scratch.db()).expect("the next start opens both"));
        assert_eq!(version(&scratch.db()), 23);
    }

    #[test]
    fn history_from_before_the_authority_gets_a_fresh_signed_out_one() {
        let scratch = Scratch::new("profile-no-authority");
        let built = store::tests::store_at(scratch.dir(), 11);
        Connection::open(&built)
            .expect("raw open")
            .execute_batch(
                "INSERT INTO threads (title, created_ms, updated_ms) VALUES ('kept', 1, 1);",
            )
            .expect("a thread an older build issued");
        std::fs::rename(&built, scratch.db()).expect("the store's name");
        let authority = scratch.db().with_file_name(AUTHORITY_FILE);
        drop(open_profile(&scratch.db()).expect("the start goes on"));
        assert_eq!(version(&scratch.db()), 23);
        assert_eq!(version(&authority), FRESH_AUTHORITY_VERSION);
        assert_eq!(generations(&authority), 0, "signed out");
        let title: String = Connection::open(scratch.db())
            .expect("raw open")
            .query_row("SELECT title FROM threads WHERE id = 1", [], |row| {
                row.get(0)
            })
            .expect("the thread stays");
        assert_eq!(title, "kept");
    }

    #[test]
    fn history_another_connection_holds_refuses_the_start_as_busy() {
        let scratch = Scratch::new("profile-shared-history");
        let built = store::tests::store_at(scratch.dir(), 12);
        let db = scratch.dir().join(kumochi_protocol::constants::STORE_FILE);
        let legacy = db.with_file_name(LEGACY_STORE_FILE);
        std::fs::rename(&built, &legacy).expect("the store's old name");
        // A pre-lock brain in another session: a connection that used the file and stays open.
        let old = Connection::open(&legacy).expect("the old brain's connection");
        old.execute(
            "INSERT INTO threads (title, created_ms, updated_ms) VALUES ('a', 1, 1)",
            [],
        )
        .expect("a task the old brain wrote");
        assert!(matches!(open_profile(&db), Err(BrainError::ProfileBusy)));
        assert_eq!(version(&legacy), 12);
        assert!(!db.exists());
        drop(old);
        drop(open_profile(&db).expect("alone, the start goes on"));
        assert_eq!(version(&db), 23);
    }

    #[test]
    fn an_authority_without_its_store_gets_an_empty_store_and_stays_as_it_was() {
        let scratch = Scratch::new("profile-no-store");
        std::fs::create_dir_all(scratch.dir()).expect("scratch folder");
        drop(open_profile(&scratch.db()).expect("a first start"));
        let authority = scratch.db().with_file_name(AUTHORITY_FILE);
        std::fs::remove_file(scratch.db()).expect("the store goes");
        let before = std::fs::read(&authority).expect("the authority");
        drop(open_profile(&scratch.db()).expect("the start goes on"));
        assert_eq!(version(&scratch.db()), 23);
        assert_eq!(std::fs::read(&authority).expect("the authority"), before);
    }

    #[test]
    fn a_store_mid_purge_swap_is_refused_and_not_recreated() {
        let scratch = Scratch::new("profile-retired");
        std::fs::create_dir_all(scratch.dir()).expect("scratch folder");
        drop(open_profile(&scratch.db()).expect("a first start"));
        std::fs::remove_file(scratch.db()).expect("the store goes");
        let mut old = scratch.db().into_os_string();
        old.push(".purge-old");
        std::fs::write(&old, b"old copy").expect("a purge's old copy");
        let before = files(scratch.dir());
        assert!(matches!(
            open_profile(&scratch.db()),
            Err(BrainError::Store(store::StoreError::Retired))
        ));
        assert_eq!(files(scratch.dir()), before);
    }
}

#[cfg(all(test, windows, debug_assertions))]
#[tokio::test]
async fn direct_dev_draw_refuses_before_store_or_vault_startup() {
    use kumochi_protocol::constants::ProductIdentity;

    let refused = draw_admission(Some("draw"), ProductIdentity::DEV);
    let Err(BrainError::Fixture(error)) = Box::pin(run_admitted(
        refused,
        || panic!("refused draw started logging"),
        || panic!("refused draw entered store/vault startup"),
    ))
    .await
    else {
        panic!("direct Dev draw did not refuse at startup");
    };
    assert_eq!(error.to_string(), "drawing replay requires Gate identity");
    assert!(matches!(
        draw_admission(Some("1"), ProductIdentity::DEV),
        Ok(StartMode::Normal)
    ));
}

#[test]
fn the_predicate_compiles_the_replay_in_where_the_alias_does() {
    use kumochi_protocol::constants::{DrawRefusal, ProductIdentity};

    for identity in [ProductIdentity::DEV, ProductIdentity::GATE] {
        assert_eq!(
            draw_replay(StartMode::Draw, identity) != Err(DrawRefusal::NotCompiledIn),
            cfg!(draw_replay)
        );
    }
}

#[cfg(all(test, not(windows)))]
#[tokio::test]
async fn native_library_entries_return_unsupported() {
    assert!(matches!(
        Box::pin(run(|| panic!("unsupported runtime does not start logging"))).await,
        Err(BrainError::NativeRuntime(error)) if error.kind() == io::ErrorKind::Unsupported
    ));
    assert!(matches!(
        bridge::serve("not a launch id"),
        Err(bridge::BridgeError::NativeRuntime(error)) if error.kind() == io::ErrorKind::Unsupported
    ));
    for serve in [screen::serve, speech::serve, voice_gpu::serve] {
        assert!(matches!(
            serve(),
            Err(kumochi_protocol::frame::FrameError::Io(error))
                if error.kind() == io::ErrorKind::Unsupported
        ));
    }
}

/// The engine runs use: in a dev build that names a script in
/// [`kumochi_protocol::constants::FIXTURE_ENV`], that script answers every run; otherwise the
/// account's Responses engine answers within `budget`, once the account is ready.
fn engine(tuning: config::tuning::ModelTuning, budget: Budget) -> Result<Selected, BrainError> {
    if kumochi_protocol::constants::SCOPED_GATE {
        return Ok(Selected::Account {
            engine: Box::new(engines::Unserved::model_unavailable()),
            asks: tokio::sync::mpsc::unbounded_channel().1,
        });
    }
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os(kumochi_protocol::constants::FIXTURE_ENV) {
        let script = std::fs::read_to_string(path).map_err(BrainError::Fixture)?;
        let fixture = Fixture::parse(&script).map_err(|error| {
            BrainError::Fixture(io::Error::new(io::ErrorKind::InvalidData, error))
        })?;
        tracing::info!("fixture engine active");
        return Ok(Selected::DevFixture(Box::new(fixture)));
    }
    let (access, asks) = AccessHandle::new();
    let client = ModelClient::new(Tls::build().map_err(BrainError::Model)?).with_tuning(tuning);
    let engine = Responses::new(client, budget, access);
    Ok(Selected::Account {
        engine: Box::new(engine),
        asks,
    })
}

/// Serves shells until one quits or is from another build, relaunching a shell that dies. A quit
/// returns its shutdown deadline.
async fn serve(
    pipes: &mut Pipes,
    identity: &Identity,
    brain: &mut Brain,
) -> Result<Option<tokio::time::Instant>, ipc::IpcError> {
    let mut tap = tap::Tap::from_env();
    let mut launched = None;
    // Dropped when serving ends, which cancels a relaunch still waiting out its backoff.
    let mut relaunches = JoinSet::new();
    loop {
        let session = pipes
            .next_session(identity, brain, &mut tap, &mut launched)
            .await?;
        // A shell connected or the relaunched one died; either way nothing waits on it now.
        launched = None;
        match session {
            Session::Quit { deadline } => {
                tracing::info!("quit");
                return Ok(Some(deadline));
            }
            Session::BuildMismatch => {
                tracing::info!("a shell from another build connected; exiting");
                return Ok(None);
            }
            Session::NoShell => {
                tracing::info!("no shell connected; exiting");
                return Ok(None);
            }
            Session::ShellLost | Session::Restart | Session::Refused => {
                if kumochi_protocol::constants::SCOPED_GATE {
                    return Ok(None);
                }
                let Some(delay) = relaunch_delay(brain, &session).await else {
                    continue;
                };
                let (exited, exit) = oneshot::channel();
                launched = Some(exit);
                relaunches.spawn(relaunch(identity.shell_image.clone(), delay, exited));
            }
        }
    }
}

/// How long after its shell ended the brain starts another, or none. A shell that asked for a
/// fresh one (`Session::Restart`) gets it at once: no crash count, no backoff and no drawing
/// clear. A shell that refused to start (`Session::Refused`) gets none, and counts and clears
/// nothing. A lost shell is a crash: counted, its drawings cleared and its relaunch backed off.
async fn relaunch_delay(brain: &mut Brain, ended: &Session) -> Option<Duration> {
    if *ended == Session::Restart {
        tracing::info!("the shell asked for a fresh one; starting it");
        return Some(Duration::ZERO);
    }
    if *ended == Session::Refused {
        tracing::warn!("the shell refused to start; not relaunching it");
        return None;
    }
    let plan = brain.crashes.plan(std::time::Instant::now());
    if !brain.clear_before_relaunch(&plan.clear).await {
        tracing::error!("drawing clears were not confirmed; not relaunching the shell");
        return None;
    }
    let Some(delay) = plan.delay else {
        tracing::error!("the shell keeps crashing; not relaunching it");
        return None;
    };
    tracing::warn!(?delay, "the shell died; relaunching it");
    Some(delay)
}

/// A fresh shell an erase that may be recorded owes, or Restart to update, which gives it the
/// flag to install first: `main` starts it as the brain's last act, once the runtime is gone.
#[derive(Debug)]
pub struct Restart(PathBuf, &'static [&'static str]);

impl Restart {
    /// Starts the shell beside this brain, with the budget handoff a relaunch uses.
    pub fn launch(self) {
        if let Err(error) = launch_shell(&self.0, self.1) {
            tracing::error!(%error, "can't start a fresh shell");
        }
    }
}

/// Starts `shell` detached with `args`, handing on a spent live-test budget.
fn launch_shell(shell: &std::path::Path, args: &[&str]) -> io::Result<std::process::Child> {
    let budgets = connections::model::budget::handed_on(|name| std::env::var_os(name).is_some());
    platform::launch_detached(shell, args, budgets)
}

/// Relaunches the shell after `delay`, then reports its exit code on `exited` when it ends, so a
/// shell that dies before connecting counts as a crash too, unless it refused to start. A relaunch
/// that fails drops `exited`, which counts as a crash, so the backoff retries it and then gives up.
async fn relaunch(shell: PathBuf, delay: Duration, exited: oneshot::Sender<Option<i32>>) {
    tokio::time::sleep(delay).await;
    // A shell that connected during the backoff supersedes this one, connected or not.
    if exited.is_closed() || platform::connected_shell_pid() != 0 {
        tracing::debug!("a shell connected during the backoff; not relaunching");
        return;
    }
    let mut child = match launch_shell(&shell, &[]) {
        Ok(child) => child,
        Err(error) => {
            tracing::error!(%error, "can't relaunch the shell");
            return;
        }
    };
    tracing::info!(pid = child.id(), "relaunched the shell");
    // A plain thread, not the runtime's blocking pool, so a brain that's done never waits
    // for this shell to end.
    let (ended, end) = oneshot::channel();
    let watcher = thread::Builder::new()
        .name("shell-watch".to_owned())
        .spawn(move || match child.wait() {
            Ok(status) => ended.send(status.code()).unwrap_or_default(),
            Err(error) => tracing::warn!(%error, "lost track of the relaunched shell"),
        });
    if let Err(error) = watcher {
        tracing::warn!(%error, "can't watch the relaunched shell");
    }
    let code = if let Ok(code) = end.await {
        code
    } else {
        // Unwatched, the shell may still be alive: give it time to connect before counting it
        // lost, which at worst starts a second shell that exits on the mutex.
        tokio::time::sleep(UNWATCHED_GRACE).await;
        None
    };
    if exited.send(code).is_err() {
        tracing::debug!("the relaunched shell had connected");
    }
}
