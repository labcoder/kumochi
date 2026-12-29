use std::io::ErrorKind;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use async_channel::{TryRecvError, bounded};
use kumochi_protocol::message::{AudioSession, ControlToBrain, Incarnation, Narration, RunId};

use super::{LinkEvent, LinkHandle, LinkState, QuitEnding, Session, Shared, prepare_disconnected};

#[test]
fn no_public_control_send_can_queue_a_private_marker_without_its_frame() {
    use kumochi_protocol::message::ConnectionOp;

    let mut link = LinkHandle::detached();
    let sent = link.record_controls();
    let session = Session::detached(1, Incarnation(1));
    let marker = || ControlToBrain::Connection(ConnectionOp::SubmitAnthropicKey { request: 1 });
    assert!(!link.send_control(&session, marker()));
    assert!(!link.try_send_read(&session, marker()));
    assert!(sent.is_empty());
}

#[test]
fn scoped_gate_requires_a_connected_generation_even_after_a_whole_quit_write() {
    use super::{Attempt, QuitEnd, QuitOutcome};
    use crate::platform::{Exit, Settled};

    let attempt = Attempt::default();
    let zero = Settled::Reaped(Exit::Code(0));
    let delivered = |attempt: &Attempt, settled| {
        QuitEnding::Ended(Some(QuitEnd {
            generation: attempt.generation.get().copied(),
            outcome: QuitOutcome::of(Some(attempt), settled),
        }))
    };
    let now = Instant::now();
    let deadline = now + Duration::from_secs(1);
    attempt.quit_written.store(true, Ordering::Release);
    assert!(!delivered(&attempt, zero).delivered(7, now, deadline));
    attempt.generation.set(7).unwrap();
    let clean = delivered(&attempt, zero);
    assert!(clean.delivered(7, now, deadline));
    assert!(!clean.delivered(6, now, deadline));
    assert!(!clean.delivered(7, deadline, deadline));
    for settled in [
        Settled::Reaped(Exit::Code(1)),
        Settled::Unsettled,
        Settled::Lost,
    ] {
        assert!(!delivered(&attempt, settled).delivered(7, now, deadline));
    }
    attempt.quit_written.store(false, Ordering::Release);
    assert!(!delivered(&attempt, zero).delivered(7, now, deadline));
    assert!(!QuitEnding::Pending.delivered(7, now, deadline));
}

#[test]
fn scoped_gate_does_not_credit_an_unconfirmed_pipe_end_even_if_the_child_exits_zero() {
    use super::{Attempt, QuitOutcome};
    use crate::platform::{Exit, Settled};

    let attempt = Attempt::default();
    attempt.generation.set(7).unwrap();
    attempt.quit_written.store(true, Ordering::Release);
    let zero = Settled::Reaped(Exit::Code(0));
    let refused = QuitOutcome::Reaped(Exit::Code(0));
    let link = LinkHandle::detached();
    assert!(link.begin_quit());
    assert_eq!(attempt.outcome::<false>(zero), QuitOutcome::Clean);
    assert_eq!(attempt.outcome::<true>(zero), refused);
    attempt.data_ended(super::reader::DataEnd::Cancelled, &link.shared);
    attempt.control_eof.store(true, Ordering::Release);
    assert_eq!(attempt.outcome::<true>(zero), refused);
    for data_first in [false, true] {
        let attempt = Attempt::default();
        attempt.quit_written.store(true, Ordering::Release);
        if data_first {
            attempt.data_ended(super::reader::DataEnd::Eof, &link.shared);
        }
        attempt.control_eof.store(true, Ordering::Release);
        if !data_first {
            attempt.data_ended(super::reader::DataEnd::Cancelled, &link.shared);
        }
        assert_eq!(attempt.outcome::<true>(zero), QuitOutcome::Clean);
        attempt.data_ended(super::reader::DataEnd::Failed, &link.shared);
        assert_eq!(attempt.outcome::<true>(zero), refused);
    }
}

