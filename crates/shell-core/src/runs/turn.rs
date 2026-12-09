//! A live turn's shape: how much reply has arrived, and the work at points along it. The text
//! itself stays in [`super::Shown`], whose retention the view chose; anchors here are in
//! delivered bytes, so they stay right whatever that retention keeps.

use std::fmt;

use kumochi_protocol::message::{CallOutcome, PageEvent, PageEventKind, Tool, Work};

/// A live turn: how many reply bytes were delivered, and the work groups along them.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Turn {
    /// Reply bytes delivered so far, counted whole.
    reply: usize,
    /// Work groups, each at the reply byte it came before; anchors ascend.
    work: Vec<(usize, WorkGroup)>,
    /// The last frame was a note fragment, so the next one continues that note.
    note_open: bool,
    /// Counts each change to what the turn's rows show; a growing part or note isn't one.
    rows: u32,
    /// The run reached a terminal state; work frames still in flight arrive after it.
    ended: bool,
}

/// One run of consecutive work's notes and calls, in the order they happened. Drawing steps are
/// only counted, so an opened row never repeats its line.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct WorkGroup {
    entries: Vec<Entry>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Entry {
    /// A repair note: model text that is never spoken.
    Note(String),
    /// A tool call, joined by its run-local number; no outcome yet while it runs.
    Call {
        call: u32,
        tool: Tool,
        outcome: Option<CallOutcome>,
    },
}

/// Counted facts about a group, for its collapsed summary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub steps: u32,
    pub calls: u32,
    pub errors: u32,
    pub stopped: u32,
    pub notes: u32,
    /// The last drawing call stopped or ended in an error, so its steps are a prefix of the picture.
    pub drawing_unfinished: bool,
    /// A stored step's drawing is on screen now. Only stored rows know: live rows count no steps.
    pub on_screen: bool,
}

impl Turn {
    /// A turn that delivered `bytes` of reply and no work.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn replied(bytes: usize) -> Self {
        let mut turn = Self::default();
        turn.text(bytes);
        turn
    }

    /// A turn that delivered `bytes` of reply and then ended.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn ended(bytes: usize) -> Self {
        let mut turn = Self::replied(bytes);
        turn.end();
        turn
    }

    /// Reply text of `bytes` arrived; it ends any note.
    pub fn text(&mut self, bytes: usize) {
        if bytes > 0 {
            if self.ends_with_work() {
                self.rows = self.rows.wrapping_add(1);
            }
            self.reply += bytes;
            self.note_open = false;
        }
    }

    /// The turn ended: a call that never reported its end stopped with it, and so does one whose
    /// start arrives after the end.
    pub fn end(&mut self) {
        self.ended = true;
        self.note_open = false;
        for entry in self
            .work
            .iter_mut()
            .flat_map(|(_, group)| &mut group.entries)
        {
            if let Entry::Call { outcome, .. } = entry
                && outcome.is_none()
            {
                *outcome = Some(CallOutcome::Stopped);
                self.rows = self.rows.wrapping_add(1);
            }
        }
    }

    /// Changes when the turn's rows change, so a caller can skip reprojecting otherwise.
    #[must_use]
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// Applies one work frame where the reply has reached. An end for a call never seen
    /// started is dropped, so no row invents a tool.
    pub fn work(&mut self, work: Work) {
        let note_open = std::mem::replace(&mut self.note_open, false);
        if !(note_open && matches!(work, Work::Note(_))) {
            self.rows = self.rows.wrapping_add(1);
        }
        match work {
            Work::Note(text) => {
                self.note_open = true;
                let group = self.current();
                match group.entries.last_mut() {
                    Some(Entry::Note(note)) if note_open => note.push_str(text.as_str()),
                    _ => group.entries.push(Entry::Note(text.into_string())),
                }
            }
            Work::CallStarted { call, tool } => {
                let outcome = self.ended.then_some(CallOutcome::Stopped);
                self.current().entries.push(Entry::Call {
                    call,
                    tool,
                    outcome,
                });
            }
            Work::CallEnded { call, outcome } => {
                if let Some(ended) = self
                    .work
                    .iter_mut()
                    .rev()
                    .flat_map(|(_, group)| group.entries.iter_mut().rev())
                    .find_map(|entry| match entry {
                        Entry::Call {
                            call: id, outcome, ..
                        } if *id == call => Some(outcome),
                        _ => None,
                    })
                {
                    *ended = Some(outcome);
                }
            }
        }
    }

    fn current(&mut self) -> &mut WorkGroup {
        if self.work.last().is_none_or(|(at, _)| *at != self.reply) {
            self.work.push((self.reply, WorkGroup::default()));
        }
        &mut self.work.last_mut().expect("a group was just placed").1
    }

    /// Reply bytes delivered so far.
    #[must_use]
    pub fn reply(&self) -> usize {
        self.reply
    }

    /// The work groups, each with the reply byte it came before.
    #[must_use]
    pub fn groups(&self) -> &[(usize, WorkGroup)] {
        &self.work
    }

    /// Work is the last thing the turn delivered.
    #[must_use]
    pub fn ends_with_work(&self) -> bool {
        self.work.last().is_some_and(|(at, _)| *at == self.reply)
    }

    /// The reply bytes of part `part`: before the first group, between two, or after the last.
    #[must_use]
    pub fn part(&self, part: usize) -> std::ops::Range<usize> {
        let start = part
            .checked_sub(1)
            .and_then(|before| self.work.get(before))
            .map_or(0, |(at, _)| *at);
        let end = self.work.get(part).map_or(self.reply, |(at, _)| *at);
        start..end
    }
}

