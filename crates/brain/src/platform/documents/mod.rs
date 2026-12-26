//! One component at a time, always relative to the directory that supplied the name.

use std::fs::File;
use std::io;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::documents::Skip;

/// Windows directory records lack the hard-link count checked by `open`.
pub(crate) const NAME_NEEDS_OPEN: bool = cfg!(windows);

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::{anchor, descend, list, open};
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "directory handle enumeration and parent-relative opens"
)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{anchor, descend, list, open};

#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "Darwin thread-local file provider policy")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::local_only;

#[cfg(not(target_os = "macos"))]
pub(crate) fn local_only<T>(f: impl FnOnce() -> Result<T, Skip>) -> Result<T, Skip> {
    f()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) id: u64,
    pub(crate) directory: bool,
}

/// The directory's type hint can rule out a nonmatching filename. Only
/// `inspect` can supply the identity needed for a result or an open.
pub(crate) struct Listed<'a> {
    pub(crate) name: Result<&'a str, Skip>,
    pub(crate) regular: bool,
    pub(crate) inspect: &'a dyn Fn() -> Result<Entry, Skip>,
}

type Visitor<'a> = dyn FnMut(Listed<'_>) -> ControlFlow<()> + 'a;

impl From<io::Error> for Skip {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::PermissionDenied => Self::Denied,
            io::ErrorKind::NotFound => Self::Missing,
            _ => Self::Io,
        }
    }
}

/// Require the actual long spelling, not an alias accepted by the filesystem.
pub(crate) fn lookup(parent: &File, name: &str, stop: &AtomicBool) -> Result<Entry, Skip> {
    let mut found = Err(Skip::Missing);
    list(parent, &mut |listed| {
        if stop.load(Ordering::Relaxed) {
            found = Err(Skip::Cancelled);
            return ControlFlow::Break(());
        }
        if listed.name == Ok(name) {
            found = (listed.inspect)();
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })?;
    found
}
