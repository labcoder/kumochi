use super::*;
use crate::runtime::Ended;
use crate::runtime::connections::replacement::delivery::Receiver;
use crate::runtime::key_intercept::{Intercept, KeyOpener, OpenError};
use kumochi_protocol::frame::HEADER_LEN;
use kumochi_protocol::message::{ConnectionOp, ControlToBrain};
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, ReadBuf};

fn frame() -> Zeroizing<Vec<u8>> {
    let mut frame = Zeroizing::new(Vec::with_capacity(HEADER_LEN + BODY_LEN + 1));
    frame.extend_from_slice(&u32::try_from(BODY_LEN).unwrap().to_le_bytes());
    frame.extend_from_slice(body(WIRE, 1, Some(1)).expose());
    frame[HEADER_LEN + 43] = 1;
    frame
}

fn open_fixture(bytes: &mut [u8; BODY_LEN]) -> Result<(), OpenError> {
    if bytes[43] != 1 {
        return Err(OpenError::Refused);
    }
    bytes[43] = 0;
    Ok(())
}

async fn ready(account: &mut Accounts, id: Attempt) -> Receiver {
    ready_at(account, id, Instant::now()).await
}

async fn ready_at(account: &mut Accounts, id: Attempt, start: Instant) -> Receiver {
    account.begin_key(id, start, Target::Revision(1)).unwrap();
    assert!(account.connections.replacement.receiver(id).is_none());
    assert_eq!(
        account.next_replacement().await,
        Some((id, Outcome::ReadyToSubmit))
    );
    account.connections.replacement.receiver(id).unwrap()
}

