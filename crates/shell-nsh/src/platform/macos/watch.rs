//! The Mac's cursor, primary display, input counter and backdrop, read through shell-core's Quartz
//! and `AppKit` adapter: `NativeShell`'s displays are reactive points on the UI thread, with no
//! pointer read or Reduce Transparency, and the hold needs the screen worker's physical pixels from
//! any thread. Nothing on the screen is watched yet, so the pump fails the screen watch.

use std::cell::RefCell;

use async_channel::Sender;
use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect};
use kumochi_shell_core::platform::macos::desktop::{self, TransparencyWatch};
use kumochi_shell_core::platform::macos::keys::input_stamp;
use nsh_platform_macos::objc2::MainThreadMarker;

use super::Mac;
use crate::platform::Watch;
use crate::platform::dormant::Unwatched;
use crate::platform::shell::{NativeEvent, WatchAsk};
use crate::ui::theme::Backdrop;

// shortcut: the Mac's blur under the peek and panel hasn't been seen on a desk build, so the dock
// stays Solid and Settings hides its Backdrop row; set true once a signed-bundle visual check shows
// Blurred over a busy desktop and Reduce Transparency toggled live.
/// Whether the Mac offers Blurred where Reduce Transparency is off.
const BLUR_SEEN: bool = false;

thread_local! {
    /// The UI thread's Reduce Transparency watch, from `backdrop_start` to `backdrop_stop`.
    static BACKDROP: RefCell<Option<TransparencyWatch>> = const { RefCell::new(None) };
}

impl Watch for Mac {
    type Summary = ();
    type Unwatched = Unwatched;

    fn screen_prepare(_route: &Sender<NativeEvent>) {}

    fn screen_run(ask: WatchAsk, route: &Sender<NativeEvent>) {
        if let WatchAsk::Start { lease, .. } = ask {
            drop(route.try_send(NativeEvent::WatchStarted {
                lease,
                started: false,
            }));
        }
    }

    fn screen_shutdown() {}

    fn fullscreen_start() {}

    fn fullscreen_stop() -> Option<()> {
        None
    }

    /// Blurred unless Reduce Transparency is on, now and at each change, once [`BLUR_SEEN`].
    fn backdrop_start(route: Sender<NativeEvent>) -> Result<(), Unwatched> {
        let mtm = MainThreadMarker::new().ok_or(Unwatched)?;
        let watch = TransparencyWatch::new(
            move |reduced| {
                let drawable = if BLUR_SEEN && !reduced {
                    Backdrop::Blurred
                } else {
                    Backdrop::Solid
                };
                // The channel is unbounded; it is closed only once the shell has gone.
                drop(route.try_send(NativeEvent::Drawable(drawable)));
            },
            mtm,
        );
        BACKDROP.with_borrow_mut(|backdrop| *backdrop = Some(watch));
        Ok(())
    }

    fn backdrop_stop() {
        BACKDROP.with_borrow_mut(Option::take);
    }

    const INPUT_COUNTER: Option<fn() -> i64> = Some(input_counter);

    fn cursor() -> Option<PhysicalPoint> {
        desktop::cursor()
    }

    fn primary_display() -> Option<(PhysicalRect, f32)> {
        let (bounds, scale) = desktop::primary_display()?;
        Some((bounds, f32::from(u16::try_from(scale).ok()?)))
    }
}

/// The brain's Mac clock, `CLOCK_MONOTONIC_RAW` nanoseconds, which a hold's edges are stamped on.
fn input_counter() -> i64 {
    i64::try_from(input_stamp()).unwrap_or_default()
}
