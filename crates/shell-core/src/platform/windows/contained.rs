//! A contained worker's start on Windows: the brain's executable in a job that ends it with its
//! last handle and caps what it commits, inside an `AppContainer` with no capabilities, with only
//! its stdin and stdout piped.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use kumochi_process::{Container, Helper, Job};

use crate::platform::{ContainedChild, ContainedWorker};

/// The profiles this process has granted the worker's executable to. Each grant rewrites the
/// file's DACL, so it's made once per profile, and never two at once in this process.
// shortcut: the brain grants the same file to the voice profile from its own process, unlocked
// against this, and an updated `kumochid.exe` loses its grants; both show as a failed start,
// which `STALE` repairs on the next try.
static GRANTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Set when a worker fails to start, whatever the state of its call: the next grant forgets every
/// recorded one and grants again. An atomic, so recording it never waits.
static STALE: AtomicBool = AtomicBool::new(false);

/// The worker's job and process. Dropping it closes the job, which ends anything still in it.
#[derive(Debug)]
pub(crate) struct Ender {
    /// None once ending the job failed and its handle was closed instead.
    job: Mutex<Option<Job>>,
    process: Helper,
}

impl Ender {
    fn new(job: Job, process: Helper) -> Self {
        Self {
            job: Mutex::new(Some(job)),
            process,
        }
    }

    /// Ends the worker now. If its job can't be ended, or isn't empty 5 s later, the job's only
    /// handle closes here, so Windows ends it even while another thread waits on its pipes.
    // shortcut: a worker that survives that too keeps its caller's thread blocked on its pipes;
    // give the pipes cancellable reads if one is ever seen.
    pub(crate) fn end(&self) {
        let mut job = self.job.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(Err(error)) = job.as_ref().map(Job::terminate) {
            tracing::warn!(kind = ?error.kind(), "couldn't end the contained worker, so its job closes");
            *job = None;
        }
    }

    /// Whether the worker's process exited within `wait`.
    pub(crate) fn ended_within(&self, wait: Duration) -> bool {
        self.process.exits_within(wait).unwrap_or(false)
    }

    /// Whether the worker's process, which has exited, exited with success.
    pub(crate) fn succeeded(&self) -> bool {
        self.process.exit_code().is_ok_and(|code| code == 0)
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
            tracing::warn!(kind = ?error.kind(), "the contained worker's executable wasn't granted");
        }
    }
    Ok(())
}

/// The worker's job: it ends the worker with its last handle, runs one process and caps commits.
fn job(worker: &ContainedWorker<'_>) -> io::Result<Job> {
    Job::capped(1, worker.memory)
}

/// Starts `worker` in its profile, granted read and run on its executable where the DACL may
/// change, waiting for the profile, the grant and the spawn lock only while `remaining` gives time
/// left. A refused grant is logged and the start goes on: under Program Files every app package
/// may already read and run it, and a container that can't fails its own start, after which every
/// grant is made again.
pub(crate) fn start(
    worker: &ContainedWorker<'_>,
    remaining: &dyn Fn() -> Option<Duration>,
) -> io::Result<ContainedChild> {
    start_with(worker, remaining, &Container::grant_file)
}

/// [`start`], granting through `grant`.
fn start_with(
    worker: &ContainedWorker<'_>,
    remaining: &dyn Fn() -> Option<Duration>,
    grant: Grant<'_>,
) -> io::Result<ContainedChild> {
    let container = Container::open_until(worker.profile, remaining)?;
    grant_once(&container, worker.profile, worker.exe, remaining, grant)?;
    let job = job(worker)?;
    let (process, pipes) =
        Job::spawn_contained_until(worker.exe, worker.arg, &[&job], &container, remaining)
            .inspect_err(|_| STALE.store(true, Ordering::Release))?;
    Ok(ContainedChild {
        stdin: pipes.stdin,
        stdout: pipes.stdout,
        end: Ender::new(job, process),
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::platform::ContainedWorker;

    #[test]
    fn a_workers_job_caps_commits_at_its_own_memory() {
        for memory in [256 * 1024 * 1024, 512 * 1024 * 1024] {
            let job = super::job(&ContainedWorker {
                exe: Path::new("no such worker"),
                arg: "--x",
                profile: "KumochiTest.never-started",
                memory,
            })
            .expect("the job");
            assert_eq!(job.memory_cap().expect("the query"), Some(memory));
            assert!(job.denies_desktop().expect("the query"));
        }
    }

    const SILENT: &str = "platform::windows::contained::tests::a_silent_child";

    #[test]
    #[ignore = "only runs as the next test's child"]
    fn a_silent_child() {
        if std::env::args().any(|arg| arg == "silent-child") {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    }

    /// The caller reads a child that never writes, and the job refuses to be ended, so only
    /// closing its last handle ends the child and lets go of the pipes. The failed end still leaves
    /// the job refusing starts. Mutations: a failed end keeps the job; `Job::terminate` refuses
    /// starts only once Windows has ended the job.
    #[test]
    fn a_job_that_cant_be_ended_is_closed_under_a_blocked_reader() {
        use std::io::Read as _;
        use std::time::{Duration, Instant};

        use kumochi_process::Job;

        use crate::worker::{Cancel, Cut, Stop, converse};

        let job = Job::limited(4).expect("the job");
        let job = job.without_terminate().expect("the handle");
        let arg = format!("--exact {SILENT} --ignored --nocapture silent-child");
        let exe = std::env::current_exe().expect("test executable");
        let (process, pipes) = Job::spawn_piped(&exe, &arg, &[&job]).expect("the child starts");
        assert!(job.terminate().is_err(), "the job refuses");
        let later = Job::spawn_piped(&exe, &arg, &[&job]).expect_err("refused");
        assert_eq!(later.to_string(), "the job was shut down");
        let end = super::Ender::new(job, process);
        let started = Instant::now();
        let stop = Stop {
            deadline: started + Duration::from_millis(500),
            cancel: Cancel::new(),
        };
        let stopped = converse(
            pipes.stdin,
            pipes.stdout,
            &end,
            &stop,
            |_| Ok(()),
            |stdout| stdout.read_to_end(&mut Vec::new()),
        );
        assert_eq!(stopped, Err(Cut::Stopped));
        assert!(
            end.ended_within(Duration::from_secs(5)),
            "the child is gone"
        );
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    /// A start that fails past its deadline, after its grant, leaves the next start to grant
    /// again. Mutation: a failed start leaves the grant recorded.
    #[test]
    fn a_start_that_failed_past_its_deadline_is_granted_again_next_time() {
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
            let worker = ContainedWorker {
                exe: Path::new("no such worker"),
                arg: "--x",
                profile: &name,
                memory: 1024 * 1024,
            };
            let started = super::start_with(&worker, &remaining, &grant);
            assert_eq!(
                started.map(drop).map_err(|error| error.kind()),
                Err(std::io::ErrorKind::Interrupted)
            );
            assert_eq!(grants.load(Ordering::SeqCst), attempt);
        }
        Container::delete(&name).expect("the test's profile is deleted");
    }
}
