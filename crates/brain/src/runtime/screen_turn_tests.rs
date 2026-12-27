//! The data reader takes screen turns in order, on queued and plain pairs alike: it refuses an
//! `Include`, and hands a typed screen turn on for its checks.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use kumochi_protocol::frame::{self, HEADER_LEN, Pipe};
use kumochi_protocol::geometry::{PhysicalPoint, ReleasePointer};
use kumochi_protocol::message::{
    ConnectionKind, DataToBrain, ImageBytes, LeaseGeneration, MAX_IMAGE_BYTES, MAX_IMAGE_CHUNK,
    MAX_PENDING_TURNS, ModelSlug, NoticeRevision, OutputGeneration, ScreenChoice, ScreenRecipient,
    ThreadId, TypedRelease,
};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::{Notify, mpsc};

use super::controls::Registration;
use super::data::DataQueue;
use super::hold::Uploads;
use super::{Ended, read_data};
use crate::coordinator::{AttachedTurn, Input, NoImage};
use crate::test_support::{padded_jpeg, sealed_jpeg};
use zeroize::Zeroizing;

const T: ThreadId = ThreadId(4);

fn screen() -> ScreenChoice {
    ScreenChoice::Screen(Box::new(TypedRelease {
        lease: LeaseGeneration(3),
        t_qpc: 5,
        excluded_qpc: 6,
        pointer: ReleasePointer(PhysicalPoint([7, 8])),
        display: None,
        notice: NoticeRevision::FIRST,
    }))
}

fn submit(turn: u32, screen: ScreenChoice) -> Vec<u8> {
    let message = DataToBrain::TextSubmit {
        turn,
        screen,
        thread: Some(T),
        text: "words".into(),
    };
    frame::encode(&message, Pipe::Data).expect("frame")
}

fn plain(turn: u32) -> Input {
    Input::Turn {
        turn,
        thread: Some(T),
        text: "words".into(),
    }
}

fn typed(turn: u32) -> Input {
    let ScreenChoice::Screen(release) = screen() else {
        unreachable!()
    };
    Input::TypedScreen(crate::coordinator::TypedTurn {
        turn,
        thread: Some(T),
        text: "words".into(),
        release,
        sent_on: None,
    })
}

fn refused(turn: u32) -> Input {
    Input::ScreenTurn {
        turn,
        thread: Some(T),
        reason: None,
    }
}

/// Reads `frames` on a queued pair, given its registration, or a plain one, behind `held` turns
/// the core hasn't taken, then the stream's end: how reading ended, and the turns it took after
/// the held ones.
async fn read(
    frames: Vec<Vec<u8>>,
    held: usize,
    registration: Option<Registration>,
) -> (Ended, Vec<Input>) {
    read_into(frames, held, registration, &Uploads::default()).await
}

/// [`read`] into the pair's attached image slot `uploads`.
async fn read_into(
    frames: Vec<Vec<u8>>,
    held: usize,
    registration: Option<Registration>,
    uploads: &Uploads,
) -> (Ended, Vec<Input>) {
    let (turns, mut taken) = mpsc::channel(MAX_PENDING_TURNS);
    for _ in 0..held {
        let (app, input) = (None, plain(0));
        let held = super::Turn { app, input };
        turns.try_send(held).expect("room for the held turns");
    }
    let (pages, _pages) = mpsc::channel(1);
    let queue = RefCell::new(DataQueue::new(64));
    let ready = Notify::new();
    let registration = registration.map(Cell::new);
    let (mut reader, mut writer) = tokio::io::duplex(64 * 1024);
    let read = read_data::<false>(
        &mut reader,
        &turns,
        &pages,
        &queue,
        &ready,
        0,
        None,
        uploads,
        registration.as_ref(),
        None,
    );
    let write = async move {
        for frame in frames {
            writer.write_all(&frame).await.expect("sent");
        }
    };
    let (ended, ()) =
        tokio::time::timeout(Duration::from_secs(2), async { tokio::join!(read, write) })
            .await
            .expect("reading ends");
    let mut inputs = Vec::new();
    while let Ok(turn) = taken.try_recv() {
        inputs.push(turn.input);
    }
    (ended, inputs.split_off(held))
}

