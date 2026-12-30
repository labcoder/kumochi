//! The Mac dock's input panel takes the shared peek rows and tracks the approach beside a camera
//! cutout without taking its clicks. The visual window passes the pointer through everywhere.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Weak;

use kumochi_shell_core::escape::{self, EscapeAsk, Front};
use kumochi_shell_core::platform::input::{Button, Input, input};
use kumochi_shell_core::presence::drag::Event;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::{DockArea, Hit, Press, Visibility};
use nsh_platform_macos::objc2_foundation::{NSPoint, NSRect};

use super::{binding, dock, keys};
use crate::platform::app::holds_peek;
use crate::platform::shell::pointer::{Dragged, Left, PeekPointer, PullInput};
use crate::platform::shell::pull::{Origin, PULL_ENABLED};
use crate::platform::shell::seat::{self, Perched};
use crate::platform::shell::{DockGeometry, KeyEffect, NativeEvent};
use crate::ui::attention::{dock_leave, dock_move};

/// What the pointer did, at a point in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Contact {
    Moved([i32; 2]),
    Tracking,
    Down([i32; 2]),
    Dragged([i32; 2]),
    Up([i32; 2]),
    Left,
    /// Another button went down.
    Other,
}

/// What a contact asks of the dock once the pointer is let go.
enum Heard {
    Told(NativeEvent),
    Drag(Dragged),
}

type EscapeLease = escape::EscapeLease<(), native::Escape, native::EscapeRefused>;
type DragEscape = escape::DragEscape<(), native::Escape, native::EscapeRefused>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelInput {
    Clicks,
    HoverOnly,
    /// Presses on a seated Kumo.
    #[cfg_attr(test, expect(dead_code, reason = "only the real panel has it"))]
    Handle,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Regions {
    clicks: [Option<[i32; 4]>; 3],
    approach: Option<[i32; 4]>,
    /// Where Kumo can stand, above the card or beside it: only the shared rows of his body take
    /// input there, so the rectangle fallback, which can't pass the rest through, leaves it out.
    kumo: Option<[i32; 4]>,
    bounds: Option<[i32; 4]>,
}

impl Regions {
    /// Intersect the shared rows with the Mac's menu and side Dock limits. Never paint the
    /// hover-only approach. The mark can overlap the clipped band; the painter copies alpha.
    fn spans(&self, g: &DockGeometry, y: i32) -> impl Iterator<Item = [i32; 2]> {
        let rows = g.input_shapes().row_spans(y, visibility(g));
        self.clicks
            .into_iter()
            .chain([self.kumo])
            .flatten()
            .flat_map(move |[x, top, w, h]| {
                rows.into_iter().flatten().filter_map(move |[left, right]| {
                    let span = [x.max(left), (x + w).min(right)];
                    ((top..top + h).contains(&y) && span[0] < span[1]).then_some(span)
                })
            })
    }

    fn requested(g: Option<&DockGeometry>) -> Self {
        Self::with_pull(g, PULL_ENABLED)
    }

    #[expect(clippy::fn_params_excessive_bools, reason = "the one switch")]
    fn with_pull(g: Option<&DockGeometry>, enabled: bool) -> Self {
        let Some(g) = g.filter(|g| g.visibility.is_some()) else {
            return Self::default();
        };
        // A resized window can still receive a click in its old frame after AppKit reports
        // the new one. Keep the full extent even at rest and change only its pixels.
        let mut bounds = if enabled { g.proxy } else { g.shapes.bounds() };
        let approach = approach(g);
        if let Some([ax, ay, aw, ah]) = approach {
            let [x, y, width, height] = bounds;
            let left = x.min(ax);
            let top = y.min(ay);
            bounds = [
                left,
                top,
                (x + width).max(ax + aw) - left,
                (y + height).max(ay + ah) - top,
            ];
        }
        Self {
            clicks: owned(g),
            approach: approach.filter(|_| g.preview.is_none() && g.panel.is_none()),
            kumo: enabled.then(|| clipped(g.proxy, g.area.work)).flatten(),
            bounds: Some(whole_points(bounds, g.scale)),
        }
    }

    fn panels(&mut self) -> impl Iterator<Item = (&mut Option<[i32; 4]>, PanelInput)> {
        self.clicks
            .iter_mut()
            .map(|rect| (rect, PanelInput::Clicks))
            .chain([(&mut self.approach, PanelInput::HoverOnly)])
    }

    fn accepts_rectangles(&self, shown: &Self) -> bool {
        self == shown
    }

    fn hovers(&self, at: [i32; 2], target: Option<Press>) -> bool {
        target.is_some() || self.approach.is_some_and(|rect| contains(rect, at))
    }
}

/// `AppKit` floors half-point window frames. Round only the outer window, never its input rows.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "the Mac display scale is a positive integer converted from u16"
)]
fn whole_points([x, y, width, height]: [i32; 4], scale: f32) -> [i32; 4] {
    assert!(
        scale >= 1.0 && scale.fract() == 0.0,
        "Mac display scale must be a positive integer"
    );
    let step = scale as i32;
    let down = |n: i32| n - n.rem_euclid(step);
    let up = |n: i32| n + (-n).rem_euclid(step);
    let (left, top) = (down(x), down(y));
    [left, top, up(x + width) - left, up(y + height) - top]
}

fn approach(g: &DockGeometry) -> Option<[i32; 4]> {
    let top = g.area.top?;
    let [left, right, bottom] = top.cutout?;
    let [_, y, width, height] = g.shapes.pill().rect;
    // The bar under the housing is the top centre's, wherever the layout puts that.
    let centred = Position::TopCenter.peek_shapes(g.area, g.scale)?.pill();
    if y != bottom || g.shapes.pill() != centred {
        return None;
    }
    let band = g.shapes.owned_rects(Visibility::Rest)[0]?;
    let shoulder = (band[2] - width) / 2;
    let start = (left - shoulder).max(0);
    let end = right.saturating_add(shoulder).min(top.width);
    Some([start, 0, end - start, y + height])
}

