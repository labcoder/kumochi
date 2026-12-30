use super::*;
use kumochi_protocol::key_submission::{Binding, FRAME_LEN};
use kumochi_protocol::message::{Incarnation, IssueSession};
use std::time::Duration;

impl LinkHandle {
    pub(crate) fn owe_test_erase(&self, session: &Session) {
        self.shared.erase_owed.owe(session.generation(), 1).unwrap();
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn write_test_submission(control: PipeClient) {
        use crate::link::{Attempt, Outbox, write_control};
        use std::sync::Arc;

        let link = Self::detached();
        let mut session = Session::detached(1, Incarnation(7));
        Arc::get_mut(&mut session.io).unwrap().link = Arc::downgrade(&link.shared);
        let (out, queue) = async_channel::bounded(3);
        let (data, _data) = async_channel::bounded(1);
        let pipe = Arc::new(control);
        *link.shared.outbox.lock().unwrap() = Some(Outbox {
            generation: 1,
            control: out,
            data,
            pipe: Arc::clone(&pipe),
            submits: 0.into(),
            queued_input: QueuedInput::default(),
            closing: Arc::default(),
        });
        let key = pending();
        assert!(link.queue_key(&session, key.request, key.by, key.frame));
        let cancel =
            ControlToBrain::Connection(ConnectionOp::CancelAnthropicKeyCheck { request: 1 });
        assert!(link.send_control(&session, cancel));
        assert!(queue.close());
        write_control::<false>(&pipe, &queue, &Attempt::default(), &link.shared, None);
        assert!(!pipe.is_aborted());
    }
}

fn pending() -> Pending {
    Pending {
        request: 1,
        by: Instant::now() + Duration::from_secs(30),
        frame: Lent::prepared(),
    }
}

#[test]
fn one_marker_then_one_bound_frame_before_cancel() {
    let (out, queue) = async_channel::bounded(3);
    let mut input = QueuedInput::default();
    let key = pending();
    let by = key.by;
    assert!(key.queue(&mut input, &out));
    assert!(!pending().queue(&mut input, &out));
    let cancel = ControlToBrain::Connection(ConnectionOp::CancelAnthropicKeyCheck { request: 1 });
    out.try_send(cancel.clone()).unwrap();
    let marker = queue.try_recv().unwrap();
    assert_eq!(
        marker,
        ControlToBrain::Connection(ConnectionOp::SubmitAnthropicKey { request: 1 })
    );
    let printed = format!("{input:?}");
    assert!(!printed.contains("sk-ant-"));
    assert!(!printed.contains("115, 107, 45, 97, 110, 116"));
    let mut count = 0;
    assert!(
        input
            .key
            .take()
            .unwrap()
            .write(1, &marker, |bytes, deadline| {
                assert_eq!(deadline, by);
                if count == 0 {
                    assert_eq!(bytes, frame::encode(&marker, Pipe::Control).unwrap());
                } else {
                    assert_eq!(bytes.len(), FRAME_LEN);
                    let binding = Binding::new(
                        IssueSession {
                            incarnation: Incarnation(7),
                            epoch: 1,
                        },
                        1,
                        Some(4),
                    )
                    .unwrap();
                    assert!(binding.check(&bytes[4..]).is_ok());
                }
                count += 1;
                Ok(bytes.len())
            })
    );
    assert_eq!(count, 2);
    assert_eq!(queue.try_recv().unwrap(), cancel);
    assert!(queue.is_empty());
}

#[test]
fn queue_rejection_releases_the_slot_and_a_partial_or_expired_write_fails_closed() {
    let (out, queue) = async_channel::bounded(1);
    let mut input = QueuedInput::default();
    let marker = ControlToBrain::Connection(ConnectionOp::SubmitAnthropicKey { request: 1 });
    out.try_send(ControlToBrain::Pong).unwrap();
    assert!(!pending().queue(&mut input, &out));
    assert!(input.key.is_none());
    drop(queue);
    assert!(!pending().queue(&mut input, &out));
    assert!(input.key.is_none());
    let mut expired = pending();
    expired.by = Instant::now();
    assert!(!expired.write(1, &marker, |_, _| panic!("late write")));
    assert!(!pending().write(2, &marker, |_, _| panic!("wrong attempt")));
    for stop in [1, 2] {
        let mut calls = 0;
        assert!(!pending().write(1, &marker, |bytes, _| {
            calls += 1;
            Ok(bytes.len() - usize::from(calls == stop))
        }));
        assert_eq!(calls, stop);
    }
}
