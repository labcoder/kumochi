//! The dock window's binding, on the UI thread. The dock mounts an invisible marker: a window of
//! its own class that `NativeShell` can first adopt under the hidden host. For the bind, the
//! marker moves to the explicit window its element belongs to, without waiting for a first paint.
//! The bind takes that parent as the dock's window only while it
//! is still the marker's immediate parent and a top-level window of this thread and process, and
//! records the surface it bound until that surface's retire or the marker's destruction, which it
//! tells the pump while a surface is bound. Nothing else finds it. Only the dock's placements,
//! handed the bound window, show or move it; nothing styles it. The typing panel's content mounts
//! a marker of its own, which keeps its parent at the first `true` of its prop, once the panel's
//! window has a state; that parent is the panel only while the same holds and it isn't the dock's.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;
use std::task::Poll;
use std::thread::LocalKey;

use async_channel::Sender;
use kumochi_shell_core::platform::host::{HostId, place_above};
use kumochi_shell_core::platform::presence::{self, focus};
use kumochi_shell_core::presence::surface::{Failure, Op, Outcome, Receipt, Request, SurfaceId};
use nsh_core::{JsonValue, NodeId, ROOT_ID};
use nsh_platform_windows::{ComponentContext, Components, NativeComponent, element_bounds};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SUBCLASSPROC, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GA_PARENT, GA_ROOT, GW_HWNDNEXT, GW_HWNDPREV,
    GetAncestor, GetWindow, GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST, IsIconic,
    RegisterClassExW, SET_WINDOW_POS_FLAGS, SPI_SETHIGHCONTRAST, SPI_SETWORKAREA, SW_HIDE,
    SW_RESTORE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetParent, SetWindowPos, ShowWindow, WINDOW_EX_STYLE, WM_ACTIVATE, WM_CLOSE, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_NCDESTROY, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_WINDOWPOSCHANGED,
    WNDCLASSEXW, WS_DISABLED, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::backdrop;
use crate::platform::popout::visibility::{SAMPLE, Sight};
use crate::platform::shell::NativeEvent;
use crate::platform::{
    DOCK_MARKER, KUMO_MARKER, PANEL_MARKER, PUFF_MARKER, QUIT_MARKER, WINDOW_MARKER,
};

/// The most windows a walk of the z-order reads.
const Z_WALK_LIMIT: usize = 4096;

/// The marker's window class, registered in this process only.
const CLASS: PCWSTR = w!("ShellPresenceMarker");

/// The marker class's atom once this process registered it with `procedure`, or `None` if that
/// failed: then no marker gets a window.
static REGISTERED: OnceLock<Option<u16>> = OnceLock::new();

/// The one marker of this thread, from its making until its Rust owner drops.
#[derive(Clone, Copy)]
struct Life {
    /// Its window, until Windows destroys it.
    window: Option<HWND>,
    /// Its confirmed parent, pinned before the bind.
    adopted: Option<HWND>,
    /// A bind was asked of it: a marker binds once at most.
    used: bool,
    /// The surface its bind bound, until that surface retires or the window goes.
    bound: Option<SurfaceId>,
}

/// Whose window a marker names.
#[derive(Clone, Copy)]
pub(super) enum Kind {
    Dock,
    Panel,
    Window,
    Quit,
    Kumo,
    Puffs,
}

thread_local! {
    static LIFE: Cell<Option<Life>> = const { Cell::new(None) };
    /// The typing panel's marker, from its making until its Rust owner drops.
    static PANEL: Cell<Option<Life>> = const { Cell::new(None) };
    static WINDOW: Cell<Option<Life>> = const { Cell::new(None) };
    static QUIT: Cell<Option<Life>> = const { Cell::new(None) };
    static KUMO: Cell<Option<Life>> = const { Cell::new(None) };
    static PUFFS: Cell<Option<Life>> = const { Cell::new(None) };
    static QUIT_NATIVE: Cell<Option<(u64, Option<HWND>)>> = const { Cell::new(None) };
    /// Whether `quit_on_top` is moving windows.
    static ORDERING: Cell<bool> = const { Cell::new(false) };
    /// Where the bound marker's end is told, once the root has handed it over.
    static NOTICES: OnceCell<Sender<NativeEvent>> = const { OnceCell::new() };
    /// Each marker's destruction witness, a new one for each marker.
    static DOCK_GONE: RefCell<Rc<Cell<bool>>> = RefCell::default();
    static PANEL_GONE: RefCell<Rc<Cell<bool>>> = RefCell::default();
    static WINDOW_GONE: RefCell<Rc<Cell<bool>>> = RefCell::default();
    static QUIT_GONE: RefCell<Rc<Cell<bool>>> = RefCell::default();
    static KUMO_GONE: RefCell<Rc<Cell<bool>>> = RefCell::default();
    static PUFFS_GONE: RefCell<Rc<Cell<bool>>> = RefCell::default();
}

/// The destruction witness of the marker of `kind`. `NativeShell` can move a marker off its
/// window when closing it; window lookups still require the pinned parent.
// shortcut: the marker's owner's drop sets it too, while that window may live on, which leaves
// a window covered then kept from capture; only the quit drops the dock's marker.
fn witness(kind: Kind) -> &'static LocalKey<RefCell<Rc<Cell<bool>>>> {
    match kind {
        Kind::Dock => &DOCK_GONE,
        Kind::Panel => &PANEL_GONE,
        Kind::Window => &WINDOW_GONE,
        Kind::Quit => &QUIT_GONE,
        Kind::Kumo => &KUMO_GONE,
        Kind::Puffs => &PUFFS_GONE,
    }
}

/// The dock's or the panel's window, as [`dock`] and [`panel`] read it, with its destruction
/// witness, for a capture receipt.
pub(super) fn witnessed(kind: Kind) -> Option<(HWND, Rc<Cell<bool>>)> {
    let window = match kind {
        Kind::Dock => dock(),
        Kind::Panel => panel(),
        Kind::Window => panel_like(Kind::Window).filter(|window| Some(*window) != panel()),
        Kind::Quit => panel_like(Kind::Quit)
            .filter(|&window| Some(window) != panel() && Some(window) != panel_like(Kind::Window)),
        Kind::Kumo => panel_like(Kind::Kumo),
        Kind::Puffs => panel_like(Kind::Puffs),
    }?;
    Some((window, witness(kind).with_borrow(Rc::clone)))
}

/// The life of the one marker of `kind` on this thread.
fn life(kind: Kind) -> &'static LocalKey<Cell<Option<Life>>> {
    match kind {
        Kind::Dock => &LIFE,
        Kind::Panel => &PANEL,
        Kind::Window => &WINDOW,
        Kind::Quit => &QUIT,
        Kind::Kumo => &KUMO,
        Kind::Puffs => &PUFFS,
    }
}

/// Registers the window markers with the app's native components.
pub(super) fn register(components: &Components) {
    for (name, kind) in [
        (DOCK_MARKER, Kind::Dock),
        (PANEL_MARKER, Kind::Panel),
        (WINDOW_MARKER, Kind::Window),
        (QUIT_MARKER, Kind::Quit),
        (KUMO_MARKER, Kind::Kumo),
        (PUFF_MARKER, Kind::Puffs),
    ] {
        components.register(
            name,
            Rc::new(move |context| {
                let mut marker = Marker::new(kind);
                if matches!(kind, Kind::Window) && marker.0.is_some() {
                    marker.2 = Some(context);
                }
                Box::new(marker)
            }),
        );
    }
}

/// The dock's window, while its marker lives under it.
pub(super) fn dock() -> Option<HWND> {
    LIFE.get().and_then(dock_parent)
}

/// The dock's window while a surface is bound to it: none once its binding retires.
pub(super) fn bound() -> Option<HWND> {
    LIFE.get()
        .filter(|life| life.bound.is_some())
        .and_then(dock_parent)
}

/// The typing panel's window: its marker's immediate parent while that is still the parent it was
/// adopted under, a top-level window of this thread and process, and not the dock's.
pub(super) fn panel() -> Option<HWND> {
    panel_like(Kind::Panel)
}

pub(super) fn popout_hidden() -> bool {
    witnessed(Kind::Window).is_some_and(|(window, _)| !presence::shown(window))
}

pub(super) fn quit_hidden(ticket: u64) -> bool {
    QUIT_NATIVE.get().is_some_and(|(id, window)| {
        id == ticket && window.is_none_or(|window| !presence::shown(window))
    })
}

/// Asks Windows to give the shown question `ticket` the front, since the tray menu's owner may
/// have handed it back to another app first; whether one was there to ask.
pub(super) fn activate_quit(ticket: u64) -> bool {
    let Some((id, Some(window))) = QUIT_NATIVE.get() else {
        return false;
    };
    if id != ticket || !presence::shown(window) {
        return false;
    }
    if focus::foreground() != window && focus::activate(window).is_err() {
        tell(NativeEvent::Noted(
            "the quit question couldn't take the front",
        ));
    }
    true
}

