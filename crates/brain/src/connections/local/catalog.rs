//! The local server's model list: one bounded `GET /v1/models` to the loopback endpoint, read
//! only to learn whether the saved model is listed, whether the list says it reads text alone and
//! how large its context is, then `GET /api/version`, `GET /` and `POST /api/show` where it may be an
//! Ollama too old to answer. Before each run also Ollama's `GET /api/tags`, which says whether a model
//! runs on Ollama's servers instead, its `GET /api/ps`, which says a loaded model's context size, the
//! empty `POST /api/chat` that loads one, by a name Ollama runs only on this computer, and the
//! `POST /api/show` that says whether it sees images and can answer without thinking first. Settings
//! reads the first two lists for the user to pick from. No credential or word of the user's is sent,
//! and no id, byte or status text is logged or kept. See docs/development/engines.md, "The local server's check".

use std::collections::HashSet;
use std::fmt;
use std::future::poll_fn;
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use kumochi_protocol::constants::OLDEST_OLLAMA;
use kumochi_protocol::message::{LocalModelId, MAX_LOCAL_MODEL_BYTES};
use serde::Deserialize;
use serde::de::{self, DeserializeOwned, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;
use tokio::time::{Instant, sleep_until, timeout_at};

use super::endpoint::LoopbackEndpoint;
use super::{CONNECT_DEADLINE, FIRST_OUTPUT, Failure, refused};
use crate::config::tuning::ModelTuning;
use crate::connections::chat::request::Thinking;
use crate::connections::model::budget::Budget;
use crate::connections::model::conn::{ModelConn, Upload};
use crate::connections::model::fence::{Fence, Fenced};
use crate::connections::model::wire::{Body, Head};

pub(crate) mod pull;

/// From the start of the check to the list's last byte [guess].
pub(crate) const CATALOG_DEADLINE: Duration = Duration::from_secs(5);
/// The most body bytes the list may take.
pub(crate) const MAX_CATALOG_BYTES: usize = 1 << 20;
/// The most entries the list may hold, counted before any is skipped [guess].
pub(crate) const MAX_LISTED: usize = 1024;

/// What the list says of the saved model, least permission first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Listed {
    /// Not listed by its exact id.
    No,
    /// Listed, with `architecture.input_modalities` naming no `image`, or an `architecture` that
    /// breaks its shape, on any of its entries.
    TextOnly,
    /// Listed without input modalities.
    Unknown,
    /// Explicitly accepts images.
    Yes,
}

/// Only the saved model gets an Ollama capability check, within the list's deadline.
pub(crate) async fn check(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    model: &LocalModelId,
) -> Result<(Listed, Option<u32>), Failure> {
    let by = Instant::now() + CATALOG_DEADLINE;
    let (mut vision, context) = lists(endpoint, fence, budget, by, model).await?;
    if vision == Listed::Unknown && !cloud_named(model) {
        let tags = asked::<Tags>(endpoint, fence, budget, by, Ask::Get("/api/tags")).await;
        if optional(tags)?.and_then(|tags| tags.remote(model)) == Some(false)
            && let Ok(name) = local_only(model)
            && let Some((_, true)) = optional(shown(endpoint, fence, budget, by, &name).await)?
        {
            vision = Listed::Yes;
        }
    }
    Ok((vision, context))
}

fn optional<T>(answer: Result<T, Failure>) -> Result<Option<T>, Failure> {
    match answer {
        Err(failure @ (Failure::Retired | Failure::Spent)) => Err(failure),
        other => Ok(other.ok()),
    }
}

