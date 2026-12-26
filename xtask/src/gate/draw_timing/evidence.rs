//! Strict brain receipts and draw-step timing joins.

#[cfg(test)]
mod tests;

use std::fmt::Write as _;
use std::fs::{self, File};
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use kumochi_protocol::constants::{
    DRAW_ONSET_STAMPS_FILE, DRAW_PAINT_STAMPS_FILE, DRAW_REST_STAMPS_FILE,
    LIVE_CHATGPT_TEXT_STAMPS_FILE,
};

use super::skew::{
    self, DRAW_STEPS, Display, DrawKey, DrawStep, Onset, SPOKEN_STEPS, Spoken, number,
};

const RECEIPT_CAP: u64 = 2048;

fn milliseconds(ticks: i64, frequency: i64) -> Result<String> {
    ensure!(ticks >= 0 && frequency > 0, "invalid latency clock");
    let nanos = (u128::try_from(ticks)? * 1_000_000_000) / u128::try_from(frequency)?;
    Ok(format!("{}.{:06}", nanos / 1_000_000, nanos % 1_000_000))
}

#[derive(Debug, PartialEq, Eq)]
struct BrainStep {
    key: DrawKey,
    bytes: usize,
    call: i64,
    first: i64,
    close: i64,
    durable: i64,
    pipe: i64,
    shown: i64,
}

fn read(file: File) -> Result<String> {
    use std::io::Read as _;

    let text = std::io::read_to_string(file.take(RECEIPT_CAP + 1))?;
    ensure!(
        u64::try_from(text.len())? <= RECEIPT_CAP,
        "brain draw receipt exceeds bound"
    );
    Ok(text)
}

fn fields<'a, const N: usize>(line: Option<&'a str>, kind: &str) -> Result<[&'a str; N]> {
    let (actual, text) = line
        .and_then(|value| value.split_once(' '))
        .context("missing or invalid brain draw row")?;
    ensure!(actual == kind, "unexpected brain draw row kind");
    let mut input = text.split(' ');
    let values = std::array::from_fn(|_| input.next().unwrap_or_default());
    ensure!(
        input.next().is_none()
            && values
                .iter()
                .all(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())),
        "invalid brain draw row fields"
    );
    Ok(values)
}

fn header(line: Option<&str>, pid: u32) -> Result<i64> {
    let [owner, budget, qpc] = fields(line, "ready")?;
    let qpc = qpc.parse()?;
    ensure!(
        pid > 0 && owner.parse::<u32>()? == pid && budget == "1" && qpc > 0,
        "invalid brain draw ready stamp"
    );
    Ok(qpc)
}

/// Step `expected`'s row, its clocks in order from the brain's `ready` stamp.
fn step(line: Option<&str>, pid: u32, ready: i64, expected: usize) -> Result<BrainStep> {
    let [
        owner,
        run,
        scene,
        index,
        bytes,
        call,
        first,
        close,
        durable,
        pipe,
        shown,
    ] = fields(line, "draw")?;
    let sample = BrainStep {
        key: DrawKey {
            run: run.parse()?,
            scene: scene.parse()?,
            index: index.parse()?,
        },
        bytes: bytes.parse()?,
        call: call.parse()?,
        first: first.parse()?,
        close: close.parse()?,
        durable: durable.parse()?,
        pipe: pipe.parse()?,
        shown: shown.parse()?,
    };
    ensure!(
        owner.parse::<u32>()? == pid
            && sample.key.run > 0
            && sample.key.scene > 0
            && sample.key.index == expected
            && sample.bytes > 0
            && [
                ready,
                sample.call,
                sample.first,
                sample.close,
                sample.durable,
                sample.pipe,
                sample.shown
            ]
            .is_sorted(),
        "invalid brain draw step identity or clock order"
    );
    Ok(sample)
}

