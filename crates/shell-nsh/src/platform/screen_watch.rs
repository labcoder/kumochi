//! The UI thread's screen sources and its answer to the pump's screen-watch ask, whatever the
//! system's sources are. Only a sticky change bit crosses to the pump.

use std::cell::RefCell;
use std::sync::Arc;

use async_channel::Sender;
use kumochi_shell_core::platform::screen_watch::{
    MouseTriggers, ScreenSources, Sources, Unstarted,
};

use crate::platform::shell::{NativeEvent, WatchAsk};

thread_local! {
    /// The UI thread's sources, from `prepare` to `shutdown`.
    static SOURCES: RefCell<Option<ScreenSources>> = const { RefCell::new(None) };
}

/// Makes the system's sources, once: each wakes the pump through `route`, and a mouse press
/// keeps shown marks up.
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

/// Carries out the pump's `ask` on the sources, if they are made.
pub(super) fn run(ask: WatchAsk, route: &Sender<NativeEvent>) {
    SOURCES.with_borrow_mut(|sources| answer(ask, sources.as_mut(), route));
}

/// Drops the sources, which stops them.
pub(super) fn shutdown() {
    SOURCES.with_borrow_mut(Option::take);
}

/// Starts or stops `sources` as `ask` says and acknowledges a start on `route`. A watch whose
/// bit is already set, or with no sources yet, isn't started; one whose acknowledgement can't
/// be sent is stopped again.
pub(super) fn answer(
    ask: WatchAsk,
    mut sources: Option<&mut impl Sources>,
    route: &Sender<NativeEvent>,
) {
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

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::LeaseGeneration;
    use kumochi_shell_core::input::TalkHeld;
    use kumochi_shell_core::platform::screen_watch::Changed;

    use super::*;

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

    /// The Mac's real sources, on a thread whose tap hears nothing, as a test's: the lease asked
    /// for is refused for now, and nothing listens, wakes or answers a stop. Mutation: start
    /// without asking the tap.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_mac_s_sources_refuse_a_lease_while_no_tap_hears() {
        let (route, events) = async_channel::unbounded();
        prepare(&route);
        let changed = Changed::default();
        let start = WatchAsk::Start {
            lease: LeaseGeneration(7),
            changed: changed.clone(),
            held: TalkHeld::default(),
        };
        run(start, &route);
        assert!(matches!(
            events.try_recv(),
            Ok(NativeEvent::WatchStarted {
                lease: LeaseGeneration(7),
                started: Err(Unstarted::NotNow),
            })
        ));
        run(WatchAsk::Stop, &route);
        shutdown();
        assert!(events.try_recv().is_err(), "no wake and no second answer");
        assert!(!changed.is_set());
    }
}
