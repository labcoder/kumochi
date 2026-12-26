//! A history scene preview over a live link: requested on the data pipe, read on the page reader,
//! streamed one chunk at a time against the shell's credit, and refused once a newer request
//! supersedes it.

use std::sync::Arc;

use kumochi_protocol::message::{
    MAX_PENDING_PAGES, ScenePreviewChunk, ScenePreviewPart, SceneSnapshotChunk,
};
use kumochi_scene::{Record, SceneEvent};

use super::*;
use crate::drawing::{Reply, Target, Write};

/// Smaller than the scene's stream, so it finishes only as the shell grants credit back.
const WINDOW: usize = 64 * 1024;
const THREAD: ThreadId = ThreadId(1);

/// A legal step near the record cap: one chart and eight dense series.
fn dense(index: usize) -> Arc<kumochi_scene::Step> {
    let chart = format!("chart-{index}");
    let mut put = vec![serde_json::json!({"chart":{"id":chart,"kind":"line","box":[0,0,100,100]}})];
    for series in 0..8 {
        put.push(serde_json::json!({"series":{
            "id":format!("series-{index}-{series}"),"in":chart,"data":vec![51.248_178_375_505_404;200]
        }}));
    }
    let bytes =
        serde_json::to_vec(&serde_json::json!({"step":{"id":format!("step-{index}"),"put":put}}))
            .expect("model JSON");
    let Record::Step(step) = kumochi_scene::parse_record(&bytes).expect("a legal step") else {
        panic!("a step record")
    };
    Arc::new(step)
}

/// One settled overlay scene of `steps`, cleared so history may show it.
fn settled(scratch: &Scratch, steps: &[Arc<kumochi_scene::Step>]) -> SceneId {
    let mut store = Store::open(&scratch.db()).expect("store");
    store
        .begin_turn(THREAD, Some("title"), RunId(1), "draw")
        .expect("turn");
    let header = serde_json::from_value(serde_json::json!({
        "begin": {"v":1,"scene":"history","surface":"overlay","alt":"alt"},
        "layout_version":2
    }))
    .expect("header");
    let mut target = Target::New(header);
    let mut scene = None;
    for (at, step) in steps.iter().enumerate() {
        let Reply::Step(id) = store
            .drawing_write(&Write::Step {
                thread: THREAD,
                run: RunId(1),
                clear: Vec::new(),
                target,
                revision: u32::try_from(at + 1).expect("few steps"),
                layout_version: 2,
                step: Arc::clone(step),
                protected: false,
            })
            .expect("step stored")
        else {
            panic!("a step reply")
        };
        target = Target::Existing(id);
        scene = Some(id);
    }
    let scene = scene.expect("a scene");
    store.clear_scenes(&[scene]).expect("settled");
    store
        .end_run(THREAD, RunId(1), &[], crate::store::RunEnd::Done)
        .expect("ended");
    scene
}

async fn send(shell: &mut DuplexStream, message: &DataToBrain) {
    let bytes = frame::encode(message, Pipe::Data).expect("encodes");
    shell.write_all(&bytes).await.expect("sent");
}

/// The next preview part and its frame's length, which is what the shell credits back.
async fn next_part(output: &mut DuplexStream) -> (u32, ScenePreviewPart, u32) {
    let message = timeout(PATIENCE, ipc::read::<DataToShell>(output, Pipe::Data))
        .await
        .expect("a part arrives")
        .expect("read")
        .expect("open");
    let len = frame::encode(&message, Pipe::Data).expect("encodes").len();
    let DataToShell::ScenePreview {
        request,
        thread,
        part,
    } = message
    else {
        panic!("only preview parts")
    };
    assert_eq!(thread, THREAD);
    (request, part, u32::try_from(len).expect("a frame's length"))
}

