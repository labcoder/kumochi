//! The provider-neutral half of a Chat Completions engine: a built request as a wire body, and a
//! stream's pieces as turn events (docs/development/engines.md, "The local engine").

use std::borrow::Cow;
use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use std::ops::ControlFlow;

use kumochi_protocol::message::LocalModelId;

use super::anthropic::encode::NOTE;
use super::{CallId, Opaque, ToolName, TurnEvent};
use crate::connections::chat::reader::{Broken, End, Piece};
use crate::connections::chat::request::{
    Call, ChatBody, Message, Refused, Shown, StoredCall, Thinking, object_arguments,
};
use crate::context::{InputItem, ModelRequest, Role};

/// `request` as a Chat Completions body for `model`: the instructions as `system`, then each
/// message, each stored call joined to the assistant text before it, each result as a `tool`
/// message, and pictures and each developer line joined to the user message they follow, the
/// line as a `Kumochi note:`, since the servers' chat templates don't all take a developer role.
///
/// # Errors
/// [`Refused`] for a history call, a screen draw, a native item that isn't a stored chat call, a
/// picture or developer line that doesn't follow a user message, a picture right after another
/// with no label between them, or a body [`ChatBody::new`]
/// refuses.
pub(crate) fn encode(
    model: &LocalModelId,
    request: &ModelRequest,
    max_tokens: u32,
    thinking: Thinking,
) -> Result<ChatBody, Refused> {
    let mut parts: Vec<Part<'_>> = Vec::with_capacity(request.input.len());
    let mut label = None;
    for item in &request.input {
        match item {
            InputItem::Message {
                role: Role::User,
                text,
            } => parts.push(Part::User(Cow::Borrowed(text), Vec::new())),
            InputItem::Message {
                role: Role::Assistant,
                text,
            } => match parts.last_mut() {
                Some(Part::Assistant(open, calls)) if calls.is_empty() => {
                    open.to_mut().push_str(text);
                }
                _ => parts.push(Part::Assistant(Cow::Borrowed(text), Vec::new())),
            },
            InputItem::Native(item) => {
                let call = Call::stored(item.bytes()).ok_or(Refused)?;
                match parts.last_mut() {
                    Some(Part::Assistant(_, calls)) => calls.push(call),
                    _ => parts.push(Part::Assistant(Cow::Borrowed(""), vec![call])),
                }
            }
            InputItem::FunctionOutput { call, output } => {
                parts.push(Part::Tool(call.as_str(), output));
            }
            InputItem::ImageLabel(text) => label = Some(text.as_str()),
            InputItem::Image(picture) => match parts.last_mut() {
                Some(Part::User(_, pictures)) if pictures.is_empty() || label.is_some() => {
                    let label = label.take();
                    pictures.push(Shown { label, picture });
                }
                _ => return Err(Refused),
            },
            InputItem::Message {
                role: Role::Developer,
                text,
            } => match parts.last_mut() {
                Some(Part::User(open, _)) => {
                    let open = open.to_mut();
                    open.push_str("\n\n");
                    open.push_str(NOTE);
                    open.push_str(text);
                }
                _ => return Err(Refused),
            },
            InputItem::FunctionCall { .. } | InputItem::ScreenDraw(_) => return Err(Refused),
        }
    }
    let calls: Vec<Vec<Call<'_>>> = parts
        .iter()
        .map(|part| match part {
            Part::Assistant(_, stored) => stored.iter().map(StoredCall::call).collect(),
            Part::User(..) | Part::Tool(..) => Vec::new(),
        })
        .collect();
    let mut messages = Vec::with_capacity(parts.len() + 1);
    messages.push(Message::System(&request.instructions));
    for (part, calls) in parts.iter().zip(&calls) {
        messages.push(match part {
            Part::User(text, pictures) => Message::User { text, pictures },
            Part::Assistant(text, _) => Message::Assistant { text, calls },
            Part::Tool(call, output) => Message::Tool { call, output },
        });
    }
    ChatBody::new(model, &messages, &request.tools, max_tokens, thinking)
}

/// A message being gathered from the request's items.
enum Part<'a> {
    User(Cow<'a, str>, Vec<Shown<'a>>),
    Assistant(Cow<'a, str>, Vec<StoredCall>),
    Tool(&'a str, &'a str),
}

