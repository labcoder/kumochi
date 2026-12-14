//! The Gate draw-timing fixture's accepted-paint stamps: one content-free row for each step the
//! presenter accepts as shown, written beside the brain's receipt for `xtask gate draw-timing --nsh`.

use std::cell::Cell;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use kumochi_protocol::constants::{DRAW_PAINT_STAMPS_FILE, LIVE_RUN_BIN_DIR, LIVE_RUNS_DIR};
use kumochi_shell_core::presenter::{DrawTiming, Presenter};

/// When the stage answered the presented frame whose paint the owner is counting now; none
/// outside that count, so a step accepted anywhere else gets no row.
pub(super) type Presented = Rc<Cell<Option<Instant>>>;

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

/// The new stamps file beside this shell's run, or none, logged, when it can't be made.
pub(super) fn open() -> Option<File> {
    let exe = std::env::current_exe().ok();
    let Some(path) = exe.as_deref().and_then(path) else {
        tracing::warn!("the draw-timing shell isn't in a run folder; no paint stamps");
        return None;
    };
    File::create_new(path)
        .inspect_err(|error| tracing::warn!(kind = ?error.kind(), "no paint stamps file"))
        .ok()
}

/// Writes `paint <pid> <run> <scene> <index> <qpc> <lag_us>` to `out` for each step the presenter
/// accepts while `answered` holds a frame's answer: `counter` read at acceptance, and the
/// microseconds since that answer, which the reader takes off to find the paint.
pub(super) fn observe(
    presenter: &mut Presenter,
    counter: fn() -> i64,
    mut out: impl Write + 'static,
    answered: Presented,
) {
    let pid = std::process::id();
    presenter.observe_draw_timing(move |event| {
        let (DrawTiming::Shown { key, .. }, Some(at)) = (event, answered.get()) else {
            return;
        };
        let (now, qpc) = (Instant::now(), counter());
        let lag = now.saturating_duration_since(at).as_micros();
        // shortcut: one unbuffered write per step on the UI thread, Gate fixture only.
        if let Err(error) = writeln!(
            out,
            "paint {pid} {} {} {} {qpc} {lag}",
            key.run.0, key.scene.0, key.index
        ) {
            tracing::warn!(kind = ?error.kind(), "a paint stamp wasn't written");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
