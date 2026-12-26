//! The UI thread owns the native sources; only a sticky change bit crosses to the pump.

use std::cell::RefCell;
use std::sync::Arc;

use async_channel::Sender;
use kumochi_protocol::geometry::monitor::Monitor;
use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, PhysicalRect, ReleasePointer};
use kumochi_shell_core::platform::presence;
use kumochi_shell_core::platform::screen_watch::{Changed, MouseTriggers, ScreenSources};
use windows::Win32::UI::WindowsAndMessaging::{WM_DISPLAYCHANGE, WM_DPICHANGED, WM_NCDESTROY};

use super::binding;
use crate::platform::screen_watch::answer;
use crate::platform::shell::{NativeEvent, WatchAsk};

#[derive(Default)]
pub(super) struct Display(RefCell<Option<Changed>>);

impl Display {
    pub(super) fn ensure_placed(&self) {
        if self.0.borrow().is_none() {
            self.placed();
        }
    }

    pub(super) fn placed(&self) {
        let next = Changed::default();
        if let Some(old) = self.0.replace(Some(next.clone())) {
            old.set();
        }
        binding::tell(NativeEvent::Display(next));
    }

    pub(super) fn message(&self, message: u32) {
        match message {
            WM_DISPLAYCHANGE | WM_DPICHANGED if self.0.borrow().is_some() => self.placed(),
            WM_NCDESTROY => self.end(),
            _ => {}
        }
    }

    pub(super) fn end(&self) {
        if let Some(old) = self.0.take() {
            old.set();
            binding::tell(NativeEvent::ScreenWoke);
        }
    }
}

thread_local! {
    static SOURCES: RefCell<Option<ScreenSources>> = const { RefCell::new(None) };
}

pub(super) fn prepare(route: &Sender<NativeEvent>) {
    SOURCES.with_borrow_mut(|sources| {
        sources.get_or_insert_with(|| {
            let route = route.clone();
            ScreenSources::with_triggers(
                Arc::new(move || {
                    route.try_send(NativeEvent::ScreenWoke).ok();
                }),
                MouseTriggers::KeepShownMarksOnClick,
            )
        });
    });
}

pub(super) fn run(ask: WatchAsk, route: &Sender<NativeEvent>) {
    SOURCES.with_borrow_mut(|sources| answer(ask, sources.as_mut(), route));
}

pub(super) fn shutdown() {
    SOURCES.with_borrow_mut(Option::take);
}

impl crate::platform::Watch for super::Windows {
    type Summary = super::fullscreen::Summary;
    type Unwatched = super::backdrop::Unwatched;

    fn screen_prepare(route: &Sender<NativeEvent>) {
        prepare(route);
    }

    fn screen_run(ask: WatchAsk, route: &Sender<NativeEvent>) {
        run(ask, route);
    }

    fn screen_shutdown() {
        shutdown();
    }

    fn fullscreen_start(_route: &Sender<NativeEvent>) {
        super::fullscreen::start();
    }

    fn fullscreen_stop() -> Option<super::fullscreen::Summary> {
        super::fullscreen::stop()
    }

    fn backdrop_start(route: Sender<NativeEvent>) -> Result<(), super::backdrop::Unwatched> {
        super::backdrop::start(route)
    }

    fn backdrop_stop() {
        super::backdrop::stop();
    }

    const INPUT_COUNTER: Option<fn() -> i64> = Some(presence::performance_counter);
    const RELEASE_COUNTER: Option<fn() -> i64> = Self::INPUT_COUNTER;

    const MONITORS: Option<fn() -> Option<Vec<Monitor>>> = Some(presence::monitors);

    fn cursor() -> Option<PhysicalPoint> {
        presence::cursor_position().ok().map(PhysicalPoint)
    }

    fn pointed() -> Option<(ReleasePointer, Option<DisplayId>)> {
        presence::pointed().map(|(at, name)| (ReleasePointer(PhysicalPoint(at)), name))
    }

    fn primary_display() -> Option<(PhysicalRect, f32)> {
        let (size, scale) = presence::primary_monitor().ok()?;
        Some((
            PhysicalRect {
                origin: [0, 0],
                size,
            },
            scale,
        ))
    }

    fn display_at(point: PhysicalPoint) -> Option<(PhysicalRect, f32)> {
        let (origin, size, scale) = presence::monitor_at(point.0).ok()?;
        Some((PhysicalRect { origin, size }, scale))
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Controls::{WM_MOUSEHOVER, WM_MOUSELEAVE};
    use windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE;

    use super::*;

    /// A typed press reads both together. Mutation: leave `pointed` at its default, which names none.
    #[test]
    #[ignore = "reads the real pointer, so needs an unlocked desktop: cargo test -p kumochi-shell-nsh -- --ignored a_typed_press_names_the_monitor_under_the_pointer"]
    fn a_typed_press_names_the_monitor_under_the_pointer() {
        let pointed = <crate::platform::windows::Windows as crate::platform::Watch>::pointed();
        assert!(matches!(pointed, Some((_, Some(_)))), "{pointed:?}");
    }

    #[test]
    fn hover_keeps_the_same_display_but_display_changes_invalidate_it_immediately() {
        let display = Display::default();
        display.placed();
        for message in [WM_DISPLAYCHANGE, WM_DPICHANGED, WM_NCDESTROY] {
            let current = display.0.borrow().clone().expect("current display");
            for hover in [WM_MOUSEMOVE, WM_MOUSEHOVER, WM_MOUSELEAVE] {
                display.message(hover);
                assert!(!current.is_set());
            }
            display.message(message);
            assert!(current.is_set());
        }
        assert!(display.0.borrow().is_none());
    }
}
