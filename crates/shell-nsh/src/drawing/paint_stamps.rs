//! The Gate draw-timing fixture's content-free paint and rest stamps, written beside the brain's
//! receipt for `xtask draw-timing`, and a narrated one's speech onsets.

use std::cell::Cell;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use kumochi_protocol::constants::{
    DRAW_NARRATED_ENV, DRAW_ONSET_STAMPS_FILE, DRAW_PAINT_STAMPS_FILE, DRAW_REST_STAMPS_FILE,
    LIVE_RUN_BIN_DIR, LIVE_RUNS_DIR,
};
use kumochi_shell_core::presenter::{DrawTiming, Presenter};

/// The widest pair of clock reads around the counter that still dates it.
const BRACKET: Duration = Duration::from_micros(100);
/// The replay's last step.
const LAST_STEP: u32 = 3;

/// The drawing driver and timing observer share the current paint answer and activation route.
pub(super) type Presented = Rc<Stamps>;

#[derive(Clone, Copy, Default)]
pub(super) enum Via {
    #[default]
    Other,
    Watchdog,
    Frame(Instant, Instant),
}

#[derive(Default)]
pub(super) struct Stamps {
    pub(super) answer: Cell<Option<Instant>>,
    pub(super) via: Cell<Via>,
    pub(super) watchdog: Cell<Option<(Instant, Instant)>>,
    rest: Option<File>,
    /// A narrated replay's only.
    onsets: Option<File>,
}

impl Stamps {
    #[cfg(test)]
    pub(super) fn narrated(onsets: File) -> Presented {
        Rc::new(Self {
            onsets: Some(onsets),
            ..Self::default()
        })
    }

    /// The replay's steps start with their speech.
    pub(super) fn speaks(&self) -> bool {
        self.onsets.is_some()
    }

    #[cfg(test)]
    pub(super) fn recording(rest: File) -> Presented {
        Rc::new(Self {
            rest: Some(rest),
            ..Self::default()
        })
    }

    pub(super) fn get(&self) -> Option<Instant> {
        self.answer.get()
    }
}

/// The stamps file for the shell at `exe`: its launch's numbered run folder, where the brain
/// writes its receipt; none outside that layout.
fn path(exe: &Path) -> Option<PathBuf> {
    let bin = exe.parent()?;
    let run = bin.parent()?;
    let numbered = run
        .file_name()?
        .to_str()?
        .bytes()
        .all(|b| b.is_ascii_digit());
    (bin.file_name()? == LIVE_RUN_BIN_DIR
        && numbered
        && run.parent()?.file_name()? == LIVE_RUNS_DIR)
        .then(|| run.join(DRAW_PAINT_STAMPS_FILE))
}

/// Opens the new stamp files in the run folder, the onsets' only for a narrated replay, or logs and
/// returns none on failure.
pub(super) fn open() -> Option<(File, Presented)> {
    let exe = std::env::current_exe().ok();
    let Some(path) = exe.as_deref().and_then(path) else {
        tracing::warn!("the draw-timing shell isn't in a run folder; no paint stamps");
        return None;
    };
    let rest = File::create_new(path.with_file_name(DRAW_REST_STAMPS_FILE))
        .inspect_err(|error| tracing::warn!(kind = ?error.kind(), "no rest stamps file"))
        .ok()?;
    let onsets = if std::env::var_os(DRAW_NARRATED_ENV).is_some_and(|value| value == "1") {
        let onsets = File::create_new(path.with_file_name(DRAW_ONSET_STAMPS_FILE))
            .inspect_err(|error| tracing::warn!(kind = ?error.kind(), "no onset stamps file"))
            .ok()?;
        Some(onsets)
    } else {
        None
    };
    let paints = File::create_new(path)
        .inspect_err(|error| tracing::warn!(kind = ?error.kind(), "no paint stamps file"))
        .ok()?;
    let stamps = Stamps {
        rest: Some(rest),
        onsets,
        ..Stamps::default()
    };
    Some((paints, Rc::new(stamps)))
}

/// The counter and the moment it was read, or none when an interruption leaves that in doubt.
fn read(counter: fn() -> i64) -> Option<(Instant, i64)> {
    let before = Instant::now();
    let qpc = counter();
    Some((midpoint(before, Instant::now())?, qpc))
}