/// Both screen choices keep their place between plain turns, on a queued pair too, where an
/// `Include` used to end the pair: an `Include` refused, a `Screen` handed on as a typed screen
/// turn. Mutations: route `Screen` to `Input::Turn` or `Input::ScreenTurn`; end a queued pair on
/// `Include` again.
#[tokio::test]
async fn screen_turns_are_refused_in_order_between_plain_turns() {
    for registration in [None, Some(Registration::Applied(OutputGeneration(1)))] {
        let include = ScreenChoice::Include {
            lease: LeaseGeneration(2),
        };
        let frames = vec![
            submit(1, ScreenChoice::None),
            submit(2, include),
            submit(3, screen()),
            submit(4, ScreenChoice::None),
        ];
        assert_eq!(
            read(frames, 0, registration).await,
            (Ended::Lost, vec![plain(1), refused(2), typed(3), plain(4)]),
            "registration: {}",
            registration.is_some()
        );
    }
}

/// A screen turn takes the last of the pending turns' room, and one more ends the pair as a plain
/// turn would. Mutation: the screen arm drops a turn the queue has no room for.
#[tokio::test]
async fn a_screen_turn_fills_the_last_pending_place_and_one_more_ends_the_pair() {
    assert_eq!(
        read(vec![submit(1, screen())], MAX_PENDING_TURNS - 1, None).await,
        (Ended::Lost, vec![typed(1)])
    );
    assert_eq!(
        read(vec![submit(1, screen())], MAX_PENDING_TURNS, None).await,
        (Ended::Broken("turns sent faster than taken"), vec![])
    );
}

/// A screen submit with a zero offer revision, one short of its fields, or cut off by the stream's
/// end ends the pair after the turns before it: it isn't taken, nor is a turn after it. Mutation:
/// the reader skips a frame that doesn't decode.
#[tokio::test]
async fn a_malformed_or_truncated_screen_submit_is_never_taken() {
    let whole = submit(2, screen());
    let notice = HEADER_LEN + 9;
    assert_eq!(whole[notice], 1, "the offer revision's byte");
    let mut zero = whole.clone();
    zero[notice] = 0;
    let short = [
        &u32::try_from(whole.len() - HEADER_LEN - 1)
            .expect("small")
            .to_le_bytes()[..],
        &whole[HEADER_LEN..whole.len() - 1],
    ]
    .concat();
    let cut = whole[..whole.len() - 1].to_vec();
    for frames in [
        vec![
            submit(1, ScreenChoice::None),
            zero,
            submit(3, ScreenChoice::None),
        ],
        vec![
            submit(1, ScreenChoice::None),
            short,
            submit(3, ScreenChoice::None),
        ],
        vec![submit(1, ScreenChoice::None), cut],
    ] {
        assert_eq!(read(frames, 0, None).await, (Ended::Lost, vec![plain(1)]));
    }
}

/// A screen submit on a queued pair before its audio registration ends the pair as any turn
/// would, and is never taken. Mutation: the screen arm before the registration check.
#[tokio::test]
async fn a_screen_turn_before_queued_registration_ends_the_pair() {
    assert_eq!(
        read(vec![submit(1, screen())], 0, Some(Registration::Awaiting)).await,
        (
            Ended::Broken("turn before queued audio registration"),
            vec![]
        )
    );
}

fn recipient() -> ScreenRecipient {
    ScreenRecipient {
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new("synthetic-model").expect("a slug"),
    }
}

/// Turn 2's image, uploaded whole: its begin, then its chunks.
fn image_frames(image: &[u8]) -> Vec<Vec<u8>> {
    let len = u32::try_from(image.len()).expect("small");
    let mut frames = vec![DataToBrain::ImageBegin {
        turn: 2,
        lens: vec![len],
    }];
    frames.extend(
        image
            .chunks(MAX_IMAGE_CHUNK)
            .map(|part| DataToBrain::ImageChunk {
                turn: 2,
                bytes: ImageBytes(Zeroizing::new(part.to_vec())),
            }),
    );
    frames
        .iter()
        .map(|message| frame::encode(message, Pipe::Data).expect("frame"))
        .collect()
}

fn attached(turn: u32, image: Result<(), NoImage>) -> Input {
    Input::Attached(AttachedTurn {
        turn,
        thread: Some(T),
        text: "words".into(),
        to: recipient(),
        sent_on: false,
        image,
    })
}

/// Words sent on with a picture reach the core with the model they may go to, for a screen and an
/// attached image alike. Mutation: take either as a picture with any words.
#[tokio::test]
async fn a_picture_s_words_keep_the_model_they_were_sent_on_to() {
    let ScreenChoice::Screen(release) = screen() else {
        unreachable!()
    };
    let uploads = Uploads::switched_on();
    let mut frames = vec![submit(1, ScreenChoice::ScreenSentOn(release, recipient()))];
    frames.extend(image_frames(&sealed_jpeg(8, 8)));
    frames.push(submit(2, ScreenChoice::AttachedSentOn(recipient())));
    let (Input::TypedScreen(mut shown), Input::Attached(mut file)) =
        (typed(1), attached(2, Ok(())))
    else {
        unreachable!()
    };
    shown.sent_on = Some(recipient());
    file.sent_on = true;
    assert_eq!(
        read_into(frames, 0, None, &uploads).await,
        (
            Ended::Lost,
            vec![Input::TypedScreen(shown), Input::Attached(file)]
        )
    );
}

