//! The dormant Mac speech leaf, with no runtime, profile or native speech code.

use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::time::{Duration, Instant};

use kumochi_protocol::constants::ProductIdentity;
use kumochi_protocol::frame::FrameError;
use kumochi_protocol::message::Incarnation;
use rustix::fs::{Mode, OFlags, openat};
use tokio::sync::oneshot;

use super::leaf::{admit, channel};
use crate::platform::unix::process::LeafRole;
use crate::platform::{LeafLaunch, admits_parent_bound};
use crate::shell_process::{ShellProcess, Verdict};
use crate::speech::{DEADLINES, Generation, SpeechSupervisor};
use crate::startup::parent_bound::HELPER_TARGET;
use crate::startup::parent_bound::gate::{GATE_RETRY, HelpersGate, admitting};

const UNAVAILABLE: u8 = 69;
const INCOMPLETE: u8 = 70;
const REFUSED: u8 = 76;

/// Runs the headless fixture parent, not the normal parent-bound startup.
pub const CHECK_ARG: &str = "--speech-leaf-check";
/// The admission socket the executable owns. The helpers lock stays on fd 4.
pub const CONTROL_FD: i32 = channel::ADMISSION_FD;

/// Serves one empty unload, but only after the Darwin admission has yielded a seat.
///
/// # Errors
/// Framing or transport failure after admission. A refused admission exits without serving.
pub fn serve_leaf(socket: OwnedFd) -> Result<(), FrameError> {
    if !admits_parent_bound(ProductIdentity::ACTIVE) {
        return Err(FrameError::Io(io::ErrorKind::Unsupported.into()));
    }
    let _seat = admit(LeafRole::Speech, socket);
    crate::speech::fixture::serve(&mut io::stdin().lock(), &mut io::stdout().lock())
}

/// Runs one no-model request on this executable's admitted leaf and confirms retirement.
/// `scratch` must be a dedicated physical private folder on APFS. Its new lock file is left
/// for the driver to remove after exit. The duration includes spawn and admission through the
/// shared supervisor's return, not just the Security framework call.
///
/// # Errors
/// Exit status: unsupported edition (69), refusal before opening the gate (76), or failed
/// exchange/settlement (70). No diagnostic contains a path, PID or bootstrap record.
pub fn check(scratch: &Path) -> Result<Duration, u8> {
    if !admits_parent_bound(ProductIdentity::ACTIVE) {
        return Err(UNAVAILABLE);
    }
    let shell = ShellProcess::arm_parent().map_err(|_| REFUSED)?;
    let file = scratch_lock(scratch).map_err(|_| REFUSED)?;
    let image = std::env::current_exe().map_err(|_| REFUSED)?;
    let launch = claim(&shell)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|_| REFUSED)?
        .block_on(async {
            let gate = HelpersGate::open(admitting(file, image.clone(), launch), GATE_RETRY)
                .map_err(|_| REFUSED)?;
            let (send, started) = oneshot::channel();
            gate.when_open(Box::new(move |job| {
                let before = Instant::now();
                let speech = SpeechSupervisor::start(image, job);
                send.send(speech.map(|speech| (speech, before.elapsed())))
                    .ok();
            }));

            let exchange = async {
                let (speech, elapsed) = tokio::time::timeout(DEADLINES.unload, started)
                    .await
                    .map_err(|_| INCOMPLETE)?
                    .map_err(|_| INCOMPLETE)?
                    .map_err(|_| INCOMPLETE)?;
                if speech.unload_generation().await.map_err(|_| INCOMPLETE)? != Generation(0) {
                    return Err(INCOMPLETE);
                }
                Ok(elapsed)
            };
            let mut loss = shell.loss();
            let result = tokio::select! {
                biased;
                _ = Verdict::lost(&mut loss) => Err(INCOMPLETE),
                result = exchange => result,
            };
            let job = gate.stop().ok_or(INCOMPLETE)?;
            let retired = job.retire_by(Instant::now() + HELPER_TARGET);
            let reaped = job.all_reaped();
            retired.and(reaped).map_err(|_| INCOMPLETE)?;
            shell.fence().map_err(|_| INCOMPLETE)?;
            result
        })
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
    if !refused? || helper.exit_code()? != u32::from(REFUSED) || pipes.stdout.read(&mut [0])? != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn claim(shell: &ShellProcess) -> Result<LeafLaunch, u8> {
    let incarnation = Incarnation(getrandom::u64().map_err(|_| REFUSED)?);
    shell.fence().map_err(|_| REFUSED)?;
    let committed = shell.claim_commit().ok_or(REFUSED)?;
    Ok(LeafLaunch::committed(committed, incarnation))
}

fn scratch_lock(scratch: &Path) -> io::Result<File> {
    let anchor = scratch.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let chain = kumochi_storage::hold_private_chain(anchor, scratch)
        .map_err(|_| io::ErrorKind::PermissionDenied)?;
    let directory = chain.last().ok_or(io::ErrorKind::PermissionDenied)?;
    Ok(openat(
        directory,
        "speech-fixture.lock",
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?
    .into())
}
