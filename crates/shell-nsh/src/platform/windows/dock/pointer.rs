//! Pointer input for the dock's per-pixel proxy. Only confirmed geometry owns a press.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kumochi_shell_core::platform::input::{Button, Input, input};
use kumochi_shell_core::platform::keys::dispatch::{DESKTOP_SWITCHED, Keys};
use kumochi_shell_core::platform::presence::{HoverBoundary, is_promoted_mouse, signed_words};
use kumochi_shell_core::presence::drag::Event;
use kumochi_shell_core::presence::geometry::{
    Position,
    peek::{Action, Hit, Press, Visibility},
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
use crate::platform::shell::pointer::{Dragged, PeekPointer, PullInput};
use crate::platform::shell::{DockGeometry, NativeEvent};

/// The note for keys that couldn't give plain Esc back, so Windows may still hold it for them.
pub(super) const UNTRUSTED: &str = "plain Esc couldn't be given back; the dock is rebuilt";

thread_local! {
    pub(super) static ACTION: RefCell<std::sync::Weak<Action>> = const { RefCell::new(std::sync::Weak::new()) };
}

/// Left button held in a mouse move's `wParam`.
const MK_LBUTTON: usize = 1;

/// What a held press drags: the bar, or Kumo out of the peek.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bar,
    Pull,
}

impl Kind {
    /// A press on Kumo pulls it; one on the band or corridor drags the bar.
    fn of(hit: Hit, bar_or_corridor: bool) -> Option<Self> {
        match hit {
            Hit::Kumo => Some(Self::Pull),
            _ if bar_or_corridor => Some(Self::Bar),
            _ => None,
        }
    }
}

struct Hold {
    hwnd: HWND,
    escape: DragEscape,
    timer: usize,
    deferred_up: bool,
}

fn timer_id(stamp: u64) -> Option<usize> {
    // Timer one belongs to keys; the highest ID belongs to the tray.
    usize::try_from(stamp)
        .ok()?
        .checked_add(1)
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
    keys: Rc<Keys>,
    /// The keys' one plain Esc, which a drag holds while it lasts.
    escape: Rc<EscapeLease>,
    lease: RefCell<Option<Hold>>,
    /// The keys' kept Esc was noted: once, though their proxy may outlive the note.
    noted: Cell<bool>,
}

