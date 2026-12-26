//! The dormant Mac speech leaf. Its only profile is a private fixture under the helpers lock.

use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kumochi_protocol::constants::{DATA_DIR, ProductIdentity};
use kumochi_protocol::frame::FrameError;
use kumochi_protocol::message::Incarnation;
use kumochi_protocol::voice::{MODELS_DIR, VoicePart};
use kumochi_storage::{Seal, Untrusted, keep_sealed, open_sealed};
use rustix::fs::{Mode, OFlags, openat};
use tokio::sync::oneshot;

use super::leaf::{admit, channel};
use super::speech_package::Package;
use crate::ParentBoundError::{self, Incomplete, Refused, Unsupported};
use crate::platform::library::{PinError, check_pin};
use crate::platform::unix::process::LeafRole;
use crate::platform::{LeafLaunch, ModelFiles, admits_parent_bound};
use crate::shell_process::{ShellProcess, Verdict};
use crate::speech::{
    DEADLINES, Generation, NativeError, SpeechError, SpeechHandle, SpeechSupervisor,
};
use crate::startup::parent_bound::HELPER_TARGET;
use crate::startup::parent_bound::gate::{GATE_RETRY, HelpersGate, admitting};

/// Runs the headless fixture parent, not the normal parent-bound startup.
pub const CHECK_ARG: &str = "--speech-leaf-check";
/// Additional argument for the signed Parakeet round trip.
pub const DECODE_ARG: &str = "--decode";
const LOCK: &str = "speech-fixture.lock";
/// The admission socket the executable owns. The helpers lock stays on fd 4.
pub const CONTROL_FD: i32 = channel::ADMISSION_FD;
/// The empty control cannot stand in for a successful package check.
pub const RECEIPT: &str = if cfg!(feature = "speech-leaf-libraries") {
    "Loaded; Unloaded; reaped; start-to-admitted-us="
} else {
    "Unloaded; reaped; start-to-admitted-us="
};

/// The bounded exchange selected by the signed fixture's parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// One unload with no model.
    Unload,
    /// Two load, decode and unload cycles on the same leaf.
    Decode,
}

impl Check {
    /// No shorter exchange can stand in for a completed model check.
    #[must_use]
    pub const fn receipt(self) -> &'static str {
        match self {
            Self::Unload => RECEIPT,
            Self::Decode => "Decoded; Unloaded; reloaded; reaped; start-to-admitted-us=",
        }
    }
}

/// Serves the one-shot check or the signed model loop after admission.
///
/// # Errors
/// Framing or transport failure after admission. A refused admission exits without serving.
pub fn serve_leaf(socket: OwnedFd) -> Result<(), FrameError> {
    if !admits_parent_bound(ProductIdentity::ACTIVE) {
        return Err(FrameError::Io(io::ErrorKind::Unsupported.into()));
    }
    let seat = admit(LeafRole::Speech, socket);
    crate::speech::worker::fail_stop(|| {
        crate::speech::fixture::serve(
            &mut io::stdin().lock(),
            &mut crate::platform::raw_stdout()?,
            || {
                cfg!(feature = "speech-leaf-libraries")
                    .then(|| Package::authenticate(&seat)?.load())
                    .transpose()
            },
            || Models::at(&seat.speech_lock_path()?),
        )
    })
}

pub(crate) struct Models(PathBuf);

impl Models {
    fn at(lock: &Path) -> io::Result<Self> {
        let anchor = lock
            .parent()
            .filter(|_| lock.ends_with(LOCK))
            .ok_or(io::ErrorKind::PermissionDenied)?;
        check_scratch(anchor)?;
        Ok(Self(anchor.to_owned()))
    }

    pub(in crate::platform) fn open(
        &self,
        names: &[&str],
    ) -> Result<(PathBuf, ModelFiles), NativeError> {
        self.open_checked(names, |name, file| {
            let pin = VoicePart::SpeechInput
                .files()
                .find(|pin| pin.name == name)
                .ok_or(NativeError::Pin)?;
            check_pin(file, pin.bytes, pin.sha256, None).map_err(|error| match error {
                PinError::Mismatch => NativeError::Pin,
                PinError::Io => NativeError::Load,
            })
        })
    }