#[tokio::test]
async fn only_the_ordered_arrival_can_release_one_exact_frame() {
    let scratch = Scratch::new("private-key-arrival");
    let (mut account, private, stage) = seeded(&scratch).await;
    let before = private.activity();
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    let mut receiver = ready(&mut account, ID).await;
    assert!(
        account
            .connections
            .replacement
            .receiver(request(2))
            .is_none()
    );
    let mut framed = frame();
    framed.push(77);
    let mut input = framed.as_slice();
    receiver.receive(&mut input, open_fixture).await.unwrap();
    assert_eq!(input.len(), 1);
    assert_eq!(input[0], 77);
    assert_eq!(progress_now(&mut account).await, None);
    assert_eq!(starts(&script), 0);
    account.consume_key(ID).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((ID, Outcome::Checked))
    );
    checked_get(&script);
    assert_eq!(
        receiver.receive(&mut input, open_fixture).await,
        Err(Ended::Lost)
    );
    assert_eq!(input.len(), 1);
    assert_eq!(private.activity(), before);
    assert_eq!(stage.activity(), (0, 0));
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn a_queued_frame_cannot_bypass_cancellation_or_reach_a_new_attempt() {
    let scratch = Scratch::new("private-key-queued");
    let (mut account, private, _) = seeded(&scratch).await;
    let before = private.activity();
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    let mut receiver = ready(&mut account, ID).await;
    let bytes = frame();
    let mut input = bytes.as_slice();
    receiver.receive(&mut input, open_fixture).await.unwrap();
    account.connections.replacement.cancel(ID);
    let _new = ready(&mut account, request(2)).await;
    assert_eq!(
        account.consume_key(ID),
        Err(Outcome::Failed(Failure::Changed))
    );
    assert_eq!(progress_now(&mut account).await, None);
    assert_eq!(starts(&script), 0);
    assert_eq!(private.activity(), before);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn a_second_marker_refuses_the_pair_before_a_queued_arrival_can_start_work() {
    let scratch = Scratch::new("private-key-repeat");
    let (mut account, private, _) = seeded(&scratch).await;
    let before = private.activity();
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    let mut receiver = ready(&mut account, ID).await;
    let bytes = frame();
    receiver
        .receive(&mut bytes.as_slice(), open_fixture)
        .await
        .unwrap();
    let mut replay = bytes.as_slice();
    assert_eq!(
        receiver.receive(&mut replay, open_fixture).await,
        Err(Ended::Broken("unexpected key delivery"))
    );
    assert_eq!(replay.len(), bytes.len());
    assert_eq!(account.consume_key(ID), Err(Outcome::Unverified));
    assert_eq!(progress_now(&mut account).await, None);
    assert_eq!(starts(&script), 0);
    assert_eq!(private.activity(), before);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn truncated_wrong_sized_and_unopenable_frames_end_before_delivery() {
    let scratch = Scratch::new("private-key-cut");
    let (mut account, private, stage) = seeded(&scratch).await;
    let before = private.activity();
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    let mut bytes = frame();
    for (n, cut) in [0, 3, HEADER_LEN, HEADER_LEN + BODY_LEN - 1]
        .into_iter()
        .enumerate()
    {
        let id = request(u64::try_from(n).unwrap() + 1);
        let mut receiver = ready(&mut account, id).await;
        assert_eq!(
            receiver
                .receive(&mut &bytes[..cut], |_| panic!("incomplete frame opened"))
                .await,
            Err(Ended::Lost)
        );
        let mut retry = bytes.as_slice();
        assert_eq!(
            receiver.receive(&mut retry, open_fixture).await,
            Err(Ended::Lost)
        );
        assert_eq!(retry.len(), bytes.len());
        assert!(account.connections.replacement.receiver(id).is_none());
        account.connections.replacement.cancel(id);
    }
    let id = request(5);
    let mut receiver = ready(&mut account, id).await;
    assert_eq!(
        receiver
            .receive(&mut bytes.as_slice(), |_| Err(OpenError::Refused))
            .await,
        Err(Ended::Lost)
    );
    account.connections.replacement.cancel(id);
    for (n, len) in [(6, 0_u32), (7, 2095), (8, 2097), (9, u32::MAX)] {
        let id = request(n);
        let mut receiver = ready(&mut account, id).await;
        bytes[..HEADER_LEN].copy_from_slice(&len.to_le_bytes());
        let mut input = bytes.as_slice();
        assert_eq!(
            receiver.receive(&mut input, open_fixture).await,
            Err(Ended::Broken("invalid key frame size"))
        );
        assert_eq!(input.len(), BODY_LEN);
        account.connections.replacement.cancel(id);
    }
    assert_eq!(progress_now(&mut account).await, None);
    assert_eq!(starts(&script), 0);
    assert_eq!(private.activity(), before);
    assert_eq!(stage.activity(), (0, 0));
    assert!(account.connections.granted());
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn a_partial_frame_stops_on_cancellation_or_the_original_deadline() {
    let scratch = Scratch::new("private-key-wait");
    let (mut account, private, _) = seeded(&scratch).await;
    let before = private.activity();
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    for n in 1..=2 {
        let id = request(n);
        let start = Instant::now();
        let mut receiver = ready_at(&mut account, id, start).await;
        let (mut writer, mut input) = tokio::io::duplex(8);
        writer.write_u32_le(2096).await.unwrap();
        tokio::time::pause();
        tokio::time::advance(start + Duration::from_secs(25) - Instant::now()).await;
        let mut read =
            std::pin::pin!(receiver.receive(&mut input, |_| panic!("partial body opened")));
        tokio::select! {
            biased;
            _ = &mut read => panic!("expected a pending body"),
            () = std::future::ready(()) => {}
        }
        if n == 1 {
            account.connections.replacement.cancel(id);
        } else {
            tokio::time::advance(Duration::from_secs(5)).await;
        }
        assert_eq!(read.await, Err(Ended::Lost));
        assert_eq!(
            Instant::now(),
            start + Duration::from_secs(if n == 1 { 25 } else { 30 })
        );
        tokio::time::resume();
        account.connections.replacement.cancel(id);
    }
    assert_eq!(starts(&script), 0);
    assert_eq!(private.activity(), before);
    account.close(Instant::now(), Instant::now()).await;
}

struct Trickle {
    bytes: Zeroizing<Vec<u8>>,
    at: usize,
    polls: usize,
    second: usize,
    revoke: Fence,
}

impl AsyncRead for Trickle {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        this.polls += 1;
        let want = if this.polls == 2 {
            this.second
        } else {
            buf.remaining()
        };
        let end = (this.at + want.min(buf.remaining())).min(this.bytes.len());
        buf.put_slice(&this.bytes[this.at..end]);
        this.at = end;
        if this.polls == 2 {
            this.revoke.revoke();
        }
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn an_old_fence_closed_between_short_reads_stops_the_next_read() {
    let scratch = Scratch::new("private-key-short-read");
    let (mut account, private, stage) = seeded(&scratch).await;
    let before = private.activity();
    let old = account.connections.verified.clone().unwrap();
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    let mut receiver = ready(&mut account, ID).await;
    let mut input = Trickle {
        bytes: frame(),
        at: 0,
        polls: 0,
        second: 1,
        revoke: old.fence.clone(),
    };
    assert_eq!(
        receiver
            .receive(&mut input, |_| panic!("revoked body opened"))
            .await,
        Err(Ended::Lost)
    );
    assert_eq!((input.polls, input.at), (2, HEADER_LEN + 1));
    assert_eq!(
        progress_now(&mut account).await,
        Some((ID, Outcome::Unverified))
    );
    assert_eq!(starts(&script), 0);
    assert_eq!(private.activity(), before);
    assert_eq!(stage.activity(), (0, 0));
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn a_fence_closed_with_the_last_bytes_is_refused_before_opening() {
    let scratch = Scratch::new("private-key-last-read");
    let (mut account, private, _) = seeded(&scratch).await;
    let before = private.activity();
    let old = account.connections.verified.clone().unwrap();
    let mut receiver = ready(&mut account, ID).await;
    let mut input = Trickle {
        bytes: frame(),
        at: 0,
        polls: 0,
        second: BODY_LEN,
        revoke: old.fence.clone(),
    };
    assert_eq!(
        receiver
            .receive(&mut input, |_| panic!("revoked body opened"))
            .await,
        Err(Ended::Lost)
    );
    assert_eq!((input.polls, input.at), (2, HEADER_LEN + BODY_LEN));
    assert_eq!(private.activity(), before);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn an_opener_that_outlives_the_old_fence_releases_nothing() {
    let scratch = Scratch::new("private-key-open-cut");
    let (mut account, private, _) = seeded(&scratch).await;
    let before = private.activity();
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    let old = account.connections.verified.clone().unwrap();
    let mut receiver = ready(&mut account, ID).await;
    let bytes = frame();
    assert_eq!(
        receiver
            .receive(&mut bytes.as_slice(), |opened| {
                old.fence.revoke();
                open_fixture(opened)
            })
            .await,
        Err(Ended::Lost)
    );
    assert_eq!(starts(&script), 0);
    assert_eq!(private.activity(), before);
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn a_marker_for_another_attempt_reads_nothing() {
    let scratch = Scratch::new("private-key-other-marker");
    let (mut account, _, _) = seeded(&scratch).await;
    let intercept = Intercept::new(KeyOpener::Plain);
    intercept.arm(ready(&mut account, ID).await);
    let bytes = frame();
    let mut input = bytes.as_slice();
    assert_eq!(
        intercept.receive(2, &mut input).await,
        Err(Ended::Broken("unexpected key submission"))
    );
    assert_eq!(input.len(), bytes.len());
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn a_closed_old_fence_refuses_before_any_read() {
    let scratch = Scratch::new("private-key-old-denied");
    let (mut account, _, _) = seeded(&scratch).await;
    let old = account.connections.verified.clone().unwrap();
    let mut receiver = ready(&mut account, ID).await;
    old.fence.revoke();
    let bytes = frame();
    let mut input = bytes.as_slice();
    assert_eq!(
        receiver
            .receive(&mut input, |_| panic!("denied frame opened"))
            .await,
        Err(Ended::Lost)
    );
    assert_eq!(input.len(), bytes.len());
    account.close(Instant::now(), Instant::now()).await;
}

#[cfg(windows)]
#[tokio::test]
async fn same_logon_protection_cannot_replace_the_binding_or_complete_a_truncated_frame() {
    use crate::platform::{shell_connection, test_pair};

    let (control, _control_client) = test_pair("key-control").await.unwrap();
    let (data, _data_client) = test_pair("key-data").await.unwrap();
    let shell = shell_connection(&control, &data, &std::env::current_exe().unwrap()).unwrap();
    let admission = Scratch::new("private-key-admission");
    let mut brain = test_support::brain(&admission, "");
    brain.account.connections.replacement.mode = KeyEntryMode::Legacy;
    brain.connected_shell(shell.clone());
    assert!(brain.key_opener.is_none());
    brain.account.connections.replacement.mode = KeyEntryMode::Verified;
    for (request, trim) in [(2, 0), (1, 1), (1, 0)] {
        let scratch = Scratch::new("private-key-windows");
        let (mut account, private, _) = seeded(&scratch).await;
        let before = private.activity();
        let script = peer(CATALOG);
        account
            .connections
            .use_test_transport(Transport::offline(script.clone(), 1, 0));
        brain.connected_shell(shell.clone());
        let Some(opener @ KeyOpener::Windows(proof)) = brain.key_opener.take() else {
            panic!("expected same-logon admission");
        };
        let intercept = Intercept::new(opener);
        intercept.arm(ready(&mut account, ID).await);
        let mut sealed = frame();
        sealed[HEADER_LEN..].copy_from_slice(body(WIRE, request, Some(1)).expose());
        proof.seal(&mut sealed[HEADER_LEN..]).unwrap();
        let mut input = &sealed[..sealed.len() - trim];
        let result = intercept.receive(ID.request, &mut input).await;
        if trim != 0 {
            assert_eq!(result, Err(Ended::Lost));
            assert!(account.consume_key(ID).is_err());
        } else if request != ID.request {
            result.unwrap();
            assert_eq!(account.consume_key(ID), Err(Outcome::Unverified));
        } else {
            result.unwrap();
            account.consume_key(ID).unwrap();
            assert_eq!(
                account.next_replacement().await,
                Some((ID, Outcome::Checked))
            );
        }
        assert_eq!(
            starts(&script),
            usize::from(request == ID.request && trim == 0)
        );
        assert_eq!(private.activity(), before);
        account.close(Instant::now(), Instant::now()).await;
    }
    brain.close().await;
}

#[tokio::test]
async fn a_frame_with_another_binding_retires_its_attempt() {
    let scratch = Scratch::new("private-key-own-wrong-binding");
    let (mut account, private, stage) = seeded(&scratch).await;
    let before = private.activity();
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    let mut receiver = ready(&mut account, ID).await;
    let mut wrong = frame();
    wrong[HEADER_LEN..].copy_from_slice(body(WIRE, 2, Some(1)).expose());
    wrong[HEADER_LEN + 43] = 1;
    receiver
        .receive(&mut wrong.as_slice(), open_fixture)
        .await
        .unwrap();
    let refused = account.consume_key(ID);
    assert!(account.connections.replacement.receiver(ID).is_none());
    let correct = frame();
    let mut input = correct.as_slice();
    let replay = receiver.receive(&mut input, open_fixture).await;
    assert_eq!(input.len(), correct.len());
    assert!(replay.is_err());
    assert_eq!(refused, Err(Outcome::Unverified));
    assert_eq!(progress_now(&mut account).await, None);
    assert_eq!(starts(&script), 0);
    assert_eq!(private.activity(), before);
    assert_eq!(stage.activity(), (0, 0));
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn a_parked_receive_wakes_at_the_deadline() {
    let scratch = Scratch::new("private-key-wake-deadline");
    let (mut account, _, _) = seeded(&scratch).await;
    let start = Instant::now();
    let mut receiver = ready_at(&mut account, ID, start).await;
    let (mut writer, mut input) = tokio::io::duplex(8);
    writer.write_u32_le(2096).await.unwrap();
    tokio::time::pause();
    let result = tokio::time::timeout(
        Duration::from_secs(60),
        receiver.receive(&mut input, |_| panic!("partial body opened")),
    )
    .await;
    let at = Instant::now();
    tokio::time::resume();
    drop(writer);
    account.close(Instant::now(), Instant::now()).await;
    assert_eq!(result, Ok(Err(Ended::Lost)));
    let by = start + Duration::from_secs(30);
    assert!(at >= by && at < by + Duration::from_millis(2));
}

enum Wake {
    OldFence,
    Cancel,
}

async fn parked_receive_wakes(event: Wake) {
    let scratch = Scratch::new(match event {
        Wake::OldFence => "private-key-wake-old",
        Wake::Cancel => "private-key-wake-cancel",
    });
    let (mut account, _, _) = seeded(&scratch).await;
    let old = account.connections.verified.clone().unwrap().fence.clone();
    let start = Instant::now();
    let mut receiver = ready_at(&mut account, ID, start).await;
    let (mut writer, mut input) = tokio::io::duplex(8);
    writer.write_u32_le(2096).await.unwrap();
    tokio::time::pause();
    let local = tokio::task::LocalSet::new();
    let (result, woke) = local
        .run_until(async {
            let parked = tokio::task::spawn_local(async move {
                let result = receiver
                    .receive(&mut input, |_| panic!("partial body opened"))
                    .await;
                (result, Instant::now())
            });
            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            assert!(!parked.is_finished());
            match event {
                Wake::OldFence => old.revoke(),
                Wake::Cancel => account.connections.replacement.cancel(ID),
            }
            tokio::time::timeout(Duration::from_secs(60), parked).await
        })
        .await
        .expect("parked receive never woke")
        .unwrap();
    tokio::time::resume();
    drop(writer);
    account.close(Instant::now(), Instant::now()).await;
    assert_eq!(result, Err(Ended::Lost));
    assert!(woke < start + Duration::from_secs(1));
}

#[tokio::test]
async fn a_parked_receive_wakes_when_the_old_fence_closes() {
    parked_receive_wakes(Wake::OldFence).await;
}

#[tokio::test]
async fn a_parked_receive_wakes_on_cancellation() {
    parked_receive_wakes(Wake::Cancel).await;
}

#[tokio::test]
async fn dropping_a_receive_mid_frame_retires_the_attempt() {
    let scratch = Scratch::new("private-key-dropped");
    let (mut account, private, stage) = seeded(&scratch).await;
    let before = private.activity();
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    let mut receiver = ready(&mut account, ID).await;
    let (mut writer, mut input) = tokio::io::duplex(8);
    writer.write_u32_le(2096).await.unwrap();
    {
        let mut read =
            std::pin::pin!(receiver.receive(&mut input, |_| panic!("partial body opened")));
        tokio::select! {
            biased;
            _ = &mut read => panic!("expected a pending body"),
            () = std::future::ready(()) => {}
        }
    }
    assert!(account.connections.replacement.receiver(ID).is_none());
    let bytes = frame();
    assert_eq!(
        receiver.receive(&mut bytes.as_slice(), open_fixture).await,
        Err(Ended::Lost)
    );
    assert_eq!(
        account.deliver_key(ID, body(WIRE, 1, Some(1))),
        Err(Outcome::Unverified)
    );
    assert_eq!(progress_now(&mut account).await, None);
    assert_eq!(starts(&script), 0);
    assert_eq!(private.activity(), before);
    assert_eq!(stage.activity(), (0, 0));
    account.close(Instant::now(), Instant::now()).await;
}

fn marked(request: u64) -> (ControlToBrain, Vec<u8>) {
    let marker = ControlToBrain::Connection(ConnectionOp::SubmitAnthropicKey { request });
    let bytes =
        kumochi_protocol::frame::encode(&marker, kumochi_protocol::frame::Pipe::Control).unwrap();
    (marker, bytes)
}

async fn read(bytes: &[u8], intercept: &Intercept) -> (Ended, Vec<ControlToBrain>) {
    let (frames, mut forwarded) = tokio::sync::mpsc::channel(4);
    let mut input = bytes;
    let ended = crate::runtime::controls::read_control::<false>(
        &mut input,
        &frames,
        &std::cell::Cell::new(None),
        None,
        Some(intercept),
    )
    .await;
    let seen = std::iter::from_fn(|| forwarded.try_recv().ok().map(|(message, _)| message));
    (ended, seen.collect())
}

#[tokio::test]
async fn the_reader_takes_the_armed_frame_after_its_marker_and_reads_on() {
    let scratch = Scratch::new("private-key-reader");
    let (mut account, _, _) = seeded(&scratch).await;
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    let intercept = Intercept::new(KeyOpener::Plain);
    intercept.arm(ready(&mut account, ID).await);
    let (marker, marker_bytes) = marked(ID.request);
    let mut private = frame();
    private[HEADER_LEN + 43] = 0;
    let after = ControlToBrain::Connection(ConnectionOp::CheckAnthropicKey);
    let after_bytes =
        kumochi_protocol::frame::encode(&after, kumochi_protocol::frame::Pipe::Control).unwrap();
    let bytes = [marker_bytes.clone(), private.to_vec(), after_bytes].concat();
    assert_eq!(
        read(&bytes, &intercept).await,
        (Ended::Lost, vec![marker, after])
    );
    account.consume_key(ID).unwrap();
    assert_eq!(
        account.next_replacement().await,
        Some((ID, Outcome::Checked))
    );
    checked_get(&script);
    let replay = [marker_bytes, private.to_vec()].concat();
    assert_eq!(
        read(&replay, &intercept).await,
        (Ended::Broken("unexpected key submission"), Vec::new())
    );
    account.close(Instant::now(), Instant::now()).await;
}

#[tokio::test]
async fn a_marker_for_another_attempt_or_a_failed_open_ends_the_pair_before_any_check() {
    let scratch = Scratch::new("private-key-reader-refused");
    let (mut account, private_store, _) = seeded(&scratch).await;
    let before = private_store.activity();
    let script = peer(CATALOG);
    account
        .connections
        .use_test_transport(Transport::offline(script.clone(), 1, 0));
    let mut private = frame();
    private[HEADER_LEN + 43] = 0;

    let intercept = Intercept::new(KeyOpener::Plain);
    intercept.arm(ready(&mut account, ID).await);
    let other = [marked(2).1, private.to_vec()].concat();
    assert_eq!(
        read(&other, &intercept).await,
        (Ended::Broken("unexpected key submission"), Vec::new())
    );

    account.connections.replacement.cancel(ID);
    let refusing = Intercept::new(KeyOpener::Refusing);
    refusing.arm(ready(&mut account, request(2)).await);
    let refused = [marked(2).1, private.to_vec()].concat();
    assert_eq!(read(&refused, &refusing).await, (Ended::Lost, Vec::new()));
    assert!(
        account
            .connections
            .replacement
            .receiver(request(2))
            .is_none()
    );
    assert_eq!(progress_now(&mut account).await, None);
    // The pair's teardown ends the attempt the failed open left behind, with no one to tell.
    account.connections.replacement.session(None);
    assert_eq!(progress_now(&mut account).await, None);
    assert!(account.commit_key(request(2)).is_err());
    assert_eq!(starts(&script), 0);
    assert_eq!(private_store.activity(), before);
    account.close(Instant::now(), Instant::now()).await;
}
