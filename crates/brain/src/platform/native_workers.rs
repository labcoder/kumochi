use std::io;
use std::path::Path;
use std::sync::{Arc, atomic::AtomicBool};

use super::{Containment, ContainmentTier, Job, Mode, SpeechMode};
use crate::connections::model::budget::Budget;
use crate::{BrainError, config::Config, runtime::Brain};

use crate::engines::claude_code::lane::{Host, Lane};
use crate::runtime::voice::{Speech, Started, absent};
use crate::voice::{stt::SttHandle, supertonic::Supertonic, tts::TtsHandle};
use crate::{runtime::claude, speech, voice};

#[derive(Clone, Copy)]
pub(crate) enum ClaudeSetting {
    Enabled,
    Disabled,
}

pub(crate) fn claude_setting(config: &Config, mode: Mode) -> ClaudeSetting {
    if !super::supports(mode) {
        return ClaudeSetting::Disabled;
    }
    let enabled = config.claude_code_enabled();
    tracing::info!(target: env!("CARGO_CRATE_NAME"), enabled, "Claude Code setting");
    if enabled {
        ClaudeSetting::Enabled
    } else {
        ClaudeSetting::Disabled
    }
}

pub(crate) struct Prepared {
    setting: ClaudeSetting,
    models: Option<std::path::PathBuf>,
    stuck: Vec<(kumochi_protocol::voice::VoicePart, voice::installer::Folder)>,
}

pub(crate) fn prepare(
    brain: &mut Brain,
    setting: ClaudeSetting,
    mode: Mode,
) -> Result<(Arc<Job>, Prepared), BrainError> {
    contained(mode, ContainmentTier::Kernel)?;
    let models = super::data_dir().map(|data| data.join(kumochi_protocol::voice::MODELS_DIR));
    let stuck = models
        .as_deref()
        .map_or_default(|models| brain.finish_removals(models));
    let jobs = Arc::new(Job::new().map_err(BrainError::Helpers)?);
    Ok((
        jobs,
        Prepared {
            setting,
            models,
            stuck,
        },
    ))
}

/// Whether `mode`'s runtime-enabled tier meets `need`, before any effect. First in `prepare`,
/// which needs Kernel, so a parent-bound Group removes nothing and starts no worker there.
pub(crate) fn contained(mode: Mode, need: ContainmentTier) -> Result<(), BrainError> {
    match super::containment(mode) {
        Containment::RuntimeEnabled(tier) if tier.holds(need) => Ok(()),
        _ => Err(BrainError::Helpers(io::ErrorKind::Unsupported.into())),
    }
}

pub(crate) fn start(
    prepared: Prepared,
    brain: &mut Brain,
    vault_held: Arc<AtomicBool>,
    exe: &Path,
    jobs: &Arc<Job>,
) {
    let Prepared {
        setting,
        models,
        stuck,
    } = prepared;
    if let Some(models) = models {
        start_voice(brain, models, &stuck, exe, jobs);
    }
    let host = claude_host(vault_held, jobs, exe);
    let budget = Budget::from_var(kumochi_protocol::constants::CLAUDE_QUESTIONS_ENV);
    brain.attach_claude(connection(setting, host, budget));
}

