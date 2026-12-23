use std::sync::Arc;

use kumochi_protocol::message::{
    DataToBrain, DataToShell, PageEvent, PageEventKind, RunId, SceneDescriptorV1, SceneHeader,
    SceneId, ScenePreviewChunk, ScenePreviewPart, SceneSnapshotChunk, ThreadId,
};
use kumochi_scene::{
    Begin, SceneEvent, Step, WireId,
    record::{Start, Surface, Version},
    text::Bounded,
};

use super::{DrawingKey, Preview, Threads};

const THREAD: ThreadId = ThreadId(3);
const SCENE: SceneId = SceneId(7);

/// The chat history of `THREAD`, connected, naming `SCENE`'s drawing.
fn named() -> Threads {
    named_pair().1
}

/// [`named`], with the Tasks history sharing its reads.
fn named_pair() -> (Threads, Threads) {
    let (browse, mut chat) = Threads::bounded_pair();
    chat.connected();
    chat.show_for(Some(THREAD));
    chat.events = vec![marker(SCENE)];
    (browse, chat)
}

/// The drawing marker a history page carries for `scene`.
fn marker(scene: SceneId) -> PageEvent {
    PageEvent {
        id: kumochi_protocol::message::EventId(1),
        created_ms: 0,
        run: Some(RunId(1)),
        kind: PageEventKind::NoVisual { scene },
        text: String::new(),
        cut: false,
        written: false,
    }
}

/// The preview requests the history's pump sends now.
fn previews(threads: &mut Threads) -> Vec<(u32, ThreadId, SceneId)> {
    let requests = threads.pump_requests().into_iter();
    let previews = requests.filter_map(|request| match request {
        DataToBrain::ScenePreviewRequest {
            request,
            thread,
            scene,
        } => Some((request, thread, scene)),
        _ => None,
    });
    previews.collect()
}

fn state(threads: &Threads) -> Option<Preview> {
    threads.drawing_preview(SCENE).map(|(preview, _)| preview)
}

fn ask(threads: &mut Threads) -> u32 {
    assert!(threads.ask_drawing(SCENE), "the named drawing is asked for");
    let [(request, THREAD, SCENE)] = previews(threads)[..] else {
        panic!("the pump sends the ask");
    };
    request
}

fn pending(threads: &Threads) -> Vec<u32> {
    let reads = threads.reads.borrow();
    reads.pending.iter().map(|slot| slot.request).collect()
}

fn whole(request: u32, thread: ThreadId) -> DataToShell {
    let header = SceneHeader {
        begin: Begin {
            v: Version::V1,
            scene: WireId::try_from("stored".to_owned()).expect("id"),
            surface: Surface::Overlay,
            size: None,
            title: None,
            alt: "stored".to_owned().try_into().expect("alt"),
            others: kumochi_scene::Others::Clear,
            display: None,
        },
        layout_version: 1,
    };
    let step = SceneEvent::Step {
        revision: 1,
        step: Arc::new(Step {
            id: WireId::try_from("step".to_owned()).expect("id"),
            say: None,
            put: Bounded::default(),
            set: Bounded::default(),
            remove: Bounded::default(),
            start: Start::default(),
        }),
    };
    DataToShell::ScenePreview {
        request,
        thread,
        part: ScenePreviewPart::Chunk(ScenePreviewChunk {
            descriptor: Some(SceneDescriptorV1::new(SCENE, 1, 1, 1).expect("descriptor")),
            chunk: SceneSnapshotChunk {
                scene: SCENE,
                revision: 1,
                ordinal: 0,
                header: Some(header),
                events: Bounded::new(vec![step]).expect("events"),
                last: true,
            },
        }),
    }
}

fn refused(request: u32) -> DataToShell {
    DataToShell::ScenePreview {
        request,
        thread: THREAD,
        part: ScenePreviewPart::Refused,
    }
}

/// A drawing is asked for only while connected and named by the open history, once while its
/// ask stands, and again after it was refused, each ask with its own id and none active once
/// refused. Mutations: skip the named check; ask twice; keep the slot after a refusal; count an
/// unavailable ask active; reuse an id.
#[test]
fn a_drawing_the_history_names_is_asked_for_once_while_its_ask_stands() {
    let mut offline = named();
    offline.disconnected();
    assert!(!offline.ask_drawing(SCENE), "not connected");
    let mut threads = named();
    assert!(!threads.ask_drawing(SceneId(8)), "not named");
    assert_eq!(state(&threads), None);
    let request = ask(&mut threads);
    assert_eq!(state(&threads), Some(Preview::Asking));
    let first = threads.drawing_ask().expect("an active ask");
    assert_eq!(
        threads.drawing_preview(SCENE),
        Some((Preview::Asking, first))
    );
    assert!(!threads.ask_drawing(SCENE), "a second press");
    assert_eq!(previews(&mut threads), [], "sent once");
    assert!(pending(&threads).contains(&request));
    threads.apply(refused(request));
    assert_eq!(state(&threads), Some(Preview::Unavailable));
    assert!(!pending(&threads).contains(&request), "its slot is free");
    assert_eq!(threads.wanted_drawing(), None);
    assert_eq!(threads.drawing_ask(), None, "a refusal is no active ask");
    let again = ask(&mut threads);
    assert_ne!(again, request);
    assert_ne!(threads.drawing_ask(), Some(first), "each ask its own id");
}

