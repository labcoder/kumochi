//! Pointer input for the dock's per-pixel proxy. Only confirmed geometry owns a press.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kumochi_shell_core::platform::input::{Button, Input, input};
use kumochi_shell_core::platform::keys::dispatch::{DESKTOP_SWITCHED, Keys};
use kumochi_shell_core::platform::presence::{HoverBoundary, is_promoted_mouse, signed_words};
use kumochi_shell_core::presence::drag::Event;
use kumochi_shell_core::presence::geometry::{
    Position,
    peek::{Action, DockArea, Hit, Press, Visibility},
};
use kumochi_shell_core::presence::surface::SurfaceId;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::{
    MSG, PM_NOREMOVE, PeekMessageW, WM_CANCELMODE, WM_CAPTURECHANGED, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY,
    WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WM_WTSSESSION_CHANGE, WM_XBUTTONUP,
};

use super::super::keys::{DragEscape, EscapeLease, escape_lease};
use super::{KeysUi, Preview, binding};
use crate::platform::shell::pointer::{Dragged, Left, PeekPointer, PullInput};
use crate::platform::shell::pull::Origin;
use crate::platform::shell::seat::{self, Perched};
use crate::platform::shell::{DockGeometry, NativeEvent};

/// The note for keys that couldn't give plain Esc back, so Windows may still hold it for them.
pub(super) const UNTRUSTED: &str = "plain Esc couldn't be given back; the dock is rebuilt";

thread_local! {
    pub(super) static ACTION: RefCell<std::sync::Weak<Action>> = const { RefCell::new(std::sync::Weak::new()) };
}

/// Left button held in a mouse move's `wParam`.
const MK_LBUTTON: usize = 1;

struct Hold {
    hwnd: HWND,
    escape: DragEscape,
    timer: usize,
}

fn timer_id(stamp: u64) -> Option<usize> {
    // IDs 1 and 2 belong to the live keys and practice; the highest ID belongs to the tray.
    usize::try_from(stamp)
        .ok()?
        .checked_add(2)
        .filter(|&id| id < usize::MAX)
}

#[expect(
    unsafe_code,
    reason = "peeks only a specified message on the proxy or its own dock"
)]
fn peek(window: HWND, kind: u32) -> Option<MSG> {
    let mut message = MSG::default();
    // SAFETY: inspect this message on our own window without removing it.
    unsafe { PeekMessageW(&raw mut message, Some(window), kind, kind, PM_NOREMOVE) }
        .as_bool()
        .then_some(message)
}

pub(super) struct Pointer {
    surface: SurfaceId,
    geometry: Cell<Option<DockGeometry>>,
    tracked: HoverBoundary,
    // Its hover is apart from the leave tracking: a promoted press needs the tracking, but
    // doesn't hold the peek open.
    rules: PeekPointer,
    ui: Option<Rc<KeysUi>>,
    keys: Rc<Keys>,
    /// The keys' one plain Esc, which the bar's drag or Kumo's pull holds while it lasts.
    escape: Rc<EscapeLease>,
    lease: RefCell<Option<Hold>>,
    /// The keys' kept Esc was noted: once, though their proxy may outlive the note.
    noted: Cell<bool>,
    /// How many steps are running, one inside another: letting go of capture sends its loss at once.
    steps: Cell<u32>,
}

impl Pointer {
    pub(super) fn new(surface: SurfaceId, ui: Option<Rc<KeysUi>>) -> Self {
        let (keys, escape) = ui.as_ref().map_or_else(
            || {
                let keys = Rc::new(Keys::new(|| false, None));
                let escape = escape_lease(&keys, |_| {});
                (keys, escape)
            },
            |ui| (Rc::clone(&ui.keys), Rc::clone(&ui.escape)),
        );
        Self {
            surface,
            ui,
            keys,
            escape,
            geometry: Cell::default(),
            tracked: HoverBoundary::default(),
            rules: PeekPointer::default(),
            lease: RefCell::default(),
            noted: Cell::new(false),
            steps: Cell::new(0),
        }
    }

    /// Runs one `step` of the pointer, and fits the dock once the outermost has delivered what it
    /// had: a click or a drop counts only on the dock it was made on.
    fn step<T>(&self, step: impl FnOnce() -> T) -> T {
        self.steps.set(self.steps.get() + 1);
        let done = step();
        self.steps.set(self.steps.get() - 1);
        if self.steps.get() == 0 {
            self.fit();
        }
        done
    }