impl WorkGroup {
    /// A stored group: consecutive work events of one run, oldest first.
    pub fn from_events<'a>(events: impl IntoIterator<Item = &'a PageEvent>) -> Self {
        let mut group = Self::default();
        for event in events {
            match event.kind {
                PageEventKind::Note => group.entries.push(Entry::Note(event.text.clone())),
                PageEventKind::ToolCall {
                    call,
                    tool,
                    outcome,
                } => group.entries.push(Entry::Call {
                    call,
                    tool,
                    outcome: Some(outcome),
                }),
                _ => {}
            }
        }
        group
    }

    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    #[must_use]
    pub fn tally(&self) -> Tally {
        let mut tally = Tally::default();
        for entry in &self.entries {
            match entry {
                Entry::Note(_) => tally.notes += 1,
                Entry::Call { tool, outcome, .. } => tally.call(*tool, *outcome),
            }
        }
        tally
    }

    /// The tool of the newest call still running.
    #[must_use]
    pub fn running(&self) -> Option<Tool> {
        self.entries.iter().rev().find_map(|entry| match entry {
            Entry::Call {
                tool,
                outcome: None,
                ..
            } => Some(*tool),
            _ => None,
        })
    }
}

impl Tally {
    /// Whether the opened row has a note or a call to list.
    #[must_use]
    pub fn lists(&self) -> bool {
        self.calls > 0 || self.notes > 0
    }

    /// Counts one stored event, when it is work.
    pub fn count(&mut self, kind: &PageEventKind) {
        match kind {
            PageEventKind::Note => self.notes += 1,
            PageEventKind::ToolCall { tool, outcome, .. } => self.call(*tool, Some(*outcome)),
            PageEventKind::SceneStep | PageEventKind::NoVisual { .. } => self.steps += 1,
            _ => {}
        }
    }

    fn call(&mut self, tool: Tool, outcome: Option<CallOutcome>) {
        self.calls += 1;
        match outcome {
            Some(CallOutcome::Error) => self.errors += 1,
            Some(CallOutcome::Stopped) => self.stopped += 1,
            Some(CallOutcome::Done) | None => {}
        }
        if tool == Tool::Draw {
            self.drawing_unfinished =
                matches!(outcome, Some(CallOutcome::Error | CallOutcome::Stopped));
        }
    }
}

/// Whether a stored event belongs in the activity row.
#[must_use]
pub fn is_work(kind: &PageEventKind) -> bool {
    matches!(
        kind,
        PageEventKind::Note
            | PageEventKind::ToolCall { .. }
            | PageEventKind::SceneStep
            | PageEventKind::NoVisual { .. }
    )
}

impl fmt::Debug for Turn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Turn")
            .field("reply", &self.reply)
            .field("work", &self.work)
            .field("note_open", &self.note_open)
            .field("rows", &self.rows)
            .field("ended", &self.ended)
            .finish()
    }
}

impl fmt::Debug for WorkGroup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(&self.entries).finish()
    }
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Note(text) => f.debug_tuple("Note").field(&text.len()).finish(),
            Self::Call {
                call,
                tool,
                outcome,
            } => f
                .debug_struct("Call")
                .field("call", call)
                .field("tool", tool)
                .field("outcome", outcome)
                .finish(),
        }
    }
}

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
