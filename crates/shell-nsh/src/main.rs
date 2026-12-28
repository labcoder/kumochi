//! `kumochi-nsh`, Kumochi's `NativeShell` shell, installed on Windows as `kumochi.exe`. It has no
//! console window. It holds the single-instance lock and log, links to its brain and follows the
//! link's state, showing the dock and its tray menu, until the link ends, a quit or its
//! `--quit-after-ms` deadline.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod drawing;
mod launch;
mod platform;
#[cfg(test)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the dock reads only the tokens it paints; the other tokens are checked as one theme"
    )
)]
mod ui;
mod words;

use std::process::ExitCode;
use std::time::Instant;

use kumochi_protocol::constants;

use crate::launch::Launch;
use crate::platform::backstop::{Backstop, Ending, GRACE, Limit, START_LIMIT};
use crate::platform::{Host as _, Os};

/// The exit code when the backstop ends the shell, as the `timeout` command's. Nothing else here
/// or in `run_app` exits with it, so it shows the backstop fired without a log write.
const OVERDUE: u8 = 124;

fn main() -> ExitCode {
    // Setup asks a staged shell whether it loads on this computer before it replaces the
    // installed one. Nothing else is done or touched.
    let check = std::ffi::OsString::from(constants::CHECK_ARG);
    if std::env::args_os().skip(1).eq([check]) {
        return ExitCode::from(constants::CHECK_OK);
    }
    let launch = Launch::parse(std::env::args_os().skip(1));
    // Windows' start takes the session lock; the Mac's takes it later, in the link's first touch.
    let (launch, held) = match Os::start(launch) {
        Ok(started) => started,
        Err(code) => return code,
    };
    // The deadline, from the start: the backstop fires at a fixed time past it, and the app waits
    // what's left of it when it mounts.
    let now = Instant::now();
    let deadline = launch.quit_after.map(|after| now + after);
    // NativeShell can keep running without the engine that runs the link, or wait on a message
    // box, and a log write can block: a hidden shell must never keep the session's lock forever,
    // so nothing comes between the start and arming.
    let limit = Limit::at_start(now, launch.quit_after);
    let armed = Backstop::arm(limit, GRACE, START_LIMIT, |ending| {
        // `run_app` ends a run that got its UI thread this way too: `std::process::exit` off it.
        std::process::exit(i32::from(match ending {
            Ending::Overdue => OVERDUE,
            Ending::Restart => constants::SHELL_EXIT_RESTART,
        }))
    });
    let Ok(backstop) = armed else {
        drop(held);
        tracing::error!("can't start the deadline backstop");
        return ExitCode::FAILURE;
    };
    tracing::info!(
        build = kumochi_protocol::BUILD_ID,
        identity = constants::DATA_DIR,
        edition = constants::EDITION,
        "shell started"
    );
    if constants::SCOPED_GATE {
        tracing::info!(mode = constants::SCOPED_GATE_MARKER, "launch mode");
    }
    // NativeShell usually ends the process itself, so what the start took is held until it does.
    let _held = held;
    platform::app::run(&launch, deadline, backstop)
}