    pub(super) fn set(&self, geometry: Option<DockGeometry>) {
        let geometry = geometry.filter(|g| g.visibility.is_some());
        let previous = self.geometry.replace(geometry);
        if !geometry.is_some_and(|g| g.visibility == Some(Visibility::Open)) {
            ACTION.with_borrow_mut(|offer| *offer = std::sync::Weak::new());
        }
        if geometry.is_none() {
            self.cancel();
        }
        if !self.rules.keeps_pull(previous, geometry) {
            self.cancel_pull();
        }
        if previous != geometry {
            self.rules.drop_press();
        }
        if previous.map(|g| g.proxy) != geometry.map(|g| g.proxy) {
            self.leave();
        } else if geometry.is_some_and(|g| g.preview.is_some()) {
            self.rules.forget_hover();
        }
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the pointer is either inside or outside the owned rows"
    )]
    fn hover(&self, inside: bool) {
        // A Gate preset holds its peek open, so a pointer that leaves it tells nothing.
        if let Some(event) = self.rules.hover(inside, crate::platform::app::holds_peek) {
            binding::tell(event);
        }
    }

    fn leave(&self) {
        self.rules.drop_press();
        self.tracked.reset();
        self.hover(false);
    }

    fn point(g: DockGeometry, lparam: LPARAM) -> Option<[i32; 2]> {
        let [x, y] = signed_words(lparam.0.cast_unsigned());
        let [left, top, ..] = g.proxy;
        Some([left.checked_add(x)?, top.checked_add(y)?])
    }

    fn button(&self, msg: u32, target: Option<Press>) -> Option<NativeEvent> {
        if msg == WM_LBUTTONDOWN {
            self.rules.press(target, None);
            return None;
        }
        self.rules.release(target)
    }

    fn release(&self) -> bool {
        let Some(Hold {
            hwnd,
            escape,
            timer,
            ..
        }) = self.lease.take()
        else {
            return false;
        };
        let disarmed = self.disarm(hwnd, Some(timer), escape);
        let owned = native::owner() == hwnd;
        let released = owned && native::release();
        if !disarmed || (owned && !released && native::owner() == hwnd) {
            self.refuse_live_proxy(hwnd);
        }
        disarmed && released
    }

    fn disarm(&self, hwnd: HWND, timer: Option<usize>, escape: DragEscape) -> bool {
        let stopped = timer.is_none_or(|timer| native::stop_timer(hwnd, timer));
        drop(escape);
        stopped && self.escape_trusted()
    }

    /// Whether the keys gave plain Esc back. Keys that kept it are noted once, and their proxy is
    /// lost by the caller, so a rebuilt dock's fresh keys hold Esc again.
    fn escape_trusted(&self) -> bool {
        let trusted = native::escape_trusted(&self.keys);
        if !trusted && !self.noted.replace(true) {
            binding::tell(NativeEvent::Noted(UNTRUSTED));
        }
        trusted
    }

    /// A drawing's plain Esc was given back on `proxy`: keys that kept it lose the proxy.
    pub(super) fn escape_given_back(&self, proxy: HWND) {
        if !self.escape_trusted() {
            self.refuse_live_proxy(proxy);
        }
    }

    /// Loses `hwnd` if it is the live proxy, so the dock is rebuilt; after the current hold, since
    /// the old keys' disarm would reset it.
    pub(super) fn refuse_live_proxy(&self, hwnd: HWND) {
        if super::super::keys::defer_rebuild() {
            return;
        }
        if super::PROXY.with_borrow(|proxy| {
            proxy
                .as_ref()
                .is_some_and(|(live, gone)| *live == hwnd && !gone.get())
        }) {
            binding::lose(self.surface);
        }
    }

    /// The area the dock shown as `g` takes now.
    pub(super) fn area(&self, g: DockGeometry) -> DockArea {
        self.rules.area(g)
    }

    /// Fits the dock to its sizes if they changed while the pointer held it and it has let go.
    fn fit(&self) {
        if self.geometry.get().is_some_and(|g| self.area(g) != g.area) {
            super::place_again();
        }
    }

    pub(super) fn preview(&self) -> Option<Position> {
        self.rules.preview()
    }

    pub(super) fn settle(&self, stamp: u64) -> bool {
        self.rules.settle(stamp)
    }

    /// Ends Kumo's pull, or a press that still waits for its grant: whether there was one.
    pub(super) fn cancel_pull(&self) -> bool {
        self.step(|| {
            let ended = self.rules.pulled(Event::SourceClosed);
            ended.map(|ended| self.end_pull(ended)).is_some()
        })
    }

    /// Tells how the pull ended and gives the pointer and Esc back. A release can drop him, so it
    /// is told only once both are back with the dock as it was, and as lost otherwise; every other
    /// ending is told first. A leave held back while the pull had capture is told now.
    fn end_pull(&self, ended: NativeEvent) {
        self.rules.drop_press();
        if let NativeEvent::Pull(stamp, PullInput::Up(_) | PullInput::Clicked) = ended {
            let g = self.geometry.get();
            // A click before its grant took neither.
            let took = self.lease.borrow().is_some();
            let clean = (!took || self.release()) && self.geometry.get() == g;
            seat::tell(if clean {
                ended
            } else {
                NativeEvent::Pull(stamp, PullInput::Lost)
            });
        } else {
            seat::tell(ended);
            self.release();
        }
        if !self.tracked.inside() {
            self.hover(false);
        }
    }

    pub(super) fn cancel(&self) -> bool {
        if self.cancel_pull() {
            return false;
        }
        let moved = self.rules.cancel();
        self.release();
        moved
    }

    fn interrupt(&self) {
        if self.cancel() {
            super::preview(Preview::Refresh);
        }
    }

    fn lost(&self) {
        self.rules.drop_press();
        self.release();
        super::preview(Preview::Refresh);
    }

    fn begin(&self, hwnd: HWND, point: [i32; 2], g: DockGeometry, press: Press) {
        if !press.touch_or_pen && !native::mouse_message() {
            self.rules.drop_press();
            return;
        }
        let start = Some(point).filter(|&at| g.shapes.bar_or_corridor(at));
        self.rules.press(Some(press), start);
        if press.touch_or_pen
            || !native::admitted(&self.keys)
            || native::primary_down(HWND::default()) != Some(true)
        {
            return;
        }
        let stamp = input(Input::stamp);
        if timer_id(stamp).is_none() {
            return;
        }
        if press.hit == Hit::Kumo {
            if let Some(ask) = self.rules.ask_kumo(stamp, Origin::Dock, point, g.scale)
                && !binding::try_tell(ask)
            {
                self.rules.pulled(Event::SourceClosed);
            }
        } else if self.rules.press_bar(point, g.area, g.scale, stamp) {
            self.capture(hwnd, stamp);
        }
    }

    /// A mouse message on the handle of a Kumo seated as `seat`: a press asks for his pull, which the
    /// dock's proxy holds once it is granted, and until then its end here ends it.
    pub(super) fn handle(
        &self,
        hwnd: HWND,
        msg: u32,
        (wparam, lparam): (WPARAM, LPARAM),
        seat: Option<Perched>,
        over: &HoverBoundary,
    ) {
        let point = || {
            let [left, top, ..] = binding::bounds(hwnd)?;
            let [x, y] = signed_words(lparam.0.cast_unsigned());
            Some([left.checked_add(x)?, top.checked_add(y)?])
        };
        over.on_pointer(
            hwnd,
            if msg == WM_MOUSELEAVE {
                msg
            } else {
                WM_MOUSEMOVE
            },
        );
        match (msg, point(), seat) {
            (WM_LBUTTONDOWN, Some(at), Some(seat)) => self.press_handle(at, seat, over),
            (WM_MOUSEMOVE, Some(at), Some(_)) if wparam.0 & MK_LBUTTON != 0 => {
                if self.rules.asked_off_a_seat() {
                    self.rules.pulled(Event::Move {
                        at,
                        pressed: Some(Button::Left),
                    });
                }
            }
            _ => self.drop_handle(),
        }
    }

    fn press_handle(&self, at: [i32; 2], seat: Perched, over: &HoverBoundary) {
        // Touch and pen don't pull him, on any perch.
        if is_promoted_mouse()
            || !native::mouse_message()
            || super::busy()
            || self.geometry.get().is_none()
            || !over.inside()
            || !native::admitted(&self.keys)
            || native::primary_down(HWND::default()) != Some(true)
        {
            return;
        }
        let stamp = input(Input::stamp);
        if timer_id(stamp).is_some()
            && let Some(ask) = self
                .rules
                .ask_kumo(stamp, Origin::App(seat), at, seat.scale())
            && !binding::try_tell(ask)
        {
            self.rules.pulled(Event::SourceClosed);
        }
    }

    /// Ends a press on the handle that still waits for its grant.
    pub(super) fn drop_handle(&self) {
        if self.rules.asked_off_a_seat() {
            self.cancel_pull();
        }
    }

    /// The pump admitted the press `stamp` on Kumo: takes the pointer and plain Esc for it if it
    /// still waits and nothing queued ends it, else aborts it. A stale grant does nothing.
    pub(super) fn grant_pull(&self, hwnd: HWND, stamp: u64) {
        self.step(|| self.granted(hwnd, stamp));
    }

    fn granted(&self, hwnd: HWND, stamp: u64) {
        if !self.rules.asked(stamp) {
            return;
        }
        let origin = self.rules.pull_origin();
        // A release still queued on the handle ends the press as much as one on the proxy.
        let pressed = match origin {
            Some(Origin::App(_)) => super::handle::shown(),
            _ => Some(hwnd),
        };
        let down = native::admitted(&self.keys)
            && native::can_capture(hwnd)
            && pressed.is_some_and(native::can_capture)
            && native::primary_down(HWND::default()) == Some(true);
        // Each read may dispatch a sent message that ended the press.
        if down
            && self.rules.asked(stamp)
            && self.capture(hwnd, stamp)
            && match origin {
                Some(Origin::App(sat)) => seat::lift(stamp, sat.revision),
                _ => true,
            }
            && let Some(caught_up) = self.rules.hold_kumo(stamp)
        {
            seat::tell(caught_up);
        } else if self.rules.asked(stamp) {
            let press = self.rules.may_click();
            self.cancel_pull();
            self.rules.keep_press(press);
        }
    }

    /// Takes the pointer, plain Esc and the watch on the button for the press `stamp`, the bar's
    /// held one or Kumo's waiting one: whether it has them all.
    fn capture(&self, hwnd: HWND, stamp: u64) -> bool {
        let current = || self.rules.held_stamp() == Some(stamp) || self.rules.asked(stamp);
        let refuse = || {
            if self.rules.held_stamp() == Some(stamp) {
                self.rules.cancel_drag();
            }
            false
        };
        let Some(timer) = timer_id(stamp) else {
            return refuse();
        };
        let Some(escape) = native::escape(hwnd, &self.escape) else {
            return refuse();
        };
        let armed = native::start_timer(hwnd, timer);
        if !armed || !current() {
            refuse();
            if !self.disarm(hwnd, armed.then_some(timer), escape) {
                self.refuse_live_proxy(hwnd);
            }
            return false;
        }
        self.lease.replace(Some(Hold {
            hwnd,
            escape,
            timer,
        }));
        native::take(hwnd);
        if !current() {
            return false;
        }
        if native::owner() != hwnd {
            refuse();
            self.release();
            return false;
        }
        true
    }

    fn tick(
        &self,
        stamp: u64,
        sample: impl FnOnce() -> Option<bool>,
        queued_up: impl FnOnce() -> bool,
    ) {
        if self.rules.held_stamp() != Some(stamp) {
            return;
        }
        let state = sample();
        if self.rules.held_stamp() != Some(stamp) {
            return;
        }
        let left = match state {
            Some(true) => Left::Down,
            Some(false) => {
                // Peeking may dispatch sent messages, including a loss and a newer press.
                let queued = queued_up();
                if self.rules.held_stamp() != Some(stamp) {
                    return;
                }
                if queued { Left::Released } else { Left::Up }
            }
            // An unreadable button is no proof of a press: end it as before.
            None => {
                self.interrupt();
                return;
            }
        };
        if self.rules.lost(left) {
            self.interrupt();
        }
    }

    fn dragging(
        &self,
        msg: u32,
        wparam: WPARAM,
        point: [i32; 2],
        target: Option<Press>,
        g: DockGeometry,
    ) {
        let event = match msg {
            WM_MOUSEMOVE => Event::Move {
                at: point,
                pressed: (wparam.0 & MK_LBUTTON != 0).then_some(Button::Left),
            },
            WM_LBUTTONUP => Event::Up {
                at: point,
                button: Button::Left,
            },
            _ => Event::Preempt,
        };
        match self.rules.pulled(event) {
            Some(moved @ NativeEvent::Pull(_, PullInput::Move(_))) => {
                seat::tell(moved);
                return;
            }
            Some(ended) => {
                self.end_pull(ended);
                return;
            }
            None => {}
        }
        let (effect, release) = match self.rules.dragged(event, target, Some(g)) {
            Dragged::Still => return,
            Dragged::Previewed => {
                super::preview(Preview::Refresh);
                return;
            }
            Dragged::Lost => {
                self.lost();
                return;
            }
            Dragged::Clicked(told) => (told, None),
            Dragged::Dropped { told, stamp } => (Some(told), Some(stamp)),
        };
        let delivered = self.release()
            && self.geometry.get() == Some(g)
            && self.rules.awaiting_replay() == release
            && effect.is_some_and(binding::try_tell);
        // A delivered drop is settled by replay, including a snap to the saved place.
        if !delivered && release.is_some_and(|stamp| self.settle(stamp)) {
            super::preview(Preview::Refresh);
        }
    }

    fn timer(&self, hwnd: HWND, id: usize) -> bool {
        let Some(stamp) = self.rules.held_stamp() else {
            return false;
        };
        if timer_id(stamp) != Some(id) {
            return false;
        }
        if self.rules.pulling() && self.ui.as_ref().is_some_and(|ui| ui.stopping()) {
            return self.cancel_pull();
        }
        self.tick(
            stamp,
            || native::primary_down(hwnd),
            || {
                peek(hwnd, WM_LBUTTONUP)
                    .is_some_and(|msg| msg.message == WM_LBUTTONUP && msg.hwnd == hwnd)
            },
        );
        seat::still();
        true
    }

    pub(super) fn message(
        &self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        self.step(|| self.dispatch(hwnd, msg, wparam, lparam))
    }

    fn dispatch(&self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let stamp = self.rules.held_stamp();
        let held = stamp.is_some();
        let escape = self.keys.plain_escape(msg, wparam);
        let released = msg == WM_MOUSEMOVE && wparam.0 & MK_LBUTTON == 0;
        if !held
            && self.rules.pulling()
            && (escape
                || released
                || (msg == WM_LBUTTONUP && !native::mouse_message())
                || matches!(msg, WM_LBUTTONDOWN | WM_MOUSELEAVE | WM_CAPTURECHANGED))
        {
            self.cancel_pull();
        }
        if escape && (held || !self.escape.press_counts()) {
            // A press queued behind the drag's give-back was the drag's, which has ended.
            // shortcut: read when handled, not when queued, so a hold taken between the drag's
            // give-back and its queued press lets that press count; add a per-press generation
            // if that is ever seen.
            if let Some(escaped) = self.rules.pulled(Event::Escape) {
                if let Some(ui) = &self.ui {
                    ui.pull_escape(hwnd);
                }
                self.end_pull(escaped);
            } else if held {
                self.interrupt();
            }
            return Some(LRESULT(0));
        }
        match msg {
            WM_TIMER if self.timer(hwnd, wparam.0) => Some(LRESULT(0)),
            WM_MOUSELEAVE => {
                self.rules.drop_press();
                if self.tracked.on_pointer(hwnd, msg) == Some(false) {
                    let captured = held && native::owner() == hwnd;
                    // Kumo's pull keeps the peek open wherever the pointer goes, and tells the
                    // leave as it ends.
                    if !(captured && self.rules.pulling()) {
                        self.hover(false);
                    }
                    if held && !captured {
                        self.interrupt();
                    }
                }
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED => {
                self.rules.drop_press();
                let loss = Event::CaptureLost {
                    seq: input(Input::stamp),
                    released: None,
                };
                if let Some(lost) = self.rules.pulled(loss) {
                    self.end_pull(lost);
                } else if matches!(self.rules.dragged(loss, None, None), Dragged::Lost) {
                    self.lost();
                }
                None
            }
            WM_CANCELMODE | WM_NCDESTROY | WM_DISPLAYCHANGE | WM_DPICHANGED | WM_MBUTTONUP
            | WM_WTSSESSION_CHANGE | DESKTOP_SWITCHED | WM_SETTINGCHANGE | WM_RBUTTONUP
            | WM_XBUTTONUP => {
                self.interrupt();
                None
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                self.mouse(hwnd, msg, wparam, lparam, stamp)
            }
            _ => None,
        }
    }

    /// A left-button or move message, while `stamp` is the press that holds the pointer.
    fn mouse(
        &self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        stamp: Option<u64>,
    ) -> Option<LRESULT> {
        let held = stamp.is_some();
        let g = self.geometry.get()?;
        if self.rules.awaiting_replay().is_some() {
            return Some(LRESULT(0));
        }
        let promoted = is_promoted_mouse();
        if super::busy() {
            if msg != WM_MOUSEMOVE || !held || wparam.0 & MK_LBUTTON == 0 {
                self.interrupt();
            }
            return Some(LRESULT(0));
        }
        let point = Self::point(g, lparam).filter(|_| binding::bounds(hwnd) == Some(g.proxy));
        let Some(point) = point else {
            self.interrupt();
            self.leave();
            return Some(LRESULT(0));
        };
        if msg == WM_MOUSEMOVE && !promoted && !held {
            // A waiting press keeps where the pointer went, to tell once it is granted.
            self.rules.pulled(Event::Move {
                at: point,
                pressed: Some(Button::Left),
            });
        }
        if msg == WM_LBUTTONUP && !held && self.rules.pulling() {
            self.dragging(msg, wparam, point, None, g);
            return Some(LRESULT(0));
        }
        let action = ACTION.with_borrow(|offer| offer.upgrade().as_deref().copied());
        // Touch and pen tap what Kumo stands on; only a mouse pulls him.
        let shapes = if promoted {
            g.shapes.with_kumo_body(None)
        } else {
            g.input_shapes()
        };
        let target = shapes
            .hit_with_action(point, g.visibility?, g.scale, action)
            .map(|hit| Press {
                hit,
                touch_or_pen: promoted,
            });
        if msg != WM_LBUTTONDOWN {
            self.rules.retain_tap(target, point, g);
        }
        if held {
            let mouse = msg != WM_LBUTTONUP || native::mouse_message();
            let owned = || native::owner() == hwnd && !promoted;
            let pulled = self.rules.pulling() && msg != WM_LBUTTONDOWN && mouse && owned();
            let inside = pulled
                && target.is_some()
                && (self.tracked.inside()
                    || self.tracked.on_pointer(hwnd, WM_MOUSEMOVE) == Some(true));
            let current = mouse && (msg != WM_LBUTTONUP || native::can_release(hwnd));
            if self.rules.held_stamp() != stamp || self.geometry.get() != Some(g) {
                return Some(LRESULT(0));
            }
            if owned() && current {
                if inside {
                    self.hover(true);
                } else if pulled {
                    self.tracked.reset();
                }
                self.dragging(msg, wparam, point, target, g);
            } else if !(pulled && owned()) {
                // A pull's release behind a queued Esc or change is left to that message, so Esc
                // still cancels it; the watch on the button ends it if nothing comes.
                self.interrupt();
            }
            return Some(LRESULT(0));
        }
        let needs_track =
            target.is_some() && (msg == WM_LBUTTONDOWN || (msg == WM_MOUSEMOVE && !promoted));
        let tracked = self.tracked.inside()
            || (needs_track && self.tracked.on_pointer(hwnd, WM_MOUSEMOVE) == Some(true));
        if msg == WM_MOUSEMOVE {
            if wparam.0 & MK_LBUTTON == 0 {
                self.rules.drop_press();
            }
            self.hover(tracked && !promoted && target.is_some());
        } else if let Some(event) = self.button(msg, target.filter(|_| tracked)) {
            binding::tell(event);
        } else if msg == WM_LBUTTONDOWN
            && tracked
            && let Some(press) = target
            && (press.hit == Hit::Kumo || g.shapes.bar_or_corridor(point))
        {
            self.begin(hwnd, point, g, press);
        }
        Some(LRESULT(0))
    }
}

