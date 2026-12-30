//! `kumochid`, Kumochi's headless brain. It has no console window.
#![windows_subsystem = "windows"]

use std::{ffi::OsString, io, process::ExitCode};

use kumochi_brain::platform::{Mode, SpeechMode, admits_parent_bound, supports};
use kumochi_brain::{
    BrainError, Install, MCP_BRIDGE, PARENT_BOUND, ParentBoundError, Restart, SCREEN_WORKER,
    SPEECH_WORKER, Scope, StartMode, VOICE_WORKER, logging,
};
use kumochi_protocol::constants::{
    self, BRAIN_EXIT_BUSY, BRAIN_EXIT_FOLDER_UNTRUSTED, BRAIN_EXIT_STORE_FULL, ParentBoundStart,
    ProductIdentity,
};

#[path = "picture/entry.rs"]
mod picture;
#[path = "main/platform.rs"]
mod platform;
use picture::Picture;

const UNAVAILABLE: u8 = 69;
const BAD_ARGUMENTS: u8 = 64;
/// A parent-bound brain whose settlement didn't confirm every stage.
const INCOMPLETE: u8 = 70;
/// A parent-bound start that was refused: the parent, the inherited pair, the greeting or the
/// commit claim.
const REFUSED: u8 = 76;

#[cfg(speech_leaf_fixture)]
use kumochi_brain::platform::speech_fixture::Check as SpeechCheck;