/// Puts `raised`, the dock, the panel, Kumo's own window and the puffs' sheet back behind a shown
/// quit question, where they came over it, in the order they had and without activating any. Each
/// move tells the panel, whose own call then does nothing: one pass ends whether or not Windows
/// takes the order.
pub(super) fn quit_on_top(raised: HWND) {
    let Some((_, Some(question))) = QUIT_NATIVE.get() else {
        return;
    };
    if !presence::shown_topmost(question) {
        return;
    }
    if ORDERING.replace(true) {
        return;
    }
    let ours = [
        Some(raised),
        dock(),
        panel(),
        panel_like(Kind::Kumo),
        panel_like(Kind::Puffs),
    ];
    let over: Vec<_> = above(question)
        .filter(|window| ours.contains(&Some(*window)))
        .collect();
    for window in over {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        // Behind the question by handle: HWND_TOPMOST was seen to do nothing for a shown window, so
        // raising the question isn't sure to work.
        // SAFETY: two of this thread's windows, and only the z-order changes.
        unsafe { SetWindowPos(window, Some(question), 0, 0, 0, 0, flags) }.ok();
    }
    ORDERING.set(false);
}

/// The windows over `window`, nearest first. Other apps can reorder theirs during the walk, so it
/// is bounded.
fn above(window: HWND) -> impl Iterator<Item = HWND> {
    // SAFETY: a stale handle only fails the call.
    let previous = |at: &HWND| unsafe { GetWindow(*at, GW_HWNDPREV) }.ok();
    std::iter::successors(previous(&window), previous).take(Z_WALK_LIMIT)
}

/// The typing panel comes to the front as it opens and at a click; an open quit question stays
/// over it.
extern "system" fn panel_order(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_NCDESTROY {
        // SAFETY: removes this window's own subclass during its final message.
        let _removed = unsafe { RemoveWindowSubclass(hwnd, Some(panel_order), id) };
    }
    // SAFETY: forwards the unchanged window message along the subclass chain.
    let answer = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    if matches!(message, WM_WINDOWPOSCHANGED | WM_ACTIVATE) {
        quit_on_top(hwnd);
    }
    answer
}

/// Takes the handle on Kumo down with his own window, whoever hides or destroys that.
extern "system" fn kumo_life(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_NCDESTROY {
        // SAFETY: removes this window's own subclass during its final message.
        let _removed = unsafe { RemoveWindowSubclass(hwnd, Some(kumo_life), id) };
    }
    // SAFETY: forwards the unchanged window message along the subclass chain.
    let answer = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    if message == WM_NCDESTROY || message == WM_WINDOWPOSCHANGED && !presence::shown(hwnd) {
        super::dock::handle::retire();
    }
    answer
}

extern "system" fn quit_life(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_NCDESTROY {
        if let Some((ticket, Some(window))) = QUIT_NATIVE.get()
            && window == hwnd
        {
            QUIT_NATIVE.set(Some((ticket, None)));
        }
        // SAFETY: Windows is destroying the window this subclass was installed on.
        let _removed = unsafe { RemoveWindowSubclass(hwnd, Some(quit_life), id) };
    }
    // SAFETY: forwarding the message as Windows gave it to this live subclass.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

pub(super) fn restore_popout(current: impl Fn() -> bool) -> bool {
    let Some((window, alive)) = witnessed(Kind::Window) else {
        return false;
    };
    if !current() || alive.get() || !presence::shown(window) {
        return false;
    }
    // SAFETY: the marker names this thread's live, visible taskbar window.
    if unsafe { IsIconic(window) }.as_bool() {
        // SAFETY: the guard and witness admit only this thread's live pop-out.
        let _was_visible = unsafe { ShowWindow(window, SW_RESTORE) };
    }
    if !current() || alive.get() {
        return false;
    }
    if focus::foreground() != window {
        focus::activate(window).ok();
    }
    if !current() || alive.get() || focus::foreground() != window || !presence::shown(window) {
        return false;
    }
    // SAFETY: the witness is still live and names this thread's foreground window.
    !unsafe { IsIconic(window) }.as_bool()
}

/// Moves Kumo's own window to `frame`, and says whether it is there. Reaching a display of another
/// scale resizes it inside the first move, so that one is made again.
pub(super) fn place_kumo(frame: [i32; 4]) -> bool {
    moved(Kind::Kumo, None, frame)
}

/// Moves the puffs' sheet to `frame` as [`place_kumo`] does, and directly behind Kumo's own window
/// while that is there.
pub(super) fn place_puffs(frame: [i32; 4]) -> bool {
    let placed = moved(Kind::Puffs, panel_like(Kind::Kumo), frame);
    if let Some(sheet) = panel_like(Kind::Puffs) {
        quit_on_top(sheet);
    }
    placed
}

fn moved(kind: Kind, under: Option<HWND>, frame: [i32; 4]) -> bool {
    let Some(window) = panel_like(kind) else {
        return false;
    };
    let [x, y, width, height] = frame;
    let order = if under.is_some() {
        SET_WINDOW_POS_FLAGS::default()
    } else {
        SWP_NOZORDER
    };
    let there = || bounds(window) == Some(frame) && under.is_none_or(|above| below(window, above));
    for _ in 0..2 {
        if under.is_none() && there() {
            return true;
        }
        let flags = order | SWP_NOACTIVATE;
        // SAFETY: both markers name this thread's own live top-level windows.
        unsafe { SetWindowPos(window, under, x, y, width, height, flags) }.ok();
    }
    there()
}

/// Whether `window` is under `above` in the z-order. Not only directly under: the system keeps
/// helper windows of its own, such as an input method's, which may come between.
fn below(window: HWND, above: HWND) -> bool {
    std::iter::successors(Some(above), |&at| {
        // SAFETY: a read of the z-order below a window; one gone by now only ends the walk.
        unsafe { GetWindow(at, GW_HWNDNEXT) }.ok()
    })
    .take(Z_WALK_LIMIT)
    .skip(1)
    .any(|at| at == window)
}

/// Shows Kumo's own window directly above `host`'s, or above every window but a shown quit
/// question; whether it's there. One hidden under a capture stays so, and the seat is asked again
/// once that is over.
pub(super) fn stand_kumo(host: Option<HostId>) -> bool {
    let Some(window) = panel_like(Kind::Kumo) else {
        return false;
    };
    if super::capture::kumo_covered() && !presence::shown(window) {
        return true;
    }
    let Some(host) = host else {
        // Windows can take HWND_TOPMOST for a shown window and leave it where it was. Behind the
        // dock, which is always on top, he is above other apps' windows all the same.
        let after = [
            Some(HWND_TOPMOST),
            dock().filter(|&dock| presence::shown_topmost(dock)),
        ];
        let stands = after.into_iter().flatten().any(|after| {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            // SAFETY: both are this thread's own live top-level windows.
            unsafe { SetWindowPos(window, Some(after), 0, 0, 0, 0, flags) }.ok();
            presence::shown_topmost(window)
        });
        quit_on_top(window);
        return stands;
    };
    // SAFETY: the marker names this thread's own live top-level window.
    let _was_visible = unsafe { ShowWindow(window, SW_SHOWNA) };
    let own = window.0.expose_provenance();
    if let Some(handle) = super::dock::handle::shown() {
        if place_above(&[own, handle.0.expose_provenance()], host).is_ok() {
            return true;
        }
        if !super::dock::handle::retire() {
            return false;
        }
    }
    place_above(&[own], host).is_ok()
}

pub(super) fn hide_kumo() {
    if let Some(window) = panel_like(Kind::Kumo) {
        // SAFETY: the marker names this thread's own live top-level window.
        let _was_visible = unsafe { ShowWindow(window, SW_HIDE) };
    }
}

fn panel_like(kind: Kind) -> Option<HWND> {
    let life = life(kind).get()?;
    let (marker, adopted) = (life.window?, life.adopted?);
    (owned(marker, adopted) && dock() != Some(adopted)).then_some(adopted)
}

/// Keeps where the bound marker's end is told; the root's one call is queued before its bind.
pub(super) fn watch(notices: Sender<NativeEvent>) {
    NOTICES.with(|cell| cell.set(notices)).ok();
}

/// Applies `request` on the UI thread and answers it, once; `None` for a place or hide while a
/// dock turn is open, which the caller asks again behind the turn.
pub(super) fn run(request: Request, node: Option<NodeId>) -> Option<Receipt> {
    if matches!(request.op, Op::Place(_) | Op::Hide) && super::dock::busy() {
        return None;
    }
    if matches!(request.op, Op::Bind)
        && let Some(dock) = node.and_then(element_bounds)
        && let Some(host) = element_bounds(ROOT_ID)
    {
        adopt_dock(host.window, dock.window);
    }
    Some(apply(request))
}

/// Applies `request` and answers it, once; a dock turn already open answers `Os`.
fn apply(request: Request) -> Receipt {
    let outcome = match request.op {
        Op::Bind => bind(request.surface),
        Op::Place(position) => super::dock::place(request.surface, position),
        Op::Hide => super::dock::hide(request.surface),
        Op::Retire => {
            retire(request.surface);
            Outcome::Done
        }
    };
    request.answer(outcome)
}

/// The window `surface` is bound to, while the marker lives under it.
pub(super) fn window(surface: SurfaceId) -> Option<HWND> {
    let life = LIFE.get().filter(|life| life.bound == Some(surface))?;
    dock_parent(life)
}

fn dock_parent(life: Life) -> Option<HWND> {
    let (marker, parent) = (life.window?, life.adopted?);
    owned(marker, parent).then_some(parent)
}

/// Where [`tell`] goes, for another thread.
pub(super) fn natives() -> Option<Sender<NativeEvent>> {
    NOTICES
        .try_with(|notices| notices.get().cloned())
        .ok()
        .flatten()
}

/// Tells the pump `event`, once the root handed over where. A local already torn down, as the
/// thread ends, means nobody is left to tell.
pub(super) fn tell(event: NativeEvent) {
    try_tell(event);
}

pub(super) fn try_tell(event: NativeEvent) -> bool {
    NOTICES
        .try_with(|notices| {
            notices
                .get()
                .is_some_and(|route| route.try_send(event).is_ok())
        })
        .unwrap_or(false)
}

/// Forgets the binding, and the dock's proxy with it, if `surface` holds it; any other retire
/// changes nothing.
fn retire(surface: SurfaceId) {
    if let Some(life) = LIFE.get()
        && life.bound == Some(surface)
    {
        LIFE.set(Some(Life {
            bound: None,
            ..life
        }));
        super::dock::retire(dock_parent(life));
    }
}

pub(super) fn lose(surface: SurfaceId) {
    retire(surface);
    tell(NativeEvent::Destroyed(surface));
}

pub(super) fn bounds(window: HWND) -> Option<[i32; 4]> {
    let rect = window_rect(window)?;
    Some([
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    ])
}

fn window_rect(window: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: the rectangle is writable for the call.
    unsafe { GetWindowRect(window, &raw mut rect) }.ok()?;
    Some(rect)
}

/// `NativeShell` normally adopts the suggested DPI rectangle immediately. The bound dock owns
/// its placement instead: upload the mask and position the line first, then let `NativeShell`
/// refresh its scale at the actual rectangle, without ever showing the suggested one.
// shortcut: replace the subclass when the framework exposes app-owned DPI placement.
unsafe extern "system" fn dock_display(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_NCDESTROY {
        // SAFETY: removes this window's own subclass during its final message.
        let _removed = unsafe { RemoveWindowSubclass(hwnd, Some(dock_display), id) };
        backdrop::forget(hwnd);
    }
    if message == backdrop::CHANGED {
        backdrop::changed();
        return LRESULT(0);
    }
    let setting = (message == WM_SETTINGCHANGE)
        .then(|| u32::try_from(wparam.0).ok())
        .flatten();
    if message == WM_SYSCOLORCHANGE || setting == Some(SPI_SETHIGHCONTRAST.0) {
        backdrop::heard(hwnd);
    }
    if (matches!(message, WM_DPICHANGED | WM_DISPLAYCHANGE) || setting == Some(SPI_SETWORKAREA.0))
        && let Some(surface) = LIFE.get().and_then(|life| life.bound)
        && window(surface) == Some(hwnd)
    {
        super::fullscreen::report();
        super::dock::display_changed(surface, hwnd);
        if message == WM_DPICHANGED
            && let Some(rect) = window_rect(hwnd)
        {
            // SAFETY: WM_DPICHANGED reads this rectangle during the synchronous forward.
            return unsafe {
                DefSubclassProc(
                    hwnd,
                    message,
                    wparam,
                    LPARAM((&raw const rect).expose_provenance().cast_signed()),
                )
            };
        }
    }
    // SAFETY: forwards the unchanged window message along the subclass chain.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

/// Whether `adopted` is still `marker`'s immediate parent and a top-level window of this thread
/// and process.
fn owned(marker: HWND, adopted: HWND) -> bool {
    // SAFETY: a read of a window of this thread that its witness says Windows hasn't destroyed.
    let parent = unsafe { GetAncestor(marker, GA_PARENT) };
    // SAFETY: as above.
    let root = unsafe { GetAncestor(marker, GA_ROOT) };
    // Where it was adopted, and a child whose root is its parent: the parent is top-level.
    !parent.is_invalid() && parent == adopted && parent == root && same_thread(parent)
}

/// Whether `window` belongs to the running UI thread and process.
fn same_thread(window: HWND) -> bool {
    let mut process = 0;
    // SAFETY: a plain query; `process` outlives the call.
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&raw mut process)) };
    // SAFETY: a read of the calling thread's id.
    let current = unsafe { GetCurrentThreadId() };
    thread == current && process == std::process::id()
}

