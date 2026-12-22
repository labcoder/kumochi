//! The richest backdrop the system can draw behind the dock: Blurred on Windows 11 or later with
//! transparency effects on and no contrast theme. The shell starts at Solid and learns otherwise
//! only from this watch, so any failure here leaves the dock Solid.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use async_channel::Sender;
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::UISettings;
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{IInspectable, Ref};

use crate::platform::shell::NativeEvent;
use crate::ui::theme::Backdrop;

/// The first build whose windows have a host backdrop brush, the floor `NativeShell` keeps
/// privately for its per-view backdrop.
const FIRST_BUILD: u32 = 22_000;

thread_local! {
    /// The settings last read, from `start` to `stop`. Only the UI thread reads the contrast one.
    static KNOWN: RefCell<Option<Arc<Mutex<Known>>>> = const { RefCell::new(None) };
    /// The UI thread's subscription, from `start` to `stop`.
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

/// The two settings that decide the backdrop, each none until it is read or when it can't be. The
/// lock around it is held for one read and its send, so the shell hears changes in order.
struct Known {
    natives: Sender<NativeEvent>,
    effects: Option<bool>,
    contrast: Option<bool>,
}

impl Known {
    fn tell(&self) {
        let drawable = drawable(self.effects, self.contrast);
        // The channel is unbounded; it is closed only once the shell has gone.
        drop(self.natives.try_send(NativeEvent::Drawable(drawable)));
    }
}

struct Watch {
    settings: UISettings,
    effects: i64,
}

impl Drop for Watch {
    fn drop(&mut self) {
        // A handler Windows keeps only sends into a channel that the retired shell ignores.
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

/// Tells `natives` the richest backdrop the system can draw, now and at each change. It subscribes
/// before the first read, so no change can fall between the two, and nothing after the
/// subscription can fail. A contrast theme's changes come from the dock's window, through
/// [`contrast_changed`]. Runs on the UI thread, which can't log, so a failure goes back to the
/// caller.
pub(super) fn start(natives: Sender<NativeEvent>) -> Result<(), Unwatched> {
    if os_build() < FIRST_BUILD {
        return Ok(());
    }
    let settings = UISettings::new().map_err(|_| Unwatched::Read)?;
    let known = Arc::new(Mutex::new(Known {
        natives,
        effects: None,
        contrast: contrast(),
    }));
    let heard = Arc::clone(&known);
    let handler = TypedEventHandler::new(
        move |changed: Ref<'_, UISettings>, _: Ref<'_, IInspectable>| {
            if let (Some(settings), Ok(mut known)) = (changed.as_ref(), heard.lock()) {
                known.effects = settings.AdvancedEffectsEnabled().ok();
                known.tell();
            }
            Ok(())
        },
    );
    let effects = settings
        .AdvancedEffectsEnabledChanged(&handler)
        .map_err(|_| Unwatched::Follow)?;
    // A change being told holds the lock, and its read is at least as new as this one would be.
    if let Ok(mut known) = known.try_lock() {
        known.effects = settings.AdvancedEffectsEnabled().ok();
        known.tell();
    }
    KNOWN.set(Some(known));
    WATCH.set(Some(Watch { settings, effects }));
    Ok(())
}

/// Reads the contrast setting again, for the dock's window once it hears it may have changed.
pub(super) fn contrast_changed() {
    let read = contrast();
    KNOWN.with_borrow(|known| {
        if let Some(mut known) = known.as_ref().and_then(|known| known.lock().ok()) {
            known.contrast = read;
            known.tell();
        }
    });
}

/// Ends the subscription.
pub(super) fn stop() {
    KNOWN.take();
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
    use std::sync::{Arc, Mutex};

    use async_channel::Receiver;

    use super::{Backdrop, KNOWN, Known, NativeEvent, contrast, drawable};

    /// A watch with transparency on that last read a contrast theme, and what it tells.
    pub(in crate::platform::windows) fn under_contrast() -> Receiver<NativeEvent> {
        let (natives, told) = async_channel::unbounded();
        KNOWN.set(Some(Arc::new(Mutex::new(Known {
            natives,
            effects: Some(true),
            contrast: Some(true),
        }))));
        told
    }

    /// What a watch from [`under_contrast`] tells once it reads this system's contrast setting.
    pub(in crate::platform::windows) fn reread() -> Backdrop {
        drawable(Some(true), contrast())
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

    /// Mutation: decide from the transparency setting alone.
    #[test]
    fn a_contrast_theme_coming_and_going_takes_and_returns_the_blur() {
        let (natives, told) = async_channel::unbounded();
        let mut known = Known {
            natives,
            effects: Some(true),
            contrast: None,
        };
        for (contrast, expected) in [
            (None, Backdrop::Solid),
            (Some(false), Backdrop::Blurred),
            (Some(true), Backdrop::Solid),
            (Some(false), Backdrop::Blurred),
        ] {
            known.contrast = contrast;
            known.tell();
            assert!(
                matches!(told.try_recv(), Ok(NativeEvent::Drawable(most)) if most == expected),
                "{contrast:?}"
            );
        }
    }

    #[test]
    fn this_windows_says_whether_a_contrast_theme_is_on() {
        assert!(contrast().is_some());
    }
}