/// Image frames are taken by the reader as they arrive, never queued, and an attached submit keeps
/// its place between plain turns holding what arrived before it, on either pair; an abort before
/// the submit leaves it nothing. Mutation: queue image frames, or hold an aborted upload.
#[tokio::test]
async fn image_frames_are_taken_at_once_and_an_attached_turn_keeps_its_place() {
    for registration in [None, Some(Registration::Applied(OutputGeneration(1)))] {
        for abort in [false, true] {
            let uploads = Uploads::switched_on();
            let mut frames = vec![submit(1, ScreenChoice::None)];
            frames.extend(image_frames(&sealed_jpeg(8, 8)));
            if abort {
                let message = DataToBrain::ImageAbort { turn: 2 };
                frames.push(frame::encode(&message, Pipe::Data).expect("frame"));
            }
            frames.push(submit(2, ScreenChoice::Attached(recipient())));
            frames.push(submit(3, ScreenChoice::None));
            let image = if abort { Err(NoImage::Missing) } else { Ok(()) };
            assert_eq!(
                read_into(frames, 0, registration, &uploads).await,
                (Ended::Lost, vec![plain(1), attached(2, image), plain(3)])
            );
            assert_eq!(uploads.lock().holds(), (!abort).then_some(2));
        }
    }
}

/// A repeat, like any submit, closes an upload still arriving, so it holds nothing for later.
/// Mutation: only a typed submit closes it.
#[tokio::test]
async fn a_repeat_closes_an_upload_still_arriving() {
    use kumochi_protocol::message::{EventId, RepeatHow};
    let uploads = Uploads::switched_on();
    let mut frames = image_frames(&sealed_jpeg(8, 8));
    frames.truncate(1);
    let repeat = DataToBrain::Repeat {
        turn: 2,
        thread: T,
        event: EventId(5),
        how: RepeatHow::TryAgain,
        working: None,
    };
    frames.push(frame::encode(&repeat, Pipe::Data).expect("frame"));
    let (ended, taken) = read_into(frames, 0, None, &uploads).await;
    assert_eq!((ended, taken.len()), (Ended::Lost, 1));
    assert_eq!(uploads.lock().deadline(), None);
}

/// The largest image, in every chunk, needs only its submit's place among the pending turns: with
/// one place left it is taken whole, and with none only the submit ends the pair. Mutation: queue
/// image frames as turns.
#[tokio::test]
async fn an_upload_takes_no_pending_turns_place() {
    let image = padded_jpeg(&sealed_jpeg(8, 8), MAX_IMAGE_BYTES);
    let mut frames = image_frames(&image);
    assert!(frames.len() > 10);
    frames.push(submit(2, ScreenChoice::Attached(recipient())));
    let uploads = Uploads::switched_on();
    assert_eq!(
        read_into(frames.clone(), MAX_PENDING_TURNS - 1, None, &uploads).await,
        (Ended::Lost, vec![attached(2, Ok(()))])
    );
    assert_eq!(uploads.lock().holds(), Some(2));
    assert_eq!(
        read_into(frames, MAX_PENDING_TURNS, None, &Uploads::switched_on()).await,
        (Ended::Broken("turns sent faster than taken"), vec![])
    );
}

/// An image frame on a queued pair before its audio registration ends the pair as a turn would.
/// Mutation: take image frames before the registration check.
#[tokio::test]
async fn an_image_frame_before_queued_registration_ends_the_pair() {
    for encoded in image_frames(&sealed_jpeg(8, 8)) {
        assert_eq!(
            read(vec![encoded], 0, Some(Registration::Awaiting)).await,
            (
                Ended::Broken("turn before queued audio registration"),
                vec![]
            )
        );
    }
}

/// Stopping pictured turns has no coordinator input of its own: the typed picture's owner takes it
/// first. It doesn't end the pair. Mutation: it ends the pair.
#[test]
fn cancel_pictured_is_ignored() {
    use kumochi_protocol::message::ControlToBrain;
    let cancel = ControlToBrain::CancelPictured { through: 7 };
    assert_eq!(super::controls::control_input(cancel), Ok(None));
}
