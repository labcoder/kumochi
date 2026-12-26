//! The local engine: one Chat Completions round per start to the model server on this computer,
//! carrying the app's instructions, a local task's turns, answers and stored rounds, and its tool
//! offer (docs/development/engines.md, "The local engine"). Nothing builds it while
//! [`LOCAL_CHAT`] is off.
//!
//! [`LOCAL_CHAT`]: kumochi_protocol::constants::LOCAL_CHAT

use std::fmt;
use std::ops::ControlFlow;
use std::time::Duration;

use kumochi_protocol::message::{ConnectionKind, LocalModelId, ModelSlug};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout_at};

use super::chat::{Mapper, encode};
use super::{Answer, Engine, EngineFailure, Finish, Round, RunRequest, SendGate, TurnEvent};
use crate::config::tuning::ModelTuning;
use crate::connections::chat::reader::Piece;
use crate::connections::chat::request::Thinking;
use crate::connections::local::endpoint::LoopbackEndpoint;
use crate::connections::local::{self, Failure, Sink};
use crate::connections::model::budget::Budget;
use crate::connections::model::fence::Fence;
use crate::context::ModelRequest;

/// Answers a local task's runs on one endpoint and model, which never change, while the server's
/// `fence` is open: replacing or removing the server revokes it.
#[derive(Clone)]
pub(crate) struct LocalEngine {
    endpoint: LoopbackEndpoint,
    /// What a run's choice names this server and model by.
    slug: ModelSlug,
    /// What it asks the server for the model by.
    model: LocalModelId,
    /// The most tokens an answer may take.
    answer: u32,
    /// What each request says of thinking.
    thinking: Thinking,
    budget: Budget,
    fence: Fence,
}

impl LocalEngine {
    pub(crate) fn new(
        endpoint: LoopbackEndpoint,
        slug: ModelSlug,
        model: LocalModelId,
        answer: u32,
        thinking: Thinking,
        budget: Budget,
        fence: Fence,
    ) -> Self {
        Self {
            endpoint,
            slug,
            model,
            answer,
            thinking,
            budget,
            fence,
        }
    }
}

impl fmt::Debug for LocalEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalEngine")
            .field("budget", &self.budget)
            .finish_non_exhaustive()
    }
}

impl Engine for LocalEngine {
    fn start(&self, request: RunRequest, events: mpsc::Sender<TurnEvent>, gate: SendGate) -> Round {
        let engine = self.clone();
        Box::pin(async move {
            let mut mapper = Mapper::new(&request.request);
            let finish = round(&engine, &request.request, &events, gate, &mut mapper).await;
            deliver(
                &events,
                &mut mapper,
                finish,
                ModelTuning::default().backpressure,
            )
            .await;
        })
    }
}

/// The pinned request's body, then the ask inside the send, then the stream. A Rebuild was
/// never written, so the coordinator builds it again.
async fn round(
    engine: &LocalEngine,
    request: &ModelRequest,
    events: &mpsc::Sender<TurnEvent>,
    gate: SendGate,
    mapper: &mut Mapper,
) -> Finish {
    let failed = |failure| Finish::Failed(EngineFailure::Local(failure));
    let pinned = request.choice.as_ref().is_some_and(|choice| {
        choice.connection == ConnectionKind::LocalChat && choice.model == engine.slug
    });
    if !pinned {
        return failed(Failure::Request);
    }
    let Ok(body) = encode(&engine.model, request, engine.answer, engine.thinking) else {
        return failed(Failure::Request);
    };
    let ask = async {
        match gate.ask().await {
            Answer::Grant(lease) => Some(lease),
            Answer::Rebuild => None,
        }
    };
    let out = Pending {
        mapper: &mut *mapper,
        events,
    };
    let end = match local::stream(
        engine.endpoint,
        &engine.fence,
        &body,
        ask,
        &engine.budget,
        out,
    )
    .await
    {
        Ok(end) => end,
        Err(Failure::Rebuild) => return Finish::ReceiptOrdered,
        Err(failure) => return failed(failure),
    };
    match mapper.end(end) {
        Ok(()) => Finish::Completed,
        Err(broken) => failed(broken.into()),
    }
}

/// The events the last read left, then the round's outcome, all within one `wait` for room.
/// Events before a failure arrive before it; nothing arrives late, and events whose wait for room
/// was cut, by their own cutoff or the round's deadline, never get a second.
async fn deliver(
    events: &mpsc::Sender<TurnEvent>,
    pending: &mut Mapper,
    finish: Finish,
    wait: Duration,
) {
    let by = Instant::now() + wait;
    let cut = matches!(
        finish,
        Finish::Failed(EngineFailure::Local(
            Failure::Backpressure | Failure::Deadline | Failure::Retired
        ))
    );
    let left = std::iter::from_fn(|| pending.pop()).filter(|_| !cut);
    for event in left.chain([TurnEvent::Finished(finish)]) {
        // A round whose outcome can't be told is reported by its pump as unfinished.
        let Ok(Ok(room)) = timeout_at(by, events.reserve()).await else {
            return;
        };
        if Instant::now() >= by {
            return;
        }
        room.send(event);
    }
}

/// A read's events, each handed on only once the round's channel has room for it.
struct Pending<'a> {
    mapper: &'a mut Mapper,
    events: &'a mpsc::Sender<TurnEvent>,
}

impl Sink for Pending<'_> {
    fn piece(&mut self, piece: Piece<'_>) -> ControlFlow<()> {
        self.mapper.piece(piece)
    }

    fn heard(&mut self) {
        self.mapper.heard();
    }

    async fn taken(&mut self, by: Instant) -> ControlFlow<()> {
        while self.mapper.holds() {
            let Ok(room) = self.events.reserve().await else {
                return ControlFlow::Break(());
            };
            // Room found as the cutoff passed takes nothing: the caller's wait reports it.
            if Instant::now() >= by {
                return std::future::pending().await;
            }
            if let Some(event) = self.mapper.pop() {
                room.send(event);
            }
        }
        ControlFlow::Continue(())
    }
}

#[cfg(test)]
mod tests;