/// The brain's draw steps, its speech rows in segment order, and the final-audio marks it lost.
fn parse(text: &str, pid: u32) -> Result<(Vec<BrainStep>, Vec<Spoken>, u32)> {
    ensure!(text.ends_with('\n'), "truncated brain draw receipt");
    let mut lines = text.lines();
    let ready = header(lines.next(), pid)?;
    let mut samples: Vec<BrainStep> = Vec::with_capacity(DRAW_STEPS);
    for expected in 0..DRAW_STEPS {
        let sample = step(lines.next(), pid, ready, expected)?;
        if let Some(previous) = samples.last() {
            ensure!(
                sample.key.run == previous.key.run
                    && sample.key.scene == previous.key.scene
                    && sample.call == previous.call
                    && previous.first <= sample.first
                    && previous.close <= sample.close
                    && previous.durable <= sample.durable
                    && previous.pipe <= sample.pipe
                    && previous.shown <= sample.shown,
                "brain draw steps changed owner, call, or clock order"
            );
        }
        samples.push(sample);
    }
    let mut spoken = Vec::new();
    let mut line = lines.next();
    while line.is_some_and(|line| line.starts_with("speech ")) {
        ensure!(spoken.len() < SPOKEN_STEPS, "too many brain speech rows");
        let [owner, run, segment, count, rate] = fields(line, "speech")?;
        let end = Spoken {
            samples: count.parse()?,
            rate: rate.parse()?,
        };
        ensure!(
            owner.parse::<u32>()? == pid
                && run.parse::<u64>()? == samples[0].key.run
                && segment.parse::<usize>()? == spoken.len()
                && end.rate > 0,
            "invalid brain speech row"
        );
        spoken.push(end);
        line = lines.next();
    }
    let mut lost = 0;
    if line.is_some_and(|line| line.starts_with("speech_lost ")) {
        let [owner, count] = fields(line, "speech_lost")?;
        lost = count.parse()?;
        ensure!(
            owner.parse::<u32>()? == pid && lost > 0,
            "invalid brain speech loss row"
        );
        line = lines.next();
    }
    let [owner, model, aux, qpc] = fields(line, "final")?;
    ensure!(
        owner.parse::<u32>()? == pid
            && model == "0"
            && aux == "0"
            && qpc.parse::<i64>()? >= samples.last().context("no brain draw steps")?.shown
            && lines.next().is_none(),
        "invalid or nonterminal brain draw final stamp"
    );
    Ok((samples, spoken, lost))
}

/// The shell's accepted paint for each of `steps`, in order, with its present-to-accept wait in
/// microseconds: the counter at acceptance less that wait, joined to its step by the exact key,
/// after the brain queued the step and no later than the shell's `StepShown` reached it.
fn paints(text: &str, pid: u32, steps: &[BrainStep], frequency: i64) -> Result<Vec<(i64, u64)>> {
    ensure!(text.ends_with('\n'), "truncated shell paint stamps");
    let mut lines = text.lines();
    let mut paints = Vec::with_capacity(steps.len());
    for step in steps {
        let [owner, run, scene, index, qpc, lag] = fields(lines.next(), "paint")?;
        let key = DrawKey {
            run: run.parse()?,
            scene: scene.parse()?,
            index: index.parse()?,
        };
        let (qpc, lag): (i64, u64) = (qpc.parse()?, lag.parse()?);
        let paint = i128::from(qpc) - i128::from(lag) * i128::from(frequency) / 1_000_000;
        let paint = i64::try_from(paint)?;
        ensure!(
            owner.parse::<u32>()? == pid && key == step.key,
            "shell paint stamp names another shell or step"
        );
        ensure!(
            step.pipe <= paint && qpc <= step.shown,
            "shell paint stamp outside its step's pipe queue and shown"
        );
        paints.push((paint, lag));
    }
    ensure!(lines.next().is_none(), "extra shell paint stamps");
    Ok(paints)
}

/// The shell's steps for the skew rows: each accepted paint in `joined` beside the predicted
/// onset stamped for that step, the counter at activation less how long before it the speech was
/// due. A step the shell stamped no onset for has none, nor does the last one if its speech was still
/// to end when the shell quit.
fn onsets(
    text: &str,
    pid: u32,
    steps: &[BrainStep],
    joined: &[(i64, u64)],
    frequency: i64,
) -> Result<[DrawStep; DRAW_STEPS]> {
    ensure!(
        text.is_empty() || text.ends_with('\n'),
        "truncated shell onset stamps"
    );
    ensure!(
        steps.len() == DRAW_STEPS && joined.len() == DRAW_STEPS,
        "unmatched shell paint stamps"
    );
    let mut all: [DrawStep; DRAW_STEPS] = std::array::from_fn(|at| DrawStep {
        key: steps[at].key,
        paint: joined[at].0,
        onset: None,
    });
    let mut ended = false;
    for line in text.lines() {
        if line.starts_with("ended ") {
            let [owner, run, scene, index] = fields(Some(line), "ended")?;
            let key = DrawKey {
                run: run.parse()?,
                scene: scene.parse()?,
                index: index.parse()?,
            };
            ensure!(
                owner.parse() == Ok(pid) && key == steps[DRAW_STEPS - 1].key,
                "shell speech end names another shell or step"
            );
            ensure!(!ended, "duplicate shell speech end");
            ended = true;
            continue;
        }
        let [owner, run, scene, index, qpc, ago, conducted] = fields(Some(line), "onset")?;
        let key = DrawKey {
            run: run.parse()?,
            scene: scene.parse()?,
            index: index.parse()?,
        };
        let step = (all.iter_mut())
            .find(|step| step.key == key)
            .filter(|_| owner.parse() == Ok(pid))
            .context("shell onset stamp names another shell or step")?;
        ensure!(step.onset.is_none(), "duplicate shell onset stamp");
        let (qpc, ago): (i64, u64) = (qpc.parse()?, ago.parse()?);
        let onset = i128::from(qpc) - i128::from(ago) * i128::from(frequency) / 1_000_000;
        let brain = &steps[key.index];
        ensure!(
            brain.pipe <= qpc && qpc <= step.paint,
            "shell onset stamp outside its step's pipe queue and paint"
        );
        step.onset = Some(Onset {
            qpc: i64::try_from(onset)?,
            conducted: match conducted {
                "0" => false,
                "1" => true,
                _ => bail!("invalid shell onset stamp"),
            },
        });
    }
    let last = &mut all[DRAW_STEPS - 1];
    if !ended && last.onset.is_some_and(|onset| onset.conducted) {
        last.onset = None;
    }
    Ok(all)
}