/// One round's pieces as turn events, held until they're taken. Each call's arguments are kept
/// until the round ends, when every call must read as one JSON object before any becomes ready.
pub(crate) struct Mapper {
    /// The ids of the calls the request sent back, which no call of this round may reuse.
    sent: BTreeSet<String>,
    calls: Vec<Open>,
    events: VecDeque<TurnEvent>,
}

/// A call this round started.
struct Open {
    call: CallId,
    name: String,
    arguments: String,
}

impl Mapper {
    /// A round of `request`, whose stored calls' ids this round's calls may not reuse.
    pub(crate) fn new(request: &ModelRequest) -> Self {
        let sent = request
            .input
            .iter()
            .filter_map(|item| match item {
                InputItem::Native(item) => Call::stored(item.bytes()),
                _ => None,
            })
            .map(|call| call.id().to_owned())
            .collect();
        Self {
            sent,
            calls: Vec::new(),
            events: VecDeque::new(),
        }
    }

    /// Takes the stream's next piece; `Break` refuses a call whose id the request already sent.
    pub(crate) fn piece(&mut self, piece: Piece<'_>) -> ControlFlow<()> {
        match piece {
            Piece::Text(text) => match self.events.back_mut() {
                Some(TurnEvent::TextDelta(open)) => open.push_str(text),
                _ => self.events.push_back(TurnEvent::TextDelta(text.to_owned())),
            },
            Piece::CallStarted { index, id, name } => {
                let Ok(call) = CallId::new(id) else {
                    return ControlFlow::Break(());
                };
                if index != self.calls.len() || self.sent.contains(id) {
                    return ControlFlow::Break(());
                }
                self.events.push_back(TurnEvent::ToolCallStarted {
                    call: call.clone(),
                    name: ToolName::from_wire(name),
                });
                self.calls.push(Open {
                    call,
                    name: name.to_owned(),
                    arguments: String::new(),
                });
            }
            Piece::CallArguments { index, delta } => {
                let Some(open) = self.calls.get_mut(index) else {
                    return ControlFlow::Break(());
                };
                open.arguments.push_str(delta);
                self.events.push_back(TurnEvent::ToolArgsDelta {
                    call: open.call.clone(),
                    delta: delta.to_owned(),
                });
            }
        }
        ControlFlow::Continue(())
    }

    /// The model's first output arrived; said ahead of the pieces it came as.
    pub(crate) fn heard(&mut self) {
        self.events.push_front(TurnEvent::Began);
    }

    /// Ends the round as `end` says: after calls, each one's arguments in index order, then its
    /// stored item.
    ///
    /// # Errors
    /// [`Broken::Protocol`] when a call's arguments aren't one JSON object or its item is over
    /// [`Opaque::MAX`]; then no call of the round becomes ready.
    pub(crate) fn end(&mut self, end: End) -> Result<(), Broken> {
        if end == End::Stop {
            return Ok(());
        }
        let mut ready = Vec::with_capacity(self.calls.len() * 2);
        for (index, open) in self.calls.iter().enumerate() {
            let written = Call {
                id: open.call.as_str(),
                name: &open.name,
                arguments: &open.arguments,
            }
            .written();
            if !object_arguments(&open.arguments) {
                return Err(Broken::Protocol);
            }
            let item = Opaque::new(written.into_bytes()).map_err(|_| Broken::Protocol)?;
            let index = u32::try_from(index).map_err(|_| Broken::Protocol)?;
            ready.push(TurnEvent::ToolCallReady {
                call: open.call.clone(),
                args: open.arguments.clone(),
            });
            ready.push(TurnEvent::OutputItem { index, item });
        }
        self.events.extend(ready);
        Ok(())
    }

    /// Whether events wait to be taken.
    pub(crate) fn holds(&self) -> bool {
        !self.events.is_empty()
    }

    /// The oldest event not yet taken.
    pub(crate) fn pop(&mut self) -> Option<TurnEvent> {
        self.events.pop_front()
    }
}

impl fmt::Debug for Mapper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatMapper")
            .field("sent", &self.sent.len())
            .field("calls", &self.calls.len())
            .field("events", &self.events)
            .finish()
    }
}

#[cfg(test)]
mod tests;
