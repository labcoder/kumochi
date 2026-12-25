//! The UI thread owns the native sources; only a sticky change bit crosses to the pump.

use std::cell::RefCell;
use std::sync::Arc;

use async_channel::Sender;
use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, PhysicalRect, ReleasePointer};
use kumochi_shell_core::platform::presence;
use kumochi_shell_core::platform::screen_watch::{
    Changed, MouseTriggers, ScreenSources, Sources, Unstarted,
};
use windows::Win32::UI::WindowsAndMessaging::{WM_DISPLAYCHANGE, WM_DPICHANGED, WM_NCDESTROY};

use super::binding;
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

fn answer(ask: WatchAsk, mut sources: Option<&mut impl Sources>, route: &Sender<NativeEvent>) {
    let reply = match ask {
        WatchAsk::Start {
            lease,
            held,
            changed,
        } => {
            let started = if changed.is_set() {
                Err(Unstarted::NotNow)
            } else {
                sources
                    .as_deref_mut()
                    .map_or(Err(Unstarted::NotNow), |s| s.start(changed, held))
            };
            Some(NativeEvent::WatchStarted { lease, started })
        }
        WatchAsk::Stop => None,
    };
    if reply.is_none_or(|event| route.try_send(event).is_err())
        && let Some(sources) = sources
    {
        sources.stop();
    }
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
    use std::time::{Duration, Instant};

    use kumochi_protocol::message::LeaseGeneration;
    use kumochi_shell_core::input::TalkHeld;
    use windows::Win32::UI::Controls::{WM_MOUSEHOVER, WM_MOUSELEAVE};
    use windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE;

    use super::*;

    /// The read runs on the UI thread as the keys come up, so it must stay under 1 ms. Mutation:
    /// leave `pointed` at its default, which names none.
    #[test]
    #[ignore = "reads the real pointer, so needs an unlocked, quiet desktop: cargo test -p kumochi-shell-nsh -- --ignored --nocapture a_release_names_its_monitor_within_a_millisecond"]
    fn a_release_names_its_monitor_within_a_millisecond() {
        let mut took: Vec<_> = (0..1000)
            .map(|_| {
                // Apart, as releases are: back to back, each read finds the last one's caches.
                std::thread::sleep(Duration::from_millis(10));
                let start = Instant::now();
                let pointed =
                    <crate::platform::windows::Windows as crate::platform::Watch>::pointed();
                let took = start.elapsed();
                assert!(matches!(pointed, Some((_, Some(_)))), "{pointed:?}");
                took
            })
            .collect();
        took.sort_unstable();
        println!("median {:?}, slowest {:?}", took[500], took[999]);
        assert!(took[999] < Duration::from_millis(1));
    }

    #[test]
    fn the_ui_acknowledges_the_synchronous_source_result_and_stops_if_the_pump_is_gone() {
        struct Source {
            grant: Result<(), Unstarted>,
            listening: bool,
        }
        impl Sources for Source {
            fn start(&mut self, _: Changed, _: TalkHeld) -> Result<(), Unstarted> {
                self.listening = self.grant.is_ok();
                self.grant
            }
            fn stop(&mut self) {
                self.listening = false;
            }
        }
        let (route, events) = async_channel::unbounded();
        let lease = LeaseGeneration(7);
        for (grant, cancelled, expected) in [
            (Err(Unstarted::NotNow), false, Err(Unstarted::NotNow)),
            (Err(Unstarted::Gone), false, Err(Unstarted::Gone)),
            (Ok(()), false, Ok(())),
            (Ok(()), true, Err(Unstarted::NotNow)),
        ] {
            let mut source = Source {
                grant,
                listening: false,
            };
            let changed = Changed::default();
            if cancelled {
                changed.set();
            }
            let start = WatchAsk::Start {
                lease,
                changed,
                held: TalkHeld::default(),
            };
            answer(start, Some(&mut source), &route);
            let NativeEvent::WatchStarted {
                lease: ack,
                started,
            } = events.try_recv().expect("ack")
            else {
                panic!("expected the start result")
            };
            assert_eq!(
                (ack, started, source.listening),
                (lease, expected, expected.is_ok())
            );
            answer(WatchAsk::Stop, Some(&mut source), &route);
            assert!(!source.listening);
        }
        let unprepared = WatchAsk::Start {
            lease,
            changed: Changed::default(),
            held: TalkHeld::default(),
        };
        answer(unprepared, None::<&mut Source>, &route);
        assert!(matches!(
            events.try_recv(),
            Ok(NativeEvent::WatchStarted {
                started: Err(Unstarted::NotNow),
                ..
            })
        ));
        drop(events);
        let mut source = Source {
            grant: Ok(()),
            listening: false,
        };
        let start = WatchAsk::Start {
            lease,
            changed: Changed::default(),
            held: TalkHeld::default(),
        };
        answer(start, Some(&mut source), &route);
        assert!(!source.listening);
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
