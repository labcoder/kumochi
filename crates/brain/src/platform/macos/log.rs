//! The parent-bound brain's file log, in `logs` under the product folder custody holds, reached
//! through custody's held chain and never by its pathname.

use kumochi_logging::platform::Logger;
use kumochi_protocol::constants::{BRAIN_EXE, BRAIN_LOG, DATA_DIR, EDITION};
use tracing::Level;

use super::instance::InstanceLock;
use crate::BrainError;
use crate::platform::LogInstall;

/// Makes or admits `logs` through `lock`'s held chain, on this thread, and returns the logger's
/// blocking start: it installs the process's logger there and writes the first line.
///
/// # Errors
/// `Logging` when `logs` is refused, a product folder moved from the chain included; the start
/// fails with `Logging` too.
pub(crate) fn brain_log(
    lock: &InstanceLock,
    live_budget: Option<u32>,
) -> Result<LogInstall, BrainError> {
    let storage = lock.open_logs().map_err(|_| BrainError::Logging)?;
    Ok(Box::new(move || {
        let filter = crate::logging::filter(Level::TRACE);
        let logger =
            Logger::install(storage, BRAIN_LOG, filter).map_err(|_| BrainError::Logging)?;
        // The executable's target, as the Windows brain writes this line from `main.rs`.
        tracing::info!(
            target: BRAIN_EXE,
            build = kumochi_protocol::BUILD_ID,
            identity = DATA_DIR,
            edition = EDITION,
            live_budget,
            "brain started"
        );
        let started: Box<dyn Send> = Box::new(logger);
        Ok(started)
    }))
}
