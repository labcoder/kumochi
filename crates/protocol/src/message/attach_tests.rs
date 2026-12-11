use super::{
    AttachReason, ChunkTooLarge, IMAGE_CHUNK_MAX, ImageBytes, ImageRecipient, wipe_image_payload,
};
use crate::frame::{self, FrameError, HEADER_LEN, Pipe};
use crate::message::{ConnectionKind, ControlToShell, DataToBrain, ModelSlug, ThreadId};
use crate::tap::{Direction, Record};

fn chunk(upload: u32, bytes: &[u8]) -> DataToBrain {
    DataToBrain::ImageChunk {
        upload,
        bytes: ImageBytes::new(bytes).expect("fits a chunk"),
    }
}

fn submit(text: &str) -> DataToBrain {
    DataToBrain::TextSubmitImage {
        turn: 1,
        thread: Some(ThreadId(2)),
        text: text.into(),
        upload: 3,
        recipient: ImageRecipient {
            connection: ConnectionKind::ClaudeCode,
            slug: ModelSlug::new("m").expect("valid"),
        },
    }
}

fn payload(message: &DataToBrain) -> Vec<u8> {
    frame::encode(message, Pipe::Data).expect("fits the data pipe")[HEADER_LEN..].to_vec()
}

/// The attach messages append data tags 13 to 16 and control tag 47, and the reasons keep their
/// order. Mutations: a new variant before an old one; reorder `AttachReason`.
#[test]
fn attach_messages_append_their_tags_without_moving_older_ones() {
    let begin = DataToBrain::ImageBegin {
        upload: 1,
        turn: 2,
        len: 3,
    };
    let abort = DataToBrain::ImageAbort { upload: 5 };
    for (message, bytes) in [
        (begin, vec![13, 1, 2, 3]),
        (chunk(1, &[9, 8]), vec![14, 1, 2, 9, 8]),
        (abort, vec![15, 5]),
        (submit("a"), vec![16, 1, 1, 2, 1, b'a', 3, 2, 1, b'm']),
    ] {
        assert_eq!(payload(&message), bytes, "{message:?}");
        assert_eq!(
            frame::decode::<DataToBrain>(&bytes).expect("decodes"),
            message
        );
    }
    for (tag, reason) in [
        AttachReason::ModelCantSee,
        AttachReason::ModelChanged,
        AttachReason::TooLarge,
        AttachReason::Unreadable,
        AttachReason::Busy,
        AttachReason::NotAvailable,
    ]
    .into_iter()
    .enumerate()
    {
        let refused = ControlToShell::AttachRefused { turn: 7, reason };
        let bytes = vec![47, 7, u8::try_from(tag).expect("small")];
        assert_eq!(postcard::to_allocvec(&refused).expect("encodes"), bytes);
        assert_eq!(
            frame::decode::<ControlToShell>(&bytes).expect("decodes"),
            refused
        );
    }
}

/// A full chunk with the largest upload number is 196,617 payload bytes, under the data pipe's
/// 262,144; one byte more is refused before it's sent and when it's read. Mutations: raise the
/// chunk cap past the frame; drop the length check from either side.
#[test]
fn a_full_chunk_fits_one_data_frame_and_one_byte_more_is_refused() {
    let full = chunk(u32::MAX, &[0xA5; IMAGE_CHUNK_MAX]);
    let bytes = payload(&full);
    assert_eq!(bytes.len(), 196_617);
    assert!(bytes.len() <= Pipe::Data.max_payload());
    assert_eq!(frame::decode::<DataToBrain>(&bytes).expect("decodes"), full);

    let over = IMAGE_CHUNK_MAX + 1;
    assert_eq!(
        ImageBytes::new(&vec![0; over]),
        Err(ChunkTooLarge { len: 196_609 })
    );
    let mut forged = vec![14, 1, 0x81, 0x80, 0x0C];
    forged.resize(forged.len() + over, 0xA5);
    assert!(matches!(
        frame::decode::<DataToBrain>(&forged),
        Err(FrameError::Malformed(_))
    ));
}

/// An empty chunk is a valid frame; one cut short, or a begin missing its length, isn't.
/// Mutation: the reader pads a short chunk.
#[test]
fn empty_chunks_decode_and_truncated_or_short_frames_are_malformed() {
    assert_eq!(payload(&chunk(1, &[])), [14, 1, 0]);
    assert_eq!(
        frame::decode::<DataToBrain>(&[14, 1, 0]).expect("decodes"),
        chunk(1, &[])
    );
    for bytes in [&[14, 1, 3, 9, 8][..], &[13, 1, 2][..], &[15][..]] {
        assert!(
            matches!(
                frame::decode::<DataToBrain>(bytes),
                Err(FrameError::Malformed(_))
            ),
            "{bytes:?}"
        );
    }
}

/// Neither an image's bytes nor the words sent with it reach `Debug`, as text or as a byte list.
/// Mutation: derive `Debug` on `ImageBytes`.
#[test]
fn image_bytes_and_their_words_never_reach_debug() {
    const MARK: &str = "IMAGE-SENTINEL-4471";
    let list = format!("{:?}", MARK.as_bytes());
    let list = list.trim_start_matches('[').trim_end_matches(']');
    for message in [chunk(9, MARK.as_bytes()), submit(MARK)] {
        for shown in [format!("{message:?}"), format!("{message:#?}")] {
            assert!(!shown.contains(MARK), "{shown}");
            assert!(!shown.contains(list), "{shown}");
        }
    }
}

/// A decoded chunk's frame is zeroed, and no other frame is touched. Mutation: wipe on another
/// tag.
#[test]
fn a_chunk_frame_is_wiped_once_decoded_and_other_frames_are_kept() {
    let mut bytes = payload(&chunk(1, b"pixels"));
    assert_eq!(
        frame::decode::<DataToBrain>(&bytes).expect("decodes"),
        chunk(1, b"pixels")
    );
    wipe_image_payload(&mut bytes);
    assert_eq!(bytes, [0; 9]);
    for message in [
        DataToBrain::ImageBegin {
            upload: 1,
            turn: 2,
            len: 3,
        },
        submit("pixels"),
    ] {
        let kept = payload(&message);
        let mut bytes = kept.clone();
        wipe_image_payload(&mut bytes);
        assert_eq!(bytes, kept);
    }
}

/// The refusal is content-free, so the tap keeps its fields; the upload and the submit stay
/// redacted. Mutation: leave `AttachRefused` off the content-free list.
#[test]
fn the_tap_keeps_a_refusal_and_redacts_the_image() {
    let refused = ControlToShell::AttachRefused {
        turn: 7,
        reason: AttachReason::NotAvailable,
    };
    assert_eq!(
        Record::of(Pipe::Control, Direction::ToShell, &refused, 3).expect("records"),
        Record {
            pipe: Pipe::Control,
            direction: Direction::ToShell,
            op: "AttachRefused".to_owned(),
            len: 3,
            payload: Some(vec![47, 7, 5]),
        }
    );
    for (message, op) in [
        (chunk(1, b"pixels"), "ImageChunk"),
        (submit("words"), "TextSubmitImage"),
    ] {
        let record = Record::of(Pipe::Data, Direction::ToBrain, &message, 9).expect("records");
        assert_eq!((record.op.as_str(), record.payload), (op, None));
    }
}