/// The confirmed dock the pointer acts on, the shared rules' press, hover, bar drag and pull, the
/// peek's visible button, and plain Esc, held while the bar or Kumo is, or a drawing is shown.
struct Pointer {
    geometry: Option<DockGeometry>,
    regions: Regions,
    rules: PeekPointer,
    action: Weak<kumochi_shell_core::presence::geometry::peek::Action>,
    escape: Rc<EscapeLease>,
    held: Option<DragEscape>,
    /// What to tell once the pointer is let go, in order: a pull's release reads other windows.
    told: Vec<NativeEvent>,
}

impl Default for Pointer {
    fn default() -> Self {
        Self {
            geometry: None,
            regions: Regions::default(),
            rules: PeekPointer::default(),
            action: Weak::new(),
            escape: {
                let lease = EscapeLease::new(native::escape, |refused| {
                    binding::tell(NativeEvent::PlainEscape(KeyEffect::EscapeRefused(refused)));
                });
                lease.arm(());
                lease
            },
            held: None,
            told: Vec::new(),
        }
    }
}

thread_local! {
    static POINTER: RefCell<Pointer> = RefCell::default();
}

/// Runs `step` on the pointer, then tells what it left to tell with the pointer let go.
fn with_pointer<R>(step: impl FnOnce(&mut Pointer) -> R) -> R {
    let (answer, told) = POINTER.with_borrow_mut(|pointer| {
        let answer = step(pointer);
        (answer, std::mem::take(&mut pointer.told))
    });
    for event in told {
        seat::tell(event);
    }
    answer
}

fn visibility(g: &DockGeometry) -> Visibility {
    if g.peek_open() {
        Visibility::Open
    } else {
        Visibility::Rest
    }
}

/// Bounds of the band, or the open corridor and card. Outside the work area only the mark takes input.
fn owned(g: &DockGeometry) -> [Option<[i32; 4]>; 3] {
    if g.visibility.is_none() {
        return [None; 3];
    }
    let [strip, card] = g.shapes.owned_rects(visibility(g));
    let usable = strip.and_then(|strip| clipped(strip, g.area.work));
    if usable == strip {
        [strip, None, card]
    } else {
        [Some(g.shapes.pill().rect), usable, card]
    }
}

/// The part of a rectangle inside the `work` area.
fn clipped([x, y, width, height]: [i32; 4], [wx, wy, ww, wh]: [i32; 4]) -> Option<[i32; 4]> {
    let left = x.max(wx);
    let top = y.max(wy);
    let right = (x + width).min(wx + ww);
    let bottom = (y + height).min(wy + wh);
    (left < right && top < bottom).then_some([left, top, right - left, bottom - top])
}

fn confirmed(
    rect: Option<[i32; 4]>,
    wanted: NSRect,
    visible_frame: Option<NSRect>,
) -> Option<[i32; 4]> {
    rect.filter(|_| visible_frame == Some(wanted))
}

fn contains([x, y, width, height]: [i32; 4], [px, py]: [i32; 2]) -> bool {
    (x..x + width).contains(&px) && (y..y + height).contains(&py)
}

impl Pointer {
    /// Acts on `geometry` from now, the pointer at `at`; a changed dock drops the press, and one that
    /// no longer has Kumo's perch ends his pull.
    fn set(
        &mut self,
        geometry: Option<DockGeometry>,
        regions: Regions,
        at: Option<[i32; 2]>,
        holds_peek: fn() -> bool,
    ) -> Option<NativeEvent> {
        let geometry = geometry.filter(|g| g.visibility.is_some());
        if !self.rules.keeps_pull(self.geometry, geometry) {
            self.end_pull(Event::SourceClosed);
        }
        if geometry.is_none() {
            self.rules.cancel();
            self.give_back();
        }
        if self.geometry != geometry || self.regions != regions {
            self.rules.drop_press();
        }
        let site = |g: DockGeometry| (g.envelope, g.proxy, g.scale.to_bits(), g.peek_open());
        if self.geometry.map(site) != geometry.map(site) || self.regions != regions {
            dock_leave();
        }
        self.geometry = geometry;
        self.regions = regions;
        if !geometry.is_some_and(|g| g.visibility == Some(Visibility::Open)) {
            self.action = Weak::new();
        }
        // The bar moves under the pointer while it previews; the drop's next move enters again.
        if geometry.is_some_and(|g| g.preview.is_some()) {
            self.rules.forget_hover();
            return None;
        }
        // The pull keeps the peek open wherever the pointer goes, and tells the leave as it ends.
        if self.rules.pulling() {
            return None;
        }
        let inside = at.is_some_and(|at| self.regions.hovers(at, self.target(at)));
        self.rules.hover(inside, holds_peek)
    }

    /// What the pointer at `at` would press: only a shape an owned rectangle holds.
    fn target(&self, at: [i32; 2]) -> Option<Press> {
        let g = self.geometry?;
        if !self
            .regions
            .clicks
            .into_iter()
            .chain([self.regions.kumo])
            .flatten()
            .any(|rect| contains(rect, at))
        {
            return None;
        }
        let action = self.action.upgrade().map(|action| *action);
        let hit = g
            .input_shapes()
            .hit_with_action(at, visibility(&g), g.scale, action)?;
        Some(Press {
            hit,
            touch_or_pen: false,
        })
    }