fn adopt_dock(host: HWND, dock: HWND) {
    let Some(life) = LIFE
        .get()
        .filter(|life| !life.used && life.adopted.is_none())
    else {
        return;
    };
    let Some(marker) = life.window else { return };
    if dock == host || !same_thread(dock) {
        return;
    }
    // SAFETY: a query on a window of this thread. Only a top-level dock can own the marker.
    if unsafe { GetAncestor(dock, GA_ROOT) } != dock {
        return;
    }
    if !owned(marker, dock) {
        if !owned(marker, host) {
            return;
        }
        // SAFETY: the marker is our live child window, and the checked parent is on this thread.
        if unsafe { SetParent(marker, Some(dock)) }.is_err() {
            return;
        }
    }
    let Some(life) = LIFE.get().filter(|life| life.window == Some(marker)) else {
        return;
    };
    LIFE.set(Some(Life {
        adopted: Some(dock),
        ..life
    }));
}

/// Binds `surface` to the marker's immediate parent, once, if it is still the parent the marker
/// was adopted under and a top-level window of this thread and process. A missing marker is gone,
/// never searched for.
fn bind(surface: SurfaceId) -> Outcome {
    let Some(life) = LIFE.get() else {
        return Outcome::Failed(Failure::Gone);
    };
    LIFE.set(Some(Life { used: true, ..life }));
    let Some(marker) = life.window else {
        return Outcome::Failed(Failure::Gone);
    };
    if life.used {
        return Outcome::Failed(Failure::Refused);
    }
    let Some(adopted) = life.adopted else {
        return Outcome::Failed(Failure::Refused);
    };
    if !owned(marker, adopted) {
        return Outcome::Failed(Failure::Refused);
    }
    // SAFETY: the confirmed parent lives on this thread; the subclass stores no pointer.
    if !unsafe { SetWindowSubclass(adopted, Some(dock_display), 1, 0) }.as_bool() {
        return Outcome::Failed(Failure::Os);
    }
    LIFE.set(Some(Life {
        used: true,
        bound: Some(surface),
        ..life
    }));
    backdrop::follow(adopted);
    Outcome::Done
}

/// A marker of its kind: a disabled, untitled 0x0 window, made on the UI thread with nothing to
/// draw.
struct Marker(Option<HWND>, Kind, Option<ComponentContext>);

impl Marker {
    /// A second marker while one's owner lives gets no window, so only one is ever bound; so does
    /// one whose class isn't this module's own.
    fn new(kind: Kind) -> Self {
        if life(kind).get().is_some() {
            return Self(None, kind, None);
        }
        // SAFETY: a plain call naming this executable's module.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) };
        let Ok(module) = module else {
            return Self(None, kind, None);
        };
        let module = HINSTANCE::from(module);
        let Some(atom) = *REGISTERED.get_or_init(|| class(module)) else {
            return Self(None, kind, None);
        };
        // SAFETY: the class this process registered, named by its atom, and no parent, menu or
        // creation data.
        let made = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(std::ptr::without_provenance(usize::from(atom))),
                PCWSTR::null(),
                WS_POPUP | WS_DISABLED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(module),
                None,
            )
        }
        .ok();
        if made.is_some() {
            witness(kind).set(Rc::default());
            life(kind).set(Some(Life {
                window: made,
                adopted: None,
                used: false,
                bound: None,
            }));
        }
        Self(made, kind, None)
    }

    fn popout_sight(&self) -> Option<Sight> {
        let marker = self.0?;
        if WINDOW.get()?.window != Some(marker) {
            return None;
        }
        let (window, live) = witnessed(Kind::Window)?;
        if live.get() {
            return None;
        }
        // SAFETY: the checked marker is still attached to this UI thread's top-level window.
        let minimized = unsafe { IsIconic(window) }.as_bool();
        let sight = if minimized {
            Sight::Minimized
        } else if !presence::shown(window) {
            Sight::Hidden
        } else if focus::foreground() == window {
            Sight::Focused
        } else {
            Sight::Visible
        };
        let (current, witness) = witnessed(Kind::Window)?;
        (!live.get() && current == window && Rc::ptr_eq(&live, &witness)).then_some(sight)
    }
}

