//! Finding Claude Code: only the native installer's paths under the user's profile, never `PATH`.

#[cfg(any(test, windows))]
use std::ffi::OsStr;
#[cfg(any(test, windows))]
use std::path::{Path, PathBuf};

use kumochi_protocol::message::ClaudeVersion;

/// Why no usable install was found. It carries no path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FindError {
    /// None of the paths holds a file.
    NotFound,
    /// A path isn't an admitted native install.
    #[cfg_attr(
        not(any(test, windows, target_os = "macos")),
        expect(dead_code, reason = "no native Claude Code discovery")
    )]
    Shim,
    /// The native image couldn't be verified against the vendor.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "only Mac discovery verifies a vendor signature")
    )]
    Untrusted,
}

/// Finds a candidate under the supplied profile, not permission to launch it.
#[cfg(any(test, windows))]
pub(crate) fn locate(profile: &Path) -> Result<PathBuf, FindError> {
    crate::platform::locate_claude(profile)
}

#[cfg(any(test, windows))]
pub(crate) fn locate_in(profile: &Path, paths: &[&str]) -> Result<PathBuf, FindError> {
    for relative in paths {
        let path = profile.join(relative);
        let native = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
            && !path.components().any(|part| {
                part.as_os_str()
                    .eq_ignore_ascii_case(OsStr::new("node_modules"))
            });
        if !native {
            return Err(FindError::Shim);
        }
        if path.is_file() {
            return Ok(path);
        }
    }
    Err(FindError::NotFound)
}

/// `claude --version`'s output: the version is its first word, as in `2.1.306 (Claude Code)`.
pub(crate) fn parse_version(stdout: &[u8]) -> Option<ClaudeVersion> {
    let text = std::str::from_utf8(stdout).ok()?;
    text.split_ascii_whitespace().next()?.parse().ok()
}

#[cfg(test)]
mod tests;
