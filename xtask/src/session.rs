//! Owned product processes: finding them, waiting for them and ending them without force.
#![expect(
    clippy::print_stdout,
    reason = "session output contains only counters and pass checks"
)]

use std::process::Child;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};

use crate::platform;

mod tree;
pub(crate) use tree::{ROLES, Startup, product_tree, unchanged};

pub(crate) fn stop_product(
    shell: &mut Child,
    helpers: Vec<(&str, platform::Process, u32)>,
    end: Instant,
) -> Result<()> {
    let mut cleanup = vec![wait_child(shell, end)];
    for (role, process, expected) in helpers {
        cleanup.push((|| {
            loop {
                if let Some(code) = process.exit_code()? {
                    println!("owned {role} pid {} exit={code}", process.pid);
                    ensure!(
                        code == expected,
                        "owned helper exit code differs from graceful cleanup expectation"
                    );
                    return Ok(());
                }
                ensure!(
                    Instant::now() < end,
                    "owned helper cleanup deadline exceeded; no force kill"
                );
                sleep(Duration::from_millis(10));
            }
        })());
    }
    combine(cleanup)
}

/// Waits up to 3 s for the brain and every worker of the launch `shell_pid` started, and holds
/// each with the exit code a graceful quit gives it.
pub(crate) fn owned_helpers(shell_pid: u32) -> Result<Vec<(&'static str, platform::Process, u32)>> {
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        match product_tree(shell_pid, &platform::processes()?, platform::helper_role)? {
            Startup::Complete(tree) => {
                return tree[1..]
                    .iter()
                    .zip(&ROLES[1..])
                    .map(|(&(role, pid), &(_, code))| {
                        Ok((role, platform::Process::open(pid)?, code))
                    })
                    .collect();
            }
            Startup::Missing(role) => ensure!(
                Instant::now() < until,
                "the launch's {role} didn't start within 3s"
            ),
        }
        sleep(Duration::from_millis(10));
    }
}

fn wait_child(child: &mut Child, end: Instant) -> Result<()> {
    loop {
        if let Some(status) = child.try_wait()? {
            println!("owned pid {} exit={status}", child.id());
            ensure!(
                status.success(),
                "owned session process exited unsuccessfully"
            );
            return Ok(());
        }
        ensure!(
            Instant::now() < end,
            "owned process cleanup deadline exceeded; no force kill; bounded child autoexit remains armed"
        );
        sleep(Duration::from_millis(10));
    }
}

pub(crate) fn combine(results: impl IntoIterator<Item = Result<()>>) -> Result<()> {
    let errors = results
        .into_iter()
        .filter_map(Result::err)
        .map(|error| format!("{error:#}"))
        .collect::<Vec<_>>();
    ensure!(errors.is_empty(), "{}", errors.join("; "));
    Ok(())
}