/// Reads one whole preview, crediting each part as it arrives, and returns its chunks.
async fn whole(
    shell: &mut DuplexStream,
    output: &mut DuplexStream,
    request: u32,
) -> Vec<SceneSnapshotChunk> {
    let mut chunks = Vec::new();
    let mut descriptors = Vec::new();
    let mut bytes = 0;
    loop {
        let (answered, part, len) = next_part(output).await;
        assert_eq!(answered, request);
        bytes += len;
        send(shell, &DataToBrain::Credit { bytes: len }).await;
        let ScenePreviewPart::Chunk(ScenePreviewChunk { descriptor, chunk }) = part else {
            panic!("refused")
        };
        let last = chunk.last;
        if let Some(descriptor) = descriptor {
            descriptors.push(descriptor);
        }
        chunks.push(chunk);
        if last {
            break;
        }
    }
    assert!(
        usize::try_from(bytes).expect("fits") > WINDOW,
        "the stream outgrew one window of credit"
    );
    let entries = chunks.iter().map(|chunk| chunk.events.len()).sum::<usize>();
    assert_eq!(
        descriptors
            .iter()
            .map(|d| (d.scene, d.revision, d.committed, usize::from(d.log_entries)))
            .collect::<Vec<_>>(),
        [(chunks[0].scene, 10, 10, entries)],
        "one descriptor, in chunk zero, with the stream's counts"
    );
    chunks
}

fn assert_scene(chunks: &[SceneSnapshotChunk], scene: SceneId, steps: &[Arc<kumochi_scene::Step>]) {
    assert!(chunks.len() > 1, "more than one chunk");
    for (ordinal, chunk) in chunks.iter().enumerate() {
        assert_eq!(chunk.scene, scene);
        assert_eq!(usize::from(chunk.ordinal), ordinal);
        assert_eq!(chunk.revision, 10);
        assert_eq!(chunk.header.is_some(), ordinal == 0);
        assert_eq!(chunk.last, ordinal + 1 == chunks.len());
    }
    let log: Vec<SceneEvent> = chunks
        .iter()
        .flat_map(|chunk| chunk.events.iter().cloned())
        .collect();
    let expected: Vec<SceneEvent> = steps
        .iter()
        .enumerate()
        .map(|(at, step)| SceneEvent::Step {
            revision: u32::try_from(at + 1).expect("few steps"),
            step: Arc::clone(step),
        })
        .collect();
    assert_eq!(log, expected);
}

#[test]
fn preview_carriers_never_print_drawing_content() {
    let marker = "private-preview-marker";
    let step: kumochi_scene::Step = serde_json::from_value(serde_json::json!({
        "id":"one","say":marker,
        "put":[{"shape":{"id":"object","kind":"rect","box":[0,0,1,1]}}]
    }))
    .expect("step");
    let header = serde_json::from_value(serde_json::json!({
        "begin": {"v":1,"scene":"one","surface":"overlay","alt":marker},
        "layout_version":2
    }))
    .expect("header");
    let chunks = crate::drawing::preview_chunks(
        SceneId(3),
        (1, 1),
        header,
        &[SceneEvent::Step {
            revision: 1,
            step: Arc::new(step),
        }],
    )
    .expect("chunks");
    let key = crate::coordinator::PageKey::for_tests(1, 7);
    let op = crate::coordinator::StoreOp::ReadScenePreview {
        key: key.clone(),
        thread: THREAD,
        scene: SceneId(3),
    };
    let input = Input::ScenePreviewRead {
        key: key.clone(),
        thread: THREAD,
        chunks: Ok(chunks.clone()),
    };
    let effect = crate::coordinator::Effect::ScenePreview {
        key,
        chunks: Ok(chunks.clone()),
    };
    let mut queue = DataQueue::new(1 << 20);
    let admitted = queue.admit_preview(1, 7, THREAD).expect("admitted");
    assert!(queue.dispatch_preview(&admitted));
    queue.push_preview(&admitted, Ok(chunks));
    let debug = format!("{op:?} {input:?} {effect:?} {queue:?}");
    crate::test_support::assert_no_preview(&debug, marker);
}

