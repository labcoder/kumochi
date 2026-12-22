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
    /// The UI thread's subscription, from `start` to `stop`.
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

struct Watch {
    settings: UISettings,
    effects: i64,
    /// The system's colours, which a contrast theme replaces as it comes and goes.
    colors: Option<i64>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        // A handler Windows keeps only sends into a channel that the retired shell ignores.
        drop(
            self.settings
                .RemoveAdvancedEffectsEnabledChanged(self.effects),
        );
        if let Some(colors) = self.colors {
            drop(self.settings.RemoveColorValuesChanged(colors));
        }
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

/// Tells `natives` the richest backdrop the system can draw, now and at each change. It subscribes before the
/// first read, so no change can fall between the two. Runs on the UI thread, which can't log, so
/// a failure goes back to the caller.
pub(super) fn start(natives: Sender<NativeEvent>) -> Result<(), Unwatched> {
    if os_build() < FIRST_BUILD {
        return Ok(());
    }
    let settings = UISettings::new().map_err(|_| Unwatched::Read)?;
    let gate = Arc::new(Mutex::new(natives));
    let heard = Arc::clone(&gate);
    let handler = TypedEventHandler::new(
        move |changed: Ref<'_, UISettings>, _: Ref<'_, IInspectable>| {
            if let (Some(settings), Ok(natives)) = (changed.as_ref(), heard.lock()) {
                tell(&natives, settings);
            }
            Ok(())
        },
    );
    let mut watch = Watch {
        effects: settings
            .AdvancedEffectsEnabledChanged(&handler)
            .map_err(|_| Unwatched::Follow)?,
        colors: None,
        settings,
    };
    watch.colors = Some(
        watch
            .settings
            .ColorValuesChanged(&handler)
            .map_err(|_| Unwatched::Follow)?,
    );
    // A change being told holds the gate, and its read is at least as new as this one would be.
    if let Ok(natives) = gate.try_lock() {
        tell(&natives, &watch.settings);
    }
    WATCH.with(|held| *held.borrow_mut() = Some(watch));
    Ok(())
}

/// Ends the subscription.
pub(super) fn stop() {
    WATCH.with(|watch| drop(watch.borrow_mut().take()));
}

/// One read and its send, under the gate, so the shell hears the reads in the order they were made.
fn tell(natives: &Sender<NativeEvent>, settings: &UISettings) {
    let drawable = drawable(settings.AdvancedEffectsEnabled().ok(), contrast());
    // The channel is unbounded; it is closed only once the shell has gone.
    drop(natives.try_send(NativeEvent::Drawable(drawable)));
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
mod tests {
    use super::{Backdrop, contrast, drawable};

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