/// The middle of two clock reads no further apart than [`BRACKET`].
fn midpoint(before: Instant, after: Instant) -> Option<Instant> {
    let width = after.saturating_duration_since(before);
    (width <= BRACKET).then(|| before + width / 2)
}

/// For each counted paint, stamps acceptance and the age of the stage answer, and retains the
/// matching step's readiness and activation. The fourth counted paint flushes the rest rows.
pub(super) fn observe(
    presenter: &mut Presenter,
    counter: fn() -> i64,
    mut out: impl Write + 'static,
    answered: Presented,
) {
    let pid = std::process::id();
    let slot_for = |index: u32| usize::try_from(index).expect("a validated step index fits usize");
    let mut ready = [None; 4];
    let mut pending = [None; 4];
    let mut rows = [None; 4];
    presenter.observe_draw_timing(move |event| {
        match event {
            DrawTiming::Ready(key) => {
                if let Some(slot) = ready.get_mut(slot_for(key.index)) {
                    *slot = Some((key, counter()));
                }
            }
            DrawTiming::Active { key, .. } => {
                let index = slot_for(key.index);
                let watchdog = answered.watchdog.take();
                if let Some(slot) = pending.get_mut(index) {
                    let (at, qpc) = (Instant::now(), counter());
                    *slot = ready[index]
                        .take()
                        .filter(|(id, _)| *id == key)
                        .map(|(_, ready)| (key, ready, at, qpc, answered.via.get(), watchdog));
                }
            }
            _ => speech(&answered, pid, event, counter),
        }
        let (DrawTiming::Shown { key, .. }, Some(at)) = (event, answered.get()) else {
            return;
        };
        let Some((now, qpc)) = read(counter) else {
            tracing::warn!("an interrupted clock read; no paint stamp");
            return;
        };
        let lag = now.saturating_duration_since(at).as_micros();
        // shortcut: one unbuffered write per step on the UI thread, Gate fixture only.
        if let Err(error) = writeln!(
            out,
            "paint {pid} {} {} {} {qpc} {lag}",
            key.run.0, key.scene.0, key.index
        ) {
            tracing::warn!(kind = ?error.kind(), "a paint stamp wasn't written");
        }
        let index = slot_for(key.index);
        if let Some(row) = rows.get_mut(index) {
            *row = pending[index].take().filter(|(id, ..)| *id == key);
        }
        if key.index == LAST_STEP
            && let Some(mut rest) = answered.rest.as_ref()
        {
            for (step, ready, active, qpc, via, watchdog) in rows.into_iter().flatten() {
                let age = |at| active.saturating_duration_since(at).as_micros();
                let woke = u8::from(watchdog.is_some());
                let (due, fired) = watchdog.map_or((0, 0), |(d, f)| (age(d), age(f)));
                let (route, tick, frame) = match via {
                    Via::Watchdog => ("watchdog", 0, 0),
                    Via::Frame(d, f) => ("frame", age(d), age(f)),
                    Via::Other => ("other", 0, 0),
                };
                if let Err(error) = writeln!(
                    rest,
                    "rest {pid} {} {} {} {ready} {qpc} {route} {woke} {due} {fired} {tick} {frame}",
                    step.run.0, step.scene.0, step.index
                ) {
                    tracing::warn!(kind = ?error.kind(), "a rest stamp wasn't written");
                    break;
                }
            }
        }
    });
}