    /// Acts on `contact`, and gives plain Esc back once the bar isn't held.
    fn on(&mut self, contact: Contact, holds_peek: fn() -> bool) -> Option<Heard> {
        let heard = self.contact(contact, holds_peek);
        self.give_back();
        heard
    }

    /// Acts on `contact`; a drop waiting for its replay ignores the pointer.
    fn contact(&mut self, contact: Contact, holds_peek: fn() -> bool) -> Option<Heard> {
        if self.rules.awaiting_replay().is_some() {
            dock_leave();
            return None;
        }
        if self.rules.pulling() {
            dock_leave();
            return self.pulling(contact, holds_peek);
        }
        if self.rules.held_stamp().is_some() {
            dock_leave();
            return self.dragging(contact, holds_peek);
        }
        let told = match contact {
            Contact::Tracking => {
                let at = native::pointer_at(self.geometry?.scale)?;
                self.rules
                    .hover(self.regions.hovers(at, self.target(at)), holds_peek)
            }
            Contact::Moved(at) => {
                self.rules.drop_press();
                let target = self.target(at);
                if let Some(g) = self.geometry.as_ref().filter(|_| target.is_some()) {
                    dock_move(g, at);
                } else {
                    dock_leave();
                }
                self.rules
                    .hover(self.regions.hovers(at, target), holds_peek)
            }
            Contact::Left => {
                dock_leave();
                self.rules.drop_press();
                self.rules.hover(false, holds_peek)
            }
            Contact::Down(at) => {
                let target = self.target(at);
                let corridor = |g: DockGeometry| g.shapes.bar_or_corridor(at);
                let start = self.geometry.is_some_and(corridor).then_some(at);
                self.rules.press(target, start);
                if target.is_some_and(|press| press.hit == Hit::Kumo) {
                    self.ask_kumo(Origin::Dock, at);
                } else if let (Some(g), Some(_), Some(_)) = (self.geometry, target, start)
                    && self
                        .rules
                        .press_bar(at, g.area, g.scale, input(Input::stamp))
                {
                    // A refused Esc leaves the drag going: unlike Windows', it's no capture.
                    self.held = self.escape.drag(());
                }
                None
            }
            Contact::Dragged(at) => {
                let target = self.target(at);
                self.retain_tap(target, at);
                self.rules
                    .hover(self.regions.hovers(at, target), holds_peek)
            }
            Contact::Up(at) => {
                let target = self.target(at);
                self.retain_tap(target, at);
                self.rules.release(target)
            }
            Contact::Other => {
                self.rules.drop_press();
                None
            }
        };
        told.map(Heard::Told)
    }

    /// Asks for Kumo's pull by a press on him at `at`.
    fn ask_kumo(&self, origin: Origin, at: [i32; 2]) {
        let ask = self.rules.ask_kumo(input(Input::stamp), origin, at);
        if ask.is_some_and(|ask| !binding::try_tell(ask)) {
            self.rules.pulled(Event::SourceClosed);
        }
    }

    /// Acts on `contact` with the handle of a Kumo seated as `seat`: a press asks for his pull, and
    /// what follows it goes to the pull as one off the peek does. The dock hears of nothing else.
    fn on_handle(
        &mut self,
        contact: Contact,
        seat: Option<Perched>,
        holds_peek: fn() -> bool,
    ) -> Option<Heard> {
        if !self.rules.pulling() {
            if let (Contact::Down(at), Some(seat)) = (contact, seat) {
                self.ask_kumo(Origin::App(seat), at);
            }
            return None;
        }
        let heard = self.pulling(contact, holds_peek);
        self.give_back();
        heard
    }

    /// Acts on `contact` while the bar is pressed. `AppKit` sends the pressing panel the drag and
    /// its release wherever the pointer goes, so no capture is needed.
    fn dragging(&mut self, contact: Contact, holds_peek: fn() -> bool) -> Option<Heard> {
        let (event, at) = match contact {
            Contact::Dragged(at) => (
                Event::Move {
                    at,
                    pressed: Some(Button::Left),
                },
                at,
            ),
            Contact::Up(at) => (
                Event::Up {
                    at,
                    button: Button::Left,
                },
                at,
            ),
            // Passing from one panel into another or out of them is no move of the bar.
            Contact::Moved(_) | Contact::Tracking | Contact::Left => return None,
            // Another button, or a press whose release went unseen.
            Contact::Down(_) | Contact::Other => {
                return self.rules.cancel().then_some(Heard::Drag(Dragged::Lost));
            }
        };
        let target = self.target(at);
        self.retain_tap(target, at);
        let drag = self.rules.dragged(event, target, self.geometry);
        if matches!(drag, Dragged::Clicked(None)) && target.is_none() {
            return self
                .rules
                .hover(self.regions.hovers(at, target), holds_peek)
                .map(Heard::Told);
        }
        Some(Heard::Drag(drag))
    }

    /// Acts on `contact` while a press on Kumo has the pointer, granted or not, which `AppKit` sends
    /// the pressing panel as it does the bar's.
    fn pulling(&mut self, contact: Contact, holds_peek: fn() -> bool) -> Option<Heard> {
        let ended = match contact {
            Contact::Dragged(at) => {
                let moved = Event::Move {
                    at,
                    pressed: Some(Button::Left),
                };
                return self.rules.pulled(moved).map(Heard::Told);
            }
            Contact::Up(at) => Event::Up {
                at,
                button: Button::Left,
            },
            Contact::Moved(_) | Contact::Tracking | Contact::Left => return None,
            Contact::Down(_) | Contact::Other => Event::Preempt,
        };
        self.stop_pull(ended, holds_peek);
        None
    }