#[test]
#[cfg(windows)]
fn scoped_gate_only_control_eof_can_finish_the_written_quit() {
    use super::{Attempt, Attendance, QuitOutcome, Relaunch, watch};
    use crate::platform::{Exit, Settled, test_pair};
    use kumochi_protocol::frame::{self, Pipe};
    use kumochi_protocol::message::ControlToShell;

    for case in ["eof", "abort", "timeout", "protocol"] {
        let name = format!(
            r"\\.\pipe\{}-quit-{case}-{}",
            kumochi_protocol::constants::OBJECT_PREFIX,
            std::process::id()
        );
        let (server, client) = test_pair(&name).unwrap();
        client.set_timeout(Some(Duration::from_millis(50)));
        let link = LinkHandle::detached();
        assert!(link.begin_quit());
        let attempt = Attempt::default();
        attempt.generation.set(7).unwrap();
        attempt.quit_written.store(true, Ordering::Release);
        match case {
            "eof" => drop(server),
            "abort" => client.abort(),
            "timeout" => {}
            "protocol" => frame::write(
                &mut &server,
                &ControlToShell::BuildMismatch {
                    brain_build: "repeated".to_owned(),
                },
                Pipe::Control,
            )
            .unwrap(),
            _ => unreachable!(),
        }
        let (out, _commands) = bounded(1);
        let (events, _heard) = bounded(1);
        watch::<true>(
            &client,
            &out,
            &events,
            7,
            &link.shared,
            None,
            Relaunch::Never,
            &mut Attendance::Lost,
            &attempt,
        );
        let zero = Settled::Reaped(Exit::Code(0));
        assert_eq!(
            attempt.outcome::<true>(zero),
            if case == "eof" {
                QuitOutcome::Clean
            } else {
                QuitOutcome::Reaped(Exit::Code(0))
            },
            "{case}"
        );
    }
}

#[test]
#[cfg(windows)]
fn scoped_gate_quit_is_the_last_control_even_with_a_queued_pong() {
    use super::{Attempt, write_control};
    use kumochi_protocol::frame::{self, Pipe};

    fn tail<const SCOPED: bool>() -> Option<ControlToBrain> {
        let name = format!(
            r"\\.\pipe\{}-quit-pong-{}",
            kumochi_protocol::constants::OBJECT_PREFIX,
            std::process::id()
        );
        let (server, client) = crate::platform::test_pair(&name).unwrap();
        server.set_timeout(Some(Duration::from_secs(2)));
        let (out, queue) = bounded(3);
        for frame in [
            ControlToBrain::Pong,
            ControlToBrain::Quitting,
            ControlToBrain::Pong,
        ] {
            out.try_send(frame).unwrap();
        }
        drop(out);
        let attempt = Attempt::default();
        let link = LinkHandle::detached();
        assert!(link.begin_quit());
        link.shared
            .gate_quit_by
            .set(Instant::now() + Duration::from_secs(2))
            .unwrap();
        let (notify, drain) = super::GateDrain::new(&bounded(1).1);
        notify.send(()).unwrap();
        write_control::<SCOPED>(
            &client,
            &queue,
            &attempt,
            &link.shared,
            SCOPED.then_some(drain),
        );
        drop(client);
        let read = || frame::read::<ControlToBrain>(&mut &server, Pipe::Control).unwrap();
        assert_eq!(read(), Some(ControlToBrain::Pong));
        assert_eq!(read(), Some(ControlToBrain::Quitting));
        assert!(attempt.quit_written.load(Ordering::Acquire));
        assert!(!attempt.fault.load(Ordering::Acquire));
        read()
    }
    assert_eq!(tail::<true>(), None);
    assert_eq!(tail::<false>(), Some(ControlToBrain::Pong));
}

