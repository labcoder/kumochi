//! The bound dock's placement, on the UI thread: moved to its envelope on the primary display and
//! shown above other windows without activating, or hidden in place, and drawn as the pump
//! presents it. The pump is told each placement that changes what it confirmed.

use std::cell::Cell;
use std::num::NonZeroU64;

use kumochi_protocol::geometry::WindowRef;
use kumochi_shell_core::escape::Front;
use kumochi_shell_core::platform::macos::desktop::{self, Keyed};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::DockArea;
use kumochi_shell_core::presence::surface::{Failure, Outcome, SurfaceId};
use nsh_platform_macos::objc2::MainThreadMarker;
#[cfg(not(test))]
use nsh_platform_macos::objc2::rc::Retained;
use nsh_platform_macos::objc2_app_kit::{NSScreen, NSWindow, NSWindowOrderingMode};
use nsh_platform_macos::objc2_foundation::{NSPoint, NSRect, NSSize};

use super::{binding, pointer};
use crate::drawing::Anchor;
use crate::platform::screen_watch::Display;
use crate::platform::shell::peek::{DockPicture, sized};
use crate::platform::shell::{DockGeometry, NativeEvent, Presentation};

thread_local! {
    /// The geometry the pump was last told the dock shows at.
    static PLACED: Cell<Option<DockGeometry>> = const { Cell::new(None) };
    /// Counts each Place and Hide begun, so a Place can tell that a newer one ran inside it.
    static TURN: Cell<u64> = const { Cell::new(0) };
    /// A Place is setting the frame, which runs other UI-thread asks inside it.
    static PLACING: Cell<bool> = const { Cell::new(false) };
    /// What the pump wants drawn, and the panel it admitted.
    static PICTURE: Cell<DockPicture> = Cell::new(DockPicture::default());
    /// The surface the dock was last placed for, whose window a bar preview moves.
    static SURFACE: Cell<Option<SurfaceId>> = const { Cell::new(None) };
    /// Where the pump last asked the dock placed, until a Hide; a display change places it again.
    static WANTED: Cell<Option<Position>> = const { Cell::new(None) };
    /// The displays changed inside a Place's resize or a preview's move, which handles it as it ends.
    static DISPLAYS_CHANGED: Cell<bool> = const { Cell::new(false) };
    /// The display the dock is placed on, as the pump watches it.
    static DISPLAY: Display = const { Display::new(binding::tell) };
    /// The placed dock's window number.
    static NUMBER: Cell<Option<isize>> = const { Cell::new(None) };
    /// The number of this app's key window, as its notices last told.
    static KEY: Cell<Option<isize>> = const { Cell::new(None) };
}

/// Moves `window`, `surface`'s dock, to `position` and shows it; a desktop it can't be placed on,
/// or a window that doesn't read back at its frame and visible, hides it. A resize lays the root
/// out at once, which runs other UI-thread asks inside it, so the dock shows only if `surface`
/// still holds `window` after it and no Hide or newer Place ran there.
pub(super) fn place(
    window: &NSWindow,
    surface: SurfaceId,
    position: Position,
    mtm: MainThreadMarker,
) -> Outcome {
    SURFACE.set(Some(surface));
    WANTED.set(Some(position));
    // As on Windows, a Place ends the display's marker, and the dock it leaves placed makes
    // the next: that is how a display change, which places the dock again, replaces it.
    DISPLAY.with(Display::end);
    let Some((mut geometry, mut frame)) = geometry(position, mtm) else {
        withdraw(|| window.orderOut(None));
        return Outcome::Failed(Failure::Os);
    };
    let turn = begin();
    loop {
        let outer = PLACING.replace(true);
        window.setFrame_display(frame, true);
        PLACING.set(outer);
        if outer || !DISPLAYS_CHANGED.take() {
            break;
        }
        if !current(turn) {
            displays_changed();
            return Outcome::Failed(Failure::Os);
        }
        let Some(next) = self::geometry(position, mtm) else {
            withdraw(|| window.orderOut(None));
            return Outcome::Failed(Failure::Os);
        };
        (geometry, frame) = next;
    }
    if binding::window(surface).as_deref() != Some(window) {
        return Outcome::Failed(Failure::Gone);
    }
    if !current(turn) {
        redraw();
        return Outcome::Failed(Failure::Os);
    }
    order_front(window, mtm);
    if window.frame() != frame || !window.isVisible() {
        withdraw(|| window.orderOut(None));
        return Outcome::Failed(Failure::Os);
    }
    if !draw(geometry) {
        return Outcome::Failed(Failure::Os);
    }
    super::tray::placed(geometry.position.standard_index());
    anchor(window.windowNumber());
    // What it is sized for may have changed inside the resize.
    fit();
    Outcome::Done
}

/// Shows `window`, the dock, in front without activating, but directly behind the typing panel
/// while it shows: both sit at the status level, and the panel's content draws over the dock's
/// ground. A Place on a display change, which a Reduce Transparency toggle also posts, keeps it so.
fn order_front(window: &NSWindow, mtm: MainThreadMarker) {
    match binding::panel(mtm).filter(|panel| panel.isVisible()) {
        Some(panel) => {
            window.orderWindow_relativeTo(NSWindowOrderingMode::Below, panel.windowNumber());
        }
        None => window.orderFrontRegardless(),
    }
}

/// Tells the pump the placed dock's window `number`, which the drawing host sits behind; none
/// for a window with no number, which reads 0 or less.
fn anchor(number: isize) {
    if let Ok(told) = u64::try_from(number)
        && told > 0
    {
        NUMBER.set(Some(number));
        binding::tell(NativeEvent::Anchored(Anchor(WindowRef(told))));
    }
}

/// Which window is in front for plain Esc after `keyed`: one of this app's that takes the keyboard
/// is ours, as on Windows, and the dock never is, nor any before the dock is placed. A resign
/// clears only the window still key, whatever order `AppKit` tells them in. The pointer's and the
/// drawings' panels are borderless, so they never become key.
pub(super) fn front(keyed: Keyed) -> Front {
    match keyed {
        Keyed::Became(number) => KEY.set(Some(number)),
        Keyed::Resigned(number) if KEY.get() == Some(number) => KEY.set(None),
        Keyed::Resigned(_) => {}
    }
    match (KEY.get(), NUMBER.get()) {
        (Some(key), Some(dock)) if key != dock => Front::Ours,
        _ => Front::Other,
    }
}

