//! A history scene preview in the data queue: one chunk queued at a time, its slot held until its
//! terminal is written, and one refusal for a preview a newer request or a revoke ends.

use std::sync::Arc;
use std::time::Instant;

use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::message::{
    DataToShell, RunId, SceneDescriptorV1, SceneId, ScenePreviewChunk, ScenePreviewPart,
    SceneSnapshotChunk, ThreadId,
};
use kumochi_scene::SceneEvent;
use kumochi_scene::text::Bounded;

use super::super::DATA_CAP;
use super::{DataQueue, Owner};

const T: ThreadId = ThreadId(4);
const U: ThreadId = ThreadId(5);

/// A preview admitted and taken by the core, as the reader and core do for each request.
fn admitted(
    queue: &mut DataQueue,
    epoch: u64,
    request: u32,
    thread: ThreadId,
) -> Option<crate::coordinator::PageKey> {
    let key = queue.admit_preview(epoch, request, thread)?;
    assert!(queue.dispatch_preview(&key));
    Some(key)
}

/// A scene of `count` one-step chunks, its header and descriptor in chunk 0 and `last` on the
/// final one.
fn chunks(count: u16) -> Vec<ScenePreviewChunk> {
    let descriptor =
        SceneDescriptorV1::new(SceneId(9), count.into(), count.into(), count).expect("descriptor");
    (0..count)
        .map(|ordinal| {
            let revision = u32::from(ordinal) + 1;
            let step = serde_json::from_value(serde_json::json!({
                "id": format!("s{revision}"),
                "put": [{"shape": {"id": format!("o{revision}"), "kind": "rect", "box": [0, 0, 1, 1]}}]
            }))
            .expect("step");
            SceneSnapshotChunk {
                scene: SceneId(9),
                revision: u32::from(count),
                ordinal,
                header: (ordinal == 0).then(|| {
                    serde_json::from_value(serde_json::json!({
                        "begin": {"v": 1, "scene": "one", "surface": "overlay", "alt": "alt"},
                        "layout_version": 2
                    }))
                    .expect("header")
                }),
                events: Bounded::new(vec![SceneEvent::Step {
                    revision,
                    step: Arc::new(step),
                }])
                .expect("events"),
                last: ordinal + 1 == count,
            }
            .checked()
            .expect("chunk")
        })
        .map(|chunk: SceneSnapshotChunk| {
            ScenePreviewChunk::new((chunk.ordinal == 0).then_some(descriptor), chunk)
                .expect("preview chunk")
        })
        .collect()
}

/// The next frame, written, as its request and part; the core then feeds an owed chunk.
fn next(queue: &mut DataQueue) -> Option<(u32, ThreadId, ScenePreviewPart)> {
    let bytes = queue.pop(Instant::now())?;
    queue.wrote();
    queue.feed_owed();
    match frame::read::<DataToShell>(&mut bytes.as_slice(), Pipe::Data) {
        Ok(Some(DataToShell::ScenePreview {
            request,
            thread,
            part,
        })) => Some((request, thread, part)),
        other => panic!("not a preview part: {other:?}"),
    }
}

/// Mutations: queue every chunk at once; release the slot on any chunk's write.
#[test]
fn a_preview_queues_one_chunk_at_a_time_and_holds_its_slot_until_its_terminal_is_written() {
    let mut queue = DataQueue::new(1 << 20);
    let key = admitted(&mut queue, 1, 5, T).expect("admitted");
    let sent = chunks(3);
    queue.push_preview(&key, Ok(sent.clone()));
    for chunk in sent {
        assert_eq!(queue.frames_for_tests(), 1, "one chunk queued at a time");
        assert!(queue.has_reads(), "the slot is held until the terminal");
        assert_eq!(
            queue.admit_page(1, 5),
            None,
            "the request id is still taken"
        );
        assert_eq!(
            next(&mut queue),
            Some((5, T, ScenePreviewPart::Chunk(chunk)))
        );
    }
    assert_eq!(queue.frames_for_tests(), 0);
    assert!(!queue.has_reads(), "the last chunk's write released it");
    assert_eq!(key.control.check(), Err(crate::recall::Error::Cancelled));
}

