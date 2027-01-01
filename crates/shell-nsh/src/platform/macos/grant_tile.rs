//! Kumochi's row in the permission helper: the app's icon and name, as a row of System Settings'
//! list shows them. A drag lifts them out as its picture and carries a reference to the running
//! bundle; they come back when the drag ends. How it fits: docs/development/permissions.md.

#![expect(
    unsafe_code,
    reason = "the AppKit drag view, image and loaded executable identity"
)]

use std::cell::RefCell;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::rc::Rc;
use std::sync::OnceLock;

use kumochi_protocol::constants::{AppleIds, ProductIdentity};
use kumochi_shell_core::platform::macos::settings_window::reduce_motion;
use nsh_core::JsonValue;
use nsh_platform_macos::objc2::rc::Retained;
use nsh_platform_macos::objc2::runtime::{NSObject, ProtocolObject};
use nsh_platform_macos::objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
};
use nsh_platform_macos::objc2_app_kit::{
    NSApplication, NSColor, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSEvent, NSImage, NSImageView, NSResponder, NSTextField, NSView,
};
use nsh_platform_macos::objc2_foundation::{
    NSArray, NSBundle, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL, ns_string,
};
use nsh_platform_macos::{ComponentContext, Components, NativeComponent};
use rustix::fs::{Mode, fstat, open};

use crate::platform::{GRANT_TILE, GRANT_TILE_ENDED, GRANT_TILE_INK};

mod identity;
use identity::{DIRECTORY, FileId};

static SOURCE: OnceLock<Retained<NSURL>> = OnceLock::new();

thread_local! {
    static DRAGGING: RefCell<Option<Retained<Tile>>> = const { RefCell::new(None) };
}

pub(super) fn prepare() -> bool {
    if SOURCE.get().is_none()
        && let Some(source) = source()
    {
        drop(SOURCE.set(source));
    }
    SOURCE.get().is_some()
}

fn source() -> Option<Retained<NSURL>> {
    let bundle = NSBundle::mainBundle();
    let id = bundle.bundleIdentifier()?;
    bind(
        ProductIdentity::ACTIVE,
        &id,
        &bundle.bundleURL(),
        FileId::running_image()?,
    )
}

fn bind(
    edition: ProductIdentity,
    id: &NSString,
    bundle: &NSURL,
    running: FileId,
) -> Option<Retained<NSURL>> {
    let ids = AppleIds::admitted(edition)?;
    if !id.isEqualToString(&NSString::from_str(ids.shell))
        || !bundle.isFileURL()
        || !bundle.pathExtension()?.isEqualToString(ns_string!("app"))
    {
        return None;
    }
    let named = bundle.path()?.to_string();
    let directory = open(named.as_str(), DIRECTORY, Mode::empty()).ok()?;
    bind_directory(&directory, running)
}

fn bind_directory(directory: &OwnedFd, running: FileId) -> Option<Retained<NSURL>> {
    if FileId::bundle_image(directory)? != running {
        return None;
    }
    // fd(4): this name refers to the held descriptor, not the bundle's launch path.
    let path = NSString::from_str(&format!("/dev/fd/{}", directory.as_raw_fd()));
    let reference = NSURL::fileURLWithPath_isDirectory(&path, true).fileReferenceURL()?;
    let text = reference.absoluteString()?.to_string();
    let inode = fstat(directory).ok()?.st_ino;
    (reference.isFileReferenceURL() && leaf_reference(&text, inode)).then_some(reference)
}

fn leaf_reference(text: &str, inode: u64) -> bool {
    // shortcut: refuse unrecognized or partial file references until Foundation exposes a leaf identity API.
    let Some(token) = text.strip_prefix("file:///.file/id=") else {
        return false;
    };
    let Some((volume, item)) = token.strip_suffix('/').unwrap_or(token).split_once('.') else {
        return false;
    };
    !volume.is_empty() && volume.bytes().all(|b| b.is_ascii_digit()) && item == inode.to_string()
}

pub(super) fn register(components: &Components, mtm: MainThreadMarker) {
    components.register(
        GRANT_TILE,
        Rc::new(move |context| Box::new(TileView(Tile::new(context, mtm)))),
    );
}

struct TileView(Retained<Tile>);

impl NativeComponent for TileView {
    fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.0.clone())
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        let channel = |index| value?.get(index)?.as_f64();
        if name == GRANT_TILE_INK
            && let (Some(r), Some(g), Some(b), Some(a)) =
                (channel(0), channel(1), channel(2), channel(3))
        {
            let ink = NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, a);
            self.0.ivars().name.setTextColor(Some(&ink));
        }
    }
}