#[cfg(not(test))]
#[expect(
    unsafe_code,
    reason = "capture, message provenance and drag-scoped desktop and physical primary-button checks"
)]
mod native {
    use super::{DESKTOP_SWITCHED, DragEscape, EscapeLease, HWND, Keys, Rc, binding, peek};
    use kumochi_shell_core::platform::presence::{cursor_position, struct_size};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::StationsAndDesktops::{
        GetThreadDesktop, GetUserObjectInformationW, UOI_IO,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, VK_LBUTTON, VK_RBUTTON,
    };
    use windows::Win32::UI::Input::{
        GetCurrentInputMessageSource, IMDT_MOUSE, IMDT_TOUCHPAD, IMO_HARDWARE, IMO_INJECTED,
        INPUT_MESSAGE_SOURCE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, KillTimer, SM_SWAPBUTTON, SetTimer, WM_CANCELMODE, WM_DISPLAYCHANGE,
        WM_DPICHANGED, WM_HOTKEY, WM_SETTINGCHANGE, WM_WTSSESSION_CHANGE,
    };
    use windows::core::BOOL;

    pub(super) fn mouse_message() -> bool {
        let mut source = INPUT_MESSAGE_SOURCE::default();
        // SAFETY: reads this dispatch's device class and origin into a local structure.
        unsafe { GetCurrentInputMessageSource(&raw mut source) }.is_ok()
            && matches!(source.deviceType, IMDT_MOUSE | IMDT_TOUCHPAD)
            && matches!(source.originId, IMO_HARDWARE | IMO_INJECTED)
    }