/// Hides `window`, the dock, in place; a dock never placed is hidden already.
pub(super) fn hide(window: &NSWindow) -> Outcome {
    hide_with(|| window.orderOut(None));
    if window.isVisible() {
        return Outcome::Failed(Failure::Os);
    }
    Outcome::Done
}

fn hide_with(order_out: impl FnOnce()) {
    WANTED.set(None);
    PICTURE.set(DockPicture::default());
    withdraw(order_out);
}

/// The displays changed: places the dock again where the pump last asked, over the new desktop, as
/// Windows does on its display change, and tells the pump if where it shows changed. Inside a
/// Place's resize that Place frames again over the new desktop and answers for it, and inside a
/// preview's move the dock is placed again once the move ends. A placed dock's marker is replaced
/// first, as on Windows, so no capture goes on the old one while that Place waits.
pub(super) fn displays_changed() {
    DISPLAY.with(Display::changed);
    if busy() {
        DISPLAYS_CHANGED.set(true);
        return;
    }
    let (Some(surface), Some(position), Some(mtm)) =
        (SURFACE.get(), WANTED.get(), MainThreadMarker::new())
    else {
        return;
    };
    let Some(window) = binding::window(surface) else {
        return;
    };
    place(&window, surface, position, mtm);
}

/// Draws the placed dock as the pump wants it; the envelope holds the peek and the panel, so the
/// window stays put. A Place running now draws it when it ends, and a dock not placed drops it.
pub(super) fn present(want: Presentation) {
    if !busy() && PLACED.get().is_none() {
        return;
    }
    let mut picture = PICTURE.get();
    picture.request(want);
    PICTURE.set(picture);
    if want.ends_drag() {
        pointer::cancel();
    }
    moved();
    redraw();
    // A changed picture drops the press that held the dock still.
    fit();
}

/// Admits the typing panel's opening `ticket` into the dock placed at `position`, and gives the
/// geometry the dock confirms for it; none for another opening or place.
pub(super) fn admit_panel(ticket: u64, position: Position) -> Option<DockGeometry> {
    if PLACED.get().is_some_and(|g| g.position == position) && pointer::preview().is_none() {
        let mut picture = PICTURE.get();
        picture.admit(ticket);
        PICTURE.set(picture);
        redraw();
    }
    panel_geometry(ticket).filter(|g| g.position == position)
}

pub(super) fn admit_placed_panel(
    ticket: u64,
    position: Position,
    permit: Option<kumochi_shell_core::presence::stage::admission::Permit>,
) -> Result<Option<DockGeometry>, kumochi_shell_core::presence::stage::admission::SiteChanged> {
    let position = if let Some(permit) = permit {
        let Some(g) = PLACED.get() else {
            return Ok(None);
        };
        if !permit.allows(ticket, g.panel_site(), std::time::Instant::now()) {
            return Err(kumochi_shell_core::presence::stage::admission::SiteChanged);
        }
        g.position
    } else {
        position
    };
    Ok(admit_panel(ticket, position))
}

/// The geometry the placed dock confirms for the typing panel's opening `ticket`.
pub(super) fn panel_geometry(ticket: u64) -> Option<DockGeometry> {
    PLACED
        .get()
        .filter(|g| g.panel == Some(ticket) && g.preview.is_none())
}

/// Runs `run` as a Place setting the frame would, for the typing panel's tests.
#[cfg(test)]
pub(super) fn while_placing<R>(run: impl FnOnce() -> R) -> R {
    let outer = PLACING.replace(true);
    let ran = run();
    PLACING.set(outer);
    ran
}

/// Where the dock needs to move if the bar's preview changed, or what it is sized for did and the
/// pointer lets it.
fn next_move() -> Option<DockGeometry> {
    let g = PLACED.get()?;
    let area = pointer::area(PICTURE.get().current().place(g));
    let preview = pointer::preview();
    if preview == g.preview && area == g.area {
        return None;
    }
    DockGeometry::shown(g.position, preview, area, g.scale, None)
}

/// Moves the placed dock in its window to where the bar's preview shows it, or back to its
/// place, and fits it to its sizes, once no Place is running. Moving the window lays the root out,
/// as a Place does, so a Hide or newer Place inside it supersedes the move, and a preview changed
/// inside it moves again.
/// A preview that doesn't read back ends the drag and frames the saved place. If that doesn't
/// read back either the dock hides, and the pump, told it left, asks its place again.
pub(super) fn moved() {
    let mut restore = None;
    while !busy()
        && let Some(g) = restore.take().or_else(next_move)
    {
        let turn = begin();
        PLACING.set(true);
        let confirmed = reframe(g) && current(turn) && !DISPLAYS_CHANGED.get() && kept(g);
        PLACING.set(false);
        if DISPLAYS_CHANGED.take() {
            displays_changed();
            return;
        }
        if !current(turn) {
            redraw();
        } else if confirmed {
            draw(g);
        } else if g.preview.is_some()
            && let Some(saved) = placing(g.position, g.area, g.scale)
        {
            restore = Some(saved);
        } else {
            hidden();
            return;
        }
    }
}

/// Fits the placed dock to its sizes if they changed while the pointer held it and it has let go.
pub(super) fn fit() {
    if PLACED
        .get()
        .is_some_and(|g| pointer::area(PICTURE.get().current().place(g)) != g.area)
    {
        moved();
    }
}

/// Ends the bar's preview of the release `stamp`, so the dock shows at its place.
pub(super) fn settle(stamp: u64) {
    if pointer::settle(stamp) {
        moved();
    }
}

/// The placed dock's window and its frame over `g`'s envelope.
#[cfg(not(test))]
fn framing(g: DockGeometry) -> Option<(Retained<NSWindow>, NSRect)> {
    let window = SURFACE.get().and_then(binding::window)?;
    let frame = MainThreadMarker::new()
        .and_then(primary)
        .and_then(|primary| frame(g.envelope, g.scale, primary))?;
    Some((window, frame))
}

/// Frames the placed dock's window over `g`'s envelope; whether it could.
#[cfg(not(test))]
fn reframe(g: DockGeometry) -> bool {
    let Some((window, frame)) = framing(g) else {
        return false;
    };
    window.setFrame_display(frame, true);
    true
}

/// Whether the window reads back at `g`'s frame and visible, showing it again at its saved place.
#[cfg(not(test))]
fn kept(g: DockGeometry) -> bool {
    let Some((window, frame)) = framing(g) else {
        return false;
    };
    if g.preview.is_none()
        && show_saved((!window.isVisible()).then(|| window.frame()), frame)
        && let Some(mtm) = MainThreadMarker::new()
    {
        order_front(&window, mtm);
    }
    window.frame() == frame && window.isVisible()
}