/// What the server at `endpoint` lists for `model`, by its exact id, and the context size its list
/// gives, if any, all within one absolute [`CATALOG_DEADLINE`] and while `fence` stays open.
///
/// # Errors
/// Why the list wasn't read; see [`Failure`]. A revoked fence ends it as [`Failure::Retired`].
/// [`Failure::OldOllama`] for a listed model on an Ollama that's [`too_old`], which only a server whose
/// list gives no size is asked about, since Ollama's never does.
async fn lists(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    by: Instant,
    model: &LocalModelId,
) -> Result<(Listed, Option<u32>), Failure> {
    let entries = listed(endpoint, fence, budget, by).await?;
    let Some(entry) = entries.iter().find(|entry| entry.id == model.as_str()) else {
        return Ok((Listed::No, None));
    };
    if entry.context.is_none() && too_old(endpoint, fence, budget, by, model).await? {
        return Err(Failure::OldOllama);
    }
    Ok((entry.vision, entry.context))
}

/// Whether the server is an Ollama older than [`OLDEST_OLLAMA`]. Other servers answer Ollama's paths
/// with a version of their own, so an old one counts only from a server that also greets as Ollama
/// does and answers the name a run would use for `model` with 500, as those versions do for a name they
/// can't read. One that gives no version, or none that compares, is taken as new enough.
///
/// # Errors
/// Only [`Failure::Retired`], when `fence` was revoked.
async fn too_old(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    by: Instant,
    model: &LocalModelId,
) -> Result<bool, Failure> {
    let old = async {
        let about: About = asked(endpoint, fence, budget, by, Ask::Get("/api/version")).await?;
        if release(&about.version) >= release(OLDEST_OLLAMA) {
            return Ok(false);
        }
        let greets = |bytes: &[u8]| Some(bytes == b"Ollama is running");
        if !answer(endpoint, fence, budget, by, Ask::Get("/"), greets).await? {
            return Ok(false);
        }
        let named = serde_json::json!({ "model": local_only(model)?.as_str() }).to_string();
        let show = Ask::Post("/api/show", named);
        match asked::<IgnoredAny>(endpoint, fence, budget, by, show).await {
            Err(Failure::Refused { status }) => Ok(status == 500),
            shown => shown.map(|_| false),
        }
    };
    match old.await {
        Err(Failure::Retired) => Err(Failure::Retired),
        old => Ok(old.unwrap_or(false)),
    }
}

/// Ollama's `/api/version`.
#[derive(Deserialize)]
struct About {
    version: String,
}

/// The three numbers of `version`, whatever follows a `-` or `+`; the highest when it can't be
/// compared, as a development build's `0.0.0` can't.
fn release(version: &str) -> [u32; 3] {
    let numbers = version.split(['-', '+']).next().unwrap_or_default();
    let numbers: Option<Vec<u32>> = numbers.split('.').map(|part| part.parse().ok()).collect();
    numbers
        .and_then(|numbers| numbers.try_into().ok())
        .filter(|numbers| *numbers != [0; 3])
        .unwrap_or([u32::MAX; 3])
}

/// One model a server lists, for the user to pick from.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Offered {
    pub(crate) model: LocalModelId,
    /// As [`Listed::TextOnly`].
    pub(crate) text_only: bool,
    /// Ollama passes it on to its own servers.
    pub(crate) remote: bool,
}

/// Every model the server at `endpoint` lists that can be saved, in its order, both lists within one
/// `deadline` and while `fence` stays open. It's true when it was read: a run still asks where its
/// model runs.
///
/// # Errors
/// As [`lists`], for either of Ollama's lists too.
pub(crate) async fn offers(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    deadline: Duration,
) -> Result<Vec<Offered>, Failure> {
    with_tags(endpoint, fence, budget, Instant::now() + deadline)
        .await
        .map(|(offers, _)| offers)
}