    pub(super) fn admitted(keys: &Keys) -> bool {
        keys.watches_desktop()
    }

    fn input_desktop() -> bool {
        // SAFETY: identifies the calling UI thread, not another app's thread.
        let tid = unsafe { GetCurrentThreadId() };
        // SAFETY: this thread's desktop is borrowed, not opened or switched.
        let Ok(desktop) = (unsafe { GetThreadDesktop(tid) }) else {
            return false;
        };
        let mut active = BOOL::default();
        // SAFETY: UOI_IO writes one BOOL: whether this desktop is receiving user input.
        unsafe {
            GetUserObjectInformationW(
                HANDLE(desktop.0),
                UOI_IO,
                Some((&raw mut active).cast()),
                struct_size::<BOOL>(),
                None,
            )
        }
        .is_ok()
            && active.as_bool()
    }

    pub(super) fn start_timer(hwnd: HWND, id: usize) -> bool {
        // SAFETY: a fresh ID on this thread's proxy. No callback: WM_TIMER is below pointer input.
        unsafe { SetTimer(Some(hwnd), id, 16, None) != 0 }
    }

    pub(super) fn stop_timer(hwnd: HWND, id: usize) -> bool {
        // SAFETY: only the terminal owner returns its own timer on this window.
        unsafe { KillTimer(Some(hwnd), id) }.is_ok()
    }

    pub(super) fn primary_down(expected_capture: HWND) -> Option<bool> {
        if owner() != expected_capture || !input_desktop() || cursor_position().is_err() {
            return None;
        }
        // SAFETY: reads only the system's physical-to-logical primary-button mapping.
        let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
        let primary = if swapped { VK_RBUTTON } else { VK_LBUTTON };
        // SAFETY: one physical button during this press only. Zero never certifies a release.
        Some(unsafe { GetAsyncKeyState(i32::from(primary.0)) < 0 })
    }

    pub(super) fn can_release(hwnd: HWND) -> bool {
        ![
            WM_CANCELMODE,
            WM_HOTKEY,
            WM_WTSSESSION_CHANGE,
            DESKTOP_SWITCHED,
            WM_SETTINGCHANGE,
            WM_DISPLAYCHANGE,
            WM_DPICHANGED,
        ]
        .into_iter()
        .any(|kind| peek(hwnd, kind).is_some())
            && binding::dock().is_some_and(|dock| {
                ![WM_SETTINGCHANGE, WM_DISPLAYCHANGE, WM_DPICHANGED]
                    .into_iter()
                    .any(|kind| peek(dock, kind).is_some())
            })
            && input_desktop()
    }

    pub(super) fn can_capture(hwnd: HWND) -> bool {
        can_release(hwnd)
            && [
                super::WM_LBUTTONUP,
                super::WM_LBUTTONDOWN,
                super::WM_MOUSELEAVE,
            ]
            .into_iter()
            .all(|msg| peek(hwnd, msg).is_none())
    }

    pub(super) fn owner() -> HWND {
        // SAFETY: a plain query for the calling thread's own capture.
        unsafe { GetCapture() }
    }
    pub(super) fn take(hwnd: HWND) {
        // SAFETY: the message's own non-activating proxy; the return is the previous owner.
        unsafe { SetCapture(hwnd) };
    }
    pub(super) fn release() -> bool {
        // SAFETY: the calling thread checked that its proxy still owns capture.
        unsafe { ReleaseCapture() }.is_ok()
    }
    pub(super) fn escape_trusted(keys: &Keys) -> bool {
        keys.escape_trusted()
    }
    pub(super) fn escape(hwnd: HWND, escape: &Rc<EscapeLease>) -> Option<DragEscape> {
        escape.drag(hwnd)
    }
}

