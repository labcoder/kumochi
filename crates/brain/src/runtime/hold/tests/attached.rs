//! An attached image's upload closed by the user's stop, through the brain's control handling.

use kumochi_protocol::message::ImageBytes;
use zeroize::Zeroizing;

use super::*;
use crate::coordinator::ImageFrame;

/// A stop covering an open upload's turn zeroes it, and that turn's next upload never opens.
/// Mutation: `CancelPictured` no longer stops uploads, or stops the turn before its own.
#[tokio::test]
async fn a_stop_closes_its_turns_upload_for_good() {
    let scratch = Scratch::new("attached-stop");
    let mut brain = test_support::brain(&scratch, "0 text a");
    brain.holds.uploads.on = true;
    let (out, _output) = mpsc::channel(8);
    let queue = RefCell::new(DataQueue::new(0));
    let ready = Notify::new();
    let mut tap = Tap::from_env();
    let begin = || ImageFrame::Begin { turn: 2, len: 4 };
    brain.image_frame(begin()).unwrap();
    brain
        .image_frame(ImageFrame::Chunk {
            turn: 2,
            bytes: ImageBytes(Zeroizing::new(vec![0xFF, 0xD8])),
        })
        .unwrap();
    assert!(brain.holds.upload_deadline().is_some());
    let mut link = Link::new(&out, &queue, &ready, &mut tap);
    let cancel = ControlToBrain::CancelPictured { through: 2 };
    assert!(!brain.hold_control(&cancel, &mut link).unwrap());
    assert_eq!(brain.holds.upload_deadline(), None);
    brain.image_frame(begin()).unwrap();
    assert_eq!(
        brain.holds.upload_deadline(),
        None,
        "a stopped turn's upload"
    );
    brain.close().await;
}