impl Pointer {
    pub(super) fn new(surface: SurfaceId, keys: Option<&KeysUi>) -> Self {
        let (keys, escape) = keys.map_or_else(
            || {
                let keys = Rc::new(Keys::new(|| false, None));
                let escape = escape_lease(&keys, |_| {});
                (keys, escape)
            },
            |ui| (Rc::clone(&ui.keys), Rc::clone(&ui.escape)),
        );
        Self {
            surface,
            keys,
            escape,
            geometry: Cell::default(),
            tracked: HoverBoundary::default(),
            rules: PeekPointer::default(),
            lease: RefCell::default(),
            noted: Cell::new(false),
        }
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

    pub(super) fn preview(&self) -> Option<Position> {
        self.rules.preview()
    }

    pub(super) fn settle(&self, stamp: u64) -> bool {
        self.rules.settle(stamp)
    }

    pub(super) fn cancel(&self) -> bool {
        if let Some(lost) = self.rules.pulled(Event::SourceClosed) {
            self.end_pull(lost);
        }
        let moved = self.rules.cancel();
        self.release();
        moved
    }

    /// Tells Kumo's view how its pull ended, then gives the pointer and Esc back. A leave held
    /// back while the pull had capture is told now.
    fn end_pull(&self, ended: PullInput) {
        binding::tell(NativeEvent::Pull(ended));
        self.release();
        if !self.tracked.inside() {
            self.hover(false);
        }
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

    fn begin(&self, hwnd: HWND, point: [i32; 2], g: DockGeometry, press: Press, kind: Kind) {
        if !press.touch_or_pen && !native::mouse_message() {
            self.rules.drop_press();
            return;
        }
        self.rules.press(Some(press), Some(point));
        if press.touch_or_pen
            || !native::admitted(&self.keys)
            || native::primary_down(HWND::default()) != Some(true)
        {
            return;
        }
        let stamp = input(Input::stamp);
        let Some(timer) = timer_id(stamp) else { return };
        let took = match kind {
            Kind::Bar => self.rules.press_bar(point, g.area, g.scale, stamp),
            Kind::Pull => self.rules.press_kumo(stamp),
        };
        if !took {
            return;
        }
        let Some(escape) = native::escape(hwnd, &self.escape) else {
            self.rules.cancel_drag();
            return;
        };
        let armed = native::start_timer(hwnd, timer);
        let current = self.rules.held_stamp() == Some(stamp);
        if !armed || !current {
            if current {
                self.rules.cancel_drag();
            }
            if !self.disarm(hwnd, armed.then_some(timer), escape) {
                self.refuse_live_proxy(hwnd);
            }
            return;
        }
        self.lease.replace(Some(Hold {
            hwnd,
            escape,
            timer,
            deferred_up: false,
        }));
        native::take(hwnd);
        if self.rules.held_stamp() != Some(stamp) {
            return;
        }
        if native::owner() != hwnd {
            self.rules.cancel_drag();
            self.release();
        } else if kind == Kind::Pull {
            binding::tell(NativeEvent::Pull(PullInput::Press { stamp, at: point }));
        }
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
        let deferred = self
            .lease
            .borrow()
            .as_ref()
            .is_some_and(|hold| hold.deferred_up);
        let state = if deferred { None } else { sample() };
        if self.rules.held_stamp() != Some(stamp) {
            return;
        }
        if state == Some(true) {
            return;
        }
        let defer = state == Some(false) && queued_up();
        // Peeking may dispatch sent messages, including a loss and a newer press.
        if self.rules.held_stamp() != Some(stamp) {
            return;
        }
        if defer && let Some(hold) = self.lease.borrow_mut().as_mut() {
            hold.deferred_up = true;
            return;
        }
        self.interrupt();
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
        if let Some(pulled) = self.rules.pulled(event) {
            match pulled {
                PullInput::Move(_) => binding::tell(NativeEvent::Pull(pulled)),
                ended => self.end_pull(ended),
            }
            return;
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
        self.tick(
            stamp,
            || native::primary_down(hwnd),
            || {
                peek(hwnd, WM_LBUTTONUP)
                    .is_some_and(|msg| msg.message == WM_LBUTTONUP && msg.hwnd == hwnd)
            },
        );
        true
    }

    pub(super) fn message(
        &self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        let stamp = self.rules.held_stamp();
        let held = stamp.is_some();
        if self.keys.plain_escape(msg, wparam) && (held || !self.escape.press_counts()) {
            // A press queued behind the drag's give-back was the drag's, which has ended.
            // shortcut: read when handled, not when queued, so a hold taken between the drag's
            // give-back and its queued press lets that press count; add a per-press generation
            // if that is ever seen.
            if let Some(escaped) = self.rules.pulled(Event::Escape) {
                self.end_pull(escaped);
            } else if held {
                self.interrupt();
            }
            return Some(LRESULT(0));
        }
        match msg {
            WM_TIMER if self.timer(hwnd, wparam.0) => return Some(LRESULT(0)),
            WM_MOUSELEAVE => {
                self.rules.drop_press();
                if self.tracked.on_pointer(hwnd, msg) == Some(false) {
                    let captured = held && native::owner() == hwnd;
                    // A pull with capture keeps the peek open wherever the pointer goes; its end
                    // tells the leave.
                    if !(captured && self.rules.pulling()) {
                        self.hover(false);
                    }
                    if held && !captured {
                        self.interrupt();
                    }
                }
                return Some(LRESULT(0));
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
                return None;
            }
            WM_CANCELMODE | WM_NCDESTROY | WM_DISPLAYCHANGE | WM_DPICHANGED | WM_MBUTTONUP
            | WM_WTSSESSION_CHANGE | DESKTOP_SWITCHED | WM_SETTINGCHANGE | WM_RBUTTONUP
            | WM_XBUTTONUP => {
                self.interrupt();
                return None;
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {}
            _ => return None,
        }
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
        let action = ACTION.with_borrow(|offer| offer.upgrade().as_deref().copied());
        let target = g
            .shapes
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
            let current = mouse && (msg != WM_LBUTTONUP || native::can_release(hwnd));
            if self.rules.held_stamp() != stamp || self.geometry.get() != Some(g) {
                return Some(LRESULT(0));
            }
            let owned = native::owner() == hwnd && !promoted;
            if owned && current {
                self.dragging(msg, wparam, point, target, g);
            } else if !(owned && mouse && self.rules.pulling()) {
                // A pull's release behind a queued Esc or change is left to that message, so
                // Esc cancels it; the watchdog ends it if nothing comes.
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
            && let Some(kind) = Kind::of(press.hit, g.shapes.bar_or_corridor(point))
        {
            self.begin(hwnd, point, g, press, kind);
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
    pub(super) fn owner() -> HWND {
        OWNER.get()
    }
    pub(super) fn take(hwnd: HWND) {
        OWNER.set(hwnd);
    }
    pub(super) fn release() -> bool {
        !REFUSE_RELEASE.replace(false) && !OWNER.take().is_invalid()
    }
    pub(super) fn escape_trusted(keys: &Keys) -> bool {
        keys.escape_trusted() && !REFUSE_ESCAPE_RELEASE.replace(false)
    }
    pub(super) fn escape(_: HWND, escape: &Rc<EscapeLease>) -> Option<DragEscape> {
        escape.drag(HWND::default())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::DOCK_SURFACE;
    use kumochi_shell_core::presence::geometry::peek::{Click, Hit};
    use kumochi_shell_core::presence::geometry::{Position, peek::Visibility};
    use kumochi_shell_core::presence::wanted::PeekEvent;
    use windows::Win32::UI::WindowsAndMessaging::WM_HOTKEY;

    use super::*;
    use crate::platform::windows::keys::tests::plain_id;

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
            pointer.begin(HWND::default(), start, g, press, Kind::Bar);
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
            pointer.begin(HWND::default(), start, g, press, Kind::Bar);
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
        pointer.begin(HWND::default(), [400, 63], g, corridor, Kind::Bar);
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
        pointer.begin(HWND::default(), [400, 4], g, bar, Kind::Bar);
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
        pointer.begin(HWND::default(), [400, 4], g, bar, Kind::Bar);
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
}