async fn with_tags(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    by: Instant,
) -> Result<(Vec<Offered>, Option<Tags>), Failure> {
    #[derive(Deserialize)]
    struct Empty {
        object: String,
        data: (),
    }
    let parse = |bytes: &[u8]| {
        serde_json::from_slice::<Listing>(bytes)
            .ok()
            .map(Some)
            .or_else(|| {
                let Empty { object, data: () } = json_object(bytes)?;
                (object == "list").then_some(None)
            })
    };
    let listing = answer(endpoint, fence, budget, by, Ask::Get("/v1/models"), parse).await?;
    let tags = answer(
        endpoint,
        fence,
        budget,
        by,
        Ask::Get("/api/tags"),
        json_object::<Tags>,
    )
    .await;
    let tags = known(tags)?;
    let Some(listing) = listing else {
        return match tags {
            Some(tags) if tags.models.is_empty() => Ok((Vec::new(), Some(tags))),
            _ => Err(Failure::Protocol),
        };
    };
    let away: Option<HashSet<&str>> = tags.as_ref().map(|tags| {
        let away = tags.models.iter().filter(|tag| tag.remote());
        away.map(|tag| tag.model.as_str()).collect()
    });
    let entries = listing.data.0.into_iter().filter_map(|entry| {
        let model = LocalModelId::new(&entry.id).ok()?;
        let remote = away
            .as_ref()
            .is_some_and(|away| away.contains(model.as_str()) || cloud_named(&model));
        Some(Offered {
            model,
            text_only: entry.vision == Listed::TextOnly,
            remote,
        })
    });
    Ok((entries.collect(), tags))
}

/// The name a run asks the server at `endpoint` for `model` by, the context size it runs it with, and
/// what the run says of thinking and whether its picture can go, asked before sending turn data.
///
/// Ollama can be told to pass a model on to its own servers at any time, so there the name is one it
/// refuses to pass on, [`local_only`]; any other server gets the model's id. The size is the one its
/// list gave, `context`, or what Ollama's `/api/ps` says of the loaded model, once an empty chat has
/// loaded one that wasn't. The turn would load it anyway, with the same options, so with the same size.
/// `None` when no size is given. All of it, the load included, has as long as a server has to start the
/// turn itself, [`FIRST_OUTPUT`].
///
/// `/api/tags` goes first and every time: a name loaded here can since have been given to a remote
/// model, and `/api/ps` still lists it then.
///
/// # Errors
/// [`Failure::Remote`] for a model that runs on Ollama's servers. On a server that answers either path,
/// so is taken for Ollama, [`Failure::Unlisted`] for one `/api/tags` doesn't list and
/// [`Failure::Protocol`] when that can't be read. Otherwise as [`lists`], when the server wasn't
/// reached, didn't finish an answer, or refused to load the model.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "only a pictured run needs a vision check"
)]
pub(crate) async fn sized(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    model: &LocalModelId,
    context: Option<u32>,
    picture: bool,
) -> Result<(LocalModelId, Option<u32>, Thinking, bool), Failure> {
    let by = Instant::now() + FIRST_OUTPUT;
    let check_by = || by.min(Instant::now() + CATALOG_DEADLINE);
    let tags = asked::<Tags>(endpoint, fence, budget, by, Ask::Get("/api/tags")).await;
    let remote = known(tags)?.map(|tags| tags.remote(model));
    if remote == Some(Some(true)) {
        return Err(Failure::Remote);
    }
    let running = known(loaded(endpoint, fence, budget, by, model).await)?;
    match remote {
        None if running.is_none() => {
            let sees = |entry: &Entry| entry.id == model.as_str() && entry.vision == Listed::Yes;
            let vision = picture
                && optional(listed(endpoint, fence, budget, check_by()).await)?
                    .is_some_and(|entries| entries.iter().any(sees));
            return Ok((model.clone(), context, Thinking::Unsaid, vision));
        }
        None => return Err(Failure::Protocol),
        Some(None) => return Err(Failure::Unlisted),
        Some(_) if cloud_named(model) => return Err(Failure::Remote),
        Some(_) => {}
    }
    let name = local_only(model)?;
    let mut size = context.or(running.flatten());
    if size.is_none() && running.is_some() {
        let empty = serde_json::json!({ "model": name.as_str(), "messages": [] }).to_string();
        let load = Ask::Post("/api/chat", empty);
        match asked::<IgnoredAny>(endpoint, fence, budget, by, load).await {
            Ok(_) | Err(Failure::Protocol) => {}
            Err(failure) => return Err(failure),
        }
        size = known(loaded(endpoint, fence, budget, by, model).await)?.flatten();
    }
    let by = if picture { check_by() } else { by };
    let answer = shown(endpoint, fence, budget, by, &name).await;
    let (thinking, vision) = if picture {
        optional(answer)?.unwrap_or((Thinking::Unsaid, false))
    } else {
        answer?
    };
    Ok((name, size.filter(|&size| size > 0), thinking, vision))
}

