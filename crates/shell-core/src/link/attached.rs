//! An attached turn on the data pipe: its image's frames, then the `TextSubmit` naming it. They
//! are queued as one item, so neither ever goes without the other. The wire's side is in
//! `docs/development/ipc.md`, "Attached images".

use kumochi_protocol::message::{DataToBrain, ImageBytes, MAX_IMAGE_CHUNK, ScreenChoice};
use zeroize::Zeroizing;

use crate::attach::Attachment;

pub(super) struct Attached {
    turn: u32,
    image: Attachment,
    submit: DataToBrain,
}

impl Attached {
    /// `image` with the submit naming it, or `image` back when `submit` names none.
    pub(super) fn new(submit: DataToBrain, image: Attachment) -> Result<Self, Attachment> {
        match submit {
            DataToBrain::TextSubmit {
                turn,
                screen: ScreenChoice::Attached(_),
                ..
            } => Ok(Self {
                turn,
                image,
                submit,
            }),
            _ => Err(image),
        }
    }

    pub(super) fn turn(&self) -> u32 {
        self.turn
    }

    pub(super) fn into_image(self) -> Attachment {
        self.image
    }

    /// Gives `write` each frame in order, and stops at the first it fails.
    pub(super) fn frames<E>(
        &self,
        mut write: impl FnMut(&DataToBrain) -> Result<(), E>,
    ) -> Result<(), E> {
        let turn = self.turn;
        let jpeg = self.image.jpeg();
        let len = u32::try_from(jpeg.len()).expect("a sealed image is at most 2 MiB");
        write(&DataToBrain::ImageBegin { turn, len })?;
        for chunk in jpeg.chunks(MAX_IMAGE_CHUNK) {
            let bytes = ImageBytes(Zeroizing::new(chunk.to_vec()));
            write(&DataToBrain::ImageChunk { turn, bytes })?;
        }
        write(&self.submit)
    }
}
