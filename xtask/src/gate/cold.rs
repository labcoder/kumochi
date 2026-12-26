//! Ten input-free cold launches, with the trace already active before process creation.

use std::fs::{self, File};
use std::io::Write as _;
use std::path::Path;
use std::sync::mpsc::{self, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail, ensure};

use super::{
    Images,
    capture::{Capture, guarded_wait},
    present::{Pace, Seed, Shown},
};
use crate::hermetic::{Prebuilt, Run};
use crate::platform::{self, Process, gate_capture, input_session};
use crate::session;

/// How long each trace records after the launch: far past the budget, so a slow dock is measured
/// rather than missed.
const RECORD: Duration = Duration::from_secs(3);
/// When the shell quits on its own, after the trace has stopped and its rows are read.
const QUIT_MS: u64 = 8_000;
/// The wait between looks at the launch's windows, well inside two frames of a 144 Hz display.
const LOOK: Duration = Duration::from_millis(4);

pub(in crate::gate) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let transcript = args
        .next()
        .context("task needs an existing create-new redirected path-session.txt")?;
    let prepared = match args.next().as_deref() {
        None => None,
        Some("--prebuilt") => {
            let pins = Prebuilt::parse(&mut args)?;
            ensure!(
                args.next().is_none(),
                "unexpected argument after --prebuilt pins"
            );
            let release = pins.release()?;
            Some((pins, release))
        }
        Some(_) => bail!("cold-start takes a transcript and optional --prebuilt pins"),
    };
    super::retained_run(std::iter::once(transcript), Run::finish, |output, run| {
        let images = match prepared {
            Some((pins, release)) => Images::prepared(run, &release, pins),
            None => Images::build(run),
        }?;
        batch(output, &images)
    })
}

fn batch(output: &Path, images: &Images) -> Result<()> {
    let foreground = gate_capture::foreground();
    let end = Instant::now() + Duration::from_secs(300);
    let guard = || -> Result<()> {
        ensure!(Instant::now() < end, "cold batch exceeded5min bound");
        ensure!(
            gate_capture::foreground() == foreground,
            "foreground changed during input-free cold batch"
        );
        Ok(())
    };
    fs::write(
        output.join("identity.txt"),
        images.identity(&std::env::current_exe()?)?,
    )?;
    fs::write(
        output.join("environment-before.txt"),
        gate_capture::desktop_metadata()?,
    )?;
    let refresh_hz = gate_capture::refresh_hz()?;
    let mut report = File::create_new(output.join("cold.tsv"))?;
    writeln!(
        report,
        "trial\tstatus\tpresent_anchor_estimate_ms\tpresent_conservative_upper_ms\tpresent_qpc\tdisplayed_qpc\tdisplay_conservative_upper_ms\tlongest_window_gap_ms"
    )?;
    let mut samples = Vec::new();
    for index in 1..=10 {
        guard()?;
        images.unchanged()?;
        ensure!(
            platform::processes()?.is_empty(),
            "product already running before cold launch"
        );
        let directory = output.join(format!("launch-{index}"));
        fs::create_dir(&directory)?;
        let sample = launch(images, &directory, refresh_hz, &guard);
        match sample {
            Ok(sample) => {
                writeln!(
                    report,
                    "{index}\tmeasured\t{:.6}\t{:.6}\t{}\t{}\t{}\t{:.3}",
                    sample.anchor_estimate_ms,
                    sample.upper_ms,
                    sample.present,
                    sample
                        .displayed
                        .map_or_else(|| "NA".to_owned(), |qpc| qpc.to_string()),
                    sample
                        .display_upper_ms
                        .map_or_else(|| "NA".to_owned(), |ms| format!("{ms:.6}")),
                    sample.longest_window_gap_ms
                )?;
                samples.push(sample.upper_ms);
            }
            Err(error) => {
                writeln!(report, "{index}\tnot measured\tNA\tNA\tNA\tNA\tNA\tNA")?;
                fs::write(directory.join("result.txt"), format!("{error:#}\n"))?;
                return Err(error.context(format!("cold launch {index} not measured; no retry")));
            }
        }
    }
    images.unchanged()?;
    samples.sort_by(f64::total_cmp);
    writeln!(
        report,
        "n=10 successful=10 attempted=10 p50_upper_ms={:.6} p95_upper_ms={:.6} max_upper_ms={:.6} budget_ms=400; nearest-rank; no outliers removed",
        samples[4], samples[9], samples[9]
    )?;
    fs::write(
        output.join("environment-after.txt"),
        gate_capture::desktop_metadata()?,
    )?;
    ensure!(
        samples[9] <= 400.0,
        "cold first dock present p95 exceeds400ms"
    );
    Ok(())
}