    fn open_checked(
        &self,
        names: &[&str],
        check: impl Fn(&str, &mut File) -> Result<(), NativeError>,
    ) -> Result<(PathBuf, ModelFiles), NativeError> {
        let anchor = &self.0;
        let models = anchor
            .join(DATA_DIR)
            .join(MODELS_DIR)
            .join(VoicePart::SpeechInput.dir());
        let mut held = ModelFiles::from_opened(
            names
                .iter()
                .map(|name| open_sealed(anchor, &models.join(name), Seal::ReadOnly)),
        )
        .map_err(|error| match error {
            Untrusted::Missing => NativeError::Missing,
            _ => NativeError::ModelPath,
        })?;
        for (name, file) in names.iter().zip(&mut held.files) {
            check(name, file)?;
        }
        for (name, file) in names.iter().zip(&held.files) {
            keep_sealed(anchor, file, &models.join(name), Seal::ReadOnly)
                .map_err(|_| NativeError::ModelPath)?;
        }
        Ok((models, held))
    }
}

/// Runs the selected check on this executable's admitted leaf and confirms retirement.
/// `scratch` must be a dedicated physical private folder on APFS. Its new lock file is left
/// for the driver to remove after exit. The duration includes spawn and admission through the
/// shared supervisor's return, not just the Security framework call.
///
/// # Errors
/// Unsupported edition, refusal before opening the gate, or incomplete exchange/settlement.
/// No diagnostic contains a path, PID or bootstrap record.
pub fn check(scratch: &Path, exchange: Check) -> Result<Duration, ParentBoundError> {
    let decode = exchange == Check::Decode;
    if !admits_parent_bound(ProductIdentity::ACTIVE)
        || (decode && !cfg!(feature = "speech-leaf-libraries"))
    {
        return Err(Unsupported);
    }
    let shell = ShellProcess::arm_parent().map_err(|_| Refused)?;
    let file = scratch_lock(scratch).map_err(|_| Refused)?;
    let image = std::env::current_exe().map_err(|_| Refused)?;
    let launch = claim(&shell)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|_| Refused)?
        .block_on(async {
            let gate = HelpersGate::open(admitting(file, image.clone(), launch), GATE_RETRY)
                .map_err(|_| Refused)?;
            let (send, started) = oneshot::channel();
            gate.when_open(Box::new(move |job| {
                let before = Instant::now();
                let speech = if decode {
                    SpeechSupervisor::start(image, job)
                } else {
                    SpeechSupervisor::start_once(image, job)
                };
                send.send(speech.map(|speech| (speech, before.elapsed())))
                    .ok();
            }));

            let exchange = async {
                let (speech, elapsed) = tokio::time::timeout(DEADLINES.unload, started)
                    .await
                    .map_err(|_| Incomplete)?
                    .map_err(|_| Incomplete)?
                    .map_err(|_| Incomplete)?;
                if decode {
                    round_trip(&speech).await.map_err(|_| Incomplete)?;
                } else {
                    speech
                        .unload_owned(Generation(0))
                        .await
                        .map_err(|_| Incomplete)?;
                }
                Ok(elapsed)
            };
            let mut loss = shell.loss();
            let result = tokio::select! {
                biased;
                _ = Verdict::lost(&mut loss) => Err(Incomplete),
                result = exchange => result,
            };
            let job = gate.stop().ok_or(Incomplete)?;
            let retired = job.retire_by(Instant::now() + HELPER_TARGET);
            let reaped = job.all_reaped();
            retired.and(reaped).map_err(|_| Incomplete)?;
            shell.fence().map_err(|_| Incomplete)?;
            result
        })
}

async fn round_trip(speech: &SpeechHandle) -> Result<(), SpeechError> {
    static SILENCE: [i16; 16_000] = [0; 16_000];
    for _ in 0..2 {
        let generation = speech.load(PathBuf::new(), PathBuf::new()).await?;
        if generation != Generation(0) {
            return Err(SpeechError::WorkerLost);
        }
        tokio::try_join!(
            speech.decode(16_000, &SILENCE),
            speech.decode(16_000, &SILENCE[..8000])
        )?;
        speech.unload_owned(generation).await?;
        if !matches!(
            speech.decode(16_000, &SILENCE).await,
            Err(SpeechError::NotLoaded)
        ) {
            return Err(SpeechError::WorkerLost);
        }
    }
    Ok(())
}

