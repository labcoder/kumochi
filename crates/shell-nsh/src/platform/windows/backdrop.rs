//! The richest backdrop the system can draw behind the dock: Blurred on Windows 11 or later with
//! transparency effects on and no contrast theme. The shell starts at Solid and learns otherwise
//! only from this watch, so any failure here leaves the dock Solid. Only the UI thread reads the
//! settings and tells the shell: whatever hears of a change posts [`CHANGED`] to the dock's window.

use std::cell::RefCell;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use async_channel::Sender;
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::UISettings;
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    WM_APP,
};
use windows::core::{IInspectable, Ref};

use crate::platform::shell::NativeEvent;
use crate::ui::theme::Backdrop;

/// The first build whose windows have a host backdrop brush, the floor `NativeShell` keeps
/// privately for its per-view backdrop.
const FIRST_BUILD: u32 = 22_000;

/// Tells the dock's window to read the settings again. `NativeShell`'s own messages start
/// at `WM_APP + 1`.
pub(super) const CHANGED: u32 = WM_APP + 0x400;

/// The dock's window from its bind to its end, for a change heard on a thread of Windows' own.
static DOCK: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(ptr::null_mut());

thread_local! {
    /// The UI thread's subscription, from `start` to `stop`.
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

struct Watch {
    natives: Sender<NativeEvent>,
    settings: UISettings,
    effects: i64,
    /// A change whose post was refused, for the dock's next message to pick up.
    missed: Arc<AtomicBool>,
}

impl Watch {
    fn new(natives: Sender<NativeEvent>) -> Result<Self, Unwatched> {
        let settings = UISettings::new().map_err(|_| Unwatched::Read)?;
        let missed = Arc::new(AtomicBool::new(false));
        let refused = Arc::clone(&missed);
        let handler =
            TypedEventHandler::new(move |_: Ref<'_, UISettings>, _: Ref<'_, IInspectable>| {
                // Before the bind there is no window to tell, and the bind reads the settings again.
                let dock = DOCK.load(Ordering::Acquire);
                if !dock.is_null() {
                    post(HWND(dock), &refused);
                }
                Ok(())
            });
        let effects = settings
            .AdvancedEffectsEnabledChanged(&handler)
            .map_err(|_| Unwatched::Follow)?;
        Ok(Self {
            natives,
            settings,
            effects,
            missed,
        })
    }

    fn tell(&self) {
        let drawable = drawable(self.settings.AdvancedEffectsEnabled().ok(), contrast());
        // The channel is unbounded; it is closed only once the shell has gone.
        drop(self.natives.try_send(NativeEvent::Drawable(drawable)));
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // A handler Windows keeps only posts to a window that no longer reads.
        drop(
            self.settings
                .RemoveAdvancedEffectsEnabledChanged(self.effects),
        );
    }
}

/// Why a system that has the brush isn't watched; the dock stays Solid.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Unwatched {
    #[error("can't read the transparency setting; the dock stays Solid")]
    Read,
    #[error("can't follow the transparency setting; the dock stays Solid")]
    Follow,
}

/// Tells `natives` the richest backdrop the system can draw, now, at the dock's bind and at each
/// change after it. Runs on the UI thread, which can't log, so a failure goes back to the caller.
pub(super) fn start(natives: Sender<NativeEvent>) -> Result<(), Unwatched> {
    if os_build() < FIRST_BUILD {
        return Ok(());
    }
    WATCH.set(Some(Watch::new(natives)?));
    changed();
    Ok(())
}

/// The dock's window is bound, so it hears changes from here on.
pub(super) fn follow(dock: HWND) {
    DOCK.store(dock.0, Ordering::Release);
    changed();
}

/// Has the dock's window read the settings in a turn of its own. Any thread may call this, and it
/// waits for nothing. Windows refuses the post to a queue that is already full, so `missed` keeps
/// it.
fn post(dock: HWND, missed: &AtomicBool) {
    // SAFETY: posts a message with no pointer; a window that has gone refuses it.
    if unsafe { PostMessageW(Some(dock), CHANGED, WPARAM(0), LPARAM(0)) }.is_err() {
        missed.store(true, Ordering::Release);
    }
}

