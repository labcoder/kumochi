//! One bounded trace, started before the product it records.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::constants::{OBJECT_PREFIX, SHELL_EXE};

use crate::platform::{Process, gate_capture};

use super::present::{self, PresentRows};

/// When a trace ends on its own, if nothing stops it.
const LIMIT: Duration = Duration::from_secs(15);

pub(super) struct Capture {
    child: Option<Child>,
    target: Option<Process>,
    output: PathBuf,
    name: String,
    deadline: Instant,
}

impl Capture {
    /// Records every process with the shell's name: the product has no PID until it is launched
    /// and [`bind`](Self::bind) names it.
    pub(super) fn before_launch(output: &Path, guard: &impl Fn() -> Result<()>) -> Result<Self> {
        ensure!(
            !output.exists(),
            "refusing to overwrite capture {}",
            output.display()
        );
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let name = format!("{OBJECT_PREFIX}-gate-{}-{nonce}", std::process::id());
        ensure!(
            gate_capture::trace_stats(&name)?.is_none(),
            "unique trace name already exists"
        );
        let args = [
            "--process_name".into(),
            SHELL_EXE.to_owned(),
            "--session_name".into(),
            name.clone(),
            "--qpc_time".into(),
            "--v1_metrics".into(),
            "--no_track_input".into(),
            "--timed".into(),
            LIMIT.as_secs().to_string(),
            "--terminate_after_timed".into(),
            "--no_console_stats".into(),
        ];
        let stdout = File::create_new(output.with_extension("stdout.txt"))?;
        let stderr = File::create_new(output.with_extension("stderr.txt"))?;
        let mut command = gate_capture::presentmon_command()?;
        command
            .args(&args)
            .arg("--output_file")
            .arg(output)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr);
        let mut evidence = File::create_new(output.with_extension("command.txt"))?;
        std::io::Write::write_fmt(
            &mut evidence,
            format_args!(
                "start_unix_ns={nonce}\ncommand={command:?}\nfixed_backstop_s={}\n",
                LIMIT.as_secs()
            ),
        )?;
        guard()?;
        let started = Instant::now();
        let child = command
            .spawn()
            .context("starting bounded own-process PresentMon")?;
        let mut capture = Self {
            child: Some(child),
            target: None,
            output: output.to_owned(),
            name,
            deadline: started + LIMIT + Duration::from_secs(5),
        };
        let startup = capture.await_ready(guard);
        if let Err(error) = startup {
            let cleanup = capture.finish(guard);
            return Err(error.context(format!("trace cleanup: {:?}", cleanup.err())));
        }
        Ok(capture)
    }

    pub(super) fn bind(&mut self, pid: u32) -> Result<()> {
        ensure!(self.target.is_none(), "capture target was already bound");
        self.target = Some(Process::open(pid)?);
        Ok(())
    }

    fn await_ready(&mut self, guard: &impl Fn() -> Result<()>) -> Result<()> {
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            guard()?;
            ensure!(
                self.child
                    .as_mut()
                    .context("trace child missing")?
                    .try_wait()?
                    .is_none(),
                "PresentMon exited before readiness"
            );
            if let Some(stats) = gate_capture::trace_stats(&self.name)? {
                stats.validate()?;
                return Ok(());
            }
            ensure!(
                Instant::now() < end,
                "owned PresentMon ETW session did not become ready"
            );
            sleep(Duration::from_millis(10));
        }
    }

    pub(super) fn finish(&mut self, guard: impl Fn() -> Result<()>) -> Result<PresentRows> {
        let mut child = self.child.take().context("capture was already finished")?;
        let guarded = guard();
        let stopped =
            gate_capture::stop_trace(&self.name).and_then(gate_capture::TraceLoss::validate);
        let mut failures = Vec::new();
        if let Err(error) = guarded {
            failures.push(format!("guard: {error:#}"));
        }
        if let Err(error) = stopped {
            failures.push(format!("trace stop/loss: {error:#}"));
        }
        loop {
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    failures.push(format!("PresentMon exit: {status}"));
                }
                fs::write(
                    self.output.with_extension("exit.txt"),
                    format!(
                        "exit={status}\nstop_unix_ns={}\nfailures={failures:?}\n",
                        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
                    ),
                )?;
                break;
            }
            if failures.is_empty()
                && let Err(error) = guard()
            {
                failures.push(format!("guard: {error:#}"));
            }
            ensure!(
                Instant::now() < self.deadline,
                "bounded PresentMon failed to exit; PID{} left for its fixed timer; no force-kill",
                child.id()
            );
            sleep(Duration::from_millis(10));
        }
        let target = self
            .target
            .as_ref()
            .context("prelaunch trace never acquired its owned PID")?;
        ensure!(
            target.exit_code()?.is_none(),
            "stable capture PID exited before trace completed"
        );
        let rows = present::read(&self.output, target.pid);
        if let Err(error) = &rows {
            failures.push(format!("CSV: {error:#}"));
        }
        ensure!(failures.is_empty(), "{}", failures.join("; "));
        rows
    }
}

pub(super) fn guarded_wait(duration: Duration, guard: &impl Fn() -> Result<()>) -> Result<()> {
    let end = Instant::now() + duration;
    loop {
        guard()?;
        let Some(left) = end.checked_duration_since(Instant::now()) else {
            return Ok(());
        };
        sleep(left.min(Duration::from_millis(10)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn even_an_empty_bounded_wait_checks_its_abort_guard() {
        assert!(guarded_wait(Duration::ZERO, &|| Err(anyhow::anyhow!("aborted"))).is_err());
        assert!(guarded_wait(Duration::ZERO, &|| Ok(())).is_ok());
    }
}