/// Registers the marker's class with `procedure`: its atom, or `None` when that fails, a name
/// already taken included.
fn class(module: HINSTANCE) -> Option<u16> {
    let class = WNDCLASSEXW {
        cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).expect("a class is a few dozen bytes"),
        lpfnWndProc: Some(procedure),
        hInstance: module,
        lpszClassName: CLASS,
        ..WNDCLASSEXW::default()
    };
    // SAFETY: `class` is valid for the call.
    let atom = unsafe { RegisterClassExW(&raw const class) };
    (atom != 0).then_some(atom)
}

impl NativeComponent for Marker {
    fn window(&self) -> Option<HWND> {
        self.0
    }

    fn command(&mut self, name: &str, args: &JsonValue) {
        if name == SAMPLE
            && let Some(context) = &self.2
            && let Some(serial) = args.as_u64()
            && let Some(sight) = self.popout_sight()
        {
            context.emit(SAMPLE, sight.reply(serial));
        }
    }

    /// The first `true` pins its parent then. The panel sets this once its window has a state.
    fn set_prop(&mut self, _name: &str, value: Option<&JsonValue>) {
        let quit = matches!(self.1, Kind::Quit);
        let ticket = value.and_then(JsonValue::as_u64).filter(|_| quit);
        if self.0.is_none() || (ticket.is_none() && (quit || value != Some(&JsonValue::Bool(true))))
        {
            return;
        }
        let Some(life) = life(self.1).get() else {
            return;
        };
        let (Some(window), None) = (life.window, life.adopted) else {
            return;
        };
        // SAFETY: a read of a window of this thread that its witness says Windows hasn't destroyed.
        let parent = unsafe { GetAncestor(window, GA_PARENT) };
        if let Some(ticket) = ticket {
            if !owned(window, parent)
                || [dock(), panel(), panel_like(Kind::Window)].contains(&Some(parent))
            {
                return;
            }
            // SAFETY: the quit marker names this thread's own top-level window.
            if !unsafe { SetWindowSubclass(parent, Some(quit_life), 1, 0) }.as_bool() {
                return;
            }
            QUIT_NATIVE.set(Some((ticket, Some(parent))));
            // The question may show before its marker is adopted; then it asks from here.
            activate_quit(ticket);
        }
        let watch: SUBCLASSPROC = match self.1 {
            Kind::Panel => Some(panel_order),
            Kind::Kumo => Some(kumo_life),
            _ => None,
        };
        if watch.is_some() && owned(window, parent) {
            // SAFETY: the marker names this thread's own top-level window, and neither subclass
            // stores a pointer.
            let watched = unsafe { SetWindowSubclass(parent, watch, 1, 0) }.as_bool();
            // The peek keeps a Kumo whose window's end nobody would hear.
            if !watched && matches!(self.1, Kind::Kumo) {
                return;
            }
        }
        self::life(self.1).set(Some(Life {
            adopted: Some(parent),
            ..life
        }));
    }
}

impl Drop for Marker {
    fn drop(&mut self) {
        // One without a window owns no life; the one with a window owns this thread's.
        if self.0.is_none() {
            return;
        }
        // Only while its witness says it lives: a handle Windows destroyed with its parent may
        // name another window by now.
        if let Some(window) = life(self.1).get().and_then(|life| life.window) {
            // SAFETY: a window this thread made that Windows hasn't destroyed.
            unsafe { DestroyWindow(window) }.ok();
        }
        life(self.1).set(None);
    }
}

/// The marker's procedure. Only its owner's drop destroys it, so a close from anywhere else does
/// nothing; if Windows destroys it anyway, with its parent, its life loses the window and its
/// binding, a binding it held is told to the pump, and nothing here uses the handle after, while
/// the life keeps the one marker's place until its owner drops.
extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_CLOSE {
        return LRESULT(0);
    }
    if message == WM_NCDESTROY
        && let Some(life) = LIFE.get()
        && life.window == Some(hwnd)
    {
        DOCK_GONE.with_borrow(|gone| gone.set(true));
        super::dock::forget();
        if let Some(surface) = life.bound {
            tell(NativeEvent::Destroyed(surface));
        }
        LIFE.set(Some(Life {
            window: None,
            bound: None,
            ..life
        }));
    }
    if message == WM_NCDESTROY {
        for kind in [
            Kind::Panel,
            Kind::Window,
            Kind::Quit,
            Kind::Kumo,
            Kind::Puffs,
        ] {
            let current = life(kind);
            if let Some(life) = current.get().filter(|entry| entry.window == Some(hwnd)) {
                witness(kind).with_borrow(|gone| gone.set(true));
                current.set(Some(Life {
                    window: None,
                    ..life
                }));
                // His window may outlive its marker, but nothing finds it any more.
                if matches!(kind, Kind::Kumo) {
                    super::dock::handle::retire();
                }
            }
        }
    }
    // SAFETY: the arguments Windows passed to this procedure.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

impl crate::platform::Surfaces for super::Windows {
    fn watch(route: Sender<NativeEvent>) {
        watch(route);
    }

    fn prepare_place(surface: SurfaceId, ready: impl FnOnce(bool) + 'static) -> Poll<Outcome> {
        if super::dock::busy() {
            return Poll::Ready(Outcome::Done);
        }
        super::dock::prepare_place(surface, nsh_platform_windows::graphics_ready(ready))
    }

    fn answer(request: Request, node: Option<NodeId>) -> Option<Receipt> {
        run(request, node)
    }

    fn exclude(
        slot: kumochi_shell_core::presence::exclusion::machine::Slot,
        op: crate::platform::capture::Op,
        held: Option<crate::platform::capture::Held>,
    ) -> crate::platform::capture::Reply {
        super::capture::answer(slot, op, held)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::time::Instant;

    use async_channel::TryRecvError;
    use kumochi_shell_core::platform::presence;
    use kumochi_shell_core::presence::exclusion::machine::Slot;
    use kumochi_shell_core::presence::geometry::Position;
    use kumochi_shell_core::presence::role::{Report, Role};
    use kumochi_shell_core::presence::surface::Binding;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, IsWindow, IsWindowVisible, SendMessageW, SetParent, SetWindowLongPtrW,
        WINDOW_STYLE, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_MINIMIZE, WS_VISIBLE,
    };

    use super::super::dock::tests::{alive, inside, made};
    use super::*;
    use crate::platform::ADOPTED;

    /// A hidden, disabled window of the test's thread, destroyed as it drops.
    pub(in crate::platform::windows) struct Window(pub(in crate::platform::windows) HWND);

    impl Window {
        fn new(style: WINDOW_STYLE, parent: Option<HWND>) -> Self {
            Self::extended(WINDOW_EX_STYLE(0), style, parent)
        }

        fn extended(ex: WINDOW_EX_STYLE, style: WINDOW_STYLE, parent: Option<HWND>) -> Self {
            // SAFETY: a system class and no menu or creation data.
            let made = unsafe {
                CreateWindowExW(
                    ex,
                    w!("STATIC"),
                    PCWSTR::null(),
                    style | WS_DISABLED,
                    0,
                    0,
                    0,
                    0,
                    parent,
                    None,
                    None,
                    None,
                )
            };
            Self(made.expect("a hidden window"))
        }

        pub(in crate::platform::windows) fn top_level() -> Self {
            Self::new(WS_POPUP, None)
        }

        pub(in crate::platform::windows) fn shown() -> Self {
            Self::top_level().show()
        }

        /// A dialog's window, shown over `owner` and as disabled as the rest.
        pub(in crate::platform::windows) fn shown_over(owner: HWND) -> Self {
            Self::new(WS_POPUP, Some(owner)).show()
        }

        /// As the dock stands, above every ordinary window.
        pub(in crate::platform::windows) fn shown_topmost() -> Self {
            use windows::Win32::UI::WindowsAndMessaging::WS_EX_TOPMOST;

            Self::extended(WS_EX_TOPMOST, WS_POPUP, None).show()
        }

        fn show(self) -> Self {
            use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE;

            // SAFETY: shows this thread's own zero-area fixture without activating it.
            let _was_visible = unsafe { ShowWindow(self.0, SW_SHOWNOACTIVATE) };
            self
        }

        /// One shown over all of `frame`, for a press to land on.
        pub(in crate::platform::windows) fn pressable([x, y, width, height]: [i32; 4]) -> Self {
            use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;

            /// Without this style a static control says the pointer isn't over it.
            const SS_NOTIFY: WINDOW_STYLE = WINDOW_STYLE(0x100);

            let window = Self::new(WS_POPUP | SS_NOTIFY, None);
            // SAFETY: this thread's own live window.
            let _was_disabled = unsafe { EnableWindow(window.0, true) };
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            // SAFETY: as above; it is placed and shown without activating it.
            unsafe { SetWindowPos(window.0, None, x, y, width, height, flags) }.expect("shown");
            window
        }

        pub(in crate::platform::windows) fn minimized() -> Self {
            Self::new(WS_POPUP | WS_MINIMIZE, None)
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            // SAFETY: a window this test made; its children drop before it.
            unsafe { DestroyWindow(self.0) }.ok();
        }
    }

