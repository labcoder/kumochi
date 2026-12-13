//! A Chat Completions request body: the four kinds of message it may hold, the tools it offers,
//! and its bytes on the wire. A body that pairs its calls and results wrongly, or carries more than
//! one sealed picture, can't be built.

use std::collections::HashSet;
use std::fmt;

use base64::display::Base64Display;
use base64::engine::general_purpose::STANDARD;
use kumochi_protocol::Secret;
use kumochi_protocol::message::ModelSlug;
use serde::ser::{Serialize, SerializeMap, Serializer};
use zeroize::Zeroizing;

use crate::connections::model::{MAX_REQUEST_BYTES, serialized_len};
use crate::context::{BOUND, Jpeg, ToolSchema};
use crate::screen::JPEG_CAP;

const DATA_URL: &str = "data:image/jpeg;base64,";
/// What a picture adds to its user message, besides the text and the base64.
const PICTURED: &str = r#"[{"type":"text","text":},{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,"}}]"#;
// A body at its bound with the largest picture still fits the transport's request cap.
const _: () = assert!(
    BOUND + PICTURED.len() + JPEG_CAP.div_ceil(3) * 4 <= MAX_REQUEST_BYTES,
    "a bound body with the largest picture is over the request cap"
);

/// One message of the body.
#[derive(Clone, Copy)]
pub(crate) enum Message<'a> {
    /// The app's instructions.
    System(&'a str),
    /// The user's text, and the one picture a body may carry.
    User {
        text: &'a str,
        picture: Option<&'a Jpeg>,
    },
    /// The model's text, then the calls it made after it.
    Assistant {
        text: &'a str,
        calls: &'a [Call<'a>],
    },
    /// A call's answer, right after the assistant message that made the call.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the local engine sends calls and results from OSC-1134's PR 2"
        )
    )]
    Tool { call: &'a str, output: &'a str },
}

impl fmt::Debug for Message<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::System(text) => f
                .debug_struct("System")
                .field("text_bytes", &text.len())
                .finish(),
            Self::User { text, picture } => f
                .debug_struct("User")
                .field("text_bytes", &text.len())
                .field("picture", picture)
                .finish(),
            Self::Assistant { text, calls } => f
                .debug_struct("Assistant")
                .field("text_bytes", &text.len())
                .field("calls", calls)
                .finish(),
            Self::Tool { call, output } => f
                .debug_struct("Tool")
                .field("call_bytes", &call.len())
                .field("output_bytes", &output.len())
                .finish(),
        }
    }
}

/// One call the model made, as the wire writes it back.
#[derive(Clone, Copy)]
pub(crate) struct Call<'a> {
    pub(crate) id: &'a str,
    pub(crate) name: &'a str,
    /// The arguments' JSON object, sent as a string.
    pub(crate) arguments: &'a str,
}

impl fmt::Debug for Call<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Call")
            .field("id_bytes", &self.id.len())
            .field("name_bytes", &self.name.len())
            .field("arguments_bytes", &self.arguments.len())
            .finish()
    }
}

/// Why no body was built; nothing was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refused;

/// A request's JSON, checked before any connection is made. Its bytes are zeroed when it drops.
pub(crate) struct ChatBody {
    bytes: Secret<Zeroizing<Vec<u8>>>,
    pictured: bool,
}

impl ChatBody {
    /// The streamed request for `model` with `messages`, offering `tools`.
    ///
    /// # Errors
    /// [`Refused`] unless each assistant message's calls are answered once each, in order, by
    /// the tool messages right after it, with no id twice and no result alone; unless the body
    /// ends with a user or tool message; for a second picture, one that isn't a sealed capture
    /// within [`JPEG_CAP`], or JSON past [`MAX_REQUEST_BYTES`].
    pub(crate) fn new(
        model: &ModelSlug,
        messages: &[Message<'_>],
        tools: &[ToolSchema],
    ) -> Result<Self, Refused> {
        let pictured = checked(messages)?;
        let wire = Wire {
            model: model.as_str(),
            messages,
            tools: Offers(tools),
            stream: true,
        };
        let len = serialized_len(&wire);
        if len > MAX_REQUEST_BYTES {
            return Err(Refused);
        }
        // Sized first, so the buffer never grows and leaves a copy behind.
        let mut bytes = Zeroizing::new(Vec::with_capacity(len));
        serde_json::to_writer(&mut *bytes, &wire).map_err(|_| Refused)?;
        Ok(Self {
            bytes: Secret::new(bytes),
            pictured,
        })
    }

    /// Whether the body carries a picture, which only a lease with a picture grant may write.
    pub(crate) fn pictured(&self) -> bool {
        self.pictured
    }

    /// The JSON; the transport adds its own head.
    pub(crate) fn json(&self) -> &[u8] {
        self.bytes.expose()
    }
}

impl fmt::Debug for ChatBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatBody")
            .field("bytes", &self.json().len())
            .field("pictured", &self.pictured)
            .finish()
    }
}

