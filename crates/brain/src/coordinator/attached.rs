//! A typed turn that carries an image the user attached (OSC-857), as the data pipe brings it.

use std::fmt;

use kumochi_protocol::message::{Content, ImageBytes, ScreenRecipient, ThreadId};

/// An image frame from the data pipe, in the order the shell sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageFrame {
    /// Opens a turn's upload.
    Begin {
        /// The turn.
        turn: u32,
        /// The whole image's length.
        len: u32,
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

/// A typed turn naming the image uploaded for it, and the model the shell showed it going to.
/// `Debug` prints neither its words nor that model.
#[derive(Clone, PartialEq, Eq)]
pub struct AttachedTurn {
    pub(crate) turn: u32,
    pub(crate) thread: Option<ThreadId>,
    pub(crate) text: Content,
    pub(crate) to: ScreenRecipient,
}

impl fmt::Debug for AttachedTurn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AttachedTurn")
            .field("turn", &self.turn)
            .field("thread", &self.thread)
            .finish_non_exhaustive()
    }
}
