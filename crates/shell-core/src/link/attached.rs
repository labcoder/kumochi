//! An attached turn on the data pipe: its images' frames, the app its new task is linked to, if it
//! is, then the `TextSubmit` naming the images. They are queued as one item, so none ever goes without
//! the others. The wire's side is in `docs/development/ipc.md`, "Attached images".

use std::sync::{Mutex, MutexGuard, PoisonError};

use kumochi_process::DumpExclusion;
use kumochi_protocol::frame::HEADER_LEN;
use kumochi_protocol::message::{
    DataToBrain, ImageBytes, MAX_IMAGE_CHUNK, MAX_IMAGES, ScreenChoice,
};
use zeroize::{Zeroize as _, Zeroizing};

use super::Outgoing;
use crate::attach::Attachment;

pub(super) struct Attached {
    turn: u32,
    images: Vec<Attachment>,
    app: Option<DataToBrain>,
    submit: DataToBrain,
}

impl Attached {
    /// `images` with the submit naming them, or `images` back when `submit` names none, or they're
    /// none or too many for one turn.
    pub(super) fn new(submit: Outgoing, images: Vec<Attachment>) -> Result<Self, Vec<Attachment>> {
        let Outgoing {
            message: submit,
            app,
        } = submit;
        match submit {
            DataToBrain::TextSubmit {
                turn,
                screen: ScreenChoice::Attached(_) | ScreenChoice::AttachedSentOn(_),
                ..
            } if (1..=MAX_IMAGES).contains(&images.len()) => Ok(Self {
                turn,
                images,
                app: app.map(|app| DataToBrain::TaskApp { turn, app }),
                submit,
            }),
            _ => Err(images),
        }
    }

    pub(super) fn turn(&self) -> u32 {
        self.turn
    }

    pub(super) fn into_images(self) -> Vec<Attachment> {
        self.images
    }

    /// Gives `write` each frame in order, and stops at the first it fails.
    pub(super) fn frames<E>(
        &self,
        mut write: impl FnMut(&DataToBrain) -> Result<(), E>,
    ) -> Result<(), E> {
        let turn = self.turn;
        let lens = (self.images.iter())
            .map(|image| {
                u32::try_from(image.jpeg().len()).expect("a sealed image is at most 2 MiB")
            })
            .collect();
        write(&DataToBrain::ImageBegin { turn, lens })?;
        let chunks = || (self.images.iter()).flat_map(|image| image.jpeg().chunks(MAX_IMAGE_CHUNK));
        let mut copy = Guarded::with_capacity(chunks().map(<[u8]>::len).max().unwrap_or(0));
        for chunk in chunks() {
            copy.bytes.clear();
            copy.bytes.extend_from_slice(chunk);
            // Lent to the message and back, in the same guarded allocation.
            let bytes = ImageBytes(std::mem::take(&mut copy.bytes));
            let frame = DataToBrain::ImageChunk { turn, bytes };
            let written = write(&frame);
            let DataToBrain::ImageChunk { bytes, .. } = frame else {
                unreachable!("the frame just made")
            };
            copy.bytes = bytes.0;
            written?;
        }
        self.app.iter().try_for_each(&mut write)?;
        write(&self.submit)
    }
}

/// A buffer for image bytes on their way out: kept out of this process's crash dumps, where the OS
/// allows it, and wiped before that ends. It must never grow past the capacity it was made with.
pub(super) struct Guarded {
    pub(super) bytes: Zeroizing<Vec<u8>>,
    dump: Option<DumpExclusion>,
}

impl Guarded {
    fn with_capacity(len: usize) -> Self {
        let bytes = Zeroizing::new(Vec::with_capacity(len));
        let dump = DumpExclusion::new(bytes.as_ptr(), bytes.capacity());
        Self { bytes, dump }
    }

    /// Room for the largest chunk's encoded frame: its header, tag, turn and length.
    pub(super) fn for_frames() -> Self {
        Self::with_capacity(HEADER_LEN + 1 + 5 + 5 + MAX_IMAGE_CHUNK)
    }
}

impl Drop for Guarded {
    fn drop(&mut self) {
        self.bytes.zeroize();
        if let Some(dump) = self.dump.take() {
            dump.end(&self.bytes);
        }
    }
}

/// The attached turn on its way to the brain, and its pair, until the brain names its run or
/// refuses it. Until then no sign-in is pinned to it, so an account change must take it back.
#[derive(Debug, Default)]
pub(super) struct Unnamed(Mutex<Option<(u64, u32)>>);

impl Unnamed {
    fn lock(&self) -> MutexGuard<'_, Option<(u64, u32)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets the turn on its way and returns the one before, which a refused send puts back.
    pub(super) fn replace(&self, sending: Option<(u64, u32)>) -> Option<(u64, u32)> {
        std::mem::replace(&mut *self.lock(), sending)
    }

    /// `pair`'s turn still on its way.
    pub(super) fn on(&self, pair: u64) -> Option<u32> {
        self.lock().filter(|sent| sent.0 == pair).map(|sent| sent.1)
    }

    /// The brain named or refused `pair`'s turn `turn`; it answers turns in order.
    pub(super) fn answered(&self, pair: u64, turn: u32) {
        self.lock().take_if(|sent| sent.0 == pair && sent.1 <= turn);
    }
}
