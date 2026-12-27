//! Screen Recording as macOS tells this process, through CoreGraphics' documented calls (macOS
//! 10.15 and later). Access alone captures nothing: the brain's worker reads it again, for
//! itself, right before each capture. How it fits: docs/development/permissions.md.

use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};

use crate::grants::Access;

/// Whether macOS lets this process record the screen now; any thread, never prompts.
pub fn access() -> Access {
    if CGPreflightScreenCaptureAccess() {
        Access::On
    } else {
        Access::Off
    }
}

/// Asks macOS, which shows its own alert at most once. Only a person's press calls this. Its
/// answer isn't kept: false can come before the person decides, so it's no refusal.
pub fn request() {
    CGRequestScreenCaptureAccess();
}
