//! An image the user attached to a typed turn, on its way to the brain: an upload in chunks on
//! the data pipe, then the submit that names it. Image bytes print only their length and are zeroed
//! when dropped.

use std::fmt;
use std::time::Duration;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};
use zeroize::{Zeroize as _, Zeroizing};

use super::{ConnectionKind, ModelSlug};

/// The most image bytes one [`super::DataToBrain::ImageChunk`] carries, so a chunk and its fields
/// fit one data frame.
pub const IMAGE_CHUNK_MAX: usize = 192 * 1024;

/// The most bytes one upload may declare: the sealed JPEG's cap.
pub const IMAGE_UPLOAD_MAX: u32 = 2 * 1024 * 1024;

/// How long an upload may take from its begin to its last chunk before the brain drops it.
pub const IMAGE_UPLOAD_DEADLINE: Duration = Duration::from_secs(10);

/// `ImageChunk`'s data-to-brain tag, the first byte of its frame.
const IMAGE_CHUNK_TAG: u8 = 14;

/// At most [`IMAGE_CHUNK_MAX`] bytes of one upload. Decoding copies them straight into a buffer
/// that zeroes itself when dropped; `Debug` prints only the length.
#[derive(Clone, PartialEq, Eq)]
pub struct ImageBytes(Zeroizing<Vec<u8>>);

/// A chunk was over [`IMAGE_CHUNK_MAX`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("an image chunk of {len} bytes is over the {IMAGE_CHUNK_MAX}-byte limit")]
pub struct ChunkTooLarge {
    /// The chunk's length.
    pub len: usize,
}

impl ImageBytes {
    /// Copies `bytes` into a zeroing buffer, if they fit one chunk.
    ///
    /// # Errors
    /// [`ChunkTooLarge`] over [`IMAGE_CHUNK_MAX`] bytes.
    pub fn new(bytes: &[u8]) -> Result<Self, ChunkTooLarge> {
        if bytes.len() > IMAGE_CHUNK_MAX {
            return Err(ChunkTooLarge { len: bytes.len() });
        }
        Ok(Self(Zeroizing::new(bytes.to_vec())))
    }

    /// The bytes. Never log them.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for ImageBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ImageBytes(len={})", self.0.len())
    }
}

impl Serialize for ImageBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for ImageBytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Chunk;
        impl Visitor<'_> for Chunk {
            type Value = ImageBytes;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "at most {IMAGE_CHUNK_MAX} image bytes")
            }

            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<ImageBytes, E> {
                ImageBytes::new(bytes).map_err(|_| E::invalid_length(bytes.len(), &self))
            }
        }
        deserializer.deserialize_bytes(Chunk)
    }
}

/// The route and model the attachment's chip named. The brain sends the image to no other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRecipient {
    /// The route the chip named.
    pub connection: ConnectionKind,
    /// The model the chip named.
    pub slug: ModelSlug,
}

/// Why the brain refused an attached turn. Content-free.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttachReason {
    /// The turn's model doesn't take images on its route.
    ModelCantSee,
    /// The thread's route or model isn't the one the chip named.
    ModelChanged,
    /// The upload declared or carried more than [`IMAGE_UPLOAD_MAX`] bytes.
    TooLarge,
    /// The upload was incomplete, out of time, or not an image the brain accepts.
    Unreadable,
    /// Another attached turn is still pending on this connection.
    Busy,
    /// This build takes no attached images.
    NotAvailable,
}

/// Zeroes `payload`, one data-to-brain frame's bytes, if it carried an upload's chunk, so the
/// buffer it was read into keeps none of the image once decoded.
pub fn wipe_image_payload(payload: &mut [u8]) {
    if payload.first() == Some(&IMAGE_CHUNK_TAG) {
        payload.zeroize();
    }
}

#[cfg(test)]
#[path = "attach_tests.rs"]
mod tests;
