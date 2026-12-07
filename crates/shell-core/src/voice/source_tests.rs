//! The forwarder's level: only packets the hold still owns and sends set it, and a failed send or
//! its end clears it.

use std::pin::pin;
use std::task::{Context, Poll, Waker};

use kumochi_protocol::message::{DataToBrain, GestureId, Incarnation, MicPcm};

use super::{Forward, forward};
use crate::link::{LinkHandle, Session};
use crate::voice::level::VoiceLevel;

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