/// What a run says of thinking to the Ollama at `endpoint`, which runs the model as `name`.
///
/// Ollama lets a model think unless told not to, and a small one can spend its whole answer on that. So
/// it's told, but only where its `/api/show` lists `false` among the model's thinking values: a model
/// that can't stop, told to, can put its thoughts in the answer instead. A server that doesn't say, as
/// Ollama before 0.34.3 doesn't, or refuses the question, is told nothing.
async fn shown(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    by: Instant,
    name: &LocalModelId,
) -> Result<(Thinking, bool), Failure> {
    let named = serde_json::json!({ "model": name.as_str() }).to_string();
    let parse = |bytes: &[u8]| {
        bytes.trim_ascii_start().strip_prefix(b"{")?;
        serde_json::from_slice::<Shown>(bytes).ok()
    };
    let ask = Ask::Post("/api/show", named);
    match answer(endpoint, fence, budget, by, ask, parse).await {
        Ok(shown) => {
            let off = shown
                .thinking
                .is_some_and(|can| can.values.contains(&false.into()));
            let vision = shown.capabilities.iter().any(|cap| cap == "vision");
            Ok((if off { Thinking::Off } else { Thinking::Unsaid }, vision))
        }
        Err(Failure::Refused { .. } | Failure::AuthRequired | Failure::Protocol) => {
            Ok((Thinking::Unsaid, false))
        }
        Err(failure) => Err(failure),
    }
}

/// Ollama's `/api/show`: only `thinking.values` and `capabilities` matter.
#[derive(Deserialize)]
struct Shown {
    thinking: Option<Values>,
    #[serde(default)]
    capabilities: Vec<String>,
}

#[derive(Deserialize)]
struct Values {
    values: Vec<serde_json::Value>,
}

/// The name Ollama runs `model` by only on this computer: it looks the model up again for each request,
/// and answers 404 to this name when the model has become a remote one. Ollama before 0.18 refuses any
/// such name as invalid.
fn local_only(model: &LocalModelId) -> Result<LocalModelId, Failure> {
    LocalModelId::new(&format!("{}:local", model.as_str())).map_err(|_| Failure::Request)
}

/// The answer of a server that knows the path it was asked for; `None` from one that doesn't, which
/// refuses it or answers something else.
fn known<T>(answer: Result<T, Failure>) -> Result<Option<T>, Failure> {
    match answer {
        Err(Failure::Refused { status: 400..500 } | Failure::Protocol) => Ok(None),
        answer => answer.map(Some),
    }
}

/// Ollama's `/api/tags`: `{ "models": [ { "model": …, "remote_host": …, "remote_model": … }, … ] }`,
/// the last two only for a model that runs on Ollama's servers.
#[derive(Deserialize)]
struct Tags {
    models: Vec<Tag>,
}

#[derive(Deserialize)]
struct Tag {
    model: String,
    digest: Option<Box<RawValue>>,
    remote_host: Option<String>,
    remote_model: Option<String>,
}

impl Tags {
    /// Whether any entry with `model`'s exact id says it runs elsewhere; `None` when it isn't listed.
    fn remote(&self, model: &LocalModelId) -> Option<bool> {
        let entries = self.models.iter().filter(|tag| tag.model == model.as_str());
        entries.map(Tag::remote).reduce(|one, other| one || other)
    }
}

impl Tag {
    /// Whether it says its model runs elsewhere.
    fn remote(&self) -> bool {
        let named = |at: &Option<String>| at.as_deref().is_some_and(|at| !at.is_empty());
        named(&self.remote_host) || named(&self.remote_model)
    }
}