/// Stamps when a step's speech was predicted to start: the counter now, how long ago that was in
/// microseconds, and whether it had speech to follow at all. Then stamps that the last step's speech
/// is over.
fn speech(stamps: &Stamps, pid: u32, event: DrawTiming, counter: fn() -> i64) {
    let Some(mut out) = stamps.onsets.as_ref() else {
        return;
    };
    // shortcut: one unbuffered write per step on the UI thread, Gate fixture only.
    let written = match event {
        DrawTiming::Onset { key, at } => {
            let Some((now, qpc)) = read(counter) else {
                tracing::warn!("an interrupted clock read; no onset stamp");
                return;
            };
            let ago = at.map_or(0, |at| now.saturating_duration_since(at).as_micros());
            writeln!(
                out,
                "onset {pid} {} {} {} {qpc} {ago} {}",
                key.run.0,
                key.scene.0,
                key.index,
                u8::from(at.is_some())
            )
        }
        DrawTiming::SpeechEnded { key, .. } if key.index == LAST_STEP => writeln!(
            out,
            "ended {pid} {} {} {}",
            key.run.0, key.scene.0, key.index
        ),
        _ => return,
    };
    if let Err(error) = written {
        tracing::warn!(kind = ?error.kind(), "a speech stamp wasn't written");
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{RunId, SceneId};
    use kumochi_shell_core::presenter::DrawKey;

    use super::*;

    #[test]
    fn speech_stamps_date_each_start_and_mark_only_the_last_steps_end() {
        let dir = crate::scratch::dir("draw-onset");
        let path = dir.join("onsets");
        let stamps = Stamps::narrated(File::create_new(&path).unwrap());
        let key = |index| DrawKey {
            run: RunId(5),
            scene: SceneId(1),
            index,
        };
        let at = Instant::now().checked_sub(Duration::from_millis(30));
        let onset = |index, at| DrawTiming::Onset {
            key: key(index),
            at,
        };
        let ended = |index| DrawTiming::SpeechEnded {
            key: key(index),
            played: false,
        };
        speech(&stamps, 42, onset(1, at), || 4242);
        speech(&stamps, 42, ended(1), || 4242);
        speech(&stamps, 42, onset(2, None), || 4343);
        speech(&stamps, 42, ended(3), || 4444);
        let text = std::fs::read_to_string(&path).unwrap();
        let rows: Vec<_> = text.lines().collect();
        let ago = rows[0]
            .strip_prefix("onset 42 5 1 1 4242 ")
            .and_then(|rest| rest.strip_suffix(" 1"))
            .and_then(|ago| ago.parse::<u64>().ok());
        assert!(
            ago.is_some_and(|us| (30_000..60_000_000).contains(&us)),
            "{text:?}"
        );
        assert_eq!(rows[1..], ["onset 42 5 1 2 4343 0 0", "ended 42 5 1 3"]);
    }

    /// A counter that is interrupted before it reads.
    fn interrupted() -> i64 {
        std::thread::sleep(Duration::from_millis(1));
        4242
    }

    #[test]
    fn an_interrupted_clock_read_leaves_the_onset_missing() {
        let dir = crate::scratch::dir("draw-onset-interrupted");
        let path = dir.join("onsets");
        let stamps = Stamps::narrated(File::create_new(&path).unwrap());
        let key = DrawKey {
            run: RunId(5),
            scene: SceneId(1),
            index: 1,
        };
        let at = Some(Instant::now());
        speech(&stamps, 42, DrawTiming::Onset { key, at }, interrupted);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    }

    #[test]
    fn a_read_is_dated_by_its_middle_up_to_the_widest_bracket() {
        let before = Instant::now();
        let after = |us| before + Duration::from_micros(us);
        assert_eq!(midpoint(before, before), Some(before));
        assert_eq!(midpoint(before, after(100)), Some(after(50)));
        assert_eq!(
            midpoint(before, after(100) + Duration::from_nanos(100)),
            None
        );
    }

    #[test]
    fn stamps_go_only_beside_a_numbered_run_s_receipt() {
        let run = Path::new("app").join(LIVE_RUNS_DIR).join("1");
        let exe = run.join(LIVE_RUN_BIN_DIR).join("kumochi.exe");
        assert_eq!(path(&exe), Some(run.join(DRAW_PAINT_STAMPS_FILE)));
        for refused in [
            Path::new("app")
                .join(LIVE_RUNS_DIR)
                .join("1")
                .join("kumochi.exe"),
            Path::new("app")
                .join(LIVE_RUNS_DIR)
                .join("x1")
                .join(LIVE_RUN_BIN_DIR)
                .join("kumochi.exe"),
            Path::new("app")
                .join("runs")
                .join("1")
                .join(LIVE_RUN_BIN_DIR)
                .join("kumochi.exe"),
            PathBuf::from("kumochi.exe"),
        ] {
            assert_eq!(path(&refused), None, "{refused:?}");
        }
    }
}
