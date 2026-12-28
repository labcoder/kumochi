//! What Kumochi says when the brain beside it is another build: an install stopped between the
//! two programs, so no window of Kumochi's own can be trusted to open.

use kumochi_protocol::constants;
use windows::Win32::UI::WindowsAndMessaging::{IDOK, MB_ICONERROR, MB_OKCANCEL, MessageBoxW};
use windows::core::HSTRING;

/// Shows `sentence` in Windows' own box with OK and Cancel, and waits: whether OK was chosen.
pub(super) fn ask(sentence: &str) -> bool {
    let (sentence, title) = (
        HSTRING::from(sentence),
        HSTRING::from(constants::DISPLAY_NAME),
    );
    // SAFETY: both strings are valid for the call, and the box has no owner window.
    let chosen = unsafe { MessageBoxW(None, &sentence, &title, MB_OKCANCEL | MB_ICONERROR) };
    chosen == IDOK
}