fn show_saved(hidden_frame: Option<NSRect>, wanted: NSRect) -> bool {
    hidden_frame == Some(wanted)
}

#[cfg(test)]
thread_local! {
    /// What a test runs inside the next reframe, as the root's layout would.
    static INSIDE: Cell<Option<fn()>> = const { Cell::new(None) };
    static STRAYS: Cell<u8> = const { Cell::new(0) };
    static FRAMED: Cell<Option<[i32; 4]>> = const { Cell::new(None) };
}

/// Without `AppKit`: the window goes where it's framed if that is on whole points, as `AppKit`
/// floors a frame's half point (read on macOS 26.5 at 2x, OSC-1746), and elsewhere if not.
#[cfg(test)]
fn reframe(g: DockGeometry) -> bool {
    let whole = frame(g.envelope, g.scale, 0.0).is_some_and(|frame| {
        [
            frame.origin.x,
            frame.origin.y,
            frame.size.width,
            frame.size.height,
        ]
        .iter()
        .all(|side| side.fract() == 0.0)
    });
    FRAMED.set(whole.then_some(g.envelope));
    if let Some(inside) = INSIDE.take() {
        inside();
    }
    true
}

/// Without `AppKit`: the window reads back unless the test made it stray.
#[cfg(test)]
fn kept(g: DockGeometry) -> bool {
    if let Some(remaining) = STRAYS.get().checked_sub(1) {
        STRAYS.set(remaining);
        FRAMED.set(None);
    }
    FRAMED.get() == Some(g.envelope)
}

/// Confirms the picture only when its input is in place. A refused panel loses the
/// whole placement, so the pump can ask for it again as for a failed visual frame.
fn draw(g: DockGeometry) -> bool {
    let before = PLACED.get();
    let Some((g, hover)) = pointer::place(PICTURE.get().current().place(g), before) else {
        hidden();
        return false;
    };
    PLACED.set(Some(g));
    told(before, Some(g));
    if let Some(hover) = hover {
        binding::tell(hover);
    }
    true
}

/// Draws the placed dock with what was presented, once no Place is running: also after a Place a
/// nested one superseded.
fn redraw() {
    if !busy()
        && let Some(placed) = PLACED.get()
    {
        draw(placed);
    }
}

/// A Place is setting the frame, so the panel's asks wait for it.
pub(super) fn busy() -> bool {
    PLACING.get()
}

/// What an announcement finds of the peek: a Place still running, no peek open, or its opening.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PeekOpening {
    Busy,
    Closed,
    Shown(NonZeroU64),
}

/// The peek opening the confirmed dock shows, for an announcement to match.
pub(super) fn peek_opening() -> PeekOpening {
    if busy() {
        return PeekOpening::Busy;
    }
    PLACED
        .get()
        .and_then(|g| g.peek_opening)
        .map_or(PeekOpening::Closed, PeekOpening::Shown)
}

fn hidden() {
    withdraw(|| {
        if let Some(window) = SURFACE.get().and_then(binding::window) {
            window.orderOut(None);
        }
    });
}

/// Disarm input before the visual disappears. Report the leave and loss of placement
/// only after both windows are out, including on Retire and failed placement.
fn withdraw(order_out: impl FnOnce()) {
    begin();
    let before = PLACED.take();
    let left = pointer::hide();
    order_out();
    if let Some(left) = left {
        binding::tell(left);
    }
    told(before, None);
}

/// Begins a Place or Hide, superseding any still running, and returns its turn.
fn begin() -> u64 {
    let turn = TURN.get().wrapping_add(1);
    TURN.set(turn);
    turn
}

/// Whether `turn` is still the newest Place or Hide begun.
fn current(turn: u64) -> bool {
    TURN.get() == turn
}

/// Tells the pump where the dock shows now, if that isn't what it was told `before`, after the
/// display's marker, which lives while the dock is placed.
fn told(before: Option<DockGeometry>, now: Option<DockGeometry>) {
    DISPLAY.with(|display| match now {
        Some(_) => display.ensure_placed(),
        None => display.end(),
    });
    if let Some(event) = placed(before, now) {
        binding::tell(event);
    }
}

/// What the pump is told when the dock goes from `before` to `now`: nothing if it stays put.
fn placed(before: Option<DockGeometry>, now: Option<DockGeometry>) -> Option<NativeEvent> {
    (before != now).then_some(NativeEvent::DockPlaced(now))
}

/// The binding retired: the dock it placed hides.
pub(super) fn retire(window: &NSWindow) {
    hide(window);
}

/// The dock's geometry at `position` on the desktop now, and its frame in `AppKit`'s points.
fn geometry(position: Position, mtm: MainThreadMarker) -> Option<(DockGeometry, NSRect)> {
    let work = desktop::primary_work_area(mtm).ok()?;
    let geometry = placing(
        position,
        sized(work.area),
        f32::from(u16::try_from(work.scale).ok()?),
    )?;
    let primary = f64::from(work.primary_height);
    Some((geometry, frame(geometry.envelope, geometry.scale, primary)?))
}

/// The dock's geometry at `position` in `area` at `scale` for a Place, which ends the bar's drag.
fn placing(position: Position, area: DockArea, scale: f32) -> Option<DockGeometry> {
    pointer::cancel();
    DockGeometry::new(position, area, scale, None)
}

/// The primary display's height in points.
pub(super) fn primary(mtm: MainThreadMarker) -> Option<f64> {
    Some(NSScreen::screens(mtm).firstObject()?.frame().size.height)
}

#[cfg(not(test))]
pub(super) fn visual_number() -> Option<isize> {
    let window = SURFACE.get().and_then(binding::window)?;
    let number = window.windowNumber();
    (window.isVisible() && number > 0).then_some(number)
}

