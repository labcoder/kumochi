//! The check's session on the hold's gate: it holds the gate until its receipt, every exit
//! discards, failures leave the hold's notices, and its level follows each chunk and clears.

use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::{Duration, Instant};

use async_channel::Sender;
use kumochi_protocol::message::{GestureId, Incarnation, MicPcm};

use super::{HEARD, MicCheck, OnRunning, Opened, Phase, hear};
use crate::link::{LinkHandle, Session};
use crate::platform::microphone::{
    CollectionGate, Finalization, Generation, MicError, MicOwner, Mode, Running, StopReceipt,
};
use crate::strings::Text;

type Hearing<'a> = Pin<Box<dyn Future<Output = u32> + 'a>>;
/// An exit from a listening check.
type Exit = fn(&mut MicCheck, &LinkHandle, &Session);

/// `len` samples, the first at `peak` and the rest silent.
fn chunk(peak: i16, len: usize) -> MicPcm {
    let mut samples = vec![0; len];
    samples[0] = peak;
    MicPcm {
        gesture: GestureId(1),
        seq: 0,
        rate: 12_500,
        last: false,
        samples,
    }
}

/// A mean square of 0.001: -30 dBFS, halfway from -50 to -10.
fn minus_30_dbfs() -> MicPcm {
    chunk(16_384, 250)
}

/// Runs, sends one chunk once collecting, then ends as the native adapter does: released after
/// a release, otherwise discarded with the reason it saw.
fn capture(
    token: &Generation,
    session: &Arc<AtomicBool>,
    running: &Sender<Running>,
    pcm: &Sender<MicPcm>,
) -> Result<Finalization, MicError> {
    token.running()?;
    running
        .try_send(Running {
            gesture: token.gesture(),
            rate: 12_500,
        })
        .unwrap();
    let mut sent = 0;
    loop {
        match token.mode(session, Instant::now()) {
            Ok(Mode::Collecting) if sent == 0 => {
                pcm.try_send(minus_30_dbfs()).unwrap();
                sent = 1;
            }
            Ok(Mode::Preparing | Mode::Collecting) => {}
            Ok(Mode::Release) => return Ok(Finalization::Released { packets: sent }),
            Err(error) => return Ok(Finalization::Discarded(error)),
        }
        thread::park_timeout(Duration::from_millis(1));
    }
}

fn poll(hearing: &mut Hearing<'_>) -> Poll<u32> {
    hearing
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
}

fn until(mut done: impl FnMut() -> bool) {
    let by = Instant::now() + Duration::from_secs(2);
    while !done() {
        assert!(Instant::now() < by, "the scripted capture must get there");
        thread::sleep(Duration::from_millis(1));
    }
}

fn receipt(owner: &mut MicOwner) -> Result<StopReceipt, MicError> {
    let mut receipt = None;
    until(|| {
        receipt = owner.try_receipt();
        receipt.is_some()
    });
    receipt.unwrap()
}

/// A check listening through a scripted capture, its one chunk heard.
fn listen(gate: &CollectionGate, session: &Session) -> (MicCheck, MicOwner, Hearing<'static>) {
    let mut check = MicCheck::default();
    let Opened::Start(reserved, alive) = check.open(gate, session) else {
        panic!("the check opens")
    };
    let owner = MicOwner::start_reserved_with_for_tests(reserved, alive, capture).unwrap();
    assert_eq!(check.started(Ok(())), None);
    let running = owner.running.recv_blocking().unwrap();
    let gesture = check.gesture().unwrap();
    assert_eq!(check.running(gesture, Some(running)), OnRunning::Accept);
    assert!(check.listening());
    owner.accept_running(running).unwrap();
    let mut hearing: Hearing<'static> =
        Box::pin(hear(owner.pcm.clone(), check.level().clone(), || {}));
    until(|| poll(&mut hearing).is_pending() && check.level().read() > 0.0);
    assert!(
        (check.level().read() - 0.5).abs() <= 1e-5,
        "{:?}",
        check.level()
    );
    (check, owner, hearing)
}

fn next(gate: &CollectionGate) -> GestureId {
    GestureId(u32::try_from(gate.latest()).unwrap() + 1)
}