#[test]
#[cfg(windows)]
fn scoped_gate_quit_bounds_an_admitted_data_write() {
    use super::{Attempt, DataOut, write_control, write_data};
    use kumochi_protocol::frame::{self, Pipe};
    use std::sync::mpsc;

    struct HeldCredit {
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }

    impl std::io::Write for HeldCredit {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.entered.send(()).unwrap();
            self.release.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    for timely in [true, false] {
        let name = format!(
            r"\\.\pipe\{}-quit-credit-{}",
            kumochi_protocol::constants::OBJECT_PREFIX,
            std::process::id()
        );
        let (server, client) = crate::platform::test_pair(&name).unwrap();
        server.set_timeout(Some(Duration::from_secs(2)));
        let link = LinkHandle::detached();
        let attempt = Attempt::default();
        let session = Session::detached_queued(7, Incarnation(1));
        session.grant(73);
        let (data, pending) = bounded(1);
        data.try_send(DataOut::Credit).unwrap();
        let (entered, writing) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        let held = HeldCredit { entered, release };
        let (control, commands) = bounded(1);
        let (done, finished) = mpsc::channel();
        let patience = Duration::from_secs(2);
        let (notify, drain) = super::GateDrain::new(&pending);
        let retired = thread::scope(|scope| {
            let writer = scope.spawn(|| {
                let end = write_data::<true>(held, &pending, &session.io, &link.shared, || true);
                assert_eq!(end, super::reader::DataEnd::Drained);
                let _waiting = notify.send(());
            });
            writing.recv_timeout(patience).unwrap();
            assert!(link.begin_quit());
            let left = if timely {
                patience
            } else {
                Duration::from_millis(50)
            };
            link.shared.gate_quit_by.set(Instant::now() + left).unwrap();
            control.try_send(ControlToBrain::Quitting).unwrap();
            drop(control);
            scope.spawn(|| {
                write_control::<true>(&client, &commands, &attempt, &link.shared, Some(drain));
                done.send(()).unwrap();
            });
            if timely {
                assert_eq!(
                    finished.recv_timeout(Duration::from_millis(25)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                );
                resume.send(()).unwrap();
            }
            let retired = finished.recv_timeout(patience);
            if !timely {
                resume.send(()).unwrap();
            }
            let closed = data.is_closed();
            data.close();
            writer.join().unwrap();
            assert!(closed);
            retired
        });
        let aborted = client.is_aborted();
        drop(client);
        assert_eq!(
            frame::read::<ControlToBrain>(&mut &server, Pipe::Control).unwrap(),
            timely.then_some(ControlToBrain::Quitting)
        );
        assert_eq!(retired, Ok(()));
        assert_eq!(aborted, !timely);
        assert_eq!(attempt.fault.load(Ordering::Acquire), !timely);
        assert_eq!(attempt.quit_written.load(Ordering::Acquire), timely);
    }
}

#[test]
fn scoped_gate_does_not_send_queued_credit_during_quit() {
    use super::{DataOut, write_data};
    use kumochi_protocol::frame::{self, Pipe};
    use kumochi_protocol::message::DataToBrain;

    let link = LinkHandle::detached();
    let session = Session::detached_queued(7, Incarnation(1));
    let credit = |scoped| {
        let (wake, queue) = bounded(1);
        session.grant(73);
        wake.try_send(DataOut::Credit).unwrap();
        drop(wake);
        let mut wire = Vec::new();
        if scoped {
            write_data::<true>(&mut wire, &queue, &session.io, &link.shared, || true);
        } else {
            write_data::<false>(&mut wire, &queue, &session.io, &link.shared, || true);
        }
        wire
    };
    let expected = frame::encode(&DataToBrain::Credit { bytes: 73 }, Pipe::Data).unwrap();
    assert_eq!(credit(true), expected);
    assert!(link.begin_quit());
    assert_eq!(credit(false), expected);
    assert!(credit(true).is_empty(), "credit after terminal admission");
}

#[test]
fn unavailable_transport_reports_failed_without_retry_or_quit_work() {
    let (events, states) = bounded(1);
    let link = prepare_disconnected(&events).unwrap();
    assert!(matches!(
        states.try_recv(),
        Ok(LinkEvent::State(LinkState::Failed))
    ));
    assert_eq!(link.link_generation(), 0);
    assert!(!link.admits_text(None));
    assert!(!link.can_start_voice_gesture(0));
    assert!(!link.admits_voice(0));
    assert!(!link.retry());
    assert!(!link.retry());
    assert_eq!(states.try_recv().unwrap_err(), TryRecvError::Empty);

    let other = link.clone();
    assert!(link.begin_quit());
    assert!(!other.begin_quit());
    assert!(other.is_quitting());
    other.finish_quit();
    assert!(!other.retry());
    assert_eq!(states.try_recv().unwrap_err(), TryRecvError::Empty);
    drop(events);
    assert_eq!(states.try_recv().unwrap_err(), TryRecvError::Closed);
}

#[test]
fn quit_refuses_every_later_brain_child_claim() {
    let link = LinkHandle::detached();
    assert!(link.begin_quit());
    assert!(!link.shared.spawn.claim());
    assert!(!link.begin_quit());
    assert!(!link.shared.spawn.claim());
}

#[test]
fn every_prepared_link_claims_the_process_spawn_word() {
    let first = Shared::prepared(Narration::Plain);
    let second = Shared::prepared(Narration::Conducted);
    assert!(
        Arc::ptr_eq(&first.spawn, &second.spawn),
        "a second prepare must not mint a word that could replace the first link's child"
    );
}

/// The next event within the patience, or a failure.
fn next_event(events: &async_channel::Receiver<LinkEvent>) -> LinkEvent {
    let by = Instant::now() + Duration::from_secs(5);
    loop {
        match events.try_recv() {
            Ok(event) => return event,
            Err(TryRecvError::Empty) if Instant::now() < by => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("no link event in time: {error:?}"),
        }
    }
}

#[test]
fn a_busy_attempt_waits_for_retry_and_a_quit_with_no_child_is_not_clean() {
    let (events, states) = async_channel::unbounded();
    let attempts = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&attempts);
    let link = super::start_scripted(events, AudioSession::Legacy, move |_, _, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        Err(crate::platform::LinkError::Busy.into())
    });
    for attempt in 1..=2 {
        if attempt > 1 {
            assert!(link.retry());
        }
        assert!(matches!(
            next_event(&states),
            LinkEvent::State(LinkState::Connecting)
        ));
        assert!(matches!(
            next_event(&states),
            LinkEvent::State(LinkState::Busy)
        ));
        thread::sleep(Duration::from_millis(100));
        assert_eq!(states.try_recv().unwrap_err(), TryRecvError::Empty);
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            attempt,
            "one attempt per Retry"
        );
    }
    assert!(link.begin_quit());
    link.finish_quit();
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        2,
        "Quit started no attempt"
    );
    assert_eq!(
        link.quit_end(),
        QuitEnding::Ended(None),
        "no attempt was live at Quit"
    );
    assert_eq!(states.try_recv().unwrap_err(), TryRecvError::Closed);
}

