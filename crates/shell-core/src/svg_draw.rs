//! Drawing a checked SVG in a worker process: the shell sends it to `kumochid --svg-worker`, which
//! draws where a renderer's crash, runaway allocation or endless drawing can't reach the shell,
//! and reads back finished pixels or a refusal. There is no in-process drawing. A picture previews
//! its source and doesn't prove it: the renderer can leave something out without a word.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use kumochi_protocol::constants::{SVG_CONTAINER, SVG_WORKER_ARG};
use kumochi_svg_draw::exchange::{read_reply, write_request};
pub use kumochi_svg_draw::{Fit, MAX_PIXELS, MAX_SIDE, Picture, Refusal};

use crate::platform::{ContainedChild, ContainedWorker, Unreaped, contained};
use crate::svg_check::CheckedSvg;
pub use crate::worker::Cancel;
use crate::worker::{Cut, End, Stop, Stopped, converse};

/// How long a drawing gets in all: the worker's start, the request, the reply and its exit.
pub const TIME: Duration = Duration::from_secs(2);
/// What the worker's job may commit in all.
pub const WORKER_MEMORY: usize = 256 * 1024 * 1024;
/// How often a finished worker's exit is looked for, so a cancel is seen between looks.
const LOOK: Duration = Duration::from_millis(10);
/// The shell's one drawing worker.
static SLOT: Slot = Slot::new();

/// The executable a drawing worker runs from: the brain the shell starts.
///
/// # Errors
/// This process can't name its own executable, or on a Mac no bundle holds the brain.
pub fn worker_exe() -> io::Result<PathBuf> {
    crate::platform::brain_path(&std::env::current_exe()?)
}

/// Why a drawing gave no picture, so its source stays code. It carries no source or pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DrawError {
    /// This system can't start a contained worker, or the start failed.
    #[error("the drawing worker couldn't start")]
    Unavailable,
    /// Another drawing's worker hasn't exited yet; one runs at a time.
    #[error("another drawing's worker is still running")]
    Busy,
    /// The worker refused the SVG.
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// The worker crashed, ran out of memory, broke the exchange or didn't exit cleanly.
    #[error("the drawing worker ended without a picture")]
    Lost,
    /// [`TIME`] ran out first, and the worker was ended.
    #[error("the drawing worker ran out of time")]
    TimedOut,
    /// The drawing was cancelled, and its worker ended.
    #[error("drawing was cancelled")]
    Cancelled,
}

impl From<Stopped> for DrawError {
    fn from(stopped: Stopped) -> Self {
        match stopped {
            Stopped::TimedOut => Self::TimedOut,
            Stopped::Cancelled => Self::Cancelled,
        }
    }
}

/// Room for one worker, held from before its start until its process has exited. Nothing but
/// [`Slot::free`] gives it back, so a worker whose exit is never seen keeps the next one out.
#[derive(Debug)]
pub struct Slot(AtomicBool);

impl Slot {
    /// An empty slot.
    #[must_use]
    pub const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    fn take(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }

    fn free(&self) {
        self.0.store(false, Ordering::Release);
    }

    fn failed_start(&'static self, error: io::Error) {
        match error.downcast::<Unreaped>() {
            Ok(Unreaped(end)) => retire(self, end),
            Err(_) => self.free(),
        }
    }
}

impl Default for Slot {
    fn default() -> Self {
        Self::new()
    }
}

/// Where a drawing worker runs: the brain's executable, in a container profile and a slot.
#[derive(Clone, Copy, Debug)]
pub struct SvgWorker<'a> {
    exe: &'a Path,
    profile: &'a str,
    slot: &'static Slot,
    time: Duration,
}

impl<'a> SvgWorker<'a> {
    /// The brain's `exe`, in the product's drawing profile and the shell's one slot.
    #[must_use]
    pub fn new(exe: &'a Path) -> Self {
        Self {
            exe,
            profile: SVG_CONTAINER,
            slot: &SLOT,
            time: TIME,
        }
    }

    /// `exe` in the profile `profile` and `slot`, given `time`, so a test shares none of the
    /// product's.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn in_profile(
        exe: &'a Path,
        profile: &'a str,
        slot: &'static Slot,
        time: Duration,
    ) -> Self {
        Self {
            exe,
            profile,
            slot,
            time,
        }
    }

    fn contained(self) -> ContainedWorker<'a> {
        ContainedWorker {
            exe: self.exe,
            arg: SVG_WORKER_ARG,
            profile: self.profile,
            memory: WORKER_MEMORY,
        }
    }
}

