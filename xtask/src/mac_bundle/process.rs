//! Child processes the bundle task runs: each bounded by a deadline, in its own process group,
//! and stopped with that whole group when the deadline passes.

use std::io::Write as _;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};

use super::{SIGN_WAIT, TOOL_WAIT};

/// How long a stopped tool's pipes get to close; one a helper outside its group keeps open fails
/// the task instead.
const STOP_GRACE: Duration = Duration::from_secs(2);

/// Waits up to `wait` for `child`. At the deadline, or when polling fails, it's stopped and
/// reaped; `None` means the deadline passed.
pub(super) fn wait_for(child: &mut Child, wait: Duration) -> Result<Option<ExitStatus>> {
    let deadline = Instant::now() + wait;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                end(child)?;
                return Ok(None);
            }
            Err(error) => {
                end(child)?;
                return Err(error.into());
            }
        }
    }
}

/// Stops the process group `child` leads, then reaps it. The group is signalled while its
/// unreaped leader keeps the id from being reused.
fn end(child: &mut Child) -> Result<ExitStatus> {
    let stopped = stop_group(child.id());
    let status = reap(child)?;
    stopped?;
    Ok(status)
}

/// Kills `child` alone, whose group was stopped already, and reaps it.
fn reap(child: &mut Child) -> Result<ExitStatus> {
    if let Err(error) = child.kill() {
        // A leader that's still running after a failed kill isn't waited on.
        return child
            .try_wait()?
            .ok_or(error)
            .context("stopping a child process");
    }
    child.wait().context("reaping a child process")
}

/// Kills every process in group `group`.
fn stop_group(group: u32) -> Result<()> {
    let status = Command::new("/bin/kill")
        .args(["-KILL", "--", &format!("-{group}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("stopping a process group")?;
    ensure!(
        status.success(),
        "stopping a process group failed ({status})"
    );
    Ok(())
}

/// Runs `program` with `args` and then `path`, for at most [`SIGN_WAIT`]; its stdout.
pub(super) fn command(program: &str, args: &[&str], path: &Path) -> Result<Vec<u8>> {
    let mut command = Command::new(program);
    command.args(args).arg(path);
    bounded(program, &mut command, None, SIGN_WAIT)
}

/// Runs `program` with `args` on `input`, for at most [`TOOL_WAIT`]; its stdout.
pub(super) fn pipe(program: &str, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    let mut command = Command::new(program);
    command.args(args);
    bounded(program, &mut command, Some(input), TOOL_WAIT)
}

/// Runs `command` like [`output`] and requires it to succeed; its stdout. Its stderr isn't shown,
/// because it can name the team or the identity.
pub(super) fn bounded(
    program: &str,
    command: &mut Command,
    input: Option<&[u8]>,
    wait: Duration,
) -> Result<Vec<u8>> {
    let output = output(program, command, input, wait)?;
    ensure!(
        output.status.success(),
        "{program} failed ({}, {} bytes of stderr withheld)",
        output.status,
        output.stderr.len()
    );
    Ok(output.stdout)
}

/// Runs `command` in its own process group within `wait`, feeding `input` and draining both
/// outputs as it runs, so a large one can't stall it. At the deadline the whole group is stopped
/// once, so a helper holding a pipe ends too; a pipe still open [`STOP_GRACE`] later fails the
/// task instead of holding it. The child is reaped on every path, and only after its pipes settle.
pub(super) fn output(
    program: &str,
    command: &mut Command,
    input: Option<&[u8]>,
    wait: Duration,
) -> Result<Output> {
    use std::io::Read as _;
    let deadline = Instant::now() + wait;
    let mut child = command
        .process_group(0)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {program}"))?;
    let (sent, received) = std::sync::mpsc::channel();
    // Detached, not scoped: a pipe a helper outside the group keeps open must not hold the task.
    let feed = sent.clone();
    let stdin = child.stdin.take();
    let input = input.map(<[u8]>::to_vec);
    std::thread::spawn(move || {
        let written = match (stdin, input) {
            (Some(mut stdin), Some(input)) => stdin.write_all(&input),
            _ => Ok(()),
        };
        feed.send((0, written.map(|()| Vec::new()))).ok();
    });
    let outputs: [Option<Box<dyn std::io::Read + Send>>; 2] = [
        child
            .stdout
            .take()
            .map(|out| -> Box<dyn std::io::Read + Send> { Box::new(out) }),
        child
            .stderr
            .take()
            .map(|err| -> Box<dyn std::io::Read + Send> { Box::new(err) }),
    ];
    for (stream, pipe) in (1..).zip(outputs) {
        let sent = sent.clone();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = match pipe {
                Some(mut pipe) => pipe.read_to_end(&mut bytes).map(|_| bytes),
                None => Ok(bytes),
            };
            sent.send((stream, read)).ok();
        });
    }
    drop(sent);
    let mut streams = [None, None, None];
    // Set once, when the group is stopped: every pipe still open shares this one grace.
    let mut grace: Option<Instant> = None;
    let mut gathered = Ok(());
    for _ in 0..3 {
        let left = deadline.saturating_duration_since(Instant::now());
        let next = received.recv_timeout(left).or_else(|_| {
            let until = *grace.get_or_insert_with(|| {
                // Refused only when no member is left to stop; the grace bounds the wait either way.
                stop_group(child.id()).ok();
                Instant::now() + STOP_GRACE
            });
            received
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .with_context(|| format!("{program}'s output stayed open after it was stopped"))
        });
        match next {
            Ok((stream, result)) => streams[stream] = Some(result),
            Err(error) => {
                gathered = Err(error);
                break;
            }
        }
    }
    let late = grace.is_some();
    let status = if late {
        reap(&mut child).map(Some)
    } else {
        wait_for(
            &mut child,
            deadline.saturating_duration_since(Instant::now()),
        )
    };
    gathered?;
    let status = status?
        .filter(|_| !late)
        .with_context(|| format!("{program} didn't finish within {wait:?}"))?;
    let [written, out, err] = streams.map(|stream| stream.context("a pipe result"));
    let stderr = err??;
    let stdout = out??;
    // A child that failed may have stopped reading its input first, so its status comes first.
    if status.success() {
        written??;
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}
