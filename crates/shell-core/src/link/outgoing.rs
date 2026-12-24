//! A message for the data pipe, and the app its new task is linked to. The two are queued as one
//! item and written name first, so neither ever goes without the other.

use kumochi_protocol::message::{AppName, DataToBrain};

/// What [`super::LinkHandle::send_data`] and [`super::LinkHandle::send_attached`] send.
pub struct Outgoing {
    pub(super) message: DataToBrain,
    pub(super) app: Option<AppName>,
}

impl From<DataToBrain> for Outgoing {
    fn from(message: DataToBrain) -> Self {
        Self { message, app: None }
    }
}

impl Outgoing {
    /// `message`, whose new task was started from `app`, if it was.
    pub fn linked(message: DataToBrain, app: Option<AppName>) -> Self {
        Self { message, app }
    }
}

/// The turn `message` submits, if it submits one.
pub(super) fn turn_of(message: &DataToBrain) -> Option<u32> {
    match message {
        DataToBrain::TextSubmit { turn, .. }
        | DataToBrain::ReplaceTask { turn, .. }
        | DataToBrain::LocalText { turn, .. }
        | DataToBrain::Repeat { turn, .. }
        | DataToBrain::RepeatSentOn { turn, .. }
        | DataToBrain::AskAbout { turn, .. } => Some(*turn),
        _ => None,
    }
}
