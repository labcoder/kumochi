//! The helpers gate (docs/development/processes.md, "The helpers lock"): the one owner that
//! retries the edition's helpers lock and, once it holds it, makes the helpers' job and runs each
//! registered start. It retries on its own thread, so nothing waits on it.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::platform::{HelpersJob as Job, LeafLaunch};

/// How often a gate whose lock was busy tries it again [guess]. A retry on a timer checks the
/// lock again; the lock stays the only evidence.
pub(crate) const GATE_RETRY: Duration = Duration::from_secs(2);

/// A feature's start for its supervisor, run with the helpers' job once the gate opens.
pub(crate) type Start = Box<dyn FnOnce(Arc<Job>) + Send>;

/// The helpers' job once the lock is held: `None` while another holder has it, or the job, which
/// fails when it can't start its reaper.
pub(crate) type Admit = Box<dyn FnMut() -> Option<io::Result<Job>> + Send>;

/// Tries the helpers lock in `file` each time it's called, until it holds it and makes the job,
/// which starts only `image`.
pub(crate) fn admitting(
    file: std::fs::File,
    image: std::path::PathBuf,
    launch: LeafLaunch,
) -> Admit {
    let mut file = Some(file);
    Box::new(
        move || match crate::platform::admit_helpers(file.take()?, image.clone(), launch) {
            Ok(job) => Some(job),
            Err(busy) => {
                file = Some(busy);
                None
            }
        },
    )
}

/// Owns the helpers lock's retries until teardown, then the job it made.
pub(crate) struct HelpersGate(Arc<Shared>);

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

#[derive(Default)]
struct State {
    stopped: bool,
    job: Option<Arc<Job>>,
    /// Starts not yet claimed. The gate claims one at a time under this state, so a stop either
    /// drops a start unrun or finds it already claimed.
    starts: VecDeque<Start>,
}

impl HelpersGate {
    /// Tries `admit` at once on the gate's own thread, then every `retry` while it says busy,
    /// until [`HelpersGate::stop`]. A job that fails to start shuts the gate for this start. The
    /// thread runs inside the Tokio runtime the gate is opened in, if any, so a start can spawn
    /// its supervisor's tasks there.
    ///
    /// # Errors
    /// Fails when the gate's thread can't start.
    pub(crate) fn open(mut admit: Admit, retry: Duration) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
        });
        let gate = Arc::clone(&shared);
        let runtime = tokio::runtime::Handle::try_current().ok();
        std::thread::Builder::new()
            .name("helpers-gate".into())
            .spawn(move || {
                let _entered = runtime.as_ref().map(tokio::runtime::Handle::enter);
                gate.run(&mut admit, retry);
            })?;
        Ok(Self(shared))
    }

    /// Runs `start` with the job on the gate's thread: at once if the gate is open, when it
    /// opens if the lock is busy. Dropped unrun once teardown has begun or the job couldn't be made.
    #[cfg_attr(
        not(any(test, speech_leaf_fixture)),
        expect(
            dead_code,
            reason = "no leaf route opens until the speech worker's row"
        )
    )]
    pub(crate) fn when_open(&self, start: Start) {
        let mut state = lock(&self.0.state);
        if !state.stopped {
            state.starts.push_back(start);
            self.0.wake.notify_one();
        }
    }

    /// Teardown's start, which waits for no lock but the gate's own: the job, if the gate made
    /// one, refuses new workers, and no new start is claimed from now on. Those not yet claimed
    /// are dropped unrun on the gate's thread, not here. A start claimed before this may still be
    /// running; its job refuses it from here on, and any worker it started before is retired with
    /// the job, which comes back for that.
    pub(crate) fn stop(self) -> Option<Arc<Job>> {
        let mut state = lock(&self.0.state);
        state.stopped = true;
        let job = state.job.clone();
        if let Some(job) = &job {
            job.refuse();
        }
        drop(state);
        self.0.wake.notify_one();
        job
    }
}

impl Shared {
    fn run(&self, admit: &mut Admit, retry: Duration) {
        let mut said = false;
        let mut state = lock(&self.state);
        loop {
            if state.stopped {
                let unclaimed = std::mem::take(&mut state.starts);
                drop(state);
                drop(unclaimed);
                return;
            }
            let Some(job) = state.job.clone() else {
                drop(state);
                let admitted = admit();
                state = lock(&self.state);
                match admitted {
                    Some(Ok(job)) if !state.stopped => {
                        tracing::info!("the helpers' job started");
                        state.job = Some(Arc::new(job));
                    }
                    Some(Ok(_)) => {}
                    Some(Err(error)) => {
                        tracing::warn!(kind = ?error.kind(), "the helpers' job didn't start; helpers stay unavailable");
                        state.stopped = true;
                    }
                    None => {
                        if !std::mem::replace(&mut said, true) {
                            tracing::info!(
                                "the edition's helpers lock is held; helpers are unavailable"
                            );
                        }
                        if !state.stopped {
                            state = self
                                .wake
                                .wait_timeout(state, retry)
                                .unwrap_or_else(PoisonError::into_inner)
                                .0;
                        }
                    }
                }
                continue;
            };
            let Some(start) = state.starts.pop_front() else {
                state = self
                    .wake
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            drop(state);
            start(job);
            state = lock(&self.state);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
