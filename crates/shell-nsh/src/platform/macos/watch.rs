//! The Mac's cursor, primary display, input counter and backdrop, read through shell-core's Quartz
//! and `AppKit` adapter: `NativeShell`'s displays are reactive points on the UI thread, with no
//! pointer read or Reduce Transparency, and the hold needs the screen worker's physical pixels from
//! any thread. The app in front is reported through the workspace's own notice, and full screen on the
//! primary display through a marker window's Space. The screen watch's sources are the UI thread's
//! (`platform/screen_watch.rs`).

use std::cell::RefCell;
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, PhysicalRect, ReleasePointer};
use kumochi_shell_core::platform::foreground;
use kumochi_shell_core::platform::macos::desktop::{self, TransparencyWatch};
use kumochi_shell_core::platform::macos::full_screen::FullScreenWatch;
use kumochi_shell_core::platform::macos::keys::input_stamp;
use nsh_platform_macos::objc2::MainThreadMarker;
use nsh_platform_macos::objc2::runtime::AnyClass;

use super::Mac;
use crate::platform::Watch;
use crate::platform::dormant::Unwatched;
use crate::platform::screen_watch;
use crate::platform::shell::{NativeEvent, WatchAsk};
use crate::ui::theme::Backdrop;

thread_local! {
    /// The UI thread's Reduce Transparency watch, from `backdrop_start` to `backdrop_stop`.
    static BACKDROP: RefCell<Option<TransparencyWatch>> = const { RefCell::new(None) };
    /// The UI thread's full-screen watch, from `fullscreen_start` to `backdrop_stop`.
    static FULL_SCREEN: RefCell<Option<FullScreenWatch>> = const { RefCell::new(None) };
}

impl Watch for Mac {
    type Summary = ();
    type Unwatched = Unwatched;

    fn screen_prepare(route: &Sender<NativeEvent>) {
        screen_watch::prepare(route);
    }

    fn screen_run(ask: WatchAsk, route: &Sender<NativeEvent>) {
        screen_watch::run(ask, route);
    }

    fn screen_shutdown() {
        screen_watch::shutdown();
    }

    const FRONT_WINDOW: Option<fn() -> Option<u32>> =
        Some(kumochi_shell_core::platform::macos::front_window);

    /// Reports the app in front, and whether the primary display shows one full screen.
    fn fullscreen_start(route: &Sender<NativeEvent>) {
        if let Some(mtm) = MainThreadMarker::new() {
            let route = route.clone();
            let watch = FullScreenWatch::new(
                move |primary| {
                    // The channel is unbounded; it is closed only once the shell has gone.
                    drop(route.try_send(NativeEvent::Fullscreen(primary)));
                },
                mtm,
            );
            FULL_SCREEN.with_borrow_mut(|full_screen| *full_screen = Some(watch));
        }
        let route = route.clone();
        let started = foreground::start(move |process| {
            // The channel is unbounded; it is closed only once the shell has gone.
            drop(route.try_send(NativeEvent::Front(process, Instant::now())));
        });
        if let Err(error) = started {
            crate::platform::note_failure(move || tracing::warn!(%error, "app switches"));
        }
    }

    fn fullscreen_stop() -> Option<()> {
        None
    }

    /// Solid while Reduce Transparency is on, now and at each change; otherwise Glass where `AppKit`
    /// has `NSGlassEffectView` (macOS 26 and later), Blurred before it.
    fn backdrop_start(route: Sender<NativeEvent>) -> Result<(), Unwatched> {
        let mtm = MainThreadMarker::new().ok_or(Unwatched)?;
        let richest = if AnyClass::get(c"NSGlassEffectView").is_some() {
            Backdrop::Glass
        } else {
            Backdrop::Blurred
        };
        let watch = TransparencyWatch::new(
            move |reduced| {
                let drawable = if reduced { Backdrop::Solid } else { richest };
                // The channel is unbounded; it is closed only once the shell has gone.
                drop(route.try_send(NativeEvent::Drawable(drawable)));
            },
            mtm,
        );
        BACKDROP.with_borrow_mut(|backdrop| *backdrop = Some(watch));
        Ok(())
    }

    /// Quit always runs this one, so the app in front and full screen stop being reported here
    /// too: `fullscreen_stop` is skipped when the binding doesn't retire in time.
    fn backdrop_stop() {
        BACKDROP.with_borrow_mut(Option::take);
        FULL_SCREEN.with_borrow_mut(Option::take);
        foreground::stop();
    }

    const INPUT_COUNTER: Option<fn() -> i64> = Some(input_counter);
    const RELEASE_COUNTER: Option<fn() -> i64> = Self::INPUT_COUNTER;

    fn cursor() -> Option<PhysicalPoint> {
        desktop::cursor()
    }

    fn primary_display() -> Option<(PhysicalRect, f32)> {
        let (bounds, scale) = desktop::primary_display()?;
        Some((bounds, f32::from(u16::try_from(scale).ok()?)))
    }

    fn pointed() -> Option<(ReleasePointer, Option<DisplayId>)> {
        desktop::pointed().map(|(point, display)| (ReleasePointer(point), display))
    }
}

/// The brain's Mac clock, `CLOCK_MONOTONIC_RAW` nanoseconds, which a hold's edges are stamped on.
fn input_counter() -> i64 {
    i64::try_from(input_stamp()).unwrap_or_default()
}
