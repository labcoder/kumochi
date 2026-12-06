use std::fmt;

use kumochi_protocol::message::{CallOutcome, RunId, Tool, Work};

use super::{BuildKey, Coordinator, Effect, Run, Stale, admission::Build};
use crate::dispatch::{CallActivity, LedgerKey, Route, ToolOutput};
use crate::engines::{CallId, ToolName};
use crate::store::ToolCallEvent;

#[derive(Default)]
pub(super) struct Activity(Vec<Call>);

impl fmt::Debug for Activity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Activity")
            .field("calls", &self.0.len())
            .finish()
    }
}

struct Call {
    build: BuildKey,
    key: LedgerKey,
    tool: Tool,
    state: State,
}

enum State {
    Open,
    Ended(Option<ToolCallEvent>),
}

#[derive(Clone, Copy)]
pub(super) enum History {
    Buffer,
    AlreadyStored,
}

impl Activity {
    fn position(&self, build: BuildKey, key: &LedgerKey) -> Option<usize> {
        self.0
            .iter()
            .position(|call| call.build == build && call.key == *key)
    }

    fn start(&mut self, build: BuildKey, key: LedgerKey, name: ToolName) -> Option<Work> {
        if self.position(build, &key).is_some() {
            return None;
        }
        let call = u32::try_from(self.0.len()).expect("calls are bounded by the run's budget");
        let tool = match name {
            ToolName::Draw => Tool::Draw,
            ToolName::DraftIssue => Tool::DraftIssue,
            ToolName::SearchHistory => Tool::SearchHistory,
            ToolName::ReadHistory => Tool::ReadHistory,
            ToolName::ListTasks => Tool::ListTasks,
            _ => Tool::Other,
        };
        self.0.push(Call {
            build,
            key,
            tool,
            state: State::Open,
        });
        Some(Work::CallStarted { call, tool })
    }

    fn event(
        &self,
        build: BuildKey,
        key: &LedgerKey,
        outcome: CallOutcome,
    ) -> Option<(usize, ToolCallEvent)> {
        let at = self.position(build, key)?;
        let entry = &self.0[at];
        matches!(entry.state, State::Open).then_some((
            at,
            ToolCallEvent {
                call: u32::try_from(at).expect("calls are bounded by the run's budget"),
                tool: entry.tool,
                outcome,
            },
        ))
    }

    pub(super) fn take_row(&mut self, call: u32) -> Option<ToolCallEvent> {
        match &mut self.0.get_mut(usize::try_from(call).ok()?)?.state {
            State::Ended(row) => row.take(),
            State::Open => None,
        }
    }
}

impl Coordinator {
    pub(super) fn model_answer(
        &mut self,
        run: RunId,
        call: &CallId,
        output: ToolOutput,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        let run = self.current(run)?;
        let key = run.model_caller(call.clone()).key();
        let outcome = run.call_outcome(&key, &output);
        if run.tools.answer(call, output) {
            self.end_activity(&key, outcome, History::Buffer, effects);
        }
        Ok(())
    }

    pub(super) fn start_activity(
        &mut self,
        build: BuildKey,
        key: LedgerKey,
        name: ToolName,
        effects: &mut Vec<Effect>,
    ) -> bool {
        if let Some(work) = self
            .current_attempt(build)
            .and_then(|run| run.activity.start(build, key, name))
        {
            self.work(build, work, effects);
            true
        } else {
            false
        }
    }

    pub(super) fn end_activity(
        &mut self,
        key: &LedgerKey,
        outcome: CallOutcome,
        history: History,
        effects: &mut Vec<Effect>,
    ) {
        let Ok(run) = self.current(key.run) else {
            return;
        };
        let Some(build) = run
            .build
            .as_ref()
            .filter(|build| build.admitted() && build.voided(build.sources()).is_empty())
            .map(Build::key)
        else {
            return;
        };
        if let Route::Mcp(launch) = key.route
            && self.mcp_authorized(build, launch, None).is_err()
        {
            return;
        }
        let Some(run) = self.current_attempt(build) else {
            return;
        };
        let Some((at, event)) = run.activity.event(build, key, outcome) else {
            return;
        };
        run.activity.0[at].state =
            State::Ended(matches!(history, History::Buffer).then_some(event));
        self.work(
            build,
            Work::CallEnded {
                call: event.call,
                outcome,
            },
            effects,
        );
    }
}

impl Run {
    pub(super) fn call_outcome(&self, key: &LedgerKey, output: &ToolOutput) -> CallOutcome {
        match output {
            _ if self.ledger.stopped(key) => CallOutcome::Stopped,
            ToolOutput::Error(_) => CallOutcome::Error,
            ToolOutput::History(_) | ToolOutput::Recall(_)
                if matches!(key.route, Route::Mcp(_)) =>
            {
                CallOutcome::Error
            }
            _ => CallOutcome::Done,
        }
    }

    pub(super) fn mcp_call_event(
        &self,
        key: &LedgerKey,
        output: &ToolOutput,
    ) -> Option<CallActivity> {
        let Route::Mcp(launch) = key.route else {
            return None;
        };
        let authority = self
            .mcp_authority
            .as_ref()
            .filter(|_| self.mcp == Some(launch))?;
        let build = self.build.as_ref().filter(|build| build.admitted())?;
        let (_, event) = self
            .activity
            .event(build.key(), key, self.call_outcome(key, output))?;
        Some(CallActivity {
            event,
            launch: authority.gate.clone(),
            until: authority.until,
        })
    }
}
