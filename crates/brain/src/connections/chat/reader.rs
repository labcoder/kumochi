//! A Chat Completions event stream, read over the shared bounded SSE framer: the answer's text and
//! the calls the model makes, as pieces borrowed from the chunk that held them. A stream completes
//! only on one finish that matches what it carried, then `[DONE]`, then the end of the body with
//! nothing after.

#[cfg(test)]
mod tests;

use std::fmt;
use std::ops::ControlFlow;

use serde_json::{Map, Value};

use crate::connections::model::framer::{Framer, Limit};
use crate::connections::model::sse::MAX_TEXT_BYTES;
use crate::engines::CallId;
use crate::json::literal;

/// The most calls one round may start.
pub(crate) const MAX_CALLS: usize = 64;
/// The longest tool name a call may carry; an id is bounded by [`CallId::MAX`].
pub(crate) const MAX_NAME_BYTES: usize = 64;
/// A round's call ids, names and arguments together [guess], as on the other routes.
pub(crate) const MAX_CALL_BYTES: usize = 1024 * 1024;

/// What the stream hands out, in order.
#[derive(Clone, Copy)]
pub(crate) enum Piece<'a> {
    /// The next piece of the answer's text.
    Text(&'a str),
    /// A call starts: the first time the stream names its index.
    CallStarted {
        index: usize,
        id: &'a str,
        name: &'a str,
    },
    /// The next piece of a started call's arguments.
    CallArguments { index: usize, delta: &'a str },
}

impl fmt::Debug for Piece<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(text) => f.debug_struct("Text").field("bytes", &text.len()).finish(),
            Self::CallStarted { index, id, name } => f
                .debug_struct("CallStarted")
                .field("index", index)
                .field("id_bytes", &id.len())
                .field("name_bytes", &name.len())
                .finish(),
            Self::CallArguments { index, delta } => f
                .debug_struct("CallArguments")
                .field("index", index)
                .field("bytes", &delta.len())
                .finish(),
        }
    }
}

/// How a completed stream ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// An answer with no call.
    Stop,
    /// At least one call, for the caller to run.
    ToolCalls,
}

/// Why a stream didn't complete. It carries no stream text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Broken {
    /// Bytes that aren't this stream, or a cap passed.
    Protocol,
    /// The server reported an error inside the stream.
    Provider,
    /// The model stopped at its length limit.
    Incomplete,
    /// The body ended before `[DONE]`.
    Truncated,
}

impl From<Limit> for Broken {
    fn from(_: Limit) -> Self {
        Self::Protocol
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Open,
    /// The finish arrived.
    Finished(End),
    /// `[DONE]` followed it; nothing more may come.
    Done(End),
    Failed(Broken),
}

/// One stream. A failure is final: later bytes can't undo it.
#[derive(Default)]
pub(crate) struct Reader {
    framer: Framer,
    round: Round,
}

/// What the stream has carried so far.
#[derive(Default)]
struct Round {
    /// Whether the model produced anything: reasoning, text, a call or its finish. A role or an
    /// empty delta, which a server may send while its model loads, isn't that.
    heard: bool,
    state: State,
    text: usize,
    /// Each started call's id, in index order.
    calls: Vec<CallId>,
    call_bytes: usize,
}

impl fmt::Debug for Reader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatReader")
            .field("text_bytes", &self.round.text)
            .field("calls", &self.round.calls.len())
            .field("call_bytes", &self.round.call_bytes)
            .field("state", &self.round.state)
            .finish_non_exhaustive()
    }
}

