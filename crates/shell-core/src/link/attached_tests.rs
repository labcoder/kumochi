use std::io;

use async_channel::bounded;
use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::message::{
    AccountOp, AppName, ConnectionKind, ConnectionOp, ControlToBrain, DataToBrain, Effort,
    ImageBytes, Incarnation, MAX_IMAGE_BYTES, MAX_IMAGE_CHUNK, ModelChoice, ModelSlug,
    ScreenChoice, ScreenRecipient, SettingsOp,
};
use zeroize::Zeroizing;

use super::attached::{Attached, Guarded};
use super::reader::DataEnd;
use super::{DataOut, LinkHandle, Outgoing, SendDenied, Session, write_data};
use crate::attach::sealed_of;

fn submit(turn: u32, text: &str) -> DataToBrain {
    DataToBrain::TextSubmit {
        turn,
        screen: ScreenChoice::Attached(ScreenRecipient {
            connection: ConnectionKind::ChatGpt,
            slug: ModelSlug::new("synthetic-model").expect("a slug"),
        }),
        thread: None,
        text: text.into(),
    }
}

/// Bytes whose value depends on their place, so a lost, repeated or swapped part shows.
fn jpeg(len: usize) -> Vec<u8> {
    (0..=250).cycle().take(len).collect()
}

fn item(submit: DataToBrain, image: &[u8]) -> DataOut {
    let attached = Attached::new(submit.into(), sealed_of(image)).expect("an attached submit");
    DataOut::Attached(Some(Box::new(attached)))
}

/// What the writer sends of `items` queued ahead of it, and how it ended.
fn written(writer: impl io::Write, items: Vec<DataOut>) -> DataEnd {
    let link = LinkHandle::detached();
    let session = Session::detached(1, Incarnation(1));
    let (send, queue) = bounded(items.len());
    for item in items {
        send.try_send(item).expect("room");
    }
    drop(send);
    write_data::<false>(writer, &queue, &session.io, &link.shared, || true)
}

fn frames(mut wire: &[u8]) -> Vec<DataToBrain> {
    std::iter::from_fn(|| frame::read(&mut wire, Pipe::Data).expect("whole frames")).collect()
}

/// Mutations: drop the last chunk; number the chunks' turn apart; send the submit first.
#[test]
fn an_attached_turn_is_its_image_in_chunks_then_its_submit() {
    for (len, chunks) in [
        (1, vec![1]),
        (MAX_IMAGE_CHUNK, vec![MAX_IMAGE_CHUNK]),
        (MAX_IMAGE_CHUNK + 1, vec![MAX_IMAGE_CHUNK, 1]),
        (
            MAX_IMAGE_BYTES,
            [
                vec![MAX_IMAGE_CHUNK; 10],
                vec![MAX_IMAGE_BYTES - 10 * MAX_IMAGE_CHUNK],
            ]
            .concat(),
        ),
    ] {
        let image = jpeg(len);
        let mut wire = Vec::new();
        let end = written(&mut wire, vec![item(submit(7, "look"), &image)]);
        assert_eq!(end, DataEnd::Drained);
        let sent = frames(&wire);
        let Some((DataToBrain::ImageBegin { turn: 7, len: told }, rest)) = sent.split_first()
        else {
            panic!("it begins the upload");
        };
        assert_eq!(usize::try_from(*told), Ok(len));
        let Some((last, parts)) = rest.split_last() else {
            panic!("it ends in the submit");
        };
        assert!(*last == submit(7, "look"), "the submit is last");
        let parts: Vec<&[u8]> = (parts.iter())
            .map(|part| match part {
                DataToBrain::ImageChunk { turn: 7, bytes } => bytes.0.as_slice(),
                part => panic!("{part:?}"),
            })
            .collect();
        assert_eq!(
            parts.iter().map(|part| part.len()).collect::<Vec<_>>(),
            chunks
        );
        assert!(parts.concat() == image, "the image's own bytes, in order");
    }
}

