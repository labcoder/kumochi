//! The forwarder's level: only packets the hold still owns and sends set it, and a failed send or
//! its end clears it. A finished hold whose key-up can't be sent ends its connection.

use std::pin::pin;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll, Waker};

use kumochi_protocol::message::{DataToBrain, GestureId, Incarnation, MicPcm};

use super::{Forward, forward};
use crate::link::{LinkHandle, Session};
use crate::platform::microphone::CollectionGate;
use crate::runs::Runs;
use crate::voice::gates::Gates;
use crate::voice::level::VoiceLevel;
use crate::voice::owner::{Ctx, Owner};
use crate::voice::{Source, Stamp, State};

/// 250 samples at 12.5 kHz, ten of them at half scale: a mean square of 0.01, so an RMS of 0.1,
/// -20 dBFS, three quarters of the way from -50 to -10.
fn chunk(seq: u32) -> MicPcm {
    let mut samples = vec![0; 250];
    samples[..10].fill(16_384);
    MicPcm {
        gesture: GestureId(1),
        seq,
        rate: 12_500,
        last: false,
        samples,
    }
}

fn route(link: &LinkHandle, session: &Session, level: &VoiceLevel) -> Forward {
    Forward {
        link: link.clone(),
        session: session.clone(),
        alive: session.alive(),
        gate: link.microphone_gate(),
        gesture: GestureId(1),
        choice: link.choice_revision(),
        level: level.clone(),
    }
}

#[test]
fn only_a_sent_chunk_sets_the_level_and_the_end_clears_it() {
    let (link, recorded) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let level = VoiceLevel::default();
    let (pcm, packets) = async_channel::unbounded();
    let mut running = pin!(forward(packets, route(&link, &session, &level)));
    let mut cx = Context::from_waker(Waker::noop());

    pcm.try_send(chunk(0)).expect("queued");
    assert!(
        running.as_mut().poll(&mut cx).is_pending(),
        "still forwarding"
    );
    assert_eq!(level.read().to_bits(), 0.0f32.to_bits(), "a zeroized chunk");
    assert!(
        recorded.is_empty(),
        "nothing sent before the hold owns the input"
    );

    link.track_input(GestureId(1));
    pcm.try_send(chunk(1)).expect("queued");
    assert!(
        running.as_mut().poll(&mut cx).is_pending(),
        "still forwarding"
    );
    assert!((level.read() - 0.75).abs() <= 1e-6, "{}", level.read());
    assert_eq!(
        recorded.try_recv().expect("one chunk sent"),
        DataToBrain::MicPcm(chunk(1))
    );

    drop(pcm);
    assert_eq!(running.as_mut().poll(&mut cx), Poll::Ready(1), "one sent");
    assert_eq!(level.read().to_bits(), 0.0f32.to_bits(), "the end");
}

#[test]
fn a_failed_send_clears_the_level_at_once() {
    let link = LinkHandle::detached();
    let session = Session::detached(1, Incarnation(1));
    let level = VoiceLevel::default();
    let (pcm, packets) = async_channel::unbounded();
    let mut running = pin!(forward(packets, route(&link, &session, &level)));
    let mut cx = Context::from_waker(Waker::noop());

    link.track_input(GestureId(1));
    pcm.try_send(chunk(0)).expect("queued");
    assert!(
        running.as_mut().poll(&mut cx).is_pending(),
        "still forwarding"
    );
    assert_eq!(level.read().to_bits(), 0.0f32.to_bits(), "a failed send");
    assert!(
        !link.input_is(GestureId(1)),
        "the failure cleared the input"
    );
}

/// The session's controls closed before the released hold's key-up: `finish` can't send it,
/// so the connection ends. Mutation: drop `link.end` in `finish`.
#[test]
fn a_key_up_that_cannot_be_sent_ends_the_connection() {
    let (link, _data) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let stamp = Stamp {
        target: (None, 0),
        session: 1,
        choice: link.choice_revision(),
    };
    let mut state = State::default();
    let token = CollectionGate::default().arm(GestureId(1)).expect("armed");
    state.begin(token, stamp, session.clone(), false, None, false);
    let hold = state.pending.as_mut().expect("begun");
    hold.set_source(Source::Joined(3));
    hold.set_released(5);
    link.track_input(GestureId(1));
    session.close();
    let (gates, mut runs) = (Gates::default(), Runs::default());
    let mut owner = Owner {
        state: &mut state,
        gates: &gates,
    };
    let cx = Ctx {
        link: &link,
        session: Some(&session),
        runs: &mut runs,
    };
    assert!(
        session.alive().load(Ordering::Acquire),
        "closing, not yet ended"
    );
    owner.finish(&cx);
    assert!(
        !session.alive().load(Ordering::Acquire),
        "the connection ended"
    );
}
