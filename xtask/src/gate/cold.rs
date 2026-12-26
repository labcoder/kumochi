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
    present::{Dock, Pace, Shown},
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

#[derive(Clone, Copy)]
enum FirstLaunch {
    Ordinary,
    NewFiles,
}

pub(in crate::gate) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let transcript = args
        .next()
        .context("task needs an existing create-new redirected path-session.txt")?;
    let mut args = args.peekable();
    let first = if args.next_if(|arg| arg == "--new-files").is_some() {
        FirstLaunch::NewFiles
    } else {
        FirstLaunch::Ordinary
    };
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
        Some(_) => bail!("cold-start takes a transcript, optional --new-files and --prebuilt pins"),
    };
    super::retained_run(std::iter::once(transcript), Run::finish, |output, run| {
        let images = match prepared {
            Some((pins, release)) => Images::prepared(run, &release, pins),
            None => Images::build(run),
        }?;
        batch(output, &images, first)
    })
}

fn batch(output: &Path, images: &Images, first: FirstLaunch) -> Result<()> {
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
    let mut samples = [0.0; 10];
    for (number, upper_ms) in samples.iter_mut().enumerate() {
        let index = number + 1;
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
                    "{index}\tmeasured\t{:.6}\t{:.6}\t{}\t{}\t{:.6}\t{:.3}",
                    sample.anchor_estimate_ms,
                    sample.upper_ms,
                    sample.present,
                    sample.displayed,
                    sample.display_upper_ms,
                    sample.longest_window_gap_ms
                )?;
                *upper_ms = sample.upper_ms;
            }
            Err(error) => {
                writeln!(report, "{index}\tnot measured\tNA\tNA\tNA\tNA\tNA\tNA")?;
                fs::write(directory.join("result.txt"), format!("{error:#}\n"))?;
                return Err(error.context(format!("cold launch {index} not measured; no retry")));
            }
        }
    }
    images.unchanged()?;
    fs::write(
        output.join("environment-after.txt"),
        gate_capture::desktop_metadata()?,
    )?;
    score(report, samples, first)
}

fn score(
    mut report: impl std::io::Write,
    mut samples: [f64; 10],
    launch: FirstLaunch,
) -> Result<()> {
    let new_files = matches!(launch, FirstLaunch::NewFiles);
    let first = samples[0];
    samples[1..].sort_by(f64::total_cmp);
    let warm = samples[5];
    let warm_max = samples[9];
    let slowest = if new_files {
        warm_max
    } else {
        warm_max.max(first)
    };
    samples.sort_by(f64::total_cmp);
    writeln!(
        report,
        "n=10 successful=10 attempted=10 p50_upper_ms={:.6} p95_upper_ms={:.6} max_upper_ms={:.6}; nearest-rank; no outliers removed\nfirst_upper_ms={first:.6} new_files={new_files} ordinary_max_upper_ms={slowest:.6} budget_ms=400 warm_p50_upper_ms={warm:.6} warm_budget_ms=325; the earliest that could show the pill",
        samples[4], samples[9], samples[9]
    )?;
    ensure!(warm_max <= 400.0, "ordinary dock start exceeds 400 ms");
    ensure!(warm <= 325.0, "warm dock start median exceeds 325 ms");
    ensure!(
        slowest <= 400.0,
        "launch 1 exceeds 400 ms; only a first start of new files declared in advance with --new-files is exempt"
    );
    Ok(())
}

fn pill_style(text: &str, pid: u32) -> Result<i64> {
    text.strip_prefix(&format!("pill-style {pid} "))
        .and_then(|s| s.strip_suffix('\n'))
        .context("missing pill style for the launched process")?
        .parse()
        .context("expected one pill style timestamp")
}

fn launch(
    images: &Images,
    output: &Path,
    refresh_hz: u32,
    guard: &impl Fn() -> Result<()>,
) -> Result<Sample> {
    let style = output.join("pill-style.txt");
    let receipt = File::create_new(&style)?;
    let mut trace = Capture::before_launch(&output.join("cold.csv"), guard)?;
    let launched = platform::launch_with(&images.shell, &images.folders, QUIT_MS, [""; 0], |cmd| {
        cmd.stdout(receipt);
    });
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
        pill_style: pill_style(&fs::read_to_string(style)?, pid)?,
        frequency: clock.frequency,
        refresh_hz,
    };
    let dock = rows.dock(&shown, pace)?;
    fs::write(output.join("seed.txt"), format!("{:?}\n", dock.seed))?;
    let sample = measure(dock, &clock)?;
    fs::write(
        output.join("result.txt"),
        format!(
            "{sample:?}\nmethod=creation to the first dock present after visible style (pill-style.txt), the earliest that could show the pill, not proof of pixels. Chain {} alone waited for the display; windows.txt checks the dock and proxy. seed.txt reconstructs PresentMon's omitted first present. Display latency is separate; only conservative present upper_ms gates. anchor_estimate_ms is not a physical lower bound: creation timestamp granularity is outside the clock bracket.\n",
            dock.chain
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
    displayed: i64,
    display_upper_ms: f64,
    longest_window_gap_ms: f64,
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "bounded latency deltas, never absolute QPCs, are converted to milliseconds"
)]
fn measure(dock: Dock, clock: &gate_capture::CreationClock) -> Result<Sample> {
    let present = dock.present;
    ensure!(
        dock.seed.qpc >= clock.latest,
        "cold present precedes process creation"
    );
    let ms = |from: i64, to: i64| (to - from) as f64 * 1000.0 / clock.frequency as f64;
    Ok(Sample {
        anchor_estimate_ms: ms(clock.latest, present),
        upper_ms: ms(clock.earliest, present),
        present,
        displayed: dock.displayed,
        display_upper_ms: ms(clock.earliest, dock.displayed),
        longest_window_gap_ms: dock.longest_gap_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_style_must_come_once_from_this_launch() {
        assert_eq!(pill_style("pill-style 17 400\n", 17).unwrap(), 400);
        for text in [
            "",
            "pill-style 18 400\n",
            "pill-style 17 400",
            "pill-style 17 400\npill-style 17 401\n",
        ] {
            assert!(pill_style(text, 17).is_err());
        }
    }

    #[test]
    fn only_a_first_launch_overrun_explains_the_new_files_exception() {
        let error = |launches| {
            score(std::io::sink(), launches, FirstLaunch::Ordinary)
                .unwrap_err()
                .to_string()
        };
        let mut launches = [325.0; 10];
        launches[0] = 401.0;
        assert!(error(launches).contains("--new-files"));
        launches[9] = 401.0;
        assert!(!error(launches).contains("--new-files"));
    }

    #[test]
    fn only_the_first_start_of_new_files_is_reported_apart() {
        let mut launches = [325.0; 10];
        launches[0] = 972.0;
        launches[2] = 400.0;
        assert!(score(std::io::sink(), launches, FirstLaunch::Ordinary).is_err());
        let mut report = Vec::new();
        score(&mut report, launches, FirstLaunch::NewFiles).unwrap();
        let text = String::from_utf8(report).unwrap();
        assert!(text.contains("first_upper_ms=972.000000 new_files=true"));
        launches[2] += 0.001;
        assert!(score(std::io::sink(), launches, FirstLaunch::NewFiles).is_err());
    }

    #[test]
    fn the_warm_median_does_not_include_the_fresh_profile() {
        let mut launches = [325.0; 10];
        launches[0] = 100.0;
        launches[5..].fill(326.0);
        for first in [FirstLaunch::Ordinary, FirstLaunch::NewFiles] {
            assert!(score(std::io::sink(), launches, first).is_err());
        }
    }
}
