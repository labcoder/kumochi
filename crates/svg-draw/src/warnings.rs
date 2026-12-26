//! Counts what the renderer warns about. It reports most of what it leaves out only through
//! `log`, and its messages quote the SVG, so they are counted and never formatted or kept.

use std::cell::Cell;
use std::sync::OnceLock;

use log::{Level, LevelFilter, Log, Metadata, Record, SetLoggerError};

#[expect(
    clippy::as_conversions,
    reason = "a const comparison of the levels' own order"
)]
const _: () = assert!(
    log::STATIC_MAX_LEVEL as usize >= LevelFilter::Warn as usize,
    "a build that strips warnings would hide what the renderer leaves out"
);

thread_local! {
    static HEARD: Cell<usize> = const { Cell::new(0) };
}

struct Counter;

impl Log for Counter {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= Level::Warn
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            HEARD.set(HEARD.get().saturating_add(1));
        }
    }

    fn flush(&self) {}
}

/// Runs `work` and counts the warnings it gave on this thread. None when another logger has this
/// process, since nothing would be counted.
pub(crate) fn counted<T>(work: impl FnOnce() -> T) -> Option<(T, usize)> {
    static SET: OnceLock<Result<(), SetLoggerError>> = OnceLock::new();
    SET.get_or_init(|| {
        log::set_logger(&Counter).inspect(|()| log::set_max_level(LevelFilter::Warn))
    })
    .as_ref()
    .ok()?;
    HEARD.set(0);
    let done = work();
    Some((done, HEARD.get()))
}

/// Runs `work` without counting its warnings.
pub(crate) fn uncounted<T>(work: impl FnOnce() -> T) -> T {
    let before = HEARD.get();
    let done = work();
    HEARD.set(before);
    done
}
