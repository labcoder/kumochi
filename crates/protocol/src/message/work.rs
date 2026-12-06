use std::fmt;

use serde::{Deserialize, Serialize};

use super::Content;

/// One piece of the work behind a reply, in delivery order.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Work {
    /// A fragment of the current note.
    Note(Content),
    /// A tool call began.
    CallStarted {
        /// The run-local call number, not the provider's id.
        call: u32,
        /// The known tool kind.
        tool: Tool,
    },
    /// A tool call received its answer.
    CallEnded {
        /// The run-local call number.
        call: u32,
        /// The kind of answer, never its contents.
        outcome: CallOutcome,
    },
}

impl fmt::Debug for Work {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Note(text) => f.debug_tuple("Note").field(&text.len()).finish(),
            Self::CallStarted { call, tool } => f
                .debug_struct("CallStarted")
                .field("call", call)
                .field("tool", tool)
                .finish(),
            Self::CallEnded { call, outcome } => f
                .debug_struct("CallEnded")
                .field("call", call)
                .field("outcome", outcome)
                .finish(),
        }
    }
}

/// A display category, not a model-supplied tool name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tool {
    /// Draw.
    Draw,
    /// Draft an issue.
    DraftIssue,
    /// Search history.
    SearchHistory,
    /// Read history.
    ReadHistory,
    /// List tasks.
    ListTasks,
    /// Any other tool.
    Other,
}

/// What the caller was told about settled work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallOutcome {
    /// The call succeeded.
    Done,
    /// The call received an error.
    Error,
    /// The call reported that its work stopped.
    Stopped,
}

#[cfg(test)]
mod tests {
    use super::super::{DataToShell, PageEventKind, RunId};
    use super::{CallOutcome, Tool, Work};

    #[test]
    fn work_keeps_its_recorded_payloads() {
        let cases = [
            (Work::Note("é".into()), &[25, 7, 0, 2, 195, 169][..]),
            (
                Work::CallStarted {
                    call: 3,
                    tool: Tool::SearchHistory,
                },
                &[25, 7, 1, 3, 2],
            ),
            (
                Work::CallEnded {
                    call: 3,
                    outcome: CallOutcome::Stopped,
                },
                &[25, 7, 2, 3, 2],
            ),
        ];
        for (work, bytes) in cases {
            let frame = DataToShell::Work {
                run: RunId(7),
                work,
            };
            assert_eq!(postcard::to_allocvec(&frame).unwrap(), bytes);
            assert_eq!(postcard::from_bytes::<DataToShell>(bytes).unwrap(), frame);
        }

        for (kind, bytes) in [
            (PageEventKind::Note, &[10][..]),
            (
                PageEventKind::ToolCall {
                    call: 3,
                    tool: Tool::Draw,
                    outcome: CallOutcome::Error,
                },
                &[11, 3, 0, 1],
            ),
        ] {
            assert_eq!(postcard::to_allocvec(&kind).unwrap(), bytes);
            assert_eq!(postcard::from_bytes::<PageEventKind>(bytes).unwrap(), kind);
        }
    }

    #[test]
    fn work_note_debug_redacts_the_content() {
        use crate::frame::Pipe;
        use crate::tap::{Direction, Record};

        let frame = DataToShell::Work {
            run: RunId(7),
            work: Work::Note("zyx".into()),
        };
        let debug = format!("{frame:?}");
        assert!(debug.contains("Note"));
        assert!(!debug.contains("zyx"));
        assert!(!debug.contains("122, 121, 120"));
        let tap = Record::of(Pipe::Data, Direction::ToShell, &frame, 7).expect("tap record");
        assert_eq!(tap.payload, None);
        assert_eq!(tap.describe(), "Work (7 bytes)");
    }
}
