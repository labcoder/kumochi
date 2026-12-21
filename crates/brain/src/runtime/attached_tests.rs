//! An attached image's upload through a served pair: the turn refused in its place while
//! dormant, and an open upload zeroed at its deadline and when the pair ends.

use std::time::Duration;

use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::message::{
    ConnectionKind, ControlToShell, DataToBrain, IMAGE_UPLOAD_TIME, ImageBytes, ModelSlug,
    ScreenChoice, ScreenRecipient,
};
use tokio::io::AsyncWriteExt as _;
use tokio::time::timeout;
use zeroize::Zeroizing;

use super::{Shell, duplex};
use crate::coordinator::ImageFrame;
use crate::runtime::Ended;
use crate::tap::Tap;
use crate::test_support::{self, Captured, Scratch};

async fn send<S: tokio::io::AsyncRead + tokio::io::AsyncWrite>(
    shell: &mut Shell<S>,
    messages: impl IntoIterator<Item = DataToBrain>,
) {
    for message in messages {
        let frame = frame::encode(&message, Pipe::Data).expect("encodes");
        shell.data_out.write_all(&frame).await.expect("sent");
    }
}

/// Turn 2's upload begun and half sent: a JPEG's first two of four bytes.
fn half_upload() -> [DataToBrain; 2] {
    [
        DataToBrain::ImageBegin { turn: 2, len: 4 },
        DataToBrain::ImageChunk {
            turn: 2,
            bytes: ImageBytes(Zeroizing::new(vec![0xFF, 0xD8])),
        },
    ]
}

/// While attached images are dormant, an attached submit is refused in its place and its
/// upload's frames, one past its length among them, are dropped without ending the pair.
/// Mutation: the loop drops an attached turn.
#[tokio::test]
async fn a_dormant_attached_turn_is_refused_in_its_place() {
    let scratch = Scratch::new("attached-dormant");
    let mut brain = test_support::brain(&scratch, "0 text a");
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        assert_eq!(shell.scenes().await, []);
        let image = vec![0xFF, 0xD8, 0xFF, 0x00, 0xFF, 0xD9];
        let chunk = || DataToBrain::ImageChunk {
            turn: 1,
            bytes: ImageBytes(Zeroizing::new(image.clone())),
        };
        let submit = DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::Attached(ScreenRecipient {
                connection: ConnectionKind::ChatGpt,
                slug: ModelSlug::new("synthetic-model").expect("a slug"),
            }),
            thread: None,
            text: "look".into(),
        };
        let begin = DataToBrain::ImageBegin { turn: 1, len: 6 };
        send(&mut shell, [begin, chunk(), chunk(), submit]).await;
        assert_eq!(
            shell.control().await,
            Some(ControlToShell::TurnRefused {
                turn: 1,
                thread: None,
                reason: None,
            })
        );
        drop(shell);
    };
    let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
}

/// An open upload the shell leaves waiting is zeroed at its deadline, while no frame arrives.
/// Mutation: the core's deadline arm doesn't expire the upload.
#[tokio::test(start_paused = true)]
async fn an_upload_left_waiting_is_zeroed_at_its_deadline() {
    let captured = Captured::default();
    let _logging = captured.install();
    let scratch = Scratch::new("attached-deadline");
    let mut brain = test_support::brain(&scratch, "0 text a");
    brain.holds.attach_images();
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        assert_eq!(shell.scenes().await, []);
        send(&mut shell, half_upload()).await;
        let wait = IMAGE_UPLOAD_TIME + Duration::from_secs(1);
        assert!(
            timeout(wait, shell.control()).await.is_err(),
            "nothing to say"
        );
        assert!(captured.text().contains("an image upload ran out of time"));
        drop(shell);
    };
    let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
}

/// The pair's end zeroes both an arriving upload and a held image, before the loss's grace.
/// Mutation: losing the pair keeps the slot.
#[tokio::test]
async fn the_pairs_end_zeroes_its_upload_and_held_image() {
    let scratch = Scratch::new("attached-lost");
    let mut brain = test_support::brain(&scratch, "0 text a");
    brain.holds.attach_images();
    let image = test_support::sealed_jpeg(8, 8);
    let now = tokio::time::Instant::now();
    let len = u32::try_from(image.len()).unwrap();
    for (turn, whole) in [(1, true), (2, false)] {
        let uploads = brain.holds.uploads();
        let mut slot = uploads.lock();
        slot.frame(ImageFrame::Begin { turn, len }, now).unwrap();
        let bytes = ImageBytes(Zeroizing::new(image.clone()));
        slot.frame(ImageFrame::Chunk { turn, bytes }, now).unwrap();
        if whole {
            slot.submit(turn, ConnectionKind::ChatGpt, now).unwrap();
            assert_eq!(slot.holds(), Some(1));
        } else {
            assert!(slot.deadline().is_some());
        }
        drop(slot);
        brain.holds.lost();
        let slot = uploads.lock();
        assert_eq!((slot.holds(), slot.deadline()), (None, None));
    }
    brain.close().await;
}