/// Takes `left` writes, then fails.
struct Breaks {
    left: usize,
    wire: Vec<u8>,
}

impl io::Write for &mut Breaks {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(left) = self.left.checked_sub(1) else {
            self.left = usize::MAX;
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        self.left = left;
        self.wire.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Mutation: let the writer go on, as it does past any other message it can't encode.
#[test]
fn nothing_follows_part_of_an_attached_turn() {
    let next = || DataOut::Submit(DataToBrain::ImageAbort { turn: 9 });
    let image = jpeg(MAX_IMAGE_CHUNK + 1);

    // A writer that would take more after its one failure.
    let mut pipe = Breaks {
        left: 2,
        wire: Vec::new(),
    };
    let end = written(&mut pipe, vec![item(submit(7, "look"), &image), next()]);
    assert_eq!(end, DataEnd::Failed);
    assert_eq!(frames(&pipe.wire).len(), 2, "the begin and one chunk");

    // Words past the frame's cap, which `Runs` refuses before they're queued.
    let long = "x".repeat(Pipe::Data.max_payload());
    let mut wire = Vec::new();
    let end = written(&mut wire, vec![item(submit(7, &long), &image), next()]);
    assert_eq!(end, DataEnd::Partial);
    assert_eq!(frames(&wire).len(), 3, "the upload, and nothing after it");
}

/// Mutation: let `send_data` queue an attached submit.
#[test]
fn an_attached_submit_goes_only_with_its_image_and_an_image_only_with_one() {
    let (link, sent) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    assert_eq!(
        link.send_data(&session, submit(1, "look")),
        Err(SendDenied::Busy)
    );
    let plain = DataToBrain::TextSubmit {
        turn: 1,
        screen: ScreenChoice::None,
        thread: None,
        text: "look".into(),
    };
    let (denied, image) = link
        .send_attached(&session, plain, sealed_of(&[1, 2, 3]))
        .expect_err("a plain turn names no image");
    assert_eq!((denied, image.jpeg()), (SendDenied::Busy, &[1, 2, 3][..]));
    assert!(sent.try_recv().is_err());

    link.send_attached(&session, submit(1, "look"), image)
        .expect("it goes");
    let sent: Vec<_> = std::iter::from_fn(|| sent.try_recv().ok()).collect();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[2], submit(1, "look"));
}

/// Words sent on with an image go as any attached submit does: with it, never without. Mutations:
/// let `send_data` queue one; refuse it its image.
#[test]
fn an_attached_submit_whose_words_were_sent_on_goes_only_with_its_image() {
    let (link, sent) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let submit = DataToBrain::TextSubmit {
        turn: 1,
        screen: ScreenChoice::AttachedSentOn(ScreenRecipient {
            connection: ConnectionKind::ChatGpt,
            slug: ModelSlug::new("synthetic-model").expect("a slug"),
        }),
        thread: None,
        text: "look".into(),
    };
    assert_eq!(
        link.send_data(&session, submit.clone()),
        Err(SendDenied::Busy)
    );
    link.send_attached(&session, submit.clone(), sealed_of(&[1, 2, 3]))
        .expect("it goes");
    let sent: Vec<_> = std::iter::from_fn(|| sent.try_recv().ok()).collect();
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[2], submit);
}

#[test]
fn a_queued_attached_turn_prints_neither_words_nor_image() {
    let printed = format!(
        "{:?}",
        item(submit(7, "synthetic-words"), b"synthetic-image")
    );
    assert!(!printed.contains("synthetic"), "{printed}");
    let bytes = format!("{:?}", b"synthetic-image");
    assert!(!printed.contains(&bytes[1..bytes.len() - 1]), "{printed}");
}

