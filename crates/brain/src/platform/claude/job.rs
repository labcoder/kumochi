use std::io;
use std::sync::Arc;
use std::time::Duration;

use super::{Lock, StandardPipes, StartFailed};
use crate::platform::{Helper, Job, Launch, spawn_if};

pub(crate) struct Run {
    pub(crate) membership: Arc<Job>,
    child: Option<Helper>,
    _lock: Arc<Lock>,
}

impl Run {
    pub(crate) fn new(lock: Arc<Lock>) -> io::Result<Self> {
        Ok(Self {
            membership: Arc::new(Job::new()?),
            child: None,
            _lock: lock,
        })
    }

    pub(crate) fn start(
        &mut self,
        parent: &Job,
        launch: &Launch<'_>,
        remaining: &dyn Fn() -> Option<Duration>,
    ) -> Result<StandardPipes, StartFailed> {
        let launch = Launch {
            jobs: &[parent, &self.membership],
            ..*launch
        };
        let child = spawn_if(&launch, remaining).map_err(|_| StartFailed { needs_end: false })?;
        self.child = Some(child.process);
        Ok((child.stdin, child.stdout, child.stderr))
    }

    pub(crate) fn exits_within(&self, wait: Duration) -> io::Result<bool> {
        self.child
            .as_ref()
            .map_or(Ok(true), |child| child.exits_within(wait))
    }

    pub(crate) fn exit_code(&self) -> Option<u32> {
        self.child.as_ref()?.exit_code().ok()
    }

    pub(crate) fn end(
        &self,
        terminate: fn(&Job) -> io::Result<()>,
        grace: Duration,
    ) -> io::Result<()> {
        end_call(terminate, &self.membership, grace, |wait| {
            self.exits_within(wait)
        })
    }
}

/// An empty job runs nothing. The grace only lets the root close handles before folder deletion.
pub(crate) fn end_call(
    terminate: fn(&Job) -> io::Result<()>,
    job: &Job,
    grace: Duration,
    root_exits: impl FnOnce(Duration) -> io::Result<bool>,
) -> io::Result<()> {
    terminate(job)?;
    root_exits(grace).ok();
    Ok(())
}
