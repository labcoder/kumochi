//! A local run's request, in a task or Kumo's chat: the app's instructions, the thread's turns and
//! answers with the server's own stored rounds, the drawings on screen, and the one tool a local
//! model is offered. Nothing else a build adds (summaries, notes, time) is read; the screen's
//! picture and lines are added at admission.

use std::collections::BTreeSet;

use kumochi_protocol::message::{ConnectionKind, RunId, ThreadId, ThreadKind};

use super::bound::{fixed_bytes, item_bytes};
use super::build::{
    DRAWING_REFUSED, NO_DRAWING, append_app, append_drawings, local_instructions, render, runs,
};
use super::{
    Body, BuildError, Built, ConnectionTag, InputItem, ModelRequest, Origin, PictureRecipient,
    Role, RunSnapshot,
};
use crate::context::window::Limits;
use crate::drawing::Digest;
use crate::store::choice::StoredChoice;
use crate::store::context::Snapshot;
use crate::store::{Reader, StoreError};

/// Stands in the request for the words of an older turn that ended without any. Some models' own
/// templates refuse a user's message that doesn't follow the assistant's words.
const NO_REPLY: &str = "[No final reply was recorded.]";

/// The refused drawings an answer may hold: the first and three retries.
const REFUSED_DRAWS: u32 = 4;

/// Builds the next request of local `run` in `thread` within `limits`, keeping the newest whole
/// runs that fit, then ends `snapshot`. It reads the runs stored for this server, and what was said
/// in cloud ones; another local server's are left out. The model is offered `draw` alone, or no
/// tool and an instruction saying it can't draw. When it may, the current run's turn says which
/// `drawings` are on screen: those `picture`, this run's own route and model when it may be sent
/// the screen, sees, or the ones off the screen. After [`REFUSED_DRAWS`], or sooner when the turn and
/// its refusals no longer fit beside the tool, the model answers in words.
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
    limits: Limits,
) -> Result<Built, BuildError> {
    let refused = limits.refused_draws > 0;
    let words = Limits {
        refused_draws: REFUSED_DRAWS,
        ..limits.clone()
    };
    let made = |limits| {
        let (turn, scenes) = ((thread, current), (picture, drawings));
        assemble(&snapshot, run, turn, scenes, limits)
    };
    let built = match made(limits) {
        Err(BuildError::TooLarge { .. }) if refused => made(words),
        built => built,
    }?;
    snapshot.end()?;
    Ok(built)
}

fn assemble(
    snapshot: &Snapshot<'_>,
    run: &RunSnapshot,
    (thread, current): (ThreadId, RunId),
    (picture, drawings): (Option<&PictureRecipient>, &Digest),
    Limits {
        bound,
        draw,
        refused_draws,
    }: Limits,
) -> Result<Built, BuildError> {
    let (draw, undrawn) = match draw {
        _ if refused_draws >= REFUSED_DRAWS => (None, Some(DRAWING_REFUSED)),
        None => (None, Some(NO_DRAWING)),
        draw => (draw, None),
    };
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
    let (items, stopped) = snapshot.newest(thread, Reader::Local(run.connection), None, bound)?;
    if !items.iter().all(|item| holds(&item.body, run.connection)) {
        return Err(BuildError::LocalContent);
    }
    let instructions = local_instructions(run, undrawn);
    let tools = Vec::from_iter(draw);
    let mut total = fixed_bytes(&instructions, &tools);
    let mut kept: Vec<Vec<InputItem>> = Vec::new();
    let mut reached = BTreeSet::new();
    let segments = runs(snapshot, items, current)?;
    for (at, segment) in segments.iter().rev().enumerate() {
        let mut input = render(snapshot, run, segment, None, picture, &[], &mut reached)?;
        let role = input.last().map(|last| match last {
            InputItem::Message { role, .. } => Some(*role),
            _ => None,
        });
        if at > 0 && role.is_some_and(|role| role != Some(Role::Assistant)) {
            input.push(InputItem::Message {
                role: Role::Assistant,
                text: NO_REPLY.to_owned(),
            });
        }
        if at == 0 && !tools.is_empty() {
            let unseen = drawings.line_on(run.connection);
            append_drawings(&mut input, drawings, picture, unseen);
        }
        if at == 0 {
            append_app(&mut input, snapshot, thread, Reader::Local(run.connection))?;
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
    let left_out = stopped || kept.len() < segments.len();
    Ok(Built {
        request: ModelRequest {
            choice: run.choice.clone(),
            instructions,
            input: kept.into_iter().rev().flatten().collect(),
            tools,
        },
        sources: vec![thread],
        left_out,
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