#[test]
fn a_quit_during_a_failed_attempt_with_no_child_has_no_outcome() {
    let (events, _states) = async_channel::unbounded();
    let (entered, attempting) = std::sync::mpsc::channel();
    let (fail, failing) = std::sync::mpsc::channel::<()>();
    let link = super::start_scripted(events, AudioSession::Legacy, move |_, _, _| {
        let _seen = entered.send(());
        let _released = failing.recv_timeout(Duration::from_secs(10));
        Err(crate::platform::LinkError::Busy.into())
    });
    attempting
        .recv_timeout(Duration::from_secs(10))
        .expect("the attempt started");
    assert!(link.begin_quit());
    drop(fail);
    link.finish_quit();
    assert_eq!(
        link.quit_end(),
        QuitEnding::Ended(None),
        "a childless attempt has no outcome"
    );
}

#[test]
fn a_quit_during_a_failed_attempt_keeps_what_it_knows_of_its_child() {
    use crate::link::{QuitEnd, QuitOutcome};
    use crate::platform::{Exit, Failed, LinkError, Settled, Unconnected};

    for (child, outcome) in [
        (Unconnected::NotSpawned, QuitOutcome::NotSpawned),
        (Unconnected::Pending, QuitOutcome::SpawnPending),
        (
            Unconnected::Settled(Settled::Reaped(Exit::Code(0))),
            QuitOutcome::Reaped(Exit::Code(0)),
        ),
        (
            Unconnected::Settled(Settled::Unsettled),
            QuitOutcome::Unsettled,
        ),
    ] {
        let (events, _states) = async_channel::unbounded();
        let (entered, attempting) = std::sync::mpsc::channel();
        let (fail, failing) = std::sync::mpsc::channel::<()>();
        let link = super::start_scripted(events, AudioSession::Legacy, move |_, _, _| {
            let _seen = entered.send(());
            let _released = failing.recv_timeout(Duration::from_secs(10));
            Err(Failed {
                error: LinkError::Rejected,
                child: Some(child),
            })
        });
        attempting
            .recv_timeout(Duration::from_secs(10))
            .expect("the attempt started");
        assert!(link.begin_quit());
        drop(fail);
        link.finish_quit();
        assert_eq!(
            link.quit_end(),
            QuitEnding::Ended(Some(QuitEnd {
                generation: None,
                outcome
            })),
            "{child:?}"
        );
    }
}

