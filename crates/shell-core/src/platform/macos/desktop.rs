//! The Mac desktop as the presence reads it: Quartz's active displays, the primary display's
//! visible frame and the pointer, mapped by [`Desktop`] onto physical pixels, each display at its
//! own integer scale, and the watches on its changes, on which of this app's windows is key or
//! shows and on Reduce Transparency.

use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, PhysicalRect};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, Message};
use objc2_app_kit::{
    NSApplicationDidChangeScreenParametersNotification, NSScreen, NSWindow,
    NSWindowDidBecomeKeyNotification, NSWindowDidChangeOcclusionStateNotification,
    NSWindowDidResignKeyNotification, NSWindowOcclusionState, NSWorkspace,
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
};
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayIsInMirrorSet, CGDisplayMode, CGError,
    CGEvent, CGGetActiveDisplayList,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNotificationName, NSOperationQueue,
};

use crate::presence::desktop::{Desktop, Screen, UnsupportedLayout, steady};
use crate::presence::geometry::peek::DockArea;

/// The screen worker's limit: a list that fills it may be cut short, so it's refused, as the worker
/// refuses it.
const MAX_DISPLAYS: usize = 16;

/// Why the desktop can't be placed onto.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unreadable {
    /// Quartz couldn't list the displays, or listed as many as it was asked to read.
    #[error("Quartz couldn't list the displays")]
    Displays,
    /// `AppKit` lists no screen.
    #[error("AppKit lists no screen")]
    NoScreen,
    /// `AppKit`'s primary screen isn't Quartz's primary display: its cached frames lag a change.
    #[error("AppKit's primary screen doesn't match Quartz's")]
    Lagging,
    #[error(transparent)]
    Layout(#[from] UnsupportedLayout),
}

/// The primary display's [`WorkArea`], read now. `AppKit` keeps its frames on the main thread.
///
/// # Errors
/// [`Unreadable`] for displays Quartz can't list, no screen, a primary screen `AppKit` hasn't
/// caught up with, or a primary display or visible frame that doesn't map onto physical pixels
/// exactly. Another display that doesn't map, or sits at another scale, refuses nothing.
pub fn primary_work_area(mtm: MainThreadMarker) -> Result<WorkArea, Unreadable> {
    let desktop = Desktop::map(&screens()?)?;
    // The first screen is the one with the menu bar, whose origin is Quartz's.
    let primary = NSScreen::screens(mtm)
        .firstObject()
        .ok_or(Unreadable::NoScreen)?;
    let [frame, visible] = [primary.frame(), primary.visibleFrame()].map(|rect| {
        [
            rect.origin.x,
            rect.origin.y,
            rect.size.width,
            rect.size.height,
        ]
    });
    let camera = if objc2::available!(macos = 12.0) {
        let width =
            |size: objc2_foundation::NSSize| if size.height > 0.0 { size.width } else { 0.0 };
        [
            width(primary.auxiliaryTopLeftArea().size),
            width(primary.auxiliaryTopRightArea().size),
            primary.safeAreaInsets().top,
        ]
    } else {
        [0.0; 3]
    };
    placed(&desktop, frame, visible, camera)
}

/// The primary display's work area and top edge on physical pixels, its scale, and its height
/// in points, which flips a frame back to `AppKit`'s bottom-left points; all from one read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkArea {
    pub area: DockArea,
    pub scale: u32,
    pub primary_height: u32,
}

/// The work area of `desktop`'s primary display, whose `AppKit` frame is `frame` and visible
/// frame `visible` (bottom-left points). A frame that isn't Quartz's primary display is lagging.
fn placed(
    desktop: &Desktop,
    frame: [f64; 4],
    visible: [f64; 4],
    camera: [f64; 3],
) -> Result<WorkArea, Unreadable> {
    let primary = desktop.primary();
    let [width, height] = primary.points.map(f64::from);
    #[expect(
        clippy::float_cmp,
        reason = "both are whole points, so any difference is a different screen"
    )]
    let lagging = frame != [0.0, 0.0, width, height];
    if lagging {
        return Err(Unreadable::Lagging);
    }
    let area = desktop.work_area(visible).ok_or(UnsupportedLayout)?;
    Ok(WorkArea {
        area: DockArea {
            work: rect(area).ok_or(UnsupportedLayout)?,
            top: Some(desktop.display_top(camera).ok_or(UnsupportedLayout)?),
            ..DockArea::default()
        },
        scale: primary.scale,
        primary_height: primary.points[1],
    })
}

