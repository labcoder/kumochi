//! An opt-in check of the production focus operation on `AppKit`'s main thread.

#[cfg(target_os = "macos")]
mod focus;

fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args().any(|arg| arg == "--appkit") {
        check();
    }
}

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "the AppKit fixture delivers text to its own responder"
)]
fn check() {
    use nsh_platform_macos::objc2::{MainThreadMarker, MainThreadOnly};
    use nsh_platform_macos::objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSPanel,
        NSTextInputClient, NSTextView, NSView, NSWindowStyleMask,
    };
    use nsh_platform_macos::objc2_foundation::{NSPoint, NSRange, NSRect, NSSize, NSString};

    let mtm = MainThreadMarker::new().expect("the AppKit check runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    assert!(
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory),
        "the fixture must not activate a regular app"
    );
    let frame = NSRect::new(NSPoint::new(160.0, 160.0), NSSize::new(320.0, 180.0));
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::Titled | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    let root = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let left = NSRect::new(NSPoint::new(4.0, 4.0), NSSize::new(144.0, 160.0));
    let right = NSRect::new(NSPoint::new(164.0, 4.0), NSSize::new(144.0, 160.0));
    let other = NSTextView::initWithFrame(NSTextView::alloc(mtm), left);
    let composer = NSTextView::initWithFrame(NSTextView::alloc(mtm), right);
    root.addSubview(&other);
    root.addSubview(&composer);
    panel.setContentView(Some(&root));
    panel.orderFrontRegardless();
    assert!(
        panel.makeFirstResponder(Some(&other)),
        "the composer must not already hold focus"
    );
    assert_eq!(
        focus::take(&panel, Some(&composer)),
        Some(true),
        "the composer is focused on the turn that keys the panel"
    );

    let field = panel
        .firstResponder()
        .and_then(|view| view.downcast::<NSTextView>().ok())
        .expect("a text field gets input before engine admission");
    let selection = NSRange::new(0, 0);
    let letter = NSString::from_str("x");
    // SAFETY: a live NSTextView on the main thread with a range in its empty text.
    unsafe { field.insertText_replacementRange(&letter, selection) };
    assert_eq!(
        composer.string().to_string(),
        "x",
        "the composer gets the input"
    );
    assert_eq!(other.string().to_string(), "", "the old responder does not");

    let marked = NSString::from_str("か");
    // SAFETY: a live NSTextView on the main thread, inserting after its one UTF-16 character.
    unsafe {
        field.setMarkedText_selectedRange_replacementRange(&marked, selection, NSRange::new(1, 0));
    };
    assert!(field.hasMarkedText(), "the composition was started");
    assert!(
        focus::holds(&panel, &composer),
        "the responder is read back"
    );
    assert!(
        field.hasMarkedText(),
        "confirming focus must not end composition"
    );
    panel.orderOut(None);
    panel.close();
}