/// Whether Ollama sends `model` to its own servers by its name alone: a tag that is `cloud` or ends
/// in `-cloud`.
fn cloud_named(model: &LocalModelId) -> bool {
    let tag = model.as_str().rsplit_once(':').map(|(_, tag)| tag.trim());
    let tag = tag.unwrap_or_default().to_ascii_lowercase();
    tag == "cloud" || tag.ends_with("-cloud") && !tag.contains('/')
}

/// The context size `model` is loaded with, zero when none is given; `None` when it isn't loaded.
async fn loaded(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    by: Instant,
    model: &LocalModelId,
) -> Result<Option<u32>, Failure> {
    let running: Running = asked(endpoint, fence, budget, by, Ask::Get("/api/ps")).await?;
    let models = running.models.iter();
    let sizes = models
        .filter(|loaded| loaded.model == model.as_str())
        .map(|loaded| loaded.context_length);
    Ok(sizes.min_by_key(|&size| (size == 0, size)))
}

/// `{ "models": [ { "model": …, "context_length": … }, … ] }`, every other member ignored.
#[derive(Deserialize)]
struct Running {
    models: Vec<Loaded>,
}

#[derive(Deserialize)]
struct Loaded {
    model: String,
    #[serde(default)]
    context_length: u32,
}

/// The entries the server lists, in its order, each id once.
async fn listed(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    by: Instant,
) -> Result<Vec<Entry>, Failure> {
    let listing: Listing = asked(endpoint, fence, budget, by, Ask::Get("/v1/models")).await?;
    Ok(listing.data.0)
}

/// A request to the server: a path, and the JSON posted there.
enum Ask {
    Get(&'static str),
    Post(&'static str, String),
}

impl Ask {
    /// The whole request to `endpoint`.
    fn bytes(self, endpoint: LoopbackEndpoint) -> Vec<u8> {
        let (method, path, body) = match self {
            Self::Get(path) => ("GET", path, None),
            Self::Post(path, json) => ("POST", path, Some(json)),
        };
        let accept = if path == "/api/pull" {
            "application/x-ndjson"
        } else {
            "application/json"
        };
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAccept: {accept}\r\n\
             Accept-Encoding: identity\r\nConnection: close\r\n",
            endpoint.authority()
        );
        let rest = body.map_or("\r\n".to_owned(), |json| {
            format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{json}",
                json.len()
            )
        });
        [head, rest].concat().into_bytes()
    }
}

/// Serde also reads a struct from a positional array, which isn't an Ollama API response.
fn json_object<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    serde_json::from_slice(bytes).ok()
}

/// The server's answer to `ask`, read as `T` before `by` and while `fence` stays open.
async fn asked<T: DeserializeOwned>(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    by: Instant,
    ask: Ask,
) -> Result<T, Failure> {
    let json = |bytes: &[u8]| serde_json::from_slice(bytes).ok();
    answer(endpoint, fence, budget, by, ask, json).await
}

/// As [`asked`], read by `parse`, which gives `None` for an answer it can't read.
async fn answer<T>(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    by: Instant,
    ask: Ask,
    parse: impl FnOnce(&[u8]) -> Option<T>,
) -> Result<T, Failure> {
    let read = fence.while_open(async {
        if !budget.reserve() {
            return Err(Failure::Spent);
        }
        let bytes = read(endpoint, fence, by, ask).await?;
        parse(&bytes).ok_or(Failure::Protocol)
    });
    // The deadline is polled first, so nothing ready after it passes can still count.
    let ended = tokio::select! {
        biased;
        () = sleep_until(by) => return Err(Failure::Deadline),
        ended = read => ended,
    };
    // An answer, or its failure, parsed as the deadline passed is still too late.
    if Instant::now() >= by {
        return Err(Failure::Deadline);
    }
    ended.unwrap_or(Err(Failure::Retired))
}