/// Draws `svg` to `fit` in a drawing worker, which is ended when its time runs out or at `cancel`.
/// Blocking, so never on the UI thread.
///
/// # Errors
/// [`DrawError`].
pub fn draw_in_worker(
    worker: SvgWorker<'_>,
    svg: CheckedSvg<'_>,
    fit: Fit,
    cancel: &Cancel,
) -> Result<Picture, DrawError> {
    let stop = Stop {
        deadline: Instant::now() + worker.time,
        cancel: cancel.clone(),
    };
    if stop.left().is_none() {
        return Err(stop.stopped());
    }
    if !worker.slot.take() {
        return Err(DrawError::Busy);
    }
    let ContainedChild { stdin, stdout, end } =
        match contained::start(&worker.contained(), &|| stop.left()) {
            Ok(child) => child,
            Err(error) => {
                let why = unstarted(&error, &stop);
                worker.slot.failed_start(error);
                return Err(why);
            }
        };
    let drawn = exchange(stdin, stdout, &end, svg.source(), fit, &stop);
    retire(worker.slot, end);
    drawn
}

/// Why a start failed: `stop`, only when it gave up waiting. A failure of its own stays one however
/// late it comes, since a drawing that ran out of time is tried again.
fn unstarted(error: &io::Error, stop: &Stop) -> DrawError {
    if error.kind() == io::ErrorKind::Interrupted && stop.left().is_none() {
        return stop.stopped();
    }
    tracing::warn!(kind = ?error.kind(), "the drawing worker didn't start");
    DrawError::Unavailable
}

/// Starts a real worker in `worker` and sends it nothing, so it waits on its first read until it's
/// ended: only the end, once `worker`'s time has run out, returns this call. That time counts from
/// after the start, so a slow start can't pass for a worker the end stopped.
///
/// # Errors
/// As [`draw_in_worker`]; `TimedOut` when the end stopped it.
#[cfg(any(test, feature = "test-support"))]
pub fn draw_unsent(worker: SvgWorker<'_>, fit: Fit) -> Result<Picture, DrawError> {
    if !worker.slot.take() {
        return Err(DrawError::Busy);
    }
    let started = contained::start(&worker.contained(), &|| Some(Duration::MAX));
    let ContainedChild {
        stdin: _unsent,
        stdout,
        end,
    } = started.map_err(|error| {
        worker.slot.failed_start(error);
        DrawError::Unavailable
    })?;
    let stop = Stop {
        deadline: Instant::now() + worker.time,
        cancel: Cancel::new(),
    };
    let drawn = exchange(io::sink(), stdout, &end, "x", fit, &stop);
    retire(worker.slot, end);
    drawn
}

/// A worker whose exit status can be read.
trait Exit: End {
    /// Whether the worker, which has exited, said it succeeded.
    fn succeeded(&self) -> bool;
}

impl Exit for contained::Ender {
    fn succeeded(&self) -> bool {
        contained::Ender::succeeded(self)
    }
}

/// Sends `svg` and reads its picture, which counts only once the worker has exited by itself, with
/// success, before `stop`. A whole refusal counts even if the worker then lingers.
fn exchange(
    stdin: impl Write + Send,
    stdout: impl Read,
    end: &impl Exit,
    svg: &str,
    fit: Fit,
    stop: &Stop,
) -> Result<Picture, DrawError> {
    let reply = converse(
        stdin,
        stdout,
        end,
        stop,
        |stdin| write_request(stdin, svg, fit),
        |stdout| read_reply(stdout, fit),
    )
    .map_err(|cut| match cut {
        Cut::Unavailable => DrawError::Unavailable,
        Cut::Lost => DrawError::Lost,
        Cut::Stopped => stop.stopped(),
    })?;
    while let Some(left) = stop.left() {
        if !end.ended_within(left.min(LOOK)) {
            continue;
        }
        if !end.succeeded() {
            return Err(DrawError::Lost);
        }
        if stop.left().is_some() {
            return reply.map_err(DrawError::from);
        }
    }
    match reply {
        Err(refusal) if !stop.cancel.cancelled() => Err(refusal.into()),
        _ => Err(stop.stopped()),
    }
}

/// Ends the worker if it still runs, and frees `slot` once its process has exited: now, or from a
/// thread that waits for it. Without that thread the slot stays taken.
fn retire(slot: &'static Slot, end: impl End + Send + 'static) {
    if !end.ended_within(Duration::ZERO) {
        end.end();
    }
    if end.ended_within(LOOK) {
        slot.free();
        return;
    }
    let waiting = thread::Builder::new()
        .name("svg worker exit".into())
        .spawn(move || {
            while !end.ended_within(Duration::ZERO) {
                thread::sleep(LOOK);
            }
            slot.free();
        });
    if let Err(error) = waiting {
        tracing::warn!(kind = ?io::Error::kind(&error), "a drawing worker's exit isn't watched");
    }
}

#[cfg(test)]
#[path = "svg_draw_tests.rs"]
mod tests;
