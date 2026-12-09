//! The drawing's text off the engine thread: the preparation threads, each measuring with its own
//! render `Measure`, and the link's text profile in the same family, so one text engine
//! measures and paints every label (docs/development/shell-nsh.md).

use std::io;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, LazyLock};
use std::thread;
use std::time::{Duration, Instant};

use kumochi_protocol::message::MAX_VISIBLE_SCENES;
use kumochi_render::{Measure, system_family};
use kumochi_scene::display::{MeasureError, TextMeasure, TextMetricsV1, TextStyle};
use kumochi_shell_core::link::DrawingText;
use kumochi_shell_core::presenter::{Completion, text_profile};

use super::Spawn;

/// The drawing font: the system's UI family as render reads it, which the text profile is sampled
/// in, preparations measure in and the stage shapes labels in. Empty when the system names none,
/// a family no shaper finds, so every label fails at once.
// A reference rather than a function, so it passes as `&str` wherever the family is taken.
pub(crate) const FAMILY: &LazyLock<&str> = &SYSTEM_FAMILY;

static SYSTEM_FAMILY: LazyLock<&str> = LazyLock::new(|| system_family().unwrap_or_default());

/// How long a probe is reported out, so the link waits for it, as the GPUI shell waits.
const PROBE_BUDGET: Duration = Duration::from_millis(250);

/// One job for a preparation thread, answered with `T`.
type Job<T> = Box<dyn FnOnce(&mut dyn TextMeasure) -> T + Send>;

/// Starts the preparation threads in `FAMILY`; each completion goes to `done`.
///
/// # Errors
/// The OS refused a thread; any already started end, since the spawn never existed.
pub(crate) fn workers(done: impl Fn(Completion) + Clone + Send + 'static) -> io::Result<Spawn> {
    pool(FAMILY, done)
}

/// One thread per visible picture on one queue, so four jobs run at once; the presenter's job
/// slots, cancelled jobs included, bound what waits. Each thread makes its own measure, since
/// DirectWrite measures on the thread that made it, and the threads end once the returned spawn
/// drops.
fn pool<T: 'static>(
    family: &'static str,
    done: impl Fn(T) + Clone + Send + 'static,
) -> io::Result<Box<dyn FnMut(Job<T>)>> {
    let (jobs, queue) = async_channel::unbounded::<Job<T>>();
    for _ in 0..MAX_VISIBLE_SCENES {
        let (queue, done) = (queue.clone(), done.clone());
        thread::Builder::new()
            .name("kumochi-prepare".into())
            .spawn(move || {
                let mut measure = Measure::new(family);
                let mut unmeasured = Unmeasured;
                while let Ok(job) = queue.recv_blocking() {
                    let measure: &mut dyn TextMeasure = match &mut measure {
                        Ok(measure) => measure,
                        Err(MeasureError) => &mut unmeasured,
                    };
                    done(job(measure));
                }
            })?;
    }
    // A send fails only once every thread is gone, which a release build's panic never leaves
    // behind: the dropped job's step then fails at the presenter's deadline.
    Ok(Box::new(move |job| {
        jobs.try_send(job).ok();
    }))
}

/// What a thread measures with when the family can't be made (no shaper on this system): every
/// label fails at once, so a labelled step fails with the measure's failure, not a timeout.
struct Unmeasured;

impl TextMeasure for Unmeasured {
    fn measure(&mut self, _: &str, _: TextStyle, _: Option<f32>) -> Result<[f32; 2], MeasureError> {
        Err(MeasureError)
    }
}

/// The link's text snapshot for each connection attempt: the profile sampled with `Measure` in
/// `FAMILY`, and always the family.
pub(crate) fn text_profiles() -> impl FnMut(Instant) -> DrawingText + Send + 'static {
    profiles(FAMILY, probe)
}

/// The shared corpus sampled with a measure made on this thread in `family`, by `deadline`.
fn probe(family: &'static str, deadline: Instant) -> Option<TextMetricsV1> {
    let mut measure = Measure::new(family).ok()?;
    text_profile::sample(&mut measure, deadline)
}

/// [`text_profiles`] over `probe`, never waiting: one probe out at a time on its own thread, never
/// joined, started once per attempt (its deadline) while no profile is kept, and reported out
/// until the attempt's deadline or [`PROBE_BUDGET`], whichever is first, so the link asks again
/// until then. A probe still out is asked again on later attempts; a missing profile is probed
/// again on the next attempt; a profile, once had, is kept.
fn profiles<P>(
    family: &'static str,
    probe: P,
) -> impl FnMut(Instant) -> DrawingText + Send + 'static
where
    P: Fn(&'static str, Instant) -> Option<TextMetricsV1> + Clone + Send + 'static,
{
    let mut kept = None;
    let mut out: Option<(Receiver<Option<TextMetricsV1>>, Instant)> = None;
    let mut probed_for = None;
    move |connect_by| {
        if let Some((answer, _)) = &out {
            match answer.try_recv() {
                Ok(profile) => (kept, out) = (profile, None),
                Err(TryRecvError::Disconnected) => out = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let probe_by = connect_by.min(Instant::now() + PROBE_BUDGET);
        if kept.is_none()
            && out.is_none()
            && probed_for != Some(connect_by)
            && Instant::now() < probe_by
        {
            probed_for = Some(connect_by);
            let (answered, answer) = mpsc::sync_channel(1);
            let probe = probe.clone();
            let started = thread::Builder::new()
                .name("kumochi-text-profile".into())
                .spawn(move || answered.send(probe(family, probe_by)).ok());
            if started.is_ok() {
                out = Some((answer, probe_by));
            }
        }
        DrawingText {
            profile: kept,
            font_family: Some(Arc::from(family)),
            probing: out.as_ref().is_some_and(|&(_, by)| Instant::now() < by),
        }
    }
}

#[cfg(test)]
#[path = "prepare_tests.rs"]
mod tests;