fn validate_rest(text: &str, pid: u32, steps: &[BrainStep], joined: &[(i64, u64)]) -> Result<()> {
    ensure!(text.ends_with('\n'), "truncated shell rest stamps");
    ensure!(steps.len() == joined.len(), "unmatched shell paint stamps");
    let mut lines = text.lines();
    let (mut last_ready, mut last_active) = (0, 0);
    for (step, &(answer, _)) in steps.iter().zip(joined) {
        let mut row = lines.next().context("missing shell rest stamp")?.split(' ');
        let [
            kind,
            owner,
            run,
            scene,
            index,
            ready,
            active,
            route,
            woke,
            due,
            pump,
            tick,
            frame,
        ] = std::array::from_fn(|_| row.next().unwrap_or_default());
        ensure!(
            kind == "rest" && row.next().is_none(),
            "invalid shell rest row"
        );
        let key = DrawKey {
            run: number(run)?,
            scene: number(scene)?,
            index: number(index)?,
        };
        ensure!(
            number::<u32>(owner)? == pid && key == step.key,
            "shell rest stamp names another shell or step"
        );
        let (ready, active) = (number::<i64>(ready)?, number::<i64>(active)?);
        ensure!(
            last_ready <= ready
                && last_active <= active
                && [step.pipe, ready, active, answer].is_sorted(),
            "invalid shell rest clock order"
        );
        (last_ready, last_active) = (ready, active);
        let (due, pump) = (number::<u64>(due)?, number::<u64>(pump)?);
        let (tick, frame) = (number::<u64>(tick)?, number::<u64>(frame)?);
        ensure!(
            match woke {
                "0" => due == 0 && pump == 0,
                "1" => due >= pump,
                _ => false,
            },
            "invalid shell watchdog ages"
        );
        ensure!(
            match route {
                "watchdog" => woke == "1" && tick == 0 && frame == 0,
                "frame" => tick >= frame,
                "other" => tick == 0 && frame == 0,
                _ => false,
            },
            "invalid shell rest route or frame ages"
        );
    }
    ensure!(lines.next().is_none(), "extra shell rest stamps");
    Ok(())
}

/// The shell `pid`'s stamps, the paints at `paints` and the others beside them, on a counter of
/// this `frequency`.
#[derive(Clone, Copy)]
pub(super) struct Shell<'a> {
    pub(super) paints: &'a Path,
    pub(super) pid: u32,
    pub(super) frequency: i64,
}

struct Stamps {
    paints: String,
    rest: String,
    joined: Vec<(i64, u64)>,
    /// A narrated trial's onset stamps and the steps they join.
    speech: Option<(String, [DrawStep; DRAW_STEPS])>,
}

impl Stamps {
    /// Copies the shell's rows into the trial's output, the rest rows under their clock's header.
    fn keep(self, output: &Path, frequency: i64) -> Result<()> {
        fs::write(
            output.join(DRAW_REST_STAMPS_FILE),
            format!("frequency {frequency}\n{}", self.rest),
        )?;
        fs::write(output.join(DRAW_PAINT_STAMPS_FILE), self.paints)?;
        if let Some((onsets, _)) = self.speech {
            fs::write(output.join(DRAW_ONSET_STAMPS_FILE), onsets)?;
        }
        Ok(())
    }
}

