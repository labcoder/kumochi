//! One nonactivating panel for the dock. Its default mouse routing follows backing alpha,
//! unlike a panel explicitly told to accept mouse events.

use std::cell::Cell;

use nsh_platform_macos::objc2::{MainThreadMarker, rc::Retained};
use nsh_platform_macos::objc2_app_kit::{
    NSColor, NSCompositingOperation, NSGraphicsContext, NSPanel, NSRectFillUsingOperation,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindowOrderingMode,
};
use nsh_platform_macos::objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::CATransaction;

use super::{DockGeometry, PanelInput, Regions, dock, new_panel, track};

#[derive(Clone, Copy)]
struct Mask {
    dock: DockGeometry,
    regions: Regions,
    bounds: [i32; 4],
}

thread_local! {
    static MASK: Cell<Option<Mask>> = const { Cell::new(None) };
    static APPROACH: Cell<Option<Retained<NSTrackingArea>>> = const { Cell::new(None) };
}

impl Mask {
    fn local(&self, rect: [i32; 4]) -> NSRect {
        local(self.bounds, self.dock.scale, rect)
    }

    fn rows(self) -> impl Iterator<Item = NSRect> {
        let [_, top, _, height] = self.bounds;
        (top..top + height).flat_map(move |y| {
            let spans: Vec<_> = self.regions.spans(&self.dock, y).collect();
            spans
                .into_iter()
                .map(move |[left, right]| self.local([left, y, right - left, 1]))
        })
    }
}

/// `rect` in the points of a panel over `bounds`, `scale` of whose pixels make one.
pub(super) fn local(bounds: [i32; 4], scale: f32, [x, y, w, h]: [i32; 4]) -> NSRect {
    let [left, top, ..] = bounds;
    let points = |n| f64::from(n) / f64::from(scale);
    NSRect::new(
        NSPoint::new(points(x - left), points(y - top)),
        NSSize::new(points(w), points(h)),
    )
}

pub(super) fn draw(view: &NSView) {
    fill(view, MASK.get().into_iter().flat_map(Mask::rows));
}

/// Clears `view` but for `rows`, which get the faintest shade that takes a press.
pub(super) fn fill(view: &NSView, rows: impl Iterator<Item = NSRect>) {
    NSRectFillUsingOperation(view.bounds(), NSCompositingOperation::Clear);
    let Some(context) = NSGraphicsContext::currentContext() else {
        return;
    };
    context.setShouldAntialias(false);
    NSColor::colorWithWhite_alpha(0.0, 1.0 / 255.0).setFill();
    for row in rows {
        NSRectFillUsingOperation(row, NSCompositingOperation::Copy);
    }
}

fn display(panel: &NSPanel, view: &NSView, mask: Option<&Mask>) {
    MASK.set(mask.copied());
    flush(panel, view);
}

/// Draws `view` again and has the system show it now.
pub(super) fn flush(panel: &NSPanel, view: &NSView) {
    view.setNeedsDisplay(true);
    view.displayIfNeeded();
    panel.display();
    CATransaction::flush();
}

fn hide(panel: &NSPanel) {
    if let Some(view) = panel.contentView() {
        display(panel, &view, None);
    }
    panel.orderOut(None);
}

pub(super) fn show(
    mtm: MainThreadMarker,
    slot: &mut Option<Retained<NSPanel>>,
    g: Option<DockGeometry>,
    regions: Regions,
    primary: Option<f64>,
) -> bool {
    let wanted = g
        .zip(primary)
        .zip(regions.bounds)
        .and_then(|((dock, primary), bounds)| {
            let frame = dock::frame(bounds, dock.scale, primary)?;
            Some((
                Mask {
                    dock,
                    regions,
                    bounds,
                },
                frame,
                dock::visual_number()?,
            ))
        });
    let Some((mask, frame, visual)) = wanted else {
        if let Some(panel) = slot {
            hide(panel);
        }
        return false;
    };
    let panel = slot.get_or_insert_with(|| new_panel(mtm, PanelInput::Clicks));
    let Some(view) = panel.contentView() else {
        panel.orderOut(None);
        return false;
    };
    if panel.frame() != frame {
        MASK.set(None);
        panel.setFrame_display(frame, false);
    }
    if let Some(previous) = APPROACH.take() {
        view.removeTrackingArea(&previous);
    }
    // The camera approach is clear: it needs its own crossing notices inside the wider frame.
    if let Some(rect) = regions.approach {
        APPROACH.set(Some(track(
            &view,
            mask.local(rect),
            NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveAlways,
        )));
    }
    if !panel.isVisible() {
        panel.orderWindow_relativeTo(NSWindowOrderingMode::Below, visual);
    }
    display(panel, &view, Some(&mask));
    if !panel.isVisible()
        || panel.frame() != frame
        || panel.backingScaleFactor().to_bits() != f64::from(mask.dock.scale).to_bits()
    {
        hide(panel);
        return false;
    }
    true
}