/// Mutations: no refusal when a newer request supersedes; a second refusal after the chunk being
/// written; a refusal beside a last chunk already being written.
#[test]
fn a_newer_request_or_a_thread_revoke_refuses_an_unfinished_preview_once() {
    let mut queue = DataQueue::new(1 << 20);
    let first = admitted(&mut queue, 1, 1, T).expect("admitted");
    queue.push_preview(&first, Ok(chunks(3)));
    queue.pop(Instant::now()).expect("chunk 0 is being written");
    let second = admitted(&mut queue, 1, 2, T).expect("a newer request");
    assert!(
        first.control.check().is_err(),
        "the older read is cancelled"
    );
    queue.wrote();
    queue.push_preview(&first, Ok(chunks(3)));
    assert_eq!(next(&mut queue), Some((1, T, ScenePreviewPart::Refused)));
    assert_eq!(queue.frames_for_tests(), 0, "nothing more of the first");

    queue.revoke_thread_reads(U).expect("revoked");
    assert_eq!(queue.frames_for_tests(), 0, "another thread's revoke");
    queue.revoke_thread_reads(T).expect("revoked");
    queue.push_preview(&second, Ok(chunks(1)));
    assert_eq!(next(&mut queue), Some((2, T, ScenePreviewPart::Refused)));
    assert_eq!(next(&mut queue), None);
    assert!(!queue.has_reads());

    let last = admitted(&mut queue, 1, 3, T).expect("admitted");
    queue.push_preview(&last, Ok(chunks(1)));
    queue
        .pop(Instant::now())
        .expect("the last chunk is being written");
    queue.retire_previews(|_| true);
    assert_eq!(
        queue.frames_for_tests(),
        0,
        "its terminal is already going out"
    );
    queue.wrote();
    assert!(!queue.has_reads());

    let pending = admitted(&mut queue, 2, 4, T).expect("admitted");
    queue.end_reads();
    assert_eq!(
        pending.control.check(),
        Err(crate::recall::Error::Cancelled)
    );
}

/// Live work that fills the queue to the watermark while a chunk is written goes first: the
/// preview's next chunk is owed until the queue has room. Mutation: feed the next chunk on the
/// write, or feed an owed chunk at the watermark.
#[test]
fn a_preview_chunk_waits_behind_live_work_at_the_data_watermark() {
    let mut queue = DataQueue::new(1 << 22);
    let key = admitted(&mut queue, 1, 5, T).expect("admitted");
    let sent = chunks(2);
    queue.push_preview(&key, Ok(sent.clone()));
    queue.pop(Instant::now()).expect("chunk 0 is being written");
    queue.push(Owner::Run(RunId(1)), vec![0; DATA_CAP]);
    queue.wrote();
    assert!(queue.owes_preview());
    queue.feed_owed();
    assert_eq!(
        queue.frames_for_tests(),
        1,
        "only the live backlog is queued"
    );
    assert_eq!(
        queue.pop(Instant::now()).map(|frame| frame.len()),
        Some(DATA_CAP),
        "live work is written first"
    );
    queue.wrote();
    assert!(queue.owes_preview(), "still owed until the core feeds it");
    queue.feed_owed();
    assert!(!queue.owes_preview());
    assert_eq!(
        next(&mut queue),
        Some((5, T, ScenePreviewPart::Chunk(sent[1].clone())))
    );
    assert!(!queue.has_reads());
}

/// A Clear or an erase retiring a preview whose next chunk is owed leaves nothing owed, so the
/// core doesn't spin on it. Mutation: keep `owed` on retirement.
#[test]
fn retiring_a_preview_with_an_owed_chunk_owes_nothing_more() {
    let mut queue = DataQueue::new(1 << 22);
    let key = admitted(&mut queue, 1, 5, T).expect("admitted");
    queue.push_preview(&key, Ok(chunks(3)));
    queue.pop(Instant::now()).expect("chunk 0 is being written");
    queue.push(Owner::Run(RunId(1)), vec![0; DATA_CAP]);
    queue.wrote();
    queue.retire_previews(|thread| thread == T);
    assert!(!queue.owes_preview());
    assert!(!queue.streams_preview());
    queue.pop(Instant::now()).expect("the live backlog");
    queue.wrote();
    assert_eq!(next(&mut queue), Some((5, T, ScenePreviewPart::Refused)));
    assert!(!queue.has_reads());
}

/// A request retired before the core took its input keeps its slot until the core does, so the
/// four-place admission channel never holds more inputs than there are slots. Mutation: queue
/// the refusal at retirement.
#[test]
fn a_preview_retired_before_the_core_takes_it_holds_its_slot_until_then() {
    let mut queue = DataQueue::new(1 << 20);
    let keys: Vec<_> = (1..=4)
        .map(|request| queue.admit_preview(1, request, T).expect("admitted"))
        .collect();
    assert_eq!(queue.frames_for_tests(), 0, "no refusal before the core");
    assert_eq!(
        queue.admit_preview(1, 5, T),
        None,
        "four inputs, four slots"
    );
    assert!(
        !queue.dispatch_preview(&keys[0]),
        "a retired request isn't read"
    );
    assert_eq!(next(&mut queue), Some((1, T, ScenePreviewPart::Refused)));
    let fifth = queue
        .admit_preview(1, 5, T)
        .expect("the refusal's write freed a slot");
    for (key, request) in keys[1..].iter().zip(2..) {
        assert!(!queue.dispatch_preview(key));
        assert_eq!(
            next(&mut queue),
            Some((request, T, ScenePreviewPart::Refused))
        );
    }
    assert!(queue.dispatch_preview(&fifth), "the newest is read");
    assert_eq!(next(&mut queue), None);
}

#[test]
fn a_failed_or_empty_read_is_refused() {
    for read in [Err(()), Ok(Vec::new())] {
        let mut queue = DataQueue::new(1 << 20);
        let key = admitted(&mut queue, 1, 6, U).expect("admitted");
        queue.push_preview(&key, read);
        assert_eq!(next(&mut queue), Some((6, U, ScenePreviewPart::Refused)));
        assert!(!queue.has_reads());
    }
}