// Hidden-window tests dispatch their own messages; never divert the desktop's pointer or Esc.
#[cfg(test)]
pub(super) mod native {
    use super::{Cell, DragEscape, EscapeLease, HWND, Keys, Rc};
    thread_local! {
        pub(in crate::platform::windows::dock) static OWNER: Cell<HWND> = Cell::default();
    }
    thread_local! { pub(in crate::platform::windows::dock) static CANCEL_QUEUED: Cell<bool> = const { Cell::new(false) }; }
    thread_local! {
        pub(in crate::platform::windows::dock) static TIMER: Cell<Option<usize>> = const { Cell::new(None) };
        pub(in crate::platform::windows::dock) static SAMPLE: Cell<Option<bool>> = const { Cell::new(Some(true)) };
        pub(in crate::platform::windows::dock) static REAL_MOUSE: Cell<bool> = const { Cell::new(true) };
        /// Letting go of capture sends the window its loss at once, as Windows does.
        pub(in crate::platform::windows::dock) static TELL_LOSS: Cell<bool> = const { Cell::new(false) };
        pub(in crate::platform::windows::dock) static REFUSE_RELEASE: Cell<bool> = const { Cell::new(false) };
        pub(in crate::platform::windows::dock) static REFUSE_ESCAPE_RELEASE: Cell<bool> = const { Cell::new(false) };
    }
    pub(super) fn mouse_message() -> bool {
        REAL_MOUSE.get()
    }
    pub(super) fn admitted(_: &Keys) -> bool {
        true
    }
    pub(super) fn start_timer(_: HWND, id: usize) -> bool {
        TIMER.replace(Some(id)).is_none()
    }
    pub(super) fn stop_timer(_: HWND, id: usize) -> bool {
        TIMER.take() == Some(id)
    }
    pub(super) fn primary_down(expected_capture: HWND) -> Option<bool> {
        if owner() == expected_capture {
            SAMPLE.get()
        } else {
            None
        }
    }
    pub(super) fn can_release(_: HWND) -> bool {
        !CANCEL_QUEUED.get()
    }
    pub(super) fn can_capture(hwnd: HWND) -> bool {
        can_release(hwnd)
    }
    pub(super) fn owner() -> HWND {
        OWNER.get()
    }
    pub(super) fn take(hwnd: HWND) {
        OWNER.set(hwnd);
    }
    pub(super) fn release() -> bool {
        if REFUSE_RELEASE.replace(false) {
            return false;
        }
        let owner = OWNER.take();
        if TELL_LOSS.get() {
            tell_loss(owner);
        }
        !owner.is_invalid()
    }
    #[expect(unsafe_code, reason = "sends the test's own proxy its capture loss")]
    fn tell_loss(owner: HWND) {
        // SAFETY: an integer-only message to this thread's hidden test proxy.
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                owner,
                super::WM_CAPTURECHANGED,
                None,
                None,
            )
        };
    }
    pub(super) fn escape_trusted(keys: &Keys) -> bool {
        keys.escape_trusted() && !REFUSE_ESCAPE_RELEASE.replace(false)
    }
    pub(super) fn escape(_: HWND, escape: &Rc<EscapeLease>) -> Option<DragEscape> {
        escape.drag(HWND::default())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::DOCK_SURFACE;
    use kumochi_shell_core::presence::geometry::peek::{Click, Hit};
    use kumochi_shell_core::presence::geometry::{Position, peek::Visibility};
    use kumochi_shell_core::presence::wanted::PeekEvent;
    use windows::Win32::UI::WindowsAndMessaging::WM_HOTKEY;

    use super::*;
    use crate::platform::shell::pointer::QUEUED_CHECKS;
    use crate::platform::windows::keys::tests::plain_id;

    pub(in crate::platform::windows::dock) fn uncaptured(pointer: &Pointer) {
        assert_eq!(native::owner(), HWND::default());
        assert_eq!(plain_id(&pointer.keys), None);
        assert_eq!(native::TIMER.get(), None);
    }

    fn requested(
        told: &async_channel::Receiver<NativeEvent>,
        at: [i32; 2],
    ) -> (u64, std::sync::Weak<u64>) {
        let Ok(NativeEvent::GrabKumo(press, Origin::Dock, point)) = told.try_recv() else {
            panic!("the proxy asks the body first");
        };
        assert_eq!(point, at);
        let stamp = *press.upgrade().expect("still down");
        (stamp, press)
    }

    pub(in crate::platform::windows::dock) fn open_proxy() -> (super::super::DockUi, DockGeometry) {
        let g = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 800, 600],
            1.0,
            Some(Visibility::Open),
        )
        .expect("fits");
        let mut dock = super::super::DockUi::new(DOCK_SURFACE, [404, 188]).expect("hidden proxy");
        dock.upload(g).expect("hit mask");
        dock.pointer.set(Some(g));
        (dock, g)
    }

    fn send_to(dock: &super::super::DockUi, g: DockGeometry) -> impl Fn(u32, usize, [i32; 2]) + '_ {
        let hwnd = dock.proxy.hwnd();
        move |message, wparam, [x, y]: [i32; 2]| {
            let x = isize::try_from(x - g.proxy[0]).expect("small fixture");
            let y = isize::try_from(y - g.proxy[1]).expect("small fixture");
            dock.pointer
                .message(hwnd, message, WPARAM(wparam), LPARAM(x | (y << 16)));
        }
    }

    /// The pump's grant of the press `stamp`, which tells where the pointer last was.
    fn granted(
        dock: &super::super::DockUi,
        told: &async_channel::Receiver<NativeEvent>,
        stamp: u64,
        at: [i32; 2],
    ) {
        dock.pointer.grant_pull(dock.proxy.hwnd(), stamp);
        assert_eq!(native::owner(), dock.proxy.hwnd());
        assert!(
            matches!(told.try_recv(), Ok(NativeEvent::Pull(id, PullInput::Move(p))) if id == stamp && p == at)
        );
    }

    fn captured(
        dock: &super::super::DockUi,
        g: DockGeometry,
    ) -> (u64, async_channel::Receiver<NativeEvent>) {
        let send = send_to(dock, g);
        let (notices, told) = async_channel::unbounded();
        binding::watch(notices);
        send(WM_MOUSEMOVE, 0, [400, 40]);
        assert!(matches!(
            told.try_recv(),
            Ok(NativeEvent::Pointer(PeekEvent::HoverEntered))
        ));
        send(WM_LBUTTONDOWN, MK_LBUTTON, [400, 40]);
        let (stamp, _) = requested(&told, [400, 40]);
        granted(dock, &told, stamp, [400, 40]);
        (stamp, told)
    }

    #[test]
    fn a_dock_s_kept_escape_is_noted_once() {
        let (notices, told) = async_channel::unbounded();
        binding::watch(notices);
        let pointer = Pointer::new(DOCK_SURFACE, None);
        for _ in 0..2 {
            native::REFUSE_ESCAPE_RELEASE.set(true);
            assert!(!pointer.escape_trusted());
        }
        let notes: Vec<_> = std::iter::from_fn(|| told.try_recv().ok())
            .filter(|event| matches!(event, NativeEvent::Noted(note) if *note == UNTRUSTED))
            .collect();
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn an_unreadable_or_up_sample_only_cancels_and_stale_timers_never_sample() {
        let pointer = Pointer::new(DOCK_SURFACE, None);
        let press = |stamp| {
            pointer
                .rules
                .press_bar([300, 4], [0, 0, 800, 600], 1.0, stamp)
        };
        assert!(press(7));
        pointer.rules.dragged(
            Event::Move {
                at: [799, 310],
                pressed: Some(Button::Left),
            },
            None,
            None,
        );
        pointer.tick(7, || Some(true), || panic!("a down never peeks for an up"));
        assert_eq!(pointer.rules.held_stamp(), Some(7));
        pointer.tick(
            7,
            || None,
            || panic!("an unreadable desktop cannot release"),
        );
        assert_eq!(pointer.preview(), None);
        assert!(matches!(
            pointer.rules.dragged(
                Event::Up {
                    button: Button::Left,
                    at: [799, 310]
                },
                None,
                None
            ),
            Dragged::Still
        ));
        pointer.tick(
            7,
            || panic!("no input sampled at rest"),
            || panic!("no queue peek at rest"),
        );
        assert!(press(8));
        pointer.tick(
            7,
            || panic!("the old timer cannot sample a newer press"),
            || panic!("no stale peek"),
        );
        assert_eq!(pointer.rules.held_stamp(), Some(8));
        pointer.tick(
            8,
            || Some(false),
            || {
                pointer.cancel();
                assert!(press(9));
                true
            },
        );
        assert_eq!(pointer.rules.held_stamp(), Some(9));
        pointer.tick(
            9,
            || {
                pointer.cancel();
                assert!(press(10));
                Some(false)
            },
            || panic!("the previous press must not peek a newer queue"),
        );
        assert_eq!(pointer.rules.held_stamp(), Some(10));
    }

    /// The shared rule on the timer: one more tick after the button reads up with nothing
    /// queued, ten while the release is still queued, and a tick that finds it down starts the
    /// count again.
    #[test]
    fn a_missing_release_is_lost_after_one_more_tick_even_when_queued() {
        let pointer = Pointer::new(DOCK_SURFACE, None);
        let press = |stamp| {
            pointer
                .rules
                .press_bar([300, 4], [0, 0, 800, 600], 1.0, stamp)
        };
        assert!(press(7));
        for tick in 1..QUEUED_CHECKS {
            pointer.tick(7, || Some(false), || true);
            assert_eq!(
                pointer.rules.held_stamp(),
                Some(7),
                "a queued release waits: tick {tick}"
            );
        }
        pointer.tick(7, || Some(false), || true);
        assert_eq!(pointer.rules.held_stamp(), None, "and then it is lost");
        assert!(press(8));
        pointer.tick(8, || Some(false), || false);
        assert_eq!(
            pointer.rules.held_stamp(),
            Some(8),
            "the first up tick waits"
        );
        pointer.tick(8, || Some(false), || false);
        assert_eq!(pointer.rules.held_stamp(), None);
        assert!(press(9));
        pointer.tick(9, || Some(false), || false);
        pointer.tick(9, || Some(true), || panic!("a down never peeks for an up"));
        pointer.tick(9, || Some(false), || false);
        assert_eq!(
            pointer.rules.held_stamp(),
            Some(9),
            "a down restarts the count"
        );
        pointer.tick(9, || Some(false), || false);
        assert_eq!(pointer.rules.held_stamp(), None);
    }

    #[test]
    fn refused_drag_keeps_only_a_matching_stationary_click() {
        let pointer = Pointer::new(DOCK_SURFACE, None);
        let g = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 800, 600],
            1.0,
            Some(Visibility::Open),
        )
        .expect("fits");
        pointer.set(Some(g));
        let _taken =
            native::escape(HWND::default(), &pointer.escape).expect("test takes Esc first");
        for (press, y, click) in [
            (
                Press {
                    hit: Hit::Peek,
                    touch_or_pen: false,
                },
                40,
                Click::OpenTyping,
            ),
            (
                Press {
                    hit: Hit::Bar,
                    touch_or_pen: true,
                },
                4,
                Click::BarTapped,
            ),
        ] {
            let start = [400, y];
            pointer.begin(HWND::default(), start, g, press);
            assert_eq!(pointer.rules.held_stamp(), None);
            pointer.rules.retain_tap(Some(press), [405, y], g);
            assert!(matches!(
                (pointer.button(WM_LBUTTONUP, Some(press)), click),
                (Some(NativeEvent::PeekClicked), Click::OpenTyping)
                    | (
                        Some(NativeEvent::Pointer(PeekEvent::BarTapped)),
                        Click::BarTapped
                    )
            ));
            pointer.begin(HWND::default(), start, g, press);
            pointer.rules.retain_tap(Some(press), [406, y], g);
            assert!(
                pointer.button(WM_LBUTTONUP, Some(press)).is_none(),
                "moving out and back is not a tap"
            );
        }
        let corridor = Press {
            hit: Hit::Peek,
            touch_or_pen: false,
        };
        pointer.begin(HWND::default(), [400, 63], g, corridor);
        pointer.rules.retain_tap(Some(corridor), [400, 64], g);
        assert!(
            pointer.button(WM_LBUTTONUP, Some(corridor)).is_none(),
            "the card is not the corridor"
        );
    }

    #[test]
    fn a_drag_shares_a_drawing_s_escape_and_its_press_cancels_the_drag_first() {
        let pointer = Pointer::new(DOCK_SURFACE, None);
        let g = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 800, 600],
            1.0,
            Some(Visibility::Open),
        )
        .expect("fits");
        pointer.set(Some(g));
        pointer.escape.arm(HWND::default());
        pointer.escape.draw(crate::platform::shell::EscapeAsk::Hold);
        let id = plain_id(&pointer.keys).expect("the drawing holds Esc");
        let bar = Press {
            hit: Hit::Bar,
            touch_or_pen: false,
        };
        pointer.begin(HWND::default(), [400, 4], g, bar);
        assert!(
            pointer.rules.held_stamp().is_some(),
            "the drag starts under the drawing's Esc"
        );
        assert_eq!(
            pointer.message(HWND::default(), WM_HOTKEY, WPARAM(id), LPARAM(0)),
            Some(LRESULT(0)),
            "the drag takes the press first"
        );
        assert_eq!(pointer.rules.held_stamp(), None, "and is cancelled");
        assert_eq!(
            plain_id(&pointer.keys),
            Some(id),
            "the drawing keeps its Esc"
        );
    }

    #[test]
    fn a_press_queued_behind_a_drag_s_give_back_is_swallowed_with_the_drag() {
        let pointer = Pointer::new(DOCK_SURFACE, None);
        let g = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 800, 600],
            1.0,
            Some(Visibility::Open),
        )
        .expect("fits");
        pointer.set(Some(g));
        let bar = Press {
            hit: Hit::Bar,
            touch_or_pen: false,
        };
        pointer.begin(HWND::default(), [400, 4], g, bar);
        let id = plain_id(&pointer.keys).expect("the drag holds Esc");
        let press = || pointer.message(HWND::default(), WM_HOTKEY, WPARAM(id), LPARAM(0));
        assert_eq!(press(), Some(LRESULT(0)), "the press cancels the drag");
        assert_eq!(plain_id(&pointer.keys), None, "which gave Esc back");
        assert!(
            pointer.keys.plain_escape(WM_HOTKEY, WPARAM(id)),
            "the keys would take a second press Windows queued"
        );
        assert_eq!(press(), Some(LRESULT(0)), "the drag's, so it goes nowhere");
        assert_eq!(pointer.rules.held_stamp(), None);
    }

    #[test]
    fn the_first_move_after_a_same_envelope_drop_enters_hover_again() {
        let pointer = Pointer::new(DOCK_SURFACE, None);
        let geometry = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 800, 600],
            1.0,
            Some(Visibility::Rest),
        )
        .expect("fits");
        pointer.set(Some(geometry));
        pointer.hover(true);
        pointer.set(Some(DockGeometry {
            preview: Some(Position::TopCenter),
            ..geometry
        }));
        pointer.set(Some(geometry));
        let (notices, told) = async_channel::unbounded();
        binding::watch(notices);
        pointer.hover(true);
        assert!(matches!(
            told.try_recv(),
            Ok(NativeEvent::Pointer(PeekEvent::HoverEntered))
        ));
    }

    #[test]
    fn only_a_matching_click_on_the_confirmed_shape_acts() {
        let pointer = Pointer::new(DOCK_SURFACE, None);
        let g = DockGeometry::new(
            Position::TopCenter,
            [-1440, -900, 1440, 900],
            1.0,
            Some(Visibility::Open),
        )
        .expect("the test desktop fits");
        pointer.set(Some(g));
        let point = |x: i16, y: i16| LPARAM(isize::from(x) | (isize::from(y) << 16));
        let (bar, corridor, card, corner) =
            (point(202, 4), point(202, 40), point(62, 94), point(32, 64));
        let button = |message, at, promoted| {
            pointer.button(
                message,
                pointer
                    .geometry
                    .get()
                    .and_then(|g| g.shapes.hit(Pointer::point(g, at)?, g.visibility?))
                    .map(|hit| Press {
                        hit,
                        touch_or_pen: promoted,
                    }),
            )
        };
        let click = |down, up, promoted| {
            assert!(button(WM_LBUTTONDOWN, down, promoted).is_none());
            button(WM_LBUTTONUP, up, promoted)
        };
        assert!(click(bar, bar, false).is_none());
        assert!(matches!(
            click(bar, bar, true),
            Some(NativeEvent::Pointer(PeekEvent::BarTapped))
        ));
        assert!(matches!(
            click(card, card, true),
            Some(NativeEvent::PeekClicked)
        ));
        assert!(matches!(
            click(corridor, corridor, false),
            Some(NativeEvent::PeekClicked)
        ));
        assert!(click(corner, corner, false).is_none());
        assert!(click(bar, card, true).is_none());
        assert!(button(WM_LBUTTONUP, bar, true).is_none());
        assert!(button(WM_LBUTTONDOWN, card, false).is_none());
        assert!(button(WM_LBUTTONUP, card, true).is_none());
        for lost in [WM_MOUSELEAVE, WM_CANCELMODE, WM_CAPTURECHANGED] {
            assert!(button(WM_LBUTTONDOWN, card, false).is_none());
            assert_eq!(
                pointer.message(HWND::default(), lost, WPARAM(0), LPARAM(0)),
                (lost == WM_MOUSELEAVE).then_some(LRESULT(0))
            );
            assert!(button(WM_LBUTTONUP, card, false).is_none());
        }
        assert!(button(WM_LBUTTONDOWN, card, false).is_none());
        pointer.set(None);
        pointer.set(Some(g));
        assert!(button(WM_LBUTTONUP, card, false).is_none());
    }

    #[test]
    fn a_pull_escape_fences_the_released_voice_tail_once_before_the_pump_drains() {
        use crate::platform::shell::HoldKey;
        use crate::platform::windows::keys::{self, tests as chord};
        use kumochi_protocol::message::GestureId;
        use kumochi_shell_core::voice::gates::CutView;
        use std::time::Instant;
        use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

        let _turn = super::super::tests::turn();
        let _ratchet = crate::platform::shortcut::tests::Ratchet::at(0, 0);
        let link = chord::ready();
        let (notices, told) = async_channel::unbounded();
        keys::watch(link.clone(), notices.clone(), CutView::default());
        binding::watch(notices);
        let (dock, g) = open_proxy();
        let keys = dock.keys.as_deref().expect("wired");
        let due = chord::hold(keys, Instant::now());
        link.track_input(GestureId(1));
        link.watch_revoke(GestureId(1), link.link_generation());
        chord::release(keys, due);
        drop(chord::heard(&told));
        assert!(link.input_is(GestureId(1)));

        let hwnd = dock.proxy.hwnd();
        let send = send_to(&dock, g);
        let at = [400, 40];
        send(WM_MOUSEMOVE, 0, at);
        assert!(matches!(
            told.try_recv(),
            Ok(NativeEvent::Pointer(PeekEvent::HoverEntered))
        ));
        send(WM_LBUTTONDOWN, MK_LBUTTON, at);
        let (stamp, _) = requested(&told, at);
        granted(&dock, &told, stamp, at);
        let esc = plain_id(&dock.pointer.keys).expect("pull holds Esc");
        let press = || {
            // SAFETY: an integer-only hotkey message to this thread's hidden proxy.
            unsafe { SendMessageW(hwnd, WM_HOTKEY, Some(WPARAM(esc)), None) };
        };
        press();
        uncaptured(&dock.pointer);
        assert!(link.was_revoked(GestureId(1)));
        assert!(
            !link.input_is(GestureId(1)),
            "the input fence cannot wait for the pump"
        );
        link.track_input(GestureId(2));
        press();
        assert!(
            link.input_is(GestureId(2)),
            "a queued old Esc cannot take the next input"
        );
        let mut ended = Vec::new();
        let mut escaped = Vec::new();
        while let Ok(event) = told.try_recv() {
            match event {
                NativeEvent::Hold {
                    key:
                        HoldKey::End {
                            gesture,
                            cancelled,
                            pointer: None,
                            display: None,
                            ..
                        },
                    ..
                } => {
                    ended.push((gesture, cancelled));
                }
                NativeEvent::Pull(id, PullInput::Escaped) => escaped.push(id),
                other => panic!("unexpected extra action: {other:?}"),
            }
        }
        assert_eq!(ended, [(GestureId(1), true)]);
        assert_eq!(escaped, [stamp]);
    }

    #[test]
    fn a_pull_escape_retires_a_queued_double_tap_before_it_can_open_chat() {
        check_pull_escape(None);
    }

    #[test]
    fn a_pull_escape_allows_a_fresh_shortcut_after_a_nonmodifier_releases_while_suspended() {
        use kumochi_shell_core::input::{Key, PhysicalKey};

        check_pull_escape(Some(Key::Other(PhysicalKey::new(0x1E).expect("A"))));
    }

    fn check_pull_escape(other: Option<kumochi_shell_core::input::Key>) {
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};

        use kumochi_shell_core::input::shortcut::binding::Listener;
        use kumochi_shell_core::input::{Edge, Event as KeyEvent};
        use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_USER};

        use crate::platform::shell::{KeyEffect, tests::shortcut_pump};
        use crate::platform::shortcut::{CLOSED_THROUGH, Event as ShortcutEvent, tests::Ratchet};
        use crate::platform::windows::{keys::tests as chord, shortcut};

        let _turn = super::super::tests::turn();
        let now = Instant::now();
        let link = chord::ready();
        let _ratchet = Ratchet::at(0, 0);
        let (route, mut opens_chat) = shortcut_pump(link.clone(), now);
        assert!(crate::platform::shortcut::advance(route.serial));
        CLOSED_THROUGH.store(0, Ordering::SeqCst);
        let (notices, checks) = async_channel::unbounded();
        shortcut::wire(notices);
        shortcut::install(route);
        let keys_told = chord::wired(link);
        let (dock, g) = open_proxy();
        let ui = dock.keys.as_deref().expect("wired");
        let hwnd = dock.proxy.hwnd();
        let neutral = || {
            shortcut::NEXT_NEUTRAL.set(true);
            assert!(!ui.on_message(hwnd, WM_USER, WPARAM(0), LPARAM(0)));
            assert!(matches!(
                checks.try_recv(),
                Ok(NativeEvent::Shortcut(ShortcutEvent::Checked(serial, Listener::Ready)))
                    if serial == route.serial
            ));
        };
        let double_tap = |at| {
            chord::tap(ui, at);
            chord::tap(ui, at + Duration::from_millis(100));
            let event = std::iter::from_fn(|| keys_told.try_recv().ok())
                .find(|event| matches!(event, NativeEvent::Keys { .. }))
                .expect("a queued double tap");
            let NativeEvent::Keys {
                stamp: 1,
                effect: KeyEffect::CheckedOpen(lease),
            } = event
            else {
                panic!("the double tap carries a live shortcut lease");
            };
            assert!(lease.current());
            (event, lease)
        };

        neutral();
        let (stamp, pull_told) = captured(&dock, g);
        let esc = plain_id(&ui.keys).expect("pull holds Esc");
        let before = now
            .checked_sub(Duration::from_millis(200))
            .expect("room for both taps before Esc");
        let (pending, old) = double_tap(before);
        if let Some(key) = other {
            ui.deliver(
                KeyEvent::Key {
                    key,
                    edge: Edge::Down,
                },
                now,
            );
        }
        // SAFETY: an integer-only hotkey message to this thread's hidden proxy.
        unsafe { SendMessageW(hwnd, WM_HOTKEY, Some(WPARAM(esc)), None) };
        assert!(matches!(
            pull_told.try_recv(),
            Ok(NativeEvent::Pull(id, PullInput::Escaped)) if id == stamp
        ));
        assert!(!opens_chat(pending), "the queued press must not open Chat");
        assert!(!old.current());

        if let Some(key) = other {
            assert!(matches!(shortcut::legacy(), shortcut::Legacy::Suspended));
            ui.deliver(
                KeyEvent::Key {
                    key,
                    edge: Edge::Up,
                },
                Instant::now(),
            );
        }
        neutral();
        assert!(!old.current(), "fresh neutral cannot revive the old lease");
        drop(chord::heard(&keys_told));
        let (fresh, lease) = double_tap(Instant::now());
        assert_ne!(old, lease);
        assert!(opens_chat(fresh), "a newly leased shortcut can open Chat");
    }

    fn lost_once(told: &async_channel::Receiver<NativeEvent>, stamp: u64) {
        let mut events = std::iter::from_fn(|| told.try_recv().ok())
            .filter(|event| !matches!(event, NativeEvent::Pointer(_)));
        assert!(
            matches!(events.next(), Some(NativeEvent::Pull(id, PullInput::Lost)) if id == stamp)
        );
        assert!(events.next().is_none(), "no second end or click");
    }

    /// Mutations: tell the release before the give-back; tell it whatever the give-back found.
    fn assert_refused_release_is_lost(
        refuse: &'static std::thread::LocalKey<Cell<bool>>,
        notes: usize,
    ) {
        let _turn = super::super::tests::turn();
        let (dock, g) = open_proxy();
        let (stamp, told) = captured(&dock, g);
        refuse.set(true);
        send_to(&dock, g)(WM_LBUTTONUP, 0, [400, 40]);
        native::OWNER.set(HWND::default());
        uncaptured(&dock.pointer);
        for _ in 0..notes {
            assert!(matches!(told.try_recv(), Ok(NativeEvent::Noted(note)) if note == UNTRUSTED));
        }
        assert!(matches!(told.try_recv(), Ok(NativeEvent::Destroyed(id)) if id == DOCK_SURFACE));
        send_to(&dock, g)(WM_LBUTTONUP, 0, [400, 40]);
        lost_once(&told, stamp);
    }

    #[test]
    fn a_release_whose_capture_isn_t_given_back_is_lost() {
        assert_refused_release_is_lost(&native::REFUSE_RELEASE, 0);
    }

    #[test]
    fn a_release_whose_escape_isn_t_given_back_is_lost() {
        assert_refused_release_is_lost(&native::REFUSE_ESCAPE_RELEASE, 1);
    }

    #[test]
    fn a_panel_admitted_over_an_open_peek_ends_the_captured_pull() {
        let _turn = super::super::tests::turn();
        let (mut dock, g) = open_proxy();
        let (stamp, told) = captured(&dock, g);
        dock.confirm(DockGeometry {
            panel: Some(7),
            ..g
        });
        uncaptured(&dock.pointer);
        send_to(&dock, g)(WM_LBUTTONUP, 0, [400, 40]);
        lost_once(&told, stamp);
    }

    #[test]
    fn a_pull_cannot_keep_capture_and_escape_through_a_stalled_quit() {
        use crate::platform::windows::keys::tests as chord;

        let _turn = super::super::tests::turn();
        let link = chord::ready();
        let _keys = chord::wired(link.clone());
        let (dock, g) = open_proxy();
        let (stamp, told) = captured(&dock, g);
        let timer = native::TIMER.get().expect("watchdog armed");
        assert!(link.begin_quit());
        send_to(&dock, g)(WM_TIMER, timer, [400, 40]);
        uncaptured(&dock.pointer);
        lost_once(&told, stamp);
    }

    #[test]
    fn a_pull_released_inside_without_a_prior_move_owns_hover_until_leave() {
        let _turn = super::super::tests::turn();
        let (dock, g) = open_proxy();
        let send = send_to(&dock, g);
        let (notices, told) = async_channel::unbounded();
        binding::watch(notices);
        let at = [400, 40];
        send(WM_LBUTTONDOWN, MK_LBUTTON, at);
        let (stamp, _) = requested(&told, at);
        granted(&dock, &told, stamp, at);
        send(WM_LBUTTONUP, 0, at);
        uncaptured(&dock.pointer);
        let hover = || {
            std::iter::from_fn(|| told.try_recv().ok())
                .filter_map(|event| match event {
                    NativeEvent::Pointer(event) => Some(event),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(hover(), [PeekEvent::HoverEntered]);
        send(WM_MOUSELEAVE, 0, at);
        assert_eq!(hover(), [PeekEvent::HoverLeft]);
    }

    #[test]
    fn a_promoted_corridor_tap_over_kumo_still_opens_chat_without_a_pull() {
        use windows::Win32::UI::WindowsAndMessaging::SetMessageExtraInfo;

        let _turn = super::super::tests::turn();
        let (dock, g) = open_proxy();
        let send = send_to(&dock, g);
        let (notices, told) = async_channel::unbounded();
        binding::watch(notices);
        for tag in [0xff51_5780_usize, 0xff51_5700] {
            for (message, buttons) in [(WM_LBUTTONDOWN, MK_LBUTTON), (WM_LBUTTONUP, 0)] {
                // SAFETY: the promotion tag is local to this test's thread.
                let prior = unsafe { SetMessageExtraInfo(LPARAM(tag.cast_signed())) };
                send(message, buttons, [400, 40]);
                // SAFETY: restore the same thread's prior tag before checking the result.
                unsafe { SetMessageExtraInfo(prior) };
                uncaptured(&dock.pointer);
            }
            assert!(matches!(told.try_recv(), Ok(NativeEvent::PeekClicked)));
            assert!(told.is_empty());
        }
    }

    #[test]
    fn a_pull_reentering_the_peek_before_or_on_release_keeps_hover_until_the_next_leave() {
        let _turn = super::super::tests::turn();
        let (dock, g) = open_proxy();
        let pointer = &dock.pointer;
        let send = send_to(&dock, g);
        let (notices, told) = async_channel::unbounded();
        binding::watch(notices);
        let at = [400, 40];
        let outside = [470, 62];
        for moved in [true, false] {
            send(WM_MOUSEMOVE, 0, at);
            assert!(matches!(
                told.try_recv(),
                Ok(NativeEvent::Pointer(PeekEvent::HoverEntered))
            ));
            send(WM_LBUTTONDOWN, MK_LBUTTON, at);
            let (stamp, _) = requested(&told, at);
            granted(&dock, &told, stamp, at);
            send(WM_MOUSEMOVE, MK_LBUTTON, outside);
            assert!(
                matches!(told.try_recv(), Ok(NativeEvent::Pull(id, PullInput::Move(p))) if id == stamp && p == outside)
            );
            send(WM_MOUSELEAVE, 0, outside);
            assert!(!pointer.tracked.inside());
            if moved {
                send(WM_MOUSEMOVE, MK_LBUTTON, at);
                assert!(
                    matches!(told.try_recv(), Ok(NativeEvent::Pull(id, PullInput::Move(p))) if id == stamp && p == at)
                );
                assert!(pointer.tracked.inside());
            }
            send(WM_LBUTTONUP, 0, at);
            assert!(
                matches!(told.try_recv(), Ok(NativeEvent::Pull(id, PullInput::Up(p))) if id == stamp && p == at)
            );
            uncaptured(pointer);
            assert!(told.is_empty(), "no false leave on release");
            send(WM_MOUSELEAVE, 0, outside);
            assert!(matches!(
                told.try_recv(),
                Ok(NativeEvent::Pointer(PeekEvent::HoverLeft))
            ));
            send(WM_MOUSELEAVE, 0, outside);
            assert!(told.is_empty(), "only one leave");
        }
    }

    #[test]
    fn a_kumo_press_routes_moves_and_only_one_end_through_the_proxy() {
        use async_channel::TryRecvError::Empty;

        let _turn = super::super::tests::turn();
        let (dock, g) = open_proxy();
        let pointer = &dock.pointer;
        let hwnd = dock.proxy.hwnd();
        let (notices, told) = async_channel::unbounded();
        binding::watch(notices);
        let send = send_to(&dock, g);
        let at = [400, 40];
        let expect = |stamp, expected| {
            assert!(
                matches!(told.try_recv(), Ok(NativeEvent::Pull(id, input)) if id == stamp && input == expected)
            );
        };
        let hover = |expected| {
            assert!(
                matches!(told.try_recv(), Ok(NativeEvent::Pointer(event)) if event == expected)
            );
        };
        let quiet = || assert_eq!(told.try_recv().err(), Some(Empty));
        for (outcome, rest) in [
            (PullInput::Escaped, false),
            (PullInput::Lost, false),
            (PullInput::Lost, true),
            (PullInput::Up([470, 62]), false),
        ] {
            pointer.set(Some(g));
            send(WM_MOUSEMOVE, 0, at);
            hover(PeekEvent::HoverEntered);
            send(WM_LBUTTONDOWN, MK_LBUTTON, at);
            let (stamp, _) = requested(&told, at);
            uncaptured(pointer);
            send(WM_MOUSEMOVE, MK_LBUTTON, [404, 41]);
            send(WM_MOUSEMOVE, MK_LBUTTON, [412, 42]);
            quiet();
            pointer.grant_pull(hwnd, stamp);
            assert_eq!(native::owner(), hwnd);
            expect(stamp, PullInput::Move([412, 42]));
            send(WM_MOUSEMOVE, MK_LBUTTON, [470, 62]);
            expect(stamp, PullInput::Move([470, 62]));
            send(WM_MOUSELEAVE, 0, at);
            quiet();

            let esc = plain_id(&pointer.keys).expect("pull holds Esc");
            match outcome {
                PullInput::Escaped => {
                    native::CANCEL_QUEUED.set(true);
                    send(WM_LBUTTONUP, 0, [470, 62]);
                    native::CANCEL_QUEUED.set(false);
                    assert_eq!(pointer.rules.held_stamp(), Some(stamp));
                    quiet();
                    send(WM_HOTKEY, esc, at);
                }
                PullInput::Lost if rest => pointer.set(Some(DockGeometry {
                    visibility: Some(Visibility::Rest),
                    ..g
                })),
                PullInput::Lost => send(WM_DPICHANGED, 0, at),
                PullInput::Up(point) => send(WM_LBUTTONUP, 0, point),
                _ => unreachable!("only terminal test inputs"),
            }
            expect(stamp, outcome);
            hover(PeekEvent::HoverLeft);
            uncaptured(pointer);
            send(WM_LBUTTONUP, 0, [470, 62]);
            quiet();
        }

        send(WM_MOUSEMOVE, 0, at);
        hover(PeekEvent::HoverEntered);
        send(WM_LBUTTONDOWN, MK_LBUTTON, at);
        let (refused, _) = requested(&told, at);
        send(WM_MOUSEMOVE, MK_LBUTTON, [412, 42]);
        native::CANCEL_QUEUED.set(true);
        pointer.grant_pull(hwnd, refused);
        native::CANCEL_QUEUED.set(false);
        send(WM_LBUTTONDOWN, MK_LBUTTON, at);
        expect(refused, PullInput::Aborted);
        let (stamp, press) = requested(&told, at);
        pointer.grant_pull(hwnd, refused);
        send(WM_LBUTTONUP, 0, at);
        expect(stamp, PullInput::Clicked);
        assert!(matches!(told.try_recv(), Ok(NativeEvent::PeekClicked)));
        assert!(press.upgrade().is_none());
        pointer.grant_pull(hwnd, stamp);
        quiet();
        uncaptured(pointer);

        // The grant finds the button's release queued: no pull, and that release still clicks.
        send(WM_LBUTTONDOWN, MK_LBUTTON, at);
        let (stamp, _) = requested(&told, at);
        native::SAMPLE.set(Some(false));
        pointer.grant_pull(hwnd, stamp);
        native::SAMPLE.set(Some(true));
        expect(stamp, PullInput::Aborted);
        send(WM_LBUTTONUP, 0, at);
        assert!(matches!(told.try_recv(), Ok(NativeEvent::PeekClicked)));
        quiet();
    }

    #[test]
    fn a_new_opening_at_the_same_bounds_retires_a_captured_pull_and_an_unchanged_one_keeps_it() {
        use async_channel::TryRecvError::Empty;
        use std::num::NonZeroU64;

        let _turn = super::super::tests::turn();
        let (dock, g) = open_proxy();
        let pointer = &dock.pointer;
        let hwnd = dock.proxy.hwnd();
        let send = send_to(&dock, g);
        let at = [400, 40];
        pointer.set(Some(DockGeometry {
            peek_opening: NonZeroU64::new(1),
            ..g
        }));
        let reopened = DockGeometry {
            peek_opening: NonZeroU64::new(2),
            ..g
        };

        let (stamp, told) = captured(&dock, g);
        // The same bounds, confirmed again as a new opening: the old site, capture and Esc go.
        pointer.set(Some(reopened));
        assert!(
            matches!(told.try_recv(), Ok(NativeEvent::Pull(id, PullInput::Lost)) if id == stamp),
            "one stamped ending"
        );
        assert_eq!(told.try_recv().err(), Some(Empty), "nothing else is told");
        uncaptured(pointer);
        assert_eq!(pointer.rules.held_stamp(), None);

        send(WM_LBUTTONUP, 0, at);
        send(WM_LBUTTONDOWN, MK_LBUTTON, at);
        let (kept, _) = requested(&told, at);
        granted(&dock, &told, kept, at);
        // A refresh of the same opening keeps the pull.
        pointer.set(Some(reopened));
        assert_eq!(native::owner(), hwnd);
        assert_eq!(pointer.rules.held_stamp(), Some(kept));
        assert_eq!(told.try_recv().err(), Some(Empty));
        send(WM_LBUTTONUP, 0, at);
        assert!(
            matches!(told.try_recv(), Ok(NativeEvent::Pull(id, PullInput::Clicked)) if id == kept)
        );
        assert!(matches!(told.try_recv(), Ok(NativeEvent::PeekClicked)));
        uncaptured(pointer);
    }

    /// Mutations: take a press on no seat; tell its ending twice; keep a press the pointer left with.
    #[test]
    fn a_press_on_the_handle_asks_for_the_seat_it_was_made_on_and_ends_once() {
        use super::super::super::binding::tests::Window;
        use kumochi_shell_core::presence::kumo::Body;

        let _turn = super::super::tests::turn();
        let (dock, _) = open_proxy();
        let (notices, told) = async_channel::unbounded();
        binding::watch(notices);
        let (handle, over) = (Window::top_level(), HoverBoundary::default());
        let body = Body {
            floor: [300.0, 200.0],
            width: 32.0,
        };
        let seat = Some(Perched { revision: 4, body });
        let at = LPARAM(5 | (6 << 16));
        let send = |message, buttons, seat| {
            let with = (WPARAM(buttons), at);
            dock.pointer.handle(handle.0, message, with, seat, &over);
        };
        send(WM_LBUTTONDOWN, MK_LBUTTON, None);
        assert!(told.try_recv().is_err(), "no seat");
        for ending in [
            (WM_LBUTTONUP, 0),
            (WM_MOUSELEAVE, 0),
            (WM_MOUSEMOVE, 0),
            (WM_RBUTTONUP, MK_LBUTTON),
        ] {
            send(WM_LBUTTONDOWN, MK_LBUTTON, seat);
            let Ok(NativeEvent::GrabKumo(press, Origin::App(asked), [5, 6])) = told.try_recv()
            else {
                panic!("the handle asks for the seat");
            };
            assert_eq!(Some(asked), seat);
            let stamp = *press.upgrade().expect("still down");
            send(WM_MOUSEMOVE, MK_LBUTTON, seat);
            assert!(told.try_recv().is_err(), "still waiting");
            send(ending.0, ending.1, seat);
            let ended = told.try_recv();
            assert!(matches!(ended, Ok(NativeEvent::Pull(id, PullInput::Aborted)) if id == stamp));
            assert_eq!(press.upgrade(), None);
            dock.pointer.grant_pull(dock.proxy.hwnd(), stamp);
            assert!(told.try_recv().is_err(), "told once");
        }

        send(WM_LBUTTONDOWN, MK_LBUTTON, seat);
        let Ok(NativeEvent::GrabKumo(press, ..)) = told.try_recv() else {
            panic!("the handle asks again");
        };
        let stamp = *press.upgrade().expect("still down");
        dock.pointer.grant_pull(dock.proxy.hwnd(), stamp);
        assert!(
            matches!(told.try_recv(), Ok(NativeEvent::Pull(id, PullInput::Aborted)) if id == stamp),
            "no handle is up"
        );
        uncaptured(&dock.pointer);
    }
}
