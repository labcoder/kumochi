//! A history scene preview in the data queue: one chunk queued at a time, its slot held until its
//! terminal is written, and one refusal for a preview a newer request or a revoke ends.

use std::sync::Arc;
use std::time::Instant;

use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::message::{
    DataToShell, SceneId, ScenePreviewPart, SceneSnapshotChunk, ThreadId,
};
use kumochi_scene::SceneEvent;
use kumochi_scene::text::Bounded;

use super::DataQueue;

const T: ThreadId = ThreadId(4);
const U: ThreadId = ThreadId(5);

/// A scene of `count` one-step chunks, its header in chunk 0 and `last` on the final one.
fn chunks(count: u16) -> Vec<SceneSnapshotChunk> {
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
        .collect()
}

/// The next frame, written, as its request and part.
fn next(queue: &mut DataQueue) -> Option<(u32, ThreadId, ScenePreviewPart)> {
    let bytes = queue.pop(Instant::now())?;
    queue.wrote();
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
    let key = queue.admit_preview(1, 5, T).expect("admitted");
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
    assert_eq!(key.control.check(), Err(crate::recall::Error::Ended));
}

/// Mutations: no refusal when a newer request supersedes; a second refusal after the chunk being
/// written; a refusal beside a last chunk already being written.
#[test]
fn a_newer_request_or_a_thread_revoke_refuses_an_unfinished_preview_once() {
    let mut queue = DataQueue::new(1 << 20);
    let first = queue.admit_preview(1, 1, T).expect("admitted");
    queue.push_preview(&first, Ok(chunks(3)));
    let writing = queue.pop(Instant::now()).expect("chunk 0 is being written");
    assert!(!writing.is_empty());
    let second = queue.admit_preview(1, 2, T).expect("a newer request");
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

    let last = queue.admit_preview(1, 3, T).expect("admitted");
    queue.push_preview(&last, Ok(chunks(1)));
    let writing = queue
        .pop(Instant::now())
        .expect("the last chunk is being written");
    assert!(!writing.is_empty());
    queue.retire_previews(|_| true);
    assert_eq!(
        queue.frames_for_tests(),
        0,
        "its terminal is already going out"
    );
    queue.wrote();
    assert!(!queue.has_reads());

    let pending = queue.admit_preview(2, 4, T).expect("admitted");
    queue.end_reads();
    assert_eq!(pending.control.check(), Err(crate::recall::Error::Ended));
}

#[test]
fn a_failed_or_empty_read_is_refused() {
    for read in [Err(()), Ok(Vec::new())] {
        let mut queue = DataQueue::new(1 << 20);
        let key = queue.admit_preview(1, 6, U).expect("admitted");
        queue.push_preview(&key, read);
        assert_eq!(next(&mut queue), Some((6, U, ScenePreviewPart::Refused)));
        assert!(!queue.has_reads());
    }
}