#[test]
fn the_check_holds_the_gate_until_its_receipt() {
    let gate = CollectionGate::default();
    let session = Session::detached(1, Incarnation(1));
    let (mut check, mut owner, _hearing) = listen(&gate, &session);
    let gesture = check.gesture().unwrap();
    assert_eq!(gesture, GestureId(1));
    assert_eq!(gate.arm(next(&gate)).unwrap_err(), MicError::Stale);

    check.end(&gate);
    assert_eq!(
        gate.arm(next(&gate)).unwrap_err(),
        MicError::Stale,
        "ended, not yet joined"
    );
    assert_eq!(check.receipt(gesture, receipt(&mut owner)), None);
    assert_eq!(check.gesture(), None);
    assert_eq!(gate.arm(next(&gate)).unwrap().gesture(), GestureId(2));
}

#[test]
fn a_living_hold_refuses_the_check() {
    let gate = CollectionGate::default();
    let session = Session::detached(1, Incarnation(1));
    let hold = gate.arm(GestureId(3)).unwrap();
    let mut check = MicCheck::default();
    assert!(matches!(
        check.open(&gate, &session),
        Opened::Refused(Text::OnboardingVoiceCheckBusy)
    ));
    assert_eq!(check.gesture(), None);
    assert!(!check.listening());

    hold.discard_unstarted().unwrap();
    let Opened::Start(_reserved, alive) = check.open(&gate, &session) else {
        panic!("a retired hold leaves the gate to the check")
    };
    assert_eq!(check.gesture(), Some(GestureId(4)));
    assert!(Arc::ptr_eq(&alive, &session.alive()));
}

#[test]
fn every_exit_discards() {
    let rows: [(&str, Exit, MicError); 5] = [
        (
            "end",
            |check, link, _| check.end(&link.microphone_gate()),
            MicError::Cancelled,
        ),
        (
            "session lost",
            |_, _, session| session.alive().store(false, Ordering::Release),
            MicError::SessionLost,
        ),
        (
            "quit",
            |_, link, _| assert!(link.begin_quit()),
            MicError::Cancelled,
        ),
        (
            "Esc",
            |_, link, _| link.microphone_gate().cancel_current(),
            MicError::Cancelled,
        ),
        (
            "deadline",
            |check, _, session| {
                let Phase::Listening(generation) = &check.phase else {
                    panic!("listening")
                };
                let deadline = generation.hold_deadline();
                let alive = session.alive();
                let before = deadline.checked_sub(Duration::from_nanos(1)).unwrap();
                assert_eq!(generation.mode(&alive, before), Ok(Mode::Collecting));
                assert_eq!(generation.mode(&alive, deadline), Err(MicError::Deadline));
            },
            MicError::Cancelled,
        ),
    ];
    for (row, exit, reason) in rows {
        let link = LinkHandle::detached();
        let session = Session::detached(1, Incarnation(1));
        let (mut check, mut owner, mut hearing) = listen(&link.microphone_gate(), &session);
        let gesture = check.gesture().unwrap();
        exit(&mut check, &link, &session);
        let receipt = receipt(&mut owner);
        assert_eq!(
            receipt,
            Ok(StopReceipt {
                gesture,
                finalization: Finalization::Discarded(reason)
            }),
            "{row}"
        );
        assert_eq!(check.receipt(gesture, receipt), None, "{row}");
        assert_eq!(poll(&mut hearing), Poll::Ready(1), "{row}");
        assert_eq!(check.level().read().to_bits(), 0.0f32.to_bits(), "{row}");
    }
}

