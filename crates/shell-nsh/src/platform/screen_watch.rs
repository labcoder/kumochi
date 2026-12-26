//! The UI thread's answer to the pump's screen-watch ask, whatever the system's sources are.

use async_channel::Sender;
use kumochi_shell_core::platform::screen_watch::{Sources, Unstarted};

use crate::platform::shell::{NativeEvent, WatchAsk};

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
}
