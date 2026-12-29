//! What Kumochi says in Windows' own box when no window of its own can be trusted to open: the
//! brain beside it is another build, because an install stopped between the two programs, or its
//! data folder is refused before anything starts.

use kumochi_protocol::constants;
use windows::Win32::UI::WindowsAndMessaging::{
    IDOK, MB_ICONERROR, MB_OK, MB_OKCANCEL, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE, MessageBoxW,
};
use windows::core::HSTRING;

/// Shows `sentence` in Windows' own box with OK and Cancel, and waits: whether OK was chosen.
pub(super) fn ask(sentence: &str) -> bool {
    show(sentence, MB_OKCANCEL) == IDOK
}

/// Shows `sentence` in Windows' own box with OK alone, and waits for it.
pub(super) fn tell(sentence: &str) {
    show(sentence, MB_OK);
}

fn show(sentence: &str, buttons: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let (sentence, title) = (
        HSTRING::from(sentence),
        HSTRING::from(constants::DISPLAY_NAME),
    );
    // SAFETY: both strings are valid for the call, and the box has no owner window.
    unsafe { MessageBoxW(None, &sentence, &title, buttons | MB_ICONERROR) }
}