impl Shell<'_> {
    /// Its stamps, joined to `samples`; `display` is set for a narrated trial.
    fn stamps(self, samples: &[BrainStep], display: Option<Display>) -> Result<Stamps> {
        let Self {
            paints: path,
            pid,
            frequency,
        } = self;
        let text = read(File::open(path).context("missing shell paint stamps")?)?;
        let joined = paints(&text, pid, samples, frequency)?;
        let rest = read(
            File::open(path.with_file_name(DRAW_REST_STAMPS_FILE))
                .context("missing shell rest stamps")?,
        )?;
        validate_rest(&rest, pid, samples, &joined)?;
        let speech = display
            .map(|_| -> Result<_> {
                let text = read(
                    File::open(path.with_file_name(DRAW_ONSET_STAMPS_FILE))
                        .context("missing shell onset stamps")?,
                )?;
                let steps = onsets(&text, pid, samples, &joined, frequency)?;
                Ok((text, steps))
            })
            .transpose()?;
        Ok(Stamps {
            paints: text,
            rest,
            joined,
            speech,
        })
    }
}

/// The shell's accepted `paint` for `brain`'s step, `lag` microseconds before the presenter
/// accepted it.
fn paint_joins(
    report: &mut String,
    brain: &BrainStep,
    (paint, lag): (i64, u64),
    frequency: i64,
) -> Result<()> {
    let ms = |ticks| milliseconds(ticks, frequency);
    write!(
        report,
        " accepted_paint_qpc={paint} present_to_accept_us={lag} first_step_byte_to_accepted_paint_ms={}",
        ms(paint - brain.first)?
    )?;
    if brain.key.index == 0 {
        write!(
            report,
            " call_to_first_paint_ms={}",
            ms(paint - brain.call)?
        )?;
    }
    Ok(())
}

/// `display` is set for a narrated trial, which adds its speech steps' skew rows.
pub(super) fn report(
    output: &Path,
    stamps: &Path,
    brain_pid: u32,
    shell: Shell<'_>,
    display: Option<Display>,
) -> Result<()> {
    let text = read(File::open(stamps).context("missing brain draw receipt")?)?;
    let (samples, spoken, lost) = parse(&text, brain_pid)?;
    let frequency = shell.frequency;
    let shell = shell.stamps(&samples, display)?;
    let ms = |ticks| milliseconds(ticks, frequency);
    let mut report = String::from(
        "Offline Responses drawing: step 0 uses the checked-in capture; steps 1–3 are synthetic in the same call and scene.\n\
         The timing of record is first step byte to the brain's arrival stamp of the shell's StepShown, which the shell sends at its counted paint; present not matched.\n\
         Accepted paint is the stage's answer to the presented frame that counted that step's paint; present_to_accept is its wait for the presenter.\n",
    );
    // Only the Plain recipe authors that delay; the narrated recipe's steps follow their speech.
    if display.is_none() {
        report.push_str("Step 3 has an authored after-delay of 200 ms.\n");
    }
    writeln!(
        report,
        "run={} scene={} call_to_first_step_ms={}",
        samples[0].key.run,
        samples[0].key.scene,
        ms(samples[0].first - samples[0].call)?
    )?;
    writeln!(
        report,
        "cold_launch_ready_to_first_shown_ms={}",
        ms(samples[0].shown - header(text.lines().next(), brain_pid)?)?
    )?;
    for (at, brain) in samples.iter().enumerate() {
        let source = if brain.key.index == 0 {
            "recorded"
        } else {
            "staged-synthetic"
        };
        write!(
            report,
            "step={} source={source} argument_bytes={}",
            brain.key.index, brain.bytes,
        )?;
        for (name, ticks) in [
            ("first_argument_to_close", brain.close - brain.first),
            ("close_to_durable", brain.durable - brain.close),
            ("durable_to_pipe_queue", brain.pipe - brain.durable),
            ("pipe_queue_to_shown", brain.shown - brain.pipe),
            ("first_step_byte_to_shown", brain.shown - brain.first),
        ] {
            write!(report, " {name}_ms={}", ms(ticks)?)?;
        }
        if at == 0 {
            write!(
                report,
                " call_to_first_shown_ms={}",
                ms(brain.shown - brain.call)?
            )?;
        }
        paint_joins(&mut report, brain, shell.joined[at], frequency)?;
        writeln!(report)?;
    }
    writeln!(report, "shown={DRAW_STEPS}/{DRAW_STEPS}")?;
    writeln!(report, "painted={DRAW_STEPS}/{DRAW_STEPS}")?;
    if let Some(display) = display {
        let (_, steps) =
            (shell.speech.as_ref()).context("a narrated trial needs its speech onsets")?;
        writeln!(report, "speech_rows={} speech_lost={lost}", spoken.len())?;
        let call = samples[0].call;
        report += &skew::trial(output, call, steps, &spoken, frequency, display)?;
    }
    shell.keep(output, frequency)?;
    fs::write(output.join(LIVE_CHATGPT_TEXT_STAMPS_FILE), text)?;
    fs::write(output.join("draw-timing.txt"), &report)?;
    print!("{report}");
    Ok(())
}