#[test]
fn failures_map_to_their_notice() {
    let discarded = |error| {
        Ok(StopReceipt {
            gesture: GestureId(1),
            finalization: Finalization::Discarded(error),
        })
    };
    let rows = [
        (discarded(MicError::Cancelled), None),
        (discarded(MicError::SessionLost), None),
        (discarded(MicError::Deadline), None),
        (
            discarded(MicError::Unavailable),
            Some(Text::HoldMicrophoneUnavailable),
        ),
        (
            discarded(MicError::Permission),
            Some(Text::HoldMicrophoneUnavailable),
        ),
        (
            discarded(MicError::Format),
            Some(Text::HoldMicrophoneUnavailable),
        ),
        (
            discarded(MicError::Unconfirmed),
            Some(Text::HoldUnavailable),
        ),
        (discarded(MicError::Stale), Some(Text::HoldFailed)),
        (discarded(MicError::Discontinuity), Some(Text::HoldFailed)),
        (discarded(MicError::Timestamp), Some(Text::HoldFailed)),
        (discarded(MicError::Overflow), Some(Text::HoldFailed)),
        (
            Ok(StopReceipt {
                gesture: GestureId(1),
                finalization: Finalization::Released { packets: 1 },
            }),
            Some(Text::HoldFailed),
        ),
        (Err(MicError::Unconfirmed), Some(Text::HoldUnavailable)),
    ];
    let session = Session::detached(1, Incarnation(1));
    for (receipt, notice) in rows {
        let gate = CollectionGate::default();
        let mut check = MicCheck::default();
        let Opened::Start(_reserved, _) = check.open(&gate, &session) else {
            panic!("the check opens")
        };
        assert_eq!(
            check.receipt(GestureId(2), receipt),
            None,
            "{receipt:?}: another's"
        );
        assert_eq!(check.gesture(), Some(GestureId(1)));
        assert_eq!(check.receipt(GestureId(1), receipt), notice, "{receipt:?}");
        assert_eq!(check.gesture(), None);

        if let Ok(StopReceipt {
            finalization: Finalization::Discarded(error),
            ..
        }) = receipt
        {
            let mut check = MicCheck::default();
            let _start = check.open(&CollectionGate::default(), &session);
            assert_eq!(check.started(Err(error)), notice, "{error:?} at start");
            assert_eq!(check.gesture(), None);
        }
    }
}

#[test]
fn a_running_receipt_after_end_is_stopped() {
    let gate = CollectionGate::default();
    let session = Session::detached(1, Incarnation(1));
    let mut check = MicCheck::default();
    let Opened::Start(_reserved, alive) = check.open(&gate, &session) else {
        panic!("the check opens")
    };
    let gesture = check.gesture().unwrap();
    check.end(&gate);
    check.end(&gate);
    let running = Running {
        gesture,
        rate: 12_500,
    };
    assert_eq!(check.running(gesture, Some(running)), OnRunning::Stop);
    assert!(!check.listening());
    let Phase::Closing(generation) = &check.phase else {
        panic!("closing until the receipt")
    };
    assert_eq!(
        generation.mode(&alive, Instant::now()),
        Err(MicError::Cancelled)
    );
}

#[test]
fn hear_follows_each_chunk_and_clears() {
    let level = super::VoiceLevel::default();
    let fired = Cell::new(0);
    let (pcm, packets) = async_channel::unbounded();
    let mut hearing: Hearing<'_> =
        Box::pin(hear(packets, level.clone(), || fired.set(fired.get() + 1)));
    {
        let mut step = |chunk: MicPcm| {
            pcm.try_send(chunk).unwrap();
            assert!(poll(&mut hearing).is_pending());
            (level.read(), fired.get())
        };
        // One sample at 8192 in 6250: a mean square of 1e-5, -50 dBFS.
        let (quiet, heard) = step(chunk(8_192, 6_250));
        assert!(quiet.abs() <= 1e-5, "{quiet}");
        assert_eq!(heard, 0);
        // One sample at 8192 in 625 is -40 dBFS, exactly HEARD; one step down is just under.
        let (under, heard) = step(chunk(8_191, 625));
        assert!(under < HEARD && under > HEARD - 1e-4, "{under}");
        assert_eq!(heard, 0, "under HEARD");
        let (at, heard) = step(chunk(8_192, 625));
        assert_eq!(at.to_bits(), HEARD.to_bits());
        assert_eq!(heard, 1, "at HEARD");
        let (half, heard) = step(minus_30_dbfs());
        assert!((half - 0.5).abs() <= 1e-5, "{half}");
        assert_eq!(heard, 1, "once");
    }
    drop(pcm);
    assert_eq!(poll(&mut hearing), Poll::Ready(4));
    assert_eq!(level.read().to_bits(), 0.0f32.to_bits(), "the end");
}

#[test]
fn debug_never_prints_the_level() {
    let check = MicCheck::default();
    // A constant buffer's RMS is its value: -45.0617 dBFS reads 0.123457.
    check
        .level()
        .play_for_tests(&[10f32.powf(-45.0617 / 20.0); 480]);
    let level = check.level().read();
    assert!((level - 0.123_457).abs() <= 1e-5, "{level}");
    let shown = format!("{check:?}");
    assert_eq!(shown, "MicCheck { phase: \"Idle\", .. }");
    assert!(!shown.contains("0.1234"), "{shown}");
    assert!(
        !shown.contains(&format!("{:?}", level.to_le_bytes())),
        "{shown}"
    );
    assert!(!shown.contains(&level.to_bits().to_string()), "{shown}");
}