    /// Ends the press on Kumo by `event`: tells how, then gives plain Esc back. A release can drop
    /// him, so it is told only once Esc is given back, and as lost if the system kept it. Whether
    /// there was a press: it may have held back a leave.
    fn end_pull(&mut self, event: Event<[i32; 2]>) -> bool {
        let Some(ended) = self.rules.pulled(event) else {
            return false;
        };
        self.rules.drop_press();
        if let NativeEvent::Pull(stamp, PullInput::Up(_)) = ended {
            self.give_back();
            self.told.push(if native::escape_trusted() {
                ended
            } else {
                NativeEvent::Pull(stamp, PullInput::Lost)
            });
        } else {
            self.told.push(ended);
            self.give_back();
        }
        true
    }

    /// Ends the press on Kumo by `event`, and tells the leave it held back.
    fn stop_pull(&mut self, event: Event<[i32; 2]>, holds_peek: fn() -> bool) {
        if self.end_pull(event) {
            self.hover_again(holds_peek);
        }
    }

    /// Plain Esc while the bar is held ends its drag and press; whether a preview ended. Esc with
    /// no drag in progress leaves the pointer alone.
    fn interrupt(&mut self) -> bool {
        if self.rules.held_stamp().is_none() {
            return false;
        }
        let moved = self.rules.cancel();
        self.give_back();
        if !moved {
            // A press lost before its preview began leaves the hover as it was: the pointer's
            // own place now says whether it still hovers.
            self.hover_again(crate::platform::app::holds_peek);
        }
        moved
    }

    /// Re-reads the hover at the pointer's own place and tells any change, for a press that
    /// ended with no pointer event to clear it.
    fn hover_again(&mut self, holds_peek: fn() -> bool) {
        let Some(scale) = self.geometry.map(|g| g.scale) else {
            return;
        };
        let Some(at) = native::pointer_at(scale) else {
            return;
        };
        let inside = self.regions.hovers(at, self.target(at));
        if let Some(event) = self.rules.hover(inside, holds_peek) {
            self.told.push(event);
        }
    }

    /// Checks the held bar or Kumo against the `left` button now. The shared rule gives a release
    /// that never came one more check to arrive, and one still queued ten, since this watch can run
    /// ahead of the queue; then it ends the drag. A press on Kumo that has no grant yet has nothing
    /// to lose by ending at once, and a link on its way out ends his pull even if the pump is stuck.
    fn watch(&mut self, left: Left) -> Watch {
        if self.rules.pulling() {
            let gone = match self.rules.held_stamp() {
                Some(_) => self.rules.lost(left),
                None => left != Left::Down,
            };
            if !gone && !keys::stopping() {
                return Watch::Again;
            }
            self.stop_pull(Event::SourceClosed, holds_peek);
            return Watch::Stop;
        }
        if self.rules.held_stamp().is_none() {
            return Watch::Stop;
        }
        if self.rules.lost(left) {
            Watch::Lost(self.interrupt())
        } else {
            Watch::Again
        }
    }

    /// Gives plain Esc back once neither the bar nor Kumo is held.
    fn give_back(&mut self) {
        if self.rules.held_stamp().is_none() {
            self.held = None;
        }
    }

    fn retain_tap(&self, target: Option<Press>, at: [i32; 2]) {
        match self.geometry {
            Some(g) => self.rules.retain_tap(target, at, g),
            None => self.rules.drop_press(),
        }
    }
}

/// `at`, in points from the primary display's bottom-left, as the physical pixel it falls in on
/// a display `primary` points high at `scale`.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a floored coordinate already checked to fit an i32"
)]
fn physical(at: NSPoint, scale: f32, primary: f64) -> Option<[i32; 2]> {
    let scale = f64::from(scale);
    let point = [at.x * scale, (primary - at.y) * scale].map(f64::floor);
    let fits = |v: f64| (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&v);
    point
        .iter()
        .all(|&v| fits(v))
        .then(|| point.map(|v| v as i32))
}

/// Only accepted input can start a peek opening. A picture requesting no input is valid.
pub(super) fn place(
    g: DockGeometry,
    before: Option<DockGeometry>,
) -> Option<(DockGeometry, Option<NativeEvent>)> {
    let (regions, at) = native::show(Some(g))?;
    let g = g.confirmed_after(before);
    let hover =
        with_pointer(|pointer| pointer.set(Some(g), regions, at, crate::platform::app::holds_peek));
    Some((g, hover))
}

pub(super) fn hide() -> Option<NativeEvent> {
    let (regions, at) = native::show(None).unwrap_or_default();
    with_pointer(|pointer| pointer.set(None, regions, at, crate::platform::app::holds_peek))
}

/// Does what a contact was `heard` to ask, then fits the dock to its sizes if that let it go.
fn answer(heard: Option<Heard>) {
    if let Some(heard) = heard {
        act(heard);
    }
    dock::fit();
}

/// Does what `heard` asks: a release the pump can't hear is never replayed, so its preview ends.
fn act(heard: Heard) {
    match heard {
        Heard::Told(event) => seat::tell(event),
        Heard::Drag(Dragged::Still | Dragged::Clicked(None)) => {}
        Heard::Drag(Dragged::Previewed | Dragged::Lost) => dock::moved(),
        Heard::Drag(Dragged::Clicked(Some(click))) => binding::tell(click),
        Heard::Drag(Dragged::Dropped { told, stamp }) => {
            if !binding::try_tell(told) && settle(stamp) {
                dock::moved();
            }
        }
    }
}

/// The area the dock shown as `g` takes now.
pub(super) fn area(g: DockGeometry) -> DockArea {
    POINTER.with_borrow(|pointer| pointer.rules.area(g))
}