/// Runs `changed` on the main thread each time the displays are plugged in, unplugged, arranged
/// again or change resolution, until the watch drops.
pub struct DisplayWatch {
    _observer: Observer,
}

impl DisplayWatch {
    #[must_use]
    pub fn new(changed: impl Fn() + 'static, mtm: MainThreadMarker) -> Self {
        // SAFETY: a constant AppKit exports.
        let name = unsafe { NSApplicationDidChangeScreenParametersNotification };
        Self {
            _observer: Observer::new(
                &NSNotificationCenter::defaultCenter(),
                name,
                move |_| changed(),
                mtm,
            ),
        }
    }
}

/// Where the pointer is on the desktop's physical pixels, on its own display's scale, read now
/// from Quartz, which asks for no permission; none on a display that doesn't map onto them
/// exactly, or while the primary doesn't. Any thread.
#[must_use]
pub fn cursor() -> Option<PhysicalPoint> {
    // shortcut: each read lists and maps the displays again, about 70 µs and a few allocations in
    // a debug build; keep the mapping behind `DisplayWatch` once the Mac's drawing host samples
    // the pointer every stage tick.
    let at = location()?;
    let desktop = Desktop::map(&screens().ok()?).ok()?;
    desktop.physical(at).map(|(_, point)| point)
}

/// [`cursor`], with the display it's on by the ID the screen worker checks; none too while the
/// displays change around the read, since another one could have taken the point's place.
#[must_use]
pub fn pointed() -> Option<(PhysicalPoint, Option<DisplayId>)> {
    let (screens, at) = steady(|| screens().ok(), location)?;
    let desktop = Desktop::map(&screens).ok()?;
    let (display, point) = desktop.physical(at)?;
    Some((point, display.name()))
}

/// The pointer in Quartz's global points, read now.
fn location() -> Option<[f64; 2]> {
    let event = CGEvent::new(None)?;
    let at = CGEvent::location(Some(&event));
    Some([at.x, at.y])
}

/// The primary display's whole rectangle on physical pixels, at the origin, and its scale, read
/// now; none while it doesn't map onto them exactly. Any thread.
#[must_use]
pub fn primary_display() -> Option<(PhysicalRect, u32)> {
    let desktop = Desktop::map(&screens().ok()?).ok()?;
    let primary = desktop.primary();
    Some((primary.bounds, primary.scale))
}

/// Runs `reduced` on the main thread with whether Reduce Transparency is on: once now, and again
/// each time the system's display options change, until the watch drops. Asks for no permission.
pub struct TransparencyWatch {
    _observer: Observer,
}

impl TransparencyWatch {
    #[must_use]
    pub fn new(reduced: impl Fn(bool) + 'static, mtm: MainThreadMarker) -> Self {
        let workspace = NSWorkspace::sharedWorkspace();
        // SAFETY: a constant AppKit exports.
        let name = unsafe { NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification };
        let reduced = Rc::new(reduced);
        let heard = Rc::clone(&reduced);
        // Subscribed before the first read, so no change falls between the two; both run on the
        // main thread, so the change's read comes after this one.
        let observer = Observer::new(
            &workspace.notificationCenter(),
            name,
            move |_| {
                heard(
                    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency(),
                );
            },
            mtm,
        );
        reduced(workspace.accessibilityDisplayShouldReduceTransparency());
        Self {
            _observer: observer,
        }
    }
}

/// One of this app's windows, by its number, became key or stopped being key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keyed {
    Became(isize),
    Resigned(isize),
}

/// Runs `keyed` on the main thread as each of this app's windows becomes key or stops being key,
/// until the watch drops.
pub struct KeyWatch {
    _observers: [Observer; 2],
}