/// An attached turn the brain hasn't answered is taken back ahead of anything that could put
/// another sign-in behind its model, a key's replacement and a key check among them; a model write
/// leaves it be. Mutations: tell the change first; leave the erase or the key check out.
#[test]
fn an_account_change_first_takes_back_the_attached_turn_on_its_way() {
    let erase = ControlToBrain::EraseProfile {
        request: 1,
        remove_models: false,
    };
    let changes = [
        ControlToBrain::AccountOp(AccountOp::SignIn),
        ControlToBrain::AccountOp(AccountOp::SignOut),
        ControlToBrain::Connection(ConnectionOp::CommitAnthropicKey { request: 1 }),
        ControlToBrain::Connection(ConnectionOp::CheckAnthropicKey),
        ControlToBrain::Connection(ConnectionOp::DisconnectClaudeCode),
        erase,
    ];
    let model = ControlToBrain::Settings(SettingsOp::SetDefaultModel(ModelChoice {
        model: ModelSlug::new("synthetic-model").expect("a slug"),
        effort: Effort::Low,
        connection: ConnectionKind::ChatGpt,
    }));
    let withdraw = ControlToBrain::WithdrawAttached { turn: 7 };
    for change in changes {
        let (mut link, _sent) = LinkHandle::recording();
        let told = link.record_controls();
        let told = || std::iter::from_fn(|| told.try_recv().ok()).collect::<Vec<_>>();
        let session = Session::detached(1, Incarnation(1));
        link.send_attached(&session, submit(7, "look"), sealed_of(&[1, 2, 3]))
            .expect("it goes");
        assert!(link.send_control(&session, model.clone()));
        assert_eq!(told(), std::slice::from_ref(&model));
        assert!(link.send_control(&session, change.clone()));
        assert_eq!(told(), [withdraw.clone(), change]);
    }
}

/// Only its own pair's turn, and only until the brain answers it or a later one. Mutations: let an
/// earlier turn's answer clear it; let another pair's change take it back.
#[test]
fn an_answered_attached_turn_is_left_to_the_brain() {
    let (mut link, _sent) = LinkHandle::recording();
    let told = link.record_controls();
    let session = Session::detached(1, Incarnation(1));
    let change = || ControlToBrain::AccountOp(AccountOp::SignOut);
    let takes_back = |session: &Session| {
        assert!(link.send_control(session, change()));
        let first = told.try_recv().expect("told");
        let withdrawn = first == ControlToBrain::WithdrawAttached { turn: 7 };
        if withdrawn {
            assert_eq!(told.try_recv(), Ok(change()));
        } else {
            assert_eq!(first, change());
        }
        withdrawn
    };
    for answered in [7, 8] {
        link.send_attached(&session, submit(7, "look"), sealed_of(&[1, 2, 3]))
            .expect("it goes");
        link.shared.unnamed.answered(1, 6);
        link.shared.unnamed.answered(2, 7);
        assert!(!takes_back(&Session::detached(2, Incarnation(1))));
        assert!(takes_back(&session));
        link.shared.unnamed.answered(1, answered);
        assert!(!takes_back(&session));
    }
}

/// The longest chunk frame is written in the allocation that was kept out of crash dumps: growing
/// would move it to one that isn't. Mutation: leave out the room for the frame's own bytes.
#[test]
fn the_longest_chunk_frame_fits_its_guarded_buffer() {
    let mut guarded = Guarded::for_frames();
    let (start, room) = (guarded.bytes.as_ptr(), guarded.bytes.capacity());
    let bytes = ImageBytes(Zeroizing::new(jpeg(MAX_IMAGE_CHUNK)));
    let chunk = DataToBrain::ImageChunk {
        turn: u32::MAX,
        bytes,
    };
    frame::encode_into(&chunk, Pipe::Data, &mut guarded.bytes).expect("encodes");
    assert!(guarded.bytes.len() > MAX_IMAGE_CHUNK);
    assert_eq!(
        (guarded.bytes.as_ptr(), guarded.bytes.capacity()),
        (start, room)
    );
}

