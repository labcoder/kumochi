//! Panic capture and the Mac's admitted log sink.

use std::panic::Location;
use std::path::Path;

#[cfg(any(windows, target_os = "macos"))]
mod crash;

#[cfg(all(test, any(windows, target_os = "macos")))]
#[path = "../../../tests/support/scratch.rs"]
#[expect(
    clippy::print_stderr,
    reason = "the shared fixture reports cleanup failures during unwind"
)]
mod scratch;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::Logger;

#[cfg(any(windows, target_os = "macos"))]
pub use crash::{claim_panics, system_version};

#[cfg(not(any(windows, target_os = "macos")))]
/// No native panic records on this target.
pub const fn claim_panics(_: &Path) -> bool {
    false
}

#[cfg(not(any(windows, target_os = "macos")))]
/// No native version reader on this target.
pub fn system_version() -> String {
    "unknown".to_owned()
}

/// Installs location-only panic logging. Only the two main detached logs also get a record.
pub fn install_panic_hook(
    #[cfg_attr(
        not(windows),
        expect(unused_variables, reason = "only Windows runs detached")
    )]
    log: Option<(&Path, &str)>,
) {
    #[cfg(windows)]
    let record = log.and_then(|(logs, prefix)| {
        let record = crash::Recorder::new(prefix)?;
        let folder = kumochi_storage::existing_product_folder(logs).ok()?;
        let id = kumochi_storage::checked::file_id(&folder).ok()?;
        Some((record, logs.to_owned(), id))
    });
    std::panic::set_hook(Box::new(move |info| {
        #[cfg(windows)]
        if let Some((record, logs, id)) = &record
            && !record.write(info.location(), |role, bytes| {
                kumochi_storage::save_panic(logs, *id, role, bytes).is_ok()
            })
        {
            tracing::error!("panic record unavailable");
        }
        tracing::error!(location = %location(info.location()), "panic");
    }));
}

pub(crate) fn location(at: Option<&Location<'_>>) -> String {
    at.map_or_else(
        || "unknown".to_owned(),
        |at| format!("{}:{}", source(at.file()), at.line()),
    )
}

fn source(path: &str) -> &str {
    let sep = ['/', '\\'];
    let valid = |s: &str| {
        s.len() <= 192
            && !s.split(sep).any(|p| matches!(p, "" | "." | ".."))
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./\\".contains(&b))
    };
    let mut rest = path;
    while let Some((dir, name)) = rest.rsplit_once(sep) {
        if matches!(name, "src" | "tests" | "build.rs") {
            let relative = &path[dir.rfind(sep).map_or(0, |i| i + 1)..];
            let parent = dir.rsplit(sep).nth(1).unwrap_or_default();
            if parent != "home" && !parent.eq_ignore_ascii_case("users") && valid(relative) {
                return relative;
            }
            break;
        }
        rest = dir;
    }
    let leaf = path.rsplit(sep).next().unwrap_or_default();
    if valid(leaf) { leaf } else { "unknown" }
}
