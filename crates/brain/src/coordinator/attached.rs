//! A typed turn that carries an image the user attached (OSC-857), as the data pipe brings it.

use std::fmt;

use kumochi_protocol::message::{Content, ErrorKey, ImageBytes, ScreenRecipient, ThreadId};

/// An image frame from the data pipe, in the order the shell sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageFrame {
    /// Opens a turn's upload.
    Begin {
        /// The turn.
        turn: u32,
        /// Each whole image's length.
        lens: Vec<u32>,
    },
    /// The next part of a turn's upload.
    Chunk {
        /// The turn.
        turn: u32,
        /// The bytes, zeroed when dropped.
        bytes: ImageBytes,
    },
    /// Drops a turn's upload.
    Abort {
        /// The turn.
        turn: u32,
    },
}

/// Why an attached turn carries no image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoImage {
    /// Attached images are off.
    Dormant,
    /// The user stopped the turn.
    Stopped,
    /// The words were blank.
    Blank,
    /// No whole upload for the turn was open: none began, it was aborted, ran out of time, or
    /// stopped short.
    Missing,
    /// The bytes aren't a whole JPEG with a readable size.
    NotJpeg,
    /// The JPEG is larger than its model's fit.
    Unfit,
    /// Another attached image was still waiting for its run.
    Busy,
    /// The thread's choice isn't the recipient the shell showed.
    ModelChanged,
    /// The thread's model can't take images on its route.
    ModelCantSee,
    /// The thread couldn't be read, or nothing is signed in for it.
    NotRead,
}

impl NoImage {
    /// The reason the turn's in-order refusal gives, if any: none for a turn the user ended.
    #[must_use]
    pub fn reason(self) -> Option<ErrorKey> {
        match self {
            Self::Dormant | Self::Stopped | Self::Blank => None,
            Self::Missing | Self::NotJpeg | Self::Unfit => Some(ErrorKey::ImageUnreadable),
            Self::Busy => Some(ErrorKey::ImageBusy),
            Self::ModelChanged => Some(ErrorKey::ImageModelChanged),
            Self::ModelCantSee => Some(ErrorKey::ImageModelCantSee),
            Self::NotRead => Some(ErrorKey::ImageUnavailable),
        }
    }
}

/// A typed turn naming the image uploaded for it, and the model the shell showed it going to,
/// with whether its upload is held for it. The image itself stays in the pair's slot, where a stop
/// reaches it. `Debug` prints neither its words nor that model.
#[derive(Clone, PartialEq, Eq)]
pub struct AttachedTurn {
    pub(crate) turn: u32,
    pub(crate) thread: Option<ThreadId>,
    pub(crate) text: Content,
    pub(crate) to: ScreenRecipient,
    /// Its words were for a local model, and the user sent them on to `to`.
    pub(crate) sent_on: bool,
    pub(crate) image: Result<(), NoImage>,
}

impl fmt::Debug for AttachedTurn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AttachedTurn")
            .field("turn", &self.turn)
            .field("thread", &self.thread)
            .field("image", &self.image)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient};

    use super::AttachedTurn;
    use crate::coordinator::Input;

    /// Mutation: `AttachedTurn` derives `Debug`.
    #[test]
    fn an_attached_turn_prints_neither_its_words_nor_its_recipient() {
        let words = "synthetic-words-sentinel";
        let input = Input::Attached(AttachedTurn {
            turn: 1,
            thread: None,
            text: words.into(),
            to: ScreenRecipient {
                connection: ConnectionKind::AnthropicKey,
                slug: ModelSlug::new("synthetic-model").expect("a slug"),
            },
            sent_on: true,
            image: Ok(()),
        });
        let bytes = format!("{:?}", words.as_bytes()).replace(' ', "");
        let byte_list = bytes.trim_matches(['[', ']']);
        for mut shown in [format!("{input:?}"), format!("{input:#?}")] {
            for hidden in [words, "synthetic-model", "AnthropicKey", "ScreenRecipient"] {
                assert!(!shown.contains(hidden), "{shown}");
            }
            shown.retain(|c| !c.is_ascii_whitespace());
            assert!(!shown.contains(byte_list));
            assert!(shown.contains("turn:1"), "{shown}");
        }
    }
}
