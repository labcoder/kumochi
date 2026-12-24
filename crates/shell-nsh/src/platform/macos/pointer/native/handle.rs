//! The panel under a seated Kumo's own window that takes a press on him, painted as the dock's is.

use std::cell::{Cell, RefCell};

use dispatch2::DispatchQueue;
use kumochi_shell_core::platform::host::{HostId, place_above, stands_above};
use kumochi_shell_core::presence::geometry::peek::{body_bounds, body_span};
use kumochi_shell_core::presence::kumo::Body;
use nsh_platform_macos::objc2::{MainThreadMarker, rc::Retained};
use nsh_platform_macos::objc2_app_kit::{
    NSApplication, NSNormalWindowLevel, NSPanel, NSScreen, NSView,
};
use nsh_platform_macos::objc2_foundation::NSRect;
use objc2_quartz_core::CATransaction;

use super::super::super::binding;
use super::super::whole_points;
use super::{PanelInput, alpha, dock, new_panel};

thread_local! {
    static PANEL: RefCell<Option<Retained<NSPanel>>> = const { RefCell::new(None) };
    /// The body its pixels are, while it has any.
    static BODY: Cell<Option<Body>> = const { Cell::new(None) };
}

fn panel() -> Option<Retained<NSPanel>> {
    PANEL.with_borrow(Clone::clone)
}

/// What a desktop place is counted in: how many make a point.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a display's scale is a small whole number"
)]
fn units(mtm: MainThreadMarker) -> Option<f32> {
    Some(NSScreen::screens(mtm).firstObject()?.backingScaleFactor() as f32)
}

/// Where it goes for `body`: his box in desktop units, and its frame.
fn place(mtm: MainThreadMarker, body: Body) -> Option<([i32; 4], NSRect)> {
    let scale = units(mtm)?;
    let bounds = whole_points(body_bounds(body), scale);
    Some((bounds, dock::frame(bounds, scale, dock::primary(mtm)?)?))
}

pub(super) fn draw(view: &NSView) {
    let rows = BODY
        .get()
        .zip(MainThreadMarker::new())
        .and_then(|(body, mtm)| {
            let (bounds, _) = place(mtm, body)?;
            let [_, top, _, height] = bounds;
            let scale = units(mtm)?;
            let rows = (top..top + height).filter_map(move |y| {
                let [left, right] = body_span(body, y)?;
                Some(alpha::local(bounds, scale, [left, y, right - left, 1]))
            });
            Some(rows)
        });
    alpha::fill(view, rows.into_iter().flatten());
}

fn display(body: Option<Body>) {
    if BODY.replace(body) != body
        && let Some(panel) = panel()
        && let Some(view) = panel.contentView()
    {
        alpha::flush(&panel, &view);
    }
}

pub(in crate::platform::macos) fn number() -> Option<usize> {
    let panel = panel().filter(|panel| panel.isVisible())?;
    usize::try_from(panel.windowNumber()).ok()
}

/// Whether the person hid Kumochi, and every window of it with it.
pub(in crate::platform::macos) fn app_hidden() -> bool {
    MainThreadMarker::new().is_none_or(|mtm| NSApplication::sharedApplication(mtm).isHidden())
}

/// Kumo's own window, while it is on the screen.
pub(in crate::platform::macos) fn kumo() -> Option<usize> {
    let window = binding::kumo(MainThreadMarker::new()?)?;
    let number = usize::try_from(window.windowNumber()).ok()?;
    window.isVisible().then_some(number)
}

/// Moves it to `body` on the level and the Spaces of his window, and clears it unless its pixels are
/// right there too. Drawing them again at every step of a host's move can wait for the screen.
pub(in crate::platform::macos) fn ready(body: Body) -> Option<usize> {
    let mtm = MainThreadMarker::new()?;
    let ([x, y, ..], frame) = place(mtm, body)?;
    let window = binding::kumo(mtm)?;
    let panel = PANEL.with_borrow_mut(|panel| {
        panel
            .get_or_insert_with(|| new_panel(mtm, PanelInput::Handle))
            .clone()
    });
    // Moved by as much as its panel, he is drawn in the same pixels of it.
    let drawn = BODY.get().is_some_and(|old| {
        place(mtm, old).is_some_and(|([left, top, ..], was)| {
            let [across, down] = [x - left, y - top].map(f64::from);
            let floor = [old.floor[0] + across, old.floor[1] + down];
            body == Body { floor, ..old } && panel.frame() == was
        })
    });
    if drawn {
        BODY.set(Some(body));
    } else {
        clear();
    }
    if panel.frame() != frame {
        panel.setFrame_display(frame, false);
    }
    panel.setLevel(NSNormalWindowLevel);
    panel.setCollectionBehavior(window.collectionBehavior());
    usize::try_from(panel.windowNumber()).ok()
}

/// Puts our windows `own`, front to back, directly above `host`'s; whether `AppKit` took that. It
/// sends an order on with its next transaction, so that goes now: a read of the order then waits
/// for the system to take it, about 5 ms. Inside a transaction somebody else began it can't go, and
/// the read finds the old order: see `next_turn`.
pub(in crate::platform::macos) fn order(own: &[usize], host: HostId) -> bool {
    let taken = place_above(own, host).is_ok();
    CATransaction::flush();
    taken
}

/// Runs `serve` in a later turn of the main queue, which is where `NativeShell` runs its frames.
pub(in crate::platform::macos) fn next_turn(serve: fn()) {
    DispatchQueue::main().exec_async(serve);
}

/// Whether `own` are there, which moving them doesn't change.
pub(in crate::platform::macos) fn stands(own: &[usize], host: HostId) -> bool {
    stands_above(own, host)
}

/// Gives it the pixels of `body`, which make it take a press there, if that is where it is.
pub(in crate::platform::macos) fn paint(body: Body) -> bool {
    let frame = MainThreadMarker::new().and_then(|mtm| place(mtm, body));
    let there = panel().is_some_and(|panel| {
        panel.isVisible() && frame.is_some_and(|(_, frame)| panel.frame() == frame)
    });
    if there {
        display(Some(body));
    }
    there
}

/// Whether it has pixels to press.
pub(in crate::platform::macos) fn painted() -> bool {
    BODY.get().is_some()
}

/// Leaves it no pixel to press.
pub(in crate::platform::macos) fn clear() {
    display(None);
}

/// Takes it off the screen. One that stays there is told to let every press through and is not used
/// again, since that can't be taken back: a panel told to take presses takes them on clear pixels.
pub(in crate::platform::macos) fn hide() -> bool {
    clear();
    let Some(panel) = panel() else {
        return true;
    };
    panel.orderOut(None);
    if !panel.isVisible() {
        return true;
    }
    panel.setIgnoresMouseEvents(true);
    PANEL.take();
    panel.ignoresMouseEvents()
}