impl KeyWatch {
    #[must_use]
    pub fn new(keyed: impl Fn(Keyed) + 'static, mtm: MainThreadMarker) -> Self {
        let keyed = Rc::new(keyed);
        let resigned = Rc::clone(&keyed);
        // SAFETY: constants AppKit exports.
        let [became, resign] = unsafe {
            [
                NSWindowDidBecomeKeyNotification,
                NSWindowDidResignKeyNotification,
            ]
        };
        Self {
            _observers: [
                Observer::new(
                    &NSNotificationCenter::defaultCenter(),
                    became,
                    move |note| {
                        if let Some(number) = number(note) {
                            keyed(Keyed::Became(number));
                        }
                    },
                    mtm,
                ),
                Observer::new(
                    &NSNotificationCenter::defaultCenter(),
                    resign,
                    move |note| {
                        if let Some(number) = number(note) {
                            resigned(Keyed::Resigned(number));
                        }
                    },
                    mtm,
                ),
            ],
        }
    }
}

/// Runs `showing` on the main thread with the number of one of this app's windows and whether
/// `AppKit` says any of it shows, each time `AppKit` says how much of one shows, until the watch
/// drops.
pub struct ShowingWatch {
    _observer: Observer,
}

impl ShowingWatch {
    #[must_use]
    pub fn new(showing: impl Fn(isize, bool) + 'static, mtm: MainThreadMarker) -> Self {
        // SAFETY: a constant AppKit exports.
        let name = unsafe { NSWindowDidChangeOcclusionStateNotification };
        let heard = move |note: &NSNotification| {
            if let Some(window) = note.object().and_then(|w| w.downcast::<NSWindow>().ok()) {
                let state = window.occlusionState();
                showing(
                    window.windowNumber(),
                    state.contains(NSWindowOcclusionState::Visible),
                );
            }
        };
        Self {
            _observer: Observer::new(&NSNotificationCenter::defaultCenter(), name, heard, mtm),
        }
    }
}

/// The number of the window `note` is about.
fn number(note: &NSNotification) -> Option<isize> {
    let window = note.object()?.downcast::<NSWindow>().ok()?;
    Some(window.windowNumber())
}

/// One observer of a notification center on the main queue, removed as it drops.
pub(super) struct Observer {
    center: Retained<NSNotificationCenter>,
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl Observer {
    pub(super) fn new(
        center: &NSNotificationCenter,
        name: &NSNotificationName,
        heard: impl Fn(&NSNotification) + 'static,
        _mtm: MainThreadMarker,
    ) -> Self {
        // SAFETY: the center hands the block a notification that lives for the call.
        let block =
            RcBlock::new(move |note: NonNull<NSNotification>| heard(unsafe { note.as_ref() }));
        let queue = NSOperationQueue::mainQueue();
        // SAFETY: the block runs on the main queue, on the main thread where `_mtm` proves it was
        // made, so it needn't be sendable.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                Some(&queue),
                &block,
            )
        };
        Self {
            center: center.retain(),
            token,
        }
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        let observer: &AnyObject = (*self.token).as_ref();
        // SAFETY: the observer is the token this center returned for it.
        unsafe { self.center.removeObserver(observer) };
    }
}

fn rect(area: PhysicalRect) -> Option<[i32; 4]> {
    let [width, height] = area.size.map(|side| i32::try_from(side).ok());
    Some([area.origin[0], area.origin[1], width?, height?])
}

