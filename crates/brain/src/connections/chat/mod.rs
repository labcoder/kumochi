//! `OpenAI`'s Chat Completions wire, which llama.cpp's `llama-server`, Ollama and LM Studio all
//! speak: what a request body may hold, and how its event stream reads. It has no endpoint,
//! socket or credential; [`local`](super::local) carries it. See docs/development/engines.md,
//! "The Chat Completions wire".

pub(crate) mod reader;
pub(crate) mod request;
