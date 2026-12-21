//! The attachment sealing worker's start on Windows: `kumochid --seal-worker` in a job that ends
//! it with its last handle and caps what it commits, inside an `AppContainer` with no
//! capabilities, with only its stdin and stdout piped.

use std::io;
use std::path::Path;
use std::time::Duration;

use kumochi_process::{Container, Helper, Job};

use crate::platform::SealChild;

/// What the worker's job may commit in all.
// shortcut: a trial bound above the decoder's 160 MiB and the 25 MiB input, not a measured
// headroom; measure the largest admitted input on the reference machine before activation.
const WORKER_MEMORY: usize = 512 * 1024 * 1024;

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

/// The worker's job: it ends the worker with its last handle, runs one process and caps commits.
fn job() -> io::Result<Job> {
    Job::capped(1, WORKER_MEMORY)
}

/// Starts `exe` with `arg` in profile `container`, granted read and run on `exe` where its DACL
/// may change. A refused grant is logged and the start goes on: under Program Files every app
/// package may already read and run it, and a container that can't fails its own start.
pub(crate) fn start(exe: &Path, arg: &str, container: &str) -> io::Result<SealChild> {
    let container = Container::open(container)?;
    if let Err(error) = container.grant_file(exe) {
        tracing::warn!(kind = ?error.kind(), "the seal worker's executable wasn't granted");
    }
    let job = job()?;
    let (process, pipes) = Job::spawn_contained(exe, arg, &[&job], &container)?;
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
}