/// Where the bar's drag shows the dock, until its release is replayed.
pub(super) fn preview() -> Option<Position> {
    POINTER.with_borrow(|pointer| pointer.rules.preview())
}

/// Ends the bar's drag, Kumo's pull and any press; whether a preview ended.
pub(super) fn cancel() -> bool {
    dock_leave();
    with_pointer(|pointer| {
        pointer.stop_pull(Event::SourceClosed, holds_peek);
        let moved = pointer.rules.cancel();
        pointer.give_back();
        moved
    })
}

/// Ends a press on Kumo, granted or not.
pub(super) fn cancel_pull() {
    with_pointer(|pointer| pointer.stop_pull(Event::SourceClosed, holds_peek));
    dock::fit();
}

/// Ends a press on a seated Kumo that still waits for its grant.
pub(super) fn drop_handle() {
    with_pointer(|pointer| {
        if pointer.rules.asked_off_a_seat() {
            pointer.stop_pull(Event::SourceClosed, holds_peek);
        }
    });
    dock::fit();
}

/// Whether a press on a seated Kumo has the pointer.
pub(super) fn pulls_off_a_seat() -> bool {
    POINTER.with_borrow(|pointer| matches!(pointer.rules.pull_origin(), Some(Origin::App(_))))
}

/// The pump admitted the press `stamp` on Kumo: takes plain Esc and holds him if the press still
/// waits, its button is down and he still sits where it was made, else aborts it. A stale grant does
/// nothing. No capture is needed, but with no Esc to end it there is no pull.
pub(super) fn grant_pull(stamp: u64) {
    let Some(lease) = POINTER.with_borrow(|pointer| {
        pointer
            .rules
            .asked(stamp)
            .then(|| Rc::clone(&pointer.escape))
    }) else {
        return;
    };
    let ready = || !keys::stopping() && native::only_left_down() && native::escape_trusted();
    let escape = ready().then(|| lease.drag(())).flatten();
    // Read again: the press may have ended while the system took Esc.
    let escape = escape.filter(|_| ready());
    with_pointer(|pointer| {
        let caught_up = escape.and_then(|escape| {
            if let Some(Origin::App(sat)) = pointer.rules.pull_origin()
                && !(pointer.rules.asked(stamp) && seat::lift(stamp, sat.revision))
            {
                return None;
            }
            let caught_up = pointer.rules.hold_kumo(stamp)?;
            pointer.held = Some(escape);
            Some(caught_up)
        });
        match caught_up {
            Some(moved) => pointer.told.push(moved),
            None if pointer.rules.asked(stamp) => {
                pointer.stop_pull(Event::SourceClosed, holds_peek);
            }
            None => {}
        }
    });
    dock::fit();
}

/// What a check of the held bar's or Kumo's button found.
#[derive(Debug, PartialEq, Eq)]
enum Watch {
    /// Neither is held: checking stops.
    Stop,
    /// Check again.
    Again,
    /// The button went up and no release came: the drag ended, and whether its preview did.
    Lost(bool),
}

/// Checks the held bar against the `left` button now, and ends a drag whose release never came,
/// with its Esc; whether to check again.
fn watched(left: Left) -> bool {
    match with_pointer(|pointer| pointer.watch(left)) {
        Watch::Again => {
            seat::still();
            true
        }
        Watch::Stop => {
            dock::fit();
            false
        }
        Watch::Lost(moved) => {
            if moved {
                dock::moved();
            }
            dock::fit();
            false
        }
    }
}

/// Plain Esc was pressed: it ends Kumo's pull that holds it, or the bar's drag, and the dock shows
/// at its place again; else it is the shown drawing's, the typing panel's own while that has the
/// keyboard. A press on Kumo with no grant yet never took Esc, so it ends and the drawing hears it.
fn escape_pressed() {
    let pulled = POINTER
        .with_borrow(|pointer| pointer.rules.pulling() && pointer.rules.held_stamp().is_some());
    if pulled {
        // Before the ending is told, and with the pointer let go: it can end a talk hold.
        keys::pull_escape();
    }
    with_pointer(|pointer| pointer.stop_pull(Event::Escape, holds_peek));
    if pulled {
        dock::fit();
        return;
    }
    if native::owner() == kumochi_shell_core::escape::SpeechEscapeOwner::Panel
        && let Some(serial) = crate::platform::dismiss_escape_owner()
    {
        binding::tell(NativeEvent::DismissEscape(serial));
        return;
    }
    let (dragged, moved) = with_pointer(|pointer| (pointer.held.is_some(), pointer.interrupt()));
    if moved {
        dock::moved();
    }
    dock::fit();
    if !dragged {
        binding::tell(NativeEvent::PlainEscape(KeyEffect::Escape(native::owner())));
    }
}

/// Holds plain Esc for a shown drawing, or gives the drawing's hold back; the pump tells whether
/// the system refused it.
pub(super) fn draw(ask: EscapeAsk) {
    let lease = POINTER.with_borrow(|pointer| std::rc::Rc::clone(&pointer.escape));
    lease.draw(ask);
}

/// Which window is in front for plain Esc: while one of ours is, a drawing gives the hold back, so
/// that window and its composition see Esc; a drag holds it whichever is.
pub(super) fn front(front: Front) {
    let lease = POINTER.with_borrow(|pointer| std::rc::Rc::clone(&pointer.escape));
    lease.front(front);
}

/// Ends the preview of the release `stamp`; whether it did.
pub(super) fn settle(stamp: u64) -> bool {
    POINTER.with_borrow(|pointer| pointer.rules.settle(stamp))
}

/// Presses the bar at `from` and drags it to `to`, as the panels would hear it, for the dock's
/// tests.
#[cfg(test)]
pub(super) fn drag(from: [i32; 2], to: [i32; 2]) {
    hear(Contact::Down(from));
    drag_to(to);
}