/// Mutations: no refusal for a superseded preview; no next chunk after a chunk's write; release
/// the slot on the first chunk's write; no refusal when the task is deleted.
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one link through a stream, a supersede and a delete"
)]
async fn a_settled_scene_streams_against_credit_and_a_newer_request_refuses_the_older() {
    let scratch = Scratch::new("scene-preview");
    let steps: Vec<_> = (0..10).map(dense).collect();
    let scene = settled(&scratch, &steps);
    let mut brain = test_support::brain(&scratch, "");
    let queue = RefCell::new(DataQueue::new(WINDOW));
    let (ready, room) = (Notify::new(), Notify::new());
    let (out, mut control) = mpsc::channel(64);
    let (controls_tx, mut controls) = mpsc::channel(64);
    let (turns_tx, mut turns) = mpsc::channel(MAX_PENDING_TURNS);
    let (pages_tx, mut pages) = mpsc::channel(MAX_PENDING_PAGES);
    let (mut input, mut shell) = tokio::io::duplex(DUPLEX_BUFFER);
    let (mut writing, mut output) = tokio::io::duplex(DUPLEX_BUFFER);
    let mut tap = Tap::from_env();
    let link = Link::new(&out, &queue, &ready, &mut tap);
    let core = brain.core::<false>(
        &mut controls,
        &mut turns,
        &mut pages,
        &room,
        link,
        None,
        None::<std::pin::Pin<&mut std::future::Pending<()>>>,
    );
    let uploads = crate::runtime::hold::Uploads::default();
    let reader = super::super::read_data::<false>(
        &mut input, &turns_tx, &pages_tx, &queue, &ready, 0, None, &uploads, None, None,
    );
    let writer = super::super::write_data(&mut writing, &queue, &ready, &room);
    let client = async {
        let ask = |request, scene| DataToBrain::ScenePreviewRequest {
            request,
            thread: THREAD,
            scene,
        };
        send(&mut shell, &ask(1, scene)).await;
        let first = whole(&mut shell, &mut output, 1).await;
        assert_scene(&first, scene, &steps);

        // Uncredited, the second can't finish before the third supersedes it.
        send(&mut shell, &ask(2, scene)).await;
        let (request, part, _) = next_part(&mut output).await;
        assert_eq!(request, 2);
        assert!(matches!(part, ScenePreviewPart::Chunk(part) if part.chunk.ordinal == 0));
        send(&mut shell, &ask(3, scene)).await;
        let mut ordinal = 0;
        loop {
            let (request, part, len) = next_part(&mut output).await;
            assert_eq!(request, 2, "the older preview ends before the newer starts");
            send(&mut shell, &DataToBrain::Credit { bytes: len }).await;
            match part {
                ScenePreviewPart::Refused => break,
                ScenePreviewPart::Chunk(ScenePreviewChunk { chunk, .. }) => {
                    ordinal += 1;
                    assert_eq!(chunk.ordinal, ordinal);
                    assert!(!chunk.last, "never finished");
                }
            }
        }
        let third = whole(&mut shell, &mut output, 3).await;
        assert_scene(&third, scene, &steps);

        send(&mut shell, &ask(4, SceneId(scene.0 + 1))).await;
        let (request, part, len) = next_part(&mut output).await;
        assert_eq!((request, part), (4, ScenePreviewPart::Refused));
        send(&mut shell, &DataToBrain::Credit { bytes: len }).await;

        // Deleting the task ends its preview mid-stream with one refusal.
        send(&mut shell, &ask(5, scene)).await;
        let (request, part, len) = next_part(&mut output).await;
        assert_eq!(request, 5);
        assert!(matches!(part, ScenePreviewPart::Chunk(part) if part.chunk.ordinal == 0));
        let delete = ControlToBrain::DeleteThread {
            thread: THREAD,
            after_turns: 0,
            resend: false,
        };
        controls_tx.send((delete, 0)).await.expect("delete sent");
        timeout(PATIENCE, async {
            loop {
                let bytes = control.recv().await.expect("open");
                if matches!(
                    frame::decode(&bytes[frame::HEADER_LEN..]).expect("decode"),
                    ControlToShell::ThreadDeleted { thread: THREAD, .. }
                ) {
                    break;
                }
            }
        })
        .await
        .expect("the delete is answered");
        send(&mut shell, &DataToBrain::Credit { bytes: len }).await;
        loop {
            let (request, part, len) = next_part(&mut output).await;
            assert_eq!(request, 5);
            send(&mut shell, &DataToBrain::Credit { bytes: len }).await;
            match part {
                ScenePreviewPart::Refused => break,
                ScenePreviewPart::Chunk(part) => assert!(!part.chunk.last, "never finished"),
            }
        }
        timeout(PATIENCE, async {
            while queue.borrow().has_reads() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("every slot is released by its terminal's write");
    };
    tokio::select! {
        ended = core => panic!("core ended {ended:?}"),
        ended = reader => panic!("reader ended {ended:?}"),
        ended = writer => panic!("writer ended {ended:?}"),
        () = client => {}
    }
    brain.close().await;
}