/// The dock's window heard that a setting may have changed.
pub(super) fn heard(dock: HWND) {
    WATCH.with_borrow(|watch| {
        if let Some(watch) = watch {
            post(dock, &watch.missed);
        }
    });
}

/// Whether a refused change still waits to be read; asking takes it.
pub(super) fn missed() -> bool {
    WATCH.with_borrow(|watch| {
        watch
            .as_ref()
            .is_some_and(|watch| watch.missed.swap(false, Ordering::Acquire))
    })
}

/// Reads both settings and tells the shell, on the UI thread.
pub(super) fn changed() {
    WATCH.with_borrow(|watch| {
        if let Some(watch) = watch {
            watch.tell();
        }
    });
}

/// `dock` has gone, so a change heard from here on isn't posted to it. One that had already read
/// the handle still may be, to no window or to a later one with the same handle.
pub(super) fn forget(dock: HWND) {
    // Another window bound since keeps its place.
    DOCK.compare_exchange(dock.0, ptr::null_mut(), Ordering::AcqRel, Ordering::Relaxed)
        .ok();
}

/// Ends the subscription.
pub(super) fn stop() {
    drop(WATCH.take());
}

/// What the dock may show, from the transparency setting and whether a contrast theme is on; a
/// setting that can't be read is none, and leaves it Solid.
fn drawable(effects: Option<bool>, contrast: Option<bool>) -> Backdrop {
    if effects == Some(true) && contrast == Some(false) {
        Backdrop::Blurred
    } else {
        Backdrop::Solid
    }
}

/// Whether a contrast theme is on; none when it can't be read.
fn contrast() -> Option<bool> {
    let size = u32::try_from(size_of::<HIGHCONTRASTW>()).expect("the structure's size fits");
    let mut read = HIGHCONTRASTW {
        cbSize: size,
        ..HIGHCONTRASTW::default()
    };
    // SAFETY: `read` is a live, writable structure of the size passed, as this action requires.
    let known = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            size,
            Some((&raw mut read).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    known.ok()?;
    Some(read.dwFlags.contains(HCF_HIGHCONTRASTON))
}

fn os_build() -> u32 {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: u32::try_from(size_of::<OSVERSIONINFOW>())
            .expect("the version structure's size fits"),
        ..OSVERSIONINFOW::default()
    };
    // SAFETY: `info` is a live, writable structure whose size field is set, as the call requires.
    let status = unsafe { RtlGetVersion(&raw mut info) };
    if status.is_ok() {
        info.dwBuildNumber
    } else {
        0
    }
}

impl crate::platform::Log for Unwatched {
    fn log(self) {
        tracing::warn!("{self}");
    }
}

#[cfg(test)]
pub(super) mod tests {
    use async_channel::Receiver;

    use super::{Backdrop, NativeEvent, WATCH, Watch, contrast, drawable};

    /// This thread's watch, whatever the Windows build, and what it tells.
    pub(in crate::platform::windows) fn watched() -> Receiver<NativeEvent> {
        let (natives, told) = async_channel::unbounded();
        WATCH.set(Some(
            Watch::new(natives).expect("this Windows has the settings"),
        ));
        told
    }

    /// Mutations: ignore the contrast theme; read an unknown setting as no contrast theme.
    #[test]
    fn the_dock_is_solid_under_a_contrast_theme_or_an_unread_setting() {
        assert_eq!(drawable(Some(true), Some(false)), Backdrop::Blurred);
        for (effects, contrast) in [
            (Some(true), Some(true)),
            (Some(false), Some(false)),
            (None, Some(false)),
            (Some(true), None),
        ] {
            assert_eq!(
                drawable(effects, contrast),
                Backdrop::Solid,
                "{effects:?}, {contrast:?}"
            );
        }
    }

    #[test]
    fn this_windows_says_whether_a_contrast_theme_is_on() {
        assert!(contrast().is_some());
    }
}
