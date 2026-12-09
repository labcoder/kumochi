//! The activity row's text: what a turn's work counts and what each call is doing.

use kumochi_protocol::message::{CallOutcome, Tool};

use super::{FluentArgs, Strings, Text};
use crate::runs::turn::Tally;

impl Strings {
    /// A count of something in the activity row: "3 drawing steps".
    pub fn counted(&self, text: Text, count: u32) -> String {
        let mut args = FluentArgs::new();
        args.set("count", count);
        self.format(text.id(), Some(&args))
    }

    /// The activity row's counted facts, joined: "2 tool calls · 1 ended in an error". A drawing
    /// still on screen ends the line: "3 drawing steps · Drawing shown on screen".
    pub fn work_summary(&self, tally: Tally) -> String {
        let mut facts: Vec<String> = [
            (
                if tally.drawing_unfinished {
                    Text::WorkStepsUnfinished
                } else {
                    Text::WorkSteps
                },
                tally.steps,
            ),
            (Text::WorkCalls, tally.calls),
            (Text::WorkErrors, tally.errors),
            (Text::WorkStopped, tally.stopped),
            (Text::WorkNotes, tally.notes),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(text, count)| self.counted(text, count))
        .collect();
        if tally.on_screen {
            facts.push(self.get(Text::ThreadDrawingShown));
        }
        facts.join(&self.get(Text::WorkSeparator))
    }

    /// What a running call of `tool` is doing: "Drawing".
    pub fn work_now(&self, tool: Tool) -> String {
        self.get(match tool {
            Tool::Draw => Text::WorkDraw,
            Tool::DraftIssue => Text::WorkDraftIssue,
            Tool::SearchHistory => Text::WorkSearchHistory,
            Tool::ReadHistory => Text::WorkReadHistory,
            Tool::ListTasks => Text::WorkListTasks,
            Tool::Other => Text::WorkOther,
        })
    }

    /// One call in the opened row: "Drawing: ended in an error".
    pub fn work_call(&self, tool: Tool, outcome: Option<CallOutcome>) -> String {
        let mut args = FluentArgs::new();
        args.set("tool", self.work_now(tool));
        args.set(
            "outcome",
            self.get(match outcome {
                None => Text::WorkRunning,
                Some(CallOutcome::Done) => Text::WorkDone,
                Some(CallOutcome::Error) => Text::WorkError,
                Some(CallOutcome::Stopped) => Text::WorkCallStopped,
            }),
        );
        self.format(Text::WorkCall.id(), Some(&args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_activity_row_counts_only_what_happened() {
        let strings = Strings::english();
        let tally = |steps, calls, errors, notes| Tally {
            steps,
            calls,
            errors,
            stopped: 0,
            notes,
            drawing_unfinished: false,
            on_screen: false,
        };
        assert_eq!(
            strings.work_summary(tally(3, 2, 1, 1)),
            "3 drawing steps · 2 tool calls · 1 ended in an error · 1 note"
        );
        assert_eq!(strings.work_summary(tally(0, 1, 0, 0)), "1 tool call");
        assert_eq!(
            strings.work_summary(Tally {
                on_screen: true,
                ..tally(3, 1, 0, 0)
            }),
            "3 drawing steps · 1 tool call · Drawing shown on screen"
        );
        let unfinished = Tally {
            drawing_unfinished: true,
            ..tally(3, 1, 0, 0)
        };
        assert_eq!(
            strings.work_summary(unfinished),
            "3 drawing steps, unfinished · 1 tool call"
        );
        assert_eq!(
            strings.work_summary(Tally {
                steps: 1,
                ..unfinished
            }),
            "1 drawing step, unfinished · 1 tool call"
        );
    }
}
