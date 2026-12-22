//! The local server's model list: one bounded `GET /v1/models` to the loopback endpoint, read
//! only to learn whether the saved model is listed and whether the list says it reads text alone.
//! No credential is sent, and no id, byte or status text is logged or kept past the check. See docs/development/engines.md, "The local
//! server's check".

use std::fmt;
use std::future::poll_fn;
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use kumochi_protocol::message::{LocalModelId, MAX_LOCAL_MODEL_BYTES};
use serde::Deserialize;
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;
use tokio::time::{Instant, sleep_until, timeout_at};

use super::endpoint::LoopbackEndpoint;
use super::{CONNECT_DEADLINE, Failure, refused};
use crate::config::tuning::ModelTuning;
use crate::connections::model::budget::Budget;
use crate::connections::model::conn::{ModelConn, Upload};
use crate::connections::model::fence::{Fence, Fenced};
use crate::connections::model::wire::Body;

/// From the start of the check to the list's last byte [guess].
pub(crate) const CATALOG_DEADLINE: Duration = Duration::from_secs(5);
/// The most body bytes the list may take.
pub(crate) const MAX_CATALOG_BYTES: usize = 1 << 20;
/// The most entries the list may hold, counted before any is skipped.
pub(crate) const MAX_LISTED: usize = 64;

/// What the list says of the saved model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Listed {
    /// Not listed by its exact id.
    No,
    /// Listed, with `architecture.input_modalities` naming no `image`, or an `architecture` that
    /// breaks its shape, on any of its entries.
    TextOnly,
    /// Listed, with nothing saying it can't see.
    Yes,
}

/// What the server at `endpoint` lists for `model`, by its exact id, within one absolute
/// [`CATALOG_DEADLINE`] and while `fence` stays open.
///
/// # Errors
/// Why the list wasn't read; see [`Failure`]. A revoked fence ends it as [`Failure::Retired`].
pub(crate) async fn lists(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    model: &LocalModelId,
) -> Result<Listed, Failure> {
    let entries = listed(endpoint, fence, budget, CATALOG_DEADLINE).await?;
    Ok(
        match entries.iter().find(|entry| entry.id == model.as_str()) {
            None => Listed::No,
            Some(entry) if entry.text_only => Listed::TextOnly,
            Some(_) => Listed::Yes,
        },
    )
}

/// The entries the server lists, in its order, each id once.
async fn listed(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    budget: &Budget,
    deadline: Duration,
) -> Result<Vec<Entry>, Failure> {
    let by = Instant::now() + deadline;
    let read = fence.while_open(async {
        if !budget.reserve() {
            return Err(Failure::Spent);
        }
        read(endpoint, fence, by).await
    });
    // The deadline is polled first, so nothing ready after it passes can still count.
    let ended = tokio::select! {
        biased;
        () = sleep_until(by) => return Err(Failure::Deadline),
        ended = read => ended,
    };
    // A list, or its failure, parsed as the deadline passed is still too late.
    if Instant::now() >= by {
        return Err(Failure::Deadline);
    }
    ended.unwrap_or(Err(Failure::Retired))
}

async fn read(
    endpoint: LoopbackEndpoint,
    fence: &Fence,
    by: Instant,
) -> Result<Vec<Entry>, Failure> {
    let request = format!(
        "GET /v1/models HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\n\
         Accept-Encoding: identity\r\nConnection: close\r\n\r\n",
        endpoint.authority()
    );
    let idle = ModelTuning::default().idle;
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
        .upload(request.as_bytes(), || (Instant::now() < by).then_some(()))
        .await;
    let head = match uploaded {
        Err(_) if Instant::now() >= by => return Err(Failure::Deadline),
        Err(failure) => return Err(failure.into()),
        Ok(Upload::Flushed) => conn.head(idle).await?,
        Ok(Upload::Refused(head)) => head,
    };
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
    let listing: Listing = serde_json::from_slice(&bytes).map_err(|_| Failure::Protocol)?;
    Ok(listing.data.0)
}

/// `{ "data": [ { "id": …, "architecture": { "input_modalities": [ … ] } }, … ] }`, objects at
/// every level; `architecture` and `input_modalities` may be absent or null, every other member is
/// ignored, and a repeated `data` or `id` is refused. An `architecture` in any other shape, or a
/// repeated one, says its model reads text alone, so it can only narrow.
struct Listing {
    data: Ids,
}

struct Ids(Vec<Entry>);

/// One listed model: its id, and whether its `architecture`, when given, leaves out `image` or
/// breaks its shape.
#[derive(PartialEq, Eq)]
struct Entry {
    id: String,
    text_only: bool,
}

impl fmt::Debug for Entry {
    /// The id's length only: it can be a path.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("id", &self.id.len())
            .field("text_only", &self.text_only)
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
        let (mut id, mut architecture, mut text_only) = (None, false, false);
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "id" => {
                    if id.replace(map.next_value::<String>()?).is_some() {
                        return Err(de::Error::custom("a repeated member"));
                    }
                }
                "architecture" => {
                    let raw = map.next_value::<&RawValue>()?;
                    text_only |= architecture || reads_text_alone(raw);
                    architecture = true;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(Entry {
            id: id.ok_or_else(|| de::Error::missing_field("id"))?,
            text_only,
        })
    }
}

/// Whether an entry's `architecture` says its model reads text alone: modalities naming no
/// `image`, or any shape but the documented one.
fn reads_text_alone(architecture: &RawValue) -> bool {
    !matches!(
        serde_json::from_str::<Option<Architecture>>(architecture.get()),
        Ok(None | Some(Architecture(None | Some(true))))
    )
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
            // A repeated id is kept once, as text alone when any of its entries says so.
            match kept.iter_mut().find(|known| known.id == entry.id) {
                Some(known) => known.text_only |= entry.text_only,
                None => kept.push(entry),
            }
        }
        Ok(Ids(kept))
    }
}

#[cfg(test)]
mod tests;
