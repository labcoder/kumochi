//! The Mac's sink: opaque admitted files, with no pathname reconstruction or descriptor escape.

use std::fmt;
use std::io;
use std::time::Duration;

use kumochi_storage::{AcquisitionError, AdmittedLog, ShellStorage};
use time::Date;
use tracing_subscriber::filter::Targets;

use crate::sink::owner::{Logging, StartError};
use crate::sink::{self, Error, Log, Retention, Store};

/// Daily files kept, the current one included.
const KEEP_FILES: usize = 7;

/// The installed process logger. Dropping it closes the file and joins its writer thread, so drop
/// it before any window exists or in off-UI cleanup, never on a UI thread.
#[must_use = "retain the logger until off-UI close completes"]
pub struct Logger {
    owner: Logging<AdmittedStore>,
}

impl Logger {
    /// Opens today's `<prefix>.<date>.log` in `storage`, then installs the logger as the
    /// process's subscriber and panic hook. `filter` drops targets on top of the build's level:
    /// DEBUG in debug builds, INFO in release.
    ///
    /// # Errors
    /// Fails when the first file can't be opened or admitted, the writer thread can't start, or a
    /// subscriber is already installed.
    pub fn install(
        storage: ShellStorage,
        prefix: &str,
        filter: Targets,
    ) -> Result<Self, StartError> {
        let owner =
            Logging::start(AdmittedStore::new(storage, prefix))?.publish(filter, |dispatch| {
                tracing::dispatcher::set_global_default(dispatch)
                    .map_err(|_| StartError::Subscriber)
            })?;
        let writer = owner.writer();
        let record = super::crash::Recorder::new(prefix);
        std::panic::set_hook(Box::new(move |info| {
            if let Some(record) = &record {
                writer.panic_with(info.location(), |log| {
                    record.write(info.location(), |role, bytes| {
                        log.save_panic(role, bytes).is_ok()
                    })
                });
            } else {
                writer.panic_at(info.location());
            }
        }));
        Ok(Self { owner })
    }

    /// At a new READY, revalidate the writer's storage and its named file. Earlier queued
    /// records stay on the previous descriptor; failed validation leaves no live file until
    /// a successful READY. Nothing reinstalls the subscriber.
    ///
    /// # Errors
    /// Refuses a stopped or unavailable writer, a timeout, or a refused log file. Call off the UI.
    pub fn reopen_removed(&self, wait: Duration) -> Result<(), Error> {
        self.owner.reopen_removed(wait)
    }
}

impl fmt::Debug for Logger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Logger").finish_non_exhaustive()
    }
}

pub(crate) struct AdmittedStore {
    storage: ShellStorage,
    prefix: String,
}

impl AdmittedStore {
    fn new(storage: ShellStorage, prefix: &str) -> Self {
        Self {
            storage,
            prefix: prefix.to_owned(),
        }
    }
}

impl Store for AdmittedStore {
    type Log = AdmittedLog;

    fn check_storage(&self) -> Result<(), Error> {
        self.storage.check().map_err(|_| Error::StorageRefused)
    }

    fn open(&mut self, day: Date) -> Result<AdmittedLog, Error> {
        self.storage
            .append_log(&sink::filename(&self.prefix, day)?)
            .map_err(classify)
    }

    fn retain(&mut self, current: &AdmittedLog) -> Result<Retention, Error> {
        self.storage
            .retain_logs(&self.prefix, KEEP_FILES, current)
            .map(|r| Retention {
                skipped: r.skipped,
                incomplete: r.incomplete,
            })
            .map_err(classify)
    }

    fn reopen_removed(&mut self, current: &AdmittedLog) -> Result<Option<AdmittedLog>, Error> {
        current.reopen_removed().map_err(classify)
    }
}

impl Log for AdmittedLog {
    fn append(&self, bytes: &[u8]) -> io::Result<()> {
        let mut log = self;
        io::Write::write_all(&mut log, bytes)
    }
    fn flush(&self) -> io::Result<()> {
        let mut log = self;
        io::Write::flush(&mut log)
    }
}

fn classify(error: AcquisitionError) -> Error {
    match error {
        AcquisitionError::Open(kind) => Error::Open(kind),
        AcquisitionError::Admission(_) => Error::SecurityRefused,
    }
}
