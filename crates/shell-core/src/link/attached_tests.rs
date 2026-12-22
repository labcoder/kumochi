use std::io;

use async_channel::bounded;
use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::message::{
    ConnectionKind, DataToBrain, Incarnation, MAX_IMAGE_BYTES, MAX_IMAGE_CHUNK, ModelSlug,
    ScreenChoice, ScreenRecipient,
};

use super::attached::Attached;
use super::reader::DataEnd;
use super::{DataOut, LinkHandle, SendDenied, Session, write_data};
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
    let attached = Attached::new(submit, sealed_of(image)).expect("an attached submit");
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
