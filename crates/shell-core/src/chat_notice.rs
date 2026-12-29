//! Where an error the link reports came from.

use kumochi_protocol::message::{RunId, ThreadId};

use crate::settings::Field;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Run(RunId),
    Account,
    Settings(Option<Field>),
    Drawing { thread: ThreadId, run: RunId },
}
