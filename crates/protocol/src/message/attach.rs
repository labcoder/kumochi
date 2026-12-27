//! The images the user attached to a typed turn, uploaded on the data pipe in bounded chunks
//! before the [`super::DataToBrain::TextSubmit`] that names them. The bytes print only their
//! length in `Debug`, and are zeroed when dropped.

use std::fmt;
use std::time::Duration;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroizing;

/// The most images one typed turn carries.
pub const MAX_IMAGES: usize = 5;
/// The largest attached image, a sealed JPEG, in bytes: the brain's picture cap.
pub const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;
/// The largest chunk of one, in bytes, so a chunk frame fits the data pipe with room to spare.
pub const MAX_IMAGE_CHUNK: usize = 192 * 1024;
/// From an upload's begin to its submit: the brain zeroes an upload still open after this.
pub const IMAGE_UPLOAD_TIME: Duration = Duration::from_secs(10);

/// Part of an attached image, zeroed when dropped. On the wire it is one byte string, the same
/// bytes postcard writes for a list of bytes, decoded in one copy so no growing buffer is left
/// behind when a frame is cut short.
#[derive(Clone, PartialEq, Eq)]
pub struct ImageBytes(pub Zeroizing<Vec<u8>>);

impl Serialize for ImageBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for ImageBytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Exact;

        impl Visitor<'_> for Exact {
            type Value = ImageBytes;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an image's bytes")
            }

            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
                let mut image = Zeroizing::new(Vec::with_capacity(bytes.len()));
                image.extend_from_slice(bytes);
                Ok(ImageBytes(image))
            }
        }

        deserializer.deserialize_bytes(Exact)
    }
}

impl fmt::Debug for ImageBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ImageBytes(len={})", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{self, Pipe};
    use crate::message::DataToBrain;

    #[test]
    fn a_full_chunk_fits_a_data_frame() {
        let chunk = DataToBrain::ImageChunk {
            turn: u32::MAX,
            bytes: ImageBytes(Zeroizing::new(vec![0xFF; MAX_IMAGE_CHUNK])),
        };
        let encoded = frame::encode(&chunk, Pipe::Data).expect("fits");
        assert_eq!(
            frame::decode::<DataToBrain>(&encoded[4..]).expect("decodes"),
            chunk
        );
    }

    /// The image frames take data tags 14 to 16 and the attached choice tag 3, appended; every
    /// frame cut short is malformed. Mutation: swap two of the frames' declarations.
    #[test]
    fn the_image_frames_append_data_tags_and_an_attached_choice_tag() {
        use crate::message::{ConnectionKind, ModelSlug, ScreenChoice, ScreenRecipient};
        let attached = DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::Attached(ScreenRecipient {
                connection: ConnectionKind::AnthropicKey,
                slug: ModelSlug::new("a").expect("a slug"),
            }),
            thread: None,
            text: "x".into(),
        };
        for (message, bytes) in [
            (
                DataToBrain::ImageBegin {
                    turn: 1,
                    lens: vec![2, 300],
                },
                &[14, 1, 2, 2, 0xAC, 0x02][..],
            ),
            (
                DataToBrain::ImageChunk {
                    turn: 1,
                    bytes: ImageBytes(Zeroizing::new(vec![0xAA])),
                },
                &[15, 1, 1, 0xAA],
            ),
            (DataToBrain::ImageAbort { turn: 1 }, &[16, 1]),
            (attached, &[1, 1, 3, 1, 1, b'a', 0, 1, b'x']),
        ] {
            assert_eq!(postcard::to_allocvec(&message).expect("encodes"), bytes);
            assert_eq!(
                frame::decode::<DataToBrain>(bytes).expect("decodes"),
                message
            );
            for end in 0..bytes.len() {
                assert!(
                    matches!(
                        frame::decode::<DataToBrain>(&bytes[..end]),
                        Err(frame::FrameError::Malformed(_))
                    ),
                    "{bytes:?} cut at {end}"
                );
            }
        }
    }

    /// A chunk whose length runs past its frame is malformed, not a shorter chunk.
    #[test]
    fn a_chunk_longer_than_its_frame_is_malformed() {
        assert!(matches!(
            frame::decode::<DataToBrain>(&[15, 1, 3, 0xAA, 0xBB]),
            Err(frame::FrameError::Malformed(_))
        ));
    }

    /// Mutation: `ScreenRecipient` derives `Debug`.
    #[test]
    fn an_attached_submit_prints_no_recipient() {
        use crate::message::{ConnectionKind, ModelSlug, ScreenChoice, ScreenRecipient};
        let submit = DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::Attached(ScreenRecipient {
                connection: ConnectionKind::AnthropicKey,
                slug: ModelSlug::new("synthetic-model").expect("a slug"),
            }),
            thread: None,
            text: "x".into(),
        };
        for mut shown in [format!("{submit:?}"), format!("{submit:#?}")] {
            assert!(!shown.contains("AnthropicKey"), "{shown}");
            assert!(!shown.contains("synthetic-model"), "{shown}");
            shown.retain(|c| !c.is_ascii_whitespace());
            assert!(shown.contains("Attached(ScreenRecipient{..}"), "{shown}");
        }
    }

    #[test]
    fn image_frames_print_no_image_bytes() {
        let marker = b"synthetic-image-sentinel";
        let chunk = DataToBrain::ImageChunk {
            turn: 7,
            bytes: ImageBytes(Zeroizing::new(marker.to_vec())),
        };
        let bytes = format!("{:?}", marker.as_slice()).replace(' ', "");
        let byte_list = bytes.trim_matches(['[', ']']);
        for mut shown in [format!("{chunk:?}"), format!("{chunk:#?}")] {
            assert!(!shown.contains("synthetic-image-sentinel"));
            shown.retain(|c| !c.is_ascii_whitespace());
            assert!(!shown.contains(byte_list));
            assert!(shown.contains("len=24"));
        }
    }
}