struct Parts {
    context: ComponentContext,
    /// The icon and the name, which a drag hides until it ends.
    lifts: Retained<NSView>,
    icon: Retained<NSImageView>,
    name: Retained<NSTextField>,
}

/// The icon's side and where it and the name start in points, which puts them where System
/// Settings' list puts a row's.
const ICON: f64 = 24.0;
const ICON_X: f64 = 6.0;
const NAME_X: f64 = 36.0;

define_class!(
    // SAFETY: matches the NSView ancestry and its AppKit event signatures.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Parts]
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
                if let Some(window) = self.window() {
                    window.setIgnoresMouseEvents(false);
                }
                self.ivars().lifts.setHidden(false);
                self.ivars().context.emit(GRANT_TILE_ENDED, JsonValue::Null);
            }
        }
    }

    impl Tile {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        // The row is one drag surface: its icon and name take no press of their own.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            self.mouse_inRect(point, self.frame())
                .then(|| Retained::into_super(self.retain()))
        }

        // NSH sizes the row up from nothing, which springs and struts don't come back from.
        #[unsafe(method(resizeSubviewsWithOldSize:))]
        fn resize_subviews(&self, _old: NSSize) {
            self.arrange();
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
    fn new(context: ComponentContext, mtm: MainThreadMarker) -> Retained<Self> {
        let icon = NSImageView::new(mtm);
        icon.setImage(
            NSApplication::sharedApplication(mtm)
                .applicationIconImage()
                .as_deref(),
        );
        let name = NSTextField::labelWithString(
            &NSString::from_str(ProductIdentity::ACTIVE.display_name),
            mtm,
        );
        let lifts = NSView::new(mtm);
        lifts.addSubview(&icon);
        lifts.addSubview(&name);
        let view = Self::alloc(mtm).set_ivars(Parts {
            context,
            lifts,
            icon,
            name,
        });
        // SAFETY: initializes the allocated NSView subclass.
        let view: Retained<Self> = unsafe { msg_send![super(view), init] };
        view.addSubview(&view.ivars().lifts);
        view
    }

    /// Puts the icon and the name at the row's left, each in the middle of its height.
    fn arrange(&self) {
        let Parts {
            lifts, icon, name, ..
        } = self.ivars();
        let row = self.bounds();
        let middle = |height: f64| (row.size.height - height) / 2.0;
        let line = name.fittingSize().height;
        lifts.setFrame(row);
        icon.setFrame(NSRect::new(
            NSPoint::new(ICON_X, middle(ICON)),
            NSSize::new(ICON, ICON),
        ));
        name.setFrame(NSRect::new(
            NSPoint::new(NAME_X, middle(line)),
            NSSize::new((row.size.width - NAME_X - ICON_X).max(0.0), line),
        ));
    }

    /// The row as it shows now, for the drag to carry.
    fn picture(&self) -> Option<Retained<NSImage>> {
        let bounds = self.bounds();
        let pixels = self.bitmapImageRepForCachingDisplayInRect(bounds)?;
        self.cacheDisplayInRect_toBitmapImageRep(bounds, &pixels);
        let picture = NSImage::initWithSize(NSImage::alloc(), bounds.size);
        picture.addRepresentation(&pixels);
        Some(picture)
    }

    fn drag(&self, event: &NSEvent) {
        if self.isHiddenOrHasHiddenAncestor()
            || !self.window().is_some_and(|window| window.isVisible())
            || DRAGGING.with_borrow(Option::is_some)
        {
            return;
        }
        let Some(url) = SOURCE.get() else {
            return;
        };
        let Some(picture) = self.picture() else {
            return;
        };
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            ProtocolObject::from_ref(&**url),
        );
        // SAFETY: AppKit accepts an NSImage as the dragging item's frame contents.
        unsafe {
            item.setDraggingFrame_contents(self.bounds(), Some(&picture));
        }
        DRAGGING.with_borrow_mut(|dragging| *dragging = Some(self.retain()));
        let session = self.beginDraggingSessionWithItems_event_source(
            &NSArray::from_retained_slice(&[item]),
            event,
            ProtocolObject::from_ref(self),
        );
        // A drag that isn't taken slides its picture home, unless Reduce Motion is on.
        session.setAnimatesToStartingPositionsOnCancelOrFail(!reduce_motion());
        // A drag resting over a window that isn't key springs it forward, and its app with it:
        // until this one ends, the helper's window lets the pointer through to System Settings.
        if let Some(window) = self.window() {
            window.setIgnoresMouseEvents(true);
        }
        self.ivars().lifts.setHidden(true);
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
mod tests;
