//! The Mac desktop as the presence reads it: Quartz's active displays and the primary display's
//! visible frame, mapped by [`Desktop`] onto physical pixels with one integer scale.

use std::ptr::NonNull;

use block2::RcBlock;
use kumochi_protocol::geometry::PhysicalRect;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2_app_kit::{NSApplicationDidChangeScreenParametersNotification, NSScreen};
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayIsInMirrorSet, CGDisplayMode, CGError,
    CGGetActiveDisplayList,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue};

use crate::presence::desktop::{Desktop, Screen, UnsupportedLayout};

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
    #[error(transparent)]
    Layout(#[from] UnsupportedLayout),
}

/// The primary display's work area on physical pixels, `[x, y, width, height]`, and the
/// desktop's one scale, read now. `AppKit` keeps the visible frame on the main thread.
///
/// # Errors
/// [`Unreadable`] for displays Quartz can't list, no screen, or an arrangement or visible frame
/// that doesn't map onto physical pixels exactly.
pub fn primary_work_area(mtm: MainThreadMarker) -> Result<([i32; 4], u32), Unreadable> {
    let desktop = Desktop::map(&screens()?)?;
    // The first screen is the one with the menu bar, whose origin is Quartz's.
    let primary = NSScreen::screens(mtm)
        .firstObject()
        .ok_or(Unreadable::NoScreen)?;
    let visible = primary.visibleFrame();
    let area = desktop
        .work_area([
            visible.origin.x,
            visible.origin.y,
            visible.size.width,
            visible.size.height,
        ])
        .ok_or(UnsupportedLayout)?;
    Ok((
        rect(area).ok_or(UnsupportedLayout)?,
        desktop.primary().scale,
    ))
}

/// Runs `changed` on the main thread each time the displays are plugged in, unplugged, arranged
/// again or change resolution, until the watch drops.
pub struct DisplayWatch(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl DisplayWatch {
    #[must_use]
    pub fn new(changed: impl Fn() + 'static, _mtm: MainThreadMarker) -> Self {
        let block = RcBlock::new(move |_: NonNull<NSNotification>| changed());
        // SAFETY: a constant AppKit exports.
        let name = unsafe { NSApplicationDidChangeScreenParametersNotification };
        let queue = NSOperationQueue::mainQueue();
        // SAFETY: the block runs on the main queue, on the main thread where it was made, so it
        // needn't be sendable.
        let token = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                Some(&queue),
                &block,
            )
        };
        Self(token)
    }
}

impl Drop for DisplayWatch {
    fn drop(&mut self) {
        let observer: &AnyObject = (*self.0).as_ref();
        // SAFETY: the observer is the token the center returned for this watch.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(observer) };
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
pub fn screens() -> Result<Vec<Screen>, Unreadable> {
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