async fn open(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    by: Instant,
    ask: Ask,
) -> Result<(ModelConn<Fenced<tokio::net::TcpStream>>, Head), Failure> {
    let request = ask.bytes(endpoint);
    let connect_by = (Instant::now() + CONNECT_DEADLINE).min(by);
    let mut opening = pin!(endpoint.connect());
    let connect = poll_fn(|cx| {
        fence
            .with(|| opening.as_mut().poll(cx))
            .unwrap_or(Poll::Ready(Err(Failure::Retired)))
    });
    let io = timeout_at(connect_by, connect)
        .await
        .map_err(|_| Failure::Unreachable)??;
    if Instant::now() >= by {
        return Err(Failure::Deadline);
    }
    let mut conn = ModelConn::new(Fenced(io, fence.clone()));
    // Each write is admitted only before the deadline; one refused by it ends the check by it.
    let uploaded = conn
        .upload(&request, || (Instant::now() < by).then_some(()))
        .await;
    let head = match uploaded {
        Err(_) if Instant::now() >= by => return Err(Failure::Deadline),
        Err(failure) => return Err(failure.into()),
        // A server can be busy with another answer or loading a model, so only `by` ends this wait.
        Ok(Upload::Flushed) => {
            let left = by.saturating_duration_since(Instant::now());
            conn.head(left).await?
        }
        Ok(Upload::Refused(head)) => head,
    };
    Ok((conn, head))
}

async fn read(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    by: Instant,
    ask: Ask,
) -> Result<Vec<u8>, Failure> {
    let (mut conn, head) = open(endpoint, fence, by, ask).await?;
    let idle = ModelTuning::default().idle;
    if head.status != 200 {
        return Err(refused(head.status));
    }
    let mut body = Body::new(head.framing);
    let mut bytes = Vec::new();
    while let Some(length) = conn.next(&mut body, idle).await? {
        if length > MAX_CATALOG_BYTES - bytes.len() {
            return Err(Failure::Protocol);
        }
        bytes.extend_from_slice(&conn.buf[..length]);
        conn.buf.drain(..length);
    }
    Ok(bytes)
}

/// `{ "data": [ { "id": …, "architecture": { "input_modalities": [ … ] } }, … ] }`, objects at
/// every level; `architecture` and `input_modalities` may be absent or null, every other member but
/// `meta` is ignored, and a repeated `data` or `id` is refused. An `architecture` in any other
/// shape, or a repeated one, says its model reads text alone, so it can only narrow.
struct Listing {
    data: Ids,
}

struct Ids(Vec<Entry>);

/// One listed model: its id, and whether its `architecture`, when given, leaves out `image` or
/// breaks its shape, and the context size llama-server's `meta` gives it.
#[derive(PartialEq, Eq)]
struct Entry {
    id: String,
    vision: Listed,
    context: Option<u32>,
}

impl fmt::Debug for Entry {
    /// The id's length only: it can be a path.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("id", &self.id.len())
            .field("vision", &self.vision)
            .field("context", &self.context)
            .finish()
    }
}

/// What `input_modalities` says: whether it names `image`, when it's given.
struct Architecture(Option<bool>);

struct Sees(bool);

impl<'de> Deserialize<'de> for Listing {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let data = deserializer.deserialize_map(Member::<Ids>::new("data"))?;
        Ok(Self {
            data: data.ok_or_else(|| de::Error::missing_field("data"))?,
        })
    }
}

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(EntryFields)
    }
}

impl<'de> Deserialize<'de> for Architecture {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let sees = deserializer.deserialize_map(Member::<Option<Sees>>::new("input_modalities"))?;
        Ok(Self(sees.flatten().map(|Sees(sees)| sees)))
    }
}

impl<'de> Deserialize<'de> for Sees {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_seq(Modalities)
    }
}

/// An entry's `id`, required and once, and what its `architecture`, if any, says.
struct EntryFields;

