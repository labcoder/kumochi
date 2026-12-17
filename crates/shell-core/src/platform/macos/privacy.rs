//! System Settings' Privacy & Security panes, each opened by its fixed link. Opening one changes
//! no permission: only the person can, there. Apple publishes no list of anchors, and a wrong one
//! still opens System Settings, so each link here was seen landing on its pane on macOS 26.5.1.

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};

use super::permission::{Permission, read};

/// Input Monitoring's list.
const INPUT_MONITORING: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent";
/// The Microphone pane's switches.
const MICROPHONE: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

/// Opens `link` in System Settings; false when no handler took it. Any thread: Apple documents
/// `openURL` as safe from any thread since macOS 10.6, so the microphone row's worker calls it.
pub(crate) fn open(link: &str) -> bool {
    NSURL::URLWithString(&NSString::from_str(link))
        .is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url))
}

/// Opens Input Monitoring's list, where only the person can add or turn on Kumochi. False when
/// nothing opened.
pub fn open_input_monitoring() -> bool {
    open(INPUT_MONITORING)
}

/// Opens the Microphone pane only while access reads denied afresh, where the person's switch is
/// the one way back; never prompts. False when access isn't denied, or can't be read, or nothing
/// opened.
pub fn open_microphone() -> bool {
    read() == Some(Permission::Denied) && open(MICROPHONE)
}
