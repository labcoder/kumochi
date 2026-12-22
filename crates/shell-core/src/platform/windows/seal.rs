//! The attachment sealing worker's start on Windows: `kumochid --seal-worker` in a job that ends
//! it with its last handle and caps what it commits, inside an `AppContainer` with no
//! capabilities, with only its stdin and stdout piped.

use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kumochi_process::{Container, Helper, Job};

use crate::platform::SealChild;

/// What the worker's job may commit in all.
// shortcut: a trial bound above the decoder's 160 MiB and the 25 MiB input, not a measured
// headroom; measure the largest admitted input on the reference machine before activation.
const WORKER_MEMORY: usize = 512 * 1024 * 1024;
/// The profiles this process has granted the worker's executable to. Each grant rewrites the
/// file's DACL, so it's made once per profile, and never two at once in this process.
// shortcut: the brain grants the same file to the voice profile from its own process, unlocked
// against this, and an updated `kumochid.exe` loses its grants; both show as a failed start,
// which `STALE` repairs on the next try.
static GRANTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Set when a worker fails to start, whatever the state of its seal: the next grant forgets every
/// recorded one and grants again. An atomic, so recording it never waits.
static STALE: AtomicBool = AtomicBool::new(false);

/// The worker's job and process. Dropping it closes the job, which ends anything still in it.
#[derive(Debug)]
pub(crate) struct Ender {
    job: Job,
    process: Helper,
}

impl Ender {
    /// Ends the worker now; a failure leaves it to the job's close.
    pub(crate) fn end(&self) {
        if let Err(error) = self.job.terminate() {
            tracing::warn!(kind = ?error.kind(), "couldn't end the seal worker");
        }
    }

    /// Whether the worker's process exited within `wait`.
    pub(crate) fn ended_within(&self, wait: Duration) -> bool {
        self.process.exits_within(wait).unwrap_or(false)
    }
}

/// How a profile is granted read and run on a file.
type Grant<'a> = &'a dyn Fn(&Container, &Path) -> io::Result<()>;

/// Grants `container`, the profile `name`, read and run on `exe` through `grant`, unless this
/// process already has since its last failed start, waiting for another grant only while
/// `remaining` gives time left. A refused grant is logged.
///
/// # Errors
/// `Interrupted` once `remaining` gives none.
fn grant_once(
    container: &Container,
    name: &str,
    exe: &Path,
    remaining: &dyn Fn() -> Option<Duration>,
    grant: Grant<'_>,
) -> io::Result<()> {
    let mut granted = kumochi_process::lock_until(&GRANTED, remaining)?;
    if STALE.swap(false, Ordering::AcqRel) {
        granted.clear();
    }
    if granted.iter().any(|done| done == name) {
        return Ok(());
    }
    match grant(container, exe) {
        Ok(()) => granted.push(name.to_owned()),
        Err(error) => {
            tracing::warn!(kind = ?error.kind(), "the seal worker's executable wasn't granted");
        }
    }
    Ok(())
}

/// The worker's job: it ends the worker with its last handle, runs one process and caps commits.
fn job() -> io::Result<Job> {
    Job::capped(1, WORKER_MEMORY)
}

/// Starts `exe` with `arg` in profile `name`, granted read and run on `exe` where its DACL may
/// change, waiting for the profile, the grant and the spawn lock only while `remaining` gives time
/// left. A refused grant is logged and the start goes on: under Program Files every app package
/// may already read and run it, and a container that can't fails its own start, after which every
/// grant is made again.
pub(crate) fn start(
    exe: &Path,
    arg: &str,
    name: &str,
    remaining: &dyn Fn() -> Option<Duration>,
) -> io::Result<SealChild> {
    start_with(exe, arg, name, remaining, &Container::grant_file)
}

/// [`start`], granting through `grant`.
fn start_with(
    exe: &Path,
    arg: &str,
    name: &str,
    remaining: &dyn Fn() -> Option<Duration>,
    grant: Grant<'_>,
) -> io::Result<SealChild> {
    let container = Container::open_until(name, remaining)?;
    grant_once(&container, name, exe, remaining, grant)?;
    let job = job()?;
    let (process, pipes) = Job::spawn_contained_until(exe, arg, &[&job], &container, remaining)
        .inspect_err(|_| STALE.store(true, Ordering::Release))?;
    Ok(SealChild {
        stdin: pipes.stdin,
        stdout: pipes.stdout,
        end: Ender { job, process },
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_worker_job_caps_commits_at_512_mib() {
        let job = super::job().expect("the job");
        assert_eq!(
            job.memory_cap().expect("the query"),
            Some(512 * 1024 * 1024)
        );
    }

    /// A start that fails past its deadline, after its grant, leaves the next start to grant
    /// again. Mutation: a failed start leaves the grant recorded.
    #[test]
    fn a_start_that_failed_past_its_deadline_is_granted_again_next_time() {
        use std::path::Path;
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::Duration;

        use kumochi_process::Container;

        let name = format!("KumochiTest.{}.regrant", std::process::id());
        let grants = AtomicU32::new(0);
        let grant = |_: &Container, _: &Path| {
            grants.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
        for attempt in 1..=2 {
            // Time for the profile and this attempt's grant, and none left once it's made.
            let remaining =
                || (grants.load(Ordering::SeqCst) < attempt).then_some(Duration::from_secs(5));
            let started = super::start_with(
                Path::new("no such worker"),
                "--x",
                &name,
                &remaining,
                &grant,
            );
            assert_eq!(
                started.map(drop).map_err(|error| error.kind()),
                Err(std::io::ErrorKind::Interrupted)
            );
            assert_eq!(grants.load(Ordering::SeqCst), attempt);
        }
        Container::delete(&name).expect("the test's profile is deleted");
    }
}