fn launch(
    images: &Images,
    output: &Path,
    refresh_hz: u32,
    guard: &impl Fn() -> Result<()>,
) -> Result<Sample> {
    let mut trace = Capture::before_launch(&output.join("cold.csv"), guard)?;
    let launched = platform::launch(&images.shell, &images.folders, QUIT_MS);
    let mut child = match launched {
        Ok(child) => child,
        Err(error) => {
            let closed = trace.finish(guard);
            return Err(error.context(format!("prelaunch trace cleanup: {:?}", closed.err())));
        }
    };
    let deadline = Instant::now() + Duration::from_secs(25);
    let pid = child.id();
    let windows = Windows::watch(pid);
    let mut helpers = Vec::new();
    let prepared: Result<_> = (|| {
        trace.bind(pid)?;
        let clock = gate_capture::creation_clock(&Process::open(pid)?)?;
        fs::write(output.join("creation.txt"), &clock.evidence)?;
        helpers = session::owned_helpers(pid)?;
        guarded_wait(RECORD, guard)?;
        Ok(clock)
    })();
    let rows = trace.finish(guard);
    let shown = windows.finish();
    let stopped = session::stop_product(Some(&mut child), None, helpers, deadline);
    let failures = [
        prepared.as_ref().err(),
        rows.as_ref().err(),
        shown.as_ref().err(),
        stopped.as_ref().err(),
    ]
    .into_iter()
    .flatten()
    .map(|error| format!("{error:#}"))
    .collect::<Vec<_>>();
    ensure!(failures.is_empty(), "{}", failures.join("; "));
    let clock = prepared?;
    let (rows, shown) = (rows?, shown?);
    fs::write(output.join("windows.txt"), format!("{shown:?}\n"))?;
    let pace = Pace {
        created: clock.earliest,
        frequency: clock.frequency,
        refresh_hz,
    };
    let dock = rows.dock(&shown, pace)?;
    let seed = rows
        .seed(dock.chain, clock.frequency)
        .map_err(|status| anyhow::anyhow!("first dock seed not measured: {status:?}"))?;
    fs::write(output.join("seed.txt"), format!("{seed:?}\n"))?;
    let sample = measure(&seed, &clock, dock.longest_gap_ms)?;
    fs::write(
        output.join("result.txt"),
        format!(
            "{sample:?}\nmethod=creation to the first present on the dock's chain, the one chain that waited for the display, in a launch that showed no window but the dock (windows.txt). PresentMon omits a chain's first present, so its time comes from the first dock CSV row and that row's interval; seed.txt keeps both. A trace with no waiting chain, or several, or a launch that showed another window or whose windows went unseen for as long as two frames of the display before the counted frame showed (longest_window_gap_ms), is not measured. Display latency is reported separately, not gated. Prelaunch name filtering remains; suspended launch was not adopted. Latencies use OS-reported creation UTC mapped to QPC, with the full clock bracket retained. anchor_estimate_ms is not a physical lower bound: OS creation-timestamp granularity is outside the anchor bracket; only present conservative upper_ms gates.\n"
        ),
    )?;
    Ok(sample)
}

/// Looks at the windows a launch shows until its trace has stopped, on a thread of its own because
/// the launch waits for other things meanwhile.
struct Windows {
    stop: mpsc::Sender<()>,
    seen: JoinHandle<Result<Shown>>,
}

impl Windows {
    fn watch(pid: u32) -> Self {
        let (stop, stopped) = mpsc::channel();
        let seen = thread::spawn(move || {
            let mut shown = Shown::default();
            loop {
                let last = stopped.try_recv() != Err(TryRecvError::Empty);
                let began = gate_capture::qpc()?;
                let windows = input_session::shown(pid)?;
                shown.note((began, gate_capture::qpc()?), &windows);
                if last {
                    return Ok(shown);
                }
                // A sleep keeps to a few milliseconds; a channel's timeout can take 15.
                thread::sleep(LOOK);
            }
        });
        Self { stop, seen }
    }

    fn finish(self) -> Result<Shown> {
        drop(self.stop);
        self.seen
            .join()
            .map_err(|_| anyhow::anyhow!("the window watch panicked"))?
    }
}

#[derive(Debug)]
struct Sample {
    anchor_estimate_ms: f64,
    upper_ms: f64,
    present: i64,
    displayed: Option<i64>,
    display_upper_ms: Option<f64>,
    longest_window_gap_ms: f64,
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "bounded latency deltas, never absolute QPCs, are converted to milliseconds"
)]
fn measure(
    seed: &Seed,
    clock: &gate_capture::CreationClock,
    longest_window_gap_ms: f64,
) -> Result<Sample> {
    let present = seed.qpc;
    ensure!(
        present >= clock.latest,
        "cold present precedes process creation"
    );
    let ms = |from: i64, to: i64| (to - from) as f64 * 1000.0 / clock.frequency as f64;
    Ok(Sample {
        anchor_estimate_ms: ms(clock.latest, present),
        upper_ms: ms(clock.earliest, present),
        present,
        displayed: seed.displayed_qpc,
        display_upper_ms: seed.displayed_qpc.map(|qpc| ms(clock.earliest, qpc)),
        longest_window_gap_ms,
    })
}
