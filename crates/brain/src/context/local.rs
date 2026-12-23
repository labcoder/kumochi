//! A local run's request, in a task or Kumo's chat: the app's instructions, the thread's turns and
//! answers with the server's own stored rounds, the drawings on screen, and the one tool a local
//! model is offered. Nothing else a build adds (summaries, notes, time) is read; the screen's
//! picture and lines are added at admission.

use std::collections::BTreeSet;

use kumochi_protocol::message::{ConnectionKind, RunId, ThreadId, ThreadKind};

use super::bound::{fixed_bytes, item_bytes};
use super::build::{append_drawings, instructions, render, runs};
use super::{
    Body, BuildError, Built, ConnectionTag, InputItem, ModelRequest, Origin, PictureRecipient,
    RunSnapshot, ToolSchema,
};
use crate::drawing::Digest;
use crate::engines::DRAW;
use crate::store::choice::StoredChoice;
use crate::store::context::Snapshot;
use crate::store::{Reader, StoreError};

/// Builds the next request of local `run` in `thread` within `bound` bytes, keeping the newest
/// whole runs that fit, then ends `snapshot`. It reads the runs stored for this server, and what
/// was said in cloud ones; another local server's are left out. The model is offered `draw` alone.
/// The
/// current run's turn says which `drawings` are on screen: those `picture`, this run's own route
/// and model when it may be sent the screen, sees, or the ones off the screen.
///
/// # Errors
/// [`BuildError::Unbound`] for a task whose own saved route isn't local and bound to this server;
/// [`BuildError::NoTurn`] when `current` wasn't stored for this server;
/// [`BuildError::LocalContent`] when one of the server's runs holds what it can't: a history call
/// or result, a recall, a note, or a stored round from another route; `TooLarge` with no room when
/// the current run alone is over `bound`, since nothing summarizes for a local model.
pub(crate) fn build_local(
    snapshot: Snapshot<'_>,
    run: &RunSnapshot,
    thread: ThreadId,
    current: RunId,
    picture: Option<&PictureRecipient>,
    drawings: &Digest,
    bound: usize,
) -> Result<Built, BuildError> {
    let built = assemble(
        &snapshot,
        run,
        (thread, current),
        (picture, drawings),
        bound,
    )?;
    snapshot.end()?;
    Ok(built)
}

fn assemble(
    snapshot: &Snapshot<'_>,
    run: &RunSnapshot,
    (thread, current): (ThreadId, RunId),
    (picture, drawings): (Option<&PictureRecipient>, &Digest),
    bound: usize,
) -> Result<Built, BuildError> {
    let source = snapshot
        .source(thread)?
        .filter(|source| source.live)
        .ok_or(BuildError::Deleting)?;
    let owns = match run.origin {
        Origin::Kumo => source.kind == ThreadKind::Main,
        Origin::Task(task) => task == thread && source.kind == ThreadKind::Thread,
    };
    if !owns {
        return Err(BuildError::Origin);
    }
    let kept = || -> Result<bool, StoreError> {
        Ok(matches!(
            snapshot.stored_choice(thread)?,
            StoredChoice::Valid {
                connection: ConnectionKind::LocalChat,
                ..
            }
        ) && snapshot.bound_to(thread, run.connection)?)
    };
    if source.kind == ThreadKind::Thread && !kept()? {
        return Err(BuildError::Unbound);
    }
    if !snapshot.stored_for(current, run.connection)? {
        return Err(BuildError::NoTurn);
    }
    let items = snapshot.conversation(thread, Reader::Local(run.connection), None, bound)?;
    if !items.iter().all(|item| holds(&item.body, run.connection)) {
        return Err(BuildError::LocalContent);
    }
    let tools = vec![ToolSchema {
        name: DRAW,
        description: include_str!("../../prompts/draw-local.md"),
        parameters: serde_json::from_str(include_str!("../../prompts/draw-local.json"))
            .expect("the local draw schema is valid JSON"),
    }];
    let instructions = instructions(run);
    let mut total = fixed_bytes(&instructions, &tools);
    let mut kept: Vec<Vec<InputItem>> = Vec::new();
    let mut reached = BTreeSet::new();
    for (at, segment) in runs(snapshot, items, current)?.iter().rev().enumerate() {
        let mut input = render(snapshot, run, segment, None, picture, &[], &mut reached)?;
        if at == 0 {
            let unseen = drawings.line_on(run.connection);
            append_drawings(&mut input, drawings, picture, unseen);
        }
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

/// Whether a request to the server `tag` names may hold `body`: turns and answers, and the rounds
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