/// Moves the pointer with no button down, as the panels would hear it, for the dock's tests.
#[cfg(test)]
pub(super) fn move_to(at: [i32; 2]) {
    hear(Contact::Moved(at));
}

#[cfg(test)]
pub(super) fn drag_to(to: [i32; 2]) {
    hear(Contact::Dragged(to));
}

/// Presses another button, as the panels would hear it, for the dock's tests.
#[cfg(test)]
pub(super) fn press_other() {
    hear(Contact::Other);
}

/// Lets the bar go at `at`, as the panels would hear it, for the dock's tests.
#[cfg(test)]
pub(super) fn let_go(at: [i32; 2]) {
    hear(Contact::Up(at));
}

#[cfg(test)]
fn hear(contact: Contact) {
    answer(with_pointer(|pointer| pointer.on(contact, || false)));
}

/// The confirmed dock the pointer acts on now.
#[cfg(test)]
pub(super) fn acts_on() -> Option<DockGeometry> {
    POINTER.with_borrow(|pointer| pointer.geometry)
}

/// Keeps the peek's visible button, so a press can take it while it lives.
pub(super) fn action(offer: Weak<kumochi_shell_core::presence::geometry::peek::Action>) {
    if offer.strong_count() != 0 {
        POINTER.with_borrow_mut(|pointer| pointer.action = offer);
    }
}

#[cfg(not(test))]
#[expect(
    unsafe_code,
    reason = "the pointer panel's own view class, the view's initializer, its tracking area, its delayed check and the run loop mode it peeks in"
)]
pub(super) mod native {
    use std::cell::{Cell, RefCell};