#[test]
fn a_quit_that_outlasts_its_wait_is_pending_and_keeps_the_settlement_that_follows() {
    use crate::link::{QuitEnd, QuitOutcome};
    use crate::platform::{Exit, Failed, LinkError, Settled, Unconnected};

    let (events, _states) = async_channel::unbounded();
    let (entered, attempting) = std::sync::mpsc::channel();
    let (read, reading) = std::sync::mpsc::channel::<()>();
    let link = super::start_scripted(events, AudioSession::Legacy, move |_, _, _| {
        let _seen = entered.send(());
        // The item read, which Quit can't cancel.
        let _released = reading.recv_timeout(Duration::from_secs(10));
        Err(Failed {
            error: LinkError::Rejected,
            child: Some(Unconnected::Settled(Settled::Reaped(Exit::Code(0)))),
        })
    });
    attempting
        .recv_timeout(Duration::from_secs(10))
        .expect("the attempt started");
    assert!(link.begin_quit());
    link.finish_quit_by(Instant::now() + Duration::from_millis(50));
    assert_eq!(
        link.quit_end(),
        QuitEnding::Pending,
        "the read outlasted the wait"
    );
    drop(read);
    link.finish_quit();
    assert_eq!(
        link.quit_end(),
        QuitEnding::Ended(Some(QuitEnd {
            generation: None,
            outcome: QuitOutcome::Reaped(Exit::Code(0)),
        })),
        "the read's settlement is kept"
    );
}

#[test]
fn unavailable_transport_does_not_hide_an_undelivered_initial_state() {
    let (events, states) = bounded(1);
    events
        .try_send(LinkEvent::State(LinkState::Connecting))
        .unwrap();
    assert_eq!(
        prepare_disconnected(&events).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    assert!(matches!(
        states.try_recv(),
        Ok(LinkEvent::State(LinkState::Connecting))
    ));
    drop(states);
    assert_eq!(
        prepare_disconnected(&events).unwrap_err().kind(),
        ErrorKind::BrokenPipe
    );
}

#[test]
fn workerless_handle_cannot_send_or_end_another_sessions_control() {
    let (events, _states) = bounded(1);
    let offline = prepare_disconnected(&events).unwrap();
    for queued in [false, true] {
        let (control, incoming) = bounded(1);
        let owner = LinkHandle::detached();
        let mut session = Session::detached(1, Incarnation(1));
        let io = Arc::get_mut(&mut session.io).unwrap();
        io.queued = queued;
        io.control = Some(control.downgrade());
        let stop = ControlToBrain::Stop {
            run: RunId(2),
            revealed: Vec::new(),
        };

        let sent = offline.send_control(&session, stop.clone());
        let received = incoming.try_recv();
        offline.end(&session);
        assert_eq!(
            (sent, received, session.open()),
            (false, Err(TryRecvError::Empty), true),
        );

        assert!(owner.send_control(&session, stop.clone()));
        assert_eq!(incoming.try_recv(), Ok(stop));
        owner.end(&session);
        assert!(!session.open());
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn a_full_store_shows_its_own_state_and_waits_for_retry() {
    let (events, states) = async_channel::unbounded();
    let attempts = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&attempts);
    let link = super::start_scripted(events, AudioSession::Legacy, move |_, _, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        Err(crate::platform::LinkError::StoreFull.into())
    });
    for attempt in 1..=2 {
        if attempt > 1 {
            assert!(link.retry());
        }
        assert!(matches!(
            next_event(&states),
            LinkEvent::State(LinkState::Connecting)
        ));
        assert!(matches!(
            next_event(&states),
            LinkEvent::State(LinkState::StoreFull)
        ));
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            attempt,
            "one attempt per Retry"
        );
    }
    assert!(link.begin_quit());
    link.finish_quit();
}

