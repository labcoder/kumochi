#[cfg(target_os = "macos")]
#[path = "entry.rs"]
mod entry;

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "reads this process's signature, entitlements and process limit"
)]
mod macos;

#[cfg(target_os = "macos")]
pub(crate) use macos::{admit_picture, picture_fonts, run};

#[cfg(not(target_os = "macos"))]
pub(crate) fn run() -> std::process::ExitCode {
    std::process::ExitCode::from(69)
}