fn connection(setting: ClaudeSetting, host: Option<Host>, budget: Budget) -> claude::Claude {
    let lane = host.and_then(|host| {
        Lane::start(host)
            .inspect_err(|error| {
                tracing::warn!(target: env!("CARGO_CRATE_NAME"), kind = ?error.kind(), "Claude Code's lane didn't start");
            })
            .ok()
    });
    match (setting, lane) {
        (ClaudeSetting::Enabled, Some(lane)) => {
            claude::Claude::start_with_budget(lane, claude::SIGN_IN, budget)
        }
        (ClaudeSetting::Enabled, None) => claude::Claude::default(),
        (ClaudeSetting::Disabled, lane) => claude::Claude::turned_off(lane),
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn parent_claude(
    profile: &super::SessionLock,
    config: &Config,
    vault_held: Arc<AtomicBool>,
    budget: Budget,
) -> Option<claude::Claude> {
    let held = profile.shared_custody()?;
    let host = mac_host(
        held.product(),
        super::claude::Parent::Bound(Arc::clone(held)),
        vault_held,
    )?;
    let setting = claude_setting(config, Mode::ParentBound);
    Some(connection(setting, Some(host), budget))
}

#[cfg(target_os = "macos")]
pub(crate) fn mac_host(
    base: &Path,
    parent: super::claude::Parent,
    vault_held: Arc<AtomicBool>,
) -> Option<Host> {
    use crate::engines::claude_code::lane::Program;

    Some(Host {
        find: Box::new(|| {
            super::claude::discover().map(|exe| Program {
                exe,
                prefix: Vec::new(),
            })
        }),
        base: base.to_owned(),
        parent,
        vault_held,
        console: super::Stdio::Piped,
        keychain: super::claude::keychain(),
        user_folders: Box::new(super::user_folders),
        terminate: Job::terminate,
        brain_exe: std::env::current_exe()
            .inspect_err(
                |error| tracing::warn!(kind = ?error.kind(), "no brain image for Claude Code"),
            )
            .ok()?,
        runtime: tokio::runtime::Handle::current(),
    })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn parent_claude(
    _: &super::SessionLock,
    _: &Config,
    _: Arc<AtomicBool>,
    _: Budget,
) -> Option<claude::Claude> {
    None
}

/// The speech workers of a start whose helpers' job is made late: speech input only in
/// [`SpeechMode::Leaf`], and Supertonic's owner.
pub(crate) fn late_speech(mode: SpeechMode, job: Arc<super::HelpersJob>) -> Speech {
    let Ok((exe, jobs)) = super::helpers_start(job) else {
        return (absent(), absent());
    };
    let input = if mode == SpeechMode::Leaf {
        start_speech(&tokio::runtime::Handle::current(), &exe, &jobs)
    } else {
        absent()
    };
    (input, start_supertonic(&exe, &jobs))
}

fn start_speech(
    runtime: &tokio::runtime::Handle,
    exe: &Path,
    jobs: &Arc<Job>,
) -> Started<SttHandle> {
    let (reports, heard) = voice::Reports::new();
    let stt = speech::SpeechSupervisor::start(exe.to_path_buf(), Arc::clone(jobs))
        .and_then(|speech| SttHandle::spawn(runtime.clone(), speech, reports))
        .inspect_err(|error| {
            tracing::warn!(target: env!("CARGO_CRATE_NAME"), kind = ?error.kind(), "speech input can't start");
        })
        .ok();
    (stt, heard)
}

/// Supertonic's owner starts its worker only to load the voice.
fn start_supertonic(exe: &Path, jobs: &Arc<Job>) -> Started<Supertonic> {
    if cfg!(target_os = "macos") {
        use kumochi_protocol::voice::mac_arm64;

        let Some(beside) = exe.parent() else {
            return absent();
        };
        let frameworks = beside.with_file_name("Frameworks");
        if ![mac_arm64::ORT, mac_arm64::SHERPA]
            .iter()
            .all(|file| frameworks.join(file.name).is_file())
        {
            return absent();
        }
    }
    let (reports, heard) = voice::Reports::new();
    let owner = Supertonic::start(exe.to_path_buf(), Arc::clone(jobs), reports, None);
    (Some(owner), heard)
}

/// English spoken replies: a thread in the brain, with no worker process.
pub(crate) fn start_replies(runtime: tokio::runtime::Handle) -> Started<TtsHandle> {
    let (reports, heard) = voice::Reports::new();
    let tts = TtsHandle::spawn(runtime, reports)
        .inspect_err(|error| {
            tracing::warn!(target: env!("CARGO_CRATE_NAME"), kind = ?error.kind(), "spoken replies can't start");
        })
        .ok();
    (tts, heard)
}

fn start_voice(
    brain: &mut Brain,
    models: std::path::PathBuf,
    stuck: &[(kumochi_protocol::voice::VoicePart, voice::installer::Folder)],
    exe: &Path,
    jobs: &Arc<Job>,
) {
    use voice::Reports;

    let runtime = tokio::runtime::Handle::current();
    let windows_x64 = cfg!(all(windows, target_arch = "x86_64"));
    let (input, supertonic) = if windows_x64 && cfg!(feature = "windows-speech") {
        (
            start_speech(&runtime, exe, jobs),
            start_supertonic(exe, jobs),
        )
    } else {
        (absent(), absent())
    };
    let replies = start_replies(runtime);
    if brain.gpu_container_unowned(&models) {
        drop(tokio::task::spawn_blocking(
            crate::voice_gpu::forget_container,
        ));
    }
    let fetcher = Arc::new(voice::download::Online(models.clone()));
    let (gpu_reports, gpu_heard) = Reports::new();
    let fits = windows_x64 && voice::gpu::fits(crate::platform::installed_memory());
    let gpu = fits.then(|| {
        voice::gpu::Gpu::start(
            exe.to_path_buf(),
            Arc::clone(jobs),
            gpu_reports,
            Some(voice::gpu::Card::new(crate::platform::free_card_memory)),
        )
    });
    brain.attach_voice(
        models,
        stuck,
        (input, replies, (gpu, gpu_heard), supertonic),
        fetcher,
    );
    if windows_x64 {
        brain.find_card_voice();
    }
}

#[cfg(windows)]
pub(crate) fn gpu_voice_runtime() -> io::Result<bool> {
    runtime_present(&super::windows::system_dir()?)
}

#[cfg(not(windows))]
#[expect(clippy::unnecessary_wraps, reason = "only the Windows probe can fail")]
pub(crate) fn gpu_voice_runtime() -> io::Result<bool> {
    Ok(true)
}

#[cfg(any(windows, test))]
fn runtime_present(system: &Path) -> io::Result<bool> {
    for name in ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"] {
        match std::fs::metadata(system.join(name)) {
            Ok(file) if file.is_file() => {}
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// The folder Claude Code's sign-in folder is made in: Kumochi's folder under the local
/// application data folder the shell reports.
#[cfg(windows)]
pub(crate) fn claude_base() -> Option<std::path::PathBuf> {
    kumochi_storage::local_app_data(kumochi_storage::Today::KnownFolder)
        .ok()
        .map(|root| root.join(kumochi_protocol::constants::DATA_DIR))
}

#[cfg(not(windows))]
pub(crate) fn claude_base() -> Option<std::path::PathBuf> {
    super::data_dir()
}

#[cfg(windows)]
fn claude_host(vault_held: Arc<AtomicBool>, jobs: &Arc<Job>, brain_exe: &Path) -> Option<Host> {
    use crate::engines::claude_code::install::{FindError, locate};
    use crate::engines::claude_code::lane::Program;

    let root = match kumochi_storage::local_app_data(kumochi_storage::Today::KnownFolder) {
        Ok(root) => root,
        Err(error) => {
            tracing::warn!(target: env!("CARGO_CRATE_NAME"), kind = ?error, "no local data folder for Claude Code");
            return None;
        }
    };
    let Ok(_root) = super::hold_chain(&root) else {
        tracing::warn!(target: env!("CARGO_CRATE_NAME"), "the local data root for Claude Code isn't trusted");
        return None;
    };
    let base = root.join(kumochi_protocol::constants::DATA_DIR);
    if let Err(error) = super::product_folder(&base) {
        tracing::warn!(target: env!("CARGO_CRATE_NAME"), kind = ?error.kind(), "couldn't make the local data folder for Claude Code");
        return None;
    }
    Some(Host {
        find: Box::new(|| {
            let profile = super::profile_dir().map_err(|_| FindError::NotFound)?;
            locate(&profile).map(|exe| Program {
                exe,
                prefix: Vec::new(),
            })
        }),
        base,
        vault_held,
        parent: Arc::clone(jobs),
        console: super::Stdio::Console,
        keychain: super::claude::keychain(),
        user_folders: Box::new(super::user_folders),
        terminate: Job::terminate,
        brain_exe: brain_exe.to_owned(),
        runtime: tokio::runtime::Handle::current(),
    })
}

#[cfg(not(windows))]
fn claude_host(_: Arc<AtomicBool>, _: &Arc<Job>, _: &Path) -> Option<Host> {
    None
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn the_default_on_setting_cannot_attach_a_mac_claude_lane() {
    let scratch = crate::test_support::Scratch::new("claude-no-mac-host");
    let config = Config::load(
        Some(scratch.dir().to_owned()),
        kumochi_protocol::message::ThreadId(1),
    );
    assert!(config.claude_code_enabled());
    let profile = super::SessionLock::try_acquire(&scratch.dir().join("lock")).unwrap();
    assert!(parent_claude(&profile, &config, Arc::default(), Budget::default()).is_none());
    let jobs = Arc::new(Job::new().unwrap());
    assert!(
        claude_host(
            Arc::new(AtomicBool::new(true)),
            &jobs,
            &std::env::current_exe().unwrap()
        )
        .is_none()
    );
}

#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn a_bound_host_waits_for_the_account_workers_flag_before_discovery() {
    use kumochi_protocol::message::{ClaudeCodeView, ConnectionOp};

    let base = crate::test_support::Scratch::trusted("claude-bound-host");
    super::owner_only_dir(base.dir()).unwrap();
    let held = Arc::new(AtomicBool::new(false));
    let mut host = mac_host(
        base.dir(),
        super::claude::Parent::Fixture(Arc::new(true.into())),
        Arc::clone(&held),
    )
    .unwrap();
    host.find = Box::new(|| Err(super::claude::FindError::NotFound));
    let budget = Budget::limited(Some(1));
    let mut claude = connection(ClaudeSetting::Enabled, Some(host), budget.clone());
    let by = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let done = tokio::time::timeout_at(by, claude.next()).await.unwrap();
    claude.wake(done);
    assert_eq!(claude.view(), ClaudeCodeView::InUse);
    let lock = base
        .dir()
        .join(kumochi_protocol::constants::CLAUDE_CODE_LOCK);
    assert!(!lock.exists());
    held.store(true, std::sync::atomic::Ordering::Release);
    claude.op(ConnectionOp::FindClaudeCode);
    let done = tokio::time::timeout_at(by, claude.next()).await.unwrap();
    claude.wake(done);
    assert_eq!(claude.view(), ClaudeCodeView::NotFound);
    assert!(lock.exists());
    assert_eq!(budget.spent(), 0);
    assert!(claude.close(by).await);
}

#[cfg(test)]
#[test]
fn the_gpu_voice_needs_only_its_three_visual_cpp_imports() {
    #[cfg(not(windows))]
    assert!(gpu_voice_runtime().unwrap());
    let root = crate::test_support::Scratch::new("gpu-runtime");
    let system = root.dir();
    std::fs::create_dir(system).unwrap();
    let names = ["vcruntime140_1.dll", "msvcp140.dll", "vcruntime140.dll"];
    for name in names {
        std::fs::write(system.join(name), b"present").unwrap();
    }
    assert!(runtime_present(system).unwrap());
    for name in names {
        std::fs::remove_file(system.join(name)).unwrap();
        assert!(!runtime_present(system).unwrap(), "{name} missing");
        std::fs::write(system.join(name), b"present").unwrap();
    }
}

#[cfg(test)]
#[test]
fn only_job_containment_admits_native_workers() {
    use ContainmentTier::{Group, Kernel};

    assert_eq!(
        [
            (Kernel, Kernel),
            (Kernel, Group),
            (Group, Kernel),
            (Group, Group)
        ]
        .map(|(tier, need)| tier.holds(need)),
        [true, true, false, true],
        "Kernel holds Group; Group holds only Group"
    );
    for mode in [Mode::Detached, Mode::ParentBound] {
        for need in [Kernel, Group] {
            let admitted = match super::containment(mode) {
                Containment::RuntimeEnabled(Kernel) => true,
                Containment::RuntimeEnabled(Group) => need == Group,
                Containment::Unsupported => false,
            };
            let result = contained(mode, need);
            assert_eq!(result.is_ok(), admitted, "{mode:?} needing {need:?}");
            if !admitted {
                assert!(
                    matches!(result, Err(BrainError::Helpers(error)) if error.kind() == io::ErrorKind::Unsupported)
                );
            }
        }
    }
}

#[cfg(all(test, not(windows)))]
#[tokio::test]
async fn requested_native_workers_refuse_without_containment() {
    use std::io::ErrorKind;

    let scratch = crate::test_support::Scratch::new("native-worker-refusal");
    let mut brain = crate::test_support::brain(&scratch, "");
    let results = [Mode::Detached, Mode::ParentBound]
        .map(|mode| prepare(&mut brain, ClaudeSetting::Enabled, mode));
    brain.close().await;
    for result in results {
        assert!(
            matches!(result, Err(BrainError::Helpers(error)) if error.kind() == ErrorKind::Unsupported)
        );
    }
}

/// An install would download 145 MB that nothing here can load.
#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn the_other_languages_are_offered_only_with_both_speech_libraries() {
    use kumochi_protocol::message::PartState;

    let names = ["libsherpa-onnx-c-api.dylib", "libonnxruntime.dylib"];
    let scratch = crate::test_support::Scratch::trusted("voice-libraries");
    let models = scratch.dir().join("models");
    drop(super::create_model_dir(&models).unwrap());
    let exe = scratch.dir().join("bin").join("kumochid");
    let libraries = scratch.dir().join("Frameworks");
    std::fs::create_dir_all(&libraries).unwrap();
    let jobs = Arc::new(super::voice_job().unwrap());
    for (present, offered) in [
        (&names[..0], None),
        (&names[..1], None),
        (&names[..], Some(PartState::NotInstalled)),
    ] {
        for name in present {
            std::fs::write(libraries.join(name), "").unwrap();
        }
        let mut brain = crate::test_support::brain(&scratch, "");
        brain.attach_voice(
            models.clone(),
            &[],
            (
                absent(),
                start_replies(tokio::runtime::Handle::current()),
                absent(),
                start_supertonic(&exe, &jobs),
            ),
            Arc::new(voice::download::Online(models.clone())),
        );
        assert_eq!(brain.attached_voice().multilingual, offered, "{present:?}");
        brain.close().await;
    }
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn missing_speech_worker_leaves_the_windows_reply_owners_running() {
    use kumochi_protocol::message::{ErrorKey, PartState};
    use kumochi_protocol::voice::VoicePart;

    let scratch = crate::test_support::Scratch::trusted("voice-missing-worker");
    let models = scratch.dir().join("models");
    drop(super::create_model_dir(&models.join(VoicePart::SpokenRepliesGpu.dir())).unwrap());
    let mut brain = crate::test_support::brain(&scratch, "");
    assert!(!brain.gpu_container_unowned(&models));
    let exe = scratch.dir().join("missing.exe");
    let jobs = Arc::new(Job::new().unwrap());
    start_voice(&mut brain, models, &[], &exe, &jobs);
    let view = brain.attached_voice();
    assert_eq!(
        view.speech_input,
        PartState::Failed {
            key: ErrorKey::VoiceUnavailable,
            installed: false
        }
    );
    assert_eq!(view.spoken_replies, PartState::NotInstalled);
    assert_eq!(
        view.multilingual,
        cfg!(feature = "windows-speech").then_some(PartState::NotInstalled)
    );
    if cfg!(target_arch = "x86_64") {
        let gpu = view
            .gpu
            .expect("the card folder is found even without enough memory");
        assert!(gpu.files);
        assert_eq!(gpu.setup, voice::gpu::fits(super::installed_memory()));
    } else {
        assert_eq!(view.gpu, None);
    }
    brain.close().await;
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn the_running_mode_decides_the_claude_setting_and_the_helpers() {
    use kumochi_protocol::message::ThreadId;
    use std::io::ErrorKind;

    let scratch = crate::test_support::Scratch::new("native-worker-mode");
    let config = Config::load(Some(scratch.dir().to_owned()), ThreadId(1));
    assert!(matches!(
        claude_setting(&config, Mode::Detached),
        ClaudeSetting::Enabled
    ));
    assert!(matches!(
        claude_setting(&config, Mode::ParentBound),
        ClaudeSetting::Disabled
    ));
    let mut brain = crate::test_support::brain(&scratch, "");
    let result = prepare(&mut brain, ClaudeSetting::Enabled, Mode::ParentBound);
    let silent = brain.expect_speech().is_some();
    brain.close().await;
    assert!(
        matches!(result, Err(BrainError::Helpers(error)) if error.kind() == ErrorKind::Unsupported),
        "a mode without containment refuses"
    );
    assert!(silent, "and attaches no voice, spoken replies included");
}
