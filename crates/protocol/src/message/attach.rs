//! An image the user attached to a typed turn, uploaded on the data pipe in bounded chunks
//! before the [`super::DataToBrain::TextSubmit`] that names it. The bytes print only their
//! length in `Debug`, and are zeroed when dropped.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// The largest attached image, a sealed JPEG, in bytes: the brain's picture cap.
pub const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;
/// The largest chunk of one, in bytes, so a chunk frame fits the data pipe with room to spare.
pub const MAX_IMAGE_CHUNK: usize = 192 * 1024;
/// From an upload's begin to its submit: the brain zeroes an upload still open after this.
pub const IMAGE_UPLOAD_TIME: Duration = Duration::from_secs(10);

/// Part of an attached image, zeroed when dropped.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageBytes(pub Zeroizing<Vec<u8>>);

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
