//! A local task's request: the app's instructions, the task's own turns, answers and stored rounds,
//! and the one tool a local model is offered, read before anything else a build adds (summaries,
//! notes, time, drawings, screens).

use std::collections::BTreeSet;

use kumochi_protocol::message::{ConnectionKind, RunId, ThreadId, ThreadKind};

use super::bound::{fixed_bytes, item_bytes};
use super::build::{instructions, render, runs};
use super::{Body, BuildError, Built, ConnectionTag, InputItem, ModelRequest, Origin, RunSnapshot};
use crate::engines::DRAW;
use crate::store::choice::StoredChoice;
use crate::store::context::Snapshot;

/// Builds the next request of `run` in local task `thread` within `bound` bytes, keeping the
/// newest whole runs that fit, then ends `snapshot`. The model is offered `draw` alone.
///
/// # Errors
/// [`BuildError::Unbound`] unless the thread is a live task whose own saved route is local;
/// [`BuildError::LocalContent`] when it holds what a local task can't: a history call or result,
/// a recall, a note, or a stored round from another route; `TooLarge` with no room when the
/// current run alone is over `bound`, since nothing summarizes a local task.
pub(crate) fn build_local(
    snapshot: Snapshot<'_>,
    run: &RunSnapshot,
    thread: ThreadId,
    current: RunId,
    bound: usize,
) -> Result<Built, BuildError> {
    let built = assemble(&snapshot, run, thread, current, bound)?;
    snapshot.end()?;
    Ok(built)
}

fn assemble(
    snapshot: &Snapshot<'_>,
    run: &RunSnapshot,
    thread: ThreadId,
    current: RunId,
    bound: usize,
) -> Result<Built, BuildError> {
    let source = snapshot
        .source(thread)?
        .filter(|source| source.live)
        .ok_or(BuildError::Deleting)?;
    if run.origin != Origin::Task(thread) || source.kind != ThreadKind::Thread {
        return Err(BuildError::Origin);
    }
    if !matches!(
        snapshot.stored_choice(thread)?,
        StoredChoice::Valid {
            connection: ConnectionKind::LocalChat,
            ..
        }
    ) || !snapshot.bound_to(thread, run.connection)?
    {
        return Err(BuildError::Unbound);
    }
    let items = snapshot.conversation(thread, None, bound)?;
    if !items.iter().all(|item| holds(&item.body, run.connection)) {
        return Err(BuildError::LocalContent);
    }
    let tools: Vec<_> = super::tools(run.origin)
        .into_iter()
        .filter(|tool| tool.name == DRAW)
        .collect();
    let instructions = instructions(run);
    let mut total = fixed_bytes(&instructions, &tools);
    let mut kept: Vec<Vec<InputItem>> = Vec::new();
    let mut reached = BTreeSet::new();
    for segment in runs(snapshot, items, current)?.iter().rev() {
        let input = render(snapshot, run, segment, None, None, &[], &mut reached)?;
        let bytes = input.iter().map(item_bytes).sum::<usize>();
        if total + bytes > bound {
            if kept.is_empty() {
                return Err(BuildError::TooLarge { room: None });
            }
            break;
        }
        total += bytes;
        kept.push(input);
    }
    Ok(Built {
        request: ModelRequest {
            choice: run.choice.clone(),
            instructions,
            input: kept.into_iter().rev().flatten().collect(),
            tools,
        },
        sources: vec![thread],
    })
}

/// Whether a local task bound to `tag` may hold `body`: its turns and answers, and the rounds
/// this route stored under that tag with their results.
fn holds(body: &Body, tag: ConnectionTag) -> bool {
    match body {
        Body::User(_) | Body::Assistant(_) | Body::Narration { .. } | Body::Result { .. } => true,
        Body::Native {
            kind, connection, ..
        } => *kind == Some(ConnectionKind::LocalChat) && *connection == tag,
        Body::Note(_)
        | Body::Call { .. }
        | Body::History { .. }
        | Body::Quoted { .. }
        | Body::Recall { .. } => false,
    }
}