/// Whether `messages` pair every call with its result and end where a model answers; returns
/// whether they carry the body's one picture.
fn checked(messages: &[Message<'_>]) -> Result<bool, Refused> {
    let mut ids = HashSet::new();
    let mut unanswered: &[Call<'_>] = &[];
    let mut pictured = false;
    for message in messages {
        match *message {
            Message::Tool { call, .. } => match unanswered {
                [first, rest @ ..] if first.id == call => unanswered = rest,
                _ => return Err(Refused),
            },
            _ if !unanswered.is_empty() => return Err(Refused),
            Message::Assistant { calls, .. } => {
                if !calls.iter().all(|call| ids.insert(call.id)) {
                    return Err(Refused);
                }
                unanswered = calls;
            }
            Message::User {
                picture: Some(picture),
                ..
            } => {
                let sealed = picture
                    .capture()
                    .is_some_and(|(jpeg, _)| jpeg.len() <= JPEG_CAP);
                if pictured || !sealed {
                    return Err(Refused);
                }
                pictured = true;
            }
            Message::System(_) | Message::User { picture: None, .. } => {}
        }
    }
    let answerable = matches!(
        messages.last(),
        Some(Message::User { .. } | Message::Tool { .. })
    );
    if !answerable || !unanswered.is_empty() {
        return Err(Refused);
    }
    Ok(pictured)
}

#[derive(serde::Serialize)]
struct Wire<'a> {
    model: &'a str,
    messages: &'a [Message<'a>],
    #[serde(skip_serializing_if = "Offers::is_empty")]
    tools: Offers<'a>,
    stream: bool,
}

impl Serialize for Message<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        match *self {
            Self::System(text) => {
                map.serialize_entry("role", "system")?;
                map.serialize_entry("content", text)?;
            }
            Self::User {
                text,
                picture: None,
            } => {
                map.serialize_entry("role", "user")?;
                map.serialize_entry("content", text)?;
            }
            Self::User {
                text,
                picture: Some(picture),
            } => {
                map.serialize_entry("role", "user")?;
                map.serialize_entry(
                    "content",
                    &(
                        Part::Text { text },
                        Part::ImageUrl {
                            image_url: Url {
                                url: DataUrl(picture),
                            },
                        },
                    ),
                )?;
            }
            Self::Assistant { text, calls } => {
                map.serialize_entry("role", "assistant")?;
                map.serialize_entry("content", text)?;
                if !calls.is_empty() {
                    map.serialize_entry("tool_calls", calls)?;
                }
            }
            Self::Tool { call, output } => {
                map.serialize_entry("role", "tool")?;
                map.serialize_entry("tool_call_id", call)?;
                map.serialize_entry("content", output)?;
            }
        }
        map.end()
    }
}

impl Serialize for Call<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(serde::Serialize)]
        struct Function<'a> {
            name: &'a str,
            arguments: &'a str,
        }
        let mut map = serializer.serialize_map(Some(3))?;
        map.serialize_entry("id", self.id)?;
        map.serialize_entry("type", "function")?;
        map.serialize_entry(
            "function",
            &Function {
                name: self.name,
                arguments: self.arguments,
            },
        )?;
        map.end()
    }
}

/// One part of a pictured user message's content: its text, then its picture.
#[derive(serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Part<'a> {
    Text { text: &'a str },
    ImageUrl { image_url: Url<'a> },
}

#[derive(serde::Serialize)]
struct Url<'a> {
    url: DataUrl<'a>,
}

/// A picture as a `data:` URL, base64 written straight into the body's buffer, so the picture
/// is never copied into a string of its own.
struct DataUrl<'a>(&'a Jpeg);

impl Serialize for DataUrl<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl fmt::Display for DataUrl<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (jpeg, _) = self.0.capture().ok_or(fmt::Error)?;
        f.write_str(DATA_URL)?;
        Base64Display::new(jpeg, &STANDARD).fmt(f)
    }
}

/// The tools a body offers, each as a function.
struct Offers<'a>(&'a [ToolSchema]);

impl Offers<'_> {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for Offers<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(serde::Serialize)]
        struct Offer<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            function: Function<'a>,
        }
        #[derive(serde::Serialize)]
        struct Function<'a> {
            name: &'a str,
            description: &'a str,
            parameters: &'a serde_json::Value,
        }
        serializer.collect_seq(self.0.iter().map(|tool| Offer {
            kind: "function",
            function: Function {
                name: tool.name,
                description: tool.description,
                parameters: &tool.parameters,
            },
        }))
    }
}

#[cfg(test)]
mod tests;
