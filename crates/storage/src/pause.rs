//! Test pauses at named paths, shared by every platform adapter and the brain's own pause points.

use std::path::{Path, PathBuf};

/// A hook a protected walk or model write runs once, when it reaches its path.
type Pause = (PathBuf, Box<dyn FnOnce() + Send>);

static PAUSES: std::sync::Mutex<Vec<Pause>> = std::sync::Mutex::new(Vec::new());

/// Runs `hook` once, when the deletion walk has checked the folder at `path` and before it lists
/// what's in it, when a new model partial at `path` is created and before it's locked, or when a
/// caller's own pause point at `path` runs. The first caller on any thread takes it. The Mac's
/// walk pauses only at the folder it was asked to delete, once the folder it's in is held.
pub fn pause_after_check(path: PathBuf, hook: Box<dyn FnOnce() + Send>) {
    PAUSES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((path, hook));
}

#[doc(hidden)]
pub fn paused(path: &Path) {
    let hook = {
        let mut pauses = PAUSES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let at = pauses.iter().position(|(paused, _)| paused == path);
        at.map(|at| pauses.swap_remove(at).1)
    };
    if let Some(hook) = hook {
        hook();
    }
}
