//! System Settings' Privacy & Security panes, each opened by its fixed link. Opening one changes
//! no permission: only the person can, there. Apple publishes no list of anchors, and a wrong one
//! still opens System Settings. Input Monitoring's, the microphone's and Screen Recording's were
//! seen landing on their panes on macOS 26.5.1; the other apps' pane wasn't, on any macOS.

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};

use super::permission::{Permission, read};

/// A pane with a list of apps, where only the person can add or turn on Kumochi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Microphone,
    InputMonitoring,
    /// Reading and using other apps, whatever this macOS calls its pane.
    Control,
    /// Screen & System Audio Recording.
    ScreenRecording,
}

/// Input Monitoring's list.
const INPUT_MONITORING: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent";
/// The list of apps that may read and use other apps.
const CONTROL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
/// The list of apps that may record the screen.
const SCREEN_RECORDING: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
/// The Microphone pane's switches.
const MICROPHONE: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

/// Opens `link` in System Settings; false when no handler took it. Any thread: Apple documents
/// `openURL` as safe from any thread since macOS 10.6, so the microphone row's worker calls it.
pub(crate) fn open(link: &str) -> bool {
    NSURL::URLWithString(&NSString::from_str(link))
        .is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url))
}

/// Opens `pane`'s list. False when nothing opened.
pub fn open_pane(pane: Pane) -> bool {
    open(match pane {
        Pane::Microphone => return open_microphone(),
        Pane::InputMonitoring => INPUT_MONITORING,
        Pane::Control => CONTROL,
        Pane::ScreenRecording => SCREEN_RECORDING,
    })
}

/// Opens the Microphone pane only while access reads denied afresh, where the person's switch is
/// the one way back; never prompts. False when access isn't denied, or can't be read, or nothing
/// opened.
pub fn open_microphone() -> bool {
    read() == Some(Permission::Denied) && open(MICROPHONE)
}