// shortcut: a copy of the brain's `capture/native.rs::displays`; share it once a Mac crate sits
// under both.
/// The active displays as Quartz reports them.
///
/// # Errors
/// [`Unreadable::Displays`] when Quartz fails, or lists as many displays as it was asked for.
pub(super) fn screens() -> Result<Vec<Screen>, Unreadable> {
    let mut ids = [0; MAX_DISPLAYS];
    let capacity = u32::try_from(MAX_DISPLAYS).unwrap_or(0);
    let mut count = 0_u32;
    // SAFETY: `ids` holds `capacity` writable entries and `count` one writable value.
    let status = unsafe { CGGetActiveDisplayList(capacity, ids.as_mut_ptr(), &raw mut count) };
    let count = usize::try_from(count).unwrap_or(MAX_DISPLAYS);
    if status != CGError::Success || count >= MAX_DISPLAYS {
        return Err(Unreadable::Displays);
    }
    Ok(ids
        .iter()
        .take(count)
        .map(|&id| {
            let bounds = CGDisplayBounds(id);
            let mode = CGDisplayCopyDisplayMode(id);
            Screen {
                id,
                origin: [bounds.origin.x, bounds.origin.y],
                points: [bounds.size.width, bounds.size.height],
                pixels: [
                    CGDisplayMode::pixel_width(mode.as_deref()),
                    CGDisplayMode::pixel_height(mode.as_deref()),
                ],
                mirrored: CGDisplayIsInMirrorSet(id),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_work_area_is_its_rectangle_and_an_overflowing_one_has_none() {
        let area = PhysicalRect {
            origin: [0, 50],
            size: [2880, 1750],
        };
        assert_eq!(rect(area), Some([0, 50, 2880, 1750]));
        let huge = PhysicalRect {
            origin: [0, 0],
            size: [u32::MAX, 1],
        };
        assert_eq!(rect(huge), None);
        let widest = |width: u32| PhysicalRect {
            origin: [0, 0],
            size: [width, 1],
        };
        assert_eq!(rect(widest(2_147_483_647)), Some([0, 0, i32::MAX, 1]));
        assert_eq!(rect(widest(2_147_483_648)), None);
    }

    fn retina() -> Desktop {
        Desktop::map(&[Screen {
            id: 1,
            origin: [0.0, 0.0],
            points: [1728.0, 1117.0],
            pixels: [3456, 2234],
            mirrored: false,
        }])
        .expect("one 2x display")
    }

    #[test]
    fn the_visible_frame_maps_to_physical_pixels_with_the_primary_height() {
        assert_eq!(
            placed(
                &retina(),
                [0.0, 0.0, 1728.0, 1117.0],
                [0.0, 80.0, 1728.0, 999.0],
                [0.0; 3]
            ),
            Ok(WorkArea {
                area: DockArea {
                    work: [0, 76, 3456, 1998],
                    top: Some(crate::presence::geometry::peek::DisplayTop {
                        width: 3456,
                        cutout: None
                    }),
                    ..DockArea::default()
                },
                scale: 2,
                primary_height: 1117,
            })
        );
    }

    #[test]
    fn an_appkit_primary_frame_that_isnt_quartzs_is_lagging() {
        let visible = [0.0, 80.0, 1440.0, 800.0];
        for frame in [
            [0.0, 0.0, 1440.0, 900.0],
            [1728.0, 0.0, 1728.0, 1117.0],
            [0.0, -1117.0, 1728.0, 1117.0],
        ] {
            assert_eq!(
                placed(&retina(), frame, visible, [0.0; 3]),
                Err(Unreadable::Lagging)
            );
        }
    }

    /// Whatever is attached: the primary reads at its own mode's size and scale, and the pointer
    /// is on a pixel of a display the mapping kept.
    #[test]
    fn the_live_pointer_and_primary_display_read_on_each_displays_own_scale() {
        let screens = screens().expect("Quartz lists the displays");
        if Desktop::map(&screens).is_err() {
            assert_eq!((primary_display(), cursor()), (None, None));
            return;
        }
        let origin = screens
            .iter()
            .find(|screen| screen.origin == [0.0, 0.0])
            .expect("a display at the origin");
        let (bounds, scale) = primary_display().expect("the primary display");
        assert_eq!(bounds.origin, [0, 0]);
        assert_eq!(
            bounds.size.map(|side| usize::try_from(side).expect("fits")),
            origin.pixels
        );
        let pixel_width = f64::from(u32::try_from(origin.pixels[0]).expect("fits"));
        assert_eq!(f64::from(scale), pixel_width / origin.points[0]);
        let (point, name) = pointed().expect("the pointer is on a display that maps");
        let mapped = kumochi_protocol::geometry::quartz::displays(&screens);
        assert!(
            mapped
                .iter()
                .any(|display| display.bounds.contains(point) && display.name() == name),
            "{screens:?} {mapped:?}"
        );
    }

    #[test]
    fn quartz_lists_real_displays_and_one_at_its_origin() {
        let screens = screens().expect("Quartz lists the displays");
        assert!(screens.iter().all(|screen| screen.id != 0), "{screens:?}");
        assert!(
            screens.iter().any(|screen| screen.origin == [0.0, 0.0]),
            "{screens:?}"
        );
    }
}