impl<'de> Visitor<'de> for EntryFields {
    type Value = Entry;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object with `id`")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entry, A::Error> {
        let (mut id, mut architecture, mut vision) = (None, false, Listed::Unknown);
        let mut context = None;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "id" => {
                    if id.replace(map.next_value::<String>()?).is_some() {
                        return Err(de::Error::custom("a repeated member"));
                    }
                }
                "architecture" => {
                    let raw = map.next_value::<&RawValue>()?;
                    vision = if architecture {
                        Listed::TextOnly
                    } else {
                        modalities(raw)
                    };
                    architecture = true;
                }
                "meta" => {
                    context = smaller(context, meta_context(map.next_value()?));
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(Entry {
            id: id.ok_or_else(|| de::Error::missing_field("id"))?,
            vision,
            context,
        })
    }
}

/// The context size in an entry's `meta`; zero, a repeated one or any other shape gives none.
fn meta_context(meta: &RawValue) -> Option<u32> {
    let mut meta = serde_json::Deserializer::from_str(meta.get());
    let size = meta.deserialize_map(Member::<u32>::new("n_ctx")).ok()?;
    size.filter(|&size| size > 0)
}

/// The smaller of two sizes given for one model, or the one that was given.
fn smaller(one: Option<u32>, other: Option<u32>) -> Option<u32> {
    one.into_iter().chain(other).min()
}

fn modalities(architecture: &RawValue) -> Listed {
    match serde_json::from_str::<Option<Architecture>>(architecture.get()) {
        Ok(Some(Architecture(Some(true)))) => Listed::Yes,
        Ok(None | Some(Architecture(None))) => Listed::Unknown,
        _ => Listed::TextOnly,
    }
}

/// Whether a list of strings holds `image`; nothing it reads is kept.
struct Modalities;

impl<'de> Visitor<'de> for Modalities {
    type Value = Sees;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of modalities")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Sees, A::Error> {
        let mut image = false;
        while let Some(modality) = seq.next_element::<String>()? {
            image |= modality == "image";
        }
        Ok(Sees(image))
    }
}

/// An object's one member `name`, read as `T` when it's there; a positional array is refused.
struct Member<T> {
    name: &'static str,
    value: std::marker::PhantomData<T>,
}

impl<T> Member<T> {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            value: std::marker::PhantomData,
        }
    }
}

impl<'de, T: Deserialize<'de>> Visitor<'de> for Member<T> {
    type Value = Option<T>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "an object with `{}`", self.name)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Option<T>, A::Error> {
        let mut found = None;
        while let Some(key) = map.next_key::<String>()? {
            if key != self.name {
                map.next_value::<IgnoredAny>()?;
            } else if found.replace(map.next_value()?).is_some() {
                return Err(de::Error::duplicate_field(self.name));
            }
        }
        Ok(found)
    }
}

impl<'de> Deserialize<'de> for Ids {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_seq(Bounded)
    }
}

/// Counts every entry against [`MAX_LISTED`] as it's read, before any is skipped or repeated.
struct Bounded;

impl<'de> Visitor<'de> for Bounded {
    type Value = Ids;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "at most {MAX_LISTED} models")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Ids, A::Error> {
        let mut kept: Vec<Entry> = Vec::new();
        let mut entries = 0;
        while let Some(entry) = seq.next_element::<Entry>()? {
            entries += 1;
            if entries > MAX_LISTED {
                return Err(de::Error::invalid_length(entries, &self));
            }
            // An id no saved model can have is skipped.
            if !(1..=MAX_LOCAL_MODEL_BYTES).contains(&entry.id.len()) {
                continue;
            }
            // A repeated id is kept once, as text alone when any of its entries says so, and with
            // the smallest context any gives.
            match kept.iter_mut().find(|known| known.id == entry.id) {
                Some(known) => {
                    known.vision = known.vision.min(entry.vision);
                    known.context = smaller(known.context, entry.context);
                }
                None => kept.push(entry),
            }
        }
        Ok(Ids(kept))
    }
}

#[cfg(test)]
mod tests;