impl Reader {
    /// Reads the stream's next bytes, handing each piece to `on` in order. A piece `on` breaks at
    /// fails the stream there as [`Broken::Protocol`], before anything after it is read.
    ///
    /// # Errors
    /// The first failure, for this call and every later one.
    pub(crate) fn feed(
        &mut self,
        bytes: &[u8],
        on: &mut impl FnMut(Piece<'_>) -> ControlFlow<()>,
    ) -> Result<(), Broken> {
        if let State::Failed(broken) = self.round.state {
            return Err(broken);
        }
        let round = &mut self.round;
        let fed = self.framer.feed(bytes, &mut |data| round.event(data, on));
        if let Err(broken) = fed {
            self.round.state = State::Failed(broken);
            return Err(broken);
        }
        Ok(())
    }

    /// Whether the model's first output has arrived: reasoning, text, a call or its finish.
    pub(crate) fn heard(&self) -> bool {
        self.round.heard
    }

    /// How the stream ended, once its body has ended.
    ///
    /// # Errors
    /// [`Broken::Truncated`] unless `[DONE]` followed the finish, [`Broken::Protocol`] when part
    /// of an event follows `[DONE]`, or the failure already seen.
    pub(crate) fn finish(&self) -> Result<End, Broken> {
        match self.round.state {
            State::Done(_) if self.framer.pending() => Err(Broken::Protocol),
            State::Done(end) => Ok(end),
            State::Failed(broken) => Err(broken),
            State::Open | State::Finished(_) => Err(Broken::Truncated),
        }
    }
}

impl Round {
    /// Reads one event's data. Each chunk is JSON with no repeated member, holding one choice at
    /// index 0 whose delta carries the assistant's text, its calls, and any reasoning, which is
    /// discarded.
    fn event(
        &mut self,
        data: &[u8],
        on: &mut impl FnMut(Piece<'_>) -> ControlFlow<()>,
    ) -> Result<ControlFlow<()>, Broken> {
        if matches!(self.state, State::Done(_)) {
            return Err(Broken::Protocol);
        }
        if data == b"[DONE]" {
            let State::Finished(end) = self.state else {
                return Err(Broken::Protocol);
            };
            self.state = State::Done(end);
            return Ok(ControlFlow::Continue(()));
        }
        let chunk = literal(data).map_err(|_| Broken::Protocol)?;
        if chunk.get("error").is_some() {
            return Err(Broken::Provider);
        }
        let [choice] = chunk["choices"].as_array().map_or_default(Vec::as_slice) else {
            return Err(Broken::Protocol);
        };
        let delta = choice["delta"].as_object().ok_or(Broken::Protocol)?;
        if choice["index"].as_u64() != Some(0) {
            return Err(Broken::Protocol);
        }
        for (key, value) in delta {
            let allowed = match key.as_str() {
                "content" | "tool_calls" => true,
                "role" => value.is_null() || value.as_str() == Some("assistant"),
                // A thinking model's reasoning, which isn't part of the answer, is discarded:
                // llama-server names it `reasoning_content`, Ollama `reasoning`.
                "reasoning_content" | "reasoning" => {
                    self.heard |= value.as_str().is_some_and(|text| !text.is_empty());
                    value.is_null() || value.is_string()
                }
                _ => value.is_null(),
            };
            if !allowed {
                return Err(Broken::Protocol);
            }
        }
        let open = self.state == State::Open;
        match delta.get("content").unwrap_or(&Value::Null) {
            Value::Null => {}
            Value::String(content) if content.is_empty() => {}
            Value::String(content) if open => {
                self.heard = true;
                self.text += content.len();
                if self.text > MAX_TEXT_BYTES {
                    return Err(Broken::Protocol);
                }
                hand(on, Piece::Text(content))?;
            }
            _ => return Err(Broken::Protocol),
        }
        match delta.get("tool_calls").unwrap_or(&Value::Null) {
            Value::Null => {}
            Value::Array(entries) if entries.is_empty() => {}
            Value::Array(entries) if open => {
                for entry in entries {
                    self.call(entry.as_object().ok_or(Broken::Protocol)?, on)?;
                }
            }
            _ => return Err(Broken::Protocol),
        }
        match &choice["finish_reason"] {
            Value::Null => {}
            Value::String(reason) if open && reason == "length" => return Err(Broken::Incomplete),
            Value::String(reason) if open => {
                self.heard = true;
                self.state = State::Finished(match (reason.as_str(), self.calls.is_empty()) {
                    ("stop", true) => End::Stop,
                    ("tool_calls", false) => End::ToolCalls,
                    _ => return Err(Broken::Protocol),
                });
            }
            _ => return Err(Broken::Protocol),
        }
        Ok(ControlFlow::Continue(()))
    }

    /// Reads one `tool_calls` entry. The first entry for an index starts its call, with an id
    /// and a name; indexes start in order. Later entries for it carry only arguments.
    fn call(
        &mut self,
        entry: &Map<String, Value>,
        on: &mut impl FnMut(Piece<'_>) -> ControlFlow<()>,
    ) -> Result<(), Broken> {
        let function = match entry.get("function") {
            None | Some(Value::Null) => None,
            Some(Value::Object(function)) => Some(function),
            Some(_) => return Err(Broken::Protocol),
        };
        if !only(entry, &["index", "id", "type", "function"])
            || function.is_some_and(|function| !only(function, &["name", "arguments"]))
        {
            return Err(Broken::Protocol);
        }
        let index = entry
            .get("index")
            .and_then(Value::as_u64)
            .and_then(|index| usize::try_from(index).ok())
            .ok_or(Broken::Protocol)?;
        let (id, kind) = (field(Some(entry), "id"), field(Some(entry), "type"));
        let name = field(function, "name");
        if index == self.calls.len() {
            let (Value::String(id), Value::String(name)) = (id, name) else {
                return Err(Broken::Protocol);
            };
            let typed = kind.is_null() || kind.as_str() == Some("function");
            let repeated = self.calls.iter().any(|call| call.as_str() == id);
            if self.calls.len() == MAX_CALLS
                || !typed
                || repeated
                || !(1..=MAX_NAME_BYTES).contains(&name.len())
            {
                return Err(Broken::Protocol);
            }
            let call = CallId::new(id).map_err(|_| Broken::Protocol)?;
            self.heard = true;
            self.charge(id.len() + name.len())?;
            self.calls.push(call);
            hand(on, Piece::CallStarted { index, id, name })?;
        } else if index > self.calls.len() || !id.is_null() || !kind.is_null() || !name.is_null() {
            return Err(Broken::Protocol);
        }
        match field(function, "arguments") {
            Value::Null => {}
            Value::String(delta) if delta.is_empty() => {}
            Value::String(delta) => {
                self.charge(delta.len())?;
                hand(on, Piece::CallArguments { index, delta })?;
            }
            _ => return Err(Broken::Protocol),
        }
        Ok(())
    }

    /// Counts call bytes before they're handed out.
    fn charge(&mut self, bytes: usize) -> Result<(), Broken> {
        self.call_bytes += bytes;
        if self.call_bytes > MAX_CALL_BYTES {
            return Err(Broken::Protocol);
        }
        Ok(())
    }
}

/// Hands `piece` to `on`; one it breaks at is `Protocol`.
fn hand(on: &mut impl FnMut(Piece<'_>) -> ControlFlow<()>, piece: Piece<'_>) -> Result<(), Broken> {
    match on(piece) {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(()) => Err(Broken::Protocol),
    }
}

/// Whether every member of `object` other than `keys` is null.
fn only(object: &Map<String, Value>, keys: &[&str]) -> bool {
    object
        .iter()
        .all(|(key, value)| keys.contains(&key.as_str()) || value.is_null())
}

/// `key` in `object`, null when either is missing.
fn field<'a>(object: Option<&'a Map<String, Value>>, key: &str) -> &'a Value {
    object
        .and_then(|object| object.get(key))
        .unwrap_or(&Value::Null)
}
