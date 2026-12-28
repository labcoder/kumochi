use std::convert::Infallible;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use super::{Lock, Membership, StandardPipes, StartFailed};
use crate::platform::{Job, Launch};

pub(crate) struct Run {
    pub(crate) membership: Arc<Membership>,
    never: Infallible,
}

impl Run {
    pub(crate) fn new(_: Arc<Lock>) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn sign_in(lock: Arc<Lock>) -> io::Result<Self> {
        Self::new(lock)
    }

    pub(crate) fn start(
        &mut self,
        _: &Job,
        _: &Launch<'_>,
        _: &dyn Fn() -> Option<Duration>,
    ) -> Result<StandardPipes, StartFailed> {
        match self.never {}
    }

    pub(crate) fn exits_within(&self, _: Duration) -> io::Result<bool> {
        match self.never {}
    }

    pub(crate) fn exit_code(&self) -> Option<u32> {
        match self.never {}
    }

    pub(crate) fn end(&self, _: fn(&Job) -> io::Result<()>, _: Duration) -> io::Result<()> {
        match self.never {}
    }
}