    use kumochi_shell_core::escape::SpeechEscapeOwner;
    use nsh_platform_macos::objc2::rc::Retained;
    use nsh_platform_macos::objc2::runtime::{AnyObject, NSObjectProtocol};
    use nsh_platform_macos::objc2::{
        AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
    };
    use nsh_platform_macos::objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSColor, NSEvent, NSEventMask,
        NSEventTrackingRunLoopMode, NSPanel, NSResponder, NSStatusWindowLevel, NSTrackingArea,
        NSTrackingAreaOptions, NSView, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
        NSWindowStyleMask,
    };
    use nsh_platform_macos::objc2_foundation::{
        NSDate, NSObject, NSObjectNSDelayedPerforming, NSPoint, NSRect,
    };

    pub(super) use kumochi_shell_core::platform::macos::escape::{
        MacEscape as Escape, MacEscapeRefused as EscapeRefused, plain_trusted as escape_trusted,
    };

    use super::super::dock;
    use super::{
        Contact, DockGeometry, Left, POINTER, PanelInput, Regions, answer, confirmed,
        escape_pressed, physical, watched, with_pointer,
    };

    mod alpha;
    pub(in crate::platform::macos) mod handle;

    /// Rebuild with `false` if `WindowServer` swallows clicks in the clear frame.
    const ALPHA_PANEL: bool = true;

    thread_local! {
        /// The alpha panel uses the first slot. The rectangle fallback can use all four.
        static PANELS: RefCell<[Option<Retained<NSPanel>>; 4]> = const { RefCell::new([const { None }; 4]) };
        /// The primary display's height in points the panels were framed with.
        static PRIMARY: Cell<f64> = const { Cell::new(0.0) };
        /// A check of the held bar's or Kumo's button is pending.
        static WATCHING: Cell<bool> = const { Cell::new(false) };
    }

    define_class!(
        /// The pointer panel's view: takes each press and move over the panel, a first click
        /// included, and hands it to the pointer.
        // SAFETY: NSView's real ancestry and AppKit's drawing and event signatures.
        #[unsafe(super(NSView, NSResponder, NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "DockPointerView"]
        #[ivars = PanelInput]
        struct View;

        // SAFETY: an NSView subclass meets NSObjectProtocol through NSObject.
        unsafe impl NSObjectProtocol for View {}

        impl View {
            #[unsafe(method(isFlipped))]
            fn is_flipped(&self) -> bool {
                ALPHA_PANEL || *self.ivars() == PanelInput::Handle
            }

            #[unsafe(method(drawRect:))]
            fn draw_rect(&self, _dirty: NSRect) {
                if *self.ivars() == PanelInput::Handle {
                    handle::draw(self);
                } else if ALPHA_PANEL {
                    alpha::draw(self);
                }
            }

            #[unsafe(method(acceptsFirstMouse:))]
            fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
                true
            }

            #[unsafe(method(mouseDown:))]
            fn mouse_down(&self, event: &NSEvent) {
                heard(self, Contact::Down, event);
            }

            #[unsafe(method(mouseDragged:))]
            fn mouse_dragged(&self, event: &NSEvent) {
                heard(self, Contact::Dragged, event);
            }

            #[unsafe(method(mouseUp:))]
            fn mouse_up(&self, event: &NSEvent) {
                heard(self, Contact::Up, event);
            }

            #[unsafe(method(rightMouseDown:))]
            fn right_mouse_down(&self, event: &NSEvent) {
                heard(self, |_| Contact::Other, event);
            }

            #[unsafe(method(otherMouseDown:))]
            fn other_mouse_down(&self, event: &NSEvent) {
                heard(self, |_| Contact::Other, event);
            }

            #[unsafe(method(mouseMoved:))]
            fn mouse_moved(&self, event: &NSEvent) {
                heard(self, Contact::Moved, event);
            }

            #[unsafe(method(mouseEntered:))]
            fn mouse_entered(&self, event: &NSEvent) {
                heard(self, |_| Contact::Tracking, event);
            }

            /// Where it went: from one panel into the other is no leave.
            #[unsafe(method(mouseExited:))]
            fn mouse_exited(&self, event: &NSEvent) {
                if *self.ivars() != PanelInput::Handle {
                    super::dock_leave();
                }
                heard(self, |_| Contact::Tracking, event);
            }

            /// Checks the held button, until neither the bar nor Kumo is held.
            #[unsafe(method(watchRelease))]
            fn watch_release(&self) {
                let again = watched(left(self.mtm()));
                WATCHING.set(again);
                if again {
                    watch_later(self);
                }
            }
        }
    );

    /// The view, tracking the pointer over all of itself whether or not the app is active.
    fn view(mtm: MainThreadMarker, input: PanelInput) -> Retained<View> {
        let view = View::alloc(mtm).set_ivars(input);
        // SAFETY: NSView's designated initializer, on a view just allocated.
        let view: Retained<View> = unsafe { msg_send![super(view), initWithFrame: NSRect::ZERO] };
        let mut options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        if input == PanelInput::Clicks {
            options |= NSTrackingAreaOptions::MouseMoved;
        }
        track(&view, NSRect::ZERO, options);
        view
    }

    fn track(
        view: &NSView,
        rect: NSRect,
        options: NSTrackingAreaOptions,
    ) -> Retained<NSTrackingArea> {
        let owner: &AnyObject = view.as_ref();
        // SAFETY: the view owns the area and keeps it while it lives; there is no user info.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                rect,
                options,
                Some(owner),
                None,
            )
        };
        view.addTrackingArea(&area);
        area
    }

    /// A clear panel that never activates the app or takes the keyboard, above the dock on every
    /// workspace. A passive panel tracks only crossings and passes clicks through.
    fn new_panel(mtm: MainThreadMarker, input: PanelInput) -> Retained<NSPanel> {
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            NSRect::ZERO,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setLevel(NSStatusWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        panel.setHidesOnDeactivate(false);
        let view = view(mtm, input);
        if ALPHA_PANEL || input == PanelInput::Handle {
            view.setWantsLayer(true);
            panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
            panel.setAcceptsMouseMovedEvents(true);
        } else {
            panel.setIgnoresMouseEvents(input == PanelInput::HoverOnly);
        }
        panel.setContentView(Some(&view));
        panel
    }

    /// The confirmed regions and current pointer location, or none if the panel was refused.
    pub(super) fn show(g: Option<DockGeometry>) -> Option<(Regions, Option<[i32; 2]>)> {
        let mtm = MainThreadMarker::new()?;
        let primary = dock::primary(mtm);
        if let Some(height) = primary {
            PRIMARY.set(height);
        }
        let mut rects = Regions::requested(g.as_ref());
        let mut panels = PANELS.with_borrow(Clone::clone);
        let accepted = if ALPHA_PANEL {
            alpha::show(mtm, &mut panels[0], g, rects, primary) || rects.bounds.is_none()
        } else {
            let wanted = rects;
            rectangles(mtm, &mut panels, g, &mut rects, primary);
            wanted.accepts_rectangles(&rects)
        };
        PANELS.with_borrow_mut(|slots| *slots = panels);
        let at = g
            .zip(primary)
            .and_then(|(g, primary)| physical(NSEvent::mouseLocation(), g.scale, primary));
        accepted.then_some((rects, at))
    }

    // shortcut: the fallback takes clicks in the clear card corners; replace it if macOS
    // offers an exact native input region.
    fn rectangles(
        mtm: MainThreadMarker,
        panels: &mut [Option<Retained<NSPanel>>; 4],
        g: Option<DockGeometry>,
        rects: &mut Regions,
        primary: Option<f64>,
    ) {
        for (slot, (rect, input)) in panels.iter_mut().zip(rects.panels()) {
            let frame = g
                .zip(*rect)
                .zip(primary)
                .and_then(|((g, rect), primary)| dock::frame(rect, g.scale, primary));
            let Some(frame) = frame else {
                *rect = None;
                if let Some(panel) = slot {
                    panel.orderOut(None);
                }
                continue;
            };
            let panel = slot.get_or_insert_with(|| new_panel(mtm, input));
            if panel.ignoresMouseEvents() != (input == PanelInput::HoverOnly) {
                panel.orderOut(None);
                *rect = None;
                continue;
            }
            if panel.frame() != frame {
                panel.setFrame_display(frame, false);
            }
            if !panel.isVisible() {
                panel.orderFrontRegardless();
            }
            *rect = confirmed(*rect, frame, panel.isVisible().then(|| panel.frame()));
            if rect.is_none() {
                panel.orderOut(None);
            }
        }
    }

    /// The pointer's place now, in physical pixels, on a display at `scale`.
    pub(super) fn pointer_at(scale: f32) -> Option<[i32; 2]> {
        let mtm = MainThreadMarker::new()?;
        let primary = dock::primary(mtm)?;
        physical(NSEvent::mouseLocation(), scale, primary)
    }

    /// Holds plain Esc for the bar's drag or a shown drawing, its presses going to the pointer.
    pub(super) fn escape((): ()) -> Result<Escape, EscapeRefused> {
        let mtm = MainThreadMarker::new().ok_or(EscapeRefused::OffMain)?;
        Escape::register(mtm, escape_pressed)
    }

    /// Whose plain Esc a press is: the typing panel's while it has the keyboard, for a press that
    /// beats the key window's notice, as Windows' does its foreground event.
    pub(super) fn owner() -> SpeechEscapeOwner {
        let panel = MainThreadMarker::new()
            .and_then(super::super::binding::panel)
            .is_some_and(|window| window.isKeyWindow());
        if panel {
            SpeechEscapeOwner::Panel
        } else {
            SpeechEscapeOwner::Outside
        }
    }

    /// Acts on `event` in `view` as `contact` at its point, or as leaving where it has none.
    fn heard(view: &View, contact: fn([i32; 2]) -> Contact, event: &NSEvent) {
        let Some(window) = view.window() else {
            return;
        };
        let primary = PRIMARY.get();
        let at: NSPoint = window.convertPointToScreen(event.locationInWindow());
        answer(with_pointer(|pointer| {
            let g = pointer.geometry?;
            let contact = physical(at, g.scale, primary).map_or(Contact::Left, contact);
            if *view.ivars() == PanelInput::Handle {
                let seat = crate::platform::macos::handle::seat();
                return pointer.on_handle(contact, seat, crate::platform::app::holds_peek);
            }
            pointer.on(contact, crate::platform::app::holds_peek)
        }));
        // A release the panels never hear, as when the screen locks mid-drag, would keep the
        // drag and its Esc; the button tells.
        let held = POINTER
            .with_borrow(|pointer| pointer.rules.held_stamp().is_some() || pointer.rules.pulling());
        if !WATCHING.get() && held {
            WATCHING.set(true);
            watch_later(view);
        }
    }

    /// Whether the left mouse button is down now, and no other.
    pub(super) fn only_left_down() -> bool {
        NSEvent::pressedMouseButtons() == 1
    }

    /// The left mouse button now: down, or up with its release waiting in the queue (peeked, not
    /// taken), or up.
    fn left(mtm: MainThreadMarker) -> Left {
        if NSEvent::pressedMouseButtons() & 1 != 0 {
            return Left::Down;
        }
        // SAFETY: AppKit's constant, read on the main thread.
        let mode = unsafe { NSEventTrackingRunLoopMode };
        let release = NSApplication::sharedApplication(mtm)
            .nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::LeftMouseUp,
                Some(&NSDate::distantPast()),
                mode,
                false,
            );
        if release.is_some() {
            Left::Released
        } else {
            Left::Up
        }
    }

    /// Checks the held button from `view` a tenth of a second from now.
    fn watch_later(view: &View) {
        // SAFETY: the view's own `watchRelease`, a method with no argument, which this call takes.
        unsafe { view.performSelector_withObject_afterDelay(sel!(watchRelease), None, 0.1) };
    }
}

