//! The shell's logger in its lock's admitted storage.

use crate::instance::FirstTouchError;
use crate::instance::InstanceLock;
use crate::link::ReadyAccess;
use crate::platform::connect::HANDSHAKE_TIMEOUT;
use kumochi_logging::{Error, platform::Logger};
use kumochi_protocol::constants;
use tracing_subscriber::filter::{LevelFilter, Targets};

/// Startup admission: the logger and the lock whose storage it writes to.
/// Field order is drop order, so the logger closes and joins before the lock is released.
pub struct Admitted {
    logging: Option<Logger>,
    instance: InstanceLock,
}

impl AsRef<InstanceLock> for Admitted {
    fn as_ref(&self) -> &InstanceLock {
        &self.instance
    }
}

impl Admitted {
    /// Starts and installs the shell logger in the lock's admitted storage, or hands the lock
    /// back when it can't, so a refusal still holds it.
    ///
    /// # Errors
    /// Hands the lock back when the log can't start in its storage.
    pub fn start(instance: InstanceLock) -> Result<Self, InstanceLock> {
        let logging = match logger(&instance) {
            Ok(logging) => Some(logging),
            Err(()) if instance.storage().is_none() && instance.plain_logs_leaf() => None,
            Err(()) => return Err(instance),
        };
        Ok(Self { logging, instance })
    }

    #[must_use]
    pub fn access(&self) -> ReadyAccess {
        if self.logging.is_some() {
            ReadyAccess::Ordinary
        } else {
            ReadyAccess::MaintenanceOnly
        }
    }

    /// Rechecks the held lock and the current log after maintenance may have removed its name.
    /// # Errors
    /// An untrusted chain or a logging fault other than the same kind of plain `logs` leaf.
    pub fn retry_ready(&mut self) -> Result<ReadyAccess, FirstTouchError> {
        if let Some(logging) = &self.logging {
            logging.reopen_removed(HANDSHAKE_TIMEOUT).map_err(|error| {
                if error == Error::StorageRefused {
                    FirstTouchError::Refused
                } else {
                    FirstTouchError::Log
                }
            })?;
        } else {
            self.instance.check()?;
            self.instance.retry_log_storage();
            match logger(&self.instance) {
                Ok(logging) => self.logging = Some(logging),
                Err(()) if self.instance.storage().is_none() && self.instance.plain_logs_leaf() => {
                }
                Err(()) => return Err(FirstTouchError::Log),
            }
        }
        Ok(self.access())
    }
}

