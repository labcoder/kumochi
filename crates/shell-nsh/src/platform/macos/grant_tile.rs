#![expect(unsafe_code, reason = "the AppKit drag view and its drag image")]

use std::cell::RefCell;
use std::rc::Rc;

use kumochi_protocol::constants::AppleIds;
use nsh_core::JsonValue;
use nsh_platform_macos::objc2::rc::Retained;
use nsh_platform_macos::objc2::runtime::{NSObject, ProtocolObject};
use nsh_platform_macos::objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
};
use nsh_platform_macos::objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSEvent, NSResponder, NSView,
};
use nsh_platform_macos::objc2_foundation::{
    NSArray, NSBundle, NSObjectProtocol, NSPoint, NSRect, NSSize, NSURL, ns_string,
};
use nsh_platform_macos::{ComponentContext, Components, NativeComponent};

use crate::platform::{GRANT_TILE, GRANT_TILE_ENDED};

thread_local! {
    static DRAGGING: RefCell<Option<Retained<Tile>>> = const { RefCell::new(None) };
}

pub(super) fn bundle_url() -> Option<Retained<NSURL>> {
    let bundle = NSBundle::mainBundle();
    if !bundle.bundleIdentifier()?.isEqualToString(
        &nsh_platform_macos::objc2_foundation::NSString::from_str(AppleIds::DEV.shell),
    ) {
        return None;
    }
    let url = bundle.bundleURL();
    (url.isFileURL() && url.pathExtension()?.isEqualToString(ns_string!("app"))).then_some(url)
}

pub(super) fn register(components: &Components, mtm: MainThreadMarker) {
    components.register(
        GRANT_TILE,
        Rc::new(move |context| {
            let view = Tile::alloc(mtm).set_ivars(context);
            // SAFETY: initializes the allocated NSView subclass with its empty initial frame.
            let view: Retained<Tile> =
                unsafe { msg_send![super(view), initWithFrame: NSRect::ZERO] };
            Box::new(TileView(view))
        }),
    );
}

struct TileView(Retained<Tile>);

impl NativeComponent for TileView {
    fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.0.clone())
    }

    fn set_prop(&mut self, _name: &str, _value: Option<&JsonValue>) {}
}

define_class!(
    // SAFETY: matches the NSView ancestry and its AppKit event signatures.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ComponentContext]
    #[name = "GrantTileView"]
    struct Tile;

    // SAFETY: NSView conforms through NSObject.
    unsafe impl NSObjectProtocol for Tile {}

    // SAFETY: both callbacks use AppKit's signatures and run on the main thread.
    unsafe impl NSDraggingSource for Tile {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operations(&self, _session: &NSDraggingSession, context: NSDraggingContext) -> NSDragOperation {
            operations(context)
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _session: &NSDraggingSession, _point: NSPoint, _operation: NSDragOperation) {
            let source = DRAGGING.with_borrow_mut(|held| {
                if std::ptr::eq(held.as_deref()?, self) {
                    held.take()
                } else {
                    None
                }
            });
            if source.is_some() {
                self.ivars().emit(GRANT_TILE_ENDED, JsonValue::Null);
            }
        }
    }

    impl Tile {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.drag(event);
        }
    }
);

impl Tile {
    fn drag(&self, event: &NSEvent) {
        if self.isHiddenOrHasHiddenAncestor()
            || !self.window().is_some_and(|window| window.isVisible())
            || DRAGGING.with_borrow(Option::is_some)
        {
            return;
        }
        let Some(url) = bundle_url() else {
            return;
        };
        let Some(image) = NSApplication::sharedApplication(self.mtm()).applicationIconImage()
        else {
            return;
        };
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            ProtocolObject::from_ref(&*url),
        );
        let at = self.convertPoint_fromView(event.locationInWindow(), None);
        // SAFETY: AppKit accepts an NSImage as the dragging item's frame contents.
        unsafe {
            item.setDraggingFrame_contents(
                NSRect::new(
                    NSPoint::new(at.x - 16.0, at.y - 16.0),
                    NSSize::new(32.0, 32.0),
                ),
                Some(&image),
            );
        }
        DRAGGING.with_borrow_mut(|dragging| *dragging = Some(self.retain()));
        self.beginDraggingSessionWithItems_event_source(
            &NSArray::from_retained_slice(&[item]),
            event,
            ProtocolObject::from_ref(self),
        );
    }
}

fn operations(context: NSDraggingContext) -> NSDragOperation {
    if context == NSDraggingContext::OutsideApplication {
        NSDragOperation::Copy
    } else {
        NSDragOperation::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tile_only_offers_copy_to_another_application() {
        assert_eq!(
            operations(NSDraggingContext::OutsideApplication),
            NSDragOperation::Copy
        );
        assert_eq!(
            operations(NSDraggingContext::WithinApplication),
            NSDragOperation::None
        );
    }
}
