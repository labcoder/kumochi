#[cfg(target_os = "macos")]
#[path = "entry.rs"]
mod entry;

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "checks this process's grants, resource limits and parent exit"
)]
mod macos;

#[cfg(target_os = "macos")]
pub(crate) use macos::{admit_picture, picture_fonts, run};

#[cfg(not(target_os = "macos"))]
pub(crate) fn run() -> std::process::ExitCode {
    std::process::ExitCode::from(69)
}
