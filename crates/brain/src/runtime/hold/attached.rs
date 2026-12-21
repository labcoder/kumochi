//! An image the user attached to a typed turn (OSC-857): its upload, assembled in one zeroed,
//! dump-excluded buffer of exactly its declared length, bounded in size, chunk and time, then
//! taken by its turn's submit. Dormant: every attached turn is refused in order and its upload
//! zeroed. Until the brain admits an attached image to its run, even a whole one is refused.

use std::fmt;

use kumochi_protocol::constants::ATTACH_IMAGES;
use kumochi_protocol::message::{IMAGE_UPLOAD_TIME, MAX_IMAGE_BYTES, MAX_IMAGE_CHUNK};
use tokio::time::Instant;
use zeroize::{Zeroize as _, Zeroizing};

use crate::coordinator::{AttachedTurn, ImageFrame, Input};
use crate::runtime::{Brain, Ended};

const _: () = assert!(
    MAX_IMAGE_BYTES <= crate::screen::JPEG_CAP,
    "an attached image fits the picture cap"
);

/// Why an attached turn carries no image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoImage {
    /// Attached images are off.
    Dormant,
    /// The user stopped the turn.
    Stopped,
    /// No whole upload for the turn was open: none began, it was aborted, ran out of time, or
    /// stopped short.
    Missing,
    /// The bytes aren't a whole JPEG.
    NotJpeg,
}

/// One connection's image upload, at most one open at a time.
#[derive(Debug, Default)]
pub(super) struct Uploads {
    open: Option<Upload>,
    /// The highest turn the user stopped before the brain named its run.
    stopped: Option<u32>,
    /// Tests admit attached images; production reads `ATTACH_IMAGES`.
    #[cfg(test)]
    pub(super) on: bool,
}

/// An open upload: its buffer holds exactly `len` bytes once whole, and is zeroed when dropped.
struct Upload {
    /// Declared first, so it drops after `Drop` zeroes the bytes and before they're freed.
    _dump: Option<crate::platform::DumpExclusion>,
    bytes: Zeroizing<Vec<u8>>,
    turn: u32,
    len: usize,
    deadline: Instant,
}

impl Drop for Upload {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}

impl fmt::Debug for Upload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Upload")
            .field("turn", &self.turn)
            .field("len", &self.len)
            .field("arrived", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl Uploads {
    /// A new connection's: nothing open, nothing stopped. Whatever was open is zeroed.
    pub(super) fn opened(&mut self) {
        *self = Self {
            #[cfg(test)]
            on: self.on,
            ..Self::default()
        };
    }

    #[cfg(not(test))]
    #[expect(clippy::unused_self, reason = "tests switch it on")]
    fn on(&self) -> bool {
        ATTACH_IMAGES
    }

    #[cfg(test)]
    fn on(&self) -> bool {
        ATTACH_IMAGES || self.on
    }

    /// When the open upload runs out of time.
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.open.as_ref().map(|upload| upload.deadline)
    }

    /// Zeroes the open upload once its time is up at `now`.
    pub(super) fn expire(&mut self, now: Instant) {
        if self.open.take_if(|upload| upload.deadline <= now).is_some() {
            tracing::info!("an image upload ran out of time");
        }
    }

    /// The user stopped every turn up to `through`: their uploads are zeroed and never begin.
    pub(super) fn stop(&mut self, through: u32) {
        self.stopped = self.stopped.max(Some(through));
        self.open.take_if(|upload| upload.turn <= through);
    }

    fn stopped(&self, turn: u32) -> bool {
        self.stopped.is_some_and(|through| turn <= through)
    }

    /// Takes `frame` at `now`. A frame no open upload takes is dropped, which zeroes its bytes;
    /// one that breaks the upload's order or bounds ends the connection.
    pub(super) fn frame(&mut self, frame: ImageFrame, now: Instant) -> Result<(), &'static str> {
        self.expire(now);
        if !self.on() {
            return Ok(());
        }
        match frame {
            ImageFrame::Begin { turn, len } => {
                if self.open.is_some() {
                    return Err("an image upload began over another");
                }
                let len = usize::try_from(len).unwrap_or(usize::MAX);
                if !(1..=MAX_IMAGE_BYTES).contains(&len) {
                    return Err("an image upload's length is out of bounds");
                }
                if self.stopped(turn) {
                    return Ok(());
                }
                let bytes = Zeroizing::new(Vec::with_capacity(len));
                self.open = Some(Upload {
                    _dump: crate::platform::DumpExclusion::new(bytes.as_ptr(), bytes.capacity()),
                    bytes,
                    turn,
                    len,
                    deadline: now + IMAGE_UPLOAD_TIME,
                });
            }
            ImageFrame::Chunk { turn, bytes } => {
                if !(1..=MAX_IMAGE_CHUNK).contains(&bytes.0.len()) {
                    return Err("an image chunk's length is out of bounds");
                }
                let Some(upload) = &mut self.open else {
                    return Ok(());
                };
                if upload.turn != turn {
                    return Err("an image chunk for another turn's upload");
                }
                if bytes.0.len() > upload.len - upload.bytes.len() {
                    return Err("an image chunk past its upload's length");
                }
                upload.bytes.extend_from_slice(&bytes.0);
            }
            ImageFrame::Abort { turn } => {
                self.open.take_if(|upload| upload.turn == turn);
            }
        }
        Ok(())
    }

    /// Turn `turn`'s whole upload at `now`, holding a JPEG; whatever upload is open closes either
    /// way.
    fn take(&mut self, turn: u32, now: Instant) -> Result<Upload, NoImage> {
        self.expire(now);
        let upload = self.open.take();
        if !self.on() {
            return Err(NoImage::Dormant);
        }
        if self.stopped(turn) {
            return Err(NoImage::Stopped);
        }
        let upload = upload
            .filter(|upload| upload.turn == turn && upload.bytes.len() == upload.len)
            .ok_or(NoImage::Missing)?;
        if upload.bytes.starts_with(&[0xFF, 0xD8, 0xFF]) && upload.bytes.ends_with(&[0xFF, 0xD9]) {
            Ok(upload)
        } else {
            Err(NoImage::NotJpeg)
        }
    }
}

impl Brain {
    /// Takes an image frame in its place; one that breaks its upload ends the connection.
    pub(in crate::runtime) fn image_frame(&mut self, frame: ImageFrame) -> Result<(), Ended> {
        self.holds
            .uploads
            .frame(frame, Instant::now())
            .map_err(Ended::Broken)
    }

    /// Takes attached turn `attached` in its place: its upload, then its in-order refusal, since
    /// no run admits an attached image yet. The image is zeroed either way.
    pub(in crate::runtime) fn attached_turn(&mut self, attached: &AttachedTurn) -> Input {
        let verdict = self
            .holds
            .uploads
            .take(attached.turn, Instant::now())
            .map(|upload| upload.len);
        tracing::info!(refused = ?verdict.err(), "attached turn");
        Input::TypedRefused {
            turn: attached.turn,
            thread: attached.thread,
        }
    }
}

#[cfg(test)]
#[path = "attached_tests.rs"]
mod tests;
