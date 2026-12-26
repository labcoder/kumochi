#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "reads this process's signature and App Sandbox home"
)]
mod macos;

#[cfg(target_os = "macos")]
pub(crate) use macos::run;

#[cfg(not(target_os = "macos"))]
pub(crate) fn run() -> std::process::ExitCode {
    std::process::ExitCode::from(69)
}