/// The whole log is handed over once and stays wanted until the drawing owner fails it.
/// Mutations: hand it over twice; keep it wanted after a failure.
#[test]
fn a_whole_log_is_handed_over_once_and_wanted_until_it_fails() {
    let mut threads = named();
    let request = ask(&mut threads);
    threads.receive(whole(request, THREAD), 200);
    assert_eq!(state(&threads), Some(Preview::Ready));
    assert!(!pending(&threads).contains(&request));
    let stored = threads.take_drawing().expect("the whole log");
    assert_eq!(
        (stored.key, stored.request, stored.source.log.len()),
        (
            DrawingKey {
                thread: THREAD,
                scene: SCENE
            },
            request,
            1
        )
    );
    assert!(threads.take_drawing().is_none(), "handed over once");
    assert_eq!(threads.wanted_drawing(), Some(request));
    threads.drawing_failed(request.wrapping_add(1));
    assert_eq!(threads.wanted_drawing(), Some(request), "another request");
    threads.drawing_failed(request);
    assert_eq!(threads.wanted_drawing(), None);
    assert_eq!(state(&threads), Some(Preview::Unavailable));
}

/// Another thread's log never stands for the one asked. Mutation: skip the thread check.
#[test]
fn a_log_for_another_thread_is_unavailable() {
    let mut threads = named();
    let request = ask(&mut threads);
    threads.receive(whole(request, ThreadId(4)), 200);
    assert_eq!(state(&threads), Some(Preview::Unavailable));
    assert!(threads.take_drawing().is_none());
}

/// Switching threads, the thread's delete heard by either history, losing the connection and a
/// dismissal each end the ask; a late terminal part still frees its slot. Mutations: drop any one
/// revocation; keep the slot of a revoked ask.
#[test]
fn every_end_of_the_asks_right_revokes_it() {
    type End = fn(&mut Threads, &mut Threads);
    let ends: [(&str, End); 5] = [
        ("select", |_, t| t.select(Some(ThreadId(4)))),
        ("deleted", |_, t| t.deleted(THREAD)),
        ("deleted in Tasks", |tasks, _| tasks.deleted(THREAD)),
        ("disconnected", |_, t| t.disconnected()),
        ("dismissed", |_, t| t.dismiss_drawing()),
    ];
    for (end, revoke) in ends {
        let (mut tasks, mut threads) = named_pair();
        let request = ask(&mut threads);
        threads.receive(whole(request, THREAD), 200);
        revoke(&mut tasks, &mut threads);
        assert_eq!(threads.wanted_drawing(), None, "{end}");
        assert!(threads.take_drawing().is_none(), "{end}");
    }
    let mut threads = named();
    let request = ask(&mut threads);
    threads.dismiss_drawing();
    assert!(
        pending(&threads).contains(&request),
        "out until its terminal"
    );
    threads.apply(refused(request));
    assert!(!pending(&threads).contains(&request));
}

/// An ask holds no read slot until its pump sends it, and only its own parts end the slot it
/// then holds: a page reply for its id, or its part for a page's id, frees nothing. Mutations:
/// admit at the press; let any reply end any slot.
#[test]
fn a_preview_slot_is_claimed_when_sent_and_ended_only_by_its_own_parts() {
    let mut threads = named();
    let page = threads
        .pump_requests()
        .into_iter()
        .find_map(|request| match request {
            DataToBrain::PageRequest { request, .. } => Some(request),
            _ => None,
        })
        .expect("the open history's page");
    assert!(threads.ask_drawing(SCENE));
    assert_eq!(pending(&threads), [page], "an unsent ask holds no slot");
    let [(request, ..)] = previews(&mut threads)[..] else {
        panic!("the pump sends the ask");
    };
    assert_eq!(pending(&threads), [page, request]);
    threads.receive(refused(page), 20);
    threads.receive(DataToShell::PageFailed { request }, 20);
    assert_eq!(pending(&threads), [page, request], "another kind's reply");
    assert_eq!(state(&threads), Some(Preview::Asking));
    threads.receive(refused(request), 20);
    assert_eq!(pending(&threads), [page]);
}

/// A Latest page can replace the row naming the drawing while the ask waits for a read slot,
/// without changing the visit or thread, so the send re-checks it: nothing is sent and the ask
/// is revoked. Mutation: trust the press-time check.
#[test]
fn an_ask_whose_row_was_replaced_before_its_slot_sends_nothing() {
    let mut threads = named();
    assert!(threads.ask_drawing(SCENE));
    threads.events = vec![marker(SceneId(9))];
    assert_eq!(previews(&mut threads), [], "the row is gone");
    assert_eq!(threads.drawing_ask(), None, "the ask is revoked");
}
