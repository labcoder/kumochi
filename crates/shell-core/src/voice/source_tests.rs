//! The forwarder's level: only packets the hold still owns set it, and its end clears it.

use std::pin::pin;
use std::task::{Context, Poll, Waker};

use kumochi_protocol::message::{GestureId, Incarnation, MicPcm};

use super::{Forward, forward};
use crate::link::{LinkHandle, Session};
use crate::voice::level::VoiceLevel;

fn chunk(sample: i16) -> MicPcm {
    MicPcm {
        gesture: GestureId(1),
        seq: 0,
        rate: 48_000,
        last: false,
        samples: vec![sample; 960],
    }
}

#[test]
fn only_an_owned_chunk_sets_the_level_and_the_end_clears_it() {
    let link = LinkHandle::detached();
    let session = Session::detached(1, Incarnation(1));
    let level = VoiceLevel::default();
    let (pcm, packets) = async_channel::unbounded();
    let mut running = pin!(forward(
        packets,
        Forward {
            link: link.clone(),
            session: session.clone(),
            alive: session.alive(),
            gate: link.microphone_gate(),
            gesture: GestureId(1),
            choice: link.choice_revision(),
            level: level.clone(),
        },
    ));
    let mut cx = Context::from_waker(Waker::noop());

    pcm.try_send(chunk(i16::MIN)).expect("queued");
    assert!(
        running.as_mut().poll(&mut cx).is_pending(),
        "still forwarding"
    );
    assert_eq!(level.read().to_bits(), 0.0f32.to_bits(), "a zeroized chunk");

    link.track_input(GestureId(1));
    // 3277 of 32768 is -20 dBFS, three quarters of the way from -50 to -10.
    pcm.try_send(chunk(3277)).expect("queued");
    assert!(
        running.as_mut().poll(&mut cx).is_pending(),
        "still forwarding"
    );
    assert!((level.read() - 0.75).abs() < 1e-4, "{}", level.read());

    drop(pcm);
    assert_eq!(
        running.as_mut().poll(&mut cx),
        Poll::Ready(0),
        "a detached link sends nothing"
    );
    assert_eq!(level.read().to_bits(), 0.0f32.to_bits(), "the end");
}
