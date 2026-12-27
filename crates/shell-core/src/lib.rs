//! What Kumochi's shell knows and decides, apart from how it is drawn. No UI framework is in
//! this crate's dependency tree; `cargo xtask check-core` holds that.
#![expect(
    missing_docs,
    missing_debug_implementations,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    reason = "these models became public by moving out of the shell; they get docs and Debug \
              when the controller's public surface is designed"
)]

#[cfg(all(feature = "first-light", not(debug_assertions)))]
compile_error!("first light is a debug-only route");

#[cfg(all(feature = "key-paste-acceptance", not(debug_assertions)))]
compile_error!("key paste acceptance is a debug-only route");

#[cfg(all(feature = "key-submission-acceptance", not(debug_assertions)))]
compile_error!("key submission acceptance is a debug-only route");

#[cfg(test)]
#[path = "../../scene/tests/support/allocation.rs"]
#[expect(
    dead_code,
    reason = "shared allocator helpers serve several test binaries"
)]
mod allocation;

#[cfg(test)]
#[path = "../../../tests/support/scratch.rs"]
mod scratch;

pub mod accounts;
pub mod app_switch;
pub mod attach;
pub mod button;
pub mod chat_notice;
pub mod claude_accounts;
pub mod clip;
pub mod connections;
pub mod credential;
pub mod custody;
pub mod drawing;
pub mod escape;
pub mod github_connections;
pub mod grants;
pub mod input;
pub mod instance;
pub mod key_paste;
pub mod link;
pub mod logging;
pub mod mermaid_svg;
pub mod onboarding;
pub mod picker;
pub mod platform;
pub mod presence;
pub mod presenter;
pub mod runs;
pub mod settings;
pub mod sign_in_mark;
pub mod speaker;
pub mod startup;
pub mod strings;
pub mod svg_check;
pub mod svg_draw;
pub mod tasks;
pub mod threads;
pub mod voice;
mod worker;

/// Pins the two constants: the brain's helper target ends half a second before the shell's Quit
/// grace. It checks the budget only, not how long a teardown takes.
#[cfg(all(test, any(windows, target_os = "macos")))]
#[test]
fn the_brains_helper_retirement_ends_inside_the_shells_quit_grace() {
    let margin = std::time::Duration::from_millis(500);
    assert_eq!(kumochi_brain::HELPER_TARGET + margin, link::QUIT_TIMEOUT);
}