    /// Makes `window` a child of `parent`, as the pin's adoption does.
    fn move_under(window: HWND, parent: HWND) {
        let style = isize::try_from((WS_CHILD | WS_DISABLED).0).expect("a style fits");
        // SAFETY: a style change of this thread's live window, a child before it is reparented,
        // as `SetParent` requires.
        unsafe { SetWindowLongPtrW(window, GWL_STYLE, style) };
        // SAFETY: two live windows of this thread.
        unsafe { SetParent(window, Some(parent)) }.expect("reparented");
    }

    /// The marker, adopted under `parent`, then given its first props, as the pin mounts it.
    fn adopted(parent: HWND) -> Marker {
        adopted_as(Kind::Dock, parent)
    }

    /// The typing panel's marker, adopted under `parent` as the pin mounts it.
    pub(in crate::platform::windows) fn panel_under(parent: HWND) -> impl Drop {
        adopted_as(Kind::Panel, parent)
    }

    pub(in crate::platform::windows) fn window_under(parent: HWND) -> impl Drop {
        adopted_as(Kind::Window, parent)
    }

    pub(in crate::platform::windows) fn kumo_under(parent: HWND) -> impl Drop {
        adopted_as(Kind::Kumo, parent)
    }

    /// The dock's marker, adopted under `parent` as the pin mounts it.
    pub(in crate::platform::windows) fn dock_under(parent: HWND) -> impl Drop {
        adopted(parent)
    }

    /// The marker of `kind`, adopted under `parent` as the pin mounts it.
    fn adopted_as(kind: Kind, parent: HWND) -> Marker {
        let mut marker = Marker::new(kind);
        move_under(marker.window().expect("the one marker"), parent);
        marker.set_prop(ADOPTED, Some(&JsonValue::Bool(true)));
        marker
    }

    /// Mutations: move the panel's window; move it only once; keep the first size.
    #[test]
    fn only_kumo_s_own_window_is_moved_and_only_while_its_marker_is_in_it() {
        let (panel, window) = (Window::top_level(), Window::top_level());
        let _panel = panel_under(panel.0);
        let still = bounds(panel.0);
        let marker = adopted_as(Kind::Kumo, window.0);
        for frame in [[10, 20, 120, 90], [-40, 35, 120, 90], [300, 200, 150, 110]] {
            assert!(place_kumo(frame));
            assert_eq!(bounds(window.0), Some(frame));
        }
        drop(marker);
        assert!(!place_kumo([0, 0, 50, 50]), "nothing to move");
        assert_eq!(bounds(window.0), Some([300, 200, 150, 110]));
        assert_eq!(bounds(panel.0), still);
    }

    /// Mutation: move the sheet and leave it above his window.
    #[test]
    fn the_puffs_sheet_goes_directly_behind_kumo_s_window() {
        let (kumo, sheet) = (Window::top_level(), Window::top_level());
        let _kumo = adopted_as(Kind::Kumo, kumo.0);
        let _sheet = adopted_as(Kind::Puffs, sheet.0);
        assert!(place_puffs([10, 20, 400, 300]));
        assert_eq!(bounds(sheet.0), Some([10, 20, 400, 300]));
        // SAFETY: a read of the z-order below this thread's own live window.
        let below = unsafe { GetWindow(kumo.0, GW_HWNDNEXT) }.expect("a window below his");
        assert_eq!(below, sheet.0);
    }

    /// Mutations: take Windows' word that he was raised; leave him there where it won't raise him.
    #[test]
    fn a_kumo_shown_among_other_apps_windows_is_raised_above_them_all() {
        use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, WS_EX_TOPMOST};