fn logger(instance: &InstanceLock) -> Result<Logger, ()> {
    let storage = instance.storage().cloned().ok_or(())?;
    let filter = Targets::new().with_default(LevelFilter::TRACE);
    Logger::install(storage, constants::SHELL_LOG, filter).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt as _;
    use std::path::Path;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use crate::instance::{FirstTouchError, InstanceLock};
    use crate::link::ReadyAccess;
    use kumochi_protocol::constants;

    use super::Admitted;

    const SENTINEL: &[u8] = b"planted-path-sentinel";

    #[test]
    #[ignore = "sets the process's global subscriber; with a private STORAGE_ADMISSION_FIXTURE_PARENT, run cargo test -p kumochi-shell-core --lib a_held_shell_reopens_its_erased_log_at_ready -- --ignored"]
    fn a_held_shell_reopens_its_erased_log_at_ready() {
        let parent = std::env::var_os("STORAGE_ADMISSION_FIXTURE_PARENT").expect("fixture parent");
        let support = Path::new(&parent).join(format!("reopen-log-{}", std::process::id()));
        let product = support.join(constants::DATA_DIR);
        for folder in [&support, &product] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(folder)
                .expect("exclusive fixture folder");
        }
        let lock = InstanceLock::try_acquire_existing(&support).expect("first touch");
        let test_panic = std::panic::take_hook();
        let mut admitted = Admitted::start(lock).expect("original shell logger");
        std::panic::set_hook(test_panic);
        let mut logs = fs::read_dir(product.join(constants::LOGS_DIR)).expect("named logs");
        let log = logs.next().expect("one log").expect("the log name").path();
        assert!(logs.next().is_none());
        drop(logs);
        tracing::info!("before the erase");
        assert!(wait_for_line(&log, "before the erase").is_some());
        fs::remove_file(&log).expect("maintenance unlinks the open log");
        let ready = admitted.retry_ready();
        tracing::info!("after the erase");
        let recovered = wait_for_line(&log, "after the erase");
        let moved = product.join("moved.log");
        fs::rename(&log, &moved).expect("move the open log out of logs");
        let moved_ready = admitted.retry_ready();
        tracing::info!("after the move");
        let after_move = wait_for_line(&log, "after the move");

        let logs = product.join(constants::LOGS_DIR);
        let moved_logs = product.join("moved-logs");
        fs::rename(&logs, &moved_logs).expect("move the admitted logs folder");
        let refused_ready = admitted.retry_ready();
        tracing::info!("after the refused READY");
        let retired = product.join("retired.log");
        fs::rename(
            moved_logs.join(log.file_name().expect("named log")),
            &retired,
        )
        .expect("leave no daily log in the recovered folder");
        fs::rename(&moved_logs, &logs).expect("restore the admitted folder");
        let restored_ready = admitted.retry_ready();
        tracing::info!("after storage recovered");
        let restored = wait_for_line(&log, "after storage recovered");

        drop(admitted);
        let moved_log = fs::read_to_string(moved).expect("read the moved log");
        let retired_log = fs::read_to_string(retired).expect("read the retired log");
        fs::remove_dir_all(&support).expect("remove the owned fixture");

        assert_eq!(ready, Ok(ReadyAccess::Ordinary));
        let recovered = recovered.expect("the new record reaches a named log");
        assert!(!recovered.contains("before the erase"));
        assert_eq!(moved_ready, Ok(ReadyAccess::Ordinary));
        assert!(
            after_move.is_some(),
            "new records reach the named log after a move"
        );
        assert_eq!(
            moved_log, recovered,
            "the moved log receives no more records"
        );
        assert_eq!(refused_ready, Err(FirstTouchError::Refused));
        assert_eq!(restored_ready, Ok(ReadyAccess::Ordinary));
        assert!(restored.is_some(), "recovery admits a newly named log");
        assert_eq!(
            retired_log,
            after_move.expect("the last admitted record"),
            "a READY refusal leaves no later record in the retired log"
        );
    }

    fn wait_for_line(log: &Path, line: &str) -> Option<String> {
        let by = Instant::now() + Duration::from_secs(2);
        loop {
            if let Ok(text) = fs::read_to_string(log)
                && text.contains(line)
            {
                return Some(text);
            }
            if Instant::now() >= by {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "sets the process's global subscriber and needs a private APFS fixture parent (P): \
                STORAGE_ADMISSION_FIXTURE_PARENT=\"${P:?}\" cargo test --locked --offline \
                -p kumochi-shell-core --lib -- --ignored --test-threads=1 \
                a_logger_that_fails_after_its_file_opens_hands_the_held_lock_back"]
    fn a_logger_that_fails_after_its_file_opens_hands_the_held_lock_back() {
        let parent = std::env::var_os("STORAGE_ADMISSION_FIXTURE_PARENT")
            .expect("an explicitly commissioned fixture parent");
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("after the epoch")
            .as_nanos();
        let support = Path::new(&parent).join(format!(
            "first-touch-planted-path-sentinel-{}-{nanos}",
            std::process::id()
        ));
        let product = support.join(constants::DATA_DIR);
        for folder in [&support, &product] {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(folder)
                .expect("exclusive fixture folder");
        }
        // A subscriber is already global, so installing fails after the log file opened.
        tracing::subscriber::set_global_default(tracing::subscriber::NoSubscriber::default())
            .expect("the fixture's subscriber is the process's first");

        let lock = InstanceLock::try_acquire_existing(&support).expect("first touch");
        let refused = Admitted::start(lock);
        let held = InstanceLock::try_acquire_existing(&support).map(drop);
        drop(refused.err().expect("the logger couldn't install"));
        let released = InstanceLock::try_acquire_existing(&support).map(drop);

        let logs = product.join("logs");
        let mut names = Vec::new();
        let mut written = Vec::new();
        for entry in std::fs::read_dir(&logs).expect("list the fixture logs") {
            let path = entry.expect("a fixture log").path();
            names.push(
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned()),
            );
            written.push(std::fs::read(&path).expect("read a fixture log"));
            std::fs::remove_file(&path).expect("remove a fixture log");
        }
        std::fs::remove_dir(&logs).expect("remove the fixture logs folder");
        std::fs::remove_file(product.join(format!("{}.lock", constants::SHELL_LOCK)))
            .expect("remove the fixture lock");
        std::fs::remove_dir(&product).expect("remove the fixture product folder");
        std::fs::remove_dir(&support).expect("remove the fixture anchor");

        assert_eq!(
            held,
            Err(FirstTouchError::Busy),
            "the refused logger handed back the held lock"
        );
        assert_eq!(
            released,
            Ok(()),
            "dropping the handed-back lock releases it"
        );
        let prefix = format!("{}.", constants::SHELL_LOG);
        let day = |name: &String| {
            name.strip_prefix(&prefix)
                .and_then(|rest| rest.strip_suffix(".log"))
                .map(str::len)
        };
        assert!(
            matches!(names.as_slice(), [Some(name)] if day(name) == Some("YYYY-MM-DD".len())),
            "the logger opened its one log before refusing: {names:?}"
        );
        assert!(
            written
                .iter()
                .all(|log| !log.windows(SENTINEL.len()).any(|bytes| bytes == SENTINEL)),
            "no log names the support path"
        );
    }
}
