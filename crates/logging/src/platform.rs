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
    let leaf = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    if !valid(leaf) || leaf.len() > 192 {
        return "unknown";
    }
    let Some((start, _)) = path.rmatch_indices("crates").find(|&(i, _)| {
        (i == 0 || path[..i].ends_with(['/', '\\'])) && path[i + 6..].starts_with(['/', '\\'])
    }) else {
        return leaf;
    };
    let relative = &path[start..];
    let mut parts = relative.split(['/', '\\']).skip(1);
    if parts.next().is_some_and(valid)
        && matches!(parts.next(), Some("src" | "tests" | "build.rs"))
        && parts.all(valid)
        && relative.len() <= 192
    {
        relative
    } else {
        leaf
    }
}