/// Stop's revoke can land after the writer encodes a PCM frame and before its final check: that
/// frame never reaches the wire and the writer moves on. Mutations: drop the final input check;
/// check input before the writer's last call.
#[test]
fn a_revoke_after_encoding_drops_the_held_pcm_and_the_writer_moves_on() {
    use std::cell::Cell;
    use std::sync::Weak;
    use std::sync::atomic::AtomicU32;

    use kumochi_protocol::frame::{self, Pipe};
    use kumochi_protocol::message::{DataToBrain, GestureId, MicPcm, PageOf};

    use super::{DataOut, SessionIo, ShellTuning, write_data};

    let gesture = GestureId(41);
    let pcm = |seq| {
        DataToBrain::MicPcm(MicPcm {
            gesture,
            rate: 16_000,
            seq,
            last: seq == 1,
            samples: vec![173, -19],
        })
    };
    let marker = DataToBrain::PageRequest {
        request: 37,
        page: PageOf::Threads {
            search: None,
            after: None,
        },
    };
    let queued = SessionIo {
        key_sealer: None,
        link: Weak::new(),
        tuning: ShellTuning::default(),
        queued: true,
        narrated: None,
        control: None,
        playback_stop: Arc::default(),
        speaking: Arc::default(),
        bytes: AtomicU32::new(0),
        wake: async_channel::bounded(1).0.downgrade(),
        drawing_font_family: None,
    };
    let run = |revoke_at: Option<u32>| {
        let link = LinkHandle::detached();
        link.track_input(gesture);
        let (send, queue) = async_channel::unbounded();
        for message in [pcm(0), pcm(1), marker.clone()] {
            send.try_send(DataOut::Submit(message)).expect("queued");
        }
        drop(send);
        let checks = Cell::new(0);
        let mut wire = Vec::new();
        write_data::<false>(&mut wire, &queue, &queued, &link.shared, || {
            checks.set(checks.get() + 1);
            if Some(checks.get()) == revoke_at {
                assert!(
                    link.revoke_input_of(gesture),
                    "Stop revokes the tracked gesture"
                );
            }
            true
        });
        let mut read = wire.as_slice();
        std::iter::from_fn(|| {
            frame::read::<DataToBrain>(&mut read, Pipe::Data).expect("whole frames")
        })
        .collect::<Vec<_>>()
    };
    assert_eq!(
        run(None),
        [pcm(0), pcm(1), marker.clone()],
        "the writer admits live PCM"
    );
    assert_eq!(
        run(Some(2)),
        [pcm(0), marker],
        "the frame encoded before Stop never crosses"
    );
}

/// A loss just inside the window waits for Retry; one at or past it reconnects. Mutation: `<`
/// becomes `<=`.
#[test]
fn only_a_loss_inside_the_repeat_window_waits_for_retry() {
    assert_eq!(
        [
            Duration::new(59, 999_999_999),
            Duration::from_secs(60),
            Duration::new(60, 1),
        ]
        .map(super::repeats),
        [true, false, false]
    );
}

/// A refused folder's path names the person's account, so it's kept for the peek and read back
/// whole, while its `Debug`, which a log or a panic note could print, leaves it out; the next
/// reason replaces it. Mutations: derive `Debug`; keep the folder when another reason is set.
#[test]
fn a_refused_folder_is_kept_for_the_peek_and_never_printed() {
    use super::{Refusal, RefusedFolder};

    let link = LinkHandle::detached();
    let folder = RefusedFolder {
        path: r"D:\Users\planted-marker".to_owned(),
        link: true,
    };
    link.set_refused_folder(folder.clone());
    let failure = link.failure();
    let printed = format!("{failure:?}");
    assert!(
        printed.contains("link: true") && !printed.contains("planted-marker"),
        "{printed}"
    );
    assert_eq!(failure, Some((Refusal::FolderUntrusted, Some(folder))));
    link.set_reason(Some(Refusal::Lost));
    assert_eq!(link.failure(), Some((Refusal::Lost, None)));
}