        for refused in [false, true] {
            let dock = Window::extended(WS_EX_TOPMOST, WS_POPUP, None);
            let (kumo, sheet) = (Window::top_level(), Window::top_level());
            for window in [&dock, &kumo] {
                // SAFETY: shows this thread's own zero-area fixture without activating it.
                let _was_visible = unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
            }
            let _dock = dock_under(dock.0);
            let _kumo = adopted_as(Kind::Kumo, kumo.0);
            let _sheet = adopted_as(Kind::Puffs, sheet.0);
            if refused {
                let behind = dock.0.0.expose_provenance();
                // SAFETY: a subclass on this thread's own window, which goes with it.
                let pinned = unsafe { SetWindowSubclass(kumo.0, Some(pinned), 2, behind) };
                assert!(pinned.as_bool());
            }
            assert!(!presence::shown_topmost(kumo.0), "as he sits on an app");
            assert!(stand_kumo(None));
            assert!(presence::shown_topmost(kumo.0), "refused: {refused}");
            assert!(place_puffs([10, 20, 400, 300]), "right behind him");
            assert!(presence::shown_topmost(kumo.0));
        }
    }

    /// Leaves its window where it is in the z-order, as a system that refuses that move would, unless
    /// it goes behind the window `but`.
    extern "system" fn pinned(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        but: usize,
    ) -> LRESULT {
        use windows::Win32::UI::WindowsAndMessaging::{WINDOWPOS, WM_WINDOWPOSCHANGING};

        if message == WM_WINDOWPOSCHANGING {
            let address = lparam.0.cast_unsigned();
            let place = std::ptr::with_exposed_provenance_mut::<WINDOWPOS>(address);
            // SAFETY: Windows passes this message a WINDOWPOS to read.
            let after = unsafe { (*place).hwndInsertAfter };
            if but == 0 || after.0.expose_provenance() != but {
                // SAFETY: as above, and the procedure may change it.
                unsafe { (*place).flags |= SWP_NOZORDER };
            }
        }
        // SAFETY: forwarding the message as Windows gave it to this live subclass.
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    /// Mutation: call the sheet placed on its bounds alone.
    #[test]
    fn a_puffs_sheet_left_above_kumo_s_window_is_not_placed() {
        let (kumo, sheet) = (Window::top_level(), Window::top_level());
        let _kumo = adopted_as(Kind::Kumo, kumo.0);
        let _sheet = adopted_as(Kind::Puffs, sheet.0);
        // SAFETY: a subclass on this thread's own window, which goes with it.
        let pinned = unsafe { SetWindowSubclass(sheet.0, Some(pinned), 1, 0) };
        assert!(pinned.as_bool());
        assert!(!place_puffs([10, 20, 400, 300]), "still above his");
        assert_eq!(bounds(sheet.0), Some([10, 20, 400, 300]), "though it moved");
    }

    /// Mutation: leave the sheet's marker out of the teardown, so its drop destroys a dead handle.
    #[test]
    fn the_puffs_marker_forgets_a_window_destroyed_with_the_sheet() {
        let sheet = Window::top_level();
        let marker = adopted_as(Kind::Puffs, sheet.0);
        let gone = witness(Kind::Puffs).with_borrow(Rc::clone);
        drop(sheet);
        assert!(gone.get());
        assert!(PUFFS.get().is_some_and(|life| life.window.is_none()));
        drop(marker);
    }

    #[test]
    fn a_quit_marker_drop_is_not_its_windows_destruction() {
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE;

        let window = Window::top_level();
        let mut marker = Marker::new(Kind::Quit);
        move_under(marker.window().expect("the one quit marker"), window.0);
        marker.set_prop(ADOPTED, Some(&JsonValue::from(7_u64)));
        assert!(quit_hidden(7), "the adopted native window starts hidden");
        // SAFETY: the fixture's own zero-area window, shown without taking focus.
        let _was_visible = unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
        assert!(!quit_hidden(7));
        drop(marker);
        assert!(!quit_hidden(7), "the native window is still shown");
        drop(window);
        assert!(quit_hidden(7), "native destruction ends this exact window");
        assert!(!quit_hidden(8), "it says nothing about a later question");
    }

    /// Mutations: leave the question behind the panel, the puffs or Kumo; put back the panel without
    /// its dock; put them back for a hidden question.
    #[test]
    fn a_shown_quit_question_goes_back_over_kumochis_other_windows() {
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNOACTIVATE, WS_EX_TOPMOST};

        // SAFETY: every window here is this thread's own zero-area fixture, never activated.
        let show = |window: HWND, how| unsafe { ShowWindow(window, how) };
        let behind = |window: HWND, front: HWND| {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            // SAFETY: as above; only the z-order changes.
            unsafe { SetWindowPos(window, Some(front), 0, 0, 0, 0, flags) }.expect("ordered");
        };
        let moved = |window: HWND, x| {
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            // SAFETY: as above; only the position changes.
            unsafe { SetWindowPos(window, None, x, 0, 0, 0, flags) }.expect("moved");
        };
        let over = |front: HWND, back: HWND| above(back).any(|window| window == front);

        // Made topmost: CI seems to ignore HWND_TOPMOST for a shown window.
        let topmost = |owner| Window::extended(WS_EX_TOPMOST, WS_POPUP, owner);
        let (dock, question) = (topmost(None), topmost(None));
        let panel = topmost(Some(dock.0));
        // Adopted while hidden: a shown question asks for the foreground as its marker arrives.
        let mut marker = Marker::new(Kind::Quit);
        move_under(marker.window().expect("the one quit marker"), question.0);
        marker.set_prop(ADOPTED, Some(&JsonValue::from(7_u64)));
        let _dock = dock_under(dock.0);
        for window in [&dock, &panel, &question] {
            let _was_visible = show(window.0, SW_SHOWNOACTIVATE);
            assert!(presence::shown_topmost(window.0), "in the topmost band");
        }
        behind(question.0, dock.0);
        moved(panel.0, 1);
        assert!(over(dock.0, question.0), "nothing puts it back yet");

        let _panel = panel_under(panel.0);
        moved(panel.0, 2);
        assert!(over(question.0, panel.0), "over the panel");
        assert!(over(panel.0, dock.0), "which stays over its dock");

        let (sheet, kumo) = (topmost(None), topmost(None));
        let _sheet = adopted_as(Kind::Puffs, sheet.0);
        let _kumo = adopted_as(Kind::Kumo, kumo.0);
        let _was_visible = show(sheet.0, SW_SHOWNOACTIVATE);
        behind(question.0, sheet.0);
        assert!(place_puffs([1, 1, 0, 0]));
        assert!(over(question.0, sheet.0), "over the puffs");
        behind(question.0, kumo.0);
        assert!(stand_kumo(None));
        assert!(over(question.0, kumo.0), "over Kumo");
        assert!(over(kumo.0, sheet.0), "who stays over his puffs");

        let _was_visible = show(question.0, SW_HIDE);
        behind(question.0, dock.0);
        moved(panel.0, 3);
        assert!(over(dock.0, question.0), "a hidden question stays back");
    }

    /// The dock's bind and the retire behind it, as the pump asks them.
    fn requests() -> (Request, Request) {
        let mut dock = Binding::new(Slot::Dock);
        let bind = dock
            .bind(Report::wired(&[Role::Surfaces]), Instant::now())
            .expect("wired");
        (bind, dock.retire().expect("the bind is out"))
    }

    fn outcome(request: Request) -> Outcome {
        apply(request).outcome
    }

    /// The surface the marker's record holds.
    fn bound() -> Option<SurfaceId> {
        LIFE.get().and_then(|life| life.bound)
    }

    /// `request`, addressed to another life of its slot.
    fn elsewhere(request: Request) -> Request {
        Request {
            surface: SurfaceId {
                slot: Slot::Dock,
                life: 9,
            },
            ..request
        }
    }

    #[test]
    fn a_bind_records_its_surface_until_its_retire() {
        let parent = Window::top_level();
        let _marker = adopted(parent.0);
        let (bind, retire) = requests();
        assert_eq!(bound(), None);
        assert_eq!(outcome(bind), Outcome::Done);
        assert_eq!(bound(), Some(bind.surface));
        assert_eq!(outcome(retire), Outcome::Done);
        assert_eq!(bound(), None);
        assert_eq!(
            outcome(bind),
            Outcome::Failed(Failure::Refused),
            "one bind a marker"
        );
        assert_eq!(bound(), None);
    }

    #[test]
    fn the_dock_adopts_the_marker_from_the_host_before_binding() {
        let (host, dock) = (Window::top_level(), Window::top_level());
        let marker = Marker::new(Kind::Dock);
        move_under(marker.window().expect("the marker window"), host.0);
        adopt_dock(host.0, dock.0);
        let bind = requests().0;
        assert_eq!(outcome(bind), Outcome::Done);
        assert_eq!(window(bind.surface), Some(dock.0));
    }

    #[test]
    fn the_dock_refuses_to_bind_the_hidden_framework_host() {
        let host = Window::top_level();
        let marker = Marker::new(Kind::Dock);
        move_under(marker.window().expect("the marker window"), host.0);
        adopt_dock(host.0, host.0);
        assert_eq!(outcome(requests().0), Outcome::Failed(Failure::Refused));
    }

    #[test]
    fn a_bound_dock_is_no_longer_returned_if_the_marker_moves_back_to_the_host() {
        let (original, host) = (Window::top_level(), Window::top_level());
        let marker = adopted(original.0);
        let (bind, retire) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        move_under(marker.window().expect("the marker window"), host.0);
        assert_eq!(dock(), None);
        assert_eq!(window(bind.surface), None);
        assert_eq!(outcome(retire), Outcome::Done);
    }

    /// Mutations: don't read the settings at the bind; ignore either message; read them at any
    /// setting's change; read them inside the message.
    #[test]
    fn the_docks_window_rereads_the_backdrop_at_its_bind_and_after_each_change() {
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
        };

        let parent = Window::top_level();
        let _marker = adopted(parent.0);
        let told = backdrop::tests::watched();
        let read = || {
            matches!(told.try_recv(), Ok(NativeEvent::Drawable(_)))
                && matches!(told.try_recv(), Err(TryRecvError::Empty))
        };
        let turn = || {
            let mut message = MSG::default();
            // SAFETY: `message` is writable, and the window and its queue are this thread's.
            while unsafe {
                PeekMessageW(
                    &raw mut message,
                    Some(parent.0),
                    backdrop::CHANGED,
                    backdrop::CHANGED,
                    PM_REMOVE,
                )
            }
            .as_bool()
            {
                // SAFETY: dispatches the message this thread just took.
                unsafe { DispatchMessageW(&raw const message) };
            }
        };
        assert_eq!(outcome(requests().0), Outcome::Done);
        assert!(read(), "at the bind");
        let high_contrast = usize::try_from(SPI_SETHIGHCONTRAST.0).expect("an action fits");
        for (message, wparam, rereads) in [
            (WM_SYSCOLORCHANGE, 0, true),
            (WM_SETTINGCHANGE, high_contrast, true),
            (WM_SETTINGCHANGE, 0, false),
        ] {
            // SAFETY: a message to this thread's live window, handled before the call returns.
            unsafe { SendMessageW(parent.0, message, Some(WPARAM(wparam)), None) };
            assert!(told.is_empty(), "nothing is read inside the message");
            turn();
            assert_eq!(read(), rereads, "message {message}, {wparam}");
        }
        backdrop::stop();
        backdrop::heard(parent.0);
        turn();
        assert!(told.is_empty(), "a stopped watch tells nothing");
    }

    #[test]
    fn a_retire_for_another_life_leaves_the_binding() {
        let parent = Window::top_level();
        let _marker = adopted(parent.0);
        let (bind, retire) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        assert_eq!(outcome(elsewhere(retire)), Outcome::Done);
        assert_eq!(bound(), Some(bind.surface));
    }

    #[test]
    fn a_retire_for_an_unknown_surface_leaves_a_fresh_marker_able_to_bind() {
        let parent = Window::top_level();
        let _marker = adopted(parent.0);
        let (bind, retire) = requests();
        assert_eq!(outcome(elsewhere(retire)), Outcome::Done);
        assert_eq!(outcome(bind), Outcome::Done);
        assert_eq!(bound(), Some(bind.surface));
    }

    #[test]
    fn a_marker_moved_to_another_top_level_window_is_refused_and_records_nothing() {
        let (first, second) = (Window::top_level(), Window::top_level());
        let marker = adopted(first.0);
        move_under(marker.window().expect("the one marker"), second.0);
        assert_eq!(outcome(requests().0), Outcome::Failed(Failure::Refused));
        assert_eq!(bound(), None);
    }

    #[test]
    fn only_the_bound_surface_finds_its_window_and_no_other_life_moves_it() {
        let parent = Window::top_level();
        let marker = adopted(parent.0);
        let (bind, retire) = requests();
        assert_eq!(window(bind.surface), None, "not yet bound");
        assert_eq!(outcome(bind), Outcome::Done);
        assert_eq!(window(bind.surface), Some(parent.0));
        let other = elsewhere(bind);
        assert_eq!(window(other.surface), None, "another life");
        for op in [Op::Place(Position::TopCenter), Op::Hide] {
            assert_eq!(
                outcome(Request { op, ..other }),
                Outcome::Failed(Failure::Gone)
            );
        }
        assert_eq!(outcome(retire), Outcome::Done);
        assert_eq!(window(bind.surface), None, "retired");
        drop(marker);
    }

    #[test]
    fn a_markers_end_takes_the_docks_proxy_and_is_told_once() {
        let _turn = super::super::dock::tests::turn();
        let (notices, told) = async_channel::unbounded();
        watch(notices);
        let parent = Window::top_level();
        let marker = adopted(parent.0);
        let (bind, _) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        let proxy = super::super::dock::tests::made(bind.surface);
        // SAFETY: this thread's live window, destroyed from outside the ordered quit.
        unsafe { DestroyWindow(parent.0) }.expect("destroyed");
        // SAFETY: a read of a handle this test holds.
        let alive = unsafe { IsWindow(Some(proxy)) }.as_bool();
        assert!(!alive, "the proxy went with the marker");
        assert!(
            matches!(
                told.try_recv(),
                Ok(NativeEvent::Destroyed(surface)) if surface == bind.surface
            ),
            "the bound surface's end is told"
        );
        assert_eq!(told.try_recv().err(), Some(TryRecvError::Empty), "once");
        drop(marker);
        // Before the turn ends, whatever the outcome: the class goes with the proxy's owner.
        super::super::dock::forget();
    }

    #[test]
    fn a_bound_docks_hide_answers_on_a_hidden_window_and_its_retire_takes_the_proxy() {
        let _turn = super::super::dock::tests::turn();
        let parent = Window::top_level();
        let marker = adopted(parent.0);
        let (bind, retire) = requests();
        let hide = Request {
            op: Op::Hide,
            ..bind
        };
        assert_eq!(outcome(hide), Outcome::Failed(Failure::Gone), "not bound");
        assert_eq!(outcome(bind), Outcome::Done);
        assert_eq!(outcome(hide), Outcome::Done, "never placed, so hidden");
        let proxy = super::super::dock::tests::made(bind.surface);
        assert_eq!(outcome(hide), Outcome::Done);
        assert!(!presence::shown(parent.0), "still hidden");
        assert_eq!(outcome(retire), Outcome::Done);
        // SAFETY: a read of a handle this test holds.
        let alive = unsafe { IsWindow(Some(proxy)) }.as_bool();
        assert!(!alive, "the retire took the proxy");
        drop(marker);
        // Before the turn ends, whatever the outcome: the class goes with the proxy's owner.
        super::super::dock::forget();
    }

    #[test]
    fn a_retire_inside_a_turn_drops_the_dock_as_the_turn_ends() {
        let _turn = super::super::dock::tests::turn();
        let parent = Window::top_level();
        let marker = adopted(parent.0);
        let (bind, retire) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        let proxy = made(bind.surface);
        let ended = inside(bind.surface, parent.0, Outcome::Done, || {
            assert_eq!(outcome(retire), Outcome::Done);
            assert!(alive(proxy), "the turn still holds the dock");
        });
        assert_eq!(ended, Outcome::Done);
        assert!(!alive(proxy), "dropped as the turn ended");
        assert_eq!(bound(), None, "retired");
        drop(marker);
    }

    #[test]
    fn a_markers_end_inside_a_turn_drops_the_dock_as_the_turn_ends() {
        let _turn = super::super::dock::tests::turn();
        let parent = Window::top_level();
        let marker = adopted(parent.0);
        let (bind, _) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        let proxy = made(bind.surface);
        let ended = inside(bind.surface, parent.0, Outcome::Done, || {
            super::super::dock::forget();
            assert!(alive(proxy), "the turn still holds the dock");
        });
        assert_eq!(ended, Outcome::Done);
        assert!(!alive(proxy), "dropped as the turn ended");
        drop(marker);
    }

    #[test]
    fn a_hide_or_place_inside_a_turn_answers_os_and_leaves_the_dock() {
        let _turn = super::super::dock::tests::turn();
        let parent = Window::top_level();
        let marker = adopted(parent.0);
        let (bind, _) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        let proxy = made(bind.surface);
        let hide = Request {
            op: Op::Hide,
            ..bind
        };
        let place = Request {
            op: Op::Place(Position::TopCenter),
            ..bind
        };
        let ended = inside(bind.surface, parent.0, Outcome::Done, || {
            assert_eq!(outcome(hide), Outcome::Failed(Failure::Os), "busy");
            assert_eq!(outcome(place), Outcome::Failed(Failure::Os), "busy");
        });
        assert_eq!(ended, Outcome::Done);
        assert!(alive(proxy), "the dock went back");
        assert!(!presence::shown(parent.0), "nothing was shown");
        assert_eq!(outcome(hide), Outcome::Done, "the next turn has it");
        drop(marker);
    }

    #[test]
    fn a_display_change_inside_a_hidden_turn_does_not_reopen_the_dock() {
        let _turn = super::super::dock::tests::turn();
        let parent = Window::top_level();
        let _marker = adopted(parent.0);
        let (bind, _) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        let proxy = made(bind.surface);
        let changed = || super::super::dock::display_changed(bind.surface, parent.0);
        assert_eq!(
            inside(bind.surface, parent.0, Outcome::Done, changed),
            Outcome::Done
        );
        changed();
        assert_eq!(window(bind.surface), Some(parent.0));
        assert!(alive(proxy));
        assert!(!presence::shown(proxy) && !presence::shown(parent.0));
    }

    #[test]
    fn peek_changes_preserve_the_display_and_hide_discards_stale_peeks() {
        super::super::dock::tests::on_private_desktop(check_peek_changes);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one placement, panel and hide transaction"
    )]
    fn check_peek_changes() {
        use std::{
            num::NonZeroU64,
            time::{Duration, Instant},
        };

        use kumochi_shell_core::presence::geometry::peek::Visibility;
        use kumochi_shell_core::presence::stage::admission::{SiteChanged, Wait};

        use super::super::dock::{admit_panel, admit_placed_panel, panel_geometry, present, tests};
        use crate::platform::shell::{DockGeometry, Presentation};

        let (notices, told) = async_channel::unbounded();
        watch(notices);
        // Anchors ride along with placements; only the re-top below asks after one.
        let next = || loop {
            match told.try_recv() {
                Ok(NativeEvent::Anchored(_)) => {}
                other => break other,
            }
        };
        let parent = Window::top_level();
        let _marker = adopted(parent.0);
        let (bind, _) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        let proxy = made(bind.surface);
        let rest = tests::confirm_hidden(bind.surface, parent.0);
        presence::place(parent.0, rest.envelope).expect("shown test overlay");
        presence::place(proxy, rest.proxy).expect("shown test proxy");
        let Ok(NativeEvent::Display(display)) = next() else {
            panic!("expected the placement's display witness")
        };
        let placed = || {
            let Ok(NativeEvent::DockPlaced(geometry)) = next() else {
                panic!("expected confirmed placement")
            };
            geometry
        };
        let expect_peek = |visibility| {
            assert_eq!(
                placed(),
                Some(DockGeometry {
                    visibility,
                    peek_opening: (visibility == Some(Visibility::Open))
                        .then(|| NonZeroU64::new(1))
                        .flatten(),
                    ..rest
                })
            );
        };
        let peek = |peek| present(Presentation { panel: None, peek });
        expect_peek(None);
        peek(Some(Visibility::Rest));
        expect_peek(Some(Visibility::Rest));

        peek(None);
        expect_peek(None);
        assert!(!display.is_set());
        assert_eq!(
            inside(bind.surface, parent.0, Outcome::Done, || {
                peek(Some(Visibility::Rest));
                peek(Some(Visibility::Open));
                assert_eq!(next().err(), Some(TryRecvError::Empty));
            }),
            Outcome::Done
        );
        expect_peek(Some(Visibility::Open));
        assert!(!display.is_set());
        assert_eq!(next().err(), Some(TryRecvError::Empty));
        assert!(presence::shown(proxy) && presence::shown(parent.0));

        present(Presentation {
            panel: Some(7),
            peek: Some(Visibility::Open),
        });
        assert_eq!(
            panel_geometry(7),
            None,
            "a visual request is not an admitted opening"
        );
        let panel = DockGeometry {
            panel: Some(7),
            visibility: Some(Visibility::Open),
            ..rest
        };
        let now = Instant::now() + Duration::from_secs(30);
        let mut wait = Wait::new(7, now);
        let mut old = rest.panel_site();
        old.work[2] += 128;
        let stale = wait.offer(now, old, Some(old)).expect("old proof");
        assert_eq!(
            admit_placed_panel(7, rest.position, Some(stale)),
            Err(SiteChanged)
        );
        assert_eq!(panel_geometry(7), None);
        assert_eq!(next().err(), Some(TryRecvError::Empty));
        wait.rejected();
        let current = wait
            .offer(now, rest.panel_site(), Some(rest.panel_site()))
            .expect("current proof");
        assert_eq!(
            admit_placed_panel(7, rest.position, Some(current)),
            Ok(Some(panel))
        );
        assert_eq!(placed(), Some(panel));
        assert_eq!(bounds(parent.0), Some(rest.envelope));
        assert_eq!(bounds(proxy), Some(rest.proxy));
        present(Presentation {
            panel: None,
            peek: Some(Visibility::Rest),
        });
        expect_peek(Some(Visibility::Rest));
        assert_eq!(
            admit_panel(7, rest.position),
            None,
            "a stale arrival cannot reclaim placement"
        );
        assert_eq!(next().err(), Some(TryRecvError::Empty));

        let hide = Request {
            op: Op::Hide,
            ..bind
        };
        assert_eq!(outcome(hide), Outcome::Done);
        assert!(display.is_set());
        assert!(matches!(next(), Ok(NativeEvent::ScreenWoke)));
        assert_eq!(placed(), None);
        assert_eq!(
            inside(bind.surface, parent.0, Outcome::Done, || {
                peek(Some(Visibility::Open));
            }),
            Outcome::Done
        );
        assert_eq!(next().err(), Some(TryRecvError::Empty));
        tests::confirm_hidden(bind.surface, parent.0);
        assert!(matches!(next(), Ok(NativeEvent::Display(_))));
        expect_peek(None);
        assert_eq!(next().err(), Some(TryRecvError::Empty));
        assert!(!presence::shown(proxy) && !presence::shown(parent.0));
    }

    #[test]
    fn a_pass_that_placed_the_dock_anchors_the_drawing_host_at_unchanged_geometry() {
        let _turn = super::super::dock::tests::turn();
        let (notices, told) = async_channel::unbounded();
        watch(notices);
        let parent = Window::top_level();
        let _marker = adopted(parent.0);
        let (bind, _) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        let _proxy = made(bind.surface);
        super::super::dock::tests::confirm_hidden(bind.surface, parent.0);
        let _told: Vec<_> = std::iter::from_fn(|| told.try_recv().ok()).collect();
        super::super::dock::tests::placed_again(bind.surface, parent.0);
        let again: Vec<_> = std::iter::from_fn(|| told.try_recv().ok()).collect();
        assert!(
            matches!(again[..], [NativeEvent::Anchored(_)]),
            "another topmost window may have come between: {again:?}"
        );
    }

    #[test]
    fn a_refused_turn_drops_the_dock_and_its_proxy() {
        let _turn = super::super::dock::tests::turn();
        let parent = Window::top_level();
        let marker = adopted(parent.0);
        let (bind, _) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        let proxy = made(bind.surface);
        let refused = Outcome::Failed(Failure::Refused);
        assert_eq!(inside(bind.surface, parent.0, refused, || {}), refused);
        assert!(!alive(proxy), "a proxy that may take clicks goes");
        drop(marker);
    }

    #[test]
    fn waiting_for_graphics_keeps_the_tray_but_cannot_place_even_on_a_display_change() {
        use super::super::dock;

        let _turn = dock::tests::turn();
        let parent = Window::top_level();
        let _marker = adopted(parent.0);
        let (bind, retire) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        assert_eq!(
            dock::prepare_place(bind.surface, Poll::Pending),
            Poll::Pending
        );
        let proxy = dock::proxy_window().expect("hidden proxy");
        assert_eq!(dock::offer(Some(1)), Some(true), "reachable tray");
        dock::display_changed(bind.surface, parent.0);
        assert!(!presence::shown(parent.0) && !presence::shown(proxy));
        assert_eq!(
            dock::prepare_place(bind.surface, Poll::Ready(false)),
            Poll::Ready(Outcome::Failed(Failure::Os))
        );
        assert_eq!(dock::proxy_window(), Some(proxy));
        assert_eq!(dock::offer(None), Some(true));
        assert_eq!(outcome(retire), Outcome::Done);
        assert!(!alive(proxy));
    }

    #[test]
    fn a_place_or_hide_inside_a_turn_is_asked_again_after_it() {
        let _turn = super::super::dock::tests::turn();
        let parent = Window::top_level();
        let marker = adopted(parent.0);
        let (bind, _) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        let proxy = made(bind.surface);
        let hide = Request {
            op: Op::Hide,
            ..bind
        };
        let place = Request {
            op: Op::Place(Position::TopCenter),
            ..bind
        };
        let ended = inside(bind.surface, parent.0, Outcome::Done, || {
            assert_eq!(run(place, None), None, "handed back, unanswered");
            assert_eq!(run(hide, None), None, "handed back, unanswered");
        });
        assert_eq!(ended, Outcome::Done);
        assert!(alive(proxy), "the dock went back");
        assert_eq!(
            run(hide, None),
            Some(hide.answer(Outcome::Done)),
            "asked again, the next turn answers it"
        );
        drop(marker);
    }

    #[test]
    fn a_markers_end_inside_a_turn_drops_the_dock_unhidden() {
        let _turn = super::super::dock::tests::turn();
        // Shown so a hide would show, but 0x0, a tool window and never activated: nothing draws.
        // SAFETY: a system class and no parent, menu or creation data.
        let made_window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP | WS_VISIBLE | WS_DISABLED,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        };
        let parent = Window(made_window.expect("a 0x0 window"));
        let marker = adopted(parent.0);
        let (bind, _) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        let proxy = made(bind.surface);
        let ended = inside(
            bind.surface,
            parent.0,
            Outcome::Done,
            super::super::dock::forget,
        );
        assert_eq!(ended, Outcome::Done);
        assert!(!alive(proxy), "dropped as the turn ended");
        // SAFETY: a plain query of a handle this test holds.
        let visible = unsafe { IsWindowVisible(parent.0) }.as_bool();
        assert!(visible, "a window whose marker went isn't hidden");
        drop(marker);
    }

    #[test]
    fn no_marker_is_gone() {
        assert_eq!(outcome(requests().0), Outcome::Failed(Failure::Gone));
    }

    #[test]
    fn a_marker_under_a_child_window_is_refused() {
        let parent = Window::top_level();
        let child = Window::new(WS_CHILD, Some(parent.0));
        let _marker = adopted(child.0);
        assert_eq!(outcome(requests().0), Outcome::Failed(Failure::Refused));
    }

    #[test]
    fn the_panel_is_its_markers_top_level_parent_and_never_the_docks() {
        let dock = Window::top_level();
        let _dock = adopted(dock.0);
        let panel = Window::top_level();
        let child = Window::new(WS_CHILD, Some(panel.0));
        assert_eq!(super::panel(), None, "no marker");
        let marker = adopted_as(Kind::Panel, panel.0);
        assert_eq!(super::panel(), Some(panel.0));
        drop(marker);
        assert_eq!(super::panel(), None, "its marker went");
        let marker = adopted_as(Kind::Panel, child.0);
        assert_eq!(super::panel(), None, "a child window");
        drop(marker);
        let _marker = adopted_as(Kind::Panel, dock.0);
        assert_eq!(super::panel(), None, "the dock's own window");
    }

    #[test]
    fn the_panel_marker_keeps_the_parent_it_has_at_its_first_true() {
        let dock = Window::top_level();
        let _dock = adopted(dock.0);
        let panel = Window::top_level();
        let mut marker = Marker::new(Kind::Panel);
        let window = marker.window().expect("the one marker");
        move_under(window, dock.0);
        marker.set_prop(ADOPTED, Some(&JsonValue::Bool(false)));
        assert_eq!(super::panel(), None, "made under the dock, no state yet");
        move_under(window, panel.0);
        assert_eq!(super::panel(), None, "moved, still no state");
        marker.set_prop(ADOPTED, Some(&JsonValue::Bool(true)));
        assert_eq!(super::panel(), Some(panel.0), "pinned at the first state");
        move_under(window, dock.0);
        marker.set_prop(ADOPTED, Some(&JsonValue::Bool(true)));
        assert_eq!(super::panel(), None, "a later move isn't pinned again");
    }

    #[test]
    fn only_its_owner_ends_the_marker_and_frees_its_place() {
        let parent = Window::top_level();
        let marker = adopted(parent.0);
        let window = marker.window().expect("the one marker");
        let (bind, _) = requests();
        assert_eq!(outcome(bind), Outcome::Done);
        // SAFETY: a message to this thread's live window, handled before the call returns.
        unsafe { SendMessageW(window, WM_CLOSE, None, None) };
        // SAFETY: a read of a handle this test holds.
        let alive = unsafe { IsWindow(Some(window)) }.as_bool();
        assert!(alive, "a close from elsewhere");
        assert_eq!(bound(), Some(bind.surface));
        // SAFETY: this thread's live window, destroyed as its parent's end would.
        unsafe { DestroyWindow(window) }.expect("destroyed");
        assert_eq!(
            LIFE.get().map(|life| (life.window, life.bound)),
            Some((None, None)),
            "its end clears the binding and keeps its place"
        );
        assert_eq!(outcome(requests().0), Outcome::Failed(Failure::Gone));
        assert_eq!(
            Marker::new(Kind::Dock).window(),
            None,
            "its owner still holds its place"
        );
        drop(marker);
        assert!(
            Marker::new(Kind::Dock).window().is_some(),
            "freed as its owner drops"
        );
    }

    #[test]
    fn only_a_bound_markers_end_tells_the_engine_and_once() {
        let (notices, told) = async_channel::unbounded();
        watch(notices);
        let parent = Window::top_level();
        let (bind, retire) = requests();
        let marker = adopted(parent.0);
        assert_eq!(outcome(bind), Outcome::Done);
        // SAFETY: this thread's live window, destroyed as its parent's end would.
        unsafe { DestroyWindow(marker.window().expect("the one marker")) }.expect("destroyed");
        assert!(
            matches!(
                told.try_recv(),
                Ok(NativeEvent::Destroyed(surface)) if surface == bind.surface
            ),
            "the bound surface's end is told"
        );
        assert_eq!(told.try_recv().err(), Some(TryRecvError::Empty), "once");
        drop(marker);
        let marker = adopted(parent.0);
        assert_eq!(outcome(bind), Outcome::Done);
        assert_eq!(outcome(retire), Outcome::Done);
        // SAFETY: as above.
        unsafe { DestroyWindow(marker.window().expect("the one marker")) }.expect("destroyed");
        drop(marker);
        assert_eq!(
            told.try_recv().err(),
            Some(TryRecvError::Empty),
            "a retired binding's end tells nothing"
        );
    }
}