/// Negative control for the entry integration test: the Job gives the genuine executable its
/// inherited descriptors, but the running parent is the distinct entry test binary.
///
/// # Errors
/// The normal launch could not be set up, or the leaf did not challenge, refuse silently after
/// the matching grant, and reap with status 76.
#[cfg(feature = "test-support")]
pub fn check_foreign_parent(image: &Path, scratch: &Path) -> io::Result<()> {
    use std::io::Read as _;

    use crate::SPEECH_WORKER;
    use crate::platform::{Job, admit_helpers};

    if !admits_parent_bound(ProductIdentity::ACTIVE) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let shell = ShellProcess::arm_parent().map_err(io::Error::other)?;
    let launch = claim(&shell).map_err(|_| io::ErrorKind::PermissionDenied)?;
    let job = admit_helpers(scratch_lock(scratch)?, image.to_owned(), launch)
        .map_err(|_| io::ErrorKind::WouldBlock)??;
    let (mut helper, mut pipes) = Job::spawn_piped(image, SPEECH_WORKER, &[&job])?;
    let refused = helper.refuses_after_grant();
    job.refuse();
    if !helper.exits_within(HELPER_TARGET)? {
        job.retire_by(Instant::now() + HELPER_TARGET)?;
        return Err(io::ErrorKind::TimedOut.into());
    }
    job.all_reaped()?;
    if !refused? || helper.exit_code()? != 76 || pipes.stdout.read(&mut [0])? != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn claim(shell: &ShellProcess) -> Result<LeafLaunch, ParentBoundError> {
    let incarnation = Incarnation(getrandom::u64().map_err(|_| Refused)?);
    shell.fence().map_err(|_| Refused)?;
    let committed = shell.claim_commit().ok_or(Refused)?;
    Ok(LeafLaunch::committed(committed, incarnation))
}

fn check_scratch(scratch: &Path) -> io::Result<()> {
    if scratch.is_absolute() && kumochi_storage::apart_from_support(scratch) {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

fn scratch_lock(scratch: &Path) -> io::Result<File> {
    check_scratch(scratch)?;
    let anchor = scratch.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let chain = kumochi_storage::hold_private_chain(anchor, scratch)
        .map_err(|_| io::ErrorKind::PermissionDenied)?;
    let directory = chain.last().ok_or(io::ErrorKind::PermissionDenied)?;
    Ok(openat(
        directory,
        LOCK,
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?
    .into())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;
    use crate::platform::speech_wire::{SpeechReply, SpeechRequest};

    #[test]
    fn the_model_anchor_must_be_separate_from_application_support() {
        let support = kumochi_storage::application_support_dir().unwrap();
        assert!(Models::at(&support.join(LOCK)).is_err());
        assert!(Models::at(&support.parent().unwrap().join(LOCK)).is_err());
    }

    #[test]
    fn a_name_replaced_with_identical_bytes_during_the_last_hash_is_refused() {
        use sha2::{Digest as _, Sha256};

        let scratch = crate::scratch::dir("speech-name");
        let root = scratch.canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let models = Models::at(&root.join(LOCK)).unwrap();
        let dir = root
            .join(DATA_DIR)
            .join(MODELS_DIR)
            .join(VoicePart::SpeechInput.dir());
        kumochi_storage::create_private_dir(&root, &dir).unwrap();
        let names = ["encoder.int8.onnx", "tokens.txt"];
        let write = |name: &str| {
            let path = dir.join(name);
            fs::write(&path, b"abc").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        };
        for name in names {
            write(name);
        }
        let digest = crate::platform::library::hex(&Sha256::digest(b"abc"));
        let open = |replace| {
            models
                .open_checked(&names, |name, file| {
                    check_pin(file, 3, &digest, None).unwrap();
                    if replace && name == names[1] {
                        fs::remove_file(dir.join(names[0])).unwrap();
                        write(names[0]);
                    }
                    Ok(())
                })
                .map(drop)
        };
        assert_eq!(open(false), Ok(()));
        assert_eq!(open(true), Err(NativeError::ModelPath));
    }

    #[test]
    fn only_private_pinned_models_below_the_fixture_lock_can_reach_the_recognizer() {
        let scratch = crate::scratch::dir("speech-models");
        let root = scratch.canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(Models::at(&root.join("other.lock")).is_err());
        assert!(Models::at(Path::new(LOCK)).is_err());
        let models = Models::at(&root.join(LOCK)).unwrap();
        let dir = root
            .join(DATA_DIR)
            .join(MODELS_DIR)
            .join(VoicePart::SpeechInput.dir());
        kumochi_storage::create_private_dir(&root, &dir).unwrap();
        let check = || models.open(&["tokens.txt"]).map(drop);
        let path = dir.join("tokens.txt");
        assert_eq!(check(), Err(NativeError::Missing));
        fs::write(&path, b"not the model").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(check(), Err(NativeError::ModelPath));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        assert_eq!(check(), Err(NativeError::Pin));
        let alias = root.join("alias");
        fs::hard_link(&path, &alias).unwrap();
        assert_eq!(check(), Err(NativeError::ModelPath));
        fs::remove_file(&path).unwrap();
        symlink(&alias, &path).unwrap();
        assert_eq!(check(), Err(NativeError::ModelPath));
    }

    #[tokio::test]
    async fn the_receipt_requires_both_outstanding_decodes_and_two_unloads_on_the_original_leaf() {
        let (speech, mut requests) = SpeechHandle::detached();
        let play = async {
            for _ in 0..2 {
                let (load, answer) = requests.recv().await.unwrap();
                assert!(matches!(load, SpeechRequest::Load { natives, models } if
                    natives.as_os_str().is_empty() && models.as_os_str().is_empty()));
                answer
                    .send(Ok((SpeechReply::Loaded, Generation(0))))
                    .unwrap();
                let (a, first) = requests.recv().await.unwrap();
                let (b, second) = requests.recv().await.unwrap();
                for request in [a, b] {
                    assert!(
                        matches!(request, SpeechRequest::Decode { rate: 16_000, pcm }
                        if matches!(pcm.len(), 16_000 | 32_000) && pcm.iter().all(|v| *v == 0))
                    );
                }
                for reply in [second, first] {
                    reply
                        .send(Ok((SpeechReply::Text(String::new()), Generation(0))))
                        .unwrap();
                }
                let (unload, answer) = requests.recv().await.unwrap();
                assert!(matches!(unload, SpeechRequest::Unload));
                answer
                    .send(Ok((SpeechReply::Unloaded, Generation(0))))
                    .unwrap();
                let (probe, answer) = requests.recv().await.unwrap();
                assert!(matches!(probe, SpeechRequest::Decode { .. }));
                answer
                    .send(Ok((SpeechReply::NotLoaded, Generation(0))))
                    .unwrap();
            }
        };
        let (result, ()) = tokio::time::timeout(DEADLINES.unload, async {
            tokio::join!(round_trip(&speech), play)
        })
        .await
        .unwrap();
        assert_eq!(result, Ok(()));
    }

    #[tokio::test]
    async fn a_replacement_does_not_count_as_a_reload() {
        let replacement = Generation(1);
        let (speech, mut requests) = SpeechHandle::detached_at(replacement);
        let play = async {
            let (load, answer) = requests.recv().await.unwrap();
            assert!(matches!(load, SpeechRequest::Load { .. }));
            answer.send(Ok((SpeechReply::Loaded, replacement))).unwrap();
            requests.recv().await
        };
        let result = tokio::time::timeout(DEADLINES.unload, async {
            tokio::select! {
                result = round_trip(&speech) => result,
                _ = play => panic!("a replacement received a decode"),
            }
        })
        .await
        .unwrap();
        assert_eq!(result, Err(SpeechError::WorkerLost));
    }
}