/// `envelope` (`[x, y, width, height]`, top-left physical pixels) as a bottom-left frame in points
/// on a primary display `primary` points high; none for an empty rectangle or no scale.
pub(super) fn frame(envelope: [i32; 4], scale: f32, primary: f64) -> Option<NSRect> {
    let [x, y, width, height] = envelope;
    if width <= 0 || height <= 0 || !(scale.is_finite() && scale > 0.0) {
        return None;
    }
    let scale = f64::from(scale);
    let [x, y, width, height] = [x, y, width, height].map(|side| f64::from(side) / scale);
    Some(NSRect::new(
        NSPoint::new(x, primary - (y + height)),
        NSSize::new(width, height),
    ))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use async_channel::Receiver;
    use kumochi_protocol::message::{DockEdge, DockPosition, Permille};
    use kumochi_shell_core::presence::geometry::peek::{DisplayTop, Visibility};
    use kumochi_shell_core::presence::wanted::PeekEvent;

    use super::*;
    use crate::platform::shell::peek::sizes_changed;

    const OPEN: Presentation = Presentation {
        panel: None,
        peek: Some(Visibility::Open),
    };

    #[test]
    fn top_center_uses_the_display_not_the_space_left_by_the_menu_and_side_dock() {
        let work = [72, 24, 1928, 1100];
        let area = DockArea {
            work,
            top: Some(DisplayTop {
                width: 2000,
                cutout: None,
            }),
            ..DockArea::default()
        };
        let g = placing(Position::TopCenter, area, 1.0).expect("fits");
        assert_eq!(g.shapes.pill().rect, [968, 0, 64, 6]);
        assert_eq!(g.shapes.kumo(), [968, 0, 64, 64]);
        assert_eq!(g.shapes.card().rect, [830, 64, 340, 92]);
        assert_eq!(g.shapes.panel().rect, [740, 48, 520, 600]);
        assert_eq!(g.envelope, [708, 0, 584, 680]);
        assert_eq!(g.area.work, work);
    }

    #[test]
    fn the_top_mark_clears_only_a_cutout_it_overlaps_even_with_the_menu_hidden() {
        for menu in [0, 76] {
            let area = DockArea {
                work: [0, menu, 2800, 1800 - menu],
                top: Some(DisplayTop {
                    width: 2880,
                    cutout: Some([1300, 1580, 64]),
                }),
                ..DockArea::default()
            };
            let at = |position| placing(position, area, 2.0).expect("fits").shapes;
            let center = at(Position::TopCenter);
            assert_eq!(center.pill().rect, [1376, 64, 128, 12]);
            assert_eq!(center.kumo(), [1376, 64, 128, 128]);
            assert_eq!(center.panel().rect, [920, menu.max(64) + 48, 1040, 1200]);
            assert_eq!(at(Position::TopRight).pill().rect, [2664, 0, 128, 12]);
            assert_eq!(
                at(Position::MiddleLeft).pill().rect,
                [10, 836 + menu / 2, 12, 128]
            );
            assert_eq!(
                at(Position::MiddleRight).pill().rect,
                [2778, 836 + menu / 2, 12, 128]
            );
            assert_eq!(
                at(Position::BottomCenter).pill().rect,
                [1336, 1778, 128, 12]
            );
        }
    }

    /// A dock placed at the top centre and told to the pump, and where the pump hears.
    fn a_placed_dock() -> (DockGeometry, Receiver<NativeEvent>) {
        let (notices, heard) = async_channel::unbounded();
        binding::watch(notices);
        let placed = DockGeometry::new(Position::TopCenter, [0, 0, 2560, 1392], 1.0, None)
            .expect("a geometry");
        PLACED.set(Some(placed));
        (placed, heard)
    }

    fn heard_placements(heard: &Receiver<NativeEvent>) -> Vec<Option<DockGeometry>> {
        std::iter::from_fn(|| heard.try_recv().ok())
            .filter_map(|event| match event {
                NativeEvent::DockPlaced(geometry) => Some(geometry),
                // The display's marker follows each placement; its own test reads it.
                NativeEvent::Display(_) | NativeEvent::ScreenWoke => None,
                _ => panic!("only placements are told"),
            })
            .collect()
    }

    /// The pump refuses a capture until it has a display marker, so one comes as the dock is
    /// drawn in place, and it is set as the dock hides. Mutations: tell none at the placement;
    /// make another at each draw; leave it unset at the hide.
    #[test]
    fn the_display_s_marker_lives_while_the_dock_is_placed() {
        let (_placed, heard) = a_placed_dock();
        present(OPEN);
        present(Presentation {
            panel: None,
            peek: Some(Visibility::Rest),
        });
        let told = |heard: &Receiver<NativeEvent>| {
            let events: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
            let woken = events
                .iter()
                .filter(|event| matches!(event, NativeEvent::ScreenWoke))
                .count();
            let markers: Vec<_> = events
                .into_iter()
                .filter_map(|event| match event {
                    NativeEvent::Display(marker) => Some(marker),
                    _ => None,
                })
                .collect();
            (markers, woken)
        };
        let (markers, woken) = told(&heard);
        let [marker] = &markers[..] else {
            panic!("one marker for the placed dock: {}", markers.len());
        };
        assert!(!marker.is_set() && woken == 0);
        hidden();
        let (later, woken) = told(&heard);
        assert!(marker.is_set() && later.is_empty() && woken == 1);
    }

    /// On the top-centre bar, and on the left side, halfway down.
    const BAR: [i32; 2] = [1280, 10];
    const SIDE: [i32; 2] = [5, 700];
    const LEFT_HALF: Position = Position::Along {
        edge: DockEdge::Left,
        permille: match Permille::new(503) {
            Some(permille) => permille,
            None => panic!("a test permille is within the span"),
        },
    };

    /// `placed` showing at its bar's preview on the left side, halfway down.
    fn previewing(placed: DockGeometry) -> DockGeometry {
        let at = DockGeometry::new(LEFT_HALF, placed.area, placed.scale, Some(Visibility::Rest))
            .expect("a geometry");
        DockGeometry {
            position: placed.position,
            preview: Some(LEFT_HALF),
            ..at
        }
    }

    fn opened(placed: DockGeometry, opening: u64) -> DockGeometry {
        DockGeometry {
            visibility: Some(Visibility::Open),
            peek_opening: NonZeroU64::new(opening),
            ..placed
        }
    }

    /// The placed dock's window number is the drawing host's anchor; a window with none names
    /// nothing. Mutations: tell any number as an anchor, or 0.
    #[test]
    fn the_placed_docks_window_number_anchors_the_drawing_host() {
        let (_placed, heard) = a_placed_dock();
        anchor(-1);
        anchor(0);
        anchor(42);
        let anchors: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok())
            .map(|event| match event {
                NativeEvent::Anchored(anchor) => anchor,
                _ => panic!("only the anchor is told"),
            })
            .collect();
        assert_eq!(anchors, [Anchor(WindowRef(42))]);
    }

    /// Another of this app's windows key is ours for plain Esc; the dock key, none, or any before
    /// the dock is placed, is not. Mutations: count the dock as ours, or no key window, or any
    /// before the dock's number.
    #[test]
    fn a_key_window_of_ours_but_the_dock_is_in_front_for_plain_esc() {
        let before = front(Keyed::Became(7));
        anchor(42);
        assert_eq!(
            [
                Keyed::Became(7),
                Keyed::Became(42),
                Keyed::Resigned(42),
                Keyed::Became(7),
                Keyed::Resigned(7)
            ]
            .map(front),
            [
                Front::Ours,
                Front::Other,
                Front::Other,
                Front::Ours,
                Front::Other
            ]
        );
        assert_eq!(before, Front::Other, "no dock placed yet");
    }

    /// A window becoming key before the old one's resign arrives still ends ours. Mutation: clear
    /// the key on any resign.
    #[test]
    fn a_resign_told_after_the_next_window_became_key_leaves_it_key() {
        anchor(42);
        let fronts = [Keyed::Became(7), Keyed::Became(8), Keyed::Resigned(7)].map(front);
        assert_eq!(fronts, [Front::Ours, Front::Ours, Front::Ours]);
    }

    #[test]
    fn a_presented_peek_is_told_once_and_a_reopen_takes_the_next_opening() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 1))]);
        present(OPEN);
        assert_eq!(heard_placements(&heard), []);
        present(Presentation::default());
        assert_eq!(heard_placements(&heard), [Some(placed)]);
        present(OPEN);
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 2))]);
    }

    /// An announcement matches the opening the confirmed dock shows, and waits out a Place.
    /// Mutations: answer while placing, or keep the opening after the peek closes.
    #[test]
    fn an_announcement_reads_the_confirmed_peeks_opening() {
        let (_placed, _heard) = a_placed_dock();
        assert_eq!(peek_opening(), PeekOpening::Closed);
        present(OPEN);
        let first = NonZeroU64::new(1).expect("nonzero");
        assert_eq!(peek_opening(), PeekOpening::Shown(first));
        assert_eq!(while_placing(peek_opening), PeekOpening::Busy);
        present(Presentation::default());
        assert_eq!(peek_opening(), PeekOpening::Closed);
    }

    #[test]
    fn a_present_during_a_place_is_drawn_when_it_ends() {
        let (placed, heard) = a_placed_dock();
        PLACING.set(true);
        present(OPEN);
        assert_eq!(heard_placements(&heard), []);
        PLACING.set(false);
        draw(placed);
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 1))]);
    }

    #[test]
    fn a_superseded_place_draws_a_present_on_the_dock_a_nested_place_showed() {
        let (placed, heard) = a_placed_dock();
        PLACING.set(true);
        present(OPEN);
        redraw();
        assert_eq!(heard_placements(&heard), []);
        PLACING.set(false);
        redraw();
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 1))]);
    }

    #[test]
    fn a_present_to_a_dock_not_placed_is_dropped() {
        let (placed, heard) = a_placed_dock();
        PLACED.set(None);
        present(OPEN);
        draw(placed);
        assert_eq!(heard_placements(&heard), [Some(placed)]);
    }

    #[test]
    fn only_the_wanted_opening_is_admitted_at_the_placed_position() {
        let (placed, heard) = a_placed_dock();
        present(Presentation {
            panel: Some(5),
            peek: Some(Visibility::Open),
        });
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 1))]);
        assert_eq!(admit_panel(5, Position::MiddleLeft), None);
        assert_eq!(admit_panel(6, Position::TopCenter), None);
        assert_eq!(heard_placements(&heard), []);
        let admitted = DockGeometry {
            panel: Some(5),
            visibility: Some(Visibility::Open),
            ..placed
        };
        assert_eq!(admit_panel(5, Position::TopCenter), Some(admitted));
        assert_eq!(heard_placements(&heard), [Some(admitted)]);
        assert_eq!(panel_geometry(5), Some(admitted));
        assert_eq!(panel_geometry(6), None);
    }

    #[test]
    fn a_proof_for_a_different_work_area_does_not_admit_glass() {
        use kumochi_shell_core::presence::stage::admission::Wait;
        use std::time::{Duration, Instant};

        let (placed, heard) = a_placed_dock();
        present(Presentation {
            panel: Some(5),
            peek: Some(Visibility::Open),
        });
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 1))]);
        let now = Instant::now() + Duration::from_secs(30);
        let mut wait = Wait::new(5, now);
        let mut old = placed.panel_site();
        old.work[2] += 128;
        let stale = wait.offer(now, old, Some(old)).expect("old proof");
        assert_eq!(
            admit_placed_panel(5, placed.position, Some(stale)),
            Err(kumochi_shell_core::presence::stage::admission::SiteChanged)
        );
        assert_eq!(heard_placements(&heard), []);
        wait.rejected();
        let current = wait
            .offer(now, placed.panel_site(), Some(placed.panel_site()))
            .expect("current proof");
        let admitted = DockGeometry {
            panel: Some(5),
            visibility: Some(Visibility::Open),
            ..placed
        };
        assert_eq!(
            admit_placed_panel(5, placed.position, Some(current)),
            Ok(Some(admitted))
        );
        assert_eq!(heard_placements(&heard), [Some(admitted)]);
    }

    #[test]
    fn an_expired_proof_admits_at_the_docks_new_position() {
        use kumochi_shell_core::presence::stage::admission::Wait;
        use std::time::{Duration, Instant};

        let (placed, heard) = a_placed_dock();
        present(Presentation {
            panel: Some(5),
            peek: Some(Visibility::Open),
        });
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 1))]);
        let old = DockGeometry::new(Position::MiddleLeft, placed.area, placed.scale, None)
            .expect("the old position fits");
        let now = Instant::now();
        let mut wait = Wait::new(5, now.checked_sub(Duration::from_secs(1)).unwrap());
        let expired = wait
            .offer(now, old.panel_site(), None)
            .expect("the deadline passed");
        let admitted = DockGeometry {
            panel: Some(5),
            visibility: Some(Visibility::Open),
            ..placed
        };
        assert_eq!(
            admit_placed_panel(5, old.position, Some(expired)),
            Ok(Some(admitted))
        );
        assert_eq!(heard_placements(&heard), [Some(admitted)]);
    }

    #[test]
    fn the_bar_previews_in_place_refusing_the_panel_and_settles_only_its_own_drop() {
        let (placed, heard) = a_placed_dock();
        present(Presentation {
            panel: Some(5),
            peek: Some(Visibility::Open),
        });
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 1))]);
        pointer::drag(BAR, SIDE);
        assert_eq!(pointer::preview(), Some(LEFT_HALF));
        assert_eq!(heard_placements(&heard), [Some(previewing(placed))]);
        assert_eq!(admit_panel(5, Position::TopCenter), None);
        assert_eq!(heard_placements(&heard), []);
        pointer::let_go(SIDE);
        let Ok(NativeEvent::BarReleased {
            from,
            position,
            stamp,
        }) = heard.try_recv()
        else {
            panic!("the drop is told");
        };
        assert_eq!(
            (from, position),
            (Position::TopCenter, DockPosition::MiddleLeft)
        );
        settle(stamp + 1);
        assert_eq!(heard_placements(&heard), []);
        assert_eq!(pointer::preview(), Some(LEFT_HALF));
        settle(stamp);
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 2))]);
    }

    #[test]
    fn a_place_after_a_drop_ends_its_preview_and_admits_the_panel_there() {
        let (placed, heard) = a_placed_dock();
        present(Presentation {
            panel: Some(5),
            peek: Some(Visibility::Open),
        });
        pointer::drag(BAR, SIDE);
        pointer::let_go(SIDE);
        // The display's marker, then the three placements.
        assert_eq!(std::iter::from_fn(|| heard.try_recv().ok()).count(), 4);
        let left = placing(Position::MiddleLeft, placed.area, placed.scale).expect("a geometry");
        assert_eq!((left.position, left.preview), (Position::MiddleLeft, None));
        assert_eq!(pointer::preview(), None);
        draw(left);
        let admitted = DockGeometry {
            panel: Some(5),
            visibility: Some(Visibility::Open),
            ..left
        };
        assert_eq!(admit_panel(5, Position::MiddleLeft), Some(admitted));
        assert_eq!(
            heard_placements(&heard),
            [Some(opened(left, 2)), Some(admitted)]
        );
    }

    #[test]
    fn a_hide_inside_the_preview_move_supersedes_it() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        INSIDE.set(Some(hidden));
        pointer::drag(BAR, SIDE);
        assert_eq!(
            heard_placements(&heard),
            [Some(opened(placed, 1)), None],
            "the move draws nothing after the Hide"
        );
        assert_eq!(pointer::preview(), None, "the Hide ends the drag");
    }

    #[test]
    fn only_a_hidden_dock_at_its_saved_frame_can_be_ordered_front_again() {
        let saved = NSRect::new(NSPoint::new(488.0, 200.0), NSSize::new(584.0, 656.0));
        let shifted = NSRect::new(NSPoint::new(488.0, 176.0), saved.size);
        assert!(show_saved(Some(saved), saved));
        assert!(!show_saved(Some(shifted), saved));
        assert!(!show_saved(None, saved));
    }

    #[test]
    fn a_refused_preview_restores_the_saved_frame_and_ends_only_that_drag() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        STRAYS.set(1);
        pointer::drag(BAR, SIDE);
        assert_eq!(FRAMED.get(), Some(placed.envelope));
        assert_eq!(pointer::acts_on(), Some(opened(placed, 1)));
        assert_eq!(pointer::preview(), None);
        assert_eq!(pointer::native::ESCAPES.get(), 0);
        pointer::let_go(SIDE);
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 1))]);

        pointer::drag(BAR, SIDE);
        assert_eq!(pointer::native::ESCAPES.get(), 1);
        assert_eq!(heard_placements(&heard), [Some(previewing(placed))]);
        STRAYS.set(1);
        pointer::drag_to([2555, 700]);
        assert_eq!(FRAMED.get(), Some(placed.envelope));
        assert_eq!(pointer::acts_on(), Some(opened(placed, 2)));
        assert_eq!(pointer::preview(), None);
        assert_eq!(pointer::native::ESCAPES.get(), 0);
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 2))]);
    }

    /// Drags the bar of a dock at the top centre of `area`, at 2x, from `bar` through each of
    /// `path`: every step's preview reads back and the drag goes on.
    fn swept(area: DockArea, bar: [i32; 2], path: impl Iterator<Item = [i32; 2]>) {
        let (notices, _heard) = async_channel::unbounded();
        binding::watch(notices);
        let placed = DockGeometry::new(Position::TopCenter, area, 2.0, None).expect("a geometry");
        PLACED.set(Some(placed));
        present(OPEN);
        pointer::drag(bar, [bar[0], bar[1] + 96]);
        for at in path {
            pointer::drag_to(at);
            let preview = pointer::preview().expect("the drag goes on");
            let shown = PLACED.get().expect("the dock is placed");
            assert_eq!(
                (shown.preview, FRAMED.get()),
                (Some(preview), Some(shown.envelope)),
                "at {at:?}"
            );
        }
        assert_eq!(
            pointer::native::ESCAPES.get(),
            1,
            "the drag still holds plain Esc"
        );
    }

    /// On a 2x display the bar's preview read back for a step or two, then landed on an odd
    /// pixel, a half point `AppKit` floors, and the drag ended (OSC-1746). The area is the display
    /// that was seen on; the pointer crosses every pixel of its top and of its left side.
    /// Mutation: start each shape where its centre and half its size fall.
    #[test]
    fn a_preview_reads_back_at_every_pixel_the_pointer_crosses_at_2x() {
        let area = DockArea {
            work: [124, 66, 3332, 2168],
            top: Some(DisplayTop {
                width: 3456,
                cutout: Some([1542, 1912, 64]),
            }),
            ..DockArea::default()
        };
        let across = (0..3456).map(|x| [x, 166]);
        let down = (66..2234).map(|y| [130, y]);
        swept(area, [1728, 70], across.chain(down));
    }

    /// A short work area clips a side's panel to an odd height, 599 points here and 479 below,
    /// and half of that is no whole point: the panel pads the dock's window, so its frame went
    /// off whole points whatever the bar's centre was. The pointer crosses every pixel of the
    /// left side. Mutation: start each shape where its centre and half its size fall.
    #[test]
    fn a_preview_reads_back_down_a_side_whose_panel_is_599_points_tall() {
        let area = DockArea {
            work: [0, 48, 2560, 1294],
            top: Some(DisplayTop {
                width: 2560,
                cutout: None,
            }),
            ..DockArea::default()
        };
        swept(area, [1280, 10], (48..1342).map(|y| [10, y]));
    }

    #[test]
    fn a_preview_reads_back_down_a_side_whose_panel_is_479_points_tall() {
        let area = DockArea {
            work: [0, 48, 1600, 1054],
            top: Some(DisplayTop {
                width: 1600,
                cutout: None,
            }),
            ..DockArea::default()
        };
        swept(area, [800, 10], (48..1102).map(|y| [10, y]));
    }

    /// The dock doesn't stay hidden: the pump asks its place again for the `None` told here
    /// (`a_dock_the_system_dropped_is_asked_back_to_its_place_once`). Mutation: tell nothing.
    #[test]
    fn a_dock_that_reads_back_at_neither_frame_ends_the_drag_and_tells_the_pump_it_left() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        STRAYS.set(2);
        pointer::drag(BAR, SIDE);
        assert_eq!(STRAYS.get(), 0, "both preview and saved frame were refused");
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 1)), None]);
        assert_eq!(PLACED.get(), None);
        assert_eq!(pointer::preview(), None);
        assert_eq!(pointer::native::ESCAPES.get(), 0);
    }

    /// The placed dock's marker is set inside the move, before the Place that waits for its end,
    /// and the pump is told its replacement. Mutation: replace the marker only once the move ends.
    #[test]
    fn a_display_change_inside_a_preview_move_waits_and_ends_the_move() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        let first = DISPLAY
            .with(Display::current)
            .expect("the placed dock's marker");
        INSIDE.set(Some(|| {
            let old = DISPLAY
                .with(Display::current)
                .expect("the placed dock's marker");
            displays_changed();
            assert!(old.is_set(), "set inside the move");
        }));
        pointer::drag(BAR, SIDE);
        let events: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
        let replaced = events
            .iter()
            .filter(|event| matches!(event, NativeEvent::Display(marker) if !marker.is_set()))
            .count();
        assert!(first.is_set() && replaced == 1, "one live marker is told");
        let placements: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                NativeEvent::DockPlaced(geometry) => Some(*geometry),
                _ => None,
            })
            .collect();
        assert_eq!(placements, [Some(opened(placed, 1))]);
        assert!(!DISPLAYS_CHANGED.get());
    }

    /// `placed` with its card `taller` than usual.
    fn grown(placed: DockGeometry, taller: u16) -> DockGeometry {
        let area = DockArea {
            taller,
            ..placed.area
        };
        let g = DockGeometry::new(placed.position, area, placed.scale, None).expect("fits");
        assert_ne!(g.shapes, placed.shapes);
        g
    }

    /// The peek's words need a card `taller` than usual.
    fn needs(taller: u16) {
        assert!(sizes_changed(|sizes| sizes.taller = taller));
        <crate::platform::Os as crate::platform::Dock>::place_again();
    }

    /// Mutations: fit it mid-drag; place it as a display change does; keep the first height; don't
    /// fit it as the drag ends.
    #[test]
    fn a_dragged_dock_takes_the_newest_height_only_once_it_is_let_go() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        pointer::drag(BAR, SIDE);
        drop(heard_placements(&heard));
        needs(24);
        needs(48);
        assert_eq!(pointer::preview(), Some(LEFT_HALF), "the drag goes on");
        assert_eq!(heard_placements(&heard), []);
        pointer::let_go(SIDE);
        let Ok(NativeEvent::BarReleased { stamp, .. }) = heard.try_recv() else {
            panic!("the drop is told");
        };
        assert_eq!(heard_placements(&heard), [], "a drop waits for its replay");
        settle(stamp);
        let fitted = grown(placed, 48);
        assert_eq!(heard_placements(&heard), [Some(opened(fitted, 2))]);

        pointer::drag(BAR, SIDE);
        assert_eq!(heard_placements(&heard), [Some(previewing(fitted))]);
        needs(24);
        assert_eq!(heard_placements(&heard), []);
        pointer::press_other();
        let fitted = opened(grown(placed, 24), 3);
        assert_eq!(heard_placements(&heard), [Some(fitted)], "a lost drag too");
        sizes_changed(|sizes| sizes.taller = 0);
    }

    /// Mutations: fit it under the pointer; wait for the peek to close; don't fit it as the pointer
    /// leaves.
    #[test]
    fn an_open_peek_under_the_pointer_takes_its_height_once_that_leaves() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        let [x, y, ..] = placed.shapes.card().rect;
        pointer::move_to([x + 20, y + 40]);
        while heard.try_recv().is_ok() {}
        needs(24);
        assert_eq!(heard_placements(&heard), []);
        pointer::move_to([5, 700]);
        assert!(matches!(
            heard.try_recv(),
            Ok(NativeEvent::Pointer(PeekEvent::HoverLeft))
        ));
        let fitted = opened(grown(placed, 24), 1);
        assert_eq!(heard_placements(&heard), [Some(fitted)]);

        pointer::move_to([x + 20, y + 40]);
        while heard.try_recv().is_ok() {}
        needs(0);
        assert_eq!(heard_placements(&heard), []);
        present(Presentation::default());
        assert!(
            matches!(heard.try_recv(), Ok(NativeEvent::DockPlaced(Some(g))) if g == placed),
            "or as it closes"
        );

        present(OPEN);
        let card = [x + 20, y + 40];
        pointer::drag(card, card);
        while heard.try_recv().is_ok() {}
        needs(24);
        assert_eq!(heard_placements(&heard), [], "nor while it is pressed");
        present(Presentation::default());
        let last = std::iter::from_fn(|| heard.try_recv().ok())
            .filter_map(|event| match event {
                NativeEvent::DockPlaced(g) => g,
                _ => None,
            })
            .last();
        assert_eq!(last, Some(grown(placed, 24)));
        sizes_changed(|sizes| sizes.taller = 0);
    }

    /// Mutations: keep the area it was placed with; let the panel go; place it as a display change
    /// does.
    #[test]
    fn a_new_text_size_grows_an_open_panel_and_keeps_it_open() {
        use kumochi_shell_core::presence::geometry::peek::TextSize;

        let (placed, heard) = a_placed_dock();
        let panel = Presentation {
            panel: Some(5),
            peek: Some(Visibility::Open),
        };
        present(panel);
        admit_panel(5, placed.position).expect("admitted");
        drop(heard_placements(&heard));
        for (text, wide) in [(1.5, 780), (2.25, 1170), (1.0, 520)] {
            assert!(sizes_changed(|sizes| sizes.text = TextSize::new(text)));
            <crate::platform::Os as crate::platform::Dock>::place_again();
            let [Some(grown)] = heard_placements(&heard)[..] else {
                panic!("placed once at {text}");
            };
            assert_eq!((grown.panel, grown.shapes.panel().rect[2]), (Some(5), wide));
        }
    }

    #[test]
    fn a_preview_ended_inside_its_move_moves_back() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        INSIDE.set(Some(|| {
            pointer::cancel();
        }));
        pointer::drag(BAR, SIDE);
        assert_eq!(
            heard_placements(&heard),
            [
                Some(opened(placed, 1)),
                Some(previewing(placed)),
                Some(opened(placed, 2))
            ]
        );
    }

    #[test]
    fn another_button_mid_drag_puts_the_dock_back() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        pointer::drag(BAR, SIDE);
        pointer::press_other();
        assert_eq!(pointer::preview(), None);
        assert_eq!(
            heard_placements(&heard),
            [
                Some(opened(placed, 1)),
                Some(previewing(placed)),
                Some(opened(placed, 2))
            ]
        );
    }

    #[test]
    fn only_a_hidden_presentation_ends_the_drag() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        pointer::drag(BAR, SIDE);
        present(OPEN);
        assert_eq!(pointer::preview(), Some(LEFT_HALF), "the peek still wanted");
        present(Presentation::default());
        assert_eq!(pointer::preview(), None);
        assert_eq!(
            heard_placements(&heard),
            [
                Some(opened(placed, 1)),
                Some(previewing(placed)),
                Some(placed)
            ]
        );
    }

    #[test]
    fn the_pointer_acts_on_each_confirmed_dock_and_on_nothing_once_hidden() {
        let (placed, _heard) = a_placed_dock();
        present(OPEN);
        assert_eq!(pointer::acts_on(), Some(opened(placed, 1)));
        hidden();
        assert_eq!(pointer::acts_on(), None);
    }

    #[test]
    fn refused_input_withdraws_the_dock_instead_of_confirming_the_card() {
        let (placed, heard) = a_placed_dock();
        let rest = Presentation {
            peek: Some(Visibility::Rest),
            panel: None,
        };
        present(rest);
        assert_eq!(heard_placements(&heard), [Some(rest.place(placed))]);
        pointer::native::REFUSE_INPUT.set(true);
        present(OPEN);
        assert_eq!(heard_placements(&heard), [None]);
        assert_eq!(PLACED.get(), None);
        assert_eq!(pointer::acts_on(), None);
        assert_eq!(pointer::native::INPUT.get(), None);
        assert_eq!(peek_opening(), PeekOpening::Closed);
        pointer::native::REFUSE_INPUT.set(false);
        draw(placed);
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 1))]);
    }

    #[test]
    fn hiding_disarms_input_before_the_visual_leaves_and_reports_afterwards() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        assert_eq!(heard_placements(&heard), [Some(opened(placed, 1))]);
        assert_eq!(pointer::native::INPUT.get(), Some(placed.shapes.bounds()));
        hide_with(|| {
            assert_eq!(pointer::native::INPUT.get(), None, "the visual is leaving");
            assert_eq!(pointer::acts_on(), None, "the visual is leaving");
            assert!(heard.is_empty());
        });
        assert_eq!(heard_placements(&heard), [None]);
    }

    #[test]
    fn the_pump_hears_the_dock_before_the_hover_over_it_and_the_leave_before_the_hide() {
        let (placed, heard) = a_placed_dock();
        pointer::native::AT.set(Some([1260, 10]));
        present(OPEN);
        let told: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
        assert!(
            matches!(
                told.as_slice(),
                [
                    NativeEvent::Display(_),
                    NativeEvent::DockPlaced(Some(g)),
                    NativeEvent::Pointer(PeekEvent::HoverEntered)
                ] if *g == opened(placed, 1)
            ),
            "{} told",
            told.len()
        );
        hidden();
        let told: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
        assert!(
            matches!(
                told.as_slice(),
                [
                    NativeEvent::Pointer(PeekEvent::HoverLeft),
                    NativeEvent::ScreenWoke,
                    NativeEvent::DockPlaced(None)
                ]
            ),
            "{} told",
            told.len()
        );
    }

    #[test]
    fn a_pump_hide_forgets_the_picture_and_a_failed_place_keeps_it() {
        let (placed, heard) = a_placed_dock();
        present(OPEN);
        hide_with(|| {});
        draw(placed);
        assert_eq!(
            heard_placements(&heard),
            [Some(opened(placed, 1)), None, Some(placed)]
        );
        present(OPEN);
        hidden();
        draw(placed);
        assert_eq!(
            heard_placements(&heard),
            [Some(opened(placed, 2)), None, Some(opened(placed, 3))]
        );
    }

    #[test]
    fn an_envelope_flips_to_a_bottom_left_frame_in_points() {
        let placed = frame([100, 40, 600, 200], 2.0, 982.0).expect("a frame");
        assert_eq!(
            placed,
            NSRect::new(NSPoint::new(50.0, 862.0), NSSize::new(300.0, 100.0))
        );
        let placed = frame([-1440, 0, 1440, 900], 1.0, 900.0).expect("a frame");
        assert_eq!(
            placed,
            NSRect::new(NSPoint::new(-1440.0, 0.0), NSSize::new(1440.0, 900.0))
        );
    }

    #[test]
    fn only_a_change_in_where_the_dock_shows_is_told() {
        let at = |position| DockGeometry::new(position, [0, 0, 2560, 1392], 1.0, None);
        let (top, left) = (at(Position::TopCenter), at(Position::MiddleLeft));
        assert!(top.is_some() && left.is_some() && top != left);
        let told = |before, now| match placed(before, now) {
            Some(NativeEvent::DockPlaced(geometry)) => Some(geometry),
            _ => None,
        };
        assert_eq!(told(None, top), Some(top));
        assert_eq!(told(top, top), None);
        assert_eq!(told(top, left), Some(left));
        assert_eq!(told(top, None), Some(None));
        assert_eq!(told(None, None), None);
    }

    #[test]
    fn a_hide_or_newer_place_inside_a_place_supersedes_it() {
        let place = begin();
        assert!(current(place));
        hidden();
        assert!(!current(place));
        let outer = begin();
        let inner = begin();
        assert!(!current(outer));
        assert!(current(inner));
    }

    #[test]
    fn an_empty_envelope_or_no_scale_has_no_frame() {
        assert_eq!(frame([0, 0, 0, 10], 1.0, 900.0), None);
        assert_eq!(frame([0, 0, 10, -1], 1.0, 900.0), None);
        assert_eq!(frame([0, 0, 10, 10], 0.0, 900.0), None);
        assert_eq!(frame([0, 0, 10, 10], -1.0, 900.0), None);
        assert_eq!(frame([0, 0, 10, 10], f32::NAN, 900.0), None);
        assert_eq!(frame([0, 0, 10, 10], f32::INFINITY, 900.0), None);
    }
}
