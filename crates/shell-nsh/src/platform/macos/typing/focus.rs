use nsh_platform_macos::objc2_app_kit::{NSTextView, NSWindow};

pub(super) fn take(window: &NSWindow, editor: Option<&NSTextView>) -> Option<bool> {
    window.makeKeyWindow();
    if !window.isKeyWindow() {
        return None;
    }
    Some(editor.is_some_and(|editor| {
        if !holds(window, editor) && editor.isEditable() {
            window.makeFirstResponder(Some(editor));
        }
        holds(window, editor)
    }))
}

pub(super) fn holds(window: &NSWindow, editor: &NSTextView) -> bool {
    window
        .firstResponder()
        .and_then(|responder| responder.downcast::<NSTextView>().ok())
        .as_deref()
        == Some(editor)
}