fn plain(turn: u32) -> DataToBrain {
    DataToBrain::TextSubmit {
        turn,
        screen: ScreenChoice::None,
        thread: None,
        text: "look".into(),
    }
}

fn from_notes(message: DataToBrain) -> Outgoing {
    let app = AppName::new("Notes").expect("a name");
    Outgoing::linked(message, Some(app))
}

fn notes(turn: u32) -> DataToBrain {
    let app = AppName::new("Notes").expect("a name");
    DataToBrain::TaskApp { turn, app }
}

/// The name goes directly before the turn's submit, after its upload, so an upload cut short has
/// named nothing. Mutations: write the name first, or after the submit.
#[test]
fn a_linked_turns_app_goes_directly_before_its_submit() {
    let linked = || {
        let sealed = sealed_of(&jpeg(3));
        let attached = Attached::new(from_notes(submit(7, "look")), sealed).expect("attached");
        DataOut::Attached(Some(Box::new(attached)))
    };
    let mut wire = Vec::new();
    assert_eq!(written(&mut wire, vec![linked()]), DataEnd::Drained);
    let [
        DataToBrain::ImageBegin { turn: 7, len: 3 },
        DataToBrain::ImageChunk { turn: 7, .. },
        name,
        last,
    ] = &frames(&wire)[..]
    else {
        panic!("an upload, a name and a submit");
    };
    assert_eq!((name, last), (&notes(7), &submit(7, "look")));

    let mut pipe = Breaks {
        left: 2,
        wire: Vec::new(),
    };
    assert_eq!(written(&mut pipe, vec![linked()]), DataEnd::Failed);
    let sent = frames(&pipe.wire);
    assert_eq!(sent.len(), 2);
    assert!(!sent.contains(&notes(7)), "a cut upload names no app");
}

/// Mutation: let the writer go on after a name whose turn it couldn't write.
#[test]
fn nothing_follows_an_app_whose_turn_failed() {
    let linked = |text: String| {
        let message = DataToBrain::TextSubmit {
            turn: 7,
            screen: ScreenChoice::None,
            thread: None,
            text: text.as_str().into(),
        };
        DataOut::Linked(Box::new([notes(7), message]))
    };
    let mut wire = Vec::new();
    let items = vec![linked("look".into()), DataOut::Submit(plain(8))];
    assert_eq!(written(&mut wire, items), DataEnd::Drained);
    assert_eq!(frames(&wire), [notes(7), plain(7), plain(8)]);

    let long = "x".repeat(Pipe::Data.max_payload());
    let mut wire = Vec::new();
    let items = vec![linked(long), DataOut::Submit(plain(7))];
    assert_eq!(written(&mut wire, items), DataEnd::Partial);
    assert_eq!(frames(&wire), [notes(7)]);
}

/// A linked send the link refuses, with an image or without, leaves nothing for the turn that takes
/// its number. Mutation: queue the name by itself, ahead of its turn.
#[test]
fn a_refused_linked_turn_names_no_app_for_the_next_of_its_number() {
    use std::sync::atomic::Ordering;
    let (link, sent) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    session.alive.store(false, Ordering::Release);
    let (denied, _) = link
        .send_attached(
            &session,
            from_notes(submit(1, "look")),
            sealed_of(&[1, 2, 3]),
        )
        .expect_err("closed");
    assert_eq!(denied, SendDenied::Offline);
    assert_eq!(
        link.send_data(&session, from_notes(plain(1))),
        Err(SendDenied::Offline)
    );
    session.alive.store(true, Ordering::Release);
    assert_eq!(link.send_data(&session, plain(1)), Ok(()));
    assert_eq!(link.send_data(&session, from_notes(plain(2))), Ok(()));
    let sent: Vec<_> = std::iter::from_fn(|| sent.try_recv().ok()).collect();
    assert_eq!(sent, [plain(1), notes(2), plain(2)]);
}
