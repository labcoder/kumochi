//! One macOS drawing or sealing request. No brain startup, store or logger.

mod platform;

fn main() -> std::process::ExitCode {
    platform::run()
}