#[derive(PartialEq, Eq)]
enum Route {
    Detached,
    ParentBound(ParentBoundStart),
    BadArguments,
    Bridge(String),
    ClaudeGuard,
    Screen,
    /// The screen worker that makes its picture for the screen marks replay.
    #[cfg(draw_replay)]
    ScreenMarks,
    Speech,
    #[cfg(speech_leaf_fixture)]
    SpeechLeafCheck(std::path::PathBuf, SpeechCheck),
    Voice,
    Picture(Picture),
    ForgetContainers,
    Uninstall(Scope),
    InstallUpdate(Install),
    Check,
    Diagnostic(DevCheck),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DevCheck {
    Image,
    ImageDiagnostic,
    Marks,
    ScreenFocus(u32),
    Draw,
    CatalogProvenance,
    VoiceFetch,
}

/// Runs the screen worker on `serve` once its log is open.
fn serve_screen(serve: fn() -> Result<(), kumochi_protocol::frame::FrameError>) -> ExitCode {
    if logging::init(constants::SCREEN_LOG).is_err() {
        return ExitCode::FAILURE;
    }
    platform::order_detached_shutdown();
    if serve().is_err() {
        tracing::error!(code = 1, "screen transport failed");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn speech_route(mode: SpeechMode, mut args: impl Iterator<Item = OsString>) -> Route {
    if mode != SpeechMode::Off && args.next().is_some() {
        Route::BadArguments
    } else {
        Route::Speech
    }
}

fn route(mut args: impl Iterator<Item = OsString>) -> Route {
    match args.next().as_deref() {
        Some(arg) if arg == PARENT_BOUND => {
            parent_bound_args(args).map_or(Route::BadArguments, Route::ParentBound)
        }
        Some(arg) if arg == MCP_BRIDGE => Route::Bridge(
            args.next()
                .and_then(|arg| arg.into_string().ok())
                .unwrap_or_default(),
        ),
        Some(arg) if arg == kumochi_brain::CLAUDE_GUARD => {
            if args.next().is_none() {
                Route::ClaudeGuard
            } else {
                Route::BadArguments
            }
        }
        Some(arg) if arg == SCREEN_WORKER => Route::Screen,
        #[cfg(draw_replay)]
        Some(arg) if arg == kumochi_brain::SCREEN_MARKS_WORKER => Route::ScreenMarks,
        Some(arg) if arg == SPEECH_WORKER => speech_route(platform::speech_entry_mode(), args),
        #[cfg(speech_leaf_fixture)]
        Some(arg) if arg == kumochi_brain::platform::speech_fixture::CHECK_ARG => {
            use kumochi_brain::platform::speech_fixture::DECODE_ARG;
            match (args.next(), args.next(), args.next()) {
                (Some(path), None, None) => {
                    Route::SpeechLeafCheck(path.into(), SpeechCheck::Unload)
                }
                (Some(path), Some(flag), None)
                    if cfg!(feature = "speech-leaf-libraries") && flag == DECODE_ARG =>
                {
                    Route::SpeechLeafCheck(path.into(), SpeechCheck::Decode)
                }
                _ => Route::BadArguments,
            }
        }
        Some(arg) if arg == VOICE_WORKER => Route::Voice,
        Some(arg) if arg == constants::FORGET_CONTAINERS_ARG => {
            if args.next().is_none() {
                Route::ForgetContainers
            } else {
                Route::BadArguments
            }
        }
        Some(arg) if arg == constants::UNINSTALL_ARG => match (args.next(), args.next()) {
            (Some(rest), None) if rest == constants::UNINSTALL_KEEP => {
                Route::Uninstall(Scope::Connections)
            }
            (Some(rest), None) if rest == constants::UNINSTALL_DELETE => {
                Route::Uninstall(Scope::Everything)
            }
            _ => Route::BadArguments,
        },
        Some(arg) if arg == constants::CHECK_ARG => {
            if args.next().is_none() {
                Route::Check
            } else {
                Route::BadArguments
            }
        }
        Some(arg) if arg == constants::UPDATE_INSTALL_ARG => match (args.next(), args.next()) {
            (None, _) => Route::InstallUpdate(Install::Start),
            (Some(now), None) if now == constants::UPDATE_INSTALL_NOW => {
                Route::InstallUpdate(Install::Pressed)
            }
            _ => Route::BadArguments,
        },
        Some(arg) if arg == constants::IMAGE_CHECK_ARG => Route::Diagnostic(DevCheck::Image),
        Some(arg) if arg == constants::IMAGE_DIAGNOSTIC_ARG => {
            Route::Diagnostic(DevCheck::ImageDiagnostic)
        }
        Some(arg) if arg == constants::MARKS_CHECK_ARG => match args.next().as_deref() {
            None => Route::Diagnostic(DevCheck::Marks),
            Some(mode) if mode == "screen-focus" => {
                let budget = args.next().and_then(|arg| arg.to_str()?.parse().ok());
                match budget {
                    Some(budget) if args.next().is_none() => {
                        Route::Diagnostic(DevCheck::ScreenFocus(budget))
                    }
                    _ => Route::BadArguments,
                }
            }
            _ => Route::BadArguments,
        },
        Some(arg) if arg == constants::DRAW_CHECK_ARG => Route::Diagnostic(DevCheck::Draw),
        Some(arg) if arg == constants::CATALOG_PROVENANCE_ARG => {
            Route::Diagnostic(DevCheck::CatalogProvenance)
        }
        Some(arg) if arg == constants::VOICE_FETCH_CHECK_ARG => {
            Route::Diagnostic(DevCheck::VoiceFetch)
        }
        Some(arg) => match Picture::named(arg) {
            Some(role) if args.next().is_none() => Route::Picture(role),
            Some(_) => Route::BadArguments,
            None => Route::Detached,
        },
        None => Route::Detached,
    }
}

fn parent_bound_args(mut args: impl Iterator<Item = OsString>) -> Option<ParentBoundStart> {
    let first = args.next();
    let (mode, budget) = if first
        .as_deref()
        .is_some_and(|arg| arg == constants::DRAW_REPLAY_ARG)
    {
        if !supports(Mode::ParentBound)
            || kumochi_brain::draw_replay(StartMode::Draw, ProductIdentity::ACTIVE)
                != Ok(StartMode::Draw)
        {
            return None;
        }
        (StartMode::Draw, args.next())
    } else {
        (StartMode::Normal, first)
    };
    let live_budget = match budget {
        None => None,
        Some(arg) if cfg!(debug_assertions) && admits_parent_bound(ProductIdentity::ACTIVE) => {
            let count = arg.to_str()?.strip_prefix(constants::LIVE_BUDGET_ARG)?;
            Some(constants::live_budget_count(count)?)
        }
        Some(_) => return None,
    };
    args.next()
        .is_none()
        .then_some(ParentBoundStart { mode, live_budget })
}

fn gate_shell(mut args: impl Iterator<Item = OsString>) -> Option<std::num::NonZeroU32> {
    if args.next()? != PARENT_BOUND {
        return None;
    }
    let arg = args.next()?;
    let raw = arg.to_str()?.strip_prefix(constants::GATE_SHELL_ARG)?;
    let pid = raw.parse::<std::num::NonZeroU32>().ok()?;
    (args.next().is_none() && raw == pid.to_string()).then_some(pid)
}

/// What a scoped Gate brain runs as: the brain for its one shell, that shell's sealing or
/// drawing worker, which serves nothing outside its container, or the cleanup after the pair.
#[derive(Debug, PartialEq, Eq)]
enum Gated {
    Shell(std::num::NonZeroU32),
    Picture(Picture),
    ForgetContainers,
}

fn gated(args: &[OsString]) -> Option<Gated> {
    match args {
        [arg] if arg == constants::FORGET_CONTAINERS_ARG => Some(Gated::ForgetContainers),
        [arg] => Picture::named(arg).map(Gated::Picture),
        _ => gate_shell(args.iter().cloned()).map(Gated::Shell),
    }
}

fn forget_containers() -> ExitCode {
    match kumochi_brain::forget_containers() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn main() -> ExitCode {
    if constants::SCOPED_GATE {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        return match gated(&args) {
            Some(Gated::Shell(pid)) => {
                if kumochi_brain::platform::admit_gate(pid).is_err() {
                    return ExitCode::from(REFUSED);
                }
                run_detached()
            }
            Some(Gated::Picture(role)) => role.run(),
            Some(Gated::ForgetContainers) => forget_containers(),
            None => ExitCode::from(BAD_ARGUMENTS),
        };
    }
    let route = route(std::env::args_os().skip(1));
    let mode = match route {
        Route::ParentBound(_) => Mode::ParentBound,
        Route::Bridge(_) => match kumochi_brain::platform::claude_mode() {
            Some(mode) => mode,
            None => return ExitCode::from(UNAVAILABLE),
        },
        _ => Mode::Detached,
    };
    match route {
        Route::BadArguments => ExitCode::from(BAD_ARGUMENTS),
        Route::ClaudeGuard => ExitCode::from(platform::claude_guard()),
        Route::Speech if platform::PARENT_BOUND_LEAVES => ExitCode::from(platform::speech_leaf()),
        #[cfg(speech_leaf_fixture)]
        Route::SpeechLeafCheck(path, check) => ExitCode::from(speech_leaf_check(&path, check)),
        // A Mac's screen worker is a leaf: it earns its seat before it serves.
        Route::Screen if platform::PARENT_BOUND_LEAVES => ExitCode::from(platform::screen_leaf()),
        // One-shots that serve no shell, so they run where a brain serves only its parent too.
        Route::InstallUpdate(asked) if kumochi_brain::install_update(asked) => {
            ExitCode::from(constants::UPDATE_INSTALLING)
        }
        Route::InstallUpdate(_) => ExitCode::SUCCESS,
        Route::Check if kumochi_brain::check() => ExitCode::from(constants::CHECK_OK),
        Route::Check => ExitCode::FAILURE,
        _ if !supports(mode) => ExitCode::from(UNAVAILABLE),
        Route::ParentBound(start) => ExitCode::from(parent_bound(start)),
        Route::Detached => run_detached(),
        Route::Bridge(launch) => match kumochi_brain::bridge::serve(&launch) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) if mode == Mode::ParentBound => ExitCode::from(UNAVAILABLE),
            Err(error) => {
                tracing::error!(%error, "mcp bridge stopped");
                ExitCode::FAILURE
            }
        },
        Route::Screen => serve_screen(kumochi_brain::screen::serve),
        #[cfg(draw_replay)]
        Route::ScreenMarks => serve_screen(kumochi_brain::screen::serve_marks),
        Route::Speech => {
            if logging::init(constants::SPEECH_LOG).is_err() {
                return ExitCode::FAILURE;
            }
            platform::order_detached_shutdown();
            if kumochi_brain::speech::serve().is_err() {
                tracing::error!(code = 1, "speech transport failed");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Route::Voice => {
            if kumochi_brain::voice_gpu::serve().is_err() {
                tracing::error!(code = 1, "voice transport failed");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Route::Picture(role) => role.run(),
        Route::ForgetContainers => forget_containers(),
        // An installed Kumochi's own. A Gate build may, so a throwaway computer can test it.
        Route::Uninstall(_) if ProductIdentity::ACTIVE == ProductIdentity::DEV => {
            ExitCode::from(UNAVAILABLE)
        }
        // Its codes don't fit an `ExitCode`, so no other start can end with one.
        Route::Uninstall(scope) => {
            std::process::exit(kumochi_brain::uninstall(scope).unwrap_or(INCOMPLETE.into()))
        }
        Route::Diagnostic(diagnostic) => run_diagnostic(diagnostic),
    }
}

#[cfg(speech_leaf_fixture)]
fn speech_leaf_check(path: &std::path::Path, check: SpeechCheck) -> u8 {
    use std::io::Write as _;

    match kumochi_brain::platform::speech_fixture::check(path, check) {
        Ok(elapsed) => {
            let receipt = check.receipt();
            if writeln!(io::stdout().lock(), "{receipt}{}", elapsed.as_micros()).is_ok() {
                0
            } else {
                INCOMPLETE
            }
        }
        Err(error) => parent_bound_exit(Err(error)),
    }
}

/// Takes descriptors 3 and 4 only after the mode and identity checks, and before anything else in
/// the process can open a descriptor. Only a supporting build's Dev or Release edition gets
/// that far.
fn parent_bound(start: ParentBoundStart) -> u8 {
    if !admits_parent_bound(ProductIdentity::ACTIVE) {
        return UNAVAILABLE;
    }
    let Ok(fds) = platform::claim_inherited() else {
        return REFUSED;
    };
    parent_bound_exit(kumochi_brain::run_parent_bound(fds, start))
}

fn parent_bound_exit(ran: Result<(), ParentBoundError>) -> u8 {
    match ran {
        Ok(()) => 0,
        Err(ParentBoundError::Unsupported) => UNAVAILABLE,
        Err(ParentBoundError::Busy) => BRAIN_EXIT_BUSY,
        Err(ParentBoundError::Untrusted) => BRAIN_EXIT_FOLDER_UNTRUSTED,
        Err(ParentBoundError::Retired) => constants::BRAIN_EXIT_STORE_RETIRED,
        Err(ParentBoundError::EraseOwed) => constants::BRAIN_EXIT_ERASE_OWED,
        Err(ParentBoundError::Refused) => REFUSED,
        Err(ParentBoundError::Incomplete) => INCOMPLETE,
    }
}

#[cfg(debug_assertions)]
fn run_diagnostic(diagnostic: DevCheck) -> ExitCode {
    use kumochi_brain::connections::{draw_check, image_check, marks_check, provenance};

    ExitCode::from(match diagnostic {
        DevCheck::Image => image_check::run(image_check::Set::Check),
        DevCheck::ImageDiagnostic => image_check::run(image_check::Set::Diagnostic),
        DevCheck::Marks => marks_check::run(),
        DevCheck::ScreenFocus(budget) => marks_check::run_screen_focus(budget),
        DevCheck::Draw => draw_check::run(),
        DevCheck::CatalogProvenance => provenance::run().code(),
        DevCheck::VoiceFetch => kumochi_brain::voice_gpu::fetch_check(),
    })
}

#[cfg(not(debug_assertions))]
fn run_diagnostic(_: DevCheck) -> ExitCode {
    ExitCode::from(10)
}

fn run_detached() -> ExitCode {
    // Unlogged when it fails: nothing is written before the profile is known to owe no erase.
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return ExitCode::FAILURE;
    };
    // Logging starts only once the profile owes no erase, so an erase never writes a new log.
    let ran = runtime.block_on(kumochi_brain::run(start_logging));
    kumochi_brain::shut_down(runtime);
    ExitCode::from(detached_exit(ran))
}

/// Starts the brain's log and the scene thread. False when either can't start.
fn start_logging() -> bool {
    if logging::init(constants::BRAIN_LOG).is_err() {
        return false;
    }
    platform::order_detached_shutdown();
    if let Err(error) = kumochi_scene::deferred::start() {
        log_scene_start_failed(&error);
        return false;
    }
    tracing::info!(
        build = kumochi_protocol::BUILD_ID,
        identity = constants::DATA_DIR,
        edition = constants::EDITION,
        "brain started"
    );
    if constants::SCOPED_GATE {
        tracing::info!(mode = constants::SCOPED_GATE_MARKER, "launch mode");
    }
    true
}

/// The detached brain's exit code for how `run` ended, after starting a fresh shell an erase
/// owes: a busy profile, a full credential store and an untrusted folder chain are refusals with
/// codes of their own, which the shell that started it reads.
fn detached_exit(ran: Result<Option<Restart>, BrainError>) -> u8 {
    match ran {
        Ok(restart) => {
            if let Some(restart) = restart {
                restart.launch();
            }
            0
        }
        Err(BrainError::ProfileBusy) => {
            tracing::warn!("another session is using this profile");
            BRAIN_EXIT_BUSY
        }
        Err(error) => {
            log_brain_stopped(&error);
            match error {
                BrainError::CredentialStoreFull => BRAIN_EXIT_STORE_FULL,
                BrainError::FolderUntrusted => BRAIN_EXIT_FOLDER_UNTRUSTED,
                _ => 1,
            }
        }
    }
}

fn log_brain_stopped(error: &BrainError) {
    let (kind, os_code) = error.diagnostic();
    tracing::error!(kind, os_code, "brain stopped");
}

fn log_scene_start_failed(error: &io::Error) {
    tracing::error!(
        kind = "scene_thread",
        os_code = error.raw_os_error(),
        "can't start scene destruction"
    );
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