/// Without `AppKit` or Carbon: no panels, a pointer where the test puts it, and a plain Esc the
/// test counts and can refuse.
#[cfg(test)]
pub(super) mod native {
    use std::cell::Cell;

    use kumochi_shell_core::escape::SpeechEscapeOwner;
    pub(super) use kumochi_shell_core::platform::macos::escape::MacEscapeRefused as EscapeRefused;

    use super::{DockGeometry, Regions};

    thread_local! {
        pub(in crate::platform::macos) static AT: Cell<Option<[i32; 2]>> = const { Cell::new(None) };
        pub(in crate::platform::macos) static INPUT: Cell<Option<[i32; 4]>> = const { Cell::new(None) };
        pub(in crate::platform::macos) static REFUSE_INPUT: Cell<bool> = const { Cell::new(false) };
        /// The plain Esc registrations held now.
        pub(in crate::platform::macos) static ESCAPES: Cell<u32> = const { Cell::new(0) };
        /// The plain Esc registrations asked for.
        pub(super) static ASKED: Cell<u32> = const { Cell::new(0) };
        /// Whether the system refuses plain Esc.
        pub(super) static REFUSE: Cell<bool> = const { Cell::new(false) };
        /// Whether an earlier plain Esc was given back.
        pub(super) static TRUSTED: Cell<bool> = const { Cell::new(true) };
        /// The system keeps the next plain Esc given back.
        pub(super) static KEEP: Cell<bool> = const { Cell::new(false) };
        /// The left mouse button is down, and no other.
        pub(super) static PRESSED: Cell<bool> = const { Cell::new(true) };
        /// The button goes up while the system takes plain Esc.
        pub(super) static LET_GO: Cell<bool> = const { Cell::new(false) };
        /// Whose plain Esc a press is.
        pub(super) static OWNER: Cell<SpeechEscapeOwner> = const { Cell::new(SpeechEscapeOwner::Outside) };
    }

    pub(super) fn owner() -> SpeechEscapeOwner {
        OWNER.get()
    }

    pub(super) fn only_left_down() -> bool {
        PRESSED.get()
    }

    pub(super) fn escape_trusted() -> bool {
        TRUSTED.get()
    }

    #[derive(Debug)]
    pub(super) struct Escape;

    impl Drop for Escape {
        fn drop(&mut self) {
            ESCAPES.set(ESCAPES.get() - 1);
            if KEEP.take() {
                TRUSTED.set(false);
            }
        }
    }

    pub(super) fn escape((): ()) -> Result<Escape, EscapeRefused> {
        ASKED.set(ASKED.get() + 1);
        if REFUSE.get() {
            return Err(EscapeRefused::Status(-9878));
        }
        ESCAPES.set(ESCAPES.get() + 1);
        if LET_GO.take() {
            PRESSED.set(false);
        }
        Ok(Escape)
    }

    pub(super) fn show(g: Option<DockGeometry>) -> Option<(Regions, Option<[i32; 2]>)> {
        let regions = Regions::requested(g.as_ref());
        INPUT.set(regions.bounds.filter(|_| !REFUSE_INPUT.get()));
        (INPUT.get() == regions.bounds).then_some((regions, AT.get()))
    }

    pub(super) fn pointer_at(_: f32) -> Option<[i32; 2]> {
        AT.get()
    }
}

#[cfg(test)]
#[path = "pointer_tests.rs"]
mod tests;
